// CreamOS C++ 程序兼容层头文件。
//
// 这个头文件是 guest 侧的全部依赖：没有 libc、没有 libstdc++、没有 iostream。
// 可用的东西就是下面声明的这些 + C++ 语言本体（类/继承/虚函数/模板/
// 运算符重载/RAII/lambda/constexpr）。
//
// 编译约定（build-cxx.sh 已经写好了）：
//   clang++ -target x86_64-unknown-none-elf -ffreestanding \
//           -fno-exceptions -fno-rtti -nostdinc++ -O2 -mcmodel=large
//
// `-fno-exceptions -fno-rtti` 不是可选项：CreamOS 的兼容层不提供栈展开与
// 类型图机构，用了会在第一次 throw / dynamic_cast 时明确报错并中止。
#pragma once

#include <stddef.h>
#include <stdint.h>


// ---------------------------------------------------------------------------
// 2026-12-13 新增：文件映射 / 共享内存 / 动态链接（实现在 runtime/src/syscall.rs）
// ---------------------------------------------------------------------------
extern "C" {
unsigned long cream_mmap_file(const char* path, unsigned long length, unsigned long flags);
unsigned long cream_msync(unsigned long address, unsigned long length);
unsigned long cream_munmap(unsigned long address);
unsigned long cream_shm_open(const char* name, unsigned long size);
unsigned long cream_shm_map(unsigned long id);
unsigned long cream_dlopen(const char* name);
unsigned long cream_dlsym(unsigned long handle, const char* name);
}

// ---------------------------------------------------------------------------
// 实参打包（与 Rust 侧 `stdio::CreamArg` 内存布局严格一致）
// ---------------------------------------------------------------------------
namespace cream_detail {

struct Arg {
    uint32_t tag;
    uint32_t pad;
    uint64_t bits;
};

enum : uint32_t {
    TAG_I64 = 0,
    TAG_U64 = 1,
    TAG_PTR = 2,
    TAG_F64 = 3,
};

inline Arg make_signed(long long value) {
    Arg a;
    a.tag = TAG_I64;
    a.pad = 0;
    a.bits = static_cast<uint64_t>(value);
    return a;
}

inline Arg make_unsigned(unsigned long long value) {
    Arg a;
    a.tag = TAG_U64;
    a.pad = 0;
    a.bits = static_cast<uint64_t>(value);
    return a;
}

inline Arg make_pointer(const void* value) {
    Arg a;
    a.tag = TAG_PTR;
    a.pad = 0;
    a.bits = reinterpret_cast<uint64_t>(value);
    return a;
}

inline Arg make_double(double value) {
    Arg a;
    a.tag = TAG_F64;
    a.pad = 0;
    union {
        double d;
        uint64_t u;
    } cast;
    cast.d = value;
    a.bits = cast.u;
    return a;
}

// 重载决议：整数按符号走 I64/U64，指针与字符串走 PTR，浮点走 F64。
inline Arg pack(bool v) { return make_signed(v ? 1 : 0); }
inline Arg pack(char v) { return make_signed(v); }
inline Arg pack(signed char v) { return make_signed(v); }
inline Arg pack(unsigned char v) { return make_unsigned(v); }
inline Arg pack(short v) { return make_signed(v); }
inline Arg pack(unsigned short v) { return make_unsigned(v); }
inline Arg pack(int v) { return make_signed(v); }
inline Arg pack(unsigned int v) { return make_unsigned(v); }
inline Arg pack(long v) { return make_signed(v); }
inline Arg pack(unsigned long v) { return make_unsigned(v); }
inline Arg pack(long long v) { return make_signed(v); }
inline Arg pack(unsigned long long v) { return make_unsigned(v); }
inline Arg pack(float v) { return make_double(v); }
inline Arg pack(double v) { return make_double(v); }
inline Arg pack(const char* v) { return make_pointer(v); }
inline Arg pack(char* v) { return make_pointer(v); }
inline Arg pack(const void* v) { return make_pointer(v); }
inline Arg pack(void* v) { return make_pointer(v); }

}  // namespace cream_detail

// ---------------------------------------------------------------------------
// 运行时入口（实现在纯 Rust 的 cream-cxx-rt 里）
// ---------------------------------------------------------------------------
extern "C" {

struct CreamArgOpaque;

typedef struct CreamArgOpaque CreamArgOpaque;

// 这三个函数的第一个参数是 fd：1=stdout，2=stderr。
int cream_printf(uint32_t fd, const unsigned char* fmt, size_t argc,
                 const cream_detail::Arg* argv);
int cream_snprintf(unsigned char* buffer, size_t size, const unsigned char* fmt,
                   size_t argc, const cream_detail::Arg* argv);

// 直接系统调用（返回实际写入字节数，失败为 (uint64_t)-1）。
uint64_t cream_write(uint32_t fd, const unsigned char* data, size_t length);

[[noreturn]] void cream_exit(int code);
[[noreturn]] void exit(int code);
[[noreturn]] void abort();

uint64_t cream_ticks();
uint64_t cream_getpid();
void cream_yield();

void* malloc(size_t size);
void free(void* pointer);
void* calloc(size_t count, size_t size);
void* realloc(void* pointer, size_t size);

size_t strlen(const char* text);
int strcmp(const char* a, const char* b);
int strncmp(const char* a, const char* b, size_t n);
char* strcpy(char* destination, const char* source);
int puts(const unsigned char* text);
int putchar(int value);

}  // extern "C"

// ---------------------------------------------------------------------------
// printf 族：用变参模板把实参打包，调用上面的固定形状入口
// ---------------------------------------------------------------------------
template <typename... Ts>
int printf(const char* format, Ts... args) {
    cream_detail::Arg list[sizeof...(Ts) == 0 ? 1 : sizeof...(Ts)] = {
        cream_detail::pack(args)...};
    return cream_printf(1, reinterpret_cast<const unsigned char*>(format),
                        sizeof...(Ts), list);
}

template <typename... Ts>
int snprintf(char* buffer, size_t size, const char* format, Ts... args) {
    cream_detail::Arg list[sizeof...(Ts) == 0 ? 1 : sizeof...(Ts)] = {
        cream_detail::pack(args)...};
    return cream_snprintf(reinterpret_cast<unsigned char*>(buffer), size,
                          reinterpret_cast<const unsigned char*>(format),
                          sizeof...(Ts), list);
}

// ---------------------------------------------------------------------------
// cream:: 命名空间：直接、无格式的输出与控制台服务
// ---------------------------------------------------------------------------
namespace cream {

inline void write(const char* text, size_t length) {
    cream_write(1, reinterpret_cast<const unsigned char*>(text), length);
}

inline void print(const char* text) {
    write(text, strlen(text));
}

inline void println(const char* text) {
    print(text);
    write("\n", 1);
}

inline void println() { write("\n", 1); }

inline uint64_t ticks() { return cream_ticks(); }

inline uint64_t pid() { return cream_getpid(); }

inline void yield() { cream_yield(); }

[[noreturn]] inline void exit(int code) { cream_exit(code); }

// 用于 16 进制输出地址/编号的简易辅助，避免每次手写 printf 格式串。
inline void print_hex(uint64_t value) {
    char buffer[19];
    buffer[0] = '0';
    buffer[1] = 'x';
    for (int i = 0; i < 16; ++i) {
        int shift = 60 - i * 4;
        int digit = static_cast<int>((value >> shift) & 0xf);
        buffer[2 + i] = static_cast<char>(digit < 10 ? '0' + digit : 'a' + digit - 10);
    }
    buffer[18] = '\0';
    // 去掉前导 0，保留一位
    int start = 2;
    while (start < 17 && buffer[start] == '0') ++start;
    write(buffer, static_cast<size_t>(start) + (18 - start));
}

}  // namespace cream

// ---------------------------------------------------------------------------
// 极简“标准库替身”：只提供真正可用的子集，不假装实现 STL
// ---------------------------------------------------------------------------
template <typename T>
struct cream_span {
    T* data_;
    size_t size_;
    T* begin() const { return data_; }
    T* end() const { return data_ + size_; }
    size_t size() const { return size_; }
    T& operator[](size_t index) const { return data_[index]; }
};
