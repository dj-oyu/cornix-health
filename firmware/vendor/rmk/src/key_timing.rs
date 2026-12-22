//! Clock mapping between the two halves and key ordering by press time.
//!
//! Plain `core` code without hardware access, all times in microseconds, so it can be tested on a PC:
//! `rustc --edition 2024 --test key_timing.rs`.

/// Allowance for the drift between the radio clock and the system clock.
const DRIFT_PPM: u64 = 500;

/// Follows the start times ("anchor points") of the split link's connection events.
///
/// Both halves see the same connection event, with the same event counter, at the same moment. A time
/// expressed relative to an event can therefore be converted from one half's clock to the other's.
pub struct AnchorTrack {
    /// `system clock - radio clock`, the smallest value seen (reports only ever arrive late)
    clock_offset: i64,
    last: Option<Anchor>,
    /// First event of the current run of evenly spaced events
    run_start: u16,
    interval_us: u32,
}

#[derive(Clone, Copy)]
struct Anchor {
    counter: u16,
    radio_us: u64,
}

impl Default for AnchorTrack {
    fn default() -> Self {
        Self::new()
    }
}

impl AnchorTrack {
    pub const fn new() -> Self {
        Self {
            clock_offset: 0,
            last: None,
            run_start: 0,
            interval_us: 0,
        }
    }

    /// Record an anchor point report received at system time `now_us`.
    pub fn on_report(&mut self, counter: u16, radio_us: u64, now_us: u64) {
        let offset = now_us as i64 - radio_us as i64;
        let Some(last) = self.last else {
            self.clock_offset = offset;
            self.run_start = counter;
            self.last = Some(Anchor { counter, radio_us });
            return;
        };

        let events = counter.wrapping_sub(last.counter);
        if events == 0 || radio_us <= last.radio_us {
            return;
        }
        let elapsed = radio_us - last.radio_us;
        self.clock_offset = offset.min(self.clock_offset + (elapsed * DRIFT_PPM / 1_000_000) as i64 + 1);

        let interval = (elapsed / events as u64).min(u32::MAX as u64) as u32;
        if interval.abs_diff(self.interval_us) > self.interval_us / 16 {
            self.run_start = last.counter;
        }
        self.interval_us = interval;
        // Keep the run comparable in 16-bit counter arithmetic
        if counter.wrapping_sub(self.run_start) > 0x4000 {
            self.run_start = counter.wrapping_sub(0x2000);
        }
        self.last = Some(Anchor { counter, radio_us });
    }

    /// Measured connection interval, 0 while unknown.
    pub fn interval_us(&self) -> u32 {
        self.interval_us
    }

    /// Express `time_us` relative to the latest known event: `(event counter, offset)`.
    pub fn to_link_time(&self, time_us: u64) -> Option<(u16, i32)> {
        let last = self.last?;
        let anchor = last.radio_us as i64 + self.clock_offset;
        let offset = time_us as i64 - anchor;
        // Clocks of both halves drift apart, so an old reference is worthless
        (offset.abs() < 2_000_000).then_some((last.counter, offset as i32))
    }

    /// Inverse of [`Self::to_link_time`], with the event counter and offset coming from the other half.
    pub fn from_link_time(&self, counter: u16, offset_us: i32) -> Option<u64> {
        let last = self.last?;
        let events = counter.wrapping_sub(last.counter) as i16;
        if events < 0 && (counter.wrapping_sub(self.run_start) as i16) < 0 {
            return None; // The interval changed in between
        }
        // The other half may have seen a slightly newer event than the one last reported here
        if events > 8 || (events != 0 && self.interval_us == 0) {
            return None;
        }
        let anchor = last.radio_us as i64 + self.clock_offset + events as i64 * self.interval_us as i64;
        u64::try_from(anchor + offset_us as i64).ok()
    }
}

/// Which half an event comes from
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Central = 0,
    Peripheral = 1,
}

/// Holds key events briefly and releases them in the order they were typed.
pub struct OrderQueue<T, const N: usize> {
    /// Sorted by time, oldest first
    items: [Option<(u64, T)>; N],
    len: usize,
    /// Latest time per side. A side's own events never overtake each other.
    newest: [u64; 2],
}

impl<T: Copy, const N: usize> Default for OrderQueue<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize> OrderQueue<T, N> {
    pub const fn new() -> Self {
        Self {
            items: [None; N],
            len: 0,
            newest: [0; 2],
        }
    }

    pub fn is_full(&self) -> bool {
        self.len == N
    }

    /// Insert an event typed at `time_us`. The caller makes room first, see [`Self::is_full`].
    pub fn push(&mut self, time_us: u64, side: Side, item: T) {
        debug_assert!(!self.is_full());
        let time = time_us.max(self.newest[side as usize]);
        self.newest[side as usize] = time;
        let mut i = self.len;
        while i > 0 && self.items[i - 1].is_some_and(|(t, _)| t > time) {
            self.items[i] = self.items[i - 1];
            i -= 1;
        }
        self.items[i] = Some((time, item));
        self.len += 1;
    }

    /// Time of the oldest event
    pub fn oldest(&self) -> Option<u64> {
        self.items.first().and_then(|i| i.as_ref()).map(|(t, _)| *t)
    }

    pub fn pop(&mut self) -> Option<T> {
        let (_, item) = self.items.first()?.as_ref().copied()?;
        self.items.copy_within(1..self.len, 0);
        self.len -= 1;
        self.items[self.len] = None;
        Some(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed both halves the same events. The right half's clock is offset and it skips events.
    fn link(interval: u64, from: u16, count: u16, start: u64, l: &mut AnchorTrack, r: &mut AnchorTrack) -> u64 {
        let mut t = start;
        for i in 0..count {
            let c = from.wrapping_add(i);
            t = start + i as u64 * interval;
            let late = 200 + (i as u64 * 37) % 400;
            l.on_report(c, t + 5_000, t + late);
            if i % 14 == 0 {
                r.on_report(c, t + 900_000, t + 7_000_000 + late);
            }
        }
        t
    }

    #[test]
    fn converts_between_halves() {
        for (interval, from) in [(7500, 0), (2000, 65_500), (20_000, 100)] {
            let (mut l, mut r) = (AnchorTrack::new(), AnchorTrack::new());
            let end = link(interval, from, 400, 1_000_000, &mut l, &mut r);
            assert_eq!(l.interval_us() as u64, interval);
            let press = end + 1234;
            let (c, off) = r.to_link_time(press + 7_000_000).unwrap();
            let got = l.from_link_time(c, off).unwrap();
            assert!(got.abs_diff(press) < 500, "{got} vs {press}");
        }
    }

    #[test]
    fn long_run_survives_counter_wrap() {
        let (mut l, mut r) = (AnchorTrack::new(), AnchorTrack::new());
        let mut t = 1_000_000;
        let mut c = 0u16;
        for _ in 0..10 {
            t = link(2000, c, 20_000, t, &mut l, &mut r) + 2000;
            c = c.wrapping_add(20_000);
        }
        let (c, off) = r.to_link_time(t + 7_000_000).unwrap();
        assert!(l.from_link_time(c, off).unwrap().abs_diff(t) < 500);
    }

    #[test]
    fn interval_change_is_detected() {
        let (mut l, mut r) = (AnchorTrack::new(), AnchorTrack::new());
        let t = link(7500, 0, 100, 1_000_000, &mut l, &mut r);
        let old = r.to_link_time(t + 7_000_000).unwrap();
        link(2000, 100, 60, t + 7500, &mut l, &mut r);
        assert_eq!(l.interval_us(), 2000);
        assert_eq!(l.from_link_time(old.0, old.1), None);
        let (c, off) = r.to_link_time(t + 7_000_000 + 7500 + 59 * 2000).unwrap();
        assert!(l.from_link_time(c, off).unwrap().abs_diff(t + 7500 + 59 * 2000) < 500);
    }

    #[test]
    fn unknown_until_reported() {
        let t = AnchorTrack::new();
        assert_eq!(t.to_link_time(5), None);
        assert_eq!(t.from_link_time(1, 0), None);
        let mut t = AnchorTrack::new();
        t.on_report(1, 10, 20);
        assert_eq!(t.to_link_time(10_000_000), None);
        assert_eq!(t.from_link_time(3, 0), None);
    }

    #[test]
    fn releases_in_typed_order_both_ways() {
        let mut q = OrderQueue::<char, 4>::new();
        q.push(100, Side::Central, 'b');
        q.push(50, Side::Peripheral, 'a'); // typed first, arrived later
        q.push(150, Side::Peripheral, 'c');
        q.push(120, Side::Peripheral, 'd'); // never overtakes its own side
        assert!(q.is_full());
        assert_eq!(q.oldest(), Some(50));
        assert_eq!([q.pop(), q.pop(), q.pop(), q.pop(), q.pop()], [Some('a'), Some('b'), Some('c'), Some('d'), None]);
        assert_eq!(q.oldest(), None);
    }
}
