<div align="center">
  <b>🌐 语言:</b> 
  <a href="README.md">English</a> | 
  <a href="README_zh_TW.md">繁體中文</a> | 
  <a href="README_js_JP.md">日本語</a> | 
  <a href="README_kr_KO.md">한국어</a>
</div>

---
# CreamOS 0.1.11

CreamOS 0.1.11 是一个基于 x86_64 的操作系统项目，拥有原生的早期 Rust 桌面环境。原生 Rust ISO 仅提供 Live 系统；可选的 Debian 13/XFCE 安装 ISO 在启动菜单中提供 Live 与 Install 选项，选择 Install 后会在 Live 会话中启动 Calamares。该安装程序安装的是基于 Debian 的桌面，不是原生 Rust 内核。

## 语言与外观

启动器界面跟随 Mac 的中文或英语语言；可通过 OPENCREAM_LANGUAGE=en 或 OPENCREAM_LANGUAGE=zh 覆盖设置。独立 Rust 桌面使用 MiSans 渲染中文和拉丁文标签。以下 GTK 主题、字体和 Calamares 语言选项适用于单独的 Debian XFCE 构建。

在可选的 Debian XFCE 构建中，Material 3、Liquid Glass 和 Texture GTK 主题可在 设置 -> 外观 -> 样式 中使用。Liquid Glass 是一种 GTK 兼容的半透明视觉处理；GTK 3 不提供系统级背景模糊。

该 Debian 构建包含 MiSans CJK 和拉丁文字体，Debian 的 Noto CJK 字体保留为回退。字体资源来自小米的 MiSans 下载页面。

## 在 macOS 上构建和启动

双击 OpenCream.command 构建 build/CreamOS_Rust.iso 并在 QEMU 窗口中自动打开原生桌面。ISO 是独立的，不下载或使用 Debian。OPENCREAM_BUILD_ONLY=1 ./OpenCream.command 仅构建 ISO 而不启动 QEMU。要在 UTM 中启动 ISO，将其附加到配置为 UEFI 的 x86_64 虚拟机。

### UTM

在 Finder 中打开项目的 build 文件夹，将 CreamOS_Rust.iso 附加到配置为 UEFI 的 x86_64 虚拟机。要启用块设备预览，还需附加单独的可写磁盘。QEMU 运行器会优先使用 `build/CreamOS_Data.img`，否则从 ISO 中提取内置数据镜像；需要空白 128 MiB 原始镜像时，可使用 `truncate -s 128M build/CreamOS_Data.img` 创建。Apple Silicon Mac 应使用 x86_64 仿真。当前早期内核尚未安装到虚拟磁盘。

### 命令行

sh scripts/build-rust-iso.sh
sh scripts/run-rust-kernel.sh

对于单独的 Debian XFCE 实时安装程序，使用 scripts/build-installer-iso.sh 配合本地 Debian Live ISO；此可选路径不被 OpenCream.command 使用，并可能下载 Google Chrome。

## 可选的 Debian XFCE 桌面和软件包

实时桌面和 Calamares 安装程序使用 CreamOS 品牌。安装程序还将 CreamOS 模块应用到安装的系统，包括所有三个 GTK 主题、MiSans、Google Chrome、壁纸、安装程序资源和 install-opencream.sh。

在兼容的 Debian amd64 系统上，桌面设置脚本还可为现有账户安装桌面和主题。当 Chrome 未安装时，它会从 Google 下载 Google Chrome：

sudo sh scripts/install-opencream.sh USERNAME

APT 是系统包管理器。opencream-rpm 提供独立的 RPM 包操作；它不将 RPM 依赖项转换为 APT 依赖项，RPM 包可能与 Debian 不兼容。

## 自定义内核

QEMU 可以引导提供的内核和 initrd，代替安装系统的引导加载程序：

OPENCREAM_KERNEL=/path/to/bzImage OPENCREAM_INITRD=/path/to/initramfs OPENCREAM_KERNEL_APPEND='root=/dev/vda2 rootwait rw' sh scripts/run-qemu.sh

根分区取决于安装布局。首先从默认 Debian 内核确认。自定义内核必须包含所需的 virtio 磁盘、文件系统和控制台驱动程序。设置 OPENCREAM_KERNEL 时需要 OPENCREAM_KERNEL_APPEND。

## 原生 Rust 操作系统（早期开发）

系统默认进入四选一启动菜单：动态系统（Live CreamOS）、安装到磁盘、终端、BIOS 菜单。动态系统进入图形会话；终端进入帧缓冲 shell。原生 Rust 安装器尚未实现，选择安装项只会显示说明且不会修改磁盘。BIOS 菜单项会重启并提示按 Del、F2 或 Esc 进入固件设置。若没有帧缓冲，则回退到串口 shell。

scripts/run-rust-kernel.sh 在 QEMU 中构建并引导独立的 no_std Rust 内核。其交互式帧缓冲桌面遵循提供的 SVG 设计，渲染 MiSans 文本，并使用带有约 28 像素背景模糊的磨砂面板。它接受 PS/2 鼠标、键盘和 COM1 串行输入。独立 ISO 是 UEFI 可引导的；配置 UTM 为 x86_64 UEFI。QEMU 运行器启动单独的 BIOS 映像。点击 dock 或桌面快捷方式打开 Files、Notes、浏览器、Writer、计算器、日历和设置。主屏幕的工具中心打开 7x4 实用程序启动器，灵感来自附带的参考设计。Notes、Writer、Files、设置、磁盘状态、系统信息和网络适配器计数器链接到相应的已实现内核功能；需要不支持驱动程序或服务的工具标记为不可用。快速控件公开 Wi-Fi/Bluetooth UI 切换、焦点模式、亮度和音量；这些控件仅更新预览。计算器支持基本算术，日历允许选择日期。浏览器接受地址进行预览，但不加载网页。

QEMU 运行器默认使用 xHCI，并连接 USB 键盘、鼠标和存储设备（USB MSC）。设置 `OPENCREAM_USB_MODE=usb2` 可测试 EHCI/UHCI 键盘和鼠标（此模式没有数据磁盘）；设置 `OPENCREAM_USB_MODE=virtio` 可恢复旧的 VirtIO 块设备模式（不创建 USB 控制器）。由于已知的卡死问题，xHCI 与 VirtIO 块设备不会同时启用。此运行器不附加 VirtIO 以太网设备；UTM 用户需自行附加。附加 VirtIO 网络设备后，net 可报告适配器 MAC 和帧计数，net probe 向 QEMU 用户网络网关发送 ARP 请求，net receive 轮询以太网帧。这仅验证链路层 I/O：未配置 IP、TCP、DNS 或 HTTP 堆栈。输入 help 查看可用的 shell 命令，包括 open browser|writer|calculator|calendar、note TEXT|show|clear、view 和 mouse。

内核初始化 32 MiB Rust 堆、默认 xHCI 模式下的 USB MSC 支持或 `virtio` 模式下的 VirtIO PCI 块驱动程序，以及有限的 FAT16 根目录文件系统；QEMU 默认使用单独的 128 MiB 数据磁盘。首次启动时格式化空白磁盘。若要让 QEMU 运行器使用其他原始磁盘镜像，请将其放在 `build/CreamOS_Data.img`。Notes 和 Writer 文档持久化为 NOTE.TXT 和 DOCUMENT.TXT。这不是通用 VFS：它支持 FAT16 8.3 根目录文件，不支持嵌套文件夹或长文件名。VirtIO 以太网驱动程序目前提供以太网帧 I/O 和 ARP 探测；未实现 IP、TCP、DNS、HTTP 和真实浏览器加载。不支持安装 .deb 包或运行 Linux 应用程序：ext4/VFS、ELF 进程加载器和 Linux 兼容的系统调用及 ABI 仍属待办。CFS 风格单核调度器现已连接 PIT 定时器抢占与内核上下文切换；`schedtest` 验证两个内核线程，但尚未实现用户态进程调度或 ring 3 抢占。USB 覆盖 xHCI MSC/HID 及 EHCI/UHCI HID 路径；尚未认证 USB4、任意 HID 报告、热插拔或广泛真实硬件兼容性。`userdemo` 仍是固定的 ring 3 `int 0x80` 写入/退出测试，并非通用用户态、ELF 加载器或独立进程地址空间。原生 Rust 内核仍处于早期 OS 原型阶段；更广泛的驱动程序、Linux 应用兼容性和安装程序仍属未来工作。单独的 Debian/XFCE 桌面和安装程序构建路径保持不变。

QEMU xHCI 验证（2026-12-03）：启动进入 shell 并完成 MSC/HID 枚举；`schedtest` 中两个可抢占内核线程各完成 500,000 次计数，`usbtest` 在临时磁盘副本上完成读/写/删除测试。该结果不代表已认证真实硬件兼容性。

### Ring 3 用户态运行时与 2D 动画

内核现提供单任务 ring 3 运行入口，可执行受信任的 raw x86-64 代码映像。`int 0x80` ABI 支持受限 `write`、`exit`、`get_ticks` 和协作式 `yield`；内建 `userdemo` 使用此路径。这还不是文件/ELF 加载器或外部应用 SDK：代码与栈共用内核页表根，用户任务不会被定时器抢占，用户态故障也未隔离。仅应运行受信任且能正常返回的映像。

2D tween 层支持带延迟的标量动画及线性/三次缓动，并在 50 Hz UI 帧上驱动 220 ms EaseOutCubic 窗口缩放开启动画。“减少动态效果”会立即完成正在进行的过渡。渲染仍为软件实现，尚未集成 Skia/GPU 加速。

> 注意：本文档最后更新于 2026 年。
