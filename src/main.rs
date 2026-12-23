#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod cornix;
mod hid;
mod icon;
mod mini;
mod notify;
mod tapstats;
mod tray;

use config::{AppConfig, BT_SLOTS, LAYER_COUNT, LAYER_PALETTE_NAMES};
use cornix::CornixStatus;
use hid::{HidClient, HidCommand, HidEvent, TelemetrySnapshot, LED_FLAG_BT, LED_FLAG_MOD, LED_FLAG_USB};
use iced::time::{self, Duration};
use iced::widget::{button, column, container, progress_bar, row, slider, space, text, text_input};
use iced::window::{self, Level};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Size, Subscription, Task, Theme,
};
use mini::{MiniMessage, MiniState};
use std::time::Instant;
use tapstats::{StatsMessage, TapStats};
use tray::{TrayAction, TrayController};

const POLL_INTERVAL_SECS: u64 = 3;
const UI_TICK_ANIM_MS: u64 = 80; // ~12.5 FPS when Mini UI is visible & unhovered
const UI_TICK_IDLE_MS: u64 = 250; // 4 FPS when tray-only or hovered

const COLOR_OK: Color = Color::from_rgb(0.28, 0.84, 0.56);
const COLOR_BLUE: Color = Color::from_rgb(0.42, 0.64, 1.0);
const COLOR_WARN: Color = Color::from_rgb(0.95, 0.72, 0.28);
const COLOR_ERR: Color = Color::from_rgb(0.96, 0.42, 0.48);
const COLOR_MUTED: Color = Color::from_rgb(0.58, 0.63, 0.74);
const COLOR_CARD_BG: Color = Color::from_rgb(0.14, 0.16, 0.22);
const COLOR_CARD_BORDER: Color = Color::from_rgb(0.22, 0.25, 0.34);
const COLOR_PILL_OFF: Color = Color::from_rgb(0.10, 0.11, 0.16);
const COLOR_PILL_HELD: Color = Color::from_rgb(0.20, 0.31, 0.48);

fn format_morse_symbols(pattern: u16) -> String {
    if pattern <= 1 {
        return String::new();
    }
    let bits = 16 - pattern.leading_zeros() as usize;
    let mut s = String::new();
    for i in (0..bits.saturating_sub(1)).rev().take(6) {
        s.push(if ((pattern >> i) & 1) != 0 { '－' } else { '・' });
    }
    s
}

fn layer_palette_color(index: u8) -> Color {
    match index % (LAYER_PALETTE_NAMES.len() as u8) {
        0 => Color::from_rgb(0.42, 0.64, 1.0),  // 青
        1 => Color::from_rgb(0.28, 0.84, 0.56), // 緑
        2 => Color::from_rgb(0.95, 0.72, 0.28), // 黄
        3 => Color::from_rgb(0.73, 0.56, 0.98), // 紫
        4 => Color::from_rgb(0.32, 0.82, 0.92), // 水
        _ => Color::from_rgb(0.96, 0.42, 0.48), // 赤
    }
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().collect();

    // CLI inspection mode: `cornix-health --dump` prints current status and exits.
    if args.iter().any(|a| a == "--dump") {
        let cfg = AppConfig::load();
        let s = cornix::read_status();
        println!("usb_connected: {}", s.usb_connected);
        println!("usb_instance:  {:?}", s.usb_instance);
        println!("ble_paired:    {}", s.ble_paired);
        println!("ble_connected: {}", s.ble_connected);
        println!("ble_name:      {:?}", s.ble_name);
        println!("ble_mac:       {:?}", s.ble_mac);
        println!("battery:       {:?}", s.battery_percent);
        println!("charging_flag: {:?}", s.battery_charging_flag);
        println!("bat_updated:   {:?}", s.battery_updated_at);
        println!("checked_at:    {}", s.last_checked_at);
        println!("error:         {:?}", s.probe_error);

        if let Some(t) = hid::probe_once() {
            println!("--- custom HID telemetry (0xFF61:0x61) ---");
            println!("proto_ver:     {}", t.protocol_version);
            println!(
                "active_layer:  {} ({})",
                t.active_layer,
                cfg.layer_display_name(t.active_layer)
            );
            println!("default_layer: {}", t.default_layer);
            println!("layer_mask:    0b{:010b}", t.layer_mask);
            println!("left_battery:  {:?}% ({:?} mV)", t.left_bat_pct, t.left_bat_mv);
            println!("right_battery: {:?}% ({:?} mV)", t.right_bat_pct, t.right_bat_mv);
            println!(
                "conn_mode:     {} ({})",
                t.conn_mode,
                if t.conn_mode == 0 { "USB" } else { "BLE" }
            );
            println!("ble_profile:   {}/{}", t.active_ble_profile, t.ble_profiles_num);
            println!("split_conn:    {}", t.split_connected);
            println!("split_fast:    {} (since the right half connected)", t.split_fast_seen);
            println!("split_times:   {} (since the right half connected)", t.split_key_times_seen);
            println!("ble_host_conn: {}", t.ble_host_connected);
            println!("usb_cfg:       {}", t.usb_configured);
            println!("uptime_secs:   {}", t.uptime_secs);
        } else {
            println!("hid_telemetry: None (custom FW health-0.2+ not detected on USB)");
        }
        return Ok(());
    }

    // `cornix-health --tap-stats` prints the Tap Dance timing histograms and exits.
    if args.iter().any(|a| a == "--tap-stats") {
        match hid::read_tap_stats_once() {
            Ok(stats) => print!("{}", tapstats::report(&stats)),
            Err(e) => println!("tap_stats: {e}"),
        }
        return Ok(());
    }

    let start_visible = args.iter().any(|a| a == "--show");
    let start_mini = args.iter().any(|a| a == "--mini");

    iced::daemon(
        move || App::new(start_visible, start_mini),
        App::update,
        App::view,
    )
    .title(App::title)
    .theme(Theme::TokyoNight)
    .default_font(Font::with_name("Yu Gothic UI"))
    .subscription(App::subscription)
    .run()
}

struct App {
    status: CornixStatus,
    telemetry: Option<TelemetrySnapshot>,
    telemetry_at: Instant,
    hid_connected: bool,
    hid_client: HidClient,
    hid_error: Option<String>,
    config: AppConfig,
    config_notice: Option<String>,
    editing_layers: bool,
    left_low_alerted: bool,
    right_low_alerted: bool,
    tray: Option<TrayController>,
    tray_error: Option<String>,
    main_window: Option<window::Id>,
    mini_window: Option<window::Id>,
    mini_hovered: bool,
    stats_window: Option<window::Id>,
    tap_stats: Option<TapStats>,
    tap_stats_error: Option<String>,
    mini_anim_start: Instant,
    last_refresh: Instant,
}

#[derive(Debug, Clone)]
enum Message {
    Tick,
    Refresh,
    WindowOpened,
    WindowClosed(window::Id),
    CloseRequested(window::Id),
    ToggleWindow,
    ToggleMini,
    Mini(MiniMessage),
    ToggleStats,
    Stats(StatsMessage),
    SetOutputMode(u8),
    SwitchBtProfile(u8),
    EditBtName(usize, String),
    ToggleEditLayers,
    EditLayerName(usize, String),
    CycleLayerColor(usize),
    ToggleLowBatteryNotify,
    TestNotify,
    SetCentralDelay(u8),
    SetLedBrightness(u8),
    SetChargeBrightness(u8),
    ToggleLedFlag(u8),
    PreviewLed(u8),
    Quit,
}

impl App {
    fn main_window_settings(editing_layers: bool) -> window::Settings {
        window::Settings {
            size: Size::new(455.0, if editing_layers { 953.0 } else { 773.0 }),
            exit_on_close_request: false,
            icon: icon::window_icon(),
            ..Default::default()
        }
    }

    fn mini_window_settings() -> window::Settings {
        window::Settings {
            size: Size::new(mini::MINI_WIDTH, mini::MINI_HEIGHT),
            decorations: false,
            resizable: false,
            level: Level::AlwaysOnTop,
            exit_on_close_request: false,
            icon: icon::window_icon(),
            ..Default::default()
        }
    }

    fn stats_window_settings() -> window::Settings {
        window::Settings {
            size: Size::new(tapstats::WINDOW_WIDTH, tapstats::WINDOW_HEIGHT),
            exit_on_close_request: false,
            icon: icon::window_icon(),
            ..Default::default()
        }
    }

    fn title(&self, id: window::Id) -> String {
        if self.mini_window == Some(id) {
            "Cornix Mini".to_string()
        } else if self.stats_window == Some(id) {
            "Cornix 打鍵時間".to_string()
        } else {
            "Cornix Health".to_string()
        }
    }

    fn new(start_visible: bool, start_mini: bool) -> (Self, Task<Message>) {
        let status = cornix::read_status();
        let config = AppConfig::load();
        let hid_client = HidClient::spawn();
        let (tray, tray_error) = match TrayController::new(&status, None, &config) {
            Ok(t) => (Some(t), None),
            Err(e) => (None, Some(e)),
        };

        let mut tasks = Vec::new();
        let mut main_window = None;
        let mut mini_window = None;

        if start_visible {
            let (id, task) = window::open(Self::main_window_settings(false));
            main_window = Some(id);
            tasks.push(task.map(|_| Message::WindowOpened));
        }

        if start_mini {
            let (id, task) = window::open(Self::mini_window_settings());
            mini_window = Some(id);
            tasks.push(task.map(|_| Message::WindowOpened));
        }

        let app = Self {
            status,
            telemetry: None,
            telemetry_at: Instant::now(),
            hid_connected: false,
            hid_client,
            hid_error: None,
            config,
            config_notice: None,
            editing_layers: false,
            left_low_alerted: false,
            right_low_alerted: false,
            tray,
            tray_error,
            main_window,
            mini_window,
            mini_hovered: false,
            stats_window: None,
            tap_stats: None,
            tap_stats_error: None,
            mini_anim_start: Instant::now(),
            last_refresh: Instant::now(),
        };

        (app, Task::batch(tasks))
    }

    fn save_config(&mut self, ok_msg: &str) {
        self.config_notice = match self.config.save() {
            Ok(()) => Some(ok_msg.to_string()),
            Err(e) => Some(format!("保存失敗: {e}")),
        };
    }

    /// Send all LED settings. `preview`: 0=none, 1=USB, 2=BT
    fn send_led_config(&self, preview: u8) {
        self.hid_client.send(HidCommand::SetLedConfig {
            brightness: self.config.led_brightness,
            flags: self.config.led_flags,
            preview,
            charge_brightness: self.config.charge_brightness,
        });
    }

    fn check_low_battery_alerts(&mut self) {
        if !self.config.notify_low_battery {
            return;
        }
        let thr = self.config.low_battery_threshold;
        let reset = thr.saturating_add(5);

        let (left_pct, right_pct) = match &self.telemetry {
            Some(t) => (t.left_bat_pct, t.right_bat_pct),
            None => (
                self.status.ble_connected.then_some(self.status.battery_percent).flatten(),
                None,
            ),
        };

        if let Some(p) = left_pct {
            if p <= thr && !self.left_low_alerted {
                self.left_low_alerted = true;
                notify::show_toast(
                    "Cornix バッテリー低下 (L)",
                    &format!("左半分の残量が {p}% になりました。充電をおすすめします。"),
                );
            } else if p >= reset {
                self.left_low_alerted = false;
            }
        }

        if let Some(p) = right_pct {
            if p <= thr && !self.right_low_alerted {
                self.right_low_alerted = true;
                notify::show_toast(
                    "Cornix バッテリー低下 (R)",
                    &format!("右半分の残量が {p}% になりました。充電をおすすめします。"),
                );
            } else if p >= reset {
                self.right_low_alerted = false;
            }
        }
    }

    fn refresh_now(&mut self) {
        self.status = cornix::read_status();
        self.last_refresh = Instant::now();
        self.hid_client.send(HidCommand::RequestHealth);
        self.check_low_battery_alerts();
        self.sync_tray();
    }

    fn request_tap_stats(&mut self, clear: bool) {
        self.tap_stats_error = None;
        self.hid_client.send(HidCommand::ReadTapStats { clear });
    }

    fn sync_tray(&mut self) {
        if let Some(tray) = &mut self.tray {
            tray.update(&self.status, self.telemetry.as_ref(), &self.config);
        }
    }

    fn open_main_window(&mut self) -> Task<Message> {
        if let Some(id) = self.main_window {
            window::gain_focus(id)
        } else {
            self.refresh_now();
            let (id, task) = window::open(Self::main_window_settings(self.editing_layers));
            self.main_window = Some(id);
            task.map(|_| Message::WindowOpened)
        }
    }

    fn open_mini_window(&mut self) -> Task<Message> {
        if let Some(id) = self.mini_window {
            window::gain_focus(id)
        } else {
            self.mini_hovered = false;
            let (id, task) = window::open(Self::mini_window_settings());
            self.mini_window = Some(id);
            task.map(|_| Message::WindowOpened)
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowOpened => Task::none(),
            Message::WindowClosed(id) => {
                if self.main_window == Some(id) {
                    self.main_window = None;
                }
                if self.mini_window == Some(id) {
                    self.mini_window = None;
                    self.mini_hovered = false;
                }
                if self.stats_window == Some(id) {
                    self.stats_window = None;
                }
                Task::none()
            }
            Message::Refresh => {
                self.refresh_now();
                Task::none()
            }
            Message::Mini(mini_msg) => match mini_msg {
                MiniMessage::HoverChanged(h) => {
                    self.mini_hovered = h;
                    Task::none()
                }
                MiniMessage::DragStart => {
                    if let Some(id) = self.mini_window {
                        window::drag(id)
                    } else {
                        Task::none()
                    }
                }
                MiniMessage::SetOutputUsb => {
                    self.hid_error = None;
                    self.hid_client.send(HidCommand::SetConnectionType(0));
                    Task::none()
                }
                MiniMessage::SwitchBt(profile) => {
                    self.hid_error = None;
                    self.hid_client.send(HidCommand::SetBleProfile {
                        profile,
                        switch_to_ble: true,
                    });
                    Task::none()
                }
                MiniMessage::OpenFull => self.open_main_window(),
                MiniMessage::CloseMini => {
                    if let Some(id) = self.mini_window.take() {
                        self.mini_hovered = false;
                        window::close(id)
                    } else {
                        Task::none()
                    }
                }
            },
            Message::ToggleStats => {
                if let Some(id) = self.stats_window.take() {
                    window::close(id)
                } else {
                    self.request_tap_stats(false);
                    let (id, task) = window::open(Self::stats_window_settings());
                    self.stats_window = Some(id);
                    task.map(|_| Message::WindowOpened)
                }
            }
            Message::Stats(msg) => {
                self.request_tap_stats(matches!(msg, StatsMessage::Clear));
                Task::none()
            }
            Message::SetOutputMode(mode) => {
                self.hid_error = None;
                self.hid_client.send(HidCommand::SetConnectionType(mode));
                Task::none()
            }
            Message::SwitchBtProfile(profile) => {
                self.hid_error = None;
                self.hid_client.send(HidCommand::SetBleProfile {
                    profile,
                    switch_to_ble: true,
                });
                Task::none()
            }
            Message::EditBtName(idx, value) => {
                if idx < BT_SLOTS {
                    self.config.bt_names[idx] = value;
                    self.save_config("設定を自動保存しました");
                    self.sync_tray();
                }
                Task::none()
            }
            Message::ToggleEditLayers => {
                self.editing_layers = !self.editing_layers;
                if let Some(id) = self.main_window {
                    let h = if self.editing_layers { 953.0 } else { 773.0 };
                    window::resize(id, Size::new(455.0, h))
                } else {
                    Task::none()
                }
            }
            Message::EditLayerName(idx, value) => {
                if idx < LAYER_COUNT {
                    self.config.layer_names[idx] = value;
                    self.save_config("レイヤー名を保存しました");
                    self.sync_tray();
                }
                Task::none()
            }
            Message::CycleLayerColor(idx) => {
                if idx < LAYER_COUNT {
                    self.config.layer_colors[idx] =
                        (self.config.layer_colors[idx] + 1) % (LAYER_PALETTE_NAMES.len() as u8);
                    self.save_config("レイヤー色を保存しました");
                }
                Task::none()
            }
            Message::ToggleLowBatteryNotify => {
                self.config.notify_low_battery = !self.config.notify_low_battery;
                self.save_config("通知設定を保存しました");
                Task::none()
            }
            Message::SetCentralDelay(ms) => {
                self.hid_error = None;
                self.config.central_delay_ms = ms;
                self.save_config("設定を自動保存しました");
                self.hid_client.send(HidCommand::SetCentralDelayMs(ms));
                Task::none()
            }
            Message::SetLedBrightness(val) => {
                let b = val.min(100);
                if self.config.led_brightness != b {
                    self.config.led_brightness = b;
                    let _ = self.config.save();
                    self.send_led_config(0);
                }
                Task::none()
            }
            Message::SetChargeBrightness(val) => {
                let b = val.min(100);
                if self.config.charge_brightness != b {
                    self.config.charge_brightness = b;
                    let _ = self.config.save();
                    self.send_led_config(0);
                }
                Task::none()
            }
            Message::ToggleLedFlag(bit) => {
                self.config.led_flags ^= bit;
                self.save_config("LED 設定を保存しました");
                self.send_led_config(0);
                Task::none()
            }
            Message::PreviewLed(mode) => {
                self.send_led_config(mode);
                Task::none()
            }
            Message::TestNotify => {
                let l = self
                    .telemetry
                    .as_ref()
                    .and_then(|t| t.left_bat_pct)
                    .map(|p| format!("{p}%"))
                    .unwrap_or_else(|| "--%".to_string());
                let r = self
                    .telemetry
                    .as_ref()
                    .and_then(|t| t.right_bat_pct)
                    .map(|p| format!("{p}%"))
                    .unwrap_or_else(|| "--%".to_string());
                notify::show_toast(
                    "Cornix Health テスト通知",
                    &format!("通知は正常に動作しています (L: {l} / R: {r})"),
                );
                Task::none()
            }
            Message::Tick => {
                let mut tray_dirty = false;
                for ev in self.hid_client.drain_events() {
                    match ev {
                        HidEvent::Connected => {
                            self.hid_connected = true;
                            self.hid_error = None;
                            if self.stats_window.is_some() {
                                self.request_tap_stats(false);
                            }
                            // Auto-sync saved LED & de-skew settings whenever keyboard connects
                            self.hid_client.send(HidCommand::SetCentralDelayMs(self.config.central_delay_ms));
                            self.send_led_config(0);
                            tray_dirty = true;
                        }
                        HidEvent::Disconnected => {
                            self.hid_connected = false;
                            self.telemetry = None;
                            self.tap_stats = None;
                            tray_dirty = true;
                        }
                        HidEvent::Snapshot(snap) => {
                            self.hid_connected = true;
                            self.telemetry = Some(snap);
                            self.telemetry_at = Instant::now();
                            self.check_low_battery_alerts();
                            tray_dirty = true;
                        }
                        HidEvent::TapStats(Ok(stats)) => {
                            self.tap_stats = Some(stats);
                            self.tap_stats_error = None;
                        }
                        HidEvent::TapStats(Err(e)) => {
                            self.tap_stats_error = Some(e);
                        }
                        HidEvent::Error(e) => {
                            self.hid_error = Some(e);
                        }
                    }
                }

                if !self.hid_connected
                    && self.last_refresh.elapsed() >= Duration::from_secs(POLL_INTERVAL_SECS)
                {
                    self.status = cornix::read_status();
                    self.last_refresh = Instant::now();
                    self.check_low_battery_alerts();
                    tray_dirty = true;
                }

                if tray_dirty {
                    self.sync_tray();
                }

                let actions = self
                    .tray
                    .as_ref()
                    .map(TrayController::poll_actions)
                    .unwrap_or_default();

                let mut tasks = Vec::new();
                for action in actions {
                    match action {
                        TrayAction::ToggleWindow => tasks.push(self.update(Message::ToggleWindow)),
                        TrayAction::ToggleMini => tasks.push(self.update(Message::ToggleMini)),
                        TrayAction::Refresh => self.refresh_now(),
                        TrayAction::SetOutputUsb => {
                            self.hid_error = None;
                            self.hid_client.send(HidCommand::SetConnectionType(0));
                        }
                        TrayAction::SwitchBtProfile(idx) => {
                            self.hid_error = None;
                            self.hid_client.send(HidCommand::SetBleProfile {
                                profile: idx,
                                switch_to_ble: true,
                            });
                        }
                        TrayAction::Quit => tasks.push(self.update(Message::Quit)),
                    }
                }
                Task::batch(tasks)
            }
            Message::CloseRequested(id) => {
                if self.main_window == Some(id) {
                    self.main_window = None;
                }
                if self.mini_window == Some(id) {
                    self.mini_window = None;
                    self.mini_hovered = false;
                }
                if self.stats_window == Some(id) {
                    self.stats_window = None;
                }
                window::close(id)
            }
            Message::ToggleWindow => {
                if let Some(id) = self.main_window.take() {
                    window::close(id)
                } else {
                    self.open_main_window()
                }
            }
            Message::ToggleMini => {
                if let Some(id) = self.mini_window.take() {
                    self.mini_hovered = false;
                    window::close(id)
                } else {
                    self.open_mini_window()
                }
            }
            Message::Quit => {
                self.tray = None;
                iced::exit()
            }
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let tick_ms = if self.mini_window.is_some() && !self.mini_hovered {
            UI_TICK_ANIM_MS
        } else {
            UI_TICK_IDLE_MS
        };
        Subscription::batch([
            time::every(Duration::from_millis(tick_ms)).map(|_| Message::Tick),
            window::close_requests().map(Message::CloseRequested),
            window::close_events().map(Message::WindowClosed),
        ])
    }

    fn view(&self, id: window::Id) -> Element<'_, Message> {
        if self.mini_window == Some(id) {
            let t = self.telemetry.as_ref();
            let active_layer = t.map(|s| s.active_layer);
            let layer_accent = active_layer
                .map(|l| layer_palette_color(self.config.layer_colors.get(l as usize).copied().unwrap_or(0)))
                .unwrap_or(COLOR_MUTED);
            let left_pct = t
                .and_then(|s| s.left_bat_pct)
                .or_else(|| self.status.battery_percent);
            let right_pct = t.and_then(|s| s.right_bat_pct);
            let layer_name = active_layer
                .map(|l| self.config.layer_display_name(l))
                .unwrap_or_else(|| "--".to_string());

            let (morse_state, morse_pattern, morse_progress) = match t {
                Some(snap) if snap.morse_state != 0 => {
                    let elapsed_ms = self.telemetry_at.elapsed().as_millis() as f32;
                    let rem = (snap.morse_rem_ms as f32 - elapsed_ms).max(0.0);
                    let denom = (snap.morse_total_ms as f32).max(snap.morse_rem_ms as f32).max(1.0);
                    (snap.morse_state, snap.morse_pattern, (rem / denom).clamp(0.0, 1.0))
                }
                _ => (0, 1, 0.0),
            };

            let state = MiniState {
                active_layer,
                left_pct,
                right_pct,
                conn_mode: t.map(|s| s.conn_mode),
                active_bt: t.map(|s| s.active_ble_profile),
                can_switch: self.hid_connected || self.status.ble_connected,
                layer_accent,
                hovered: self.mini_hovered,
                anim_time: self.mini_anim_start.elapsed().as_secs_f32(),
                morse_state,
                morse_pattern,
                morse_progress,
            };
            return mini::view(state, layer_name).map(Message::Mini);
        }

        if self.stats_window == Some(id) {
            return tapstats::view(
                self.tap_stats.as_ref(),
                self.hid_connected,
                self.tap_stats_error.as_deref(),
            )
            .map(Message::Stats);
        }

        self.view_main()
    }

    fn view_main(&self) -> Element<'_, Message> {
        let s = &self.status;
        let t = self.telemetry.as_ref();

        // Header
        let mode_subtitle = if let Some(snap) = t {
            format!(
                "カスタムFW 接続中 (proto v{}) / リアルタイム Push ({})",
                snap.protocol_version, s.last_checked_at
            )
        } else {
            format!(
                "標準PnP監視 ({}秒ごと自動更新 / 最終 {})",
                POLL_INTERVAL_SECS, s.last_checked_at
            )
        };
        let header = row![
            column![
                text("Cornix Health").size(21),
                text(mode_subtitle).size(10).color(if t.is_some() {
                    COLOR_OK
                } else {
                    COLOR_MUTED
                }),
            ]
            .spacing(2),
            space::horizontal(),
            button(text("打鍵時間").size(12)).on_press(Message::ToggleStats),
            button(text("Mini").size(12)).on_press(Message::ToggleMini),
            button(text("更新").size(12)).on_press(Message::Refresh),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        // Connection row (active output card gets a crisp flat glow border)
        let usb_is_output = t.map(|snap| snap.conn_mode == 0).unwrap_or(s.usb_connected && !s.ble_connected);
        let ble_is_output = t.map(|snap| snap.conn_mode == 1).unwrap_or(s.ble_connected);

        let usb_color = if s.usb_connected { COLOR_BLUE } else { COLOR_MUTED };
        let usb_text = if s.usb_connected { "接続中" } else { "未接続" };
        let usb_sub = match t {
            Some(snap) if snap.conn_mode == 0 => "● 現在の出力先",
            Some(_) => "給電 / テレメトリ中",
            None if s.usb_connected => "VID_E118 / PID_0001",
            None => "ケーブル未検出",
        };
        let usb_card = status_card_glow("USB", usb_text, usb_sub, usb_color, usb_is_output);

        let (ble_text, ble_sub, ble_color) = if let Some(snap) = t {
            let split_txt = if snap.split_connected {
                "L↔R 接続中"
            } else {
                "L↔R 切断"
            };
            if snap.ble_host_connected {
                ("BLE 接続中", if ble_is_output { "● 現在の出力先" } else { split_txt }, COLOR_OK)
            } else if snap.conn_mode == 1 {
                ("アドバタイズ中", if ble_is_output { "● 現在の出力先 (BT)" } else { split_txt }, COLOR_WARN)
            } else {
                ("待機中 (USB優先)", split_txt, COLOR_MUTED)
            }
        } else if s.ble_connected {
            ("接続中", "● 現在の出力先", COLOR_OK)
        } else if s.ble_paired {
            ("切断", "USB 優先時は切断", COLOR_WARN)
        } else {
            ("未ペアリング", "BT 設定で接続可", COLOR_MUTED)
        };
        let ble_card = status_card_glow("BLE / Split", ble_text, ble_sub, ble_color, ble_is_output);

        // Battery L / R cards
        let (l_pct, l_line1, l_line2) = if let Some(snap) = t {
            let mv_str = snap
                .left_bat_mv
                .map(|mv| format!("{:.2} V", mv as f32 / 1000.0))
                .unwrap_or_else(|| "計測待ち".to_string());
            (
                snap.left_bat_pct,
                mv_str,
                if snap.left_bat_pct.is_some() {
                    "リアルタイム (USB HID)"
                } else {
                    "初回ADC待ち (数秒)"
                }
                .to_string(),
            )
        } else {
            let note = if s.ble_connected {
                "BLE リアルタイム値"
            } else if s.ble_paired && s.battery_percent.is_some() {
                "BLE キャッシュ値"
            } else {
                "残量データ未取得"
            };
            let upd = s
                .battery_updated_at
                .as_deref()
                .map(|u| format!("更新: {u}"))
                .unwrap_or_else(|| "更新: --".to_string());
            (s.battery_percent, note.to_string(), upd)
        };

        let (r_pct, r_line1, r_line2) = if let Some(snap) = t {
            let mv_str = snap
                .right_bat_mv
                .map(|mv| format!("{:.2} V", mv as f32 / 1000.0))
                .unwrap_or_else(|| {
                    if snap.split_connected {
                        "受信待ち (最大30秒)".to_string()
                    } else {
                        "右半分 未接続".to_string()
                    }
                });
            let state_str = if snap.right_bat_pct.is_some() {
                "リアルタイム (BLE Split)"
            } else if snap.split_connected {
                "L↔R 接続済み"
            } else {
                "電源/ペアリング確認"
            };
            (snap.right_bat_pct, mv_str, state_str.to_string())
        } else {
            (
                None,
                "V1.12 は個別送信未対応".to_string(),
                "health-0.2 で個別表示".to_string(),
            )
        };

        let battery_left_card = battery_card("バッテリー L（左）", l_pct, l_line1, l_line2);
        let battery_right_card = battery_card("バッテリー R（右）", r_pct, r_line1, r_line2);

        // Real-time Layer Card (with customizable names & colors)
        let edit_btn = button(
            text(if self.editing_layers {
                "完了"
            } else {
                "編集"
            })
            .size(11),
        )
        .padding([3, 8])
        .on_press(Message::ToggleEditLayers);

        let mut layer_items = column![].spacing(8);

        if let Some(snap) = t {
            let active_color = layer_palette_color(
                self.config
                    .layer_colors
                    .get(snap.active_layer as usize)
                    .copied()
                    .unwrap_or(0),
            );
            let mut pills = row![].spacing(4);
            for i in 0..LAYER_COUNT as u8 {
                let is_active = snap.active_layer == i;
                let is_held = (snap.layer_mask & (1u16 << i)) != 0;
                let is_default = snap.default_layer == i;
                let c = layer_palette_color(self.config.layer_colors[i as usize]);
                let bg = if is_active {
                    c
                } else if is_held {
                    COLOR_PILL_HELD
                } else {
                    COLOR_PILL_OFF
                };
                let fg = if is_active {
                    Color::from_rgb(0.08, 0.10, 0.14)
                } else if is_held {
                    Color::WHITE
                } else {
                    COLOR_MUTED
                };
                let border_color = if is_default {
                    COLOR_OK
                } else if is_active {
                    c
                } else {
                    COLOR_CARD_BORDER
                };
                pills = pills.push(
                    container(text(format!("{i}")).size(11).color(fg))
                        .width(Length::Fill)
                        .padding([4, 0])
                        .center_x(Length::Fill)
                        .style(move |_theme: &Theme| container::Style {
                            background: Some(Background::Color(bg)),
                            border: Border {
                                color: border_color,
                                width: if is_default { 1.5 } else { 1.0 },
                                radius: 5.0.into(),
                            },
                            ..Default::default()
                        }),
                );
            }
            layer_items = layer_items.push(
                row![
                    text("アクティブレイヤー").size(12).color(COLOR_MUTED),
                    space::horizontal(),
                    text(self.config.layer_display_name(snap.active_layer))
                        .size(17)
                        .color(active_color),
                    edit_btn,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
            layer_items = layer_items.push(pills);
            let td_slot = if snap.morse_state != 0 {
                let td_name = if snap.morse_index == 0xFF {
                    "TapHold".to_string()
                } else {
                    format!("TD({})", snap.morse_index)
                };
                let state_label = match snap.morse_state {
                    1 => "判定中",
                    2 => "ホールド",
                    3 => "連打待ち",
                    4 => "保持中",
                    _ => "",
                };
                let pat = format_morse_symbols(snap.morse_pattern);
                let elapsed_ms = self.telemetry_at.elapsed().as_millis() as u64;
                let rem = (snap.morse_rem_ms as u64).saturating_sub(elapsed_ms);
                let denom = (snap.morse_total_ms as f32)
                    .max(snap.morse_rem_ms as f32)
                    .max(1.0);
                let bar_val = if snap.morse_state == 1 || snap.morse_state == 3 {
                    ((rem as f32) / denom * 100.0).clamp(0.0, 100.0)
                } else {
                    100.0
                };
                let detail = if snap.morse_state == 1 || snap.morse_state == 3 {
                    format!("{td_name}  {pat}  {state_label} ({rem}ms)")
                } else {
                    format!("{td_name}  {pat}  {state_label}")
                };
                row![
                    text(detail)
                        .size(11)
                        .color(Color::from_rgb(1.0, 0.78, 0.28)),
                    space::horizontal(),
                    container(
                        progress_bar(0.0..=100.0, bar_val)
                            .girth(4)
                            .style(|_theme: &Theme| progress_bar::Style {
                                background: Background::Color(COLOR_PILL_OFF),
                                bar: Background::Color(Color::from_rgb(1.0, 0.68, 0.18)),
                                border: Border::default().rounded(2),
                            }),
                    )
                    .width(96),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            } else {
                row![
                    text("TD  ―")
                        .size(11)
                        .color(Color::from_rgba(0.58, 0.63, 0.74, 0.45)),
                    space::horizontal(),
                    container(
                        progress_bar(0.0..=100.0, 0.0)
                            .girth(4)
                            .style(|_theme: &Theme| progress_bar::Style {
                                background: Background::Color(COLOR_PILL_OFF),
                                bar: Background::Color(COLOR_MUTED),
                                border: Border::default().rounded(2),
                            }),
                    )
                    .width(96),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            };
            layer_items = layer_items.push(container(td_slot).height(18).center_y(18));
        } else {
            layer_items = layer_items.push(
                row![
                    text("アクティブレイヤー").size(12).color(COLOR_MUTED),
                    space::horizontal(),
                    text("--").size(16).color(COLOR_MUTED),
                    edit_btn,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
            layer_items = layer_items.push(
                text("カスタムFW (health-0.2) を USB 接続すると 0ms で表示されます")
                    .size(10)
                    .color(COLOR_MUTED),
            );
        }

        if self.editing_layers {
            let mut grid = column![].spacing(4);
            for pair in (0..LAYER_COUNT).step_by(2) {
                let mut r = row![].spacing(8);
                for idx in [pair, pair + 1] {
                    if idx >= LAYER_COUNT {
                        continue;
                    }
                    let color_idx = self.config.layer_colors[idx];
                    let swatch = layer_palette_color(color_idx);
                    let color_btn = button(text(LAYER_PALETTE_NAMES[color_idx as usize]).size(10))
                        .padding([3, 6])
                        .on_press(Message::CycleLayerColor(idx))
                        .style(move |_theme: &Theme, _status| button::Style {
                            background: Some(Background::Color(swatch)),
                            text_color: Color::from_rgb(0.08, 0.10, 0.14),
                            border: Border::default().rounded(5),
                            ..Default::default()
                        });
                    let name_input = text_input("名前", &self.config.layer_names[idx])
                        .on_input(move |v| Message::EditLayerName(idx, v))
                        .size(11)
                        .padding([3, 6]);
                    r = r.push(
                        row![
                            text(format!("L{idx}")).size(11).color(COLOR_MUTED).width(22),
                            color_btn,
                            name_input,
                        ]
                        .spacing(4)
                        .width(Length::Fill)
                        .align_y(Alignment::Center),
                    );
                }
                grid = grid.push(r);
            }
            layer_items = layer_items.push(grid);
        }

        let layer_card = card(layer_items);

        // Output & BT Profile Switcher Card
        let current_mode = t.map(|snap| snap.conn_mode);
        let current_bt = t.map(|snap| snap.active_ble_profile);
        let can_switch = self.hid_connected || s.ble_connected;

        let usb_mode_btn = mode_button_accent(
            "USB 優先",
            current_mode == Some(0),
            can_switch,
            COLOR_BLUE,
            Message::SetOutputMode(0),
        );
        let ble_mode_btn = mode_button_accent(
            "BLE 優先",
            current_mode == Some(1),
            can_switch,
            COLOR_OK,
            Message::SetOutputMode(1),
        );

        let mut bt_rows = column![
            row![
                text("接続先・プロファイル切替").size(12).color(COLOR_MUTED),
                space::horizontal(),
                usb_mode_btn,
                ble_mode_btn,
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(6);

        for i in 0..BT_SLOTS {
            let is_selected = current_bt == Some(i as u8);
            let is_bt_active = is_selected && current_mode == Some(1);
            let is_bt_saved = is_selected && current_mode == Some(0);
            let dot_color = if is_bt_active {
                COLOR_OK
            } else if is_bt_saved {
                COLOR_BLUE
            } else {
                COLOR_MUTED
            };

            let input = text_input("愛称を入力...", &self.config.bt_names[i])
                .on_input(move |v| Message::EditBtName(i, v))
                .size(12)
                .padding([5, 8]);

            let switch_label = if is_bt_active {
                "選択中"
            } else if is_bt_saved {
                "BLEへ"
            } else {
                "切替"
            };
            let switch_btn = mode_button_accent(
                switch_label,
                is_bt_active,
                can_switch,
                COLOR_OK,
                Message::SwitchBtProfile(i as u8),
            );

            let row_bg = if is_bt_active {
                Color::from_rgba(COLOR_OK.r, COLOR_OK.g, COLOR_OK.b, 0.14)
            } else if is_bt_saved {
                Color::from_rgba(COLOR_BLUE.r, COLOR_BLUE.g, COLOR_BLUE.b, 0.08)
            } else {
                Color::TRANSPARENT
            };
            let row_border = if is_bt_active {
                COLOR_OK
            } else if is_bt_saved {
                Color::from_rgba(COLOR_BLUE.r, COLOR_BLUE.g, COLOR_BLUE.b, 0.45)
            } else {
                Color::TRANSPARENT
            };

            bt_rows = bt_rows.push(
                container(
                    row![
                        text(format!("BT{i}")).size(12).color(dot_color),
                        input,
                        switch_btn,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([3, 6])
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(row_bg)),
                    border: Border {
                        color: row_border,
                        width: if is_bt_active { 1.5 } else { 1.0 },
                        radius: 7.0.into(),
                    },
                    ..Default::default()
                }),
            );
        }

        if let Some(notice) = &self.config_notice {
            bt_rows = bt_rows.push(text(notice).size(10).color(COLOR_MUTED));
        }

        let switcher_card = card(bt_rows);

        // LED Settings Card
        let led_b = self.config.led_brightness;
        let led_f = self.config.led_flags;
        let charge_b = self.config.charge_brightness;
        let led_card = card(
            column![
                row![
                    text("LED ステータスランプ").size(12).color(COLOR_MUTED),
                    space::horizontal(),
                    text(format!("光量 {led_b}%")).size(11).color(if led_b > 0 { COLOR_BLUE } else { COLOR_MUTED }),
                ]
                .align_y(Alignment::Center),
                slider(0.0..=100.0, led_b as f32, |v| Message::SetLedBrightness(v.round() as u8))
                    .step(5.0_f32)
                    .width(Length::Fill),
                row![
                    mode_button("BT 切替", (led_f & LED_FLAG_BT) != 0, true, Message::ToggleLedFlag(LED_FLAG_BT)),
                    mode_button("USB 接続", (led_f & LED_FLAG_USB) != 0, true, Message::ToggleLedFlag(LED_FLAG_USB)),
                    mode_button("修飾キー", (led_f & LED_FLAG_MOD) != 0, true, Message::ToggleLedFlag(LED_FLAG_MOD)),
                    space::horizontal(),
                    mode_button("BT試灯", false, self.hid_connected, Message::PreviewLed(2)),
                    mode_button("USB試灯", false, self.hid_connected, Message::PreviewLed(1)),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
                row![
                    text("充電ランプ").size(12).color(COLOR_MUTED),
                    slider(0.0..=100.0, charge_b as f32, |v| Message::SetChargeBrightness(v.round() as u8))
                        .step(5.0_f32)
                        .width(Length::Fill),
                    text(format!("光量 {charge_b}%")).size(11).color(if charge_b > 0 { COLOR_BLUE } else { COLOR_MUTED }),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(7),
        );

        // Footer + Notification Toggle
        let notify_label = if self.config.notify_low_battery {
            format!("低下通知 ON (≤{}%)", self.config.low_battery_threshold)
        } else {
            "低下通知 OFF".to_string()
        };
        let notify_btn = mode_button(
            notify_label,
            self.config.notify_low_battery,
            true,
            Message::ToggleLowBatteryNotify,
        );
        let test_btn = mode_button_accent("テスト", false, true, COLOR_BLUE, Message::TestNotify);

        let cur_delay = t.map(|snap| snap.central_delay_ms);
        let mut delay_btns = row![text("左手補正").size(11).color(COLOR_MUTED), space::horizontal()].spacing(4);
        for ms in [0u8, 3, 5, 7, 10] {
            delay_btns = delay_btns.push(mode_button(
                format!("{ms}ms"),
                cur_delay == Some(ms),
                self.hid_connected,
                Message::SetCentralDelay(ms),
            ));
        }

        let mut footer_items = column![
            delay_btns.align_y(Alignment::Center),
            row![
                text("バッテリー通知").size(11).color(COLOR_MUTED),
                space::horizontal(),
                notify_btn,
                test_btn,
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text("トレイ右クリックから USB / BT0-2 を即切替可能（vial.rocks と同時利用可）")
                .size(10)
                .color(COLOR_MUTED),
        ]
        .spacing(4);

        if let Some(snap) = t {
            let mins = snap.uptime_secs / 60;
            let secs = snap.uptime_secs % 60;
            footer_items = footer_items.push(
                text(format!("稼働時間: {mins}分 {secs:02}秒"))
                    .size(10)
                    .color(COLOR_MUTED),
            );
        } else if let Some(mac) = &s.ble_mac {
            let dev_name = s.ble_name.as_deref().unwrap_or("Cornix");
            footer_items = footer_items.push(
                text(format!("BLE デバイス: {dev_name} ({mac})"))
                    .size(10)
                    .color(COLOR_MUTED),
            );
        }

        if let Some(err) = &self.hid_error {
            footer_items = footer_items.push(text(format!("HID: {err}")).size(10).color(COLOR_ERR));
        }
        if let Some(err) = &s.probe_error {
            footer_items = footer_items.push(text(format!("PnP: {err}")).size(10).color(COLOR_ERR));
        }
        if let Some(err) = &self.tray_error {
            footer_items =
                footer_items.push(text(format!("トレイ: {err}")).size(10).color(COLOR_ERR));
        }

        container(
            column![
                header,
                row![usb_card, ble_card].spacing(10),
                row![battery_left_card, battery_right_card].spacing(10),
                layer_card,
                switcher_card,
                led_card,
                card(footer_items),
            ]
            .spacing(10),
        )
        .padding(14)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

fn mode_button<'a>(
    label: impl Into<String>,
    active: bool,
    enabled: bool,
    msg: Message,
) -> Element<'a, Message> {
    mode_button_accent(label, active, enabled, COLOR_BLUE, msg)
}

/// Flat-glow button designed for crisp rendering on tiny-skia:
/// - Active: solid vivid accent fill + sharp flat outer glow halo ring (zero blurry mud)
/// - Inactive: calm dark slate surface so selected items jump out unmistakably
fn mode_button_accent<'a>(
    label: impl Into<String>,
    active: bool,
    enabled: bool,
    accent: Color,
    msg: Message,
) -> Element<'a, Message> {
    let mut b = button(text(label.into()).size(11)).padding([4, 9]);
    if enabled {
        b = b.on_press(msg);
    }

    if active {
        b = b.style(move |_theme: &Theme, _status| button::Style {
            background: Some(Background::Color(accent)),
            text_color: Color::from_rgb(0.05, 0.08, 0.12),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.45),
                width: 1.0,
                radius: 5.0.into(),
            },
            ..Default::default()
        });
        // Flat crisp outer glow ring (zero blur, razor-sharp on tiny-skia)
        container(b)
            .padding(2)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    accent.r, accent.g, accent.b, 0.28,
                ))),
                border: Border {
                    color: Color::from_rgba(accent.r, accent.g, accent.b, 0.72),
                    width: 1.0,
                    radius: 7.0.into(),
                },
                ..Default::default()
            })
            .into()
    } else {
        b = b.style(move |_theme: &Theme, status| {
            let bg = match status {
                button::Status::Hovered if enabled => Color::from_rgb(0.18, 0.21, 0.29),
                button::Status::Pressed if enabled => Color::from_rgb(0.22, 0.26, 0.36),
                _ => Color::from_rgb(0.11, 0.13, 0.18),
            };
            let fg = if enabled {
                Color::from_rgb(0.76, 0.81, 0.90)
            } else {
                Color::from_rgb(0.42, 0.46, 0.54)
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: fg,
                border: Border {
                    color: if enabled {
                        Color::from_rgb(0.22, 0.25, 0.34)
                    } else {
                        Color::from_rgb(0.17, 0.19, 0.26)
                    },
                    width: 1.0,
                    radius: 5.0.into(),
                },
                ..Default::default()
            }
        });
        container(b).padding(2).into()
    }
}

fn battery_card<'a>(
    title: &'a str,
    percent: Option<u8>,
    line1: String,
    line2: String,
) -> Element<'a, Message> {
    let pct_value = percent.unwrap_or(0) as f32;
    let bat_label = percent
        .map(|p| format!("{p}%"))
        .unwrap_or_else(|| "--%".to_string());
    let bat_color = match percent {
        Some(p) if p >= 50 => COLOR_OK,
        Some(p) if p >= 20 => COLOR_WARN,
        Some(_) => COLOR_ERR,
        None => COLOR_MUTED,
    };

    let bar = progress_bar(0.0..=100.0, pct_value)
        .girth(9)
        .style(move |_theme: &Theme| progress_bar::Style {
            background: Background::Color(COLOR_PILL_OFF),
            bar: Background::Color(bat_color),
            border: Border::default().rounded(5),
        });

    card(
        column![
            row![
                text(title).size(11).color(COLOR_MUTED),
                space::horizontal(),
                text(bat_label).size(22).color(bat_color),
            ]
            .align_y(Alignment::Center),
            bar,
            text(line1).size(10).color(COLOR_MUTED),
            text(line2).size(10).color(COLOR_MUTED),
        ]
        .spacing(5),
    )
}

fn status_card_glow<'a>(
    title: &'a str,
    value: &'a str,
    subtitle: &'a str,
    accent: Color,
    is_active: bool,
) -> Element<'a, Message> {
    let inner = container(
        column![
            text(title).size(11).color(if is_active { accent } else { COLOR_MUTED }),
            text(value).size(16).color(accent),
            text(subtitle).size(10).color(if is_active { accent } else { COLOR_MUTED }),
        ]
        .spacing(2),
    )
    .padding(10)
    .width(Length::Fill)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(if is_active {
            Color::from_rgb(
                COLOR_CARD_BG.r + (accent.r - COLOR_CARD_BG.r) * 0.10,
                COLOR_CARD_BG.g + (accent.g - COLOR_CARD_BG.g) * 0.10,
                COLOR_CARD_BG.b + (accent.b - COLOR_CARD_BG.b) * 0.10,
            )
        } else {
            COLOR_CARD_BG
        })),
        border: Border {
            color: if is_active { accent } else { COLOR_CARD_BORDER },
            width: if is_active { 1.5 } else { 1.0 },
            radius: 10.0.into(),
        },
        ..Default::default()
    });

    if is_active {
        container(inner)
            .padding(2)
            .width(Length::Fill)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    accent.r, accent.g, accent.b, 0.18,
                ))),
                border: Border {
                    color: Color::from_rgba(accent.r, accent.g, accent.b, 0.55),
                    width: 1.0,
                    radius: 12.0.into(),
                },
                ..Default::default()
            })
            .into()
    } else {
        container(inner).padding(2).width(Length::Fill).into()
    }
}

fn card<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(10)
        .width(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(COLOR_CARD_BG)),
            border: Border {
                color: COLOR_CARD_BORDER,
                width: 1.0,
                radius: 10.0.into(),
            },
            ..Default::default()
        })
        .into()
}
