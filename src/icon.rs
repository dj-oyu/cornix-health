//! Procedural Cornix split-keyboard icon renderer used for both the tray and window icons.

use iced::window;

pub const ACCENT_USB: [u8; 3] = [106, 163, 255]; // Blue
pub const ACCENT_BLE: [u8; 3] = [71, 214, 143]; // Green
pub const ACCENT_LOW: [u8; 3] = [245, 185, 66]; // Amber
pub const ACCENT_OFF: [u8; 3] = [143, 152, 173]; // Muted gray

pub fn window_icon() -> Option<window::Icon> {
    const SIZE: u32 = 32;
    let rgba = render_rgba(SIZE, ACCENT_USB);
    window::icon::from_rgba(rgba, SIZE, SIZE).ok()
}

/// Renders a crisp square RGBA split-keyboard badge icon.
pub fn render_rgba(size: u32, accent: [u8; 3]) -> Vec<u8> {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let [ar, ag, ab] = accent;
    let aa = 2.2 / size as f32;
    let smooth = |d: f32| (0.5 - d / aa).clamp(0.0, 1.0);

    for y in 0..size {
        for x in 0..size {
            let nx = ((x as f32 + 0.5) / size as f32) * 2.0 - 1.0;
            let ny = ((y as f32 + 0.5) / size as f32) * 2.0 - 1.0;
            let idx = ((y * size + x) * 4) as usize;

            let d_badge = sd_rounded_box(nx, ny, 0.90, 0.90, 0.34);
            let badge_a = smooth(d_badge);
            if badge_a <= 0.0 {
                continue;
            }

            // Dark navy gradient body
            let grad = (ny + 1.0) * 0.5;
            let bg_r = (28.0 - grad * 10.0).round() as u8;
            let bg_g = (33.0 - grad * 11.0).round() as u8;
            let bg_b = (49.0 - grad * 13.0).round() as u8;
            blend(&mut rgba, idx, bg_r, bg_g, bg_b, badge_a);

            // Flush accent border ring
            let d_border = d_badge + 0.085;
            if d_border > 0.0 {
                blend(&mut rgba, idx, ar, ag, ab, smooth(-d_border) * badge_a * 0.95);
            }

            // Two tilted split keyboard halves (ergonomic A-angle like Cornix)
            for side in [-1.0f32, 1.0f32] {
                let cx = side * 0.36;
                let cy = -0.02;
                let ang = side * 0.19;
                let (lx, ly) = rotate(nx - cx, ny - cy, ang);

                let d_half = sd_rounded_box(lx, ly, 0.295, 0.34, 0.075);
                let half_a = smooth(d_half);
                if half_a > 0.0 {
                    blend(&mut rgba, idx, ar, ag, ab, half_a * 0.96);
                    let d_inner = sd_rounded_box(lx, ly, 0.235, 0.275, 0.045);
                    blend(&mut rgba, idx, 22, 26, 38, smooth(d_inner) * half_a);
                }

                // 2x3 mini keycap grid per half
                for ky in [-0.105f32, 0.075f32] {
                    for kx in [-0.125f32, 0.0f32, 0.125f32] {
                        let d_key = sd_rounded_box(lx - kx, ly - ky, 0.044, 0.054, 0.018);
                        let key_a = smooth(d_key);
                        if key_a > 0.0 {
                            blend(&mut rgba, idx, 226, 236, 255, key_a * 0.92);
                        }
                    }
                }
            }

            // Status pill indicator at bottom center
            let d_dot = sd_rounded_box(nx, ny - 0.56, 0.13, 0.042, 0.042);
            let dot_a = smooth(d_dot);
            if dot_a > 0.0 {
                blend(&mut rgba, idx, ar, ag, ab, dot_a);
            }
        }
    }

    rgba
}

fn sd_rounded_box(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let dx = px.abs() - (hw - r);
    let dy = py.abs() - (hh - r);
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    let inside = dx.max(dy).min(0.0);
    outside + inside - r
}

fn rotate(px: f32, py: f32, angle: f32) -> (f32, f32) {
    let (s, c) = angle.sin_cos();
    (px * c - py * s, px * s + py * c)
}

fn blend(dst: &mut [u8], idx: usize, r: u8, g: u8, b: u8, a: f32) {
    let sa = a.clamp(0.0, 1.0);
    if sa <= 0.0 {
        return;
    }
    let da = dst[idx + 3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        return;
    }
    dst[idx] = ((r as f32 * sa + dst[idx] as f32 * da * (1.0 - sa)) / out_a).round() as u8;
    dst[idx + 1] = ((g as f32 * sa + dst[idx + 1] as f32 * da * (1.0 - sa)) / out_a).round() as u8;
    dst[idx + 2] = ((b as f32 * sa + dst[idx + 2] as f32 * da * (1.0 - sa)) / out_a).round() as u8;
    dst[idx + 3] = (out_a * 255.0).round() as u8;
}
