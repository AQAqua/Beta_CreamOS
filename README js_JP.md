<div align="center">
 <b>🌐 Languages:</b>
 <a href="README.md">英語</a> |
 <a href="README_zh_CN.md">简体中文</a> |
 <a href="README_zh_TW.md">繁體中文</a> |
 <a href="README_kr_KO.md">한국어</a>
</div>

---
#CreamOS b0.0.01

CreamOS は、初期開発段階のネイティブ Rust デスクトップを備えた x86_64 OS プロジェクトです。Debian 13/XFCE ライブ インストーラーは、独立したオプションのビルド パスとして残されています。

## 言語と外見

ランチャーの表示言語は Mac の中国語または英語に従います。 `OPENCREAM_LANGUAGE=en` または `OPENCREAM_LANGUAGE=zh` を設定して上書きできます。独立 Rust デスクトップは MiSans で中国語とラテン文字を描画します。以下の GTK テーマ、フォント、Calamares の言語設定は、別途ビルドするオプションの Debian XFCE 環境向けです。

オプションの Debian XFCE 環境では、**マテリアル 3**、**液体ガラス**、**テクスチャ** GTK テーマを **設定 → 外観 → スタイル** で利用できます。液体ガラスは、GTK と互換性のある半透明の視覚処理です。GTK 3 は、システム全体の背景ブラーを提供しません。

その Debian 環境には MiSans CJK および Latin フォントが含まれ、Debian の Noto CJK フォントはフォールバックとして保持されます。フォント アセットは Xiaomi の [MiSans ダウンロード ページ](https://hyperos.mi.com/font/en/) からのものです。

## macOS 上でビルドして起動する

[`OpenCream.command`](./OpenCream.command) をダブルクリックすると、`build/CreamOS_Rust.iso` が作成され、QEMU ウィンドウでネイティブ デスクトップが自動的に起動します。ISO は独立しており、Debian をダウンロードまたは使用しません。`OPENCREAM_BUILD_ONLY=1 ./OpenCream.command` を実行すると、QEMU を起動せず ISO のみを作成します。UTM で起動する場合は、UEFI に設定した x86_64 仮想マシンに ISO を接続してください。

ISO のビルドには Rust nightly と `xorriso` が必要です。QEMU オプションには QEMU も必要です。ランチャーは不足している `xorriso` または QEMU を Homebrew でインストールするか確認します。

### UTM

Finder でプロジェクトの `build` フォルダーを開き、`CreamOS_Rust.iso` を UEFI 起動に設定した x86_64 UTM 仮想マシンに接続します。Apple Silicon Mac では x86_64 エミュレーションを使用してください。この初期段階のカーネルは、まだ仮想ディスクへのインストールに対応していません。

### コマンドライン

```sh
sh scripts/build-rust-iso.sh
sh scripts/run-rust-kernel.sh
```

Debian XFCE ライブ インストーラーを別途ビルドする場合は、ローカルの Debian Live ISO を `scripts/build-installer-iso.sh` に渡します。このオプションのパスは `OpenCream.command` から呼び出されず、Google Chrome をダウンロードする場合があります。

## オプションの Debian XFCE デスクトップとパッケージ

ライブ デスクトップと Calamares インストーラーは CreamOS ブランドを使用します。また、インストーラーは、3 つの GTK テーマすべて、MiSans、Google Chrome、壁紙、インストーラー リソース、および `install-opencream.sh` を含む CreamOS モジュールを、インストールされているシステムに適用します。

互換性のある Debian amd64 システムでは、デスクトップ セットアップ スクリプトで既存のアカウントのデスクトップとテーマをインストールすることもできます。 Chrome がまだインストールされていない場合は、Google から Google Chrome をダウンロードします。

```sh
sudo sh scripts/install-opencream.sh USERNAME
```

APT はシステム パッケージ マネージャーです。 「opencream-rpm」は個別の RPM パッケージ操作を提供します。 RPM の依存関係は APT の依存関係に変換されず、RPM パッケージは Debian と互換性がない可能性があります。

## カスタム カーネル

QEMU は、インストールされているシステムのブートローダーの代わりに、提供されたカーネルと initrd を起動できます。

```sh
OPENCREAM_KERNEL=/path/to/bzImage \
OPENCREAM_INITRD=/path/to/initramfs \
OPENCREAM_KERNEL_APPEND='root=/dev/vda2 rootwait rw' \
sh scripts/run-qemu.sh
```

ルート パーティションはインストール レイアウトによって異なります。まずはデフォルトの Debian カーネルから確認してください。カスタム カーネルには、必要な virtio ディスク、ファイルシステム、およびコンソール ドライバーが含まれている必要があります。 `OPENCREAM_KERNEL`を設定する場合は、`OPENCREAM_KERNEL_APPEND`が必要です。

### 実験用 Rust グラフィックス カーネル

既定では起動後にフレームバッファのテキストシェルが表示されます。`help`、`ls`、`cat`、`cd`、`pwd`、`mount`、`about`、`mem`、`disk`、`net`、`userdemo`、`clear`、`reboot` が使えます。`desktop`、`gui`、`open desktop` で GUI を起動し、Esc でシェルに戻ります。シェルはカーネル内で動作します。`userdemo` は固定の ring 3 システムコール・スモークテストを実行しますが、通常のアプリはまだユーザーモードのプロセスではありません。

`scripts/run-rust-kernel.sh` は、独立した `no_std` Rust カーネルをビルドし、QEMU で起動します。デスクトップは提供された SVG デザインと MiSans を使用し、PS/2 マウス、キーボード、COM1 シリアル入力に対応します。独立した Rust ISO は UEFI で起動するため、UTM は x86_64 UEFI に設定してください。QEMU ランチャーは別の BIOS ブート イメージを起動します。Dock またはデスクトップ ショートカットから、ファイル、メモ、ブラウザー、文書、電卓、カレンダー、設定を開けます。クイック コントロールの Wi-Fi と Bluetooth、フォーカス モード、明るさ、音量は UI プレビューのみです。データディスクがマウントされている場合、メモと文書は FAT16 に保存されます。電卓は基本演算に対応し、カレンダーでは日付を選択できます。ブラウザーは URL を入力できますが、Web ページはまだ読み込みません。

QEMU ランナーは既定で xHCI と USB キーボード、マウス、ストレージ（USB MSC）を接続します。`OPENCREAM_USB_MODE=usb2 sh scripts/run-rust-kernel.sh` で EHCI/UHCI の HID をテストできます（このモードではデータディスクなし）。`OPENCREAM_USB_MODE=virtio sh scripts/run-rust-kernel.sh` は USB コントローラーなしで従来の VirtIO ブロック構成を使用します。既知のハングを避けるため、xHCI と VirtIO ブロックは同時に有効にしません。このランナーは VirtIO Ethernet を接続しません。UTM ではネットワークデバイスを別途追加してください。VirtIO ネットワークデバイス接続時は、`disk` と `disk read LBA` で容量とセクターを確認でき、`net` は MAC とフレーム数を表示します。`net probe` は QEMU ユーザーネットワークのゲートウェイへ ARP 要求を送信し、`net receive` は Ethernet フレームをポーリングします。検証範囲はリンク層までで、IP/TCP/DNS/HTTP スタックはありません。`help` で利用可能なコマンドを確認できます。

カーネルは 4 MiB の Rust ヒープ、既定の xHCI モード用 USB MSC、または `virtio` モード用 VirtIO PCI ブロックドライバ、および制限された FAT16 ルートディレクトリファイルシステムを初期化します。QEMU は既定で 128 MiB のデータディスクを使用し、空のディスクは初回起動時にフォーマットされます。別の raw イメージを使う場合は `build/CreamOS_Data.img` に配置してください。FAT16 はルートディレクトリの 8.3 形式ファイルに限定され、サブディレクトリや長いファイル名には対応していません。メモと文書の永続化にはこのデータディスクが必要です。VirtIO Ethernet ドライバは Ethernet フレーム I/O と ARP プローブのみを提供し、IP/TCP/DNS/HTTP は未実装です。.deb と Linux アプリケーションはサポートされていません。ext4/VFS、ELF プロセスローダー、Linux 互換システムコールと ABI が必要です。CFS 風の単一 CPU スケジューリング方針はホストテスト済みですが、CPU コンテキスト切り替えやタイマー割り込みによるプリエンプションには未接続です。`userdemo` は固定の ring 3 `int 0x80` 書き込み/終了テストです。汎用ユーザー空間、ELF ローダー、プロセスごとのアドレス空間ではありません。Debian/XFCE デスクトップとインストーラーのビルドパスは独立して維持されます。