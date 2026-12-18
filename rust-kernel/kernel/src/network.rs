use bootloader_api::info::{MemoryRegion, MemoryRegionKind};
use core::{
    ptr::{self, NonNull},
    sync::atomic::{AtomicU64, Ordering},
};
use crate::sync::Mutex;
use spin::Once;
use virtio_drivers::{
    device::net::VirtIONetRaw,
    transport::{
        pci::{
            bus::{Command, ConfigurationAccess, DeviceFunction, PciRoot},
            virtio_device_type, PciTransport,
        },
        DeviceType,
    },
    BufferDirection, Hal,
};

const PAGE_SIZE: u64 = 4096;
const RX_BUFFER_SIZE: usize = 2048;
const TX_BUFFER_SIZE: usize = 4096;
const QUEUE_SIZE: usize = 8;
const PCI_CONFIG_ADDRESS: u16 = 0xcf8;
const PCI_CONFIG_DATA: u16 = 0xcfc;
const MAX_ETHERNET_FRAME: usize = 1518;
const MIN_ETHERNET_FRAME: usize = 14;

static PHYSICAL_MEMORY_OFFSET: AtomicU64 = AtomicU64::new(0);
static DMA_START: AtomicU64 = AtomicU64::new(0);
static DMA_NEXT: AtomicU64 = AtomicU64::new(0);
static TX_BUFFER: AtomicU64 = AtomicU64::new(0);
static RX_BUFFER: AtomicU64 = AtomicU64::new(0);
static TX_FRAMES: AtomicU64 = AtomicU64::new(0);
static RX_FRAMES: AtomicU64 = AtomicU64::new(0);

type NetworkDriver = VirtIONetRaw<NetworkHal, PciTransport, QUEUE_SIZE>;
static NETWORK: Once<Mutex<NetworkState>> = Once::new();

struct NetworkState {
    driver: NetworkDriver,
    rx_token: u16,
    rx_completed: Option<u16>,
    tx_token: Option<u16>,
    tx_len: usize,
}

pub fn init(memory_regions: &[MemoryRegion], physical_memory_offset: Option<u64>) {
    let Some(physical_memory_offset) = physical_memory_offset else {
        serial::write_str("Network disabled: physical memory mapping is unavailable.\n");
        return;
    };
    PHYSICAL_MEMORY_OFFSET.store(physical_memory_offset, Ordering::Release);

    let dma_region = memory_regions
        .iter()
        .filter(|region| region.kind == MemoryRegionKind::Usable)
        .filter_map(|region| {
            let start = align_up(region.start.max(0x10_0000), PAGE_SIZE);
            let end = align_down(region.end);
            (end > start).then_some((start, end))
        })
        .max_by_key(|(start, end)| end - start);
    let Some((dma_start, dma_end)) = dma_region else {
        serial::write_str("Network disabled: no usable DMA memory region was found.\n");
        return;
    };
    DMA_START.store(dma_start, Ordering::Release);
    DMA_NEXT.store(dma_end, Ordering::Release);

    let mut pci_root = PciRoot::new(PciConfigPorts);
    for bus in 0..=u8::MAX {
        for (device_function, info) in pci_root.enumerate_bus(bus) {
            if virtio_device_type(&info) != Some(DeviceType::Network) {
                continue;
            }

            let (_, command) = pci_root.get_status_command(device_function);
            pci_root.set_command(
                device_function,
                command | Command::MEMORY_SPACE | Command::BUS_MASTER,
            );
            let transport = match PciTransport::new::<NetworkHal, _>(&mut pci_root, device_function)
            {
                Ok(transport) => transport,
                Err(_) => {
                    serial::write_str(
                        "VirtIO network device found, but PCI transport setup failed.\n",
                    );
                    continue;
                }
            };
            let mut driver = match NetworkDriver::new(transport) {
                Ok(driver) => driver,
                Err(_) => {
                    serial::write_str("VirtIO network device found, but initialization failed.\n");
                    continue;
                }
            };

            let Ok((_, tx_buffer)) = NetworkHal::allocate_pages(1) else {
                serial::write_str("Network disabled: could not allocate a TX DMA buffer.\n");
                return;
            };
            let Ok((_, rx_buffer)) = NetworkHal::allocate_pages(1) else {
                serial::write_str("Network disabled: could not allocate an RX DMA buffer.\n");
                return;
            };
            TX_BUFFER.store(tx_buffer.as_ptr() as usize as u64, Ordering::Release);
            RX_BUFFER.store(rx_buffer.as_ptr() as usize as u64, Ordering::Release);

            let rx_slice =
                unsafe { core::slice::from_raw_parts_mut(rx_buffer.as_ptr(), RX_BUFFER_SIZE) };
            // SAFETY: The RX buffer is a dedicated DMA page and remains allocated while the
            // network driver is alive. It is not accessed until its descriptor completes.
            let rx_token = match unsafe { driver.receive_begin(rx_slice) } {
                Ok(token) => token,
                Err(_) => {
                    serial::write_str("Network disabled: could not post an RX buffer.\n");
                    return;
                }
            };
            let mac = driver.mac_address();
            NETWORK.call_once(|| {
                Mutex::new(NetworkState {
                    driver,
                    rx_token,
                    rx_completed: None,
                    tx_token: None,
                    tx_len: 0,
                })
            });
            serial::write_str("VirtIO network ready on PCI bus ");
            serial::write_u64(bus as u64);
            serial::write_str("; MAC ");
            write_mac(&mac);
            serial::write_str(". Link-layer TX/RX enabled.\n");
            return;
        }
    }

    serial::write_str("No VirtIO network device was found on PCI buses 0-255.\n");
}

pub fn mac_address() -> Option<[u8; 6]> {
    NETWORK.get().map(|state| state.lock().driver.mac_address())
}

pub fn tx_frames() -> u64 {
    TX_FRAMES.load(Ordering::Relaxed)
}

pub fn rx_frames() -> u64 {
    RX_FRAMES.load(Ordering::Relaxed)
}

pub fn poll() {
    let Some(state) = NETWORK.get() else {
        return;
    };
    let mut state = state.lock();
    if state.rx_completed.is_none() {
        state.rx_completed = state.driver.poll_receive();
    }
    if let Some(token) = state.tx_token {
        if state.driver.poll_transmit() == Some(token) {
            let buffer = tx_buffer_slice(state.tx_len);
            // SAFETY: This is the same dedicated DMA buffer passed to transmit_begin, and the
            // completed token confirms the device has stopped using it.
            if unsafe { state.driver.transmit_complete(token, buffer) }.is_ok() {
                TX_FRAMES.fetch_add(1, Ordering::Relaxed);
            }
            state.tx_token = None;
            state.tx_len = 0;
        }
    }
}

pub fn receive_frame(output: &mut [u8]) -> Result<Option<usize>, &'static str> {
    let Some(state) = NETWORK.get() else {
        return Err("no VirtIO network device is connected");
    };
    let mut state = state.lock();
    if state.rx_completed.is_none() {
        state.rx_completed = state.driver.poll_receive();
    }
    let Some(token) = state.rx_completed.take() else {
        return Ok(None);
    };
    if token != state.rx_token {
        return Err("VirtIO network returned an unexpected RX descriptor");
    }
    let rx_buffer = rx_buffer_slice();
    // SAFETY: The RX buffer is the same dedicated DMA page posted for this token. The completed
    // descriptor means the device has finished writing to it.
    let (header_len, frame_len) = unsafe { state.driver.receive_complete(token, rx_buffer) }
        .map_err(|_| "VirtIO network receive failed")?;
    let valid_header = header_len <= rx_buffer.len();
    let available_len = rx_buffer.len().saturating_sub(header_len);
    let copied = frame_len.min(available_len).min(output.len());
    if valid_header {
        output[..copied].copy_from_slice(&rx_buffer[header_len..header_len + copied]);
    }

    // SAFETY: The completed buffer is immediately reposted and is not accessed again until the
    // next completion is observed.
    state.rx_token = unsafe { state.driver.receive_begin(rx_buffer) }
        .map_err(|_| "could not repost the VirtIO network RX buffer")?;
    if !valid_header {
        return Err("VirtIO network returned an invalid header length");
    }
    if frame_len > output.len() || frame_len > available_len {
        return Err("receive buffer is too small for the Ethernet frame");
    }
    RX_FRAMES.fetch_add(1, Ordering::Relaxed);
    Ok(Some(frame_len))
}

pub fn transmit_frame(frame: &[u8]) -> Result<(), &'static str> {
    if !(MIN_ETHERNET_FRAME..=MAX_ETHERNET_FRAME).contains(&frame.len()) {
        return Err("Ethernet frames must be between 14 and 1518 bytes");
    }
    let Some(state) = NETWORK.get() else {
        return Err("no VirtIO network device is connected");
    };
    let mut state = state.lock();
    if state.tx_token.is_some() {
        return Err("a VirtIO network transmission is still pending");
    }
    if !state.driver.can_send() {
        return Err("VirtIO network TX queue is full");
    }

    let mut buffer = tx_buffer_slice(TX_BUFFER_SIZE);
    let header_len = state
        .driver
        .fill_buffer_header(&mut buffer)
        .map_err(|_| "could not initialize the VirtIO network TX header")?;
    let padded_len = frame.len().max(60);
    let end = header_len
        .checked_add(padded_len)
        .filter(|end| *end <= buffer.len())
        .ok_or("Ethernet frame exceeds the TX buffer")?;
    buffer[header_len..header_len + frame.len()].copy_from_slice(frame);
    buffer[header_len + frame.len()..end].fill(0);

    // SAFETY: The combined header/frame slice is in a persistent DMA page and remains untouched
    // until poll() observes completion and calls transmit_complete.
    let token = unsafe { state.driver.transmit_begin(&buffer[..end]) }
        .map_err(|_| "VirtIO network TX submission failed")?;
    state.tx_token = Some(token);
    state.tx_len = end;
    Ok(())
}

pub fn send_gateway_arp_probe() -> Result<(), &'static str> {
    let mac = mac_address().ok_or("no VirtIO network device is connected")?;
    let mut frame = [0u8; 60];
    frame[..6].fill(0xff);
    frame[6..12].copy_from_slice(&mac);
    frame[12..14].copy_from_slice(&0x0806u16.to_be_bytes());
    frame[14..16].copy_from_slice(&1u16.to_be_bytes());
    frame[16..18].copy_from_slice(&0x0800u16.to_be_bytes());
    frame[18] = 6;
    frame[19] = 4;
    frame[20..22].copy_from_slice(&1u16.to_be_bytes());
    frame[22..28].copy_from_slice(&mac);
    frame[28..32].copy_from_slice(&[10, 0, 2, 15]);
    frame[38..42].copy_from_slice(&[10, 0, 2, 2]);
    transmit_frame(&frame)
}

fn tx_buffer_slice(length: usize) -> &'static mut [u8] {
    let address = TX_BUFFER.load(Ordering::Acquire) as *mut u8;
    unsafe { core::slice::from_raw_parts_mut(address, length) }
}

fn rx_buffer_slice() -> &'static mut [u8] {
    let address = RX_BUFFER.load(Ordering::Acquire) as *mut u8;
    unsafe { core::slice::from_raw_parts_mut(address, RX_BUFFER_SIZE) }
}

fn write_mac(mac: &[u8; 6]) {
    for (index, byte) in mac.iter().enumerate() {
        if index != 0 {
            serial::write_str(":");
        }
        serial::write_hex_byte(*byte);
    }
}

fn align_up(value: u64, alignment: u64) -> u64 {
    value.saturating_add(alignment - 1) & !(alignment - 1)
}

fn align_down(value: u64) -> u64 {
    value & !(PAGE_SIZE - 1)
}

fn allocate_dma_pages(pages: usize) -> Option<(u64, NonNull<u8>)> {
    if pages == 0 {
        return None;
    }
    let size = (pages as u64).checked_mul(PAGE_SIZE)?;
    let mut current = DMA_NEXT.load(Ordering::Acquire);
    loop {
        let start = current.checked_sub(size)?;
        if start < DMA_START.load(Ordering::Acquire) {
            return None;
        }
        match DMA_NEXT.compare_exchange_weak(current, start, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                let virtual_address = PHYSICAL_MEMORY_OFFSET
                    .load(Ordering::Acquire)
                    .checked_add(start)?;
                let pointer = NonNull::new(virtual_address as *mut u8)?;
                unsafe { ptr::write_bytes(pointer.as_ptr(), 0, size as usize) };
                return Some((start, pointer));
            }
            Err(next) => current = next,
        }
    }
}

struct NetworkHal;

impl NetworkHal {
    fn allocate_pages(pages: usize) -> Result<(u64, NonNull<u8>), ()> {
        allocate_dma_pages(pages).ok_or(())
    }
}

unsafe impl Hal for NetworkHal {
    fn dma_alloc(pages: usize, _direction: BufferDirection) -> (u64, NonNull<u8>) {
        Self::allocate_pages(pages).unwrap_or_else(|_| panic!("VirtIO network DMA exhausted"))
    }

    unsafe fn dma_dealloc(_paddr: u64, _vaddr: NonNull<u8>, _pages: usize) -> i32 {
        0
    }

    unsafe fn mmio_phys_to_virt(paddr: u64, _size: usize) -> NonNull<u8> {
        let address = PHYSICAL_MEMORY_OFFSET
            .load(Ordering::Acquire)
            .checked_add(paddr)
            .expect("VirtIO network MMIO address overflow");
        NonNull::new(address as *mut u8).expect("null VirtIO network MMIO address")
    }

    unsafe fn share(buffer: NonNull<[u8]>, _direction: BufferDirection) -> u64 {
        let address = buffer.as_ptr() as *mut u8 as usize as u64;
        let physical_address = address
            .checked_sub(PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire))
            .expect("VirtIO network buffer is outside the physical memory mapping");
        assert!(
            physical_address >= DMA_START.load(Ordering::Acquire),
            "VirtIO network buffer is outside the DMA region"
        );
        physical_address
    }

    unsafe fn unshare(_paddr: u64, _buffer: NonNull<[u8]>, _direction: BufferDirection) {}
}

#[derive(Clone, Copy)]
struct PciConfigPorts;

impl ConfigurationAccess for PciConfigPorts {
    fn read_word(&self, device_function: DeviceFunction, register_offset: u8) -> u32 {
        let address = pci_config_address(device_function, register_offset);
        unsafe {
            core::arch::asm!(
                "out dx, eax",
                in("dx") PCI_CONFIG_ADDRESS,
                in("eax") address,
                options(nomem, nostack, preserves_flags)
            );
            let value: u32;
            core::arch::asm!(
                "in eax, dx",
                in("dx") PCI_CONFIG_DATA,
                out("eax") value,
                options(nomem, nostack, preserves_flags)
            );
            value
        }
    }

    fn write_word(&mut self, device_function: DeviceFunction, register_offset: u8, value: u32) {
        let address = pci_config_address(device_function, register_offset);
        unsafe {
            core::arch::asm!(
                "out dx, eax",
                in("dx") PCI_CONFIG_ADDRESS,
                in("eax") address,
                options(nomem, nostack, preserves_flags)
            );
            core::arch::asm!(
                "out dx, eax",
                in("dx") PCI_CONFIG_DATA,
                in("eax") value,
                options(nomem, nostack, preserves_flags)
            );
        }
    }

    unsafe fn unsafe_clone(&self) -> Self {
        *self
    }
}

fn pci_config_address(device_function: DeviceFunction, register_offset: u8) -> u32 {
    0x8000_0000
        | ((device_function.bus as u32) << 16)
        | ((device_function.device as u32) << 11)
        | ((device_function.function as u32) << 8)
        | (u32::from(register_offset) & 0xfc)
}

use crate::serial;
