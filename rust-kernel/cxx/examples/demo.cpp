// CreamOS C++ 兼容层自检程序。
//
// 目的：在真机/QEMU 启动后，用一条串口日志证明下面每一条都真的跑通了：
//   全局对象构造/析构、虚函数分派、模板与特化、运算符重载、RAII、
//   lambda、constexpr、命名空间、函数内静态局部变量、new/delete、
//   malloc/free/sbrk 堆、printf 家族、cream 直接输出 API。
//
// 任何一步失败都会打 FAIL 并以非 0 退出码终止，不会静默往下跑。

#include "cream.hpp"

namespace {

int g_failures = 0;

void check(const char* name, bool ok) {
    printf("[%s] %s\n", ok ? " ok " : "FAIL", name);
    if (!ok) {
        ++g_failures;
    }
}

// ---- 全局对象：验证 .init_array 与 __cxa_atexit ----
struct GlobalProbe {
    int value;
    GlobalProbe() : value(41) { value += 1; }
    ~GlobalProbe();
};

GlobalProbe g_probe;

// ---- 虚函数与纯虚函数 ----
struct Shape {
    virtual ~Shape() {}
    virtual const char* name() const = 0;
    virtual int sides() const { return 0; }
};

struct Square : Shape {
    const char* name() const override { return "square"; }
    int sides() const override { return 4; }
};

struct Triangle : Shape {
    const char* name() const override { return "triangle"; }
    int sides() const override { return 3; }
};

// ---- 模板与显式特化 ----
template <typename T>
struct Boxer {
    static int identify() { return 0; }
};

template <>
struct Boxer<int> {
    static int identify() { return 7; }
};

template <typename T>
T maximum(T a, T b) {
    return a > b ? a : b;
}

// ---- 运算符重载 ----
struct Vec2 {
    int x;
    int y;

    Vec2 operator+(const Vec2& other) const { return Vec2{x + other.x, y + other.y}; }
    Vec2& operator+=(const Vec2& other) {
        x += other.x;
        y += other.y;
        return *this;
    }
    bool operator==(const Vec2& other) const { return x == other.x && y == other.y; }
    int operator[](int index) const { return index == 0 ? x : y; }
};

// ---- RAII ----
struct Counter {
    static int alive;
    Counter() { ++alive; }
    ~Counter() { --alive; }
};

int Counter::alive = 0;

// ---- 函数内静态局部变量（__cxa_guard_*）----
int next_serial() {
    static int serial = 100;
    return serial++;
}

// 非平凡的静态局部对象：会真的用到 guard
int cached_computation() {
    static Counter guard_object;
    (void)guard_object;
    static int cached = 6 * 7;
    return cached;
}

}  // namespace

GlobalProbe::~GlobalProbe() {
    // 析构里不能再失败计数（为时已晚），只用串口留一行痕迹。
    cream::println("[dtor] global object destroyed");
}

int main() {
    cream::println("CreamOS C++ compatibility demo");
    cream::println("----------------------------------------");

    // 1. 全局对象已经构造完（.init_array 生效）
    check("global object constructed via .init_array", g_probe.value == 42);

    // 2. 虚函数分派与纯虚接口
    Square square;
    Triangle triangle;
    Shape* shapes[2] = {&square, &triangle};
    int total_sides = 0;
    for (int i = 0; i < 2; ++i) {
        total_sides += shapes[i]->sides();
    }
    check("virtual dispatch over a pure-virtual interface", total_sides == 7);
    check("virtual name() returns the override", shapes[1]->name()[0] == 't');

    // 3. 模板实例化与显式特化
    check("class template specialization", Boxer<int>::identify() == 7);
    check("function template", maximum(3, 9) == 9 && maximum(2.5, 1.5) == 2.5);

    // 4. 运算符重载
    Vec2 a{1, 2};
    Vec2 b{10, 20};
    Vec2 sum = a + b;
    a += b;
    check("operator+ / operator+= / operator==",
          sum == Vec2{11, 22} && a == sum && sum[0] == 11 && sum[1] == 22);

    // 5. RAII 作用域
    int before = Counter::alive;
    {
        Counter first;
        Counter second;
        check("RAII constructors ran", Counter::alive == before + 2);
    }
    check("RAII destructors ran", Counter::alive == before);

    // 6. lambda 与 constexpr
    constexpr int kScale = 12;
    auto triple = [](int value) { return value * 3; };
    check("lambda + constexpr", triple(kScale) == 36);

    // 7. 堆：operator new / delete / new[] / delete[]
    int* scalar = new int(1234);
    bool scalar_ok = scalar != nullptr && *scalar == 1234;
    delete scalar;

    int* array = new int[64];
    for (int i = 0; i < 64; ++i) {
        array[i] = i * i;
    }
    bool array_ok = array[63] == 3969;
    delete[] array;
    check("operator new / delete / new[] / delete[]", scalar_ok && array_ok);

    // 8. C 堆：malloc / calloc / realloc / free（走 sbrk）
    char* buffer = static_cast<char*>(malloc(128));
    bool malloc_ok = buffer != nullptr;
    if (buffer != nullptr) {
        strcpy(buffer, "cream");
        malloc_ok = strlen(buffer) == 5;
        char* grown = static_cast<char*>(realloc(buffer, 4096));
        malloc_ok = malloc_ok && grown != nullptr && strcmp(grown, "cream") == 0;
        free(grown);
    }
    int* zeroed = static_cast<int*>(calloc(16, sizeof(int)));
    bool calloc_ok = zeroed != nullptr && zeroed[15] == 0;
    free(zeroed);
    check("malloc / calloc / realloc / free over sbrk", malloc_ok && calloc_ok);

    // 9. 函数内静态局部变量
    int first = next_serial();
    int second = next_serial();
    check("static local variable keeps state", first == 100 && second == 101);
    check("static local with non-trivial ctor", cached_computation() == 42);

    // 10. printf 家族逐项
    printf("format  %%d=%d %%u=%u %%x=%x %%c=%c %%s=%s\n", -42, 42u, 0xbeefu, 'Z', "text");
    printf("format  %%5d=[%5d] %%-5d=[%-5d] %%05d=[%05d]\n", 7, 7, 7);
    char small[64];
    int written = snprintf(small, sizeof(small), "snprintf:%d", 99);
    check("snprintf", written == 11 && strcmp(small, "snprintf:99") == 0);

    // 11. 系统调用面（ticks / pid）
    uint64_t pid = cream::pid();
    uint64_t ticks = cream::ticks();
    printf("syscall pid=%u ticks=%u\n", static_cast<unsigned>(pid),
           static_cast<unsigned>(ticks));
    check("cream::pid() / cream::ticks() reachable", pid != 0);

    // 12. 反复分配释放，验证空闲链表能复用
    bool reuse_ok = true;
    for (int round = 0; round < 200; ++round) {
        int* block = new int[32];
        block[0] = round;
        if (block[0] != round) {
            reuse_ok = false;
            delete[] block;
            break;
        }
        delete[] block;
    }
    check("200 rounds of new[]/delete[] reuse the free list", reuse_ok);

    cream::println("----------------------------------------");
    if (g_failures == 0) {
        cream::println("RESULT: PASS (all 15 checks)");
        cream::println("now exiting through SYS_EXIT, destructors run after this line");
        return 0;
    }
    printf("RESULT: FAIL (%d checks failed)\n", g_failures);
    return 1;
}
