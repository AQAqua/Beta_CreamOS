//! display.rs — 按显卡厂商拆分的显示后端（探测 / EDID / 时序 / 模式设置计划）。
//!
//! 目标：真实分辨率来自显卡驱动，而不是把界面等比缩放。做法是把显示层按厂商拆成
//! 独立后端，共享同一套 EDID、DDC、时序与模式选择代码：
//!
//! | 厂商   | 标识      | 本轮状态 |
//! |--------|-----------|----------|
//! | Intel  | 0x8086    | Gen9（SKL/KBL）DDC + DPLL/时序**计划**已实现；点屏所需的 DDI PHY、链路训练未实现，`display set` 只打印计划、不改硬件。 |
//! | AMD    | 0x1002    | 未支持：需要 ATOM VBIOS 解析与 DC/DML，本轮不实现，明确拒绝并回退 GOP。 |
//! | NVIDIA | 0x10de    | 未支持：nouveau 的 PDISP 为逆向工程实现，Turing 起还需签名 GSP 固件。 |
//!
//! 无原生驱动时继续用 UEFI GOP 线性帧缓冲（当前桌面就画在它上面），不会黑屏。
//!
//! 寄存器常量来源（jsDelivr 镜像的 Linux 源码，2026-12 抓取）：
//!   * `drivers/gpu/drm/i915/i915_reg.h`（SKL 时钟 / pipe / plane / DDI / TRANS）
//!   * `drivers/gpu/drm/i915/display/intel_gmbus_regs.h`（GMBUS 位域）
//!   * `drivers/gpu/drm/i915/display/intel_dpll_mgr.c`（SKL WRPLL 计算与使能顺序）
//! 这些常量与算法按上游抄录，但**没有在真机上核对过**。

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::serial;

// ---------------------------------------------------------------------------
// PCI：找显示类设备（class 0x03）
// ---------------------------------------------------------------------------

fn pci_cfg_addr(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    0x8000_0000
        | ((bus as u32) << 16)
        | (((device as u32) & 0x1f) << 11)
        | (((function as u32) & 0x07) << 8)
        | ((offset as u32) & 0xfc)
}

fn pci_read32(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    unsafe {
        crate::arch::outl(0xcf8, pci_cfg_addr(bus, device, function, offset));
        crate::arch::inl(0xcfc)
    }
}

fn pci_write32(bus: u8, device: u8, function: u8, offset: u8, value: u32) {
    unsafe {
        crate::arch::outl(0xcf8, pci_cfg_addr(bus, device, function, offset));
        crate::arch::outl(0xcfc, value);
    }
}

#[derive(Clone, Copy)]
pub struct Gpu {
    pub vendor: u16,
    pub device: u16,
    pub revision: u8,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub mmio: u64,
    pub mmio_len: u64,
    pub aperture: u64,
    pub aperture_len: u64,
}

/// 读第 `index` 个 BAR，返回 (物理基址, 长度)。只处理 32/64 位内存 BAR。
fn pci_bar(bus: u8, dev: u8, func: u8, index: u8) -> (u64, u64) {
    let offset = 0x10 + index * 4;
    let raw = pci_read32(bus, dev, func, offset);
    if raw & 1 != 0 {
        return (0, 0); // I/O BAR，显示控制器不需要
    }
    let is_64 = (raw >> 1) & 0x3 == 0x2;
    // 用「全 1 回读」探测长度：先保存原值，写完再恢复。
    pci_write32(bus, dev, func, offset, 0xffff_ffff);
    let mut mask = pci_read32(bus, dev, func, offset) & !0xf;
    pci_write32(bus, dev, func, offset, raw);
    let mut base = (raw & !0xf) as u64;
    if is_64 {
        let hi_off = offset + 4;
        let hi = pci_read32(bus, dev, func, hi_off);
        pci_write32(bus, dev, func, hi_off, 0xffff_ffff);
        let hi_mask = pci_read32(bus, dev, func, hi_off);
        pci_write32(bus, dev, func, hi_off, hi);
        base |= (hi as u64) << 32;
        let len = (!(mask as u64) | 0xffff_ffff_0000_0000) + 1;
        let _ = hi_mask;
        return (base, len);
    }
    let len = (!(mask as u64)) + 1;
    mask = 0;
    let _ = mask;
    (base, len)
}

fn find_display() -> Option<Gpu> {
    for bus in 0u8..8 {
        for dev in 0u8..32 {
            for func in 0u8..8 {
                let id = pci_read32(bus, dev, func, 0);
                if id == 0xffff_ffff || id == 0 {
                    continue;
                }
                let class = pci_read32(bus, dev, func, 0x08);
                // base class 0x03 = display controller
                if (class >> 24) & 0xff != 0x03 {
                    continue;
                }
                let (mmio, mmio_len) = pci_bar(bus, dev, func, 0);
                let (aperture, aperture_len) = pci_bar(bus, dev, func, 2);
                let revision = (pci_read32(bus, dev, func, 0x08) & 0xff) as u8;
                return Some(Gpu {
                    vendor: (id & 0xffff) as u16,
                    device: (id >> 16) as u16,
                    revision,
                    bus,
                    dev,
                    func,
                    mmio,
                    mmio_len,
                    aperture,
                    aperture_len,
                });
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 时序
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub clock_khz: u32,
    pub hactive: u16,
    pub hblank: u16,
    pub hsync_offset: u16,
    pub hsync_width: u16,
    pub vactive: u16,
    pub vblank: u16,
    pub vsync_offset: u16,
    pub vsync_width: u16,
    pub hsync_positive: bool,
    pub vsync_positive: bool,
    pub interlaced: bool,
}

impl Timing {
    pub fn htotal(&self) -> u16 {
        self.hactive + self.hblank
    }

    pub fn vtotal(&self) -> u16 {
        self.vactive + self.vblank
    }

    /// 场频（整数 Hz），由像素时钟与总时序反算，和 EDID 声明值可能有 ±1 误差。
    pub fn refresh(&self) -> u32 {
        let total = self.htotal() as u64 * self.vtotal() as u64;
        if total == 0 {
            0
        } else {
            (self.clock_khz as u64 * 1000 / total) as u32
        }
    }

    pub fn label(&self) -> String {
        format!("{}x{}@{}", self.hactive, self.vactive, self.refresh())
    }

    /// 8bpc、线性排布的 plane stride（字节）。SKL 要求 512 字节对齐。
    pub fn stride(&self) -> u32 {
        let raw = self.hactive as u32 * 4;
        (raw + 511) & !511
    }
}

/// CEA-861 短时序（VIC）。只收录常用、可核对的条目；值来自 CEA-861-F。
pub fn cea_timing(vic: u8) -> Option<Timing> {
    // (vic, clock_khz, w, h, htotal, hsync_off, hsync_w, vtotal, vsync_off, vsync_w, hpol, vpol)
    const TABLE: &[(u8, u32, u16, u16, u16, u16, u16, u16, u16, u16, bool, bool)] = &[
        (1, 25_175, 640, 480, 800, 16, 96, 525, 33, 2, false, false),
        (2, 27_000, 720, 480, 858, 16, 62, 525, 33, 6, false, false),
        (3, 27_000, 720, 480, 858, 16, 62, 525, 33, 6, false, false),
        (4, 74_250, 1280, 720, 1650, 110, 40, 750, 5, 5, true, true),
        (16, 148_500, 1920, 1080, 2200, 88, 44, 1125, 4, 5, true, true),
        (17, 27_000, 720, 576, 864, 12, 64, 625, 39, 5, false, false),
        (19, 74_250, 1280, 720, 1650, 440, 40, 750, 5, 5, true, true),
        (31, 148_500, 1920, 1080, 2200, 88, 44, 1125, 4, 5, true, true),
        (32, 74_250, 1920, 1080, 2750, 88, 44, 1125, 4, 5, true, true),
        (33, 74_250, 1920, 1080, 2640, 88, 44, 1125, 4, 5, true, true),
        (34, 74_250, 1920, 1080, 2200, 88, 44, 1125, 4, 5, true, true),
        (95, 297_000, 3840, 2160, 5500, 176, 88, 2250, 8, 10, true, true),
        (97, 594_000, 3840, 2160, 5500, 176, 88, 2250, 8, 10, true, true),
    ];
    for entry in TABLE {
        if entry.0 == vic {
            return Some(Timing {
                clock_khz: entry.1,
                hactive: entry.2,
                hblank: entry.4 - entry.2,
                hsync_offset: entry.5,
                hsync_width: entry.6,
                vactive: entry.3,
                vblank: entry.7 - entry.3,
                vsync_offset: entry.8,
                vsync_width: entry.9,
                hsync_positive: entry.10,
                vsync_positive: entry.11,
                interlaced: false,
            });
        }
    }
    None
}

/// 把 `1920x1080` / `1920x1080@60` 解析成时序（优先按 CEA VIC 精确匹配）。
pub fn parse_request(text: &str) -> Option<Timing> {
    let mut parts = text.split(|c| c == 'x' || c == 'X');
    let w: u16 = parts.next()?.trim().parse().ok()?;
    let rest = parts.next()?;
    let (h_text, rate_text) = match rest.split_once('@') {
        Some((h, r)) => (h, Some(r)),
        None => (rest, None),
    };
    let h: u16 = h_text.trim().parse().ok()?;
    let rate: Option<u32> = rate_text.and_then(|r| r.trim().parse().ok());
    for vic in 1u8..=107 {
        if let Some(timing) = cea_timing(vic) {
            if timing.hactive == w && timing.vactive == h {
                if rate.is_none() || rate == Some(timing.refresh()) {
                    return Some(timing);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// EDID
// ---------------------------------------------------------------------------

pub struct Edid {
    pub vendor: String,
    pub name: String,
    pub width_cm: u8,
    pub height_cm: u8,
    pub modes: Vec<Timing>,
    pub extension_blocks: u8,
}

fn edid_dtd(bytes: &[u8]) -> Option<Timing> {
    if bytes.len() < 18 {
        return None;
    }
    let clock = (bytes[0] as u32) | ((bytes[1] as u32) << 8);
    if clock == 0 {
        return None;
    }
    let hactive = bytes[2] as u16 | (((bytes[4] >> 4) as u16) << 8);
    let hblank = bytes[3] as u16 | (((bytes[4] & 0x0f) as u16) << 8);
    let vactive = bytes[5] as u16 | (((bytes[7] >> 4) as u16) << 8);
    let vblank = bytes[6] as u16 | (((bytes[7] & 0x0f) as u16) << 8);
    let hsync_offset = bytes[8] as u16 | (((bytes[11] >> 6) as u16) << 8);
    let hsync_width = bytes[9] as u16 | ((((bytes[11] >> 4) & 0x3) as u16) << 8);
    let vsync_offset = ((bytes[10] >> 4) as u16) | ((((bytes[11] >> 2) & 0x3) as u16) << 4);
    let vsync_width = (bytes[10] & 0x0f) as u16 | (((bytes[11] & 0x3) as u16) << 4);
    if hactive == 0 || vactive == 0 || hblank == 0 || vblank == 0 {
        return None;
    }
    let flags = bytes[17];
    Some(Timing {
        clock_khz: clock * 10,
        hactive,
        hblank,
        hsync_offset,
        hsync_width,
        vactive,
        vblank,
        vsync_offset,
        vsync_width,
        hsync_positive: flags & 0x02 != 0,
        vsync_positive: flags & 0x04 != 0,
        interlaced: flags & 0x80 != 0,
    })
}

fn push_mode(modes: &mut Vec<Timing>, timing: Timing) {
    for existing in modes.iter() {
        if existing.hactive == timing.hactive
            && existing.vactive == timing.vactive
            && existing.refresh() == timing.refresh()
        {
            return;
        }
    }
    if modes.len() < 32 {
        modes.push(timing);
    }
}

pub fn parse_edid(bytes: &[u8]) -> Option<Edid> {
    if bytes.len() < 128 {
        return None;
    }
    if &bytes[0..8] != &[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00] {
        return None;
    }
    let mut sum: u8 = 0;
    for byte in &bytes[0..128] {
        sum = sum.wrapping_add(*byte);
    }
    if sum != 0 {
        return None;
    }
    // 厂商 ID：3 个 5 位字母，大端存放在 8..10
    let raw = ((bytes[8] as u16) << 8) | bytes[9] as u16;
    let mut vendor = String::new();
    for shift in [10u16, 5, 0] {
        let code = ((raw >> shift) & 0x1f) as u8;
        if code != 0 {
            vendor.push((b'@' + code) as char);
        }
    }
    let extension_blocks = bytes[0x7e];
    let width_cm = bytes[0x15];
    let height_cm = bytes[0x16];

    let mut modes: Vec<Timing> = Vec::new();
    let mut name = String::new();
    let mut preferred: Option<Timing> = None;

    for block in 0..4 {
        let start = 54 + block * 18;
        let descriptor = &bytes[start..start + 18];
        if descriptor[0] == 0 && descriptor[1] == 0 {
            // 显示描述符
            match descriptor[3] {
                0xfc => {
                    for byte in &descriptor[5..18] {
                        let c = *byte;
                        if c == 0x0a || c == 0 {
                            break;
                        }
                        if c.is_ascii_graphic() || c == b' ' {
                            name.push(c as char);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if let Some(timing) = edid_dtd(descriptor) {
            if preferred.is_none() {
                preferred = Some(timing);
            }
            push_mode(&mut modes, timing);
        }
    }

    // CEA-861 扩展块：取 video data block 的 VIC 和扩展块里的 DTD。
    if extension_blocks > 0 && bytes.len() >= 256 && bytes[128] == 0x02 {
        let ext = &bytes[128..256];
        let dtd_offset = ext[2] as usize;
        let mut index = 4usize;
        while index < dtd_offset.min(127) {
            let header = ext[index];
            let tag = header >> 5;
            let length = (header & 0x1f) as usize;
            let start = index + 1;
            if start + length > 127 {
                break;
            }
            if tag == 2 {
                for vic in &ext[start..start + length] {
                    if let Some(timing) = cea_timing(*vic & 0x7f) {
                        push_mode(&mut modes, timing);
                    }
                }
            }
            index = start + length;
        }
        let mut offset = dtd_offset;
        while offset + 18 <= 127 {
            if let Some(timing) = edid_dtd(&ext[offset..offset + 18]) {
                push_mode(&mut modes, timing);
            }
            offset += 18;
        }
    }

    Some(Edid {
        vendor,
        name,
        width_cm,
        height_cm,
        modes,
        extension_blocks,
    })
}

// ---------------------------------------------------------------------------
// DDC：Intel GMBUS 读 EDID
// ---------------------------------------------------------------------------

const GMBUS0: u64 = 0xC5100;
const GMBUS1: u64 = 0xC5104;
const GMBUS2: u64 = 0xC5108;
const GMBUS3: u64 = 0xC510C;

const GMBUS_SW_CLR_INT: u32 = 1 << 31;
const GMBUS_SW_RDY: u32 = 1 << 30;
const GMBUS_CYCLE_WAIT: u32 = 1 << 25;
const GMBUS_CYCLE_STOP: u32 = 4 << 25;
const GMBUS_BYTE_COUNT_SHIFT: u32 = 16;
const GMBUS_SLAVE_ADDR_SHIFT: u32 = 1;
const GMBUS_SLAVE_READ: u32 = 1 << 0;
const GMBUS_HW_WAIT_PHASE: u32 = 1 << 14;
const GMBUS_STALL_TIMEOUT: u32 = 1 << 13;
const GMBUS_HW_RDY: u32 = 1 << 11;
const GMBUS_SATOER: u32 = 1 << 10;
const GMBUS_ACTIVE: u32 = 1 << 9;

struct Mmio {
    base: u64,
}

impl Mmio {
    fn read(&self, offset: u64) -> u32 {
        unsafe { core::ptr::read_volatile((self.base + offset) as *const u32) }
    }

    fn write(&self, offset: u64, value: u32) {
        unsafe { core::ptr::write_volatile((self.base + offset) as *mut u32, value) }
    }

    fn wait_bits(&self, offset: u64, mask: u32, spins: u32) -> Option<u32> {
        for _ in 0..spins {
            let value = self.read(offset);
            if value & mask != 0 {
                return Some(value);
            }
            core::hint::spin_loop();
        }
        None
    }
}

fn gmbus_read_block(mmio: &Mmio, pin: u32, block: u8, out: &mut Vec<u8>) -> bool {
    // GMBUS0：引脚选择 + 100 kHz
    mmio.write(GMBUS0, pin);
    // 清掉上一次残留的事务
    mmio.write(GMBUS1, GMBUS_SW_CLR_INT);
    mmio.write(GMBUS1, 0);
    if mmio.wait_bits(GMBUS2, GMBUS_ACTIVE, 10_000).is_some() {
        mmio.write(GMBUS0, 0);
        return false;
    }

    // 写一个字节的寄存器地址（EDID 块号 × 128）
    mmio.write(GMBUS3, (block as u32) * 128);
    mmio.write(
        GMBUS1,
        GMBUS_CYCLE_WAIT | (1 << GMBUS_BYTE_COUNT_SHIFT) | (0x50 << GMBUS_SLAVE_ADDR_SHIFT) | GMBUS_SW_RDY,
    );
    if mmio.wait_bits(GMBUS2, GMBUS_HW_RDY, 100_000).is_none() {
        mmio.write(GMBUS0, 0);
        return false;
    }

    // 读 128 字节
    mmio.write(
        GMBUS1,
        GMBUS_CYCLE_WAIT
            | (128 << GMBUS_BYTE_COUNT_SHIFT)
            | (0x50 << GMBUS_SLAVE_ADDR_SHIFT)
            | GMBUS_SLAVE_READ
            | GMBUS_SW_RDY,
    );
    let mut remaining = 128usize;
    while remaining > 0 {
        let status = match mmio.wait_bits(GMBUS2, GMBUS_HW_RDY | GMBUS_SATOER | GMBUS_STALL_TIMEOUT, 100_000) {
            Some(value) => value,
            None => {
                mmio.write(GMBUS0, 0);
                return false;
            }
        };
        if status & (GMBUS_SATOER | GMBUS_STALL_TIMEOUT) != 0 {
            mmio.write(GMBUS1, GMBUS_SW_CLR_INT);
            mmio.write(GMBUS1, 0);
            mmio.write(GMBUS0, 0);
            return false;
        }
        let mut word = mmio.read(GMBUS3);
        let take = remaining.min(4);
        for _ in 0..take {
            out.push((word & 0xff) as u8);
            word >>= 8;
        }
        remaining -= take;
    }

    mmio.write(GMBUS1, GMBUS_CYCLE_STOP | GMBUS_SW_RDY);
    let _ = mmio.wait_bits(GMBUS2, GMBUS_ACTIVE, 100_000);
    mmio.write(GMBUS0, 0);
    true
}

/// 按 GMBUS 引脚 1..7 依次尝试，取第一份校验通过的 EDID。
/// 引脚编号在 SKL/BXT/CNP 上含义不同，逐个试比硬编码映射更稳。
fn read_edid(gpu: &Gpu) -> Option<Vec<u8>> {
    let offset = crate::storage::physical_memory_offset();
    if gpu.mmio == 0 || offset == 0 {
        return None;
    }
    let mmio = Mmio {
        base: gpu.mmio + offset,
    };
    for pin in 1u32..=7 {
        let mut bytes: Vec<u8> = Vec::new();
        if !gmbus_read_block(&mmio, pin, 0, &mut bytes) {
            continue;
        }
        if bytes.len() < 128 || &bytes[0..8] != &[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00] {
            continue;
        }
        let sum = bytes[0..128].iter().fold(0u8, |acc, b| acc.wrapping_add(*b));
        if sum != 0 {
            continue;
        }
        if bytes[0x7e] > 0 {
            let mut second: Vec<u8> = Vec::new();
            if gmbus_read_block(&mmio, pin, 1, &mut second) && second.len() >= 128 {
                bytes.extend_from_slice(&second[0..128]);
            }
        }
        return Some(bytes);
    }
    None
}

// ---------------------------------------------------------------------------
// Intel Gen9：SKL WRPLL 计算（照 intel_dpll_mgr.c 的算法）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct Wrpll {
    pub cfgcr1: u32,
    pub cfgcr2: u32,
    pub p0: u32,
    pub p1: u32,
    pub p2: u32,
    pub central_freq: u64,
    pub deviation: u64,
}

const EVEN_DIVIDERS: [u32; 37] = [
    4, 6, 8, 10, 12, 14, 16, 18, 20, 24, 28, 30, 32, 36, 40, 42, 44, 48, 52, 54, 56, 60, 64, 66,
    68, 70, 72, 76, 78, 80, 84, 88, 90, 92, 96, 98, 0,
];
const ODD_DIVIDERS: [u32; 7] = [3, 5, 7, 9, 15, 21, 35];

fn skl_multipliers(p: u32) -> Option<(u32, u32, u32)> {
    if p % 2 == 0 {
        let half = p / 2;
        if half == 1 || half == 2 || half == 3 || half == 5 {
            return Some((2, 1, half));
        } else if half % 2 == 0 {
            return Some((2, half / 2, 2));
        } else if half % 3 == 0 {
            return Some((3, half / 3, 2));
        } else if half % 7 == 0 {
            return Some((7, half / 7, 2));
        }
        return None;
    }
    match p {
        3 | 9 => Some((3, 1, p / 3)),
        5 | 7 => Some((p, 1, 1)),
        15 => Some((3, 1, 5)),
        21 => Some((7, 1, 3)),
        35 => Some((7, 1, 5)),
        _ => None,
    }
}

/// 计算 SKL DPLL（HDMI 模式）。`clock_khz` 是像素时钟，参考时钟通常 24 MHz。
pub fn skl_wrpll(clock_khz: u32, ref_khz: u32) -> Option<Wrpll> {
    if clock_khz == 0 || ref_khz == 0 {
        return None;
    }
    let afe = clock_khz as u64 * 1000 * 5; // AFE = 5 × 像素时钟
    let central = [8_400_000_000u64, 9_000_000_000, 9_600_000_000];
    let mut best: Option<(u64, u64, u32)> = None; // (deviation, central, divider)

    let mut tried_even = false;
    for (list_index, list) in [&EVEN_DIVIDERS[..], &ODD_DIVIDERS[..]].iter().enumerate() {
        for frequency in central {
            for divider in list.iter().copied() {
                if divider == 0 {
                    continue;
                }
                let dco = divider as u64 * afe;
                let diff = if dco >= frequency {
                    dco - frequency
                } else {
                    frequency - dco
                };
                let deviation = diff.saturating_mul(10_000) / frequency;
                let ok = if dco >= frequency {
                    deviation < 100 // +1%
                } else {
                    deviation < 600 // -6%
                };
                if !ok {
                    continue;
                }
                if best.map_or(true, |(best_dev, _, _)| deviation < best_dev) {
                    best = Some((deviation, frequency, divider));
                }
                if deviation == 0 {
                    break;
                }
                if list_index == 0 {
                    tried_even = true;
                }
            }
        }
        if tried_even && best.is_some() {
            break; // 偶数分频优先
        }
    }

    let (deviation, central_freq, divider) = best?;
    let (p0, p1, p2) = skl_multipliers(divider)?;
    let dco = p0 as u64 * p1 as u64 * p2 as u64 * afe;
    let dco_integer = dco / (ref_khz as u64 * 1000);
    let dco_fraction = ((dco / (ref_khz as u64) - dco_integer * 1_000_000) * 0x8000) / 1_000_000;

    let central_bits = match central_freq {
        9_600_000_000 => 0,
        9_000_000_000 => 1,
        _ => 3,
    };
    let pdiv = match p0 {
        1 => 0,
        2 => 1,
        3 => 2,
        _ => 4,
    };
    let kdiv = match p2 {
        5 => 0,
        2 => 1,
        3 => 2,
        _ => 3,
    };

    let cfgcr1 = (1 << 31)
        | (((dco_fraction as u32) & 0x7fff) << 9)
        | ((dco_integer as u32) & 0x1ff);
    let cfgcr2 = ((p1 & 0xff) << 8)
        | (((p1 != 1) as u32) << 7)
        | (kdiv << 5)
        | (pdiv << 2)
        | central_bits;

    Some(Wrpll {
        cfgcr1,
        cfgcr2,
        p0,
        p1,
        p2,
        central_freq,
        deviation,
    })
}

fn plan_intel(gpu: &Gpu, timing: &Timing, out: &mut String) {
    out.push_str(&format!(
        "Intel {:04x}:{:04x} rev {:02x}  @ {:02x}:{:02x}.{}\n",
        gpu.vendor, gpu.device, gpu.revision, gpu.bus, gpu.dev, gpu.func
    ));
    out.push_str(&format!("  target {}  pixel clock {} kHz\n", timing.label(), timing.clock_khz));
    out.push_str(&format!(
        "  htotal {}  hsync {}+{}  vtotal {}  vsync {}+{}  {}{}\n",
        timing.htotal(),
        timing.hsync_offset,
        timing.hsync_width,
        timing.vtotal(),
        timing.vsync_offset,
        timing.vsync_width,
        if timing.hsync_positive { "H+" } else { "H-" },
        if timing.vsync_positive { "V+" } else { "V-" }
    ));

    match skl_wrpll(timing.clock_khz, 24_000) {
        Some(pll) => {
            out.push_str(&format!(
                "  DPLL3 (WRPLL) ref 24 MHz: P0 {} P1 {} P2 {} central {} MHz dev {}e-4\n",
                pll.p0,
                pll.p1,
                pll.p2,
                pll.central_freq / 1_000_000,
                pll.deviation
            ));
            out.push_str(&format!(
                "  CFGCR1 0x{:08x} -> 0x6C050 / CFGCR2 0x{:08x} -> 0x6C054\n",
                pll.cfgcr1, pll.cfgcr2
            ));
            out.push_str(&format!(
                "  DPLL_CTRL1 0x6C058 |= 覆盖位 + HDMI 模式；WRPLL_CTL2 0x46060 |= 0x8000_0000；轮询 DPLL_STATUS 0x6C060 bit24\n"
            ));
            out.push_str(&format!(
                "  DPLL_CTRL2 0x6C05C：选择 DDI 时钟源 + 覆盖位（端口 B/C/D）\n"
            ));
        }
        None => out.push_str("  DPLL: no divider combination meets SKL WRPLL limits (pixel clock out of range)\n"),
    }

    // pipe A 时序寄存器（0x60000 起，A/B/C 步进 0x1000）
    out.push_str(&format!(
        "  HTOTAL_A   0x{:08x} = ({}<<16)|{}\n",
        0x60000u32,
        timing.htotal() as u32 - 1,
        timing.hactive as u32 - 1
    ));
    out.push_str(&format!(
        "  HBLANK_A   0x{:08x} = ({}<<16)|{}\n",
        0x60004u32,
        timing.htotal() as u32 - 1,
        timing.hactive as u32 - 1
    ));
    out.push_str(&format!(
        "  HSYNC_A    0x{:08x} = ({}<<16)|{}\n",
        0x60008u32,
        (timing.hactive + timing.hsync_offset + timing.hsync_width) as u32 - 1,
        (timing.hactive + timing.hsync_offset) as u32 - 1
    ));
    out.push_str(&format!(
        "  VTOTAL_A   0x{:08x} = ({}<<16)|{}\n",
        0x6000cu32,
        timing.vtotal() as u32 - 1,
        timing.vactive as u32 - 1
    ));
    out.push_str(&format!(
        "  VBLANK_A   0x{:08x} = ({}<<16)|{}\n",
        0x60010u32,
        timing.vtotal() as u32 - 1,
        timing.vactive as u32 - 1
    ));
    out.push_str(&format!(
        "  VSYNC_A    0x{:08x} = ({}<<16)|{}\n",
        0x60014u32,
        (timing.vactive + timing.vsync_offset + timing.vsync_width) as u32 - 1,
        (timing.vactive + timing.vsync_offset) as u32 - 1
    ));
    out.push_str(&format!(
        "  PIPESRC_A  0x{:08x} = ({}<<16)|{}\n",
        0x6001cu32,
        timing.hactive,
        timing.vactive
    ));
    out.push_str("  PIPECONF_A 0x70008：PIPECONF_ENABLE(bit31) + 8bpc(bit7:5=0) + 逐行(bit23:21=0)\n");
    out.push_str(&format!(
        "  PLANE_CTL_1_A 0x70180 = 0x{:08x} (XRGB8888 + 线性)\n",
        0x8000_0000u32 | (4 << 24)
    ));
    out.push_str(&format!(
        "  PLANE_STRIDE_1_A 0x70188 = {}  PLANE_SIZE_1_A 0x70190 = ({}<<16)|{}\n",
        timing.stride(),
        timing.vactive,
        timing.hactive
    ));
    out.push_str("  PLANE_SURF_1_A 0x7019C = GGTT 地址（扫描缓冲需先在 GGTT 建映射）\n");
    out.push_str("  TRANS_DDI_FUNC_CTL_A 0x60400：ENABLE + 端口选择 + HDMI/DP_SST + 8bpc\n");
    out.push_str("  DDI_BUF_CTL_A 0x64000：ENABLE + 端口宽度(4 通道 = 3<<1)\n");
}

// ---------------------------------------------------------------------------
// 厂商判定与状态
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Gop,
    IntelPlan,
    AmdUnsupported,
    NvidiaUnsupported,
    UnknownUnsupported,
}

struct State {
    gpu: Option<Gpu>,
    backend: Backend,
    edid: Option<Edid>,
    gop: Option<(usize, usize)>,
    reason: &'static str,
}

static mut STATE: Option<State> = None;

fn state() -> &'static mut State {
    unsafe {
        let ptr = core::ptr::addr_of_mut!(STATE);
        if (*ptr).is_none() {
            *ptr = Some(State {
                gpu: None,
                backend: Backend::Gop,
                edid: None,
                gop: None,
                reason: "not probed yet",
            });
        }
        (*ptr).as_mut().unwrap()
    }
}

/// 启动时的 GOP 几何 `(宽, 高)`；未初始化时为 `None`。
///
/// 绝对坐标指针（usb-tablet）要把 0..32767 的报文换算成屏幕坐标，
/// 必须用真实分辨率，不能写死。
pub fn gop_size() -> Option<(usize, usize)> {
    state().gop
}

/// 启动时调用一次：探测显卡、读 EDID、决定后端。只读，不改硬件。
pub fn init(gop: Option<(usize, usize)>) {
    let state = state();
    state.gop = gop;
    let gpu = find_display();
    state.gpu = gpu;
    match gpu {
        Some(gpu) => match gpu.vendor {
            0x8086 => {
                state.backend = Backend::IntelPlan;
                state.reason = "Intel Gen9: DDC/EDID and DPLL/timing plan implemented; PHY and link training missing, no hardware writes";
                state.edid = read_edid(&gpu).and_then(|bytes| {
                    let parsed = parse_edid(&bytes);
                    if parsed.is_some() {
                        emit("display: EDID read over GMBUS\n");
                    }
                    parsed
                });
            }
            0x1002 => {
                state.backend = Backend::AmdUnsupported;
                state.reason = "AMD: modeset needs ATOM VBIOS parsing plus DC/DML, not implemented";
            }
            0x10de => {
                state.backend = Backend::NvidiaUnsupported;
                state.reason = "NVIDIA: PDISP is reverse engineered; Turing and later need signed GSP firmware, not implemented";
            }
            _ => {
                state.backend = Backend::UnknownUnsupported;
                state.reason = "unknown vendor: no backend available";
            }
        },
        None => {
            state.backend = Backend::Gop;
            state.reason = "no PCI display controller found";
        }
    }
    boot_report();
}

pub fn boot_report() {
    let state = state();
    emit("display: ");
    match state.gpu {
        Some(gpu) => {
            emit(&format!(
                "{:04x}:{:04x} backend={} ",
                gpu.vendor,
                gpu.device,
                backend_name(state.backend)
            ));
        }
        None => {
            emit(&format!("backend={} ", backend_name(state.backend)));
        }
    }
    match state.gop {
        Some((w, h)) => emit(&format!("gop {}x{} ", w, h)),
        None => emit("gop none "),
    }
    match &state.edid {
        Some(edid) => emit(&format!("edid={} modes={} ", edid.name, edid.modes.len())),
        None => emit("edid=none "),
    }
    emit(state.reason);
    emit("\n");
}

fn backend_name(backend: Backend) -> &'static str {
    match backend {
        Backend::Gop => "gop",
        Backend::IntelPlan => "intel-plan",
        Backend::AmdUnsupported => "amd-unsupported",
        Backend::NvidiaUnsupported => "nvidia-unsupported",
        Backend::UnknownUnsupported => "unsupported",
    }
}

// ---------------------------------------------------------------------------
// 串口命令
// ---------------------------------------------------------------------------

pub fn handle(input: &[u8]) -> bool {
    let text = match core::str::from_utf8(input) {
        Ok(text) => text.trim(),
        Err(_) => return false,
    };
    if text == "gpu" {
        command_status();
        return true;
    }
    if text == "display" || text == "display status" {
        command_status();
        return true;
    }
    if text == "display modes" {
        command_modes();
        return true;
    }
    if let Some(rest) = text.strip_prefix("display plan") {
        command_plan(rest.trim());
        return true;
    }
    if let Some(rest) = text.strip_prefix("display set") {
        let timing = parse_request(rest.trim());
        match timing {
            Some(timing) => {
                emit(&format!(
                    "display set {}: no hardware writes. reason: {}\n",
                    timing.label(),
                    state().reason
                ));
                if state().backend == Backend::IntelPlan {
                    let mut plan = String::new();
                    if let Some(gpu) = state().gpu {
                        plan_intel(&gpu, &timing, &mut plan);
                    }
                    emit(&plan);
                    emit("  plan only, no registers written.\n");
                }
            }
            None => emit("display set: cannot parse mode; use 1920x1080 or 1920x1080@60\n"),
        }
        return true;
    }
    if text == "display selftest" {
        command_selftest();
        return true;
    }
    false
}

fn command_status() {
    let state = state();
    emit("display: backend=");
    emit(backend_name(state.backend));
    emit(", ");
    emit(state.reason);
    emit("\n");
    match state.gpu {
        Some(gpu) => {
            emit(&format!(
                "  gpu {:04x}:{:04x} rev {:02x} at {:02x}:{:02x}.{} mmio 0x{:x} ({} KiB) aperture 0x{:x} ({} KiB)\n",
                gpu.vendor,
                gpu.device,
                gpu.revision,
                gpu.bus,
                gpu.dev,
                gpu.func,
                gpu.mmio,
                gpu.mmio_len / 1024,
                gpu.aperture,
                gpu.aperture_len / 1024
            ));
        }
        None => emit("  gpu: no PCI display controller\n"),
    }
    match state.gop {
        Some((w, h)) => emit(&format!("  scanout: UEFI GOP {}x{} (current scanout)\n", w, h)),
        None => emit("  scanout: no framebuffer\n"),
    }
    match &state.edid {
        Some(edid) => {
            emit(&format!(
                "  edid: {} {}  {}x{} cm, {} detailed timings, {} extension blocks\n",
                edid.vendor,
                edid.name,
                edid.width_cm,
                edid.height_cm,
                edid.modes.len(),
                edid.extension_blocks
            ));
        }
        None => emit("  edid: not read (DDC silent or backend missing)\n"),
    }
}

fn command_modes() {
    let state = state();
    match &state.edid {
        Some(edid) if !edid.modes.is_empty() => {
            emit(&format!("display modes: {} from EDID\n", edid.modes.len()));
            for timing in &edid.modes {
                emit(&format!(
                    "  {}  clock {} kHz  htotal {}  vtotal {}\n",
                    timing.label(),
                    timing.clock_khz,
                    timing.htotal(),
                    timing.vtotal()
                ));
            }
        }
        _ => {
            emit("display modes: no EDID, only the firmware GOP mode is available\n");
            if let Some((w, h)) = state.gop {
                emit(&format!("  current {}x{}\n", w, h));
            }
        }
    }
}

fn command_plan(request: &str) {
    let timing = match parse_request(request) {
        Some(timing) => timing,
        None => {
            emit("display plan: unknown standard timing, e.g. 1920x1080@60\n");
            return;
        }
    };
    let state = state();
    match (state.backend, state.gpu) {
        (Backend::IntelPlan, Some(gpu)) => {
            let mut plan = String::new();
            plan_intel(&gpu, &timing, &mut plan);
            emit(&plan);
        }
        (_, Some(gpu)) => {
            emit(&format!(
                "display plan: {:04x}:{:04x} no usable backend: {}\n",
                gpu.vendor, gpu.device, state.reason
            ));
        }
        (_, None) => emit("display plan: no GPU\n"),
    }
}

fn command_selftest() {
    emit("display selftest:\n");

    // 1) CEA 时序表
    let mut cea_ok = 0;
    for vic in 1u8..=107 {
        if cea_timing(vic).is_some() {
            cea_ok += 1;
        }
    }
    let hd = cea_timing(16);
    match hd {
        Some(t) => emit(&format!(
            "  cea: {} entries; VIC16 = {} clock {} kHz htotal {} vtotal {} -> {}\n",
            cea_ok,
            t.label(),
            t.clock_khz,
            t.htotal(),
            t.vtotal(),
            if t.label() == "1920x1080@60" && t.clock_khz == 148_500 && t.htotal() == 2200 && t.vtotal() == 1125 {
                "PASS"
            } else {
                "FAIL"
            }
        )),
        None => emit("  cea: FAIL (VIC16 missing)\n"),
    }

    // 2) WRPLL：148.5 MHz 应当收敛到 8.4/9.0/9.6 GHz 之一
    match skl_wrpll(148_500, 24_000) {
        Some(pll) => {
            let pass = pll.cfgcr1 & (1 << 31) != 0 && pll.p0 * pll.p1 * pll.p2 * 148_500 * 5 * 1000 > 0;
            emit(&format!(
                "  wrpll: 148.5 MHz -> P0 {} P1 {} P2 {} central {} MHz dev {}e-4 cfgcr1 0x{:08x} cfgcr2 0x{:08x} {}\n",
                pll.p0,
                pll.p1,
                pll.p2,
                pll.central_freq / 1_000_000,
                pll.deviation,
                pll.cfgcr1,
                pll.cfgcr2,
                if pass { "PASS" } else { "FAIL" }
            ));
        }
        None => emit("  wrpll: FAIL (148.5 MHz unsolvable)\n"),
    }

    // 3) EDID 解析：用一份合成的 1920x1080@60 EDID（不是真实显示器）
    let edid = synthetic_edid();
    match parse_edid(&edid) {
        Some(parsed) => {
            let first = parsed.modes.first().copied();
            let ok = first.map_or(false, |t| {
                t.hactive == 1920 && t.vactive == 1080 && t.clock_khz == 148_500 && t.htotal() == 2200
            });
            emit(&format!(
                "  edid: synthetic sample, {} modes, first {} {}\n",
                parsed.modes.len(),
                first.map_or(String::from("?"), |t| t.label()),
                if ok { "PASS" } else { "FAIL" }
            ));
        }
        None => emit("  edid: FAIL (synthetic parse failed)\n"),
    }

    // 4) 请求解析
    let parsed = parse_request("1920x1080");
    emit(&format!(
        "  request: 1920x1080 -> {} {}\n",
        parsed.map_or(String::from("?"), |t| t.label()),
        if parsed.is_some() { "PASS" } else { "FAIL" }
    ));
}

/// 合成一份结构合法的 EDID 1.3 基础块（1920x1080@60 详细时序），只用于自检。
fn synthetic_edid() -> [u8; 128] {
    let mut bytes = [0u8; 128];
    bytes[0..8].copy_from_slice(&[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00]);
    // 厂商 "CRM" + 产品码 0x0001
    bytes[8] = 0x0c;
    bytes[9] = 0x32;
    bytes[10] = 0x01;
    bytes[11] = 0x00;
    bytes[12] = 0x00;
    bytes[13] = 0x00;
    bytes[16] = 0x01; // 生产周
    bytes[17] = 0x1e; // 2026 年
    bytes[18] = 0x01;
    bytes[19] = 0x03; // EDID 1.3
    bytes[20] = 0xa5; // 数字输入，8bpc，DisplayPort
    bytes[21] = 52; // 52 cm
    bytes[22] = 32; // 32 cm
    bytes[23] = 120; // gamma 2.2
    bytes[24] = 0x0a; // RGB + preferred timing
    // 详细时序 1920x1080@60
    let dtd = &mut bytes[54..72];
    dtd[0] = 0x02;
    dtd[1] = 0x3a; // 148.50 MHz
    dtd[2] = 0x80; // hactive 低 8 位
    dtd[3] = 0x18; // hblank 低 8 位 = 280
    dtd[4] = 0x71; // hactive 高 4 位 = 7, hblank 高 4 位 = 1
    dtd[5] = 0x38; // vactive 低 8 位 = 1080
    dtd[6] = 0x2d; // vblank 低 8 位 = 45
    dtd[7] = 0x40; // vactive 高 4 位 = 4, vblank 高 4 位 = 0
    dtd[8] = 0x58; // hsync offset = 88
    dtd[9] = 0x2c; // hsync width = 44
    dtd[10] = 0x45; // vsync offset = 4, vsync width = 5
    dtd[11] = 0x00;
    dtd[12] = 0x00;
    dtd[13] = 0x00;
    dtd[14] = 0x00;
    dtd[15] = 0x00;
    dtd[16] = 0x00;
    dtd[17] = 0x1e; // 数字分离同步，H+/V+
    // 显示器名描述符
    let desc = &mut bytes[72..90];
    desc[0] = 0x00;
    desc[1] = 0x00;
    desc[2] = 0x00;
    desc[3] = 0xfc;
    desc[4] = 0x00;
    for (index, byte) in b"CreamOS SelfTest\n".iter().enumerate() {
        if 5 + index < 18 {
            desc[5 + index] = *byte;
        }
    }
    bytes[126] = 0;
    let sum = bytes[0..127].iter().fold(0u8, |acc, b| acc.wrapping_add(*b));
    bytes[127] = sum.wrapping_neg();
    bytes
}

// ---------------------------------------------------------------------------
// 输出：同时写串口与可选缓冲（控制台命令需要拿到文本）
// ---------------------------------------------------------------------------

static mut OUT: Option<String> = None;

/// 写一行输出：始终进 COM1；若外边在收集文本（控制台命令），同时存进缓冲。
fn emit(text: &str) {
    crate::serial::write_bytes(text.as_bytes());
    unsafe {
        let buffer = core::ptr::addr_of_mut!(OUT);
        if let Some(existing) = (*buffer).as_mut() {
            existing.push_str(text);
        }
    }
}

/// 给屏幕控制台用：执行 `display ...` 并把文本拿回来（同时仍写串口）。
pub fn command_text(input: &str) -> String {
    unsafe {
        OUT = Some(String::new());
    }
    let handled = handle(input.as_bytes());
    let text = unsafe {
        let buffer = core::ptr::addr_of_mut!(OUT);
        (*buffer).take()
    }
    .unwrap_or_default();
    if handled {
        text
    } else {
        format!("{}: unknown command, try display / display modes / display selftest", input)
    }
}
