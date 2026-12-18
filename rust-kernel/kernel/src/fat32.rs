// FAT32 Filesystem Implementation for no_std
use alloc::vec;
use alloc::vec::Vec;
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use core::sync::atomic::{AtomicU64, Ordering};
use crate::storage::{read_sector, write_sector, SECTOR_SIZE};

const FAT32_EOC: u32 = 0x0FFFFFF8;
const FAT32_FREE: u32 = 0x00000000;
const FAT32_BAD: u32 = 0x0FFFFFF7;

#[derive(Clone, Copy)]
pub struct Fat32FileInfo {
    pub name: [u8; 256],
    pub name_length: usize,
    pub size: u64,
    pub is_dir: bool,
    pub first_cluster: u32,
}

impl Fat32FileInfo {
    pub const fn empty() -> Self {
        Self {
            name: [0; 256],
            name_length: 0,
            size: 0,
            is_dir: false,
            first_cluster: 0,
        }
    }
}

#[derive(Clone)]
pub struct Fat32BootSector {
    bytes_per_sector: u16,
    sectors_per_cluster: u8,
    reserved_sectors: u16,
    fat_count: u8,
    root_entries: u16,
    total_sectors_16: u16,
    media: u8,
    sectors_per_fat_16: u16,
    sectors_per_track: u16,
    heads: u16,
    hidden_sectors: u32,
    total_sectors_32: u32,
    sectors_per_fat_32: u32,
    flags: u16,
    version: u16,
    root_cluster: u32,
    fs_info_sector: u16,
    backup_boot_sector: u16,
    drive_number: u8,
    current_head: u8,
    signature: u8,
    volume_id: u32,
    volume_label: [u8; 11],
    fs_type: [u8; 8],
}

impl Fat32BootSector {
    pub fn read(sector: u64) -> Result<Self, &'static str> {
        let mut boot = [0u8; SECTOR_SIZE];
        vol_read_sector(sector, &mut boot)?;

        if boot[510..512] != [0x55, 0xAA] {
            return Err("Invalid boot signature");
        }

        if boot[11..13] != (SECTOR_SIZE as u16).to_le_bytes() {
            return Err("Unsupported sector size");
        }

        let root_entries = u16::from_le_bytes([boot[17], boot[18]]);
        if root_entries != 0 {
            return Err("Not a FAT32 volume (root entries != 0)");
        }

        let total_sectors_16 = u16::from_le_bytes([boot[19], boot[20]]);
        let total_sectors_32 = u32::from_le_bytes([boot[32], boot[33], boot[34], boot[35]]);

        let sectors_per_fat_16 = u16::from_le_bytes([boot[22], boot[23]]);
        let sectors_per_fat_32 = u32::from_le_bytes([boot[36], boot[37], boot[38], boot[39]]);

        if sectors_per_fat_16 != 0 || sectors_per_fat_32 == 0 {
            return Err("Not a FAT32 volume");
        }

        let fs_type = &boot[82..90];
        if fs_type != b"FAT32   " && fs_type != b"FAT32  " {
            return Err("Not a FAT32 volume (wrong FS type)");
        }

        Ok(Self {
            bytes_per_sector: u16::from_le_bytes([boot[11], boot[12]]),
            sectors_per_cluster: boot[13],
            reserved_sectors: u16::from_le_bytes([boot[14], boot[15]]),
            fat_count: boot[16],
            root_entries,
            total_sectors_16,
            media: boot[21],
            sectors_per_fat_16,
            sectors_per_track: u16::from_le_bytes([boot[24], boot[25]]),
            heads: u16::from_le_bytes([boot[26], boot[27]]),
            hidden_sectors: u32::from_le_bytes([boot[28], boot[29], boot[30], boot[31]]),
            total_sectors_32,
            sectors_per_fat_32,
            flags: u16::from_le_bytes([boot[40], boot[41]]),
            version: u16::from_le_bytes([boot[42], boot[43]]),
            root_cluster: u32::from_le_bytes([boot[44], boot[45], boot[46], boot[47]]),
            fs_info_sector: u16::from_le_bytes([boot[48], boot[49]]),
            backup_boot_sector: u16::from_le_bytes([boot[50], boot[51]]),
            drive_number: boot[64],
            current_head: boot[65],
            signature: boot[66],
            volume_id: u32::from_le_bytes([boot[67], boot[68], boot[69], boot[70]]),
            volume_label: boot[71..82].try_into().unwrap(),
            fs_type: boot[82..90].try_into().unwrap(),
        })
    }
}

pub struct Fat32DirEntry {
    name: [u8; 11],
    attrs: u8,
    nt_res: u8,
    create_time_tenth: u8,
    create_time: u16,
    create_date: u16,
    last_access_date: u16,
    first_cluster_high: u16,
    write_time: u16,
    write_date: u16,
    first_cluster_low: u16,
    file_size: u32,
}

impl Fat32DirEntry {
    fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self {
            name: bytes[0..11].try_into().unwrap(),
            attrs: bytes[11],
            nt_res: bytes[12],
            create_time_tenth: bytes[13],
            create_time: u16::from_le_bytes([bytes[14], bytes[15]]),
            create_date: u16::from_le_bytes([bytes[16], bytes[17]]),
            last_access_date: u16::from_le_bytes([bytes[18], bytes[19]]),
            first_cluster_high: u16::from_le_bytes([bytes[20], bytes[21]]),
            write_time: u16::from_le_bytes([bytes[22], bytes[23]]),
            write_date: u16::from_le_bytes([bytes[24], bytes[25]]),
            first_cluster_low: u16::from_le_bytes([bytes[26], bytes[27]]),
            file_size: u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]),
        }
    }

    fn to_bytes(&self) -> [u8; 32] {
        let mut bytes = [0u8; 32];
        bytes[0..11].copy_from_slice(&self.name);
        bytes[11] = self.attrs;
        bytes[12] = self.nt_res;
        bytes[13] = self.create_time_tenth;
        bytes[14..16].copy_from_slice(&self.create_time.to_le_bytes());
        bytes[16..18].copy_from_slice(&self.create_date.to_le_bytes());
        bytes[18..20].copy_from_slice(&self.last_access_date.to_le_bytes());
        bytes[20..22].copy_from_slice(&self.first_cluster_high.to_le_bytes());
        bytes[22..24].copy_from_slice(&self.write_time.to_le_bytes());
        bytes[24..26].copy_from_slice(&self.write_date.to_le_bytes());
        bytes[26..28].copy_from_slice(&self.first_cluster_low.to_le_bytes());
        bytes[28..32].copy_from_slice(&self.file_size.to_le_bytes());
        bytes
    }

    fn first_cluster(&self) -> u32 {
        ((self.first_cluster_high as u32) << 16) | (self.first_cluster_low as u32)
    }

    fn set_first_cluster(&mut self, cluster: u32) {
        self.first_cluster_high = (cluster >> 16) as u16;
        self.first_cluster_low = (cluster & 0xFFFF) as u16;
    }

    fn is_long_name(&self) -> bool {
        self.attrs == 0x0F
    }

    fn is_deleted(&self) -> bool {
        self.name[0] == 0xE5
    }

    fn is_empty(&self) -> bool {
        self.name[0] == 0x00
    }

    fn is_volume_id(&self) -> bool {
        self.attrs & 0x08 != 0
    }
}

#[derive(Clone)]
pub struct Fat32LongNameEntry {
    order: u8,
    name1: [u8; 10],
    attrs: u8,
    type_: u8,
    checksum: u8,
    name2: [u8; 12],
    first_cluster_low: u16,
    name3: [u8; 4],
}

impl Fat32LongNameEntry {
    fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self {
            order: bytes[0],
            name1: bytes[1..11].try_into().unwrap(),
            attrs: bytes[11],
            type_: bytes[12],
            checksum: bytes[13],
            name2: bytes[14..26].try_into().unwrap(),
            first_cluster_low: u16::from_le_bytes([bytes[26], bytes[27]]),
            name3: bytes[28..32].try_into().unwrap(),
        }
    }
}

pub struct Fat32Filesystem {
    boot: Fat32BootSector,
    fat_start: u32,
    data_start: u32,
    cluster_size: u32,
    total_clusters: u32,
    fat_cache: Vec<u32>,
    fat_dirty: bool,
}

impl Fat32Filesystem {
    pub fn mount() -> Result<Self, &'static str> {
        let boot = Fat32BootSector::read(0)?;
        if boot.sectors_per_cluster == 0
            || !boot.sectors_per_cluster.is_power_of_two()
            || boot.sectors_per_cluster > 128
            || boot.reserved_sectors == 0
            || boot.fat_count == 0
            || boot.fat_count > 2
            || boot.sectors_per_fat_32 == 0
            || boot.sectors_per_fat_32 > 4096
            || boot.total_sectors_32 == 0
        {
            return Err("Not a FAT32 volume (invalid BPB)");
        }

        let fat_start = boot.reserved_sectors as u32;
        let fat_sectors = boot.sectors_per_fat_32 * boot.fat_count as u32;
        let data_start = fat_start + fat_sectors;

        let total_data_sectors = boot.total_sectors_32 - data_start;
        let total_clusters = total_data_sectors / boot.sectors_per_cluster as u32;

        if total_clusters < 65525 {
            return Err("Volume too small for FAT32");
        }

        let fat_size = boot.sectors_per_fat_32 as usize * SECTOR_SIZE;
        let mut fat_cache = Vec::with_capacity(fat_size / 4);
        fat_cache.resize(fat_size / 4, 0);

        let mut fat_bytes = vec![0u8; fat_size];
        let mut fat_offset = 0usize;
        while fat_offset < fat_bytes.len() {
            let sectors_left = (fat_bytes.len() - fat_offset) / SECTOR_SIZE;
            let batch = sectors_left.min(8).max(1);
            let start = fat_start as usize + fat_offset / SECTOR_SIZE;
            vol_read_sector(start as u64, &mut fat_bytes[fat_offset..fat_offset + batch * SECTOR_SIZE])?;
            fat_offset += batch * SECTOR_SIZE;
        }

        for (i, entry) in fat_cache.iter_mut().enumerate() {
            let offset = i * 4;
            *entry = u32::from_le_bytes([
                fat_bytes[offset],
                fat_bytes[offset + 1],
                fat_bytes[offset + 2],
                fat_bytes[offset + 3],
            ]) & 0x0FFFFFFF;
        }

        if fat_cache.len() >= 2 {
            fat_cache[0] = (boot.media as u32) | 0xFFFFFFF0;
            fat_cache[1] = FAT32_EOC;
        }

        Ok(Self {
            boot: boot.clone(),
            fat_start,
            data_start,
            cluster_size: boot.sectors_per_cluster as u32,
            total_clusters,
            fat_cache,
            fat_dirty: false,
        })
    }

    pub fn cluster_to_sector(&self, cluster: u32) -> u32 {
        self.data_start + (cluster - 2) * self.cluster_size
    }

    pub fn read_cluster(&self, cluster: u32, output: &mut [u8]) -> Result<(), &'static str> {
        if cluster < 2 || cluster > self.total_clusters + 1 {
            return Err("Invalid cluster number");
        }

        let start_sector = self.cluster_to_sector(cluster);
        let mut offset = 0;
        for i in 0..self.cluster_size {
            if offset >= output.len() {
                break;
            }
            let mut sector = [0u8; SECTOR_SIZE];
            vol_read_sector((start_sector + i) as u64, &mut sector)?;
            let count = (output.len() - offset).min(SECTOR_SIZE);
            output[offset..offset + count].copy_from_slice(&sector[..count]);
            offset += count;
        }
        Ok(())
    }

    pub fn write_cluster(&mut self, cluster: u32, data: &[u8]) -> Result<(), &'static str> {
        if cluster < 2 || cluster > self.total_clusters + 1 {
            return Err("Invalid cluster number");
        }

        let start_sector = self.cluster_to_sector(cluster);
        let cluster_bytes = self.cluster_size as usize * SECTOR_SIZE;
        if data.len() >= cluster_bytes {
            return vol_write_sector(start_sector as u64, &data[..cluster_bytes]);
        }
        let mut offset = 0;
        for i in 0..self.cluster_size {
            let mut sector = [0u8; SECTOR_SIZE];
            let count = (data.len() - offset).min(SECTOR_SIZE);
            if count > 0 {
                sector[..count].copy_from_slice(&data[offset..offset + count]);
                offset += count;
            }
            vol_write_sector((start_sector + i) as u64, &sector)?;
            if offset >= data.len() {
                break;
            }
        }
        Ok(())
    }

    pub fn get_fat_entry(&self, cluster: u32) -> u32 {
        if cluster < self.fat_cache.len() as u32 {
            self.fat_cache[cluster as usize]
        } else {
            FAT32_FREE
        }
    }

    pub fn set_fat_entry(&mut self, cluster: u32, value: u32) -> Result<(), &'static str> {
        if cluster < self.fat_cache.len() as u32 {
            self.fat_cache[cluster as usize] = value & 0x0FFFFFFF;
            self.fat_dirty = true;
            Ok(())
        } else {
            Err("Cluster index out of bounds")
        }
    }

    pub fn alloc_cluster(&mut self) -> Result<u32, &'static str> {
        // 从"下一个空闲簇"提示位开始轮转扫描（FSInfo 的 next-free 语义），
        // 命中后把提示推进到该簇之后，避免每次都从 2 号簇线性扫全表。
        let len = self.fat_cache.len() as u32;
        if len <= 2 {
            return Err("No free clusters");
        }
        let hint = NEXT_FREE_HINT
            .load(core::sync::atomic::Ordering::Acquire)
            .max(2);
        let span = len - 2;
        for offset in 0..span {
            let cluster = 2 + ((hint - 2 + offset) % span);
            if self.fat_cache[cluster as usize] == FAT32_FREE {
                self.set_fat_entry(cluster, FAT32_EOC)?;
                NEXT_FREE_HINT.store(cluster + 1, core::sync::atomic::Ordering::Release);
                return Ok(cluster);
            }
        }
        Err("No free clusters")
    }

    pub fn free_cluster_chain(&mut self, first: u32) -> Result<(), &'static str> {
        let mut cluster = first;
        for _ in 0..self.total_clusters {
            if cluster < 2 || cluster > self.total_clusters + 1 {
                break;
            }
            let next = self.get_fat_entry(cluster);
            self.set_fat_entry(cluster, FAT32_FREE)?;
            if next >= FAT32_EOC || next == FAT32_BAD {
                break;
            }
            cluster = next;
        }
        Ok(())
    }

    // ===== 簇级分配与回收：簇位图统计 / 连续分配 / FSInfo 同步 ==============
    //
    // FAT32 没有独立的簇位图：FAT 表自身既是链也是位图（值为 FREE 即空闲）。
    // 下面把 FAT 缓存投影成与 ext4 块位图同构的统计结构，并补上连续分配与
    // FSInfo 回写，让"剩余空间 / 碎片"变成可量化、可断言的数字。

    /// 扫描 FAT 缓存，得出空闲/占用/坏簇、连续空闲段数量与最长空闲段。
    pub fn cluster_stats(&self) -> ClusterStats {
        let mut stats = ClusterStats::default();
        stats.total = self.total_clusters;
        let mut run = 0u32;
        let mut best = 0u32;
        let mut runs = 0u32;
        // FAT 表通常比数据区大，尾部是对齐填充（恒为 0 = FREE），不能算进空闲簇。
        let last = (self.total_clusters + 2).min(self.fat_cache.len() as u32);
        for cluster in 2..last {
            let value = self.fat_cache[cluster as usize];
            if value == FAT32_FREE {
                stats.free += 1;
                run += 1;
            } else {
                if value == FAT32_BAD {
                    stats.bad += 1;
                } else {
                    stats.used += 1;
                }
                if run > 0 {
                    runs += 1;
                    if run > best {
                        best = run;
                    }
                    run = 0;
                }
            }
        }
        if run > 0 {
            runs += 1;
            if run > best {
                best = run;
            }
        }
        stats.free_runs = runs;
        stats.largest_free_run = best;
        stats
    }

    /// 沿 FAT 链数簇，遇到空闲项、坏簇或越界即停（防御被破坏的链）。
    pub fn chain_length(&self, first: u32) -> u32 {
        let mut count = 0u32;
        let mut cluster = first;
        while count < self.total_clusters {
            if cluster < 2 || cluster > self.total_clusters + 1 {
                break;
            }
            let value = self.get_fat_entry(cluster);
            if value == FAT32_FREE {
                break;
            }
            count += 1;
            if value >= FAT32_EOC || value == FAT32_BAD {
                break;
            }
            cluster = value;
        }
        count
    }

    /// 连续分配：申请 `count` 个簇并把它们串成一条链，返回首簇号。
    /// 任何一个簇分配失败都会回滚已分配的链，避免半条链泄漏。
    pub fn alloc_cluster_run(&mut self, count: u32) -> Result<u32, &'static str> {
        if count == 0 {
            return Err("alloc_cluster_run: count must be >= 1");
        }
        let first = self.alloc_cluster()?;
        let mut previous = first;
        for _ in 1..count {
            match self.alloc_cluster() {
                Ok(next) => {
                    self.set_fat_entry(previous, next)?;
                    previous = next;
                }
                Err(error) => {
                    self.free_cluster_chain(first)?;
                    return Err(error);
                }
            }
        }
        Ok(first)
    }

    /// 读回 FSInfo 扇区里的 (空闲簇数, 下一个空闲簇)。
    pub fn read_fs_info(&self) -> Result<(u32, u32), &'static str> {
        let sector = self.boot.fs_info_sector;
        if sector == 0 || sector == 0xFFFF {
            return Err("FSInfo sector not present");
        }
        let mut buffer = [0u8; SECTOR_SIZE];
        vol_read_sector(sector as u64, &mut buffer)?;
        let free = u32::from_le_bytes([buffer[488], buffer[489], buffer[490], buffer[491]]);
        let next = u32::from_le_bytes([buffer[492], buffer[493], buffer[494], buffer[495]]);
        Ok((free, next))
    }

    /// 把空闲簇数与下一个空闲簇写回 FSInfo 扇区（偏移 488 / 492）。
    /// 规范里这两项只是"提示"，但主机侧工具（fsck.fat、系统挂载器）会读它们，
    /// 写实际值可以避免"卷上有空间却提示已满"。
    pub fn sync_fs_info(&mut self) -> Result<(), &'static str> {
        let sector = self.boot.fs_info_sector;
        if sector == 0 || sector == 0xFFFF {
            return Ok(());
        }
        let free = self.cluster_stats().free;
        let next = NEXT_FREE_HINT.load(core::sync::atomic::Ordering::Acquire);
        let mut buffer = [0u8; SECTOR_SIZE];
        vol_read_sector(sector as u64, &mut buffer)?;
        buffer[488..492].copy_from_slice(&free.to_le_bytes());
        buffer[492..496].copy_from_slice(&next.to_le_bytes());
        vol_write_sector(sector as u64, &buffer)
    }

    pub fn flush_fat(&mut self) -> Result<(), &'static str> {
        if !self.fat_dirty {
            return Ok(());
        }

        // 分批直接从 fat_cache 生成 FAT 扇区写出，避免一次性分配整张 FAT
        // （大卷上这张缓冲可达数百 KB，反复分配会把堆吃穿）。
        const BATCH_SECTORS: usize = 8;
        let mut buffer = vec![0u8; BATCH_SECTORS * SECTOR_SIZE];
        let entries_per_batch = BATCH_SECTORS * SECTOR_SIZE / 4;
        let total_entries = self.boot.sectors_per_fat_32 as usize * SECTOR_SIZE / 4;

        for copy in 0..self.boot.fat_count as u32 {
            let start = self.fat_start + copy * self.boot.sectors_per_fat_32;
            let mut entry_index = 0usize;
            let mut sector_offset = 0usize;
            while entry_index < total_entries {
                let take = (total_entries - entry_index).min(entries_per_batch);
                let mut slot = 0usize;
                while slot < take {
                    let value = self
                        .fat_cache
                        .get(entry_index + slot)
                        .copied()
                        .unwrap_or(0);
                    let offset = slot * 4;
                    buffer[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
                    slot += 1;
                }
                let sectors = (take * 4).div_ceil(SECTOR_SIZE);
                let end = sectors * SECTOR_SIZE;
                vol_write_sector((start as usize + sector_offset) as u64, &buffer[..end])?;
                entry_index += take;
                sector_offset += sectors;
            }
        }

        self.fat_dirty = false;
        // FAT 写完顺手同步 FSInfo 的空闲簇提示：主机侧工具读到的数字才和实际一致。
        self.sync_fs_info()?;
        Ok(())
    }

    pub fn find_entry(&self, cluster: u32, name: &str) -> Result<Option<(u32, u32, Fat32DirEntry)>, &'static str> {
        let mut long_name_parts: Vec<Fat32LongNameEntry> = Vec::new();
        let mut current_cluster = cluster;
        let mut sector_offset = 0;

        loop {
            let sector = self.cluster_to_sector(current_cluster) + sector_offset;
            let mut sector_data = [0u8; SECTOR_SIZE];
            vol_read_sector(sector as u64, &mut sector_data)?;

            for entry_offset in (0..SECTOR_SIZE).step_by(32) {
                let entry_bytes: [u8; 32] = sector_data[entry_offset..entry_offset + 32].try_into().unwrap();

                if entry_bytes[0] == 0x00 {
                    return Ok(None);
                }

                if entry_bytes[0] == 0xE5 {
                    long_name_parts.clear();
                    continue;
                }

                let entry = Fat32DirEntry::from_bytes(&entry_bytes);

                if entry.is_long_name() {
                    let lfn = Fat32LongNameEntry::from_bytes(&entry_bytes);
                    long_name_parts.push(lfn);
                    continue;
                }

                if entry.is_volume_id() {
                    long_name_parts.clear();
                    continue;
                }

                let full_name = if !long_name_parts.is_empty() {
                    self.build_long_name(&long_name_parts)
                } else {
                    self.format_short_name(&entry.name)
                };

                long_name_parts.clear();

                if full_name.eq_ignore_ascii_case(name) {
                    return Ok(Some((sector, entry_offset as u32, entry)));
                }
            }

            sector_offset += 1;
            if sector_offset >= self.cluster_size {
                sector_offset = 0;
                let next = self.get_fat_entry(current_cluster);
                if next >= FAT32_EOC {
                    break;
                }
                current_cluster = next;
            }
        }

        Ok(None)
    }

    pub fn build_long_name(&self, parts: &[Fat32LongNameEntry]) -> String {
        let mut name = String::new();
        let mut sorted = parts.to_vec();
        sorted.sort_by_key(|p| p.order & 0x3F);

        for part in sorted {
            for chunk in part.name1.chunks_exact(2) {
                let c = u16::from_le_bytes([chunk[0], chunk[1]]);
                if c != 0x0000 && c != 0xFFFF {
                    if let Some(c) = char::from_u32(c as u32) {
                        name.push(c);
                    }
                }
            }
            for chunk in part.name2.chunks_exact(2) {
                let c = u16::from_le_bytes([chunk[0], chunk[1]]);
                if c != 0x0000 && c != 0xFFFF {
                    if let Some(c) = char::from_u32(c as u32) {
                        name.push(c);
                    }
                }
            }
            for chunk in part.name3.chunks_exact(2) {
                let c = u16::from_le_bytes([chunk[0], chunk[1]]);
                if c != 0x0000 && c != 0xFFFF {
                    if let Some(c) = char::from_u32(c as u32) {
                        name.push(c);
                    }
                }
            }
        }
        name
    }

    pub fn format_short_name(&self, name: &[u8; 11]) -> String {
        let mut result = String::new();
        let base_end = name[..8].iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
        let ext_end = name[8..].iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);

        for &b in &name[..base_end] {
            result.push(b as char);
        }
        if ext_end > 0 {
            result.push('.');
            for &b in &name[8..8 + ext_end] {
                result.push(b as char);
            }
        }
        result
    }

    pub fn read_file(&self, path: &str, output: &mut [u8]) -> Result<Option<usize>, &'static str> {
        let components: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let mut current_cluster = self.boot.root_cluster;

        for (i, component) in components.iter().enumerate() {
            let result = self.find_entry(current_cluster, component)?;
            let (_, _, entry) = match result {
                Some(r) => r,
                None => return Ok(None),
            };

            if i == components.len() - 1 {
                if entry.attrs & 0x10 != 0 {
                    return Err("Path is a directory");
                }

                let file_size = entry.file_size as usize;
                if file_size > output.len() {
                    return Err("Buffer too small");
                }

                if file_size == 0 {
                    return Ok(Some(0));
                }

                let mut cluster = entry.first_cluster();
                let mut read = 0;

                while read < file_size {
                    let cluster_size_bytes = self.cluster_size as usize * SECTOR_SIZE;
                    let to_read = (file_size - read).min(cluster_size_bytes);
                    let mut cluster_buf = vec![0u8; cluster_size_bytes];
                    self.read_cluster(cluster, &mut cluster_buf)?;
                    output[read..read + to_read].copy_from_slice(&cluster_buf[..to_read]);
                    read += to_read;

                    if read < file_size {
                        let next = self.get_fat_entry(cluster);
                        if next >= FAT32_EOC {
                            return Err("Unexpected end of cluster chain");
                        }
                        cluster = next;
                    }
                }

                return Ok(Some(file_size));
            } else {
                if entry.attrs & 0x10 == 0 {
                    return Err("Path component is not a directory");
                }
                current_cluster = entry.first_cluster();
            }
        }

        Ok(None)
    }

    pub fn write_file(&mut self, path: &str, contents: &[u8]) -> Result<(), &'static str> {
        self.write_file_with_progress(path, contents, &mut |_done: usize| {})
    }

    /// 带字节进度的写入：每写完一个簇回调一次已写字节数。
    pub fn write_file_with_progress(
        &mut self,
        path: &str,
        contents: &[u8],
        progress: &mut dyn FnMut(usize),
    ) -> Result<(), &'static str> {
        let components: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if components.is_empty() {
            return Err("Invalid path");
        }

        let file_name = components.last().unwrap();
        let dir_components = &components[..components.len() - 1];

        let mut current_cluster = self.boot.root_cluster;
        for component in dir_components {
            let result = self.find_entry(current_cluster, component)?;
            let (_, _, entry) = match result {
                Some(r) => r,
                None => return Err("Directory not found"),
            };
            if entry.attrs & 0x10 == 0 {
                return Err("Path component is not a directory");
            }
            current_cluster = entry.first_cluster();
        }

        let short_name = match self.encode_short_name(file_name) {
            Ok(name) => name,
            Err(_) => self.short_alias(current_cluster, file_name)?,
        };
        let result = self.find_entry(current_cluster, file_name)?;

        let (entry_sector, entry_offset, old_cluster) = match result {
            Some((sector, offset, entry)) => (sector, offset, entry.first_cluster()),
            None => {
                self.create_entry_with_lfn(current_cluster, file_name, &short_name, false, 0)?;
                let located = self
                    .find_entry(current_cluster, file_name)?
                    .ok_or("Created entry not found")?;
                (located.0, located.1, 0u32)
            }
        };

        if old_cluster >= 2 {
            self.free_cluster_chain(old_cluster)?;
        }

        let cluster_size_bytes = self.cluster_size as usize * SECTOR_SIZE;
        let clusters_needed = contents.len().div_ceil(cluster_size_bytes);
        let mut clusters = Vec::with_capacity(clusters_needed);

        for _ in 0..clusters_needed {
            clusters.push(self.alloc_cluster()?);
        }

        for i in 0..clusters.len().saturating_sub(1) {
            self.set_fat_entry(clusters[i], clusters[i + 1])?;
        }
        if let Some(&last_cluster) = clusters.last() {
            self.set_fat_entry(last_cluster, FAT32_EOC)?;
        }

        let first_cluster = clusters.first().copied().unwrap_or(0);
        let mut offset = 0;
        for cluster in &clusters {
            let to_write = (contents.len() - offset).min(cluster_size_bytes);
            self.write_cluster(*cluster, &contents[offset..offset + to_write])?;
            offset += to_write;
            progress(offset);
        }

        let mut sector_data = [0u8; SECTOR_SIZE];
        vol_read_sector(entry_sector as u64, &mut sector_data)?;
        let entry_bytes = &mut sector_data[entry_offset as usize..entry_offset as usize + 32];
        let mut entry = Fat32DirEntry::from_bytes(&entry_bytes.try_into().unwrap());

        entry.set_first_cluster(first_cluster);
        entry.file_size = contents.len() as u32;
        entry.write_time = 0;
        entry.write_date = 0;

        entry_bytes.copy_from_slice(&entry.to_bytes());
        vol_write_sector(entry_sector as u64, &sector_data)?;

        self.flush_fat()?;
        Ok(())
    }

    pub fn delete_file(&mut self, path: &str) -> Result<(), &'static str> {
        let components: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if components.is_empty() {
            return Err("Invalid path");
        }

        let file_name = components.last().unwrap();
        let dir_components = &components[..components.len() - 1];

        let mut current_cluster = self.boot.root_cluster;
        for component in dir_components {
            let result = self.find_entry(current_cluster, component)?;
            let (_, _, entry) = match result {
                Some(r) => r,
                None => return Err("Directory not found"),
            };
            if entry.attrs & 0x10 == 0 {
                return Err("Path component is not a directory");
            }
            current_cluster = entry.first_cluster();
        }

        let result = self.find_entry(current_cluster, file_name)?;
        let (entry_sector, entry_offset, entry) = match result {
            Some(r) => r,
            None => return Err("File not found"),
        };

        let cluster = entry.first_cluster();

        let mut sector_data = [0u8; SECTOR_SIZE];
        vol_read_sector(entry_sector as u64, &mut sector_data)?;
        sector_data[entry_offset as usize] = 0xE5;
        vol_write_sector(entry_sector as u64, &sector_data)?;

        if cluster >= 2 {
            self.free_cluster_chain(cluster)?;
        }

        self.flush_fat()?;
        Ok(())
    }

    pub fn list_files(&self, cluster: u32, output: &mut [Fat32FileInfo]) -> Result<usize, &'static str> {
        let mut long_name_parts: Vec<Fat32LongNameEntry> = Vec::new();
        let mut current_cluster = cluster;
        let mut sector_offset = 0;
        let mut count = 0;

        loop {
            let sector = self.cluster_to_sector(current_cluster) + sector_offset;
            let mut sector_data = [0u8; SECTOR_SIZE];
            vol_read_sector(sector as u64, &mut sector_data)?;

            for entry_offset in (0..SECTOR_SIZE).step_by(32) {
                if count >= output.len() {
                    return Ok(count);
                }

                let entry_bytes: [u8; 32] = sector_data[entry_offset..entry_offset + 32].try_into().unwrap();

                if entry_bytes[0] == 0x00 {
                    return Ok(count);
                }

                if entry_bytes[0] == 0xE5 {
                    long_name_parts.clear();
                    continue;
                }

                let entry = Fat32DirEntry::from_bytes(&entry_bytes);

                if entry.is_long_name() {
                    let lfn = Fat32LongNameEntry::from_bytes(&entry_bytes);
                    long_name_parts.push(lfn);
                    continue;
                }

                if entry.is_volume_id() {
                    long_name_parts.clear();
                    continue;
                }

                let full_name = if !long_name_parts.is_empty() {
                    self.build_long_name(&long_name_parts)
                } else {
                    self.format_short_name(&entry.name)
                };

                long_name_parts.clear();

                let info = &mut output[count];
                info.name.fill(0);
                let name_bytes = full_name.as_bytes();
                let len = name_bytes.len().min(255);
                info.name[..len].copy_from_slice(&name_bytes[..len]);
                info.name_length = len;
                info.size = entry.file_size as u64;
                info.is_dir = entry.attrs & 0x10 != 0;
                info.first_cluster = entry.first_cluster();
                count += 1;
            }

            sector_offset += 1;
            if sector_offset >= self.cluster_size {
                sector_offset = 0;
                let next = self.get_fat_entry(current_cluster);
                if next >= FAT32_EOC {
                    break;
                }
                current_cluster = next;
            }
        }

        Ok(count)
    }

    fn create_entry_in_dir(&mut self, dir_cluster: u32, name: &str, short_name: &[u8; 11], is_dir: bool) -> Result<(u32, u32, u32), &'static str> {
        let mut current_cluster = dir_cluster;
        let mut sector_offset = 0;

        loop {
            let sector = self.cluster_to_sector(current_cluster) + sector_offset;
            let mut sector_data = [0u8; SECTOR_SIZE];
            vol_read_sector(sector as u64, &mut sector_data)?;

            for entry_offset in (0..SECTOR_SIZE).step_by(32) {
                let entry_bytes: [u8; 32] = sector_data[entry_offset..entry_offset + 32].try_into().unwrap();

                if entry_bytes[0] == 0x00 || entry_bytes[0] == 0xE5 {
                    let mut entry = Fat32DirEntry::from_bytes(&[0u8; 32]);
                    entry.name = *short_name;
                    entry.attrs = if is_dir { 0x10 } else { 0x20 };
                    entry.set_first_cluster(0);
                    entry.file_size = 0;

                    sector_data[entry_offset..entry_offset + 32].copy_from_slice(&entry.to_bytes());
                    vol_write_sector(sector as u64, &sector_data)?;

                    return Ok((sector, entry_offset as u32, 0));
                }
            }

            sector_offset += 1;
            if sector_offset >= self.cluster_size {
                sector_offset = 0;
                let next = self.get_fat_entry(current_cluster);
                if next >= FAT32_EOC {
                    let new_cluster = self.alloc_cluster()?;
                    self.set_fat_entry(current_cluster, new_cluster)?;
                    self.set_fat_entry(new_cluster, FAT32_EOC)?;
                    self.flush_fat()?;
                    current_cluster = new_cluster;
                    let mut empty = [0u8; SECTOR_SIZE];
                    for i in 0..self.cluster_size {
                        vol_write_sector((self.cluster_to_sector(new_cluster) + i) as u64, &empty)?;
                    }
                } else {
                    current_cluster = next;
                }
            }
        }
    }

    fn encode_short_name(&self, name: &str) -> Result<[u8; 11], &'static str> {
        let name = name.as_bytes();
        let dot = name.iter().rposition(|b| *b == b'.');
        let (base, ext) = match dot {
            Some(i) => (&name[..i], &name[i+1..]),
            None => (name, &[][..]),
        };

        if base.len() > 8 || ext.len() > 3 {
            return Err("Name too long for short name");
        }

        let mut result = [b' '; 11];
        for (i, &b) in base.iter().enumerate() {
            result[i] = b.to_ascii_uppercase();
        }
        for (i, &b) in ext.iter().enumerate() {
            result[8 + i] = b.to_ascii_uppercase();
        }

        Ok(result)
    }
}

static FAT32_FS: spin::Once<crate::sync::Mutex<Option<Fat32Filesystem>>> = spin::Once::new();

pub fn init_fat32() -> Result<(), &'static str> {
    let fs = Fat32Filesystem::mount()?;
    FAT32_FS.call_once(|| crate::sync::Mutex::new(Some(fs)));
    crate::serial::write_str("FAT32 filesystem mounted
");
    Ok(())
}

pub fn fat32_read_file(path: &str, output: &mut [u8]) -> Result<Option<usize>, &'static str> {
    FAT32_FS.get()
        .ok_or("FAT32 not mounted")?
        .lock()
        .as_mut()
        .ok_or("FAT32 not initialized")?
        .read_file(path, output)
}

pub fn fat32_write_file(path: &str, contents: &[u8]) -> Result<(), &'static str> {
    FAT32_FS.get()
        .ok_or("FAT32 not mounted")?
        .lock()
        .as_mut()
        .ok_or("FAT32 not initialized")?
        .write_file(path, contents)
}

pub fn fat32_delete_file(path: &str) -> Result<(), &'static str> {
    FAT32_FS.get()
        .ok_or("FAT32 not mounted")?
        .lock()
        .as_mut()
        .ok_or("FAT32 not initialized")?
        .delete_file(path)
}

pub fn fat32_list_files(cluster: u32, output: &mut [Fat32FileInfo]) -> Result<usize, &'static str> {
    FAT32_FS.get()
        .ok_or("FAT32 not mounted")?
        .lock()
        .as_ref()
        .ok_or("FAT32 not initialized")?
        .list_files(cluster, output)
}

pub fn fat32_is_mounted() -> bool {
    FAT32_FS.get().is_some()
}

/// FAT32 根目录的簇号（控制台列表用）。
pub fn fat32_root_cluster() -> Result<u32, &'static str> {
    Ok(FAT32_FS
        .get()
        .ok_or("FAT32 not mounted")?
        .lock()
        .as_ref()
        .ok_or("FAT32 not initialized")?
        .boot
        .root_cluster)
}

// ===========================================================================
// 安装器支持：空 FAT32 卷格式化 / 目录创建 / 长文件名写入
// （追加实现，不改动既有读写路径）
// ===========================================================================

static VOLUME_OFFSET: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 卷在物理磁盘上的起始扇区（分区表安装时指向分区起点）。
pub fn set_volume_offset(sectors: u64) {
    VOLUME_OFFSET.store(sectors, core::sync::atomic::Ordering::Release);
}

pub fn volume_offset() -> u64 {
    VOLUME_OFFSET.load(core::sync::atomic::Ordering::Acquire)
}

fn vol_read_sector(sector: u64, buffer: &mut [u8]) -> Result<(), &'static str> {
    crate::storage::read_sector(sector + volume_offset(), buffer)
}

fn vol_write_sector(sector: u64, buffer: &[u8]) -> Result<(), &'static str> {
    crate::storage::write_sector(sector + volume_offset(), buffer)
}

fn lfn_checksum(short: &[u8; 11]) -> u8 {
    let mut sum: u8 = 0;
    for byte in short.iter() {
        sum = ((sum & 1) << 7).wrapping_add(sum >> 1).wrapping_add(*byte);
    }
    sum
}

fn build_lfn_entries(name: &str, short: &[u8; 11]) -> Vec<[u8; 32]> {
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.is_empty() {
        return Vec::new();
    }
    let count = (units.len() + 12) / 13;
    let checksum = lfn_checksum(short);
    let mut entries: Vec<[u8; 32]> = Vec::new();
    let mut index = count;
    while index > 0 {
        index -= 1;
        let mut entry = [0xFFu8; 32];
        entry[0] = (index + 1) as u8;
        if index + 1 == count {
            entry[0] |= 0x40;
        }
        entry[11] = 0x0F;
        entry[12] = 0;
        entry[13] = checksum;
        entry[26] = 0;
        entry[27] = 0;
        for slot in 0..13usize {
            let position = index * 13 + slot;
            let value = if position < units.len() {
                units[position]
            } else if position == units.len() {
                0x0000
            } else {
                0xFFFF
            };
            let offset = match slot {
                0..=4 => 1 + slot * 2,
                5..=10 => 14 + (slot - 5) * 2,
                _ => 28 + (slot - 11) * 2,
            };
            entry[offset] = (value & 0xFF) as u8;
            entry[offset + 1] = (value >> 8) as u8;
        }
        entries.push(entry);
    }
    entries
}

/// 在已注册块设备上写入一个空 FAT32 卷：引导扇区、FSInfo、两份 FAT、根目录。
pub fn format_volume(total_sectors: u64, label: &[u8; 11]) -> Result<(), &'static str> {
    if total_sectors < 70_000 {
        return Err("Target disk too small for FAT32 (need >= 35 MiB)");
    }
    let reserved: u64 = 32;
    let mut sectors_per_cluster: u64 = 1;
    let mut sectors_per_fat: u64 = 0;
    let mut clusters: u64 = 0;
    let mut chosen = false;
    let mut pass = 0u32;
    while pass < 2 && !chosen {
        let upper: u64 = if pass == 0 { 131_072 } else { 0x0FFF_FF00 };
        let mut spc = 1u64;
        while spc <= 128 {
            let guess = ((((total_sectors - reserved) / spc) + 2) * 4 + 511) / 512 + 1;
            if reserved + 2 * guess < total_sectors {
                let data = total_sectors - reserved - 2 * guess;
                let count = data / spc;
                if count >= 65_525 && count <= upper {
                    sectors_per_cluster = spc;
                    sectors_per_fat = guess;
                    clusters = count;
                    chosen = true;
                    break;
                }
            }
            spc *= 2;
        }
        pass += 1;
    }
    if !chosen {
        return Err("Cannot derive FAT32 geometry for this disk size");
    }
    let data_start = reserved + 2 * sectors_per_fat;

    let mut boot = [0u8; SECTOR_SIZE];
    boot[0] = 0xEB;
    boot[1] = 0x3C;
    boot[2] = 0x90;
    boot[3..11].copy_from_slice(b"CREAMOS ");
    boot[11..13].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
    boot[13] = sectors_per_cluster as u8;
    boot[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
    boot[16] = 2;
    boot[17..19].copy_from_slice(&0u16.to_le_bytes());
    boot[19..21].copy_from_slice(&0u16.to_le_bytes());
    boot[21] = 0xF8;
    boot[22..24].copy_from_slice(&0u16.to_le_bytes());
    boot[24..26].copy_from_slice(&63u16.to_le_bytes());
    boot[26..28].copy_from_slice(&255u16.to_le_bytes());
    boot[28..32].copy_from_slice(&0u32.to_le_bytes());
    boot[32..36].copy_from_slice(&(total_sectors as u32).to_le_bytes());
    boot[36..40].copy_from_slice(&(sectors_per_fat as u32).to_le_bytes());
    boot[40..44].copy_from_slice(&0u32.to_le_bytes());
    boot[44..48].copy_from_slice(&2u32.to_le_bytes());
    boot[48..50].copy_from_slice(&1u16.to_le_bytes());
    boot[50..52].copy_from_slice(&6u16.to_le_bytes());
    boot[64] = 0x80;
    boot[66] = 0x29;
    boot[67..71].copy_from_slice(&0x1207_2026u32.to_le_bytes());
    boot[71..82].copy_from_slice(label);
    boot[82..90].copy_from_slice(b"FAT32   ");
    boot[510] = 0x55;
    boot[511] = 0xAA;
    vol_write_sector(0, &boot)?;
    vol_write_sector(6, &boot)?;

    let mut fsinfo = [0u8; SECTOR_SIZE];
    fsinfo[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
    fsinfo[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
    fsinfo[488..492].copy_from_slice(&(clusters.saturating_sub(1) as u32).to_le_bytes());
    fsinfo[492..496].copy_from_slice(&3u32.to_le_bytes());
    fsinfo[510] = 0x55;
    fsinfo[511] = 0xAA;
    vol_write_sector(1, &fsinfo)?;
    vol_write_sector(7, &fsinfo)?;

    let zero = [0u8; SECTOR_SIZE * 8];
    let fat_total = sectors_per_fat * 2;
    let mut index = 0u64;
    while index < fat_total {
        let batch = (fat_total - index).min(8) as usize;
        vol_write_sector(reserved + index, &zero[..batch * SECTOR_SIZE])?;
        index += batch as u64;
    }

    let mut head = [0u8; SECTOR_SIZE];
    head[0..4].copy_from_slice(&0x0FFF_FFF8u32.to_le_bytes());
    head[4..8].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
    head[8..12].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
    vol_write_sector(reserved, &head)?;
    vol_write_sector(reserved + sectors_per_fat, &head)?;

    let mut cluster_index = 0u64;
    while cluster_index < sectors_per_cluster {
        vol_write_sector(data_start + cluster_index, &[0u8; SECTOR_SIZE])?;
        cluster_index += 1;
    }

    crate::serial::write_str("FAT32 format done: clusters ");
    crate::serial::write_u64(clusters);
    crate::serial::write_str(", spc ");
    crate::serial::write_u64(sectors_per_cluster);
    crate::serial::write_str("\n");
    Ok(())
}

impl Fat32Filesystem {
    pub fn zero_cluster(&mut self, cluster: u32) -> Result<(), &'static str> {
        let zero = [0u8; SECTOR_SIZE];
        for offset in 0..self.cluster_size {
            vol_write_sector((self.cluster_to_sector(cluster) + offset) as u64, &zero)?;
        }
        Ok(())
    }

    fn dir_has_short(&self, dir_cluster: u32, short: &[u8; 11]) -> Result<bool, &'static str> {
        let mut cluster = dir_cluster;
        let mut guard = 0u32;
        loop {
            guard += 1;
            if guard > self.total_clusters.max(1) {
                break;
            }
            for sector_offset in 0..self.cluster_size {
                let sector = self.cluster_to_sector(cluster) + sector_offset;
                let mut data = [0u8; SECTOR_SIZE];
                vol_read_sector(sector as u64, &mut data)?;
                let mut entry_offset = 0;
                while entry_offset < SECTOR_SIZE {
                    if &data[entry_offset..entry_offset + 11] == short {
                        return Ok(true);
                    }
                    entry_offset += 32;
                }
            }
            let next = self.get_fat_entry(cluster);
            if next >= FAT32_EOC || next == FAT32_FREE {
                break;
            }
            cluster = next;
        }
        Ok(false)
    }

    fn short_alias(&self, dir_cluster: u32, name: &str) -> Result<[u8; 11], &'static str> {
        let mut stem: Vec<u8> = Vec::new();
        let mut extension: Vec<u8> = Vec::new();
        let mut in_extension = false;
        for character in name.chars() {
            if character == '.' {
                in_extension = true;
                continue;
            }
            let upper = character.to_ascii_uppercase();
            if !upper.is_ascii_alphanumeric() && upper != '_' {
                continue;
            }
            if in_extension {
                if extension.len() < 3 {
                    extension.push(upper as u8);
                }
            } else if stem.len() < 6 {
                stem.push(upper as u8);
            }
        }
        if stem.is_empty() {
            stem.push(b'F');
        }
        let mut digit = 1u8;
        while digit <= 9 {
            let mut short = [b' '; 11];
            for (index, byte) in stem.iter().enumerate() {
                short[index] = *byte;
            }
            short[6] = b'~';
            short[7] = b'0' + digit;
            for (index, byte) in extension.iter().enumerate() {
                short[8 + index] = *byte;
            }
            if !self.dir_has_short(dir_cluster, &short)? {
                return Ok(short);
            }
            digit += 1;
        }
        Err("No free short-name alias")
    }

    fn free_dir_slots(
        &mut self,
        dir_cluster: u32,
        need: usize,
    ) -> Result<Vec<(u32, usize)>, &'static str> {
        let mut run: Vec<(u32, usize)> = Vec::new();
        let mut cluster = dir_cluster;
        let mut appended = 0u32;
        loop {
            for sector_offset in 0..self.cluster_size {
                let sector = self.cluster_to_sector(cluster) + sector_offset;
                let mut data = [0u8; SECTOR_SIZE];
                vol_read_sector(sector as u64, &mut data)?;
                let mut entry_offset = 0;
                while entry_offset < SECTOR_SIZE {
                    if data[entry_offset] == 0x00 || data[entry_offset] == 0xE5 {
                        run.push((sector, entry_offset));
                        if run.len() >= need {
                            return Ok(run);
                        }
                    } else {
                        run.clear();
                    }
                    entry_offset += 32;
                }
            }
            let next = self.get_fat_entry(cluster);
            if next >= FAT32_EOC || next == FAT32_FREE {
                if appended >= 8 {
                    return Err("Directory has no room for a long name entry");
                }
                appended += 1;
                let new_cluster = self.alloc_cluster()?;
                self.set_fat_entry(cluster, new_cluster)?;
                self.flush_fat()?;
                self.zero_cluster(new_cluster)?;
                cluster = new_cluster;
                continue;
            }
            cluster = next;
        }
    }

    fn create_entry_with_lfn(
        &mut self,
        dir_cluster: u32,
        name: &str,
        short: &[u8; 11],
        is_dir: bool,
        first_cluster: u32,
    ) -> Result<(), &'static str> {
        let mut plain = alloc::string::String::new();
        let mut index = 0usize;
        while index < 8 {
            if short[index] != b' ' {
                plain.push(short[index] as char);
            }
            index += 1;
        }
        if short[8] != b' ' {
            plain.push('.');
            index = 8;
            while index < 11 {
                if short[index] != b' ' {
                    plain.push(short[index] as char);
                }
                index += 1;
            }
        }
        let mut entries = if name.eq_ignore_ascii_case(plain.as_str()) {
            Vec::new()
        } else {
            build_lfn_entries(name, short)
        };
        let mut short_entry = [0u8; 32];
        short_entry[0..11].copy_from_slice(short);
        short_entry[11] = if is_dir { 0x10 } else { 0x20 };
        short_entry[20] = ((first_cluster >> 16) & 0xFF) as u8;
        short_entry[21] = ((first_cluster >> 24) & 0xFF) as u8;
        short_entry[26] = (first_cluster & 0xFF) as u8;
        short_entry[27] = ((first_cluster >> 8) & 0xFF) as u8;
        entries.push(short_entry);
        let slots = self.free_dir_slots(dir_cluster, entries.len())?;
        let mut current_sector = u32::MAX;
        let mut sector_data = [0u8; SECTOR_SIZE];
        for (index, entry) in entries.iter().enumerate() {
            let (sector, offset) = slots[index];
            if sector != current_sector {
                if current_sector != u32::MAX {
                    vol_write_sector(current_sector as u64, &sector_data)?;
                }
                vol_read_sector(sector as u64, &mut sector_data)?;
                current_sector = sector;
            }
            sector_data[offset..offset + 32].copy_from_slice(entry);
        }
        if current_sector != u32::MAX {
            vol_write_sector(current_sector as u64, &sector_data)?;
        }
        Ok(())
    }

    fn init_dir_cluster(&mut self, cluster: u32, parent: u32) -> Result<(), &'static str> {
        self.zero_cluster(cluster)?;
        let mut data = [0u8; SECTOR_SIZE];
        data[0..11].copy_from_slice(b".          ");
        data[11] = 0x10;
        data[20] = ((cluster >> 16) & 0xFF) as u8;
        data[21] = ((cluster >> 24) & 0xFF) as u8;
        data[26] = (cluster & 0xFF) as u8;
        data[27] = ((cluster >> 8) & 0xFF) as u8;
        data[32..43].copy_from_slice(b"..         ");
        data[43] = 0x10;
        let parent_cluster = if parent == self.boot.root_cluster { 0 } else { parent };
        data[52] = ((parent_cluster >> 16) & 0xFF) as u8;
        data[53] = ((parent_cluster >> 24) & 0xFF) as u8;
        data[58] = (parent_cluster & 0xFF) as u8;
        data[59] = ((parent_cluster >> 8) & 0xFF) as u8;
        vol_write_sector(self.cluster_to_sector(cluster) as u64, &data)?;
        Ok(())
    }

    /// 逐级创建目录（已存在则跳过）。
    pub fn mkdir_path(&mut self, path: &str) -> Result<(), &'static str> {
        let components: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        let mut current = self.boot.root_cluster;
        for component in components {
            match self.find_entry(current, component)? {
                Some((_, _, entry)) => {
                    if entry.attrs & 0x10 == 0 {
                        return Err("Path component is not a directory");
                    }
                    current = entry.first_cluster();
                }
                None => {
                    let short = match self.encode_short_name(component) {
                        Ok(name) => name,
                        Err(_) => self.short_alias(current, component)?,
                    };
                    let cluster = self.alloc_cluster()?;
                    self.set_fat_entry(cluster, 0x0FFFFFFF)?;
                    self.flush_fat()?;
                    self.create_entry_with_lfn(current, component, &short, true, cluster)?;
                    self.init_dir_cluster(cluster, current)?;
                    current = cluster;
                }
            }
        }
        Ok(())
    }
}


// ===========================================================================
// 簇级分配统计（FAT32 的空闲空间视图，与 ext4 块组统计同构）
// ===========================================================================

/// 空闲簇提示位：等价于 FAT32 FSInfo 的 next-free，用原子量跨调用保留。
static NEXT_FREE_HINT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(2);

/// FAT32 空闲空间统计。
#[derive(Clone, Copy, Default)]
pub struct ClusterStats {
    /// 卷内数据簇总数（不含 0/1 两个保留项）。
    pub total: u32,
    pub used: u32,
    pub free: u32,
    pub bad: u32,
    /// 连续空闲段数量：值越大，空闲空间越碎。
    pub free_runs: u32,
    /// 最长连续空闲段（簇）。
    pub largest_free_run: u32,
}

impl ClusterStats {
    /// 剩余空间百分比（向下取整）。
    pub fn free_percent(&self) -> u32 {
        if self.total == 0 {
            0
        } else {
            self.free.saturating_mul(100) / self.total
        }
    }

    /// 碎片度 0..100：= 100 - 最长空闲段占全部空闲簇的比例。
    /// 0 表示空闲空间全是一整段，100 表示碎成单簇。
    pub fn fragment_score(&self) -> u32 {
        if self.free == 0 {
            0
        } else {
            100 - (self.largest_free_run.min(self.free).saturating_mul(100) / self.free)
        }
    }
}

/// 簇分配器自检结果（纯数据，格式化交给控制台）。
pub struct ClusterSelftest {
    pub stats_before: ClusterStats,
    pub stats_after_alloc: ClusterStats,
    pub stats_after_free: ClusterStats,
    pub first_cluster: u32,
    pub chain_len: u32,
    pub requested: u32,
    pub fsinfo_free: u32,
    pub fsinfo_next: u32,
    pub refilled: bool,
}

pub fn fat32_cluster_stats() -> Result<ClusterStats, &'static str> {
    Ok(FAT32_FS
        .get()
        .ok_or("FAT32 not mounted")?
        .lock()
        .as_ref()
        .ok_or("FAT32 not initialized")?
        .cluster_stats())
}

/// 簇级自检：分配一条 4 簇链 -> 校验链长 -> 释放 -> 校验空闲数复原 -> 同步 FSInfo。
pub fn fat32_cluster_selftest() -> Result<ClusterSelftest, &'static str> {
    let mut guard = FAT32_FS.get().ok_or("FAT32 not mounted")?.lock();
    let fs = guard.as_mut().ok_or("FAT32 not initialized")?;
    let requested = 4u32;
    let stats_before = fs.cluster_stats();
    let first_cluster = fs.alloc_cluster_run(requested)?;
    let chain_len = fs.chain_length(first_cluster);
    let stats_after_alloc = fs.cluster_stats();
    fs.free_cluster_chain(first_cluster)?;
    fs.flush_fat()?;
    let stats_after_free = fs.cluster_stats();
    let (fsinfo_free, fsinfo_next) = fs.read_fs_info()?;
    let refilled = stats_after_free.free == stats_before.free
        && stats_after_alloc.free + requested == stats_before.free
        && fsinfo_free == stats_after_free.free;
    Ok(ClusterSelftest {
        stats_before,
        stats_after_alloc,
        stats_after_free,
        first_cluster,
        chain_len,
        requested,
        fsinfo_free,
        fsinfo_next,
        refilled,
    })
}
