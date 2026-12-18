// CreamOS 用户态系统调用（C++ 封装）
//
// 内核 ABI：int 0x80，rax=调用号，rdi/rsi/rdx=参数，返回值在 rax。
// 目前只实现了 5 个调用：
//
//   1 SYS_WRITE      写 fd(1/2)      -> 写入字节数，失败为 kSyscallError
//   2 SYS_EXIT       结束进程
//   3 SYS_GET_TICKS  内核 tick(100Hz)
//   4 SYS_YIELD      让出 CPU
//   5 SYS_GETPID     当前 pid
//
// 所有函数都由 cream-cxx-rt 提供（纯 Rust 实现），这里只有声明 + 少量 inline 包装。
#pragma once

#include <cstddef>
#include <cstdint>

namespace cream {

/// 内核拒绝 syscall 时的返回值（u64::MAX）。
inline constexpr std::uint64_t kSyscallError = ~static_cast<std::uint64_t>(0);

/// 内核单次 write 的最大字节数（再大需要分片，封装已自动处理）。
inline constexpr std::size_t kMaxWrite = 256;

namespace fd {
inline constexpr std::uint64_t out = 1;
inline constexpr std::uint64_t err = 2;
} // namespace fd

/// 静态堆统计（bump arena）。
struct arena_stats {
    std::size_t used;
    std::size_t capacity;
    std::size_t peak;
};

} // namespace cream

extern "C" {

/// 向 fd 写一段字节，自动按 kMaxWrite 分片；返回实际写入字节数。
std::size_t cream_sys_write(std::uint64_t fd, const void* data, std::size_t length);

/// 写一个以 NUL 结尾的字符串。
std::size_t cream_sys_write_cstr(std::uint64_t fd, const char* text);

/// 结束当前进程（不会返回）。
[[noreturn]] void cream_sys_exit(std::uint64_t code);

/// 内核 tick（100 Hz）。
std::uint64_t cream_sys_ticks(void);

/// 当前进程 pid。
std::uint64_t cream_sys_pid(void);

/// 主动让出 CPU。
void cream_sys_yield(void);

/// 读取静态 arena 的 used / capacity / peak，任一指针可为 nullptr。
void cream_arena_stats(std::size_t* used, std::size_t* capacity, std::size_t* peak);

} // extern "C"

namespace cream {

/// 写一段字节到 stdout / stderr。
inline std::size_t write(std::uint64_t descriptor, const void* data, std::size_t length) {
    return cream_sys_write(descriptor, data, length);
}

inline std::size_t write(std::uint64_t descriptor, const char* text) {
    return text == nullptr ? 0 : cream_sys_write_cstr(descriptor, text);
}

template <std::size_t N>
inline std::size_t write(std::uint64_t descriptor, const char (&text)[N]) {
    // 不写结尾 NUL。
    return cream_sys_write(descriptor, text, N - 1);
}

inline std::size_t print(const char* text) { return write(fd::out, text); }
inline std::size_t eprint(const char* text) { return write(fd::err, text); }

/// 结束进程，`code` 会被内核记录（可用 ps 查看）。
[[noreturn]] inline void exit(int code) { cream_sys_exit(static_cast<std::uint64_t>(code)); }

inline std::uint64_t ticks() { return cream_sys_ticks(); }
inline std::uint64_t pid() { return cream_sys_pid(); }
inline void yield() { cream_sys_yield(); }

inline arena_stats arena_usage() {
    arena_stats stats{0, 0, 0};
    cream_arena_stats(&stats.used, &stats.capacity, &stats.peak);
    return stats;
}

/// 把无符号整数按 base（2..36）写成文本。不分配内存。
inline std::size_t write_u64(std::uint64_t value, unsigned base = 10, std::uint64_t descriptor = fd::out) {
    static constexpr char kDigits[] = "0123456789abcdefghijklmnopqrstuvwxyz";
    if (base < 2 || base > 36) {
        base = 10;
    }
    char buffer[72];
    std::size_t index = sizeof(buffer);
    if (value == 0) {
        buffer[--index] = '0';
    }
    while (value != 0) {
        buffer[--index] = kDigits[value % base];
        value /= base;
    }
    return cream_sys_write(descriptor, buffer + index, sizeof(buffer) - index);
}

inline std::size_t write_hex(std::uint64_t value, std::uint64_t descriptor = fd::out) {
    std::size_t written = cream_sys_write(descriptor, "0x", 2);
    return written + write_u64(value, 16, descriptor);
}

} // namespace cream
