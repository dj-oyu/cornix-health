//! System tray icon & context menu wrapper built on `tray-icon`.

use crate::cornix::CornixStatus;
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
    pub fn new(status: &CornixStatus) -> Result<Self, String> {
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

        let tone = pick_tone(status);
        let icon = build_icon(tone)?;
        let tooltip = build_tooltip(status);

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

    pub fn update(&mut self, status: &CornixStatus) {
        let tone = pick_tone(status);
        if tone != self.last_tone {
            if let Ok(icon) = build_icon(tone) {
                let _ = self.tray.set_icon(Some(icon));
                self.last_tone = tone;
            }
        }

        let tooltip = build_tooltip(status);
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

fn pick_tone(status: &CornixStatus) -> IconTone {
    if !status.usb_connected && !status.ble_connected {
        return IconTone::Disconnected;
    }
    if let Some(pct) = status.battery_percent {
        if pct < 20 {
            return IconTone::LowBattery;
        }
    }
    if status.ble_connected {
        IconTone::BleLive
    } else {
        IconTone::UsbOnly
    }
}

fn build_tooltip(status: &CornixStatus) -> String {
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

/// Generates a crisp 32x32 RGBA rounded keyboard-badge icon in memory.
fn build_icon(tone: IconTone) -> Result<Icon, String> {
    const SIZE: u32 = 32;
    let (r, g, b) = match tone {
        IconTone::BleLive => (71, 214, 143),      // Green
        IconTone::UsbOnly => (106, 163, 255),     // Blue
        IconTone::LowBattery => (245, 185, 66),   // Amber
        IconTone::Disconnected => (143, 152, 173), // Muted gray
    };
    let (bg_r, bg_g, bg_b) = (26u8, 30u8, 42u8);

    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    let center = (SIZE as f32 - 1.0) / 2.0;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * SIZE + x) * 4) as usize;

            if dist <= 14.2 {
                // Dark badge body with colored outer ring and inner dot
                if dist >= 10.6 {
                    rgba[idx] = r;
                    rgba[idx + 1] = g;
                    rgba[idx + 2] = b;
                    rgba[idx + 3] = 255;
                } else if dist <= 5.5 {
                    rgba[idx] = r;
                    rgba[idx + 1] = g;
                    rgba[idx + 2] = b;
                    rgba[idx + 3] = 255;
                } else {
                    rgba[idx] = bg_r;
                    rgba[idx + 1] = bg_g;
                    rgba[idx + 2] = bg_b;
                    rgba[idx + 3] = 255;
                }
            } else if dist <= 15.2 {
                // Soft anti-aliased edge
                let alpha = ((15.2 - dist) * 255.0).clamp(0.0, 255.0) as u8;
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = alpha;
            }
        }
    }

    Icon::from_rgba(rgba, SIZE, SIZE).map_err(|e| e.to_string())
}
