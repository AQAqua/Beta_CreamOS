use alloc::{vec, vec::Vec, boxed::Box};
use alloc::string::String;
use alloc::format;
use bootloader_api::info::{MemoryRegion, MemoryRegionKind};
use core::{
    ptr::NonNull,
    sync::atomic::{AtomicU64, Ordering},
};
use crate::sync::Mutex;
use spin::Once;
use virtio_drivers::{
    device::blk::VirtIOBlk,
    transport::{
        pci::{
            bus::{Command, ConfigurationAccess, DeviceFunction},
            virtio_device_type, PciTransport,
        },
        DeviceType,
    },
    BufferDirection, Hal,
};
pub use virtio_drivers::transport::pci::bus::PciRoot;

const PAGE_SIZE: u64 = 4096;
const PCI_CONFIG_ADDRESS: u16 = 0xcf8;
const PCI_CONFIG_DATA: u16 = 0xcfc;
static PHYSICAL_MEMORY_OFFSET: AtomicU64 = AtomicU64::new(0);

/// Record the bootloader's physical-memory window so every driver can turn a
/// physical address (MMIO BAR, DMA buffer) into a dereferenceable virtual one.
pub fn set_physical_memory_offset(offset: u64) {
    PHYSICAL_MEMORY_OFFSET.store(offset, Ordering::Release);
}

pub fn physical_memory_offset() -> u64 {
    PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire)
}
static DMA_START: AtomicU64 = AtomicU64::new(0);
static DMA_NEXT: AtomicU64 = AtomicU64::new(0);
static DMA_END: AtomicU64 = AtomicU64::new(0);

// Block device trait - supports multiple backends (VirtIO, ATA, etc.)
pub trait BlockDevice: Send {
    fn read_blocks(&mut self, start: usize, buf: &mut [u8]) -> Result<(), &'static str>;
    fn write_blocks(&mut self, start: usize, buf: &[u8]) -> Result<(), &'static str>;
    fn capacity(&self) -> u64;
}

static BLOCK_DEVICE: Once<Mutex<Box<dyn BlockDevice>>> = Once::new();
static FILESYSTEM: Once<Mutex<Fat16Filesystem>> = Once::new();

pub const SECTOR_SIZE: usize = 512;

const ROOT_ENTRY_COUNT: u16 = 512;
const FAT_COUNT: u8 = 2;
const SECTORS_PER_CLUSTER: u8 = 8;
const FAT16_MAX_CLUSTERS: u32 = 65_524;
const FAT16_MIN_CLUSTERS: u32 = 4_085;

#[derive(Clone, Copy)]
pub struct FileInfo {
    pub name: [u8; 32],
    pub name_length: usize,
    pub size: u64,
    /// 该条目是不是子目录（FAT 属性位 0x10）。
    pub is_dir: bool,
}

impl FileInfo {
    pub const fn empty() -> Self {
        Self {
            name: [0; 32],
            name_length: 0,
            size: 0,
            is_dir: false,
        }
    }
}

pub struct KernelHal;
unsafe impl Hal for KernelHal {
    fn dma_alloc(pages: usize, _direction: BufferDirection) -> (u64, NonNull<u8>) {
        let paddr = DMA_NEXT.load(Ordering::Acquire);
        let virt = PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire) + paddr;
        let vaddr = NonNull::new(virt as *mut u8).expect("null DMA address");
        // virtio-drivers 约定 dma_alloc 返回的页已清零（描述符/avail/used 环依赖它）
        unsafe { core::ptr::write_bytes(vaddr.as_ptr(), 0, pages * PAGE_SIZE as usize); }
        DMA_NEXT.store(paddr + (pages as u64) * PAGE_SIZE, Ordering::Release);
        (paddr, vaddr)
    }
    unsafe fn dma_dealloc(_paddr: u64, _vaddr: NonNull<u8>, _pages: usize) -> i32 { 0 }
    unsafe fn mmio_phys_to_virt(paddr: u64, _size: usize) -> NonNull<u8> {
        let address = PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire)
            .checked_add(paddr)
            .expect("MMIO address overflow");
        NonNull::new(address as *mut u8).expect("null MMIO address")
    }
    unsafe fn share(buffer: NonNull<[u8]>, _direction: BufferDirection) -> u64 {
        virt_to_phys(buffer.as_ptr() as *mut u8 as usize as u64)
    }

    unsafe fn unshare(_paddr: u64, _buffer: NonNull<[u8]>, _direction: BufferDirection) {}
}

/// 把内核虚拟地址翻译成设备 DMA 可用的物理地址。
///
/// 内核里同时存在 kernel image、引导期栈、direct-map 多个虚拟段，
/// 光减去 physical_memory_offset 会算错（实测栈在 0x1800000... 段，
/// 而 direct-map 偏移是 0x28000000000），所以直接走当前 CR3 的页表。
pub(crate) unsafe fn virt_to_phys(vaddr: u64) -> u64 {
    const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
    let offset = PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire);
    let cr3 = (crate::arch::read_cr3() & !0xFFF) + offset;
    let e4 = core::ptr::read_volatile((cr3 + ((vaddr >> 39) & 0x1FF) * 8) as *const u64);
    if e4 & 1 == 0 { return vaddr; }
    let pdpt = (e4 & ADDR_MASK) + offset;
    let e3 = core::ptr::read_volatile((pdpt + ((vaddr >> 30) & 0x1FF) * 8) as *const u64);
    if e3 & 1 == 0 { return vaddr; }
    if e3 & (1 << 7) != 0 { return (e3 & ADDR_MASK) | (vaddr & 0x3FFF_FFFF); }
    let pd = (e3 & ADDR_MASK) + offset;
    let e2 = core::ptr::read_volatile((pd + ((vaddr >> 21) & 0x1FF) * 8) as *const u64);
    if e2 & 1 == 0 { return vaddr; }
    if e2 & (1 << 7) != 0 { return (e2 & ADDR_MASK) | (vaddr & 0x1F_FFFF); }
    let pt = (e2 & ADDR_MASK) + offset;
    let e1 = core::ptr::read_volatile((pt + ((vaddr >> 12) & 0x1FF) * 8) as *const u64);
    if e1 & 1 == 0 { return vaddr; }
    (e1 & ADDR_MASK) | (vaddr & 0xFFF)
}

#[derive(Clone, Copy)]
pub struct PciConfigPorts;

impl ConfigurationAccess for PciConfigPorts {
    fn read_word(&self, device_function: DeviceFunction, register_offset: u8) -> u32 {
        let address = 0x8000_0000
            | ((device_function.bus as u32) << 16)
            | ((device_function.device as u32) << 11)
            | ((device_function.function as u32) << 8)
            | (u32::from(register_offset) & 0xfc);
        unsafe {
            crate::arch::outl(PCI_CONFIG_ADDRESS, address);
            crate::arch::inl(PCI_CONFIG_DATA)
        }
    }
    fn write_word(&mut self, device_function: DeviceFunction, register_offset: u8, value: u32) {
        let address = 0x8000_0000
            | ((device_function.bus as u32) << 16)
            | ((device_function.device as u32) << 11)
            | ((device_function.function as u32) << 8)
            | (u32::from(register_offset) & 0xfc);
        unsafe {
            crate::arch::outl(PCI_CONFIG_ADDRESS, address);
            crate::arch::outl(PCI_CONFIG_DATA, value);
        }
    }
    unsafe fn unsafe_clone(&self) -> Self { *self }
}


impl BlockDevice for VirtIOBlk<KernelHal, PciTransport> {
    fn read_blocks(&mut self, start: usize, buf: &mut [u8]) -> Result<(), &'static str> {
        // Call VirtIOBlk's inherent read_blocks (takes usize)
        let self_ref: &mut VirtIOBlk<KernelHal, PciTransport> = self;
        let result = VirtIOBlk::read_blocks(self_ref, start, buf);
        result.map_err(|_| "VirtIO read failed")?;
        Ok(())
    }
    
    fn write_blocks(&mut self, start: usize, buf: &[u8]) -> Result<(), &'static str> {
        let self_ref: &mut VirtIOBlk<KernelHal, PciTransport> = self;
        let result = VirtIOBlk::write_blocks(self_ref, start, buf);
        result.map_err(|_| "VirtIO write failed")?;
        Ok(())
    }
    
    fn capacity(&self) -> u64 {
        let self_ref: &VirtIOBlk<KernelHal, PciTransport> = self;
        VirtIOBlk::capacity(self_ref)
    }
}

// ============================================================================
// ATA/SATA Direct Disk Driver (Port I/O)

// ============================================================================
// ATA/SATA Direct Disk Driver (Port I/O)
// Supports reading/writing physical hard disks without VirtIO
// ============================================================================

const ATA_DATA: u16 = 0x1F0;
const ATA_FEATURES: u16 = 0x1F1;
const ATA_SECTOR_COUNT: u16 = 0x1F2;
const ATA_LBA_LOW: u16 = 0x1F3;
const ATA_LBA_MID: u16 = 0x1F4;
const ATA_LBA_HIGH: u16 = 0x1F5;
const ATA_DRIVE_HEAD: u16 = 0x1F6;
const ATA_COMMAND: u16 = 0x1F7;
const ATA_STATUS: u16 = 0x1F7;

const ATA_CMD_READ: u8 = 0x20;      // Read sectors with retry
const ATA_CMD_WRITE: u8 = 0x30;     // Write sectors with retry
const ATA_CMD_IDENTIFY: u8 = 0xEC;  // Identify device
const ATA_CMD_FLUSH: u8 = 0xE7;     // Flush cache

const ATA_STAT_BSY: u8 = 0x80;
const ATA_STAT_DRDY: u8 = 0x40;
const ATA_STAT_DF: u8 = 0x20;
const ATA_STAT_DRQ: u8 = 0x08;
const ATA_STAT_ERR: u8 = 0x01;

pub struct AtaDisk {
    sectors: u64,
}

impl AtaDisk {
    pub fn new() -> Result<Self, &'static str> {
        // Select master drive, LBA mode
        unsafe { ata_outb(ATA_DRIVE_HEAD, 0xA0); }
        ata_io_delay();
        
        // Send IDENTIFY command
        unsafe { ata_outb(ATA_COMMAND, ATA_CMD_IDENTIFY); }
        
        // Wait for device to be ready
        for _ in 0..1000000 {
            let status = unsafe { ata_inb(ATA_STATUS) };
            if status & ATA_STAT_BSY == 0 { break; }
        }
        
        let status = unsafe { ata_inb(ATA_STATUS) };
        if status & ATA_STAT_ERR != 0 {
            return Err("ATA identify failed");
        }
        
        // Read 256 words (512 bytes) of identify data
        // LBA48 capacity is at words 100-103
        let mut lba48_sectors: u64 = 0;
        for i in 0..256 {
            let word = unsafe { ata_inw(ATA_DATA) };
            if i >= 100 && i <= 103 {
                lba48_sectors |= (word as u64) << ((i - 100) * 16);
            }
        }
        
        if lba48_sectors == 0 {
            return Err("No ATA drive found or zero capacity");
        }
        
        Ok(Self { sectors: lba48_sectors })
    }
}

impl BlockDevice for AtaDisk {
    fn read_blocks(&mut self, start: usize, buf: &mut [u8]) -> Result<(), &'static str> {
        let sector_count = (buf.len() + SECTOR_SIZE - 1) / SECTOR_SIZE;
        
        for i in 0..sector_count {
            let sector = (start + i) as u64;
            if sector >= self.sectors {
                return Err("Sector out of range");
            }
            
            let mut sector_buf = [0u8; SECTOR_SIZE];
            ata_read_sector(sector, &mut sector_buf)?;
            buf[i * SECTOR_SIZE..(i + 1) * SECTOR_SIZE].copy_from_slice(&sector_buf);
        }
        
        Ok(())
    }
    
    fn write_blocks(&mut self, start: usize, buf: &[u8]) -> Result<(), &'static str> {
        let sector_count = (buf.len() + SECTOR_SIZE - 1) / SECTOR_SIZE;
        
        for i in 0..sector_count {
            let sector = (start + i) as u64;
            if sector >= self.sectors {
                return Err("Sector out of range");
            }
            
            let sector_buf = &buf[i * SECTOR_SIZE..(i + 1) * SECTOR_SIZE];
            ata_write_sector(sector, sector_buf)?;
        }
        
        Ok(())
    }
    
    fn capacity(&self) -> u64 {
        self.sectors
    }
}

unsafe fn ata_outb(port: u16, val: u8) {
    crate::arch::outb(port, val);
}

unsafe fn ata_inb(port: u16) -> u8 {
    crate::arch::inb(port)
}

unsafe fn ata_inw(port: u16) -> u16 {
    crate::arch::inw(port)
}

unsafe fn ata_outw(port: u16, val: u16) {
    crate::arch::outw(port, val);
}

fn ata_io_delay() {
    unsafe { crate::arch::io_delay(); }
}

fn ata_wait_ready() -> Result<(), &'static str> {
    for _ in 0..10000000 {
        let status = unsafe { ata_inb(ATA_STATUS) };
        if status & ATA_STAT_BSY == 0 && status & ATA_STAT_DRDY != 0 {
            return Ok(());
        }
    }
    Err("ATA device not ready")
}

fn ata_read_sector(sector: u64, buf: &mut [u8]) -> Result<(), &'static str> {
    ata_wait_ready()?;
    
    unsafe {
        ata_outb(ATA_DRIVE_HEAD, 0xE0 | ((sector >> 24) & 0x0F) as u8);
        ata_outb(ATA_FEATURES, 0);
        ata_outb(ATA_SECTOR_COUNT, 1);
        ata_outb(ATA_LBA_LOW, sector as u8);
        ata_outb(ATA_LBA_MID, (sector >> 8) as u8);
        ata_outb(ATA_LBA_HIGH, (sector >> 16) as u8);
        ata_outb(ATA_COMMAND, ATA_CMD_READ);
    }
    
    ata_wait_ready()?;
    
    // Read 256 words (512 bytes)
    for i in (0..buf.len()).step_by(2) {
        if i + 2 <= buf.len() {
            let word = unsafe { ata_inw(ATA_DATA) };
            buf[i] = word as u8;
            buf[i + 1] = (word >> 8) as u8;
        }
    }
    
    Ok(())
}

fn ata_write_sector(sector: u64, buf: &[u8]) -> Result<(), &'static str> {
    ata_wait_ready()?;
    
    unsafe {
        ata_outb(ATA_DRIVE_HEAD, 0xE0 | ((sector >> 24) & 0x0F) as u8);
        ata_outb(ATA_FEATURES, 0);
        ata_outb(ATA_SECTOR_COUNT, 1);
        ata_outb(ATA_LBA_LOW, sector as u8);
        ata_outb(ATA_LBA_MID, (sector >> 8) as u8);
        ata_outb(ATA_LBA_HIGH, (sector >> 16) as u8);
        ata_outb(ATA_COMMAND, ATA_CMD_WRITE);
    }
    
    // Wait for data request
    for _ in 0..10000000 {
        let status = unsafe { ata_inb(ATA_STATUS) };
        if status & ATA_STAT_DRQ != 0 { break; }
    }
    
    // Write 256 words (512 bytes)
    for i in (0..buf.len()).step_by(2) {
        if i + 2 <= buf.len() {
            let word = (buf[i] as u16) | ((buf[i + 1] as u16) << 8);
            unsafe { ata_outw(ATA_DATA, word); }
        }
    }
    
    // Flush cache
    unsafe { ata_outb(ATA_COMMAND, ATA_CMD_FLUSH); }
    ata_wait_ready()?;
    
    Ok(())
}

// ============================================================================
// End ATA Driver
// ============================================================================

// Fat16 implementation
#[derive(Clone)]
struct Fat16BootSector {
    bytes_per_sector: u16,
    sectors_per_cluster: u8,
    reserved_sectors: u16,
    fat_count: u8,
    root_entries: u16,
    total_sectors_16: u16,
    media: u8,
    sectors_per_fat_16: u16,
    sectors_per_track: u16,
    heads: u16,
    hidden_sectors: u32,
    total_sectors_32: u32,
    drive_number: u8,
    current_head: u8,
    signature: u8,
    volume_id: u32,
    volume_label: [u8; 11],
    fs_type: [u8; 8],
}

impl Fat16BootSector {
    fn read(sector: u64) -> Result<Self, &'static str> {
        let mut boot = [0u8; SECTOR_SIZE];
        read_sector(sector, &mut boot)?;
        if boot[510..512] != [0x55, 0xAA] {
            return Err("Invalid boot signature");
        }
        if boot[11..13] != (SECTOR_SIZE as u16).to_le_bytes() {
            return Err("Unsupported sector size");
        }
        let root_entries = u16::from_le_bytes([boot[17], boot[18]]);
        if root_entries == 0 {
            return Err("Not a FAT16 volume");
        }
        let sectors_per_fat_16 = u16::from_le_bytes([boot[22], boot[23]]);
        if sectors_per_fat_16 == 0 {
            return Err("Not a FAT16 volume");
        }
        let fs_type = &boot[54..62];
        if fs_type != b"FAT16   " && fs_type != b"FAT12   " {
            return Err("Not a FAT16 volume");
        }
        Ok(Self {
            bytes_per_sector: u16::from_le_bytes([boot[11], boot[12]]),
            sectors_per_cluster: boot[13],
            reserved_sectors: u16::from_le_bytes([boot[14], boot[15]]),
            fat_count: boot[16],
            root_entries,
            total_sectors_16: u16::from_le_bytes([boot[19], boot[20]]),
            media: boot[21],
            sectors_per_fat_16,
            sectors_per_track: u16::from_le_bytes([boot[24], boot[25]]),
            heads: u16::from_le_bytes([boot[26], boot[27]]),
            hidden_sectors: u32::from_le_bytes([boot[28], boot[29], boot[30], boot[31]]),
            total_sectors_32: u32::from_le_bytes([boot[32], boot[33], boot[34], boot[35]]),
            drive_number: boot[64],
            current_head: boot[65],
            signature: boot[66],
            volume_id: u32::from_le_bytes([boot[67], boot[68], boot[69], boot[70]]),
            volume_label: boot[71..82].try_into().unwrap(),
            fs_type: boot[54..62].try_into().unwrap(),
        })
    }
}

struct Fat16DirEntry {
    /// 原始 32 字节：VFAT 长文件名条目的字符散在 name 字段以外，必须原样保存。
    raw: [u8; 32],
    name: [u8; 11],
    attrs: u8,
    _nt_res: u8,
    _create_time_tenth: u8,
    _create_time: u16,
    _create_date: u16,
    _last_access_date: u16,
    first_cluster_high: u16,
    _write_time: u16,
    _write_date: u16,
    first_cluster_low: u16,
    file_size: u32,
}

impl Fat16DirEntry {
    fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self {
            raw: *bytes,
            name: bytes[0..11].try_into().unwrap(),
            attrs: bytes[11],
            _nt_res: bytes[12],
            _create_time_tenth: bytes[13],
            _create_time: u16::from_le_bytes([bytes[14], bytes[15]]),
            _create_date: u16::from_le_bytes([bytes[16], bytes[17]]),
            _last_access_date: u16::from_le_bytes([bytes[18], bytes[19]]),
            first_cluster_high: u16::from_le_bytes([bytes[20], bytes[21]]),
            _write_time: u16::from_le_bytes([bytes[22], bytes[23]]),
            _write_date: u16::from_le_bytes([bytes[24], bytes[25]]),
            first_cluster_low: u16::from_le_bytes([bytes[26], bytes[27]]),
            file_size: u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]),
        }
    }
    fn first_cluster(&self) -> u32 {
        ((self.first_cluster_high as u32) << 16) | (self.first_cluster_low as u32)
    }
    fn is_long_name(&self) -> bool { self.attrs == 0x0F }
    fn is_deleted(&self) -> bool { self.name[0] == 0xE5 }
    fn is_empty(&self) -> bool { self.name[0] == 0x00 }
    fn is_volume_id(&self) -> bool { self.attrs & 0x08 != 0 }
    fn to_bytes(&self) -> [u8; 32] {
        let mut bytes = [0u8; 32];
        bytes[0..11].copy_from_slice(&self.name);
        bytes[11] = self.attrs;
        bytes[20..22].copy_from_slice(&self.first_cluster_high.to_le_bytes());
        bytes[26..28].copy_from_slice(&self.first_cluster_low.to_le_bytes());
        bytes[28..32].copy_from_slice(&self.file_size.to_le_bytes());
        bytes
    }
}

struct Fat16Filesystem {
    boot: Fat16BootSector,
    fat_start: u32,
    root_dir_start: u32,
    data_start: u32,
    cluster_size: u32,
    total_clusters: u32,
    fat_cache: Vec<u16>,
    fat_dirty: bool,
}

impl Fat16Filesystem {
    fn mount() -> Result<Self, &'static str> {
        let boot = Fat16BootSector::read(0)?;
        let fat_start = boot.reserved_sectors as u32;
        let fat_sectors = boot.sectors_per_fat_16 as u32 * boot.fat_count as u32;
        let root_dir_start = fat_start + fat_sectors;
        let root_dir_sectors = (boot.root_entries as u32 * 32) / SECTOR_SIZE as u32;
        let data_start = root_dir_start + root_dir_sectors;
        let total_sectors = if boot.total_sectors_16 != 0 {
            boot.total_sectors_16 as u32
        } else {
            boot.total_sectors_32
        };
        let total_data_sectors = total_sectors - data_start;
        let total_clusters = total_data_sectors / boot.sectors_per_cluster as u32;
        if total_clusters < FAT16_MIN_CLUSTERS || total_clusters > FAT16_MAX_CLUSTERS {
            return Err("Volume size not suitable for FAT16");
        }
        let fat_size = boot.sectors_per_fat_16 as usize * SECTOR_SIZE;
        let mut fat_cache = Vec::with_capacity(fat_size / 2);
        fat_cache.resize(fat_size / 2, 0);
        let mut fat_bytes = vec![0u8; fat_size];
        for i in 0..boot.sectors_per_fat_16 {
            read_sector((fat_start + i as u32) as u64, &mut fat_bytes[i as usize * SECTOR_SIZE..(i as usize + 1) * SECTOR_SIZE])?;
        }
        for (i, entry) in fat_cache.iter_mut().enumerate() {
            let offset = i * 2;
            *entry = u16::from_le_bytes([fat_bytes[offset], fat_bytes[offset + 1]]);
        }
        if fat_cache.len() >= 2 {
            fat_cache[0] = (boot.media as u16) | 0xFFF0;
            fat_cache[1] = 0xFFFF;
        }
        Ok(Self {
            boot: boot.clone(),
            fat_start,
            root_dir_start,
            data_start,
            cluster_size: boot.sectors_per_cluster as u32,
            total_clusters,
            fat_cache,
            fat_dirty: false,
        })
    }
    fn cluster_to_sector(&self, cluster: u32) -> u32 {
        self.data_start + (cluster - 2) * self.cluster_size
    }
    fn read_cluster(&self, cluster: u32, output: &mut [u8]) -> Result<(), &'static str> {
        if cluster < 2 || cluster > self.total_clusters + 1 {
            return Err("Invalid cluster number");
        }
        let start_sector = self.cluster_to_sector(cluster);
        let mut offset = 0;
        for i in 0..self.cluster_size {
            if offset >= output.len() { break; }
            let mut sector = [0u8; SECTOR_SIZE];
            read_sector((start_sector + i) as u64, &mut sector)?;
            let count = (output.len() - offset).min(SECTOR_SIZE);
            output[offset..offset + count].copy_from_slice(&sector[..count]);
            offset += count;
        }
        Ok(())
    }
    fn write_cluster(&mut self, cluster: u32, data: &[u8]) -> Result<(), &'static str> {
        if cluster < 2 || cluster > self.total_clusters + 1 {
            return Err("Invalid cluster number");
        }
        let start_sector = self.cluster_to_sector(cluster);
        let mut offset = 0;
        for i in 0..self.cluster_size {
            let mut sector = [0u8; SECTOR_SIZE];
            let count = (data.len() - offset).min(SECTOR_SIZE);
            if count > 0 { sector[..count].copy_from_slice(&data[offset..offset + count]); offset += count; }
            write_sector((start_sector + i) as u64, &sector)?;
            if offset >= data.len() { break; }
        }
        Ok(())
    }
    fn get_fat_entry(&self, cluster: u32) -> u16 {
        if cluster < self.fat_cache.len() as u32 { self.fat_cache[cluster as usize] } else { 0 }
    }
    fn set_fat_entry(&mut self, cluster: u32, value: u16) -> Result<(), &'static str> {
        if cluster < self.fat_cache.len() as u32 {
            self.fat_cache[cluster as usize] = value;
            self.fat_dirty = true;
            Ok(())
        } else {
            Err("Cluster index out of bounds")
        }
    }
    fn alloc_cluster(&mut self) -> Result<u32, &'static str> {
        for i in 2..self.fat_cache.len() as u32 {
            if self.fat_cache[i as usize] == 0 {
                self.set_fat_entry(i, 0xFFFF)?;
                return Ok(i);
            }
        }
        Err("No free clusters")
    }
    fn free_cluster_chain(&mut self, first: u32) -> Result<(), &'static str> {
        let mut cluster = first;
        for _ in 0..self.total_clusters {
            if cluster < 2 || cluster > self.total_clusters + 1 { break; }
            let next = self.get_fat_entry(cluster);
            self.set_fat_entry(cluster, 0)?;
            if next >= 0xFFF8 { break; }
            cluster = next as u32;
        }
        Ok(())
    }
    fn flush_fat(&mut self) -> Result<(), &'static str> {
        if !self.fat_dirty { return Ok(()); }
        let mut fat_bytes = vec![0u8; self.boot.sectors_per_fat_16 as usize * SECTOR_SIZE];
        for (i, entry) in self.fat_cache.iter().enumerate() {
            let offset = i * 2;
            fat_bytes[offset..offset + 2].copy_from_slice(&entry.to_le_bytes());
        }
        for copy in 0..self.boot.fat_count as u32 {
            let start = self.fat_start + copy * self.boot.sectors_per_fat_16 as u32;
            for (index, sector) in fat_bytes.chunks_exact(SECTOR_SIZE).enumerate() {
                write_sector((start + index as u32) as u64, sector.try_into().unwrap())?;
            }
        }
        self.fat_dirty = false;
        Ok(())
    }
    fn find_entry(&self, cluster: u32, name: &str) -> Result<Option<(u32, u32, Fat16DirEntry)>, &'static str> {
        let mut long_name_parts: Vec<Fat16DirEntry> = Vec::new();
        let mut current_cluster = cluster;
        let mut sector_offset = 0;
        loop {
            let sector = self.cluster_to_sector(current_cluster) + sector_offset;
            let mut sector_data = [0u8; SECTOR_SIZE];
            read_sector(sector as u64, &mut sector_data)?;
            for entry_offset in (0..SECTOR_SIZE).step_by(32) {
                let entry_bytes: [u8; 32] = sector_data[entry_offset..entry_offset + 32].try_into().unwrap();
                if entry_bytes[0] == 0x00 { return Ok(None); }
                if entry_bytes[0] == 0xE5 { long_name_parts.clear(); continue; }
                let entry = Fat16DirEntry::from_bytes(&entry_bytes);
                if entry.is_long_name() { long_name_parts.push(entry); continue; }
                if entry.is_volume_id() { long_name_parts.clear(); continue; }
                let full_name = if !long_name_parts.is_empty() {
                    self.build_long_name(&long_name_parts)
                } else {
                    self.format_short_name(&entry.name)
                };
                long_name_parts.clear();
                if full_name.eq_ignore_ascii_case(name) {
                    return Ok(Some((sector, entry_offset as u32, entry)));
                }
            }
            sector_offset += 1;
            if sector_offset >= self.cluster_size {
                sector_offset = 0;
                let next = self.get_fat_entry(current_cluster);
                if next >= 0xFFF8 { break; }
                current_cluster = next as u32;
            }
        }
        Ok(None)
    }
    fn build_long_name(&self, parts: &[Fat16DirEntry]) -> String {
        // VFAT 长文件名：每个 0x0F 条目存 13 个 UTF-16 字符，目录里按序号倒序排列。
        let mut units: Vec<u16> = Vec::new();
        for part in parts.iter().rev() {
            let bytes = part.raw;
            for &i in &[1usize, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30] {
                let unit = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
                if unit == 0x0000 || unit == 0xFFFF {
                    break;
                }
                units.push(unit);
            }
        }
        let mut name = String::new();
        for unit in units {
            if let Some(ch) = core::char::from_u32(unit as u32) {
                name.push(ch);
            }
        }
        name
    }
    fn format_short_name(&self, name: &[u8; 11]) -> String {
        let mut result = String::new();
        let base_end = name[..8].iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
        let ext_end = name[8..].iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
        for &b in &name[..base_end] { result.push(b as char); }
        if ext_end > 0 {
            result.push('.');
            for &b in &name[8..8 + ext_end] { result.push(b as char); }
        }
        result
    }
    pub fn read_file(&self, path: &str, output: &mut [u8]) -> Result<Option<usize>, &'static str> {
        let components: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let mut current_cluster = 0;
        for (i, component) in components.iter().enumerate() {
            let result = if current_cluster == 0 {
                self.find_entry_in_root(component)?
            } else {
                self.find_entry(current_cluster, component)?
            };
            let (_, _, entry) = match result { Some(r) => r, None => return Ok(None), };
            if i == components.len() - 1 {
                if entry.attrs & 0x10 != 0 { return Err("Path is a directory"); }
                let file_size = entry.file_size as usize;
                if file_size > output.len() { return Err("Buffer too small"); }
                if file_size == 0 { return Ok(Some(0)); }
                let mut cluster = entry.first_cluster();
                let mut read = 0;
                while read < file_size {
                    let cluster_size_bytes = self.cluster_size as usize * SECTOR_SIZE;
                    let to_read = (file_size - read).min(cluster_size_bytes);
                    let mut cluster_buf = vec![0u8; cluster_size_bytes];
                    self.read_cluster(cluster, &mut cluster_buf)?;
                    output[read..read + to_read].copy_from_slice(&cluster_buf[..to_read]);
                    read += to_read;
                    if read < file_size {
                        let next = self.get_fat_entry(cluster);
                        if next >= 0xFFF8 { return Err("Unexpected end of cluster chain"); }
                        cluster = next as u32;
                    }
                }
                return Ok(Some(file_size));
            } else {
                if entry.attrs & 0x10 == 0 { return Err("Path component is not a directory"); }
                current_cluster = entry.first_cluster();
            }
        }
        Ok(None)
    }
    fn find_entry_in_root(&self, name: &str) -> Result<Option<(u32, u32, Fat16DirEntry)>, &'static str> {
        let mut long_name_parts: Vec<Fat16DirEntry> = Vec::new();
        let total_entries = self.boot.root_entries as usize;
        let sectors = total_entries * 32 / SECTOR_SIZE;
        for sector_idx in 0..sectors {
            let sector = self.root_dir_start + sector_idx as u32;
            let mut sector_data = [0u8; SECTOR_SIZE];
            read_sector(sector as u64, &mut sector_data)?;
            for entry_offset in (0..SECTOR_SIZE).step_by(32) {
                let entry_bytes: [u8; 32] = sector_data[entry_offset..entry_offset + 32].try_into().unwrap();
                if entry_bytes[0] == 0x00 { return Ok(None); }
                if entry_bytes[0] == 0xE5 { long_name_parts.clear(); continue; }
                let entry = Fat16DirEntry::from_bytes(&entry_bytes);
                if entry.is_long_name() { long_name_parts.push(entry); continue; }
                if entry.is_volume_id() { long_name_parts.clear(); continue; }
                let full_name = if !long_name_parts.is_empty() {
                    self.build_long_name(&long_name_parts)
                } else {
                    self.format_short_name(&entry.name)
                };
                long_name_parts.clear();
                if full_name.eq_ignore_ascii_case(name) {
                    return Ok(Some((sector, entry_offset as u32, entry)));
                }
            }
        }
        Ok(None)
    }
    pub fn write_file(&mut self, path: &str, contents: &[u8]) -> Result<(), &'static str> {
        let components: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if components.is_empty() { return Err("Invalid path"); }
        let file_name = components.last().unwrap();
        let dir_components = &components[..components.len() - 1];
        let mut current_cluster = 0;
        for component in dir_components {
            let result = if current_cluster == 0 { self.find_entry_in_root(component)? } else { self.find_entry(current_cluster, component)? };
            let (_, _, entry) = match result { Some(r) => r, None => return Err("Directory not found"), };
            if entry.attrs & 0x10 == 0 { return Err("Path component is not a directory"); }
            current_cluster = entry.first_cluster();
        }
        let short_name = self.encode_short_name(file_name)?;
        let result = if current_cluster == 0 { self.find_entry_in_root(file_name)? } else { self.find_entry(current_cluster, file_name)? };
        let (entry_sector, entry_offset, old_cluster) = match result {
            Some((sector, offset, entry)) => (sector, offset, entry.first_cluster()),
            None => self.create_entry_in_dir(current_cluster, file_name, &short_name, false)?,
        };
        if old_cluster >= 2 { self.free_cluster_chain(old_cluster)?; }
        let cluster_size_bytes = self.cluster_size as usize * SECTOR_SIZE;
        let clusters_needed = contents.len().div_ceil(cluster_size_bytes);
        let mut clusters = Vec::with_capacity(clusters_needed);
        for _ in 0..clusters_needed { clusters.push(self.alloc_cluster()?); }
        for i in 0..clusters.len().saturating_sub(1) { self.set_fat_entry(clusters[i], clusters[i + 1] as u16)?; }
        if let Some(&last_cluster) = clusters.last() {
            self.set_fat_entry(last_cluster, 0xFFFF)?;
        }
        let first_cluster = clusters.first().copied().unwrap_or(0);
        let mut offset = 0;
        for cluster in clusters {
            let to_write = (contents.len() - offset).min(cluster_size_bytes);
            self.write_cluster(cluster, &contents[offset..offset + to_write])?;
            offset += to_write;
        }
        let mut sector_data = [0u8; SECTOR_SIZE];
        read_sector(entry_sector as u64, &mut sector_data)?;
        let entry_bytes = &mut sector_data[entry_offset as usize..entry_offset as usize + 32];
        let mut entry = Fat16DirEntry::from_bytes(&entry_bytes.try_into().unwrap());
        entry.first_cluster_high = (first_cluster >> 16) as u16;
        entry.first_cluster_low = (first_cluster & 0xFFFF) as u16;
        entry.file_size = contents.len() as u32;
        entry_bytes.copy_from_slice(&entry.to_bytes());
        write_sector(entry_sector as u64, &sector_data)?;
        self.flush_fat()?;
        Ok(())
    }
    pub fn delete_file(&mut self, path: &str) -> Result<(), &'static str> {
        let components: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if components.is_empty() { return Err("Invalid path"); }
        let file_name = components.last().unwrap();
        let dir_components = &components[..components.len() - 1];
        let mut current_cluster = 0;
        for component in dir_components {
            let result = if current_cluster == 0 { self.find_entry_in_root(component)? } else { self.find_entry(current_cluster, component)? };
            let (_, _, entry) = match result { Some(r) => r, None => return Err("Directory not found"), };
            if entry.attrs & 0x10 == 0 { return Err("Path component is not a directory"); }
            current_cluster = entry.first_cluster();
        }
        let result = if current_cluster == 0 { self.find_entry_in_root(file_name)? } else { self.find_entry(current_cluster, file_name)? };
        let (entry_sector, entry_offset, entry) = match result { Some(r) => r, None => return Err("File not found"), };
        let cluster = entry.first_cluster();
        let mut sector_data = [0u8; SECTOR_SIZE];
        read_sector(entry_sector as u64, &mut sector_data)?;
        sector_data[entry_offset as usize] = 0xE5;
        write_sector(entry_sector as u64, &sector_data)?;
        if cluster >= 2 { self.free_cluster_chain(cluster)?; }
        self.flush_fat()?;
        Ok(())
    }
    pub fn list_files(&self, output: &mut [FileInfo]) -> Result<usize, &'static str> {
        self.list_dir("", output)
    }
    /// 列出 `path` 目录：空路径为根目录，其余按组件逐层定位后走簇链。
    pub fn list_dir(&self, path: &str, output: &mut [FileInfo]) -> Result<usize, &'static str> {
        let mut current_cluster = 0u32;
        let mut has_component = false;
        for component in path.split('/').filter(|s| !s.is_empty()) {
            has_component = true;
            let result = if current_cluster == 0 {
                self.find_entry_in_root(component)?
            } else {
                self.find_entry(current_cluster, component)?
            };
            let (_, _, entry) = match result {
                Some(found) => found,
                None => return Err("Directory not found"),
            };
            if entry.attrs & 0x10 == 0 {
                return Err("Path component is not a directory");
            }
            current_cluster = entry.first_cluster();
        }
        if !has_component {
            return self.list_root_files(output);
        }
        if current_cluster == 0 {
            return Ok(0);
        }
        self.list_cluster(current_cluster, output)
    }
    /// 列出一个子目录（簇链）下的条目，带上目录标记并跳过 . / ..。
    fn list_cluster(&self, start_cluster: u32, output: &mut [FileInfo]) -> Result<usize, &'static str> {
        let mut long_name_parts: Vec<Fat16DirEntry> = Vec::new();
        let mut count = 0usize;
        let mut cluster = start_cluster;
        loop {
            let cluster_size_bytes = self.cluster_size as usize * SECTOR_SIZE;
            let mut cluster_buf = vec![0u8; cluster_size_bytes];
            self.read_cluster(cluster, &mut cluster_buf)?;
            for offset in (0..cluster_size_bytes).step_by(32) {
                let entry_bytes: [u8; 32] = cluster_buf[offset..offset + 32].try_into().unwrap();
                if entry_bytes[0] == 0x00 {
                    return Ok(count);
                }
                if entry_bytes[0] == 0xE5 {
                    long_name_parts.clear();
                    continue;
                }
                let entry = Fat16DirEntry::from_bytes(&entry_bytes);
                if entry.is_long_name() {
                    long_name_parts.push(entry);
                    continue;
                }
                if entry.is_volume_id() {
                    long_name_parts.clear();
                    continue;
                }
                let full_name = if !long_name_parts.is_empty() {
                    self.build_long_name(&long_name_parts)
                } else {
                    self.format_short_name(&entry.name)
                };
                long_name_parts.clear();
                if full_name == "." || full_name == ".." {
                    continue;
                }
                if count >= output.len() {
                    return Ok(count);
                }
                let info = &mut output[count];
                info.name.fill(0);
                let name_bytes = full_name.as_bytes();
                let len = name_bytes.len().min(31);
                info.name[..len].copy_from_slice(&name_bytes[..len]);
                info.name_length = len;
                info.size = entry.file_size as u64;
                info.is_dir = entry.attrs & 0x10 != 0;
                count += 1;
            }
            let next = self.get_fat_entry(cluster);
            if next == 0 || next >= 0xFFF8 {
                break;
            }
            cluster = next as u32;
        }
        Ok(count)
    }
    fn list_root_files(&self, output: &mut [FileInfo]) -> Result<usize, &'static str> {
        let mut long_name_parts: Vec<Fat16DirEntry> = Vec::new();
        let total_entries = self.boot.root_entries as usize;
        let sectors = total_entries * 32 / SECTOR_SIZE;
        let mut count = 0;
        for sector_idx in 0..sectors {
            let sector = self.root_dir_start + sector_idx as u32;
            let mut sector_data = [0u8; SECTOR_SIZE];
            read_sector(sector as u64, &mut sector_data)?;
            for entry_offset in (0..SECTOR_SIZE).step_by(32) {
                if count >= output.len() { return Ok(count); }
                let entry_bytes: [u8; 32] = sector_data[entry_offset..entry_offset + 32].try_into().unwrap();
                if entry_bytes[0] == 0x00 { return Ok(count); }
                if entry_bytes[0] == 0xE5 { long_name_parts.clear(); continue; }
                let entry = Fat16DirEntry::from_bytes(&entry_bytes);
                if entry.is_long_name() { long_name_parts.push(entry); continue; }
                if entry.is_volume_id() { long_name_parts.clear(); continue; }
                let full_name = if !long_name_parts.is_empty() {
                    self.build_long_name(&long_name_parts)
                } else {
                    self.format_short_name(&entry.name)
                };
                long_name_parts.clear();
                let info = &mut output[count];
                info.name.fill(0);
                let name_bytes = full_name.as_bytes();
                let len = name_bytes.len().min(31);
                info.name[..len].copy_from_slice(&name_bytes[..len]);
                info.name_length = len;
                info.size = entry.file_size as u64;
                info.is_dir = entry.attrs & 0x10 != 0;
                count += 1;
            }
        }
        Ok(count)
    }
    fn create_entry_in_dir(&mut self, _dir_cluster: u32, _name: &str, short_name: &[u8; 11], _is_dir: bool) -> Result<(u32, u32, u32), &'static str> {
        let mut sector_offset = 0;
        loop {
            let sector = self.root_dir_start + sector_offset as u32;
            let mut sector_data = [0u8; SECTOR_SIZE];
            read_sector(sector as u64, &mut sector_data)?;
            for entry_offset in (0..SECTOR_SIZE).step_by(32) {
                let entry_bytes: [u8; 32] = sector_data[entry_offset..entry_offset + 32].try_into().unwrap();
                if entry_bytes[0] == 0x00 || entry_bytes[0] == 0xE5 {
                    let mut entry = Fat16DirEntry::from_bytes(&[0u8; 32]);
                    entry.name = *short_name;
                    entry.attrs = 0x20;
                    entry.first_cluster_high = 0;
                    entry.first_cluster_low = 0;
                    entry.file_size = 0;
                    sector_data[entry_offset..entry_offset + 32].copy_from_slice(&entry.to_bytes());
                    write_sector(sector as u64, &sector_data)?;
                    return Ok((sector, entry_offset as u32, 0));
                }
            }
            sector_offset += 1;
            let total_entries = self.boot.root_entries as usize;
            let sectors = total_entries * 32 / SECTOR_SIZE;
            if sector_offset >= sectors { return Err("Root directory full"); }
        }
    }
    fn encode_short_name(&self, name: &str) -> Result<[u8; 11], &'static str> {
        let name = name.as_bytes();
        let dot = name.iter().rposition(|b| *b == b'.');
        let (base, ext) = match dot {
            Some(i) => (&name[..i], &name[i + 1..]),
            None => (name, &[][..]),
        };
        if base.len() > 8 || ext.len() > 3 { return Err("Name too long for short name"); }
        let mut result = [b' '; 11];
        for (i, &b) in base.iter().enumerate() { result[i] = b.to_ascii_uppercase(); }
        for (i, &b) in ext.iter().enumerate() { result[8 + i] = b.to_ascii_uppercase(); }
        Ok(result)
    }
}

static FAT16_FS: spin::Once<crate::sync::Mutex<Option<Fat16Filesystem>>> = spin::Once::new();

static BLOCK_DEVICE_SECTORS: AtomicU64 = AtomicU64::new(0);

pub fn init(_memory_regions: &[MemoryRegion], physical_memory_offset: Option<u64>) -> Result<(), &'static str> {
    if let Some(offset) = physical_memory_offset {
        set_physical_memory_offset(offset);
    }
    // AHCI/SATA：真机（iMac 的 AHCI 控制器）与 QEMU 的 ich9-ahci 走这条路。
    match crate::ahci::probe() {
        Ok(mut ahci_disk) => {
            let sectors = ahci_disk.capacity();
            if sectors > 0 {
                BLOCK_DEVICE_SECTORS.store(sectors, Ordering::Release);
                {
                    *ensure_block_device().lock() = Box::new(ahci_disk);
                }
                crate::serial::write_str("AHCI block device ready\n");
                match Fat16Filesystem::mount() {
                    Ok(fs) => {
                        FAT16_FS.call_once(|| crate::sync::Mutex::new(Some(fs)));
                        crate::serial::write_str("FAT16 filesystem mounted (AHCI)\n");
                    }
                    Err(e) => {
                        crate::serial::write_str("FAT16 mount failed on AHCI: ");
                        crate::serial::write_str(e);
                        crate::serial::write_str(", trying FAT32...\n");
                    }
                }
                return Ok(());
            }
        }
        Err(e) => {
            crate::serial::write_str("AHCI: ");
            crate::serial::write_str(e);
            crate::serial::write_str("\n");
        }
    }

    // Try ATA/SATA direct disk first (supports real hardware without VirtIO)
    match AtaDisk::new() {
        Ok(mut ata_disk) => {
            let sectors = ata_disk.capacity();
            BLOCK_DEVICE_SECTORS.store(sectors, Ordering::Release);
            {
                *ensure_block_device().lock() = Box::new(ata_disk);
            }
            crate::serial::write_str("ATA block device found\n");
            
            // Try FAT16 first, then FAT32
            match Fat16Filesystem::mount() {
                Ok(fs) => {
                    FAT16_FS.call_once(|| crate::sync::Mutex::new(Some(fs)));
                    crate::serial::write_str("FAT16 filesystem mounted\n");
                }
                Err(_) => {
                    crate::serial::write_str("FAT16 mount failed, trying FAT32...\n");
                }
            }
            return Ok(());
        }
        Err(e) => {
            crate::serial::write_str("ATA disk not found: ");
            crate::serial::write_str(e);
            crate::serial::write_str("\n");
        }
    }
    
    // Fall back to VirtIO block device via PCI (for QEMU/VirtualBox)
    let mut pci_root = PciRoot::new(PciConfigPorts);
    let mut found_block = false;
    for bus in 0..=u8::MAX {
        for (device_function, info) in pci_root.enumerate_bus(bus) {
            if virtio_device_type(&info) != Some(DeviceType::Block) { continue; }
            // DMA 池必须在 VirtIOSBlk::new 之前就绪：HAL::dma_alloc 从 DMA_NEXT 分配，
            // 初始为 0 会被 virtio-drivers 判成 DmaError。
            DMA_START.store(0x40000000, Ordering::Release);
            DMA_NEXT.store(0x40000000, Ordering::Release);
            DMA_END.store(0x60000000, Ordering::Release);
            let (_, command) = pci_root.get_status_command(device_function);
            pci_root.set_command(
                device_function,
                command | Command::MEMORY_SPACE | Command::BUS_MASTER,
            );
            let transport = match PciTransport::new::<KernelHal, _>(&mut pci_root, device_function) {
                Ok(transport) => transport,
                Err(_) => continue,
            };
            let mut driver = match VirtIOBlk::new(transport) {
                Ok(driver) => driver,
                Err(_) => continue,
            };
            let sectors = driver.capacity();
            BLOCK_DEVICE_SECTORS.store(sectors, Ordering::Release);
            {
                *ensure_block_device().lock() = Box::new(driver);
            }
            crate::serial::write_str("VirtIO block device found\n");
            found_block = true;
            break;
        }
        if found_block { break; }
    }
    
    if found_block {
        // Try FAT16 first, then FAT32
        match Fat16Filesystem::mount() {
            Ok(fs) => {
                FAT16_FS.call_once(|| crate::sync::Mutex::new(Some(fs)));
                crate::serial::write_str("FAT16 filesystem mounted\n");
            }
            Err(_) => {
                crate::serial::write_str("FAT16 mount failed, trying FAT32...\n");
            }
        }
        return Ok(());
    }
    
    // No block device found - not fatal for ISO/CD-ROM boot
    crate::serial::write_str("No block device found; filesystem unavailable\n");
    Err("No block device found")
}

/// 未检测到块设备时的占位实现。
///
/// `BLOCK_DEVICE` 是 `Once`，必须先 `call_once` 才能写入；旧代码直接 `get()`
/// 拿不到值，导致 ATA / VirtIO 检测成功后也没有真正注册块设备。
struct NullDisk;

impl BlockDevice for NullDisk {
    fn read_blocks(&mut self, _start: usize, _buf: &mut [u8]) -> Result<(), &'static str> {
        Err("no block device")
    }

    fn write_blocks(&mut self, _start: usize, _buf: &[u8]) -> Result<(), &'static str> {
        Err("no block device")
    }

    fn capacity(&self) -> u64 {
        0
    }
}

/// 返回块设备槽位，首次调用时用占位设备初始化。
fn ensure_block_device() -> &'static Mutex<Box<dyn BlockDevice>> {
    BLOCK_DEVICE.call_once(|| Mutex::new(Box::new(NullDisk)))
}

/// USB 大容量存储（BOT）作为块设备后端。
pub struct MscDisk;

const MSC_MAX_BLOCKS: usize = 128;

impl BlockDevice for MscDisk {
    fn read_blocks(&mut self, start: usize, buf: &mut [u8]) -> Result<(), &'static str> {
        msc_transfer_blocks(start, buf, true)
    }

    fn write_blocks(&mut self, start: usize, buf: &[u8]) -> Result<(), &'static str> {
        msc_transfer_blocks_write(start, buf)
    }

    fn capacity(&self) -> u64 {
        crate::usb_msc::msc_capacity_bytes().unwrap_or(0) / SECTOR_SIZE as u64
    }
}

fn msc_transfer_blocks(start: usize, buf: &mut [u8], read: bool) -> Result<(), &'static str> {
    let block_size = crate::usb_msc::msc_block_size().ok_or("USB MSC not initialised")? as usize;
    let slot = crate::usb_msc::msc_slot().ok_or("USB MSC not initialised")?;
    let start_lba = u64::try_from(start).map_err(|_| "USB MSC LBA is out of range")?;
    if block_size != SECTOR_SIZE {
        return Err("USB MSC block size is not 512 bytes");
    }
    let mut offset = 0usize;
    while offset < buf.len() {
        let blocks = (buf.len() - offset) / SECTOR_SIZE;
        if blocks == 0 {
            return Err("USB MSC partial sector access");
        }
        let blocks = blocks.min(MSC_MAX_BLOCKS);
        let take = blocks * SECTOR_SIZE;
        let lba = start_lba
            .checked_add((offset / SECTOR_SIZE) as u64)
            .ok_or("USB MSC LBA range overflow")?;
        if read {
            crate::usb_msc::msc_read_blocks(slot, lba, blocks as u16, &mut buf[offset..offset + take])?;
        } else {
            crate::usb_msc::msc_write_blocks(slot, lba, blocks as u16, &buf[offset..offset + take])?;
        }
        offset += take;
    }
    Ok(())
}

fn msc_transfer_blocks_write(start: usize, buf: &[u8]) -> Result<(), &'static str> {
    let block_size = crate::usb_msc::msc_block_size().ok_or("USB MSC not initialised")? as usize;
    let slot = crate::usb_msc::msc_slot().ok_or("USB MSC not initialised")?;
    let start_lba = u64::try_from(start).map_err(|_| "USB MSC LBA is out of range")?;
    if block_size != SECTOR_SIZE {
        return Err("USB MSC block size is not 512 bytes");
    }
    let mut offset = 0usize;
    while offset < buf.len() {
        let blocks = (buf.len() - offset) / SECTOR_SIZE;
        if blocks == 0 {
            return Err("USB MSC partial sector access");
        }
        let blocks = blocks.min(MSC_MAX_BLOCKS);
        let take = blocks * SECTOR_SIZE;
        let lba = start_lba
            .checked_add((offset / SECTOR_SIZE) as u64)
            .ok_or("USB MSC LBA range overflow")?;
        crate::usb_msc::msc_write_blocks(slot, lba, blocks as u16, &buf[offset..offset + take])?;
        offset += take;
    }
    Ok(())
}

/// 在 USB MSC 枚举完成后注册块设备并尝试挂载 FAT16。
pub fn mount_msc_disk() -> Result<(), &'static str> {
    if !crate::usb_msc::msc_ready() {
        return Err("USB MSC not initialised");
    }
    let sectors = crate::usb_msc::msc_capacity_bytes().unwrap_or(0) / SECTOR_SIZE as u64;
    BLOCK_DEVICE_SECTORS.store(sectors, Ordering::Release);
    *ensure_block_device().lock() = Box::new(MscDisk);
    crate::serial::write_str("USB MSC block device registered
");
    match Fat16Filesystem::mount() {
        Ok(fs) => {
            FAT16_FS.call_once(|| crate::sync::Mutex::new(Some(fs)));
            crate::serial::write_str("FAT16 filesystem mounted from USB MSC
");
            Ok(())
        }
        Err(error) => {
            crate::serial::write_str("FAT16 mount failed on USB MSC: ");
            crate::serial::write_str(error);
            crate::serial::write_str("
");
            Err(error)
        }
    }
}

pub fn filesystem_ready() -> bool { 
    FAT16_FS.get().is_some() || crate::fat32::fat32_is_mounted() || crate::ext4::ext4_is_mounted()
}

pub fn fat16_is_mounted() -> bool {
    FAT16_FS.get().map_or(false, |fs| fs.lock().is_some())
}

fn path_after_mount<'a>(path: &'a str, mount: &str) -> Option<&'a str> {
    if path == mount {
        Some("")
    } else {
        path.strip_prefix(mount)
            .filter(|suffix| suffix.starts_with('/'))
            .map(|suffix| suffix.trim_start_matches('/'))
    }
}

pub fn read_file(path: &str, output: &mut [u8]) -> Result<Option<usize>, &'static str> {
    if let Some(relative) = path_after_mount(path, "/fat32") {
        return crate::fat32::fat32_read_file(relative, output);
    }
    if let Some(relative) = path_after_mount(path, "/ext4") {
        return crate::ext4::ext4_read_file(relative, output);
    }
    let relative = path.trim_start_matches('/');
    if let Some(fs) = FAT16_FS.get() {
        return fs.lock().as_ref().ok_or("FAT16 not initialized")?.read_file(relative, output);
    }
    Err("No filesystem mounted")
}

pub fn write_file(path: &str, contents: &[u8]) -> Result<(), &'static str> {
    if let Some(relative) = path_after_mount(path, "/fat32") {
        return crate::fat32::fat32_write_file(relative, contents);
    }
    if path_after_mount(path, "/ext4").is_some() {
        return Err("ext4 is mounted read-only");
    }
    let relative = path.trim_start_matches('/');
    if let Some(fs) = FAT16_FS.get() {
        return fs.lock().as_mut().ok_or("FAT16 not initialized")?.write_file(relative, contents);
    }
    Err("No filesystem mounted")
}

pub fn delete_file(path: &str) -> Result<(), &'static str> {
    if let Some(relative) = path_after_mount(path, "/fat32") {
        return crate::fat32::fat32_delete_file(relative);
    }
    if path_after_mount(path, "/ext4").is_some() {
        return Err("ext4 is mounted read-only");
    }
    let relative = path.trim_start_matches('/');
    if let Some(fs) = FAT16_FS.get() {
        return fs.lock().as_mut().ok_or("FAT16 not initialized")?.delete_file(relative);
    }
    Err("No filesystem mounted")
}

pub fn list_files(output: &mut [FileInfo]) -> Result<usize, &'static str> {
    list_dir("", output)
}

/// 列出指定目录（空字符串为根目录）。
pub fn list_dir(path: &str, output: &mut [FileInfo]) -> Result<usize, &'static str> {
    // FAT32 / ext4 卷也走同一入口：文件管理器列出的是「磁盘」而不是只有 FAT16。
    if let Some(relative) = path_after_mount(path, "/fat32") {
        if !relative.is_empty() {
            return Err("FAT32 子目录暂未支持");
        }
        let capacity = output.len().clamp(1, 64);
        let mut buffer = vec![crate::fat32::Fat32FileInfo::empty(); capacity];
        let root = crate::fat32::fat32_root_cluster()?;
        let count = crate::fat32::fat32_list_files(root, &mut buffer)?;
        let limit = count.min(output.len()).min(buffer.len());
        for index in 0..limit {
            let source = &buffer[index];
            let mut info = FileInfo::empty();
            info.name_length = source.name_length.min(32);
            info.name[..info.name_length].copy_from_slice(&source.name[..info.name_length]);
            info.size = source.size;
            info.is_dir = source.is_dir;
            output[index] = info;
        }
        return Ok(limit);
    }
    if let Some(relative) = path_after_mount(path, "/ext4") {
        if !relative.is_empty() {
            return Err("ext4 子目录暂未支持");
        }
        let capacity = output.len().clamp(1, 64);
        let mut buffer = vec![crate::ext4::Ext4FileInfo::empty(); capacity];
        let count = crate::ext4::ext4_list_files(2, &mut buffer)?;
        let limit = count.min(output.len()).min(buffer.len());
        for index in 0..limit {
            let source = &buffer[index];
            let mut info = FileInfo::empty();
            info.name_length = source.name_length.min(32);
            info.name[..info.name_length].copy_from_slice(&source.name[..info.name_length]);
            info.size = source.size;
            info.is_dir = source.is_dir;
            output[index] = info;
        }
        return Ok(limit);
    }
    if let Some(fs) = FAT16_FS.get() {
        return fs.lock().as_ref().ok_or("FAT16 not initialized")?.list_dir(path, output);
    }
    Err("No filesystem mounted")
}

pub fn read_sector(sector: u64, buffer: &mut [u8]) -> Result<(), &'static str> {
    let block = BLOCK_DEVICE.get().ok_or("Block device not initialized")?;
    block.lock().read_blocks(sector as usize, buffer).map_err(|e| "Block read failed")?;
    Ok(())
}

pub fn write_sector(sector: u64, buffer: &[u8]) -> Result<(), &'static str> {
    let block = BLOCK_DEVICE.get().ok_or("Block device not initialized")?;
    block.lock().write_blocks(sector as usize, buffer).map_err(|e| "Block write failed")?;
    Ok(())
}

pub fn capacity_sectors() -> Option<u64> {
    let sectors = BLOCK_DEVICE_SECTORS.load(Ordering::Acquire);
    (sectors > 0).then_some(sectors)
}

pub struct PciDeviceInfo {
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_code: u16,
}
