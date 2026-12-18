//! 汇编与 Rust 混编（第二阶段第 5 块）。
//!
//! 三件事，都要在 QEMU 里跑出可读的结果：
//! 1. `global_asm!` 里手写的 SysV 函数，用 Rust `extern "C"` 声明后直接调用；
//! 2. ABI 探针：把哨兵值写进 callee-saved 寄存器（rbx / r12-r15），调用一个内部
//!    汇编函数，返回后逐个比对，全对才返回 1 —— 验证 ABI 边界确实按 SysV 走；
//! 3. 中断桩：0x82 自检向量在汇编里保存现场、`call` Rust 处理函数、`iretq` 返回，
//!    与现有 `cream_timer_interrupt_stub` 走同一条 IDT 路径（interrupts.rs 注册）。
//!
//! 为什么不用 `#[naked]`：这个 nightly 上 naked 函数仍要开 feature，和
//! `global_asm!` 生成的代码等价；直接写汇编更可控，也不用动 crate 级 feature 列表。
//! 为什么不从 Rust 内联汇编碰 rbx：LLVM 保留 rbx（base pointer），
//! `out("rbx")` 会直接编译失败，所以 §2 全部在汇编内部完成。

use core::sync::atomic::{AtomicU64, Ordering};

/// 自检中断桩被调用的次数。
pub static STUB_HITS: AtomicU64 = AtomicU64::new(0);
/// 中断桩进入时的栈指针（最近一次）。
pub static STUB_LAST_RSP: AtomicU64 = AtomicU64::new(0);

core::arch::global_asm!(
    r#"
    .section .text

    // u64 asmx_add3(a=rdi, b=rsi, c=rdx) -> rax
    .global asmx_add3
    .type asmx_add3, @function
asmx_add3:
    lea rax, [rdi + rsi]
    add rax, rdx
    ret
    .size asmx_add3, . - asmx_add3

    // 内部函数：按 SysV 保存/恢复 callee-saved，函数体内故意把它们写坏。
    // 只要它守规矩，调用者手里的 rbx/r12-r15 就必须原封不动。
    .type asmx_callee_saved_inner, @function
asmx_callee_saved_inner:
    push rbx
    push r12
    push r13
    push r14
    push r15
    mov rbx, 0xdeadbeefdeadbeef
    mov r12, 0xdeadbeefdeadbeef
    mov r13, 0xdeadbeefdeadbeef
    mov r14, 0xdeadbeefdeadbeef
    mov r15, 0xdeadbeefdeadbeef
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    ret
    .size asmx_callee_saved_inner, . - asmx_callee_saved_inner

    // u64 asmx_abi_probe(void) -> 1 = callee-saved 全部保持，0 = 有寄存器被踩。
    .global asmx_abi_probe
    .type asmx_abi_probe, @function
asmx_abi_probe:
    push rbx
    push r12
    push r13
    push r14
    push r15
    mov rbx, 0x1122334455667788
    mov r12, 0x2233445566778899
    mov r13, 0x33445566778899aa
    mov r14, 0x445566778899aabb
    mov r15, 0x5566778899aabbcc
    call asmx_callee_saved_inner
    mov rax, 0
    mov rcx, 0x1122334455667788
    cmp rbx, rcx
    jne .Labi_bad
    mov rcx, 0x2233445566778899
    cmp r12, rcx
    jne .Labi_bad
    mov rcx, 0x33445566778899aa
    cmp r13, rcx
    jne .Labi_bad
    mov rcx, 0x445566778899aabb
    cmp r14, rcx
    jne .Labi_bad
    mov rcx, 0x5566778899aabbcc
    cmp r15, rcx
    jne .Labi_bad
    mov rax, 1
.Labi_bad:
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    ret
    .size asmx_abi_probe, . - asmx_abi_probe

    // 返回函数入口处的栈指针对 16 取模的值（SysV 约定应为 8）。
    .global asmx_stack_probe
    .type asmx_stack_probe, @function
asmx_stack_probe:
    mov rax, rsp
    and rax, 15
    ret
    .size asmx_stack_probe, . - asmx_stack_probe

    // 0x82 自检中断桩：保存易失寄存器 -> 对齐栈 -> call Rust -> 恢复 -> iretq。
    // 与 cream_timer_interrupt_stub 同一套写法，但处理函数在 asmx.rs 里。
    .global asmx_selfcheck_stub
    .type asmx_selfcheck_stub, @function
asmx_selfcheck_stub:
    push rbp
    push rdi
    push rsi
    push rdx
    push rcx
    push r8
    push r9
    push r10
    push r11
    mov rbp, rsp
    and rsp, -16
    mov rdi, rbp
    call asmx_selfcheck_handler
    mov rsp, rbp
    pop r11
    pop r10
    pop r9
    pop r8
    pop rcx
    pop rdx
    pop rsi
    pop rdi
    pop rbp
    iretq
    .size asmx_selfcheck_stub, . - asmx_selfcheck_stub
"#
);

extern "C" {
    fn asmx_add3(a: u64, b: u64, c: u64) -> u64;
    fn asmx_abi_probe() -> u64;
    fn asmx_stack_probe() -> u64;
    /// 由 interrupts.rs 注册到 IDT[0x82]。
    pub fn asmx_selfcheck_stub();
}

/// 汇编桩里的 Rust 处理函数：只做计数与记账，证明 ABI 方向是双向的。
#[no_mangle]
pub extern "C" fn asmx_selfcheck_handler(saved_rsp: u64) -> u64 {
    STUB_HITS.fetch_add(1, Ordering::Relaxed);
    STUB_LAST_RSP.store(saved_rsp, Ordering::Release);
    0
}

pub struct AsmDemo {
    pub sum: u64,
    pub callee_saved: u64,
    pub stack_align: u64,
    pub stub_hits_before: u64,
    pub stub_hits_after: u64,
    pub frame_rsp: u64,
}

pub fn run_demo() -> AsmDemo {
    let sum = unsafe { asmx_add3(7, 11, 13) };
    let callee_saved = unsafe { asmx_abi_probe() };
    let stack_align = unsafe { asmx_stack_probe() };
    let before = STUB_HITS.load(Ordering::Acquire);
    unsafe {
        core::arch::asm!("int 0x82", "int 0x82");
    }
    let after = STUB_HITS.load(Ordering::Acquire);
    AsmDemo {
        sum,
        callee_saved,
        stack_align,
        stub_hits_before: before,
        stub_hits_after: after,
        frame_rsp: STUB_LAST_RSP.load(Ordering::Acquire),
    }
}
