//! Tap Dance timing histograms collected by the firmware (`health-0.12+`), and their window.

use iced::widget::canvas::{self, Action, Canvas, Frame, Geometry, Path, Stroke, Text};
use iced::widget::{button, column, container, row, scrollable, space, text};
use iced::{Alignment, Border, Color, Element, Event, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, mouse};

pub const WINDOW_WIDTH: f32 = 760.0;
pub const WINDOW_HEIGHT: f32 = 560.0;

pub const KINDS: usize = 3;
const KIND_TITLES: [&str; KINDS] = ["押していた長さ", "連打の間隔（次も短い）", "間隔（次は長押し）"];

const INK: Color = Color::from_rgb(0.88, 0.91, 0.97);
const INK_MUTED: Color = Color::from_rgb(0.58, 0.63, 0.74);
const AXIS: Color = Color::from_rgb(0.30, 0.34, 0.44);
const SURFACE: Color = Color::from_rgb(0.14, 0.16, 0.22);
const BAR: Color = Color::from_rgb(0.42, 0.64, 1.0);
const THRESHOLD: Color = Color::from_rgb(0.95, 0.72, 0.28);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyStats {
    /// TD(n)
    pub index: u8,
    pub hold_timeout_ms: u16,
    pub gap_timeout_ms: u16,
    /// Press duration, gap before a short tap, gap before a hold
    pub bins: [Vec<u16>; KINDS],
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TapStats {
    pub bin_ms: u16,
    pub keys: Vec<KeyStats>,
}

pub fn count(bins: &[u16]) -> u32 {
    bins.iter().map(|n| u32::from(*n)).sum()
}

/// Upper edge (ms) of the bin that contains the given percentile. `None` without samples, or when it falls in the
/// open-ended last bin.
pub fn percentile_ms(bins: &[u16], bin_ms: u16, percent: u32) -> Option<u32> {
    let total = count(bins);
    if total == 0 {
        return None;
    }
    let target = (total * percent).div_ceil(100).max(1);
    let mut seen = 0;
    for (i, n) in bins.iter().enumerate() {
        seen += u32::from(*n);
        if seen >= target {
            return (i + 1 < bins.len()).then_some((i as u32 + 1) * u32::from(bin_ms));
        }
    }
    None
}

fn summary(bins: &[u16], bin_ms: u16) -> String {
    let n = count(bins);
    if n == 0 {
        return "記録なし".to_string();
    }
    let show = |p| match percentile_ms(bins, bin_ms, p) {
        Some(ms) => format!("{ms}ms以下"),
        None => format!("{}ms以上", (bins.len() as u32 - 1) * u32::from(bin_ms)),
    };
    format!("{n}回 / 半数 {} / 95% {}", show(50), show(95))
}

/// Text report for `--tap-stats`
pub fn report(stats: &TapStats) -> String {
    let mut out = String::new();
    for key in &stats.keys {
        out += &format!(
            "TD({}) hold={}ms gap={}ms\n",
            key.index, key.hold_timeout_ms, key.gap_timeout_ms
        );
        for (title, bins) in KIND_TITLES.iter().zip(&key.bins) {
            out += &format!("  {title}: {}\n", summary(bins, stats.bin_ms));
            for (i, n) in bins.iter().enumerate().filter(|(_, n)| **n > 0) {
                out += &format!("    {:>3}ms- {n}\n", i as u32 * u32::from(stats.bin_ms));
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
pub enum StatsMessage {
    Reload,
    Clear,
}

pub fn view<'a>(stats: Option<&'a TapStats>, connected: bool, error: Option<&'a str>) -> Element<'a, StatsMessage> {
    let action = |label, msg| button(text(label).size(12)).on_press_maybe(connected.then_some(msg));
    let header = row![
        column![
            text("タップダンスの打鍵時間").size(18).color(INK),
            text("キーボードの電源を入れてからの集計です。黄色の線は今の判定時間を示します。")
                .size(11)
                .color(INK_MUTED),
        ]
        .spacing(2),
        space::horizontal(),
        action("再読み込み", StatsMessage::Reload),
        action("集計をリセット", StatsMessage::Clear),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let mut content = column![header].spacing(10);
    if let Some(err) = error {
        content = content.push(text(err).size(12).color(THRESHOLD));
    }

    let note = |s| text(s).size(12).color(INK_MUTED);
    match stats {
        _ if !connected => {
            content = content.push(note(
                "USBで接続すると読み出せます。Bluetoothで使っている間も、キーボード側の集計は続きます。",
            ));
        }
        None => {
            if error.is_none() {
                content = content.push(note("読み込み中です…"));
            }
        }
        Some(s) if s.keys.is_empty() => {
            content = content.push(note("まだ記録がありません。タップダンスを割り当てたキーを使うと集計が始まります。"));
        }
        Some(s) => {
            let mut list = column![].spacing(10).padding(iced::Padding::ZERO.right(14));
            for key in &s.keys {
                list = list.push(key_card(key, s.bin_ms));
            }
            content = content.push(scrollable(list).height(Length::Fill));
        }
    }
    container(content).padding(14).width(Length::Fill).height(Length::Fill).into()
}

fn key_card(key: &KeyStats, bin_ms: u16) -> Element<'_, StatsMessage> {
    let mut charts = row![].spacing(12);
    for (kind, bins) in key.bins.iter().enumerate() {
        let threshold_ms = if kind == 0 { key.hold_timeout_ms } else { key.gap_timeout_ms };
        charts = charts.push(
            column![
                text(KIND_TITLES[kind]).size(11).color(INK),
                text(summary(bins, bin_ms)).size(10).color(INK_MUTED),
                Canvas::new(Histogram { bins, bin_ms, threshold_ms })
                    .width(Length::Fill)
                    .height(84),
            ]
            .spacing(3)
            .width(Length::FillPortion(1)),
        );
    }
    let title = row![
        text(format!("TD({})", key.index)).size(14).color(INK),
        text(format!(
            "長押し判定 {}ms / 次の打鍵待ち {}ms",
            key.hold_timeout_ms, key.gap_timeout_ms
        ))
        .size(11)
        .color(INK_MUTED),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    container(column![title, charts].spacing(8))
        .padding(12)
        .width(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(SURFACE.into()),
            border: Border::default().rounded(8),
            ..Default::default()
        })
        .into()
}

struct Histogram<'a> {
    bins: &'a [u16],
    bin_ms: u16,
    threshold_ms: u16,
}

const AXIS_HEIGHT: f32 = 14.0;
const TOP_MARGIN: f32 = 13.0;

impl Histogram<'_> {
    fn label(content: String, position: Point, align_x: iced::widget::text::Alignment, color: Color) -> Text {
        Text {
            content,
            position,
            color,
            size: Pixels(9.0),
            align_x,
            ..Text::default()
        }
    }
}

impl canvas::Program<StatsMessage> for Histogram<'_> {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: &Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<Action<StatsMessage>> {
        // The hovered bin is drawn from the cursor position
        matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. })).then(Action::request_redraw)
    }

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        use iced::widget::text::Alignment as TextAlign;

        let mut frame = Frame::new(renderer, bounds.size());
        let (w, base) = (bounds.width, bounds.height - AXIS_HEIGHT);
        let slot = w / self.bins.len().max(1) as f32;
        let range_ms = self.bins.len() as f32 * f32::from(self.bin_ms);
        let peak = self.bins.iter().copied().max().unwrap_or(0).max(1);

        for (i, n) in self.bins.iter().enumerate().filter(|(_, n)| **n > 0) {
            let h = ((base - TOP_MARGIN) * f32::from(*n) / f32::from(peak)).max(1.5);
            frame.fill_rectangle(
                Point::new(i as f32 * slot, base - h),
                Size::new((slot - 1.0).max(1.0), h),
                BAR,
            );
        }

        let line = |from, to| Path::line(from, to);
        frame.stroke(
            &line(Point::new(0.0, base), Point::new(w, base)),
            Stroke::default().with_color(AXIS).with_width(1.0),
        );
        for ms in [0u16, 100, 200, 300] {
            let x = f32::from(ms) / range_ms * w;
            frame.fill_text(Self::label(
                if ms == 0 { "0ms".into() } else { ms.to_string() },
                Point::new(x, base + 2.0),
                if ms == 0 { TextAlign::Left } else { TextAlign::Center },
                INK_MUTED,
            ));
        }
        frame.fill_text(Self::label(
            format!("{}〜", range_ms as u32 - u32::from(self.bin_ms)),
            Point::new(w, base + 2.0),
            TextAlign::Right,
            INK_MUTED,
        ));

        if self.threshold_ms > 0 {
            let x = (f32::from(self.threshold_ms) / range_ms * w).min(w - 1.0);
            frame.stroke(
                &line(Point::new(x, TOP_MARGIN - 2.0), Point::new(x, base)),
                Stroke::default().with_color(THRESHOLD).with_width(1.5),
            );
        }

        let hovered = cursor
            .position_in(bounds)
            .map(|p| (p.x / slot) as usize)
            .filter(|i| *i < self.bins.len());
        if let Some(i) = hovered {
            let from = i as u32 * u32::from(self.bin_ms);
            let range = if i + 1 == self.bins.len() {
                format!("{from}ms以上")
            } else {
                format!("{from}〜{}ms", from + u32::from(self.bin_ms))
            };
            frame.fill_rectangle(
                Point::new(i as f32 * slot, TOP_MARGIN),
                Size::new(slot, base - TOP_MARGIN),
                Color::from_rgba(1.0, 1.0, 1.0, 0.14),
            );
            frame.fill_text(Self::label(
                format!("{range}: {}回", self.bins[i]),
                // Left-aligned: tiny-skia does not repaint the area of changing right-aligned text
                Point::ORIGIN,
                TextAlign::Left,
                INK,
            ));
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_use_the_upper_bin_edge() {
        let mut bins = vec![0u16; 40];
        bins[6] = 50;
        bins[7] = 45;
        bins[12] = 5;
        assert_eq!(count(&bins), 100);
        assert_eq!(percentile_ms(&bins, 10, 50), Some(70));
        assert_eq!(percentile_ms(&bins, 10, 95), Some(80));
        assert_eq!(percentile_ms(&bins, 10, 100), Some(130));
        assert_eq!(percentile_ms(&[0; 40], 10, 50), None);
        bins[39] = 1000;
        assert_eq!(percentile_ms(&bins, 10, 95), None);
        assert!(summary(&bins, 10).contains("390ms以上"));
    }
}
