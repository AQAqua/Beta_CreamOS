<div align="center">
  <b>🌐 Languages:</b> 
  <a href="README_zh_CN.md">简体中文</a> | 
  <a href="README_zh_TW.md">繁體中文</a> | 
  <a href="README_js_JP.md">日本語</a> | 
  <a href="README_kr_KO.md">한국어</a>
</div>

---
# CreamOS 0.1.11

CreamOS is an x86_64 operating-system project with a native, early-development Rust desktop. The native Rust ISO is Live-only. The optional Debian 13/XFCE installer ISO has boot-menu entries for Live and Install; selecting Install starts Calamares in the live session.

## Languages and appearance

The launcher interface follows the Mac's Chinese or English language; set `OPENCREAM_LANGUAGE=en` or `OPENCREAM_LANGUAGE=zh` to override it. The standalone Rust desktop uses MiSans-rendered Chinese and Latin labels. The following GTK themes, font, and Calamares language options apply to the separate optional Debian XFCE build.

In the optional Debian XFCE build, the **Material 3**, **Liquid Glass**, and **Texture** GTK themes are available in **Settings → Appearance → Style**. Liquid Glass is a GTK-compatible translucent visual treatment; GTK 3 does not provide system-wide background blur.

That Debian build includes MiSans CJK and Latin fonts, with Debian's Noto CJK fonts retained as fallback. Font assets are from Xiaomi's [MiSans download page](https://hyperos.mi.com/font/en/).

## Build and start on macOS

Double-click [`OpenCream.command`](./OpenCream.command) to build `build/CreamOS_Rust.iso` and automatically open the native desktop in a QEMU window. The ISO is standalone and does not download or use Debian. `OPENCREAM_BUILD_ONLY=1 ./OpenCream.command` builds the ISO without launching QEMU. To boot the ISO in UTM, attach it to an x86_64 virtual machine configured for UEFI.

The ISO build requires Rust nightly and `xorriso`. The QEMU option additionally requires QEMU; the launcher offers to install missing `xorriso` or QEMU with Homebrew.

### UTM

In Finder, open the project's `build` folder and attach `CreamOS_Rust.iso` to an x86_64 UTM virtual machine configured for UEFI. To enable the block-device preview, also attach a separate writable disk. The QEMU runner uses `build/CreamOS_Data.img` when present and otherwise extracts the embedded data image from the ISO; create a blank 128 MiB raw image with `truncate -s 128M build/CreamOS_Data.img` if needed. Apple Silicon Macs should use x86_64 emulation. This early kernel currently does not install to a virtual disk.

### Command line

```sh
sh scripts/build-rust-iso.sh
sh scripts/run-rust-kernel.sh
```

For the combined Debian XFCE Live/Install ISO, use `scripts/build-installer-iso.sh` with a local Debian Live ISO; this optional path is not used by `OpenCream.command` and may download Google Chrome. The installer targets the Debian-based desktop, not the native Rust kernel.

## Optional Debian XFCE desktop and packages

The live desktop and Calamares installer use CreamOS branding. The installer also applies the CreamOS module to the installed system, including all three GTK themes, MiSans, Google Chrome, wallpaper, installer resources, and `install-opencream.sh`.

On a compatible Debian amd64 system, the desktop setup script can also install the desktop and themes for an existing account. It downloads Google Chrome from Google when Chrome is not already installed:

```sh
sudo sh scripts/install-opencream.sh USERNAME
```

APT is the system package manager. `opencream-rpm` provides separate RPM package operations; it does not translate RPM dependencies into APT dependencies, and RPM packages may not be compatible with Debian.

## Custom kernel

QEMU can boot a supplied kernel and initrd instead of the installed system's bootloader:

```sh
OPENCREAM_KERNEL=/path/to/bzImage \
OPENCREAM_INITRD=/path/to/initramfs \
OPENCREAM_KERNEL_APPEND='root=/dev/vda2 rootwait rw' \
sh scripts/run-qemu.sh
```

The root partition depends on the installation layout. Confirm it from the default Debian kernel first. A custom kernel must include the required virtio disk, filesystem, and console drivers. `OPENCREAM_KERNEL_APPEND` is required when setting `OPENCREAM_KERNEL`.

### Native Rust OS (early development)

The kernel now opens a four-choice startup menu by default: Live CreamOS, Install to Disk, Terminal, and BIOS Menu. Live starts the graphical session; Terminal opens the framebuffer shell. The native Rust installer is not implemented, so its menu item only explains the limitation and does not modify disks. BIOS Menu restarts the machine and prompts you to enter firmware setup with Del, F2, or Esc. If no framebuffer is available, the system falls back to the serial shell.

`scripts/run-rust-kernel.sh` builds and boots the independent `no_std` Rust kernel in QEMU. Its interactive framebuffer desktop follows the supplied SVG designs, renders MiSans text and uses frosted panels with an approximately 28-pixel backdrop blur. It accepts PS/2 mouse, keyboard, and COM1 serial input. The standalone ISO is UEFI-bootable; configure UTM for x86_64 UEFI. The QEMU runner starts a separate BIOS boot image. Click the dock or desktop shortcuts to open Files, Notes, the browser, Writer, Calculator, Calendar, and Settings. The home screen's **工具中心** opens a 7×4 utility launcher inspired by the attached reference. Notes, Writer, Files, Settings, disk status, system information, and network adapter counters link to the corresponding implemented kernel features; tools requiring unsupported drivers or services are labeled unavailable. Quick controls expose Wi-Fi/Bluetooth UI toggles, focus mode, brightness, and volume; these controls update the preview only. Calculator supports basic arithmetic, and Calendar lets you select a date. The browser accepts an address for preview, but does not load web pages.

The QEMU runner defaults to xHCI with USB keyboard, mouse, and storage (USB MSC). Set `OPENCREAM_USB_MODE=usb2` to test EHCI/UHCI keyboard and mouse support (this mode has no data disk), or `OPENCREAM_USB_MODE=virtio` to use the legacy VirtIO block setup without USB controllers. xHCI and VirtIO block are intentionally not combined because that configuration has a known hang. This runner does not attach a VirtIO Ethernet device; UTM users must attach one separately. With a VirtIO network device attached, `net` reports the adapter MAC and frame counts, `net probe` sends a QEMU user-network gateway ARP request, and `net receive` polls for an Ethernet frame. This verifies link-layer I/O only: no IP, TCP, DNS, or HTTP stack is configured. Type `help` for the available shell commands, including `open browser|writer|calculator|calendar`, `note TEXT|show|clear`, `view`, and `mouse`.

The kernel initializes a 32 MiB Rust heap, USB MSC support for the default xHCI mode or a VirtIO PCI block driver in `virtio` mode, and a limited FAT16 root-directory filesystem; QEMU uses a separate 128 MiB data disk by default. A blank disk is formatted on first boot. Notes and Writer documents persist as `NOTE.TXT` and `DOCUMENT.TXT`. This is not a general-purpose VFS: it supports FAT16 8.3 root-directory files, not nested folders or long filenames. To use a different raw image with the QEMU runner, place it at `build/CreamOS_Data.img`. The VirtIO Ethernet driver currently provides Ethernet-frame I/O and an ARP probe only; IP, TCP, DNS, HTTP, and real browser loading are not implemented. Installing `.deb` packages or running Linux applications is not supported: ext4/VFS, an ELF process loader, and Linux-compatible system calls and ABI are still required. The CFS-inspired single-core scheduler is connected to PIT timer preemption and kernel context switching; `schedtest` exercises two kernel threads, but user-mode processes and ring-3 preemption are not implemented. USB support covers xHCI MSC/HID and EHCI/UHCI HID paths; USB4, arbitrary HID reports, hot-plug behavior, and broad physical-hardware compatibility are not certified. `userdemo` remains a fixed ring-3 `int 0x80` write/exit smoke test, not a general userland, ELF loader, or per-process isolation. The native Rust image is Live-only; the separate Debian/XFCE installer ISO offers boot-time Live/Install selection, with Install launching Calamares. It installs the Debian-based desktop, not the native Rust kernel.

QEMU xHCI validation (2026-12-03): boot reached the shell with MSC and HID enumerated; `schedtest` passed with two preemptible kernel threads (500,000 iterations each), and `usbtest` passed read/write/delete on a disposable disk copy. This does not certify physical-hardware compatibility.

### Ring-3 runtime and 2D animation

The kernel has a single-task ring-3 runner for trusted raw x86-64 code images. Its `int 0x80` ABI provides bounded `write`, `exit`, `get_ticks`, and cooperative `yield`; the built-in `userdemo` exercises this path. This is not yet a file/ELF loader or external app SDK: code and stack share the kernel's page-table root, user tasks are not timer-preempted, and user faults are not isolated. Only trusted images that return normally should run.

The 2D tween layer supports delayed scalar animations with linear and cubic easing, and drives a 220 ms EaseOutCubic window-opening scale transition on 50 Hz UI ticks. Reduce Motion finishes active transitions immediately. Rendering remains software-based; Skia/GPU acceleration is not implemented.


> **注意**: 本文档最后更新于 2026 年。
