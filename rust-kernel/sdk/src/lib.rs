//! CreamOS user-space SDK (`cream-sdk`)
//!
//! 目标平台：`x86_64-unknown-none`（no_std，无 libc）。
//! 这里只封装内核目前真实实现的 5 个 syscall（`int 0x80`），编号与
//! `kernel/src/userland.rs` 的 `abi` 模块一致：
//!
//! | 编号 | 名称 | 入参（rax=号） | 返回 |
//! |------|------------|----------------------------|----------------|
//! | 1 | SYS_WRITE | rdi=fd(1/2), rsi=ptr, rdx=len | rax=写入字节数，失败为 u64::MAX |
//! | 2 | SYS_EXIT | rdi=退出码 | 不返回 |
//! | 3 | SYS_GET_TICKS | - | rax=内核 tick |
//! | 4 | SYS_YIELD | - | 让出 CPU |
//! | 5 | SYS_GETPID | - | rax=当前 pid |
//!
//! 注意：内核只允许从 `CODE_VA`（0x0000_7f80_0000_0000）和
//! `DATA_VA`（+0x1000）两页里传 write 缓冲区，且一次最多 1 KiB；
//! 越界会直接返回 u64::MAX。所以 `print!` 里做了分片。

#![no_std]

use core::arch::asm;

pub mod abi {
    pub const SYS_WRITE: u64 = 1;
    pub const SYS_EXIT: u64 = 2;
    pub const SYS_GET_TICKS: u64 = 3;
    pub const SYS_YIELD: u64 = 4;
    pub const SYS_GETPID: u64 = 5;
}

/// 内核单次 write 的上限（见 `proc::MAX_WRITE`）。
pub const MAX_WRITE: usize = 1024;

#[inline(always)]
fn syscall2(number: u64, arg0: u64) -> u64 {
    let result: u64;
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") number => result,
            in("rdi") arg0,
            options(nostack),
        );
    }
    result
}

#[inline(always)]
fn syscall3(number: u64, arg0: u64, arg1: u64) -> u64 {
    let result: u64;
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") number => result,
            in("rdi") arg0,
            in("rsi") arg1,
            options(nostack),
        );
    }
    result
}

#[inline(always)]
fn syscall4(number: u64, arg0: u64, arg1: u64, arg2: u64) -> u64 {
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

/// 向 fd（1=stdout，2=stderr）写一段字节，返回实际写入字节数。
/// 超过 `MAX_WRITE` 的缓冲区会被本函数自动分片。
pub fn write(fd: u64, buf: &[u8]) -> usize {
    let mut written = 0usize;
    while written < buf.len() {
        let end = (written + MAX_WRITE).min(buf.len());
        let piece = &buf[written..end];
        let result = syscall4(
            abi::SYS_WRITE,
            fd,
            piece.as_ptr() as u64,
            piece.len() as u64,
        );
        if result == u64::MAX {
            break;
        }
        written += piece.len();
    }
    written
}

/// 直接遍历调用者给的 span（不做拷贝）：`print!` 的底层。
pub fn write_str(fd: u64, text: &str) {
    write(fd, text.as_bytes());
}

/// 结束当前进程，`code` 会记到内核的退出码里（可用 `ps` 查）。
pub fn exit(code: u64) -> ! {
    syscall2(abi::SYS_EXIT, code);
    // SYS_EXIT 正常情况下不返回；万一返回了就死循环，别往下跑脏代码。
    loop {
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}

/// 内核 tick（100 Hz PIT）。
pub fn ticks() -> u64 {
    syscall2(abi::SYS_GET_TICKS, 0)
}

/// 当前进程 pid。
pub fn pid() -> u64 {
    syscall2(abi::SYS_GETPID, 0)
}

/// 主动让出 CPU，给同优先级进程。
pub fn yield_now() {
    syscall2(abi::SYS_YIELD, 0);
}

/// 输出到 stdout。
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {{
        use core::fmt::Write as _;
        let mut sink = $crate::Sink::new(1);
        let _ = write!(sink, $($arg)*);
    }};
}

/// 输出到 stderr。
#[macro_export]
macro_rules! eprint {
    ($($arg:tt)*) => {{
        use core::fmt::Write as _;
        let mut sink = $crate::Sink::new(2);
        let _ = write!(sink, $($arg)*);
    }};
}

/// 输出到 stdout 并换行。
#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($arg:tt)*) => { $crate::print!("{}\n", format_args!($($arg)*)) };
}

/// `core::fmt::Write` 的极小实现，把格式化的片段直接写进 fd。
pub struct Sink {
    fd: u64,
}

impl Sink {
    pub const fn new(fd: u64) -> Self {
        Self { fd }
    }
}

impl core::fmt::Write for Sink {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        write_str(self.fd, text);
        Ok(())
    }
}

/// 给用户程序用的 `_start` 模板：复制到你自己 crate 的 `main.rs` 即可。
///
/// ```ignore
/// #![no_std]
/// #![no_main]
/// use cream_sdk::{exit, pid, println, ticks};
///
/// #[no_mangle]
/// pub extern "C" fn _start() -> ! {
///     println!("hello from pid {}, tick {}", pid(), ticks());
///     exit(0)
/// }
///
/// #[panic_handler]
/// fn panic(_info: &core::panic::PanicInfo) -> ! { loop {} }
/// ```
pub const GUEST_TEMPLATE: &str = "see the rustdoc above";
