//! C 字符串子集。
//!
//! `malloc` 系列与 `mem*` 系列由 `compiler_builtins` 与 `heap` 提供；这里补
//! clang 会直接发调用、但 `compiler_builtins` 不带的那批字符串函数。

fn c_strlen(text: *const u8) -> usize {
    let mut length = 0usize;
    unsafe {
        while *text.add(length) != 0 {
            length += 1;
        }
    }
    length
}

#[no_mangle]
pub unsafe extern "C" fn strlen(text: *const u8) -> usize {
    if text.is_null() {
        return 0;
    }
    c_strlen(text)
}

#[no_mangle]
pub unsafe extern "C" fn strcmp(left: *const u8, right: *const u8) -> i32 {
    let mut index = 0usize;
    loop {
        let a = *left.add(index);
        let b = *right.add(index);
        if a != b || a == 0 {
            return a as i32 - b as i32;
        }
        index += 1;
    }
}

#[no_mangle]
pub unsafe extern "C" fn strncmp(left: *const u8, right: *const u8, count: usize) -> i32 {
    let mut index = 0usize;
    while index < count {
        let a = *left.add(index);
        let b = *right.add(index);
        if a != b || a == 0 {
            return a as i32 - b as i32;
        }
        index += 1;
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn strcpy(destination: *mut u8, source: *const u8) -> *mut u8 {
    let mut index = 0usize;
    loop {
        let byte = *source.add(index);
        *destination.add(index) = byte;
        if byte == 0 {
            return destination;
        }
        index += 1;
    }
}

#[no_mangle]
pub unsafe extern "C" fn strncpy(destination: *mut u8, source: *const u8, count: usize) -> *mut u8 {
    let mut index = 0usize;
    while index < count {
        let byte = *source.add(index);
        *destination.add(index) = byte;
        if byte == 0 {
            break;
        }
        index += 1;
    }
    while index < count {
        *destination.add(index) = 0;
        index += 1;
    }
    destination
}

#[no_mangle]
pub unsafe extern "C" fn strcat(destination: *mut u8, source: *const u8) -> *mut u8 {
    let base = c_strlen(destination);
    strcpy(destination.add(base), source);
    destination
}

#[no_mangle]
pub unsafe extern "C" fn strchr(text: *const u8, needle: i32) -> *const u8 {
    let target = needle as u8;
    let mut index = 0usize;
    loop {
        let byte = *text.add(index);
        if byte == target {
            return text.add(index);
        }
        if byte == 0 {
            return core::ptr::null();
        }
        index += 1;
    }
}
