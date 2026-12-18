<div align="center">
 <b>🌐Languages:</b>
 <a href="README.md">English</a> |
 <a href="README_zh_CN.md">简体中文</a> |
 <a href="README_zh_TW.md">繁體中文</a> |
 <a href="README_js_JP.md">日本語</a> |
 <a href="README_kr_KO.md">한국어</a>
</div>

---
# CreamOS b0.0.01

CreamOS 是一个 x86_64 操作系统项目，包含仍处于早期开发阶段的原生 Rust 桌面。Debian 13/XFCE 实时安装程序作为单独的可选构建路径保留。

## 语言和外观

启动器界面跟随 Mac 的中文或英文设置；设置 `OPENCREAM_LANGUAGE=en` 或 `OPENCREAM_LANGUAGE=zh` 可覆盖它。独立 Rust 桌面使用 MiSans 渲染中文和拉丁文字。以下 GTK 主题、字体和 Calamares 语言选项均适用于单独的可选 Debian XFCE 构建。

在可选的 Debian XFCE 构建中，**Material 3**、**液态玻璃**和 **材质** GTK 主题可在 **设置 → 外观 → 样式** 中使用。Liquid Glass 是一种兼容 GTK 的半透明视觉处理；GTK 3 不提供系统范围的背景模糊。

该 Debian 构建包含 MiSans CJK 和 Latin 字体，并保留 Debian 的 Noto CJK 字体作为后备。字体资源来自小米的[MiSans下载页面](https://hyperos.mi.com/font/en/)。

## 在 macOS 上构建并启动

双击 [`OpenCream.command`](./OpenCream.command) 会构建 `build/CreamOS_Rust.iso`，并自动在 QEMU 窗口中启动原生桌面。该 ISO 完全独立，不会下载或使用 Debian。设置 `OPENCREAM_BUILD_ONLY=1 ./OpenCream.command` 可只生成 ISO 而不启动 QEMU。如需在 UTM 中启动 ISO，请将其挂载到配置为 UEFI 启动的 x86_64 虚拟机。

构建 ISO 需要 Rust nightly 和 `xorriso`；使用 QEMU 还需要安装 QEMU。启动器会通过 Homebrew 提示安装缺失的 `xorriso` 或 QEMU。

### UTM

在 Finder 中打开项目的 `build` 文件夹，将 `CreamOS_Rust.iso` 挂载到配置为 UEFI 启动的 x86_64 UTM 虚拟机。Apple Silicon Mac 应使用 x86_64 仿真。此早期内核目前尚不支持安装到虚拟磁盘。

### 命令行

```sh
sh scripts/build-rust-iso.sh
sh scripts/run-rust-kernel.sh
```

如需单独构建 Debian XFCE 实时安装程序，可将本地 Debian Live ISO 传给 `scripts/build-installer-iso.sh`。此可选路径不会由 `OpenCream.command` 调用，并可能下载 Google Chrome。

## 可选的 Debian XFCE 桌面和软件包

实时桌面和 Calamares 安装程序使用 CreamOS 品牌。安装程序还将 CreamOS 模块应用到已安装的系统，包括所有三个 GTK 主题、MiSans、Google Chrome、壁纸、安装程序资源和“install-opencream.sh”。

在兼容的 Debian amd64 系统上，桌面设置脚本还可以为现有帐户安装桌面和主题。当 Chrome 尚未安装时，它会从 Google 下载 Google Chrome：

````嘘
sudo sh 脚本/install-opencream.sh 用户名
````

APT 是系统包管理器。 `opencream-rpm` 提供单独的 RPM 包操作；它不会将 RPM 依赖项转换为 APT 依赖项，并且 RPM 软件包可能与 Debian 不兼容。

## 自定义内核

QEMU 可以引导提供的内核和 initrd，而不是已安装系统的引导加载程序：

```sh
OPENCREAM_KERNEL=/path/to/bzImage \
OPENCREAM_INITRD=/path/to/initramfs \
OPENCREAM_KERNEL_APPEND='root=/dev/vda2 rootwait rw' \
sh scripts/run-qemu.sh
```

根分区取决于安装布局。首先从默认的 Debian 内核进行确认。自定义内核必须包含所需的 virtio 磁盘、文件系统和控制台驱动程序。设置“OPENCREAM_KERNEL”时需要“OPENCREAM_KERNEL_APPEND”。

### 原生 Rust 操作系统（早期开发）

系统默认启动到帧缓冲文本 shell。可使用 `help`、`ls`、`cat`、`cd`、`pwd`、`mount`、`about`、`mem`、`disk`、`net`、`userdemo`、`clear` 和 `reboot`；运行 `desktop`、`gui` 或 `open desktop` 可进入图形桌面，按 Esc 返回 shell。此 shell 仍运行在内核态；`userdemo` 可运行固定的 ring 3 系统调用冒烟测试，但普通应用尚未成为用户态进程。

`scripts/run-rust-kernel.sh` 会在 QEMU 中构建并启动独立的 `no_std` Rust 内核。运行 `desktop` 启动图形环境后会显示登录界面，按 Enter 或点击任意位置进入桌面。桌面按提供的 SVG 设计稿渲染，支持 MiSans 和约 28 像素背景模糊；输入设备包括 PS/2 鼠标、键盘和 COM1 串口，并在中断不可用时回退到 PS/2 端口轮询。独立 ISO 使用 UEFI 启动，请将 UTM 配置为 x86_64 UEFI；QEMU 启动器运行单独的 BIOS 启动映像。点击 Dock 或桌面快捷方式可打开文件、便笺、浏览器、文稿、计算器、日历和系统设置。快捷控制提供 Wi-Fi/蓝牙状态、专注模式、亮度和音量预览；数据盘挂载后，便笺和文稿分别保存为 `NOTE.TXT` 与 `DOCUMENT.TXT`。计算器支持基本运算，日历可选择日期。浏览器可以输入地址，但目前不会加载网页。

QEMU 运行器默认使用 xHCI，并连接 USB 键盘、鼠标和存储设备（USB MSC）。设置 `OPENCREAM_USB_MODE=usb2` 可测试 EHCI/UHCI HID 键鼠（此模式没有数据磁盘）；设置 `OPENCREAM_USB_MODE=virtio` 则使用不含 USB 控制器的旧 VirtIO 块设备配置。为避免已知卡死问题，不会同时启用 xHCI 和 VirtIO 块设备。此运行器不附加 VirtIO 以太网设备；UTM 用户需另行添加网络设备。附加 VirtIO 网络后，`disk` 显示容量，`disk read LBA` 读取扇区；`net` 显示网卡 MAC 和帧计数，`net probe` 向 QEMU 用户网络网关发送 ARP 请求，`net receive` 轮询接收以太网帧。这仅验证链路层收发，尚无 IP、TCP、DNS 或 HTTP 协议栈。输入 `help` 可查看可用命令。

内核初始化 4 MiB Rust 堆、默认 xHCI 模式下的 USB MSC 或 `virtio` 模式下的 VirtIO PCI 块驱动，以及有限的 FAT16 根目录文件系统；QEMU 默认使用单独的 128 MiB 数据盘，空白盘会在首次启动时格式化。若要使用其他 raw 镜像，请将其放在 `build/CreamOS_Data.img`。数据盘挂载后，便笺和文稿分别保存为 `NOTE.TXT` 与 `DOCUMENT.TXT`。此文件系统不是通用 VFS：支持 FAT16 8.3 根目录文件，不支持子目录或长文件名。VirtIO 以太网驱动目前只提供以太网帧收发和 ARP 探测；尚未实现 IP、TCP、DNS、HTTP 或真实网页加载。当前不支持安装 `.deb` 软件包或运行 Linux 应用；仍需实现 ext4/VFS、ELF 进程加载器及 Linux 系统调用和 ABI。CFS 风格单核调度策略核心已通过主机测试，但尚未连接 CPU 上下文切换或定时器抢占。`userdemo` 可运行固定的 ring 3 `int 0x80` 写入/退出冒烟测试；它不是通用用户态、ELF 加载器或独立进程地址空间。该原生 Rust 内核仍处于早期开发阶段，更多驱动、Linux 应用兼容和安装程序仍待实现。独立的 Debian/XFCE 桌面和安装程序构建路径保持不变。

桌面主屏幕上的“工具中心”会打开一个参考 macOS 实用工具布局的 7×4 图标启动台。便笺、文稿、文件管理器、系统设置以及磁盘、系统和网络状态会连接到内核中已有的功能；依赖尚未实现的驱动或系统服务的工具会标明不可用，不会显示为已运行。