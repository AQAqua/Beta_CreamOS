//! `int 0x80` syscall 封装。
//!
//! 寄存器约定与内核 `userland::SyscallFrame` / `cxxldr::dispatch` 一致：
//! `rax` = 编号，`rdi` / `rsi` / `rdx` = 参数，`rax` = 返回值。
//!
//! | 号 | 名称 | 入参 | 返回 |
//! |----|------------|----------------------------------|---------------------------|
//! | 1  | SYS_WRITE  | rdi=fd(1/2), rsi=ptr, rdx=len   | rax=写入字节数，失败 u64::MAX |
//! | 2  | SYS_EXIT   | rdi=退出码                       | 不返回                     |
//! | 3  | SYS_GET_TICKS | -                             | rax=tick                   |
//! | 4  | SYS_YIELD  | -                                | 让出 CPU                   |
//! | 5  | SYS_GETPID | -                                | rax=pid                    |
//! | 6  | SYS_SBRK   | rdi=增减字节（有符号）         | rax=旧的 break，失败 u64::MAX |

use core::arch::asm;

pub const SYS_WRITE: u64 = 1;
pub const SYS_EXIT: u64 = 2;
pub const SYS_GET_TICKS: u64 = 3;
pub const SYS_YIELD: u64 = 4;
pub const SYS_GETPID: u64 = 5;
pub const SYS_SBRK: u64 = 6;
// 2026-12-13 新增：文件 mmap / 共享内存 / 动态链接。
pub const SYS_MMAP_FILE: u64 = 7;
pub const SYS_MSYNC: u64 = 8;
pub const SYS_MUNMAP: u64 = 9;
pub const SYS_SHM_OPEN: u64 = 10;
pub const SYS_SHM_MAP: u64 = 11;
pub const SYS_DLOPEN: u64 = 12;
pub const SYS_DLSYM: u64 = 13;

/// 内核单次 write 的上限（`cxxldr::MAX_WRITE`）。
pub const MAX_WRITE: usize = 4096;

#[inline(always)]
fn raw3(number: u64, arg0: u64, arg1: u64, arg2: u64) -> u64 {
    let result: u64;
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") number => result,
            in("rdi") arg0,
            in("rsi") arg1,
            in("rdx") arg2,
            options(nostack),
        );
    }
    result
}

#[inline(always)]
fn raw0(number: u64) -> u64 {
    raw3(number, 0, 0, 0)
}

/// 向 fd（1=stdout，2=stderr）写一段字节；超过 `MAX_WRITE` 自动分片。
/// 返回实际写入的字节数。
pub fn write(fd: u64, bytes: &[u8]) -> usize {
    let mut written = 0usize;
    while written < bytes.len() {
        let end = (written + MAX_WRITE).min(bytes.len());
        let piece = &bytes[written..end];
        let result = raw3(SYS_WRITE, fd, piece.as_ptr() as u64, piece.len() as u64);
        if result == u64::MAX {
            break;
        }
        written += piece.len();
    }
    written
}

pub fn exit(code: u64) -> ! {
    let _ = raw3(SYS_EXIT, code, 0, 0);
    loop {
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}

pub fn ticks() -> u64 {
    raw0(SYS_GET_TICKS)
}

pub fn yield_now() {
    let _ = raw0(SYS_YIELD);
}

pub fn pid() -> u64 {
    raw0(SYS_GETPID)
}

/// 把堆往上扩 `delta` 字节（可为 0 只查询），返回**旧的** break；
/// 失败返回 `None`。
pub fn sbrk(delta: isize) -> Option<usize> {
    let result = raw3(SYS_SBRK, delta as u64, 0, 0);
    if result == u64::MAX {
        None
    } else {
        Some(result as usize)
    }
}

// ---------------------------------------------------------------------------
// 给 C/C++ 用的固定符号名（头文件 `cream.hpp` 就是按这些名字声明的）
// ---------------------------------------------------------------------------

/// 直接写 fd；返回实际写入字节数。
///
/// # 安全
/// `data` 必须指向 guest 地址空间内、至少 `length` 字节可读的区域；
/// 内核侧会再校验一次范围，越界写会返回 0 而不是发写请求。
#[no_mangle]
pub unsafe extern "C" fn cream_write(fd: u32, data: *const u8, length: usize) -> u64 {
    if data.is_null() {
        return 0;
    }
    let descriptor = if fd == 0 { 1 } else { fd as u64 };
    write(descriptor, core::slice::from_raw_parts(data, length)) as u64
}

#[no_mangle]
pub extern "C" fn cream_ticks() -> u64 {
    ticks()
}

#[no_mangle]
pub extern "C" fn cream_getpid() -> u64 {
    pid()
}

#[no_mangle]
pub extern "C" fn cream_yield() {
    yield_now()
}


// ---------------------------------------------------------------------------
// 文件映射 / 共享内存 / 动态链接的 C 入口（cream.hpp 按这些名字声明）
// ---------------------------------------------------------------------------

/// 映射一个文件；`path` 必须以 NUL 结尾。`flags` bit0 = MAP_SHARED。
/// 返回映射地址，失败返回 `u64::MAX`。
#[no_mangle]
pub unsafe extern "C" fn cream_mmap_file(path: *const u8, length: u64, flags: u64) -> u64 {
    if path.is_null() {
        return u64::MAX;
    }
    raw3(SYS_MMAP_FILE, path as u64, length, flags)
}

/// 把共享映射的脏页写回文件；返回回写的映射数。
#[no_mangle]
pub extern "C" fn cream_msync(address: u64, length: u64) -> u64 {
    raw3(SYS_MSYNC, address, length, 0)
}

/// 解除一段映射。
#[no_mangle]
pub extern "C" fn cream_munmap(address: u64) -> u64 {
    raw3(SYS_MUNMAP, address, 0, 0)
}

/// 创建或复用一块共享内存；`name` 以 NUL 结尾。返回区域 id。
#[no_mangle]
pub unsafe extern "C" fn cream_shm_open(name: *const u8, size: u64) -> u64 {
    if name.is_null() {
        return u64::MAX;
    }
    raw3(SYS_SHM_OPEN, name as u64, size, 0)
}

/// 把共享内存区域映射进当前进程；返回映射地址。
#[no_mangle]
pub extern "C" fn cream_shm_map(id: u64) -> u64 {
    raw3(SYS_SHM_MAP, id, 0, 0)
}

/// 装载共享库；返回装载基址（失败 `u64::MAX`）。
#[no_mangle]
pub unsafe extern "C" fn cream_dlopen(name: *const u8) -> u64 {
    if name.is_null() {
        return u64::MAX;
    }
    raw3(SYS_DLOPEN, name as u64, 0, 0)
}

/// 解析共享库导出的符号；返回符号地址，失败 0。
#[no_mangle]
pub unsafe extern "C" fn cream_dlsym(handle: u64, name: *const u8) -> u64 {
    if name.is_null() {
        return 0;
    }
    let result = raw3(SYS_DLSYM, handle, name as u64, 0);
    if result == u64::MAX {
        0
    } else {
        result
    }
}
