#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cornix;
mod icon;
mod tray;

use cornix::CornixStatus;
use iced::time::{self, Duration};
use iced::widget::{button, column, container, progress_bar, row, space, text};
use iced::window::{self, Mode};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Size, Subscription, Task, Theme,
};
use std::time::Instant;
use tray::{TrayAction, TrayController};

const POLL_INTERVAL_SECS: u64 = 3;
const TRAY_TICK_MS: u64 = 120;

const COLOR_OK: Color = Color::from_rgb(0.28, 0.84, 0.56);
const COLOR_WARN: Color = Color::from_rgb(0.95, 0.72, 0.28);
const COLOR_ERR: Color = Color::from_rgb(0.96, 0.42, 0.48);
const COLOR_MUTED: Color = Color::from_rgb(0.58, 0.63, 0.74);
const COLOR_CARD_BG: Color = Color::from_rgb(0.14, 0.16, 0.22);
const COLOR_CARD_BORDER: Color = Color::from_rgb(0.22, 0.25, 0.34);

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().collect();

    // CLI inspection mode: `cornix-health --dump` prints current status and exits.
    if args.iter().any(|a| a == "--dump") {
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
        return Ok(());
    }

    let start_visible = args.iter().any(|a| a == "--show");

    iced::application(
        move || App::new(start_visible),
        App::update,
        App::view,
    )
    .title("Cornix Health")
    .theme(Theme::TokyoNight)
    .default_font(Font::with_name("Yu Gothic UI"))
    .window(window::Settings {
        size: Size::new(420.0, 355.0),
        visible: start_visible,
        exit_on_close_request: false,
        icon: icon::window_icon(),
        ..Default::default()
    })
    .subscription(App::subscription)
    .run()
}

struct App {
    status: CornixStatus,
    tray: Option<TrayController>,
    tray_error: Option<String>,
    window_visible: bool,
    window_id: Option<window::Id>,
    last_refresh: Instant,
}

#[derive(Debug, Clone, Copy)]
enum Message {
    Tick,
    Refresh,
    WindowIdResolved(Option<window::Id>),
    CloseRequested(window::Id),
    ToggleWindow,
    Quit,
}

impl App {
    fn new(start_visible: bool) -> (Self, Task<Message>) {
        let status = cornix::read_status();
        let (tray, tray_error) = match TrayController::new(&status) {
            Ok(t) => (Some(t), None),
            Err(e) => (None, Some(e)),
        };

        let app = Self {
            status,
            tray,
            tray_error,
            window_visible: start_visible,
            window_id: None,
            last_refresh: Instant::now(),
        };

        (app, window::oldest().map(Message::WindowIdResolved))
    }

    fn refresh_now(&mut self) {
        self.status = cornix::read_status();
        self.last_refresh = Instant::now();
        if let Some(tray) = &mut self.tray {
            tray.update(&self.status);
        }
    }

    fn hide_window(&mut self, id: window::Id) -> Task<Message> {
        self.window_visible = false;
        window::set_mode(id, Mode::Hidden)
    }

    fn show_window(&mut self, id: window::Id) -> Task<Message> {
        self.window_visible = true;
        self.refresh_now();
        Task::batch([window::set_mode(id, Mode::Windowed), window::gain_focus(id)])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowIdResolved(id) => {
                self.window_id = id;
                Task::none()
            }
            Message::Refresh => {
                self.refresh_now();
                Task::none()
            }
            Message::Tick => {
                if self.last_refresh.elapsed() >= Duration::from_secs(POLL_INTERVAL_SECS) {
                    self.refresh_now();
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
                        TrayAction::Refresh => self.refresh_now(),
                        TrayAction::Quit => tasks.push(self.update(Message::Quit)),
                    }
                }
                Task::batch(tasks)
            }
            Message::CloseRequested(id) => {
                self.window_id = Some(id);
                // Keep resident in tray when a tray icon is active; otherwise exit normally.
                if self.tray.is_some() {
                    self.hide_window(id)
                } else {
                    window::close(id)
                }
            }
            Message::ToggleWindow => {
                if let Some(id) = self.window_id {
                    if self.window_visible {
                        self.hide_window(id)
                    } else {
                        self.show_window(id)
                    }
                } else {
                    window::oldest().map(Message::WindowIdResolved)
                }
            }
            Message::Quit => {
                // Drop tray icon cleanly before exiting
                self.tray = None;
                if let Some(id) = self.window_id {
                    window::close(id)
                } else {
                    iced::exit()
                }
            }
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            time::every(Duration::from_millis(TRAY_TICK_MS)).map(|_| Message::Tick),
            window::close_requests().map(Message::CloseRequested),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        let s = &self.status;

        // Header
        let header = row![
            column![
                text("Cornix Health").size(22),
                text(format!(
                    "最終確認 {} ({}秒ごと自動更新)",
                    s.last_checked_at, POLL_INTERVAL_SECS
                ))
                .size(11)
                .color(COLOR_MUTED),
            ]
            .spacing(2),
            space::horizontal(),
            button(text("更新").size(13)).on_press(Message::Refresh),
        ]
        .align_y(Alignment::Center);

        // USB card
        let usb_color = if s.usb_connected { COLOR_OK } else { COLOR_MUTED };
        let usb_text = if s.usb_connected { "接続中" } else { "未接続" };
        let usb_sub = if s.usb_connected {
            "VID_E118 / PID_0001"
        } else {
            "ケーブル未検出"
        };
        let usb_card = status_card("USB", usb_text, usb_sub, usb_color);

        // BLE card
        let (ble_text, ble_sub, ble_color) = if s.ble_connected {
            ("接続中", "リアルタイム取得可", COLOR_OK)
        } else if s.ble_paired {
            ("切断", "USB 優先時は切断", COLOR_WARN)
        } else {
            ("未ペアリング", "BT 設定で接続すると取得可", COLOR_MUTED)
        };
        let ble_card = status_card("BLE", ble_text, ble_sub, ble_color);

        // Battery card
        let pct_value = s.battery_percent.unwrap_or(0) as f32;
        let bat_label = match s.battery_percent {
            Some(p) => format!("{p}%"),
            None => "--%".to_string(),
        };
        let bat_color = match s.battery_percent {
            Some(p) if p >= 50 => COLOR_OK,
            Some(p) if p >= 20 => COLOR_WARN,
            Some(_) => COLOR_ERR,
            None => COLOR_MUTED,
        };
        let bat_note = if s.ble_connected {
            "BLE リアルタイム値"
        } else if s.ble_paired && s.battery_percent.is_some() {
            "BLE 最終接続時のキャッシュ値"
        } else {
            "残量データ未取得"
        };
        let updated_line = s
            .battery_updated_at
            .as_deref()
            .map(|t| format!("更新: {t}"))
            .unwrap_or_else(|| "更新: --".to_string());

        let bar = progress_bar(0.0..=100.0, pct_value)
            .girth(10)
            .style(move |_theme: &Theme| progress_bar::Style {
                background: Background::Color(Color::from_rgb(0.10, 0.11, 0.16)),
                bar: Background::Color(bat_color),
                border: Border::default().rounded(5),
            });

        let battery_left_card = card(
            column![
                row![
                    text("バッテリー L（本体）").size(12).color(COLOR_MUTED),
                    space::horizontal(),
                    text(bat_label).size(24).color(bat_color),
                ]
                .align_y(Alignment::Center),
                bar,
                text(bat_note).size(10).color(COLOR_MUTED),
                text(updated_line).size(10).color(COLOR_MUTED),
            ]
            .spacing(6),
        );

        let right_bar = progress_bar(0.0..=100.0, 0.0)
            .girth(10)
            .style(|_theme: &Theme| progress_bar::Style {
                background: Background::Color(Color::from_rgb(0.10, 0.11, 0.16)),
                bar: Background::Color(COLOR_MUTED),
                border: Border::default().rounded(5),
            });

        let battery_right_card = card(
            column![
                row![
                    text("バッテリー R（右）").size(12).color(COLOR_MUTED),
                    space::horizontal(),
                    text("--%").size(24).color(COLOR_MUTED),
                ]
                .align_y(Alignment::Center),
                right_bar,
                text("V1.12 は個別送信未対応").size(10).color(COLOR_MUTED),
                text("0x180F が 1 本のみ").size(10).color(COLOR_MUTED),
            ]
            .spacing(6),
        );

        let battery_row = row![battery_left_card, battery_right_card].spacing(10);

        // Footer
        let mut footer_items = column![
            text("× ボタンでトレイに収納 / 左クリックで表示切替")
                .size(11)
                .color(COLOR_MUTED),
        ]
        .spacing(4);

        if let Some(mac) = &s.ble_mac {
            let dev_name = s.ble_name.as_deref().unwrap_or("Cornix");
            footer_items = footer_items.push(
                text(format!("BLE デバイス: {dev_name} ({mac})"))
                    .size(11)
                    .color(COLOR_MUTED),
            );
        }

        if let Some(err) = &s.probe_error {
            footer_items = footer_items.push(text(format!("エラー: {err}")).size(11).color(COLOR_ERR));
        }

        if let Some(err) = &self.tray_error {
            footer_items =
                footer_items.push(text(format!("トレイエラー: {err}")).size(11).color(COLOR_ERR));
        }

        container(
            column![
                header,
                row![usb_card, ble_card].spacing(10),
                battery_row,
                card(footer_items),
            ]
            .spacing(12),
        )
        .padding(16)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

fn status_card<'a>(
    title: &'a str,
    value: &'a str,
    subtitle: &'a str,
    accent: Color,
) -> Element<'a, Message> {
    card(
        column![
            text(title).size(12).color(COLOR_MUTED),
            text(value).size(18).color(accent),
            text(subtitle).size(11).color(COLOR_MUTED),
        ]
        .spacing(3),
    )
}

fn card<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(12)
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
