<div align="center">
  <b>🌐 언어:</b> 
  <a href="README.md">English</a> | 
  <a href="README_zh_CN.md">简体中文</a> | 
  <a href="README_zh_TW.md">繁體中文</a> | 
  <a href="README_js_JP.md">日本語</a>
</div>

---
# CreamOS 0.1.11

CreamOS 0.1.11은 x86_64 기반 운영 체제 프로젝트로, 네이티브 초기 단계 Rust 데스크톱을 제공합니다. 네이티브 Rust ISO는 Live 전용입니다. 선택 사항인 Debian 13/XFCE 설치 ISO는 부팅 메뉴에서 Live와 Install을 선택할 수 있으며, Install을 선택하면 Live 세션에서 Calamares가 실행됩니다. 이 설치 프로그램은 Debian 기반 데스크톱을 설치하며 네이티브 Rust 커널을 설치하지 않습니다.

## 언어와 외관

런처 인터페이스는 Mac의 중국어 또는 영어를 따릅니다. OPENCREAM_LANGUAGE=en 또는 OPENCREAM_LANGUAGE=zh로 재정의할 수 있습니다. 독립형 Rust 데스크톱은 MiSans로 렌더링된 중국어 및 라틴어 라벨을 사용합니다. 다음 GTK 테마, 글꼴 및 Calamares 언어 옵션은 별도의 Debian XFCE 빌드에 적용됩니다.

선택 사항인 Debian XFCE 빌드에서는 Material 3, Liquid Glass, Texture GTK 테마를 설정 -> 모양 -> 스타일에서 사용할 수 있습니다. Liquid Glass는 GTK 호환 반투명 시각 처리입니다. GTK 3는 시스템 전체 배경 흐림을 제공하지 않습니다.

이 Debian 빌드에는 MiSans CJK 및 라틴 글꼴이 포함되며, Debian의 Noto CJK 글꼴은 폴백으로 유지됩니다. 글꼴 애셋은 샤오미의 MiSans 다운로드 페이지에서 제공됩니다.

## macOS에서 빌드 및 시작

OpenCream.command를 두 번 클릭하여 build/CreamOS_Rust.iso를 빌드하고 QEMU 창에서 기본 데스크톱을 자동으로 엽니다. ISO는 독립형이며 Debian을 다운로드하거나 사용하지 않습니다. OPENCREAM_BUILD_ONLY=1 ./OpenCream.command는 QEMU를 시작하지 않고 ISO만 빌드합니다. UTM에서 ISO를 시작하려면 UEFI로 구성된 x86_64 가상 머신에 ISO를 연결하세요.

### UTM

Finder에서 프로젝트의 build 폴더를 열고 CreamOS_Rust.iso를 UEFI로 구성된 x86_64 가상 머신에 연결하세요. 블록 장치 미리보기를 활성화하려면 별도의 쓰기 가능 VirtIO 디스크도 연결하세요. QEMU 실행기는 CreamOS_Data.img를 자동으로 생성합니다. 또는 truncate -s 128M build/CreamOS_Data.img로 빈 128 MiB 원시 이미지를 만드세요. Apple Silicon Mac은 x86_64 에뮬레이션을 사용해야 합니다. 이 초기 커널은 현재 가상 디스크에 설치되지 않습니다.

### 명령줄

sh scripts/build-rust-iso.sh
sh scripts/run-rust-kernel.sh

별도의 Debian XFCE 라이브 설치 프로그램의 경우 로컬 Debian Live ISO와 함께 scripts/build-installer-iso.sh를 사용하세요. 이 옵션 경로는 OpenCream.command에서 사용되지 않으며 Google Chrome을 다운로드할 수 있습니다.

## 선택 사항인 Debian XFCE 데스크톱 및 패키지

라이브 데스크톱과 Calamares 설치 프로그램은 CreamOS 브랜딩을 사용합니다. 설치 프로그램은 설치된 시스템에 CreamOS 모듈을 적용하며, 모든 3가지 GTK 테마, MiSans, Google Chrome, 배경화면, 설치 프로그램 리소스 및 install-opencream.sh를 포함합니다.

호환되는 Debian amd64 시스템에서는 데스크톱 설정 스크립트를 사용하여 기존 계정에도 데스크톱과 테마를 설치할 수 있습니다. Chrome이 설치되어 있지 않으면 Google에서 Google Chrome을 다운로드합니다:

sudo sh scripts/install-opencream.sh USERNAME

APT는 시스템 패키지 관리자입니다. opencream-rpm은 별도의 RPM 패키지 작업을 제공하며 RPM 종속성을 APT 종속성으로 변환하지 않습니다. RPM 패키지는 Debian과 호환되지 않을 수 있습니다.

## 커스텀 커널

QEMU는 제공된 커널과 initrd를 부팅할 수 있으며, 설치된 시스템의 부트로더를 대체할 수 있습니다:

OPENCREAM_KERNEL=/path/to/bzImage OPENCREAM_INITRD=/path/to/initramfs OPENCREAM_KERNEL_APPEND='root=/dev/vda2 rootwait rw' sh scripts/run-qemu.sh

루트 파티션은 설치 레이아웃에 따라 다릅니다. 먼저 기본 Debian 커널로 확인하세요. 커스텀 커널에는 필요한 virtio 디스크, 파일 시스템, 콘솔 드라이버가 포함되어야 합니다. OPENCREAM_KERNEL을 설정할 때는 OPENCREAM_KERNEL_APPEND도 필수입니다.

## 네이티브 Rust OS (초기 개발 중)

기본 부팅 시 네 가지 시작 메뉴를 표시합니다: 동적 시스템(Live CreamOS), 디스크에 설치, 터미널, BIOS 메뉴. Live는 그래픽 세션을 시작하고 터미널은 프레임버퍼 셸을 엽니다. 네이티브 Rust 설치 프로그램은 아직 구현되지 않았으므로 설치 항목은 안내만 표시하며 디스크를 변경하지 않습니다. BIOS 항목은 재부팅 후 Del/F2/Esc를 눌러 펌웨어 설정에 진입하도록 안내합니다. 프레임버퍼가 없으면 직렬 셸로 대체됩니다.

scripts/run-rust-kernel.sh은 QEMU에서 독립적인 no_std Rust 커널을 빌드하고 부팅합니다. 대화형 프레임버퍼 데스크톱은 제공된 SVG 디자인을 따르며 MiSans 텍스트를 렌더링하고 약 28픽셀 배경 블러가 있는 프로스트 패널을 사용합니다. PS/2 마우스, 키보드, COM1 직렬 입력을 받습니다. 독립형 ISO는 UEFI 부팅 가능합니다. UTM은 x86_64 UEFI로 구성하세요. QEMU 실행기는 별도의 BIOS 부트 이미지를 시작합니다. 도크 또는 데스크톱 바로가기를 클릭하여 Files, Notes, 브라우저, Writer, 계산기, 캘린더, 설정을 엽니다. 홈 화면의 도구 센터는 첨부된 참조 디자인에서 영감을 받은 7x4 유틸리티 런처를 엽니다. Notes, Writer, Files, 설정, 디스크 상태, 시스템 정보, 네트워크 어댑터 카운터는 해당 구현된 커널 기능에 연결됩니다. 지원되지 않는 드라이버나 서비스가 필요한 도구는 사용不可로 표시됩니다. 빠른 제어는 Wi-Fi/Bluetooth UI 토글, 포커스 모드, 밝기, 볼륨을 노출합니다. 이 제어는 미리보기만 업데이트합니다. 계산기는 기본 산술을 지원하며, 캘린더는 날짜를 선택할 수 있습니다. 브라우저는 미리보기용 주소를 받지만 웹 페이지를 로드하지 않습니다.

QEMU 실행기는 기본적으로 xHCI와 USB 키보드, 마우스, 저장 장치(USB MSC)를 연결합니다. `OPENCREAM_USB_MODE=usb2 sh scripts/run-rust-kernel.sh`로 EHCI/UHCI HID를 테스트할 수 있습니다(이 모드에는 데이터 디스크가 없습니다). `OPENCREAM_USB_MODE=virtio sh scripts/run-rust-kernel.sh`는 USB 컨트롤러 없이 기존 VirtIO 블록 구성을 사용합니다. 알려진 멈춤 문제를 피하기 위해 xHCI와 VirtIO 블록 장치를 동시에 사용하지 않습니다. 이 실행기는 VirtIO 이더넷 장치를 연결하지 않으므로 UTM에서 네트워크 장치를 별도로 추가해야 합니다. VirtIO 네트워크 장치를 연결하면 disk는 용량, disk read LBA는 섹터를 확인하고 net는 MAC 및 프레임 수를 표시합니다. net probe는 QEMU 사용자 네트워크 게이트웨이에 ARP 요청을 보내며 net receive는 이더넷 프레임을 폴링합니다. 링크 계층 I/O만 검증되며 IP, TCP, DNS, HTTP 스택은 없습니다. help에서 open browser|writer|calculator|calendar, note TEXT|show|clear, view, mouse 등의 명령을 확인할 수 있습니다.

커널은 32 MiB Rust 힙, 기본 xHCI 모드의 USB MSC 또는 `virtio` 모드의 VirtIO PCI 블록 드라이버, 제한된 FAT16 루트 디렉토리 파일 시스템을 초기화합니다. QEMU는 기본적으로 별도의 128 MiB 데이터 디스크를 사용하며 빈 디스크는 첫 부팅 시 포맷됩니다. 다른 raw 이미지를 사용하려면 `build/CreamOS_Data.img`에 두세요. Notes와 Writer 문서는 `NOTE.TXT`, `DOCUMENT.TXT`로 저장됩니다. 이는 범용 VFS가 아니며 FAT16 8.3 루트 디렉토리 파일만 지원하고 중첩 폴더나 긴 파일 이름은 지원하지 않습니다. VirtIO 이더넷 드라이버는 이더넷 프레임 I/O와 ARP 프로브만 제공하며 IP, TCP, DNS, HTTP 및 실제 브라우저 로드는 구현되지 않았습니다. .deb 패키지와 Linux 애플리케이션은 지원되지 않으며 ext4/VFS, ELF 프로세스 로더, Linux 호환 시스템 호출 및 ABI가 필요합니다. CFS 방식의 단일 CPU 스케줄러는 PIT 타이머 선점 및 커널 컨텍스트 전환에 연결되었습니다. `schedtest`는 커널 스레드 두 개를 검증하지만 사용자 모드 프로세스 스케줄링과 ring 3 선점은 아직 구현되지 않았습니다. USB는 xHCI MSC/HID 및 EHCI/UHCI HID 경로를 지원합니다. USB4, 임의 HID 보고서, 핫플러그, 광범위한 실제 하드웨어 호환성은 인증되지 않았습니다. `userdemo`는 고정된 ring 3 `int 0x80` 쓰기/종료 테스트이며 일반 사용자 공간, ELF 로더 또는 프로세스별 주소 공간이 아닙니다. 이 네이티브 Rust 커널은 초기 OS 프로토타입이며 추가 드라이버, Linux 애플리케이션 호환성, 설치 프로그램은 향후 작업입니다. 별도의 Debian/XFCE 데스크톱 및 설치 프로그램 빌드 경로는 유지됩니다.

QEMU xHCI 검증(2026-12-03): MSC/HID를 열거하고 셸까지 부팅했습니다. `schedtest`에서 선점형 커널 스레드 두 개가 각각 500,000회 반복을 완료했고, `usbtest`는 임시 디스크 복사본에서 읽기/쓰기/삭제에 성공했습니다. 이는 실제 하드웨어 호환성을 보증하지 않습니다.

### Ring 3 런타임 및 2D 애니메이션

커널에는 신뢰할 수 있는 raw x86-64 코드 이미지를 실행하는 단일 작업 ring 3 실행기가 있습니다. `int 0x80` ABI는 제한된 `write`, `exit`, `get_ticks`, 협력형 `yield`를 제공하며 내장 `userdemo`가 이 경로를 테스트합니다. 아직 파일/ELF 로더나 외부 앱 SDK는 아닙니다. 코드와 스택은 커널 페이지 테이블 루트를 공유하고, 사용자 작업은 타이머 선점되지 않으며 사용자 오류도 격리되지 않습니다. 정상적으로 반환하는 신뢰된 이미지만 실행해야 합니다.

2D tween 계층은 지연이 있는 스칼라 애니메이션과 Linear/Cubic easing을 지원하고 50 Hz UI 프레임에서 220 ms EaseOutCubic 창 확대 애니메이션을 구동합니다. 동작 줄이기 설정은 진행 중인 전환을 즉시 완료합니다. 렌더링은 소프트웨어 방식이며 Skia/GPU 가속은 구현되지 않았습니다.

> 참고: 이 문서는 2026년에 마지막으로 업데이트되었습니다.
