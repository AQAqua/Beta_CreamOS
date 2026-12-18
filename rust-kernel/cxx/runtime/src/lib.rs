//! CreamOS C++ 兼容层运行时（`cream-cxx-rt`）。
//!
//! 这是一个 **纯 Rust、no_std** 的 `staticlib`，作用相当于 C++ 程序在
//! CreamOS 上链接时需要的“迷你 libc + libstdc++ 支撑子集 + crt0”。它被
//! 静态链接进 clang++ 编译出来的 guest ELF，内核里一行 C/C++ 也没有。
//!
//! ## 提供什么
//!
//! | 类别 | 符号 |
//! |------|------|
//! | 进程入口 | `_start`（跑 `.init_array`、调 `main`、`exit`）|
//! | syscall | `cream_write / cream_exit / cream_ticks / cream_yield / cream_getpid / cream_sbrk` |
//! | 堆 | `malloc / free / calloc / realloc`（基于 `sbrk`）|
//! | 字符串 | 依赖 `compiler_builtins` 的 `mem*`，另补 `strlen / strcmp / strncmp / strcpy` |
//! | 输出 | `printf / vprintf / puts / putchar / snprintf` |
//! | C++ ABI | `operator new/delete`（含 sized/array）、`__cxa_atexit`、`__dso_handle`、`__cxa_guard_*`、`__cxa_pure_virtual` |
//! | 异常/RTTI | `__cxa_throw` 等提供 **显式诊断后中止** 的实现，**不是** 真实异常支持 |
//!
//! ## 明确不做
//!
//! 真正的栈展开（DWARF `.eh_frame` 解释器 + `_Unwind_*`）、RTTI 类型图
//! 遍历、libstdc++ 容器/iostream、动态链接。原因见仓库 `rust-kernel/cxx/README.md`。

#![no_std]

use core::panic::PanicInfo;

pub mod crt;
pub mod cxxabi;
pub mod heap;
pub mod stdio;
pub mod string;
pub mod syscall;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    // guest 里 panic 没有更好的归宿：写一行到 stderr 后直接退出，
    // 不要静默死循环（那样看起来像卡死，不方便定位）。
    syscall::write(2, b"[cream-cxx-rt] panic\n");
    syscall::exit(134)
}
