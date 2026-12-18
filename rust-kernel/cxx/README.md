# CreamOS C++ 程序兼容层

内核本身仍然是 **纯 Rust no_std**，一个 C/C++ 源文件都没有。C++ 只是
*guest* 程序的语言：它们被编成静态 ELF64，由内核的装载器放进 ring3 运行，
和二进制里的 C/C++ 运行时由 Rust 实现。

这个目录下都是“构建 guest 用的东西”，不进内核构建：

```
rust-kernel/cxx/
├── creamos.ld                 guest 链接脚本（固定基址 + R/X 与 R/W 分段）
├── build-cxx.sh               构建入口：Rust 运行时 → clang++ → rust-lld
├── include/cream.hpp          guest 侧唯一的头文件（printf / cream:: / 分配）
├── examples/demo.cpp           自检程序（15 项检查）
├── runtime/                   纯 Rust 的 staticlib “迷你 libc + crt0”
└── build/                     产物（cxxdemo.elf）
```

内核侧只有两个新东西：`kernel/src/cxxldr.rs`（ELF64 装载 + ring3 通路 +
syscall 分发）和 `kernel/assets/cxxdemo.elf`（`include_bytes!` 嵌进内核）。
控制台新命令：`cxxdemo`。

---

## 1. 可行性边界（先说不能做的）

这个判断不是拍脑袋：下面的“不支持”每一条都是因为 **内核里不允许引入
C++ 运行时**，而对应功能必须靠运行时才能实现。

### 支持

| 项 | 状态 |
|----|------|
| Itanium C++ ABI 符号兼容（`_Z*` 名修饰） | ✅ 实测 |
| 静态 `ET_EXEC` ELF64 多 `PT_LOAD` 段装载 | ✅ 实测 |
| 类 / 继承 / 虚函数 / 纯虚接口 | ✅ 实测 |
| 模板与显式特化 | ✅ 实测 |
| 运算符重载、RAII、lambda、`constexpr`、命名空间 | ✅ 实测 |
| 全局对象构造（`.init_array`）与析构（`__cxa_atexit`） | ✅ 实测 |
| 函数内静态局部变量（`__cxa_guard_*`） | ✅ 实测 |
| `operator new/delete`、`new[]/delete[]`（含 sized 形式） | ✅ 实测 |
| `malloc/calloc/realloc/free`（基于新增 `SYS_SBRK`） | ✅ 实测 |
| `printf` / `snprintf` / `puts` / `putchar`（子集） | ✅ 实测 |
| `strlen/strcmp/strncmp/strcpy/` 等常用字符串函数 | ✅ 实现 |
| 每个 guest 独立地址空间、退出后整块回收 | ✅ 实现 |

### 不支持（故意的，不做桩）

| 项 | 为什么 | 表现了什么 |
|----|--------|------------|
| **C++ 异常**（`throw`/`try`/`catch`） | 需要 DWARF `.eh_frame` 展开器 + `_Unwind_*` + `__gxx_personality_v0`，那是一整套运行时 | `__cxa_throw` 等符号**提供了显式诊断实现**：一调用就往 stderr 写 `[cream-cxx-rt] __cxa_throw: the CreamOS C++ layer does not implement C++ exceptions or RTTI.` 然后 `abort()`。不静默、不假装成功 |
| **RTTI**（`dynamic_cast`、`typeid`） | 需要 `__dynamic_cast` 与类型图 vtable | `__dynamic_cast` 同样显式诊断后中止 |
| **libstdc++ / STL / iostream** | 整个标准库依赖异常、RTTI、locale、`operator new` 族与文件流，体量远超兼容层本身 | 头文件里**没有** `<vector>` 之类；`#include <vector>` 直接编译失败 |
| **动态链接 / 共享库** | 装载器只接受 `ET_EXEC`；`PT_INTERP`/`PT_DYNAMIC` 一律拒绝（报 `only ET_EXEC images are supported`） | 链接时就不能产出 `.so` 形态 |
| **线程** | 兼容层不提供 `pthread`；内核里 ring3 程序也不会被抢占 | 无 `pthread.h` |
| **预编译的 glibc / libstdc++ 二进制** | 与内核 syscall 约定无关，且必须动态链接 | 装载器直接拒绝 |
| **C++20 协程 / 模块** | 需要编译器运行时支撑（`__coro_*`）与模块 ABI | 不提供符号 |
| **浮点格式化**（`%f`） | 需要 `libm` 的精确十进制转换 | 目前只输出整数部分 + `.0`，**这是简化不是正确实现** |

### 真做不到的根本原因

“系统本身纯 Rust” + “内核里不许出现 C/C++ 工具链”这两条同时成立时，
C++ 运行时就必须用 Rust 重写一遍。异常展开器本质是一个 DWARF 解释器
（数千行 + 与编译器的 CFI 约定严格对齐），STL 是一个数十万行的库。
把它们全用 Rust 重写不是“接口问题”，是另一个项目。

所以本层的定位是：**给“不靠异常、不靠 RTTI、不靠 STL”的 C++ 程序
一个真实可用的运行环境**，并且把做不到的部分大声报错。

---

## 2. 怎么编译一个 C++ 程序

```sh
cd rust-kernel/cxx
./build-cxx.sh examples/demo.cpp build/hello.elf
```

脚本做的事：

1. `cargo build --release --target x86_64-unknown-none` 把 `runtime/` 编成
   `libcream_cxx_rt.a`（纯 Rust，无依赖）；
2. `clang++ -target x86_64-unknown-none-elf -ffreestanding -fno-exceptions
   -fno-rtti -nostdlibinc -O2 -mcmodel=large -mno-red-zone`；
3. `rust-lld -flavor gnu -nostdlib -static -T creamos.ld`。

关键参数都有硬原因，不是拍脑袋：

* `-mcmodel=large`：映像链接在 `0x7f80_0000_0000`，超出 small 代码模型的
  32 位绝对重定位范围（否则报 `R_X86_64_32 out of range`）。代价是段名变成
  `.ltext/.lrodata/.ldata/.lbss`，`creamos.ld` 必须一并匹配。
* `-fno-exceptions -fno-rtti`：见上面的边界表。
* `-mno-red-zone`：中断会借用用户栈，红区不能用。

### 编写 guest

```cpp
#include "cream.hpp"

int main() {
    printf("hello from C++, ticks=%u\n", (unsigned)cream::ticks());
    return 0;
}
```

`main` 写成 `int main()` 或 `extern "C" int main()` 都行——crt0 用弱符号
同时支持 `_Z4mainv` 和 `main` 两种修饰名。

`printf` 是头文件里的变参模板，把实参打包成 `CreamArg[]` 交给 Rust 侧的
`cream_printf`；而不是 C 的变参函数。这样不依赖 Rust 的 unstable
`c_variadic`（它在 nightly 上 API 反复重做，本机 1.101 上 `VaList::arg`
已经不存在了）。

---

## 3. 在 CreamOS 里跑

启动后进文本控制台，输入：

```
cxxdemo
```

预期串口输出：

```
cxx: loading ELF64 C++ guest into ring3
[cxx] loading "cxxdemo": entry 0x7f8000000000, image 0x7f8000000000..0x7f8000002468, ...
CreamOS C++ compatibility demo
----------------------------------------
[ ok ] global object constructed via .init_array
[ ok ] virtual dispatch over a pure-virtual interface
...
RESULT: PASS (all 15 checks)
[dtor] global object destroyed
cxx: guest exited with code 0
```

---

## 4. 内存布局

全部落在 `PML4[255]` 用户半区（与现有 ring3 窗口同一套根表）：

| 区域 | 起始 | 上限 |
|------|------|------|
| 映像 | `0x7f80_0000_0000` | +256 KiB |
| 堆（`SYS_SBRK`） | `0x7f80_0040_0000` | +2 MiB |
| 栈 | `0x7f80_0080_0000` | 32 页 = 128 KiB |

**所有页在进 ring3 之前一次性映射好**。原因：本内核的 `#PF`/`#GP`/`#UD`
处理全部是 `halt_forever()`，没有按需分页。所以“堆不够时缺页补页”这条
路不存在，堆增长靠显式 `SYS_SBRK`。

---

## 5. syscall

沿用内核现有约定：`int 0x80`，`rax`=编号，`rdi/rsi/rdx`=参数。

| 号 | 名称 | 说明 |
|----|------|------|
| 1 | `SYS_WRITE` | `rdi`=fd(1/2)，`rsi`=地址，`rdx`=长度；单次 ≤ 4096 字节 |
| 2 | `SYS_EXIT` | `rdi`=退出码 |
| 3 | `SYS_GET_TICKS` | 返回 tick |
| 4 | `SYS_YIELD` | guest 单线程，等价于直接返回 |
| 5 | `SYS_GETPID` | 返回 guest pid |
| 6 | `SYS_SBRK` | **新增**；`rdi`=增量，返回旧 break，失败 `u64::MAX` |

`SYS_WRITE` 的地址会按 guest 的实际映射范围逐个校验（映像 / 堆 / 栈），
不是只看一个固定窗口。

---

## 6. 已知局限

* **堆不合并碎片**：`heap.rs` 用的是首次适配 + 不合并的空闲链表。长时间
  反复分配不同尺寸会碎片化。对这个体量的 guest 够用，但不是通用分配器。
* **没有逐 guest 故障隔离**：guest 触发 `#PF`/`#UD` 会让整机 `halt`，和现有
  `userdemo` 是同一套信任模型。
* **`%f` 不精确**：见边界表。
* **`printf` 输出缓冲 1024 字节**：超出会截断并额外写一行提示。
* **栈固定 128 KiB**：没有栈溢出检测。
