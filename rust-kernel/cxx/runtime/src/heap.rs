//! 基于 `sbrk` 的最小堆：16 字节对齐的、带头部的首次适配空闲链表。
//!
//! guest 是单线程的，所以这里不需要锁。
//!
//! 设计取舍：很意不做合并（coalescing）。合并要做好得维护按地址排序的双向
//! 链表，代码量和出错面都涨；对这个体量的 guest 程序，碎片不构成问题，
//! 而简单实现更容易一眼看对。局限性写在 README 里。

use crate::syscall;

const ALIGN: usize = 16;
/// 每个块前面的元数据：`size` 是整块（含头部）字节数，且恒为 `ALIGN` 的倍数。
const HEADER: usize = 16;

#[repr(C)]
struct BlockHeader {
    size: usize,
    next_free: *mut BlockHeader,
}

struct Heap {
    /// 当前 sbrk break（还没交给任何块的部分）。
    brk: usize,
    free_list: *mut BlockHeader,
    initialized: bool,
}

static mut HEAP: Heap = Heap {
    brk: 0,
    free_list: core::ptr::null_mut(),
    initialized: false,
};

fn round_up(value: usize, align: usize) -> Option<usize> {
    let mask = align - 1;
    value.checked_add(mask).map(|v| v & !mask)
}

unsafe fn ensure_init() -> bool {
    let heap = core::ptr::addr_of_mut!(HEAP);
    if (*heap).initialized {
        return true;
    }
    match syscall::sbrk(0) {
        Some(brk) => {
            (*heap).brk = brk;
            (*heap).initialized = true;
            true
        }
        None => false,
    }
}

/// 把 `size` 字节新内存从内核要过来，返回块头部指针。
unsafe fn grow(size: usize) -> *mut BlockHeader {
    let heap = core::ptr::addr_of_mut!(HEAP);
    let Some(requested) = round_up(size + HEADER, ALIGN) else {
        return core::ptr::null_mut();
    };
    let old = (*heap).brk;
    let Some(new) = syscall::sbrk(requested as isize) else {
        return core::ptr::null_mut();
    };
    // sbrk 返回的是旧 break；新块就从旧 break 开始。
    (*heap).brk = new + requested;
    let block = old as *mut BlockHeader;
    (*block).size = requested;
    (*block).next_free = core::ptr::null_mut();
    block
}

/// 在空闲链表里找一块至少 `size` 的，必要时切开。
unsafe fn take_from_free_list(size: usize) -> *mut BlockHeader {
    let heap = core::ptr::addr_of_mut!(HEAP);
    let mut previous: *mut BlockHeader = core::ptr::null_mut();
    let mut current = (*heap).free_list;
    while !current.is_null() {
        let block_size = (*current).size;
        if block_size >= size + HEADER + ALIGN {
            // 足够大：从尾部切一块出去，当前块留下。
            let remainder = block_size - size;
            (*current).size = remainder;
            return (current as *mut u8).add(remainder) as *mut BlockHeader;
        }
        if block_size >= size {
            // 刚好能装下：整块拿下。
            if previous.is_null() {
                (*heap).free_list = (*current).next_free;
            } else {
                (*previous).next_free = (*current).next_free;
            }
            (*current).next_free = core::ptr::null_mut();
            return current;
        }
        previous = current;
        current = (*current).next_free;
    }
    core::ptr::null_mut()
}

pub unsafe fn alloc(size: usize) -> *mut u8 {
    if size == 0 {
        return core::ptr::null_mut();
    }
    if !ensure_init() {
        return core::ptr::null_mut();
    }
    let Some(total) = round_up(size + HEADER, ALIGN) else {
        return core::ptr::null_mut();
    };
    let mut block = take_from_free_list(total);
    if block.is_null() {
        block = grow(total);
        if block.is_null() {
            return core::ptr::null_mut();
        }
    }
    (block as *mut u8).add(HEADER)
}

pub unsafe fn dealloc(pointer: *mut u8) {
    if pointer.is_null() {
        return;
    }
    let heap = core::ptr::addr_of_mut!(HEAP);
    let block = pointer.sub(HEADER) as *mut BlockHeader;
    // 插到链表头部。
    (*block).next_free = (*heap).free_list;
    (*heap).free_list = block;
}

#[no_mangle]
pub unsafe extern "C" fn malloc(size: usize) -> *mut u8 {
    alloc(size)
}

#[no_mangle]
pub unsafe extern "C" fn free(pointer: *mut u8) {
    dealloc(pointer)
}

#[no_mangle]
pub unsafe extern "C" fn calloc(count: usize, size: usize) -> *mut u8 {
    let Some(total) = count.checked_mul(size) else {
        return core::ptr::null_mut();
    };
    let pointer = alloc(total);
    if !pointer.is_null() {
        core::ptr::write_bytes(pointer, 0, total);
    }
    pointer
}

#[no_mangle]
pub unsafe extern "C" fn realloc(pointer: *mut u8, new_size: usize) -> *mut u8 {
    if pointer.is_null() {
        return alloc(new_size);
    }
    if new_size == 0 {
        dealloc(pointer);
        return core::ptr::null_mut();
    }
    let block = pointer.sub(HEADER) as *mut BlockHeader;
    let old_size = (*block).size.saturating_sub(HEADER);
    if new_size <= old_size {
        return pointer;
    }
    let fresh = alloc(new_size);
    if fresh.is_null() {
        return core::ptr::null_mut();
    }
    core::ptr::copy_nonoverlapping(pointer, fresh, old_size);
    dealloc(pointer);
    fresh
}
