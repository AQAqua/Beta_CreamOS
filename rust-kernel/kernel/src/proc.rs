//! proc.rs — ring3 多进程调度（每进程独立页表 + 抢占式时间片）。
//!
//! 2026-12-13 重构：进程内存管理抽到 `vm::Space`（页表 / 物理页 / 区域元数据），
//! 同一套地址空间抽象同时承载：
//!
//! * 内嵌演示镜像（`schedtest` 用的 `proc-demo`）；
//! * 真实 ELF 程序（`mmapdemo` / `shmdemo` / `dldemo`，由 `dylib` 装载）；
//! * 共享内存（`mmap` 模块把同一物理页映射进多个进程）。
//!
//! 用户地址布局见 `vm` 模块；每个进程的 PML4[255] 独立，PML4[0..256] 是
//! 内核半区的共享副本。定时器中断先问本模块是否需要切换进程，未被接管时
//! 再交给 `threads` 的内核线程调度器。

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use spin::Mutex;
use x86_64::registers::control::{Cr3, Cr3Flags};
use x86_64::structures::paging::PhysFrame;
use x86_64::PhysAddr;

use crate::threads::{InterruptContext, CREAM_CURRENT_FX_STATE};
use crate::userland::{abi, user_selectors, SyscallFrame};
use crate::vm::{self, Space};

pub const MAX_PROCESSES: usize = 6;
const QUANTUM_TICKS: u32 = 2;
const MAX_WRITE: usize = 4096;
const OUTPUT_LIMIT: usize = 32 * 1024;

/// 演示镜像的代码 / 数据虚拟地址（内嵌机器码里的立即数，不能改）。
const DEMO_CODE_VA: u64 = vm::IMAGE_BASE;
const DEMO_DATA_VA: u64 = vm::IMAGE_BASE + 0x1000;
/// demo 程序的标签长度（写死在演示镜像里）。
const LABEL_LEN: usize = 12;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static PHYSICAL_MEMORY_OFFSET: AtomicU64 = AtomicU64::new(0);
static TOTAL_TICKS: AtomicU64 = AtomicU64::new(0);
static TOTAL_SWITCHES: AtomicU64 = AtomicU64::new(0);
static TABLE: Mutex<Option<ProcTable>> = Mutex::new(None);
static LAST_REPORT: Mutex<Option<(Vec<ProcSummary>, u64, u64, u64)>> = Mutex::new(None);

/// 进入用户态前保存的内核栈指针（`cream_proc_enter` 写入，返回路径读回）。
#[no_mangle]
pub static mut PROC_KERNEL_RSP: u64 = 0;
/// 从 syscall 切换到下一进程时使用的上下文地址。
#[no_mangle]
pub static mut PROC_RESUME_RSP: u64 = 0;
/// 内核自身的 FPU 状态地址。
#[no_mangle]
pub static mut PROC_KERNEL_FPU_PTR: u64 = 0;

#[repr(C, align(16))]
struct FpuState([u8; 512]);

impl FpuState {
    const fn default_state() -> Self {
        let mut bytes = [0; 512];
        bytes[0] = 0x7f;
        bytes[1] = 0x03;
        bytes[24] = 0x80;
        bytes[25] = 0x1f;
        bytes[28] = 0xff;
        bytes[29] = 0xff;
        Self(bytes)
    }
}

static mut KERNEL_FPU: FpuState = FpuState::default_state();
static mut RESUME_SLOT: InterruptContext = InterruptContext::zeroed();

const _: () = assert!(core::mem::size_of::<InterruptContext>() == 160);
const _: () = assert!(core::mem::size_of::<SyscallFrame>() == 160);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProcState {
    Ready,
    Running,
    /// 等待子进程 `Blocked(child_pid)`：父进程在 SYS_WAIT 上让出 CPU。
    Blocked(u64),
    /// 已退出但还没被父进程回收（僵尸）。
    Exited(u64),
    /// 已被父进程 wait 回收，退出码保留用于汇报。
    Reaped(u64),
}

struct Process {
    pid: u64,
    name: &'static str,
    /// 父进程 pid（0 = 会话根进程）。
    parent: u64,
    state: ProcState,
    ctx: InterruptContext,
    fpu: Box<FpuState>,
    space: Space,
    /// 占用的时间片数量（被定时器计到的 tick 数）。
    ticks: u64,
    switches: u64,
    writes: u64,
}

struct ProcTable {
    procs: Vec<Process>,
    current: usize,
    quantum_left: u32,
    kernel_root_physical: u64,
    kernel_flags: Cr3Flags,
    /// 本会话捕获到的用户态输出（控制台命令跑完后原样打印到屏幕）。
    output: Vec<u8>,
}

pub struct ProcReport {
    pub pid: u64,
    pub name: &'static str,
    pub ticks: u64,
    pub switches: u64,
    pub writes: u64,
    pub exit_code: Option<u64>,
    pub root_physical: u64,
}

pub struct RunReport {
    pub processes: Vec<ProcReport>,
    pub ticks: u64,
    pub switches: u64,
    pub wall_ticks: u64,
    /// 会话期间 ring3 写出的全部字节（UTF-8 文本）。
    pub output: String,
    /// 会话结束时仍处于僵尸态（已退出但未被 wait 回收）的进程数。
    pub zombies: usize,
}

/// 一次用户态会话结束后的进程快照，供 `ps` 命令展示。
#[derive(Clone)]
pub struct ProcSummary {
    pub pid: u64,
    pub name: &'static str,
    pub ticks: u64,
    pub switches: u64,
    pub writes: u64,
    pub exit_code: Option<u64>,
}

/// 最近一次用户态会话的进程表快照：(进程列表, ticks, switches, wall_ticks)。
pub fn last_report() -> Option<(Vec<ProcSummary>, u64, u64, u64)> {
    LAST_REPORT.lock().clone()
}

/// 记一笔不走 proc 调度器的 ring3 会话（如 `userdemo` 的冒烟测试），
/// 这样 `ps` 也能看到它，而不是显示「还没有会话」。
pub fn note_guest(name: &'static str, exit_code: u64) {
    let tick = crate::interrupts::ticks();
    let row = ProcSummary {
        pid: 0,
        name,
        ticks: tick,
        switches: 0,
        writes: 0,
        exit_code: Some(exit_code),
    };
    let mut rows = Vec::new();
    rows.push(row);
    *LAST_REPORT.lock() = Some((rows, tick, 0, 0));
}
core::arch::global_asm!(
    r#"
    .section .rodata
    .balign 16
    .global proc_demo_image_start
proc_demo_image_start:
    xor r12d, r12d
.Lcheckpoint:
    mov rcx, 20000000
.Lwork:
    dec rcx
    jnz .Lwork
    inc r12d
    mov eax, 1
    mov edi, 1
    mov rsi, 0x00007f8000001000
    mov edx, 12
    int 0x80
    cmp r12d, 4
    jb .Lcheckpoint
    mov eax, 2
    xor edi, edi
    int 0x80
    ud2
    .global proc_fork_image_start
proc_fork_image_start:
    // fork：父进程拿到子进程 pid，子进程拿到 0（SysV fork 语义）。
    mov eax, 7
    int 0x80
    test rax, rax
    jz .Lfork_child
    // 父进程：wait(child)，拿回退出码，再以同一退出码退出（证明传递链路）。
    mov rbx, rax
    mov eax, 8
    mov edi, ebx
    int 0x80
    mov edi, eax
    mov eax, 2
    int 0x80
    ud2
.Lfork_child:
    lea rsi, [rip + .Lfork_child_msg]
    mov edx, 30                      // 消息长度（GAS 的裸符号会当内存操作数，必须写字面量）
    mov eax, 1
    mov edi, 1
    int 0x80
    mov eax, 2
    mov edi, 7
    int 0x80
    ud2
.Lfork_child_msg:
    .ascii "child: forked, exiting with 7\n"
.Lfork_child_msg_end:
    .set fork_msg_len, .Lfork_child_msg_end - .Lfork_child_msg
    .global proc_fork_image_end
proc_fork_image_end:

    .global proc_demo_image_end
proc_demo_image_end:
    .section .text

    .global cream_proc_enter
    .type cream_proc_enter, @function
cream_proc_enter:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    pushfq
    mov rax, qword ptr [rip + PROC_KERNEL_FPU_PTR]
    fxsave64 [rax]
    mov qword ptr [rip + PROC_KERNEL_RSP], rsp
    mov rsp, rdi
    mov rax, qword ptr [rip + CREAM_CURRENT_FX_STATE]
    fxrstor64 [rax]
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    iretq

    .global cream_proc_resume
    .type cream_proc_resume, @function
cream_proc_resume:
    mov rsp, qword ptr [rip + PROC_RESUME_RSP]
    mov rdx, qword ptr [rip + CREAM_CURRENT_FX_STATE]
    fxrstor64 [rdx]
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    iretq

    .global cream_proc_return_to_kernel
    .type cream_proc_return_to_kernel, @function
cream_proc_return_to_kernel:
    mov rax, qword ptr [rip + PROC_KERNEL_FPU_PTR]
    test rax, rax
    jz 1f
    fxrstor64 [rax]
1:
    mov rsp, qword ptr [rip + PROC_KERNEL_RSP]
    popfq
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret
"#
);
extern "C" {
    static proc_demo_image_start: u8;
    static proc_demo_image_end: u8;
    static proc_fork_image_start: u8;
    static proc_fork_image_end: u8;
    fn cream_proc_enter(context: *const InterruptContext);
    pub fn cream_proc_return_to_kernel();
}

/// 演示镜像（一段固定的 ring3 机器码）。
fn demo_image() -> &'static [u8] {
    let start = core::ptr::addr_of!(proc_demo_image_start);
    let end = core::ptr::addr_of!(proc_demo_image_end);
    let length = end as usize - start as usize;
    unsafe { core::slice::from_raw_parts(start, length) }
}

/// fork/wait 演示镜像（ring3 机器码，一页内）。
fn fork_image() -> &'static [u8] {
    let start = core::ptr::addr_of!(proc_fork_image_start);
    let end = core::ptr::addr_of!(proc_fork_image_end);
    let length = end as usize - start as usize;
    unsafe { core::slice::from_raw_parts(start, length) }
}

/// 最近一次 `wait()` 真正返回给父进程的退出码（u64::MAX = 还没发生过）。
pub static LAST_WAIT_STATUS: AtomicU64 = AtomicU64::new(u64::MAX);

/// fork 的实现：深拷贝当前进程的用户地址空间，子进程从同一个 rip 返回、rax=0。
fn fork_locked(table: &mut ProcTable, frame: &SyscallFrame) -> Result<u64, &'static str> {
    if table.procs.len() >= 16 {
        return Err("process table full");
    }
    let index = table.current;
    let parent_pid = table.procs[index].pid;
    crate::serial::write_str("proc: fork frame rip=");
    crate::serial::write_u64(frame.instruction_pointer);
    crate::serial::write_str(" rsp=");
    crate::serial::write_u64(frame.stack_pointer);
    crate::serial::write_str(" rax=");
    crate::serial::write_u64(frame.rax);
    crate::serial::write_str("\n");
    let mut child_ctx = context_from_frame(frame);
    child_ctx.rax = 0;
    crate::serial::write_str("proc: child ctx rip=");
    crate::serial::write_u64(child_ctx.rip);
    crate::serial::write_str(" rsp=");
    crate::serial::write_u64(child_ctx.rsp);
    crate::serial::write_str(" cs=");
    crate::serial::write_u64(child_ctx.cs as u64);
    crate::serial::write_str(" ss=");
    crate::serial::write_u64(child_ctx.ss as u64);
    crate::serial::write_str("\n");
    // 父进程的返回现场落盘（fork 返回后父进程继续往下跑）。
    table.procs[index].ctx = context_from_frame(frame);
    let space = table.procs[index].space.clone_user()?;
    let pid = table.procs.iter().map(|p| p.pid).max().unwrap_or(0) + 1;
    table.procs.push(Process {
        pid,
        name: "fork-child",
        parent: parent_pid,
        state: ProcState::Ready,
        ctx: child_ctx,
        fpu: Box::new(FpuState::default_state()),
        space,
        ticks: 0,
        switches: 0,
        writes: 0,
    });
    crate::serial::write_str("proc: fork pid ");
    crate::serial::write_u64(parent_pid);
    crate::serial::write_str(" -> child pid ");
    crate::serial::write_u64(pid);
    crate::serial::write_str("\n");
    Ok(pid)
}

/// wait 的实现：子进程已退出则立即收割并返回退出码；否则父进程阻塞、
/// 让调度器去跑子进程，等子进程退出时由 `exit_locked` 唤醒并写入退出码。
fn wait_locked(table: &mut ProcTable, frame: &mut SyscallFrame, child_pid: u64) -> u64 {
    let me = table.current;
    let my_pid = table.procs[me].pid;
    let child = match table
        .procs
        .iter()
        .position(|p| p.pid == child_pid && p.parent == my_pid)
    {
        Some(index) => index,
        None => {
            crate::serial::write_str("proc: wait on a non-child pid\n");
            frame.rax = u64::MAX;
            return 0;
        }
    };
    match table.procs[child].state {
        ProcState::Exited(code) | ProcState::Reaped(code) => {
            table.procs[child].state = ProcState::Reaped(code);
            LAST_WAIT_STATUS.store(code, Ordering::Release);
            let mut saved = context_from_frame(frame);
            saved.rax = code;
            table.procs[me].ctx = saved;
            0
        }
        _ => {
            let mut saved = context_from_frame(frame);
            saved.rax = 0;
            table.procs[me].ctx = saved;
            table.procs[me].state = ProcState::Blocked(child_pid);
            let Some(next) = pick_next(table, me) else {
                // 没有别的可运行进程：子进程也跑不起来，直接返回错误。
                table.procs[me].state = ProcState::Running;
                frame.rax = u64::MAX;
                return 0;
            };
            table.procs[next].state = ProcState::Running;
            table.procs[next].switches = table.procs[next].switches.saturating_add(1);
            table.current = next;
            table.quantum_left = QUANTUM_TICKS;
            TOTAL_SWITCHES.fetch_add(1, Ordering::Relaxed);
            let next_context = table.procs[next].ctx;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    &next_context,
                    core::ptr::addr_of_mut!(RESUME_SLOT),
                    1,
                );
                PROC_RESUME_RSP = core::ptr::addr_of_mut!(RESUME_SLOT) as u64;
            }
            switch_to(table, next);
            2
        }
    }
}

/// `forkdemo` 的结果（格式化交给控制台）。
pub struct ForkOutcome {
    pub parent: u64,
    pub child: u64,
    pub wait_status: u64,
    pub parent_exit: Option<u64>,
    pub child_exit: Option<u64>,
    pub zombies: usize,
    pub switches: u64,
    pub output: Vec<String>,
    pub reaped: bool,
}

/// 起一轮 fork 演示：一个根进程 fork 出子进程，wait 回收，退出码原样传出。
pub fn fork_demo() -> Result<ForkOutcome, &'static str> {
    let (physical_memory_offset, kernel_flags, kernel_root_physical, user_code, user_data) =
        kernel_context()?;
    let image = fork_image();
    if image.is_empty() || image.len() > vm::PAGE_SIZE {
        return Err("fork demo image does not fit one page");
    }
    LAST_WAIT_STATUS.store(u64::MAX, Ordering::Release);
    let parent = create_process(
        1,
        "fork-parent",
        image,
        &label_for(1),
        physical_memory_offset,
        kernel_root_physical,
        user_code,
        user_data,
    )?;
    let report = run_guarded(|| run_table(alloc::vec![parent], kernel_root_physical, kernel_flags))?;
    let mut parent_exit = None;
    let mut child_exit = None;
    let mut child_pid = 0u64;
    for process in &report.processes {
        match process.name {
            "fork-parent" => parent_exit = process.exit_code,
            "fork-child" => {
                child_exit = process.exit_code;
                child_pid = process.pid;
            }
            _ => {}
        }
    }
    let wait_status = LAST_WAIT_STATUS.load(Ordering::Acquire);
    let output = report
        .output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(String::from)
        .collect();
    let reaped = child_pid != 0
        // 会话根进程（pid 1）没人 wait，留一个僵尸是预期的。
        && report.zombies <= 1
        && parent_exit == child_exit
        && child_exit == Some(wait_status);
    Ok(ForkOutcome {
        parent: 1,
        child: child_pid,
        wait_status,
        parent_exit,
        child_exit,
        zombies: report.zombies,
        switches: report.switches,
        output,
        reaped,
    })
}

pub fn init(physical_memory_offset: u64) {
    PHYSICAL_MEMORY_OFFSET.store(physical_memory_offset, Ordering::Release);
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// 起一轮内嵌演示镜像会话：创建 `count` 个进程并让调度器跑到全部退出。
pub fn run(count: usize) -> Result<RunReport, &'static str> {
    let result = run_guarded(|| run_session(count.clamp(1, MAX_PROCESSES)));
    record(&result);
    result
}

/// 起一轮真实 ELF 会话：每个 `images[i]` 一个进程（同一个映像可以跑多次，
/// 共享内存演示就靠这个）。
pub fn run_elf_session(images: &[&[u8]]) -> Result<RunReport, &'static str> {
    let result = run_guarded(|| run_images(images));
    record(&result);
    result
}

fn run_guarded<F>(body: F) -> Result<RunReport, &'static str>
where
    F: FnOnce() -> Result<RunReport, &'static str>,
{
    if ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("a user process session is already running");
    }
    let result = body();
    ACTIVE.store(false, Ordering::Release);
    result
}

fn record(result: &Result<RunReport, &'static str>) {
    let Ok(report) = result else {
        return;
    };
    let mut rows = Vec::new();
    for process in &report.processes {
        rows.push(ProcSummary {
            pid: process.pid,
            name: process.name,
            ticks: process.ticks,
            switches: process.switches,
            writes: process.writes,
            exit_code: process.exit_code,
        });
    }
    *LAST_REPORT.lock() = Some((rows, report.ticks, report.switches, report.wall_ticks));
}

fn kernel_context() -> Result<(u64, Cr3Flags, u64, u16, u16), &'static str> {
    let physical_memory_offset = PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire);
    if physical_memory_offset == 0 {
        return Err("proc::init was not called");
    }
    let (user_code, user_data) = user_selectors().ok_or("ring3 support is not initialised")?;
    let (kernel_frame, kernel_flags) = Cr3::read();
    let kernel_root_physical = kernel_frame.start_address().as_u64();
    Ok((
        physical_memory_offset,
        kernel_flags,
        kernel_root_physical,
        user_code,
        user_data,
    ))
}

fn run_session(count: usize) -> Result<RunReport, &'static str> {
    let (physical_memory_offset, kernel_flags, kernel_root_physical, user_code, user_data) =
        kernel_context()?;
    let image = demo_image();
    if image.is_empty() || image.len() > vm::PAGE_SIZE {
        return Err("demo image does not fit one page");
    }

    crate::serial::write_str("proc: creating ");
    crate::serial::write_u64(count as u64);
    crate::serial::write_str(" ring3 processes, quantum ");
    crate::serial::write_u64(QUANTUM_TICKS as u64);
    crate::serial::write_str(" tick(s)\n");

    let mut procs = Vec::new();
    for index in 0..count {
        let pid = index as u64 + 1;
        let name = match index {
            0 => "proc-a",
            1 => "proc-b",
            2 => "proc-c",
            3 => "proc-d",
            4 => "proc-e",
            _ => "proc-f",
        };
        procs.push(create_process(
            pid,
            name,
            image,
            &label_for(pid),
            physical_memory_offset,
            kernel_root_physical,
            user_code,
            user_data,
        )?);
        crate::serial::write_str("proc: pid ");
        crate::serial::write_u64(pid);
        crate::serial::write_str(" ready\n");
    }

    run_table(procs, kernel_root_physical, kernel_flags)
}

fn run_images(images: &[&[u8]]) -> Result<RunReport, &'static str> {
    if images.is_empty() {
        return Err("no ELF images supplied");
    }
    if images.len() > MAX_PROCESSES {
        return Err("too many ELF images for one session");
    }
    let (physical_memory_offset, kernel_flags, kernel_root_physical, user_code, user_data) =
        kernel_context()?;
    let names = ["guest-1", "guest-2", "guest-3", "guest-4", "guest-5", "guest-6"];
    let mut procs = Vec::new();
    for (index, image) in images.iter().enumerate() {
        let pid = index as u64 + 1;
        procs.push(create_elf_process(
            pid,
            names[index],
            image,
            physical_memory_offset,
            kernel_root_physical,
            user_code,
            user_data,
        )?);
    }
    run_table(procs, kernel_root_physical, kernel_flags)
}

fn run_table(
    mut procs: Vec<Process>,
    kernel_root_physical: u64,
    kernel_flags: Cr3Flags,
) -> Result<RunReport, &'static str> {
    if procs.is_empty() {
        return Err("no processes to run");
    }
    let mut table = ProcTable {
        procs: core::mem::take(&mut procs),
        current: 0,
        quantum_left: QUANTUM_TICKS,
        kernel_root_physical,
        kernel_flags,
        output: Vec::new(),
    };
    table.procs[0].state = ProcState::Running;
    let first_context = table.procs[0].ctx;
    let first_fpu = &*table.procs[0].fpu as *const FpuState as u64;
    let first_root = table.procs[0].space.root_physical();
    unsafe {
        core::ptr::copy_nonoverlapping(&first_context, core::ptr::addr_of_mut!(RESUME_SLOT), 1);
        PROC_KERNEL_FPU_PTR = core::ptr::addr_of_mut!(KERNEL_FPU) as u64;
    }
    CREAM_CURRENT_FX_STATE.store(first_fpu, Ordering::Release);

    let start_tick = crate::interrupts::ticks();
    *TABLE.lock() = Some(table);

    crate::serial::write_str("proc: entering ring3 at pid 1\n");
    unsafe {
        Cr3::write(
            PhysFrame::containing_address(PhysAddr::new(first_root)),
            kernel_flags,
        );
        cream_proc_enter(core::ptr::addr_of!(RESUME_SLOT));
        Cr3::write(
            PhysFrame::containing_address(PhysAddr::new(kernel_root_physical)),
            kernel_flags,
        );
    }
    CREAM_CURRENT_FX_STATE.store(core::ptr::addr_of_mut!(KERNEL_FPU) as u64, Ordering::Release);

    let wall_ticks = crate::interrupts::ticks().saturating_sub(start_tick);
    let table = TABLE.lock().take();
    let Some(table) = table else {
        return Err("process table vanished");
    };
    let mut processes = Vec::new();
    let mut zombies = 0usize;
    for process in &table.procs {
        let exit_code = match process.state {
            ProcState::Exited(code) => {
                zombies += 1;
                Some(code)
            }
            ProcState::Reaped(code) => Some(code),
            _ => None,
        };
        processes.push(ProcReport {
            pid: process.pid,
            name: process.name,
            ticks: process.ticks,
            switches: process.switches,
            writes: process.writes,
            exit_code,
            root_physical: process.space.root_physical(),
        });
    }
    let output = String::from_utf8_lossy(&table.output).into_owned();
    Ok(RunReport {
        processes,
        ticks: TOTAL_TICKS.load(Ordering::Relaxed),
        switches: TOTAL_SWITCHES.load(Ordering::Relaxed),
        wall_ticks,
        output,
        zombies,
    })
}

fn label_for(pid: u64) -> [u8; LABEL_LEN] {
    let mut label = [b'-'; LABEL_LEN];
    let prefix = b"proc-";
    label[..prefix.len()].copy_from_slice(prefix);
    label[prefix.len()] = b'0' + (pid % 10) as u8;
    label
}

fn create_process(
    pid: u64,
    name: &'static str,
    image: &[u8],
    label: &[u8; LABEL_LEN],
    physical_memory_offset: u64,
    kernel_root_physical: u64,
    user_code: u16,
    user_data: u16,
) -> Result<Process, &'static str> {
    let mut space = Space::new(physical_memory_offset, kernel_root_physical)?;
    space.map_zero_pages(DEMO_CODE_VA, 1, false, true, vm::RegionKind::Image)?;
    space.map_zero_pages(DEMO_DATA_VA, 1, false, false, vm::RegionKind::Image)?;
    space.map_zero_pages(
        vm::STACK_BASE,
        vm::STACK_PAGES,
        true,
        false,
        vm::RegionKind::Stack,
    )?;
    space.write(DEMO_CODE_VA, image)?;
    space.write(DEMO_DATA_VA, label)?;

    let mut ctx = InterruptContext::zeroed();
    ctx.rip = DEMO_CODE_VA;
    ctx.cs = u64::from(user_code);
    ctx.rflags = 0x202;
    ctx.rsp = vm::STACK_TOP;
    ctx.ss = u64::from(user_data);
    Ok(Process {
        pid,
        name,
        parent: 0,
        state: ProcState::Ready,
        ctx,
        fpu: Box::new(FpuState::default_state()),
        space,
        ticks: 0,
        switches: 0,
        writes: 0,
    })
}

fn create_elf_process(
    pid: u64,
    name: &'static str,
    image: &[u8],
    physical_memory_offset: u64,
    kernel_root_physical: u64,
    user_code: u16,
    user_data: u16,
) -> Result<Process, &'static str> {
    let mut space = Space::new(physical_memory_offset, kernel_root_physical)?;
    let entry = crate::dylib::load_executable(&mut space, image)?;
    space.map_zero_pages(
        vm::STACK_BASE,
        vm::STACK_PAGES,
        true,
        false,
        vm::RegionKind::Stack,
    )?;
    let mut ctx = InterruptContext::zeroed();
    ctx.rip = entry;
    ctx.cs = u64::from(user_code);
    ctx.rflags = 0x202;
    ctx.rsp = vm::STACK_TOP;
    ctx.ss = u64::from(user_data);
    Ok(Process {
        pid,
        name,
        parent: 0,
        state: ProcState::Ready,
        ctx,
        fpu: Box::new(FpuState::default_state()),
        space,
        ticks: 0,
        switches: 0,
        writes: 0,
    })
}

fn context_from_frame(frame: &SyscallFrame) -> InterruptContext {
    InterruptContext {
        r15: frame.r15,
        r14: frame.r14,
        r13: frame.r13,
        r12: frame.r12,
        r11: frame.r11,
        r10: frame.r10,
        r9: frame.r9,
        r8: frame.r8,
        rbp: frame.rbp,
        rdi: frame.rdi,
        rsi: frame.rsi,
        rdx: frame.rdx,
        rcx: frame.rcx,
        rbx: frame.rbx,
        rax: frame.rax,
        rip: frame.instruction_pointer,
        cs: frame.code_segment,
        rflags: frame.flags,
        rsp: frame.stack_pointer,
        ss: frame.stack_segment,
    }
}

fn switch_to(table: &ProcTable, index: usize) {
    let process = &table.procs[index];
    unsafe {
        Cr3::write(
            PhysFrame::containing_address(PhysAddr::new(process.space.root_physical())),
            table.kernel_flags,
        );
    }
    CREAM_CURRENT_FX_STATE.store(&*process.fpu as *const FpuState as u64, Ordering::Release);
}

/// 轮转：从 `from` 之后开始找下一个可运行的进程。
fn pick_next(table: &ProcTable, from: usize) -> Option<usize> {
    let count = table.procs.len();
    if count < 2 {
        return None;
    }
    for step in 1..=count {
        let index = (from + step) % count;
        if matches!(table.procs[index].state, ProcState::Ready) {
            return Some(index);
        }
    }
    None
}

/// 定时器中断钩子：被 ring3 打断时按时间片轮转。
pub fn timer_tick(context: *mut InterruptContext) -> Option<*mut InterruptContext> {
    if !ACTIVE.load(Ordering::Acquire) || context.is_null() {
        return None;
    }
    // 内核态不抢占：先看被打断的特权级，再决定是否碰进程表（避免与内核持锁路径死锁）。
    let interrupted_cs = unsafe { (*context).cs };
    if interrupted_cs & 3 != 3 {
        return None;
    }
    let mut guard = TABLE.lock();
    let Some(table) = guard.as_mut() else {
        return None;
    };
    let index = table.current;
    if index >= table.procs.len() {
        return None;
    }
    unsafe {
        core::ptr::copy_nonoverlapping(context, &mut table.procs[index].ctx, 1);
    }
    table.procs[index].ticks = table.procs[index].ticks.saturating_add(1);
    TOTAL_TICKS.fetch_add(1, Ordering::Relaxed);
    if table.quantum_left > 0 {
        table.quantum_left -= 1;
        return Some(context);
    }
    let Some(next) = pick_next(table, index) else {
        table.quantum_left = QUANTUM_TICKS;
        return Some(context);
    };
    table.procs[index].state = ProcState::Ready;
    table.procs[next].state = ProcState::Running;
    table.procs[next].switches = table.procs[next].switches.saturating_add(1);
    table.current = next;
    table.quantum_left = QUANTUM_TICKS;
    TOTAL_SWITCHES.fetch_add(1, Ordering::Relaxed);
    unsafe {
        core::ptr::copy_nonoverlapping(&table.procs[next].ctx, context, 1);
    }
    switch_to(table, next);
    Some(context)
}

fn exit_locked(table: &mut ProcTable, code: u64) -> u64 {
    let index = table.current;
    crate::serial::write_str("proc: pid ");
    crate::serial::write_u64(table.procs[index].pid);
    crate::serial::write_str(" exited with code ");
    crate::serial::write_u64(code);
    crate::serial::write_str("\n");
    table.procs[index].state = ProcState::Exited(code);
    // 进程生命周期闭环：唤醒阻塞在本进程上的父进程，并把退出码递进它的 rax，
    // 也就是父进程 `wait(child)` 的返回值。
    let exited_pid = table.procs[index].pid;
    for slot in 0..table.procs.len() {
        if slot == index {
            continue;
        }
        if let ProcState::Blocked(waiting) = table.procs[slot].state {
            if waiting == exited_pid {
                table.procs[slot].state = ProcState::Ready;
                table.procs[slot].ctx.rax = code;
                // 父进程等到了：本进程的退出码已交付，标记为已回收，不再留僵尸。
                table.procs[index].state = ProcState::Reaped(code);
                LAST_WAIT_STATUS.store(code, Ordering::Release);
            }
        }
    }
    let Some(next) = pick_next(table, index) else {
        unsafe {
            Cr3::write(
                PhysFrame::containing_address(PhysAddr::new(table.kernel_root_physical)),
                table.kernel_flags,
            );
        }
        CREAM_CURRENT_FX_STATE.store(core::ptr::addr_of_mut!(KERNEL_FPU) as u64, Ordering::Release);
        return 3;
    };
    table.procs[next].state = ProcState::Running;
    table.procs[next].switches = table.procs[next].switches.saturating_add(1);
    table.current = next;
    table.quantum_left = QUANTUM_TICKS;
    TOTAL_SWITCHES.fetch_add(1, Ordering::Relaxed);
    let next_context = table.procs[next].ctx;
    unsafe {
        core::ptr::copy_nonoverlapping(&next_context, core::ptr::addr_of_mut!(RESUME_SLOT), 1);
        PROC_RESUME_RSP = core::ptr::addr_of_mut!(RESUME_SLOT) as u64;
    }
    switch_to(table, next);
    2
}

fn yield_locked(table: &mut ProcTable, frame: &SyscallFrame) -> u64 {
    let index = table.current;
    let mut saved = context_from_frame(frame);
    saved.rax = 0;
    table.procs[index].ctx = saved;
    let Some(next) = pick_next(table, index) else {
        return 0;
    };
    table.procs[index].state = ProcState::Ready;
    table.procs[next].state = ProcState::Running;
    table.procs[next].switches = table.procs[next].switches.saturating_add(1);
    table.current = next;
    table.quantum_left = QUANTUM_TICKS;
    TOTAL_SWITCHES.fetch_add(1, Ordering::Relaxed);
    let next_context = table.procs[next].ctx;
    unsafe {
        core::ptr::copy_nonoverlapping(&next_context, core::ptr::addr_of_mut!(RESUME_SLOT), 1);
        PROC_RESUME_RSP = core::ptr::addr_of_mut!(RESUME_SLOT) as u64;
    }
    switch_to(table, next);
    2
}

/// 0x80 syscall 分发（仅在用户进程会话中生效）。返回值语义见 userland.rs 的入口汇编：
/// 0 = 回到当前进程；2 = 切到 PROC_RESUME_RSP；3 = 回内核（本轮会话结束）。
pub fn syscall(frame: *mut SyscallFrame) -> u64 {
    if frame.is_null() {
        return 3;
    }
    let frame = unsafe { &mut *frame };
    let mut guard = TABLE.lock();
    let Some(table) = guard.as_mut() else {
        return 3;
    };
    let index = table.current;
    if index >= table.procs.len() {
        return 3;
    }
    match frame.rax {
        abi::SYS_FORK => match fork_locked(table, frame) {
            Ok(child_pid) => {
                frame.rax = child_pid;
                0
            }
            Err(error) => {
                crate::serial::write_str("proc: fork failed: ");
                crate::serial::write_str(error);
                crate::serial::write_str("\n");
                frame.rax = u64::MAX;
                0
            }
        },
        abi::SYS_WAIT_CHILD => {
            let child = frame.rdi;
            wait_locked(table, frame, child)
        }
        abi::SYS_WRITE => {
            let descriptor = frame.rdi;
            let address = frame.rsi;
            let length = usize::try_from(frame.rdx).unwrap_or(usize::MAX);
            let mapped = table.procs[index].space.range_mapped(address, length);
            if (descriptor != 1 && descriptor != 2) || length == 0 || length > MAX_WRITE || !mapped {
                frame.rax = u64::MAX;
                return 0;
            }
            let mut bytes = alloc::vec![0u8; length];
            if table.procs[index].space.read_into(address, &mut bytes).is_err() {
                frame.rax = u64::MAX;
                return 0;
            }
            let ProcTable { procs, output, .. } = table;
            let process = &mut procs[index];
            process.writes = process.writes.saturating_add(1);
            crate::serial::write_str("[pid ");
            crate::serial::write_u64(process.pid);
            crate::serial::write_str(" tick ");
            crate::serial::write_u64(crate::interrupts::ticks());
            crate::serial::write_str(" write ");
            crate::serial::write_u64(process.writes);
            crate::serial::write_str("] ");
            crate::serial::write_bytes(&bytes);
            crate::serial::write_str("\n");
            if output.len() + bytes.len() <= OUTPUT_LIMIT {
                output.extend_from_slice(&bytes);
            }
            frame.rax = length as u64;
            0
        }
        abi::SYS_EXIT => {
            let code = frame.rdi;
            exit_locked(table, code)
        }
        abi::SYS_GET_TICKS => {
            frame.rax = crate::interrupts::ticks();
            0
        }
        abi::SYS_GETPID => {
            frame.rax = table.procs[index].pid;
            0
        }
        abi::SYS_YIELD => yield_locked(table, frame),
        abi::SYS_SBRK => {
            let delta = frame.rdi as i64;
            match table.procs[index].space.sbrk(delta) {
                Ok(previous) => frame.rax = previous,
                Err(error) => {
                    crate::serial::write_str("proc: sbrk failed: ");
                    crate::serial::write_str(error);
                    crate::serial::write_str("\n");
                    frame.rax = u64::MAX;
                }
            }
            0
        }
        _ => {
            if let Some(code) = crate::mmap::dispatch(&mut table.procs[index].space, frame) {
                return code;
            }
            frame.rax = u64::MAX;
            0
        }
    }
}
