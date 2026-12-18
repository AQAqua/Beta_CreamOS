#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PROJECT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
KERNEL_DIR="$PROJECT_DIR/rust-kernel"

if ! command -v cargo >/dev/null 2>&1; then
    if [ -x "$HOME/.cargo/bin/cargo" ]; then
        PATH="$HOME/.cargo/bin:$PATH"
        export PATH
    else
        printf '%s\n' "Error: Rust is required. Install rustup, then run: rustup toolchain install nightly" >&2
        exit 1
    fi
fi

if ! command -v qemu-system-x86_64 >/dev/null 2>&1; then
    printf '%s\n' "Error: qemu-system-x86_64 is required. Install QEMU first." >&2
    exit 1
fi

PROJECT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
RUST_ISO="$PROJECT_DIR/build/CreamOS_Rust.iso"

if [ ! -f "$RUST_ISO" ]; then
    printf 'Error: ISO not found at %s\n' "$RUST_ISO" >&2
    exit 1
fi

# Create symlink paths without spaces/commas for QEMU compatibility
# QEMU -drive option treats commas as option separators, breaking paths like "Beta_CreamOS,Version 0.0.1"
QEMU_DATA_IMG="$PROJECT_DIR/build/CreamOS_Data.img"
QEMU_DATA_LINK="/tmp/cream_data_img_$$.raw"
QEMU_IMAGE_DIR=
USB_MODE=${OPENCREAM_USB_MODE:-xhci}

case "$USB_MODE" in
    xhci|usb2|virtio)
        ;;
    *)
        printf 'Error: unsupported OPENCREAM_USB_MODE: %s (use xhci, usb2, or virtio).\n' "$USB_MODE" >&2
        exit 2
        ;;
esac

# 数据镜像以 ISO 内的 /CreamOS/images/data.img 为准：build/CreamOS_Data.img 不在时先把它解出来。
# 内核不读 ISO9660；按 USB 模式通过 xHCI MSC 或 VirtIO 块设备提供此镜像。
if [ ! -f "$QEMU_DATA_IMG" ] && command -v xorriso >/dev/null 2>&1; then
    rm -rf "${TMPDIR:-/tmp}"/creamos-iso-images.* 2>/dev/null || true
    QEMU_IMAGE_DIR="${TMPDIR:-/tmp}/creamos-iso-images.$$"
    mkdir -p "$QEMU_IMAGE_DIR"
    if xorriso -indev "$RUST_ISO" -osirrox on -extract /CreamOS/images/data.img "$QEMU_IMAGE_DIR/data.img" >/dev/null 2>&1 \
        && [ -s "$QEMU_IMAGE_DIR/data.img" ]; then
        QEMU_DATA_IMG="$QEMU_IMAGE_DIR/data.img"
        printf 'Using /CreamOS/images/data.img from the ISO (build/CreamOS_Data.img is missing)\n'
    fi
fi

ln -sf "$QEMU_DATA_IMG" "$QEMU_DATA_LINK" 2>/dev/null || true

RUST_ISO_LINK="/tmp/cream_iso_$$.iso"
ln -sf "$RUST_ISO" "$RUST_ISO_LINK" 2>/dev/null || true

# Cleanup on exit
cleanup() {
    rm -f "$QEMU_DATA_LINK" "$RUST_ISO_LINK" "${QEMU_VARS:-}" 2>/dev/null || true
    if [ -n "$QEMU_IMAGE_DIR" ] && [ -d "$QEMU_IMAGE_DIR" ]; then
        rm -rf "$QEMU_IMAGE_DIR" 2>/dev/null || true
    fi
}
trap cleanup EXIT

printf 'Booting CreamOS ISO in QEMU (USB mode: %s)...\n' "$USB_MODE"
# 这份 ISO 只有 UEFI 能进内核：El Torito 的 BIOS 镜像被 build-rust-iso.sh 的
# -boot-info-table 覆盖了首 56 字节，走 SeaBIOS 只会停在 "Booting from Hard Disk"
# 或 "S1"。所以按 UTM 的方式用 edk2 固件启动，光驱依旧优先（-boot order=d）。
EDK2_CODE=${OPENCREAM_EDK2_CODE:-/usr/local/share/qemu/edk2-x86_64-code.fd}
EDK2_VARS=${OPENCREAM_EDK2_VARS:-/usr/local/share/qemu/edk2-i386-vars.fd}
if [ ! -f "$EDK2_CODE" ] || [ ! -f "$EDK2_VARS" ]; then
    printf 'Error: QEMU edk2 firmware not found (%s / %s).\n' "$EDK2_CODE" "$EDK2_VARS" >&2
    exit 1
fi
QEMU_VARS="/tmp/cream_vars_$$.fd"
cp "$EDK2_VARS" "$QEMU_VARS"
set -- qemu-system-x86_64 \
    -boot order=d \
    -machine q35 \
    -cpu qemu64 \
    -m 2G \
    -drive if=pflash,format=raw,unit=0,readonly=on,file="$EDK2_CODE" \
    -drive if=pflash,format=raw,unit=1,file="$QEMU_VARS" \
    -cdrom "$RUST_ISO_LINK"

case "$USB_MODE" in
    xhci)
        # Keep xHCI storage on USB MSC; combining xHCI with VirtIO block can hang.
        set -- "$@" \
            -device qemu-xhci,id=xhci \
            -device usb-kbd,bus=xhci.0,port=1 \
            -device usb-mouse,bus=xhci.0,port=2 \
            -drive if=none,id=creamusb,file="$QEMU_DATA_LINK",format=raw \
            -device usb-storage,bus=xhci.0,drive=creamusb,port=3
        ;;
    usb2)
        set -- "$@" \
            -device ich9-usb-ehci1,id=ehci,multifunction=on \
            -device ich9-usb-uhci1,masterbus=ehci.0,firstport=0,multifunction=on \
            -device ich9-usb-uhci2,masterbus=ehci.0,firstport=2 \
            -device ich9-usb-uhci3,masterbus=ehci.0,firstport=4 \
            -device usb-kbd,bus=ehci.0,port=1 \
            -device usb-mouse,bus=ehci.0,port=2
        ;;
    virtio)
        set -- "$@" \
            -drive file="$QEMU_DATA_LINK",format=raw,if=none,id=creamdata,file.locking=off \
            -device virtio-blk-pci,drive=creamdata
        ;;
esac

set -- "$@" -device virtio-vga -serial stdio
"$@"
