#!/bin/sh
set -eu

PROJECT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
RUST_ISO=${OPENCREAM_RUST_ISO:-"$PROJECT_DIR/build/CreamOS_Rust.iso"}
UI_LANGUAGE=en
case "${OPENCREAM_LANGUAGE:-${LANG:-}}" in
    zh_CN*|zh_SG*|zh) UI_LANGUAGE=zh ;;
esac

BREW=$(command -v brew || true)
if [ -z "$BREW" ]; then
    for candidate in /opt/homebrew/bin/brew /usr/local/bin/brew; do
        if [ -x "$candidate" ]; then
            BREW=$candidate
            break
        fi
    done
fi
if [ -n "$BREW" ]; then
    PATH="$(dirname -- "$BREW"):$PATH"
    export PATH
fi
if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
    PATH="$HOME/.cargo/bin:$PATH"
    export PATH
fi

install_homebrew_package() {
    package=$1
    if [ -z "$BREW" ]; then
        printf 'Error: install Homebrew and run: brew install %s\n' "$package" >&2
        exit 1
    fi

    if [ "$UI_LANGUAGE" = zh ]; then
        printf '需要 %s。现在通过 Homebrew 安装？[y/N] ' "$package"
    else
        printf '%s is required. Install it with Homebrew now? [y/N] ' "$package"
    fi
    IFS= read -r answer
    case "$answer" in
        y|Y|yes|YES) "$BREW" install "$package" ;;
        *)
            printf 'Install it with: brew install %s\n' "$package" >&2
            exit 1
            ;;
    esac
}

if ! command -v xorriso >/dev/null 2>&1; then
    install_homebrew_package xorriso
fi
if ! command -v cargo >/dev/null 2>&1; then
    printf '%s\n' "Error: Rust is required. Install rustup from https://rustup.rs/." >&2
    exit 1
fi
if ! cargo +nightly --version >/dev/null 2>&1; then
    printf '%s\n' "Error: the Rust nightly toolchain is required. Run: rustup toolchain install nightly" >&2
    exit 1
fi

mkdir -p "$PROJECT_DIR/build"
REBUILD_ISO=0
if [ ! -f "$RUST_ISO" ] \
    || ! xorriso -indev "$RUST_ISO" -report_el_torito plain >/dev/null 2>&1 \
    || ! xorriso -indev "$RUST_ISO" -ls /CreamOS 2>/dev/null \
        | grep -Fq cream-desktop-v5; then
    REBUILD_ISO=1
elif find \
    "$PROJECT_DIR/rust-kernel/kernel/src" \
    "$PROJECT_DIR/rust-kernel/build.rs" \
    "$PROJECT_DIR/scripts/build-rust-iso.sh" \
    "$PROJECT_DIR/rust-kernel/kernel/build.rs" \
    "$PROJECT_DIR/rust-kernel/kernel/Cargo.toml" \
    "$PROJECT_DIR/README.md" \
    "$PROJECT_DIR/assets/installer/build-id" \
    -type f -newer "$RUST_ISO" -print -quit | grep -q . \
    || [ "$PROJECT_DIR/OpenCream.command" -nt "$RUST_ISO" ]; then
    REBUILD_ISO=1
fi

if [ "$REBUILD_ISO" -eq 1 ]; then
    OPENCREAM_RUST_ISO="$RUST_ISO" sh "$PROJECT_DIR/scripts/build-rust-iso.sh"
else
    printf 'CreamOS Rust desktop ISO is already up to date: %s\n' "$RUST_ISO"
fi

if [ "${OPENCREAM_BUILD_ONLY:-0}" = 1 ]; then
    printf 'Native Rust desktop ISO is ready: %s\n' "$RUST_ISO"
    exit 0
fi

if ! command -v qemu-system-x86_64 >/dev/null 2>&1; then
    install_homebrew_package qemu
fi

if [ "$UI_LANGUAGE" = zh ]; then
    printf '\n正在 QEMU 中启动 CreamOS 原生 Rust 桌面。\nISO 文件：%s\n' "$RUST_ISO"
else
    printf '\nStarting the CreamOS native Rust desktop in QEMU.\nISO: %s\n' "$RUST_ISO"
fi
sh "$PROJECT_DIR/scripts/run-rust-kernel.sh"
