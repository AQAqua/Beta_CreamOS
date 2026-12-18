//! 进程入口（crt0）与退出。
//!
//! `_start` 做了三件事，顺序与 SysV / Itanium 的约定一致：
//! 1. 逐项调用 `.init_array`（全局对象构造函数就在这里）；
//! 2. 调用 guest 的 `main`；
//! 3. 把返回值交给 `exit`，由它跑 `.fini_array` 与 `__cxa_atexit` 注册项后发 `SYS_EXIT`。
//!
//! `main` 的符号名会因声明方式不同而不同（`clang++` 在 `-ffreestanding`
//! 下把 C++ 的 `int main()` 编成 `_Z4mainv`，而 `extern "C" int main()`
//! 就是 `main`），所以两个都用弱引用，运行时选非空的那个。

use crate::cxxabi;
use crate::syscall;

core::arch::global_asm!(
    r#"
    .att_syntax prefix
    .section .text
    .weak main
    .weak _Z4mainv
    .globl _start
    .type _start,@function
_start:
    xor %rbp, %rbp
    lea __init_array_start(%rip), %rbx
    lea __init_array_end(%rip), %r12
1:
    cmp %r12, %rbx
    jae 2f
    mov (%rbx), %rax
    test %rax, %rax
    jz 3f
    call *%rax
3:
    add $8, %rbx
    jmp 1b
2:
    movabsq $main, %rax
    test %rax, %rax
    jz 4f
    call *%rax
    jmp 5f
4:
    movabsq $_Z4mainv, %rax
    test %rax, %rax
    jz 6f
    call *%rax
5:
    mov %eax, %edi
    call cream_exit
6:
    mov $127, %edi
    call cream_exit
    hlt
    .size _start, .-_start
"#
);

/// 终止 guest：跑完析构与 `fini_array` 后发 `SYS_EXIT`。
#[no_mangle]
pub extern "C" fn cream_exit(code: i32) -> ! {
    // 静态对象的析构（通过 __cxa_atexit 注册）按后进先出执行。
    cxxabi::run_atexit_handlers();

    let start: *const usize;
    let end: *const usize;
    unsafe {
        core::arch::asm!(
            "lea {start}, [rip + __fini_array_start]",
            "lea {end}, [rip + __fini_array_end]",
            start = out(reg) start,
            end = out(reg) end,
            options(nostack, preserves_flags),
        );
    }
    unsafe {
        let mut cursor = start;
        while cursor < end {
            let function = *cursor;
            if function != 0 {
                let callable: extern "C" fn() = core::mem::transmute(function);
                callable();
            }
            cursor = cursor.add(1);
        }
    }

    syscall::exit(code as u64)
}

#[no_mangle]
pub extern "C" fn exit(code: i32) -> ! {
    cream_exit(code)
}

#[no_mangle]
pub extern "C" fn abort() -> ! {
    syscall::write(2, b"[cream-cxx-rt] abort()\n");
    cream_exit(134)
}
