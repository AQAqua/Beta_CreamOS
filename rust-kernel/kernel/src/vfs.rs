// vfs.rs
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::sync::Mutex;

pub type Inode = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    File,
    Directory,
    Device,
}

#[derive(Debug, Clone)]
pub struct Metadata {
    pub inode: Inode,
    pub file_type: FileType,
    pub size: usize,
    pub permissions: u16, // 例如 0o755 (八进制)
}

/// VFS 核心接口：所有文件系统（FAT16, FAT32, ext4, 内存盘等）都需要实现这个 Trait
pub trait FileSystem: Send + Sync {
    fn read(&self, inode: Inode, offset: usize, buf: &mut [u8]) -> Result<usize, &'static str>;
    fn write(&self, inode: Inode, offset: usize, buf: &[u8]) -> Result<usize, &'static str>;
    fn open(&self, path: &str) -> Result<Inode, &'static str>;
    fn close(&self, inode: Inode) -> Result<(), &'static str>;
    fn metadata(&self, inode: Inode) -> Result<Metadata, &'static str>;
}

/// 文件描述符
pub struct File {
    pub inode: Inode,
    pub offset: usize,
    pub fs: Arc<dyn FileSystem>,
}

impl File {
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, &'static str> {
        let bytes_read = self.fs.read(self.inode, self.offset, buf)?;
        self.offset += bytes_read;
        Ok(bytes_read)
    }

    pub fn write(&mut self, buf: &[u8]) -> Result<usize, &'static str> {
        let bytes_written = self.fs.write(self.inode, self.offset, buf)?;
        self.offset += bytes_written;
        Ok(bytes_written)
    }
}

/// 挂载点
struct MountPoint {
    path: String, // 例如 "/" 或 "/mnt/usb"
    fs: Arc<dyn FileSystem>,
}

pub struct Vfs {
    mounts: BTreeMap<String, Arc<dyn FileSystem>>,
}

impl Vfs {
    pub const fn new() -> Self {
        Self {
            mounts: BTreeMap::new(),
        }
    }

    /// 将实现了 FileSystem 的对象挂载到指定路径
    pub fn mount(&mut self, path: &str, fs: Arc<dyn FileSystem>) {
        self.mounts.insert(path.to_string(), fs);
        crate::serial::write_str("VFS: Mounted filesystem at ");
        crate::serial::write_str(path);
        crate::serial::write_str("\n");
    }

    /// 根据路径解析出对应的文件系统
    fn resolve<'a>(&'a self, path: &'a str) -> Result<(&'a Arc<dyn FileSystem>, &'a str), &'static str> {
        // 寻找最长匹配的挂载点（因为可能有 / 和 /mnt 两个挂载点）
        let mut best_match: Option<(&String, &Arc<dyn FileSystem>)> = None;
        for (mount_path, fs) in &self.mounts {
            if path.starts_with(mount_path) {
                if let Some((best_path, _)) = best_match {
                    if mount_path.len() > best_path.len() {
                        best_match = Some((mount_path, fs));
                    }
                } else {
                    best_match = Some((mount_path, fs));
                }
            }
        }

        if let Some((mount_path, fs)) = best_match {
            // 返回文件系统以及去除挂载点前缀的相对路径
            let relative_path = &path[mount_path.len()..];
            // 去掉开头的 /
            let relative_path = relative_path.trim_start_matches('/');
            Ok((fs, relative_path))
        } else {
            Err("No filesystem mounted for this path")
        }
    }

    /// 打开文件，返回文件描述符
    pub fn open(&self, path: &str, _flags: u32) -> Result<File, &'static str> {
        let (fs, rel_path) = self.resolve(path)?;
        let inode = fs.open(rel_path)?;
        Ok(File {
            inode,
            offset: 0,
            fs: fs.clone(),
        })
    }

    /// 列出目录下的文件（通用接口，由具体实现扩展）
    pub fn list_mounts(&self) -> Vec<String> {
        self.mounts.keys().cloned().collect()
    }
}

pub static VFS: Mutex<Vfs> = Mutex::new(Vfs::new());

// ============================================================================
// 适配器：将现有存储层包装为 VFS 文件系统
// ============================================================================

/// FAT16 适配器：封装 storage 模块中的 FAT16 文件系统
pub struct Fat16Adapter;

impl FileSystem for Fat16Adapter {
    fn read(&self, _inode: Inode, _offset: usize, _buf: &mut [u8]) -> Result<usize, &'static str> {
        // FAT16 通过路径访问，不通过 inode 直接读取
        Err("FAT16 adapter: use path-based open/read")
    }

    fn write(&self, _inode: Inode, _offset: usize, _buf: &[u8]) -> Result<usize, &'static str> {
        Err("Not implemented for FAT16 adapter yet")
    }

    fn open(&self, path: &str) -> Result<Inode, &'static str> {
        // 验证文件是否存在
        let mut buf = [0u8; 4096];
        match crate::storage::read_file(path, &mut buf) {
            Ok(Some(len)) => Ok(len as Inode),
            Ok(None) => Err("File not found"),
            Err(e) => Err(e),
        }
    }

    fn close(&self, _inode: Inode) -> Result<(), &'static str> { Ok(()) }

    fn metadata(&self, _inode: Inode) -> Result<Metadata, &'static str> {
        Err("Not implemented for FAT16 adapter yet")
    }
}

/// FAT32 适配器：封装 fat32 模块中的 FAT32 文件系统
pub struct Fat32Adapter;

impl FileSystem for Fat32Adapter {
    fn read(&self, _inode: Inode, _offset: usize, _buf: &mut [u8]) -> Result<usize, &'static str> {
        Err("FAT32 adapter: use path-based open/read")
    }

    fn write(&self, _inode: Inode, _offset: usize, _buf: &[u8]) -> Result<usize, &'static str> {
        Err("Not implemented for FAT32 adapter yet")
    }

    fn open(&self, path: &str) -> Result<Inode, &'static str> {
        let mut buf = [0u8; 4096];
        match crate::fat32::fat32_read_file(path, &mut buf) {
            Ok(Some(len)) => Ok(len as Inode),
            Ok(None) => Err("File not found"),
            Err(e) => Err(e),
        }
    }

    fn close(&self, _inode: Inode) -> Result<(), &'static str> { Ok(()) }

    fn metadata(&self, _inode: Inode) -> Result<Metadata, &'static str> {
        Err("Not implemented for FAT32 adapter yet")
    }
}

/// ext4 适配器：封装 ext4 模块中的 ext4 文件系统
pub struct Ext4Adapter;

impl FileSystem for Ext4Adapter {
    fn read(&self, _inode: Inode, _offset: usize, _buf: &mut [u8]) -> Result<usize, &'static str> {
        Err("ext4 adapter: use path-based open/read")
    }

    fn write(&self, _inode: Inode, _offset: usize, _buf: &[u8]) -> Result<usize, &'static str> {
        Err("Not implemented for ext4 adapter yet")
    }

    fn open(&self, path: &str) -> Result<Inode, &'static str> {
        let mut buf = [0u8; 4096];
        match crate::ext4::ext4_read_file(path, &mut buf) {
            Ok(Some(len)) => Ok(len as Inode),
            Ok(None) => Err("File not found"),
            Err(e) => Err(e),
        }
    }

    fn close(&self, _inode: Inode) -> Result<(), &'static str> { Ok(()) }

    fn metadata(&self, _inode: Inode) -> Result<Metadata, &'static str> {
        Err("Not implemented for ext4 adapter yet")
    }
}

// ============================================================================
// VFS 写入与删除
// ============================================================================

impl Vfs {
    /// 返回负责该路径的挂载点、文件系统以及去除挂载点前缀后的相对路径。
    fn mount_and_path<'a>(
        &'a self,
        path: &'a str,
    ) -> Result<(&'a str, &'a Arc<dyn FileSystem>, &'a str), &'static str> {
        let mut best: Option<(&str, &Arc<dyn FileSystem>)> = None;
        for (mount_path, fs) in &self.mounts {
            if !path.starts_with(mount_path.as_str()) {
                continue;
            }
            if best.is_none_or(|(current, _)| mount_path.len() > current.len()) {
                best = Some((mount_path.as_str(), fs));
            }
        }
        let (mount_path, fs) = best.ok_or("No filesystem mounted for this path")?;
        let relative_path = path[mount_path.len()..].trim_start_matches('/');
        Ok((mount_path, fs, relative_path))
    }

    /// 创建或覆盖文件。ext4 目前以只读方式挂载。
    pub fn create(&self, path: &str, contents: &[u8]) -> Result<(), &'static str> {
        let (mount_path, _fs, relative_path) = self.mount_and_path(path)?;
        if relative_path.is_empty() {
            return Err("Cannot create a file at a mount point");
        }
        match mount_path {
            "/" => {
                if !crate::storage::filesystem_ready() {
                    return Err("FAT16 filesystem is not mounted");
                }
                crate::storage::write_file(relative_path, contents)
            }
            "/fat32" => {
                if !crate::fat32::fat32_is_mounted() {
                    return Err("FAT32 filesystem is not mounted");
                }
                crate::fat32::fat32_write_file(relative_path, contents)
            }
            "/ext4" => Err("ext4 is mounted read-only"),
            _ => Err("Filesystem does not support file creation"),
        }
    }

    /// 删除文件。ext4 目前以只读方式挂载。
    pub fn remove(&self, path: &str) -> Result<(), &'static str> {
        let (mount_path, _fs, relative_path) = self.mount_and_path(path)?;
        if relative_path.is_empty() {
            return Err("Refusing to delete a mount point");
        }
        match mount_path {
            "/" => {
                if !crate::storage::filesystem_ready() {
                    return Err("FAT16 filesystem is not mounted");
                }
                crate::storage::delete_file(relative_path)
            }
            "/fat32" => {
                if !crate::fat32::fat32_is_mounted() {
                    return Err("FAT32 filesystem is not mounted");
                }
                crate::fat32::fat32_delete_file(relative_path)
            }
            "/ext4" => Err("ext4 is mounted read-only"),
            _ => Err("Filesystem does not support deletion"),
        }
    }

    /// 已挂载的文件系统列表，供 Files 应用展示挂载点。
    pub fn mounts(&self) -> Vec<(String, bool)> {
        self.mounts
            .iter()
            .map(|(path, _)| {
                let writable = match path.as_str() {
                    "/" => crate::storage::fat16_is_mounted(),
                    "/fat32" => crate::fat32::fat32_is_mounted(),
                    _ => false,
                };
                (path.clone(), writable)
            })
            .collect()
    }

    /// 整个文件读出（上限 256 KiB），供复制/重命名/预览使用。
    pub fn read_all(&self, path: &str) -> Result<Vec<u8>, &'static str> {
        let (mount_path, _fs, relative_path) = self.mount_and_path(path)?;
        if relative_path.is_empty() {
            return Err("Is a mount point");
        }
        // FAT16/FAT32 的 FileSystem trait 实现还是桩，走各自的路径式读取接口。
        let mut buffer = alloc::vec![0u8; 64 * 1024];
        let read = match mount_path {
            "/" => crate::storage::read_file(relative_path, &mut buffer),
            "/fat32" => crate::fat32::fat32_read_file(relative_path, &mut buffer),
            "/ext4" => Err("ext4 is mounted read-only"),
            _ => Err("Filesystem does not support path reads"),
        }?;
        match read {
            Some(length) => {
                buffer.truncate(length.min(buffer.len()));
                Ok(buffer)
            }
            None => Err("File not found"),
        }
    }

    pub fn exists(&self, path: &str) -> bool {
        self.open(path, 0).is_ok()
    }

    /// 复制：读出内容后写到目标路径，返回字节数。
    pub fn copy(&self, from: &str, to: &str) -> Result<usize, &'static str> {
        let data = self.read_all(from)?;
        self.create(to, &data)?;
        Ok(data.len())
    }

    /// 重命名。FAT16/FAT32 没有原生 rename，所以是「读出 → 写新 → 删旧」；
    /// 不是原子操作，中途失败可能留下两个文件。
    pub fn rename(&self, from: &str, to: &str) -> Result<usize, &'static str> {
        let data = self.read_all(from)?;
        self.create(to, &data)?;
        self.remove(from)?;
        Ok(data.len())
    }

    /// stat：返回 (类型名, 字节数)。
    pub fn stat(&self, path: &str) -> Result<(&'static str, usize), &'static str> {
        let size = self.read_all(path)?.len();
        Ok(("file", size))
    }
}
