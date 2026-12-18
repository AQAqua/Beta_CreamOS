// CreamOS C++ 示例：freestanding、无异常、无 RTTI、无标准库。
//
// 编译方式见 ../build-example.sh，等价命令：
//
//   clang++ --target=x86_64-unknown-none-elf -std=c++20 -O2 \
//           -ffreestanding -fno-exceptions -fno-rtti -fno-threadsafe-statics \
//           -nostdlib++ -nostdinc++ -isystem ../include -c hello.cpp
//   rust-lld -flavor gnu -m elf_x86_64 -static -nostdlib -T link.ld \
//           hello.o ../runtime/target/x86_64-unknown-none/release/libcream_cxx_rt.a
//
// 输出只允许来自「已映射的用户代码页」的缓冲区（当前内核限制），
// 所以这里的文本全部是字符串字面量（落在 .rodata，位于代码页内）。

#include <cream/cxxabi.h>
#include <cream/sys.h>

#include <cstddef>
#include <cstdint>
#include <new>

namespace {

// 全局对象：用来验证 .init_array（cream_cxx_init）确实被调用。
struct Ledger {
    int entries;
    int payload_bytes;

    Ledger() noexcept : entries(0), payload_bytes(0) {}
};

Ledger g_ledger;

// 带虚函数的类型：验证 vtable 可用（-fno-rtti 下不需要 type_info）。
class Shape {
public:
    virtual ~Shape() noexcept = default;
    virtual std::size_t size() const noexcept = 0;
    virtual const char* name() const noexcept = 0;
};

class Blob final : public Shape {
public:
    explicit Blob(std::size_t bytes) noexcept : bytes_(bytes) {
        storage_ = static_cast<std::uint8_t*>(::operator new(bytes));
        for (std::size_t index = 0; index < bytes; ++index) {
            storage_[index] = static_cast<std::uint8_t>(index & 0xff);
        }
    }
    ~Blob() noexcept override { ::operator delete(storage_); }

    std::size_t size() const noexcept override { return bytes_; }
    const char* name() const noexcept override { return "Blob"; }

private:
    std::uint8_t* storage_ = nullptr;
    std::size_t bytes_ = 0;
};

// 函数局部静态：验证 __cxa_guard_acquire/release。
const char* banner() noexcept {
    static const char text[] = "cream-cxx-rt: static init OK\n";
    return text;
}

// 退出钩子：验证 __cxa_atexit 落点。
void on_exit(void* argument) noexcept {
    cream::write(cream::fd::out, "atexit hook ran\n");
    (void)argument;
}

std::int64_t run() noexcept {
    cream::write(cream::fd::out, "hello from C++ on CreamOS\n");
    cream::write(cream::fd::out, banner());

    if (g_ledger.entries != 0) {
        cream::write(cream::fd::err, "global ctor order broken\n");
        return 1;
    }
    g_ledger.entries = 1;

    // 1) operator new / aligned new / nothrow new
    auto* words = static_cast<std::uint32_t*>(::operator new(64));
    if (words == nullptr) {
        return 2;
    }
    for (std::size_t index = 0; index < 16; ++index) {
        words[index] = static_cast<std::uint32_t>(index * 3);
    }

    auto* aligned = static_cast<std::uint8_t*>(
        ::operator new(128, std::align_val_t{64}, std::nothrow_t{}));
    if (aligned == nullptr || (reinterpret_cast<std::uintptr_t>(aligned) & 63) != 0) {
        cream::write(cream::fd::err, "aligned new failed\n");
        return 3;
    }

    // 2) 虚函数 + 动态分配
    Shape* shape = new Blob(96);
    const std::size_t payload = shape->size();
    const char* label = shape->name();
    cream::write(cream::fd::out, "polymorphic allocation OK: ");
    cream::write(cream::fd::out, label);
    cream::write(cream::fd::out, "\n");
    delete shape;

    // 3) new[] / delete[]
    auto* block = new std::uint8_t[32];
    if (block == nullptr) {
        return 4;
    }
    delete[] block;

    // 4) 静态堆统计
    const cream::arena_stats stats = cream::arena_usage();
    cream::write(cream::fd::out, "arena used/capacity: ");
    cream::write_u64(stats.used);
    cream::write(cream::fd::out, "/");
    cream::write_u64(stats.capacity);
    cream::write(cream::fd::out, "\n");

    ::operator delete(words);
    ::operator delete(aligned);

    g_ledger.payload_bytes = static_cast<int>(payload);
    __cxa_atexit(on_exit, nullptr, nullptr);

    cream::write(cream::fd::out, "pid=");
    // pid / tick 都是运行期数值，用 cream::write_u64 格式化。
    cream::write_u64(cream::pid());
    cream::write(cream::fd::out, " tick=");
    cream::write_u64(cream::ticks());
    cream::write(cream::fd::out, "\n");

    return payload == 96 ? 0 : 5;
}

} // namespace

// 入口必须落在镜像偏移 0：内核把镜像首字节直接放到 CODE_VA 并跳过去。
extern "C" [[noreturn]] __attribute__((section(".text.entry"))) void _start() {
    cream_cxx_init();                       // 运行 .init_array
    const std::int64_t code = run();
    cream_cxx_exit(static_cast<int>(code)); // .fini_array + atexit + SYS_EXIT
}
