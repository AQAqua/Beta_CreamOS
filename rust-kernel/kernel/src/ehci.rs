// EHCI (USB 2.0) host controller driver.
//
// EHCI only drives high-speed (480 Mbps) devices directly. Full-/low-speed
// devices (boot keyboards/mice) are normally routed to companion UHCI/OHCI
// controllers. This driver:
//   * enumerates every EHCI controller (PCI class 0x0c/0x03/0x20),
//   * initialises the schedule (frame list + async + periodic),
//   * hands full-/low-speed root ports to the companion controller (Port Owner)
//     so the UHCI driver can drive the keyboard/mouse,
//   * enumerates high-speed HID boot devices and feeds reports into the same
//     scancode/mouse queues the xHCI and PS/2 paths use.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use crate::sync::Mutex;
use spin::Once;

// ---- PCI / capability registers ----
const CAP_CAPLENGTH: usize = 0x00;
const CAP_HCSPARAMS: usize = 0x04;
const CAP_HCCPARAMS: usize = 0x08;

// ---- Operational registers (offset from BAR0 + caplength) ----
const OP_USBCMD: usize = 0x00;
const OP_USBSTS: usize = 0x04;
const OP_USBINTR: usize = 0x08;
const OP_FRINDEX: usize = 0x0c;
const OP_CTRLDSSEGMENT: usize = 0x10;
const OP_PERIODICLISTBASE: usize = 0x14;
const OP_ASYNCLISTADDR: usize = 0x18;
const OP_CONFIGFLAG: usize = 0x40;
const OP_PORTSC: usize = 0x44;

// USBCMD bits
const CMD_RUN: u32 = 1 << 0;
const CMD_HCRESET: u32 = 1 << 1;
const CMD_PSE: u32 = 1 << 4; // periodic schedule enable
const CMD_ASE: u32 = 1 << 5; // async schedule enable

// USBSTS bits
const STS_HALT: u32 = 1 << 12;

// PORTSC bits
const PORT_CCS: u32 = 1 << 0;   // current connect status
const PORT_PED: u32 = 1 << 2;   // port enabled
const PORT_SUSPEND: u32 = 1 << 7;
const PORT_RESET: u32 = 1 << 8;
const PORT_POWER: u32 = 1 << 12;
const PORT_OWNER: u32 = 1 << 13; // hand off to companion controller
const PORT_SPEED_MASK: u32 = 3 << 26;
const PORT_SPEED_HIGH: u32 = 2 << 26;

// qTD token bits
const QTD_ACTIVE: u32 = 1 << 7;
const QTD_HALTED: u32 = 1 << 6;
const QTD_BABBLE: u32 = 1 << 4;
const QTD_BUFFER: u32 = 1 << 5;
const QTD_XACT: u32 = 1 << 3;
const QTD_IOC: u32 = 1 << 15;
const QTD_TOGGLE: u32 = 1 << 31;

// PID values
const PID_OUT: u32 = 0;
const PID_IN: u32 = 1;
const PID_SETUP: u32 = 2;

// Link pointer type bits
const LINK_TERMINATE: u32 = 1 << 0;
const LINK_TYPE_QHD: u32 = 1 << 1;

// USB request constants
const REQ_DIR_IN: u8 = 0x80;
const REQ_TYPE_STANDARD: u8 = 0x00;
const REQ_TYPE_CLASS: u8 = 0x20;
const REQ_RECIP_DEVICE: u8 = 0x00;
const REQ_RECIP_INTERFACE: u8 = 0x01;
const REQ_GET_DESCRIPTOR: u8 = 0x06;
const REQ_SET_ADDRESS: u8 = 0x05;
const REQ_SET_CONFIGURATION: u8 = 0x09;
const REQ_SET_IDLE: u8 = 0x0a;
const REQ_SET_PROTOCOL: u8 = 0x0b;

const DESC_DEVICE: u8 = 1;
const DESC_CONFIG: u8 = 2;
const DESC_INTERFACE: u8 = 4;
const CLASS_HID: u8 = 3;
const BOOT_KEYBOARD: u8 = 1;
const BOOT_MOUSE: u8 = 2;

const FRAME_LIST_ENTRIES: usize = 1024;
const MAX_QHD: usize = 16;
const MAX_QTD: usize = 96;

// Queue Element Transfer Descriptor (32 bytes, 32-byte aligned).
#[repr(C, align(32))]
#[derive(Clone, Copy)]
struct Qtd {
    next: u32,
    alternate: u32,
    token: u32,
    buffer: [u32; 5],
}

// Queue Head (64 bytes, 32-byte aligned). Overlay qTD occupies words 4..11.
#[repr(C, align(32))]
struct Qhd {
    next: u32,        // horizontal link pointer
    ep_char: u32,     // endpoint characteristics
    ep_caps: u32,     // endpoint capabilities
    current_qtd: u32, // current qTD pointer
    overlay: Qtd,     // transfer overlay
}

#[inline]
fn link(phys: u32, typ: u32, terminate: bool) -> u32 {
    (phys & !0x1f) | typ | if terminate { LINK_TERMINATE } else { 0 }
}

#[inline]
fn mmio_read32(base: *mut u8, off: usize) -> u32 {
    unsafe { core::ptr::read_volatile(base.add(off) as *const u32) }
}
#[inline]
fn mmio_write32(base: *mut u8, off: usize, val: u32) {
    unsafe { core::ptr::write_volatile(base.add(off) as *mut u32, val) }
}

fn pci_read32(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
    let addr = 0x8000_0000u32 | ((bus as u32) << 16) | ((dev as u32) << 11)
        | ((func as u32) << 8) | (off as u32 & 0xfc);
    unsafe { crate::arch::outl(0xcf8, addr); crate::arch::inl(0xcfc) }
}
fn pci_write32(bus: u8, dev: u8, func: u8, off: u8, val: u32) {
    let addr = 0x8000_0000u32 | ((bus as u32) << 16) | ((dev as u32) << 11)
        | ((func as u32) << 8) | (off as u32 & 0xfc);
    unsafe { crate::arch::outl(0xcf8, addr); crate::arch::outl(0xcfc, val) }
}

// ---- Controller state ----
struct EhciController {
    mmio: *mut u8,
    op: usize,            // operational register base offset = caplength
    num_ports: u8,
    frame_list: *mut u32,
    frame_list_phys: u32,
    qhd: *mut Qhd,
    qhd_phys: u32,
    qtd: *mut Qtd,
    qtd_phys: u32,
    qhd_used: usize,
    qtd_used: usize,
    setup_phys: u32,
    setup: *mut u8,
    data_phys: u32,
    data: *mut u8,
    devices: Vec<EhciDevice>,
}
unsafe impl Send for EhciController {}

struct EhciDevice {
    addr: u8,
    protocol: u8,
    int_qhd: usize,
    int_qtd: usize,
    report_phys: u32,
    report: *mut u8,
    prev_keys: [u8; 6],
    prev_mods: u8,
}

static CONTROLLER: Once<Mutex<Option<EhciController>>> = Once::new();
static READY: AtomicU64 = AtomicU64::new(0);

/// Ask the firmware to stop emulating USB keyboard/mouse through SMI.
///
/// PCI config offset 0x68 is the USB Legacy Support register. Bit 15 (SMI
/// enable) routes HID traffic into firmware SMM, so the OS driver sees
/// nothing. Bit 13 is OS-owned, bit 14 stays set while firmware owns the
/// controller.
fn take_usb_legacy_ownership(bus: u8, dev: u8, func: u8) {
    let mut value = pci_read32(bus, dev, func, 0x68);
    if value & 0xffff == 0xffff {
        return;
    }
    value &= !(1 << 15);
    value &= !0xff;
    value |= 1 << 13;
    pci_write32(bus, dev, func, 0x68, value);
    for _ in 0..1_000_000u32 {
        if pci_read32(bus, dev, func, 0x68) & (1 << 14) == 0 {
            crate::serial::write_str("EHCI: USB legacy ownership taken\n");
            return;
        }
        core::hint::spin_loop();
    }
    crate::serial::write_str("EHCI: USB legacy ownership timeout\n");
}

fn find_ehci_controllers() -> Vec<(u8, u8, u8, u64)> {
    let mut out = Vec::new();
    for bus in 0..=255u8 {
        for dev in 0..32u8 {
            for func in 0..8u8 {
                let vid = pci_read32(bus, dev, func, 0x00);
                if vid == 0xffff_ffff || vid == 0 { continue; }
                let cc = pci_read32(bus, dev, func, 0x08);
                let class = (cc >> 24) & 0xff;
                let subclass = (cc >> 16) & 0xff;
                let progif = (cc >> 8) & 0xff;
                if class != 0x0c || subclass != 0x03 || progif != 0x20 { continue; }
                let bar0 = pci_read32(bus, dev, func, 0x10);
                if bar0 & 1 != 0 { continue; } // must be MMIO
                let base = (bar0 & !0xf) as u64;
                if base == 0 { continue; }
                // Enable bus master + memory space.
                let cmd = pci_read32(bus, dev, func, 0x04);
                pci_write32(bus, dev, func, 0x04, cmd | 0x2 | 0x4);
                take_usb_legacy_ownership(bus, dev, func);
                serial_line("EHCI: found controller");
                out.push((bus, dev, func, base));
            }
        }
    }
    out
}

#[inline]
fn serial_line(s: &str) { crate::serial::write_str(s); crate::serial::write_str("\n"); }

fn dma(size: usize, align: usize) -> Option<(u32, *mut u8)> {
    let (phys, virt) = crate::xhci::dma_alloc(size, align)?;
    Some((phys as u32, virt))
}

impl EhciController {
    fn alloc_qhd(&mut self) -> Option<usize> {
        if self.qhd_used >= MAX_QHD { return None; }
        let i = self.qhd_used; self.qhd_used += 1; Some(i)
    }
    fn alloc_qtd(&mut self) -> Option<usize> {
        if self.qtd_used >= MAX_QTD { return None; }
        let i = self.qtd_used; self.qtd_used += 1; Some(i)
    }

    fn reset(&mut self) -> Result<(), &'static str> {
        let cmd = mmio_read32(self.mmio, self.op + OP_USBCMD);
        mmio_write32(self.mmio, self.op + OP_USBCMD, cmd & !CMD_RUN);
        let mut halted = false;
        for _ in 0..1_000_000 {
            if mmio_read32(self.mmio, self.op + OP_USBSTS) & STS_HALT != 0 {
                halted = true;
                break;
            }
            unsafe { crate::arch::io_delay() };
        }
        if !halted {
            crate::serial::write_str("EHCI: halt timeout cmd=");
            serial_hex32(mmio_read32(self.mmio, self.op + OP_USBCMD));
            crate::serial::write_str(" sts=");
            serial_hex32(mmio_read32(self.mmio, self.op + OP_USBSTS));
            serial_line("");
            return Err("EHCI halt timed out");
        }

        mmio_write32(self.mmio, self.op + OP_USBCMD, CMD_HCRESET);
        for _ in 0..1_000_000 {
            if mmio_read32(self.mmio, self.op + OP_USBCMD) & CMD_HCRESET == 0 {
                return Ok(());
            }
            unsafe { crate::arch::io_delay() };
        }
        Err("EHCI reset timed out")
    }
}

// ---- Control transfer via the async schedule (single control QHD at index 0) ----
fn wait_qtd(q: *mut Qtd) -> bool {
    for _ in 0..2_000_000u32 {
        let st = unsafe { core::ptr::read_volatile(&(*q).token) };
        if st & QTD_ACTIVE == 0 {
            let err = st & (QTD_HALTED | QTD_BABBLE | QTD_BUFFER | QTD_XACT);
            return err == 0;
        }
        core::hint::spin_loop();
    }
    false
}

fn control_transfer(
    c: &mut EhciController,
    addr: u8,
    speed: u32,
    setup_phys: u32,
    data_phys: u32,
    data_len: usize,
    data_pid: u32,
) -> bool {
    let qhd = unsafe { &mut *c.qhd.add(0) };
    let s = unsafe { c.qtd.add(0) };
    let d = unsafe { c.qtd.add(1) };
    let st = unsafe { c.qtd.add(2) };
    let max_pkt = if speed == 2 { 64 } else { 8 };

    // Endpoint characteristics: addr, ep0, speed, DTC=1, head=1, max packet.
    qhd.ep_char = (addr as u32 & 0x7f)
        | ((speed & 0x3) << 12)
        | (1 << 14) // data toggle control: use qTD toggle
        | (1 << 15) // head of async list
        | ((max_pkt as u32 & 0x7ff) << 16);
    qhd.ep_caps = 0;
    qhd.next = link(c.qhd_phys, LINK_TYPE_QHD, false); // circular to self
    qhd.current_qtd = c.qtd_phys; // overlay is word 4; we chain external qTDs

    unsafe {
        // Setup stage.
        (*s).next = link(c.qtd_phys + 32, 0, false);
        (*s).alternate = LINK_TERMINATE;
        (*s).token = (PID_SETUP << 8) | (8 << 16) | QTD_ACTIVE | (3 << 10);
        (*s).buffer = [setup_phys, 0, 0, 0, 0];
        // Data stage.
        (*d).next = link(c.qtd_phys + 64, 0, false);
        (*d).alternate = LINK_TERMINATE;
        (*d).token = (data_pid << 8) | ((data_len as u32 & 0x7fff) << 16)
            | QTD_ACTIVE | (3 << 10) | QTD_TOGGLE;
        (*d).buffer = [if data_len > 0 { data_phys } else { 0 }, 0, 0, 0, 0];
        // Status stage (opposite direction, toggle=1, IOC).
        let status_pid = if data_pid == PID_IN { PID_OUT } else { PID_IN };
        (*st).next = LINK_TERMINATE;
        (*st).alternate = LINK_TERMINATE;
        (*st).token = (status_pid << 8) | QTD_ACTIVE | (3 << 10)
            | QTD_TOGGLE | QTD_IOC;
        (*st).buffer = [0; 5];
        // Point the QHD overlay at the setup qTD.
        qhd.overlay = *s;
    }

    let ok_s = wait_qtd(s);
    let ok_d = if data_len > 0 { wait_qtd(d) } else { true };
    let ok_st = wait_qtd(st);
    ok_s && ok_d && ok_st
}

fn reset_port(c: &mut EhciController, port: usize) -> Option<u32> {
    let off = c.op + OP_PORTSC + port * 4;
    let st = mmio_read32(c.mmio, off);
    if st & PORT_CCS == 0 { return None; } // nothing connected
    // Ensure power.
    if st & PORT_POWER == 0 {
        mmio_write32(c.mmio, off, st | PORT_POWER);
        for _ in 0..100_000 { core::hint::spin_loop(); }
    }
    // Reset the port.
    let st = mmio_read32(c.mmio, off);
    mmio_write32(c.mmio, off, (st & !PORT_RESET) | PORT_RESET);
    for _ in 0..500_000 { core::hint::spin_loop(); }
    // Bounded wait: never spin forever if the controller never clears
    // PORT_RESET (some firmwares leave it set). Bail out and report the port
    // as unusable instead of hanging the boot path.
    let mut cleared = false;
    for _ in 0..2_000_000u32 {
        if mmio_read32(c.mmio, off) & PORT_RESET == 0 { cleared = true; break; }
        core::hint::spin_loop();
    }
    if !cleared { return None; }
    let st = mmio_read32(c.mmio, off);
    if st & PORT_PED == 0 { return None; }
    Some(st & PORT_SPEED_MASK)
}

fn enumerate(c: &mut EhciController, addr: u8, speed: u32) -> Option<u8> {
    // GET_DEVICE_DESCRIPTOR (8 bytes) to learn max packet size.
    unsafe {
        let p = c.setup;
        core::ptr::write_bytes(p, 0, 8);
        *p = REQ_DIR_IN | REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
        *p.add(1) = REQ_GET_DESCRIPTOR;
        *p.add(3) = DESC_DEVICE;
        *p.add(6) = 8;
    }
    if !control_transfer(c, 0, speed, c.setup_phys, c.data_phys, 8, PID_IN) {
        serial_line("EHCI enum: GETDEV8 fail"); return None;
    }
    let max_packet = unsafe { *c.data.add(7) as usize };
    if max_packet == 0 { return None; }

    // SET_ADDRESS.
    unsafe {
        let p = c.setup;
        core::ptr::write_bytes(p, 0, 8);
        *p = REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
        *p.add(1) = REQ_SET_ADDRESS;
        *p.add(2) = addr;
    }
    if !control_transfer(c, 0, speed, c.setup_phys, 0, 0, PID_OUT) {
        serial_line("EHCI enum: SETADDR fail"); return None;
    }
    for _ in 0..200_000u32 { core::hint::spin_loop(); }

    // GET_CONFIG_DESCRIPTOR (9 bytes) for total length.
    unsafe {
        let p = c.setup;
        core::ptr::write_bytes(p, 0, 8);
        *p = REQ_DIR_IN | REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
        *p.add(1) = REQ_GET_DESCRIPTOR;
        *p.add(3) = DESC_CONFIG;
        *p.add(6) = 9;
    }
    if !control_transfer(c, addr, speed, c.setup_phys, c.data_phys, 9, PID_IN) {
        serial_line("EHCI enum: GETCFG9 fail"); return None;
    }
    let total = unsafe {
        let p = c.data;
        ((*p.add(3) as usize) << 8) | (*p.add(2) as usize)
    };
    if total < 9 { return None; }

    // Full configuration descriptor to locate the HID boot interface.
    let full = total.min(128);
    unsafe {
        let p = c.setup;
        core::ptr::write_bytes(p, 0, 8);
        *p = REQ_DIR_IN | REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
        *p.add(1) = REQ_GET_DESCRIPTOR;
        *p.add(3) = DESC_CONFIG;
        *p.add(6) = full as u8;
    }
    if !control_transfer(c, addr, speed, c.setup_phys, c.data_phys, full, PID_IN) {
        serial_line("EHCI enum: GETCFGfull fail"); return None;
    }
    let mut protocol = 0u8;
    let mut hid_seen = false;
    unsafe {
        let p = c.data;
        let mut i = 0usize;
        while i + 9 <= full {
            let len = *p.add(i) as usize;
            let dtype = *p.add(i + 1);
            if len == 0 { break; }
            if dtype == DESC_INTERFACE && i + 9 <= full {
                let class = *p.add(i + 5);
                let sub = *p.add(i + 6);
                let proto = *p.add(i + 8);
                // Boot HID keeps its protocol; other HID interfaces (usb-tablet)
                // are non-boot and use protocol 0 = absolute pointer.
                if class == CLASS_HID {
                    hid_seen = true;
                    protocol = proto;
                    if proto == BOOT_KEYBOARD || proto == BOOT_MOUSE {
                        break;
                    }
                }
            }
            i += len;
        }
    }
    if !hid_seen { return None; }

    // SET_CONFIGURATION.
    unsafe {
        let p = c.setup;
        core::ptr::write_bytes(p, 0, 8);
        *p = REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
        *p.add(1) = REQ_SET_CONFIGURATION;
        *p.add(2) = 1;
    }
    if !control_transfer(c, addr, speed, c.setup_phys, 0, 0, PID_OUT) { return None; }

    // HID SET_IDLE; SET_PROTOCOL(boot) only for boot devices.
    unsafe {
        let p = c.setup;
        core::ptr::write_bytes(p, 0, 8);
        *p = REQ_TYPE_CLASS | REQ_RECIP_INTERFACE;
        *p.add(1) = REQ_SET_IDLE;
    }
    let _ = control_transfer(c, addr, speed, c.setup_phys, 0, 0, PID_OUT);
    if protocol == BOOT_KEYBOARD || protocol == BOOT_MOUSE {
        unsafe {
            let p = c.setup;
            core::ptr::write_bytes(p, 0, 8);
            *p = REQ_TYPE_CLASS | REQ_RECIP_INTERFACE;
            *p.add(1) = REQ_SET_PROTOCOL;
            *p.add(2) = 1;
        }
        let _ = control_transfer(c, addr, speed, c.setup_phys, 0, 0, PID_OUT);
    }
    Some(protocol)
}

// ---- Interrupt IN transfer for a boot HID device (periodic schedule) ----
fn arm_interrupt(c: &mut EhciController, dev: &mut EhciDevice) {
    let qhd_idx = match c.alloc_qhd() { Some(i) => i, None => return };
    let qtd_idx = match c.alloc_qtd() { Some(i) => i, None => return };
    let report_len = if dev.protocol == BOOT_KEYBOARD {
        8
    } else if dev.protocol == 0 {
        5 // absolute pointer: buttons, x lo/hi, y lo/hi
    } else {
        3
    };
    let qhd = unsafe { &mut *c.qhd.add(qhd_idx) };
    let qtd = unsafe { &mut *c.qtd.add(qtd_idx) };

    // Endpoint characteristics: addr, ep1 IN, speed high, DTC=1, max packet.
    qhd.ep_char = (dev.addr as u32 & 0x7f)
        | (1 << 8)  // endpoint 1
        | (2 << 12) // high speed
        | (1 << 14) // data toggle control
        | ((report_len as u32 & 0x7ff) << 16);
    // Endpoint capabilities: smask = every microframe slot 0.
    qhd.ep_caps = 1; // interrupt schedule mask
    qhd.next = LINK_TERMINATE; // not part of async list
    qhd.current_qtd = c.qtd_phys + (qtd_idx * 32) as u32;

    unsafe {
        (*qtd).next = LINK_TERMINATE;
        (*qtd).alternate = LINK_TERMINATE;
        (*qtd).token = (PID_IN << 8) | ((report_len as u32 & 0x7fff) << 16)
            | QTD_ACTIVE | (3 << 10) | QTD_IOC;
        (*qtd).buffer = [dev.report_phys, 0, 0, 0, 0];
        qhd.overlay = *qtd;
        // Link into a periodic frame (spread devices across frames).
        let frame = 1 + (dev.addr as usize % 8);
        core::ptr::write_volatile(
            c.frame_list.add(frame),
            link(c.qhd_phys + (qhd_idx * 64) as u32, LINK_TYPE_QHD, false),
        );
    }
    dev.int_qhd = qhd_idx;
    dev.int_qtd = qtd_idx;
}

// ---- Public API ----
// ---------------------------------------------------------------------------
// PORTSC / USBSTS / USBINTR diagnostics + interrupt-free polling fallback
// ---------------------------------------------------------------------------

// PORTSC change bits (write 1 to clear).
const PORT_CSC: u32 = 1 << 1; // connect status change
const PORT_PEC: u32 = 1 << 3; // port enable/disable change
const PORT_OCC: u32 = 1 << 5; // over-current change
const PORT_SPEED_LOW: u32 = 1 << 26;

// USBSTS bits
const STS_USBINT: u32 = 1 << 0;
const STS_USBERRINT: u32 = 1 << 1;
const STS_PCD: u32 = 1 << 2; // port change detect

// USBINTR bits
const INTR_USB: u32 = 1 << 0;
const INTR_USBERR: u32 = 1 << 1;
const INTR_PCD: u32 = 1 << 2;

fn hex_nibble(v: u8) -> u8 {
    if v < 10 { b'0' + v } else { b'a' + v - 10 }
}

fn serial_hex32(v: u32) {
    let mut buf = [0u8; 10];
    buf[0] = b'0';
    buf[1] = b'x';
    let mut i = 0usize;
    while i < 8 {
        buf[2 + i] = hex_nibble(((v >> (28 - i * 4)) & 0xf) as u8);
        i += 1;
    }
    crate::serial::write_bytes(&buf);
}

fn serial_bool(label: &str, on: bool) {
    crate::serial::write_str(label);
    crate::serial::write_str(if on { "1" } else { "0" });
}

fn speed_name(sc: u32) -> &'static str {
    match sc & PORT_SPEED_MASK {
        PORT_SPEED_HIGH => "high",
        PORT_SPEED_LOW => "low",
        _ => "full",
    }
}

/// Print the raw PORTSC of every root port plus the decoded bits that decide
/// whether a keyboard can ever be driven from this controller at all.
fn dump_ports(c: &EhciController, tag: &str) {
    serial_line(tag);
    let mut port = 0usize;
    while port < c.num_ports as usize {
        let off = c.op + OP_PORTSC + port * 4;
        let sc = mmio_read32(c.mmio, off);
        crate::serial::write_str("EHCI port ");
        crate::serial::write_u64((port + 1) as u64);
        crate::serial::write_str(" PORTSC=");
        serial_hex32(sc);
        serial_bool(" CCS=", sc & PORT_CCS != 0);
        serial_bool(" PED=", sc & PORT_PED != 0);
        serial_bool(" CSC=", sc & PORT_CSC != 0);
        serial_bool(" PP=", sc & PORT_POWER != 0);
        serial_bool(" OWNER=", sc & PORT_OWNER != 0);
        crate::serial::write_str(" SPD=");
        serial_line(speed_name(sc));
        port += 1;
    }
}

/// Report whether hardware interrupts are actually armed on this controller.
/// This driver is polling-only, so USBINTR is expected to read back as 0 and no
/// ISR is mounted for the EHCI PCI interrupt line.
fn check_interrupts(c: &EhciController) {
    let int_en = mmio_read32(c.mmio, c.op + OP_USBINTR);
    let sts = mmio_read32(c.mmio, c.op + OP_USBSTS);
    crate::serial::write_str("EHCI USBINTR=");
    serial_hex32(int_en);
    serial_bool(" USB_IE=", int_en & INTR_USB != 0);
    serial_bool(" USBERR_IE=", int_en & INTR_USBERR != 0);
    serial_bool(" PCD_IE=", int_en & INTR_PCD != 0);
    crate::serial::write_str("\n");
    crate::serial::write_str("EHCI USBSTS=");
    serial_hex32(sts);
    serial_bool(" USBINT=", sts & STS_USBINT != 0);
    serial_bool(" USBERRINT=", sts & STS_USBERRINT != 0);
    serial_bool(" PCD=", sts & STS_PCD != 0);
    crate::serial::write_str("\n");
    serial_line("EHCI ISR: not mounted (polling-only); interrupts stay off on purpose");
}

/// Interrupt-free fallback: poll USBSTS for a port change, then read PORTSC,
/// clear the change bits and re-enumerate whatever appeared.
fn handle_port_changes(c: &mut EhciController) {
    let sts = mmio_read32(c.mmio, c.op + OP_USBSTS);
    if sts & STS_PCD == 0 {
        return;
    }
    // USBSTS status bits are RW1C.
    mmio_write32(c.mmio, c.op + OP_USBSTS, STS_PCD);
    serial_line("EHCI: USBSTS.PCD set -> polling ports");
    let mut port = 0usize;
    while port < c.num_ports as usize {
        let off = c.op + OP_PORTSC + port * 4;
        let sc = mmio_read32(c.mmio, off);
        let changed = sc & (PORT_CSC | PORT_PEC | PORT_OCC);
        if changed != 0 {
            crate::serial::write_str("EHCI: port ");
            crate::serial::write_u64((port + 1) as u64);
            crate::serial::write_str(" change=");
            serial_hex32(changed);
            crate::serial::write_str(" PORTSC=");
            serial_hex32(sc);
            crate::serial::write_str("\n");
            mmio_write32(c.mmio, off, sc | changed); // RW1C clear
            if sc & PORT_CCS != 0 {
                attach_port(c, port);
            } else if sc & PORT_OWNER != 0 {
                serial_line("EHCI: port is now routed to companion");
            } else {
                serial_line("EHCI: device removed");
            }
        }
        port += 1;
    }
}

/// Reset one port, and if a high-speed HID device sits on it, enumerate the
/// device, fetch its HID boot descriptor and arm its interrupt endpoint.
/// Full-/low-speed ports cannot be driven by EHCI: they are handed to the
/// companion controller via PORT_OWNER.
fn attach_port(c: &mut EhciController, port: usize) {
    let off = c.op + OP_PORTSC + port * 4;
    let initial = mmio_read32(c.mmio, off);
    if initial & PORT_CCS == 0 {
        return;
    }
    if initial & PORT_SPEED_MASK != PORT_SPEED_HIGH {
        mmio_write32(c.mmio, off, initial | PORT_OWNER);
        serial_line("EHCI: full/low-speed port handed to companion");
        return;
    }

    let Some(speed) = reset_port(c, port) else {
        serial_line("EHCI: port reset failed");
        return;
    };
    if speed != PORT_SPEED_HIGH {
        let sc = mmio_read32(c.mmio, off);
        mmio_write32(c.mmio, off, sc | PORT_OWNER);
        serial_line("EHCI: full/low-speed port handed to companion");
        return;
    }
    let addr = (c.devices.len() as u8).wrapping_add(1);
    let Some(protocol) = enumerate(c, addr, 2) else {
        serial_line("EHCI: HID enumerate failed");
        return;
    };
    let (report_phys, report) = match dma(8, 8) {
        Some(v) => v,
        None => return,
    };
    let mut dev = EhciDevice {
        addr,
        protocol,
        int_qhd: 0,
        int_qtd: 0,
        report_phys,
        report,
        prev_keys: [0; 6],
        prev_mods: 0,
    };
    arm_interrupt(c, &mut dev);
    serial_line("EHCI: HID device ready");
    c.devices.push(dev);
}

/// Dump every root port's PORTSC on demand (lock + forward).
pub fn dump_ports_now(tag: &str) {
    let Some(lock) = CONTROLLER.get() else { return; };
    let guard = lock.lock();
    if let Some(c) = guard.as_ref() {
        dump_ports(c, tag);
    }
}
pub fn init() -> Result<(), &'static str> {
    let controllers = find_ehci_controllers();
    if controllers.is_empty() { return Err("no EHCI controller found"); }

    // Allocate shared DMA structures from the xHCI arena.
    let (fl_phys, fl_virt) = dma(FRAME_LIST_ENTRIES * 4, 4096).ok_or("EHCI: no DMA frame list")?;
    let (qhd_phys, qhd_virt) = dma(MAX_QHD * 64, 32).ok_or("EHCI: no DMA QHD")?;
    let (qtd_phys, qtd_virt) = dma(MAX_QTD * 32, 32).ok_or("EHCI: no DMA qTD")?;
    let (setup_phys, setup_virt) = dma(8, 8).ok_or("EHCI: no DMA setup")?;
    let (data_phys, data_virt) = dma(256, 8).ok_or("EHCI: no DMA data")?;

    let frame_list = fl_virt as *mut u32;
    let qhd = qhd_virt as *mut Qhd;
    let qtd = qtd_virt as *mut Qtd;
    unsafe {
        for i in 0..FRAME_LIST_ENTRIES {
            core::ptr::write_volatile(frame_list.add(i), LINK_TERMINATE);
        }
        core::ptr::write_bytes(qhd, 0, MAX_QHD * 64);
        core::ptr::write_bytes(qtd, 0, MAX_QTD * 32);
    }

    let mut controller = EhciController {
        mmio: core::ptr::null_mut(),
        op: 0, num_ports: 0,
        frame_list, frame_list_phys: fl_phys,
        qhd, qhd_phys, qtd, qtd_phys,
        qhd_used: 0, qtd_used: 0,
        setup_phys, setup: setup_virt,
        data_phys, data: data_virt,
        devices: Vec::new(),
    };

    let mut initialised = false;
    for (_bus, _dev, _func, bar) in controllers {
        if crate::xhci::map_mmio_range(bar, 0x1000).is_err() {
            serial_line("EHCI: MMIO map failed"); continue;
        }
        let mmio = crate::xhci::phys_to_virt(bar);
        let caplen = unsafe { core::ptr::read_volatile(mmio as *const u8) as usize };
        let hcsparams = mmio_read32(mmio, CAP_HCSPARAMS);
        let num_ports = (hcsparams & 0xf) as u8;
        controller.mmio = mmio;
        controller.op = caplen;
        controller.num_ports = num_ports;

        if let Err(error) = controller.reset() {
            crate::serial::write_str("EHCI: reset failed: ");
            crate::serial::write_str(error);
            serial_line("");
            continue;
        }
        // Disable interrupts (polling driver), clear segment, set schedule bases.
        mmio_write32(mmio, caplen + OP_USBINTR, 0);
        mmio_write32(mmio, caplen + OP_CTRLDSSEGMENT, 0);
        mmio_write32(mmio, caplen + OP_PERIODICLISTBASE, fl_phys);
        mmio_write32(mmio, caplen + OP_ASYNCLISTADDR, qhd_phys);
        // Route all ports to EHCI.
        mmio_write32(mmio, caplen + OP_CONFIGFLAG, 1);
        // Start async + periodic schedules.
        mmio_write32(mmio, caplen + OP_USBCMD, CMD_RUN | CMD_ASE | CMD_PSE);
        for _ in 0..100_000 { core::hint::spin_loop(); }

        serial_line("EHCI: controller running");
        check_interrupts(&controller);
        dump_ports(&controller, "EHCI: port dump before enumeration");
        initialised = true;
        break; // one controller is enough for HID
    }
    if !initialised { return Err("EHCI: controller init failed"); }

// Enumerate ports.
    //
    // EHCI can only drive high-speed (480 Mbps) devices. A full-/low-speed
    // device sitting on a root port never sets PED, so asking for a reset and
    // waiting for PED would silently drop it. Per the EHCI spec such a port is
    // routed to the companion controller with the Port Owner bit, before any
    // reset is attempted here.
    let mut addr = 1u8;
    for port in 0..controller.num_ports as usize {
        let off = controller.op + OP_PORTSC + port * 4;
        let st0 = mmio_read32(controller.mmio, off);
        if st0 & PORT_CCS == 0 { continue; } // nothing plugged in

        // Ensure the port is powered before touching anything else.
        if st0 & PORT_POWER == 0 {
            mmio_write32(controller.mmio, off, st0 | PORT_POWER);
            for _ in 0..100_000 { core::hint::spin_loop(); }
        }
        let st0 = mmio_read32(controller.mmio, off);
        let speed = st0 & PORT_SPEED_MASK;

        if speed != PORT_SPEED_HIGH {
            // Full-/low-speed device: EHCI must not try to drive it. Hand the
            // port to the companion controller and let UHCI/OHCI enumerate it.
            mmio_write32(controller.mmio, off, st0 | PORT_OWNER);
            crate::serial::write_str("EHCI: port ");
            crate::serial::write_u64((port + 1) as u64);
            crate::serial::write_str(" PORTSC=");
            serial_hex32(st0);
            serial_line(" -> handed to companion (full/low speed)");
            continue;
        }

        let Some(_) = reset_port(&mut controller, port) else {
            crate::serial::write_str("EHCI: port ");
            crate::serial::write_u64((port + 1) as u64);
            serial_line(" reset failed (no PED)");
            continue;
        };
        let Some(protocol) = enumerate(&mut controller, addr, 2) else { continue; };
        let (report_phys, report) = match dma(8, 8) {
            Some(v) => v, None => continue,
        };
        let mut dev = EhciDevice {
            addr, protocol,
            int_qhd: 0, int_qtd: 0,
            report_phys, report,
            prev_keys: [0; 6], prev_mods: 0,
        };
        arm_interrupt(&mut controller, &mut dev);
        serial_line("EHCI: HID device ready");
        controller.devices.push(dev);
        addr = addr.wrapping_add(1);
    }
    dump_ports(&controller, "EHCI: port dump after enumeration");
    let count = controller.devices.len();
    CONTROLLER.call_once(|| Mutex::new(Some(controller)));
    READY.store(1, Ordering::Release);
    serial_line("EHCI: init done");
    let _ = count;
    Ok(())
}

pub fn poll() {
    if READY.load(Ordering::Acquire) == 0 { return; }
    let Some(lock) = CONTROLLER.get() else { return; };
    let mut guard = lock.lock();
    let Some(c) = guard.as_mut() else { return; };
    handle_port_changes(c);

    for i in 0..c.devices.len() {
        let qtd_idx = c.devices[i].int_qtd;
        let q = unsafe { c.qtd.add(qtd_idx) };
        let token = unsafe { core::ptr::read_volatile(&(*q).token) };
        if token & QTD_ACTIVE != 0 { continue; }
        let err = token & (QTD_HALTED | QTD_BABBLE | QTD_BUFFER | QTD_XACT);
        let protocol = c.devices[i].protocol;
        let report_len = if protocol == BOOT_KEYBOARD {
            8
        } else if protocol == 0 {
            5
        } else {
            3
        };
        if err == 0 {
            let mut buf = [0u8; 8];
            unsafe { core::ptr::copy_nonoverlapping(c.devices[i].report, buf.as_mut_ptr(), report_len); }
            if protocol == 0 {
                crate::xhci::handle_absolute_report(&buf[..report_len]);
            } else if protocol == BOOT_KEYBOARD {
                let mods = buf[0];
                let keys = [buf[2], buf[3], buf[4], buf[5], buf[6], buf[7]];
                let prev = c.devices[i].prev_keys;
                let prev_mods = c.devices[i].prev_mods;
                if mods != prev_mods {
                    crate::xhci::emit_key(0x2a, mods & 0x11 != 0); // LShift
                    crate::xhci::emit_key(0xe0, mods & 0x10 != 0); // LCtrl
                    crate::xhci::emit_key(0xe1, mods & 0x20 != 0); // LAlt
                    c.devices[i].prev_mods = mods;
                }
                for &k in keys.iter() {
                    if k == 0 { continue; }
                    if !prev.contains(&k) { crate::xhci::emit_key(k, true); crate::xhci::emit_key(k, false); }
                }
                c.devices[i].prev_keys = keys;
            } else {
                let buttons = buf[0] & 0x07;
                let dx = buf[1] as i8;
                let dy = buf[2] as i8;
                // PS/2-style 3-byte packet, same as the xHCI path.
                crate::interrupts::push_mouse_byte(0x08 | buttons);
                crate::interrupts::push_mouse_byte(dx as u8);
                crate::interrupts::push_mouse_byte((-(dy as i16)) as i8 as u8);
            }
        }
        // Re-arm the qTD.
        unsafe {
            (*q).token = (PID_IN << 8) | ((report_len as u32 & 0x7fff) << 16)
                | QTD_ACTIVE | (3 << 10) | QTD_IOC;
            let qhd = c.qhd.add(c.devices[i].int_qhd);
            (*qhd).overlay = *q;
        }
    }
}
