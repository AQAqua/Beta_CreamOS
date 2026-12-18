use core::sync::atomic::{AtomicU64, Ordering};
use lazy_static::lazy_static;
use pic8259::ChainedPics;
use crate::sync::Mutex;
use x86_64::structures::idt::{
    InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode,
};
use x86_64::{PrivilegeLevel, VirtAddr};

const PIC_1_OFFSET: u8 = 32;
const PIC_2_OFFSET: u8 = PIC_1_OFFSET + 8;
const PIT_FREQUENCY: u32 = 1_193_182;
const TIMER_HZ: u32 = 100;
pub const TICKS_PER_SECOND: u64 = TIMER_HZ as u64;
pub const TIMER_TICK_NS: u64 = 1_000_000_000 / TIMER_HZ as u64;
const KEY_QUEUE_CAPACITY: usize = 256;
const MOUSE_QUEUE_CAPACITY: usize = 128;

static TICKS: AtomicU64 = AtomicU64::new(0);
static KEY_HEAD: AtomicU64 = AtomicU64::new(0);
static KEY_TAIL: AtomicU64 = AtomicU64::new(0);
static KEY_QUEUE: [core::sync::atomic::AtomicU8; KEY_QUEUE_CAPACITY] =
    [const { core::sync::atomic::AtomicU8::new(0) }; KEY_QUEUE_CAPACITY];
static MOUSE_HEAD: AtomicU64 = AtomicU64::new(0);
static MOUSE_TAIL: AtomicU64 = AtomicU64::new(0);
static MOUSE_INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static MOUSE_QUEUE: [core::sync::atomic::AtomicU8; MOUSE_QUEUE_CAPACITY] =
    [const { core::sync::atomic::AtomicU8::new(0) }; MOUSE_QUEUE_CAPACITY];

lazy_static! {
    static ref IDT: InterruptDescriptorTable = {
        let mut idt = InterruptDescriptorTable::new();
        unsafe {
            idt[InterruptIndex::Timer.as_u8()].set_handler_addr(VirtAddr::new(
                cream_timer_interrupt_stub as *const () as u64,
            ));
            idt[0x81].set_handler_addr(VirtAddr::new(
                cream_yield_interrupt_stub as *const () as u64,
            ));
            // 第二阶段的自检中断桩：验证「global_asm 桩 -> Rust 处理函数 -> iretq」
            // 这条路径，和定时器/yield 桩共用同一张 IDT。
            idt[0x82].set_handler_addr(VirtAddr::new(
                crate::asmx::asmx_selfcheck_stub as *const () as u64,
            ));
        }
        idt[InterruptIndex::Keyboard.as_u8()].set_handler_fn(keyboard_handler);
        idt[InterruptIndex::Mouse.as_u8()].set_handler_fn(mouse_handler);
        idt.page_fault.set_handler_fn(page_fault_handler);
        idt.double_fault.set_handler_fn(double_fault_handler);
        idt.general_protection_fault.set_handler_fn(general_protection_handler);
        idt.invalid_opcode.set_handler_fn(invalid_opcode_handler);
        unsafe {
            idt[0x80]
                .set_handler_addr(VirtAddr::new(
                    crate::userland::user_syscall_entry as *const () as u64,
                ))
                .set_privilege_level(PrivilegeLevel::Ring3);
        }
        idt
    };
    static ref PICS: Mutex<ChainedPics> =
        Mutex::new(unsafe { ChainedPics::new(PIC_1_OFFSET, PIC_2_OFFSET) });
}

extern "C" {
    fn cream_timer_interrupt_stub();
    fn cream_yield_interrupt_stub();
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum InterruptIndex {
    Timer = PIC_1_OFFSET,
    Keyboard = PIC_1_OFFSET + 1,
    Mouse = PIC_2_OFFSET + 4,
}

impl InterruptIndex {
    fn as_u8(self) -> u8 {
        self as u8
    }
}

/// 早期异常处理：在任何驱动初始化之前装载带 #PF / #DF / #GP / #UD 的 IDT。
///
/// 之前内核在 `interrupts::init()` 之前一直用固件留下的 IDT，那张表的 0x08 和
/// 0x0E 门并不存在（甚至它的页不在新页表里），于是任何一次缺页会直接
/// #PF -> #DF -> 三重故障 -> 机器复位，串口上一行提示都没有。
pub fn init_early() {
    IDT.load();
    crate::serial::write_str("IDT: early exception handlers installed
");
}

pub fn init() {
    IDT.load();
    unsafe {
        {
            let mut pics = PICS.lock();
            pics.initialize();
            pics.write_masks(0b1111_1000, 0xff);
        }
        set_pit_frequency();
        x86_64::instructions::interrupts::enable();
    }
}

pub fn init_mouse() -> Result<(), &'static str> {
    x86_64::instructions::interrupts::without_interrupts(|| unsafe {
        {
            let mut pics = PICS.lock();
            let masks = pics.read_masks();
            pics.write_masks(masks[0] & !(1 << 2), masks[1] | (1 << 4));
        }
        if !wait_input_empty() {
            return Err("controller input buffer did not clear");
        }
        out_byte(0x64, 0xa8);
        if !wait_input_empty() {
            return Err("auxiliary port enable timed out");
        }
        out_byte(0x64, 0x20);
        if !wait_output_full() {
            return Err("controller command-byte read timed out");
        }
        let command = in_byte(0x60);
        if !wait_input_empty() {
            return Err("controller input buffer stayed busy");
        }
        out_byte(0x64, 0x60);
        if !wait_input_empty() {
            return Err("controller command-byte write timed out");
        }
        // bootkey fix: enable keyboard IRQ (bit0) and keyboard device (clear bit4).
        // Previously only the mouse interrupt was enabled; firmware that leaves the
        // keyboard disabled or its IRQ masked means no IRQ1 scancodes ever arrive.
        out_byte(0x60, (command | 0x03) & !0x30);
        mouse_command(0xf6).map_err(|error| {
            if error == "mouse command rejected" {
                "mouse reset command was rejected"
            } else {
                error
            }
        })?;
        mouse_command(0xf4).map_err(|error| {
            if error == "mouse command rejected" {
                "mouse reporting command was rejected"
            } else {
                error
            }
        })?;

        for _ in 0..16 {
            if in_byte(0x64) & 0x01 == 0 {
                break;
            }
            let _ = in_byte(0x60);
        }
        let head = MOUSE_HEAD.load(Ordering::Relaxed);
        MOUSE_TAIL.store(head, Ordering::Relaxed);
        let mut pics = PICS.lock();
        let masks = pics.read_masks();
        pics.write_masks(masks[0] & !(1 << 2), masks[1] & !(1 << 4));
        Ok(())
    })
}

/// Inject a set-1 scancode coming from a USB HID keyboard.
/// The UI's scancode decoder is shared with PS/2, so USB keys reuse the same path.
/// Mask IRQ1 and IRQ12 so the ps2 module is the only reader of port 0x60.
pub fn mask_ps2_irqs() {
    x86_64::instructions::interrupts::without_interrupts(|| unsafe {
        let mut pics = PICS.lock();
        let masks = pics.read_masks();
        pics.write_masks(masks[0] | (1 << 1), masks[1] | (1 << 4));
    });
}

pub fn push_scancode(scancode: u8) {
    let head = KEY_HEAD.load(Ordering::Relaxed);
    let tail = KEY_TAIL.load(Ordering::Acquire);
    if head.wrapping_sub(tail) < KEY_QUEUE_CAPACITY as u64 {
        KEY_QUEUE[head as usize % KEY_QUEUE_CAPACITY].store(scancode, Ordering::Relaxed);
        KEY_HEAD.store(head.wrapping_add(1), Ordering::Release);
    }
}

/// Inject a raw byte into the PS/2 mouse packet stream (3-byte packets).
/// USB HID mice are converted to PS/2 packet format before reaching this point.
pub fn push_mouse_byte(byte: u8) {
    let head = MOUSE_HEAD.load(Ordering::Relaxed);
    let tail = MOUSE_TAIL.load(Ordering::Acquire);
    if head.wrapping_sub(tail) < MOUSE_QUEUE_CAPACITY as u64 {
        MOUSE_QUEUE[head as usize % MOUSE_QUEUE_CAPACITY].store(byte, Ordering::Relaxed);
        MOUSE_HEAD.store(head.wrapping_add(1), Ordering::Release);
    }
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub(crate) fn record_timer_tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn acknowledge_timer_interrupt() {
    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Timer.as_u8())
    };
}

pub fn pop_mouse_byte() -> Option<u8> {
    let tail = MOUSE_TAIL.load(Ordering::Relaxed);
    if tail == MOUSE_HEAD.load(Ordering::Acquire) {
        return None;
    }
    let value = MOUSE_QUEUE[tail as usize % MOUSE_QUEUE_CAPACITY].load(Ordering::Relaxed);
    MOUSE_TAIL.store(tail.wrapping_add(1), Ordering::Release);
    Some(value)
}

pub fn poll_ps2_output() -> Option<(bool, u8)> {
    x86_64::instructions::interrupts::without_interrupts(|| unsafe {
        let status = in_byte(0x64);
        if status & 0x01 == 0 {
            return None;
        }
        let data = in_byte(0x60);
        Some((status & 0x20 != 0, data))
    })
}

/// PS/2 键盘改为轮询模式并独占端口 0x60。
///
/// 部分固件即使把 i8042 命令字节的键盘中断位打开，也从不向 CPU 递交 IRQ1，
/// 此时内核一个键都收不到。这里直接把 IRQ1 在 PIC 上屏蔽，改由输入循环读取
/// 端口 0x60 —— 只有一个消费者，也就同时消除了旧版本「IRQ 处理程序与轮询
/// 争抢同一个字节导致丢键」的竞态。
pub fn enable_ps2_keyboard_polling() {
    x86_64::instructions::interrupts::without_interrupts(|| unsafe {
        let mut pics = PICS.lock();
        let masks = pics.read_masks();
        pics.write_masks(masks[0] | (1 << 1), masks[1]);
    });
}

/// 读取一个待处理的 PS/2 键盘字节（不含鼠标字节）。
///
/// 状态寄存器 bit0 = 输出缓冲区满，bit5 = 该字节来自 AUX（鼠标）。鼠标仍走
/// IRQ12，所以这里只取 bit5 为 0 的键盘数据，避免抢走鼠标包。
/// 尽最大努力使能 PS/2 键盘设备，与鼠标初始化结果无关。
///
/// `init_mouse()` 在早期任一步失败就会 return Err，而写命令字节（打开键盘
/// 中断位、清键盘时钟禁止位）在那之后才执行 —— 于是键盘可能一直是禁用态。
/// 这里单独做一遍，任何一步失败都直接放弃，不影响启动。
pub fn force_enable_ps2_keyboard() {
    x86_64::instructions::interrupts::without_interrupts(|| unsafe {
        // 有界等待控制器输入缓冲区空闲，避免在没有 i8042 的机器上死等。
        let mut free = false;
        for _ in 0..100_000u32 {
            if in_byte(0x64) & 0x02 == 0 {
                free = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !free {
            return;
        }
        out_byte(0x64, 0x20); // 读命令字节
        let mut ready = false;
        for _ in 0..100_000u32 {
            if in_byte(0x64) & 0x01 != 0 {
                ready = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !ready {
            return;
        }
        let command = in_byte(0x60);
        // bit0 打开键盘中断，bit4 清掉键盘时钟禁止；保留鼠标相关位不变。
        let updated = (command | 0x01) & !0x10;
        for _ in 0..100_000u32 {
            if in_byte(0x64) & 0x02 == 0 {
                out_byte(0x64, 0x60); // 写命令字节
                out_byte(0x60, updated);
                break;
            }
            core::hint::spin_loop();
        }
    });
}
/// PS/2 键盘自检：在串口留下决定性证据，区分「控制器不存在」「键盘被禁用」
/// 「扫描已开启」这三种情况。任何一步失败都只打印、不阻塞启动。
pub fn ps2_keyboard_selftest() {
    x86_64::instructions::interrupts::without_interrupts(|| unsafe {
        // 1) 控制器是否存在：读状态寄存器。真实 i8042 的 0x64 不会恒为 0xFF。
        let status = in_byte(0x64);
        crate::serial::write_str("PS2 selftest: status=");
        crate::serial::write_hex_byte(status);
        if status == 0xff {
            crate::serial::write_str(" (no i8042 controller)\n");
            return;
        }
        crate::serial::write_str("\n");

        // 2) 读命令字节，确认键盘时钟与中断位。
        out_byte(0x64, 0x20);
        let mut ready = false;
        for _ in 0..200_000u32 {
            if in_byte(0x64) & 0x01 != 0 {
                ready = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !ready {
            crate::serial::write_str("PS2 selftest: command byte read timed out\n");
            return;
        }
        let command = in_byte(0x60);
        crate::serial::write_str("PS2 selftest: cc=");
        crate::serial::write_hex_byte(command);
        crate::serial::write_str("\n");

        // 3) 发送 0xF4（启用键盘扫描），等 ACK 0xFA。收到 ACK 说明键盘设备
        //    真的在应答，之后任何按键都应当能在 0x60 上被轮询读到。
        out_byte(0x60, 0xf4);
        let mut ack = None;
        for _ in 0..400_000u32 {
            if in_byte(0x64) & 0x01 != 0 {
                ack = Some(in_byte(0x60));
                break;
            }
            core::hint::spin_loop();
        }
        match ack {
            Some(0xfa) => crate::serial::write_str("PS2 selftest: keyboard ACK, scanning on\n"),
            Some(other) => {
                crate::serial::write_str("PS2 selftest: unexpected reply ");
                crate::serial::write_hex_byte(other);
                crate::serial::write_str("\n");
            }
            None => crate::serial::write_str("PS2 selftest: no ACK from keyboard\n"),
        }
    });
}
pub fn poll_ps2_keyboard() -> Option<u8> {
    x86_64::instructions::interrupts::without_interrupts(|| unsafe {
        let status = in_byte(0x64);
        if status & 0x01 == 0 {
            return None;
        }
        if status & 0x20 != 0 {
            return None;
        }
        Some(in_byte(0x60))
    })
}
pub fn clear_mouse_queue() {
    x86_64::instructions::interrupts::without_interrupts(|| {
        let head = MOUSE_HEAD.load(Ordering::Relaxed);
        MOUSE_TAIL.store(head, Ordering::Relaxed);
    });
}

pub fn mouse_interrupts() -> u64 {
    MOUSE_INTERRUPTS.load(Ordering::Relaxed)
}

pub fn pop_scancode() -> Option<u8> {
    let tail = KEY_TAIL.load(Ordering::Relaxed);
    if tail == KEY_HEAD.load(Ordering::Acquire) {
        return None;
    }
    let value = KEY_QUEUE[tail as usize % KEY_QUEUE_CAPACITY].load(Ordering::Relaxed);
    KEY_TAIL.store(tail.wrapping_add(1), Ordering::Release);
    Some(value)
}

pub fn wait_for_interrupt() {
    x86_64::instructions::hlt();
}

extern "x86-interrupt" fn keyboard_handler(_stack_frame: InterruptStackFrame) {
    let scancode = unsafe { in_byte(0x60) };
    let head = KEY_HEAD.load(Ordering::Relaxed);
    let tail = KEY_TAIL.load(Ordering::Acquire);
    if head.wrapping_sub(tail) < KEY_QUEUE_CAPACITY as u64 {
        KEY_QUEUE[head as usize % KEY_QUEUE_CAPACITY].store(scancode, Ordering::Relaxed);
        KEY_HEAD.store(head.wrapping_add(1), Ordering::Release);
    }
    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Keyboard.as_u8())
    };
}

extern "x86-interrupt" fn mouse_handler(_stack_frame: InterruptStackFrame) {
    let byte = unsafe { in_byte(0x60) };
    MOUSE_INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    let head = MOUSE_HEAD.load(Ordering::Relaxed);
    let tail = MOUSE_TAIL.load(Ordering::Acquire);
    if head.wrapping_sub(tail) < MOUSE_QUEUE_CAPACITY as u64 {
        MOUSE_QUEUE[head as usize % MOUSE_QUEUE_CAPACITY].store(byte, Ordering::Relaxed);
        MOUSE_HEAD.store(head.wrapping_add(1), Ordering::Release);
    }
    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Mouse.as_u8())
    };
}

unsafe fn mouse_command(value: u8) -> Result<(), &'static str> {
    if !wait_input_empty() {
        return Err("mouse command input timed out");
    }
    out_byte(0x64, 0xd4);
    if !wait_input_empty() {
        return Err("mouse data input timed out");
    }
    out_byte(0x60, value);
    if !wait_output_full() {
        return Err("mouse command acknowledgement timed out");
    }
    if in_byte(0x60) != 0xfa {
        return Err("mouse command rejected");
    }
    Ok(())
}

unsafe fn wait_input_empty() -> bool {
    for _ in 0..100_000 {
        if in_byte(0x64) & 0x02 == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn wait_output_full() -> bool {
    for _ in 0..100_000 {
        if in_byte(0x64) & 0x01 != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn set_pit_frequency() {
    let divisor = (PIT_FREQUENCY / TIMER_HZ) as u16;
    out_byte(0x43, 0x36);
    out_byte(0x40, divisor as u8);
    out_byte(0x40, (divisor >> 8) as u8);
}

unsafe fn in_byte(port: u16) -> u8 {
    let value: u8;
    core::arch::asm!(
        "in al, dx",
        in("dx") port,
        out("al") value,
        options(nomem, nostack, preserves_flags)
    );
    value
}

unsafe fn out_byte(port: u16, value: u8) {
    core::arch::asm!(
        "out dx, al",
        in("dx") port,
        in("al") value,
        options(nomem, nostack, preserves_flags)
    );
}

// ===========================================================================
// 早期异常处理：把「静默重启」变成可读的诊断信息。
// ===========================================================================

fn halt_forever() -> ! {
    loop {
        x86_64::instructions::hlt();
    }
}

fn write_hex(value: u64) {
    crate::serial::write_str("0x");
    for shift in (0..8).rev() {
        crate::serial::write_hex_byte(((value >> (shift * 8)) & 0xff) as u8);
    }
}

extern "x86-interrupt" fn page_fault_handler(
    _stack_frame: InterruptStackFrame,
    error_code: PageFaultErrorCode,
) {
    let cr2 = x86_64::registers::control::Cr2::read()
        .map(|value| value.as_u64())
        .unwrap_or(u64::MAX);
    crate::serial::write_str("\nFATAL: page fault, CR2=");
    write_hex(cr2);
    crate::serial::write_str(" error=");
    write_hex(error_code.bits());
    crate::serial::write_str(" (\u{9875}\u{9762}\u{672a}\u{6620}\u{5c04}\u{ff0c}\u{5185}\u{6838}\u{505c}\u{673a})\n");
    halt_forever()
}

extern "x86-interrupt" fn double_fault_handler(
    _stack_frame: InterruptStackFrame,
    error_code: u64,
) -> ! {
    crate::serial::write_str("\nFATAL: double fault, error=");
    write_hex(error_code);
    crate::serial::write_str("\n");
    halt_forever()
}

extern "x86-interrupt" fn general_protection_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) {
    crate::serial::write_str("\nFATAL: general protection fault, error=");
    write_hex(error_code);
    crate::serial::write_str(" rip=");
    write_hex(stack_frame.instruction_pointer.as_u64());
    crate::serial::write_str(" cs=");
    write_hex(u64::from(stack_frame.code_segment.0));
    crate::serial::write_str(" rsp=");
    write_hex(stack_frame.stack_pointer.as_u64());
    crate::serial::write_str("\n");
    halt_forever()
}

extern "x86-interrupt" fn invalid_opcode_handler(_stack_frame: InterruptStackFrame) {
    crate::serial::write_str("\nFATAL: invalid opcode\n");
    halt_forever()
}
