//! High-visibility floating Mini UI widget:
//! - Idle: chunky custom vector 8-segment LED active layer digit floating directly over a vivid
//!   2-color liquid battery background (no boxy black bezel behind the digit!):
//!     * Left  (0% outer left  -> 100% center): Electric Cyan (Amber <50%, Crimson <20%)
//!     * Right (0% outer right -> 100% center): Vivid Emerald (Amber <50%, Crimson <20%)
//!   Tiny zero-allocation rising micro-bubbles gently drift inside each filled liquid bar.
//!   The 8th segment (dot) indicates output mode (blue = USB, green = BLE).
//! - Hover: dark scrim reveals L/R %, layer name, expand/close icons, and compact USB/BT0/BT1/BT2 pills.

use iced::mouse;
use iced::widget::canvas::path::Builder;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path};
use iced::widget::{button, column, container, mouse_area, row, space, stack, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

pub const MINI_WIDTH: f32 = 216.0;
pub const MINI_HEIGHT: f32 = 72.0;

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
    pub anim_time: f32,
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
    let bg = Canvas::new(MiniCanvas { state })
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

        let top_row = row![
            text(l_txt).size(10).color(Color::from_rgb(0.45, 0.90, 1.0)),
            space::horizontal(),
            text(layer_txt).size(11).color(Color::from_rgb(0.96, 0.98, 1.0)),
            space::horizontal(),
            text(r_txt).size(10).color(Color::from_rgb(0.42, 0.98, 0.68)),
            mini_icon_btn("⤢", MiniMessage::OpenFull),
            mini_icon_btn("×", MiniMessage::CloseMini),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let usb_active = state.conn_mode == Some(0);
        let bt_row = row![
            pill_btn(
                "USB",
                usb_active,
                state.can_switch,
                MiniMessage::SetOutputUsb,
                Color::from_rgb(0.18, 0.72, 1.0),
            ),
            pill_btn(
                "BT0",
                state.conn_mode == Some(1) && state.active_bt == Some(0),
                state.can_switch,
                MiniMessage::SwitchBt(0),
                Color::from_rgb(0.24, 0.92, 0.56),
            ),
            pill_btn(
                "BT1",
                state.conn_mode == Some(1) && state.active_bt == Some(1),
                state.can_switch,
                MiniMessage::SwitchBt(1),
                Color::from_rgb(0.24, 0.92, 0.56),
            ),
            pill_btn(
                "BT2",
                state.conn_mode == Some(1) && state.active_bt == Some(2),
                state.can_switch,
                MiniMessage::SwitchBt(2),
                Color::from_rgb(0.24, 0.92, 0.56),
            ),
        ]
        .spacing(4)
        .width(Length::Fill);

        container(
            column![top_row, space::vertical(), bt_row]
                .spacing(5)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding([7, 9])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.03, 0.04, 0.08, 0.74))),
            ..Default::default()
        })
        .into()
    } else {
        space().width(Length::Fill).height(Length::Fill).into()
    };

    mouse_area(stack![bg, fg])
        .on_enter(MiniMessage::HoverChanged(true))
        .on_exit(MiniMessage::HoverChanged(false))
        .on_press(MiniMessage::DragStart)
        .into()
}

fn mini_icon_btn<'a>(label: &'a str, msg: MiniMessage) -> Element<'a, MiniMessage> {
    button(text(label).size(10).color(Color::from_rgb(0.88, 0.92, 1.0)))
        .padding([1, 4])
        .on_press(msg)
        .style(|_theme: &Theme, status| {
            let bg = match status {
                button::Status::Hovered | button::Status::Pressed => {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.22)
                }
                _ => Color::TRANSPARENT,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: Color::from_rgb(0.92, 0.95, 1.0),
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
    .padding([5, 0]);

    if enabled {
        b = b.on_press(msg);
    }

    b.style(move |_theme: &Theme, status| {
        let bg = if active {
            accent
        } else {
            match status {
                button::Status::Hovered if enabled => Color::from_rgba(1.0, 1.0, 1.0, 0.24),
                button::Status::Pressed if enabled => Color::from_rgba(1.0, 1.0, 1.0, 0.34),
                _ => Color::from_rgba(1.0, 1.0, 1.0, 0.12),
            }
        };
        let fg = if active {
            Color::from_rgb(0.03, 0.05, 0.08)
        } else if enabled {
            Color::from_rgb(0.95, 0.97, 1.0)
        } else {
            Color::from_rgb(0.52, 0.56, 0.66)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: if active {
                    accent
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.18)
                },
                width: 1.0,
                radius: 5.0.into(),
            },
            ..Default::default()
        }
    })
    .into()
}

struct MiniCanvas {
    state: MiniState,
}

/// Distinct 2-color palette: Left = Electric Cyan, Right = Vivid Emerald.
/// Low battery (<50% amber, <20% crimson) overrides loudly on the affected side.
fn side_colors(pct: Option<u8>, is_left: bool) -> (Color, Color) {
    match pct {
        Some(p) if p < 20 => (
            Color::from_rgb(0.66, 0.10, 0.16),
            Color::from_rgb(1.00, 0.30, 0.38),
        ),
        Some(p) if p < 50 => (
            Color::from_rgb(0.64, 0.40, 0.06),
            Color::from_rgb(1.00, 0.74, 0.20),
        ),
        Some(_) if is_left => (
            Color::from_rgb(0.02, 0.42, 0.62),
            Color::from_rgb(0.06, 0.88, 1.00),
        ),
        Some(_) => (
            Color::from_rgb(0.05, 0.46, 0.29),
            Color::from_rgb(0.24, 1.00, 0.60),
        ),
        None => (
            Color::from_rgba(0.20, 0.23, 0.30, 0.45),
            Color::from_rgba(0.45, 0.50, 0.62, 0.40),
        ),
    }
}

/// Deterministic zero-allocation micro-bubbles rising inside a filled battery bar.
fn draw_bubbles(
    frame: &mut Frame,
    x_start: f32,
    width: f32,
    height: f32,
    t: f32,
    seed: f32,
    pct: u8,
    edge_color: Color,
) {
    if width < 8.0 {
        return;
    }

    // Slightly livelier fizz when battery is low (<20%)
    let speed_boost = if pct < 20 { 1.45 } else { 1.0 };

    // (x_frac, speed, phase, radius, sway_amp)
    const BUBBLES: [(f32, f32, f32, f32, f32); 7] = [
        (0.14, 0.22, 0.08, 2.2, 2.6),
        (0.30, 0.16, 0.42, 3.0, 2.0),
        (0.47, 0.27, 0.71, 1.6, 3.1),
        (0.62, 0.19, 0.23, 2.5, 2.4),
        (0.75, 0.31, 0.85, 1.4, 2.2),
        (0.86, 0.15, 0.56, 2.8, 1.8),
        (0.38, 0.24, 0.94, 1.8, 2.9),
    ];

    for (i, &(x_frac, speed, phase, r, sway)) in BUBBLES.iter().enumerate() {
        let fi = i as f32;
        let progress = (t * speed * speed_boost + phase + seed * 0.17).fract();
        let y = (height - 4.0) - progress * (height - 6.0);
        let base_x = x_start + x_frac * width;
        let dx = (t * (1.2 + fi * 0.18) + phase * 6.283 + seed).sin() * sway;
        let x = (base_x + dx).clamp(x_start + r + 1.0, x_start + width - r - 3.0);

        // Soft fade in at bottom and fade out near top
        let alpha_env = (progress * 5.0).min(1.0) * ((1.0 - progress) * 3.0).min(1.0);
        if alpha_env <= 0.03 {
            continue;
        }

        let body = Path::circle(Point::new(x, y), r);
        frame.fill(
            &body,
            Color::from_rgba(edge_color.r, edge_color.g, edge_color.b, 0.20 * alpha_env),
        );
        frame.stroke(
            &body,
            canvas::Stroke::default()
                .with_color(Color::from_rgba(0.92, 0.99, 1.0, 0.34 * alpha_env))
                .with_width(0.8),
        );
        // Tiny specular highlight dot
        let speck = Path::circle(Point::new(x - r * 0.32, y - r * 0.32), (r * 0.28).max(0.6));
        frame.fill(&speck, Color::from_rgba(1.0, 1.0, 1.0, 0.55 * alpha_env));
    }

    // Subtle drifting shimmer band along the liquid leading edge
    let pulse = 0.5 + 0.5 * (t * 1.6 + seed).sin();
    let shimmer_y = (height - 10.0) * (1.0 - ((t * 0.18 + seed * 0.3).fract()));
    let shimmer = Path::circle(
        Point::new(x_start + width * 0.5, shimmer_y + 5.0),
        10.0 + pulse * 4.0,
    );
    frame.fill(
        &shimmer,
        Color::from_rgba(edge_color.r, edge_color.g, edge_color.b, 0.06),
    );
}

/// 7-segment bitmask: bit0=A(top), bit1=B(tr), bit2=C(br), bit3=D(bot), bit4=E(bl), bit5=F(tl), bit6=G(mid)
fn segment_mask(digit: Option<u8>) -> u8 {
    match digit {
        Some(0) => 0b011_1111,
        Some(1) => 0b000_0110,
        Some(2) => 0b101_1011,
        Some(3) => 0b100_1111,
        Some(4) => 0b110_0110,
        Some(5) => 0b110_1101,
        Some(6) => 0b111_1101,
        Some(7) => 0b000_0111,
        Some(8) => 0b111_1111,
        Some(9) => 0b110_1111,
        _ => 0b100_0000, // '-'
    }
}

fn hex_h_seg(cx: f32, cy: f32, len: f32, thick: f32, slant: f32) -> Path {
    let hw = len * 0.5;
    let ht = thick * 0.5;
    let cap = ht * 0.92;
    let mut b = Builder::new();
    let p = |x: f32, y: f32| Point::new(cx + x - (y * slant), cy + y);
    b.move_to(p(-hw, 0.0));
    b.line_to(p(-hw + cap, -ht));
    b.line_to(p(hw - cap, -ht));
    b.line_to(p(hw, 0.0));
    b.line_to(p(hw - cap, ht));
    b.line_to(p(-hw + cap, ht));
    b.close();
    b.build()
}

fn hex_v_seg(cx: f32, cy: f32, len: f32, thick: f32, slant: f32, dy_base: f32) -> Path {
    let hl = len * 0.5;
    let ht = thick * 0.5;
    let cap = ht * 0.92;
    let mut b = Builder::new();
    let p = |x: f32, y: f32| Point::new(cx + x - ((dy_base + y) * slant), cy + y);
    b.move_to(p(0.0, -hl));
    b.line_to(p(ht, -hl + cap));
    b.line_to(p(ht, hl - cap));
    b.line_to(p(0.0, hl));
    b.line_to(p(-ht, hl - cap));
    b.line_to(p(-ht, -hl + cap));
    b.close();
    b.build()
}

fn draw_8seg_digit(
    frame: &mut Frame,
    center: Point,
    height: f32,
    digit: Option<u8>,
    halo_color: Color,
    dp_color: Option<Color>,
) {
    let slant = 0.11_f32;
    let w = height * 0.54;
    let half_w = w * 0.5;
    let half_h = height * 0.5;
    let thick = (height * 0.15).max(5.0);
    let gap = 1.6_f32;
    let h_len = w - thick * 0.9 - gap;
    let v_len = half_h - thick * 0.5 - gap * 1.1;

    let ox = center.x - 4.0;
    let oy = center.y;

    let segs_at = |dx: f32, dy: f32| {
        [
            hex_h_seg(ox + dx + half_h * slant, oy + dy - half_h, h_len, thick, slant),
            hex_v_seg(ox + dx + half_w, oy + dy - half_h * 0.5, v_len, thick, slant, -half_h * 0.5),
            hex_v_seg(ox + dx + half_w, oy + dy + half_h * 0.5, v_len, thick, slant, half_h * 0.5),
            hex_h_seg(ox + dx - half_h * slant, oy + dy + half_h, h_len, thick, slant),
            hex_v_seg(ox + dx - half_w, oy + dy + half_h * 0.5, v_len, thick, slant, half_h * 0.5),
            hex_v_seg(ox + dx - half_w, oy + dy - half_h * 0.5, v_len, thick, slant, -half_h * 0.5),
            hex_h_seg(ox + dx, oy + dy, h_len, thick, slant),
        ]
    };

    let segs = segs_at(0.0, 0.0);
    let shadow_segs = segs_at(1.8, 2.0);
    let mask = segment_mask(digit);

    // Subtle unlit ghost segments (floating straight on the liquid, zero box!)
    let ghost = Color::from_rgba(0.0, 0.0, 0.0, 0.14);
    for (i, path) in segs.iter().enumerate() {
        if (mask & (1 << i)) == 0 {
            frame.fill(path, ghost);
        }
    }

    // Crisp drop shadow + dark outline so the white LED floats cleanly over bright Cyan/Emerald
    for (i, spath) in shadow_segs.iter().enumerate() {
        if (mask & (1 << i)) != 0 {
            frame.fill(spath, Color::from_rgba(0.0, 0.0, 0.0, 0.42));
        }
    }
    let halo = Color::from_rgba(halo_color.r, halo_color.g, halo_color.b, 0.55);
    let core = Color::from_rgb(0.99, 1.0, 1.0);
    for (i, path) in segs.iter().enumerate() {
        if (mask & (1 << i)) != 0 {
            frame.stroke(
                path,
                canvas::Stroke::default()
                    .with_color(Color::from_rgba(0.0, 0.0, 0.0, 0.45))
                    .with_width(3.6),
            );
            frame.stroke(
                path,
                canvas::Stroke::default()
                    .with_color(halo)
                    .with_width(2.0),
            );
            frame.fill(path, core);
        }
    }

    // 8th segment: decimal status dot (blue = USB, green = BLE)
    let dot_center = Point::new(ox + half_w + 11.5, oy + half_h - thick * 0.35);
    let dot_r = (thick * 0.52).max(3.2);
    let dot_shadow = Path::circle(Point::new(dot_center.x + 1.2, dot_center.y + 1.4), dot_r);
    let dot_path = Path::circle(dot_center, dot_r);
    if let Some(dc) = dp_color {
        frame.fill(&dot_shadow, Color::from_rgba(0.0, 0.0, 0.0, 0.40));
        frame.stroke(
            &dot_path,
            canvas::Stroke::default()
                .with_color(Color::from_rgba(dc.r, dc.g, dc.b, 0.55))
                .with_width(3.2),
        );
        frame.fill(&dot_path, dc);
    } else {
        frame.fill(&dot_path, ghost);
    }
}

impl canvas::Program<MiniMessage> for MiniCanvas {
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
        let s = &self.state;

        // Deep obsidian empty track for razor-sharp contrast
        frame.fill_rectangle(Point::ORIGIN, Size::new(w, h), Color::from_rgb(0.03, 0.04, 0.07));

        // Left battery (Electric Cyan): 0% outer left -> 100% center
        let (l_fill, l_edge) = side_colors(s.left_pct, true);
        if let Some(p) = s.left_pct {
            let ratio = (p.min(100) as f32) / 100.0;
            let fw = mid * ratio;
            if fw > 0.5 {
                frame.fill_rectangle(Point::ORIGIN, Size::new(fw, h), l_fill);
                draw_bubbles(&mut frame, 0.0, fw, h, s.anim_time, 1.3, p, l_edge);
                frame.fill_rectangle(Point::ORIGIN, Size::new(fw, 3.0), l_edge);
                frame.fill_rectangle(Point::new(0.0, h - 3.0), Size::new(fw, 3.0), l_edge);
                let edge_x = (fw - 2.5).max(0.0);
                frame.fill_rectangle(Point::new(edge_x, 0.0), Size::new(2.5, h), l_edge);
            }
        }

        // Right battery (Vivid Emerald): 0% outer right -> 100% center
        let (r_fill, r_edge) = side_colors(s.right_pct, false);
        if let Some(p) = s.right_pct {
            let ratio = (p.min(100) as f32) / 100.0;
            let fw = mid * ratio;
            if fw > 0.5 {
                let start_x = w - fw;
                frame.fill_rectangle(Point::new(start_x, 0.0), Size::new(fw, h), r_fill);
                draw_bubbles(&mut frame, start_x, fw, h, s.anim_time, 4.7, p, r_edge);
                frame.fill_rectangle(Point::new(start_x, 0.0), Size::new(fw, 3.0), r_edge);
                frame.fill_rectangle(Point::new(start_x, h - 3.0), Size::new(fw, 3.0), r_edge);
                frame.fill_rectangle(Point::new(start_x, 0.0), Size::new(2.5, h), r_edge);
            }
        }

        // Subtle 25/50/75% grid ticks along bottom edge
        for frac in [0.25_f32, 0.5, 0.75] {
            for tx in [mid * frac, w - mid * frac] {
                let tick_h = if (frac - 0.5).abs() < 0.01 { 7.0 } else { 4.0 };
                frame.fill_rectangle(
                    Point::new(tx - 0.5, h - tick_h),
                    Size::new(1.0, tick_h),
                    Color::from_rgba(1.0, 1.0, 1.0, 0.30),
                );
            }
        }

        // Crisp center 100% target seam
        frame.fill_rectangle(
            Point::new(mid - 0.75, 0.0),
            Size::new(1.5, h),
            Color::from_rgba(1.0, 1.0, 1.0, 0.36),
        );

        // Floating 8-segment LED layer digit (no black bezel!)
        if !s.hovered {
            let dp_color = match s.conn_mode {
                Some(0) => Some(Color::from_rgb(0.20, 0.85, 1.0)),  // USB = Cyan-blue
                Some(1) => Some(Color::from_rgb(0.24, 1.00, 0.58)), // BLE = Emerald
                _ => None,
            };
            draw_8seg_digit(
                &mut frame,
                Point::new(mid, h * 0.5),
                46.0,
                s.active_layer,
                s.layer_accent,
                dp_color,
            );
        }

        // High-visibility 2px outer frame
        let border_color = if s.hovered {
            Color::from_rgb(0.95, 0.97, 1.0)
        } else {
            Color::from_rgba(s.layer_accent.r, s.layer_accent.g, s.layer_accent.b, 0.85)
        };
        let rect = Path::rectangle(Point::new(1.0, 1.0), Size::new(w - 2.0, h - 2.0));
        frame.stroke(
            &rect,
            canvas::Stroke::default()
                .with_color(border_color)
                .with_width(2.0),
        );

        vec![frame.into_geometry()]
    }
}
