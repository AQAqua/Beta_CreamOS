use alloc::alloc::alloc;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::alloc::Layout;
use core::marker::PhantomData;
use core::mem::size_of;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use crate::sync::Mutex;

use crate::task::{Scheduler, SchedulerError, TaskId, TaskState};

const KERNEL_STACK_SIZE: usize = 16 * 1024;
/// 每个内核线程的栈大小（资源预算表用）。
pub const TASK_STACK_SIZE: usize = KERNEL_STACK_SIZE;
/// 调度器的任务槽位上限。
pub const TASK_SLOTS: usize = crate::task::MAX_TASKS;
const DEMO_WORK_UNITS: u64 = 500_000;

static PREEMPTION_COUNT: AtomicUsize = AtomicUsize::new(0);
static CURRENT_TASK: AtomicU64 = AtomicU64::new(0);
#[no_mangle]
pub static CREAM_CURRENT_FX_STATE: AtomicU64 = AtomicU64::new(0);
static SCHEDULER_READY: AtomicBool = AtomicBool::new(false);
static DEMO_ACTIVE: AtomicBool = AtomicBool::new(false);
static TIMER_CONTEXT_SWITCHES: AtomicU64 = AtomicU64::new(0);
static DEMO_COUNTERS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

#[repr(align(16))]
struct KernelStack([u8; KERNEL_STACK_SIZE]);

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

static mut BOOT_FPU_STATE: FpuState = FpuState::default_state();

/// 中断/异常现场的寄存器镜像（低地址在上，与 cream_timer_interrupt_stub 的压栈顺序一致）。
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct InterruptContext {
    pub(crate) r15: u64,
    pub(crate) r14: u64,
    pub(crate) r13: u64,
    pub(crate) r12: u64,
    pub(crate) r11: u64,
    pub(crate) r10: u64,
    pub(crate) r9: u64,
    pub(crate) r8: u64,
    pub(crate) rbp: u64,
    pub(crate) rdi: u64,
    pub(crate) rsi: u64,
    pub(crate) rdx: u64,
    pub(crate) rcx: u64,
    pub(crate) rbx: u64,
    pub(crate) rax: u64,
    pub(crate) rip: u64,
    pub(crate) cs: u64,
    pub(crate) rflags: u64,
    pub(crate) rsp: u64,
    pub(crate) ss: u64,
}

impl InterruptContext {
    pub(crate) const fn zeroed() -> Self {
        Self {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rbp: 0,
            rdi: 0,
            rsi: 0,
            rdx: 0,
            rcx: 0,
            rbx: 0,
            rax: 0,
            rip: 0,
            cs: 0,
            rflags: 0,
            rsp: 0,
            ss: 0,
        }
    }
}

fn allocate_fpu_state() -> Result<Box<FpuState>, SchedulerError> {
    let layout = Layout::new::<FpuState>();
    let state = unsafe { alloc(layout) as *mut FpuState };
    if state.is_null() {
        return Err(SchedulerError::OutOfMemory);
    }
    unsafe {
        state.write(FpuState::default_state());
        Ok(Box::from_raw(state))
    }
}

struct KernelThread {
    id: TaskId,
    _stack: Option<Box<KernelStack>>,
    saved_rsp: u64,
    fpu_state: u64,
    _fpu_state: Option<Box<FpuState>>,
    wake_at: Option<u64>,
    entry: Option<fn()>,
}

struct ThreadRuntime {
    policy: Scheduler,
    threads: Vec<KernelThread>,
    current: TaskId,
}

static RUNTIME: Mutex<Option<ThreadRuntime>> = Mutex::new(None);

pub struct PreemptionGuard {
    _not_send: PhantomData<*mut ()>,
}

impl PreemptionGuard {
    pub(crate) fn new() -> Self {
        PREEMPTION_COUNT.fetch_add(1, Ordering::SeqCst);
        Self {
            _not_send: PhantomData,
        }
    }
}

impl Drop for PreemptionGuard {
    fn drop(&mut self) {
        PREEMPTION_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn init() -> Result<(), SchedulerError> {
    x86_64::instructions::interrupts::without_interrupts(|| {
        if SCHEDULER_READY.load(Ordering::Acquire) {
            return Ok(());
        }

        let boot_fpu_state = core::ptr::addr_of_mut!(BOOT_FPU_STATE) as u64;
        unsafe {
            core::arch::asm!(
                "fxsave64 [{state}]",
                state = in(reg) boot_fpu_state,
                options(nostack, preserves_flags)
            );
        }
        CREAM_CURRENT_FX_STATE.store(boot_fpu_state, Ordering::Release);

        let mut policy = Scheduler::new();
        let boot_task = policy.spawn("kernel", 0)?;
        policy.schedule().ok_or(SchedulerError::InvalidState)?;
        let mut threads = Vec::new();
        threads
            .try_reserve(1)
            .map_err(|_| SchedulerError::OutOfMemory)?;
        threads.push(KernelThread {
            id: boot_task,
            _stack: None,
            saved_rsp: 0,
            fpu_state: boot_fpu_state,
            _fpu_state: None,
            wake_at: None,
            entry: None,
        });
        *RUNTIME.lock() = Some(ThreadRuntime {
            policy,
            threads,
            current: boot_task,
        });
        CURRENT_TASK.store(boot_task, Ordering::Release);
        SCHEDULER_READY.store(true, Ordering::Release);
        Ok(())
    })
}

pub fn spawn_kernel_thread(
    name: &str,
    nice: i8,
    entry: fn(),
) -> Result<TaskId, SchedulerError> {
    if !SCHEDULER_READY.load(Ordering::Acquire) {
        return Err(SchedulerError::SchedulerNotInitialized);
    }

    let mut stack = allocate_stack()?;
    let fpu_state = allocate_fpu_state()?;
    let stack_top = stack.0.as_mut_ptr().wrapping_add(KERNEL_STACK_SIZE) as usize;
    let context = (stack_top - size_of::<InterruptContext>()) as *mut InterruptContext;
    let code_segment: u16;
    let stack_segment: u16;
    unsafe {
        core::arch::asm!(
            "mov {0:x}, cs",
            "mov {1:x}, ss",
            out(reg) code_segment,
            out(reg) stack_segment,
            options(nomem, nostack, preserves_flags)
        );
        context.write(InterruptContext {
            r15: 0,
            r14: 0,
            r13: 0,
            r12: 0,
            r11: 0,
            r10: 0,
            r9: 0,
            r8: 0,
            rbp: 0,
            rdi: 0,
            rsi: 0,
            rdx: 0,
            rcx: 0,
            rbx: 0,
            rax: 0,
            rip: thread_trampoline as *const () as u64,
            cs: u64::from(code_segment),
            rflags: 0x202,
            rsp: (stack_top - 8) as u64,
            ss: u64::from(stack_segment),
        });
    }

    x86_64::instructions::interrupts::without_interrupts(|| {
        let mut runtime = RUNTIME.lock();
        let runtime = runtime
            .as_mut()
            .ok_or(SchedulerError::SchedulerNotInitialized)?;
        runtime
            .threads
            .try_reserve(1)
            .map_err(|_| SchedulerError::OutOfMemory)?;
        let id = runtime.policy.spawn(name, nice)?;
        runtime.threads.push(KernelThread {
            id,
            _stack: Some(stack),
            saved_rsp: context as u64,
            fpu_state: fpu_state.as_ref() as *const FpuState as u64,
            _fpu_state: Some(fpu_state),
            wake_at: None,
            entry: Some(entry),
        });
        Ok(id)
    })
}

pub fn yield_now() {
    if SCHEDULER_READY.load(Ordering::Acquire) && PREEMPTION_COUNT.load(Ordering::SeqCst) == 0 {
        unsafe {
            core::arch::asm!("int 0x81");
        }
    }
}

pub fn sleep_ticks(ticks: u64) -> Result<(), SchedulerError> {
    if ticks == 0 {
        yield_now();
        return Ok(());
    }
    if !SCHEDULER_READY.load(Ordering::Acquire) {
        return Err(SchedulerError::SchedulerNotInitialized);
    }
    if PREEMPTION_COUNT.load(Ordering::SeqCst) != 0 {
        return Err(SchedulerError::InvalidState);
    }

    x86_64::instructions::interrupts::without_interrupts(|| {
        {
            let mut runtime = RUNTIME.lock();
            let runtime = runtime
                .as_mut()
                .ok_or(SchedulerError::SchedulerNotInitialized)?;
            if runtime.policy.runnable_count() <= 1 {
                return Err(SchedulerError::InvalidState);
            }
            let current = runtime.current;
            let thread = runtime
                .threads
                .iter_mut()
                .find(|thread| thread.id == current)
                .ok_or(SchedulerError::NoCurrentTask)?;
            thread.wake_at = Some(crate::interrupts::ticks().saturating_add(ticks));
            runtime.policy.mark_current_blocked()?;
        }
        unsafe {
            core::arch::asm!("int 0x81");
        }
        Ok(())
    })
}

/// 内核线程调度器快照：(id, name, state, nice, runtime_ns)，供 `ps` 展示。
pub fn snapshot() -> alloc::vec::Vec<(u64, alloc::string::String, &'static str, i8, u64)> {
    let mut rows = alloc::vec::Vec::new();
    let guard = RUNTIME.lock();
    if let Some(runtime) = guard.as_ref() {
        for (id, name, state, nice, runtime_ns, _vruntime) in runtime.policy.snapshot() {
            let label = match state {
                crate::task::TaskState::Ready => "ready",
                crate::task::TaskState::Running => "running",
                crate::task::TaskState::Blocked => "blocked",
                crate::task::TaskState::Terminated => "exit",
            };
            rows.push((id, name, label, nice, runtime_ns));
        }
    }
    rows
}

/// 按任务 id 结束内核线程（任务管理器用）。
pub fn terminate(id: TaskId) -> Result<(), SchedulerError> {
    let mut guard = RUNTIME.lock();
    match guard.as_mut() {
        Some(runtime) => runtime.policy.terminate(id),
        None => Err(SchedulerError::SchedulerNotInitialized),
    }
}

pub fn current_task() -> Option<TaskId> {
    let current = CURRENT_TASK.load(Ordering::Acquire);
    (current != 0).then_some(current)
}

pub fn scheduler_smoke_test() -> Result<[u64; 2], SchedulerError> {
    if DEMO_ACTIVE.swap(true, Ordering::AcqRel) {
        return Err(SchedulerError::InvalidState);
    }
    let _demo_guard = DemoGuard;
    DEMO_COUNTERS[0].store(0, Ordering::Release);
    DEMO_COUNTERS[1].store(0, Ordering::Release);
    let preemptions_before = TIMER_CONTEXT_SWITCHES.load(Ordering::Acquire);
    spawn_kernel_thread("sched-test-a", 0, demo_worker_a)?;
    spawn_kernel_thread("sched-test-b", 0, demo_worker_b)?;

    while DEMO_COUNTERS
        .iter()
        .any(|counter| counter.load(Ordering::Acquire) < DEMO_WORK_UNITS)
    {
        yield_now();
        core::hint::spin_loop();
    }
    if TIMER_CONTEXT_SWITCHES.load(Ordering::Acquire) == preemptions_before {
        return Err(SchedulerError::InvalidState);
    }
    Ok([
        DEMO_COUNTERS[0].load(Ordering::Acquire),
        DEMO_COUNTERS[1].load(Ordering::Acquire),
    ])
}

struct DemoGuard;

impl Drop for DemoGuard {
    fn drop(&mut self) {
        DEMO_ACTIVE.store(false, Ordering::Release);
    }
}

extern "C" fn thread_trampoline() -> ! {
    let task = CURRENT_TASK.load(Ordering::Acquire);
    let entry = x86_64::instructions::interrupts::without_interrupts(|| {
        RUNTIME
            .lock()
            .as_ref()
            .and_then(|runtime| runtime.threads.iter().find(|thread| thread.id == task))
            .and_then(|thread| thread.entry)
    });
    if let Some(entry) = entry {
        entry();
    }
    exit_current_thread()
}

fn demo_worker_a() {
    for _ in 0..DEMO_WORK_UNITS {
        DEMO_COUNTERS[0].fetch_add(1, Ordering::Relaxed);
    }
}

fn demo_worker_b() {
    for _ in 0..DEMO_WORK_UNITS {
        DEMO_COUNTERS[1].fetch_add(1, Ordering::Relaxed);
    }
}

fn allocate_stack() -> Result<Box<KernelStack>, SchedulerError> {
    let layout = Layout::new::<KernelStack>();
    let stack = unsafe { alloc(layout) as *mut KernelStack };
    if stack.is_null() {
        return Err(SchedulerError::OutOfMemory);
    }
    unsafe {
        stack.write(KernelStack([0; KERNEL_STACK_SIZE]));
        Ok(Box::from_raw(stack))
    }
}

fn exit_current_thread() -> ! {
    if !SCHEDULER_READY.load(Ordering::Acquire) {
        halt_forever();
    }
    let terminated = x86_64::instructions::interrupts::without_interrupts(|| {
        let result = {
            let mut runtime = RUNTIME.lock();
            let runtime = runtime.as_mut().ok_or(SchedulerError::SchedulerNotInitialized)?;
            runtime.policy.mark_current_terminated()
        };
        if result.is_ok() {
            unsafe {
                core::arch::asm!("int 0x81");
            }
        }
        result
    });
    if terminated.is_err() {
        halt_forever();
    }
    halt_forever()
}

pub(crate) fn timer_dispatch(context: *mut InterruptContext) -> *mut InterruptContext {
    schedule_context(context, true)
}

pub(crate) fn yield_dispatch(context: *mut InterruptContext) -> *mut InterruptContext {
    schedule_context(context, false)
}

fn schedule_context(
    context: *mut InterruptContext,
    from_timer: bool,
) -> *mut InterruptContext {
    if context.is_null()
        || !SCHEDULER_READY.load(Ordering::Acquire)
        || PREEMPTION_COUNT.load(Ordering::SeqCst) != 0
    {
        return context;
    }

    let runtime = x86_64::instructions::interrupts::without_interrupts(|| {
        let mut guard = RUNTIME.lock();
        let Some(runtime) = guard.as_mut() else {
            return context;
        };
        let saved_cs = unsafe { (*context).cs };
        if saved_cs & 0x3 != 0 {
            return context;
        }
        let current = runtime.current;
        let Some(thread) = runtime
            .threads
            .iter_mut()
            .find(|thread| thread.id == current)
        else {
            return context;
        };
        thread.saved_rsp = context as u64;

        if from_timer {
            let wake_preemption = wake_sleepers(runtime);
            if !runtime.policy.timer_tick(crate::interrupts::TIMER_TICK_NS)
                && !wake_preemption
            {
                return context;
            }
        }

        reap_terminated(runtime);
        let next = if runtime.policy.state(current) == Ok(TaskState::Running) && !from_timer {
            runtime.policy.yield_current().ok().flatten()
        } else {
            runtime.policy.schedule()
        };
        let Some(next) = next else {
            return context;
        };
        let Some(next_thread) = runtime.threads.iter().find(|thread| thread.id == next) else {
            return context;
        };
        if next_thread.saved_rsp == 0 {
            return context;
        }
        let next_rsp = next_thread.saved_rsp as *mut InterruptContext;
        CREAM_CURRENT_FX_STATE.store(next_thread.fpu_state, Ordering::Release);
        if from_timer && next != current {
            TIMER_CONTEXT_SWITCHES.fetch_add(1, Ordering::Relaxed);
        }
        runtime.current = next;
        CURRENT_TASK.store(next, Ordering::Release);
        next_rsp
    });
    runtime
}

fn wake_sleepers(runtime: &mut ThreadRuntime) -> bool {
    let now = crate::interrupts::ticks();
    let mut should_preempt = false;
    for thread in &mut runtime.threads {
        if thread.wake_at.is_some_and(|deadline| deadline <= now) {
            if runtime.policy.wake(thread.id).is_ok() {
                should_preempt |= runtime
                    .policy
                    .should_preempt_for_wakeup(thread.id)
                    .unwrap_or(false);
                thread.wake_at = None;
            }
        }
    }
    should_preempt
}

fn reap_terminated(runtime: &mut ThreadRuntime) {
    let mut index = 0;
    while index < runtime.threads.len() {
        let id = runtime.threads[index].id;
        if id != runtime.current && runtime.policy.state(id) == Ok(TaskState::Terminated) {
            let _ = runtime.policy.reap_terminated(id);
            runtime.threads.remove(index);
        } else {
            index += 1;
        }
    }
}

fn halt_forever() -> ! {
    loop {
        x86_64::instructions::hlt();
    }
}

core::arch::global_asm!(
    r#"
    .global cream_timer_interrupt_stub
    .type cream_timer_interrupt_stub, @function
cream_timer_interrupt_stub:
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rax, qword ptr [rip + CREAM_CURRENT_FX_STATE]
    fxsave64 [rax]
    mov rdi, rsp
    and rsp, -16
    call cream_timer_dispatch
    mov rsp, rax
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

    .global cream_yield_interrupt_stub
    .type cream_yield_interrupt_stub, @function
cream_yield_interrupt_stub:
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rax, qword ptr [rip + CREAM_CURRENT_FX_STATE]
    fxsave64 [rax]
    mov rdi, rsp
    and rsp, -16
    call cream_yield_dispatch
    mov rsp, rax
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
"#
);

#[no_mangle]
extern "C" fn cream_timer_dispatch(context: *mut InterruptContext) -> *mut InterruptContext {
    crate::interrupts::record_timer_tick();
    crate::interrupts::acknowledge_timer_interrupt();
    // 定时器先问进程层：ring3 被打断时由它做轮转与地址空间切换。
    if let Some(next) = crate::proc::timer_tick(context) {
        return next;
    }
    timer_dispatch(context)
}

#[no_mangle]
extern "C" fn cream_yield_dispatch(context: *mut InterruptContext) -> *mut InterruptContext {
    yield_dispatch(context)
}

