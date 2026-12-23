//! Custom Raw HID telemetry client for Cornix custom RMK firmware (`health-0.2+`).
//!
//! Connects exclusively to the dedicated telemetry HID interface:
//! - VID: 0xE118, PID: 0x0001
//! - Usage Page: 0xFF61, Usage: 0x61 (USB MI_03)
//!
//! This never collides with Vial (`0xFF60:0x61` on MI_02), so `vial.rocks` can stay open
//! simultaneously. On BLE (where only `0xFF60:0x61` exists), one-shot commands can still be
//! dispatched explicitly via `send_fallback_command`.

use crate::tapstats::{KINDS, KeyStats, TapStats};
use hidapi::{HidApi, HidDevice};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

pub const CORNIX_VID: u16 = 0xE118;
pub const CORNIX_PID: u16 = 0x0001;
pub const HEALTH_USAGE_PAGE: u16 = 0xFF61;
pub const VIAL_USAGE_PAGE: u16 = 0xFF60;
pub const VENDOR_USAGE: u16 = 0x61;

pub const HEALTH_MAGIC: u8 = 0xF0;
pub const CMD_GET_HEALTH: u8 = 0x01;
pub const CMD_SET_BLE_PROFILE: u8 = 0x02;
pub const CMD_SET_CONNECTION_TYPE: u8 = 0x03;
pub const CMD_SET_CENTRAL_DELAY: u8 = 0x04;
pub const CMD_SET_LED_CONFIG: u8 = 0x05;

/// Tap Dance timing histograms (`health-0.12+`)
pub const CMD_TAP_STATS: u8 = 0x06;
const TAP_STATS_MARKER: u8 = 0xA6;
const TAP_STATS_SUMMARY: u8 = 0;
const TAP_STATS_PAGE: u8 = 1;
const TAP_STATS_CLEAR: u8 = 2;
const TAP_STATS_BINS_PER_PAGE: usize = 10;

pub const LED_FLAG_BT: u8 = 0x01;
pub const LED_FLAG_USB: u8 = 0x02;
pub const LED_FLAG_MOD: u8 = 0x04;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetrySnapshot {
    pub protocol_version: u8,
    pub active_layer: u8,
    pub default_layer: u8,
    pub layer_mask: u16,
    pub left_bat_pct: Option<u8>,
    pub left_bat_mv: Option<u16>,
    pub right_bat_pct: Option<u8>,
    pub right_bat_mv: Option<u16>,
    /// 0 = USB priority, 1 = BLE priority
    pub conn_mode: u8,
    pub active_ble_profile: u8,
    pub ble_profiles_num: u8,
    pub split_connected: bool,
    pub ble_host_connected: bool,
    pub usb_configured: bool,
    /// Since the right half connected: its link reached the fast interval / a key arrived with its time (health-0.13+)
    pub split_fast_seen: bool,
    pub split_key_times_seen: bool,
    pub last_status: u8,
    pub uptime_secs: u32,
    pub central_delay_ms: u8,
    pub led_brightness: u8,
    pub led_flags: u8,
    /// 0 = idle, 1 = Pressed, 2 = Holding, 3 = Released (gap wait), 4 = Executed (held)
    pub morse_state: u8,
    /// TD(0..31), or 0xFF for generic TapHold
    pub morse_index: u8,
    /// Raw RMK MorsePattern (0b1 = empty, then 0=Tap, 1=Hold shifted left)
    pub morse_pattern: u16,
    pub morse_rem_ms: u16,
    pub morse_total_ms: u16,
}

#[derive(Debug, Clone)]
pub enum HidEvent {
    Connected,
    Disconnected,
    Snapshot(TelemetrySnapshot),
    TapStats(Result<TapStats, String>),
    Error(String),
}

#[derive(Debug, Clone, Copy)]
pub enum HidCommand {
    RequestHealth,
    SetBleProfile { profile: u8, switch_to_ble: bool },
    /// 0 = USB, 1 = BLE, 2 = Toggle
    SetConnectionType(u8),
    /// Left-half (central) de-skew delay in ms (0..=20)
    SetCentralDelayMs(u8),
    /// LED brightness (0..=100), feature flags (bit0=BT, bit1=USB, bit2=MOD), preview (0=none, 1=USB, 2=BT),
    /// charging lamp brightness (0..=100, needs health-0.16)
    SetLedConfig {
        brightness: u8,
        flags: u8,
        preview: u8,
        charge_brightness: u8,
    },
    /// Read the Tap Dance timing histograms, optionally clearing them first
    ReadTapStats { clear: bool },
}

pub struct HidClient {
    cmd_tx: Sender<HidCommand>,
    evt_rx: Receiver<HidEvent>,
}

impl HidClient {
    pub fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<HidCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<HidEvent>();

        thread::Builder::new()
            .name("cornix-hid".to_string())
            .spawn(move || worker_loop(cmd_rx, evt_tx))
            .ok();

        Self { cmd_tx, evt_rx }
    }

    pub fn send(&self, cmd: HidCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn drain_events(&self) -> Vec<HidEvent> {
        let mut out = Vec::new();
        loop {
            match self.evt_rx.try_recv() {
                Ok(ev) => out.push(ev),
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        out
    }
}

/// One-shot synchronous probe for `--dump` CLI mode.
pub fn probe_once() -> Option<TelemetrySnapshot> {
    let mut api = HidApi::new().ok()?;
    let dev = open_health_device(&mut api)?;
    write_packet(&dev, &[HEALTH_MAGIC, CMD_GET_HEALTH]).ok()?;
    let mut buf = [0u8; 65];
    let n = dev.read_timeout(&mut buf, 500).ok()?;
    if n == 0 {
        return None;
    }
    parse_packet(&buf[..n])
}

/// One-shot synchronous read for `--tap-stats` CLI mode.
pub fn read_tap_stats_once() -> Result<TapStats, String> {
    let mut api = HidApi::new().map_err(|e| e.to_string())?;
    let dev = open_health_device(&mut api).ok_or("USBで接続されていません")?;
    read_tap_stats(&dev, false, |_| {})
}

fn read_tap_stats(
    dev: &HidDevice,
    clear: bool,
    mut on_snapshot: impl FnMut(TelemetrySnapshot),
) -> Result<TapStats, String> {
    collect_tap_stats(clear, |req| tap_stats_request(dev, req, &mut on_snapshot))
}

/// Walk the summary and every page of each used key. `request` sends `[sub, index, kind, first_bin]` and returns
/// the 32-byte reply.
fn collect_tap_stats(
    clear: bool,
    mut request: impl FnMut([u8; 4]) -> Result<[u8; 32], String>,
) -> Result<TapStats, String> {
    let sub = if clear { TAP_STATS_CLEAR } else { TAP_STATS_SUMMARY };
    let summary = request([sub, 0, 0, 0])?;
    let used = u32::from_le_bytes([summary[8], summary[9], summary[10], summary[11]]);
    let bin_ms = u16::from(summary[12]);
    let bin_count = usize::from(summary[13]);

    let mut keys = Vec::new();
    for index in (0..32u8).filter(|i| used & (1 << i) != 0) {
        let mut key = KeyStats {
            index,
            hold_timeout_ms: 0,
            gap_timeout_ms: 0,
            bins: std::array::from_fn(|_| Vec::with_capacity(bin_count)),
        };
        for kind in 0..KINDS {
            for first in (0..bin_count).step_by(TAP_STATS_BINS_PER_PAGE) {
                let page = request([TAP_STATS_PAGE, index, kind as u8, first as u8])?;
                key.hold_timeout_ms = u16::from_le_bytes([page[8], page[9]]);
                key.gap_timeout_ms = u16::from_le_bytes([page[10], page[11]]);
                key.bins[kind].extend(page[12..].chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])));
            }
        }
        keys.push(key);
    }
    Ok(TapStats { bin_ms, keys })
}

fn tap_stats_request(
    dev: &HidDevice,
    req: [u8; 4],
    on_snapshot: &mut impl FnMut(TelemetrySnapshot),
) -> Result<[u8; 32], String> {
    let packet = [HEALTH_MAGIC, CMD_TAP_STATS, req[0], req[1], req[2], req[3]];
    write_packet(dev, &packet).map_err(|e| format!("HID 送信失敗: {e}"))?;

    let deadline = Instant::now() + Duration::from_millis(500);
    let mut buf = [0u8; 65];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let n = dev
            .read_timeout(&mut buf, left.as_millis() as i32)
            .map_err(|e| format!("HID 受信失敗: {e}"))?;
        let Some(data) = health_payload(&buf[..n]) else {
            continue;
        };
        if data[1] == CMD_TAP_STATS {
            if data.len() < 32 || data[2] != TAP_STATS_MARKER {
                return Err("打鍵時間の集計には、左手側のファームウェア health-0.12 以降が必要です".to_string());
            }
            // Skip a late reply to an earlier request
            if data[4..8] != req {
                continue;
            }
            if data[3] != 0 {
                return Err("キーボードが集計の読み出しを拒否しました".to_string());
            }
            let mut reply = [0u8; 32];
            reply.copy_from_slice(&data[..32]);
            return Ok(reply);
        }
        if let Some(snap) = parse_packet(data) {
            on_snapshot(snap);
        }
    }
    Err("キーボードから応答がありません".to_string())
}

fn worker_loop(cmd_rx: Receiver<HidCommand>, evt_tx: Sender<HidEvent>) {
    let mut api = match HidApi::new() {
        Ok(a) => a,
        Err(e) => {
            let _ = evt_tx.send(HidEvent::Error(format!("HID 初期化失敗: {e}")));
            return;
        }
    };

    let mut device: Option<HidDevice> = None;
    let mut last_poll = Instant::now() - Duration::from_secs(10);
    let mut last_reconnect = Instant::now() - Duration::from_secs(10);
    let mut read_buf = [0u8; 65];

    loop {
        // Handle queued commands (may arrive before or after connect)
        loop {
            match cmd_rx.try_recv() {
                Ok(HidCommand::ReadTapStats { clear }) => {
                    let result = match device.as_ref() {
                        Some(dev) => read_tap_stats(dev, clear, |snap| {
                            let _ = evt_tx.send(HidEvent::Snapshot(snap));
                        }),
                        None => Err("USBで接続されていません".to_string()),
                    };
                    let _ = evt_tx.send(HidEvent::TapStats(result));
                }
                Ok(cmd) => {
                    if let Some(dev) = device.as_ref() {
                        if let Err(e) = send_cmd(dev, cmd) {
                            let _ = evt_tx.send(HidEvent::Error(format!("HID 送信失敗: {e}")));
                            device = None;
                            let _ = evt_tx.send(HidEvent::Disconnected);
                        }
                    } else if !matches!(cmd, HidCommand::RequestHealth) {
                        // One-shot fallback over Vial interface (e.g. BLE mode)
                        if let Err(e) = send_fallback_command(&mut api, cmd) {
                            let _ = evt_tx.send(HidEvent::Error(e));
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        // Reconnect periodically when disconnected
        if device.is_none() {
            if last_reconnect.elapsed() >= Duration::from_millis(1200) {
                last_reconnect = Instant::now();
                if let Some(dev) = open_health_device(&mut api) {
                    let _ = dev.set_blocking_mode(false);
                    let _ = write_packet(&dev, &[HEALTH_MAGIC, CMD_GET_HEALTH]);
                    device = Some(dev);
                    last_poll = Instant::now();
                    let _ = evt_tx.send(HidEvent::Connected);
                }
            }
            thread::sleep(Duration::from_millis(80));
            continue;
        }

        // Low-frequency heartbeat poll (every 5s) in addition to 0ms push notifications
        if last_poll.elapsed() >= Duration::from_secs(5) {
            last_poll = Instant::now();
            if let Some(dev) = device.as_ref() {
                if write_packet(dev, &[HEALTH_MAGIC, CMD_GET_HEALTH]).is_err() {
                    device = None;
                    let _ = evt_tx.send(HidEvent::Disconnected);
                    continue;
                }
            }
        }

        // Read pushed packets or command responses with short timeout
        if let Some(dev) = device.as_ref() {
            match dev.read_timeout(&mut read_buf, 100) {
                Ok(n) if n > 0 => {
                    if let Some(snap) = parse_packet(&read_buf[..n]) {
                        let _ = evt_tx.send(HidEvent::Snapshot(snap));
                    }
                    // Drain any burst packets right away for snappy layer transitions
                    while let Ok(m) = dev.read_timeout(&mut read_buf, 0) {
                        if m == 0 {
                            break;
                        }
                        if let Some(snap) = parse_packet(&read_buf[..m]) {
                            let _ = evt_tx.send(HidEvent::Snapshot(snap));
                        }
                    }
                }
                Ok(_) => {}
                Err(_) => {
                    device = None;
                    let _ = evt_tx.send(HidEvent::Disconnected);
                }
            }
        }
    }
}

fn open_health_device(api: &mut HidApi) -> Option<HidDevice> {
    api.refresh_devices().ok()?;
    let info = api.device_list().find(|d| {
        d.vendor_id() == CORNIX_VID
            && d.product_id() == CORNIX_PID
            && d.usage_page() == HEALTH_USAGE_PAGE
            && d.usage() == VENDOR_USAGE
    })?;
    api.open_path(info.path()).ok()
}

fn send_fallback_command(api: &mut HidApi, cmd: HidCommand) -> Result<(), String> {
    api.refresh_devices().map_err(|e| e.to_string())?;
    let info = api
        .device_list()
        .find(|d| {
            d.vendor_id() == CORNIX_VID
                && d.product_id() == CORNIX_PID
                && d.usage_page() == VIAL_USAGE_PAGE
                && d.usage() == VENDOR_USAGE
        })
        .ok_or_else(|| "カスタムファームウェアの HID が見つかりません".to_string())?;
    let dev = api.open_path(info.path()).map_err(|e| e.to_string())?;
    send_cmd(&dev, cmd).map_err(|e| format!("HID 送信失敗: {e}"))
}

fn send_cmd(dev: &HidDevice, cmd: HidCommand) -> Result<(), hidapi::HidError> {
    match cmd {
        HidCommand::RequestHealth => write_packet(dev, &[HEALTH_MAGIC, CMD_GET_HEALTH]),
        HidCommand::SetBleProfile {
            profile,
            switch_to_ble,
        } => write_packet(
            dev,
            &[
                HEALTH_MAGIC,
                CMD_SET_BLE_PROFILE,
                profile,
                u8::from(switch_to_ble),
            ],
        ),
        HidCommand::SetConnectionType(mode) => {
            write_packet(dev, &[HEALTH_MAGIC, CMD_SET_CONNECTION_TYPE, mode])
        }
        HidCommand::SetCentralDelayMs(ms) => {
            write_packet(dev, &[HEALTH_MAGIC, CMD_SET_CENTRAL_DELAY, ms.min(20)])
        }
        HidCommand::SetLedConfig {
            brightness,
            flags,
            preview,
            charge_brightness,
        } => write_packet(
            dev,
            &[
                HEALTH_MAGIC,
                CMD_SET_LED_CONFIG,
                brightness.min(100),
                flags & 0x07,
                preview,
                charge_brightness.min(100) + 1, // 0 means "unchanged"
            ],
        ),
        HidCommand::ReadTapStats { .. } => Ok(()), // needs replies: handled by the worker loop
    }
}

fn write_packet(dev: &HidDevice, payload: &[u8]) -> Result<(), hidapi::HidError> {
    let mut buf = [0u8; 33];
    // Leading 0x00 = default report ID required by hidapi on Windows for unnumbered reports.
    let copy_len = payload.len().min(32);
    buf[1..1 + copy_len].copy_from_slice(&payload[..copy_len]);
    dev.write(&buf)?;
    Ok(())
}

/// The packet without the report ID some platforms put in front
fn health_payload(raw: &[u8]) -> Option<&[u8]> {
    if raw.len() >= 22 && raw[0] == HEALTH_MAGIC {
        Some(raw)
    } else if raw.len() >= 23 && raw[0] == 0x00 && raw[1] == HEALTH_MAGIC {
        Some(&raw[1..])
    } else {
        None
    }
}

fn parse_packet(raw: &[u8]) -> Option<TelemetrySnapshot> {
    let data = health_payload(raw)?;
    if data[1] == CMD_TAP_STATS && data[2] == TAP_STATS_MARKER {
        return None;
    }

    let left_pct = (data[7] <= 100).then_some(data[7]);
    let left_mv_raw = u16::from_le_bytes([data[8], data[9]]);
    let left_mv = (left_mv_raw > 0).then_some(left_mv_raw);

    let right_pct = (data[10] <= 100).then_some(data[10]);
    let right_mv_raw = u16::from_le_bytes([data[11], data[12]]);
    let right_mv = (right_mv_raw > 0).then_some(right_mv_raw);

    let flags = data[16];
    let uptime_secs = u32::from_le_bytes([data[18], data[19], data[20], data[21]]);

    Some(TelemetrySnapshot {
        protocol_version: data[2],
        active_layer: data[3],
        default_layer: data[4],
        layer_mask: u16::from_le_bytes([data[5], data[6]]),
        left_bat_pct: left_pct,
        left_bat_mv: left_mv,
        right_bat_pct: right_pct,
        right_bat_mv: right_mv,
        conn_mode: data[13],
        active_ble_profile: data[14],
        ble_profiles_num: data[15],
        split_connected: (flags & 0x01) != 0,
        ble_host_connected: (flags & 0x02) != 0,
        usb_configured: (flags & 0x04) != 0,
        split_fast_seen: (flags & 0x08) != 0,
        split_key_times_seen: (flags & 0x10) != 0,
        last_status: data[17],
        uptime_secs,
        central_delay_ms: data.get(22).copied().unwrap_or(0),
        led_brightness: data.get(23).copied().unwrap_or(50),
        led_flags: data.get(24).copied().unwrap_or(0x07),
        morse_state: data.get(25).copied().unwrap_or(0),
        morse_index: data.get(26).copied().unwrap_or(0xFF),
        morse_pattern: if data.len() >= 29 {
            u16::from_le_bytes([data[27], data[28]])
        } else {
            1
        },
        morse_rem_ms: if data.len() >= 31 {
            u16::from_le_bytes([data[29], data[30]])
        } else {
            0
        },
        morse_total_ms: (data.get(31).copied().unwrap_or(0) as u16) * 2,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_every_page_of_used_keys() {
        let stats = collect_tap_stats(false, |[sub, index, kind, first]| {
            let mut reply = [0u8; 32];
            match sub {
                TAP_STATS_SUMMARY => {
                    reply[8] = 0b110;
                    reply[12] = 10;
                    reply[13] = 40;
                }
                TAP_STATS_PAGE => {
                    reply[8] = 115;
                    reply[10] = 110;
                    reply[12] = index * 100 + kind * 10 + first / 10;
                }
                _ => panic!("unexpected request"),
            }
            Ok(reply)
        })
        .unwrap();
        assert_eq!(stats.keys.len(), 2);
        let key = &stats.keys[1];
        assert_eq!((key.index, key.hold_timeout_ms, key.gap_timeout_ms), (2, 115, 110));
        assert_eq!(key.bins[1].len(), 40);
        assert_eq!((key.bins[1][0], key.bins[1][30], key.bins[1][31]), (210, 213, 0));
    }

    #[test]
    fn tap_stats_reply_is_not_a_snapshot() {
        let mut reply = [0u8; 32];
        reply[..3].copy_from_slice(&[HEALTH_MAGIC, CMD_TAP_STATS, TAP_STATS_MARKER]);
        assert!(parse_packet(&reply).is_none());
        // Older firmware answers with a plain snapshot
        reply[2] = 1;
        assert!(parse_packet(&reply).is_some());
    }
}
