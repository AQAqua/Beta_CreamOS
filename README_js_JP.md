<div align="center">
  <b>🌐 言語:</b> 
  <a href="README.md">English</a> | 
  <a href="README_zh_CN.md">简体中文</a> | 
  <a href="README_zh_TW.md">繁體中文</a> | 
  <a href="README_kr_KO.md">한국어</a>
</div>

---
# CreamOS 0.1.11

CreamOS 0.1.11 は x86_64 ベースのオペレーティングシステムプロジェクトで、ネイティブな初期段階の Rust デスクトップを備えています。ネイティブ Rust ISO は Live 専用です。オプションの Debian 13/XFCE インストーラ ISO には起動メニューから Live と Install を選ぶ項目があり、Install を選ぶと Live セッションで Calamares が起動します。このインストーラの対象は Debian ベースのデスクトップであり、ネイティブ Rust カーネルではありません。

## 言語と外観

ランチャーインターフェースは Mac の中国語または英語の言語に従います。OPENCREAM_LANGUAGE=en または OPENCREAM_LANGUAGE=zh を設定して上書きできます。スタンドアロンの Rust デスクトップは MiSans でレンダリングされた中国語とラテン語のラベルを使用します。以下の GTK テーマ、フォント、Calamares 言語オプションは別の Debian XFCE ビルドに適用されます。

オプションの Debian XFCE ビルドでは、Material 3、Liquid Glass、Texture GTK テーマが 設定 -> 外観 -> スタイル で利用可能です。Liquid Glass は GTK 互換の半透明ビジュアル処理です。GTK 3 はシステム全体の背景ぼかしを提供しません。

この Debian ビルドには MiSans CJK フォントとラテンフォントが含まれ、Debian の Noto CJK フォントはフォールバックとして保持されます。フォントアセットは小米の MiSans ダウンロードページから提供されています。

## macOS でのビルドと起動

OpenCream.command をダブルクリックして build/CreamOS_Rust.iso をビルドし、QEMU ウィンドウでネイティブデスクトップを自動的に開きます。ISO はスタンドアロンで、Debian をダウンロードまたは使用しません。OPENCREAM_BUILD_ONLY=1 ./OpenCream.command は QEMU を起動せずに ISO のみをビルドします。UTM で ISO を起動するには、UEFI で設定された x86_64 仮想マシンに ISO をアタッチします。

### UTM

Finder でプロジェクトの build フォルダを開き、CreamOS_Rust.iso を UEFI で設定された x86_64 仮想マシンにアタッチします。ブロックデバイスのプレビューを有効にするには、別の書き込み可能な VirtIO ディスクもアタッチしてください。QEMU ランナーは CreamOS_Data.img を自動的に作成します。または空白の 128 MiB 生イメージを truncate -s 128M build/CreamOS_Data.img で作成してください。Apple Silicon Mac は x86_64 エミュレーションを使用してください。この早期カーネルは現在、仮想ディスクにインストールしません。

### コマンドライン

sh scripts/build-rust-iso.sh
sh scripts/run-rust-kernel.sh

別の Debian XFCE ライブインストーラについては、ローカルの Debian Live ISO とともに scripts/build-installer-iso.sh を使用してください。このオプションパスは OpenCream.command では使用されず、Google Chrome をダウンロードする場合があります。

## オプションの Debian XFCE デスクトップとパッケージ

ライブデスクトップと Calamares インストーラは CreamOS ブランディングを使用します。インストーラはインストールされたシステムに CreamOS モジュールも適用し、すべての 3 つの GTK テーマ、MiSans、Google Chrome、壁紙、インストーラリソース、install-opencream.sh を含みます。

互換性のある Debian amd64 システムでは、デスクトップセットアップスクリプトを使用して既存アカウントにもデスクトップとテーマをインストールできます。Chrome がインストールされていない場合、Google から Google Chrome をダウンロードします：

sudo sh scripts/install-opencream.sh USERNAME

APT はシステムパッケージマネージャです。opencream-rpm は別個の RPM パッケージ操作を提供し、RPM の依存関係を APT の依存関係に変換しません。RPM パッケージは Debian と互換がない場合があります。

## カスタムカーネル

QEMU は提供されたカーネルと initrd をブートでき、インストールされたシステムのブートローダーの代わりになります：

OPENCREAM_KERNEL=/path/to/bzImage OPENCREAM_INITRD=/path/to/initramfs OPENCREAM_KERNEL_APPEND='root=/dev/vda2 rootwait rw' sh scripts/run-qemu.sh

ルートパーティションはインストールレイアウトに依存します。まずデフォルトの Debian カーネルで確認してください。カスタムカーネルには必要な virtio ディスク、ファイルシステム、コンソールドライバが含まれている必要があります。OPENCREAM_KERNEL を設定する場合は OPENCREAM_KERNEL_APPEND も必須です。

## ネイティブ Rust OS (初期開発中)

起動時には既定で 4 項目のメニューを表示します：動的システム（Live CreamOS）、ディスクへインストール、ターミナル、BIOS メニュー。Live は GUI セッションを起動し、ターミナルはフレームバッファのシェルを開きます。ネイティブ Rust インストーラーは未実装のため、インストール項目は説明を表示するだけでディスクを変更しません。BIOS 項目は再起動し、Del/F2/Esc でファームウェア設定に入るよう案内します。フレームバッファがない場合はシリアルシェルにフォールバックします。

scripts/run-rust-kernel.sh は QEMU で独立した no_std Rust カーネルをビルドしてブートします。対話型フレームバッファデスクトップは提供された SVG デザインに従い、MiSans テキストをレンダリングし、約 28 ピクセルのバックグラウンドブラーを備えたフロストパネルを使用します。PS/2 マウス、キーボード、COM1 シリアル入力を受け付けます。スタンドアロン ISO は UEFI ブート可能です。UTM は x86_64 UEFI に設定してください。QEMU ランナーは別の BIOS ブートイメージを開始します。ドックまたはデスクトップショートカットをクリックして Files、Notes、ブラウザ、Writer、計算機、カレンダー、設定を開きます。ホーム画面のツールセンターは、添付の参考デザインにインスパイアされた 7x4 ユーティリティランチャーを開きます。Notes、Writer、Files、設定、ディスク状態、システム情報、ネットワークアダプタカウンターは対応する実装済みカーネル機能にリンクします。サポートされていないドライバやサービスを必要とするツールは利用不可とマークされます。クイックコントロールは Wi-Fi/Bluetooth の UI 切り替え、フォーカスモード、輝度、音量を公開します。これらのコントロールはプレビューのみを更新します。計算機は基本的な算術をサポートし、カレンダーでは日付を選択できます。ブラウザはプレビュー用のアドレスを受け付けますが、ウェブページは読み込みません。

QEMU ランナーは既定で xHCI と USB キーボード、マウス、ストレージ（USB MSC）を接続します。`OPENCREAM_USB_MODE=usb2 sh scripts/run-rust-kernel.sh` で EHCI/UHCI の HID をテストできます（このモードではデータディスクなし）。`OPENCREAM_USB_MODE=virtio sh scripts/run-rust-kernel.sh` は USB コントローラーなしで従来の VirtIO ブロック構成を使用します。既知のハングを避けるため、xHCI と VirtIO ブロックは同時に有効にしません。このランナーは VirtIO Ethernet を接続しません。UTM ではネットワークデバイスを別途追加してください。VirtIO ネットワークデバイス接続時は、disk が容量、disk read LBA がセクター、net が MAC とフレーム数を表示します。net probe は QEMU ユーザーネットワークゲートウェイへ ARP リクエストを送信し、net receive は Ethernet フレームをポーリングします。これはリンク層 I/O のみを検証し、IP、TCP、DNS、HTTP スタックはありません。help と入力すると open browser|writer|calculator|calendar、note TEXT|show|clear、view、mouse などを確認できます。

カーネルは 32 MiB の Rust ヒープ、既定の xHCI モード用 USB MSC、または `virtio` モード用 VirtIO PCI ブロックドライバ、および制限された FAT16 ルートディレクトリファイルシステムを初期化します。QEMU は既定で 128 MiB のデータディスクを使用し、空のディスクは初回起動時にフォーマットされます。別の raw イメージを使う場合は `build/CreamOS_Data.img` に配置してください。Notes と Writer の文書は `NOTE.TXT` と `DOCUMENT.TXT` として保存されます。これは汎用 VFS ではなく、FAT16 8.3 形式のルートディレクトリファイルのみをサポートし、サブディレクトリや長いファイル名には対応していません。VirtIO Ethernet ドライバは Ethernet フレーム I/O と ARP プローブのみを提供し、IP、TCP、DNS、HTTP、実際のブラウザ読み込みは未実装です。.deb パッケージや Linux アプリケーションはサポートされていません。ext4/VFS、ELF プロセスローダー、Linux 互換システムコールと ABI が必要です。CFS 風の単一 CPU スケジューラは PIT タイマーによるプリエンプションとカーネルコンテキスト切り替えに接続されました。`schedtest` はカーネルスレッド 2 本を検証しますが、ユーザーモードプロセスのスケジューリングと ring 3 プリエンプションは未実装です。USB は xHCI MSC/HID および EHCI/UHCI HID 経路に対応します。USB4、任意の HID レポート、ホットプラグ、幅広い実機互換性は認証されていません。`userdemo` は固定の ring 3 `int 0x80` 書き込み/終了テストであり、汎用ユーザー空間、ELF ローダー、プロセスごとのアドレス空間ではありません。このネイティブ Rust カーネルは初期 OS プロトタイプであり、追加ドライバ、Linux アプリ互換性、インストーラーは今後の課題です。Debian/XFCE デスクトップとインストーラーのビルドパスは独立して維持されます。

QEMU xHCI 検証（2026-12-03）：MSC/HID を列挙してシェルまで起動し、`schedtest` ではプリエンプティブなカーネルスレッド 2 本が各 500,000 回の反復を完了しました。`usbtest` は一時ディスクコピーで読み取り/書き込み/削除に成功しました。これは実機互換性を保証するものではありません。

### Ring 3 ランタイムと 2D アニメーション

カーネルには、信頼できる raw x86-64 コードイメージを実行する単一タスクの ring 3 ランナーがあります。`int 0x80` ABI は制限付き `write`、`exit`、`get_ticks`、協調的な `yield` を提供し、組み込みの `userdemo` がこの経路をテストします。ファイル/ELF ローダーや外部アプリ SDK ではありません。コードとスタックはカーネルのページテーブルを共有し、ユーザータスクはタイマーでプリエンプトされず、ユーザー障害も隔離されません。正常に戻る信頼済みイメージのみ実行してください。

2D tween 層は遅延付きスカラーアニメーションと Linear/Cubic easing を備え、50 Hz の UI フレームで 220 ms の EaseOutCubic ウィンドウ拡大アニメーションを駆動します。「動きを減らす」設定では進行中の遷移を即時完了します。描画はソフトウェア方式のままで、Skia/GPU アクセラレーションは未実装です。

> 注意: このドキュメントは 2026 年に最終更新されました。
