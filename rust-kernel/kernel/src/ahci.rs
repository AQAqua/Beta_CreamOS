//! AHCI (SATA) 块设备驱动。
//!
//! 真机（Intel iMac 的 AHCI 控制器、QEMU 的 ich9-ahci）都走这一层。
//! 只实现轮询式 LBA48 READ/WRITE DMA，够文件管理器挂 FAT 用；不依赖中断。
//!
//! 结构：
//!   * 用 PCI 配置空间（0xCF8/0xCFC）找 class 0x0106 的控制器；
//!   * ABAR 指向的寄存器组通过物理内存窗口（physmap）访问；
//!   * 命令表、FIS、命令头都放在内核 .bss 里的对齐静态缓冲区，
//!     控制器用物理地址、CPU 用虚拟地址，两者相差 physmap 偏移。

use x86_64::instructions::port::Port;

pub const SECTOR: usize = 512;

// ---------------- PCI 配置空间 ----------------
const PCI_CONFIG_ADDR: u16 = 0x0CF8;
const PCI_CONFIG_DATA: u16 = 0x0CFC;

fn pci_read32(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
    let addr = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((off as u32) & 0xFC);
    unsafe {
        let mut a: Port<u32> = Port::new(PCI_CONFIG_ADDR);
        let mut d: Port<u32> = Port::new(PCI_CONFIG_DATA);
        a.write(addr);
        d.read()
    }
}

fn pci_write32(bus: u8, dev: u8, func: u8, off: u8, value: u32) {
    let addr = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((off as u32) & 0xFC);
    unsafe {
        let mut a: Port<u32> = Port::new(PCI_CONFIG_ADDR);
        let mut d: Port<u32> = Port::new(PCI_CONFIG_DATA);
        a.write(addr);
        d.write(value);
    }
}

// ---------------- AHCI 寄存器 ----------------
const REG_CAP: u64 = 0x00;
const REG_GHC: u64 = 0x04;
const REG_IS: u64 = 0x08;
const REG_PI: u64 = 0x0C;
const REG_PORTS: u64 = 0x100;
const PORT_STRIDE: u64 = 0x80;

const P_CLB: u64 = 0x00;
const P_CLBU: u64 = 0x04;
const P_FB: u64 = 0x08;
const P_FBU: u64 = 0x0C;
const P_IS: u64 = 0x10;
const P_IE: u64 = 0x14;
const P_CMD: u64 = 0x18;
const P_TFD: u64 = 0x20;
const P_SIG: u64 = 0x24;
const P_SSTS: u64 = 0x28;
const P_SCTL: u64 = 0x2C;
const P_SERR: u64 = 0x30;
const P_CI: u64 = 0x38;

const GHC_AE: u32 = 1 << 31;
const CMD_ST: u32 = 1 << 0;
const CMD_SUD: u32 = 1 << 1;
const CMD_POD: u32 = 1 << 2;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;
const TFD_BSY: u32 = 1 << 7;
const TFD_DRQ: u32 = 1 << 3;
const TFD_ERR: u32 = 1 << 0;
const IS_TFES: u32 = 1 << 30;
const SIGNATURE_ATA: u32 = 0x0000_0101;

const ATA_IDENTIFY: u8 = 0xEC;
const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;

// ---------------- DMA 缓冲区（.bss，页对齐） ----------------
#[repr(C, align(1024))]
struct CmdList([u8; 1024]);
static mut CMD_LIST: CmdList = CmdList([0; 1024]);

#[repr(C, align(256))]
struct FisBuf([u8; 256]);
static mut FIS_BUF: FisBuf = FisBuf([0; 256]);

#[repr(C, align(128))]
struct CmdTable([u8; 128 + 16]);
static mut CMD_TABLE: CmdTable = CmdTable([0; 128 + 16]);

#[repr(C, align(512))]
struct BounceBuf([u8; 512]);
static mut BOUNCE: BounceBuf = BounceBuf([0; 512]);

fn physmap() -> u64 {
    crate::storage::physical_memory_offset()
}

/// 把 .bss 里的 DMA 缓冲区虚拟地址翻译成控制器能用的物理地址。
///
/// 内核 image 映射在 0x10000_0000_000 这类段里，并不是 physmap 段，
/// 所以不能用 `virt - physical_memory_offset`（会下溢成垃圾物理地址），
/// 也不能用 `virt + physical_memory_offset` 访问（那是未映射的洞，必缺页）。
/// 统一走当前 CR3 的页表走查。
fn buf_phys(vaddr: u64) -> u64 {
    unsafe { crate::storage::virt_to_phys(vaddr) }
}


/// 把某个虚拟地址所在的页表项改成可写且不走缓存。
///
/// 引导器的 physmap 覆盖了物理地址空间，但 PCI MMIO 那一段是只读映射，
/// 直接向 ABAR 写寄存器会触发缺页（表现为三重故障、机器重启）。这里只改
/// 已有页表项的标志位，不新分配页表，风险最小。
fn make_mmio_writable(va: u64) -> Result<(), &'static str> {
    let offset = physmap();
    let cr3 = (unsafe { crate::arch::read_cr3() } & !0xFFF) + offset;
    let idx4 = (va >> 39) & 0x1FF;
    let idx3 = (va >> 30) & 0x1FF;
    let idx2 = (va >> 21) & 0x1FF;
    let idx1 = (va >> 12) & 0x1FF;
    const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
    // RW | PCD | PWT：可写、禁用缓存
    const EXTRA: u64 = 0x2 | 0x10 | 0x8;

    unsafe {
        let e4 = core::ptr::read_volatile((cr3 + idx4 * 8) as *const u64);
        if e4 & 1 == 0 {
            return Err("pml4 entry missing");
        }
        let pdpt = (e4 & ADDR_MASK) + offset;
        let e3 = core::ptr::read_volatile((pdpt + idx3 * 8) as *const u64);
        if e3 & 1 == 0 {
            return Err("pdpt entry missing");
        }
        let p3 = (pdpt + idx3 * 8) as *mut u64;
        if e3 & (1 << 7) != 0 {
            core::ptr::write_volatile(p3, e3 | EXTRA);
            core::arch::asm!("invlpg [{}]", in(reg) va);
            return Ok(());
        }
        let pd = (e3 & ADDR_MASK) + offset;
        let e2 = core::ptr::read_volatile((pd + idx2 * 8) as *const u64);
        if e2 & 1 == 0 {
            return Err("pd entry missing");
        }
        let p2 = (pd + idx2 * 8) as *mut u64;
        if e2 & (1 << 7) != 0 {
            core::ptr::write_volatile(p2, e2 | EXTRA);
            core::arch::asm!("invlpg [{}]", in(reg) va);
            return Ok(());
        }
        let pt = (e2 & ADDR_MASK) + offset;
        let e1 = core::ptr::read_volatile((pt + idx1 * 8) as *const u64);
        if e1 & 1 == 0 {
            return Err("pt entry missing");
        }
        core::ptr::write_volatile((pt + idx1 * 8) as *mut u64, e1 | EXTRA);
        core::arch::asm!("invlpg [{}]", in(reg) va);
    }
    Ok(())
}

unsafe fn rd(base: u64, off: u64) -> u32 {
    core::ptr::read_volatile((base + off) as *const u32)
}

unsafe fn wr(base: u64, off: u64, value: u32) {
    core::ptr::write_volatile((base + off) as *mut u32, value);
}

fn delay() {
    for _ in 0..1000 {
        core::hint::spin_loop();
    }
}

pub struct AhciDisk {
    abar: u64,      // 虚拟地址
    port: u32,
    sectors: u64,
    offset: u64,    // physmap 偏移
    cmd_list: u64,  // 物理
    fis: u64,       // 物理
    ct: u64,        // 物理
}

impl AhciDisk {
    fn port_base(&self) -> u64 {
        self.abar + REG_PORTS + (self.port as u64) * PORT_STRIDE
    }

    fn wait_idle(&self) -> Result<(), &'static str> {
        let pb = self.port_base();
        for _ in 0..5_000_000u32 {
            let tfd = unsafe { rd(pb, P_TFD) };
            if tfd & (TFD_BSY | TFD_DRQ) == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("port busy")
    }

    /// 发一条 LBA48 DMA 命令（一次 1 个扇区，走 512 字节 bounce）。
    fn command(&mut self, opcode: u8, lba: u64, count: u16, write: bool) -> Result<(), &'static str> {
        self.wait_idle()?;
        let pb = self.port_base();
        unsafe {
            wr(pb, P_IS, 0xFFFF_FFFF);
            wr(pb, P_SERR, 0xFFFF_FFFF);
        }

        // H2D register FIS（20 字节）
        let mut fis = [0u8; 20];
        fis[0] = 0x27;
        fis[1] = 0x80;
        fis[2] = opcode;
        fis[3] = 0;
        // H2D Register FIS：LBA 低 24 位在 [4..7)，高 24 位在 [8..11)
        fis[4] = (lba & 0xFF) as u8;
        fis[5] = ((lba >> 8) & 0xFF) as u8;
        fis[6] = ((lba >> 16) & 0xFF) as u8;
        fis[7] = 0x40;
        fis[8] = ((lba >> 24) & 0xFF) as u8;
        fis[9] = ((lba >> 32) & 0xFF) as u8;
        fis[10] = ((lba >> 40) & 0xFF) as u8;
        fis[11] = 0;
        fis[12] = (count & 0xFF) as u8;
        fis[13] = ((count >> 8) & 0xFF) as u8;
        fis[14] = 0;
        fis[15] = 0;
        unsafe {
            let dst = core::ptr::addr_of!(FIS_BUF) as *mut u8;
            for i in 0..20 {
                core::ptr::write_volatile(dst.add(i), fis[i]);
            }
        }

        // 命令表：CFIS 64 字节 + PRDT 从 0x80 开始
        let ct_virt = core::ptr::addr_of!(CMD_TABLE) as *mut u8;
        let bounce_phys = buf_phys(core::ptr::addr_of!(BOUNCE) as u64);
        unsafe {
            for i in 0..64 {
                core::ptr::write_volatile(ct_virt.add(i), 0);
            }
            for i in 0..20 {
                core::ptr::write_volatile(ct_virt.add(i), fis[i]);
            }
            let prdt = ct_virt.add(0x80);
            let dba_lo = bounce_phys as u32;
            let dba_hi = (bounce_phys >> 32) as u32;
            core::ptr::write_volatile(prdt as *mut u32, dba_lo);
            core::ptr::write_volatile(prdt.add(4) as *mut u32, dba_hi);
            core::ptr::write_volatile(prdt.add(8) as *mut u32, 0);
            // DBCI: 字节数 - 1，I 位不置（轮询）
            core::ptr::write_volatile(prdt.add(12) as *mut u32, (SECTOR as u32) - 1);
        }

        // 命令头（列表第 0 项）
        let cl_virt = core::ptr::addr_of!(CMD_LIST) as *mut u32;
        let ct_phys = self.ct;
        unsafe {
            let dw0 = 5u32 | if write { 1 << 6 } else { 0 } | (1 << 16);
            core::ptr::write_volatile(cl_virt.add(0), dw0);
            core::ptr::write_volatile(cl_virt.add(1), 0);
            core::ptr::write_volatile(cl_virt.add(2), ct_phys as u32);
            core::ptr::write_volatile(cl_virt.add(3), (ct_phys >> 32) as u32);
            core::ptr::write_volatile(cl_virt.add(4), 0);
            core::ptr::write_volatile(cl_virt.add(5), 0);
            core::ptr::write_volatile(cl_virt.add(6), 0);
            core::ptr::write_volatile(cl_virt.add(7), 0);
        }

        unsafe {
            wr(pb, P_CI, 1);
        }

        let mut done = false;
        for _ in 0..8_000_000u32 {
            let ci = unsafe { rd(pb, P_CI) };
            if ci & 1 == 0 {
                done = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !done {
            return Err("command timeout");
        }

        let is = unsafe { rd(pb, P_IS) };
        if is & IS_TFES != 0 {
            return Err("task file error");
        }
        let tfd = unsafe { rd(pb, P_TFD) };
        if tfd & TFD_ERR != 0 {
            return Err("device error");
        }
        Ok(())
    }

    fn identify(&mut self) -> Result<u64, &'static str> {
        unsafe {
            let b = core::ptr::addr_of!(BOUNCE) as *mut u8;
            for i in 0..SECTOR {
                core::ptr::write_volatile(b.add(i), 0);
            }
        }
        self.command(ATA_IDENTIFY, 0, 1, false)?;
        let b = core::ptr::addr_of!(BOUNCE) as *const u8;
        let mut capacity = 0u64;
        for word in 100..104usize {
            let lo = unsafe { core::ptr::read_volatile(b.add(word * 2)) } as u64;
            let hi = unsafe { core::ptr::read_volatile(b.add(word * 2 + 1)) } as u64;
            capacity |= (lo | (hi << 8)) << ((word - 100) * 16);
        }
        if capacity == 0 {
            // 退回旧的 28 位容量（words 60-61）
            let lo = unsafe { core::ptr::read_volatile(b.add(120)) } as u64;
            let hi = unsafe { core::ptr::read_volatile(b.add(121)) } as u64;
            capacity = lo | (hi << 8);
        }
        Ok(capacity)
    }

    fn bounce_virt(&self) -> *mut u8 {
        core::ptr::addr_of!(BOUNCE) as *mut u8
    }
}

impl crate::storage::BlockDevice for AhciDisk {
    fn read_blocks(&mut self, start: usize, buf: &mut [u8]) -> Result<(), &'static str> {
        let count = (buf.len() + SECTOR - 1) / SECTOR;
        for i in 0..count {
            let lba = (start + i) as u64;
            if lba >= self.sectors {
                return Err("sector out of range");
            }
            self.command(ATA_READ_DMA_EXT, lba, 1, false)?;
            let src = self.bounce_virt();
            let n = core::cmp::min(SECTOR, buf.len() - i * SECTOR);
            unsafe {
                for j in 0..n {
                    buf[i * SECTOR + j] = core::ptr::read_volatile(src.add(j));
                }
            }
        }
        Ok(())
    }

    fn write_blocks(&mut self, start: usize, buf: &[u8]) -> Result<(), &'static str> {
        let count = (buf.len() + SECTOR - 1) / SECTOR;
        for i in 0..count {
            let lba = (start + i) as u64;
            if lba >= self.sectors {
                return Err("sector out of range");
            }
            let dst = self.bounce_virt();
            let n = core::cmp::min(SECTOR, buf.len() - i * SECTOR);
            unsafe {
                for j in 0..n {
                    core::ptr::write_volatile(dst.add(j), buf[i * SECTOR + j]);
                }
                for j in n..SECTOR {
                    core::ptr::write_volatile(dst.add(j), 0);
                }
            }
            self.command(ATA_WRITE_DMA_EXT, lba, 1, true)?;
        }
        Ok(())
    }

    fn capacity(&self) -> u64 {
        self.sectors
    }
}

/// 探测 AHCI 控制器并初始化第一个 SATA 端口。
pub fn probe() -> Result<AhciDisk, &'static str> {
    let offset = physmap();
    if offset == 0 {
        return Err("physmap not ready");
    }

    let mut found: Option<(u8, u8, u8)> = None;
    'scan: for bus in 0..=255u8 {
        for dev in 0..32u8 {
            for func in 0..8u8 {
                let id = pci_read32(bus, dev, func, 0x00);
                if id == 0xFFFF_FFFF {
                    continue;
                }
                let class = pci_read32(bus, dev, func, 0x08);
                let base_class = (class >> 24) & 0xFF;
                let sub_class = (class >> 16) & 0xFF;
                if base_class == 0x01 && sub_class == 0x06 {
                    found = Some((bus, dev, func));
                    break 'scan;
                }
            }
        }
    }

    let (bus, dev, func) = match found {
        Some(v) => v,
        None => {
            crate::serial::write_str("AHCI: no controller\n");
            return Err("no AHCI controller");
        }
    };
    crate::serial::write_str("AHCI: pci ");
    crate::serial::write_u64(bus as u64);
    crate::serial::write_str(":");
    crate::serial::write_u64(dev as u64);
    crate::serial::write_str(".");
    crate::serial::write_u64(func as u64);
    crate::serial::write_str("\n");

    // 打开内存空间访问与 bus master
    let cmd = pci_read32(bus, dev, func, 0x04);
    pci_write32(bus, dev, func, 0x04, cmd | 0x2 | 0x4);

    // 打印全部 BAR，便于确认真机上 BAR 是否被固件分配
    crate::serial::write_str("AHCI: bars");
    for i in 0..6u8 {
        crate::serial::write_str(" ");
        crate::serial::write_u64(pci_read32(bus, dev, func, 0x10 + i * 4) as u64);
    }
    crate::serial::write_str("\n");

    // BAR5 = ABAR
    let bar5 = pci_read32(bus, dev, func, 0x24);
    let mut abar_phys = (bar5 & 0xFFFF_FFF0) as u64;
    if bar5 & 0x4 != 0 {
        let hi = pci_read32(bus, dev, func, 0x28) as u64;
        abar_phys |= hi << 32;
    }
    if abar_phys == 0 {
        return Err("ABAR is zero");
    }
    let abar = abar_phys + offset;
    crate::serial::write_str("AHCI: abar=");
    crate::serial::write_u64(abar_phys);
    crate::serial::write_str(" virt=");
    crate::serial::write_u64(abar);
    crate::serial::write_str("\n");

    unsafe {
        let cap = rd(abar, REG_CAP);
        crate::serial::write_str("AHCI: cap=");
        crate::serial::write_u64(cap as u64);
        crate::serial::write_str("\n");
        if cap == 0xFFFF_FFFF || cap == 0 {
            return Err("ABAR unreadable");
        }
        // 先只读，不写任何寄存器：确认 MMIO 真的映射到了控制器。
        let ghc = rd(abar, REG_GHC);
        let pi = rd(abar, REG_PI);
        crate::serial::write_str("AHCI: ghc=");
        crate::serial::write_u64(ghc as u64);
        crate::serial::write_str(" pi=");
        crate::serial::write_u64(pi as u64);
        crate::serial::write_str("\n");
        if pi == 0 || pi == 0xFFFF_FFFF {
            crate::serial::write_str("AHCI: MMIO not mapped\n");
            return Err("MMIO not mapped");
        }
        // 打开 AHCI 模式（先确保这段 MMIO 可写，否则写寄存器会缺页）
        match make_mmio_writable(abar) {
            Ok(()) => crate::serial::write_str("AHCI: mmio writable\n"),
            Err(e) => {
                crate::serial::write_str("AHCI: mmio ro (");
                crate::serial::write_str(e);
                crate::serial::write_str(")\n");
            }
        }
        let ghc = rd(abar, REG_GHC);
        // AE 已经由固件置上时不必重复写；写一次相同的值只为验证可写性。
        wr(abar, REG_GHC, ghc);
        crate::serial::write_str("AHCI: write test ok\n");
    }

    let pi = unsafe { rd(abar, REG_PI) };
    let mut chosen: Option<u32> = None;
    for port in 0..32u32 {
        if pi & (1 << port) == 0 {
            continue;
        }
        let pb = abar + REG_PORTS + (port as u64) * PORT_STRIDE;
        let sig = unsafe { rd(pb, P_SIG) };
        let ssts = unsafe { rd(pb, P_SSTS) };
        let det = ssts & 0xF;
        crate::serial::write_str("AHCI: port");
        crate::serial::write_u64(port as u64);
        crate::serial::write_str(" sig=");
        crate::serial::write_u64(sig as u64);
        crate::serial::write_str(" det=");
        crate::serial::write_u64(det as u64);
        crate::serial::write_str("\n");
        if sig == SIGNATURE_ATA && det == 3 {
            chosen = Some(port);
            break;
        }
    }
    let port = match chosen {
        Some(p) => p,
        None => {
            crate::serial::write_str("AHCI: no disk, pi=");
            crate::serial::write_u64(pi as u64);
            crate::serial::write_str("\n");
            return Err("no SATA disk attached");
        }
    };

    let cmd_list_phys = buf_phys(core::ptr::addr_of!(CMD_LIST) as u64);
    let fis_phys = buf_phys(core::ptr::addr_of!(FIS_BUF) as u64);
    let ct_phys = buf_phys(core::ptr::addr_of!(CMD_TABLE) as u64);

    // 清零命令结构
    unsafe {
        let cl = core::ptr::addr_of!(CMD_LIST) as *mut u8;
        for i in 0..1024 {
            core::ptr::write_volatile(cl.add(i), 0);
        }
        let fb = core::ptr::addr_of!(FIS_BUF) as *mut u8;
        for i in 0..256 {
            core::ptr::write_volatile(fb.add(i), 0);
        }
        let ct = core::ptr::addr_of!(CMD_TABLE) as *mut u8;
        for i in 0..(128 + 16) {
            core::ptr::write_volatile(ct.add(i), 0);
        }
    }

    let pb = abar + REG_PORTS + (port as u64) * PORT_STRIDE;

    // 停端口 → 装命令表 → 启动
    unsafe {
        let cmd = rd(pb, P_CMD);
        wr(pb, P_CMD, cmd & !CMD_ST);
        let mut waited = 0u32;
        while rd(pb, P_CMD) & CMD_CR != 0 && waited < 1_000_000 {
            waited += 1;
            core::hint::spin_loop();
        }
        let cmd = rd(pb, P_CMD);
        wr(pb, P_CMD, cmd & !CMD_FRE);
        waited = 0;
        while rd(pb, P_CMD) & CMD_FR != 0 && waited < 1_000_000 {
            waited += 1;
            core::hint::spin_loop();
        }

        wr(pb, P_CLB, cmd_list_phys as u32);
        wr(pb, P_CLBU, (cmd_list_phys >> 32) as u32);
        wr(pb, P_FB, fis_phys as u32);
        wr(pb, P_FBU, (fis_phys >> 32) as u32);

        wr(pb, P_SERR, 0xFFFF_FFFF);
        wr(pb, P_IS, 0xFFFF_FFFF);
        wr(pb, P_IE, 0);

        let cmd = rd(pb, P_CMD);
        wr(pb, P_CMD, cmd | CMD_FRE | CMD_POD | CMD_SUD);
        let cmd = rd(pb, P_CMD);
        wr(pb, P_CMD, cmd | CMD_ST);
    }
    delay();

    let mut disk = AhciDisk {
        abar,
        port,
        sectors: 0,
        offset,
        cmd_list: cmd_list_phys,
        fis: fis_phys,
        ct: ct_phys,
    };

    let sectors = disk.identify()?;
    if sectors == 0 {
        return Err("zero capacity");
    }
    disk.sectors = sectors;

    crate::serial::write_str("AHCI: port ");
    crate::serial::write_u64(port as u64);
    crate::serial::write_str(" sectors=");
    crate::serial::write_u64(sectors);
    crate::serial::write_str("\n");

    Ok(disk)
}
