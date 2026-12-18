<div align="center">
  <b>🌐 語言:</b> 
  <a href="README.md">English</a> | 
  <a href="README_zh_CN.md">简体中文</a> | 
  <a href="README_js_JP.md">日本語</a> | 
  <a href="README_kr_KO.md">한국어</a>
</div>

---
# CreamOS 0.1.11

CreamOS 0.1.11 是一個基於 x86_64 的作業系統專案，擁有原生的早期 Rust 桌面環境。原生 Rust ISO 僅提供 Live 系統；可選的 Debian 13/XFCE 安裝 ISO 在啟動選單中提供 Live 與 Install 選項，選擇 Install 後會在 Live 工作階段啟動 Calamares。此安裝程式安裝的是 Debian 桌面，不是原生 Rust 核心。

## 語言與外觀

啟動器介面跟隨 Mac 的中文或英語語言；可透過 OPENCREAM_LANGUAGE=en 或 OPENCREAM_LANGUAGE=zh 覆蓋設定。獨立 Rust 桌面使用 MiSans 渲染中文和拉丁文標籤。以下 GTK 主題、字體和 Calamares 語言選項適用於獨立的 Debian XFCE 建構。

在可選的 Debian XFCE 建構中，Material 3、Liquid Glass 和 Texture GTK 主題可在 設定 -> 外觀 -> 樣式 中使用。Liquid Glass 是一種 GTK 相容的半透明視覺處理；GTK 3 不提供系統級背景模糊。

該 Debian 建構包含 MiSans CJK 和拉丁文字體，Debian 的 Noto CJK 字體保留為回退。字體資源來自小米的 MiSans 下載頁面。

## 在 macOS 上建構與啟動

雙擊 OpenCream.command 建構 build/CreamOS_Rust.iso 並在 QEMU 視窗中自動打開原生桌面。ISO 是獨立的，不下載或使用 Debian。OPENCREAM_BUILD_ONLY=1 ./OpenCream.command 僅建構 ISO 而不啟動 QEMU。要在 UTM 中啟動 ISO，將其附加到設定為 UEFI 的 x86_64 虛擬機。

### UTM

在 Finder 中打開專案的 build 資料夾，將 CreamOS_Rust.iso 附加到設定為 UEFI 的 x86_64 虛擬機。要啟用區塊裝置預覽，還需附加獨立的可寫 VirtIO 磁碟；QEMU 執行器會自動建立 CreamOS_Data.img，或者使用 truncate -s 128M build/CreamOS_Data.img 建立空白 128 MiB 原始鏡像。Apple Silicon Mac 應使用 x86_64 模擬。當前早期核心尚未安裝到虛擬磁碟。

### 命令列

sh scripts/build-rust-iso.sh
sh scripts/run-rust-kernel.sh

對於獨立的 Debian XFCE 即時安裝程式，使用 scripts/build-installer-iso.sh 搭配本地 Debian Live ISO；此可選路徑不被 OpenCream.command 使用，並可能下載 Google Chrome。

## 可選的 Debian XFCE 桌面與套件

即時桌面和 Calamares 安裝程式使用 CreamOS 品牌。安裝程式還會將 CreamOS 模組套用到安裝的系統，包括所有三個 GTK 主題、MiSans、Google Chrome、牆紙、安裝程式資源和 install-opencream.sh。

在相容的 Debian amd64 系統上，桌面設定腳本也可為現有帳戶安裝桌面和主題。當 Chrome 未安裝時，它會從 Google 下載 Google Chrome：

sudo sh scripts/install-opencream.sh USERNAME

APT 是系統套件管理器。opencream-rpm 提供獨立的 RPM 套件操作；它不將 RPM 依賴項轉換為 APT 依賴項，RPM 套件可能與 Debian 不相容。

## 自訂核心

QEMU 可以引導提供的核心與 initrd，取代安裝系統的開機程式：

OPENCREAM_KERNEL=/path/to/bzImage OPENCREAM_INITRD=/path/to/initramfs OPENCREAM_KERNEL_APPEND='root=/dev/vda2 rootwait rw' sh scripts/run-qemu.sh

根分區取決於安裝佈局。首先從預設 Debian 核心確認。自訂核心必須包含所需的 virtio 磁碟、檔案系統和控制台驅動程式。設定 OPENCREAM_KERNEL 時需要 OPENCREAM_KERNEL_APPEND。

## 原生 Rust 作業系統（早期開發）

系統預設進入四選一啟動選單：動態系統（Live CreamOS）、安裝到磁碟、終端、BIOS 選單。動態系統會進入圖形工作階段；終端會開啟畫面文字 Shell。原生 Rust 安裝程式尚未實作，選取安裝項只會顯示說明，不會修改磁碟。BIOS 選單會重新啟動，並提示按 Del、F2 或 Esc 進入韌體設定。若沒有畫面緩衝區，系統會退回序列埠 Shell。

scripts/run-rust-kernel.sh 在 QEMU 中建構並引導獨立的 no_std Rust 核心。其交互式幀緩衝桌面遵循提供的 SVG 設計，渲染 MiSans 文字，並使用帶有約 28 像素背景模糊的磨砂面板。它接受 PS/2 滑鼠、鍵盤和 COM1 序列輸入。獨立 ISO 是 UEFI 可引導的；設定 UTM 為 x86_64 UEFI。QEMU 執行器啟動獨立的 BIOS 映像。點擊 dock 或桌面捷徑開啟 Files、Notes、瀏覽器、Writer、計算器、日曆和設定。主畫面的工具中心開啟 7x4 實用程序啟動器，靈感來自附帶的參考設計。Notes、Writer、Files、設定、磁碟狀態、系統資訊和網路適配器計數器連結到相應的已實作核心功能；需要不支援驅動程式或服務的工具標記為不可用。快速控件公開 Wi-Fi/Bluetooth UI 切換、焦點模式、亮度和音量；這些控件僅更新預覽。計算器支援基本算術，日曆允許選擇日期。瀏覽器接受位址進行預覽，但不載入網頁。

QEMU 執行器預設使用 xHCI，並連接 USB 鍵盤、滑鼠和儲存裝置（USB MSC）。設定 `OPENCREAM_USB_MODE=usb2` 可測試 EHCI/UHCI HID 鍵鼠（此模式沒有資料磁碟）；設定 `OPENCREAM_USB_MODE=virtio` 則使用不含 USB 控制器的舊 VirtIO 區塊設定。為避免已知的當機問題，不會同時啟用 xHCI 和 VirtIO 區塊裝置。此執行器不會附加 VirtIO 乙太網路裝置；UTM 使用者需另行附加網路裝置。附加 VirtIO 網路後，disk 可回報容量、disk read LBA 可讀取磁區，net 可回報 MAC 和封包數；net probe 會向 QEMU 使用者網路閘道送出 ARP 要求，net receive 會輪詢乙太網路封包。這只驗證鏈路層 I/O，尚未設定 IP、TCP、DNS 或 HTTP 堆疊。輸入 help 可查看 open browser|writer|calculator|calendar、note TEXT|show|clear、view、mouse 等命令。

核心初始化 32 MiB Rust 堆積、預設 xHCI 模式的 USB MSC 或 `virtio` 模式的 VirtIO PCI 區塊驅動程式，以及有限的 FAT16 根目錄檔案系統；QEMU 預設使用獨立的 128 MiB 資料磁碟，空白磁碟會在首次啟動時格式化。若要使用其他 raw 映像，請放在 `build/CreamOS_Data.img`。Notes 和 Writer 文件會儲存為 `NOTE.TXT` 和 `DOCUMENT.TXT`。此檔案系統不是通用 VFS：僅支援 FAT16 8.3 根目錄檔案，不支援子目錄或長檔名。VirtIO 乙太網路驅動程式目前只提供乙太網路封包 I/O 和 ARP 探測；尚未實作 IP、TCP、DNS、HTTP 或實際網頁載入。不支援安裝 `.deb` 套件或執行 Linux 應用程式；仍需實作 ext4/VFS、ELF 程序載入器，以及 Linux 相容系統呼叫和 ABI。CFS 風格單核心排程器現已連接 PIT 計時器搶占與核心上下文切換；`schedtest` 驗證兩個核心執行緒，但尚未實作使用者模式行程排程或 ring 3 搶占。USB 涵蓋 xHCI MSC/HID 及 EHCI/UHCI HID 路徑；USB4、任意 HID 報告、熱插拔及廣泛實體硬體相容性尚未認證。`userdemo` 仍是固定的 ring 3 `int 0x80` 寫入/退出測試，並非通用使用者空間、ELF 載入器或獨立行程位址空間。此原生 Rust 核心仍是早期 OS 原型；更多驅動程式、Linux 應用相容性和安裝程式仍是未來工作。Debian/XFCE 桌面和安裝程式維持獨立建置路徑。

QEMU xHCI 驗證（2026-12-03）：啟動進入 shell 並完成 MSC/HID 枚舉；`schedtest` 中兩個可搶占核心執行緒各完成 500,000 次計數，`usbtest` 在暫存磁碟副本上完成讀取/寫入/刪除測試。此結果不代表已認證真實硬體相容性。

### Ring 3 使用者模式執行階段與 2D 動畫

核心現提供單工作 ring 3 執行器，可執行受信任的 raw x86-64 程式映像。`int 0x80` ABI 支援受限的 `write`、`exit`、`get_ticks` 和協作式 `yield`；內建 `userdemo` 使用此路徑。這還不是檔案/ELF 載入器或外部應用程式 SDK：程式碼與堆疊共用核心頁表根，使用者工作不會被計時器搶占，使用者態故障也未隔離。僅應執行受信任且可正常返回的映像。

2D tween 層支援含延遲的純量動畫及線性/三次緩動，並在 50 Hz UI 畫面更新中驅動 220 ms EaseOutCubic 視窗縮放開啟動畫。「減少動態效果」會立即完成進行中的過渡。渲染仍採軟體實作，尚未整合 Skia/GPU 加速。

> 注意：本文件最後更新於 2026 年。
