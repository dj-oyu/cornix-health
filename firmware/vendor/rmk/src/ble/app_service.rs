use embassy_time::{Duration, Timer};
use trouble_host::prelude::*;

use super::ble_server::Server;
use crate::telemetry::{APP_TELEMETRY_CHANGED, CMD_PUSH_EVENT, build_packet};

/// Minimum time between two pushed packets, so that bursts (tap dance states) share one packet
/// instead of competing with key reports for radio time.
const PUSH_INTERVAL: Duration = Duration::from_millis(50);

/// Companion app service.
///
/// Android reserves the HID service for the system, so apps can't reach the Vial service over BLE.
/// This service carries the same 32-byte packets under its own UUIDs, limited to the commands in
/// [`crate::telemetry::is_app_command_allowed`]. Peers need an ATT MTU of at least 35.
#[gatt_service(uuid = "7d0a5c10-3f5b-4c1e-9a52-c0a41f0e5a01")]
pub(crate) struct AppService {
    /// Telemetry pushed on every state change
    #[characteristic(uuid = "7d0a5c11-3f5b-4c1e-9a52-c0a41f0e5a01", read, notify)]
    pub(crate) telemetry: [u8; 32],
    /// Reply to the last request
    #[characteristic(uuid = "7d0a5c12-3f5b-4c1e-9a52-c0a41f0e5a01", read, notify)]
    pub(crate) response: [u8; 32],
    #[characteristic(uuid = "7d0a5c13-3f5b-4c1e-9a52-c0a41f0e5a01", write, write_without_response)]
    pub(crate) request: [u8; 32],
}

/// Number of notify characteristics (and CCCDs) in [`AppService`]
pub(crate) const APP_SERVICE_CCCD_NUM: usize = 2;

/// Push telemetry to the app while it is subscribed.
pub(crate) async fn run_app_telemetry<P: PacketPool>(server: &Server<'_>, conn: &GattConnection<'_, '_, P>) {
    let telemetry = server.app_service.telemetry;
    loop {
        APP_TELEMETRY_CHANGED.wait().await;
        if let Err(e) = telemetry.notify(conn, &build_packet(CMD_PUSH_EVENT, 0)).await {
            error!("Failed to notify app telemetry: {:?}", e);
        }
        Timer::after(PUSH_INTERVAL).await;
    }
}
