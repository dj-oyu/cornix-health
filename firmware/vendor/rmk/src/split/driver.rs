//! The abstracted driver layer of the split keyboard.
//!
use core::sync::atomic::Ordering;

use embassy_futures::select::{Either4, select4};
use embassy_time::{Instant, Timer};
#[cfg(all(feature = "storage", feature = "_ble"))]
use {crate::channel::FLASH_CHANNEL, crate::split::ble::PeerAddress, crate::storage::FlashOperationMessage};

use super::SplitMessage;
use crate::CONNECTION_STATE;
use crate::channel::{CONTROLLER_CHANNEL, EVENT_CHANNEL};
use crate::event::{ControllerEvent, Event, KeyboardEvent, KeyboardEventPos};
use crate::input_device::InputDevice;

#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub(crate) enum SplitDriverError {
    SerialError,
    EmptyMessage,
    DeserializeError,
    SerializeError,
    BleError(u8),
    Disconnected,
}

/// Split message reader from other split devices
pub(crate) trait SplitReader {
    async fn read(&mut self) -> Result<SplitMessage, SplitDriverError>;
}

/// Split message writer to other split devices
pub(crate) trait SplitWriter {
    async fn write(&mut self, message: &SplitMessage) -> Result<usize, SplitDriverError>;
}

/// PeripheralManager runs in central.
/// It reads split message from peripheral and updates key matrix cache of the peripheral.
///
/// When the central scans the matrix, the scanning thread sends sync signal and gets key state cache back.
///
/// The `ROW` and `COL` are the number of rows and columns of the corresponding peripheral's keyboard matrix.
/// The `ROW_OFFSET` and `COL_OFFSET` are the offset of the peripheral's matrix in the keyboard's matrix.
pub(crate) struct PeripheralManager<
    const ROW: usize,
    const COL: usize,
    const ROW_OFFSET: usize,
    const COL_OFFSET: usize,
    T: SplitReader + SplitWriter,
> {
    /// Receiver
    transceiver: T,
    /// Peripheral id
    id: usize,
    /// When the key event last returned by `read_event` was typed, if known
    key_time: Option<Instant>,
}

impl<const ROW: usize, const COL: usize, const ROW_OFFSET: usize, const COL_OFFSET: usize, T: SplitReader + SplitWriter>
    PeripheralManager<ROW, COL, ROW_OFFSET, COL_OFFSET, T>
{
    pub(crate) fn new(transceiver: T, id: usize) -> Self {
        Self {
            transceiver,
            id,
            key_time: None,
        }
    }

    /// Run the manager.
    ///
    /// The manager receives from the peripheral and forwards key events to be merged with the central's own.
    /// It also sync the `ConnectionState` to the peripheral periodically.
    pub(crate) async fn run(mut self) {
        let mut conn_state = CONNECTION_STATE.load(Ordering::Acquire);
        // Send connection state once on start
        if let Err(e) = self.transceiver.write(&SplitMessage::ConnectionState(conn_state)).await {
            match e {
                SplitDriverError::Disconnected => return,
                _ => error!("SplitDriver write error: {:?}", e),
            }
        }
        // Ask whether the peripheral supports the fast link and timed key events
        #[cfg(feature = "_ble")]
        let _ = self
            .transceiver
            .write(&SplitMessage::Hello(crate::split::ble::link::LINK_VERSION))
            .await;
        // Sync current right-half LED colors on connect
        let initial_leds = crate::cornix_led::get_right_leds_bytes();
        let _ = self.transceiver.write(&SplitMessage::LedStatus(initial_leds)).await;
        let _ = self
            .transceiver
            .write(&SplitMessage::ChargeBrightness(
                crate::cornix_led::get_charge_brightness(),
            ))
            .await;

        let mut last_sync_time = Instant::now();
        let mut subscriber = CONTROLLER_CHANNEL
            .subscriber()
            .expect("Failed to create split message subscriber: MaximumSubscribersReached");

        loop {
            // Calculate the time until the next 3000ms sync
            let elapsed = last_sync_time.elapsed().as_millis();
            let wait_time = if elapsed >= 3000 { 1 } else { 3000 - elapsed };

            // Read the message from peripheral, or sync the connection state every 1000ms.
            match select4(
                self.read_event(),
                subscriber.next_message_pure(),
                Timer::after_millis(wait_time),
                crate::cornix_led::PERIPHERAL_LED_SIGNAL.wait(),
            )
            .await
            {
                Either4::First(event) => match event {
                    Event::Key(key_event) => {
                        crate::telemetry::send_peripheral_key_event(key_event, self.key_time).await
                    }
                    Event::Battery(val) => {
                        crate::telemetry::update_peripheral_battery(self.id, val);
                    }
                    _ => {
                        if EVENT_CHANNEL.is_full() {
                            let _ = EVENT_CHANNEL.receive().await;
                        }
                        EVENT_CHANNEL.send(event).await;
                    }
                },
                Either4::Second(controller_msg) => {
                    match controller_msg {
                        #[cfg(feature = "_ble")]
                        ControllerEvent::ClearPeer => {
                            #[cfg(feature = "storage")]
                            // Clear the peer address in storage
                            FLASH_CHANNEL
                                .send(FlashOperationMessage::PeerAddress(PeerAddress::new(
                                    self.id as u8,
                                    false,
                                    [0; 6],
                                )))
                                .await;

                            // Write `ClearPeer` message to peripheral
                            debug!("Write ClearPeer message to peripheral {}", self.id);
                            if let Err(e) = self.transceiver.write(&SplitMessage::ClearPeer).await {
                                match e {
                                    SplitDriverError::Disconnected => return,
                                    _ => error!("SplitDriver write error: {:?}", e),
                                }
                            }
                        }
                        ControllerEvent::KeyboardIndicator(led_indicator) => {
                            // Send KeyboardIndicator state to peripheral
                            debug!(
                                "Sending KeyboardIndicator to peripheral {}: {:?}",
                                self.id, led_indicator
                            );
                            if let Err(e) = self
                                .transceiver
                                .write(&SplitMessage::KeyboardIndicator(led_indicator.into_bits()))
                                .await
                            {
                                match e {
                                    SplitDriverError::Disconnected => return,
                                    _ => error!("SplitDriver write error: {:?}", e),
                                }
                            }
                        }
                        ControllerEvent::Layer(layer) => {
                            // Send layer number to peripheral
                            debug!("Sending layer number to peripheral {}: {}", self.id, layer);
                            if let Err(e) = self.transceiver.write(&SplitMessage::Layer(layer)).await {
                                match e {
                                    SplitDriverError::Disconnected => return,
                                    _ => error!("SplitDriver write error: {:?}", e),
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Either4::Third(_) => {
                    // Timer elapsed, sync the connection state
                    conn_state = CONNECTION_STATE.load(Ordering::Acquire);
                    trace!("Syncing connection state to peripheral: {}", conn_state);
                    if let Err(e) = self.transceiver.write(&SplitMessage::ConnectionState(conn_state)).await {
                        match e {
                            SplitDriverError::Disconnected => return,
                            _ => error!("SplitDriver write error: {:?}", e),
                        }
                    }
                    #[cfg(feature = "_ble")]
                    if !crate::split::ble::link::peer_supports_link_features() {
                        let hello = SplitMessage::Hello(crate::split::ble::link::LINK_VERSION);
                        let _ = self.transceiver.write(&hello).await;
                    }
                    last_sync_time = Instant::now();
                }
                Either4::Fourth(()) => {
                    if crate::cornix_led::take_charge_brightness_changed() {
                        let brightness = crate::cornix_led::get_charge_brightness();
                        let _ = self.transceiver.write(&SplitMessage::ChargeBrightness(brightness)).await;
                    }
                    let rgb6 = crate::cornix_led::get_right_leds_bytes();
                    if let Err(e) = self.transceiver.write(&SplitMessage::LedStatus(rgb6)).await {
                        match e {
                            SplitDriverError::Disconnected => return,
                            _ => error!("SplitDriver write error: {:?}", e),
                        }
                    }
                }
            }
        }
    }
}

impl<const ROW: usize, const COL: usize, const ROW_OFFSET: usize, const COL_OFFSET: usize, R: SplitReader + SplitWriter>
    InputDevice for PeripheralManager<ROW, COL, ROW_OFFSET, COL_OFFSET, R>
{
    async fn read_event(&mut self) -> Event {
        loop {
            let message = self.transceiver.read().await;
            self.key_time = None;
            // Unpack timed key events
            #[cfg(feature = "_ble")]
            let message = match message {
                Ok(SplitMessage::KeyAt {
                    event,
                    anchor,
                    offset_us,
                }) => {
                    self.key_time = crate::split::ble::link::from_link_time(anchor, offset_us);
                    Ok(SplitMessage::Key(event))
                }
                Ok(SplitMessage::Hello(version)) => {
                    crate::split::ble::link::set_peer_version(version);
                    continue;
                }
                m => m,
            };
            match message {
                Ok(SplitMessage::Key(e)) => {
                    match e.pos {
                        KeyboardEventPos::Key(key_pos) => {
                            // Verify the row/col
                            if key_pos.row as usize > ROW || key_pos.col as usize > COL {
                                error!("Invalid peripheral row/col: {} {}", key_pos.row, key_pos.col);
                                continue;
                            }

                            if CONNECTION_STATE.load(core::sync::atomic::Ordering::Acquire) {
                                // Only when the connection is established, send the key event.
                                let adjusted_key_event = KeyboardEvent::key(
                                    key_pos.row + ROW_OFFSET as u8,
                                    key_pos.col + COL_OFFSET as u8,
                                    e.pressed,
                                );
                                return Event::Key(adjusted_key_event);
                            } else {
                                warn!(
                                    "Key event from peripheral is ignored because the connection is not established."
                                );
                            }
                        }
                        _ => {
                            if CONNECTION_STATE.load(core::sync::atomic::Ordering::Acquire) {
                                // Only when the connection is established, send the key event.
                                return Event::Key(e);
                            }
                        }
                    }
                }
                Ok(SplitMessage::Event(event)) => {
                    if matches!(event, Event::Battery(_)) || CONNECTION_STATE.load(core::sync::atomic::Ordering::Acquire) {
                        return event;
                    } else {
                        warn!("Event from peripheral is ignored because the connection is not established.");
                    }
                }
                Ok(_) => {
                    // Ignore other types of messages
                    debug!("Ignored non-event split message");
                }
                Err(e) => {
                    error!("Peripheral message read error: {:?}", e);
                }
            }
        }
    }
}
