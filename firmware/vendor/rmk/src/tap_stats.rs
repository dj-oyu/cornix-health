//! Per tap-dance key timing histograms for cornix-health (`CMD_TAP_STATS`).
//!
//! Only durations of tap-dance keys are counted. Neither the order of keys nor any other key's identity is kept,
//! and everything lives in RAM: the counts start over at power-on.

use core::cell::RefCell;

use embassy_sync::blocking_mutex::Mutex;
use embassy_time::Instant;

use crate::{MORSE_MAX_NUM, RawMutex};

pub(crate) const BIN_MS: u64 = 10;
/// The last bin of `Hold` also collects everything longer.
pub(crate) const BINS: usize = 40;
const KINDS: usize = 3;
const BINS_PER_PAGE: usize = 10;

/// Marks a reply as tap statistics. Older firmware answers unknown commands with a health snapshot whose third
/// byte is the protocol version (1).
const REPLY_MARKER: u8 = 0xA6;
const SUB_SUMMARY: u8 = 0;
const SUB_PAGE: u8 = 1;
const SUB_CLEAR: u8 = 2;

/// Which histogram a sample belongs to.
#[derive(Clone, Copy)]
enum Kind {
    /// How long the key was held down
    Hold = 0,
    /// Release-to-press gap before a second press that was a short tap
    GapBeforeTap = 1,
    /// Release-to-press gap before a second press that was held past the hold timeout
    GapBeforeHold = 2,
}

#[derive(Clone, Copy)]
struct KeyStats {
    bins: [[u16; BINS]; KINDS],
    hold_timeout_ms: u16,
    gap_timeout_ms: u16,
    pressed_at: Option<Instant>,
    released_at: Option<Instant>,
    /// Gap measured at the current press, filed once it is known whether that press is a tap or a hold
    pending_gap_ms: Option<u64>,
}

impl KeyStats {
    const EMPTY: Self = Self {
        bins: [[0; BINS]; KINDS],
        hold_timeout_ms: 0,
        gap_timeout_ms: 0,
        pressed_at: None,
        released_at: None,
        pending_gap_ms: None,
    };

    fn add(&mut self, kind: Kind, ms: u64) {
        let bin = ((ms / BIN_MS) as usize).min(BINS - 1);
        let slot = &mut self.bins[kind as usize][bin];
        *slot = slot.saturating_add(1);
    }
}

struct TapStats {
    keys: [KeyStats; MORSE_MAX_NUM],
}

impl TapStats {
    const fn new() -> Self {
        Self {
            keys: [KeyStats::EMPTY; MORSE_MAX_NUM],
        }
    }

    fn press(&mut self, index: usize, now: Instant) {
        self.other_press(Some(index));
        let Some(key) = self.keys.get_mut(index) else { return };
        key.pending_gap_ms = key
            .released_at
            .take()
            .map(|t| now.saturating_duration_since(t).as_millis())
            .filter(|ms| *ms < BIN_MS * BINS as u64);
        key.pressed_at = Some(now);
    }

    fn release(&mut self, index: usize, now: Instant, hold_timeout_ms: u16, gap_timeout_ms: u16) {
        let Some(key) = self.keys.get_mut(index) else { return };
        let Some(pressed_at) = key.pressed_at.take() else { return };
        let held = now.saturating_duration_since(pressed_at).as_millis();
        key.hold_timeout_ms = hold_timeout_ms;
        key.gap_timeout_ms = gap_timeout_ms;
        key.add(Kind::Hold, held);
        if let Some(gap) = key.pending_gap_ms.take() {
            let kind = if held >= hold_timeout_ms as u64 {
                Kind::GapBeforeHold
            } else {
                Kind::GapBeforeTap
            };
            key.add(kind, gap);
        }
        key.released_at = Some(now);
    }

    /// Any other key in between means the next press is not a repeat.
    fn other_press(&mut self, except: Option<usize>) {
        for (i, key) in self.keys.iter_mut().enumerate() {
            if Some(i) != except {
                key.released_at = None;
            }
        }
    }

    fn clear(&mut self) {
        for key in self.keys.iter_mut() {
            key.bins = [[0; BINS]; KINDS];
        }
    }

    /// Request: `[magic, cmd, sub, index, kind, first_bin]`
    ///
    /// Reply: `[magic, cmd, marker, status, sub, index, kind, first_bin, ...]`, followed by
    /// - summary / clear: `u32` bitmap of the keys that have samples, bin width in ms, number of bins
    /// - page: hold timeout `u16`, gap timeout `u16`, ten `u16` counts
    fn handle(&mut self, req: &[u8]) -> [u8; 32] {
        let arg = |i: usize| req.get(i).copied().unwrap_or(0);
        let (sub, index, kind, first) = (arg(2), arg(3), arg(4), arg(5));
        let mut pkt = [0u8; 32];
        pkt[0] = crate::telemetry::HEALTH_MAGIC;
        pkt[1] = crate::telemetry::CMD_TAP_STATS;
        pkt[2] = REPLY_MARKER;
        pkt[4..8].copy_from_slice(&[sub, index, kind, first]);

        match sub {
            SUB_SUMMARY | SUB_CLEAR => {
                if sub == SUB_CLEAR {
                    self.clear();
                }
                let mut used = 0u32;
                for (i, key) in self.keys.iter().enumerate().take(32) {
                    if key.bins[Kind::Hold as usize].iter().any(|n| *n > 0) {
                        used |= 1 << i;
                    }
                }
                pkt[8..12].copy_from_slice(&used.to_le_bytes());
                pkt[12] = BIN_MS as u8;
                pkt[13] = BINS as u8;
            }
            SUB_PAGE => {
                let page = self.keys.get(index as usize).and_then(|key| {
                    let bins = key.bins.get(kind as usize)?;
                    let first = first as usize;
                    Some((key, bins.get(first..first + BINS_PER_PAGE)?))
                });
                match page {
                    Some((key, bins)) => {
                        pkt[8..10].copy_from_slice(&key.hold_timeout_ms.to_le_bytes());
                        pkt[10..12].copy_from_slice(&key.gap_timeout_ms.to_le_bytes());
                        for (out, n) in pkt[12..].chunks_exact_mut(2).zip(bins) {
                            out.copy_from_slice(&n.to_le_bytes());
                        }
                    }
                    None => pkt[3] = 1,
                }
            }
            _ => pkt[3] = 1,
        }
        pkt
    }
}

static STATS: Mutex<RawMutex, RefCell<TapStats>> = Mutex::new(RefCell::new(TapStats::new()));

pub(crate) fn record_press(index: u8) {
    STATS.lock(|s| s.borrow_mut().press(index as usize, Instant::now()));
}

pub(crate) fn record_release(index: u8, hold_timeout_ms: u16, gap_timeout_ms: u16) {
    STATS.lock(|s| {
        s.borrow_mut()
            .release(index as usize, Instant::now(), hold_timeout_ms, gap_timeout_ms)
    });
}

pub(crate) fn record_other_press() {
    STATS.lock(|s| s.borrow_mut().other_press(None));
}

pub(crate) fn handle_command(req: &[u8]) -> [u8; 32] {
    STATS.lock(|s| s.borrow_mut().handle(req))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Instant {
        Instant::from_millis(ms)
    }

    fn page(s: &mut TapStats, kind: u8, first: u8) -> [u8; 32] {
        s.handle(&[0xF0, 0x06, SUB_PAGE, 1, kind, first])
    }

    #[test]
    fn files_holds_and_gaps() {
        let mut s = TapStats::new();
        // 75ms tap, 82ms gap, 60ms tap, 95ms gap, 200ms hold
        for (press, release) in [(0, 75), (157, 217), (312, 512)] {
            s.press(1, at(press));
            s.release(1, at(release), 115, 110);
        }
        let p = page(&mut s, 0, 0);
        assert_eq!(&p[..12], &[0xF0, 0x06, 0xA6, 0, SUB_PAGE, 1, 0, 0, 115, 0, 110, 0]);
        assert_eq!((p[12 + 6 * 2], p[12 + 7 * 2]), (1, 1));
        assert_eq!(page(&mut s, 0, 20)[12], 1);
        assert_eq!(page(&mut s, 1, 0)[12 + 8 * 2], 1);
        assert_eq!(page(&mut s, 2, 0)[12 + 9 * 2], 1);

        let summary = s.handle(&[0xF0, 0x06, SUB_SUMMARY]);
        assert_eq!(&summary[8..14], &[0b10, 0, 0, 0, 10, 40]);
        assert_eq!(s.handle(&[0xF0, 0x06, SUB_CLEAR])[8], 0);
    }

    #[test]
    fn other_key_breaks_the_gap_and_long_holds_saturate() {
        let mut s = TapStats::new();
        s.press(1, at(0));
        s.release(1, at(5000), 115, 115);
        s.other_press(None);
        s.press(1, at(5050));
        s.release(1, at(5100), 115, 115);
        assert_eq!(page(&mut s, 0, 30)[12 + 9 * 2], 1);
        for first in [0, 10, 20, 30] {
            assert!(page(&mut s, 1, first)[12..].iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn rejects_out_of_range() {
        let mut s = TapStats::new();
        assert_eq!(s.handle(&[0xF0, 0x06, SUB_PAGE, 200, 0, 0])[3], 1);
        assert_eq!(s.handle(&[0xF0, 0x06, SUB_PAGE, 0, 3, 0])[3], 1);
        assert_eq!(s.handle(&[0xF0, 0x06, SUB_PAGE, 0, 0, 255])[3], 1);
        assert_eq!(s.handle(&[0xF0, 0x06, 9])[3], 1);
    }
}
