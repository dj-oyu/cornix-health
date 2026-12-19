#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cornix;

use cornix::CornixStatus;
use iced::time::{self, Duration};
use iced::widget::{button, column, container, progress_bar, row, space, text};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, Size, Subscription, Theme};

const POLL_INTERVAL_SECS: u64 = 3;

const COLOR_OK: Color = Color::from_rgb(0.28, 0.84, 0.56);
const COLOR_WARN: Color = Color::from_rgb(0.95, 0.72, 0.28);
const COLOR_ERR: Color = Color::from_rgb(0.96, 0.42, 0.48);
const COLOR_MUTED: Color = Color::from_rgb(0.58, 0.63, 0.74);
const COLOR_CARD_BG: Color = Color::from_rgb(0.14, 0.16, 0.22);
const COLOR_CARD_BORDER: Color = Color::from_rgb(0.22, 0.25, 0.34);

fn main() -> iced::Result {
    // CLI inspection mode: `cornix-health --dump` prints current status and exits.
    if std::env::args().any(|a| a == "--dump") {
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

    iced::application(App::new, App::update, App::view)
        .title("Cornix Health")
        .theme(Theme::TokyoNight)
        .default_font(Font::with_name("Yu Gothic UI"))
        .window_size(Size::new(400.0, 320.0))
        .subscription(App::subscription)
        .run()
}

struct App {
    status: CornixStatus,
}

#[derive(Debug, Clone, Copy)]
enum Message {
    Refresh,
}

impl App {
    fn new() -> Self {
        Self {
            status: cornix::read_status(),
        }
    }

    fn update(&mut self, message: Message) {
        match message {
            Message::Refresh => {
                self.status = cornix::read_status();
            }
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        time::every(Duration::from_secs(POLL_INTERVAL_SECS)).map(|_| Message::Refresh)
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

        let battery_card = card(
            column![
                row![
                    text("バッテリー").size(12).color(COLOR_MUTED),
                    space::horizontal(),
                    text(bat_label).size(26).color(bat_color),
                ]
                .align_y(Alignment::Center),
                bar,
                row![
                    text(bat_note).size(11).color(COLOR_MUTED),
                    space::horizontal(),
                    text(updated_line).size(11).color(COLOR_MUTED),
                ],
            ]
            .spacing(8),
        );

        // Footer (Layer note + MAC / error)
        let mut footer_items = column![
            text("現在レイヤー: 未対応（純正 V1.12 は PC 通知なし）")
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

        container(
            column![
                header,
                row![usb_card, ble_card].spacing(10),
                battery_card,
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
