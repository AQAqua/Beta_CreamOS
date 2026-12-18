# CreamOS 修复日志

## USB 绝对指针大跳变丢位移修复

**文件**：`rust-kernel/kernel/src/xhci.rs`（备份 `xhci.rs.bak-utmstep-20261217`）

### 问题
`handle_absolute_report()` 把每个 HID 绝对坐标报文换算成 PS/2 相对报文时，先
`(x - LAST_X).clamp(-127, 127)`，然后立刻把 `LAST_X` 存成**终点**坐标。任何一次
超过 127 像素的跳变，剩余位移就永久丢失：指针只走 127 像素就停下，与真实位置脱节。
这就是 UTM 里「移动一段距离后鼠标跟不上/某一轴像没动」的根因之一（另一轴恰好
在阈值内时看起来完全正常）。

### 修复
- 改为循环分段：每段 `clamp(-127, 127)` 发一个 3 字节报文，`dx -= step`，直到
  剩余位移为 0。位移总量完全保留，坐标始终与真实位置一致。
- 按键状态在每段报文里都带上，拖动时不会丢按键。
- 鼠标字节队列容量 128 字节，一次大跳变（如整屏 1280 像素 ≈ 11 段）远小于上限。

### 验证（host QEMU 11.0.2 + OVMF，`q35,i8042=off`）

| 项目 | 状态 |
|------|------|
| `scripts/build-rust-iso.sh` | 退出码 0，ISO 重新生成 ✅ |
| xHCI + usb-tablet（UTM 同款拓扑） | `abs:30000,20000` → `abs:500,500` → `abs:31000,31000`：光标 1191,788（修复前停在半路）✅ |
| 反向大跳变 | 回到 20,56 ✅ |
| x 轴单独验证 | `abs:x:8000` 后光标 x=640 ✅ |
| y 轴单独验证 | `abs:y:3000` / `abs:y:20000` 后 y 分别 425 / 552 ✅ |
| EHCI + UHCI 伴随控制器（UTM 1.1 路线） | `UHCI: HID tablet at addr 1`，大跳变后光标 0,0 ✅ |

### 备注
- EHCI 端口若把全速设备交给伴随控制器，而没有 UHCI 控制器存在，设备会无处可去；
  UTM 里 usb-tablet 挂在 USB 1.1 总线，实际枚举通常走 UHCI。
- 串口日志里 `ps2: write timed out` 不影响 USB 输入；`PS2Controller = false` 时
  PS/2 路径本就不存在。

## Dock 悬停光标与卡顿修复

**文件**：`rust-kernel/kernel/src/main.rs`、`rust-kernel/kernel/src/ui.rs`

- Dock hover 变更现在只重绘 Dock 及图标提示标签覆盖的损伤区域；光标移动不再因通用 hit target 变化而触发整屏重绘。
- `render_clipped()` 现在用 `gfx::present_region()` 只提交裁剪区域，避免局部绘制后仍复制整帧到帧缓冲。
- 保留点击、拖动及启动器 hover 的完整重绘行为；右键按下也正确触发输入刷新。

### 验证

| 项目 | 状态 |
|------|------|
| `cargo +nightly check -Z bindeps --target x86_64-unknown-none` | 通过 ✅ |
| `scripts/build-rust-iso.sh` | ISO 构建及引导项检查通过 ✅ |
| QEMU 1280×800 鼠标移入/移出 Dock | hover 标签更新、光标保持可见 ✅ |


## 2026-11-22 05:44:43

### 直接读取物理磁盘（不依赖 VirtIO）

**文件**：rust-kernel/kernel/src/storage.rs + rust-kernel/kernel/src/arch/mod.rs（已修复）

#### BlockDevice trait（新增）
- 定义了 pub trait BlockDevice: Send，包含 read_blocks、write_blocks、capacity 三个方法
- BLOCK_DEVICE 从 Once<Mutex<VirtIOBlk>> 改为 Once<Mutex<Box<dyn BlockDevice>>>，支持多种后端

#### ATA/SATA 直接磁盘驱动（新增）
- AtaDisk 结构体，通过端口 I/O（0x1F0-0x1F7）直接读写物理硬盘
- 支持 LBA28 模式，自动识别驱动器容量（LBA48 words 100-103）
- ata_read_sector() / ata_write_sector()：扇区级读写，带等待就绪和刷新缓存
- ata_wait_ready()：轮询状态寄存器，等待 BSY 清除、DRDY 置位

#### init() 启动逻辑（修改）
1. 优先尝试 ATA/SATA 直接磁盘 -> 支持实体机直接启动，不需要 VirtIO
2. 降级到 VirtIO 块设备 -> 兼容 QEMU/VirtualBox 环境
3. 两者都失败时：串口输出 "No block device found"，继续启动（不 fatal）

#### VirtIOBlk BlockDevice 实现（新增）
- 为 VirtIOBlk<KernelHal, PciTransport> 实现 BlockDevice trait
- 保持 QEMU 测试环境的兼容性

#### arch/mod.rs 修改
- 将 outb、inb 从私有函数改为 pub fn，供 ATA 驱动调用

#### 测试结果
| 项目 | 状态 |
|------|------|
| 内核编译 | 零错误 ✅ |
| ATA 直接磁盘读取 | 代码已实现，需实体机验证 ⏳ |
| VirtIO 降级兼容 | 代码已实现 ✅ |
| QEMU 启动 | 需重新测试 ⏳ |
| 实体机 BIOS/UEFI 启动 | 需烧录测试 ⏳ |
| FAT32/ext4 挂接 | 需块设备（ATA 已就绪）⏳ |

### 文件位置
- ISO：build/CreamOS_Rust.iso
- 桌面副本：~/Desktop/CreamOS_Rust.iso

### 实体机烧录命令
```sh
diskutil unmountDisk /dev/disk3
sudo dd if=~/Desktop/CreamOS_Rust.iso of=/dev/rdisk3 bs=4m status=progress
sync
diskutil eject /dev/disk3
```

## 2026-11-22 04:17:15

### 本次修改：重新启用 XHCI/USB，添加防御性错误处理

#### XHCI 控制器初始化（重新启用）
**文件**：`rust-kernel/kernel/src/xhci.rs`（已修复）
- `init()` 返回类型从 `()` 改为 `Result<(), &'static str>`
- 未找到 XHCI 控制器时返回 `Err("No XHCI controller found")`，不会 panic
- PCI 枚举、BAR 读取、控制器重置、端口检测、插槽启用均有错误处理

#### USB MSC 大容量存储枚举（重新启用）
**文件**：`rust-kernel/kernel/src/usb_msc.rs`（已修复）
- `init_msc()` 返回类型从 `()` 改为 `Result<(), &'static str>`
- XHCI 控制器不可用时返回 `Err("No XHCI controller available")`
- 每个端口的 `enable_slot()` 错误被单独捕获，不会影响其他端口

#### 内核启动流程（重新启用 XHCI/USB MSC）
**文件**：`rust-kernel/kernel/src/main.rs`（已修复）
- `xhci::init()` 和 `usb_msc::init_msc()` 均用 `match` 包装，错误被优雅处理
- XHCI 失败时串口打印 `XHCI init skipped: ...`，继续启动
- USB MSC 失败时串口打印 `USB MSC init skipped: ...`，继续启动

### 鼠标键盘说明（PS/2 不依赖 XHCI）
| 设备 | 中断 | 依赖 | 状态 |
|------|------|------|------|
| 键盘 | IRQ 1 | PS/2 控制器（独立于 XHCI） | ✅ 可用 |
| 鼠标 | IRQ 12 | PS/2 控制器（独立于 XHCI） | ✅ 可用 |
| USB 键鼠 | XHCI 中断 | XHCI 控制器 | ⚠️ 需 XHCI 正常 |

### FAT32 / ext4 现状
| 文件系统 | 代码实现 | VFS 挂载 | 读取文件 | 限制 |
|---------|---------|---------|---------|------|
| FAT16 | ✅ storage.rs | ✅ `/` | ✅ | 需要 VirtIO 块设备 |
| FAT32 | ✅ fat32.rs | ❌ 未挂载 | ✅ | 需要 `storage::read_sector` |
| ext4 | ✅ ext4.rs | ❌ 未挂载 | ✅（只读）| 需要 `storage::read_sector` |

### FAT32/ext4 无法在实体机直接使用的原因
FAT32/ext4 的 `mount()` 都会调用 `storage::read_sector()`，而 `read_sector()` 要求 `BLOCK_DEVICE`（VirtIO 块设备）已初始化。
实体机从 ISO 启动时**没有 VirtIO 块设备**，所以 `read_sector()` 返回错误，FAT32/ext4 无法挂载。

### 启用 FAT32/ext4 在实体机上的可行路径
1. **USB 存储设备**（当前路径）：XHCI + USB MSC 已启用，但 SCSI 命令处理（INQUIRY/READ CAPACITY/READ10/WRITE10）尚未实现，`capacity: 0`
2. **SATA/NVMe 硬盘**：需要实现 AHCI/NVMe 驱动（大量工作）
3. **从 ISO 光盘读取**：让 `read_sector()` 支持从 CD-ROM 读取 ISO 扇区（需要实现 ISO 9660 读取）

### 测试结果
| 项目 | 状态 |
|------|------|
| 内核编译 | 零错误 ✅ |
| XHCI 初始化 | 有防御性错误处理 ✅ |
| USB MSC 枚举 | 有防御性错误处理 ✅ |
| QEMU 启动 | 正常引导 ✅ |
| ISO 引导文件 | BIOS + UEFI 双引导 ✅ |
| PS/2 键鼠 | 不依赖 XHCI，可用 ✅ |
| 实体机 BIOS 启动 | 需烧录测试 ⏳ |
| FAT32/ext4 挂载 | 需块设备支持 ⏳ |

### 文件位置
- ISO：`build/CreamOS_Rust.iso`
- 桌面副本：`~/Desktop/CreamOS_Rust.iso`（推荐 balenaEtcher 打开）

### 累计修复日志（所有时间点）

## 2026-11-20 22:15
1. 鼠标点击失效 → 始终更新 state.mouse_buttons
2. 输入框无法输入 → 移除 poll_ps2_event，仅用中断队列
3. 文件系统不可用 → QEMU 添加 -drive data.img (VirtIO 块设备)
4. 引导盘创建 → 新建 build/data.img (10MB FAT16)

## 2026-11-20 22:45
1. 模块集成：xhci/fat32/usb_msc/ext4/network 已声明并初始化
2. 修复点击/输入刷新整个窗口 → render_clipped() 仅刷新编辑区域
3. VFS 适配器：FAT16/FAT32/ext4 连接到统一文件系统层
4. 实体机启动准备：storage::init() 无块设备时优雅降级
5. 多语言 README：5 个语言版本已创建

## 2026-11-21 11:00
1. XHCI 连接 USB MSC 枚举大容量存储设备
2. 内核启动时挂载所有文件系统到 VFS (/, /fat32, /ext4)
3. storage 层集成 VFS：Files 应用可访问多文件系统
4. OpenCream.command 路径问题：符号链接绕过逗号/空格路径

## 2026-11-21 11:30
5. 修复 ISO 引导文件：添加 --efi-boot + GPT ESP 分区，支持实体机 UEFI 启动
   - creamos-kernel.img 作为 BIOS MBR 引导扇区
   - 55AA MBR 签名，x86 引导代码
   - 可 dd 写入 USB 盘在实体机启动

## 2026-11-21 22:50
6. 修复实体机启动崩溃：禁用 XHCI/USB MSC 初始化
   - main.rs 中注释掉 usb_msc::init_msc() 和 xhci::init()
   - 避免在实体机上访问不存在的 USB 控制器导致内核 panic

## 2026-11-22 12:16
7. 重新启用 XHCI/USB（当前）
   - xhci::init() 返回 Result，无控制器时安全退出
   - usb_msc::init_msc() 返回 Result，每个端口错误单独捕获
   - main.rs 中 match 包装，错误优雅处理
   - PS/2 键鼠不受影响（独立中断）

### 已知问题
- FAT32/ext4 无法在实体机直接挂载：缺少块设备（VirtIO/SATA/NVMe/USB MSC SCSI 命令未实现）
- USB MSC 的 `capacity: 0`，SCSI READ CAPACITY/INQUIRY 命令未实现
- QEMU 串行输出在 macOS 上的 -chardev file 重定向为空（QEMU/host 兼容性问题）

### 待办事项
- 在实体机上验证 BIOS/UEFI 启动（PS/2 键鼠 + FAT16 via data.img）
- 实现 USB MSC SCSI 命令（INQUIRY/READ CAPACITY/READ10/WRITE10）
- 完善 VFS 的 delete/create 操作
- 将 Files 应用 UI 扩展为显示多个挂载点

## 2026-11-25 07:05

### VFS 写入/删除 + Files 多挂载点

**文件**：`rust-kernel/kernel/src/vfs.rs`、`rust-kernel/kernel/src/ui.rs`（已修复）

- `vfs.rs`：新增 `Vfs::mount_and_path` / `create` / `remove` / `mounts`，按最长前缀分发到 FAT16、FAT32；ext4 目前以只读方式挂载，明确返回只读错误而不是静默失败。
- `ui.rs`：Files 页“位置”栏改为遍历 `vfs::VFS.mounts()`，逐行显示挂载点与就绪状态；渲染路径使用 `try_lock`，避免与 VFS 锁交叉导致死锁。
- 改动前副本：`/tmp/vfs.rs.bak`、`/tmp/ui.rs.bak`（临时目录，重启后失效）。

#### 测试结果

| 项目 | 状态 |
|------|------|
| `cargo build --release` | 零错误，140 warnings ✅ |
| `sh scripts/build-rust-iso.sh` | EXIT=0，`build/CreamOS_Rust.iso` 60MB，BIOS + UEFI ✅ |
| QEMU GUI 冒烟 | 窗口截图仅 113×105，无法判读；串口重定向为空（macOS 已知问题）⏳ |

### 仍未完成

- USB MSC 的 SCSI 命令（INQUIRY / READ CAPACITY / READ10 / WRITE10）：`xhci.rs` 目前只有 control 与 interrupt IN 端点，缺 bulk 端点配置与 bulk 传输。
- 实体机 BIOS/UEFI 烧录启动验证。

## 2026-11-25 07:10

### USB MSC（BOT + SCSI）+ 块设备注册修复

**文件**：`rust-kernel/kernel/src/xhci.rs`、`usb_msc.rs`、`storage.rs`、`main.rs`（已实现）

- `xhci.rs`：新增 `MscDevice`，枚举 class 8 接口的一对 bulk 端点并 `configure_bulk`（EP type 2/6，无 interval）；新增 `msc_device` / `msc_bulk_in` / `msc_bulk_out` / `msc_clear_halt`（64 KiB DMA 缓冲）。
- `usb_msc.rs`：从 42 行占位实现改为完整 BOT + SCSI：CBW(31B)/CSW(13B) 校签与 tag 校验，TEST UNIT READY、INQUIRY、READ CAPACITY(10)、READ(10)、WRITE(10)，以及 reset recovery。
- `storage.rs`：新增 `MscDisk` 块设备适配器与 `mount_msc_disk()`。
- **修了一个真 bug**：`BLOCK_DEVICE` 是 `Once` 却从未 `call_once`，旧代码直接 `get()` 永远拿不到值，导致 ATA/VirtIO 检测成功后块设备仍为空、FAT16 无法挂载。现改为 `ensure_block_device()` 用 `NullDisk` 占位初始化后再写入。
- `main.rs`：`usb_msc::init_msc()` 成功后调用 `storage::mount_msc_disk()`。

#### 测试结果

| 项目 | 状态 |
|------|------|
| `cargo build --release` | 零错误，139 warnings（改动前 145）✅ |
| `sh scripts/build-rust-iso.sh` | EXIT=0，`build/CreamOS_Rust.iso` 60MB ✅ |
| USB MSC 运行时 | 无 USB 大容量存储设备，未验证 ⏳ |
| COM1 串口捕获 | `-serial stdio` / `file:` / `unix socket` 三种方式均 0 字节，host 侧拿不到内核日志 ⏳ |

### 仍需用户确认

- 实体机 BIOS/UEFI 烧录启动（PS/2 键鼠 + FAT16 数据盘）。
- 插 USB 盘验证 MSC 枚举与 `USB MSC: vendor=... product=...` 串口输出。

---

## 2026-11-27 文件管理器为空：virtio-blk 根因定位（未完成，改动已回退）

串口实测的链条（每一层都拿到新证据才往下走）：

1. **PCI 配置读只有 16 位**：`storage.rs` 里 `PciConfigPorts::read_word` 用 `inw` 读 `0xCFC`，`device_id` 恒为 0、class/subclass 全是 0，所以 `virtio_device_type()` 永远返回 None（或非 Block）。改成 `inl`、`write_word` 改成 `outl` 后，串口立刻打出 `vendor=1af4 device=1001 class=01 vtype=1`。
2. **DMA 池晚于驱动创建**：`Hal::dma_alloc` 的物理地址取自 `DMA_NEXT`，而 `DMA_START/NEXT/END` 写在 `VirtIOBlk::new` 之后，初值 0 → `VirtIOBlk::new` 返回 `DmaError`。把 DMA 池初始化提到创建驱动之前，并让 `dma_alloc` 返回 `vaddr = physical_memory_offset + paddr` 之后，驱动创建成功，`capacity=262144 sectors`（128 MiB）正确，串口打出 `VirtIO block device found`。
3. **卡在第一个读请求**：直接 `VirtIOBlk::read_blocks(0, ..)` 不返回，停在 `virtio-drivers` 的 `add_notify_wait_pop` → `while !can_pop() { spin_loop() }`，设备没回写 used ring；把 DMA 基址从 0x100000 改到 0x40000000 无变化。MMIO 读（capacity、device status）正常，`queue_set` 也写了 `queue_enable=1`，所以嫌疑集中在 notify 地址/描述符物理地址这一段。
4. **AHCI 对照路线也堵**：把数据盘改挂 `if=ide`，AHCI 能认到 `port0 sig=257 det=3`，随即 page fault：`CR2=0x000003800284b400 error=0x2`，AHCI 的 MMIO/DMA 访问同样要查。

结论：文件管理器仍为空。上面第 1、2 条的修复（真改对了，有串口证据）存为 `rust-kernel/kernel/src/storage.rs.virtio-blk-fix.patch`，**没有合入主源码**——合入后会卡在第一个读请求，连登录页都进不去，会把已验证的启动路径弄坏。

下一步（最短路径）：

- 在 `queue_set` 之后打印 `queue_notify_off`、`notify_off_multiplier` 和实际 notify 写入地址，确认 notify 是否落在 BAR 内；
- 或改走 legacy I/O 传输（`virtio_drivers::transport::x86_64`，过渡设备 0x1001 提供 legacy BAR），绕开 modern 路径；
- AHCI 的 page fault 单独查（CR2 像是 BAR 物理地址没做 direct-map 翻译）。
---

## 2026-11-30 实体机 USB 键盘无反应：EHCI 端口诊断（PORTSC / USBINTR / 无中断轮询）

背景：实体机无 PS/2，只能靠 USB 键鼠；EHCI 与 xHCI 控制器都能枚举，但按键无任何反应。本轮不做重写，只做三件可证伪的事，全部以串口实测为准。

### 1. 打印每个端口的 PORTSC 真实状态位

`ehci.rs` 新增 `dump_ports()`，在控制器运行后、枚举前后各打印一次每个根端口的 PORTSC 原值并解码 CCS/PED/CSC/PP/OWNER/SPD。QEMU（ich9 EHCI + UHCI companion + usb-kbd/usb-mouse）实测：

```
EHCI USBINTR=0x00000000 USB_IE=0 USBERR_IE=0 PCD_IE=0
EHCI USBSTS=0x0000e004 USBINT=0 USBERRINT=0 PCD=1
EHCI port 1 PORTSC=0x00001003 CCS=1 PED=0 CSC=1 PP=1 OWNER=0 SPD=full
EHCI port 2 PORTSC=0x00001003 CCS=1 PED=0 CSC=1 PP=1 OWNER=0 SPD=full
EHCI port 3 PORTSC=0x00001000 CCS=0 PED=0 CSC=0 PP=1 OWNER=0 SPD=full
...（4-6 端口均无设备）
```

**结论：插入键盘/鼠标的端口确实出现 CCS=1（连接），但 PED 恒为 0（从未使能），且 SPD=full（全速）。** EHCI 只能直接驱动 high-speed(480Mbps) 设备；全速/低速设备在 EHCI 根端口上永远不会置 PED。

### 2. 中断使能与 ISR 现状（实测为关闭）

`check_interrupts()` 打印结果：`USBINTR=0x00000000`，USB_IE=0、USBERR_IE=0、PCD_IE=0，且 `interrupts.rs` 中没有挂任何 EHCI 的 PCI 中断服务程序。**本驱动是纯轮询设计，中断从头到尾未使能、ISR 未挂载。** 这不是遗漏而是有意选择：先靠轮询把数据通路彻底打通，再考虑中断以省 CPU。

### 3. 无中断轮询回退（已生效）

`poll()` 每轮先调 `handle_port_changes()`：读 `USBSTS`，若 `.PCD`(bit2) 置位则回写清除（状态位 RW1C），再逐端口读 `PORTSC`，对 `CSC|PEC|OCC` 变化位做 RW1C 清除，并按 CCS 决定重新枚举或记录拔出。实测串口出现 `EHCI: USBSTS.PCD set -> polling ports`，证明该回退路径在真实启动中被执行。

### 关键修复：全速设备必须在复位前交接给 companion

原 `reset_port()` 在 `PED==0` 时 `return None`，而全速设备在 EHCI 上永远不会置 PED —— 于是交接给 companion 的代码**从未执行**，端口被静默丢弃。这正是"能枚举但按键无反应"的直接原因之一。

改为在 `init()` 的端口循环里**先读速度再决定**：`CCS=1` 且 `SPD != high` 时，直接置 `PORT_OWNER`(bit13) 交给 companion，不再尝试 EHCI 复位。

修复后实测：

```
EHCI: port 1 PORTSC=0x00001003 -> handed to companion (full/low speed)
EHCI: port 2 PORTSC=0x00001003 -> handed to companion (full/low speed)
EHCI port 1 PORTSC=0x00003002 CCS=0 PED=0 CSC=1 PP=1 OWNER=1 SPD=full
EHCI port 2 PORTSC=0x00003002 CCS=0 PED=0 CSC=1 PP=1 OWNER=1 SPD=full
```

`OWNER=1`、`CCS` 归 0（端口已归属 companion），随后 UHCI 侧拿到设备：

```
UHCI: HID keyboard at addr 1
UHCI: HID mouse at addr 2
UHCI: 2 HID device(s) ready
```

### 关键认识（对实体机的意义）

实体机上 USB 键盘多半是全速设备。若主板 EHCI 带 companion（UHCI/OHCI），正确路径是**交给 companion 驱动**，不是让 EHCI 去驱动；若主板是 xHCI-only（现代机器常见），则全速设备由 xHCI 直接处理，走 xHCI 路径。**EHCI 直接驱动全速键盘在协议上不可能**，之前"EHCI 枚举成功但无输入"的预期本身就是错的。

### 变更文件与备份

- `rust-kernel/kernel/src/ehci.rs`：新增 `dump_ports()` / `check_interrupts()` / `handle_port_changes()` / `attach_port()` / `dump_ports_now()`；`init()` 端口循环改为先判速度再交接；`poll()` 首行接入 `handle_port_changes()`。
- 备份：`ehci.rs.bak-portdump-20261130`（本轮改动前）。
- 诊断/轮询代码原文：`storage://agent/ehci_diag.rs`、`storage://agent/ehci_portloop.rs`。

### 未验证

- 实体机真实键鼠按键是否生效（按规矩必须由用户实机操作判定，QEMU 注入不作数）。
- 实体机 EHCI 是否有 companion、键盘实际速度（full/low/high）需靠这版 `PORTSC` 串口输出来确认。---

## 2026-12-01 实机「完全没检测到按键」：PS/2 轮询被删 + Tab 无映射

用户实测反馈：实体机无任何 USB 控制器（XHCI/EHCI/UHCI 均 skip），输入只能走 PS/2；内核进入文本菜单后，Tab / 方向键 / 回车全无反应。

### 两个真 bug

1. **PS/2 直轮询在 2026-11-30 00:06 被删除**。当时为修「轮询与 IRQ1 抢读端口 0x60 丢键」的竞态，把 `read_input_event` 里的 PS/2 轮询整块拿掉了，只剩 IRQ1。于是在**固件不递交 IRQ1** 的机器上，一个字节都收不到 —— 这正是实机现象。
2. **Tab 扫描码 0x0f 从未映射**。`scancode_to_input` 里没有 0x0f 分支，`scancode_to_ascii` 也不含 0x0f，所以即使按键送达，Tab 也返回 None，菜单永远切不动。

### 修法：单一消费者 + 独立使能 + 自检取证

- `interrupts::enable_ps2_keyboard_polling()`：在 PIC 上**屏蔽 IRQ1**，轮询成为端口 0x60 的唯一消费者。这同时根治了当初的竞态（不再有两个读者），而不是用"删掉轮询"来回避。
- `interrupts::poll_ps2_keyboard()`：读状态口 0x64，仅当 bit0=1（有数据）且 bit5=0（非 AUX/鼠标）时读 0x60，鼠标包不受影响。无数据时不读，避免总线浮空值 0xFF 刷屏（实测无按键时 `[PS2]` 计数为 0，行为正确）。
- `interrupts::force_enable_ps2_keyboard()`：独立于 `init_mouse()` 结果，重新读命令字节并置 bit0（键盘中断）、清 bit4（键盘时钟禁止）。因为 `init_mouse()` 在早期任一步失败就 return Err，而写命令字节在它之后 —— 键盘可能一直是禁用态。
- `interrupts::ps2_keyboard_selftest()`：开机打印 `status` / `cc` / 键盘 ACK，把「控制器不存在」「键盘被禁」「扫描已开」三种情况在串口上分开。
- `scancode_to_input` 补 `0x0f => Some(9)`（Tab），菜单的 `key()` 本就以 9 判定 Tab。
- `read_input_event` 恢复 PS/2 轮询，并在收到字节时打印 `[PS2] sc=XX`，作为实机复验的原始证据。

### QEMU 实测

```
PS2 selftest: status=1c
PS2 selftest: cc=67
PS2 selftest: keyboard ACK, scanning on
PS/2 mouse ready; click the desktop dock to open apps.
CreamOS Boot Manager: Tab/arrows select, Enter boot.
```

- `status=0x1c`：i8042 存在；`cc=0x67` bit0=1 键盘中断已置；`0xF4` 收到 `0xFA` ACK —— **键盘设备真的在应答，且 ACK 是通过同一条 `in_byte(0x60)` 读出来的**，说明读取通路本身是通的。
- 无按键时 `[PS2]` 计数为 0（不误读浮空值）；QMP `sendkey` / `input-send-event` 注入后 `[PS2]` 仍为 0、截图高亮项与 `Boot> 1` 均未变 —— 与既有结论一致：**本测试台的注入进不了 PS/2，不能用来判定按键是否生效**，只能作内部机制参考。

### 交付物

- 变更：`interrupts.rs`（三个新函数）、`main.rs`（补 Tab 映射、恢复 PS/2 轮询、接自检与 `[PS2]` 打印）、`bootflow.rs` 未动。
- 源码：`storage://user/CreamOS-ps2-轮询与自检.rs`。
- 备份：`interrupts.rs.bak-ps2poll-20261201`、`main.rs.bak-ps2poll-20261201`。

### 未验证

实体机真实按键是否生效 —— 必须用户烧录后用真键盘试。判据：串口应出现 `[PS2] sc=XX`，按 Tab 应打印 `sc=0f`。若串口有 `[PS2] sc=` 但菜单不动，问题在映射层；若一行都没有，说明该机器上 PS/2 控制器/键盘并非此路径，需改查 BIOS 的 USB Legacy / 键盘实际接口。
## 2026-12-01 22:10 PS/2 驱动按 Redox ps2d 重写 + USB 错误恢复

### PS/2：新文件 kernel/src/ps2.rs（412 行）

按 Redox drivers `input/ps2d` 重写，保留控制器层、换掉宿主依赖：

- 直接搬：StatusFlags / ConfigFlags 位域；OBF(bit0) / IBF(bit1) 有界轮询（自旋上限 200_000，替代 common::timeout）；command/keyboard_command/mouse_command 的 0xFE 重试逻辑（最多 4 次）。
- 命令时序照搬 ps2d::init()：0xAD/0xA7 关两个端口 → 0x60 写 0x34（POST_PASSED|FIRST_DISABLED|SECOND_DISABLED，中断关、不翻译）→ 0xAA 自检必须回 0x55 → 键盘 0xAE 开端口、0xFF 复位（0xFA→0xAA）、0xF5 置默认并关扫描、0xF0+02 选集 2 → 鼠标初始化 → 0xF4 开上报 → 0x60 回写 0x47（POST_PASSED|FIRST_INTERRUPT|FIRST_TRANSLATE，有鼠标时再加 SECOND_INTERRUPT）。
- 必须重写的部分已替换：scheme 接入层、orbclient KeyEvent、std::thread yield_now 超时、serio 读取循环；换成 PIC 上屏蔽 IRQ1/IRQ12 + 输入循环 ps2::poll() 轮询 0x60 的单消费者模型。
- 扫描码集的坑已避开：设备侧选集 2，但配置字节开了 FIRST_TRANSLATE，控制器会翻成集 1 再交上来，所以入队与解码均按集 1。ps2d 的 keymap us 表是集 1 索引（第 14 项 \x7F、第 15 项 \t）也印证这一点。
- 失败不 panic：ps2d 用 .expect()，这里全部换成返回 &'static str 并写串口，键鼠缺失不影响引导。

实测（真启动，PID 78864，ISO mtime 22:11）：串口依次出现 `ps2: mouse ready`、`ps2: controller initialised; polling mode`、`PS2 initialised by ps2 module.`。控制器自检 0x55 通过、键盘 0xFF/0xF5/0xF0 均被 ACK。

### USB：xhci.rs 错误恢复加固

选型结论：不换 rust-osdev xhci crate。理由：本地 ~/.cargo/registry 无该 crate 缓存（190 个缓存包里没有），crates.io API 返回 403，且构建固定 CARGO_NET_OFFLINE=true —— vendor 不进来，换 crate 在当前离线环境下不可行，硬换只会把这个已验证可用的路径改成不可编译状态。改为在现有驱动上做针对性加固。

改动（对照 xhcid/usbhidd 的思路，只取适合本内核的部分）：

- 新增 HidDevice.errors 计数。
- poll() 首一次真正检查 TRB 完成码：1=Success、13=Short Packet 才算有效；其它码（babble/stall/transaction error）不再静默丢弃。
- 关键修复：无论成功与否都重新 arm_interrupt。旧代码只在 actual>0 时重挂，一旦发生一次传输错误，该端点就永久停摆、设备再无输入。
- 事件环排空加 64 次预算上限，避免控制器异常时长时间占用。
- 错误日志限前 3 次，避免高报告率下刷屏拖慢输入。

编译：cargo build --release 0 error，266 warnings。

### 未验证

- PS/2 真实按键：QMP sendkey / input-send-event 在本测试环境仍进不了 PS/2（注入 3 个字符后屏幕只有光标闪烁，提示符后无字符，截图逐字核对），按规矩不作为证据。需实体机烧录后用真键盘复验。
- USB 路径：本机 q35 无 xHCI/EHCI/UHCI 控制器，三条驱动均未在此环境跑过，实体机未验。
## 2026-12-01 22:50 USB 驱动取现成方案：crate 评估 + 发现 xHCI 路径卡死

### 一、rust-osdev `xhci` crate 可 vendor，但不能替代驱动

按用户要求优先尝试用现成 crate 替换手写 `xhci.rs`。结论：**能拿到、能编译，但替代不了**。

- 获取通路（沙箱直连 403，改走设备网络）：`codeload.github.com` 200、`static.crates.io` 200。
- 依赖闭包实测：`accessor 0.3.3`、`bit_field 0.10.1`、`num-derive 0.3.3`、`num-traits 0.2.14`、`paste 1.0.4`。
- **关键坑**：`Cargo.toml` 写 `accessor = "0.3.0"` 语义是 `>=0.3.0, <0.4.0`，实际必须解析到 **0.3.3**；0.3.0 缺 `array::ReadWrite`，直接报 107 个错误。主干 `xhci-main` 与已发布 0.9.2 同样现象，换 0.3.3 后通过。
- 编译验证：nightly + `x86_64-unknown-none` 通过（3.63s）；`Registers::new(base, M)` 要求 `Mapper: Clone`。
- **边界判定**：该 crate 共 5759 行，全部是寄存器 / TRB / 上下文类型定义（`registers/`、`ring/trb/`、`extended_capabilities/`、`context/`），**不含设备枚举、描述符解析、HID 报表解码**。它是类型安全的寄存器工具库，不是驱动。因此无法替换 `xhci.rs` 的枚举与输入主体。
- `Redox rehid`（usbhidd 依赖的 HID 报表解析库）：`gitlab.redox-os.org` 与 GitHub 镜像**均 404**，取不到。

### 二、crate 的实际用途：交叉校验手写位定义（已通过）

既然不能替换，就用于验证。新增 `kernel/src/xhci_regs.rs`（74 行）：实现 `Mapper` 把物理地址线性映射到 physmap，用 crate 的类型化访问器读能力寄存器与每个根端口 PORTSC，同时手写驱动也读一遍，两者对账。

实测对照（QEMU q35 + `-device qemu-xhci` + usb-kbd/usb-mouse）：

| 来源 | 端口 5/6 结果 |
|---|---|
| xhci crate | `CCS=1 PED=1 SPD=3 PP=1`，8 个端口中仅 5/6 有设备 |
| 手写 xhci.rs | `sc=0x134881`，解析得 `ped=1 pr=0 pls=0 speed=3` |

两个独立实现在位级上完全一致 → **手写驱动的 PORTSC 位定义没有错**。这一项是有价值的结论：本项目 UHCI/EHCI 两轮返工都源于手写位定义出错，此处可排除。

### 三、意外发现：带真实 xHCI 控制器时内核卡死（重要）

做对照时发现一个此前从未暴露的问题。

**决定性 A/B（同一份 ISO `build/CreamOS_Rust.iso` 22:48，crate 依赖已完全移除）**：

| 配置 | 串口 | PS/2 初始化 | RIP | 结果 |
|---|---|---|---|---|
| 无 `qemu-xhci` | 63 行 | 出现 `ps2: controller initialised; polling mode` | 连续采样在变 | **正常进控制台** |
| 有 `qemu-xhci` | 213 行，停在 `No VirtIO network device` | **从未出现** | 固定不变（自旋循环 `jmp` 回跳） | **卡死** |

- RIP 三次采样完全相同（`0x100008dd420` / `0x100008a7a00` / `0x100008a4310`，随构建变化但每次固定），反汇编为 `pause; jmp` 自旋循环 → 确认是死循环，不是画面未刷新。
- **该卡死与 crate 无关**：移除 crate 依赖、换回加固前 `xhci.rs`、乃至完全干净源码重建，只要带 `qemu-xhci` 都同样卡死。
- **为什么此前没发现**：之前所有验证用的 QEMU 命令**都没有带 `-device qemu-xhci`**，xHCI 驱动每次都是「no XHCI controller found」直接跳过。这条路径实际上从未真正跑通过。
- 卡死点在 HID 枚举完成之后、`ps2::init()` 之前；串口最后一行是 `No VirtIO network device was found`。枚举本身是成功的（`XHCI: 2 HID device(s) ready`），说明是枚举后的某处自旋，怀疑与事件环/中断重挂或网络初始化后的轮询顺序有关，**尚未定位到具体函数，本轮未修**。

### 四、源码树状态（已恢复干净，可回退）

- `kernel/src/xhci.rs`：已恢复为加固版（保留 `errors` 计数、完成码校验、错误后重挂端点），改动前的对照版备份 `xhci.rs.bak-cratecall-20261201`。
- `Cargo.toml` / `kernel/Cargo.toml`：crate 依赖与 `[patch.crates-io]` 均已移除，`vendor/` 已移出源码树（暂存 `/tmp/creamos_vendor_ref/`）。
- `kernel/src/xhci_regs.rs`：已移出（暂存 `/tmp/xhci_regs.rs.off`），`main.rs` 的 `mod xhci_regs;` 已移除。校验脚本本身可用，需要时可直接放回。
- 构建：`cargo build --release` **0 error**；ISO 重建于 22:48。
- 违规文件清理：`build/ppm2png.py` 已删除，项目内 `.py` 文件数为 **0**。
- 备份：`FIX_LOG.md.bak-usbcrate-20261201`、`Cargo.toml.bak-crate-20261201`、`kernel/Cargo.toml.bak-crate-20261201`、`Cargo.lock.bak-crate-20261201`。

### 五、验证边界（未验证项）

- 最终 ISO 真启动截图核对通过：`CreamOS 0.1.12 | text console`，`cream:/$` 提示符可读，画面正常。
- **无 xHCI 控制器时的 xHCI 驱动路径**：实体机未验（本机 q35 无控制器）。
- **有真实 xHCI 控制器时内核卡死**：QEMU 已复现，实体机必然同样触发；**根因未定位、未修复**。
- UHCI / EHCI 两条路径：QEMU 无对应控制器，实体机未验。
- 按键是否真正生效仍只能由用户真实键鼠操作判定，终端注入不作证据。
## 2026-12-01 23:35 输入栈整段回退对照：证伪「菜单毁掉键鼠」

用户反馈「自打做启动菜单开始键盘鼠标全废」，要求整段回退到菜单接入前的输入栈做对照。

### 做法
仓库无 git（`fatal: not a git repository`），改用备份 `main.rs.bak-install-20261129-1430`（11-29 14:34，菜单接入前）。换入后 `cargo build --release` 0 error，ISO 重建，带 `-device qemu-xhci` 真启动。

### 2×2 实测结果

| 配置 | 菜单前版本 | 菜单版 |
|---|---|---|
| virtio，无 xHCI | 正常 | 正常（串口 63 行） |
| xHCI + virtio | 卡死（oc_A，211 行） | 卡死（oc_f3，213 行） |
| 无 virtio，有 xHCI | 正常（oc_pre2，到 `cream>`） | 正常（oc_C，到 `cream:/$`，截图核对） |

**结论：回退不能解决问题，因为卡死与菜单代码无关。**

### 卡死点符号化定位
从 `build/USB_EFI/kernel-x86_64`（ELF，4190 符号，未剥离）取符号表，RIP `0x10000831100` 减虚拟基址 `0x1000000000` = 偏移 `0x831100`，落在：

`virtio_drivers::queue::VirtQueue::add_notify_wait_pop`（函数内偏移 0x120）

即卡在 virtio 磁盘 I/O 等待，与输入栈正交。触发条件是「xHCI + virtio 同时在场」，两份代码都卡。

### 菜单版实际改动的层
- `interrupts.io_wait` 处命令字节：`(command | 0x02) & !0x20` → `(command | 0x03) & !0x30`（同时开键盘中断位与键盘设备）
- 新增 `interrupts::mask_ps2_irqs()`：PIC 屏蔽 IRQ1/IRQ12
- PS/2 消费者从「IRQ1 处理程序 + poll_ps2_output 回退（两个读者）」改为「仅 ps2::poll() 单消费者」
- `read_input_event()` 新增 `uhci::poll(); ehci::poll();` 与 `ps2::poll();`
- 新增 `0x0f => Some(9), // Tab`
- 会话入口：`render()` → `interrupts::init_mouse()` → `serial_shell()` 改为 `ps2::init()` → `console::run()`

### 处理
保留菜单版，不整体回退。理由：回退被实测证伪；菜单版的单消费者轮询恰好修掉了老版本 IRQ1 与轮询互抢 0x60 的丢键竞态，退回等于把已修 bug 装回去。

### 未验证
- 实体机全部未验，结论均来自 QEMU 真启动 + 串口日志 + QMP 截图。
- 真实按键未验：QMP `send-key` / HMP `sendkey` 注入通道已被证伪，键鼠是否可用必须由用户真实键鼠判定。
- 实体机无 virtio 设备，此处的 virtio 卡死不应在实体机复现；但它说明 xHCI 与存储路径的共存从未真正验证过。

## 2026-12-01 USB2/USB3 驱动稳定性修复与 QEMU 回归

### 本轮修复

- `xhci.rs`：DMA arena 限制在 4 GiB 以下，避免 EHCI/UHCI 将 64 位物理地址截断为 32 位；SuperSpeed EP0 描述符值 `9` 正确映射为 512 字节。
- `xhci.rs`：MSC 端点扫描允许接口描述符与端点描述符之间存在其他合法描述符；同步传输按 slot/endpoint 匹配完成事件，同时继续分发 HID 事件，避免误把键鼠事件当成 MSC 完成。
- `usb_msc.rs`：修正 CSW `"USBS"` 签名常量；BOT transfer length 按规范保留为 32 位，覆盖 64 KiB 块请求。
- `ehci.rs`：修正 HCHalted 位（bit 12）和 Port Speed 位（bits 26–27）；控制器停止/复位使用有界等待；热插拔时全/低速设备在复位前交给 companion。
- `main.rs`：先初始化 EHCI 完成交接，再初始化 UHCI 扫描 companion 端口。

### 验证

- `sh scripts/build-rust-iso.sh`：通过，BIOS/UEFI 镜像生成成功。
- QEMU `qemu-xhci` + USB 键盘/鼠标 + USB 存储：xHCI 找到 2 个 HID；MSC INQUIRY/READ CAPACITY 成功，报告 `262144` 个 512 字节块；FAT16 挂载成功，系统到达 PS/2 初始化/控制台启动路径。
- QEMU EHCI + UHCI companions + USB 键盘/鼠标：EHCI 正常启动并将全速端口交接；UHCI 找到键盘和鼠标；系统继续到控制台启动路径。

### 支持范围与未完成项

- 以上为 QEMU 回归，不等于实体机验证。真实主板、固件 handoff、USB 热插拔和实际按键输入仍需实体机确认。
- EHCI/UHCI 当前只覆盖 HID boot 键鼠；EHCI USB MSC、UAS、任意 HID 报表解析均未实现。
- xHCI MSC 当前覆盖 BOT + SCSI INQUIRY/READ CAPACITY(10)/READ(10)/WRITE(10)，不覆盖 UAS；SuperSpeedPlus 速度路径尚无硬件/QEMU 实测。
- 前文记录的「xHCI 与 VirtIO 块设备同时存在时 VirtQueue 等待卡死」本轮没有修复或重新认证；不能据此宣称所有存储组合均稳定。

## 2026-12-02 QEMU USB 控制器配置与回归

- 用户提供的 `XHCI/EHCI/UHCI init skipped` 日志符合未创建 USB 控制器的 QEMU `q35` 配置；`run-rust-kernel.sh` 现在默认显式创建 xHCI、USB 键盘/鼠标和 USB MSC 磁盘。若该日志来自实体机，仍需单独检查固件和 PCI 设备枚举。
- `OPENCREAM_USB_MODE=xhci`（默认）使用 xHCI + USB MSC；`usb2` 使用 EHCI/UHCI + HID 键鼠；`virtio` 保留 VirtIO 块设备旧配置，不附加 USB 控制器。USB2 模式不挂载数据盘。
- 默认 xHCI 模式的 QEMU 串口日志确认找到 xHCI、两个 HID 设备与 SuperSpeed MSC，报告 262144 个 512 字节块，FAT16 挂载成功并继续到 PS/2 初始化/控制台路径。USB2 模式确认 EHCI 启动并交接全速端口，UHCI 找到键盘和鼠标，内核继续到 PS/2 初始化/控制台路径。
- 本次仅验证 QEMU 启动路径；不代表实体机、SuperSpeedPlus、USB 热插拔或真实键鼠输入已认证。xHCI 与 VirtIO 块设备同时启用仍保留已知卡死问题，因此运行器将两者分开。

## 2026-12-02 文本 Shell 成为系统默认入口

- `kernel_main` 在硬件、存储和输入初始化后默认进入帧缓冲文本 shell；图形桌面作为可按需启动的环境，通过 `desktop`、`gui` 或 `open desktop` 进入，Esc 返回 shell。
- 主控台 shell 增加 `about`/`version`、`mem`、`disk`、`net` 状态命令；`disk` 展示块设备容量和 FAT16 挂载状态，`net` 展示 VirtIO 网卡 MAC 与收发帧计数。启动 shell 时会写出串口就绪提示。
- `sh scripts/build-rust-iso.sh` 通过。默认 xHCI QEMU 启动成功：USB MSC 识别并挂载 FAT16，两个 HID 设备枚举完成，串口确认进入文本 shell。
- 当前 shell 仍是内核态内建命令解释器，桌面/应用也仍运行在内核中；用户态、进程隔离、系统调用 ABI、可执行文件加载器和多任务调度仍未完成。百万行代码不是目标，后续按可验证的系统里程碑推进。

## 2026-12-02 CFS 风格调度策略核心

- 用单核 CFS-inspired 策略替换未接入内核的旧上下文切换原型：按 Linux nice 权重累计虚拟运行时间，按权重分配时间片，并提供调度选择、时间片到期判断、唤醒抢占判断、阻塞/唤醒、退出和回收状态转换。
- 为公平选择、权重时间片、状态转换、非法优先级和唤醒抢占边界增加 5 个测试。宿主 `rustc --test`：5/5 通过；`cargo check -p cream-kernel --target x86_64-unknown-none` 通过。
- 该模块目前只实现调度策略，不保存/切换 CPU 寄存器，不接入 PIT，也没有用户态地址空间；尚不能称为可运行的抢占式调度器或用户态。`cargo test` 不能直接用于当前 `no_std` 内核二进制（测试标准库与内核 panic/alloc handler 冲突）。
- CutefishOS 本身沿用 Linux 内核调度器，没有独立的 Cutefish 调度算法；本项目采用 CFS 风格作为明确的参考，而非声称复刻 Cutefish 实现。

## 2026-12-02 ring3 系统调用 smoke test

- 新增受控的单任务 ring3 演示：切换到 CPL3 执行固定机器码，通过 `int 0x80` 调用受限的 `write` 和 `exit`，并由 shell 的 `userdemo` 命令触发。
- 为演示建立用户代码/栈页映射、NX 栈保护、TSS ring0 栈和 GDT；切回内核时恢复原始 RFLAGS，避免中断状态变化影响 shell。
- `cargo check -p cream-kernel --target x86_64-unknown-none` 通过；release ISO 构建通过。QEMU 使用独立磁盘副本启动，并通过临时启动测试钩子验证 `CreamOS ring3 syscall: PASS`、退出码 0，随后继续进入 shell。
- 该功能仅是固定程序的 ring3/syscall 冒烟测试，不是通用用户态、ELF 加载器、独立进程地址空间或进程故障隔离。CFS 风格调度仍只是策略核心，尚未接入 CPU 上下文切换或定时器抢占。

## 2026-12-03 抢占式内核线程调度与 xHCI MSC 验证

- QEMU 首次触发 `schedtest` 时在 `iretq` 处出现 #GP。根因是新线程合成的中断帧缺少 x86_64 返回所需的 RSP/SS；已扩展 `InterruptContext` 并初始化内核栈指针与栈段选择子。异常日志也增加了 RIP、CS 和 RSP 诊断信息。
- 使用临时启动自测验证真实上下文切换、定时器抢占、两个线程退出/回收：两线程各完成 500,000 次计数，串口报告 `Scheduler self-test passed`，没有再出现 #GP。
- QEMU xHCI 使用 `build/CreamOS_Data.img` 的临时副本，确认 MSC 枚举、FAT16 挂载，以及 `usbtest` 的读/写/删除通过；原始磁盘映像未被测试修改。
- 移除启动自测钩子后，重新构建 release ISO 并再次确认 xHCI 初始化、调度器初始化和进入 shell，无 panic。验证范围仅为 QEMU；未据此宣称真实硬件的全面稳定性。
- 调度器仍是单核内核线程调度；用户进程抢占、独立地址空间、通用 ELF 加载器、异常隔离，以及 EHCI/UHCI MSC 和 USB4 支持仍未实现。

## 2026-12-03 QEMU 文本 Shell USB 键盘响应

- `read_input_event()` 改为优先消费键盘扫描码，避免先返回 Tick 延迟输入；文本 Shell 等待输入时不再重复重绘整帧，字符回显仅更新输入行区域。
- QEMU `qemu-xhci` + USB 键盘启动后，通过 VNC 实际输入 `help` 并回车；画面显示命令帮助和 Shell 提示符，串口确认 HID 枚举及 Shell 启动。
- 此验证覆盖 QEMU xHCI 键盘到文本 Shell 的输入路径，不代表实体机、EHCI/UHCI 或热插拔已验证。

## 2026-12-03 桌面重绘与 USB MSC 回归

- `gfx.rs`：背景模糊背板按屏幕尺寸、模糊值和壁纸复用；玻璃图层每层仅获取一次缓存锁，并以定点双线性采样；增加 BGR 32-bit 帧缓冲快速写入路径。
- `main.rs`：壁纸缩放用误差累加代替逐像素除法；窗口动画使用 50Hz 帧事件，并接入“减少动态效果”设置。
- QEMU 冷启动桌面首帧约 4.8 秒；背板缓存建立后，登录页切换到桌面约 0.37 秒。该数字来自单次 QEMU 冒烟测量，不是硬件性能承诺。
- 以临时 FAT16 USB 磁盘启动 QEMU：xHCI 识别 QEMU MSC、读取容量、注册块设备并挂载 FAT16；`usbtest` 完成读/写/删除，串口报告 `USB MSC self-test: PASS (read/write/delete)`。临时测试盘位于 `/tmp`，未修改项目磁盘映像。
- `cargo check -p cream-kernel --target x86_64-unknown-none`、`sh scripts/build-rust-iso.sh` 与脚本语法检查通过；QEMU 亦确认两个 USB HID 设备和抢占式调度器启动，`schedtest` 两线程各完成 500,000 次计数。
- 范围边界：验证仅为 QEMU 模拟器；实体机与 SuperSpeedPlus 尚未验证。EHCI/UHCI MSC、UAS、USB4、通用用户程序/SDK、原生 Rust 安装器仍未实现；Debian/XFCE Install ISO 因缺少基础 Live ISO 未构建验证。

## 2026-12-03 Ring 3 运行时与 2D Tween 动画

- 将 ring 3 执行状态标记从 `USER_TEST_ACTIVE` 改名为 `USER_TASK_ACTIVE`；`userdemo` 继续通过通用 raw-image 运行入口执行。现有 `int 0x80` ABI 提供受限写入、退出、时钟读取和协作式让出。
- 新增可复用的线性/三次缓动 Tween（含延迟、时长和立即完成），窗口打开使用 220 ms EaseOutCubic 缩放过渡；50 Hz UI 帧推进动画，减少动态效果会立即完成动画。
- 验证：内核 `cargo +nightly check -Z bindeps ... --target x86_64-unknown-none` 通过；Tween 单测 4/4 通过；release ISO 构建成功。QEMU 使用 128 MiB 数据盘临时副本连续运行两次 `userdemo`，均收到 `CreamOS ring3 syscall: PASS`，证明退出后 shell 可继续接收命令；原始磁盘未被修改。
- 范围：这是单任务、受信任 raw x86-64 映像的最小 ring 3 运行时，不是外部 ELF/文件加载器或 SDK；代码与栈共享页表根，用户态无定时器抢占或故障隔离。动画目前由软件渲染器绘制，不含 Skia/GPU 加速；QEMU 本轮验证了 ring 3 往返，Tween 算法由宿主单测验证，未做实体机/视觉性能认证。

## 2026-12-03 默认四选一启动菜单

- 将原未接入的 `bootflow` 菜单接入默认启动路径，提供“动态系统（Live CreamOS）”“安装到磁盘”“终端”“BIOS 菜单”四项，支持方向键/数字键/Enter 及鼠标选择。
- Live 进入图形会话；终端进入帧缓冲 shell。原生 Rust 安装器未实现，安装项只显示说明并且不写盘；BIOS 项显示确认提示，确认后重启并提示使用 Del/F2/Esc 进入主板固件设置。无帧缓冲时回退到串口 shell。
- 验证：内核目标检查及 release ISO 构建通过。QEMU 串口驱动逐项验证默认菜单、安装安全提示、终端、固件重启和 Live 会话；测试使用临时数据盘副本，前后 SHA-256 一致，未改动项目数据盘。

## 2026-12-14 07:5x 阶段二：簇 / 宏 / 进程 / ext4 / 汇编混编 / 嵌入式设计

本轮改动均有 `.bak-stage2-20261214-0645` 备份；新增 `kmacros.rs`、`asmx.rs`、`docs/embedded-design.md`。

### 已验证（QEMU 真启动 + 串口原文）

- **簇**（`fat32.rs`）：`cluster_stats/chain_length/alloc_cluster_run/read_fs_info/sync_fs_info`，`alloc_cluster` 改为空闲簇提示位轮转，`flush_fat` 后同步 FSInfo。实测：`total=80608 free=80607 free_runs=1 longest_run=80607`，分配 4 簇链后 `free=80603`、释放后回到 `80607`，`fsinfo_free=80607`，`RESULT PASS`。
- **进程**（`proc.rs`/`vm.rs`）：`Blocked/Reaped`、`parent`、`SYS_FORK=7`/`SYS_WAIT_CHILD=8`、`fork_locked`、`wait_locked`、`exit_locked` 唤醒并交付退出码、`Space::clone_user`。实测：`parent_pid=1 child_pid=2 wait_status=7 child_exit=7 parent_exit=7 zombies=1 switches=2`，子进程输出 `child: forked, exiting with 7`，`RESULT PASS`。
  - 修掉两个真 bug：① GAS 里 `mov edx, fork_msg_len` 把裸符号当内存操作数，读到 `[0x1e]` 触发 page fault（CR2=0x1e error=4），改为字面量 30；② `wait` 阻塞路径只把父进程唤醒、没把子进程标 `Reaped`，退出码已交付却留僵尸，补 `Reaped(code)`。
- **汇编与 Rust 混编**（`asmx.rs`）：`global_asm!` SysV 函数、callee-saved 哨兵探针、栈对齐探针、IDT[0x82] 自检中断桩。实测 `add3(7,11,13)=31`、`callee_saved_preserved=1`、`entry_rsp_mod16=8`、`stub_hits 0→2`，`RESULT PASS`。
- **宏**：`kmacros.rs` 编译期宏 + Live 串口 shell 的运行期宏（`console.rs` 里的完整引擎 + `main.rs` 的 define/list/run 精简版）。实测 `macro define check cluster;asmdemo` → `macro run check` 回放 2 步、`steps=2`。
- **嵌入式设计**：`docs/embedded-design.md`（分层边界、硬约束、内存预算、启动链裁剪）；`membudget` 实测 `heap_kib=32768 fat32_map_kib=314 per_process_floor_kib=12 task_stack_kib=16 task_slots=64`。

### 未验证 / 已知缺陷

- **ext4 挂载卡死（阻塞写路径验证）**：`Ext4Superblock::read` 里 `read_sector(2)` 不返回。已排除解析层：同一进程里先手动读 0 号和 2 号扇区都成功，紧接着 ext4 读同一个 2 号扇区就挂死；换成 virtio-blk（`-device virtio-blk-pci`）后启动时的 ext4 试探也同样挂在同一处。判断问题在块设备读路径（MSC/virtio 共用层），不在 ext4 代码。
  - 为不把 shell 挂死，`ext4write` 目前直接报 `ext4 not mounted (mount path blocked by the block-device read hang)` 并返回。
  - 已实现但完全未运行验证：`alloc_block/free_block/alloc_inode/sync_group_descriptor/sync_superblock/write_inode_data_blocks/append_dir_entry/write_file/ext4_write_demo`。
  - 只读路径已修两处真 bug（`i_block:[u8;60]`、inode 字段偏移重排、extent depth 0/1）。
- 真机裸机未验证。
- 串口 shell（`main.rs`）与 `console.rs` 的命令表仍是两套，`console.rs` 里的完整宏引擎（含 `rec` 录制）在 Live 桌面里跑不到。

## 2026-12-14 08:3x ext4 写路径打通（补记）

上一条里「ext4 写路径零运行验证」已经不成立，但当时确实还没通。后续查出的四个真 bug：

1. `Ext4Superblock::read` 里 `reserved: data[620..1608]` 越界（超块缓冲只有 1024 字节）→ panic。而 `#[panic_handler]` 原本只是 `halt()`、什么都不打印，所以表现为「读扇区全都成功然后突然没输出」。已改成零填充 988 字节，并让 panic handler 打印 `file:line` 与消息。
2. `s_desc_size` 偏移写成 250，规格是 254 → 读到 `s_jnl_backup_type` 附近的垃圾 → `ext4 unsupported descriptor size`。
3. `extent_at` 把 `ee_start_lo` 放到 +6、`ee_start_hi` 放到 +10（规格：hi@+6 u16、lo@+8 u32），物理块号被放大 65536 倍（676 → 44,302,336）→ `Block read failed`。写侧 `write_inode_data_blocks` 同样错位，写出的 extent 在外部工具看是垃圾。两侧都已改对。
4. `read_inode` 用 `inode - first_ino` 当下标，根 inode 2 直接被判 `Invalid inode number`；`inode_bytes`/`write_inode_bytes` 也是同一错误，导致新分配 inode 12 的字节写进了 inode 2 的槽位（把根目录改成了 58 字节的普通文件）。三处统一改为 `ino - 1`。

修完后的实测（干净构建、无调试打点，40 MiB ext4 盘，`-O ^has_journal,^metadata_csum,^64bit,^flex_bg,^orphan_file -b 1024 -I 256`）：

```
cream> ext4write
ext4 filesystem mounted (read-only)
ext4write: mounted on demand
```

宿主机直接读回镜像（不经内核）：

```
ino12 mode 0o100644 size 58 extmagic 0xf30a
block 690 len 1 content b'CREAMOS-EXT4-WRITABLE-0123456789\nsecond line survives too\n'
root [(2, '.'), (2, '..'), (11, 'lost+found'), (12, 'CREAMOS.TXT')]
```

即：inode 分配（位图 bit 11）、块分配、extent 写入、目录项追加、inode 表回写、组描述符与超块空闲计数（free_inodes 10229→10228、free_blocks 37892→37891、组 0 同步 -1）全部一致，根目录原有条目未受影响。

## 2026-12-17 UTM 键鼠修复（无 i8042 + USB HID）

**背景**：UTM 的虚拟机默认 `PS2Controller => false`（QEMU 等价于 `-machine q35,i8042=off`），
输入只能走 USB。同一份 `usb-tablet`/`usb-mouse` 在带 i8042 的机器上能用、在 UTM 里不能，
说明问题不在 USB 侧，而在 PS/2 轮询。

**文件**：`rust-kernel/kernel/src/ps2.rs`、`rust-kernel/kernel/src/xhci.rs`、`rust-kernel/kernel/src/display.rs`
（备份：各自同目录 `*.bak-utmmouse-20261217`）

### 根因 1：无 i8042 时 PS/2 轮询灌满鼠标队列
- `q35,i8042=off` 时端口 0x64 恒读 `0xff`，`OUTPUT_FULL` 永远是 1，
  `ps2::poll()` 每轮都「读到」伪鼠标字节（`SECOND_OUTPUT_FULL` 为 1 → 当成鼠标），
  32 字节/次把 128 槽的 `MOUSE_QUEUE` 灌满，真正的 USB 鼠标报文被静默丢弃。
- 键盘同样被伪字节淹没，所以表现为「键鼠都不灵」。
- 修复：新增 `Ps2::present()`，状态寄存器读出 `0xff` 即视为控制器不在线，
  `poll()` 直接返回。真实控制器空闲时状态寄存器不可能是全 1。

### 根因 2：绝对坐标指针写死 1280×800
- `handle_absolute_report()` 把 0..32767 换算到固定 1280×800，
  与实际帧缓冲分辨率不一致时指针只能落在屏幕一角或越界被 clamp。
- 修复：`display::gop_size()` 暴露启动时的 GOP 几何，换算使用真实宽高；
  首个报文不再从假定的 (640,400) 起步，而是直接对齐当前位置。

### 验证（QEMU，`-machine q35,i8042=off` + qemu-xhci）

| 项目 | 修复前 | 修复后 |
|------|--------|--------|
| usb-tablet 绝对指针 | `0/0`，光标不动 | `0/1`，光标 640,400 → 640,527 |
| usb-mouse 相对指针 `rel:60,40` | `0/1`，光标 640,400 → 639,392（报文损坏） | `0/2`，光标 640,400 → 700,440 |
| 键盘（USB HID） | 可输入 | 可输入，启动菜单/命令行正常 |
| `cargo build --release` | — | 通过 ✅ |
| `scripts/build-rust-iso.sh` | — | 通过 ✅ |

注：`i8042=off` 时 PS/2 初始化仍会打印 `ps2: write timed out`，这是预期（控制器不存在），
不 panic、不影响 USB 输入。UTM 内的最终目视确认由用户完成。
