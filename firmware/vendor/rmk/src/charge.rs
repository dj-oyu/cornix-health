//! Decides what the charging lamp of one half shows, and the brightness curve of its slow pulse.
//!
//! The charger's status pin is unknown, so "charging" means that the cable supplies power and the
//! battery voltage does not look full yet. Plain `core` code without hardware access, so it can be
//! tested on a PC: `rustc --edition 2024 --test charge.rs`.

/// A battery that rested at this voltage before the cable was plugged in is already full.
const RESTING_FULL_MV: u32 = 4130;
/// The battery counts as full once its voltage is at least this...
const FULL_MIN_MV: u32 = 4050;
/// ...and has not risen by `RISE_MV` for `NO_RISE_MS`.
const RISE_MV: u32 = 10;
const NO_RISE_MS: u64 = 45 * 60 * 1000;
/// How long the lamp stays lit to tell that the battery is full
const FULL_SHOW_MS: u64 = 5_000;

const PULSE_PERIOD_MS: u64 = 4_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Lamp {
    Off = 0,
    /// Pulse slowly
    Charging = 1,
    /// Stay lit
    Full = 2,
}

#[derive(Default)]
pub struct ChargeMonitor {
    /// Smoothed battery voltage in 1/16 mV, 0 while unknown
    voltage: u32,
    plugged: bool,
    /// Highest voltage since the cable was plugged in, and when it was reached
    peak_mv: u32,
    peak_at: u64,
    full_at: Option<u64>,
}

impl ChargeMonitor {
    /// Call every few seconds. `battery_mv` is 0 while unknown.
    pub fn update(&mut self, now_ms: u64, plugged: bool, battery_mv: u16) -> Lamp {
        let before_mv = self.voltage / 16;
        if plugged != self.plugged {
            self.plugged = plugged;
            self.peak_mv = 0;
            self.peak_at = now_ms;
            self.full_at = (plugged && before_mv >= RESTING_FULL_MV).then_some(now_ms);
            // The charger shifts the voltage at once, so start the average over
            self.voltage = 0;
        }
        if battery_mv != 0 {
            let sample = battery_mv as u32;
            self.voltage = if self.voltage == 0 {
                sample * 16
            } else {
                self.voltage - self.voltage / 16 + sample
            };
        }
        if !plugged {
            return Lamp::Off;
        }

        let mv = self.voltage / 16;
        if mv >= self.peak_mv + RISE_MV {
            self.peak_mv = mv;
            self.peak_at = now_ms;
        } else if self.full_at.is_none() && mv >= FULL_MIN_MV && now_ms - self.peak_at >= NO_RISE_MS {
            self.full_at = Some(now_ms);
        }
        match self.full_at {
            None => Lamp::Charging,
            Some(at) if now_ms - at < FULL_SHOW_MS => Lamp::Full,
            Some(_) => Lamp::Off,
        }
    }
}

/// Brightness of the pulse, from 1 to `peak`, `elapsed_ms` after it started at its darkest point.
///
/// It never reaches 0: at such low levels the step between off and 1 would look like blinking.
pub fn pulse_level(elapsed_ms: u64, peak: u8) -> u8 {
    let half = PULSE_PERIOD_MS / 2;
    let t = elapsed_ms % PULSE_PERIOD_MS;
    let x = (if t < half { t } else { PULSE_PERIOD_MS - t } * 256 / half) as u32;
    // Ease in and out, then square it because the eye is more sensitive to changes in dim light
    let eased = x * x * (768 - 2 * x) / 65536;
    let span = peak.max(1) as u32 - 1;
    (1 + (eased * eased * span + 32768) / 65536) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: u64 = 2_000;
    const HOUR: u64 = 3_600_000;

    /// Feed `mv(t)` with +-4mV of noise until the lamp stops showing `Charging`.
    fn charge_until_done(m: &mut ChargeMonitor, start: u64, limit: u64, mv: impl Fn(u64) -> u16) -> Option<u64> {
        let mut t = 0;
        while t < limit {
            let noise = (t / STEP * 7 % 9) as u16;
            if m.update(start + t, true, mv(t) + noise - 4) != Lamp::Charging {
                return Some(t);
            }
            t += STEP;
        }
        None
    }

    #[test]
    fn off_without_cable() {
        let mut m = ChargeMonitor::default();
        for i in 0..100 {
            assert_eq!(m.update(i * STEP, false, 3900), Lamp::Off);
        }
    }

    #[test]
    fn slow_charge_pulses_until_the_voltage_settles() {
        let mut m = ChargeMonitor::default();
        m.update(0, false, 3600);
        // 3.7V to 4.2V in 8 hours, then constant voltage
        let curve = |t: u64| (3700 + (500 * t / (8 * HOUR)).min(500)) as u16;
        let done = charge_until_done(&mut m, STEP, 12 * HOUR, curve).unwrap();
        assert!(done > 8 * HOUR + HOUR / 2 && done < 9 * HOUR, "{done}");
    }

    #[test]
    fn lit_for_a_moment_when_full_then_off() {
        let mut m = ChargeMonitor::default();
        let done = charge_until_done(&mut m, 0, 2 * HOUR, |_| 4190).unwrap();
        assert_eq!(m.update(done + STEP, true, 4190), Lamp::Full);
        assert_eq!(m.update(done + FULL_SHOW_MS, true, 4190), Lamp::Off);
        assert_eq!(m.update(done + HOUR, true, 4190), Lamp::Off);
    }

    #[test]
    fn flat_voltage_far_from_full_keeps_pulsing() {
        let mut m = ChargeMonitor::default();
        assert_eq!(charge_until_done(&mut m, 0, 5 * HOUR, |_| 3850), None);
    }

    #[test]
    fn already_full_when_plugged_in() {
        let mut m = ChargeMonitor::default();
        m.update(0, false, 4160);
        assert_eq!(m.update(STEP, true, 4190), Lamp::Full);
        assert_eq!(m.update(STEP + FULL_SHOW_MS, true, 4190), Lamp::Off);
    }

    #[test]
    fn replugging_a_used_battery_pulses_again() {
        let mut m = ChargeMonitor::default();
        charge_until_done(&mut m, 0, 2 * HOUR, |_| 4190).unwrap();
        for i in 0..200 {
            m.update(2 * HOUR + i * STEP, false, 3950);
        }
        assert_eq!(m.update(3 * HOUR, true, 4000), Lamp::Charging);
    }

    #[test]
    fn unknown_voltage_still_shows_the_cable() {
        let mut m = ChargeMonitor::default();
        assert_eq!(m.update(0, true, 0), Lamp::Charging);
        assert_eq!(m.update(2 * HOUR, true, 0), Lamp::Charging);
    }

    #[test]
    fn pulse_is_smooth_and_never_dark() {
        for peak in [1, 3, 16, 32] {
            assert_eq!(pulse_level(0, peak), 1);
            assert_eq!(pulse_level(PULSE_PERIOD_MS / 2, peak), peak);
            let mut last = 1;
            for t in (0..3 * PULSE_PERIOD_MS).step_by(40) {
                let level = pulse_level(t, peak);
                assert!((1..=peak).contains(&level));
                assert!(level.abs_diff(last) <= 2, "{t}: {last} -> {level}");
                last = level;
            }
        }
    }
}
