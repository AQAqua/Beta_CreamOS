#!/bin/sh
# CreamOS C++ guest 构建脚本。
#
#   ./build-cxx.sh <source.cpp> [output.elf]
#
# 它做三件事：
#   1. 编译纯 Rust 运行时 staticlib（cream-cxx-rt）；
#   2. 用 clang++ 把 C++ 源码编成 freestanding 的 x86_64 目标文件；
#   3. 用 rust-lld + creamos.ld 链成一个静态 ELF64（ET_EXEC，固定基址）。
#
# 内核里没有任何 C/C++ 工具链参与：它只在构建 guest 时用一次。
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
SOURCE=${1:-}
OUTPUT=${2:-$SCRIPT_DIR/build/$(basename "${SOURCE%.cpp}").elf}

if [ -z "$SOURCE" ]; then
    printf 'usage: %s <source.cpp> [output.elf]\n' "$0" >&2
    exit 2
fi
if [ ! -f "$SOURCE" ]; then
    printf 'error: source not found: %s\n' "$SOURCE" >&2
    exit 1
fi

if [ -x "$HOME/.cargo/bin/cargo" ]; then
    PATH="$HOME/.cargo/bin:$PATH"
    export PATH
fi

CLANGXX=${CREAMOS_CLANGXX:-clang++}
if ! command -v "$CLANGXX" >/dev/null 2>&1; then
    printf 'error: %s not found (install Xcode Command Line Tools)\n' "$CLANGXX" >&2
    exit 1
fi

# rust-lld 随 rustup 工具链安装，不在 PATH 里。
LLD=${CREAMOS_LLD:-}
if [ -z "$LLD" ]; then
    for candidate in \
        "$HOME/.rustup/toolchains/nightly-x86_64-apple-darwin/lib/rustlib/x86_64-apple-darwin/bin/rust-lld" \
        "$HOME/.rustup/toolchains/nightly-aarch64-apple-darwin/lib/rustlib/aarch64-apple-darwin/bin/rust-lld"
    do
        if [ -x "$candidate" ]; then
            LLD=$candidate
            break
        fi
    done
fi
if [ -z "$LLD" ] || [ ! -x "$LLD" ]; then
    printf 'error: rust-lld not found; set CREAMOS_LLD to its path\n' >&2
    printf 'hint: rustup component add llvm-tools-preview\n' >&2
    exit 1
fi

mkdir -p "$SCRIPT_DIR/build"

# 1) 运行时 staticlib
echo '==> building cream-cxx-rt (pure Rust staticlib)'
(
    cd "$SCRIPT_DIR/runtime"
    CREAMOS_CXX_RT_TARGET_DIR=${CREAMOS_CXX_RT_TARGET_DIR:-$SCRIPT_DIR/build/rt-target}
    export CREAMOS_CXX_RT_TARGET_DIR
    CARGO_TARGET_DIR=$CREAMOS_CXX_RT_TARGET_DIR cargo build --release --target x86_64-unknown-none --offline
)
RUNTIME_LIB="${CREAMOS_CXX_RT_TARGET_DIR:-$SCRIPT_DIR/build/rt-target}/x86_64-unknown-none/release/libcream_cxx_rt.a"
if [ ! -f "$RUNTIME_LIB" ]; then
    printf 'error: runtime staticlib not produced at %s\n' "$RUNTIME_LIB" >&2
    exit 1
fi

OBJECT=$SCRIPT_DIR/build/$(basename "${SOURCE%.cpp}").o

# 2) 编译 C++
#
# -mcmodel=large 是必须的：映像链接在 0x7f80_0000_0000，超出 small 模型
# 的 32 位绝对重定位范围（否则报 R_X86_64_32 out of range）。
echo "==> compiling $SOURCE"
"$CLANGXX" \
    -target x86_64-unknown-none-elf \
    -ffreestanding \
    -fno-exceptions \
    -fno-rtti \
    -fno-stack-protector \
    -fno-pic \
    -nostdinc++ \
    -nostdlibinc \
    -O2 \
    -mcmodel=large \
    -mno-red-zone \
    -Wall \
    -Wextra \
    -I "$SCRIPT_DIR/include" \
    -c "$SOURCE" \
    -o "$OBJECT"

# 3) 链接
#
# guest 的入口是运行时里的 `_start`，它会跑 .init_array 再调 main。
echo '==> linking'
"$LLD" -flavor gnu \
    -nostdlib \
    -static \
    --no-dynamic-linker \
    -z noexecstack \
    -T "$SCRIPT_DIR/creamos.ld" \
    -o "$OUTPUT" \
    "$OBJECT" \
    "$RUNTIME_LIB"

echo "==> wrote $OUTPUT ($(wc -c < "$OUTPUT" | tr -d ' ') bytes)"
