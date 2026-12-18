//! vm.rs — 用户地址空间、页表与物理页管理。
//!
//! 这一层是 mmap / 共享内存 / 动态链接三件事的公共底座：
//!
//! * 每个 ring3 进程一份独立 PML4；内核半区（PML4[0..256]）从启动根表复制，
//!   用户半区（PML4[255]）按需建表。
//! * 所有物理页用 `Box<Page>` 持有（堆上稳定地址），页表项里写它的物理地址。
//! * 内核通过 `physical_memory_offset` 直接映射访问任何物理页，因此用户页的
//!   读写不依赖“当前 CR3 恰好是哪个进程”。
//!
//! 地址布局（全部落在 PML4[255] 用户半区，与 `cxx/creamos.ld` 一致）：
//!
//! | 区域   | 起始                       | 上限        | 用途                    |
//! |--------|----------------------------|-------------|-------------------------|
//! | 映像   | 0x0000_7f80_0000_0000      | +256 KiB    | ET_EXEC / 内嵌演示镜像  |
//! | 堆     | 0x0000_7f80_0040_0000      | +2 MiB      | sbrk                    |
//! | 栈     | 0x0000_7f80_0080_0000      | 32 页       | 向下增长                |
//! | mmap   | 0x0000_7f80_0100_0000      | +16 MiB     | 文件映射                |
//! | shm    | 0x0000_7f80_0200_0000      | +16 MiB     | 共享内存                |
//! | lib    | 0x0000_7f80_0300_0000      | +16 MiB     | 动态库（ET_DYN）        |

use alloc::alloc::{alloc_zeroed, handle_alloc_error};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::Layout;
use core::ptr;
use x86_64::registers::control::Cr3;

pub const PAGE_SIZE: usize = 4096;
pub const PAGE_MASK: u64 = 0x000f_ffff_ffff_f000;
pub const PRESENT: u64 = 1;
pub const WRITABLE: u64 = 1 << 1;
pub const USER: u64 = 1 << 2;
pub const HUGE_PAGE: u64 = 1 << 7;
pub const NO_EXECUTE: u64 = 1 << 63;
pub const USER_PML4_INDEX: usize = 255;

/// 映像基址，必须与 `rust-kernel/cxx/creamos.ld` 的 `CREAMOS_USER_BASE` 一致。
pub const IMAGE_BASE: u64 = 0x0000_7f80_0000_0000;
pub const IMAGE_LIMIT: u64 = IMAGE_BASE + 0x0004_0000; // 256 KiB
pub const HEAP_BASE: u64 = 0x0000_7f80_0040_0000;
pub const HEAP_LIMIT: u64 = HEAP_BASE + 0x0020_0000; // 2 MiB
pub const STACK_BASE: u64 = 0x0000_7f80_0080_0000;
pub const STACK_PAGES: usize = 32;
pub const STACK_TOP: u64 = STACK_BASE + (STACK_PAGES as u64) * (PAGE_SIZE as u64) - 16;
pub const MMAP_BASE: u64 = 0x0000_7f80_0100_0000;
pub const MMAP_LIMIT: u64 = MMAP_BASE + 0x0100_0000; // 16 MiB
pub const SHM_BASE: u64 = 0x0000_7f80_0200_0000;
pub const SHM_LIMIT: u64 = SHM_BASE + 0x0100_0000; // 16 MiB
pub const LIB_BASE: u64 = 0x0000_7f80_0300_0000;
pub const LIB_LIMIT: u64 = LIB_BASE + 0x0100_0000; // 16 MiB

/// 用户半区最低地址：syscall 校验用户指针时用。
pub const USER_MIN: u64 = IMAGE_BASE;
pub const USER_MAX: u64 = LIB_LIMIT;

#[repr(C, align(4096))]
pub struct Page {
    pub bytes: [u8; PAGE_SIZE],
}

#[repr(C, align(4096))]
pub struct PageTable {
    pub entries: [u64; 512],
}

pub fn zeroed_page() -> Box<Page> {
    unsafe {
        let layout = Layout::new::<Page>();
        let pointer = alloc_zeroed(layout) as *mut Page;
        if pointer.is_null() {
            handle_alloc_error(layout);
        }
        Box::from_raw(pointer)
    }
}

pub fn zeroed_table() -> Box<PageTable> {
    unsafe {
        let layout = Layout::new::<PageTable>();
        let pointer = alloc_zeroed(layout) as *mut PageTable;
        if pointer.is_null() {
            handle_alloc_error(layout);
        }
        Box::from_raw(pointer)
    }
}

/// 页表走查：把用户虚拟地址翻译成物理地址。命中 2 MiB / 1 GiB 大页时按大页
/// 对齐取基址，与 `proc` 旧实现一致。
pub unsafe fn walk(root: *const PageTable, phys_off: u64, virtual_address: u64) -> Option<u64> {
    let mut table = root;
    for shift in [39u64, 30, 21, 12] {
        let index = ((virtual_address >> shift) & 0x1ff) as usize;
        let entry = (*table).entries[index];
        if entry & PRESENT == 0 {
            return None;
        }
        if shift == 12 || entry & HUGE_PAGE != 0 {
            let alignment = (1u64 << shift) - 1;
            let base = (entry & PAGE_MASK) & !alignment;
            return Some(base + (virtual_address & alignment));
        }
        table = (phys_off + (entry & PAGE_MASK)) as *const PageTable;
    }
    None
}

pub fn flush_tlb() {
    let (frame, flags) = Cr3::read();
    unsafe { Cr3::write(frame, flags) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RegionKind {
    Image,
    Heap,
    Stack,
    File,
    Shm,
    Lib,
}

/// 一段用户映射的元数据（mmap 回写、shm 引用计数、诊断输出都靠它）。
pub struct Region {
    pub base: u64,
    pub len: u64,
    pub kind: RegionKind,
    pub writable: bool,
    pub executable: bool,
    /// 文件映射的路径（`/fat32/...`），其他类型为空。
    pub path: Option<String>,
    /// 文件原始长度（回写时只写这么多字节，不把页尾零写进文件）。
    pub file_len: usize,
    /// 共享映射（写回文件）。
    pub shared: bool,
    /// 该区域每一页的物理地址（shm 用于证明“同一物理页映射进多个进程”）。
    pub phys: Vec<u64>,
    /// shm 区域 id。
    pub shm_id: Option<u32>,
}

impl Region {
    pub fn end(&self) -> u64 {
        self.base + self.len
    }
}

/// 一个 ring3 进程的完整用户地址空间。
pub struct Space {
    phys_off: u64,
    kernel_root_physical: u64,
    root: Box<PageTable>,
    root_physical: u64,
    tables: Vec<Box<PageTable>>,
    pages: Vec<Box<Page>>,
    pub regions: Vec<Region>,
    /// sbrk 的当前 break。
    pub heap_next: u64,
    /// mmap 的下一块空闲地址。
    pub next_mmap: u64,
    /// shm 的下一块空闲地址。
    pub next_shm: u64,
    /// 动态库的下一块装载地址。
    pub next_lib: u64,
    /// 主程序与已装载动态库导出的符号（名字, 绝对地址）。
    pub exports: Vec<(String, u64)>,
    /// 已装载动态库：(名字, 装载基址)。dlopen 的 handle 就是基址。
    pub libraries: Vec<(String, u64)>,
}

impl Space {
    pub fn new(phys_off: u64, kernel_root_physical: u64) -> Result<Self, &'static str> {
        let kernel_root = (phys_off + kernel_root_physical) as *const PageTable;
        let mut root = zeroed_table();
        // 内核半区直接复制（含物理内存直接映射），用户半区清空后重建。
        unsafe {
            ptr::copy_nonoverlapping(
                ptr::addr_of!((*kernel_root).entries[0]),
                ptr::addr_of_mut!(root.entries[0]),
                512,
            );
        }
        root.entries[USER_PML4_INDEX] = 0;
        let root_virtual = &*root as *const PageTable as u64;
        let root_physical = unsafe { walk(kernel_root, phys_off, root_virtual) }
            .ok_or("cannot translate the process page table")?;
        Ok(Self {
            phys_off,
            kernel_root_physical,
            root,
            root_physical,
            tables: Vec::new(),
            pages: Vec::new(),
            regions: Vec::new(),
            heap_next: HEAP_BASE,
            next_mmap: MMAP_BASE,
            next_shm: SHM_BASE,
            next_lib: LIB_BASE,
            exports: Vec::new(),
            libraries: Vec::new(),
        })
    }

    pub fn root_physical(&self) -> u64 {
        self.root_physical
    }

    pub fn phys_off(&self) -> u64 {
        self.phys_off
    }

    fn kernel_root(&self) -> *const PageTable {
        (self.phys_off + self.kernel_root_physical) as *const PageTable
    }

    pub fn translate(&self, virtual_address: u64) -> Option<u64> {
        unsafe { walk(&*self.root, self.phys_off, virtual_address) }
    }

    /// 在用户半区建表并写入一个 4 KiB 叶项。
    pub fn map_page(
        &mut self,
        virtual_address: u64,
        physical_address: u64,
        writable: bool,
        executable: bool,
    ) -> Result<(), &'static str> {
        let kernel_root = self.kernel_root();
        let mut table: *mut PageTable = &mut *self.root;
        for shift in [39u64, 30, 21] {
            let index = ((virtual_address >> shift) & 0x1ff) as usize;
            let entry = unsafe { &mut (*table).entries[index] };
            if *entry & PRESENT == 0 {
                let mut fresh = zeroed_table();
                let fresh_virtual = &mut *fresh as *mut PageTable as u64;
                let fresh_physical = unsafe { walk(kernel_root, self.phys_off, fresh_virtual) }
                    .ok_or("cannot translate a fresh page table")?;
                let fresh_pointer = &mut *fresh as *mut PageTable;
                *entry = (fresh_physical & PAGE_MASK) | PRESENT | WRITABLE | USER;
                self.tables.push(fresh);
                table = fresh_pointer;
            } else {
                if *entry & USER == 0 || *entry & HUGE_PAGE != 0 {
                    return Err("user page-table path conflicts with an existing mapping");
                }
                table = (self.phys_off + (*entry & PAGE_MASK)) as *mut PageTable;
            }
        }
        let leaf = unsafe { &mut (*table).entries[((virtual_address >> 12) & 0x1ff) as usize] };
        if *leaf & PRESENT != 0 {
            return Err("user page address collision");
        }
        let mut flags = PRESENT | USER;
        if writable {
            flags |= WRITABLE;
        }
        if !executable {
            flags |= NO_EXECUTE;
        }
        *leaf = (physical_address & PAGE_MASK) | flags;
        Ok(())
    }

    /// 分配一页零页，返回 (物理地址, 内核虚拟地址)。
    pub fn alloc_page(&mut self) -> Result<(u64, u64), &'static str> {
        let page = zeroed_page();
        let virtual_address = &*page as *const Page as u64;
        let physical = unsafe { walk(self.kernel_root(), self.phys_off, virtual_address) }
            .ok_or("cannot translate a freshly allocated page")?;
        self.pages.push(page);
        Ok((physical, virtual_address))
    }

    /// 把数据写进已映射的用户地址（跨页）。
    pub fn write(&self, virtual_address: u64, data: &[u8]) -> Result<(), &'static str> {
        let mut written = 0usize;
        while written < data.len() {
            let address = virtual_address + written as u64;
            let physical = self.translate(address).ok_or("write to unmapped user page")?;
            let offset = (address & 0xfff) as usize;
            let amount = core::cmp::min(PAGE_SIZE - offset, data.len() - written);
            unsafe {
                ptr::copy_nonoverlapping(
                    data.as_ptr().add(written),
                    (self.phys_off + physical) as *mut u8,
                    amount,
                );
            }
            written += amount;
        }
        Ok(())
    }

    /// 从用户地址读出一段数据（跨页）。
    pub fn read_into(&self, virtual_address: u64, out: &mut [u8]) -> Result<(), &'static str> {
        let mut read = 0usize;
        while read < out.len() {
            let address = virtual_address + read as u64;
            let physical = self.translate(address).ok_or("read from unmapped user page")?;
            let offset = (address & 0xfff) as usize;
            let amount = core::cmp::min(PAGE_SIZE - offset, out.len() - read);
            unsafe {
                ptr::copy_nonoverlapping(
                    (self.phys_off + physical) as *const u8,
                    out.as_mut_ptr().add(read),
                    amount,
                );
            }
            read += amount;
        }
        Ok(())
    }

    /// 从用户地址读一个以 NUL 结尾的字符串（最多 `max` 字节）。
    pub fn read_c_string(&self, virtual_address: u64, max: usize) -> Result<String, &'static str> {
        let mut bytes = Vec::with_capacity(max);
        for index in 0..max {
            let mut byte = [0u8; 1];
            self.read_into(virtual_address + index as u64, &mut byte)?;
            if byte[0] == 0 {
                break;
            }
            bytes.push(byte[0]);
        }
        core::str::from_utf8(&bytes)
            .map(|text| String::from(text))
            .map_err(|_| "user string is not UTF-8")
    }

    /// 整段地址是否都已映射（写系统调用校验用户缓冲区用）。
    pub fn range_mapped(&self, virtual_address: u64, length: usize) -> bool {
        if length == 0 || virtual_address < USER_MIN || virtual_address >= USER_MAX {
            return false;
        }
        let end = match virtual_address.checked_add(length as u64) {
            Some(end) => end,
            None => return false,
        };
        if end > USER_MAX {
            return false;
        }
        let mut address = virtual_address & PAGE_MASK;
        while address < end {
            if self.translate(address).is_none() {
                return false;
            }
            address += PAGE_SIZE as u64;
        }
        true
    }

    /// 在指定基址映射 `count` 页零页，返回每页物理地址。
    pub fn map_zero_pages(
        &mut self,
        base: u64,
        count: usize,
        writable: bool,
        executable: bool,
        kind: RegionKind,
    ) -> Result<Vec<u64>, &'static str> {
        let mut physical_pages = Vec::with_capacity(count);
        for index in 0..count {
            let (physical, _) = self.alloc_page()?;
            self.map_page(base + (index * PAGE_SIZE) as u64, physical, writable, executable)?;
            physical_pages.push(physical);
        }
        flush_tlb();
        self.regions.push(Region {
            base,
            len: (count * PAGE_SIZE) as u64,
            kind,
            writable,
            executable,
            path: None,
            file_len: 0,
            shared: false,
            phys: physical_pages.clone(),
            shm_id: None,
        });
        Ok(physical_pages)
    }

    /// 映射一段已经存在的物理页（共享内存）。
    pub fn map_shared_pages(
        &mut self,
        base: u64,
        physical_pages: &[u64],
        writable: bool,
        shm_id: u32,
    ) -> Result<(), &'static str> {
        for (index, physical) in physical_pages.iter().enumerate() {
            self.map_page(base + (index * PAGE_SIZE) as u64, *physical, writable, false)?;
        }
        flush_tlb();
        self.regions.push(Region {
            base,
            len: (physical_pages.len() * PAGE_SIZE) as u64,
            kind: RegionKind::Shm,
            writable,
            executable: false,
            path: None,
            file_len: 0,
            shared: true,
            phys: physical_pages.to_vec(),
            shm_id: Some(shm_id),
        });
        Ok(())
    }

    /// 深拷贝用户半区（fork 用）：逐页复制物理内容，区域元数据一并继承。
    /// 不做 CoW —— 语义正确（父子写各自副本、互不影响），代价是父子各占一份内存。
    /// 共享内存区（RegionKind::Shm）按 POSIX 语义保持同一批物理页，不复制内容。
    pub fn clone_user(&self) -> Result<Space, &'static str> {
        let mut child = Space::new(self.phys_off, self.kernel_root_physical)?;
        child.heap_next = self.heap_next;
        child.next_mmap = self.next_mmap;
        child.next_shm = self.next_shm;
        child.next_lib = self.next_lib;
        child.exports = self.exports.clone();
        child.libraries = self.libraries.clone();
        for region in self.regions.iter() {
            if region.kind == RegionKind::Shm {
                child.map_shared_pages(
                    region.base,
                    &region.phys,
                    region.writable,
                    region.shm_id.unwrap_or(0),
                )?;
                continue;
            }
            let pages = (region.len as usize) / PAGE_SIZE;
            crate::serial::write_str("clone_user: region base=");
            crate::serial::write_u64(region.base);
            crate::serial::write_str(" len=");
            crate::serial::write_u64(region.len);
            crate::serial::write_str(" pages=");
            crate::serial::write_u64(pages as u64);
            crate::serial::write_str("\n");
            let mut physical_pages = Vec::with_capacity(pages);
            for index in 0..pages {
                let virtual_address = region.base + (index * PAGE_SIZE) as u64;
                let (physical, _) = child.alloc_page()?;
                child.map_page(
                    virtual_address,
                    physical,
                    region.writable,
                    region.executable,
                )?;
                if let Some(source) = self.translate(virtual_address) {
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            (self.phys_off + source) as *const u8,
                            (child.phys_off + physical) as *mut u8,
                            PAGE_SIZE,
                        );
                    }
                }
                physical_pages.push(physical);
            }
            child.regions.push(Region {
                base: region.base,
                len: region.len,
                kind: region.kind,
                writable: region.writable,
                executable: region.executable,
                path: region.path.clone(),
                file_len: region.file_len,
                shared: region.shared,
                phys: physical_pages,
                shm_id: region.shm_id,
            });
        }
        flush_tlb();
        for region in child.regions.iter() {
            crate::serial::write_str("clone_user: child base=");
            crate::serial::write_u64(region.base);
            crate::serial::write_str(" phys0=");
            crate::serial::write_u64(child.translate(region.base).unwrap_or(u64::MAX));
            crate::serial::write_str("\n");
        }
        Ok(child)
    }

    /// 解除一段映射（只清叶项；中间页表留到进程退出统一回收）。
    pub fn unmap(&mut self, base: u64) -> bool {
        let Some(index) = self.regions.iter().position(|region| region.base == base) else {
            return false;
        };
        let region = self.regions.remove(index);
        let mut address = region.base;
        while address < region.end() {
            let table = self.leaf_table(address);
            if let Some(table) = table {
                unsafe {
                    (*table).entries[((address >> 12) & 0x1ff) as usize] = 0;
                }
            }
            address += PAGE_SIZE as u64;
        }
        flush_tlb();
        true
    }

    fn leaf_table(&self, virtual_address: u64) -> Option<*mut PageTable> {
        let mut table: *mut PageTable = core::ptr::addr_of!(*self.root) as *mut PageTable;
        for shift in [39u64, 30, 21] {
            let index = ((virtual_address >> shift) & 0x1ff) as usize;
            let entry = unsafe { (*table).entries[index] };
            if entry & PRESENT == 0 {
                return None;
            }
            table = (self.phys_off + (entry & PAGE_MASK)) as *mut PageTable;
        }
        Some(table)
    }

    pub fn region_containing(&self, address: u64) -> Option<&Region> {
        self.regions
            .iter()
            .find(|region| address >= region.base && address < region.end())
    }

    /// sbrk：返回旧的 break。
    pub fn sbrk(&mut self, delta: i64) -> Result<u64, &'static str> {
        let old_break = self.heap_next;
        if delta < 0 {
            return Err("sbrk does not support shrinking the heap");
        }
        let requested = old_break
            .checked_add(delta as u64)
            .ok_or("sbrk break address overflow")?;
        if requested > HEAP_LIMIT {
            return Err("sbrk would exceed the 2 MiB guest heap");
        }
        let mut address = old_break;
        while address < requested {
            let (physical, _) = self.alloc_page()?;
            self.map_page(address, physical, true, false)?;
            if let Some(region) = self
                .regions
                .iter_mut()
                .find(|region| region.kind == RegionKind::Heap)
            {
                region.len += PAGE_SIZE as u64;
                region.phys.push(physical);
            } else {
                self.regions.push(Region {
                    base: old_break,
                    len: PAGE_SIZE as u64,
                    kind: RegionKind::Heap,
                    writable: true,
                    executable: false,
                    path: None,
                    file_len: 0,
                    shared: false,
                    phys: alloc::vec![physical],
                    shm_id: None,
                });
            }
            address += PAGE_SIZE as u64;
        }
        if requested != old_break {
            flush_tlb();
        }
        self.heap_next = requested;
        Ok(old_break)
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        // 共享内存的物理页由全局注册表持有；这里只把附加计数还回去。
        for region in &self.regions {
            if let Some(id) = region.shm_id {
                crate::mmap::detach_shm(id);
            }
        }
    }
}
