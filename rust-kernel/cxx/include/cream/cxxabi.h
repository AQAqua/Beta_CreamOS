// CreamOS 最小 C++ ABI（Itanium / libc++abi 子集）
//
// 这些符号由 cream-cxx-rt 提供。本平台**没有异常**：
// __cxa_throw / _Unwind_Resume 直接终止进程（退出码 134）。
#pragma once

#include <cstddef>
#include <cstdint>

extern "C" {

// 静态初始化 / 析构
int __cxa_atexit(void (*function)(void*), void* argument, void* dso_handle);
void __cxa_finalize(void* dso_handle);

// 函数局部静态（guard 变量是一个 8 字节的 u64）
int __cxa_guard_acquire(std::uint64_t* guard);
void __cxa_guard_release(std::uint64_t* guard);
void __cxa_guard_abort(std::uint64_t* guard);

// 异常（本平台一律终止）
[[noreturn]] void __cxa_throw(void* exception, void* type_info, void* destructor);
[[noreturn]] void __cxa_rethrow(void);
[[noreturn]] void __cxa_pure_virtual(void);
[[noreturn]] void __cxa_deleted_virtual(void);
[[noreturn]] void _Unwind_Resume(void);
void* __cxa_begin_catch(void* exception);
void __cxa_end_catch(void);
void* __cxa_get_exception_ptr(void* exception);
void* __cxa_allocate_exception(std::size_t size);
void __cxa_free_exception(void* pointer);
void* __cxa_current_exception_type(void);
int __cxa_uncaught_exceptions(void);
int __gxx_personality_v0(void);

// CreamOS 扩展：guest 程序启动/退出辅助
void cream_cxx_init(void);                  // 运行 .init_array
void cream_cxx_run_init_array(void);
void cream_cxx_run_fini_array(void);        // 运行 .fini_array（逆序）
[[noreturn]] void cream_cxx_exit(int code); // fini_array + atexit + SYS_EXIT

} // extern "C"

namespace cream {
namespace cxx {

inline void run_init_array() { cream_cxx_run_init_array(); }
inline void run_fini_array() { cream_cxx_run_fini_array(); }

} // namespace cxx
} // namespace cream
