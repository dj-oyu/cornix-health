//! Lightweight telemetry state & command handler for cornix-health.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering};

use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, with_deadline};

use crate::RawMutex;
use crate::event::KeyboardEvent;
use crate::key_timing::{OrderQueue, Side};

pub const HEALTH_MAGIC: u8 = 0xF0;
pub const HEALTH_PROTOCOL_VERSION: u8 = 1;

pub const CMD_GET_HEALTH: u8 = 0x01;
pub const CMD_SET_BLE_PROFILE: u8 = 0x02;
pub const CMD_SET_CONNECTION_TYPE: u8 = 0x03;
pub const CMD_SET_CENTRAL_DELAY: u8 = 0x04;
pub const CMD_SET_LED_CONFIG: u8 = 0x05;
pub const CMD_TAP_STATS: u8 = 0x06;
pub const CMD_PUSH_EVENT: u8 = 0x10;

pub const MAX_CENTRAL_DELAY_MS: u8 = 20;
const DEFAULT_CENTRAL_DELAY_MS: u8 = 5;
/// Hold while the split link runs at its 20ms idle interval.
///
/// This is the middle of the right half's 0..=20ms radio delay, not its maximum: for keys without a
/// time, a hold longer than the actual delay lets a right-half key overtake an earlier left-half key.
const SLOW_LINK_CENTRAL_DELAY_MS: u8 = 10;
/// Upper limit of the hold while the split link runs at its fast interval (one 2ms interval plus margin).
const FAST_LINK_CENTRAL_DELAY_MS: u8 = 3;

static IS_CENTRAL: AtomicBool = AtomicBool::new(false);
static CENTRAL_DELAY_MS: AtomicU8 = AtomicU8::new(DEFAULT_CENTRAL_DELAY_MS);
static SPLIT_LINK_SLOW: AtomicBool = AtomicBool::new(false);

// Live Tap Dance (Morse) telemetry state
static MORSE_STATE: AtomicU8 = AtomicU8::new(0);
static MORSE_INDEX: AtomicU8 = AtomicU8::new(0xFF);
static MORSE_PATTERN: AtomicU16 = AtomicU16::new(1);
static MORSE_RESOLVED_PATTERN: AtomicU16 = AtomicU16::new(1);
static MORSE_REM_MS: AtomicU16 = AtomicU16::new(0);
static MORSE_TOTAL_DIV2: AtomicU8 = AtomicU8::new(0);

pub(crate) fn set_morse_resolved_pattern(pattern: u16) {
    MORSE_RESOLVED_PATTERN.store(pattern, Ordering::Release);
}

pub(crate) fn update_morse(state: u8, index: u8, pattern: u16, rem_ms: u16, total_ms: u16) {
    let total_div2 = (total_ms / 2).min(255) as u8;
    let o_s = MORSE_STATE.swap(state, Ordering::Release);
    let o_i = MORSE_INDEX.swap(index, Ordering::Release);
    let effective_pattern = if state == 4 && pattern <= 1 {
        let resolved = MORSE_RESOLVED_PATTERN.load(Ordering::Acquire);
        if resolved > 1 { resolved } else { MORSE_PATTERN.load(Ordering::Acquire) }
    } else {
        if state == 0 {
            MORSE_RESOLVED_PATTERN.store(1, Ordering::Release);
        }
        pattern
    };
    let o_p = MORSE_PATTERN.swap(effective_pattern, Ordering::Release);
    MORSE_REM_MS.store(rem_ms, Ordering::Release);
    MORSE_TOTAL_DIV2.store(total_div2, Ordering::Release);
    if o_s != state || o_i != index || o_p != effective_pattern {
        notify_changed();
    }
}
/// Key events of both halves with the time they were typed, on their way to `run_key_order`
static KEY_ORDER_CHANNEL: Channel<RawMutex, (Instant, Side, KeyboardEvent), 16> = Channel::new();
/// Key events of the peripheral half with the time they were typed, on their way to the central
pub(crate) static TIMED_KEY_CHANNEL: Channel<RawMutex, (Instant, KeyboardEvent), 16> = Channel::new();

pub fn mark_central() {
    IS_CENTRAL.store(true, Ordering::Release);
}

pub fn get_central_delay_ms() -> u8 {
    CENTRAL_DELAY_MS.load(Ordering::Acquire)
}

pub(crate) fn set_split_link_slow(slow: bool) {
    SPLIT_LINK_SLOW.store(slow, Ordering::Release);
}

#[cfg(all(feature = "split", feature = "_ble"))]
fn split_interval_us() -> u32 {
    crate::split::ble::link::interval_us()
}
#[cfg(not(all(feature = "split", feature = "_ble")))]
fn split_interval_us() -> u32 {
    0
}

/// How long key events are held after they were typed, to wait for earlier ones of the other half.
/// This is the configured value, shorter on a fast split link and longer on a slow one.
/// 0 (de-skew disabled) stays 0.
fn effective_central_delay() -> Duration {
    let delay = get_central_delay_ms();
    let interval = split_interval_us();
    let ms = if delay == 0 {
        0
    } else if SPLIT_LINK_SLOW.load(Ordering::Acquire) || interval > 10_000 {
        delay.max(SLOW_LINK_CENTRAL_DELAY_MS)
    } else if (1..=3_000).contains(&interval) {
        delay.min(FAST_LINK_CENTRAL_DELAY_MS)
    } else {
        delay
    };
    Duration::from_millis(ms as u64)
}

pub fn set_central_delay_ms(ms: u8) {
    let clamped = ms.min(MAX_CENTRAL_DELAY_MS);
    let old = CENTRAL_DELAY_MS.swap(clamped, Ordering::Release);
    if old != clamped {
        notify_changed();
    }
}

/// Send a key event of this half on its way, stamped with the current time.
pub async fn send_local_key_event(event: KeyboardEvent) {
    let now = Instant::now();
    if IS_CENTRAL.load(Ordering::Acquire) {
        if event.pressed {
            crate::cornix_led::prewake_rail();
        }
        KEY_ORDER_CHANNEL.send((now, Side::Central, event)).await;
    } else {
        TIMED_KEY_CHANNEL.send((now, event)).await;
    }
}

/// Queue a key event received from the peripheral half. `typed` is the time it was typed, if known.
#[cfg(feature = "split")]
pub(crate) async fn send_peripheral_key_event(event: KeyboardEvent, typed: Option<Instant>) {
    let now = Instant::now();
    if typed.is_some() {
        KEY_TIMES_SEEN.store(true, Ordering::Release);
    }
    // Without a usable time the event is due right away
    let time = typed.map_or(now.saturating_sub(effective_central_delay()), |t| t.min(now));
    KEY_ORDER_CHANNEL.send((time, Side::Peripheral, event)).await;
}

/// Merge the key events of both halves in the order they were typed. Runs on the central half.
pub(crate) async fn run_key_order() {
    let mut queue = OrderQueue::<KeyboardEvent, 16>::new();
    loop {
        let received = match queue.oldest() {
            None => Some(KEY_ORDER_CHANNEL.receive().await),
            Some(oldest) => {
                let due = Instant::from_micros(oldest) + effective_central_delay();
                with_deadline(due, KEY_ORDER_CHANNEL.receive()).await.ok()
            }
        };
        // Sort in everything that has arrived before releasing anything
        let mut next = received;
        while let Some((time, side, event)) = next {
            queue.push(time.as_micros(), side, event);
            next = if queue.is_full() { None } else { KEY_ORDER_CHANNEL.try_receive().ok() };
        }
        while let Some(oldest) = queue.oldest() {
            if !queue.is_full() && Instant::from_micros(oldest) + effective_central_delay() > Instant::now() {
                break;
            }
            if let Some(event) = queue.pop() {
                crate::channel::KEY_EVENT_CHANNEL.send(event).await;
            }
        }
    }
}

static CENTRAL_BATTERY_PCT: AtomicU8 = AtomicU8::new(0xFF);
static CENTRAL_BATTERY_MV: AtomicU16 = AtomicU16::new(0);
static PERIPHERAL_BATTERY_PCT: AtomicU8 = AtomicU8::new(0xFF);
static PERIPHERAL_BATTERY_MV: AtomicU16 = AtomicU16::new(0);
static PERIPHERAL_CONNECTED: AtomicBool = AtomicBool::new(false);
/// Since the peripheral connected: the fast interval was reached / a key arrived with its time
static FAST_LINK_SEEN: AtomicBool = AtomicBool::new(false);
static KEY_TIMES_SEEN: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_fast_link_seen() {
    if !FAST_LINK_SEEN.swap(true, Ordering::Release) {
        notify_changed();
    }
}

static ACTIVE_LAYER: AtomicU8 = AtomicU8::new(0);
static DEFAULT_LAYER: AtomicU8 = AtomicU8::new(0);
static LAYER_MASK: AtomicU16 = AtomicU16::new(0);

static BLE_HOST_CONNECTED: AtomicBool = AtomicBool::new(false);
static USB_CONFIGURED: AtomicBool = AtomicBool::new(false);

static ADC_DIVIDER_MEASURED: AtomicU32 = AtomicU32::new(2000);
static ADC_DIVIDER_TOTAL: AtomicU32 = AtomicU32::new(2806);

pub(crate) static TELEMETRY_CHANGED: Signal<RawMutex, ()> = Signal::new();

/// Same as [`TELEMETRY_CHANGED`], for the companion app over BLE: a signal wakes only one task.
pub(crate) static APP_TELEMETRY_CHANGED: Signal<RawMutex, ()> = Signal::new();

pub(crate) fn notify_changed() {
    TELEMETRY_CHANGED.signal(());
    APP_TELEMETRY_CHANGED.signal(());
}

pub(crate) fn set_adc_divider(measured: u32, total: u32) {
    if measured > 0 && total > 0 {
        ADC_DIVIDER_MEASURED.store(measured, Ordering::Relaxed);
        ADC_DIVIDER_TOTAL.store(total, Ordering::Relaxed);
    }
}

pub(crate) fn battery_percent_and_mv(val: u16) -> (u8, u16) {
    let v = val as i32;
    let mut measured = ADC_DIVIDER_MEASURED.load(Ordering::Relaxed) as i32;
    let mut total = ADC_DIVIDER_TOTAL.load(Ordering::Relaxed) as i32;
    if measured <= 0 || total <= 0 {
        measured = 1;
        total = 1;
    }
    if 500 < v && v < 1000 {
        // VDDH/5 internal measurement range
        measured = 1;
        total = 5;
    }
    let mv = ((v as i64) * 3600 * (total as i64) / (4096 * (measured as i64))).clamp(0, u16::MAX as i64) as u16;
    let pct = if v > 4755_i32 * measured / total {
        100_u8
    } else if v < 4055_i32 * measured / total {
        0_u8
    } else {
        ((v * total / measured - 4055) / 7) as u8
    };
    (pct, mv)
}

pub(crate) fn update_central_battery(adc_val: u16) {
    let (pct, mv) = battery_percent_and_mv(adc_val);
    let old_pct = CENTRAL_BATTERY_PCT.swap(pct, Ordering::Release);
    let old_mv = CENTRAL_BATTERY_MV.swap(mv, Ordering::Release);
    if old_pct != pct || old_mv.abs_diff(mv) >= 15 {
        notify_changed();
    }
}

pub(crate) fn update_peripheral_battery(peri_id: usize, adc_val: u16) {
    if peri_id != 0 {
        return;
    }
    let (pct, mv) = battery_percent_and_mv(adc_val);
    let old_pct = PERIPHERAL_BATTERY_PCT.swap(pct, Ordering::Release);
    let old_mv = PERIPHERAL_BATTERY_MV.swap(mv, Ordering::Release);
    if old_pct != pct || old_mv.abs_diff(mv) >= 15 {
        notify_changed();
    }
}

pub(crate) fn set_peripheral_connected(peri_id: usize, connected: bool) {
    if peri_id != 0 {
        return;
    }
    let old = PERIPHERAL_CONNECTED.swap(connected, Ordering::Release);
    FAST_LINK_SEEN.store(false, Ordering::Release);
    KEY_TIMES_SEEN.store(false, Ordering::Release);
    if old != connected {
        notify_changed();
    }
}

pub(crate) fn update_layer(active: u8, default: u8, mask: u16) {
    let o1 = ACTIVE_LAYER.swap(active, Ordering::Release);
    let o2 = DEFAULT_LAYER.swap(default, Ordering::Release);
    let o3 = LAYER_MASK.swap(mask, Ordering::Release);
    if o1 != active || o2 != default || o3 != mask {
        notify_changed();
    }
}

pub(crate) fn set_ble_host_connected(connected: bool) {
    let old = BLE_HOST_CONNECTED.swap(connected, Ordering::Release);
    if old != connected {
        notify_changed();
    }
}

pub(crate) fn set_usb_configured(configured: bool) {
    let old = USB_CONFIGURED.swap(configured, Ordering::Release);
    if old != configured {
        // The LED rail stays on while USB powered; let the driver re-evaluate it
        crate::cornix_led::notify_power_source_changed();
        notify_changed();
    }
}

pub(crate) fn is_usb_configured() -> bool {
    USB_CONFIGURED.load(Ordering::Acquire)
}

pub(crate) fn build_packet(cmd: u8, status: u8) -> [u8; 32] {
    let mut pkt = [0u8; 32];
    pkt[0] = HEALTH_MAGIC;
    pkt[1] = cmd;
    pkt[2] = HEALTH_PROTOCOL_VERSION;
    pkt[3] = ACTIVE_LAYER.load(Ordering::Acquire);
    pkt[4] = DEFAULT_LAYER.load(Ordering::Acquire);
    let mask = LAYER_MASK.load(Ordering::Acquire).to_le_bytes();
    pkt[5] = mask[0];
    pkt[6] = mask[1];

    pkt[7] = CENTRAL_BATTERY_PCT.load(Ordering::Acquire);
    let l_mv = CENTRAL_BATTERY_MV.load(Ordering::Acquire).to_le_bytes();
    pkt[8] = l_mv[0];
    pkt[9] = l_mv[1];

    pkt[10] = PERIPHERAL_BATTERY_PCT.load(Ordering::Acquire);
    let r_mv = PERIPHERAL_BATTERY_MV.load(Ordering::Acquire).to_le_bytes();
    pkt[11] = r_mv[0];
    pkt[12] = r_mv[1];

    pkt[13] = crate::state::get_connection_type() as u8;
    #[cfg(feature = "_ble")]
    {
        pkt[14] = crate::ble::ACTIVE_PROFILE.load(Ordering::Acquire);
        pkt[15] = crate::NUM_BLE_PROFILE as u8;
    }

    let mut flags = 0u8;
    if PERIPHERAL_CONNECTED.load(Ordering::Acquire) {
        flags |= 0x01;
    }
    if BLE_HOST_CONNECTED.load(Ordering::Acquire) {
        flags |= 0x02;
    }
    if USB_CONFIGURED.load(Ordering::Acquire) {
        flags |= 0x04;
    }
    if FAST_LINK_SEEN.load(Ordering::Acquire) {
        flags |= 0x08;
    }
    if KEY_TIMES_SEEN.load(Ordering::Acquire) {
        flags |= 0x10;
    }
    pkt[16] = flags;
    pkt[17] = status;

    let uptime = Instant::now().as_secs() as u32;
    pkt[18..22].copy_from_slice(&uptime.to_le_bytes());
    pkt[22] = CENTRAL_DELAY_MS.load(Ordering::Acquire);
    pkt[23] = crate::cornix_led::get_brightness();
    pkt[24] = crate::cornix_led::get_flags();
    pkt[25] = MORSE_STATE.load(Ordering::Acquire);
    pkt[26] = MORSE_INDEX.load(Ordering::Acquire);
    let mp = MORSE_PATTERN.load(Ordering::Acquire).to_le_bytes();
    pkt[27] = mp[0];
    pkt[28] = mp[1];
    let mr = MORSE_REM_MS.load(Ordering::Acquire).to_le_bytes();
    pkt[29] = mr[0];
    pkt[30] = mr[1];
    pkt[31] = MORSE_TOTAL_DIV2.load(Ordering::Acquire);

    pkt
}

/// Requests accepted from the companion app over BLE.
///
/// Any app on the paired phone can use this service, so it only reads the keymap. Keymap writes,
/// macros (they may hold passwords), matrix state, unlock and bootloader commands stay refused.
pub(crate) fn is_app_command_allowed(req: &[u8; 32]) -> bool {
    match req[0] {
        HEALTH_MAGIC => matches!(
            req[1],
            CMD_GET_HEALTH
                | CMD_SET_BLE_PROFILE
                | CMD_SET_CONNECTION_TYPE
                | CMD_SET_CENTRAL_DELAY
                | CMD_SET_LED_CONFIG
        ),
        // Protocol version, layer count
        0x01 | 0x11 => true,
        // Keymap buffer: 4 header bytes leave room for 28
        0x12 => req[3] <= 28,
        // Vial: encoder, then number of dynamic entries / tap dance / combo
        0xFE => match req[1] {
            0x03 => true,
            0x0D => matches!(req[2], 0x00 | 0x01 | 0x03),
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn handle_command(req: &[u8]) -> [u8; 32] {
    if req.len() < 2 || req[0] != HEALTH_MAGIC {
        return build_packet(req.get(1).copied().unwrap_or(0), 1);
    }
    let cmd = req[1];
    if cmd == CMD_TAP_STATS {
        return crate::tap_stats::handle_command(req);
    }
    let status = match cmd {
        CMD_GET_HEALTH => 0,
        CMD_SET_BLE_PROFILE => {
            #[cfg(feature = "_ble")]
            {
                let profile = req.get(2).copied().unwrap_or(0xFF);
                let switch_to_ble = req.get(3).copied().unwrap_or(0) != 0;
                if (profile as usize) < crate::NUM_BLE_PROFILE {
                    let action = if switch_to_ble {
                        crate::ble::profile::BleProfileAction::SwitchProfileToBle(profile)
                    } else {
                        crate::ble::profile::BleProfileAction::SwitchProfile(profile)
                    };
                    if crate::channel::BLE_PROFILE_CHANNEL.try_send(action).is_ok() {
                        0
                    } else {
                        2
                    }
                } else {
                    1
                }
            }
            #[cfg(not(feature = "_ble"))]
            {
                1
            }
        }
        CMD_SET_CONNECTION_TYPE => {
            #[cfg(feature = "_ble")]
            {
                let mode = req.get(2).copied().unwrap_or(2);
                if mode <= 2 {
                    let action = crate::ble::profile::BleProfileAction::SetConnectionType(mode);
                    if crate::channel::BLE_PROFILE_CHANNEL.try_send(action).is_ok() {
                        0
                    } else {
                        2
                    }
                } else {
                    1
                }
            }
            #[cfg(not(feature = "_ble"))]
            {
                1
            }
        }
        CMD_SET_CENTRAL_DELAY => {
            if let Some(&ms) = req.get(2) {
                if ms <= MAX_CENTRAL_DELAY_MS {
                    set_central_delay_ms(ms);
                    0
                } else {
                    1
                }
            } else {
                1
            }
        }
        CMD_SET_LED_CONFIG => {
            if let (Some(&brightness), Some(&flags)) = (req.get(2), req.get(3)) {
                crate::cornix_led::set_config(brightness, flags);
                // Optional charging lamp brightness + 1. 0 keeps it, as sent by older apps.
                if let Some(b) = req.get(5).and_then(|b| b.checked_sub(1)) {
                    crate::cornix_led::set_charge_brightness(b);
                }
                // Optional preview trigger: 1 = USB flash, 2 = BT slot bar
                match req.get(4).copied().unwrap_or(0) {
                    1 => crate::cornix_led::notify_usb_connected(),
                    2 => {
                        #[cfg(feature = "_ble")]
                        let slot = crate::ble::ACTIVE_PROFILE.load(Ordering::Acquire);
                        #[cfg(not(feature = "_ble"))]
                        let slot = 0;
                        crate::cornix_led::notify_bt_profile(slot);
                    }
                    _ => {}
                }
                notify_changed();
                0
            } else {
                1
            }
        }
        _ => 1,
    };
    build_packet(cmd, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(bytes: &[u8]) -> bool {
        let mut req = [0u8; 32];
        req[..bytes.len()].copy_from_slice(bytes);
        is_app_command_allowed(&req)
    }

    #[test]
    fn app_can_read_state_and_keymap() {
        for req in [
            &[HEALTH_MAGIC, CMD_GET_HEALTH][..],
            &[HEALTH_MAGIC, CMD_SET_LED_CONFIG, 50, 7],
            &[0x11],
            &[0x12, 0, 0, 28],
            &[0xFE, 0x03, 0, 1],
            &[0xFE, 0x0D, 0x00],
            &[0xFE, 0x0D, 0x01, 3],
            &[0xFE, 0x0D, 0x03, 3],
        ] {
            assert!(allowed(req), "{req:02X?}");
        }
    }

    #[test]
    fn app_cannot_write_or_read_secrets() {
        for req in [
            &[HEALTH_MAGIC, CMD_TAP_STATS][..],
            &[0x02, 0x03],       // matrix state
            &[0x05, 0, 0, 0],    // set keycode
            &[0x06],             // keymap reset
            &[0x0A],             // eeprom reset
            &[0x0B],             // bootloader
            &[0x0E, 0, 0, 28],   // macros
            &[0x12, 0, 0, 29],   // oversized read
            &[0x13, 0, 0, 28],   // set keymap buffer
            &[0xFE, 0x04],       // set encoder
            &[0xFE, 0x06],       // unlock
            &[0xFE, 0x0D, 0x02], // set tap dance
            &[0xFE, 0x0D, 0x04], // set combo
        ] {
            assert!(!allowed(req), "{req:02X?}");
        }
    }
}
