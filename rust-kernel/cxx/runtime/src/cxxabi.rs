//! Itanium C++ ABI 的最小支撑集。
//!
//! 这个文件里的符号名就是 clang++ 实际发出的 mangled 名（已用 `llvm-nm`
//! 在实际产物上核对过）。缺一个就会在链接时报未定义符号，所以“支持到
//! 哪一步”是可以用链接器验证的客观事实，而不是口头声明。
//!
//! ## 真的支持
//! `operator new/delete`（含 sized / array 形式）、`__cxa_atexit` /
//! `__dso_handle`（全局对象析构）、`__cxa_guard_*`（函数内静态局部变量的
//! 初始化护栏）、`__cxa_pure_virtual`。
//!
//! ## 明确不支持（以下是“诊断后中止”，不是异常/RTTI 实现）
//! C++ 异常需要 DWARF `.eh_frame` 解析、personality routine 与整个
//! `_Unwind_*` 栈展开机；RTTI 需要完整的 `__class_type_info` 类型图遍历。
//! 两件事都不是“补几个符号”能完成的，所以这里只提供**会明确报错并终止**
//! 的占位：宁可让程序在第一次 `throw` 时以清楚的信息停下，也不假装它
//! 能 catch。guest 默认用 `-fno-exceptions -fno-rtti` 编译，正常路径不会
//! 碰到这些符号。

use crate::heap;
use crate::syscall;

// ---------------------------------------------------------------------------
// 全局对象析构
// ---------------------------------------------------------------------------

const MAX_ATEXIT: usize = 64;

struct AtexitEntry {
    function: Option<extern "C" fn(*mut u8)>,
    argument: *mut u8,
}

static mut ATEXIT_ENTRIES: [AtexitEntry; MAX_ATEXIT] = [const {
    AtexitEntry {
        function: None,
        argument: core::ptr::null_mut(),
    }
}; MAX_ATEXIT];
static mut ATEXIT_COUNT: usize = 0;

#[no_mangle]
pub static mut __dso_handle: u8 = 0;

#[no_mangle]
pub unsafe extern "C" fn __cxa_atexit(
    function: Option<extern "C" fn(*mut u8)>,
    argument: *mut u8,
    _dso: *mut u8,
) -> i32 {
    let counter = core::ptr::addr_of_mut!(ATEXIT_COUNT);
    if *counter >= MAX_ATEXIT {
        return -1;
    }
    let entries = core::ptr::addr_of_mut!(ATEXIT_ENTRIES);
    (*entries)[*counter] = AtexitEntry { function, argument };
    *counter += 1;
    0
}

/// 由 `crt::cream_exit` 调用：按后进先出跑完注册的析构。
pub fn run_atexit_handlers() {
    unsafe {
        let counter = core::ptr::addr_of_mut!(ATEXIT_COUNT);
        let entries = core::ptr::addr_of_mut!(ATEXIT_ENTRIES);
        while *counter > 0 {
            *counter -= 1;
            let entry = &(*entries)[*counter];
            if let Some(function) = entry.function {
                function(entry.argument);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// operator new / delete
// ---------------------------------------------------------------------------

unsafe fn allocate_or_abort(size: usize) -> *mut u8 {
    let pointer = heap::alloc(size);
    if pointer.is_null() {
        syscall::write(2, b"[cream-cxx-rt] out of memory in operator new\n");
        crate::crt::abort();
    }
    pointer
}

#[no_mangle]
pub unsafe extern "C" fn _Znwm(size: usize) -> *mut u8 {
    allocate_or_abort(size)
}

#[no_mangle]
pub unsafe extern "C" fn _Znam(size: usize) -> *mut u8 {
    allocate_or_abort(size)
}

#[no_mangle]
pub unsafe extern "C" fn _ZdlPv(pointer: *mut u8) {
    heap::dealloc(pointer)
}

#[no_mangle]
pub unsafe extern "C" fn _ZdlPvm(pointer: *mut u8, _size: usize) {
    heap::dealloc(pointer)
}

#[no_mangle]
pub unsafe extern "C" fn _ZdaPv(pointer: *mut u8) {
    heap::dealloc(pointer)
}

#[no_mangle]
pub unsafe extern "C" fn _ZdaPvm(pointer: *mut u8, _size: usize) {
    heap::dealloc(pointer)
}

// nothrow 变体：同样不从失败返回，而是返回空指针（符合 C++ 语义）。
#[no_mangle]
pub unsafe extern "C" fn _ZnwmRKSt9nothrow_t(size: usize, _tag: *const u8) -> *mut u8 {
    heap::alloc(size)
}

#[no_mangle]
pub unsafe extern "C" fn _ZnamRKSt9nothrow_t(size: usize, _tag: *const u8) -> *mut u8 {
    heap::alloc(size)
}

#[no_mangle]
pub unsafe extern "C" fn _ZdlPvRKSt9nothrow_t(pointer: *mut u8, _tag: *const u8) {
    heap::dealloc(pointer)
}

// ---------------------------------------------------------------------------
// 纯虚函数误调用
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn __cxa_pure_virtual() {
    syscall::write(2, b"[cream-cxx-rt] pure virtual function called\n");
    crate::crt::abort();
}

// ---------------------------------------------------------------------------
// 函数内静态局部变量的初始化护栏（__cxa_guard_*）
// ---------------------------------------------------------------------------

// 单线程 guest：guard 的第一字节非 0 就代表已初始化，不需要真锁。
#[no_mangle]
pub unsafe extern "C" fn __cxa_guard_acquire(guard: *mut u64) -> i32 {
    if *guard & 0xff != 0 {
        0
    } else {
        1
    }
}

#[no_mangle]
pub unsafe extern "C" fn __cxa_guard_release(guard: *mut u64) {
    *guard = 1;
}

#[no_mangle]
pub unsafe extern "C" fn __cxa_guard_abort(_guard: *mut u64) {}

// ---------------------------------------------------------------------------
// 异常 / RTTI：显式不支持的边界
// ---------------------------------------------------------------------------

fn unsupported(what: &[u8]) -> ! {
    syscall::write(2, b"[cream-cxx-rt] ");
    syscall::write(2, what);
    syscall::write(
        2,
        b": the CreamOS C++ layer does not implement C++ exceptions or RTTI.\n\
          recompile with -fno-exceptions -fno-rtti.\n",
    );
    crate::crt::abort()
}

#[no_mangle]
pub extern "C" fn __cxa_throw(_thrown: *mut u8, _info: *mut u8, _destructor: *mut u8) -> ! {
    unsupported(b"__cxa_throw")
}

#[no_mangle]
pub extern "C" fn __cxa_allocate_exception(_size: usize) -> *mut u8 {
    unsupported(b"__cxa_allocate_exception")
}

#[no_mangle]
pub extern "C" fn __cxa_begin_catch(_info: *mut u8) -> *mut u8 {
    unsupported(b"__cxa_begin_catch")
}

#[no_mangle]
pub extern "C" fn __cxa_end_catch() {
    unsupported(b"__cxa_end_catch")
}

#[no_mangle]
pub extern "C" fn __cxa_rethrow() -> ! {
    unsupported(b"__cxa_rethrow")
}

#[no_mangle]
pub extern "C" fn __cxa_free_exception(_object: *mut u8) {}

#[no_mangle]
pub extern "C" fn __gxx_personality_v0(_version: i32, _actions: u32, _class: u64, _exception: *mut u8, _context: *mut u8) -> i32 {
    unsupported(b"__gxx_personality_v0")
}

#[no_mangle]
pub extern "C" fn _Unwind_Resume(_exception: *mut u8) -> ! {
    unsupported(b"_Unwind_Resume")
}

#[no_mangle]
pub extern "C" fn __dynamic_cast(
    _object: *const u8,
    _source: *const u8,
    _target: *const u8,
    _offset: isize,
) -> *mut u8 {
    unsupported(b"__dynamic_cast")
}

#[no_mangle]
pub extern "C" fn __cxa_bad_cast() -> ! {
    unsupported(b"__cxa_bad_cast")
}

#[no_mangle]
pub extern "C" fn __cxa_bad_typeid() -> ! {
    unsupported(b"__cxa_bad_typeid")
}
