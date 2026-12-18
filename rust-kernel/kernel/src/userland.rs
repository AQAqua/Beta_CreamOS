use alloc::boxed::Box;
use alloc::vec::Vec;
use core::arch::{global_asm, x86_64::__cpuid};
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use lazy_static::lazy_static;
use x86_64::instructions::{
    segmentation::{self, Segment},
    tables::load_tss,
};
use x86_64::registers::control::Cr3;
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::tss::TaskStateSegment;
use x86_64::{PrivilegeLevel, VirtAddr};

const PAGE_SIZE: usize = 4096;
const PAGE_MASK: u64 = 0x000f_ffff_ffff_f000;
const PRESENT: u64 = 1;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const HUGE_PAGE: u64 = 1 << 7;
const NO_EXECUTE: u64 = 1 << 63;
const USER_PML4_INDEX: usize = 255;
const USER_CODE_ADDRESS: u64 = 0x0000_7f80_0000_0000;
const USER_STACK_ADDRESS: u64 = USER_CODE_ADDRESS + 0x20_000;
const USER_TEXT_OFFSET: usize = 256;
const MAX_WRITE_LENGTH: usize = 256;
const NO_EXIT_CODE: u64 = u64::MAX;
const EFER_MSR: u32 = 0xc000_0080;
const EFER_NXE: u64 = 1 << 11;

static PHYSICAL_MEMORY_OFFSET: AtomicU64 = AtomicU64::new(0);
static PHYSICAL_MEMORY_OFFSET_VALID: AtomicBool = AtomicBool::new(false);
static GDT_READY: AtomicBool = AtomicBool::new(false);
static USER_TASK_ACTIVE: AtomicBool = AtomicBool::new(false);
static USER_EXIT_CODE: AtomicU64 = AtomicU64::new(NO_EXIT_CODE);
static USER_CODE_LENGTH: AtomicU64 = AtomicU64::new(0);

pub mod abi {
    pub const SYS_WRITE: u64 = 1;
    pub const SYS_EXIT: u64 = 2;
    pub const SYS_GET_TICKS: u64 = 3;
    pub const SYS_YIELD: u64 = 4;
    pub const SYS_GETPID: u64 = 5;
    /// 2026-12-13：进程堆扩容（mmap / 共享内存 / 动态链接演示用到）。
    pub const SYS_SBRK: u64 = 6;
    /// fork：复制调用者的地址空间，子进程返回 0，父进程返回子进程 pid。
    pub const SYS_FORK: u64 = 7;
    /// wait(child_pid)：回收子进程并拿到退出码（阻塞直到子进程退出）。
    pub const SYS_WAIT_CHILD: u64 = 8;
}

#[repr(align(16))]
struct KernelPrivilegeStack([u8; 16 * 1024]);

static mut KERNEL_PRIVILEGE_STACK: KernelPrivilegeStack = KernelPrivilegeStack([0; 16 * 1024]);

#[repr(C, align(4096))]
struct UserPage([u8; PAGE_SIZE]);

#[repr(C, align(4096))]
struct PageTable {
    entries: [u64; 512],
}

impl PageTable {
    fn zeroed() -> Self {
        Self { entries: [0; 512] }
    }
}

#[derive(Clone, Copy)]
struct Selectors {
    kernel_code: SegmentSelector,
    kernel_data: SegmentSelector,
    user_code: SegmentSelector,
    user_data: SegmentSelector,
    tss: SegmentSelector,
}

pub struct UserProgram<'a> {
    pub name: &'a str,
    pub code: &'a [u8],
    pub entry_offset: usize,
}

lazy_static! {
    static ref TSS: TaskStateSegment = {
        let stack_start = unsafe { core::ptr::addr_of!(KERNEL_PRIVILEGE_STACK.0) as u64 };
        let mut tss = TaskStateSegment::new();
        tss.privilege_stack_table[0] =
            VirtAddr::new(stack_start + core::mem::size_of::<KernelPrivilegeStack>() as u64);
        tss
    };
    static ref GDT: (GlobalDescriptorTable<32>, Selectors) = {
        let current_kernel_code = segmentation::CS::get_reg();
        let mut gdt = GlobalDescriptorTable::<32>::empty();
        while gdt.entries().len() < usize::from(current_kernel_code.index()) {
            gdt.append(Descriptor::kernel_code_segment());
        }
        let kernel_code = gdt.append(Descriptor::kernel_code_segment());
        let kernel_data = gdt.append(Descriptor::kernel_data_segment());
        let user_data = gdt.append(Descriptor::user_data_segment());
        let user_code = gdt.append(Descriptor::user_code_segment());
        let tss = gdt.append(Descriptor::tss_segment(&TSS));
        (
            gdt,
            Selectors {
                kernel_code,
                kernel_data,
                user_code: SegmentSelector::new(user_code.index(), PrivilegeLevel::Ring3),
                user_data: SegmentSelector::new(user_data.index(), PrivilegeLevel::Ring3),
                tss,
            },
        )
    };
}

global_asm!(
    r#"
    .global user_mode_enter
    user_mode_enter:
        push rbp
        push rbx
        push r12
        push r13
        push r14
        push r15
        pushfq
        mov qword ptr [rip + USER_RETURN_RSP], rsp
        push rcx
        push rsi
        push 0x202
        push rdx
        push rdi
        iretq

    .global user_mode_return
    user_mode_return:
        mov rsp, qword ptr [rip + USER_RETURN_RSP]
        popfq
        pop r15
        pop r14
        pop r13
        pop r12
        pop rbx
        pop rbp
        ret

    .global user_syscall_entry
    user_syscall_entry:
        cld
        push r15
        push r14
        push r13
        push r12
        push r11
        push r10
        push r9
        push r8
        push rbp
        push rdi
        push rsi
        push rdx
        push rcx
        push rbx
        push rax
        mov rdi, rsp
        call user_syscall_dispatch
        cmp rax, 2
        je user_syscall_switch
        cmp rax, 3
        je user_syscall_return
        test rax, rax
        jnz user_mode_return
        pop rax
        pop rbx
        pop rcx
        pop rdx
        pop rsi
        pop rdi
        pop rbp
        pop r8
        pop r9
        pop r10
        pop r11
        pop r12
        pop r13
        pop r14
        pop r15
        iretq

    user_syscall_switch:
        jmp cream_proc_resume

    user_syscall_return:
        jmp cream_proc_return_to_kernel
"#
);

extern "C" {
    fn user_mode_enter(entry: u64, stack: u64, user_code: u64, user_data: u64);
    pub fn user_syscall_entry();
}

#[no_mangle]
pub static mut USER_RETURN_RSP: u64 = 0;

/// int 0x80 的现场：前 15 个通用寄存器 + CPU 压入的 iret 帧。
/// 内存顺序与 user_syscall_entry 的压栈顺序一致（rax 在最低地址）。
#[repr(C)]
pub struct SyscallFrame {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub instruction_pointer: u64,
    pub code_segment: u64,
    pub flags: u64,
    pub stack_pointer: u64,
    pub stack_segment: u64,
}

struct UserMapping {
    physical_memory_offset: u64,
    page_tables: Vec<Box<PageTable>>,
    code: Box<UserPage>,
    stack: Box<UserPage>,
    root_modified: bool,
}

impl UserMapping {
    fn new(
        physical_memory_offset: u64,
        program: &UserProgram<'_>,
    ) -> Result<Self, &'static str> {
        if program.code.is_empty() || program.code.len() > PAGE_SIZE {
            return Err("user program must fit in one executable page");
        }
        if program.entry_offset >= program.code.len() {
            return Err("user program entry point is outside its image");
        }
        let mut mapping = Self {
            physical_memory_offset,
            page_tables: Vec::new(),
            code: Box::new(UserPage([0; PAGE_SIZE])),
            stack: Box::new(UserPage([0; PAGE_SIZE])),
            root_modified: false,
        };
        mapping.code.0[..program.code.len()].copy_from_slice(program.code);
        Ok(mapping)
    }

    fn install(&mut self) -> Result<(), &'static str> {
        let root = unsafe { active_root(self.physical_memory_offset)? };
        let root_entry = unsafe { ptr::read_volatile(&(*root).entries[USER_PML4_INDEX]) };
        if root_entry != 0 {
            return Err("reserved user address range is already mapped");
        }

        let code_physical = translate_virtual(
            &*self.code as *const UserPage as u64,
            self.physical_memory_offset,
        )
        .ok_or("cannot translate user code page")?;
        let stack_physical = translate_virtual(
            &*self.stack as *const UserPage as u64,
            self.physical_memory_offset,
        )
        .ok_or("cannot translate user stack page")?;
        self.root_modified = true;
        self.map_page(USER_CODE_ADDRESS, code_physical, false, true)?;
        self.map_page(USER_STACK_ADDRESS, stack_physical, true, false)?;
        unsafe { flush_tlb() };
        Ok(())
    }

    fn map_page(
        &mut self,
        virtual_address: u64,
        backing_physical: u64,
        writable: bool,
        executable: bool,
    ) -> Result<(), &'static str> {
        let physical_memory_offset = self.physical_memory_offset;
        let root = unsafe { active_root(physical_memory_offset)? };
        let p4_index = ((virtual_address >> 39) & 0x1ff) as usize;
        let p3_index = ((virtual_address >> 30) & 0x1ff) as usize;
        let p2_index = ((virtual_address >> 21) & 0x1ff) as usize;
        let p1_index = ((virtual_address >> 12) & 0x1ff) as usize;

        let p3 = unsafe {
            self.ensure_user_table(
                ptr::addr_of_mut!((*root).entries[p4_index]),
                physical_memory_offset,
            )?
        };
        let p2 = unsafe {
            self.ensure_user_table(
                ptr::addr_of_mut!((*p3).entries[p3_index]),
                physical_memory_offset,
            )?
        };
        let p1 = unsafe {
            self.ensure_user_table(
                ptr::addr_of_mut!((*p2).entries[p2_index]),
                physical_memory_offset,
            )?
        };

        let leaf = unsafe { &mut (*p1).entries[p1_index] };
        if *leaf & PRESENT != 0 {
            return Err("user page address collision");
        }
        let mut flags = PRESENT | USER;
        if writable {
            flags |= WRITABLE;
        }
        if !executable {
            flags |= NO_EXECUTE;
        }
        *leaf = backing_physical & PAGE_MASK | flags;
        Ok(())
    }

    unsafe fn ensure_user_table(
        &mut self,
        entry: *mut u64,
        physical_memory_offset: u64,
    ) -> Result<*mut PageTable, &'static str> {
        let value = ptr::read_volatile(entry);
        if value & PRESENT != 0 {
            if value & USER == 0 || value & HUGE_PAGE != 0 {
                return Err("user page-table path conflicts with an existing mapping");
            }
            let physical = value & PAGE_MASK;
            let virtual_table = physical_memory_offset
                .checked_add(physical)
                .ok_or("page-table address overflow")?;
            return Ok(virtual_table as *mut PageTable);
        }

        let mut table = Box::new(PageTable::zeroed());
        let table_virtual = (&mut *table) as *mut PageTable as u64;
        let table_physical = translate_virtual(table_virtual, physical_memory_offset)
            .ok_or("cannot translate allocated page table")?;
        let table_pointer = (&mut *table) as *mut PageTable;
        self.page_tables.push(table);
        ptr::write_volatile(
            entry,
            table_physical & PAGE_MASK | PRESENT | WRITABLE | USER,
        );
        Ok(table_pointer)
    }
}

impl Drop for UserMapping {
    fn drop(&mut self) {
        if !self.root_modified {
            return;
        }
        x86_64::instructions::interrupts::without_interrupts(|| unsafe {
            if let Ok(root) = active_root(self.physical_memory_offset) {
                ptr::write_volatile(&mut (*root).entries[USER_PML4_INDEX], 0);
                flush_tlb();
            }
        });
    }
}

pub fn init(physical_memory_offset: Option<u64>) -> Result<(), &'static str> {
    let physical_memory_offset =
        physical_memory_offset.ok_or("bootloader did not provide a physical-memory mapping")?;
    enable_nx()?;
    PHYSICAL_MEMORY_OFFSET.store(physical_memory_offset, Ordering::Release);
    PHYSICAL_MEMORY_OFFSET_VALID.store(true, Ordering::Release);
    init_gdt();
    Ok(())
}

pub fn run_smoke_test() -> Result<u64, &'static str> {
    const MESSAGE: &[u8] = b"CreamOS ring3 syscall: PASS\n";
    let mut image = Box::new(UserPage([0; PAGE_SIZE]));
    let code_length = prepare_demo_program(&mut image.0, MESSAGE)?;
    let program = UserProgram {
        name: "ring3-smoke",
        code: &image.0[..code_length],
        entry_offset: 0,
    };
    unsafe { run_program(program) }
}

/// Run a trusted raw x86_64 image at ring 3 using the CreamOS syscall ABI.
///
/// # Safety
/// The image must be valid executable code that uses only the documented syscalls
/// and terminates with `SYS_EXIT`; user-mode faults are not yet isolated per task.
pub unsafe fn run_program(program: UserProgram<'_>) -> Result<u64, &'static str> {
    if !PHYSICAL_MEMORY_OFFSET_VALID.load(Ordering::Acquire) || !GDT_READY.load(Ordering::Acquire) {
        return Err("ring3 support is not initialized");
    }
    if USER_TASK_ACTIVE.swap(true, Ordering::AcqRel) {
        return Err("a user task is already active");
    }
    let _active_guard = UserActiveGuard;

    let physical_memory_offset = PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire);
    let mut mapping = UserMapping::new(physical_memory_offset, &program)?;
    mapping.install()?;
    USER_CODE_LENGTH.store(program.code.len() as u64, Ordering::Release);
    USER_EXIT_CODE.store(NO_EXIT_CODE, Ordering::Release);
    let selectors = GDT.1;
    let user_stack = USER_STACK_ADDRESS + PAGE_SIZE as u64 - 16;
    crate::serial::write_str("Starting ring3 program: ");
    crate::serial::write_str(program.name);
    crate::serial::write_str("\n");
    unsafe {
        user_mode_enter(
            USER_CODE_ADDRESS + program.entry_offset as u64,
            user_stack,
            selectors.user_code.0 as u64,
            selectors.user_data.0 as u64,
        );
    }
    USER_CODE_LENGTH.store(0, Ordering::Release);
    let exit_code = USER_EXIT_CODE.load(Ordering::Acquire);
    if exit_code == NO_EXIT_CODE {
        return Err("user task returned without the exit system call");
    }
    Ok(exit_code)
}

#[no_mangle]
extern "C" fn user_syscall_dispatch(frame: *mut SyscallFrame) -> u64 {
    // C++ 兼容层（ELF64 guest）自带地址空间与 syscall 语义，优先接管。
    if crate::cxxldr::active() {
        return crate::cxxldr::dispatch(frame);
    }
    // 有进程会话时交给进程子系统：它负责退出、让出与跨地址空间切换。
    if crate::proc::active() {
        return crate::proc::syscall(frame);
    }
    let frame = unsafe { &mut *frame };
    match frame.rax {
        abi::SYS_WRITE => {
            let descriptor = frame.rdi;
            let address = frame.rsi;
            let length = usize::try_from(frame.rdx).unwrap_or(usize::MAX);
            let user_start = USER_CODE_ADDRESS;
            let user_end = USER_CODE_ADDRESS
                .saturating_add(USER_CODE_LENGTH.load(Ordering::Acquire));
            let Some(end) = address.checked_add(length as u64) else {
                frame.rax = u64::MAX;
                return 0;
            };
            if !matches!(descriptor, 1 | 2)
                || length > MAX_WRITE_LENGTH
                || address < user_start
                || end > user_end
            {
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
        abi::SYS_EXIT => {
            USER_EXIT_CODE.store(frame.rdi, Ordering::Release);
            1
        }
        abi::SYS_GET_TICKS => {
            frame.rax = crate::interrupts::ticks();
            0
        }
        abi::SYS_YIELD => {
            crate::threads::yield_now();
            frame.rax = 0;
            0
        }
        _ => {
            frame.rax = u64::MAX;
            0
        }
    }
}

fn init_gdt() {
    if GDT_READY.load(Ordering::Acquire) {
        return;
    }
    x86_64::instructions::interrupts::without_interrupts(|| {
        if GDT_READY.load(Ordering::Relaxed) {
            return;
        }
        let selectors = GDT.1;
        GDT.0.load();
        unsafe {
            segmentation::CS::set_reg(selectors.kernel_code);
            segmentation::SS::set_reg(selectors.kernel_data);
            segmentation::DS::set_reg(selectors.kernel_data);
            segmentation::ES::set_reg(selectors.kernel_data);
            load_tss(selectors.tss);
        }
        GDT_READY.store(true, Ordering::Release);
    });
}

fn enable_nx() -> Result<(), &'static str> {
    let max_extended = __cpuid(0x8000_0000).eax;
    if max_extended < 0x8000_0001 {
        return Err("CPU does not report extended feature flags");
    }
    if __cpuid(0x8000_0001).edx & (1 << 20) == 0 {
        return Err("CPU does not support NX page protection");
    }

    let mut eax: u32;
    let mut edx: u32;
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") EFER_MSR,
            out("eax") eax,
            out("edx") edx,
            options(nostack, preserves_flags)
        );
        let efer = (u64::from(edx) << 32) | u64::from(eax) | EFER_NXE;
        eax = efer as u32;
        edx = (efer >> 32) as u32;
        core::arch::asm!(
            "wrmsr",
            in("ecx") EFER_MSR,
            in("eax") eax,
            in("edx") edx,
            options(nostack, preserves_flags)
        );
    }
    Ok(())
}

unsafe fn active_root(physical_memory_offset: u64) -> Result<*mut PageTable, &'static str> {
    let root_physical = Cr3::read().0.start_address().as_u64();
    let root_virtual = physical_memory_offset
        .checked_add(root_physical)
        .ok_or("root page-table address overflow")?;
    Ok(root_virtual as *mut PageTable)
}

fn translate_virtual(virtual_address: u64, physical_memory_offset: u64) -> Option<u64> {
    let root_physical = Cr3::read().0.start_address().as_u64();
    let root_virtual = physical_memory_offset.checked_add(root_physical)?;
    let p4 = root_virtual as *const PageTable;
    let p4_entry =
        unsafe { ptr::read_volatile(&(*p4).entries[((virtual_address >> 39) & 0x1ff) as usize]) };
    if p4_entry & PRESENT == 0 {
        return None;
    }
    let p3 = physical_memory_offset.checked_add(p4_entry & PAGE_MASK)? as *const PageTable;
    let p3_entry =
        unsafe { ptr::read_volatile(&(*p3).entries[((virtual_address >> 30) & 0x1ff) as usize]) };
    if p3_entry & PRESENT == 0 {
        return None;
    }
    if p3_entry & HUGE_PAGE != 0 {
        return Some((p3_entry & 0x000f_ffff_c000_0000) | (virtual_address & 0x3fff_ffff));
    }
    let p2 = physical_memory_offset.checked_add(p3_entry & PAGE_MASK)? as *const PageTable;
    let p2_entry =
        unsafe { ptr::read_volatile(&(*p2).entries[((virtual_address >> 21) & 0x1ff) as usize]) };
    if p2_entry & PRESENT == 0 {
        return None;
    }
    if p2_entry & HUGE_PAGE != 0 {
        return Some((p2_entry & 0x000f_ffff_ffe0_0000) | (virtual_address & 0x1f_ffff));
    }
    let p1 = physical_memory_offset.checked_add(p2_entry & PAGE_MASK)? as *const PageTable;
    let p1_entry =
        unsafe { ptr::read_volatile(&(*p1).entries[((virtual_address >> 12) & 0x1ff) as usize]) };
    if p1_entry & PRESENT == 0 {
        return None;
    }
    Some((p1_entry & PAGE_MASK) | (virtual_address & 0xfff))
}

unsafe fn flush_tlb() {
    let (frame, flags) = Cr3::read();
    Cr3::write(frame, flags);
}

fn prepare_demo_program(
    buffer: &mut [u8; PAGE_SIZE],
    message: &[u8],
) -> Result<usize, &'static str> {
    let data_end = USER_TEXT_OFFSET
        .checked_add(message.len())
        .ok_or("user program data size overflow")?;
    if data_end > buffer.len() {
        return Err("user program message exceeds its code page");
    }

    let mut cursor = 0;
    emit(buffer, &mut cursor, &[0xb8])?;
    emit_u32(buffer, &mut cursor, abi::SYS_WRITE as u32)?;
    emit(buffer, &mut cursor, &[0xbf])?;
    emit_u32(buffer, &mut cursor, 1)?;
    emit(buffer, &mut cursor, &[0x48, 0xbe])?;
    emit_u64(
        buffer,
        &mut cursor,
        USER_CODE_ADDRESS + USER_TEXT_OFFSET as u64,
    )?;
    emit(buffer, &mut cursor, &[0xba])?;
    emit_u32(buffer, &mut cursor, message.len() as u32)?;
    emit(buffer, &mut cursor, &[0xcd, 0x80, 0xb8])?;
    emit_u32(buffer, &mut cursor, abi::SYS_EXIT as u32)?;
    emit(buffer, &mut cursor, &[0xbf])?;
    emit_u32(buffer, &mut cursor, 0)?;
    emit(buffer, &mut cursor, &[0xcd, 0x80, 0x0f, 0x0b])?;
    buffer[USER_TEXT_OFFSET..data_end].copy_from_slice(message);
    Ok(data_end)
}

fn emit(buffer: &mut [u8], cursor: &mut usize, bytes: &[u8]) -> Result<(), &'static str> {
    let end = cursor
        .checked_add(bytes.len())
        .ok_or("user code size overflow")?;
    if end > buffer.len() {
        return Err("user program exceeds its code page");
    }
    buffer[*cursor..end].copy_from_slice(bytes);
    *cursor = end;
    Ok(())
}

fn emit_u32(buffer: &mut [u8], cursor: &mut usize, value: u32) -> Result<(), &'static str> {
    emit(buffer, cursor, &value.to_le_bytes())
}

fn emit_u64(buffer: &mut [u8], cursor: &mut usize, value: u64) -> Result<(), &'static str> {
    emit(buffer, cursor, &value.to_le_bytes())
}

struct UserActiveGuard;

impl Drop for UserActiveGuard {
    fn drop(&mut self) {
        USER_TASK_ACTIVE.store(false, Ordering::Release);
    }
}

/// 供进程子系统使用的 ring3 段选择子（代码段、数据段）。
pub fn user_selectors() -> Option<(u16, u16)> {
    if !GDT_READY.load(Ordering::Acquire) {
        return None;
    }
    Some((GDT.1.user_code.0, GDT.1.user_data.0))
}

/// 把控制权交给 ring3（C++ 兼容层用）。
///
/// # 安全
/// `entry` 与 `stack` 必须落在调用方已经映射好的、带 USER 位的页里；
/// 本函数不做范围校验，只负责把返回点记进 `USER_RETURN_RSP` 后 `iretq`；
/// guest 用 `SYS_EXIT` 结束时由 `user_mode_return` 回到调用处。
pub unsafe fn enter_user_mode(entry: u64, stack: u64, user_code: u64, user_data: u64) {
    user_mode_enter(entry, stack, user_code, user_data);
}

/// 启动时由 bootloader 提供的物理内存窗口偏移。
pub fn physical_memory_offset() -> Option<u64> {
    if !PHYSICAL_MEMORY_OFFSET_VALID.load(Ordering::Acquire) {
        return None;
    }
    Some(PHYSICAL_MEMORY_OFFSET.load(Ordering::Acquire))
}
