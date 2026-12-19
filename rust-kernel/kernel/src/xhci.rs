// XHCI (USB 3.x) host controller driver.
//
// Memory model notes (important):
//   * MMIO BARs and DMA buffers are physical addresses. The bootloader maps all
//     physical memory at boot_info.physical_memory_offset, so a physical address
//     P is reachable at P + offset.
//   * The kernel image itself is mapped at a different base, so a static
//     variable's address is NOT in the physmap window. DMA memory therefore
//     comes from a pool carved out of usable RAM and is touched through the
//     physmap window only.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::sync::Mutex;
use spin::Once;

// ---------------------------------------------------------------------------
// Register offsets
// ---------------------------------------------------------------------------

const CAP_CAPLENGTH: u64 = 0x00;
const CAP_HCSPARAMS1: u64 = 0x04;
const CAP_HCCPARAMS1: u64 = 0x10;
const CAP_DBOFF: u64 = 0x14;
const CAP_RTSOFF: u64 = 0x18;

const OP_USBCMD: u64 = 0x00;
const OP_USBSTS: u64 = 0x04;
const OP_CRCR: u64 = 0x18;
const OP_DCBAAP: u64 = 0x30;
const OP_CONFIG: u64 = 0x38;

const USBCMD_RUN: u32 = 1 << 0;
const USBCMD_RESET: u32 = 1 << 1;
const USBSTS_HALT: u32 = 1 << 0;
const USBSTS_CNR: u32 = 1 << 11;

const PORT_BASE: u64 = 0x400;

const PORT_CCS: u32 = 1 << 0;
const PORT_PED: u32 = 1 << 1;
const PORT_PR: u32 = 1 << 4;
const PORT_PP: u32 = 1 << 9;
const PORT_CSC: u32 = 1 << 16;
const PORT_PEC: u32 = 1 << 17;
const PORT_WRC: u32 = 1 << 18;
const PORT_OCC: u32 = 1 << 19;
const PORT_PRC: u32 = 1 << 20;
const PORT_PLC: u32 = 1 << 21;
const PORT_CEC: u32 = 1 << 22;
const PORT_CHANGE_BITS: u32 =
    PORT_CSC | PORT_PEC | PORT_WRC | PORT_OCC | PORT_PRC | PORT_PLC | PORT_CEC;

// Interrupter 0 registers, relative to the runtime base.
const RT_IMAN: u64 = 0x20;
const RT_ERSTSZ: u64 = 0x28;
const RT_ERSTBA: u64 = 0x30;
const RT_ERDP: u64 = 0x38;

// TRB types.
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_ENDPOINT: u32 = 12;
const TRB_RESET_ENDPOINT: u32 = 14;
const TRB_STOP_ENDPOINT: u32 = 15;
const TRB_SET_TR_DEQUEUE_POINTER: u32 = 16;

const EV_TRANSFER: u32 = 32;
const EV_COMMAND: u32 = 33;
const EV_PORT_STATUS: u32 = 34;

// Completion codes.
const CC_SUCCESS: u32 = 1;
const CC_SHORT_PACKET: u32 = 13;

// Endpoint types.
const EP_CONTROL: u32 = 4;
const EP_INTERRUPT_IN: u32 = 7;
const EP_BULK_OUT: u32 = 2;
const EP_BULK_IN: u32 = 6;
const CLASS_MASS_STORAGE: u8 = 8;
const MSC_BULK_DMA_LEN: usize = 64 * 1024;

const RING_TRBS: usize = 32;
const RING_USABLE: usize = RING_TRBS - 1;

// USB descriptor types / classes.
const DESC_DEVICE: u8 = 1;
const DESC_CONFIG: u8 = 2;
const DESC_INTERFACE: u8 = 4;
const DESC_ENDPOINT: u8 = 5;
const CLASS_HID: u8 = 3;
const HID_BOOT_KEYBOARD: u8 = 1;
const HID_BOOT_MOUSE: u8 = 2;

const REQ_DIR_IN: u8 = 0x80;
const REQ_TYPE_STANDARD: u8 = 0x00;
const REQ_TYPE_CLASS: u8 = 0x20;
const REQ_RECIP_DEVICE: u8 = 0x00;
const REQ_RECIP_INTERFACE: u8 = 0x01;

const REQ_GET_DESCRIPTOR: u8 = 0x06;
const REQ_SET_ADDRESS: u8 = 0x05;
const REQ_SET_CONFIGURATION: u8 = 0x09;
const REQ_SET_IDLE: u8 = 0x0A;
const REQ_SET_PROTOCOL: u8 = 0x0B;

// ---------------------------------------------------------------------------
// Physical memory / DMA pool
// ---------------------------------------------------------------------------

static PHYSMAP_OFFSET: AtomicU64 = AtomicU64::new(0);
static DMA_PHYS_NEXT: AtomicU64 = AtomicU64::new(0);
static DMA_PHYS_END: AtomicU64 = AtomicU64::new(0);

pub fn phys_to_virt(phys: u64) -> *mut u8 {
    (phys + PHYSMAP_OFFSET.load(Ordering::Acquire)) as *mut u8
}

/// Reserve a DMA arena inside a usable RAM region and switch the physmap on.
///
/// EHCI/UHCI descriptors use 32-bit physical addresses, so the shared USB DMA
/// arena must remain below 4 GiB even when the machine has usable RAM above it.
/// Place it near the end of the largest low-memory range to avoid the kernel
/// image and boot structures near the start of RAM.
pub fn init_memory(offset: u64, regions: &[bootloader_api::info::MemoryRegion]) {
    PHYSMAP_OFFSET.store(offset, Ordering::Release);

    const MIN_END: u64 = 0x0010_0000; // 1 MiB
    const DMA32_LIMIT: u64 = 0x1_0000_0000;
    let mut best_dma32: Option<(u64, u64)> = None;
    for region in regions {
        if region.kind != bootloader_api::info::MemoryRegionKind::Usable {
            continue;
        }
        let start = region.start;
        let end = region.end.min(DMA32_LIMIT);
        if end <= start || end - start < 0x0030_0000 || start < MIN_END {
            continue;
        }
        let span = end - start;
        let better = match best_dma32 {
            Some((s, e)) => span > e - s,
            None => true,
        };
        if better {
            best_dma32 = Some((start, end));
        }
    }

    crate::serial::write_str("XHCI: dma region=");
    match best_dma32 {
        Some((s, e)) => {
            crate::serial::write_u64(s);
            crate::serial::write_str("-");
            crate::serial::write_u64(e);
        }
        None => crate::serial::write_str("none"),
    }
    crate::serial::write_str("\n");

    let arena = 0x0004_0000u64; // 256 KiB
    let candidate = if let Some((_, end)) = best_dma32 {
        // Leave 2 MiB at the top for firmware and boot structures.
        let tail = end.saturating_sub(0x0020_0000);
        Some(tail.saturating_sub(arena) & !0xFFF)
    } else {
        None
    };
    let (start, limit) = best_dma32.unwrap_or((0, 0));
    if let Some(base) = candidate {
        if base >= start && base + arena <= limit && base + arena <= DMA32_LIMIT {
            DMA_PHYS_NEXT.store(base, Ordering::Release);
            DMA_PHYS_END.store(base + arena, Ordering::Release);
        }
    }
}

pub fn dma_alloc(size: usize, align: usize) -> Option<(u64, *mut u8)> {
    let phys = DMA_PHYS_NEXT.load(Ordering::Acquire);
    let end = DMA_PHYS_END.load(Ordering::Acquire);
    if phys == 0 {
        return None;
    }
    let align = align.max(64) as u64;
    let aligned = (phys + (align - 1)) & !(align - 1);
    let next = aligned + size as u64;
    if next > end {
        return None;
    }
    DMA_PHYS_NEXT.store(next, Ordering::Release);
    let virt = phys_to_virt(aligned);
    unsafe { core::ptr::write_bytes(virt, 0, size) };
    Some((aligned, virt))
}

// ---------------------------------------------------------------------------
// TRB + rings
// ---------------------------------------------------------------------------

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
pub struct Trb {
    pub parameter: u64,
    pub status: u32,
    pub control: u32,
}

impl Trb {
    fn new(parameter: u64, status: u32, control: u32) -> Self {
        Self { parameter, status, control }
    }

    fn trb_type(&self) -> u32 {
        (self.control >> 10) & 0x3f
    }

    fn completion_code(&self) -> u32 {
        (self.status >> 24) & 0xff
    }

    fn slot_id(&self) -> u8 {
        (self.control >> 24) as u8
    }

    fn endpoint_id(&self) -> u8 {
        ((self.control >> 16) & 0x1f) as u8
    }

    fn residual(&self) -> u32 {
        self.status & 0x00ff_ffff
    }

    fn cycle(&self) -> bool {
        self.control & 1 != 0
    }
}

struct Ring {
    phys: u64,
    virt: *mut Trb,
    enqueue: usize,
    cycle: bool,
}

impl Ring {
    fn new(phys: u64, virt: *mut Trb) -> Self {
        let ring = Self { phys, virt, enqueue: 0, cycle: true };
        ring.write_link(true);
        ring
    }

    /// Event rings are producer-owned by the controller: no link TRB, and the
    /// consumer starts at index 0 expecting cycle state 1.
    fn new_event(phys: u64, virt: *mut Trb) -> Self {
        Self { phys, virt, enqueue: 0, cycle: true }
    }

    fn write_link(&self, cycle: bool) {
        let link = Trb::new(
            self.phys,
            0,
            (TRB_LINK << 10) | (1 << 1) | if cycle { 1 } else { 0 },
        );
        unsafe { core::ptr::write_volatile(self.virt.add(RING_USABLE), link) };
    }

    /// Push one TRB, returning its physical address.
    fn push(&mut self, mut trb: Trb) -> u64 {
        if self.enqueue >= RING_USABLE {
            self.write_link(self.cycle);
            self.enqueue = 0;
            self.cycle = !self.cycle;
        }
        // The producer cycle bit must match the current PCS state, and every
        // other control bit the caller set (IOC, DIR, TRT, IDT, ENT) is kept.
        trb.control = (trb.control & !1) | u32::from(self.cycle);
        let index = self.enqueue;
        unsafe { core::ptr::write_volatile(self.virt.add(index), trb) };
        self.enqueue += 1;
        self.phys + (index * core::mem::size_of::<Trb>()) as u64
    }

    /// Reset a ring to its power-on state (all zero, cycle 1) before handing it
    /// to the controller for the first time.
    fn reset(&mut self) {
        for index in 0..RING_TRBS {
            unsafe { core::ptr::write_volatile(self.virt.add(index), Trb::default()) };
        }
        self.enqueue = 0;
        self.cycle = true;
        self.write_link(true);
    }
}

// ---------------------------------------------------------------------------
// Device model
// ---------------------------------------------------------------------------

struct HidDevice {
    slot: u8,
    port: u32,
    speed: u8,
    ep0_ring: Ring,
    int_ring: Ring,
    dci: u8,
    max_packet: u16,
    protocol: u8,
    /// 中断端点写入的 DMA 缓冲区物理地址（TRB 用物理地址，CPU 读用 report）。
    report_phys: u64,
    report: *mut u8,
    report_len: usize,
    prev_keys: [u8; 6],
    prev_mods: u8,
    pending_len: usize,
    ready: bool,
    /// Count of failed transfers; rate limits the diagnostic log.
    errors: u32,
}

/// 一个 Bulk-Only Transport 大容量存储设备：两条 bulk 端点 + 共享 DMA 缓冲区。
struct MscDevice {
    slot: u8,
    interface: u8,
    in_dci: u8,
    out_dci: u8,
    in_ring: Ring,
    out_ring: Ring,
    dma_phys: u64,
    dma_virt: *mut u8,
    dma_len: usize,
}

const SLOT_CTX_DWORDS: usize = 8;
const EP_CTX_DWORDS: usize = 8;
const DEV_CTX_DWORDS: usize = SLOT_CTX_DWORDS + 31 * EP_CTX_DWORDS;
const INPUT_CTX_DWORDS: usize = 8 + 32 * EP_CTX_DWORDS;

pub struct XhciController {
    cap: *mut u8,
    op: *mut u8,
    rt: *mut u8,
    db: *mut u8,
    dcbaa: u64,
    cmd_ring: Ring,
    evt_ring: Ring,
    evt_dequeue: usize,
    evt_cycle: bool,
    max_ports: u32,
    max_slots: u32,
    input_ctx: u64,
    dev_ctx: Vec<u64>,
    devices: Vec<HidDevice>,
    erst: u64,
    setup_dma: u64,
    data_dma: u64,
    msc: Vec<MscDevice>,
}

fn read32(base: *mut u8, offset: u64) -> u32 {
    unsafe { core::ptr::read_volatile(base.add(offset as usize) as *const u32) }
}

fn write32(base: *mut u8, offset: u64, value: u32) {
    unsafe { core::ptr::write_volatile(base.add(offset as usize) as *mut u32, value) }
}

fn read64(base: *mut u8, offset: u64) -> u64 {
    unsafe { core::ptr::read_volatile(base.add(offset as usize) as *const u64) }
}

fn write64(base: *mut u8, offset: u64, value: u64) {
    unsafe { core::ptr::write_volatile(base.add(offset as usize) as *mut u64, value) }
}

fn delay(loops: u32) {
    for _ in 0..loops {
        unsafe { crate::arch::io_delay() };
    }
}

impl XhciController {
    fn new(bar_phys: u64) -> Result<Self, &'static str> {
        if PHYSMAP_OFFSET.load(Ordering::Acquire) == 0 {
            return Err("physmap not configured");
        }
        let cap = phys_to_virt(bar_phys);

        let caplength = unsafe { core::ptr::read_volatile(cap.add(CAP_CAPLENGTH as usize)) } as u64;
        let rtsoff = (read32(cap, CAP_RTSOFF) as u64) & !0x1f;
        let dboff = (read32(cap, CAP_DBOFF) as u64) & !0x3;

        let hcs1 = read32(cap, CAP_HCSPARAMS1);
        // HCSPARAMS1：bits 0..7 = MaxSlots，bits 24..31 = MaxPorts（原来取反了，
        // 会把 MaxSlots 当成端口数，在 qemu-xhci 上一路扫到 64 个不存在的端口，
        // 每个端口还要付 3 次复位超时，表现为启动后长时间黑屏）。
        let max_slots = hcs1 & 0xff;
        let max_ports = (hcs1 >> 24) & 0xff;
        if max_ports == 0 || max_slots == 0 {
            return Err("controller reports no ports or slots");
        }

        let op = unsafe { cap.add(caplength as usize) };
        let rt = unsafe { cap.add(rtsoff as usize) };
        let db = unsafe { cap.add(dboff as usize) };

        let (cmd_phys, cmd_virt) = dma_alloc(RING_TRBS * 16, 64).ok_or("no DMA for command ring")?;
        let (evt_phys, evt_virt) = dma_alloc(RING_TRBS * 16, 64).ok_or("no DMA for event ring")?;
        let (erst_phys, erst_virt) = dma_alloc(64, 64).ok_or("no DMA for ERST")?;
        let (dcbaa_phys, dcbaa_virt) = dma_alloc(256 * 8, 64).ok_or("no DMA for DCBAA")?;
        let (input_phys, _input_virt) =
            dma_alloc(INPUT_CTX_DWORDS * 4, 64).ok_or("no DMA for input context")?;
        let (setup_phys, _setup_virt) = dma_alloc(64, 64).ok_or("no DMA for setup packet")?;
        let (data_phys, _data_virt) = dma_alloc(512, 64).ok_or("no DMA for data stage")?;

        let mut dev_ctx = Vec::new();
        for _ in 0..max_slots {
            let (phys, _) = dma_alloc(DEV_CTX_DWORDS * 4, 64).ok_or("no DMA for device context")?;
            dev_ctx.push(phys);
        }

        // Event Ring Segment Table entry (16 bytes):
        //   0x00..0x08  ring segment base address (64-bit)
        //   0x08..0x0A  ring segment size in TRBs (16-bit)
        //   0x0A..0x10  reserved
        unsafe {
            let entry = erst_virt as *mut u32;
            core::ptr::write_volatile(entry, evt_phys as u32);
            core::ptr::write_volatile(entry.add(1), (evt_phys >> 32) as u32);
            core::ptr::write_volatile(entry.add(2), RING_TRBS as u32);
            core::ptr::write_volatile(entry.add(3), 0);
        }

        let _ = dcbaa_virt;

        Ok(Self {
            cap,
            op,
            rt,
            db,
            dcbaa: dcbaa_phys,
            cmd_ring: Ring::new(cmd_phys, cmd_virt as *mut Trb),
            evt_ring: Ring::new_event(evt_phys, evt_virt as *mut Trb),
            evt_dequeue: 0,
            evt_cycle: true,
            max_ports,
            max_slots,
            input_ctx: input_phys,
            dev_ctx,
            devices: Vec::new(),
            erst: erst_phys,
            setup_dma: setup_phys,
            data_dma: data_phys,
            msc: Vec::new(),
        })
    }

    fn reset(&mut self) -> Result<(), &'static str> {
        let mut cmd = read32(self.op, OP_USBCMD);
        cmd &= !USBCMD_RUN;
        write32(self.op, OP_USBCMD, cmd);
        for _ in 0..100_000 {
            if read32(self.op, OP_USBSTS) & USBSTS_HALT != 0 {
                break;
            }
            delay(10);
        }

        write32(self.op, OP_USBCMD, USBCMD_RESET);
        let mut ready = false;
        for _ in 0..100_000 {
            if read32(self.op, OP_USBCMD) & USBCMD_RESET == 0 {
                ready = true;
                break;
            }
            delay(10);
        }
        if !ready {
            return Err("controller reset timed out");
        }
        for _ in 0..100_000 {
            if read32(self.op, OP_USBSTS) & USBSTS_CNR == 0 {
                break;
            }
            delay(10);
        }

        write32(self.op, OP_CONFIG, self.max_slots.min(64));

        let dcbaa = self.dcbaa;
        unsafe {
            let virt = phys_to_virt(dcbaa) as *mut u64;
            for index in 0..256 {
                core::ptr::write_volatile(virt.add(index), 0);
            }
            for (slot, ctx_phys) in self.dev_ctx.iter().enumerate() {
                core::ptr::write_volatile(virt.add(slot + 1), *ctx_phys);
            }
        }
        write64(self.op, OP_DCBAAP, dcbaa);

        write64(self.op, OP_CRCR, self.cmd_ring.phys | 1);

        write32(self.rt, RT_ERSTSZ, 1);
        write64(self.rt, RT_ERSTBA, self.erst);
        write64(self.rt, RT_ERDP, self.evt_ring.phys);
        // Polled operation: clear any pending interrupt, leave IE disabled.
        write32(self.rt, RT_IMAN, read32(self.rt, RT_IMAN) & !0x2);

        write32(self.op, OP_USBCMD, USBCMD_RUN);
        delay(10_000);

        crate::serial::write_str("XHCI: slots=");
        crate::serial::write_u64(self.max_slots as u64);
        crate::serial::write_str(" cfg=0x");
        crate::serial::write_u64(read32(self.op, OP_CONFIG) as u64);
        crate::serial::write_str(" dcbaap=0x");
        crate::serial::write_u64(read64(self.op, OP_DCBAAP));
        crate::serial::write_str(" crcr=0x");
        crate::serial::write_u64(read64(self.op, OP_CRCR));
        crate::serial::write_str(" cmdphys=0x");
        crate::serial::write_u64(self.cmd_ring.phys);
        crate::serial::write_str(" cmdv=0x");
        crate::serial::write_u64(self.cmd_ring.virt as u64);
        crate::serial::write_str("\n");

        Ok(())
    }

    fn read_port(&self, port: u32) -> u32 {
        read32(self.op, PORT_BASE + ((port as u64) - 1) * 0x10)
    }

    fn write_port(&self, port: u32, value: u32) {
        write32(self.op, PORT_BASE + ((port as u64) - 1) * 0x10, value)
    }

    fn power_ports(&mut self) {
        for port in 1..=self.max_ports {
            let sc = self.read_port(port);
            if sc & PORT_PP == 0 {
                self.write_port(port, (sc & !PORT_CHANGE_BITS) | PORT_PP);
            }
        }
        delay(50_000);
    }

    fn reset_port(&mut self, port: u32) -> Result<u8, &'static str> {
        for attempt in 0..3u32 {
            let sc = self.read_port(port);
            if sc & PORT_CCS == 0 {
                return Err("no device attached");
            }
            // 置 PR 开始复位；PP 必须同时写 1，否则端口断电、复位不会完成。
            self.write_port(port, (sc & !PORT_CHANGE_BITS) | PORT_PR | PORT_PP);

            let mut saw_prc = false;
            for _ in 0..200_000 {
                let status = self.read_port(port);
                if status & PORT_PRC != 0 {
                    // 清变更位只写 PRC|PP：把 (status & !PORT_CHANGE_BITS) 一起写回，
                    // 会把此刻可能仍为 1 的 PR 重新置位，等于再复位一次，端口就一直
                    // 停在 PR=1 / PED=0，之后的控制传输全部 stall。
                    self.write_port(port, PORT_PRC | PORT_PP);
                    saw_prc = true;
                    break;
                }
                delay(10);
            }

            let mut status = self.read_port(port);
            if saw_prc {
                let mut spins = 0u32;
                while spins < 5_000 && (status & PORT_PR != 0 || status & PORT_PED == 0) {
                    delay(50);
                    status = self.read_port(port);
                    spins += 1;
                }
            }

            crate::serial::write_str("XHCI: reset attempt=");
            crate::serial::write_u64(attempt as u64);
            crate::serial::write_str(" prc=");
            crate::serial::write_u64(saw_prc as u64);
            crate::serial::write_str(" ped=");
            crate::serial::write_u64(((status & PORT_PED) != 0) as u64);
            crate::serial::write_str(" pr=");
            crate::serial::write_u64(((status & PORT_PR) != 0) as u64);
            crate::serial::write_str(" pls=");
            crate::serial::write_u64(((status >> 5) & 0xf) as u64);
            crate::serial::write_str(" speed=");
            crate::serial::write_u64(((status >> 10) & 0xf) as u64);
            crate::serial::write_str("\n");

            if status & PORT_PED != 0 && status & PORT_PR == 0 {
                return Ok(((status >> 10) & 0xf) as u8);
            }
            delay(20_000);
        }
        Err("port did not enable")
    }

    fn ring_doorbell(&self, slot: u32, target: u32) {
        write32(self.db, (slot as u64) * 4, target);
    }

    fn next_event(&mut self) -> Option<Trb> {
        let index = self.evt_dequeue;
        let trb = unsafe { core::ptr::read_volatile(self.evt_ring.virt.add(index)) };
        if trb.cycle() != self.evt_cycle {
            return None;
        }
        self.evt_dequeue += 1;
        if self.evt_dequeue >= RING_TRBS {
            self.evt_dequeue = 0;
            self.evt_cycle = !self.evt_cycle;
        }
        let erdp = self.evt_ring.phys
            + (self.evt_dequeue * core::mem::size_of::<Trb>()) as u64;
        write64(self.rt, RT_ERDP, erdp | (1 << 3));
        Some(trb)
    }

    fn wait_event(&mut self, want_type: u32, timeout: u32) -> Option<Trb> {
        for _ in 0..timeout {
            if let Some(trb) = self.next_event() {
                if trb.trb_type() == want_type {
                    return Some(trb);
                }
                if trb.trb_type() == EV_TRANSFER {
                    handle_transfer_event(self, trb);
                }
            } else {
                delay(20);
            }
        }
        None
    }

    fn wait_transfer_event(&mut self, slot: u8, endpoint: u8, timeout: u32) -> Option<Trb> {
        for _ in 0..timeout {
            if let Some(trb) = self.next_event() {
                if trb.trb_type() == EV_TRANSFER {
                    if trb.slot_id() == slot && trb.endpoint_id() == endpoint {
                        return Some(trb);
                    }
                    handle_transfer_event(self, trb);
                }
            } else {
                delay(20);
            }
        }
        None
    }

    fn command(&mut self, trb: Trb) -> Result<Trb, &'static str> {
        self.cmd_ring.push(trb);
        self.ring_doorbell(0, 0);
        let event = self.wait_event(EV_COMMAND, 200_000).ok_or("command timed out")?;
        if event.completion_code() != CC_SUCCESS {
            crate::serial::write_str("XHCI: cmd cc=");
            crate::serial::write_u64(event.completion_code() as u64);
            crate::serial::write_str(" slot=");
            crate::serial::write_u64(event.slot_id() as u64);
            crate::serial::write_str("\n");
            return Err("command failed");
        }
        Ok(event)
    }

    fn enable_slot(&mut self) -> Result<u8, &'static str> {
        let event = self.command(Trb::new(0, 0, TRB_ENABLE_SLOT << 10))?;
        let slot = event.slot_id();
        if slot == 0 || slot as usize > self.dev_ctx.len() {
            return Err("invalid slot id");
        }
        Ok(slot)
    }

    fn input_ctx_ptr(&self) -> *mut u32 {
        phys_to_virt(self.input_ctx) as *mut u32
    }

    /// Zero the whole input context (control + slot + all endpoint contexts).
    fn clear_input_ctx(&self) {
        let bytes = INPUT_CTX_DWORDS * core::mem::size_of::<u32>();
        unsafe { core::ptr::write_bytes(self.input_ctx_ptr() as *mut u8, 0, bytes) };
    }

    fn set_input_dword(&self, index: usize, value: u32) {
        debug_assert!(index < INPUT_CTX_DWORDS);
        unsafe { core::ptr::write_volatile(self.input_ctx_ptr().add(index), value) };
    }

    fn read_input_dword(&self, index: usize) -> u32 {
        unsafe { core::ptr::read_volatile(self.input_ctx_ptr().add(index)) }
    }

    fn address_device(
        &mut self,
        slot: u8,
        port: u32,
        speed: u8,
        ep0_max_packet: u16,
        ep0_ring_phys: u64,
    ) -> Result<(), &'static str> {
        self.clear_input_ctx();
        self.set_input_dword(1, 0b11);

        let slot_base = 8;
        // Context Entries is bits 31:27 and must equal the highest DCI in A0.
        // With only EP0 present that is 1.
        self.set_input_dword(slot_base, ((speed as u32) << 20) | (1u32 << 27));
        let _ = 0u32;
        self.set_input_dword(slot_base + 1, port << 16);
        // DW2 是 Parent Hub Slot ID / Parent Port Number，直接挂在根端口上时必须为 0。
        self.set_input_dword(slot_base + 2, 0);
        self.set_input_dword(slot_base + 3, 0);

        let ep_base = 8 + SLOT_CTX_DWORDS;
        let interval: u32 = match speed {
            3 | 4 => 0,
            _ => 8,
        };
        self.set_input_dword(ep_base, interval << 16);
        self.set_input_dword(
            ep_base + 1,
            ((ep0_max_packet as u32) << 16) | (3 << 1) | (EP_CONTROL << 3),
        );
        self.set_input_dword(ep_base + 2, (ep0_ring_phys as u32) | 1);
        self.set_input_dword(ep_base + 3, (ep0_ring_phys >> 32) as u32);
        self.set_input_dword(ep_base + 4, 8);

        crate::serial::write_str("XHCI: addr slot=");
        crate::serial::write_u64(slot as u64);
        crate::serial::write_str(" ictx_mod64=");
        crate::serial::write_u64(self.input_ctx & 0x3f);
        crate::serial::write_str(" ep0_mod16=");
        crate::serial::write_u64(ep0_ring_phys & 0xf);
        crate::serial::write_str(" dcbaa_mod64=");
        crate::serial::write_u64(self.dcbaa & 0x3f);
        crate::serial::write_str("\n");
        for index in 0..4usize {
            let dw = self.read_input_dword(index);
            crate::serial::write_str("  ctl dw");
            crate::serial::write_u64(index as u64);
            crate::serial::write_str("=0x");
            crate::serial::write_u64(dw as u64);
            crate::serial::write_str("\n");
        }
        for index in 0..6usize {
            let dw = self.read_input_dword(8 + index);
            crate::serial::write_str("  slot dw");
            crate::serial::write_u64(index as u64);
            crate::serial::write_str("=0x");
            crate::serial::write_u64(dw as u64);
            crate::serial::write_str("\n");
        }
        for index in 0..6usize {
            let dw = self.read_input_dword(16 + index);
            crate::serial::write_str("  ep0 dw");
            crate::serial::write_u64(index as u64);
            crate::serial::write_str("=0x");
            crate::serial::write_u64(dw as u64);
            crate::serial::write_str("\n");
        }

        // 先把端口电源打开并回读，确认不是「端口没电」导致事务 STALL。
        let psc = self.read_port(port);
        if psc & PORT_PP == 0 {
            self.write_port(port, psc | PORT_PP);
            delay(10_000);
        }
        let psc2 = self.read_port(port);
        crate::serial::write_str("XHCI: port bits ccs=");
        crate::serial::write_u64((psc2 & PORT_CCS != 0) as u64);
        crate::serial::write_str(" ped=");
        crate::serial::write_u64((psc2 & PORT_PED != 0) as u64);
        crate::serial::write_str(" pp=");
        crate::serial::write_u64((psc2 & PORT_PP != 0) as u64);
        crate::serial::write_str(" pr=");
        crate::serial::write_u64((psc2 & PORT_PR != 0) as u64);
        crate::serial::write_str(" pls=");
        crate::serial::write_u64(((psc2 >> 5) & 0xf) as u64);
        crate::serial::write_str(" speed=");
        crate::serial::write_u64(((psc2 >> 10) & 0xf) as u64);
        crate::serial::write_str("\n");

        let trb = Trb::new(
            self.input_ctx,
            0,
            (TRB_ADDRESS_DEVICE << 10) | ((slot as u32) << 24),
        );
        self.command(trb)?;

        let ctx_phys = self.dev_ctx[(slot - 1) as usize];
        let ctx = phys_to_virt(ctx_phys) as *mut u32;
        let dw3 = unsafe { core::ptr::read_volatile(ctx.add(3)) };
        let addr = dw3 & 0xff;
        let state = (dw3 >> 27) & 0x1f;
        crate::serial::write_str("XHCI: devctx addr=");
        crate::serial::write_u64(addr as u64);
        crate::serial::write_str(" state=");
        crate::serial::write_u64(state as u64);
        crate::serial::write_str(" dw3=");
        crate::serial::write_u64(dw3 as u64);
        crate::serial::write_str(" ep0mps=");
        crate::serial::write_u64(ep0_max_packet as u64);
        crate::serial::write_str("\n");
        Ok(())
    }

    fn configure_interrupt_in(
        &mut self,
        slot: u8,
        dci: u8,
        max_packet: u16,
        interval: u8,
        ring_phys: u64,
        speed: u8,
        port: u32,
    ) -> Result<(), &'static str> {
        self.clear_input_ctx();

        let add_flags = 0b1 | (1 << dci);
        self.set_input_dword(1, add_flags);

        let slot_base = 8;
        self.set_input_dword(
            slot_base,
            ((speed as u32) << 20) | ((dci as u32) << 27),
        );
        self.set_input_dword(slot_base + 1, port << 16);

        let ep_base = 8 + SLOT_CTX_DWORDS + (dci as usize - 1) * EP_CTX_DWORDS;
        self.set_input_dword(ep_base, (interval as u32) << 16);
        self.set_input_dword(
            ep_base + 1,
            ((max_packet as u32) << 16) | (3 << 1) | (EP_INTERRUPT_IN << 3),
        );
        self.set_input_dword(ep_base + 2, (ring_phys as u32) | 1);
        self.set_input_dword(ep_base + 3, (ring_phys >> 32) as u32);
        self.set_input_dword(ep_base + 4, max_packet as u32);

        let trb = Trb::new(
            self.input_ctx,
            0,
            (TRB_CONFIGURE_ENDPOINT << 10) | ((slot as u32) << 24),
        );
        self.command(trb)?;
        Ok(())
    }

    /// 配置一条 bulk 端点（EP type 2 = Bulk OUT，6 = Bulk IN）。
    fn configure_bulk(
        &mut self,
        slot: u8,
        dci: u8,
        max_packet: u16,
        ep_type: u32,
        ring_phys: u64,
        speed: u8,
        port: u32,
    ) -> Result<(), &'static str> {
        self.clear_input_ctx();

        self.set_input_dword(1, 0b1 | (1 << dci));
        let slot_base = 8;
        self.set_input_dword(
            slot_base,
            ((speed as u32) << 20) | ((dci as u32) << 27),
        );
        self.set_input_dword(slot_base + 1, port << 16);

        let ep_base = 8 + SLOT_CTX_DWORDS + (dci as usize - 1) * EP_CTX_DWORDS;
        // Bulk 端点没有 interval。
        self.set_input_dword(ep_base, 0);
        self.set_input_dword(
            ep_base + 1,
            ((max_packet as u32) << 16) | (3 << 1) | (ep_type << 3),
        );
        self.set_input_dword(ep_base + 2, (ring_phys as u32) | 1);
        self.set_input_dword(ep_base + 3, (ring_phys >> 32) as u32);
        self.set_input_dword(ep_base + 4, max_packet as u32);

        let trb = Trb::new(
            self.input_ctx,
            0,
            (TRB_CONFIGURE_ENDPOINT << 10) | ((slot as u32) << 24),
        );
        self.command(trb)?;
        Ok(())
    }

    fn control_transfer(
        &mut self,
        slot: u8,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        mut data: Option<(&mut [u8], bool)>,
    ) -> Result<usize, &'static str> {
        let position = self
            .devices
            .iter()
            .position(|d| d.slot == slot)
            .ok_or("unknown slot")?;

        let (copy_in, copy_out, buf_len, dir_in) = match data.as_ref() {
            Some((buf, dir_in)) => {
                let len = buf.len();
                if len > 512 {
                    return Err("control transfer too large");
                }
                (*dir_in, !*dir_in, len, *dir_in)
            }
            None => (false, false, 0, false),
        };

        // Build the setup packet in DMA memory, not on the kernel stack.
        let setup_virt = phys_to_virt(self.setup_dma);
        let setup = [
            request_type,
            request,
            value as u8,
            (value >> 8) as u8,
            index as u8,
            (index >> 8) as u8,
            buf_len as u8,
            (buf_len >> 8) as u8,
        ];
        unsafe {
            core::ptr::copy_nonoverlapping(setup.as_ptr(), setup_virt, 8);
        }

        // Stage OUT payload into the DMA buffer.
        let data_virt = phys_to_virt(self.data_dma);
        if copy_out {
            if let Some((buf, _)) = data.as_ref() {
                unsafe {
                    core::ptr::copy_nonoverlapping(buf.as_ptr(), data_virt, buf_len);
                }
            }
        }

        crate::serial::write_str("XHCI: setup");
        for byte in setup.iter() {
            crate::serial::write_str(" ");
            crate::serial::write_u64(*byte as u64);
        }
        crate::serial::write_str("\n");
        let trt: u32 = if buf_len == 0 {
            0
        } else if dir_in {
            3
        } else {
            2
        };

        let mut ring = core::mem::replace(
            &mut self.devices[position].ep0_ring,
            Ring { phys: 0, virt: core::ptr::null_mut(), enqueue: 0, cycle: true },
        );

        // 控制传输必须是一个 TD：Setup 与 Data 阶段带 Chain(bit4)，
        // 只有最后一个 Status 阶段带 IOC(bit5)。以前每个 TRB 都单独成 TD，
        // 控制器执行完 Setup 就结束该 TD，随后返回 Stall(cc=6)，
        // 表现为第一次 GET_DESCRIPTOR 就失败。
        // 标志位照搬 edk2 的 xHCI 驱动（已在同一台 QEMU 上验证能枚举这两个设备）：
        // 每个阶段各自成 TD，Setup/Data 都带 IOC+ISP，不设 Chain。
        let setup_flags = (TRB_SETUP << 10) | (1 << 6) | (1 << 5) | (trt << 16);
        // xHCI 规范：Setup Stage TRB 的 Pointer 字段直接放 8 字节 setup 包本身
        // （不是它的地址）。以前这里放的是 DMA 地址，控制器/设备拿到的请求因此
        // 全是垃圾，第一个 GET_DESCRIPTOR 就被 STALL（完成码 6）。
        let setup_inline = u64::from_le_bytes(setup);
        ring.push(Trb::new(setup_inline, 8, setup_flags));

        if buf_len > 0 {
            ring.push(Trb::new(
                self.data_dma,
                buf_len as u32,
                (TRB_DATA << 10)
                    | (if dir_in { 1 << 16 } else { 0 })
                    | (1 << 2)
                    | (1 << 5),
            ));
        }

        let status_dir = if buf_len > 0 && dir_in { 0 } else { 1 };
        ring.push(Trb::new(
            0,
            0,
            (TRB_STATUS << 10) | (status_dir << 16) | (1 << 5),
        ));

        self.devices[position].ep0_ring = ring;
        // 回读 setup 包与刚写入的 TRB，确认控制器看到的内容和 CPU 写的一致。
        unsafe {
            let sv = setup_virt;
            crate::serial::write_str("XHCI: setuprb");
            for i in 0..8usize {
                crate::serial::write_str(" ");
                crate::serial::write_u64(*sv.add(i) as u64);
            }
            crate::serial::write_str("\n");
        }
        {
            let ring = &self.devices[position].ep0_ring;
            crate::serial::write_str("XHCI: ring phys=");
            crate::serial::write_u64(ring.phys);
            crate::serial::write_str(" enq=");
            crate::serial::write_u64(ring.enqueue as u64);
            crate::serial::write_str(" cycle=");
            crate::serial::write_u64(ring.cycle as u64);
            crate::serial::write_str("\n");
            for i in 0..3usize {
                let trb = unsafe { core::ptr::read_volatile(ring.virt.add(i)) };
                crate::serial::write_str("XHCI: trb");
                crate::serial::write_u64(i as u64);
                crate::serial::write_str(" p=");
                crate::serial::write_u64(trb.parameter);
                crate::serial::write_str(" s=");
                crate::serial::write_u64(trb.status as u64);
                crate::serial::write_str(" c=");
                crate::serial::write_u64(trb.control as u64);
                crate::serial::write_str("\n");
            }
        }
        self.ring_doorbell(slot as u32, 1);

        // 逐个收取三个阶段的事件并打印完成码，便于定位是 stage 还是数据阶段 stall。
        let expected_events = if buf_len == 0 { 2 } else { 3 };
        let mut codes = [255u8; 3];
        let mut got = 0usize;
        let mut event = None;
        while got < expected_events {
            let Some(ev) = self.wait_transfer_event(slot, 1, 120_000) else {
                break;
            };
            codes[got] = ev.completion_code() as u8;
            crate::serial::write_str("XHCI: ev cc=");
            crate::serial::write_u64(ev.completion_code() as u64);
            crate::serial::write_str(" resid=");
            crate::serial::write_u64(ev.residual() as u64);
            crate::serial::write_str(" trbptr=");
            crate::serial::write_u64(ev.parameter);
            crate::serial::write_str(" setupdma=");
            crate::serial::write_u64(self.setup_dma);
            crate::serial::write_str(" datadma=");
            crate::serial::write_u64(self.data_dma);
            crate::serial::write_str("\n");
            got += 1;
            event = Some(ev);
        }
        crate::serial::write_str("XHCI: ctrl codes=");
        for index in 0..3usize {
            crate::serial::write_u64(codes[index] as u64);
            crate::serial::write_str(",");
        }
        crate::serial::write_str("\n");
        if got != expected_events {
            return Err("control transfer timed out");
        }
        let event = event.ok_or("control transfer timed out")?;
        let code = event.completion_code();
        if code != CC_SUCCESS && code != CC_SHORT_PACKET {
            crate::serial::write_str("XHCI: ctrl cc=");
            crate::serial::write_u64(code as u64);
            crate::serial::write_str(" ep=");
            crate::serial::write_u64(event.endpoint_id() as u64);
            crate::serial::write_str(" slot=");
            crate::serial::write_u64(event.slot_id() as u64);
            crate::serial::write_str("\n");
            return Err("control transfer failed");
        }
        let residual = event.residual() as usize;
        let actual = buf_len.saturating_sub(residual);

        // Copy IN payload back out of the DMA buffer.
        if copy_in && actual > 0 {
            if let Some((buf, _)) = data.as_mut() {
                let take = actual.min(buf.len());
                unsafe {
                    core::ptr::copy_nonoverlapping(data_virt, buf.as_mut_ptr(), take);
                }
            }
        }

        Ok(actual)
    }

    fn set_address(&mut self, slot: u8, address: u8) -> Result<(), &'static str> {
        self.control_transfer(
            slot,
            REQ_TYPE_STANDARD | REQ_RECIP_DEVICE,
            REQ_SET_ADDRESS,
            address as u16,
            0,
            None,
        )
        .map(|_| ())
    }

    fn get_descriptor(
        &mut self,
        slot: u8,
        desc_type: u8,
        desc_index: u8,
        lang: u16,
        buf: &mut [u8],
    ) -> Result<usize, &'static str> {
        self.control_transfer(
            slot,
            REQ_DIR_IN | REQ_TYPE_STANDARD | REQ_RECIP_DEVICE,
            REQ_GET_DESCRIPTOR,
            ((desc_type as u16) << 8) | desc_index as u16,
            lang,
            Some((buf, true)),
        )
    }

    fn set_configuration(&mut self, slot: u8, value: u8) -> Result<(), &'static str> {
        self.control_transfer(
            slot,
            REQ_TYPE_STANDARD | REQ_RECIP_DEVICE,
            REQ_SET_CONFIGURATION,
            value as u16,
            0,
            None,
        )
        .map(|_| ())
    }

    fn set_boot_protocol(&mut self, slot: u8, interface: u8) -> Result<(), &'static str> {
        self.control_transfer(
            slot,
            REQ_TYPE_CLASS | REQ_RECIP_INTERFACE,
            REQ_SET_PROTOCOL,
            0,
            interface as u16,
            None,
        )
        .map(|_| ())
    }

    fn set_idle(&mut self, slot: u8, interface: u8) -> Result<(), &'static str> {
        self.control_transfer(
            slot,
            REQ_TYPE_CLASS | REQ_RECIP_INTERFACE,
            REQ_SET_IDLE,
            0,
            interface as u16,
            None,
        )
        .map(|_| ())
    }

    fn arm_interrupt(&mut self, index: usize) {
        let (slot, dci, len, report_phys) = {
            let device = &self.devices[index];
            (device.slot, device.dci, device.report_len, device.report_phys)
        };
        let mut ring = core::mem::replace(
            &mut self.devices[index].int_ring,
            Ring { phys: 0, virt: core::ptr::null_mut(), enqueue: 0, cycle: true },
        );
        // 注意：TRB 里的数据地址必须是物理地址，之前误用了 physmap 虚拟地址，
        // 控制器把报文写到别处，CPU 这边永远读到全零。
        ring.push(Trb::new(
            report_phys,
            len as u32,
            (TRB_NORMAL << 10) | (1 << 5) | (1 << 2),
        ));
        self.devices[index].int_ring = ring;
        self.devices[index].pending_len = len;
        self.ring_doorbell(slot as u32, dci as u32);
    }
}

// ---------------------------------------------------------------------------
// HID report decoding
// ---------------------------------------------------------------------------

fn usage_to_scancode(usage: u8) -> Option<(u8, bool)> {
    const LETTER_ROW: [u8; 26] = [
        0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31,
        0x18, 0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
    ];
    match usage {
        0x04..=0x1d => Some((LETTER_ROW[(usage - 0x04) as usize], false)),
        0x1e..=0x26 => Some((0x02 + (usage - 0x1e), false)),
        0x27 => Some((0x0b, false)),
        0x28 => Some((0x1c, false)),
        0x29 => Some((0x01, false)),
        0x2a => Some((0x0e, false)),
        0x2b => Some((0x0f, false)),
        0x2c => Some((0x39, false)),
        0x2d => Some((0x0c, false)),
        0x2e => Some((0x0d, false)),
        0x2f => Some((0x1a, false)),
        0x30 => Some((0x1b, false)),
        0x31 => Some((0x2b, false)),
        0x33 => Some((0x27, false)),
        0x34 => Some((0x28, false)),
        0x35 => Some((0x29, false)),
        0x36 => Some((0x33, false)),
        0x37 => Some((0x34, false)),
        0x38 => Some((0x35, false)),
        0x39 => Some((0x3a, false)),
        0x3a..=0x43 => Some((0x3b + (usage - 0x3a), false)),
        0x44 => Some((0x57, false)),
        0x45 => Some((0x58, false)),
        0x49 => Some((0x52, true)),
        0x4a => Some((0x47, true)),
        0x4b => Some((0x49, true)),
        0x4c => Some((0x53, true)),
        0x4d => Some((0x4f, true)),
        0x4e => Some((0x51, true)),
        0x4f => Some((0x4d, true)),
        0x50 => Some((0x4b, true)),
        0x51 => Some((0x50, true)),
        0x52 => Some((0x48, true)),
        0xe0 => Some((0x1d, false)),
        0xe1 => Some((0x2a, false)),
        0xe2 => Some((0x38, false)),
        0xe3 => Some((0x5b, true)),
        0xe4 => Some((0x1d, true)),
        0xe5 => Some((0x36, false)),
        0xe6 => Some((0x38, true)),
        0xe7 => Some((0x5c, true)),
        _ => None,
    }
}

pub fn emit_key(usage: u8, pressed: bool) {
    if let Some((code, extended)) = usage_to_scancode(usage) {
        if extended {
            crate::interrupts::push_scancode(0xe0);
        }
        crate::interrupts::push_scancode(if pressed { code } else { code | 0x80 });
    }
}

fn handle_keyboard_report(device: &mut HidDevice, report: &[u8]) {
    if report.len() < 8 {
        return;
    }
    // 逐报告串口日志在连续按键/高报告率下会造成明显延迟，已移除。
    let mods = report[0];
    let keys = [report[2], report[3], report[4], report[5], report[6], report[7]];

    for bit in 0..8u8 {
        let was = device.prev_mods & (1 << bit) != 0;
        let now = mods & (1 << bit) != 0;
        if was != now {
            let usage = match bit {
                0 => 0xe0,
                1 => 0xe1,
                2 => 0xe2,
                3 => 0xe3,
                4 => 0xe4,
                5 => 0xe5,
                6 => 0xe6,
                _ => 0xe7,
            };
            emit_key(usage, now);
        }
    }
    device.prev_mods = mods;

    for &old in device.prev_keys.iter() {
        if old == 0 {
            continue;
        }
        if !keys.contains(&old) {
            emit_key(old, false);
        }
    }
    for &new in keys.iter() {
        if new == 0 {
            continue;
        }
        if !device.prev_keys.contains(&new) {
            emit_key(new, true);
        }
    }
    device.prev_keys = keys;
}

/// QEMU usb-tablet 这类非 boot HID 用绝对坐标：报文字节为
/// [按键, x 低, x 高, y 低, y 高]，取值 0..32767。这里换算成屏幕坐标后
/// 与上一次位置求差，转成鼠标驱动认识的相对位移。
pub(crate) fn handle_absolute_report(report: &[u8]) {
    if report.len() < 5 {
        return;
    }
    use core::sync::atomic::{AtomicI32, Ordering};
    static LAST_X: AtomicI32 = AtomicI32::new(-1);
    static LAST_Y: AtomicI32 = AtomicI32::new(-1);

    // 必须用真实帧缓冲分辨率：写死 1280x800 时，在别的分辨率下指针
    // 只能落在屏幕一角（或越界被 clamp），UTM 默认 1024x768 就是这样。
    let (width, height) = crate::display::gop_size().unwrap_or((1280, 800));
    let width = width.max(1) as i32;
    let height = height.max(1) as i32;

    let buttons = report[0] & 0x07;
    let raw_x = ((report[2] as i32) << 8) | report[1] as i32;
    let raw_y = ((report[4] as i32) << 8) | report[3] as i32;
    let x = (raw_x * width) / 32768;
    let y = (raw_y * height) / 32768;
    // 第一次报文没有「上一次位置」：直接对齐到当前位置，只产生按键变化，
    // 避免从假定的种子点(640,400)跳一下。
    if LAST_X.load(Ordering::Relaxed) < 0 {
        LAST_X.store(x, Ordering::Relaxed);
        LAST_Y.store(y, Ordering::Relaxed);
        if buttons == 0 {
            return;
        }
    }
    let mut dx = x - LAST_X.load(Ordering::Relaxed);
    let mut dy = y - LAST_Y.load(Ordering::Relaxed);
    LAST_X.store(x, Ordering::Relaxed);
    LAST_Y.store(y, Ordering::Relaxed);
    if dx == 0 && dy == 0 && buttons == 0 {
        return;
    }
    // PS/2 报文每轴只有一个有符号字节(-127..127)：一次性 clamp 会把超出
    // 127 像素的跳变永久丢掉(上一次位置已存成终点)，指针就停在半路。
    // 这里把整段位移拆成多段报文发完，队列深度足够容纳一次大跳变。
    loop {
        let step_x = dx.clamp(-127, 127);
        let step_y = dy.clamp(-127, 127);
        crate::interrupts::push_mouse_byte(0x08 | buttons as u8);
        crate::interrupts::push_mouse_byte(step_x as i8 as u8);
        crate::interrupts::push_mouse_byte((-(step_y as i16)) as i8 as u8);
        dx -= step_x;
        dy -= step_y;
        if dx == 0 && dy == 0 {
            break;
        }
    }
}

fn handle_mouse_report(report: &[u8]) {
    if report.len() < 3 {
        return;
    }
    let buttons = report[0] & 0x07;
    let dx = report[1] as i8;
    let dy = report[2] as i8;
    crate::interrupts::push_mouse_byte(0x08 | buttons);
    crate::interrupts::push_mouse_byte(dx as u8);
    crate::interrupts::push_mouse_byte((-(dy as i16)) as i8 as u8);
}

// ---------------------------------------------------------------------------
// Global controller
// ---------------------------------------------------------------------------

// SAFETY: the controller is only ever accessed from the kernel's single
// main thread; raw MMIO/DMA pointers are not shared across CPUs.
unsafe impl Send for XhciController {}

pub static XHCI_CONTROLLER: Once<Mutex<Option<XhciController>>> = Once::new();

fn pci_read32(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | (offset as u32 & 0xfc);
    unsafe {
        crate::arch::outl(0xcf8, address);
        crate::arch::inl(0xcfc)
    }
}

fn pci_write32(bus: u8, device: u8, function: u8, offset: u8, value: u32) {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | (offset as u32 & 0xfc);
    unsafe {
        crate::arch::outl(0xcf8, address);
        crate::arch::outl(0xcfc, value);
    }
}

/// Ask the firmware to stop emulating USB keyboard/mouse through SMI.
///
/// PCI config offset 0x68 is the USB Legacy Support register on USB host
/// controllers. Bit 15 (SMI enable at 16-bit offset 0x68) routes HID traffic
/// into firmware SMM, which makes the OS driver see nothing. Bit 13
/// (OS-owned) is set by the OS to request ownership; bit 14 (BIOS-owned)
/// stays set while the firmware still owns the controller. With
/// PS2Controller disabled (UTM) or on real firmware, this hand-off is the
/// difference between working and dead input.
fn take_usb_legacy_ownership(bus: u8, device: u8, function: u8) {
    let mut value = pci_read32(bus, device, function, 0x68);
    if value & 0xffff == 0xffff {
        return;
    }
    // Clear SMI enable (bit 15) and any legacy emulation enables (bits 0-7),
    // then claim OS ownership (bit 13).
    value &= !(1 << 15);
    value &= !0xff;
    value |= 1 << 13;
    pci_write32(bus, device, function, 0x68, value);
    // Wait for the firmware to release the controller (BIOS-owned clears).
    for _ in 0..1_000_000u32 {
        let current = pci_read32(bus, device, function, 0x68);
        if current & (1 << 14) == 0 {
            crate::serial::write_str("XHCI: USB legacy ownership taken\n");
            return;
        }
        core::hint::spin_loop();
    }
    crate::serial::write_str("XHCI: USB legacy ownership timeout\n");
}

fn find_xhci_controllers() -> Vec<u64> {
    let mut controllers: Vec<u64> = Vec::new();
    for bus in 0..=255u8 {
        for device in 0..32u8 {
            for function in 0..8u8 {
                let id = pci_read32(bus, device, function, 0x00);
                if id == 0xffff_ffff {
                    continue;
                }
                let class = pci_read32(bus, device, function, 0x08);
                let base_class = (class >> 24) & 0xff;
                let subclass = (class >> 16) & 0xff;
                let prog_if = (class >> 8) & 0xff;
                if base_class != 0x0c || subclass != 0x03 || prog_if != 0x30 {
                    continue;
                }
                let bar0 = pci_read32(bus, device, function, 0x10);
                if bar0 & 1 != 0 {
                    continue;
                }
                let mut base = (bar0 & !0xf) as u64;
                if (bar0 >> 1) & 0x3 == 0x2 {
                    let bar1 = pci_read32(bus, device, function, 0x14);
                    base |= (bar1 as u64) << 32;
                }
                if base == 0 {
                    continue;
                }
                let command = pci_read32(bus, device, function, 0x04);
                pci_write32(bus, device, function, 0x04, command | 0x2 | 0x4);
                take_usb_legacy_ownership(bus, device, function);
                // 一台机器上可能同时存在多个 xHCI 控制器（UTM/q35 就有 -usb 的
                // qemu-xhci 加一个 nec-usb-xhci）。键盘鼠标挂在哪个控制器上
                // 并不固定，只认第一个控制器就会在另一个控制器上永远收不到输入。
                if !controllers.contains(&base) {
                    controllers.push(base);
                }
            }
        }
    }
    controllers
}

/// xHCI BAR0 的窗口大小（xHCI 规范固定 64 KiB）。
const XHCI_BAR_WINDOW: u64 = 0x1_0000;

/// 把一段物理 MMIO 地址以 4 KiB 粒度映射到 physmap 窗口（virt = offset + phys）。
///
/// bootloader 的物理内存映射只覆盖 memory map 列出的区域，PCI 的 64 位 MMIO
/// 窗口（例如 xHCI 的 BAR 在 0x800000400）不在里面，碰上去就是缺页。这里用
/// DMA arena（本身就是 physmap 可达的 RAM）当页表存储，逐级补齐 PML4/PDPT/PD/PT。
pub fn map_mmio_range(bar_phys: u64, size: u64) -> Result<(), &'static str> {
    let offset = PHYSMAP_OFFSET.load(Ordering::Acquire);
    if offset == 0 {
        return Err("physmap not configured");
    }
    let start = bar_phys & !0xfff;
    let end = (bar_phys + size + 0xfff) & !0xfff;
    let mut phys = start;
    while phys < end {
        map_one_page(offset, phys)?;
        phys += 0x1000;
    }
    // 重写 CR3 刷新 TLB，否则旧的非存在项可能被缓存。
    let (frame, flags) = x86_64::registers::control::Cr3::read();
    unsafe { x86_64::registers::control::Cr3::write(frame, flags) };
    Ok(())
}

fn map_one_page(offset: u64, phys: u64) -> Result<(), &'static str> {
    let virt = offset + phys;
    let i4 = ((virt >> 39) & 0x1ff) as usize;
    let i3 = ((virt >> 30) & 0x1ff) as usize;
    let i2 = ((virt >> 21) & 0x1ff) as usize;
    let i1 = ((virt >> 12) & 0x1ff) as usize;

    let (p4_frame, _) = x86_64::registers::control::Cr3::read();
    let p3 = next_table(offset, p4_frame.start_address().as_u64(), i4, 4)?;
    let p2 = next_table(offset, p3, i3, 3)?;
    let p1 = next_table(offset, p2, i2, 2)?;

    let table = (offset + p1) as *mut u64;
    // PRESENT | WRITABLE | WRITE_THROUGH | NO_CACHE：MMIO 不能走缓存。
    unsafe { core::ptr::write_volatile(table.add(i1), phys | 0x1 | 0x2 | 0x8 | 0x10) };
    Ok(())
}

/// 取下一级页表物理地址；不存在就分配一页并挂上。
///
/// 如果这一级挂的是大页（P3 的 1 GiB、P2 的 2 MiB），先把大页拆成 512 个
/// 更小的页再继续向下走。bootloader 的物理内存映射用的是大页，而 xHCI 的
/// 64 位 MMIO BAR 落在 4 GiB 以上的空洞里；4 GiB 内存的机器上这个 BAR
/// 正好落在 1 GiB 大页覆盖的范围内，不拆页就只能报错，结果整个 USB 栈
/// 初始化失败、键盘鼠标全部没反应。
fn next_table(
    offset: u64,
    table_phys: u64,
    index: usize,
    level: u8,
) -> Result<u64, &'static str> {
    let table = (offset + table_phys) as *mut u64;
    let entry = unsafe { core::ptr::read_volatile(table.add(index)) };
    if entry & 0x1 != 0 {
        if entry & (1 << 7) != 0 {
            return split_huge_page(offset, table, index, entry, level);
        }
        return Ok(entry & 0x000f_ffff_ffff_f000);
    }
    let (new_phys, _new_virt) = dma_alloc(0x1000, 0x1000).ok_or("no DMA for page table")?;
    unsafe { core::ptr::write_volatile(table.add(index), new_phys | 0x1 | 0x2) };
    Ok(new_phys)
}

/// 把一个大页（P3 = 1 GiB，P2 = 2 MiB）拆成 512 个下一级页表项，
/// 并让父项的指向新表。拆分后属性（可写/全局/NX）保持不变。
fn split_huge_page(
    offset: u64,
    table: *mut u64,
    index: usize,
    entry: u64,
    level: u8,
) -> Result<u64, &'static str> {
    if level != 3 && level != 2 {
        return Err("unexpected huge page level");
    }
    let (new_phys, _new_virt) = dma_alloc(0x1000, 0x1000).ok_or("no DMA for page table")?;
    let child = (offset + new_phys) as *mut u64;
    let base = entry & 0x000f_ffff_ffff_f000;
    let step: u64 = if level == 3 { 1 << 30 } else { 1 << 21 };
    // 低 12 位属性照抄；bit7 在大页项里是 PS，在页表指针项里必须为 0。
    let flags = entry & 0xfff & !(1u64 << 7);
    let nx = entry & (1u64 << 63);
    for slot in 0..512usize {
        let address = base + (slot as u64) * step;
        unsafe { core::ptr::write_volatile(child.add(slot), address | flags | nx) };
    }
    unsafe { core::ptr::write_volatile(table.add(index), new_phys | flags) };
    Ok(new_phys)
}

fn ep0_packet_size(speed: u8) -> u16 {
    match speed {
        2 => 8,
        1 => 8,
        3 => 64,
        _ if speed >= 4 => 512,
        _ => 64,
    }
}

pub fn init(regions: &[bootloader_api::info::MemoryRegion]) -> Result<(), &'static str> {
    let offset = crate::storage::physical_memory_offset();
    if offset == 0 {
        return Err("physical memory offset unavailable");
    }
    init_memory(offset, regions);

    let bars = find_xhci_controllers();
    if bars.is_empty() {
        return Err("no XHCI controller found");
    }
    // 每个 xHCI 控制器都枚举一遍，优先选真正接出 HID 设备的那个。
    let mut fallback: Option<XhciController> = None;
    for bar in bars {
        // 64 位 BAR 可能落在物理内存映射没覆盖的 MMIO 空洞里（例如 0x800000400）。
        // bootloader 只映射 memory map 里的区域，直接解引用就是 #PF，所以先自己建页表项。
        if !regions.iter().any(|region| bar >= region.start && bar < region.end) {
            crate::serial::write_str("XHCI: mapping MMIO BAR ");
            crate::serial::write_u64(bar);
            crate::serial::write_str("
");
            if let Err(error) = map_mmio_range(bar, XHCI_BAR_WINDOW) {
                crate::serial::write_str("XHCI: MMIO BAR map failed: ");
                crate::serial::write_str(error);
                crate::serial::write_str("
");
                continue;
            }
            crate::serial::write_str("XHCI: MMIO BAR mapped
");
        }
        let controller = match probe_controller(bar) {
            Ok(controller) => controller,
            Err(error) => {
                crate::serial::write_str("XHCI: controller init failed: ");
                crate::serial::write_str(error);
                crate::serial::write_str("
");
                continue;
            }
        };
        let found = controller.devices.iter().filter(|device| device.ready).count();
        let seen = controller.devices.len();
        crate::serial::write_str("XHCI: ");
        crate::serial::write_u64(found as u64);
        crate::serial::write_str(" HID device(s) ready (");
        crate::serial::write_u64(seen as u64);
        crate::serial::write_str(" port(s) answered)
");
        if found > 0 {
            XHCI_CONTROLLER.call_once(|| Mutex::new(Some(controller)));
            return Ok(());
        }
        if fallback.is_none() {
            fallback = Some(controller);
        }
    }
    match fallback {
        Some(controller) => {
            XHCI_CONTROLLER.call_once(|| Mutex::new(Some(controller)));
            Ok(())
        }
        None => Err("no usable XHCI controller"),
    }
}

/// 初始化一个控制器并枚举它所有已连接的端口。
fn probe_controller(bar: u64) -> Result<XhciController, &'static str> {
    let mut controller = XhciController::new(bar)?;
    controller.reset()?;
    controller.power_ports();

    let ports = controller.max_ports;
    crate::serial::write_str("XHCI: ports=");
    crate::serial::write_u64(ports as u64);
    crate::serial::write_str("
");
    for port in 1..=ports {
        let sc = controller.read_port(port);
        crate::serial::write_str("XHCI: port ");
        crate::serial::write_u64(port as u64);
        crate::serial::write_str(" sc=0x");
        crate::serial::write_u64(sc as u64);
        crate::serial::write_str("
");
        if sc & PORT_CCS == 0 {
            continue;
        }
        let speed = match controller.reset_port(port) {
            Ok(speed) => speed,
            Err(error) => {
                crate::serial::write_str("XHCI: reset failed: ");
                crate::serial::write_str(error);
                crate::serial::write_str("
");
                continue;
            }
        };
        crate::serial::write_str("XHCI: port speed=");
        crate::serial::write_u64(speed as u64);
        crate::serial::write_str("
");
        if let Err(error) = controller.probe_device(port, speed) {
            crate::serial::write_str("XHCI: probe failed: ");
            crate::serial::write_str(error);
            crate::serial::write_str("
");
        }
    }
    Ok(controller)
}

impl XhciController {
    fn probe_device(&mut self, port: u32, speed: u8) -> Result<(), &'static str> {
        let slot = self.enable_slot()?;

        let (ep0_phys, ep0_virt) = dma_alloc(RING_TRBS * 16, 64).ok_or("no DMA for EP0")?;
        let (int_phys, int_virt) = dma_alloc(RING_TRBS * 16, 64).ok_or("no DMA for IN ring")?;
        let (report_phys, report_virt) = dma_alloc(64, 64).ok_or("no DMA for report")?;

        let max_packet = ep0_packet_size(speed);
        let mut ep0_ring = Ring::new(ep0_phys, ep0_virt as *mut Trb);
        ep0_ring.reset();
        let mut int_ring = Ring::new(int_phys, int_virt as *mut Trb);
        int_ring.reset();
        self.devices.push(HidDevice {
            slot,
            port,
            speed,
            ep0_ring,
            int_ring,
            dci: 0,
            max_packet,
            protocol: 0,
            report_phys,
            report: report_virt,
            report_len: 8,
            prev_keys: [0; 6],
            prev_mods: 0,
            pending_len: 0,
            ready: false,
            errors: 0,
        });

        self.address_device(slot, port, speed, max_packet, ep0_phys)?;


        // The device may still answer only at address 0 right after Address
        // Device. Try the descriptor first; if it stalls, issue SET_ADDRESS.
        let mut device_desc = [0u8; 18];
        let got = match self.get_descriptor(slot, DESC_DEVICE, 0, 0, &mut device_desc) {
            Ok(n) => n,
            Err(_) => {
                self.set_address(slot, slot)?;
                self.get_descriptor(slot, DESC_DEVICE, 0, 0, &mut device_desc)?
            }
        };
        if got < 8 {
            return Err("short device descriptor");
        }
        let packet = device_desc[7];
        let descriptor_packet_size = if speed >= 4 && packet == 9 {
            512
        } else {
            packet as u16
        };
        if descriptor_packet_size != 0 && descriptor_packet_size != max_packet {
            self.address_device(slot, port, speed, descriptor_packet_size, ep0_phys)?;
            let position = self.devices.iter().position(|d| d.slot == slot).unwrap();
            self.devices[position].max_packet = descriptor_packet_size;
        }

        let mut config = [0u8; 256];
        let got = self.get_descriptor(slot, DESC_CONFIG, 0, 0, &mut config)?;
        if got < 9 {
            return Err("short configuration descriptor");
        }
        if config[1] != DESC_CONFIG || config[0] < 9 || config[5] == 0 {
            return Err("invalid configuration descriptor");
        }
        let total_config_length = u16::from_le_bytes([config[2], config[3]]) as usize;
        if total_config_length < config[0] as usize || total_config_length > got {
            return Err("configuration descriptor is incomplete");
        }
        let configuration_value = config[5];

        crate::serial::write_str("XHCI: cfg len=");
        crate::serial::write_u64(got as u64);
        crate::serial::write_str(" head=");
        for i in 0..core::cmp::min(got, 18) {
            crate::serial::write_u64(config[i] as u64);
            crate::serial::write_str(",");
        }
        crate::serial::write_str("\n");

        let mut offset = 0usize;
        let mut hid_found: Option<(u8, u8, u8, u16, u8)> = None;
        while offset + 2 <= got {
            let length = config[offset] as usize;
            let kind = config[offset + 1];
            if length == 0 || offset + length > got {
                break;
            }
            if kind == DESC_INTERFACE && length >= 9 {
                let iface = config[offset + 2];
                let class = config[offset + 5];
                let subclass = config[offset + 6];
                let protocol = config[offset + 7];
                crate::serial::write_str("XHCI: iface");
                crate::serial::write_u64(iface as u64);
                crate::serial::write_str(" class=");
                crate::serial::write_u64(class as u64);
                crate::serial::write_str(" sub=");
                crate::serial::write_u64(subclass as u64);
                crate::serial::write_str(" proto=");
                crate::serial::write_u64(protocol as u64);
                crate::serial::write_str("\n");
                if class == CLASS_HID {
                    // 接口描述符后面通常先跟一个 HID 描述符（0x21），再是端点，
                    // 所以不能只看紧邻的那一条，要往前扫到下一个接口为止。
                    let mut cursor = offset + length;
                    let mut endpoint: Option<(u8, u16, u8)> = None;
                    while cursor + 7 <= got {
                        let item_len = config[cursor] as usize;
                        if item_len == 0 || config[cursor + 1] == DESC_INTERFACE {
                            break;
                        }
                        if config[cursor + 1] == DESC_ENDPOINT {
                            let address = config[cursor + 2];
                            if address & 0x80 != 0 && config[cursor + 3] & 0x03 == 0x03 {
                                endpoint = Some((
                                    address,
                                    u16::from_le_bytes([config[cursor + 4], config[cursor + 5]]),
                                    config[cursor + 6],
                                ));
                            }
                            break;
                        }
                        cursor += item_len;
                    }
                    if let Some((ep_addr, mps, interval)) = endpoint {
                        if protocol == HID_BOOT_KEYBOARD || protocol == HID_BOOT_MOUSE {
                            hid_found = Some((iface, protocol, ep_addr, mps, interval));
                        } else if hid_found.is_none() {
                            // 非 boot 协议的 HID（例如 usb-tablet）：按绝对坐标鼠标处理
                            hid_found = Some((iface, 0, ep_addr, mps, interval));
                        }
                    }
                }
            }
            offset += length;
        }

        // 大容量存储（BOT）：class 8 接口，带一对 bulk IN/OUT 端点。
        let mut msc_found: Option<(u8, u8, u8, u16, u16)> = None;
        let mut index = 0usize;
        while index + 2 <= got {
            let length = config[index] as usize;
            if length < 2 || index + length > got {
                break;
            }
            if config[index + 1] == DESC_INTERFACE
                && length >= 9
                && config[index + 5] == CLASS_MASS_STORAGE
                && config[index + 6] == 0x06
                && config[index + 7] == 0x50
            {
                let interface = config[index + 2];
                let mut ep_out: Option<(u8, u16)> = None;
                let mut ep_in: Option<(u8, u16)> = None;
                let mut cursor = index + length;
                while cursor + 2 <= got {
                    let endpoint_length = config[cursor] as usize;
                    if endpoint_length < 2 || cursor + endpoint_length > got {
                        break;
                    }
                    if config[cursor + 1] == DESC_INTERFACE {
                        break;
                    }
                    if config[cursor + 1] == DESC_ENDPOINT && endpoint_length >= 7 {
                        let address = config[cursor + 2];
                        let packet =
                            u16::from_le_bytes([config[cursor + 4], config[cursor + 5]]);
                        if config[cursor + 3] & 0x03 == 0x02 {
                            if address & 0x80 != 0 {
                                ep_in = Some((address, packet));
                            } else {
                                ep_out = Some((address, packet));
                            }
                        }
                    }
                    cursor += endpoint_length;
                }
                if let (Some(out_ep), Some(in_ep)) = (ep_out, ep_in) {
                    msc_found = Some((interface, out_ep.0, in_ep.0, out_ep.1, in_ep.1));
                    break;
                }
            }
            index += length;
        }

        if let Some((interface, out_address, in_address, out_packet, in_packet)) = msc_found {
            self.set_configuration(slot, configuration_value)?;
            let out_dci = (out_address & 0x0f) * 2;
            let in_dci = (in_address & 0x0f) * 2 + 1;
            let (in_phys, in_virt) = dma_alloc(RING_TRBS * 16, 64).ok_or("no DMA for bulk IN ring")?;
            let (out_phys, out_virt) = dma_alloc(RING_TRBS * 16, 64).ok_or("no DMA for bulk OUT ring")?;
            let (dma_phys, dma_virt) = dma_alloc(MSC_BULK_DMA_LEN, 4096).ok_or("no DMA for MSC buffer")?;
            let mut in_ring = Ring::new(in_phys, in_virt as *mut Trb);
            in_ring.reset();
            let mut out_ring = Ring::new(out_phys, out_virt as *mut Trb);
            out_ring.reset();
            self.configure_bulk(slot, in_dci, in_packet, EP_BULK_IN, in_phys, speed, port)?;
            self.configure_bulk(slot, out_dci, out_packet, EP_BULK_OUT, out_phys, speed, port)?;
            self.msc.push(MscDevice {
                slot,
                interface,
                in_dci,
                out_dci,
                in_ring,
                out_ring,
                dma_phys,
                dma_virt,
                dma_len: MSC_BULK_DMA_LEN,
            });
            crate::serial::write_str("XHCI: USB MSC on port ");
            crate::serial::write_u64(port as u64);
            crate::serial::write_str("
");
            return Ok(());
        }

        let (interface, protocol, ep_addr, mps, interval) =
            hid_found.ok_or("no HID boot interface")?;

        self.set_configuration(slot, configuration_value)?;
        let _ = self.set_idle(slot, interface);
        if protocol == HID_BOOT_KEYBOARD || protocol == HID_BOOT_MOUSE {
            let _ = self.set_boot_protocol(slot, interface);
        }

        let dci = (ep_addr & 0x0f) * 2 + if ep_addr & 0x80 != 0 { 1 } else { 0 };
        self.configure_interrupt_in(slot, dci, mps, interval, int_phys, speed, port)?;

        {
            let position = self.devices.iter().position(|d| d.slot == slot).unwrap();
            let device = &mut self.devices[position];
            device.dci = dci;
            device.protocol = protocol;
            device.report_len = if protocol == HID_BOOT_MOUSE { 3 } else { 8 };
            device.ready = true;
        }

        let index = self.devices.iter().position(|d| d.slot == slot).unwrap();
        self.arm_interrupt(index);

        crate::serial::write_str("XHCI: HID ");
        crate::serial::write_str(if protocol == HID_BOOT_KEYBOARD { "keyboard" } else { "mouse" });
        crate::serial::write_str(" on port ");
        crate::serial::write_u64(port as u64);
        crate::serial::write_str("
");
        Ok(())
    }
}

fn handle_transfer_event(controller: &mut XhciController, event: Trb) {
    let slot = event.slot_id();
    let endpoint = event.endpoint_id();
    let code = event.completion_code();
    let Some(index) = controller
        .devices
        .iter()
        .position(|device| device.slot == slot && device.dci == endpoint)
    else {
        return;
    };

    let queued = controller.devices[index].pending_len;
    let actual = queued.saturating_sub(event.residual() as usize);
    let ok = code == CC_SUCCESS || code == CC_SHORT_PACKET;
    if ok && actual > 0 {
        let protocol = controller.devices[index].protocol;
        let report = controller.devices[index].report;
        let mut buffer = [0u8; 16];
        let take = actual.min(buffer.len());
        unsafe {
            core::ptr::copy_nonoverlapping(report, buffer.as_mut_ptr(), take);
        }
        if protocol == HID_BOOT_KEYBOARD {
            handle_keyboard_report(&mut controller.devices[index], &buffer[..take]);
        } else if protocol == 0 {
            handle_absolute_report(&buffer[..take]);
        } else {
            handle_mouse_report(&buffer[..take]);
        }
    } else if !ok {
        controller.devices[index].errors = controller.devices[index].errors.saturating_add(1);
        if controller.devices[index].errors <= 3 {
            crate::serial::write_str("xhci: transfer error code ");
            crate::serial::write_hex_byte(code as u8);
            crate::serial::write_str("; endpoint re-armed\n");
        }
    }
    controller.arm_interrupt(index);
}

/// Drain the event ring and turn HID reports into PS/2-style input events.
pub fn poll() {
    let Some(mutex) = XHCI_CONTROLLER.get() else {
        return;
    };
    let mut guard = mutex.lock();
    let Some(controller) = guard.as_mut() else {
        return;
    };

    let mut budget = 64;
    while budget > 0 {
        budget -= 1;
        let Some(event) = controller.next_event() else {
            break;
        };
        if event.trb_type() == EV_TRANSFER {
            handle_transfer_event(controller, event);
        }
    }
}

pub fn is_ready() -> bool {
    XHCI_CONTROLLER.get().is_some()
}

pub fn usb_hid_init() -> Result<(), &'static str> {
    if !is_ready() {
        return Err("XHCI controller not initialised");
    }
    Ok(())
}

pub fn hid_devices_count() -> usize {
    let Some(mutex) = XHCI_CONTROLLER.get() else {
        return 0;
    };
    let guard = mutex.lock();
    guard.as_ref().map(|c| c.devices.len()).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// USB 大容量存储：bulk 端点传输
// ---------------------------------------------------------------------------

/// 已枚举到的第一个 USB MSC 设备，返回 `(slot, in_dci, out_dci, interface)`。
pub fn msc_device() -> Option<(u8, u8, u8, u8)> {
    let mutex = XHCI_CONTROLLER.get()?;
    let guard = mutex.lock();
    let controller = guard.as_ref()?;
    controller
        .msc
        .first()
        .map(|device| (device.slot, device.in_dci, device.out_dci, device.interface))
}

fn bulk_transfer(
    controller: &mut XhciController,
    slot: u8,
    dci: u8,
    length: usize,
    dir_in: bool,
) -> Result<usize, &'static str> {
    let position = controller
        .msc
        .iter()
        .position(|device| device.slot == slot)
        .ok_or("unknown MSC slot")?;
    let dma_phys = controller.msc[position].dma_phys;
    let dma_len = controller.msc[position].dma_len;
    let expected = if dir_in {
        controller.msc[position].in_dci
    } else {
        controller.msc[position].out_dci
    };
    if dci != expected {
        return Err("MSC endpoint mismatch");
    }
    if length > dma_len {
        return Err("MSC transfer too large");
    }

    let placeholder = Ring {
        phys: 0,
        virt: core::ptr::null_mut(),
        enqueue: 0,
        cycle: true,
    };
    let mut ring = if dir_in {
        core::mem::replace(&mut controller.msc[position].in_ring, placeholder)
    } else {
        core::mem::replace(&mut controller.msc[position].out_ring, placeholder)
    };
    ring.push(Trb::new(
        dma_phys,
        length as u32,
        (TRB_NORMAL << 10) | (1 << 5) | (1 << 2),
    ));
    if dir_in {
        controller.msc[position].in_ring = ring;
    } else {
        controller.msc[position].out_ring = ring;
    }

    controller.ring_doorbell(slot as u32, dci as u32);
    let event = controller
        .wait_transfer_event(slot, dci, 400_000)
        .ok_or("bulk transfer timed out")?;
    let code = event.completion_code();
    if code != CC_SUCCESS && code != CC_SHORT_PACKET {
        crate::serial::write_str("XHCI: bulk cc=");
        crate::serial::write_u64(code as u64);
        crate::serial::write_str("\n");
        return Err("bulk transfer failed");
    }
    let residual = event.residual() as usize;
    Ok(length.saturating_sub(residual))
}

/// 向 bulk OUT 端点发送一整块数据。
pub fn msc_bulk_out(slot: u8, dci: u8, data: &[u8]) -> Result<(), &'static str> {
    let mutex = XHCI_CONTROLLER
        .get()
        .ok_or("XHCI controller not initialised")?;
    let mut guard = mutex.lock();
    let controller = guard
        .as_mut()
        .ok_or("XHCI controller not initialised")?;
    let position = controller
        .msc
        .iter()
        .position(|device| device.slot == slot)
        .ok_or("unknown MSC slot")?;
    if data.len() > controller.msc[position].dma_len {
        return Err("MSC transfer too large");
    }
    let dma = controller.msc[position].dma_virt;
    unsafe {
        core::ptr::copy_nonoverlapping(data.as_ptr(), dma, data.len());
    }
    let written = bulk_transfer(controller, slot, dci, data.len(), false)?;
    if written != data.len() {
        return Err("short bulk OUT transfer");
    }
    Ok(())
}

/// 从 bulk IN 端点读取数据，返回实际读到的字节数。
pub fn msc_bulk_in(slot: u8, dci: u8, output: &mut [u8]) -> Result<usize, &'static str> {
    let mutex = XHCI_CONTROLLER
        .get()
        .ok_or("XHCI controller not initialised")?;
    let mut guard = mutex.lock();
    let controller = guard
        .as_mut()
        .ok_or("XHCI controller not initialised")?;
    let position = controller
        .msc
        .iter()
        .position(|device| device.slot == slot)
        .ok_or("unknown MSC slot")?;
    if output.len() > controller.msc[position].dma_len {
        return Err("MSC transfer too large");
    }
    let dma = controller.msc[position].dma_virt;
    let read = bulk_transfer(controller, slot, dci, output.len(), true)?;
    unsafe {
        core::ptr::copy_nonoverlapping(dma, output.as_mut_ptr(), read);
    }
    Ok(read)
}

/// ClearFeature(ENDPOINT_HALT)，BOT reset recovery 需要。
pub fn msc_clear_halt(slot: u8, dci: u8) -> Result<(), &'static str> {
    if slot == 0 || dci == 0 || dci > 31 {
        return Err("invalid MSC endpoint");
    }
    let mutex = XHCI_CONTROLLER
        .get()
        .ok_or("XHCI controller not initialised")?;
    let mut guard = mutex.lock();
    let controller = guard
        .as_mut()
        .ok_or("XHCI controller not initialised")?;
    let position = controller
        .msc
        .iter()
        .position(|device| device.slot == slot)
        .ok_or("unknown MSC slot")?;
    if dci != controller.msc[position].in_dci && dci != controller.msc[position].out_dci {
        return Err("MSC endpoint mismatch");
    }
    let endpoint = (dci / 2) | if dci % 2 == 1 { 0x80 } else { 0 };
    controller.control_transfer(
        slot,
        0x02,
        0x01,
        0,
        endpoint as u16,
        None,
    )?;

    let context_phys = *controller
        .dev_ctx
        .get((slot - 1) as usize)
        .ok_or("unknown xHCI slot")?;
    let output_context = phys_to_virt(context_phys) as *const u32;
    let endpoint_context = SLOT_CTX_DWORDS + (dci as usize - 1) * EP_CTX_DWORDS;
    let endpoint_state = unsafe { core::ptr::read_volatile(output_context.add(endpoint_context)) & 0x7 };
    match endpoint_state {
        1 => {
            controller.command(Trb::new(
                0,
                0,
                (TRB_STOP_ENDPOINT << 10) | ((dci as u32) << 16) | ((slot as u32) << 24),
            ))?;
        }
        2 => {
            controller.command(Trb::new(
                0,
                0,
                (TRB_RESET_ENDPOINT << 10) | ((dci as u32) << 16) | ((slot as u32) << 24),
            ))?;
        }
        3 => {}
        _ => return Err("MSC endpoint is not recoverable"),
    }

    let (ring_phys, cycle) = {
        let device = &mut controller.msc[position];
        let ring = if dci == device.in_dci {
            &mut device.in_ring
        } else {
            &mut device.out_ring
        };
        ring.reset();
        (ring.phys, ring.cycle)
    };
    controller.command(Trb::new(
        ring_phys | u64::from(cycle),
        0,
        (TRB_SET_TR_DEQUEUE_POINTER << 10) | ((dci as u32) << 16) | ((slot as u32) << 24),
    ))?;
    Ok(())
}

/// Issue the USB Mass Storage Class Bulk-Only Transport reset request.
pub fn msc_bot_reset(slot: u8, interface: u8) -> Result<(), &'static str> {
    if slot == 0 {
        return Err("invalid MSC slot");
    }
    let mutex = XHCI_CONTROLLER
        .get()
        .ok_or("XHCI controller not initialised")?;
    let mut guard = mutex.lock();
    let controller = guard
        .as_mut()
        .ok_or("XHCI controller not initialised")?;
    let device = controller
        .msc
        .iter()
        .find(|device| device.slot == slot)
        .ok_or("unknown MSC slot")?;
    if device.interface != interface {
        return Err("MSC interface mismatch");
    }
    controller.control_transfer(slot, 0x21, 0xff, 0, interface as u16, None)?;
    Ok(())
}
