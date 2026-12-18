//! mmap.rs — 文件映射、共享内存与动态库系统调用。
//!
//! 三组系统调用（编号接在 `userland::abi` 之后）：
//!
//! | 号 | 名称          | 入参                                   | 返回                     |
//! |----|---------------|----------------------------------------|--------------------------|
//! | 7  | SYS_MMAP_FILE | rdi=路径指针(NUL 结尾), rsi=长度, rdx=flags | 映射地址，失败 u64::MAX |
//! | 8  | SYS_MSYNC     | rdi=地址, rsi=长度                     | 回写的映射数             |
//! | 9  | SYS_MUNMAP    | rdi=地址                               | 0 / u64::MAX             |
//! | 10 | SYS_SHM_OPEN  | rdi=名字指针, rsi=字节数               | 区域 id                  |
//! | 11 | SYS_SHM_MAP   | rdi=区域 id                            | 映射地址                 |
//! | 12 | SYS_DLOPEN    | rdi=库名指针                           | 装载基址（handle）       |
//! | 13 | SYS_DLSYM     | rdi=handle, rsi=符号名指针             | 符号地址                 |
//!
//! `flags`：bit0 = MAP_SHARED（写回文件）；0 = MAP_PRIVATE。
//!
//! 共享内存区域由全局注册表持有物理页，多个进程各自把它映射到自己的
//! `vm::SHM_BASE` 窗口——因此同一物理页会同时出现在多个进程的页表里。

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};
use spin::Mutex;

use crate::userland::SyscallFrame;
use crate::vm::{self, Page, Region, RegionKind, Space, PAGE_SIZE};

pub const SYS_MMAP_FILE: u64 = 7;
pub const SYS_MSYNC: u64 = 8;
pub const SYS_MUNMAP: u64 = 9;
pub const SYS_SHM_OPEN: u64 = 10;
pub const SYS_SHM_MAP: u64 = 11;
pub const SYS_DLOPEN: u64 = 12;
pub const SYS_DLSYM: u64 = 13;

const MAP_SHARED: u64 = 1;

struct ShmRegion {
    id: u32,
    name: String,
    len: usize,
    pages: Vec<Box<Page>>,
    phys: Vec<u64>,
    attaches: u32,
}

static SHM: Mutex<Vec<Option<ShmRegion>>> = Mutex::new(Vec::new());
/// 已释放区域的摘要，供 `shm` 命令在会话结束后仍能展示「同一物理帧被两个进程映射」。
static SHM_HISTORY: Mutex<Vec<String>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

/// 创建一个共享内存区域；同名区域直接复用（返回已有 id）。
fn shm_open(space: &mut Space, name: String, size: usize) -> Result<u32, &'static str> {
    let mut registry = SHM.lock();
    if let Some(existing) = registry
        .iter()
        .flatten()
        .find(|region| region.name == name)
    {
        return Ok(existing.id);
    }
    if size == 0 {
        return Err("shared memory size must be non-zero");
    }
    let pages_count = (size + PAGE_SIZE - 1) / PAGE_SIZE;
    if pages_count > 1024 {
        return Err("shared memory region is too large (4 MiB max)");
    }
    let mut pages = Vec::with_capacity(pages_count);
    let mut phys = Vec::with_capacity(pages_count);
    for _ in 0..pages_count {
        let page = vm::zeroed_page();
        let virtual_address = &*page as *const Page as u64;
        let physical = space
            .translate(virtual_address)
            .ok_or("cannot translate a shared page")?;
        pages.push(page);
        phys.push(physical);
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    registry.push(Some(ShmRegion {
        id,
        name,
        len: pages_count * PAGE_SIZE,
        pages,
        phys,
        attaches: 0,
    }));
    Ok(id)
}

/// 把已有的共享内存区域映射进当前进程。
fn shm_map(space: &mut Space, id: u32) -> Result<u64, &'static str> {
    let mut registry = SHM.lock();
    let region = registry
        .iter_mut()
        .flatten()
        .find(|region| region.id == id)
        .ok_or("shared memory region does not exist")?;
    let base = space.next_shm;
    let end = base
        .checked_add(region.len as u64)
        .ok_or("shared memory address overflow")?;
    if end > vm::SHM_LIMIT {
        return Err("shared memory window exhausted");
    }
    let physical = region.phys.clone();
    space.next_shm = end;
    space.map_shared_pages(base, &physical, true, id)?;
    region.attaches = region.attaches.saturating_add(1);
    Ok(base)
}

/// 进程退出时把附加计数还回去；最后一个附加者离开时释放物理页。
pub fn detach_shm(id: u32) {
    let mut registry = SHM.lock();
    let Some(slot) = registry
        .iter_mut()
        .find(|region| region.as_ref().map_or(false, |region| region.id == id))
    else {
        return;
    };
    if let Some(region) = slot {
        region.attaches = region.attaches.saturating_sub(1);
        if region.attaches == 0 {
            let mut phys = String::new();
            for (index, physical) in region.phys.iter().enumerate() {
                if index > 0 {
                    phys.push(',');
                }
                phys.push_str(&alloc::format!("0x{:x}", physical));
            }
            SHM_HISTORY.lock().push(alloc::format!(
                "shm(closed) id={} name={} size={} bytes frames={}",
                region.id,
                region.name,
                region.len,
                phys
            ));
            *slot = None;
        }
    }
}

fn mmap_file(
    space: &mut Space,
    path: String,
    length: usize,
    shared: bool,
) -> Result<u64, &'static str> {
    let data = crate::VFS.lock().read_all(&path)?;
    let file_len = data.len();
    let length = if length == 0 { file_len } else { length };
    if length == 0 {
        return Err("cannot map an empty file");
    }
    if length > 4 * 1024 * 1024 {
        return Err("file mapping is limited to 4 MiB");
    }
    let pages = (length + PAGE_SIZE - 1) / PAGE_SIZE;
    let base = space.next_mmap;
    let end = base
        .checked_add((pages * PAGE_SIZE) as u64)
        .ok_or("mmap address overflow")?;
    if end > vm::MMAP_LIMIT {
        return Err("mmap window exhausted");
    }

    let mut phys = Vec::with_capacity(pages);
    for index in 0..pages {
        let (physical, _) = space.alloc_page()?;
        space.map_page(base + (index * PAGE_SIZE) as u64, physical, true, false)?;
        phys.push(physical);
    }
    vm::flush_tlb();

    // 文件内容按页写入；页尾保持为零，回写时只写原始文件长度。
    let mut offset = 0usize;
    while offset < data.len() {
        let amount = core::cmp::min(PAGE_SIZE, data.len() - offset);
        space.write(base + offset as u64, &data[offset..offset + amount])?;
        offset += amount;
    }

    space.next_mmap = end;
    space.regions.push(Region {
        base,
        len: (pages * PAGE_SIZE) as u64,
        kind: RegionKind::File,
        writable: true,
        executable: false,
        path: Some(path),
        file_len,
        shared,
        phys,
        shm_id: None,
    });
    Ok(base)
}

fn msync(space: &mut Space, address: u64, length: usize) -> Result<u32, &'static str> {
    let end = address.saturating_add(length as u64);
    let targets: Vec<(String, u64, usize)> = space
        .regions
        .iter()
        .filter(|region| {
            region.kind == RegionKind::File
                && region.shared
                && address < region.end()
                && end > region.base
        })
        .map(|region| {
            (
                region.path.clone().unwrap_or_default(),
                region.base,
                region.file_len,
            )
        })
        .collect();
    let mut flushed = 0u32;
    for (path, base, file_len) in targets {
        if path.is_empty() || file_len == 0 {
            continue;
        }
        let mut data = alloc::vec![0u8; file_len];
        space.read_into(base, &mut data)?;
        crate::VFS.lock().create(&path, &data)?;
        flushed += 1;
    }
    Ok(flushed)
}

fn dlopen(space: &mut Space, name: &str) -> Result<u64, &'static str> {
    if let Some((_, base)) = space.libraries.iter().find(|(existing, _)| existing == name) {
        return Ok(*base);
    }
    let image = crate::dylib::image_for(name)?;
    crate::dylib::load_shared(space, &image, name)
}

/// 处理 mmap / shm / dylib 系统调用。返回 `Some(0)` 表示已处理，`None` 表示
/// 不是本模块的调用（交回 `proc::syscall`）。
pub fn dispatch(space: &mut Space, frame: &mut SyscallFrame) -> Option<u64> {
    let result: Result<u64, &'static str> = match frame.rax {
        SYS_MMAP_FILE => {
            let path = space.read_c_string(frame.rdi, 256);
            match path {
                Ok(path) => mmap_file(space, path, frame.rsi as usize, frame.rdx & MAP_SHARED != 0),
                Err(error) => Err(error),
            }
        }
        SYS_MSYNC => msync(space, frame.rdi, frame.rsi as usize).map(|count| count as u64),
        SYS_MUNMAP => {
            if space.unmap(frame.rdi) {
                Ok(0)
            } else {
                Err("munmap: no mapping starts at that address")
            }
        }
        SYS_SHM_OPEN => {
            let name = space.read_c_string(frame.rdi, 64);
            match name {
                Ok(name) => shm_open(space, name, frame.rsi as usize).map(|id| id as u64),
                Err(error) => Err(error),
            }
        }
        SYS_SHM_MAP => shm_map(space, frame.rdi as u32),
        SYS_DLOPEN => {
            let name = space.read_c_string(frame.rdi, 128);
            match name {
                Ok(name) => dlopen(space, &name),
                Err(error) => Err(error),
            }
        }
        SYS_DLSYM => {
            let name = space.read_c_string(frame.rsi, 128);
            match name {
                Ok(name) => crate::dylib::resolve_symbol(space, frame.rdi, &name)
                    .ok_or("dlsym: symbol not found"),
                Err(error) => Err(error),
            }
        }
        _ => return None,
    };
    match result {
        Ok(value) => frame.rax = value,
        Err(error) => {
            crate::serial::write_str("mmap: syscall failed: ");
            crate::serial::write_str(error);
            crate::serial::write_str("\n");
            frame.rax = u64::MAX;
        }
    }
    Some(0)
}

/// 控制台 `shm` 命令用：打印共享内存区域表。
pub fn shm_report() -> Vec<String> {
    let registry = SHM.lock();
    let mut lines = Vec::new();
    let mut count = 0;
    for region in registry.iter().flatten() {
        count += 1;
        let mut line = alloc::format!(
            "shm id={} name={} size={} bytes attaches={} phys=",
            region.id,
            region.name,
            region.len,
            region.attaches
        );
        for (index, physical) in region.phys.iter().enumerate() {
            if index > 0 {
                line.push(',');
            }
            line.push_str(&alloc::format!("0x{:x}", physical));
        }
        lines.push(line);
    }
    if count == 0 {
        lines.push(String::from("shm: no shared memory regions are attached right now"));
    }
    for line in SHM_HISTORY.lock().iter() {
        lines.push(line.clone());
    }
    lines
}
