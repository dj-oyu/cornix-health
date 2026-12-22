//! Custom Raw HID telemetry client for Cornix custom RMK firmware (`health-0.2+`).
//!
//! Connects exclusively to the dedicated telemetry HID interface:
//! - VID: 0xE118, PID: 0x0001
//! - Usage Page: 0xFF61, Usage: 0x61 (USB MI_03)
//!
//! This never collides with Vial (`0xFF60:0x61` on MI_02), so `vial.rocks` can stay open
//! simultaneously. On BLE (where only `0xFF60:0x61` exists), one-shot commands can still be
//! dispatched explicitly via `send_fallback_command`.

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
    /// LED brightness (0..=100), feature flags (bit0=BT, bit1=USB, bit2=MOD), preview (0=none, 1=USB, 2=BT)
    SetLedConfig {
        brightness: u8,
        flags: u8,
        preview: u8,
    },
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
        } => write_packet(
            dev,
            &[
                HEALTH_MAGIC,
                CMD_SET_LED_CONFIG,
                brightness.min(100),
                flags & 0x07,
                preview,
            ],
        ),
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

fn parse_packet(raw: &[u8]) -> Option<TelemetrySnapshot> {
    let data = if raw.len() >= 22 && raw[0] == HEALTH_MAGIC {
        raw
    } else if raw.len() >= 23 && raw[0] == 0x00 && raw[1] == HEALTH_MAGIC {
        &raw[1..]
    } else {
        return None;
    };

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
