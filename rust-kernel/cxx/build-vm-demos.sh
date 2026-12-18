#!/bin/sh
# 构建 mmap / 共享内存 / 动态链接三个 guest 演示。
#
#   ./build-vm-demos.sh
#
# 产物写到 kernel/assets/：mmapdemo.elf、shmdemo.elf、dldemo.elf、libgreet.so
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
KERNEL_ASSETS="$SCRIPT_DIR/../kernel/assets"

if [ -x "$HOME/.cargo/bin/cargo" ]; then
    PATH="$HOME/.cargo/bin:$PATH"
    export PATH
fi

CLANG=${CREAMOS_CLANG:-clang}
if ! command -v "$CLANG" >/dev/null 2>&1; then
    printf 'error: %s not found (install Xcode Command Line Tools)\n' "$CLANG" >&2
    exit 1
fi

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
    printf 'error: rust-lld not found; set CREAMOS_LLD\n' >&2
    exit 1
fi

BUILD_DIR="$SCRIPT_DIR/build/vm"
RUNTIME_TARGET="$SCRIPT_DIR/build/vm-rt-target"
mkdir -p "$BUILD_DIR" "$KERNEL_ASSETS"

echo '==> building cream-cxx-rt'
(
    cd "$SCRIPT_DIR/runtime"
    CARGO_TARGET_DIR="$RUNTIME_TARGET" cargo build --release --target x86_64-unknown-none --offline
)
RUNTIME_LIB="$RUNTIME_TARGET/x86_64-unknown-none/release/libcream_cxx_rt.a"
if [ ! -f "$RUNTIME_LIB" ]; then
    printf 'error: runtime staticlib missing at %s\n' "$RUNTIME_LIB" >&2
    exit 1
fi

build_program() {
    source=$1
    name=$2
    echo "==> $name"
    "$CLANG" \
        -target x86_64-unknown-none-elf \
        -ffreestanding -fno-exceptions -fno-rtti -fno-stack-protector -fno-pic \
        -nostdinc++ -nostdlibinc -O2 -mcmodel=large -mno-red-zone \
        -Wall -Wextra \
        -I "$SCRIPT_DIR/include" \
        -c "$source" -o "$BUILD_DIR/$name.o"
    "$LLD" -flavor gnu -nostdlib -static --no-dynamic-linker -z noexecstack \
        -T "$SCRIPT_DIR/creamos.ld" \
        -o "$KERNEL_ASSETS/$name.elf" \
        "$BUILD_DIR/$name.o" "$RUNTIME_LIB"
    printf '    %s bytes\n' "$(wc -c < "$KERNEL_ASSETS/$name.elf" | tr -d ' ')"
}

build_program "$SCRIPT_DIR/examples/vmdemo/mmapdemo.cpp" mmapdemo
build_program "$SCRIPT_DIR/examples/vmdemo/shmdemo.cpp" shmdemo
build_program "$SCRIPT_DIR/examples/vmdemo/dldemo.cpp" dldemo

echo '==> libgreet.so'
"$CLANG" -target x86_64-unknown-none-elf -ffreestanding -fno-pic -c \
    "$SCRIPT_DIR/examples/vmdemo/libgreet.s" -o "$BUILD_DIR/libgreet.o"
"$LLD" -flavor gnu -shared -soname libgreet.so -z noexecstack \
    -o "$KERNEL_ASSETS/libgreet.so" "$BUILD_DIR/libgreet.o"
printf '    %s bytes\n' "$(wc -c < "$KERNEL_ASSETS/libgreet.so" | tr -d ' ')"
echo '==> done'
