// paging.rs

use crate::sync::Mutex;
use bitflags::bitflags;

pub const PAGE_SIZE: usize = 4096;
pub const ENTRIES_PER_TABLE: usize = 512;

// 页表项标志位 (参照 x86_64 规范)
bitflags! {
    pub struct PageTableFlags: u64 {
        const PRESENT = 1 << 0;
        const WRITABLE = 1 << 1;
        const USER_ACCESSIBLE = 1 << 2;
        const WRITE_THROUGH = 1 << 3;
        const NO_CACHE = 1 << 4;
        const ACCESSED = 1 << 5;
        const DIRTY = 1 << 6;
        const HUGE_PAGE = 1 << 7;
        const GLOBAL = 1 << 8;
        const NO_EXECUTE = 1 << 63;
    }
}

#[repr(C, align(4096))]
pub struct PageTable {
    pub entries: [PageTableEntry; ENTRIES_PER_TABLE],
}

#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct PageTableEntry(pub u64);

impl PageTableEntry {
    pub const fn new() -> Self {
        PageTableEntry(0)
    }

    pub fn is_unused(&self) -> bool {
        self.0 == 0
    }

    pub fn set_addr(&mut self, addr: u64, flags: PageTableFlags) {
        // 清除低 12 位的标志位，设置物理地址
        self.0 = (addr & 0x000f_ffff_ffff_f000) | flags.bits();
    }

    pub fn addr(&self) -> u64 {
        self.0 & 0x000f_ffff_ffff_f000
    }

    pub fn flags(&self) -> PageTableFlags {
        PageTableFlags::from_bits_truncate(self.0)
    }
}

/// 物理页帧分配器 (简单位图实现)
pub struct FrameAllocator {
    bitmap: &'static mut [u8],
    next_free: usize,
    total_frames: usize,
}

impl FrameAllocator {
    pub unsafe fn init(bitmap_mem: &'static mut [u8], total_frames: usize) -> Self {
        for byte in bitmap_mem.iter_mut() {
            *byte = 0;
        }
        Self {
            bitmap: bitmap_mem,
            next_free: 0,
            total_frames,
        }
    }

    pub fn alloc_frame(&mut self) -> Option<usize> {
        while self.next_free < self.total_frames {
            let frame = self.next_free;
            let byte_index = frame / 8;
            let bit_index = frame % 8;
            
            if (self.bitmap[byte_index] & (1 << bit_index)) == 0 {
                self.bitmap[byte_index] |= 1 << bit_index; // 标记为已占用
                self.next_free = frame + 1;
                return Some(frame * PAGE_SIZE); // 返回物理地址
            }
            self.next_free += 1;
        }
        None
    }

    pub fn free_frame(&mut self, addr: usize) {
        let frame = addr / PAGE_SIZE;
        let byte_index = frame / 8;
        let bit_index = frame % 8;
        self.bitmap[byte_index] &= !(1 << bit_index);
        if frame < self.next_free {
            self.next_free = frame;
        }
    }
}

/// 全局物理页帧分配器 (需要你在 main.rs 启动时初始化它)
pub static FRAME_ALLOCATOR: Mutex<Option<FrameAllocator>> = Mutex::new(None);

/// 地址转换辅助
pub fn align_down(addr: u64) -> u64 { addr & !0xfff }
pub fn align_up(addr: u64) -> u64 { (addr + 0xfff) & !0xfff }