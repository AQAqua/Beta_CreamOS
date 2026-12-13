# CreamOS b0.0.01

CreamOS는 초기 개발 단계의 네이티브 Rust 데스크톱을 포함하는 x86_64 OS 프로젝트입니다. Debian 13/XFCE 라이브 설치 프로그램은 별도의 선택적 빌드 경로로 유지됩니다.

## 언어 및 테마

런처 인터페이스는 Mac의 중국어 또는 영어 설정을 따릅니다. `OPENCREAM_LANGUAGE=en` 또는 `OPENCREAM_LANGUAGE=zh`를 설정하면 언어를 지정할 수 있습니다. 독립 Rust 데스크톱은 MiSans 글꼴로 중국어와 라틴 문자를 렌더링합니다. 아래 GTK 테마, 글꼴 및 Calamares 언어 옵션은 별도로 빌드하는 선택적 Debian XFCE 환경에 해당합니다.

선택적 Debian XFCE 환경에서는 **Material 3**, **Liquid Glass**, **Texture** GTK 테마를 **설정 → 모양 → 스타일**에서 선택할 수 있습니다. Liquid Glass는 GTK와 호환되는 반투명 스타일입니다. GTK 3는 시스템 전체에 적용되는 배경 흐림 효과를 제공하지 않습니다.

해당 Debian 환경에는 MiSans CJK 및 Latin 글꼴이 포함되며, Debian의 Noto CJK 글꼴도 대체 글꼴로 유지됩니다. 글꼴 파일은 Xiaomi의 [MiSans 다운로드 페이지](https://hyperos.mi.com/font/en/)에서 제공합니다.

## macOS에서 빌드 및 실행

[`OpenCream.command`](./OpenCream.command)를 두 번 클릭하면 `build/CreamOS_Rust.iso`를 만들고 QEMU 창에서 네이티브 데스크톱을 자동으로 시작합니다. ISO는 독립 이미지이며 Debian을 다운로드하거나 사용하지 않습니다. `OPENCREAM_BUILD_ONLY=1 ./OpenCream.command`를 실행하면 QEMU를 시작하지 않고 ISO만 빌드합니다. UTM에서 실행하려면 UEFI로 설정된 x86_64 가상 머신에 ISO를 연결하세요.

ISO 빌드에는 Rust nightly와 `xorriso`가 필요합니다. QEMU 옵션에는 QEMU도 필요합니다. 런처는 `xorriso` 또는 QEMU가 없을 때 Homebrew로 설치할지 묻습니다.

### UTM

Finder에서 프로젝트의 `build` 폴더를 열고 `CreamOS_Rust.iso`를 UEFI 부팅으로 설정한 x86_64 UTM 가상 머신에 연결하세요. 블록 장치 상태를 표시하려면 쓰기 가능한 별도의 VirtIO 디스크도 연결해야 합니다. QEMU 실행기는 `CreamOS_Data.img`를 자동 생성하며, 빈 128 MiB raw 이미지는 `truncate -s 128M build/CreamOS_Data.img`로 만들 수 있습니다. Apple Silicon Mac에서는 x86_64 에뮬레이션을 사용해야 합니다. 현재 초기 커널은 가상 디스크에 설치되지 않습니다.

### 명령줄

```sh
sh scripts/build-rust-iso.sh
sh scripts/run-rust-kernel.sh
```

Debian XFCE 라이브 설치 프로그램을 별도로 빌드하려면 로컬 Debian Live ISO를 `scripts/build-installer-iso.sh`에 전달하세요. 이 선택적 경로는 `OpenCream.command`에서 호출되지 않으며 Google Chrome을 다운로드할 수 있습니다.

## 선택적 Debian XFCE 데스크톱 및 패키지

라이브 데스크톱과 Calamares 설치 프로그램에는 CreamOS 브랜딩이 적용되어 있습니다. 설치 프로그램은 설치된 시스템에도 CreamOS 모듈을 적용합니다. 이 모듈에는 세 가지 GTK 테마, MiSans, Google Chrome, 배경 화면, 설치 프로그램 리소스, `install-opencream.sh`가 포함됩니다.

호환되는 Debian amd64 시스템에서는 데스크톱 설치 스크립트를 사용해 기존 사용자 계정에 데스크톱과 테마를 설치할 수 있습니다. Chrome이 설치되어 있지 않으면 Google에서 Google Chrome을 다운로드합니다.

```sh
sudo sh scripts/install-opencream.sh USERNAME
```

APT가 시스템 패키지 관리자입니다. `opencream-rpm`은 RPM 패키지를 별도로 관리합니다. RPM 패키지의 의존성이 APT 의존성으로 변환되지는 않으며, RPM 패키지가 Debian과 호환되지 않을 수도 있습니다.

## 사용자 지정 커널

QEMU에서는 설치된 시스템의 부트로더 대신 지정한 커널과 initrd로 부팅할 수 있습니다.

```sh
OPENCREAM_KERNEL=/path/to/bzImage\
OPENCREAM_INITRD=/path/to/initramfs\
OPENCREAM_KERNEL_APPEND='root=/dev/vda2 rootwait rw'\
sh scripts/run-qemu.sh
```

루트 파티션은 설치 방식에 따라 다르므로, 먼저 기본 Debian 커널로 확인하세요. 사용자 지정 커널에는 필요한 virtio 디스크, 파일 시스템, 콘솔 드라이버가 포함되어 있어야 합니다. `OPENCREAM_KERNEL`을 설정할 때는 `OPENCREAM_KERNEL_APPEND`도 지정해야 합니다.

### 네이티브 Rust 운영체제(초기 개발 단계)

기본 부팅 시 프레임버퍼 텍스트 셸로 진입합니다. `help`, `ls`, `cat`, `cd`, `pwd`, `mount`, `about`, `mem`, `disk`, `net`, `userdemo`, `clear`, `reboot` 명령을 사용할 수 있습니다. `desktop`, `gui` 또는 `open desktop`으로 그래픽 데스크톱을 시작하고 Esc를 눌러 셸로 돌아옵니다. 셸은 커널 내부에서 실행됩니다. `userdemo`는 고정된 ring 3 시스템 호출 스모크 테스트이며 일반 앱은 아직 사용자 모드 프로세스가 아닙니다.

`scripts/run-rust-kernel.sh`는 별도의 `no_std` Rust 커널을 빌드하고 QEMU에서 실행합니다. 데스크톱은 제공된 SVG 디자인과 MiSans를 사용하며 PS/2 마우스, 키보드, COM1 직렬 입력을 지원합니다. 독립 Rust ISO는 UEFI로 부팅하므로 UTM을 x86_64 UEFI로 설정해야 합니다. QEMU 런처는 별도의 BIOS 부팅 이미지를 실행합니다. Dock 또는 바탕 화면 바로 가기에서 파일, 메모, 브라우저, 문서, 계산기, 달력, 설정을 열 수 있습니다. 빠른 설정의 Wi-Fi/블루투스, 집중 모드, 밝기, 볼륨은 UI 미리보기입니다. 데이터 디스크가 마운트되면 메모와 문서는 FAT16에 저장됩니다. 계산기는 기본 연산을 지원하고 달력에서는 날짜를 선택할 수 있습니다. 브라우저에서 주소를 입력할 수 있지만 아직 웹페이지를 불러오지는 않습니다.

QEMU 실행기는 기본적으로 xHCI와 USB 키보드, 마우스, 저장 장치(USB MSC)를 연결합니다. `OPENCREAM_USB_MODE=usb2 sh scripts/run-rust-kernel.sh`로 EHCI/UHCI HID를 테스트할 수 있습니다(이 모드에는 데이터 디스크가 없습니다). `OPENCREAM_USB_MODE=virtio sh scripts/run-rust-kernel.sh`는 USB 컨트롤러 없이 기존 VirtIO 블록 구성을 사용합니다. 알려진 멈춤 문제를 피하기 위해 xHCI와 VirtIO 블록 장치를 동시에 사용하지 않습니다. 이 실행기는 VirtIO 이더넷 장치를 연결하지 않으므로 UTM에서 네트워크 장치를 별도로 추가해야 합니다. VirtIO 네트워크 장치를 연결하면 `disk`와 `disk read LBA`로 용량과 섹터를 확인할 수 있고 `net`은 MAC 주소와 프레임 수를 표시합니다. `net probe`는 QEMU 사용자 네트워크 게이트웨이에 ARP 요청을 보내며 `net receive`는 이더넷 프레임을 폴링합니다. 현재 링크 계층 I/O만 지원하고 IP/TCP/DNS/HTTP 프로토콜 스택은 없습니다. `help`에서 사용 가능한 셸 명령을 확인할 수 있습니다.

커널은 4 MiB Rust 힙, 기본 xHCI 모드의 USB MSC 또는 `virtio` 모드의 VirtIO PCI 블록 드라이버, 제한된 FAT16 루트 디렉토리 파일 시스템을 초기화합니다. QEMU는 기본적으로 별도의 128 MiB 데이터 디스크를 사용하며 빈 디스크는 첫 부팅 시 포맷됩니다. 다른 raw 이미지를 사용하려면 `build/CreamOS_Data.img`에 두세요. FAT16은 루트 디렉토리의 8.3 파일만 지원하며 하위 디렉토리와 긴 파일 이름은 지원하지 않습니다. 메모와 문서는 데이터 디스크에 저장됩니다. VirtIO 이더넷 드라이버는 이더넷 프레임 I/O와 ARP 프로브만 제공하며 IP/TCP/DNS/HTTP는 구현되지 않았습니다. `.deb` 패키지 및 Linux 애플리케이션은 지원되지 않으며 쓰기 가능한 ext4/VFS, ELF 프로세스 로더, Linux 호환 시스템 호출과 ABI가 필요합니다. CFS 방식의 단일 CPU 스케줄링 정책은 호스트 테스트를 통과했지만 CPU 컨텍스트 전환이나 타이머 선점과는 아직 연결되지 않았습니다. `userdemo`는 고정된 ring 3 `int 0x80` 쓰기/종료 테스트이며 일반 사용자 공간, ELF 로더 또는 프로세스별 주소 공간은 아닙니다. 추가 드라이버와 설치 프로그램은 향후 작업입니다. Debian/XFCE 데스크톱 및 설치 프로그램 빌드 경로는 별도로 유지됩니다.