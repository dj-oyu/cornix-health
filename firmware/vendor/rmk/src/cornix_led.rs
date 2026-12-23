//! Unified 4-LED WS2812 status & modifier indicator driver for Cornix (nRF52840).
//!
//! Hardware pinout verified directly against `hitsmaxft/zmk-keyboard-cornix`:
//! - Left half (Central):    Data = P0_24 (SPIM3 MOSI), Power = P0_13 (active HIGH)
//! - Right half (Peripheral): Data = P0_13 (SPIM3 MOSI), Power = P0_24 (active HIGH)
//! - Chain length: 2 LEDs per half (4 total), color order: GRB.
//!
//! Priority state machine (computed centrally on Left half, synced to Right via SplitMessage):
//! 1. BT profile switch (2.5s): 4-LED slot bar (selected slot bright cyan, other 3 dim suspend blue)
//! 2. USB connected     (2.0s): subtle emerald-cyan pulse across all 4 LEDs
//! 3. Live modifiers          : LED0=Shift (amber), LED1=Ctrl (red), LED2=Alt (green), LED3=GUI (purple)
//! 4. Charging                : each half pulses its 2 LEDs by itself, in changing colors or green when full (see `charge`)
//! 5. Idle                    : all LEDs OFF; EXT_POWER rail cuts off after 2.0s idle.
//!
//! WS2812 chips draw current even when dark, so on battery the rail is powered only while an LED is
//! lit (plus the 2.0s tail). Pre-waking it on every key press happens only on USB power.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering};

use embassy_futures::join::join;
use embassy_futures::select::{Either, select};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};

use crate::RawMutex;
#[cfg(feature = "_nrf_ble")]
use crate::charge::ChargeMonitor;
use crate::charge::{Lamp, full_glow, illumination};

const LEFT_DATA_PIN: u8 = 24;
const LEFT_POWER_PIN: u8 = 13;
const RIGHT_DATA_PIN: u8 = 13;
const RIGHT_POWER_PIN: u8 = 24;

// Verified on real Cornix hardware (health-0.6 test):
// Left PCB physical chain runs inner->outer (needs reverse); Right runs left->right (normal).
const REVERSE_LEFT_ORDER: bool = true;
const REVERSE_RIGHT_ORDER: bool = false;

const BT_SHOW_MS: u64 = 2500;
const USB_SHOW_MS: u64 = 2000;
const POWER_OFF_IDLE_MS: u64 = 2_000;
const POWER_UP_SETTLE_MS: u64 = 5;

// Colors (kept tasteful & battery-friendly on WS2812B: max ~32/255)
const COLOR_OFF: [u8; 3] = [0, 0, 0];
const COLOR_USB: [u8; 3] = [0, 14, 22];
const COLOR_BT_ACTIVE: [u8; 3] = [0, 20, 32];
const COLOR_BT_INACTIVE: [u8; 3] = [2, 2, 6];
const COLOR_BT_OVERFLOW: [u8; 3] = [6, 4, 10];

/// Brightest point of the charging lamp, at the default brightness
const CHARGE_PEAK_LEVEL: u8 = 20;
const CHARGE_FRAME_MS: u64 = 40;
const CHARGE_POLL_MS: u64 = 2_000;

const COLOR_MOD_SHIFT: [u8; 3] = [22, 16, 0]; // Amber
const COLOR_MOD_CTRL: [u8; 3] = [24, 4, 4]; // Red
const COLOR_MOD_ALT: [u8; 3] = [4, 22, 8]; // Green
const COLOR_MOD_GUI: [u8; 3] = [18, 6, 24]; // Purple

static MODIFIERS: AtomicU8 = AtomicU8::new(0);
static USB_FLASH_TRIGGERED: AtomicBool = AtomicBool::new(false);
static BT_FLASH_PROFILE: AtomicU8 = AtomicU8::new(0xFF);

// Live user-configurable settings (updated via custom HID 0xF0 0x05)
// Brightness: 0..=100 (50 = tuned default ~24/255, 100 = 2x ~48/255)
// Flags: bit0=BT switch, bit1=USB connect, bit2=Modifiers
pub const LED_FLAG_BT: u8 = 0x01;
pub const LED_FLAG_USB: u8 = 0x02;
pub const LED_FLAG_MOD: u8 = 0x04;
pub const LED_FLAGS_ALL: u8 = LED_FLAG_BT | LED_FLAG_USB | LED_FLAG_MOD;

static LED_BRIGHTNESS: AtomicU8 = AtomicU8::new(50);
/// Brightness of the charging lamp alone, 0..=100. `LED_BRIGHTNESS` does not affect it.
static CHARGE_BRIGHTNESS: AtomicU8 = AtomicU8::new(50);
static LED_FLAGS: AtomicU8 = AtomicU8::new(LED_FLAGS_ALL);

// Packed local LEDs for the hardware task: (r0<<16)|(g0<<8)|b0 and (r1<<16)|(g1<<8)|b1
static LOCAL_LED0: AtomicU32 = AtomicU32::new(0);
static LOCAL_LED1: AtomicU32 = AtomicU32::new(0);
static LOCAL_LED_SIGNAL: Signal<RawMutex, ()> = Signal::new();
static PREWAKE_RAIL: AtomicBool = AtomicBool::new(false);

/// Wake the LED driver so it re-checks whether the rail may stay on (USB plugged/unplugged).
pub(crate) fn notify_power_source_changed() {
    LOCAL_LED_SIGNAL.signal(());
}

pub(crate) fn prewake_rail() {
    if crate::telemetry::is_usb_configured()
        && (LED_FLAGS.load(Ordering::Acquire) & LED_FLAG_MOD) != 0
        && LED_BRIGHTNESS.load(Ordering::Acquire) > 0
    {
        PREWAKE_RAIL.store(true, Ordering::Release);
        LOCAL_LED_SIGNAL.signal(());
    }
}

// Packed right-half LEDs queued for BLE split sync
static RIGHT_LED0: AtomicU32 = AtomicU32::new(0);
static RIGHT_LED1: AtomicU32 = AtomicU32::new(0);
pub(crate) static PERIPHERAL_LED_SIGNAL: Signal<RawMutex, ()> = Signal::new();

static CHARGE_BRIGHTNESS_CHANGED: AtomicBool = AtomicBool::new(false);

/// Latest battery ADC reading of this half, 0 while unknown
static BATTERY_ADC: AtomicU16 = AtomicU16::new(0);
/// `charge::Lamp` of this half
static CHARGE_LAMP: AtomicU8 = AtomicU8::new(Lamp::Off as u8);

static CENTRAL_STATE_SIGNAL: Signal<RawMutex, ()> = Signal::new();

#[inline]
fn pack_rgb(c: [u8; 3]) -> u32 {
    ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32)
}

#[inline]
fn unpack_rgb(v: u32) -> [u8; 3] {
    [((v >> 16) & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, (v & 0xFF) as u8]
}

pub(crate) fn get_brightness() -> u8 {
    LED_BRIGHTNESS.load(Ordering::Acquire)
}

pub(crate) fn get_flags() -> u8 {
    LED_FLAGS.load(Ordering::Acquire)
}

pub(crate) fn set_config(brightness: u8, flags: u8) {
    let b = brightness.min(100);
    let f = flags & LED_FLAGS_ALL;
    LED_BRIGHTNESS.store(b, Ordering::Release);
    LED_FLAGS.store(f, Ordering::Release);
    CENTRAL_STATE_SIGNAL.signal(());
}

pub(crate) fn get_charge_brightness() -> u8 {
    CHARGE_BRIGHTNESS.load(Ordering::Acquire)
}

pub(crate) fn set_charge_brightness(brightness: u8) {
    let b = brightness.min(100);
    if CHARGE_BRIGHTNESS.swap(b, Ordering::AcqRel) != b {
        CHARGE_BRIGHTNESS_CHANGED.store(true, Ordering::Release);
        PERIPHERAL_LED_SIGNAL.signal(());
        LOCAL_LED_SIGNAL.signal(());
    }
}

/// Whether the brightness of the charging lamp still has to be sent to the right half.
pub(crate) fn take_charge_brightness_changed() -> bool {
    CHARGE_BRIGHTNESS_CHANGED.swap(false, Ordering::AcqRel)
}

pub(crate) fn set_battery_adc(val: u16) {
    BATTERY_ADC.store(val, Ordering::Release);
}

/// Follow the cable and the battery of this half and choose what the charging lamp shows.
#[cfg(feature = "_nrf_ble")]
async fn watch_charging() {
    let mut monitor = ChargeMonitor::default();
    loop {
        // Also true for a charger without data lines, unlike `is_usb_configured`
        let plugged = embassy_nrf::pac::POWER.usbregstatus().read().vbusdetect();
        let battery_mv = match BATTERY_ADC.load(Ordering::Acquire) {
            0 => 0,
            val => crate::telemetry::battery_percent_and_mv(val).1,
        };
        let lamp = monitor.update(Instant::now().as_millis(), plugged, battery_mv) as u8;
        if CHARGE_LAMP.swap(lamp, Ordering::AcqRel) != lamp {
            LOCAL_LED_SIGNAL.signal(());
        }
        Timer::after_millis(CHARGE_POLL_MS).await;
    }
}

/// Colors of the charging lamp, `None` if it is off. `started` is when the pulse began.
fn charge_lamp_leds(started: &mut Option<Instant>) -> Option<[[u8; 3]; 2]> {
    let lamp = CHARGE_LAMP.load(Ordering::Acquire);
    let brightness = get_charge_brightness();
    if lamp == Lamp::Off as u8 || brightness == 0 {
        *started = None;
        return None;
    }
    // Below 3 levels there would be no visible pulse
    let peak = (CHARGE_PEAK_LEVEL as u16 * brightness as u16 / 50).max(3) as u8;
    let elapsed = started.get_or_insert_with(Instant::now).elapsed().as_millis();
    if lamp == Lamp::Full as u8 {
        return Some([full_glow(elapsed, peak); 2]);
    }
    // The first LED of either chain is the inner one
    Some([0, 1].map(|led| illumination(elapsed, led, peak)))
}

fn scale_rgb(c: [u8; 3], brightness: u8) -> [u8; 3] {
    if brightness == 0 {
        return COLOR_OFF;
    }
    let scale = |ch: u8| -> u8 {
        if ch == 0 {
            0
        } else {
            // 50 -> 1.0x, 100 -> 2.0x; keep at least 1 so dim colors stay visible
            let v = (ch as u32 * brightness as u32 + 25) / 50;
            v.clamp(1, 255) as u8
        }
    };
    [scale(c[0]), scale(c[1]), scale(c[2])]
}

pub(crate) fn set_modifiers(mods: u8) {
    if MODIFIERS.swap(mods, Ordering::Release) != mods {
        CENTRAL_STATE_SIGNAL.signal(());
    }
}

pub(crate) fn notify_usb_connected() {
    USB_FLASH_TRIGGERED.store(true, Ordering::Release);
    CENTRAL_STATE_SIGNAL.signal(());
}

pub(crate) fn notify_bt_profile(profile: u8) {
    BT_FLASH_PROFILE.store(profile, Ordering::Release);
    CENTRAL_STATE_SIGNAL.signal(());
}

pub(crate) fn set_local_leds(rgb6: [u8; 6]) {
    let l0 = pack_rgb([rgb6[0], rgb6[1], rgb6[2]]);
    let l1 = pack_rgb([rgb6[3], rgb6[4], rgb6[5]]);
    let o0 = LOCAL_LED0.swap(l0, Ordering::Release);
    let o1 = LOCAL_LED1.swap(l1, Ordering::Release);
    if o0 != l0 || o1 != l1 {
        LOCAL_LED_SIGNAL.signal(());
    }
}

pub(crate) fn get_right_leds_bytes() -> [u8; 6] {
    let c0 = unpack_rgb(RIGHT_LED0.load(Ordering::Acquire));
    let c1 = unpack_rgb(RIGHT_LED1.load(Ordering::Acquire));
    [c0[0], c0[1], c0[2], c1[0], c1[1], c1[2]]
}

fn compute_4_leds(bt_active: Option<u8>, usb_active: bool, mods: u8, brightness: u8, flags: u8) -> [[u8; 3]; 4] {
    if brightness == 0 {
        return [COLOR_OFF; 4];
    }

    // 1. BT profile switch takes highest priority
    if (flags & LED_FLAG_BT) != 0
        && let Some(slot) = bt_active
    {
        if slot < 4 {
            let mut out = [scale_rgb(COLOR_BT_INACTIVE, brightness); 4];
            out[slot as usize] = scale_rgb(COLOR_BT_ACTIVE, brightness);
            return out;
        }
        return [scale_rgb(COLOR_BT_OVERFLOW, brightness); 4];
    }

    // 2. USB connected splash
    if (flags & LED_FLAG_USB) != 0 && usb_active {
        return [scale_rgb(COLOR_USB, brightness); 4];
    }

    // 3. Real-time modifier indicators (Shift, Ctrl, Alt, GUI)
    if (flags & LED_FLAG_MOD) != 0 && mods != 0 {
        return [
            if (mods & 0x22) != 0 { scale_rgb(COLOR_MOD_SHIFT, brightness) } else { COLOR_OFF },
            if (mods & 0x11) != 0 { scale_rgb(COLOR_MOD_CTRL, brightness) } else { COLOR_OFF },
            if (mods & 0x44) != 0 { scale_rgb(COLOR_MOD_ALT, brightness) } else { COLOR_OFF },
            if (mods & 0x88) != 0 { scale_rgb(COLOR_MOD_GUI, brightness) } else { COLOR_OFF },
        ];
    }

    // 4. Idle: completely dark
    [COLOR_OFF; 4]
}

fn apply_4_leds(leds: [[u8; 3]; 4], last_right: &mut [u8; 6]) {
    let (l0, l1) = if REVERSE_LEFT_ORDER {
        (leds[1], leds[0])
    } else {
        (leds[0], leds[1])
    };
    let (r0, r1) = if REVERSE_RIGHT_ORDER {
        (leds[3], leds[2])
    } else {
        (leds[2], leds[3])
    };

    set_local_leds([l0[0], l0[1], l0[2], l1[0], l1[1], l1[2]]);

    let right_bytes = [r0[0], r0[1], r0[2], r1[0], r1[1], r1[2]];
    if right_bytes != *last_right {
        *last_right = right_bytes;
        RIGHT_LED0.store(pack_rgb(r0), Ordering::Release);
        RIGHT_LED1.store(pack_rgb(r1), Ordering::Release);
        PERIPHERAL_LED_SIGNAL.signal(());
    }
}

/// Runs on Central (Left half): coordinates all 4 LEDs and drives Left LEDs directly.
pub(crate) async fn run_central_led_manager() {
    let logic_task = async {
        let mut bt_flash: Option<(u8, Instant)> = None;
        let mut usb_deadline: Option<Instant> = None;
        let mut last_right = [0u8; 6];

        loop {
            let now = Instant::now();

            // Consume pending triggers
            let bt_req = BT_FLASH_PROFILE.swap(0xFF, Ordering::AcqRel);
            if bt_req != 0xFF {
                bt_flash = Some((bt_req, now + Duration::from_millis(BT_SHOW_MS)));
            }
            if USB_FLASH_TRIGGERED.swap(false, Ordering::AcqRel) {
                usb_deadline = Some(now + Duration::from_millis(USB_SHOW_MS));
            }

            // Expire finished timers
            if let Some((_, dl)) = bt_flash
                && now >= dl
            {
                bt_flash = None;
            }
            if let Some(dl) = usb_deadline
                && now >= dl
            {
                usb_deadline = None;
            }

            let mods = MODIFIERS.load(Ordering::Acquire);
            let brightness = LED_BRIGHTNESS.load(Ordering::Acquire);
            let flags = LED_FLAGS.load(Ordering::Acquire);
            let leds = compute_4_leds(bt_flash.map(|(s, _)| s), usb_deadline.is_some(), mods, brightness, flags);
            apply_4_leds(leds, &mut last_right);

            // Compute next wakeup deadline
            let next_dl = match (bt_flash.map(|(_, d)| d), usb_deadline) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };

            if let Some(dl) = next_dl {
                let _ = select(CENTRAL_STATE_SIGNAL.wait(), Timer::at(dl)).await;
            } else {
                CENTRAL_STATE_SIGNAL.wait().await;
            }
        }
    };

    join(logic_task, run_led_driver(true)).await;
}

/// Drives the LEDs of this half, including its charging lamp.
pub(crate) async fn run_led_driver(is_left: bool) {
    #[cfg(feature = "_nrf_ble")]
    join(drive_strip(is_left), watch_charging()).await;
    #[cfg(not(feature = "_nrf_ble"))]
    drive_strip(is_left).await;
}

/// Drives the local 2-LED WS2812 strip via nRF52840 SPIM3 EasyDMA (no interrupt masking).
async fn drive_strip(is_left: bool) {
    #[cfg(feature = "_nrf_ble")]
    {
        let (data_pin, power_pin) = if is_left {
            (LEFT_DATA_PIN, LEFT_POWER_PIN)
        } else {
            (RIGHT_DATA_PIN, RIGHT_POWER_PIN)
        };

        let mut rail_on = false;
        let mut last_sent: [[u8; 3]; 2] = [[0; 3]; 2];
        let mut pulse_started: Option<Instant> = None;

        // Start with power rail cleanly OFF
        set_gpio_low_output(power_pin);
        set_gpio_low_output(data_pin);

        loop {
            let c0 = unpack_rgb(LOCAL_LED0.load(Ordering::Acquire));
            let c1 = unpack_rgb(LOCAL_LED1.load(Ordering::Acquire));
            // The charging lamp shows only while nothing else is lit
            let lamp = if c0 == COLOR_OFF && c1 == COLOR_OFF {
                charge_lamp_leds(&mut pulse_started)
            } else {
                pulse_started = None;
                None
            };
            let target = lamp.unwrap_or([c0, c1]);
            let all_off = target == [COLOR_OFF; 2];

            if !all_off {
                if !rail_on {
                    set_gpio_high_output(power_pin);
                    rail_on = true;
                    Timer::after_millis(POWER_UP_SETTLE_MS).await;
                    // The LEDs power up dark. Start over in case the color changed during rail startup
                    last_sent = [COLOR_OFF, COLOR_OFF];
                    continue;
                }
                if target != last_sent {
                    send_ws2812_spim3(data_pin, target);
                    last_sent = target;
                }
                if pulse_started.is_some() {
                    let _ = select(LOCAL_LED_SIGNAL.wait(), Timer::after_millis(CHARGE_FRAME_MS)).await;
                } else {
                    LOCAL_LED_SIGNAL.wait().await;
                }
            } else if PREWAKE_RAIL.swap(false, Ordering::AcqRel) && !rail_on {
                // Warm up the WS2812 power rail during debounce/de-skew so modifier LEDs light instantly.
                // With the rail already on, fall through instead: lit LEDs still need their OFF frame.
                set_gpio_high_output(power_pin);
                rail_on = true;
                last_sent = [COLOR_OFF, COLOR_OFF];
                match select(LOCAL_LED_SIGNAL.wait(), Timer::after_millis(POWER_OFF_IDLE_MS)).await {
                    Either::First(()) => continue,
                    Either::Second(()) => {
                        if !(is_left && crate::telemetry::is_usb_configured()) {
                            disable_spim3();
                            set_gpio_low_output(data_pin);
                            set_gpio_low_output(power_pin);
                            rail_on = false;
                        }
                    }
                }
            } else if rail_on {
                if last_sent != [COLOR_OFF, COLOR_OFF] {
                    send_ws2812_spim3(data_pin, [COLOR_OFF, COLOR_OFF]);
                    last_sent = [COLOR_OFF, COLOR_OFF];
                    // Send one confirmation OFF frame after 120ms to clear any latched WS2812 glitch
                    if matches!(
                        select(LOCAL_LED_SIGNAL.wait(), Timer::after_millis(120)).await,
                        Either::First(())
                    ) {
                        continue;
                    }
                    let c0 = unpack_rgb(LOCAL_LED0.load(Ordering::Acquire));
                    let c1 = unpack_rgb(LOCAL_LED1.load(Ordering::Acquire));
                    if c0 == COLOR_OFF && c1 == COLOR_OFF {
                        send_ws2812_spim3(data_pin, [COLOR_OFF, COLOR_OFF]);
                    } else {
                        continue;
                    }
                }
                // On USB, keep the left LED rail energized so modifier LEDs always respond in 0ms
                if is_left && crate::telemetry::is_usb_configured() {
                    LOCAL_LED_SIGNAL.wait().await;
                    continue;
                }
                match select(LOCAL_LED_SIGNAL.wait(), Timer::after_millis(POWER_OFF_IDLE_MS)).await {
                    Either::First(()) => continue,
                    Either::Second(()) => {
                        if !(is_left && crate::telemetry::is_usb_configured()) {
                            // Cut EXT_POWER rail completely after idle timeout
                            disable_spim3();
                            set_gpio_low_output(data_pin);
                            set_gpio_low_output(power_pin);
                            rail_on = false;
                        }
                    }
                }
            } else {
                LOCAL_LED_SIGNAL.wait().await;
            }
        }
    }

    #[cfg(not(feature = "_nrf_ble"))]
    {
        let _ = is_left;
        core::future::pending::<()>().await;
    }
}

#[cfg(feature = "_nrf_ble")]
fn set_gpio_high_output(pin: u8) {
    use embassy_nrf::pac::{P0, gpio::vals};
    let p0 = P0;
    p0.outset().write(|w| w.set_pin(pin as usize, true));
    p0.pin_cnf(pin as usize).write(|w| {
        w.set_dir(vals::Dir::OUTPUT);
        w.set_input(vals::Input::DISCONNECT);
        w.set_pull(vals::Pull::DISABLED);
        w.set_drive(vals::Drive::S0S1);
    });
}

#[cfg(feature = "_nrf_ble")]
fn set_gpio_low_output(pin: u8) {
    use embassy_nrf::pac::{P0, gpio::vals};
    let p0 = P0;
    p0.outclr().write(|w| w.set_pin(pin as usize, true));
    p0.pin_cnf(pin as usize).write(|w| {
        w.set_dir(vals::Dir::OUTPUT);
        w.set_input(vals::Input::DISCONNECT);
        w.set_pull(vals::Pull::DISABLED);
        w.set_drive(vals::Drive::S0S1);
    });
}

#[cfg(feature = "_nrf_ble")]
fn disable_spim3() {
    use embassy_nrf::pac::{SPIM3, spim::vals};
    SPIM3.enable().write(|w| w.set_enable(vals::Enable::DISABLED));
}

#[cfg(feature = "_nrf_ble")]
static mut WS2812_TX_BUF: [u8; 4 + 24 + 64] = [0u8; 4 + 24 + 64];

#[cfg(feature = "_nrf_ble")]
fn send_ws2812_spim3(data_pin: u8, leds: [[u8; 3]; 2]) {
    use core::sync::atomic::compiler_fence;
    use embassy_nrf::pac::{P0, SPIM3, gpio::vals as gvals, shared::regs::Psel, spim::vals};

    // 4 MHz SPIM3: 250ns/bit -> 2 WS2812 bits per byte (1 = 0b1110, 0 = 0b1000)
    // 4 leading zero bytes + 24 data bytes (2 LEDs * GRB) + 64 trailing reset zero bytes (128us LOW)
    let tx_ptr = unsafe { core::ptr::addr_of_mut!(WS2812_TX_BUF) };
    let tx = unsafe { &mut *tx_ptr };
    tx.fill(0);
    let mut idx = 4;
    for rgb in leds {
        // Cornix WS2812 uses GRB byte order
        for byte in [rgb[1], rgb[0], rgb[2]] {
            for pair in 0..4 {
                let shift = 6 - pair * 2;
                let hi = if ((byte >> (shift + 1)) & 1) != 0 { 0b1110u8 } else { 0b1000u8 };
                let lo = if ((byte >> shift) & 1) != 0 { 0b1110u8 } else { 0b1000u8 };
                tx[idx] = (hi << 4) | lo;
                idx += 1;
            }
        }
    }

    // Ensure high-drive output for crisp WS2812 signal edges
    P0.outclr().write(|w| w.set_pin(data_pin as usize, true));
    P0.pin_cnf(data_pin as usize).write(|w| {
        w.set_dir(gvals::Dir::OUTPUT);
        w.set_input(gvals::Input::DISCONNECT);
        w.set_pull(gvals::Pull::DISABLED);
        w.set_drive(gvals::Drive::H0H1);
    });

    let r = SPIM3;
    r.enable().write(|w| w.set_enable(vals::Enable::DISABLED));
    r.psel().sck().write_value(Psel(0xFFFF_FFFF));
    r.psel().miso().write_value(Psel(0xFFFF_FFFF));
    r.psel().mosi().write_value(Psel(data_pin as u32));
    r.config().write(|w| {
        w.set_order(vals::Order::MSB_FIRST);
        w.set_cpol(vals::Cpol::ACTIVE_HIGH);
        w.set_cpha(vals::Cpha::LEADING);
    });
    r.frequency().write(|w| w.set_frequency(vals::Frequency::M4));
    r.orc().write(|w| w.set_orc(0));
    r.enable().write(|w| w.set_enable(vals::Enable::ENABLED));

    compiler_fence(Ordering::SeqCst);
    r.txd().ptr().write_value(tx.as_ptr() as u32);
    r.txd().maxcnt().write(|w| w.set_maxcnt(tx.len() as u16));
    r.events_end().write_value(0);
    r.tasks_start().write_value(1);
    // 92 bytes @ 4MHz takes only ~184us via DMA
    while r.events_end().read() == 0 {}
    r.events_end().write_value(0);
    compiler_fence(Ordering::SeqCst);

    // Release MOSI back to rock-solid LOW GPIO between frames so reset pulse never glitches
    r.enable().write(|w| w.set_enable(vals::Enable::DISABLED));
    P0.outclr().write(|w| w.set_pin(data_pin as usize, true));
}
