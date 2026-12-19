//! System tray icon & context menu wrapper built on `tray-icon`.

use crate::cornix::CornixStatus;
use crate::hid::TelemetrySnapshot;
use crate::icon;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleWindow,
    Refresh,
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
    id_refresh: MenuId,
    id_quit: MenuId,
    last_tone: IconTone,
    last_tooltip: String,
}

impl TrayController {
    pub fn new(status: &CornixStatus, telemetry: Option<&TelemetrySnapshot>) -> Result<Self, String> {
        let menu = Menu::new();
        let item_toggle = MenuItem::new("表示 / 隠す", true, None);
        let item_refresh = MenuItem::new("今すぐ更新", true, None);
        let item_quit = MenuItem::new("終了", true, None);

        let id_toggle = item_toggle.id().clone();
        let id_refresh = item_refresh.id().clone();
        let id_quit = item_quit.id().clone();

        menu.append(&item_toggle).map_err(|e| e.to_string())?;
        menu.append(&item_refresh).map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;
        menu.append(&item_quit).map_err(|e| e.to_string())?;

        let tone = pick_tone(status, telemetry);
        let icon = build_icon(tone)?;
        let tooltip = build_tooltip(status, telemetry);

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
            id_refresh,
            id_quit,
            last_tone: tone,
            last_tooltip: tooltip,
        })
    }

    pub fn update(&mut self, status: &CornixStatus, telemetry: Option<&TelemetrySnapshot>) {
        let tone = pick_tone(status, telemetry);
        if tone != self.last_tone {
            if let Ok(icon) = build_icon(tone) {
                let _ = self.tray.set_icon(Some(icon));
                self.last_tone = tone;
            }
        }

        let tooltip = build_tooltip(status, telemetry);
        if tooltip != self.last_tooltip {
            let _ = self.tray.set_tooltip(Some(&tooltip));
            self.last_tooltip = tooltip;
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
            } else if event.id == self.id_refresh {
                actions.push(TrayAction::Refresh);
            } else if event.id == self.id_quit {
                actions.push(TrayAction::Quit);
            }
        }

        actions
    }
}

fn pick_tone(status: &CornixStatus, telemetry: Option<&TelemetrySnapshot>) -> IconTone {
    if !status.usb_connected && !status.ble_connected && telemetry.is_none() {
        return IconTone::Disconnected;
    }

    let low = match telemetry {
        Some(t) => {
            t.left_bat_pct.map(|p| p < 20).unwrap_or(false)
                || t.right_bat_pct.map(|p| p < 20).unwrap_or(false)
        }
        None => status.battery_percent.map(|p| p < 20).unwrap_or(false),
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

fn build_tooltip(status: &CornixStatus, telemetry: Option<&TelemetrySnapshot>) -> String {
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
        let layer = crate::layer_label(t.active_layer);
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
