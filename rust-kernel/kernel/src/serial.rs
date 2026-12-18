const COM1: u16 = 0x3f8;

pub fn init() {
    write_register(1, 0x00);
    write_register(3, 0x80);
    write_register(0, 0x03);
    write_register(1, 0x00);
    write_register(3, 0x03);
    write_register(2, 0xc7);
    write_register(4, 0x0b);
}

pub fn write_str(text: &str) {
    for byte in text.bytes() {
        if byte == b'\n' {
            write_byte(b'\r');
        }
        write_byte(byte);
    }
}

pub fn write_bytes(bytes: &[u8]) {
    for &byte in bytes {
        write_byte(byte);
    }
}

pub fn write_u64(mut value: u64) {
    let mut digits = [0u8; 20];
    let mut length = 0;
    loop {
        digits[length] = b'0' + (value % 10) as u8;
        length += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    while length > 0 {
        length -= 1;
        write_byte(digits[length]);
    }
}

pub fn write_hex(value: u64) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut started = false;
    let mut shift = 60i32;
    while shift >= 0 {
        let digit = ((value >> shift) & 0x0f) as usize;
        if digit != 0 || started || shift == 0 {
            started = true;
            write_byte(HEX[digit]);
        }
        shift -= 4;
    }
}

pub fn write_hex_byte(value: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    write_byte(HEX[(value >> 4) as usize]);
    write_byte(HEX[(value & 0x0f) as usize]);
}

pub fn try_read_byte() -> Option<u8> {
    let lsr = unsafe { in_byte(COM1 + 5) };
    // 没有 UART 时端口读回 0xFF；bit7 在真实 16550 上恒为 0。
    // 不挡掉的话会把 0xFF 当成按键喂给 shell。
    if lsr & 0x80 != 0 || lsr & 1 == 0 {
        None
    } else {
        Some(unsafe { in_byte(COM1) })
    }
}

fn write_byte(byte: u8) {
    // 真机可能没有 COM1（或固件把它关了）：此时 LSR 读回 0x00/0xFF，
    // 原来的无界等待会让内核在 serial::init() 的第一条输出就永久卡住，
    // 表现正是“跳转后黑屏/停在引导日志”。有 UART 时行为不变。
    let lsr = unsafe { in_byte(COM1 + 5) };
    if lsr & 0x80 != 0 {
        return; // 没有 UART，直接丢弃输出
    }
    for _ in 0..100_000 {
        if lsr & 0x20 != 0 {
            unsafe { out_byte(COM1, byte) }
            return;
        }
        core::hint::spin_loop();
        let lsr = unsafe { in_byte(COM1 + 5) };
        if lsr & 0x80 != 0 {
            return;
        }
        if lsr & 0x20 != 0 {
            unsafe { out_byte(COM1, byte) }
            return;
        }
    }
}

fn write_register(offset: u16, value: u8) {
    unsafe { out_byte(COM1 + offset, value) }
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
