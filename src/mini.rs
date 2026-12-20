//! Ultra-compact floating Mini UI widget:
//! - Idle: ONLY the active layer digit over a symmetrical dual L/R battery background
//!   (0% = outer left/right edges, 100% = meets at the exact center).
//! - Hover: reveals L/R %, layer name, compact USB / BT0 / BT1 / BT2 buttons (no nicknames),
//!   and tiny expand/close icons.

use iced::mouse;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path};
use iced::widget::{button, column, container, mouse_area, row, space, stack, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

pub const MINI_WIDTH: f32 = 204.0;
pub const MINI_HEIGHT: f32 = 66.0;

#[derive(Debug, Clone, Copy)]
pub struct MiniState {
    pub active_layer: Option<u8>,
    pub left_pct: Option<u8>,
    pub right_pct: Option<u8>,
    pub conn_mode: Option<u8>,
    pub active_bt: Option<u8>,
    pub can_switch: bool,
    pub layer_accent: Color,
    pub hovered: bool,
}

#[derive(Debug, Clone)]
pub enum MiniMessage {
    HoverChanged(bool),
    DragStart,
    SetOutputUsb,
    SwitchBt(u8),
    OpenFull,
    CloseMini,
}

pub fn view<'a>(state: MiniState, layer_name: String) -> Element<'a, MiniMessage> {
    let bg = Canvas::new(BatteryBg {
        left_pct: state.left_pct,
        right_pct: state.right_pct,
        hovered: state.hovered,
        accent: state.layer_accent,
    })
    .width(Length::Fill)
    .height(Length::Fill);

    let fg: Element<'a, MiniMessage> = if state.hovered {
        let l_txt = state
            .left_pct
            .map(|p| format!("L {p}%"))
            .unwrap_or_else(|| "L --%".to_string());
        let r_txt = state
            .right_pct
            .map(|p| format!("R {p}%"))
            .unwrap_or_else(|| "R --%".to_string());
        let layer_txt = match state.active_layer {
            Some(_) => layer_name,
            None => "--".to_string(),
        };

        let expand_btn = mini_icon_btn("⤢", MiniMessage::OpenFull);
        let close_btn = mini_icon_btn("×", MiniMessage::CloseMini);

        let top_row = row![
            text(l_txt).size(10).color(Color::from_rgb(0.84, 0.88, 0.96)),
            space::horizontal(),
            text(layer_txt).size(11).color(state.layer_accent),
            space::horizontal(),
            text(r_txt).size(10).color(Color::from_rgb(0.84, 0.88, 0.96)),
            expand_btn,
            close_btn,
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let usb_active = state.conn_mode == Some(0);
        let bt_row = row![
            pill_btn("USB", usb_active, state.can_switch, MiniMessage::SetOutputUsb, Color::from_rgb(0.42, 0.64, 1.0)),
            pill_btn(
                "BT0",
                state.conn_mode == Some(1) && state.active_bt == Some(0),
                state.can_switch,
                MiniMessage::SwitchBt(0),
                Color::from_rgb(0.28, 0.84, 0.56),
            ),
            pill_btn(
                "BT1",
                state.conn_mode == Some(1) && state.active_bt == Some(1),
                state.can_switch,
                MiniMessage::SwitchBt(1),
                Color::from_rgb(0.28, 0.84, 0.56),
            ),
            pill_btn(
                "BT2",
                state.conn_mode == Some(1) && state.active_bt == Some(2),
                state.can_switch,
                MiniMessage::SwitchBt(2),
                Color::from_rgb(0.28, 0.84, 0.56),
            ),
        ]
        .spacing(4)
        .width(Length::Fill);

        container(
            column![top_row, space::vertical(), bt_row]
                .spacing(4)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding([6, 8])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.05, 0.06, 0.10, 0.52))),
            ..Default::default()
        })
        .into()
    } else {
        let digit = state
            .active_layer
            .map(|l| format!("{l}"))
            .unwrap_or_else(|| "-".to_string());
        container(text(digit).size(36).color(Color::from_rgb(0.96, 0.98, 1.0)))
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    let content = stack![bg, fg];

    mouse_area(content)
        .on_enter(MiniMessage::HoverChanged(true))
        .on_exit(MiniMessage::HoverChanged(false))
        .on_press(MiniMessage::DragStart)
        .into()
}

fn mini_icon_btn<'a>(label: &'a str, msg: MiniMessage) -> Element<'a, MiniMessage> {
    button(text(label).size(10).color(Color::from_rgb(0.82, 0.86, 0.95)))
        .padding([1, 4])
        .on_press(msg)
        .style(|_theme: &Theme, status| {
            let bg = match status {
                button::Status::Hovered | button::Status::Pressed => {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.16)
                }
                _ => Color::TRANSPARENT,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: Color::from_rgb(0.86, 0.90, 0.98),
                border: Border::default().rounded(4),
                ..Default::default()
            }
        })
        .into()
}

fn pill_btn<'a>(
    label: &'a str,
    active: bool,
    enabled: bool,
    msg: MiniMessage,
    accent: Color,
) -> Element<'a, MiniMessage> {
    let mut b = button(
        container(text(label).size(10))
            .center_x(Length::Fill)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([4, 0]);

    if enabled {
        b = b.on_press(msg);
    }

    b.style(move |_theme: &Theme, status| {
        let bg = if active {
            accent
        } else {
            match status {
                button::Status::Hovered if enabled => Color::from_rgba(1.0, 1.0, 1.0, 0.22),
                button::Status::Pressed if enabled => Color::from_rgba(1.0, 1.0, 1.0, 0.30),
                _ => Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            }
        };
        let fg = if active {
            Color::from_rgb(0.06, 0.08, 0.12)
        } else if enabled {
            Color::from_rgb(0.92, 0.95, 1.0)
        } else {
            Color::from_rgb(0.55, 0.59, 0.68)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: if active {
                    accent
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.12)
                },
                width: 1.0,
                radius: 5.0.into(),
            },
            ..Default::default()
        }
    })
    .into()
}

struct BatteryBg {
    left_pct: Option<u8>,
    right_pct: Option<u8>,
    hovered: bool,
    accent: Color,
}

fn battery_fill_color(pct: Option<u8>) -> Color {
    match pct {
        Some(p) if p >= 50 => Color::from_rgba(0.14, 0.52, 0.38, 0.85),
        Some(p) if p >= 20 => Color::from_rgba(0.68, 0.46, 0.12, 0.88),
        Some(_) => Color::from_rgba(0.70, 0.20, 0.26, 0.92),
        None => Color::from_rgba(0.24, 0.27, 0.34, 0.35),
    }
}

fn battery_edge_color(pct: Option<u8>) -> Color {
    match pct {
        Some(p) if p >= 50 => Color::from_rgba(0.32, 0.90, 0.64, 0.85),
        Some(p) if p >= 20 => Color::from_rgba(0.98, 0.76, 0.30, 0.90),
        Some(_) => Color::from_rgba(0.98, 0.44, 0.50, 0.95),
        None => Color::TRANSPARENT,
    }
}

impl canvas::Program<MiniMessage> for BatteryBg {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        let mid = w * 0.5;

        // Deep base background
        frame.fill_rectangle(
            Point::ORIGIN,
            Size::new(w, h),
            Color::from_rgb(0.08, 0.09, 0.13),
        );

        // Left battery: grows from outer left edge (x=0) toward center (x=mid)
        if let Some(p) = self.left_pct {
            let ratio = (p.min(100) as f32) / 100.0;
            let fw = mid * ratio;
            if fw > 0.5 {
                frame.fill_rectangle(Point::ORIGIN, Size::new(fw, h), battery_fill_color(Some(p)));
                let edge_x = (fw - 1.5).max(0.0);
                frame.fill_rectangle(
                    Point::new(edge_x, 0.0),
                    Size::new(1.5, h),
                    battery_edge_color(Some(p)),
                );
            }
        }

        // Right battery: grows from outer right edge (x=w) toward center (x=mid)
        if let Some(p) = self.right_pct {
            let ratio = (p.min(100) as f32) / 100.0;
            let fw = mid * ratio;
            if fw > 0.5 {
                let start_x = w - fw;
                frame.fill_rectangle(
                    Point::new(start_x, 0.0),
                    Size::new(fw, h),
                    battery_fill_color(Some(p)),
                );
                frame.fill_rectangle(
                    Point::new(start_x, 0.0),
                    Size::new(1.5, h),
                    battery_edge_color(Some(p)),
                );
            }
        }

        // Subtle center target seam (100% meeting line)
        frame.fill_rectangle(
            Point::new(mid - 0.5, 0.0),
            Size::new(1.0, h),
            Color::from_rgba(1.0, 1.0, 1.0, 0.16),
        );

        // Delicate 50% ticks along the bottom edge on each side
        for tx in [mid * 0.5, mid * 1.5] {
            frame.fill_rectangle(
                Point::new(tx - 0.5, h - 4.0),
                Size::new(1.0, 4.0),
                Color::from_rgba(1.0, 1.0, 1.0, 0.18),
            );
        }

        // Subtle outer border tinted by layer accent when hovered
        let border_color = if self.hovered {
            Color::from_rgba(self.accent.r, self.accent.g, self.accent.b, 0.65)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.14)
        };
        let rect = Path::rectangle(Point::new(0.5, 0.5), Size::new(w - 1.0, h - 1.0));
        frame.stroke(
            &rect,
            canvas::Stroke::default()
                .with_color(border_color)
                .with_width(1.0),
        );

        vec![frame.into_geometry()]
    }
}
