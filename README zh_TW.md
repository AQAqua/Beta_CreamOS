<div align="center">
 <b>🌐Languages:</b>
 <a href="README.md">English</a> |
 <a href="README_zh_CN.md">簡體中文</a> |
 <a href="README_js_JP.md">日本語</a> |
 <a href="README_kr_KO.md">한국어</a>
</div>

---
# CreamOS b0.0.01

CreamOS 是一個 x86_64 作業系統專案，包含仍處於早期開發階段的原生 Rust 桌面。Debian 13/XFCE 即時安裝程式則保留為獨立的可選建置路徑。

## 語言和外觀

啟動器介面會依照 Mac 的中文或英文設定顯示；設定 `OPENCREAM_LANGUAGE=en` 或 `OPENCREAM_LANGUAGE=zh` 可覆寫。獨立 Rust 桌面使用 MiSans 繪製中文和拉丁文字。以下 GTK 主題、字型和 Calamares 語言選項均適用於獨立的可選 Debian XFCE 建置。

在可選的 Debian XFCE 建置中，**Material 3**、**液態玻璃**和 **材質** GTK 主題可在 **設定 → 外觀 → 樣式** 中使用。Liquid Glass 是一種相容於 GTK 的半透明視覺處理；GTK 3 不提供系統範圍的背景模糊。

該 Debian 建置包含 MiSans CJK 和 Latin 字體，並保留 Debian 的 Noto CJK 字體作為備用。字型資源來自小米的[MiSans下載頁](https://hyperos.mi.com/font/en/)。

## 在 macOS 上建置並啟動

按兩下 [`OpenCream.command`](./OpenCream.command) 會建置 `build/CreamOS_Rust.iso`，並自動在 QEMU 視窗中啟動原生桌面。此 ISO 完全獨立，不會下載或使用 Debian。設定 `OPENCREAM_BUILD_ONLY=1 ./OpenCream.command` 可只建置 ISO 而不啟動 QEMU。如需在 UTM 中啟動 ISO，請將其掛載至設定為 UEFI 開機的 x86_64 虛擬機。

建置 ISO 需要 Rust nightly 和 `xorriso`；使用 QEMU 還需要安裝 QEMU。啟動器會透過 Homebrew 提示安裝缺少的 `xorriso` 或 QEMU。

### UTM

在 Finder 中開啟專案的 `build` 資料夾，將 `CreamOS_Rust.iso` 掛載至設定為 UEFI 開機的 x86_64 UTM 虛擬機。Apple Silicon Mac 應使用 x86_64 模擬。此早期核心目前尚不支援安裝至虛擬磁碟。

### 命令列

```sh
sh scripts/build-rust-iso.sh
sh scripts/run-rust-kernel.sh
```

如需單獨建置 Debian XFCE 即時安裝程式，可將本機 Debian Live ISO 傳給 `scripts/build-installer-iso.sh`。此可選路徑不會由 `OpenCream.command` 呼叫，且可能下載 Google Chrome。

## 可選的 Debian XFCE 桌面和軟體包

即時桌面和 Calamares 安裝程式使用 CreamOS 品牌。安裝程式還將 CreamOS 模組應用到已安裝的系統，包括所有三個 GTK 主題、MiSans、Google Chrome、桌布、安裝程式資源和「install-opencream.sh」。

在相容的 Debian amd64 系統上，桌面設定腳本還可以為現有帳戶安裝桌面和主題。當 Chrome 尚未安裝時，它會從 Google 下載 Google Chrome：

````噓
sudo sh 腳本/install-opencream.sh 使用者名稱
````

APT 是系統套件管理器。 `opencream-rpm` 提供單獨的 RPM 套件操作；它不會將 RPM 依賴項轉換為 APT 依賴項，且 RPM 軟體包可能與 Debian 不相容。

## 自訂內核

QEMU 可以引導提供的核心和 initrd，而不是已安裝系統的引導程式：

```sh
OPENCREAM_KERNEL=/path/to/bzImage \
OPENCREAM_INITRD=/path/to/initramfs \
OPENCREAM_KERNEL_APPEND='root=/dev/vda2 rootwait rw' \
sh scripts/run-qemu.sh
```

根分割區取決於安裝佈局。首先從預設的 Debian 核心進行確認。自訂核心必須包含所需的 virtio 磁碟、檔案系統和控制台驅動程式。設定“OPENCREAM_KERNEL”時需要“OPENCREAM_KERNEL_APPEND”。

### 實驗 Rust 圖形內核

系統預設啟動至畫面文字 Shell。可使用 `help`、`ls`、`cat`、`cd`、`pwd`、`mount`、`about`、`mem`、`disk`、`net`、`clear` 和 `reboot`；執行 `desktop`、`gui` 或 `open desktop` 可開啟圖形桌面，按 Esc 返回 Shell。這是核心內建 Shell，尚未提供獨立的使用者模式行程環境。

`scripts/run-rust-kernel.sh` 建置獨立的 `no_std` Rust 核心並在 QEMU 中啟動。桌面依照提供的 SVG 設計稿繪製，使用 MiSans，並支援 PS/2 滑鼠、鍵盤和 COM1 序列輸入。獨立 Rust ISO 透過 UEFI 開機，UTM 請設定為 x86_64 UEFI；QEMU 啟動器則執行獨立的 BIOS 開機映像。點選 Dock 或桌面捷徑可開啟檔案、便箋、瀏覽器、文稿、計算機、行事曆和設定。快速控制中的 Wi-Fi/藍牙、專注模式、亮度和音量僅更新 UI 預覽。資料磁碟掛載後，便箋和文稿會儲存在 FAT16 磁碟中；計算機支援基本運算，行事曆可選擇日期。瀏覽器可輸入網址，但目前不會載入網頁。

QEMU 執行器預設使用 xHCI，並連接 USB 鍵盤、滑鼠和儲存裝置（USB MSC）。設定 `OPENCREAM_USB_MODE=usb2` 可測試 EHCI/UHCI HID 鍵鼠（此模式沒有資料磁碟）；設定 `OPENCREAM_USB_MODE=virtio` 則使用不含 USB 控制器的舊 VirtIO 區塊設定。為避免已知的當機問題，不會同時啟用 xHCI 和 VirtIO 區塊裝置。此執行器不會附加 VirtIO 乙太網路裝置；UTM 使用者需另行附加網路裝置。附加 VirtIO 網路後，`disk` 和 `disk read LBA` 可檢查容量與磁區，`net` 顯示網卡 MAC 和封包計數，`net probe` 向 QEMU 使用者網路閘道送出 ARP 要求，`net receive` 輪詢接收乙太網路封包。這只驗證鏈路層收發，尚未設定 IP、TCP、DNS 或 HTTP 協定堆疊。輸入 `help` 查看可用命令。

核心初始化 4 MiB Rust 堆積、預設 xHCI 模式的 USB MSC 或 `virtio` 模式的 VirtIO PCI 區塊驅動程式，以及有限的 FAT16 根目錄檔案系統；QEMU 預設使用獨立的 128 MiB 資料磁碟，空白磁碟會在首次啟動時格式化。若要使用其他 raw 映像，請放在 `build/CreamOS_Data.img`。便箋和文稿可透過資料磁碟持續保存。此檔案系統僅支援 FAT16 8.3 根目錄檔案，不支援子目錄或長檔名。目前不支援安裝 `.deb` 套件或執行 Linux 應用程式；仍需實作可寫入的 ext4/VFS、ELF 程序載入器，以及 Linux 相容系統呼叫和 ABI。CFS 風格單核心排程策略核心已通過主機測試，但尚未連接 CPU 上下文切換或計時器搶占。`userdemo` 可執行固定的 ring 3 `int 0x80` 寫入/退出冒煙測試；它不是通用使用者空間、ELF 載入器或獨立程序位址空間。更多驅動程式、Linux 應用程式相容性和安裝程式仍是未來工作。Debian/XFCE 桌面和安裝程式的建置路徑保持獨立。