//! Lightweight telemetry state & command handler for cornix-health.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering};

use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant};

use crate::RawMutex;
use crate::event::KeyboardEvent;

pub const HEALTH_MAGIC: u8 = 0xF0;
pub const HEALTH_PROTOCOL_VERSION: u8 = 1;

pub const CMD_GET_HEALTH: u8 = 0x01;
pub const CMD_SET_BLE_PROFILE: u8 = 0x02;
pub const CMD_SET_CONNECTION_TYPE: u8 = 0x03;
pub const CMD_SET_CENTRAL_DELAY: u8 = 0x04;
pub const CMD_SET_LED_CONFIG: u8 = 0x05;
pub const CMD_PUSH_EVENT: u8 = 0x10;

pub const MAX_CENTRAL_DELAY_MS: u8 = 20;
const DEFAULT_CENTRAL_DELAY_MS: u8 = 5;
/// Minimum de-skew while the left half also serves a BLE host. Both links share one radio, so a
/// right-half key can lose a 7.5ms event to the host link and arrive one interval late.
const BLE_HOST_CENTRAL_DELAY_MS: u8 = 15;
/// De-skew while the split link runs at its 20ms idle interval (one interval plus margin).
const SLOW_LINK_CENTRAL_DELAY_MS: u8 = 25;
/// Same, when that 20ms event can also be lost to the BLE host link (two intervals).
const SLOW_LINK_BLE_HOST_CENTRAL_DELAY_MS: u8 = 40;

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
pub static LEFT_DELAY_CHANNEL: Channel<RawMutex, (Instant, KeyboardEvent), 16> = Channel::new();

pub fn mark_central() {
    IS_CENTRAL.store(true, Ordering::Release);
}

pub fn get_central_delay_ms() -> u8 {
    CENTRAL_DELAY_MS.load(Ordering::Acquire)
}

pub(crate) fn set_split_link_slow(slow: bool) {
    SPLIT_LINK_SLOW.store(slow, Ordering::Release);
}

/// Delay applied to left-half keys: the configured value, widened while right-half keys take longer
/// to arrive (BLE host connected, split link waking up) so they cannot be overtaken.
/// 0 (de-skew disabled) stays 0.
fn effective_central_delay_ms() -> u8 {
    let delay = get_central_delay_ms();
    if delay == 0 {
        return 0;
    }
    let floor = match (
        SPLIT_LINK_SLOW.load(Ordering::Acquire),
        BLE_HOST_CONNECTED.load(Ordering::Acquire),
    ) {
        (false, false) => 0,
        (false, true) => BLE_HOST_CENTRAL_DELAY_MS,
        (true, false) => SLOW_LINK_CENTRAL_DELAY_MS,
        (true, true) => SLOW_LINK_BLE_HOST_CENTRAL_DELAY_MS,
    };
    delay.max(floor)
}

pub fn set_central_delay_ms(ms: u8) {
    let clamped = ms.min(MAX_CENTRAL_DELAY_MS);
    let old = CENTRAL_DELAY_MS.swap(clamped, Ordering::Release);
    if old != clamped {
        notify_changed();
    }
}

/// Route a local key event through the central de-skew FIFO when running on the central half.
pub async fn send_local_key_event(event: KeyboardEvent) {
    if IS_CENTRAL.load(Ordering::Acquire) {
        if event.pressed {
            crate::cornix_led::prewake_rail();
        }
        let delay = effective_central_delay_ms();
        let due = Instant::now() + Duration::from_millis(delay as u64);
        LEFT_DELAY_CHANNEL.send((due, event)).await;
    } else {
        crate::channel::KEY_EVENT_CHANNEL.send(event).await;
    }
}

static CENTRAL_BATTERY_PCT: AtomicU8 = AtomicU8::new(0xFF);
static CENTRAL_BATTERY_MV: AtomicU16 = AtomicU16::new(0);
static PERIPHERAL_BATTERY_PCT: AtomicU8 = AtomicU8::new(0xFF);
static PERIPHERAL_BATTERY_MV: AtomicU16 = AtomicU16::new(0);
static PERIPHERAL_CONNECTED: AtomicBool = AtomicBool::new(false);

static ACTIVE_LAYER: AtomicU8 = AtomicU8::new(0);
static DEFAULT_LAYER: AtomicU8 = AtomicU8::new(0);
static LAYER_MASK: AtomicU16 = AtomicU16::new(0);

static BLE_HOST_CONNECTED: AtomicBool = AtomicBool::new(false);
static USB_CONFIGURED: AtomicBool = AtomicBool::new(false);

static ADC_DIVIDER_MEASURED: AtomicU32 = AtomicU32::new(2000);
static ADC_DIVIDER_TOTAL: AtomicU32 = AtomicU32::new(2806);

pub(crate) static TELEMETRY_CHANGED: Signal<RawMutex, ()> = Signal::new();

pub(crate) fn notify_changed() {
    TELEMETRY_CHANGED.signal(());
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

pub(crate) fn handle_command(req: &[u8]) -> [u8; 32] {
    if req.len() < 2 || req[0] != HEALTH_MAGIC {
        return build_packet(req.get(1).copied().unwrap_or(0), 1);
    }
    let cmd = req[1];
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
