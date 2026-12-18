#!/usr/bin/env bash
# CreamOS C++ 示例构建脚本
#
# 目标：把 examples/hello.cpp 用 clang++ 编译成 x86_64 freestanding ELF，
#       并链接 cream-cxx-rt 静态库。
#
# 用法：
#   ./build-example.sh              # 编译 + 链接
#   ./build-example.sh --objects    # 只编译 .o
#   ./build-example.sh --clean      # 删除 build/
#
# 设计说明：
#   * 宿主机是 macOS，/usr/bin/clang++ 是 Apple clang，支持
#     --target=x86_64-unknown-none-elf 与 -ffreestanding，可以直接产出 ELF 目标文件。
#   * Apple clang 的链接驱动程序只认 Mach-O，会用 -arch/-platform_version 之类
#     的 Darwin 参数去调用链接器，导致 "unknown argument '-arch'" 失败。
#     因此链接阶段绕过 clang 驱动，直接调用 rustup 工具链自带的 rust-lld
#     （LLVM 的 ELF 链接器，flavor=gnu）。rust-kernel 本身也是用 rust-lld 链接的。
#   * 若找不到 rust-lld，则退化为「只编译 .o」，并给出明确提示。

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
PROJECT_DIR="$(cd "${ROOT_DIR}/.." && pwd)"
BUILD_DIR="${SCRIPT_DIR}/build"
RUNTIME_DIR="${SCRIPT_DIR}/runtime"
EXAMPLE="${SCRIPT_DIR}/examples/hello.cpp"
LINKER_SCRIPT="${SCRIPT_DIR}/examples/link.ld"
OUT_ELF="${BUILD_DIR}/hello.elf"
CARGO_HOME_DIR="${CARGO_HOME:-${PROJECT_DIR}/build/cargo-home}"

MODE="full"
case "${1:-}" in
    --objects) MODE="objects" ;;
    --clean)   rm -rf "${BUILD_DIR}"; echo "cleaned ${BUILD_DIR}"; exit 0 ;;
    "") ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
esac

step() { printf "\n== %s ==\n" "$1"; }

step "0. 检查工具链"
CLANGXX="${CLANGXX:-/usr/bin/clang++}"
if [[ ! -x "${CLANGXX}" ]]; then
    CLANGXX="$(command -v clang++ || true)"
fi
if [[ -z "${CLANGXX}" || ! -x "${CLANGXX}" ]]; then
    echo "错误：找不到 clang++（尝试过 /usr/bin/clang++ 与 PATH）。" >&2
    exit 1
fi
echo "clang++: ${CLANGXX}"
"${CLANGXX}" --version | head -1

if ! command -v cargo >/dev/null 2>&1; then
    echo "错误：找不到 cargo。" >&2
    exit 1
fi

RUSTC_SYSROOT="$(rustc --print sysroot 2>/dev/null || true)"
HOST_TRIPLE="$(rustc -vV 2>/dev/null | sed -n "s/^host: //p" || true)"
RUST_LLD="${RUSTC_SYSROOT}/lib/rustlib/${HOST_TRIPLE}/bin/rust-lld"
if [[ ! -x "${RUST_LLD}" ]]; then
    RUST_LLD="$(command -v rust-lld || true)"
fi
if [[ -n "${RUST_LLD}" && -x "${RUST_LLD}" ]]; then
    echo "rust-lld: ${RUST_LLD}"
    LLVM_NM="$(dirname "${RUST_LLD}")/llvm-nm"
    [[ -x "${LLVM_NM}" ]] || LLVM_NM=""
else
    RUST_LLD=""
    LLVM_NM=""
    echo "rust-lld: 未找到（将会退化为只编译 .o）"
fi
if [[ -z "${LLVM_NM}" ]]; then
    if command -v llvm-nm >/dev/null 2>&1; then LLVM_NM="$(command -v llvm-nm)"; fi
fi
if [[ -z "${LLVM_NM}" ]]; then
    echo "错误：找不到 llvm-nm（ELF 符号表工具，Darwin 的 nm 读不了 ELF）。" >&2
    echo "安装方式：rustup component add llvm-tools-preview" >&2
    exit 1
fi
echo "llvm-nm: ${LLVM_NM}"

mkdir -p "${BUILD_DIR}"

step "1. 构建 cream-cxx-rt（no_std staticlib -> x86_64-unknown-none）"
RUST_TARGET="x86_64-unknown-none"
if ! rustup target list --installed 2>/dev/null | grep -qx "${RUST_TARGET}"; then
    echo "警告：未安装 ${RUST_TARGET}，改用宿主机 target 编译（仅用于产物检查）。" >&2
    RUST_TARGET=""
fi
(
    cd "${RUNTIME_DIR}"
    if [[ -n "${RUST_TARGET}" ]]; then
        CARGO_HOME="${CARGO_HOME_DIR}" cargo build --release --target "${RUST_TARGET}"
    else
        CARGO_HOME="${CARGO_HOME_DIR}" cargo build --release
    fi
)
if [[ -n "${RUST_TARGET}" ]]; then
    RUNTIME_LIB="${RUNTIME_DIR}/target/${RUST_TARGET}/release/libcream_cxx_rt.a"
else
    RUNTIME_LIB="${RUNTIME_DIR}/target/release/libcream_cxx_rt.a"
fi
if [[ ! -f "${RUNTIME_LIB}" ]]; then
    echo "错误：没有产出 ${RUNTIME_LIB}" >&2
    exit 1
fi
echo "runtime: ${RUNTIME_LIB} ($(wc -c < "${RUNTIME_LIB}" | tr -d " ") bytes)"

CXXFLAGS=(
    --target=x86_64-unknown-none-elf
    -std=c++20
    -O2
    -ffreestanding
    # 用户代码段位于 0x0000_7f80_0000_0000；默认 small 代码模型只生成
    # R_X86_64_32(S) 绝对重定位（32 位放不下），必须用 large 模型。
    -mcmodel=large
    -fno-exceptions
    -fno-rtti
    -fno-threadsafe-statics
    -fno-stack-protector
    -fno-use-cxa-atexit
    -fno-builtin
    -nostdlib++
    -nostdinc++
    -isystem "${SCRIPT_DIR}/include"
    -Wall
    -Wextra
    -Wno-unused-parameter
)

step "2. 编译 C++ 目标文件"
"${CLANGXX}" "${CXXFLAGS[@]}" -c "${EXAMPLE}" -o "${BUILD_DIR}/hello.o"
ls -l "${BUILD_DIR}/hello.o"

step "3. 检查未定义符号（应全部由 cream-cxx-rt 提供）"
RUNTIME_SYMBOLS="$("${LLVM_NM}" --defined-only --extern-only "${RUNTIME_LIB}" | awk "{print \$NF}" | sort -u)"
MISSING=0
while read -r symbol; do
    [[ -z "${symbol}" ]] && continue
    if printf "%s\n" "${RUNTIME_SYMBOLS}" | grep -qx -- "${symbol}"; then
        printf "  %-40s -> cream-cxx-rt\n" "${symbol}"
    else
        printf "  %-40s -> 缺失\n" "${symbol}"
        MISSING=1
    fi
done < <("${LLVM_NM}" --undefined-only "${BUILD_DIR}/hello.o" | awk "{print \$NF}" | sort -u)
if [[ "${MISSING}" -ne 0 ]]; then
    echo "错误：存在未解析符号。" >&2
    exit 1
fi

if [[ "${MODE}" == "objects" ]]; then
    echo
    echo "已按要求只编译目标文件（--objects）。"
    exit 0
fi

if [[ -z "${RUST_LLD}" ]]; then
    echo
    echo "退化模式：宿主机缺少可用的 ELF 链接器（rust-lld），只保留 .o 输出。"
    echo "安装方式：rustup component add llvm-tools-preview"
    exit 0
fi

step "4. 链接 freestanding ELF（rust-lld, -flavor gnu）"
"${RUST_LLD}" -flavor gnu \
    -m elf_x86_64 \
    -static \
    -nostdlib \
    --gc-sections \
    -T "${LINKER_SCRIPT}" \
    -o "${OUT_ELF}" \
    "${BUILD_DIR}/hello.o" \
    "${RUNTIME_LIB}"

echo "已生成：${OUT_ELF} ($(wc -c < "${OUT_ELF}" | tr -d " ") bytes)"

step "5. 校验 ELF 与关键符号"
if command -v file >/dev/null 2>&1; then
    file "${OUT_ELF}"
fi
LLVM_READOBJ="$(dirname "${LLVM_NM}")/llvm-readobj"
if [[ -x "${LLVM_READOBJ}" ]]; then
    "${LLVM_READOBJ}" --file-headers "${OUT_ELF}" | grep -E "Type:|Machine:|Entry:"
fi

echo
echo "链接进来的 C++ ABI 符号："
"${LLVM_NM}" "${OUT_ELF}" | grep -E " (_Znwm|_ZdlPv|__cxa_atexit|__cxa_guard_acquire|__cxa_pure_virtual|memcpy|memmove|memset|cream_sys_write)$" | sort -k3 || true

echo
echo "完成：${OUT_ELF}"
echo "注意：当前内核每个用户进程只映射 3 页（代码/数据/栈），"
echo "      镜像（.text+.rodata+.init_array+.fini_array+.data）须 < 4 KiB 才能直接跑。"
