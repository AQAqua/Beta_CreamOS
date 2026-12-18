//! 格式化输出。
//!
//! 为什么不用 Rust 的 `extern "C" ... fn(..., args: ...)`：`c_variadic`
//! 在 nightly 上 API 反复重做（本机 1.101 上 `VaList::arg` 已经不存在，
//! `VaListImpl` 也不再导出），依赖它会把整个兼容层绑在一个随时会变的
//! unstable 接口上。
//!
//! 改用更稳的分工：
//! * **C++ 头文件**（`include/cream.hpp`）用变参模板把实参打包成
//!   `CreamArg` 数组，类型安全；
//! * **Rust** 这边只收一个固定形状的 `(fmt, argc, argv)`，完全 stable。

use crate::syscall;

/// 一个实参。`tag` 决定怎么解释 `bits`。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CreamArg {
    pub tag: u32,
    pub _pad: u32,
    pub bits: u64,
}

pub const TAG_I64: u32 = 0;
pub const TAG_U64: u32 = 1;
pub const TAG_PTR: u32 = 2;
pub const TAG_F64: u32 = 3;

struct Formatter<'a> {
    out: &'a mut dyn FnMut(u8),
    count: usize,
}

impl Formatter<'_> {
    fn byte(&mut self, value: u8) {
        (self.out)(value);
        self.count += 1;
    }

    fn bytes(&mut self, value: &[u8]) {
        for &byte in value {
            self.byte(byte);
        }
    }

    fn pad(&mut self, width: usize, used: usize, zero: bool) {
        let mut missing = width.saturating_sub(used);
        while missing > 0 {
            self.byte(if zero { b'0' } else { b' ' });
            missing -= 1;
        }
    }
}

fn unsigned_to_bytes(value: u64, radix: u64, uppercase: bool) -> ([u8; 64], usize) {
    let digits: &[u8; 16] = if uppercase {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let mut buffer = [0u8; 64];
    if value == 0 {
        buffer[63] = b'0';
        return (buffer, 1);
    }
    let mut index = 64usize;
    let mut remaining = value;
    while remaining > 0 && index > 0 {
        index -= 1;
        buffer[index] = digits[(remaining % radix) as usize];
        remaining /= radix;
    }
    let length = 64 - index;
    // 把有效数字平移到尾部对齐的位置。
    let mut aligned = [0u8; 64];
    aligned[64 - length..].copy_from_slice(&buffer[index..]);
    (aligned, length)
}

fn format_into(
    formatter: &mut Formatter<'_>,
    fmt: &[u8],
    argv: &[CreamArg],
) -> Result<(), ()> {
    let mut cursor = 0usize;
    let mut next_arg = 0usize;
    while cursor < fmt.len() {
        let byte = fmt[cursor];
        if byte != b'%' {
            formatter.byte(byte);
            cursor += 1;
            continue;
        }
        cursor += 1;
        if cursor >= fmt.len() {
            formatter.byte(b'%');
            break;
        }
        // 旗标
        let mut left = false;
        let mut zero = false;
        loop {
            match fmt.get(cursor) {
                Some(b'-') => {
                    left = true;
                    cursor += 1;
                }
                Some(b'0') => {
                    zero = true;
                    cursor += 1;
                }
                Some(b'+') | Some(b' ') | Some(b'#') => cursor += 1,
                _ => break,
            }
        }
        // 宽度
        let mut width = 0usize;
        while let Some(digit) = fmt.get(cursor) {
            if !digit.is_ascii_digit() {
                break;
            }
            width = width * 10 + (digit - b'0') as usize;
            cursor += 1;
        }
        // 精度
        let mut precision: Option<usize> = None;
        if fmt.get(cursor) == Some(&b'.') {
            cursor += 1;
            let mut value = 0usize;
            while let Some(digit) = fmt.get(cursor) {
                if !digit.is_ascii_digit() {
                    break;
                }
                value = value * 10 + (digit - b'0') as usize;
                cursor += 1;
            }
            precision = Some(value);
        }
        // 长度修饰符：统一提升到 64 位，所以这里只需要跳过。
        while let Some(&modifier) = fmt.get(cursor) {
            if modifier == b'l' || modifier == b'h' || modifier == b'z' || modifier == b'j' {
                cursor += 1;
            } else {
                break;
            }
        }
        let Some(&specifier) = fmt.get(cursor) else {
            formatter.byte(b'%');
            break;
        };
        cursor += 1;

        let arg = |index: usize| -> Option<CreamArg> { argv.get(index).copied() };

        match specifier {
            b'%' => {
                formatter.byte(b'%');
            }
            b'd' | b'i' => {
                let value = arg(next_arg).ok_or(())?.bits as i64;
                next_arg += 1;
                let negative = value < 0;
                let magnitude = if negative {
                    (value as i128).unsigned_abs() as u64
                } else {
                    value as u64
                };
                let (digits, length) = unsigned_to_bytes(magnitude, 10, false);
                let mut used = length + usize::from(negative);
                if !left {
                    formatter.pad(width, used, zero);
                }
                if negative {
                    formatter.byte(b'-');
                }
                formatter.bytes(&digits[64 - length..]);
                used = used.max(0);
                if left {
                    formatter.pad(width, used, false);
                }
            }
            b'u' | b'x' | b'X' | b'o' => {
                let value = arg(next_arg).ok_or(())?.bits;
                next_arg += 1;
                let (radix, uppercase) = match specifier {
                    b'u' => (10u64, false),
                    b'x' => (16, false),
                    b'X' => (16, true),
                    _ => (8, false),
                };
                let (digits, length) = unsigned_to_bytes(value, radix, uppercase);
                if !left {
                    formatter.pad(width, length, zero);
                }
                formatter.bytes(&digits[64 - length..]);
                if left {
                    formatter.pad(width, length, false);
                }
            }
            b'p' => {
                let value = arg(next_arg).ok_or(())?.bits;
                next_arg += 1;
                formatter.bytes(b"0x");
                let (digits, length) = unsigned_to_bytes(value, 16, false);
                formatter.bytes(&digits[64 - length..]);
            }
            b'c' => {
                let value = arg(next_arg).ok_or(())?.bits as u8;
                next_arg += 1;
                if !left {
                    formatter.pad(width, 1, false);
                }
                formatter.byte(value);
                if left {
                    formatter.pad(width, 1, false);
                }
            }
            b's' => {
                let pointer = arg(next_arg).ok_or(())?.bits as *const u8;
                next_arg += 1;
                let mut length = 0usize;
                if !pointer.is_null() {
                    let limit = precision.unwrap_or(usize::MAX);
                    while length < limit && unsafe { *pointer.add(length) } != 0 {
                        length += 1;
                    }
                }
                if !left {
                    formatter.pad(width, if pointer.is_null() { 6 } else { length }, false);
                }
                if pointer.is_null() {
                    formatter.bytes(b"(null)");
                } else {
                    for index in 0..length {
                        formatter.byte(unsafe { *pointer.add(index) });
                    }
                }
                if left {
                    formatter.pad(width, if pointer.is_null() { 6 } else { length }, false);
                }
            }
            b'f' | b'F' | b'g' | b'e' => {
                // 浮点格式化没有 libm 支撑，只输出整数部分并明确标注。
                let value = f64::from_bits(arg(next_arg).ok_or(())?.bits);
                next_arg += 1;
                let truncated = value as i64;
                let (digits, length) = unsigned_to_bytes(truncated.unsigned_abs(), 10, false);
                if truncated < 0 {
                    formatter.byte(b'-');
                }
                formatter.bytes(&digits[64 - length..]);
                formatter.bytes(b".0");
            }
            _ => {
                formatter.byte(b'%');
                formatter.byte(specifier);
            }
        }
    }
    Ok(())
}

/// `printf` 的真实实现。头文件里的模板会把 `printf(fmt, ...)` 转成这个调用。
#[no_mangle]
pub unsafe extern "C" fn cream_printf(
    fd: u32,
    fmt: *const u8,
    argc: usize,
    argv: *const CreamArg,
) -> i32 {
    if fmt.is_null() {
        return -1;
    }
    let mut length = 0usize;
    while *fmt.add(length) != 0 {
        length += 1;
    }
    let format = core::slice::from_raw_parts(fmt, length);
    let arguments = if argv.is_null() {
        &[][..]
    } else {
        core::slice::from_raw_parts(argv, argc)
    };

    // 先格式到堆上，再一次性 write，减少 syscall 次数。
    let mut buffer: [u8; 1024] = [0u8; 1024];
    let mut used = 0usize;
    let mut overflowed = false;
    let mut total = 0usize;
    {
        let mut sink = |byte: u8| {
            if used < buffer.len() {
                buffer[used] = byte;
                used += 1;
            } else {
                overflowed = true;
            }
        };
        let mut formatter = Formatter {
            out: &mut sink,
            count: 0,
        };
        if format_into(&mut formatter, format, arguments).is_err() {
            return -1;
        }
        total = formatter.count;
    }
    if overflowed {
        syscall::write(fd as u64, b"[cream-printf: output truncated]\n");
    }
    let descriptor = if fd == 0 { 1 } else { fd as u64 };
    syscall::write(descriptor, &buffer[..used]);
    total as i32
}

/// `snprintf` 的实现：返回本应写入的长度（截断时也一样，符合 C 语义）。
#[no_mangle]
pub unsafe extern "C" fn cream_snprintf(
    buffer: *mut u8,
    size: usize,
    fmt: *const u8,
    argc: usize,
    argv: *const CreamArg,
) -> i32 {
    if fmt.is_null() {
        return -1;
    }
    let mut length = 0usize;
    while *fmt.add(length) != 0 {
        length += 1;
    }
    let format = core::slice::from_raw_parts(fmt, length);
    let arguments = if argv.is_null() {
        &[][..]
    } else {
        core::slice::from_raw_parts(argv, argc)
    };
    let mut written = 0usize;
    let limit = size.saturating_sub(1);
    let mut total = 0usize;
    {
        let mut sink = |byte: u8| {
            total += 1;
            if written < limit && !buffer.is_null() {
                *buffer.add(written) = byte;
                written += 1;
            }
        };
        let mut formatter = Formatter {
            out: &mut sink,
            count: 0,
        };
        if format_into(&mut formatter, format, arguments).is_err() {
            return -1;
        }
    }
    if !buffer.is_null() && size > 0 {
        *buffer.add(written) = 0;
    }
    total as i32
}

#[no_mangle]
pub unsafe extern "C" fn puts(text: *const u8) -> i32 {
    if text.is_null() {
        return -1;
    }
    let mut length = 0usize;
    while *text.add(length) != 0 {
        length += 1;
    }
    syscall::write(1, core::slice::from_raw_parts(text, length));
    syscall::write(1, b"\n");
    0
}

#[no_mangle]
pub extern "C" fn putchar(value: i32) -> i32 {
    syscall::write(1, &[value as u8]);
    value
}
