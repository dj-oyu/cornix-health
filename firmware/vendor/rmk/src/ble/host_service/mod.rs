use embassy_sync::channel::Channel;

use crate::{RawMutex, VIAL_CHANNEL_SIZE};

#[cfg(feature = "vial")]
pub(crate) mod vial;

pub(crate) use vial::{BleVialServer as BleHostServer, VialService as HostService};

/// Which GATT service a request came from, and so where its reply goes
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostGuiSource {
    /// Vial over the HID service
    Vial,
    /// Companion app over the app service
    App,
}

/// Channel for reading data from host GUI
pub(crate) static HOST_GUI_INPUT_CHANNEL: Channel<RawMutex, (HostGuiSource, [u8; 32]), VIAL_CHANNEL_SIZE> =
    Channel::new();
