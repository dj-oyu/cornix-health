//! System tray icon & context menu wrapper built on `tray-icon`.

use crate::config::{AppConfig, BT_SLOTS};
use crate::cornix::CornixStatus;
use crate::hid::TelemetrySnapshot;
use crate::icon;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleWindow,
    ToggleMini,
    Refresh,
    SetOutputUsb,
    SwitchBtProfile(u8),
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconTone {
    BleLive,
    UsbOnly,
    LowBattery,
    Disconnected,
}

pub struct TrayController {
    tray: TrayIcon,
    id_toggle: MenuId,
    id_mini: MenuId,
    id_refresh: MenuId,
    item_usb: CheckMenuItem,
    id_usb: MenuId,
    items_bt: [CheckMenuItem; BT_SLOTS],
    ids_bt: [MenuId; BT_SLOTS],
    id_quit: MenuId,
    last_tone: IconTone,
    last_tooltip: String,
    last_bt_labels: [String; BT_SLOTS],
    last_usb_checked: bool,
    last_bt_checked: [bool; BT_SLOTS],
}

impl TrayController {
    pub fn new(
        status: &CornixStatus,
        telemetry: Option<&TelemetrySnapshot>,
        config: &AppConfig,
    ) -> Result<Self, String> {
        let menu = Menu::new();
        let item_toggle = MenuItem::new("メイン表示 / 隠す", true, None);
        let item_mini = MenuItem::new("ミニ UI 表示 / 隠す", true, None);
        let item_refresh = MenuItem::new("今すぐ更新", true, None);

        let usb_checked = telemetry.map(|t| t.conn_mode == 0).unwrap_or(false);
        let item_usb = CheckMenuItem::new("出力: USB 優先", true, usb_checked, None);

        let bt_labels: [String; BT_SLOTS] = std::array::from_fn(|i| format_bt_item(i, &config.bt_names[i]));
        let bt_checked: [bool; BT_SLOTS] = std::array::from_fn(|i| {
            telemetry
                .map(|t| t.conn_mode == 1 && t.active_ble_profile == i as u8)
                .unwrap_or(false)
        });
        let items_bt: [CheckMenuItem; BT_SLOTS] =
            std::array::from_fn(|i| CheckMenuItem::new(&bt_labels[i], true, bt_checked[i], None));
        let ids_bt: [MenuId; BT_SLOTS] = std::array::from_fn(|i| items_bt[i].id().clone());

        let item_quit = MenuItem::new("終了", true, None);

        let id_toggle = item_toggle.id().clone();
        let id_mini = item_mini.id().clone();
        let id_refresh = item_refresh.id().clone();
        let id_usb = item_usb.id().clone();
        let id_quit = item_quit.id().clone();

        menu.append(&item_toggle).map_err(|e| e.to_string())?;
        menu.append(&item_mini).map_err(|e| e.to_string())?;
        menu.append(&item_refresh).map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;
        menu.append(&item_usb).map_err(|e| e.to_string())?;
        for bt_item in &items_bt {
            menu.append(bt_item).map_err(|e| e.to_string())?;
        }
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;
        menu.append(&item_quit).map_err(|e| e.to_string())?;

        let tone = pick_tone(status, telemetry, config.low_battery_threshold);
        let icon = build_icon(tone)?;
        let tooltip = build_tooltip(status, telemetry, config);

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(&tooltip)
            .with_icon(icon)
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| e.to_string())?;

        Ok(Self {
            tray,
            id_toggle,
            id_mini,
            id_refresh,
            item_usb,
            id_usb,
            items_bt,
            ids_bt,
            id_quit,
            last_tone: tone,
            last_tooltip: tooltip,
            last_bt_labels: bt_labels,
            last_usb_checked: usb_checked,
            last_bt_checked: bt_checked,
        })
    }

    pub fn update(
        &mut self,
        status: &CornixStatus,
        telemetry: Option<&TelemetrySnapshot>,
        config: &AppConfig,
    ) {
        let tone = pick_tone(status, telemetry, config.low_battery_threshold);
        if tone != self.last_tone {
            if let Ok(icon) = build_icon(tone) {
                let _ = self.tray.set_icon(Some(icon));
                self.last_tone = tone;
            }
        }

        let tooltip = build_tooltip(status, telemetry, config);
        if tooltip != self.last_tooltip {
            let _ = self.tray.set_tooltip(Some(&tooltip));
            self.last_tooltip = tooltip;
        }

        let usb_checked = telemetry.map(|t| t.conn_mode == 0).unwrap_or(false);
        if usb_checked != self.last_usb_checked {
            self.item_usb.set_checked(usb_checked);
            self.last_usb_checked = usb_checked;
        }

        for i in 0..BT_SLOTS {
            let label = format_bt_item(i, &config.bt_names[i]);
            if label != self.last_bt_labels[i] {
                self.items_bt[i].set_text(&label);
                self.last_bt_labels[i] = label;
            }
            let checked = telemetry
                .map(|t| t.conn_mode == 1 && t.active_ble_profile == i as u8)
                .unwrap_or(false);
            if checked != self.last_bt_checked[i] {
                self.items_bt[i].set_checked(checked);
                self.last_bt_checked[i] = checked;
            }
        }
    }

    pub fn poll_actions(&self) -> Vec<TrayAction> {
        let mut actions = Vec::new();

        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                actions.push(TrayAction::ToggleWindow);
            }
        }

        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if event.id == self.id_toggle {
                actions.push(TrayAction::ToggleWindow);
            } else if event.id == self.id_mini {
                actions.push(TrayAction::ToggleMini);
            } else if event.id == self.id_refresh {
                actions.push(TrayAction::Refresh);
            } else if event.id == self.id_usb {
                actions.push(TrayAction::SetOutputUsb);
            } else if let Some(idx) = self.ids_bt.iter().position(|id| *id == event.id) {
                actions.push(TrayAction::SwitchBtProfile(idx as u8));
            } else if event.id == self.id_quit {
                actions.push(TrayAction::Quit);
            }
        }

        actions
    }
}

fn format_bt_item(idx: usize, name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        format!("BT{idx}")
    } else {
        format!("BT{idx}: {trimmed}")
    }
}

fn pick_tone(
    status: &CornixStatus,
    telemetry: Option<&TelemetrySnapshot>,
    threshold: u8,
) -> IconTone {
    if !status.usb_connected && !status.ble_connected && telemetry.is_none() {
        return IconTone::Disconnected;
    }

    let low = match telemetry {
        Some(t) => {
            t.left_bat_pct.map(|p| p <= threshold).unwrap_or(false)
                || t.right_bat_pct.map(|p| p <= threshold).unwrap_or(false)
        }
        None => status.battery_percent.map(|p| p <= threshold).unwrap_or(false),
    };
    if low {
        return IconTone::LowBattery;
    }

    if let Some(t) = telemetry {
        if t.conn_mode == 1 && t.ble_host_connected {
            IconTone::BleLive
        } else {
            IconTone::UsbOnly
        }
    } else if status.ble_connected {
        IconTone::BleLive
    } else {
        IconTone::UsbOnly
    }
}

fn build_tooltip(
    status: &CornixStatus,
    telemetry: Option<&TelemetrySnapshot>,
    config: &AppConfig,
) -> String {
    if let Some(t) = telemetry {
        let l = t
            .left_bat_pct
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "--%".to_string());
        let r = t
            .right_bat_pct
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "--%".to_string());
        let mode = if t.conn_mode == 0 {
            "USB".to_string()
        } else {
            format!("BT{}", t.active_ble_profile)
        };
        let layer = config.layer_display_name(t.active_layer);
        return format!("Cornix Health\nL: {l} / R: {r}\n{layer} | {mode}");
    }

    let usb = if status.usb_connected { "接続中" } else { "切断" };
    let ble = if status.ble_connected {
        "接続中"
    } else if status.ble_paired {
        "切断"
    } else {
        "未ペアリング"
    };
    let bat = match (status.battery_percent, status.ble_connected) {
        (Some(p), true) => format!("{p}%"),
        (Some(p), false) => format!("{p}% (キャッシュ)"),
        (None, _) => "--%".to_string(),
    };
    format!("Cornix Health\nUSB: {usb} / BLE: {ble}\nバッテリー: {bat}")
}

fn build_icon(tone: IconTone) -> Result<Icon, String> {
    const SIZE: u32 = 32;
    let accent = match tone {
        IconTone::BleLive => icon::ACCENT_BLE,
        IconTone::UsbOnly => icon::ACCENT_USB,
        IconTone::LowBattery => icon::ACCENT_LOW,
        IconTone::Disconnected => icon::ACCENT_OFF,
    };
    let rgba = icon::render_rgba(SIZE, accent);
    Icon::from_rgba(rgba, SIZE, SIZE).map_err(|e| e.to_string())
}
