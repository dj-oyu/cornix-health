use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use bt_hci::cmd::le::{LeReadLocalSupportedFeatures, LeSetPhy, LeSetScanParams};
use bt_hci::controller::{ControllerCmdAsync, ControllerCmdSync};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_deadline, with_timeout};
use embedded_storage_async::nor_flash::NorFlash;
use heapless::{Vec, VecView};
use trouble_host::prelude::*;
#[cfg(feature = "controller")]
use {
    crate::channel::{CONTROLLER_CHANNEL, send_controller_event},
    crate::event::ControllerEvent,
};

use crate::ble::{SLEEPING_STATE, update_ble_phy, update_conn_params};
use crate::channel::FLASH_CHANNEL;
use crate::event::Event;
#[cfg(feature = "storage")]
use crate::split::ble::PeerAddress;
use crate::split::ble::link;
use crate::split::driver::{PeripheralManager, SplitDriverError, SplitReader, SplitWriter};
use crate::split::{SPLIT_MESSAGE_MAX_SIZE, SplitMessage};
use crate::storage::{FlashOperationMessage, Storage};
use crate::{CONNECTION_STATE, SPLIT_CENTRAL_SLEEP_TIMEOUT_SECONDS};

pub(crate) static STACK_STARTED: Signal<crate::RawMutex, bool> = Signal::new();
pub(crate) static PERIPHERAL_FOUND: Signal<crate::RawMutex, (u8, BdAddr)> = Signal::new();

// Signals and mutex for syncing scanning state between scanning task and peripheral manager
static START_SCANNING: Signal<crate::RawMutex, ()> = Signal::new();
static STOP_SCANNING: Signal<crate::RawMutex, ()> = Signal::new();
static SCANNING_MUTEX: Mutex<crate::RawMutex, ()> = Mutex::new(());

/// Sleep management signal for BLE Split Central
///
/// This signal serves dual purposes for sleep management:
/// - `signal(true)`: Indicates central has entered sleep mode
/// - `signal(false)`: Indicates activity detected, wake up or reset sleep timer
pub(crate) static CENTRAL_SLEEP: Signal<crate::RawMutex, bool> = Signal::new();

/// Gatt service used in split central to send split message to peripheral
#[gatt_service(uuid = "4dd5fbaa-18e5-4b07-bf0a-353698659946")]
struct SplitBleCentralService {
    #[characteristic(uuid = "0e6313e3-bd0b-45c2-8d2e-37a2e8128bc3", read, notify)]
    message_to_central: [u8; SPLIT_MESSAGE_MAX_SIZE],

    #[characteristic(uuid = "4b3514fb-cae4-4d38-a097-3a2a3d1c3b9c", write_without_response, read, notify)]
    message_to_peripheral: [u8; SPLIT_MESSAGE_MAX_SIZE],
}

/// Gatt server in split peripheral
#[gatt_server]
struct BleSplitCentralServer {
    service: SplitBleCentralService,
}

pub async fn scan_peripherals<
    'a,
    C: Controller
        + ControllerCmdSync<LeSetScanParams>
        + ControllerCmdAsync<LeSetPhy>
        + ControllerCmdSync<LeReadLocalSupportedFeatures>,
>(
    stack: &'a Stack<'a, C, DefaultPacketPool>,
    addrs: &RefCell<VecView<Option<[u8; 6]>>>,
) {
    loop {
        // Wait unitil `START_SCANNING` is signaled
        START_SCANNING.wait().await;
        // Check whether the scanning is needed, aka there's empty slot in the addr list.
        let need_scan = !addrs.borrow().iter().all(|a| a.is_some());
        if need_scan {
            let scanning_fut = async {
                loop {
                    let Host { central, .. } = stack.build();
                    wait_for_stack_started().await;
                    let mut scanner = Scanner::new(central);
                    let scan_config = ScanConfig {
                        active: false,
                        ..Default::default()
                    };
                    let _guard = SCANNING_MUTEX.lock().await;
                    if let Ok(_session) = scanner.scan(&scan_config).await {
                        info!("Start scanning peripherals");
                        STOP_SCANNING.wait().await;
                        info!("Stop scanning");
                    }
                }
            };
            let update_addrs_fut = async {
                loop {
                    let (found_peripheral_id, addr) = PERIPHERAL_FOUND.wait().await;
                    let scanned_addr = addr.into_inner();
                    if let Some(Some(stored_addr)) = addrs.borrow_mut().get_mut(found_peripheral_id as usize)
                        && *stored_addr == scanned_addr
                    {
                        continue;
                    }

                    info!("Scanned new peripheral {:?}", scanned_addr);
                    let mut slot_updated = false;
                    if let Some(slot) = addrs.borrow_mut().get_mut(found_peripheral_id as usize)
                        && slot.is_none()
                    {
                        // Update only when the slot is empty
                        *slot = Some(scanned_addr);
                        slot_updated = true;
                    }

                    // Update stored addr.
                    // This cannot be put inside the `addrs.borrow_mut()` block because the sending is async
                    if slot_updated {
                        FLASH_CHANNEL
                            .send(FlashOperationMessage::PeerAddress(PeerAddress::new(
                                found_peripheral_id,
                                true,
                                scanned_addr,
                            )))
                            .await;
                    }

                    if addrs.borrow().iter().all(|a| a.is_some()) {
                        break;
                    }
                }
            };

            // Scan until all peripherals are scanned
            // TODO: Timeout?
            select(scanning_fut, update_addrs_fut).await;
        }
    }
}

/// Read peripheral addresses from storage.
///
/// # Arguments
///
/// * `storage` - The storage to read peripheral addresses from
pub async fn read_peripheral_addresses<
    const PERI_NUM: usize,
    F: NorFlash,
    const ROW: usize,
    const COL: usize,
    const NUM_LAYER: usize,
    const NUM_ENCODER: usize,
>(
    storage: &mut Storage<F, ROW, COL, NUM_LAYER, NUM_ENCODER>,
) -> RefCell<Vec<Option<[u8; 6]>, PERI_NUM>> {
    let mut peripheral_addresses: heapless::Vec<Option<[u8; 6]>, PERI_NUM> = heapless::Vec::new();
    for id in 0..PERI_NUM {
        if let Ok(Some(peer_address)) = storage.read_peer_address(id as u8).await
            && peer_address.is_valid
        {
            peripheral_addresses.push(Some(peer_address.address)).unwrap();
            continue;
        }
        peripheral_addresses.push(None).unwrap();
    }
    RefCell::new(peripheral_addresses)
}

// When no peripheral address is saved, the central should first scan for peripheral.
// This handler is used to handle the scan result.
pub(crate) struct ScanHandler {}

impl EventHandler for ScanHandler {
    fn on_vendor(&self, vendor: &bt_hci::event::Vendor) {
        link::on_vendor_event(vendor);
    }

    fn on_adv_reports(&self, mut it: LeAdvReportsIter<'_>) {
        while let Some(Ok(report)) = it.next() {
            // Check advertisement data
            if report.data.len() < 25 {
                continue;
            }
            if report.data[4] == 0x07
                && report.data[5..].starts_with(&[
                    // uuid: 4dd5fbaa-18e5-4b07-bf0a-353698659946
                    70u8, 153u8, 101u8, 152u8, 54u8, 53u8, 10u8, 191u8, 7u8, 75u8, 229u8, 24u8, 170u8, 251u8, 213u8,
                    77u8,
                ])
                && report.data[21..25] == [0x04, 0xff, 0x18, 0xe1]
            {
                // Uuid and manufacturer specific data check passed
                let peripheral_id = report.data[25];
                info!("Found split peripheral: id={:?}, addr={:?}", peripheral_id, report.addr);
                PERIPHERAL_FOUND.signal((peripheral_id, report.addr));
                break;
            }
        }
    }
}

pub(crate) async fn run_ble_peripheral_manager<
    'a,
    C: Controller
        + ControllerCmdSync<LeSetScanParams>
        + ControllerCmdAsync<LeSetPhy>
        + ControllerCmdSync<LeReadLocalSupportedFeatures>,
    const ROW: usize,
    const COL: usize,
    const ROW_OFFSET: usize,
    const COL_OFFSET: usize,
>(
    peri_id: usize,
    addrs: &RefCell<VecView<Option<[u8; 6]>>>,
    stack: &'a Stack<'a, C, DefaultPacketPool>,
) {
    trace!("SPLIT_MESSAGE_MAX_SIZE: {}", SPLIT_MESSAGE_MAX_SIZE);

    #[cfg(feature = "controller")]
    let mut controller_pub = unwrap!(CONTROLLER_CHANNEL.publisher());

    loop {
        // Check until the address is available
        let address = loop {
            if let Some(Some(addr)) = addrs.borrow().get(peri_id) {
                break Address::random(*addr);
            }
            if !START_SCANNING.signaled() {
                START_SCANNING.signal(());
            }
            // Check again after 500ms
            embassy_time::Timer::after_millis(500).await;
        };
        info!("Peripheral peer address: {:?}", address);

        let Host { mut central, .. } = stack.build();
        let config = ConnectConfig {
            connect_params: defaul_central_conn_param(),
            scan_config: ScanConfig {
                filter_accept_list: &[(address.kind, &address.addr)],
                ..Default::default()
            },
        };
        wait_for_stack_started().await;

        crate::telemetry::set_peripheral_connected(peri_id, false);
        #[cfg(feature = "controller")]
        send_controller_event(&mut controller_pub, ControllerEvent::SplitPeripheral(peri_id, false));

        // Connect to peripheral
        match with_timeout(Duration::from_secs(5), async {
            if let Ok(_guard) = SCANNING_MUTEX.try_lock() {
                info!("Start connecting to peripheral {}", peri_id);
                central.connect(&config).await
            } else {
                STOP_SCANNING.signal(());
                let _guard = SCANNING_MUTEX.lock().await;
                // Wait a little bit to ensure that the scanning has been fully stopped
                embassy_time::Timer::after_millis(100).await;
                info!("Start connecting to peripheral {}", peri_id);
                central.connect(&config).await
            }
        })
        .await
        {
            Ok(Ok(conn)) => {
                info!("Connected to peripheral {}", peri_id);
                crate::telemetry::set_peripheral_connected(peri_id, true);

                #[cfg(feature = "controller")]
                send_controller_event(&mut controller_pub, ControllerEvent::SplitPeripheral(peri_id, true));

                if let Err(e) =
                    run_central_manager_task::<_, _, ROW, COL, ROW_OFFSET, COL_OFFSET>(peri_id, stack, &conn).await
                {
                    #[cfg(feature = "defmt")]
                    let e = defmt::Debug2Format(&e);
                    error!("BLE central error: {:?}", e);
                }
                link::on_disconnected();
                crate::telemetry::set_peripheral_connected(peri_id, false);
            }
            Ok(Err(e)) => {
                #[cfg(feature = "defmt")]
                let e = defmt::Debug2Format(&e);
                error!("Connect to peripheral {} error: {:?}", peri_id, e);
            }
            Err(_) => {
                // Connect to peripheral timeout
                warn!("Connect to peripheral {} timeout, clearing", peri_id);
                if let Some(addr) = addrs.borrow_mut().get_mut(peri_id) {
                    *addr = None
                };
            }
        }
        // Reconnect after 500ms
        embassy_time::Timer::after_millis(500).await;
    }
}

fn defaul_central_conn_param() -> ConnectParams {
    ConnectParams {
        min_connection_interval: Duration::from_micros(7500),
        max_connection_interval: Duration::from_micros(7500),
        max_latency: 0, // Setting up the connection: answer right away
        supervision_timeout: Duration::from_secs(5),
        ..Default::default()
    }
}

/// Split link between bursts of typing. The peripheral skips events while it has nothing to send, but
/// still sends a key at the very next one. Only messages to the peripheral (LEDs, layer) wait longer.
fn normal_conn_param() -> ConnectParams {
    ConnectParams {
        max_latency: link::NORMAL_LATENCY,
        ..defaul_central_conn_param()
    }
}

/// Idle split link while the keyboard is still in use by a connected host.
/// The peripheral may still send a key at any 20ms event; it only skips listening for up to 500ms,
/// so the return to the active parameters stays well under a second.
fn light_sleep_conn_param() -> ConnectParams {
    ConnectParams {
        min_connection_interval: Duration::from_millis(20),
        max_connection_interval: Duration::from_millis(20),
        max_latency: 24, // 500ms
        supervision_timeout: Duration::from_secs(6),
        ..Default::default()
    }
}

/// Idle split link while no host is using the keyboard (not connected, or suspended).
fn deep_sleep_conn_param() -> ConnectParams {
    ConnectParams {
        min_connection_interval: Duration::from_millis(100),
        max_connection_interval: Duration::from_millis(100),
        max_latency: 4, // 500ms
        supervision_timeout: Duration::from_secs(6),
        ..Default::default()
    }
}

/// Upper bound for new connection parameters to take effect
/// (peripheral latency plus the link layer's update instant, in the deep sleep case).
const SETTLE_TIMEOUT: Duration = Duration::from_millis(1500);

/// Pause in typing after which the fast interval is given up
const FAST_HOLD: Duration = Duration::from_secs(3);

/// Connections lost at the fast interval in a row. After `MAX_FAST_LINK_LOSSES` it stays off until reboot.
static FAST_LINK_LOSSES: AtomicU8 = AtomicU8::new(0);
const MAX_FAST_LINK_LOSSES: u8 = 3;
static FAST_LINK_IN_USE: AtomicBool = AtomicBool::new(false);

async fn run_central_manager_task<
    'a,
    C: Controller + ControllerCmdAsync<LeSetPhy> + ControllerCmdSync<LeReadLocalSupportedFeatures>,
    P: PacketPool,
    const ROW: usize,
    const COL: usize,
    const ROW_OFFSET: usize,
    const COL_OFFSET: usize,
>(
    id: usize,
    stack: &'a Stack<'a, C, P>,
    conn: &Connection<'a, P>,
) -> Result<(), BleHostError<C::Error>> {
    link::on_connected(conn.handle());
    let client = GattClient::<C, P, 10>::new(stack, conn).await?;

    // Use 2M Phy
    update_ble_phy(stack, conn).await;

    info!("Updating connection parameters for peripheral");
    update_conn_params(stack, conn, &defaul_central_conn_param()).await;

    match select3(
        ble_central_task(&client, conn),
        run_peripheral_manager::<_, _, ROW, COL, ROW_OFFSET, COL_OFFSET>(id, &client),
        sleep_manager_task(stack, conn),
    )
    .await
    {
        Either3::First(e) => e,
        Either3::Second(e) => e,
        Either3::Third(e) => e,
    }
}

async fn ble_central_task<'a, C: Controller + ControllerCmdAsync<LeSetPhy>, P: PacketPool>(
    client: &GattClient<'a, C, P, 10>,
    conn: &Connection<'a, P>,
) -> Result<(), BleHostError<C::Error>> {
    // Simply monitor connection status
    let conn_check = async {
        while conn.is_connected() {
            Timer::after_secs(5).await;
        }
    };

    match select(client.task(), conn_check).await {
        Either::First(e) => e,
        Either::Second(_) => {
            info!("Connection lost");
            Ok(())
        }
    }
}

async fn run_peripheral_manager<
    'a,
    C: Controller + ControllerCmdAsync<LeSetPhy>,
    P: PacketPool,
    const ROW: usize,
    const COL: usize,
    const ROW_OFFSET: usize,
    const COL_OFFSET: usize,
>(
    id: usize,
    client: &GattClient<'a, C, P, 10>,
) -> Result<(), BleHostError<C::Error>> {
    let services = client
        .services_by_uuid(&Uuid::new_long([
            70u8, 153u8, 101u8, 152u8, 54u8, 53u8, 10u8, 191u8, 7u8, 75u8, 229u8, 24u8, 170u8, 251u8, 213u8, 77u8,
        ]))
        .await?;
    info!("Services found");
    if let Some(service) = services.first() {
        let message_to_central = client
            .characteristic_by_uuid::<[u8; SPLIT_MESSAGE_MAX_SIZE]>(
                service,
                // uuid: 0e6313e3-bd0b-45c2-8d2e-37a2e8128bc3
                &Uuid::Uuid128([
                    195u8, 139u8, 18u8, 232u8, 162u8, 55u8, 46u8, 141u8, 194u8, 69u8, 11u8, 189u8, 227u8, 19u8, 99u8,
                    14u8,
                ]),
            )
            .await?;
        info!("Message to central found");
        let message_to_peripheral = client
            .characteristic_by_uuid::<[u8; SPLIT_MESSAGE_MAX_SIZE]>(
                service,
                // uuid: 4b3514fb-cae4-4d38-a097-3a2a3d1c3b9c
                &Uuid::Uuid128([
                    156u8, 59u8, 28u8, 61u8, 42u8, 58u8, 151u8, 160u8, 56u8, 77u8, 228u8, 202u8, 251u8, 20u8, 53u8,
                    75u8,
                ]),
            )
            .await?;
        info!("Subscribing notifications");
        let listener = client.subscribe(&message_to_central, false).await?;
        let split_ble_driver = BleSplitCentralDriver::new(listener, message_to_peripheral, client);
        let peripheral_manager = PeripheralManager::<ROW, COL, ROW_OFFSET, COL_OFFSET, _>::new(split_ble_driver, id);
        peripheral_manager.run().await;
        info!("Peripheral manager stopped");
    };
    Ok(())
}

/// Ble central driver which reads and writes the split message.
///
/// Different from serial, BLE split message is processed in a separate service.
/// The BLE service should keep running, it processes the split message in the callback, which is not async.
/// It's impossible to implement `SplitReader` or `SplitWriter` for BLE service,
/// so we need this wrapper to forward split message to channel.
pub(crate) struct BleSplitCentralDriver<'a, 'b, 'c, C: Controller + ControllerCmdAsync<LeSetPhy>, P: PacketPool> {
    // Listener for split message from peripheral
    listener: NotificationListener<'b, 512>,
    // Characteristic to send split message to peripheral
    message_to_peripheral: Characteristic<[u8; SPLIT_MESSAGE_MAX_SIZE]>,
    // Client
    client: &'c GattClient<'a, C, P, 10>,
    // Cached connection state
    connection_state: bool,
}

impl<'a, 'b, 'c, C: Controller + ControllerCmdAsync<LeSetPhy>, P: PacketPool> BleSplitCentralDriver<'a, 'b, 'c, C, P> {
    pub(crate) fn new(
        listener: NotificationListener<'b, 512>,
        message_to_peripheral: Characteristic<[u8; SPLIT_MESSAGE_MAX_SIZE]>,
        client: &'c GattClient<'a, C, P, 10>,
    ) -> Self {
        Self {
            listener,
            message_to_peripheral,
            client,
            connection_state: CONNECTION_STATE.load(Ordering::Acquire),
        }
    }
}

impl<'a, 'b, 'c, C: Controller + ControllerCmdAsync<LeSetPhy>, P: PacketPool> SplitReader
    for BleSplitCentralDriver<'a, 'b, 'c, C, P>
{
    async fn read(&mut self) -> Result<SplitMessage, SplitDriverError> {
        let data = self.listener.next().await;
        let message = postcard::from_bytes(data.as_ref()).map_err(|_| SplitDriverError::DeserializeError)?;
        info!("Received split message: {:?}", message);

        // Update last activity time when receiving key events from peripheral
        match &message {
            SplitMessage::Key(_) | SplitMessage::KeyAt { .. } => {
                debug!("Key activity detected from peripheral");
                update_activity_time();
            }
            // Periodic battery/charging reports are not user activity. Counting them would
            // restart the sleep timer every ADC poll and keep the split link awake forever.
            SplitMessage::Event(Event::Battery(_) | Event::ChargingState(_)) => {}
            SplitMessage::Event(_) => {
                debug!("Event activity detected from peripheral");
                update_activity_time();
            }
            _ => {}
        }

        Ok(message)
    }
}

impl<'a, 'b, 'c, C: Controller + ControllerCmdAsync<LeSetPhy>, P: PacketPool> SplitWriter
    for BleSplitCentralDriver<'a, 'b, 'c, C, P>
{
    async fn write(&mut self, message: &SplitMessage) -> Result<usize, SplitDriverError> {
        if let SplitMessage::ConnectionState(state) = message {
            // ConnectionState changed, update cached state and notify peripheral
            if self.connection_state != *state {
                self.connection_state = *state;
            }
        }
        // Always sync the connection state to peripheral since central doesn't know the CONNECTION_STATE of the peripheral.
        let mut buf = [0_u8; SPLIT_MESSAGE_MAX_SIZE];
        match postcard::to_slice(&message, &mut buf) {
            Ok(_bytes) => {
                if let Err(e) = self
                    .client
                    .write_characteristic_without_response(&self.message_to_peripheral, &buf)
                    .await
                {
                    if let BleHostError::BleHost(Error::NotFound) = e {
                        error!("Peripheral disconnected");
                        return Err(SplitDriverError::Disconnected);
                    }
                    #[cfg(feature = "defmt")]
                    let e = defmt::Debug2Format(&e);
                    error!("BLE message_to_peripheral_write error: {:?}", e);
                }
            }
            Err(e) => error!("Postcard serialize split message error: {}", e),
        };

        Ok(SPLIT_MESSAGE_MAX_SIZE)
    }
}

/// Wait for the BLE stack to start.
///
/// If the BLE stack has been started, wait 500ms then quit.
pub(crate) async fn wait_for_stack_started() {
    loop {
        if STACK_STARTED.signaled() {
            embassy_time::Timer::after_millis(500).await;
            break;
        }
        embassy_time::Timer::after_millis(500).await;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
enum LinkSpeed {
    /// 7.5ms, set up by the connection itself
    Setup,
    /// 7.5ms, the peripheral skips empty events
    Normal,
    /// 2ms (LLPM) while typing
    Fast,
    /// 20ms
    LightSleep,
    /// 100ms
    DeepSleep,
}

impl LinkSpeed {
    fn is_sleep(self) -> bool {
        matches!(self, Self::LightSleep | Self::DeepSleep)
    }
}

/// Speed manager for the connection between split central and peripheral: fast while typing, slow when
/// idle. `CENTRAL_SLEEP` reports activity (false) and the host going away (true).
async fn sleep_manager_task<
    'a,
    C: Controller + ControllerCmdAsync<LeSetPhy> + ControllerCmdSync<LeReadLocalSupportedFeatures>,
    P: PacketPool,
>(
    stack: &'a Stack<'a, C, P>,
    conn: &Connection<'a, P>,
) -> Result<(), BleHostError<C::Error>> {
    #[cfg(feature = "controller")]
    let mut controller_pub = unwrap!(CONTROLLER_CHANNEL.publisher());

    // Every (re)connection starts with the active parameters, whatever the previous link was doing.
    SLEEPING_STATE.store(false, Ordering::Release);
    crate::telemetry::set_split_link_slow(false);

    if FAST_LINK_IN_USE.swap(false, Ordering::AcqRel) {
        let losses = FAST_LINK_LOSSES.load(Ordering::Acquire).saturating_add(1);
        FAST_LINK_LOSSES.store(losses, Ordering::Release);
        warn!("Split link was lost at the fast interval, {} in a row", losses);
    }
    let mut fast_failures = 0;

    let mut speed = LinkSpeed::Setup;
    let mut last_activity = Instant::now();
    loop {
        // When to slow down without further activity
        let slow_down_at = match speed {
            LinkSpeed::Setup | LinkSpeed::Fast => Some(last_activity + FAST_HOLD),
            LinkSpeed::Normal if SPLIT_CENTRAL_SLEEP_TIMEOUT_SECONDS > 0 => {
                Some(last_activity + Duration::from_secs(SPLIT_CENTRAL_SLEEP_TIMEOUT_SECONDS.into()))
            }
            _ => None,
        };
        let event = match slow_down_at {
            Some(at) => with_deadline(at, CENTRAL_SLEEP.wait()).await.ok(),
            None => Some(CENTRAL_SLEEP.wait().await),
        };

        let host_in_use = CONNECTION_STATE.load(Ordering::Acquire);
        let target = match event {
            Some(false) => {
                last_activity = Instant::now();
                let fast_allowed = host_in_use
                    && link::peer_supports_link_features()
                    && fast_failures < 2
                    && FAST_LINK_LOSSES.load(Ordering::Acquire) < MAX_FAST_LINK_LOSSES;
                if fast_allowed {
                    LinkSpeed::Fast
                } else if speed.is_sleep() {
                    LinkSpeed::Normal
                } else {
                    speed
                }
            }
            // Host suspended or advertising timed out
            Some(true) if SPLIT_CENTRAL_SLEEP_TIMEOUT_SECONDS > 0 => LinkSpeed::DeepSleep,
            Some(true) => speed,
            None => match speed {
                LinkSpeed::Setup | LinkSpeed::Fast => LinkSpeed::Normal,
                // Sleep lightly as long as a host may be in use
                _ if host_in_use => LinkSpeed::LightSleep,
                _ => LinkSpeed::DeepSleep,
            },
        };
        if target == speed {
            continue;
        }
        info!("Split link speed: {:?} -> {:?}", speed, target);

        if target.is_sleep() {
            crate::telemetry::set_split_link_slow(true);
            let params = if target == LinkSpeed::DeepSleep {
                deep_sleep_conn_param()
            } else {
                light_sleep_conn_param()
            };
            update_conn_params(stack, conn, &params).await;
            FAST_LINK_IN_USE.store(false, Ordering::Release);
            if !speed.is_sleep() {
                SLEEPING_STATE.store(true, Ordering::Release);
                #[cfg(feature = "controller")]
                send_controller_event(&mut controller_pub, ControllerEvent::Sleep(true));
            }
            speed = target;
            continue;
        }

        if speed.is_sleep() {
            SLEEPING_STATE.store(false, Ordering::Release);
            #[cfg(feature = "controller")]
            send_controller_event(&mut controller_pub, ControllerEvent::Sleep(false));
        }
        if speed.is_sleep() || target == LinkSpeed::Normal {
            update_conn_params(stack, conn, &normal_conn_param()).await;
            // Keep the longer hold until the faster interval is really in effect
            link::wait_for_interval(5_000..=8_000, SETTLE_TIMEOUT).await;
            crate::telemetry::set_split_link_slow(false);
            if speed == LinkSpeed::Fast {
                // Typed a whole burst without losing the link
                FAST_LINK_LOSSES.store(0, Ordering::Release);
            }
            FAST_LINK_IN_USE.store(false, Ordering::Release);
            speed = LinkSpeed::Normal;
        }
        if target == LinkSpeed::Fast {
            // The controller only accepts the fast interval coming from 10ms or less, so it has to be
            // confirmed first. Anchor points also have to work to notice whether the switch succeeded.
            if !link::wait_for_interval(5_000..=10_000, Duration::from_millis(500)).await {
                fast_failures += 1;
                continue;
            }
            FAST_LINK_IN_USE.store(true, Ordering::Release);
            if link::request_fast_interval(conn.handle()).await
                && link::wait_for_interval(1..=link::FAST_INTERVAL_US + 500, SETTLE_TIMEOUT).await
            {
                speed = LinkSpeed::Fast;
                crate::telemetry::set_fast_link_seen();
            } else {
                warn!("Fast interval did not take effect");
                fast_failures += 1;
                FAST_LINK_IN_USE.store(false, Ordering::Release);
                // Whatever the link is doing now, bring it back to known parameters
                update_conn_params(stack, conn, &normal_conn_param()).await;
                speed = LinkSpeed::Normal;
            }
        }
    }
}

/// Update the activity time to indicate user activity
/// This function triggers activity wakeup signal for sleep management
pub(crate) fn update_activity_time() {
    CENTRAL_SLEEP.signal(false);
    debug!("Activity detected, signaling wakeup");
}
