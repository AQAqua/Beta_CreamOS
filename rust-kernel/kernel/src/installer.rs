//! CreamOS 安装器：把系统真正写到目标磁盘上。
//!
//! 流程：在目标块设备上创建空 FAT32 卷 → 建 EFI 目录 → 写入引导加载器、
//! boot.json 与内核镜像 → 逐项读回校验。内核镜像来自 bootloader 报告的
//! `kernel_addr/kernel_len`，也就是本次启动所用的那份 ELF，因此装完的盘
//! 与本机运行的系统一致。

use core::sync::atomic::{AtomicUsize, Ordering};

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// UEFI 引导加载器（bootloader 0.11 生成的 BOOTX64.EFI）。
pub const PAYLOAD_LOADER: &[u8] = include_bytes!("../assets/CREAMOS.EFI");
/// bootloader 的配置文件。
pub const PAYLOAD_BOOT_JSON: &[u8] = include_bytes!("../assets/boot.json");

static KERNEL_IMAGE_ADDR: AtomicUsize = AtomicUsize::new(0);
static KERNEL_IMAGE_LEN: AtomicUsize = AtomicUsize::new(0);

/// 启动时登记内核 ELF 在内存中的位置（已加上物理内存映射偏移）。
static mut KERNEL_SNAPSHOT: Option<alloc::vec::Vec<u8>> = None;

pub fn note_kernel_image(addr: usize, len: usize) {
    if addr == 0 || len < 4096 {
        return;
    }
    // 关键：把本次运行的内核 ELF 拷贝到堆上保存。
    // 直接引用 bootloader 留下的物理内存并不可靠——安装过程中大量分配
    // （帧缓冲重绘、FAT 批次缓冲）会复用那块内存，回读校验时源数据已变，
    // 于是出现「文件写得对、校验却报 content mismatch」。
    let source = unsafe { core::slice::from_raw_parts(addr as *const u8, len) };
    let owned = alloc::vec::Vec::from(source);
    unsafe {
        KERNEL_SNAPSHOT = Some(owned);
    }
}

/// 取本次启动所用的内核 ELF 字节（堆上快照，不会随内存回收改变）。
pub fn kernel_image() -> Option<&'static [u8]> {
    unsafe { KERNEL_SNAPSHOT.as_deref() }
}

#[derive(Clone, Copy)]
pub struct InstallReport {
    pub sectors: u64,
    pub files: usize,
    pub bytes: u64,
}

fn note(log: &mut dyn FnMut(&str), text: &str) {
    crate::serial::write_str("install: ");
    crate::serial::write_str(text);
    crate::serial::write_str("\n");
    log(text);
}


/// 分区起点（1 MiB 对齐，符合 UEFI/现代系统习惯）。
const PARTITION_START: u64 = 2048;

fn write_mbr(log: &mut dyn FnMut(&str), total_sectors: u64) -> Result<(), &'static str> {
    let mut sector = [0u8; 512];

    // 引导代码占位：跳转 + iret，避免某些固件把 MBR 当引导代码执行时跑飞。
    sector[0] = 0xFA;
    sector[1] = 0xF4;

    // 分区表项 1（偏移 446）：活动 + 类型 0x0C（FAT32 LBA）
    let entry = 446usize;
    sector[entry] = 0x00; // 非活动：UEFI 只看类型，避免老 BIOS 误判
    sector[entry + 1] = 0xFE;
    sector[entry + 2] = 0xFF;
    sector[entry + 3] = 0xFF;
    sector[entry + 4] = 0xEF;
    sector[entry + 5] = 0xFE;
    sector[entry + 6] = 0xFF;
    sector[entry + 7] = 0xFF;
    sector[entry + 8..entry + 12].copy_from_slice(&(PARTITION_START as u32).to_le_bytes());
    let length = total_sectors.saturating_sub(PARTITION_START);
    sector[entry + 12..entry + 16].copy_from_slice(&(length as u32).to_le_bytes());

    sector[510] = 0x55;
    sector[511] = 0xAA;

    crate::storage::write_sector(0, &sector)?;
    note(
        log,
        "MBR written: partition 1 type 0xEF (ESP) starting at LBA 2048",
    );
    Ok(())
}

fn verify_file(
    filesystem: &mut crate::fat32::Fat32Filesystem,
    path: &str,
    source: &[u8],
) -> Result<(), &'static str> {
    let mut buffer: Vec<u8> = vec![0u8; source.len()];
    let read = filesystem.read_file(path, &mut buffer)?;
    match read {
        Some(length) if length == source.len() => {}
        Some(length) => {
            return Err(match length {
                0 => "Verification failed: file reads back empty",
                _ => "Verification failed: size mismatch",
            });
        }
        None => return Err("Verification failed: file missing after write"),
    }
    if buffer != source {
        return Err("Verification failed: content mismatch");
    }
    Ok(())
}


fn write_progress(
    filesystem: &mut crate::fat32::Fat32Filesystem,
    path: &str,
    contents: &[u8],
    written: u64,
    total: u64,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), &'static str> {
    progress(written, total);
    filesystem.write_file_with_progress(path, contents, &mut |done: usize| {
        progress(written + done as u64, total);
    })
}

/// 安装到当前块设备。`log` 用于把每一步打给调用方（控制台/串口）。
pub fn install(
    log: &mut dyn FnMut(&str),
    progress: &mut dyn FnMut(u64, u64),
) -> Result<InstallReport, &'static str> {
    let sectors = crate::storage::capacity_sectors().ok_or("No writable block device found")?;
    let megabytes = sectors * 512 / (1024 * 1024);
    note(
        log,
        format!("target disk {} MiB ({} sectors)", megabytes, sectors).as_str(),
    );
    if sectors < 70_000 {
        return Err("Target disk too small for FAT32 (need at least 35 MiB)");
    }

    let kernel = kernel_image().ok_or("Kernel image was not captured at boot")?;
    let total_bytes = (PAYLOAD_LOADER.len() * 3
        + PAYLOAD_BOOT_JSON.len()
        + kernel.len()
        + 256) as u64;
    if kernel.len() < 4096 || &kernel[0..4] != b"\x7fELF" {
        return Err("Captured kernel image is not an ELF file");
    }

    note(log, "writing MBR partition table");
    write_mbr(log, sectors)?;

    let volume_start = PARTITION_START;
    let volume_sectors = sectors - volume_start;
    crate::fat32::set_volume_offset(volume_start);

    note(log, "creating empty FAT32 volume");
    crate::fat32::format_volume(volume_sectors, b"CREAMOS    ")?;

    note(log, "mounting the new volume");
    let mut filesystem = crate::fat32::Fat32Filesystem::mount()?;

    note(log, "creating EFI/BOOT and EFI/CreamOS");
    filesystem.mkdir_path("EFI/BOOT")?;
    filesystem.mkdir_path("EFI/CreamOS")?;

    let mut bytes = 0u64;
    let mut files = 0usize;

    note(
        log,
        format!("writing EFI/BOOT/BOOTX64.EFI ({} bytes)", PAYLOAD_LOADER.len()).as_str(),
    );
    write_progress(&mut filesystem, "EFI/BOOT/BOOTX64.EFI", PAYLOAD_LOADER, bytes, total_bytes, progress)?;
    bytes += PAYLOAD_LOADER.len() as u64;
    files += 1;

    note(log, "writing EFI/CreamOS/InstallCreamOS.efi");
    write_progress(&mut filesystem, "EFI/CreamOS/InstallCreamOS.efi", PAYLOAD_LOADER, bytes, total_bytes, progress)?;
    bytes += PAYLOAD_LOADER.len() as u64;
    files += 1;

    note(log, "writing EFI/CreamOS/LiveCreamOS.efi");
    write_progress(&mut filesystem, "EFI/CreamOS/LiveCreamOS.efi", PAYLOAD_LOADER, bytes, total_bytes, progress)?;
    bytes += PAYLOAD_LOADER.len() as u64;
    files += 1;

    note(log, "writing boot.json");
    write_progress(&mut filesystem, "boot.json", PAYLOAD_BOOT_JSON, bytes, total_bytes, progress)?;
    bytes += PAYLOAD_BOOT_JSON.len() as u64;
    files += 1;

    note(
        log,
        format!("writing kernel-x86_64 ({} bytes)", kernel.len()).as_str(),
    );
    write_progress(&mut filesystem, "kernel-x86_64", kernel, bytes, total_bytes, progress)?;
    bytes += kernel.len() as u64;
    files += 1;

    note(log, "writing INSTALL.TXT");
    let mut manifest = String::new();
    manifest.push_str("CreamOS installation\n");
    manifest.push_str("filesystem: FAT32\n");
    manifest.push_str(&format!("target sectors: {}\n", sectors));
    manifest.push_str(&format!("kernel bytes: {}\n", kernel.len()));
    manifest.push_str(&format!("launcher bytes: {}\n", PAYLOAD_LOADER.len()));
    manifest.push_str("boot entry: EFI/BOOT/BOOTX64.EFI\n");
    manifest.push_str("kernel path: kernel-x86_64\n");
    write_progress(&mut filesystem, "INSTALL.TXT", manifest.as_bytes(), bytes, total_bytes, progress)?;
    bytes += manifest.len() as u64;
    files += 1;

    // UEFI Shell 回退路径：固件没有启动项而落到 shell 时，自动拉起 CreamOS。
    let startup_nsh: &[u8] = br#"@echo -off
\EFI\BOOT\BOOTX64.EFI
"#;
    write_progress(&mut filesystem, "startup.nsh", startup_nsh, bytes, total_bytes, progress)?;
    bytes += startup_nsh.len() as u64;
    files += 1;

    progress(total_bytes, total_bytes);
    note(log, "verifying written files");
    verify_file(&mut filesystem, "EFI/BOOT/BOOTX64.EFI", PAYLOAD_LOADER)?;
    verify_file(&mut filesystem, "EFI/CreamOS/InstallCreamOS.efi", PAYLOAD_LOADER)?;
    verify_file(&mut filesystem, "EFI/CreamOS/LiveCreamOS.efi", PAYLOAD_LOADER)?;
    verify_file(&mut filesystem, "boot.json", PAYLOAD_BOOT_JSON)?;
    verify_file(&mut filesystem, "kernel-x86_64", kernel)?;
    verify_file(&mut filesystem, "INSTALL.TXT", manifest.as_bytes())?;
    verify_file(&mut filesystem, "startup.nsh", startup_nsh)?;

    note(
        log,
        format!("verified {} files, {} bytes", files, bytes).as_str(),
    );

    Ok(InstallReport {
        sectors,
        files,
        bytes,
    })
}
