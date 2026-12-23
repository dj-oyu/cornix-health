use postcard::experimental::max_size::MaxSize;
use serde::{Deserialize, Serialize};

use crate::event::{Event, KeyboardEvent};

#[cfg(feature = "_ble")]
pub mod ble;
pub mod central;
/// Common abstraction layer of split driver
pub(crate) mod driver;
pub mod peripheral;
#[cfg(feature = "rp2040")]
pub mod rp;
#[cfg(not(feature = "_ble"))]
pub mod serial;

/// Maximum size of a split message
pub const SPLIT_MESSAGE_MAX_SIZE: usize = SplitMessage::POSTCARD_MAX_SIZE + 4;

/// Message used from central & peripheral communication
#[repr(u8)]
#[derive(Serialize, Deserialize, Debug, Clone, Copy, MaxSize)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub(crate) enum SplitMessage {
    Key(KeyboardEvent),
    /// Event from peripheral to central
    Event(Event),
    /// Led state, on/off, from central to peripheral
    LedState(bool),
    /// The central connection state, true if central has been connected to host.
    /// This message is sync from central to peripheral
    ConnectionState(bool),
    /// BLE Address, used in syncing address between central and peripheral
    Address([u8; 6]),
    /// Clear the saved peer info
    ClearPeer,
    /// Lock state led indicator from central to peripheral
    KeyboardIndicator(u8),
    /// Layer number from central to peripheral
    Layer(u8),
    /// 2x RGB LED status colors [r0, g0, b0, r1, g1, b1] from central to peripheral
    LedStatus([u8; 6]),
    // New messages go to the end: a half with an older firmware ignores what it does not know.
    /// Version of the link features (`ble::link::LINK_VERSION`) the sender supports.
    /// The central asks first, the peripheral answers.
    Hello(u8),
    /// Key event with the time it was typed, relative to a connection event of the split link
    KeyAt {
        event: KeyboardEvent,
        /// Connection event counter
        anchor: u16,
        /// Microseconds after the start of that connection event
        offset_us: i32,
    },
    /// LED brightness (0..=100) from central to peripheral, for the lamp the peripheral drives by itself
    LedBrightness(u8),
}
