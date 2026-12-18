#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PROJECT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
OUTPUT_ISO=${1:-${OPENCREAM_RUST_ISO:-"$PROJECT_DIR/build/CreamOS_Rust.iso"}}
TEMP_DIR=

cleanup() {
    if [ -n "$TEMP_DIR" ] && [ -d "$TEMP_DIR" ]; then
        rm -rf "$TEMP_DIR"
    fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

for command_name in cargo xorriso shasum; do
    if ! command -v "$command_name" >/dev/null 2>&1; then
        printf 'Error: %s is required to build the native Rust desktop ISO.\n' "$command_name" >&2
        exit 1
    fi
done

TEMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/creamos-rust-iso.XXXXXX")
RUST_KERNEL_FILES="$TEMP_DIR/rust-kernel"
ISO_CONTENT="$TEMP_DIR/iso-content"
EFI_BOOT_DIR="$ISO_CONTENT/EFI/BOOT"
EFI_CREAMOS_DIR="$ISO_CONTENT/EFI/CreamOS"
IMAGES_DIR="$ISO_CONTENT/CreamOS/images"
IMAGE_LIST="$TEMP_DIR/embedded-images.txt"
mkdir -p "$RUST_KERNEL_FILES" "$EFI_BOOT_DIR" "$EFI_CREAMOS_DIR" "$ISO_CONTENT/CreamOS" "$IMAGES_DIR" "$(dirname -- "$OUTPUT_ISO")"
: > "$IMAGE_LIST"

(
    cd "$PROJECT_DIR/rust-kernel"
    CREAMOS_ISO_ARTIFACT_DIR="$RUST_KERNEL_FILES" cargo build --release
)

for file in CREAMOS.EFI boot.json kernel-x86_64 creamos-kernel.img creamos-kernel-uefi.img creamos-uefi-boot.img; do
    if [ ! -s "$RUST_KERNEL_FILES/$file" ]; then
        printf 'Error: Rust kernel build did not produce %s.\n' "$file" >&2
        exit 1
    fi
done
cp "$RUST_KERNEL_FILES/CREAMOS.EFI" "$EFI_BOOT_DIR/BOOTX64.EFI"
# ---------------------------------------------------------------------------
# 启动项 EFI：2in1 菜单为默认 BOOTX64.EFI；另外提供两个具名 EFI 入口。
# bootloader 0.11 从卷根加载单一 kernel-x86_64，无法在单个 FAT 卷上给每个
# .efi 绑定不同内核，因此三个入口都进入同一个纯文本启动菜单，由菜单选择
# Install / Live。这样任一入口都能到达两个系统，行为一致且可验证。
# ---------------------------------------------------------------------------
cp "$RUST_KERNEL_FILES/CREAMOS.EFI" "$EFI_CREAMOS_DIR/InstallCreamOS.efi"
cp "$RUST_KERNEL_FILES/CREAMOS.EFI" "$EFI_CREAMOS_DIR/LiveCreamOS.efi"
cp "$RUST_KERNEL_FILES/CREAMOS.EFI" "$EFI_CREAMOS_DIR/CreamOS2in1.efi"

# USB 直写目录：把固件引导所需的全部文件集中到 build/USB_EFI/，
# 用户把该目录内容拷到 FAT32 U 盘根目录即可从固件启动菜单选择任一 .efi。
USB_EFI_DIR="$PROJECT_DIR/build/USB_EFI"
rm -rf "$USB_EFI_DIR"
mkdir -p "$USB_EFI_DIR/EFI/BOOT" "$USB_EFI_DIR/EFI/CreamOS"
cp "$RUST_KERNEL_FILES/CREAMOS.EFI" "$USB_EFI_DIR/EFI/BOOT/BOOTX64.EFI"
cp "$RUST_KERNEL_FILES/CREAMOS.EFI" "$USB_EFI_DIR/EFI/CreamOS/InstallCreamOS.efi"
cp "$RUST_KERNEL_FILES/CREAMOS.EFI" "$USB_EFI_DIR/EFI/CreamOS/LiveCreamOS.efi"
cp "$RUST_KERNEL_FILES/CREAMOS.EFI" "$USB_EFI_DIR/EFI/CreamOS/CreamOS2in1.efi"
cp "$RUST_KERNEL_FILES/boot.json" "$USB_EFI_DIR/boot.json"
cp "$RUST_KERNEL_FILES/kernel-x86_64" "$USB_EFI_DIR/kernel-x86_64"
cp "$RUST_KERNEL_FILES/boot.json" "$ISO_CONTENT/boot.json"
cp "$RUST_KERNEL_FILES/kernel-x86_64" "$ISO_CONTENT/kernel-x86_64"
cp "$PROJECT_DIR/assets/installer/build-id" "$ISO_CONTENT/CreamOS/cream-desktop-v5"
cp "$RUST_KERNEL_FILES/creamos-kernel.img" "$ISO_CONTENT/CreamOS/creamos-kernel.img"
cp "$RUST_KERNEL_FILES/creamos-kernel-uefi.img" "$ISO_CONTENT/CreamOS/creamos-kernel-uefi.img"
cp "$RUST_KERNEL_FILES/creamos-uefi-boot.img" "$ISO_CONTENT/CreamOS/creamos-uefi-boot.img"
cp "$PROJECT_DIR/README.md" "$ISO_CONTENT/README.md"

# Boot images at ISO root for El Torito boot sector (BIOS boot)
cp "$RUST_KERNEL_FILES/creamos-kernel.img" "$ISO_CONTENT/creamos-kernel.img"
cp "$RUST_KERNEL_FILES/creamos-uefi-boot.img" "$ISO_CONTENT/creamos-uefi-boot.img"

# ---------------------------------------------------------------------------
# 把所有磁盘镜像（*.img / *.qcow2）统一集成到 ISO 的 /CreamOS/images/，
# 保持原文件名。目前仓库内的镜像都在 build/ 下：data.img、CreamOS_Data.img；
# 以后往 build/ 里新增镜像会自动带上。
# ---------------------------------------------------------------------------
for image_path in "$PROJECT_DIR"/build/*.img "$PROJECT_DIR"/build/*.qcow2; do
    [ -f "$image_path" ] || continue
    image_name=$(basename -- "$image_path")
    cp "$image_path" "$IMAGES_DIR/$image_name"
    printf '%s\n' "$image_name" >> "$IMAGE_LIST"
done

if [ ! -s "$IMAGE_LIST" ]; then
    printf 'Warning: no *.img/*.qcow2 found under %s; the ISO embeds no disk image.\n' "$PROJECT_DIR/build" >&2
fi

MANIFEST="$IMAGES_DIR/MANIFEST.txt"
{
    printf 'CreamOS embedded disk images\n'
    printf 'generated: %s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
    printf 'name  size_bytes  sha256\n'
    while IFS= read -r image_name; do
        image_size=$(wc -c < "$IMAGES_DIR/$image_name" | tr -d ' ')
        image_sha=$(shasum -a 256 "$IMAGES_DIR/$image_name" | awk '{print $1}')
        printf '%s  %s  %s\n' "$image_name" "$image_size" "$image_sha"
    done < "$IMAGE_LIST"
} > "$MANIFEST"

CANDIDATE_ISO="$TEMP_DIR/CreamOS_Rust.iso"
(
    cd "$ISO_CONTENT"
    xorriso -as mkisofs \
        -o "$CANDIDATE_ISO" \
        -V CREAMOS_RUST \
        -R -J \
        -eltorito-boot creamos-kernel.img \
        -no-emul-boot \
        -boot-load-size 4 \
        --efi-boot creamos-uefi-boot.img \
        -isohybrid-gpt-basdat \
        -efi-boot-part --efi-boot-image \
        .
)

# Verify both BIOS and UEFI boot entries exist
if ! xorriso -indev "$CANDIDATE_ISO" -report_el_torito plain 2>/dev/null | grep -Fq 'BIOS'; then
    printf 'Error: ISO missing BIOS El Torito boot entry\n' >&2
    exit 1
fi
if ! xorriso -indev "$CANDIDATE_ISO" -ls /EFI/BOOT 2>/dev/null | grep -Fq BOOTX64.EFI; then
    printf 'Error: ISO missing EFI boot file /EFI/BOOT/BOOTX64.EFI\n' >&2
    exit 1
fi
for efi_name in InstallCreamOS.efi LiveCreamOS.efi CreamOS2in1.efi; do
    if ! xorriso -indev "$CANDIDATE_ISO" -ls /EFI/CreamOS 2>/dev/null | grep -Fq "$efi_name"; then
        printf 'Error: ISO missing EFI entry /EFI/CreamOS/%s\n' "$efi_name" >&2
        exit 1
    fi
done
if ! xorriso -indev "$CANDIDATE_ISO" -ls /CreamOS 2>/dev/null | grep -Fq creamos-kernel.img; then
    printf 'Error: ISO missing /CreamOS/creamos-kernel.img\n' >&2
    exit 1
fi

# Verify every embedded image actually landed in /CreamOS/images/ with the same size
xorriso -indev "$CANDIDATE_ISO" -find /CreamOS/images -exec lsdl 2>/dev/null > "$TEMP_DIR/iso-images.txt" || true
if ! grep -Fq "/CreamOS/images/MANIFEST.txt'" "$TEMP_DIR/iso-images.txt"; then
    printf 'Error: ISO missing /CreamOS/images/MANIFEST.txt\n' >&2
    exit 1
fi
while IFS= read -r image_name; do
    local_size=$(wc -c < "$IMAGES_DIR/$image_name" | tr -d ' ')
    iso_size=$(grep -F "/CreamOS/images/$image_name'" "$TEMP_DIR/iso-images.txt" | awk '{print $5}' | head -n 1)
    if [ -z "$iso_size" ]; then
        printf 'Error: ISO missing /CreamOS/images/%s\n' "$image_name" >&2
        exit 1
    fi
    if [ "$iso_size" != "$local_size" ]; then
        printf 'Error: /CreamOS/images/%s size mismatch (ISO %s vs local %s)\n' "$image_name" "$iso_size" "$local_size" >&2
        exit 1
    fi
    printf '  image: /CreamOS/images/%s (%s bytes, size verified)\n' "$image_name" "$iso_size"
done < "$IMAGE_LIST"

# Export the unpatched BIOS disk image for legacy-BIOS / USB boot.
# El Torito no-emul cannot run this MBR image: its stage-1 uses INT 13h
# LBA reads that resolve against the CD, not the boot image. BIOS firmware
# boots the raw image written to a disk/USB; UEFI boots from the ISO.
cp "$RUST_KERNEL_FILES/creamos-kernel.img" "$PROJECT_DIR/build/CreamOS_BIOS.img"
printf "Exported BIOS disk image: %s\n" "$PROJECT_DIR/build/CreamOS_BIOS.img"
mv -f "$CANDIDATE_ISO" "$OUTPUT_ISO"
printf 'Created CreamOS Rust desktop ISO: %s\n' "$OUTPUT_ISO"
printf '  BIOS boot: /creamos-kernel.img (El Torito)\n'
printf '  UEFI boot: /EFI/BOOT/BOOTX64.EFI (2in1 menu)\n'
printf '  EFI entries: /EFI/CreamOS/{InstallCreamOS,LiveCreamOS,CreamOS2in1}.efi\n'
printf '  USB-ready folder: %s\n' "$USB_EFI_DIR"
printf '  Disk images: /CreamOS/images/ (%s file(s) + MANIFEST.txt)\n' "$(wc -l < "$IMAGE_LIST" | tr -d ' ')"
