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
    /// Live Tap Dance (Morse) state: 0=idle, 1=Pressed, 2=Holding, 3=Released, 4=Executed
    pub morse_state: u8,
    pub morse_pattern: u16,
    /// 0.0..=1.0 countdown progress while Pressed/Released
    pub morse_progress: f32,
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

/// Append an 8-sided circle approximation directly into a batched Builder (zero bezier tessellation).
#[inline]
fn push_oct_dot(b: &mut Builder, cx: f32, cy: f32, r: f32) {
    // cos/sin(45 deg) = 0.70710677
    let d = r * 0.707_106_77;
    b.move_to(Point::new(cx + r, cy));
    b.line_to(Point::new(cx + d, cy + d));
    b.line_to(Point::new(cx, cy + r));
    b.line_to(Point::new(cx - d, cy + d));
    b.line_to(Point::new(cx - r, cy));
    b.line_to(Point::new(cx - d, cy - d));
    b.line_to(Point::new(cx, cy - r));
    b.line_to(Point::new(cx + d, cy - d));
    b.close();
}

/// Append a horizontal hexagonal LED segment into a batched Builder.
#[inline]
fn push_hex_h(b: &mut Builder, cx: f32, cy: f32, len: f32, thick: f32, slant: f32) {
    let hw = len * 0.5;
    let ht = thick * 0.5;
    let cap = ht * 0.92;
    let p = |x: f32, y: f32| Point::new(cx + x - (y * slant), cy + y);
    b.move_to(p(-hw, 0.0));
    b.line_to(p(-hw + cap, -ht));
    b.line_to(p(hw - cap, -ht));
    b.line_to(p(hw, 0.0));
    b.line_to(p(hw - cap, ht));
    b.line_to(p(-hw + cap, ht));
    b.close();
}

/// Append a vertical hexagonal LED segment into a batched Builder.
#[inline]
fn push_hex_v(b: &mut Builder, cx: f32, cy: f32, len: f32, thick: f32, slant: f32, dy_base: f32) {
    let hl = len * 0.5;
    let ht = thick * 0.5;
    let cap = ht * 0.92;
    let p = |x: f32, y: f32| Point::new(cx + x - ((dy_base + y) * slant), cy + y);
    b.move_to(p(0.0, -hl));
    b.line_to(p(ht, -hl + cap));
    b.line_to(p(ht, hl - cap));
    b.line_to(p(0.0, hl));
    b.line_to(p(-ht, hl - cap));
    b.line_to(p(-ht, -hl + cap));
    b.close();
}

/// Batched Lichtenstein Ben-Day halftone dot field where "bubbles" are purely emergent motion.
/// Quantizes dots into 4 alpha buckets so ~360 dots render in just 4 draw calls instead of ~360.
fn draw_living_halftone(
    frame: &mut Frame,
    x_start: f32,
    width: f32,
    height: f32,
    is_left: bool,
    t: f32,
    seed: f32,
    pct: u8,
) {
    if width < 6.0 {
        return;
    }

    const STEP: f32 = 6.5;
    const BUCKET_ALPHAS: [f32; 4] = [0.12, 0.21, 0.30, 0.39];
    let speed_boost = if pct < 20 { 1.45 } else { 1.0 };

    // 3 invisible rising buoyant pockets: (x_frac, speed, phase, influence_radius, sway_amp)
    const POCKETS: [(f32, f32, f32, f32, f32); 3] = [
        (0.28, 0.20, 0.12, 16.0, 5.0),
        (0.62, 0.15, 0.54, 19.0, 4.0),
        (0.44, 0.25, 0.83, 13.0, 6.0),
    ];

    let mut pockets = [(0.0_f32, 0.0_f32, 1.0_f32, 1.0_f32); 3];
    for (k, &(x_frac, speed, phase, rad, sway)) in POCKETS.iter().enumerate() {
        let progress = (t * speed * speed_boost + phase + seed * 0.19).fract();
        let py = (height + rad * 0.6) - progress * (height + rad * 1.4);
        let px = x_frac * width + (t * (1.1 + k as f32 * 0.27) + phase * 6.283 + seed).sin() * sway;
        pockets[k] = (px, py, rad, rad * rad);
    }

    let mut buckets = [
        Builder::new(),
        Builder::new(),
        Builder::new(),
        Builder::new(),
    ];
    let mut has_any = [false; 4];

    let rows = (height / STEP) as i32 + 1;
    let cols = (width / STEP) as i32 + 2;
    let inv_w = 1.0 / width;
    let inv_h = 1.0 / height;

    for row in 0..rows {
        let base_y = row as f32 * STEP + STEP * 0.5;
        if base_y < 0.0 || base_y > height {
            continue;
        }
        let y_t = (base_y * inv_h).clamp(0.0, 1.0);
        let y_factor = 0.52 + 0.48 * y_t;
        let x_offset = if row % 2 == 1 { STEP * 0.5 } else { 0.0 };

        for col in 0..cols {
            let base_lx = col as f32 * STEP + x_offset;
            if base_lx < 0.5 || base_lx > width - 0.5 {
                continue;
            }

            let edge_t = if is_left {
                base_lx * inv_w
            } else {
                1.0 - (base_lx * inv_w)
            };
            let grad = (0.35 + 0.65 * edge_t * edge_t.sqrt().sqrt()) * y_factor;
            let base_r = 0.52 + grad * 2.08;
            let base_alpha = 0.15 + grad * 0.19;

            let mut dx = 0.0_f32;
            let mut dy = 0.0_f32;
            let mut r_scale = 1.0_f32;
            let mut alpha_shift = 0.0_f32;

            for &(px, py, rad, r2) in &pockets {
                let vx = base_lx - px;
                let vy = base_y - py;
                let d2 = vx * vx + vy * vy;
                if d2 < r2 && d2 > 0.001 {
                    let d = d2.sqrt();
                    let norm = d / rad;
                    let falloff = (1.0 - norm) * (1.0 - norm);
                    let push = (falloff * 3.0) / d;
                    dx += vx * push;
                    dy += vy * push * 0.75;
                    let ring = (norm * std::f32::consts::PI).sin();
                    r_scale += ring * 0.42 - falloff * 0.58;
                    alpha_shift += ring * 0.11 - falloff * 0.12;
                }
            }

            let lx = (base_lx + dx).clamp(0.5, width - 0.5);
            let y = (base_y + dy).clamp(0.5, height - 0.5);
            let r = (base_r * r_scale).max(0.28);
            let alpha = (base_alpha + alpha_shift).clamp(0.05, 0.44);

            let bucket_idx = ((alpha - 0.06) / 0.10).clamp(0.0, 3.0) as usize;
            push_oct_dot(&mut buckets[bucket_idx], x_start + lx, y, r);
            has_any[bucket_idx] = true;
        }
    }

    for (i, b) in buckets.into_iter().enumerate() {
        if has_any[i] {
            frame.fill(&b.build(), Color::from_rgba(0.0, 0.0, 0.0, BUCKET_ALPHAS[i]));
        }
    }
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

fn draw_8seg_digit(
    frame: &mut Frame,
    center: Point,
    height: f32,
    digit: Option<u8>,
    dp_color: Option<Color>,
    anim_time: f32,
) {
    let slant = 0.11_f32;
    let w = height * 0.54;
    let half_w = w * 0.5;
    let half_h = height * 0.5;
    let thick = (height * 0.145).max(4.8);
    let gap = 1.7_f32;
    let h_len = w - thick * 0.9 - gap;
    let v_len = half_h - thick * 0.5 - gap * 1.1;

    let ox = center.x - 4.0;
    let oy = center.y;
    let mask = segment_mask(digit);

    let mut unlit_b = Builder::new();
    let mut lit_b = Builder::new();
    let mut any_unlit = false;
    let mut any_lit = false;

    for i in 0..7u8 {
        let target = if (mask & (1 << i)) != 0 {
            any_lit = true;
            &mut lit_b
        } else {
            any_unlit = true;
            &mut unlit_b
        };
        match i {
            0 => push_hex_h(target, ox + half_h * slant, oy - half_h, h_len, thick, slant),
            1 => push_hex_v(target, ox + half_w, oy - half_h * 0.5, v_len, thick, slant, -half_h * 0.5),
            2 => push_hex_v(target, ox + half_w, oy + half_h * 0.5, v_len, thick, slant, half_h * 0.5),
            3 => push_hex_h(target, ox - half_h * slant, oy + half_h, h_len, thick, slant),
            4 => push_hex_v(target, ox - half_w, oy + half_h * 0.5, v_len, thick, slant, half_h * 0.5),
            5 => push_hex_v(target, ox - half_w, oy - half_h * 0.5, v_len, thick, slant, -half_h * 0.5),
            _ => push_hex_h(target, ox, oy, h_len, thick, slant),
        }
    }

    // Subtle organic Nixie neon gas shimmer (~±4% breathing + tiny harmonic ripple)
    let flicker = 0.96 + 0.04 * (anim_time * 3.1).sin() * (anim_time * 7.3 + 0.8).cos();

    // Unlit cathodes: batched faint dark metallic wire silhouette
    let cathode_fill = Color::from_rgba(0.10, 0.06, 0.04, 0.16);
    if any_unlit {
        let unlit_path = unlit_b.build();
        frame.fill(&unlit_path, cathode_fill);
        frame.stroke(
            &unlit_path,
            canvas::Stroke::default()
                .with_color(Color::from_rgba(0.0, 0.0, 0.0, 0.18))
                .with_width(0.8),
        );
    }

    // Broad warm ambient plasma cloud behind the active digit
    let cloud = Path::circle(Point::new(ox, oy), height * 0.56);
    frame.fill(
        &cloud,
        Color::from_rgba(1.00, 0.34, 0.04, 0.14 * flicker),
    );

    // Batched multi-pass Nixie discharge glow (only 4 draw calls total for the entire digit!)
    if any_lit {
        let lit_path = lit_b.build();
        frame.stroke(
            &lit_path,
            canvas::Stroke::default()
                .with_color(Color::from_rgba(1.00, 0.25, 0.02, 0.22 * flicker))
                .with_width(13.0),
        );
        frame.stroke(
            &lit_path,
            canvas::Stroke::default()
                .with_color(Color::from_rgba(1.00, 0.44, 0.06, 0.42 * flicker))
                .with_width(7.0),
        );
        frame.stroke(
            &lit_path,
            canvas::Stroke::default()
                .with_color(Color::from_rgba(1.00, 0.72, 0.22, 0.88 * flicker))
                .with_width(3.0),
        );
        frame.fill(&lit_path, Color::from_rgb(1.00, 0.94, 0.80));
    }

    // 8th segment: glowing glass neon pilot dot (blue = USB, green = BLE)
    let dot_center = Point::new(ox + half_w + 11.5, oy + half_h - thick * 0.35);
    let dot_r = (thick * 0.52).max(3.2);
    let dot_path = Path::circle(dot_center, dot_r);
    if let Some(dc) = dp_color {
        let dot_bloom = Path::circle(dot_center, dot_r * 2.1);
        frame.fill(
            &dot_bloom,
            Color::from_rgba(dc.r, dc.g, dc.b, 0.26 * flicker),
        );
        frame.stroke(
            &dot_path,
            canvas::Stroke::default()
                .with_color(Color::from_rgba(dc.r, dc.g, dc.b, 0.65 * flicker))
                .with_width(3.6),
        );
        frame.fill(&dot_path, dc);
        // Hot incandescent center specular
        let hot = Path::circle(dot_center, dot_r * 0.45);
        frame.fill(&hot, Color::from_rgba(1.0, 1.0, 0.96, 0.90));
    } else {
        frame.fill(&dot_path, cathode_fill);
    }
}

/// Renders a minimal glowing Morse (・ / －) HUD along the bottom edge while a Tap Dance key is active.
fn draw_morse_hud(frame: &mut Frame, w: f32, h: f32, state: u8, pattern: u16, progress: f32) {
    let warm_core = Color::from_rgb(1.00, 0.92, 0.72);
    let warm_glow = Color::from_rgba(1.00, 0.48, 0.08, 0.45);
    let bar_y = h - 3.0;

    // 1. Subtle countdown progress line along the bottom edge during Pressed(1) / Released(3)
    if state == 1 || state == 3 {
        let p = progress.clamp(0.0, 1.0);
        let bw = (w - 16.0) * p;
        if bw > 1.0 {
            let bx = (w - bw) * 0.5;
            frame.fill_rectangle(
                Point::new(bx, bar_y),
                Size::new(bw, 2.2),
                if state == 1 {
                    Color::from_rgba(1.00, 0.68, 0.18, 0.90)
                } else {
                    Color::from_rgba(1.00, 0.86, 0.55, 0.60)
                },
            );
        }
    } else {
        // Solid bright hold line for Holding(2) / Executed(4)
        frame.fill_rectangle(
            Point::new(8.0, bar_y),
            Size::new(w - 16.0, 2.2),
            Color::from_rgba(1.00, 0.52, 0.10, 0.95),
        );
    }

    // 2. Decode RMK MorsePattern (leading 1-bit marks start; following bits 0=dot, 1=dash)
    let mut b = Builder::new();
    let mut x = 10.0_f32;
    let y = h - 11.0;

    if pattern > 1 {
        let bits = 16 - pattern.leading_zeros() as usize;
        for i in (0..bits.saturating_sub(1)).rev().take(6) {
            let is_hold = ((pattern >> i) & 1) != 0;
            if is_hold {
                push_hex_h(&mut b, x + 6.0, y, 12.0, 3.6, 0.10);
                x += 16.0;
            } else {
                push_oct_dot(&mut b, x + 2.2, y, 2.3);
                x += 8.0;
            }
        }
    }

    // Live in-progress symbol while actively held (state 1 = stretching dash toward hold!)
    if state == 1 {
        let stretch = 4.5 + (1.0 - progress.clamp(0.0, 1.0)) * 10.0;
        push_hex_h(&mut b, x + stretch * 0.5, y, stretch, 3.6, 0.10);
    } else if state == 2 || state == 4 {
        if pattern <= 1 {
            push_hex_h(&mut b, x + 7.0, y, 14.0, 4.0, 0.10);
        }
    }

    let path = b.build();
    frame.stroke(
        &path,
        canvas::Stroke::default()
            .with_color(warm_glow)
            .with_width(3.4),
    );
    frame.fill(&path, warm_core);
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

        // Left battery (Electric Cyan): flat liquid fill + subtle tone wash + Ben-Day halftone
        let (l_fill, _) = side_colors(s.left_pct, true);
        if let Some(p) = s.left_pct {
            let ratio = (p.min(100) as f32) / 100.0;
            let fw = mid * ratio;
            if fw > 0.5 {
                frame.fill_rectangle(Point::ORIGIN, Size::new(fw, h), l_fill);
                frame.fill_rectangle(Point::new(0.0, h * 0.55), Size::new(fw, h * 0.45), Color::from_rgba(0.0, 0.0, 0.0, 0.10));
                frame.fill_rectangle(Point::ORIGIN, Size::new(fw, h * 0.25), Color::from_rgba(1.0, 1.0, 1.0, 0.07));
                if !s.hovered {
                    draw_living_halftone(&mut frame, 0.0, fw, h, true, s.anim_time, 1.3, p);
                }
            }
        }

        // Right battery (Vivid Emerald): flat liquid fill + subtle tone wash + Ben-Day halftone
        let (r_fill, _) = side_colors(s.right_pct, false);
        if let Some(p) = s.right_pct {
            let ratio = (p.min(100) as f32) / 100.0;
            let fw = mid * ratio;
            if fw > 0.5 {
                let start_x = w - fw;
                frame.fill_rectangle(Point::new(start_x, 0.0), Size::new(fw, h), r_fill);
                frame.fill_rectangle(Point::new(start_x, h * 0.55), Size::new(fw, h * 0.45), Color::from_rgba(0.0, 0.0, 0.0, 0.10));
                frame.fill_rectangle(Point::new(start_x, 0.0), Size::new(fw, h * 0.25), Color::from_rgba(1.0, 1.0, 1.0, 0.07));
                if !s.hovered {
                    draw_living_halftone(&mut frame, start_x, fw, h, false, s.anim_time, 4.7, p);
                }
            }
        }

        // Floating 8-segment Nixie-glow layer digit (dot shows custom layer color!)
        if !s.hovered {
            let dp_color = s.active_layer.map(|_| s.layer_accent);
            draw_8seg_digit(
                &mut frame,
                Point::new(mid, h * 0.5),
                46.0,
                s.active_layer,
                dp_color,
                s.anim_time,
            );
            if s.morse_state != 0 {
                draw_morse_hud(&mut frame, w, h, s.morse_state, s.morse_pattern, s.morse_progress);
            }
        }

        // Barely-there 1px glass edge (brightens softly only on hover)
        let border_color = if s.hovered {
            Color::from_rgba(1.0, 1.0, 1.0, 0.45)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.08)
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
