use embassy_time::Instant;

use super::{DebounceState, DebouncerTrait};
use crate::DEBOUNCE_THRESHOLD;
use crate::matrix::KeyState;

/// Debounce counter info for each key.
#[derive(Copy, Clone, Debug)]
struct DebounceCounter(u16);

impl DebounceCounter {
    fn increase(&mut self, elapsed_ms: u16) {
        self.0 = self.0.saturating_add(elapsed_ms);
    }

    fn decrease(&mut self, elapsed_ms: u16) {
        self.0 = self.0.saturating_sub(elapsed_ms);
    }
}

/// Per-key debouncer with independent timestamps so fast rolls never reorder keys
/// and idle gaps never bypass debounce.
pub struct DefaultDebouncer<const ROW: usize, const COL: usize> {
    last_ms: [[u32; ROW]; COL],
    counters: [[DebounceCounter; ROW]; COL],
}

impl<const ROW: usize, const COL: usize> Default for DefaultDebouncer<ROW, COL> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const ROW: usize, const COL: usize> DefaultDebouncer<ROW, COL> {
    /// Create a default debouncer
    pub fn new() -> Self {
        DefaultDebouncer {
            counters: [[DebounceCounter(0); ROW]; COL],
            last_ms: [[0; ROW]; COL],
        }
    }
}

impl<const ROW: usize, const COL: usize> DebouncerTrait<ROW, COL> for DefaultDebouncer<ROW, COL> {
    fn detect_change_with_debounce(
        &mut self,
        row_idx: usize,
        col_idx: usize,
        pin_state: bool,
        key_state: &KeyState,
    ) -> DebounceState {
        let cur_ms = Instant::now().as_millis() as u32;
        let elapsed_ms = cur_ms.wrapping_sub(self.last_ms[col_idx][row_idx]);
        if elapsed_ms == 0 {
            return DebounceState::Ignored;
        }
        self.last_ms[col_idx][row_idx] = cur_ms;

        let step = elapsed_ms.min(u16::MAX as u32) as u16;
        let counter = &mut self.counters[col_idx][row_idx];

        if key_state.pressed == pin_state {
            counter.decrease(step);
            if counter.0 > 0 {
                DebounceState::InProgress
            } else {
                DebounceState::Ignored
            }
        } else if counter.0 == 0 {
            // Start debounce counting from the first observed edge (never jump by idle time)
            counter.0 = 1;
            DebounceState::InProgress
        } else {
            counter.increase(step);
            if counter.0 >= DEBOUNCE_THRESHOLD.saturating_add(1) {
                counter.0 = 0;
                DebounceState::Debounced
            } else {
                DebounceState::InProgress
            }
        }
    }
}
