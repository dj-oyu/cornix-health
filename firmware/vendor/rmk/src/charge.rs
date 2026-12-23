//! Decides what the charging lamp of one half shows, and the colors of its illumination.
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

const PULSE_PERIOD_MS: u64 = 4_000;
const FULL_PULSE_PERIOD_MS: u64 = 8_000;
/// Once around the color wheel. Not a multiple of the pulse, so each round peaks at other colors.
const HUE_PERIOD_MS: u64 = 18_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Lamp {
    Off = 0,
    /// Pulse slowly in changing colors
    Charging = 1,
    /// Pulse in green only, at half the speed, until the cable is unplugged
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
    full: bool,
}

impl ChargeMonitor {
    /// Call every few seconds. `battery_mv` is 0 while unknown.
    pub fn update(&mut self, now_ms: u64, plugged: bool, battery_mv: u16) -> Lamp {
        let before_mv = self.voltage / 16;
        if plugged != self.plugged {
            self.plugged = plugged;
            self.peak_mv = 0;
            self.peak_at = now_ms;
            self.full = plugged && before_mv >= RESTING_FULL_MV;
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
        } else if mv >= FULL_MIN_MV && now_ms - self.peak_at >= NO_RISE_MS {
            self.full = true;
        }
        if self.full { Lamp::Full } else { Lamp::Charging }
    }
}

/// Color of LED `led` (0 = inner, 1 = outer) while charging, `elapsed_ms` after the lamp came on.
///
/// Both LEDs pulse slowly while their hue drifts around the color wheel. The outer LED trails the
/// inner one in brightness and hue, so the light seems to flow. `peak` is the brightest sum of the
/// three channels.
pub fn illumination(elapsed_ms: u64, led: usize, peak: u8) -> [u8; 3] {
    let trail = led as u64;
    // Start at the darkest point of the inner LED
    let level = pulse_level(
        elapsed_ms + PULSE_PERIOD_MS - trail * PULSE_PERIOD_MS / 4,
        PULSE_PERIOD_MS,
        peak,
    );
    let hue = (elapsed_ms + HUE_PERIOD_MS - trail * HUE_PERIOD_MS / 6) % HUE_PERIOD_MS;
    wheel((hue * 768 / HUE_PERIOD_MS) as u32).map(|share| ((share * level + 32768) / 65536) as u8)
}

/// Color of both LEDs while the battery is full: green without any drift, pulsing together and slower.
pub fn full_glow(elapsed_ms: u64, peak: u8) -> [u8; 3] {
    [
        0,
        ((pulse_level(elapsed_ms, FULL_PULSE_PERIOD_MS, peak) + 128) / 256) as u8,
        0,
    ]
}

/// Color wheel with 768 steps, starting at green. The three channels always add up to 256, which
/// keeps the brightness steadier than HSV does.
fn wheel(step: u32) -> [u32; 3] {
    let up = step % 256;
    let down = 256 - up;
    match step / 256 {
        0 => [0, down, up],
        1 => [up, 0, down],
        _ => [down, up, 0],
    }
}

/// Brightness of the pulse in 1/256 levels, from 1 level to `peak` levels.
///
/// It never reaches 0: at such low levels the step between off and 1 would look like blinking.
fn pulse_level(elapsed_ms: u64, period_ms: u64, peak: u8) -> u32 {
    let half = period_ms / 2;
    let t = elapsed_ms % period_ms;
    let x = (if t < half { t } else { period_ms - t } * 256 / half) as u32;
    // Ease in and out, then square it because the eye is more sensitive to changes in dim light
    let eased = x * x * (768 - 2 * x) / 65536;
    let span = peak.max(1) as u32 - 1;
    256 + eased * eased / 256 * span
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
    fn full_stays_until_unplugged() {
        let mut m = ChargeMonitor::default();
        let done = charge_until_done(&mut m, 0, 2 * HOUR, |_| 4190).unwrap();
        assert_eq!(m.update(done + STEP, true, 4190), Lamp::Full);
        // Also when the charger stops and the voltage sags or rises again
        assert_eq!(m.update(done + HOUR, true, 4040), Lamp::Full);
        assert_eq!(m.update(done + 2 * HOUR, true, 4250), Lamp::Full);
        assert_eq!(m.update(done + 3 * HOUR, false, 4150), Lamp::Off);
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
    fn illumination_is_smooth_and_never_dark() {
        for peak in [3, 8, 20, 40] {
            for led in 0..2 {
                let mut last = illumination(0, led, peak);
                for t in (0..2 * HUE_PERIOD_MS).step_by(40) {
                    let color = illumination(t, led, peak);
                    let sum: u32 = color.iter().map(|&c| c as u32).sum();
                    assert!(sum >= 1 && sum <= peak as u32 + 1, "{t}: {color:?}");
                    for (a, b) in color.iter().zip(last) {
                        assert!(a.abs_diff(b) <= 2, "{t}: {last:?} -> {color:?}");
                    }
                    last = color;
                }
            }
        }
    }

    #[test]
    fn full_glow_is_smooth_and_only_green() {
        for peak in [3, 8, 20, 40] {
            let mut last = 1;
            for t in (0..2 * FULL_PULSE_PERIOD_MS).step_by(40) {
                let [r, g, b] = full_glow(t, peak);
                assert!(r == 0 && b == 0 && (1..=peak).contains(&g));
                assert!(g.abs_diff(last) <= 1, "{t}: {last} -> {g}");
                last = g;
            }
            assert_eq!(full_glow(FULL_PULSE_PERIOD_MS / 2, peak), [0, peak, 0]);
        }
    }

    #[test]
    fn illumination_visits_every_color() {
        for channel in 0..3 {
            let strongest = (0..2 * HUE_PERIOD_MS)
                .step_by(40)
                .map(|t| illumination(t, 0, 20)[channel])
                .max();
            assert!(strongest >= Some(14), "{channel}: {strongest:?}");
        }
    }
}
