// UHCI (USB 1.1) host controller driver — keyboard/mouse input.
//
// UTM's default x86 USB configuration exposes an EHCI controller whose
// full-/low-speed ports are handed off to companion UHCI controllers. The
// keyboard and mouse are full-/low-speed devices, so they are actually driven
// by UHCI, not xHCI. This driver fills that gap: it enumerates boot-protocol
// HID devices on every UHCI controller and feeds reports into the same queues
// the xHCI/PS2 paths use.
//
// Bit definitions below follow the Intel UHCI spec and were cross-checked
// against QEMU's hw/usb/uhci-regs.h, which is the reference the emulated
// controller itself implements.
//
// Design notes:
//   * UHCI is I/O-port based (BAR4), so no MMIO page mapping is needed.
//   * Frame list, queue heads and transfer descriptors live in the DMA arena
//     set up by xhci::init_memory and are accessed through the physmap window.
//   * All structures use physical addresses in their link fields, as required
//     by the controller.
//   * Link pointer bits: bit0 = terminate, bit1 = points to a QH, bit2 = depth
//     first. A frame-list entry that references a queue head must therefore be
//     `qh_phys | 2`; `qh_phys | 1` would terminate the list instead.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::sync::Mutex;
use spin::Once;

// UHCI I/O register offsets (from BAR4 base).
const USBCMD: u16 = 0x00;
const USBSTS: u16 = 0x02;
const USBINTR: u16 = 0x04;
const FRNUM: u16 = 0x06;
const FRBASEADD: u16 = 0x08; // 32-bit: low word at 0x08, high word at 0x0a
const SOFMOD: u16 = 0x0c;
const PORTSC1: u16 = 0x10;

const CMD_RUN: u16 = 1 << 0; // RS
const CMD_HCRESET: u16 = 1 << 1;
const STS_HCHALTED: u16 = 1 << 5;

// PORTSC bits.
const PORT_CCS: u16 = 1 << 0; // current connect status (RO)
const PORT_CSC: u16 = 1 << 1; // connect status change (R/WC)
const PORT_PED: u16 = 1 << 2; // port enabled/disabled (RW)
const PORT_PEDC: u16 = 1 << 3; // port enable/disable change (R/WC)
const PORT_LSDA: u16 = 1 << 8; // low-speed device attached (RO)
const PORT_RESET: u16 = 1 << 9; // port reset (RW)

// Link pointer flag bits shared by frame list entries, QH links and TD links.
const LINK_TERMINATE: u32 = 1 << 0;
const LINK_QH: u32 = 1 << 1;

// PID values for UHCI TDs.
const PID_IN: u32 = 0x69;
const PID_OUT: u32 = 0xe1;
const PID_SETUP: u32 = 0x2d;

// TD status bits (bits 0..10 hold the actual transferred length).
const TD_TIMEOUT: u32 = 1 << 18; // CRC / time out error
const TD_BABBLE: u32 = 1 << 20;
const TD_DBUF: u32 = 1 << 21; // data buffer error
const TD_STALL: u32 = 1 << 22;
const TD_ACTIVE: u32 = 1 << 23;
const TD_IOC: u32 = 1 << 24;
const TD_LS: u32 = 1 << 26; // low-speed device
const TD_SPD: u32 = 1 << 29; // short packet detect

const TD_MAX_LEN: u32 = 0x7ff; // 11-bit max-length field, stored as len - 1

// USB request constants.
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
const MAX_QH: usize = 16;
const MAX_TD: usize = 96;

// ---------------------------------------------------------------------------
// Hardware structures (32-byte aligned, physical addresses in links)
// ---------------------------------------------------------------------------

/// Queue head: dword 0 is the horizontal link to the next QH, dword 1 is the
/// element link to the first transfer descriptor of this queue.
#[repr(C, align(32))]
struct Qh {
    head: u32,
    element: u32,
    _pad: [u32; 6],
}

#[repr(C, align(32))]
struct Td {
    link: u32,
    status: u32,
    token: u32,
    buffer: u32,
    _pad: [u32; 4],
}

impl Td {
    /// Build a TD token word: PID, device address, endpoint, data toggle and
    /// max length. The max-length field stores `len - 1`; a zero-length packet
    /// is encoded as 0x7ff so the controller computes a payload of 0 bytes.
    fn set_token(addr: u8, ep: u8, pid: u32, len: usize, toggle: bool) -> u32 {
        let max_len = if len == 0 {
            TD_MAX_LEN
        } else {
            ((len - 1) as u32) & TD_MAX_LEN
        };
        (pid & 0xff)
            | (((addr as u32) & 0x7f) << 8)
            | (((ep as u32) & 0xf) << 15)
            | ((toggle as u32) << 19)
            | (max_len << 21)
    }
}

// ---------------------------------------------------------------------------
// Controller state
// ---------------------------------------------------------------------------

struct UhciController {
    io: u16,
    frame_list_phys: u32,
    frame_list: *mut u32,
    qh_phys: [u32; MAX_QH],
    qh: *mut Qh,
    td_phys: [u32; MAX_TD],
    td: *mut Td,
    qh_used: usize,
    td_used: usize,
    low_speed: bool,
    devices: Vec<UhciDevice>,
}

unsafe impl Send for UhciController {}

struct UhciDevice {
    addr: u8,
    protocol: u8,
    low_speed: bool,
    int_qh: usize,
    int_td: usize,
    report_phys: u32,
    report: *mut u8,
    prev_keys: [u8; 6],
    prev_mods: u8,
}

static CONTROLLER: Once<Mutex<Option<UhciController>>> = Once::new();
static READY: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// I/O helpers
// ---------------------------------------------------------------------------

#[inline]
fn inw(port: u16) -> u16 {
    unsafe { crate::arch::inw(port) }
}
#[inline]
fn outw(port: u16, val: u16) {
    unsafe { crate::arch::outw(port, val) }
}

fn hex16(v: u16) {
    crate::serial::write_hex_byte((v >> 8) as u8);
    crate::serial::write_hex_byte(v as u8);
}

fn hex32(v: u32) {
    hex16((v >> 16) as u16);
    hex16(v as u16);
}

fn pci_read32(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
    let addr = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | (off as u32 & 0xfc);
    unsafe {
        crate::arch::outl(0xcf8, addr);
        crate::arch::inl(0xcfc)
    }
}

fn pci_write32(bus: u8, dev: u8, func: u8, off: u8, val: u32) {
    let addr = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | (off as u32 & 0xfc);
    unsafe {
        crate::arch::outl(0xcf8, addr);
        crate::arch::outl(0xcfc, val);
    }
}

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
            crate::serial::write_str("UHCI: USB legacy ownership taken\n");
            return;
        }
        core::hint::spin_loop();
    }
    crate::serial::write_str("UHCI: USB legacy ownership timeout\n");
}

fn find_uhci_controllers() -> Vec<u16> {
    let mut out = Vec::new();
    for bus in 0..=255u8 {
        for dev in 0..32u8 {
            for func in 0..8u8 {
                let id = pci_read32(bus, dev, func, 0x00);
                if id == 0xffff_ffff {
                    continue;
                }
                let class = pci_read32(bus, dev, func, 0x08);
                let base = (class >> 24) & 0xff;
                let sub = (class >> 16) & 0xff;
                let prog = (class >> 8) & 0xff;
                // 0c 03 00 = UHCI (0c 03 10 = OHCI, 0c 03 20 = EHCI,
                // 0c 03 30 = xHCI).
                if base != 0x0c || sub != 0x03 || prog != 0x00 {
                    continue;
                }
                let bar4 = pci_read32(bus, dev, func, 0x20);
                if bar4 & 1 == 0 {
                    continue; // must be I/O space
                }
                let io = (bar4 & !0x1f) as u16;
                if io == 0 {
                    continue;
                }
                let cmd = pci_read32(bus, dev, func, 0x04);
                pci_write32(bus, dev, func, 0x04, cmd | 0x1 | 0x4); // IO + bus master
                take_usb_legacy_ownership(bus, dev, func);
                crate::serial::write_str("UHCI: controller at io=");
                crate::serial::write_u64(io as u64);
                crate::serial::write_str(" id=");
                crate::serial::write_u64(id as u64);
                crate::serial::write_str("\n");
                if !out.contains(&io) {
                    out.push(io);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// DMA helpers (reuse xhci's arena)
// ---------------------------------------------------------------------------

fn dma(size: usize, align: usize) -> Option<(u32, *mut u8)> {
    let (phys, virt) = crate::xhci::dma_alloc(size, align)?;
    Some((phys as u32, virt))
}

// ---------------------------------------------------------------------------
// Low-level transfer helpers
// ---------------------------------------------------------------------------

/// Wait for a TD to leave the active state. Returns its final status word.
fn wait_td(td: *mut Td) -> u32 {
    for _ in 0..2_000_000u32 {
        let status = unsafe { core::ptr::read_volatile(&(*td).status) };
        if status & TD_ACTIVE == 0 {
            return status;
        }
        core::hint::spin_loop();
    }
    0xffff_ffff // timeout
}

/// True if the TD completed without a stall / timeout / babble / buffer error.
fn td_ok(status: u32) -> bool {
    status != 0xffff_ffff && (status & (TD_STALL | TD_TIMEOUT | TD_BABBLE | TD_DBUF)) == 0
}

/// Run a control transfer on endpoint 0 of `addr` (0 = default address).
fn control_transfer(
    c: &mut UhciController,
    addr: u8,
    setup_phys: u32,
    data_phys: u32,
    data_len: usize,
    data_pid: u32,
    toggle: bool,
) -> bool {
    let Some(qh_idx) = c.alloc_qh() else {
        return false;
    };
    let Some(setup_td) = c.alloc_td() else {
        return false;
    };
    let Some(data_td) = c.alloc_td() else {
        return false;
    };
    let Some(status_td) = c.alloc_td() else {
        return false;
    };

    let qh = unsafe { c.qh.add(qh_idx) };
    let s = unsafe { c.td.add(setup_td) };
    let d = unsafe { c.td.add(data_td) };
    let st = unsafe { c.td.add(status_td) };

    let ls = if c.low_speed { TD_LS } else { 0 };

    // TD chain: setup -> data -> status -> terminate. Links carry plain
    // physical addresses; the last one sets the terminate bit.
    unsafe {
        (*s).link = c.td_phys[data_td];
        (*s).status = TD_ACTIVE | ls;
        (*s).token = Td::set_token(addr, 0, PID_SETUP, 8, false);
        (*s).buffer = setup_phys;

        (*d).link = c.td_phys[status_td];
        (*d).status = TD_ACTIVE | ls;
        (*d).token = Td::set_token(addr, 0, data_pid, data_len, true);
        (*d).buffer = data_phys;

        (*st).link = LINK_TERMINATE;
        (*st).status = TD_ACTIVE | TD_IOC | ls;
        // Status stage runs in the opposite direction, DATA1.
        let status_pid = if data_pid == PID_IN { PID_OUT } else { PID_IN };
        (*st).token = Td::set_token(addr, 0, status_pid, 0, true);
        (*st).buffer = 0;

        (*qh).head = LINK_TERMINATE;
        (*qh).element = c.td_phys[setup_td];
    }

    // Put the QH into every frame so the next frame boundary (1 ms) services
    // it. Only frame 0 would mean waiting up to ~1 s per control transfer.
    let qh_link = c.qh_phys[qh_idx] | LINK_QH;
    c.set_all_frames(qh_link);

    let ok_s = wait_td(s);
    let ok_d = wait_td(d);
    let ok_st = wait_td(st);

    // Detach the control QH and restore the periodic schedule.
    c.rebuild_frames();

    c.qh_used -= 1;
    c.td_used -= 3;

    if !td_ok(ok_s) || !td_ok(ok_d) || !td_ok(ok_st) {
        crate::serial::write_str("UHCI ctl: setup=");
        hex32(ok_s);
        crate::serial::write_str(" data=");
        hex32(ok_d);
        crate::serial::write_str(" status=");
        hex32(ok_st);
        crate::serial::write_str("\n");
        return false;
    }
    true
}

impl UhciController {
    fn alloc_qh(&mut self) -> Option<usize> {
        if self.qh_used >= MAX_QH {
            return None;
        }
        let i = self.qh_used;
        self.qh_used += 1;
        Some(i)
    }

    fn alloc_td(&mut self) -> Option<usize> {
        if self.td_used >= MAX_TD {
            return None;
        }
        let i = self.td_used;
        self.td_used += 1;
        Some(i)
    }

    fn set_all_frames(&self, val: u32) {
        for i in 0..FRAME_LIST_ENTRIES {
            unsafe { core::ptr::write_volatile(self.frame_list.add(i), val) };
        }
    }

    /// Rebuild the periodic schedule: every frame entry points at the first
    /// interrupt QH, and each QH's horizontal link chains to the next one.
    fn rebuild_frames(&mut self) {
        if self.devices.is_empty() {
            self.set_all_frames(LINK_TERMINATE);
            return;
        }
        let first = self.qh_phys[self.devices[0].int_qh] | LINK_QH;
        self.set_all_frames(first);
        for i in 0..self.devices.len() {
            let next = if i + 1 < self.devices.len() {
                self.qh_phys[self.devices[i + 1].int_qh] | LINK_QH
            } else {
                LINK_TERMINATE
            };
            let qh = unsafe { self.qh.add(self.devices[i].int_qh) };
            unsafe { (*qh).head = next };
        }
    }

    fn reset(&mut self) {
        outw(self.io + USBCMD, CMD_HCRESET);
        for _ in 0..100_000 {
            core::hint::spin_loop();
        }
        outw(self.io + USBCMD, 0);
        for _ in 0..100_000 {
            core::hint::spin_loop();
        }
    }

    fn start(&mut self) {
        outw(self.io + USBINTR, 0); // polling mode, no interrupts
        // FRBASEADD is a 32-bit register: bits 0..11 are ignored, so the frame
        // list must be 4096-byte aligned. Write both halves.
        outw(self.io + FRBASEADD, (self.frame_list_phys & 0xf000) as u16);
        outw(
            self.io + FRBASEADD + 2,
            ((self.frame_list_phys >> 16) & 0xffff) as u16,
        );
        outw(self.io + FRNUM, 0);
        outw(self.io + SOFMOD, 0x40); // 64 * 1 ms frame period
        outw(self.io + USBCMD, CMD_RUN);
        for _ in 0..100_000 {
            core::hint::spin_loop();
        }
        let sts = inw(self.io + USBSTS);
        crate::serial::write_str("UHCI: started sts=");
        hex16(sts);
        crate::serial::write_str(if sts & STS_HCHALTED != 0 {
            " (halted)\n"
        } else {
            " (running)\n"
        });
    }

    /// Reset and enable one root port; records whether a low-speed device is
    /// attached. Returns true when a device is present.
    fn reset_port(&mut self, port: u16) -> bool {
        let mut st = inw(self.io + port);
        if st & PORT_CCS == 0 {
            return false;
        }
        crate::serial::write_str("UHCI rst port=");
        crate::serial::write_u64(port as u64);
        crate::serial::write_str(" st=");
        hex16(st);
        crate::serial::write_str("\n");

        // Clear the write-1-to-clear change bits before driving a reset.
        outw(self.io + port, PORT_CSC | PORT_PEDC);

        // Assert reset (bit 9). The controller resets the downstream device.
        outw(self.io + port, PORT_RESET);
        for _ in 0..200_000u32 {
            core::hint::spin_loop();
        }

        // De-assert reset and explicitly enable the port: a UHCI controller
        // will not route packets to a port whose enable bit is clear.
        outw(self.io + port, PORT_PED);
        for _ in 0..50_000u32 {
            core::hint::spin_loop();
        }

        st = inw(self.io + port);
        self.low_speed = st & PORT_LSDA != 0;
        crate::serial::write_str("UHCI rst done st=");
        hex16(st);
        crate::serial::write_str(if self.low_speed {
            " (low speed)\n"
        } else {
            " (full speed)\n"
        });
        st & PORT_CCS != 0 && st & PORT_PED != 0
    }

    /// Enumerate the device at `addr` and return its HID boot protocol
    /// (1 keyboard / 2 mouse), or 0 if it is not a boot HID device.
    fn enumerate(&mut self, addr: u8) -> Option<u8> {
        let (setup_phys, setup_virt) = match dma(8, 64) {
            Some(v) => v,
            None => return None,
        };
        let (data_phys, data_virt) = match dma(64, 64) {
            Some(v) => v,
            None => return None,
        };

        // GET_DESCRIPTOR(device, 8 bytes)
        unsafe {
            let p = setup_virt as *mut u8;
            core::ptr::write_bytes(p, 0, 8);
            *p = REQ_DIR_IN | REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
            *p.add(1) = REQ_GET_DESCRIPTOR;
            *p.add(3) = DESC_DEVICE;
            *p.add(6) = 8;
        }
        if !control_transfer(self, 0, setup_phys, data_phys, 8, PID_IN, false) {
            crate::serial::write_str("UHCI enum: GETDEV8 fail\n");
            return None;
        }
        let max_packet = unsafe { *data_virt.add(7) as usize };
        if max_packet == 0 {
            return None;
        }

        // SET_ADDRESS
        unsafe {
            let p = setup_virt as *mut u8;
            core::ptr::write_bytes(p, 0, 8);
            *p = REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
            *p.add(1) = REQ_SET_ADDRESS;
            *p.add(2) = addr;
        }
        if !control_transfer(self, 0, setup_phys, 0, 0, PID_OUT, false) {
            crate::serial::write_str("UHCI enum: SETADDR fail\n");
            return None;
        }
        for _ in 0..200_000u32 {
            core::hint::spin_loop();
        }

        // GET_DESCRIPTOR(configuration, 9 bytes)
        unsafe {
            let p = setup_virt as *mut u8;
            core::ptr::write_bytes(p, 0, 8);
            *p = REQ_DIR_IN | REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
            *p.add(1) = REQ_GET_DESCRIPTOR;
            *p.add(3) = DESC_CONFIG;
            *p.add(6) = 9;
        }
        if !control_transfer(self, addr, setup_phys, data_phys, 9, PID_IN, false) {
            crate::serial::write_str("UHCI enum: GETCFG9 fail\n");
            return None;
        }
        let total_len = unsafe {
            let p = data_virt;
            ((*p.add(3) as usize) << 8) | (*p.add(2) as usize)
        };
        if total_len < 9 {
            return None;
        }

        // GET_DESCRIPTOR(configuration, full) to locate the HID interface.
        let full = total_len.min(64);
        unsafe {
            let p = setup_virt as *mut u8;
            core::ptr::write_bytes(p, 0, 8);
            *p = REQ_DIR_IN | REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
            *p.add(1) = REQ_GET_DESCRIPTOR;
            *p.add(3) = DESC_CONFIG;
            *p.add(6) = full as u8;
        }
        if !control_transfer(self, addr, setup_phys, data_phys, full, PID_IN, false) {
            crate::serial::write_str("UHCI enum: GETCFGfull fail\n");
            return None;
        }

        let mut protocol = 0u8;
        let mut hid_seen = false;
        unsafe {
            let p = data_virt;
            let mut i = 0usize;
            while i + 9 <= full {
                let len = *p.add(i) as usize;
                let dtype = *p.add(i + 1);
                if len < 2 {
                    break;
                }
                if dtype == DESC_INTERFACE && i + 9 <= full {
                    let class = *p.add(i + 5);
                    let sub = *p.add(i + 6);
                    let proto = *p.add(i + 7); // bInterfaceProtocol
                    // Boot HID keeps its protocol; usb-tablet is HID with
                    // proto 0 and is treated as an absolute pointer.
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
        if !hid_seen {
            return None;
        }

        // SET_CONFIGURATION(1)
        unsafe {
            let p = setup_virt as *mut u8;
            core::ptr::write_bytes(p, 0, 8);
            *p = REQ_TYPE_STANDARD | REQ_RECIP_DEVICE;
            *p.add(1) = REQ_SET_CONFIGURATION;
            *p.add(2) = 1;
        }
        if !control_transfer(self, addr, setup_phys, 0, 0, PID_OUT, false) {
            return None;
        }

        // HID SET_IDLE then SET_PROTOCOL(boot) on interface 0.
        unsafe {
            let p = setup_virt as *mut u8;
            core::ptr::write_bytes(p, 0, 8);
            *p = REQ_TYPE_CLASS | REQ_RECIP_INTERFACE;
            *p.add(1) = REQ_SET_IDLE;
        }
        let _ = control_transfer(self, addr, setup_phys, 0, 0, PID_OUT, false);
        if protocol == BOOT_KEYBOARD || protocol == BOOT_MOUSE {
            unsafe {
                let p = setup_virt as *mut u8;
                core::ptr::write_bytes(p, 0, 8);
                *p = REQ_TYPE_CLASS | REQ_RECIP_INTERFACE;
                *p.add(1) = REQ_SET_PROTOCOL;
                *p.add(2) = 1; // boot protocol
            }
            let _ = control_transfer(self, addr, setup_phys, 0, 0, PID_OUT, false);
        }

        Some(protocol)
    }

    /// Arm an interrupt IN transfer for a boot HID device.
    fn arm_interrupt(&mut self, dev: &mut UhciDevice) {
        let qh_idx = match self.alloc_qh() {
            Some(i) => i,
            None => return,
        };
        let td_idx = match self.alloc_td() {
            Some(i) => i,
            None => return,
        };
        let report_len = if dev.protocol == BOOT_KEYBOARD {
            8
        } else if dev.protocol == 0 {
            5 // absolute pointer: buttons, x lo/hi, y lo/hi
        } else {
            3
        };
        let qh = unsafe { self.qh.add(qh_idx) };
        let td = unsafe { self.td.add(td_idx) };
        let ls = if dev.low_speed { TD_LS } else { 0 };
        unsafe {
            (*td).link = LINK_TERMINATE;
            (*td).status = TD_ACTIVE | TD_SPD | ls;
            (*td).token = Td::set_token(dev.addr, 1, PID_IN, report_len, true);
            (*td).buffer = dev.report_phys;
            (*qh).head = LINK_TERMINATE;
            (*qh).element = self.td_phys[td_idx];
        }
        dev.int_qh = qh_idx;
        dev.int_td = td_idx;
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

pub fn init() -> Result<(), &'static str> {
    let ios = find_uhci_controllers();
    if ios.is_empty() {
        return Err("no UHCI controller found");
    }

    let (fl_phys, fl_virt) =
        dma(FRAME_LIST_ENTRIES * 4, 4096).ok_or("no DMA for frame list")?;
    let (qh_phys_base, qh_virt) = dma(MAX_QH * 32, 32).ok_or("no DMA for queue heads")?;
    let (td_phys_base, td_virt) = dma(MAX_TD * 32, 32).ok_or("no DMA for transfer descriptors")?;

    let frame_list = fl_virt as *mut u32;
    unsafe {
        for i in 0..FRAME_LIST_ENTRIES {
            core::ptr::write_volatile(frame_list.add(i), LINK_TERMINATE);
        }
    }

    let mut qh_phys = [0u32; MAX_QH];
    for i in 0..MAX_QH {
        qh_phys[i] = qh_phys_base + (i * 32) as u32;
    }
    let mut td_phys = [0u32; MAX_TD];
    for i in 0..MAX_TD {
        td_phys[i] = td_phys_base + (i * 32) as u32;
    }

    let mut controller = UhciController {
        io: 0,
        frame_list_phys: fl_phys,
        frame_list,
        qh_phys,
        qh: qh_virt as *mut Qh,
        td_phys,
        td: td_virt as *mut Td,
        qh_used: 0,
        td_used: 0,
        low_speed: false,
        devices: Vec::new(),
    };

    let mut found = 0usize;
    for io in ios {
        controller.io = io;
        controller.reset();
        controller.start();

        let mut addr = 1u8;
        // UHCI exposes up to 8 root ports (PORTSC1 + 2*n). UTM/q35 places the
        // HID devices on whichever companion port the firmware assigned, so
        // scan them all and keep going across controllers.
        let mut ports = [0u16; 8];
        for (i, port) in ports.iter_mut().enumerate() {
            *port = PORTSC1 + (i as u16) * 2;
        }
        for port in ports {
            if !controller.reset_port(port) {
                continue;
            }
            // Some(0) = non-boot HID (absolute pointer).
            let Some(protocol) = controller.enumerate(addr) else {
                continue;
            };
            let (rp, rv) = match dma(8, 64) {
                Some(v) => v,
                None => continue,
            };
            let mut dev = UhciDevice {
                addr,
                protocol,
                low_speed: controller.low_speed,
                int_qh: 0,
                int_td: 0,
                report_phys: rp,
                report: rv,
                prev_keys: [0; 6],
                prev_mods: 0,
            };
            controller.arm_interrupt(&mut dev);
            found += 1;
            controller.devices.push(dev);
            // Rebuild the schedule so the new interrupt QH is reached.
            controller.rebuild_frames();
            crate::serial::write_str("UHCI: HID ");
            crate::serial::write_str(if protocol == BOOT_KEYBOARD {
                "keyboard"
            } else if protocol == 0 {
                "tablet"
            } else {
                "mouse"
            });
            crate::serial::write_str(" at addr ");
            crate::serial::write_u64(addr as u64);
            crate::serial::write_str("\n");
            addr += 1;
        }
        if found > 0 {
            break;
        }
    }

    if found == 0 {
        return Err("no UHCI HID devices found");
    }

    crate::serial::write_str("UHCI: ");
    crate::serial::write_u64(found as u64);
    crate::serial::write_str(" HID device(s) ready\n");

    CONTROLLER.call_once(|| Mutex::new(Some(controller)));
    READY.store(1, Ordering::Release);
    Ok(())
}

pub fn is_ready() -> bool {
    READY.load(Ordering::Acquire) != 0
}

pub fn poll() {
    let Some(mutex) = CONTROLLER.get() else {
        return;
    };
    let mut guard = mutex.lock();
    let Some(c) = guard.as_mut() else {
        return;
    };

    for i in 0..c.devices.len() {
        let td_idx = c.devices[i].int_td;
        let td = unsafe { c.td.add(td_idx) };
        let status = unsafe { core::ptr::read_volatile(&(*td).status) };
        if status & TD_ACTIVE != 0 {
            continue;
        }

        let protocol = c.devices[i].protocol;
        let len = if protocol == BOOT_KEYBOARD {
            8
        } else if protocol == 0 {
            5
        } else {
            3
        };
        let mut report = [0u8; 8];
        unsafe {
            core::ptr::copy_nonoverlapping(c.devices[i].report, report.as_mut_ptr(), len);
        }

        if protocol == 0 {
            crate::xhci::handle_absolute_report(&report[..len]);
        } else if protocol == BOOT_KEYBOARD {
            let mods = report[0];
            let keys = [
                report[2], report[3], report[4], report[5], report[6], report[7],
            ];
            for bit in 0..8u8 {
                let was = c.devices[i].prev_mods & (1 << bit) != 0;
                let now = mods & (1 << bit) != 0;
                if was != now {
                    let usage = 0xe0u8 + bit;
                    crate::xhci::emit_key(usage, now);
                }
            }
            c.devices[i].prev_mods = mods;
            for &old in c.devices[i].prev_keys.iter() {
                if old != 0 && !keys.contains(&old) {
                    crate::xhci::emit_key(old, false);
                }
            }
            for &new in keys.iter() {
                if new != 0 && !c.devices[i].prev_keys.contains(&new) {
                    crate::xhci::emit_key(new, true);
                }
            }
            c.devices[i].prev_keys = keys;
        } else {
            let buttons = report[0] & 0x07;
            let dx = report[1] as i8;
            let dy = report[2] as i8;
            crate::interrupts::push_mouse_byte(0x08 | buttons);
            crate::interrupts::push_mouse_byte(dx as u8);
            crate::interrupts::push_mouse_byte((-(dy as i16)) as i8 as u8);
        }

        // Re-arm the same TD / QH pair for the next report.
        let ls = if c.devices[i].low_speed { TD_LS } else { 0 };
        let addr = c.devices[i].addr;
        unsafe {
            (*td).status = TD_ACTIVE | TD_SPD | ls;
            (*td).token = Td::set_token(addr, 1, PID_IN, len, true);
            let qh = c.qh.add(c.devices[i].int_qh);
            (*qh).element = c.td_phys[td_idx];
        }
    }
}

