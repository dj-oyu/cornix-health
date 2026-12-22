//! Radio-level features of the left/right link: Nordic's Low Latency Packet Mode (LLPM, connection
//! intervals below 7.5ms) and connection event timestamps used to compare the clocks of both halves.

use core::cell::RefCell;
use core::ops::RangeInclusive;
use core::sync::atomic::{AtomicU8, AtomicU16, Ordering};

use bt_hci::event::Vendor;
use bt_hci::param::ConnHandle;
use embassy_sync::blocking_mutex::Mutex;
use embassy_time::{Duration, Instant, Timer};
use trouble_host::prelude::*;

use crate::key_timing::AnchorTrack;

/// Version of the link features announced by `SplitMessage::Hello`.
/// A half that never announces itself runs an older firmware: no LLPM, no key times.
pub(crate) const LINK_VERSION: u8 = 1;

/// Connection interval while typing
pub(crate) const FAST_INTERVAL_US: u32 = 2000;
/// Connection events the right half may skip while it has nothing to send (100ms)
pub(crate) const FAST_LATENCY: u16 = 49;
/// Same at the normal 7.5ms interval (105ms)
pub(crate) const NORMAL_LATENCY: u16 = 13;

static ANCHORS: Mutex<crate::RawMutex, RefCell<AnchorTrack>> = Mutex::new(RefCell::new(AnchorTrack::new()));
/// Connection handle of the split link. The left half also has a link to the PC.
static SPLIT_HANDLE: AtomicU16 = AtomicU16::new(NO_HANDLE);
const NO_HANDLE: u16 = 0xFFFF;
static PEER_VERSION: AtomicU8 = AtomicU8::new(0);

/// Start tracking a new split connection.
pub(crate) fn on_connected(handle: ConnHandle) {
    PEER_VERSION.store(0, Ordering::Release);
    ANCHORS.lock(|a| *a.borrow_mut() = AnchorTrack::new());
    SPLIT_HANDLE.store(handle.raw(), Ordering::Release);
}

pub(crate) fn on_disconnected() {
    SPLIT_HANDLE.store(NO_HANDLE, Ordering::Release);
    PEER_VERSION.store(0, Ordering::Release);
    ANCHORS.lock(|a| *a.borrow_mut() = AnchorTrack::new());
}

pub(crate) fn set_peer_version(version: u8) {
    PEER_VERSION.store(version, Ordering::Release);
}

pub(crate) fn peer_supports_link_features() -> bool {
    PEER_VERSION.load(Ordering::Acquire) >= 1
}

/// Measured connection interval, 0 while unknown.
pub(crate) fn interval_us() -> u32 {
    ANCHORS.lock(|a| a.borrow().interval_us())
}

/// Convert a local time to `(connection event counter, offset)` for the other half.
pub(crate) fn to_link_time(time: Instant) -> Option<(u16, i32)> {
    ANCHORS.lock(|a| a.borrow().to_link_time(time.as_micros()))
}

/// Convert a time sent by the other half to the local clock.
pub(crate) fn from_link_time(counter: u16, offset_us: i32) -> Option<Instant> {
    ANCHORS
        .lock(|a| a.borrow().from_link_time(counter, offset_us))
        .map(Instant::from_micros)
}

/// Wait until the measured interval is within `range_us`. Returns false after `timeout`.
pub(crate) async fn wait_for_interval(range_us: RangeInclusive<u32>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if range_us.contains(&interval_us()) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        Timer::after_millis(20).await;
    }
}

/// Handle a vendor event of the controller. Only the anchor point reports of the split link matter.
pub(crate) fn on_vendor_event(event: &Vendor) {
    // Subevent code, then the packed `sdc_hci_subevent_vs_conn_anchor_point_update_report_t`
    const ANCHOR_POINT_UPDATE_REPORT: u8 = 0x82;
    let data: &[u8] = &event.params;
    if data.len() < 13 || data[0] != ANCHOR_POINT_UPDATE_REPORT {
        return;
    }
    if u16::from_le_bytes([data[1], data[2]]) != SPLIT_HANDLE.load(Ordering::Acquire) {
        return;
    }
    let counter = u16::from_le_bytes([data[3], data[4]]);
    let mut radio_us = [0; 8];
    radio_us.copy_from_slice(&data[5..13]);
    let now = Instant::now().as_micros();
    ANCHORS.lock(|a| {
        a.borrow_mut()
            .on_report(counter, u64::from_le_bytes(radio_us), now)
    });
}

/// Event handler for the BLE host of the right half
pub(crate) struct LinkEventHandler;

impl EventHandler for LinkEventHandler {
    fn on_vendor(&self, vendor: &Vendor) {
        on_vendor_event(vendor);
    }
}

/// Radio time reserved per connection event, in microseconds.
///
/// The controller default (7500us) fills the whole 7.5ms split interval, so on the central half the
/// split link and the BLE host link always collide and keep postponing each other. 1250us still fits
/// a 27-byte packet pair on the 1M PHY; the controller extends events by itself when there is no conflict.
#[cfg(feature = "_nrf_ble")]
const ACL_EVENT_LENGTH_US: u32 = 1250;

/// Vendor commands of the SoftDevice Controller that nrf-sdc links into the firmware.
/// rmk itself does not depend on nrf-sdc, hence the declarations.
#[cfg(feature = "_nrf_ble")]
mod sdc {
    #[repr(C, packed)]
    pub struct EventLengthSet {
        pub event_length_us: u32,
    }
    #[repr(C, packed)]
    pub struct Enable {
        pub enable: u8,
    }
    #[repr(C, packed)]
    pub struct ConnUpdate {
        pub conn_handle: u16,
        pub conn_interval_us: u32,
        pub conn_latency: u16,
        /// In 10ms units
        pub supervision_timeout: u16,
    }
    unsafe extern "C" {
        pub fn sdc_hci_cmd_vs_event_length_set(params: *const EventLengthSet) -> u8;
        pub fn sdc_hci_cmd_vs_llpm_mode_set(params: *const Enable) -> u8;
        pub fn sdc_hci_cmd_vs_conn_anchor_point_update_event_report_enable(params: *const Enable) -> u8;
        pub fn sdc_hci_cmd_vs_conn_update(params: *const ConnUpdate) -> u8;
    }
}

/// Configure the controller. Must run after the host's HCI reset and before the first
/// advertising/connection.
#[cfg(feature = "_nrf_ble")]
pub(crate) fn configure_controller() {
    // SAFETY: the controller is enabled, the parameters outlive the calls, and like every nrf-sdc
    // command these run in thread mode on the single executor.
    let status = unsafe {
        [
            sdc::sdc_hci_cmd_vs_event_length_set(&sdc::EventLengthSet {
                event_length_us: ACL_EVENT_LENGTH_US,
            }),
            sdc::sdc_hci_cmd_vs_llpm_mode_set(&sdc::Enable { enable: 1 }),
            sdc::sdc_hci_cmd_vs_conn_anchor_point_update_event_report_enable(&sdc::Enable { enable: 1 }),
        ]
    };
    if status != [0; 3] {
        error!("Failed to configure the split link: {:?}", status);
    }
}

/// Request the fast interval. The current interval must be 10ms or less (DRGN-11297).
/// Returns false if the controller refuses.
pub(crate) async fn request_fast_interval(handle: ConnHandle) -> bool {
    #[cfg(feature = "_nrf_ble")]
    for _ in 0..10 {
        let params = sdc::ConnUpdate {
            conn_handle: handle.raw(),
            conn_interval_us: FAST_INTERVAL_US,
            conn_latency: FAST_LATENCY,
            supervision_timeout: 500,
        };
        // SAFETY: see `configure_controller`
        match unsafe { sdc::sdc_hci_cmd_vs_conn_update(&params) } {
            0 => return true,
            // Another update is still pending
            0x0C | 0x23 | 0x2A | 0x3A => Timer::after_millis(50).await,
            status => {
                error!("Fast interval refused: {}", status);
                return false;
            }
        }
    }
    let _ = handle;
    false
}
