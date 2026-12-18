//! CreamOS C++ 程序兼容层：ELF64 装载器 + ring3 运行通路。
//!
//! 为什么单独一个模块：`userland::run_program` 只接受“单页平铺镜像”，而
//! clang++ 产出的是多 `PT_LOAD` 段的真 ELF；`proc::syscall` 又把 write 的可
//! 写范围限死在 `CODE_VA`/`DATA_VA` 两页内。两处都不适合直接改（有并发任务
//! 正在动仓库），所以这里用新模块自带一套页表与 syscall 分发，只对
//! `userland.rs` 做加法式接线。
//!
//! 地址布局（全部落在 PML4[255] 用户半区，与 `userland` 同一套根表）：
//!
//! | 区域  | 起始                       | 上限          | 说明                     |
//! |-------|----------------------------|---------------|--------------------------|
//! | 映像  | 0x0000_7f80_0000_0000      | +256 KiB      | ELF 的 PT_LOAD 段        |
//! | 堆    | 0x0000_7f80_0040_0000      | +2 MiB        | SYS_SBRK 按需扩页        |
//! | 栈    | 0x0000_7f80_0080_0000      | 32 页 = 128KiB| 向下增长                 |
//!
//! 关键约束：本内核的 #PF / #GP / #UD 处理全部是 `halt_forever()`，所以
//! **所有会被访问的页必须在进入 ring3 之前就映射好**，不能靠缺页按需补。

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use spin::Mutex;
use x86_64::registers::control::Cr3;

const PAGE_SIZE: usize = 4096;
const PAGE_MASK: u64 = 0x000f_ffff_ffff_f000;
const PRESENT: u64 = 1;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const NO_EXECUTE: u64 = 1 << 63;
const USER_PML4_INDEX: usize = 255;

/// 映像基址，必须与 `rust-kernel/cxx/creamos.ld` 里的 `CREAMOS_USER_BASE` 一致。
pub const IMAGE_BASE: u64 = 0x0000_7f80_0000_0000;
const IMAGE_LIMIT: u64 = IMAGE_BASE + 0x0004_0000; // 256 KiB
const HEAP_BASE: u64 = 0x0000_7f80_0040_0000;
const HEAP_LIMIT: u64 = HEAP_BASE + 0x0020_0000; // 2 MiB
const STACK_BASE: u64 = 0x0000_7f80_0080_0000;
const STACK_PAGES: usize = 32;
const STACK_TOP: u64 = STACK_BASE + (STACK_PAGES as u64) * (PAGE_SIZE as u64) - 16;

/// guest 单次 write 的上限（运行时按这个值分片）。
pub const MAX_WRITE: usize = 4096;

pub const SYS_WRITE: u64 = 1;
pub const SYS_EXIT: u64 = 2;
pub const SYS_GET_TICKS: u64 = 3;
pub const SYS_YIELD: u64 = 4;
pub const SYS_GETPID: u64 = 5;
pub const SYS_SBRK: u64 = 6;

#[repr(C, align(4096))]
struct Page([u8; PAGE_SIZE]);

#[repr(C, align(4096))]
struct PageTable {
    entries: [u64; 512],
}

impl PageTable {
    fn new() -> Box<Self> {
        Box::new(PageTable {
            entries: [0; 512],
        })
    }
}

/// 一个 guest 进程的完整地址空间状态。用全局 `Mutex` 持有，是因为
/// `SYS_SBRK` 在 ring3 运行期间需要往同一份页表里追加页。
struct AddressSpace {
    tables: Vec<Box<PageTable>>,
    image: Vec<Box<Page>>,
    stack: Vec<Box<Page>>,
    heap: Vec<Box<Page>>,
    image_lo: u64,
    image_hi: u64,
    heap_next: u64,
    phys_off: u64,
}

static SPACE: Mutex<Option<AddressSpace>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static EXIT_CODE: AtomicU64 = AtomicU64::new(u64::MAX);
static GUEST_PID: AtomicU64 = AtomicU64::new(0);

/// `user_syscall_dispatch` 用它判断是否要走 C++ guest 的通路。
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

fn indices(virtual_address: u64) -> (usize, usize, usize, usize) {
    (
        ((virtual_address >> 39) & 0x1ff) as usize,
        ((virtual_address >> 30) & 0x1ff) as usize,
        ((virtual_address >> 21) & 0x1ff) as usize,
        ((virtual_address >> 12) & 0x1ff) as usize,
    )
}

unsafe fn active_root(physical_memory_offset: u64) -> Result<*mut PageTable, &'static str> {
    let root_physical = Cr3::read().0.start_address().as_u64();
    let root_virtual = physical_memory_offset
        .checked_add(root_physical)
        .ok_or("root page-table address overflow")?;
    Ok(root_virtual as *mut PageTable)
}

/// 把内核虚拟地址换算成物理地址（用于 `Box<Page>` 这类堆缓冲区）。
unsafe fn translate_virtual(virtual_address: u64, physical_memory_offset: u64) -> Option<u64> {
    let root = active_root(physical_memory_offset).ok()?;
    let mut table = root;
    for level in 0..4 {
        let (p4, p3, p2, p1) = indices(virtual_address);
        let index = match level {
            0 => p4,
            1 => p3,
            2 => p2,
            _ => p1,
        };
        let entry = ptr::read_volatile(&(*table).entries[index]);
        if entry & PRESENT == 0 {
            return None;
        }
        if level == 3 {
            return Some((entry & PAGE_MASK) | (virtual_address & 0xfff));
        }
        table = physical_memory_offset.checked_add(entry & PAGE_MASK)? as *mut PageTable;
    }
    None
}

unsafe fn flush_tlb() {
    let (frame, flags) = Cr3::read();
    Cr3::write(frame, flags);
}

/// 往 PML4[255] 子树里按需建表，返回最后一级（P1）表指针。
unsafe fn walk_to_p1(
    root: *mut PageTable,
    physical_memory_offset: u64,
    virtual_address: u64,
    tables: &mut Vec<Box<PageTable>>,
) -> Result<*mut PageTable, &'static str> {
    let (p4, p3, p2, _) = indices(virtual_address);
    if p4 != USER_PML4_INDEX {
        return Err("virtual address is outside the ring3 image window");
    }

    // 自下而上依次保证 p4 → p3 → p2 → p1 存在。
    let levels = [p4, p3, p2];
    let mut table = root;
    for &index in levels.iter() {
        let slot = ptr::addr_of_mut!((*table).entries[index]);
        let mut entry = ptr::read_volatile(slot);
        if entry & PRESENT == 0 {
            let fresh = PageTable::new();
            let physical = translate_virtual(&*fresh as *const PageTable as u64, physical_memory_offset)
                .ok_or("cannot translate a fresh page table")?;
            entry = (physical & PAGE_MASK) | PRESENT | WRITABLE | USER;
            ptr::write_volatile(slot, entry);
            table = &*fresh as *const PageTable as *mut PageTable;
            tables.push(fresh);
        } else {
            table = physical_memory_offset
                .checked_add(entry & PAGE_MASK)
                .ok_or("page-table address overflow")? as *mut PageTable;
        }
    }
    Ok(table)
}

unsafe fn map_page(
    root: *mut PageTable,
    physical_memory_offset: u64,
    virtual_address: u64,
    backing_physical: u64,
    writable: bool,
    executable: bool,
    tables: &mut Vec<Box<PageTable>>,
) -> Result<(), &'static str> {
    let p1 = walk_to_p1(root, physical_memory_offset, virtual_address, tables)?;
    let (_, _, _, index) = indices(virtual_address);
    let mut entry = (backing_physical & PAGE_MASK) | PRESENT | USER;
    if writable {
        entry |= WRITABLE;
    }
    if !executable {
        entry |= NO_EXECUTE;
    }
    ptr::write_volatile(ptr::addr_of_mut!((*p1).entries[index]), entry);
    Ok(())
}

#[repr(C)]
struct Elf64Ehdr {
    e_ident: [u8; 16],
    e_type: u16,
    e_machine: u16,
    e_version: u32,
    e_entry: u64,
    e_phoff: u64,
    e_shoff: u64,
    e_flags: u32,
    e_ehsize: u16,
    e_phentsize: u16,
    e_phnum: u16,
    e_shentsize: u16,
    e_shnum: u16,
    e_shstrndx: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Elf64Phdr {
    p_type: u32,
    p_flags: u32,
    p_offset: u64,
    p_vaddr: u64,
    p_paddr: u64,
    p_filesz: u64,
    p_memsz: u64,
    p_align: u64,
}

const PT_LOAD: u32 = 1;
const PF_X: u32 = 1;
const PF_W: u32 = 2;

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let raw = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([raw[0], raw[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let raw = bytes.get(offset..offset + 8)?;
    let mut value = [0u8; 8];
    value.copy_from_slice(raw);
    Some(u64::from_le_bytes(value))
}

struct ParsedElf {
    entry: u64,
    segments: Vec<Elf64Phdr>,
}

fn parse_elf(image: &[u8]) -> Result<ParsedElf, &'static str> {
    if image.len() < 64 || &image[0..4] != b"\x7fELF" {
        return Err("not an ELF file");
    }
    if image[4] != 2 {
        return Err("only 64-bit ELF images are supported");
    }
    if image[5] != 1 {
        return Err("only little-endian ELF images are supported");
    }
    let e_type = read_u16(image, 16).ok_or("truncated ELF header")?;
    let e_machine = read_u16(image, 18).ok_or("truncated ELF header")?;
    if e_type != 2 {
        return Err("only ET_EXEC images are supported (static, no relocation)");
    }
    if e_machine != 0x3e {
        return Err("elf machine is not x86_64");
    }
    let entry = read_u64(image, 24).ok_or("truncated ELF header")?;
    let phoff = read_u64(image, 32).ok_or("truncated ELF header")? as usize;
    let phentsize = read_u16(image, 54).ok_or("truncated ELF header")? as usize;
    let phnum = read_u16(image, 56).ok_or("truncated ELF header")? as usize;
    if phentsize < 56 {
        return Err("unexpected program-header entry size");
    }

    let mut segments = Vec::new();
    for index in 0..phnum {
        let base = phoff + index * phentsize;
        let p_type = read_u32(image, base).ok_or("truncated program header")?;
        if p_type != PT_LOAD {
            continue;
        }
        let p_flags = read_u32(image, base + 4).ok_or("truncated program header")?;
        let p_offset = read_u64(image, base + 8).ok_or("truncated program header")?;
        let p_vaddr = read_u64(image, base + 16).ok_or("truncated program header")?;
        let p_filesz = read_u64(image, base + 32).ok_or("truncated program header")?;
        let p_memsz = read_u64(image, base + 40).ok_or("truncated program header")?;
        if p_memsz == 0 {
            continue;
        }
        if p_offset.checked_add(p_filesz).ok_or("program header overflow")? > image.len() as u64 {
            return Err("PT_LOAD points past the end of the image");
        }
        if p_vaddr < IMAGE_BASE || p_vaddr.saturating_add(p_memsz) > IMAGE_LIMIT {
            return Err("PT_LOAD segment falls outside the ring3 image window");
        }
        segments.push(Elf64Phdr {
            p_type,
            p_flags,
            p_offset,
            p_vaddr,
            p_paddr: 0,
            p_filesz,
            p_memsz,
            p_align: 0,
        });
    }
    if segments.is_empty() {
        return Err("ELF image has no loadable segments");
    }
    let entry_ok = segments
        .iter()
        .any(|s| entry >= s.p_vaddr && entry < s.p_vaddr + s.p_memsz);
    if !entry_ok {
        return Err("entry point is not inside any loadable segment");
    }
    Ok(ParsedElf { entry, segments })
}

/// 把 ELF 的 PT_LOAD 段逐页复制到新分配的物理页上，并建立映射。
fn build_image(
    elf: &ParsedElf,
    image: &[u8],
    physical_memory_offset: u64,
    root: *mut PageTable,
    space: &mut AddressSpace,
) -> Result<(), &'static str> {
    // 同一页可能被多个段共享（例如 .text 与 .rodata 同页），先按页合并。
    let mut pages: Vec<(u64, bool, bool)> = Vec::new(); // (页基址, 可写, 可执行)
    for segment in &elf.segments {
        let start = segment.p_vaddr & PAGE_MASK;
        let end = (segment.p_vaddr + segment.p_memsz + (PAGE_SIZE as u64 - 1)) & PAGE_MASK;
        let mut address = start;
        while address < end {
            let writable = segment.p_flags & PF_W != 0;
            let executable = segment.p_flags & PF_X != 0;
            if let Some(existing) = pages.iter_mut().find(|entry| entry.0 == address) {
                existing.1 |= writable;
                existing.2 |= executable;
            } else {
                pages.push((address, writable, executable));
            }
            address += PAGE_SIZE as u64;
        }
    }

    // 按页装入：先清零，再拷贝落在该页内的文件字节（.bss 部分自然保持为 0）。
    let mut lowest = u64::MAX;
    let mut highest = 0u64;
    for &(page_address, writable, executable) in pages.iter() {
        let page = Box::new(Page([0u8; PAGE_SIZE]));
        let destination = &page.0 as *const u8 as *mut u8;
        for segment in &elf.segments {
            let seg_start = segment.p_vaddr;
            let seg_end = segment.p_vaddr + segment.p_filesz;
            if seg_start >= seg_end {
                continue;
            }
            let page_start = page_address;
            let page_end = page_address + PAGE_SIZE as u64;
            let copy_start = seg_start.max(page_start);
            let copy_end = seg_end.min(page_end);
            if copy_start >= copy_end {
                continue;
            }
            let source_offset = (segment.p_offset + (copy_start - seg_start)) as usize;
            let destination_offset = (copy_start - page_start) as usize;
            let length = (copy_end - copy_start) as usize;
            unsafe {
                ptr::copy_nonoverlapping(
                    image.as_ptr().add(source_offset),
                    destination.add(destination_offset),
                    length,
                );
            }
        }
        let physical = unsafe {
            translate_virtual(destination as u64, physical_memory_offset)
                .ok_or("cannot translate an image page")?
        };
        unsafe {
            map_page(
                root,
                physical_memory_offset,
                page_address,
                physical,
                writable,
                executable,
                &mut space.tables,
            )?;
        }
        lowest = lowest.min(page_address);
        highest = highest.max(page_address + PAGE_SIZE as u64);
        space.image.push(page);
    }

    if lowest != IMAGE_BASE {
        return Err("the first PT_LOAD segment must start at the image base");
    }
    space.image_lo = lowest;
    space.image_hi = highest;
    Ok(())
}

fn map_stack(
    physical_memory_offset: u64,
    root: *mut PageTable,
    space: &mut AddressSpace,
) -> Result<(), &'static str> {
    for index in 0..STACK_PAGES {
        let address = STACK_BASE + (index as u64) * (PAGE_SIZE as u64);
        let page = Box::new(Page([0u8; PAGE_SIZE]));
        let pointer = &page.0 as *const u8 as u64;
        let physical = unsafe {
            translate_virtual(pointer, physical_memory_offset).ok_or("cannot translate a stack page")?
        };
        unsafe {
            map_page(
                root,
                physical_memory_offset,
                address,
                physical,
                true,
                false,
                &mut space.tables,
            )?;
        }
        space.stack.push(page);
    }
    Ok(())
}

/// 真正把 guest 拉进 ring3 并等它自己 `SYS_EXIT`。
///
/// # 安全
/// `image` 必须是可信的 ELF（和 `userland::run_program` 同一信任模型：
/// 目前没有逐进程的故障隔离，guest 触发 #PF/#UD 会让整机停下）。
pub fn run_elf(image: &[u8], name: &str) -> Result<u64, &'static str> {
    if ACTIVE.swap(true, Ordering::AcqRel) {
        return Err("another C++ guest is already running");
    }
    let guard = ActiveGuard;

    let result = run_elf_inner(image, name);
    drop(guard);
    result
}

struct ActiveGuard;

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        // 清掉 PML4[255] 并让缓存的表项失效；AddressSpace 本身被 take 出来
        // 后自然掉落，物理页回到内核堆。
        let mut slot = SPACE.lock();
        let taken = slot.take();
        drop(slot);
        if let Some(space) = taken {
            unsafe {
                if let Ok(root) = active_root(space.phys_off) {
                    ptr::write_volatile(&mut (*root).entries[USER_PML4_INDEX], 0);
                    flush_tlb();
                }
            }
            drop(space);
        }
        ACTIVE.store(false, Ordering::Release);
    }
}

fn run_elf_inner(image: &[u8], name: &str) -> Result<u64, &'static str> {
    let physical_memory_offset = crate::userland::physical_memory_offset()
        .ok_or("ring3 support is not initialised (no physical-memory offset)")?;
    let (user_code, user_data) =
        crate::userland::user_selectors().ok_or("ring3 selectors are not installed")?;

    let elf = parse_elf(image)?;

    let root = unsafe { active_root(physical_memory_offset)? };
    let occupied = unsafe { ptr::read_volatile(&(*root).entries[USER_PML4_INDEX]) };
    if occupied != 0 {
        return Err("the ring3 address window is already in use");
    }

    let mut space = AddressSpace {
        tables: Vec::new(),
        image: Vec::new(),
        stack: Vec::new(),
        heap: Vec::new(),
        image_lo: IMAGE_BASE,
        image_hi: IMAGE_BASE,
        heap_next: HEAP_BASE,
        phys_off: physical_memory_offset,
    };

    build_image(&elf, image, physical_memory_offset, root, &mut space)?;
    map_stack(physical_memory_offset, root, &mut space)?;
    unsafe { flush_tlb() };

    EXIT_CODE.store(u64::MAX, Ordering::Release);
    GUEST_PID.store(1, Ordering::Release);

    let heap_base = space.heap_next;
    let image_hi = space.image_hi;
    let image_lo = space.image_lo;
    *SPACE.lock() = Some(space);

    crate::serial::write_str("[cxx] loading \"");
    crate::serial::write_str(name);
    crate::serial::write_str("\": entry ");
    crate::serial::write_hex(elf.entry);
    crate::serial::write_str(", image ");
    crate::serial::write_hex(image_lo);
    crate::serial::write_str("..");
    crate::serial::write_hex(image_hi);
    crate::serial::write_str(", heap ");
    crate::serial::write_hex(heap_base);
    crate::serial::write_str(", stack_top ");
    crate::serial::write_hex(STACK_TOP + 16);
    crate::serial::write_str("\n");

    unsafe {
        crate::userland::enter_user_mode(elf.entry, STACK_TOP, user_code as u64, user_data as u64);
    }

    let code = EXIT_CODE.load(Ordering::Acquire);
    if code == u64::MAX {
        return Err("the guest returned without SYS_EXIT");
    }
    Ok(code)
}

/// `user_syscall_dispatch` 的转发目标。返回值语义与 `userland` 一致：
/// 0 = 继续跑 guest，1 = 回到内核。
pub fn dispatch(frame: *mut crate::userland::SyscallFrame) -> u64 {
    if frame.is_null() {
        return 1;
    }
    let frame = unsafe { &mut *frame };
    match frame.rax {
        SYS_WRITE => {
            let descriptor = frame.rdi;
            let address = frame.rsi;
            let length = usize::try_from(frame.rdx).unwrap_or(usize::MAX);
            if !matches!(descriptor, 1 | 2) || length > MAX_WRITE {
                frame.rax = u64::MAX;
                return 0;
            }
            let Some(end) = address.checked_add(length as u64) else {
                frame.rax = u64::MAX;
                return 0;
            };
            let in_range = {
                let slot = SPACE.lock();
                match slot.as_ref() {
                    Some(space) => {
                        (address >= space.image_lo && end <= space.image_hi)
                            || (address >= HEAP_BASE && end <= space.heap_next)
                            || (address >= STACK_BASE && end <= STACK_TOP)
                    }
                    None => false,
                }
            };
            if !in_range {
                frame.rax = u64::MAX;
                return 0;
            }
            if length != 0 {
                let bytes = unsafe { core::slice::from_raw_parts(address as *const u8, length) };
                crate::serial::write_bytes(bytes);
            }
            frame.rax = length as u64;
            0
        }
        SYS_EXIT => {
            EXIT_CODE.store(frame.rdi, Ordering::Release);
            1
        }
        SYS_GET_TICKS => {
            frame.rax = crate::interrupts::ticks();
            0
        }
        SYS_GETPID => {
            frame.rax = GUEST_PID.load(Ordering::Acquire);
            0
        }
        SYS_YIELD => {
            // guest 只有一个线程，yield 就是直接返回。
            frame.rax = 0;
            0
        }
        SYS_SBRK => {
            let delta = frame.rdi as i64;
            frame.rax = sbrk(delta).unwrap_or(u64::MAX);
            0
        }
        _ => {
            frame.rax = u64::MAX;
            0
        }
    }
}

/// 经典的 `sbrk(2)`：返回**旧的** break；`delta` 可为 0（只查询）。
fn sbrk(delta: i64) -> Result<u64, &'static str> {
    let mut slot = SPACE.lock();
    let space = slot.as_mut().ok_or("no active C++ guest address space")?;
    let old_break = space.heap_next;
    if delta < 0 {
        return Err("sbrk does not support shrinking the heap");
    }
    let requested = old_break
        .checked_add(delta as u64)
        .ok_or("sbrk break address overflow")?;
    if requested > HEAP_LIMIT {
        return Err("sbrk would exceed the 2 MiB guest heap");
    }
    let root = unsafe { active_root(space.phys_off)? };
    let mut address = old_break;
    while address < requested {
        let page = Box::new(Page([0u8; PAGE_SIZE]));
        let pointer = &page.0 as *const u8 as u64;
        let physical = unsafe {
            translate_virtual(pointer, space.phys_off).ok_or("cannot translate a heap page")?
        };
        unsafe {
            map_page(
                root,
                space.phys_off,
                address,
                physical,
                true,
                false,
                &mut space.tables,
            )?;
        }
        space.heap.push(page);
        address += PAGE_SIZE as u64;
    }
    if requested != old_break {
        unsafe { flush_tlb() };
        // 新映射的页必须已经对当前 CR3 生效，再交给 guest 使用。
    }
    space.heap_next = requested;
    Ok(old_break)
}
