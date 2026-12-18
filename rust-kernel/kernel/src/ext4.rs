use core::cmp::min;
// ext4 Filesystem Read-Only Implementation for no_std
// Supports reading files from ext4 partitions (no journaling, no write support)
use alloc::vec;
use alloc::vec::Vec;
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use crate::storage::{read_sector, write_sector, SECTOR_SIZE};

const EXT4_SUPER_MAGIC: u16 = 0xEF53;
const EXT4_SUPERBLOCK_OFFSET: u64 = 1024;

const EXT4_FEATURE_COMPAT_DIR_PREALLOC: u32 = 0x0001;
const EXT4_FEATURE_COMPAT_IMAGIC_INODES: u32 = 0x0002;
const EXT4_FEATURE_COMPAT_HAS_JOURNAL: u32 = 0x0004;
const EXT4_FEATURE_COMPAT_EXT_ATTR: u32 = 0x0008;
const EXT4_FEATURE_COMPAT_RESIZE_INODE: u32 = 0x0010;
const EXT4_FEATURE_COMPAT_DIR_INDEX: u32 = 0x0020;

const EXT4_FEATURE_INCOMPAT_COMPRESSION: u32 = 0x0001;
const EXT4_FEATURE_INCOMPAT_FILETYPE: u32 = 0x0002;
const EXT4_FEATURE_INCOMPAT_RECOVER: u32 = 0x0004;
const EXT4_FEATURE_INCOMPAT_JOURNAL_DEV: u32 = 0x0008;
const EXT4_FEATURE_INCOMPAT_META_BG: u32 = 0x0010;
const EXT4_FEATURE_INCOMPAT_EXTENTS: u32 = 0x0040;
const EXT4_FEATURE_INCOMPAT_64BIT: u32 = 0x0080;
const EXT4_FEATURE_INCOMPAT_MMP: u32 = 0x0100;
const EXT4_FEATURE_INCOMPAT_FLEX_BG: u32 = 0x0200;
const EXT4_FEATURE_INCOMPAT_EA_INODE: u32 = 0x0400;
const EXT4_FEATURE_INCOMPAT_DIRDATA: u32 = 0x1000;
const EXT4_FEATURE_INCOMPAT_CSUM_SEED: u32 = 0x2000;
const EXT4_FEATURE_INCOMPAT_LARGEDIR: u32 = 0x4000;
const EXT4_FEATURE_INCOMPAT_INLINE_DATA: u32 = 0x8000;
const EXT4_FEATURE_INCOMPAT_ENCRYPT: u32 = 0x10000;

const EXT4_FEATURE_RO_COMPAT_SPARSE_SUPER: u32 = 0x0001;
const EXT4_FEATURE_RO_COMPAT_LARGE_FILE: u32 = 0x0002;
const EXT4_FEATURE_RO_COMPAT_BTREE_DIR: u32 = 0x0004;
const EXT4_FEATURE_RO_COMPAT_HUGE_FILE: u32 = 0x0008;
const EXT4_FEATURE_RO_COMPAT_GDT_CSUM: u32 = 0x0010;
const EXT4_FEATURE_RO_COMPAT_DIR_NLINK: u32 = 0x0020;
const EXT4_FEATURE_RO_COMPAT_EXTRA_ISIZE: u32 = 0x0040;
const EXT4_FEATURE_RO_COMPAT_HAS_SNAPSHOT: u32 = 0x0080;
const EXT4_FEATURE_RO_COMPAT_QUOTA: u32 = 0x0100;
const EXT4_FEATURE_RO_COMPAT_BIGALLOC: u32 = 0x0200;
const EXT4_FEATURE_RO_COMPAT_METADATA_CSUM: u32 = 0x0400;
const EXT4_FEATURE_RO_COMPAT_REPLICA: u32 = 0x0800;
const EXT4_FEATURE_RO_COMPAT_READONLY: u32 = 0x1000;
const EXT4_FEATURE_RO_COMPAT_PROJECT: u32 = 0x2000;

const EXT4_FT_UNKNOWN: u8 = 0;
const EXT4_FT_REG_FILE: u8 = 1;
const EXT4_FT_DIR: u8 = 2;
const EXT4_FT_CHRDEV: u8 = 3;
const EXT4_FT_BLKDEV: u8 = 4;
const EXT4_FT_FIFO: u8 = 5;
const EXT4_FT_SOCK: u8 = 6;
const EXT4_FT_SYMLINK: u8 = 7;

#[derive(Clone, Copy)]
pub struct Ext4FileInfo {
    pub name: [u8; 256],
    pub name_length: usize,
    pub size: u64,
    pub is_dir: bool,
    pub inode: u32,
}

impl Ext4FileInfo {
    pub const fn empty() -> Self {
        Self {
            name: [0; 256],
            name_length: 0,
            size: 0,
            is_dir: false,
            inode: 0,
        }
    }
}

pub struct Ext4Superblock {
    inodes_count: u32,
    blocks_count_lo: u32,
    r_blocks_count_lo: u32,
    free_blocks_count_lo: u32,
    free_inodes_count: u32,
    first_data_block: u32,
    log_block_size: u32,
    log_cluster_size: u32,
    blocks_per_group: u32,
    clusters_per_group: u32,
    inodes_per_group: u32,
    mtime: u32,
    wtime: u32,
    mnt_count: u16,
    max_mnt_count: u16,
    magic: u16,
    state: u16,
    errors: u16,
    minor_rev_level: u16,
    lastcheck: u32,
    checkinterval: u32,
    creator_os: u32,
    rev_level: u32,
    def_resuid: u16,
    def_resgid: u16,
    first_ino: u32,
    inode_size: u16,
    block_group_nr: u16,
    feature_compat: u32,
    feature_incompat: u32,
    feature_ro_compat: u32,
    uuid: [u8; 16],
    volume_name: [u8; 16],
    last_mounted: [u8; 64],
    algorithm_usage_bitmap: u32,
    s_prealloc_blocks: u8,
    s_prealloc_dir_blocks: u8,
    reserved_gdt_blocks: u16,
    journal_uuid: [u8; 16],
    journal_inum: u32,
    journal_dev: u32,
    last_orphan: u32,
    hash_seed: [u32; 4],
    def_hash_version: u8,
    journal_backup_type: u8,
    desc_size: u16,
    default_mount_opts: u32,
    first_meta_bg: u32,
    mkfs_time: u32,
    journal_blocks: [u32; 17],
    blocks_count_hi: u32,
    r_blocks_count_hi: u32,
    free_blocks_count_hi: u32,
    min_extra_isize: u16,
    want_extra_isize: u16,
    flags: u32,
    raid_stride: u16,
    mmp_interval: u16,
    mmp_block: u64,
    raid_stripe_width: u32,
    log_groups_per_flex: u8,
    checksum_type: u8,
    reserved_pad: u16,
    kbytes_written: u64,
    snapshot_inum: u32,
    snapshot_id: u32,
    snapshot_r_blocks_count: u32,
    snapshot_list: u32,
    error_count: u32,
    first_error_time: u32,
    first_error_ino: u32,
    first_error_block: u64,
    first_error_func: [u8; 32],
    first_error_line: u32,
    last_error_time: u32,
    last_error_ino: u32,
    last_error_block: u64,
    last_error_func: [u8; 32],
    mount_opts: [u8; 64],
    usr_quota_inum: u32,
    grp_quota_inum: u32,
    overhead_blocks: u32,
    backup_bgs: [u32; 2],
    encrypt_algos: [u8; 4],
    encrypt_pw_salt: [u8; 16],
    lpf_ino: u32,
    prj_quota_inum: u32,
    checksum_seed: u32,
    reserved: [u8; 988],
    checksum: u32,
}

impl Ext4Superblock {
    pub fn read(device_offset: u64) -> Result<Self, &'static str> {
        let mut data = vec![0u8; 1024];
        let sector_start = (device_offset + EXT4_SUPERBLOCK_OFFSET) / SECTOR_SIZE as u64;

        // 只用一个栈扇区缓冲（重复利用），降低 mount 调用链的栈占用。
        let mut sector_buf = [0u8; SECTOR_SIZE];
        read_sector(sector_start, &mut sector_buf)?;
        data[..SECTOR_SIZE].copy_from_slice(&sector_buf);
        read_sector(sector_start + 1, &mut sector_buf)?;
        data[SECTOR_SIZE..].copy_from_slice(&sector_buf);

        let magic = u16::from_le_bytes([data[56], data[57]]);
        if magic != EXT4_SUPER_MAGIC {
            return Err("Not an ext4 filesystem (invalid magic)");
        }

        let log_block_size = u32::from_le_bytes([data[24], data[25], data[26], data[27]]);
        let block_size = 1024u32 << log_block_size;

        if block_size > 4096 {
            return Err("Unsupported block size (>4096)");
        }

        let feature_incompat = u32::from_le_bytes([data[96], data[97], data[98], data[99]]);
        if feature_incompat & EXT4_FEATURE_INCOMPAT_EXTENTS == 0 {
            return Err("ext4 filesystem without extents support not implemented");
        }

        if feature_incompat & EXT4_FEATURE_INCOMPAT_64BIT != 0 {
            return Err("64-bit ext4 not supported");
        }

        Ok(Self {
            inodes_count: u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            blocks_count_lo: u32::from_le_bytes([data[4], data[5], data[6], data[7]]),
            r_blocks_count_lo: u32::from_le_bytes([data[8], data[9], data[10], data[11]]),
            free_blocks_count_lo: u32::from_le_bytes([data[12], data[13], data[14], data[15]]),
            free_inodes_count: u32::from_le_bytes([data[16], data[17], data[18], data[19]]),
            first_data_block: u32::from_le_bytes([data[20], data[21], data[22], data[23]]),
            log_block_size,
            log_cluster_size: u32::from_le_bytes([data[28], data[29], data[30], data[31]]),
            blocks_per_group: u32::from_le_bytes([data[32], data[33], data[34], data[35]]),
            clusters_per_group: u32::from_le_bytes([data[36], data[37], data[38], data[39]]),
            inodes_per_group: u32::from_le_bytes([data[40], data[41], data[42], data[43]]),
            mtime: u32::from_le_bytes([data[44], data[45], data[46], data[47]]),
            wtime: u32::from_le_bytes([data[48], data[49], data[50], data[51]]),
            mnt_count: u16::from_le_bytes([data[52], data[53]]),
            max_mnt_count: u16::from_le_bytes([data[54], data[55]]),
            magic,
            state: u16::from_le_bytes([data[58], data[59]]),
            errors: u16::from_le_bytes([data[60], data[61]]),
            minor_rev_level: u16::from_le_bytes([data[62], data[63]]),
            lastcheck: u32::from_le_bytes([data[64], data[65], data[66], data[67]]),
            checkinterval: u32::from_le_bytes([data[68], data[69], data[70], data[71]]),
            creator_os: u32::from_le_bytes([data[72], data[73], data[74], data[75]]),
            rev_level: u32::from_le_bytes([data[76], data[77], data[78], data[79]]),
            def_resuid: u16::from_le_bytes([data[80], data[81]]),
            def_resgid: u16::from_le_bytes([data[82], data[83]]),
            first_ino: u32::from_le_bytes([data[84], data[85], data[86], data[87]]),
            inode_size: u16::from_le_bytes([data[88], data[89]]),
            block_group_nr: u16::from_le_bytes([data[90], data[91]]),
            feature_compat: u32::from_le_bytes([data[92], data[93], data[94], data[95]]),
            feature_incompat,
            feature_ro_compat: u32::from_le_bytes([data[96], data[97], data[98], data[99]]),
            uuid: data[100..116].try_into().unwrap(),
            volume_name: data[116..132].try_into().unwrap(),
            last_mounted: data[132..196].try_into().unwrap(),
            algorithm_usage_bitmap: u32::from_le_bytes([data[196], data[197], data[198], data[199]]),
            s_prealloc_blocks: data[200],
            s_prealloc_dir_blocks: data[201],
            reserved_gdt_blocks: u16::from_le_bytes([data[202], data[203]]),
            journal_uuid: data[204..220].try_into().unwrap(),
            journal_inum: u32::from_le_bytes([data[220], data[221], data[222], data[223]]),
            journal_dev: u32::from_le_bytes([data[224], data[225], data[226], data[227]]),
            last_orphan: u32::from_le_bytes([data[228], data[229], data[230], data[231]]),
            hash_seed: [
                u32::from_le_bytes([data[232], data[233], data[234], data[235]]),
                u32::from_le_bytes([data[236], data[237], data[238], data[239]]),
                u32::from_le_bytes([data[240], data[241], data[242], data[243]]),
                u32::from_le_bytes([data[244], data[245], data[246], data[247]]),
            ],
            def_hash_version: data[248],
            journal_backup_type: data[249],
            // s_desc_size 在 0xFE=254（原实现写成 250，读到的是 s_jnl_backup_type/垃圾）
            desc_size: u16::from_le_bytes([data[254], data[255]]),
            default_mount_opts: u32::from_le_bytes([data[252], data[253], data[254], data[255]]),
            first_meta_bg: u32::from_le_bytes([data[256], data[257], data[258], data[259]]),
            mkfs_time: u32::from_le_bytes([data[260], data[261], data[262], data[263]]),
            journal_blocks: [
                u32::from_le_bytes([data[264], data[265], data[266], data[267]]),
                u32::from_le_bytes([data[268], data[269], data[270], data[271]]),
                u32::from_le_bytes([data[272], data[273], data[274], data[275]]),
                u32::from_le_bytes([data[276], data[277], data[278], data[279]]),
                u32::from_le_bytes([data[280], data[281], data[282], data[283]]),
                u32::from_le_bytes([data[284], data[285], data[286], data[287]]),
                u32::from_le_bytes([data[288], data[289], data[290], data[291]]),
                u32::from_le_bytes([data[292], data[293], data[294], data[295]]),
                u32::from_le_bytes([data[296], data[297], data[298], data[299]]),
                u32::from_le_bytes([data[300], data[301], data[302], data[303]]),
                u32::from_le_bytes([data[304], data[305], data[306], data[307]]),
                u32::from_le_bytes([data[308], data[309], data[310], data[311]]),
                u32::from_le_bytes([data[312], data[313], data[314], data[315]]),
                u32::from_le_bytes([data[316], data[317], data[318], data[319]]),
                u32::from_le_bytes([data[320], data[321], data[322], data[323]]),
                u32::from_le_bytes([data[324], data[325], data[326], data[327]]),
                u32::from_le_bytes([data[328], data[329], data[330], data[331]]),
            ],
            blocks_count_hi: u32::from_le_bytes([data[336], data[337], data[338], data[339]]),
            r_blocks_count_hi: u32::from_le_bytes([data[340], data[341], data[342], data[343]]),
            free_blocks_count_hi: u32::from_le_bytes([data[344], data[345], data[346], data[347]]),
            min_extra_isize: u16::from_le_bytes([data[348], data[349]]),
            want_extra_isize: u16::from_le_bytes([data[350], data[351]]),
            flags: u32::from_le_bytes([data[352], data[353], data[354], data[355]]),
            raid_stride: u16::from_le_bytes([data[356], data[357]]),
            mmp_interval: u16::from_le_bytes([data[358], data[359]]),
            mmp_block: u64::from_le_bytes([
                data[360], data[361], data[362], data[363],
                data[364], data[365], data[366], data[367],
            ]),
            raid_stripe_width: u32::from_le_bytes([data[368], data[369], data[370], data[371]]),
            log_groups_per_flex: data[372],
            checksum_type: data[373],
            reserved_pad: u16::from_le_bytes([data[374], data[375]]),
            kbytes_written: u64::from_le_bytes([
                data[376], data[377], data[378], data[379],
                data[380], data[381], data[382], data[383],
            ]),
            snapshot_inum: u32::from_le_bytes([data[384], data[385], data[386], data[387]]),
            snapshot_id: u32::from_le_bytes([data[388], data[389], data[390], data[391]]),
            snapshot_r_blocks_count: u32::from_le_bytes([data[392], data[393], data[394], data[395]]),
            snapshot_list: u32::from_le_bytes([data[396], data[397], data[398], data[399]]),
            error_count: u32::from_le_bytes([data[400], data[401], data[402], data[403]]),
            first_error_time: u32::from_le_bytes([data[404], data[405], data[406], data[407]]),
            first_error_ino: u32::from_le_bytes([data[408], data[409], data[410], data[411]]),
            first_error_block: u64::from_le_bytes([
                data[412], data[413], data[414], data[415],
                data[416], data[417], data[418], data[419],
            ]),
            first_error_func: data[420..452].try_into().unwrap(),
            first_error_line: u32::from_le_bytes([data[452], data[453], data[454], data[455]]),
            last_error_time: u32::from_le_bytes([data[456], data[457], data[458], data[459]]),
            last_error_ino: u32::from_le_bytes([data[460], data[461], data[462], data[463]]),
            last_error_block: u64::from_le_bytes([
                data[464], data[465], data[466], data[467],
                data[468], data[469], data[470], data[471],
            ]),
            last_error_func: data[472..504].try_into().unwrap(),
            mount_opts: data[504..568].try_into().unwrap(),
            usr_quota_inum: u32::from_le_bytes([data[568], data[569], data[570], data[571]]),
            grp_quota_inum: u32::from_le_bytes([data[572], data[573], data[574], data[575]]),
            overhead_blocks: u32::from_le_bytes([data[576], data[577], data[578], data[579]]),
            backup_bgs: [
                u32::from_le_bytes([data[580], data[581], data[582], data[583]]),
                u32::from_le_bytes([data[584], data[585], data[586], data[587]]),
            ],
            encrypt_algos: data[588..592].try_into().unwrap(),
            encrypt_pw_salt: data[592..608].try_into().unwrap(),
            lpf_ino: u32::from_le_bytes([data[608], data[609], data[610], data[611]]),
            prj_quota_inum: u32::from_le_bytes([data[612], data[613], data[614], data[615]]),
            checksum_seed: u32::from_le_bytes([data[616], data[617], data[618], data[619]]),
            reserved: [0u8; 988],
            checksum: u32::from_le_bytes([data[1020], data[1021], data[1022], data[1023]]),
        })
    }

    pub fn block_size(&self) -> u32 {
        1024 << self.log_block_size
    }

    pub fn free_blocks_count(&self) -> u64 {
        ((self.free_blocks_count_hi as u64) << 32) | (self.free_blocks_count_lo as u64)
    }

    pub fn blocks_count(&self) -> u64 {
        ((self.blocks_count_hi as u64) << 32) | (self.blocks_count_lo as u64)
    }
}

pub struct Ext4BlockGroupDescriptor {
    block_bitmap_lo: u32,
    inode_bitmap_lo: u32,
    inode_table_lo: u32,
    free_blocks_count_lo: u16,
    free_inodes_count_lo: u16,
    used_dirs_count_lo: u16,
    flags: u16,
    exclude_bitmap_lo: u32,
    block_bitmap_hi: u32,
    inode_bitmap_hi: u32,
    inode_table_hi: u32,
    free_blocks_count_hi: u16,
    free_inodes_count_hi: u16,
    used_dirs_count_hi: u16,
    itable_unused_lo: u16,
    checksum: u32,
}

impl Ext4BlockGroupDescriptor {
    pub fn block_bitmap(&self) -> u64 {
        ((self.block_bitmap_hi as u64) << 32) | (self.block_bitmap_lo as u64)
    }

    pub fn inode_bitmap(&self) -> u64 {
        ((self.inode_bitmap_hi as u64) << 32) | (self.inode_bitmap_lo as u64)
    }

    pub fn inode_table(&self) -> u64 {
        ((self.inode_table_hi as u64) << 32) | (self.inode_table_lo as u64)
    }
}

#[repr(C, packed)]
pub struct Ext4Inode {
    mode: u16,
    uid: u16,
    size_lo: u32,
    atime: u32,
    ctime: u32,
    mtime: u32,
    dtime: u32,
    gid: u16,
    links_count: u16,
    blocks_lo: u32,
    flags: u32,
    osd1: u32,
    /// i_block 的 60 个原始字节：extent 树的根（与磁盘布局一致）。
    i_block: [u8; 60],
    generation: u32,
    file_acl_lo: u32,
    size_hi: u32,
    obf_addr: u32,
    blocks_hi: u16,
    file_acl_hi: u16,
    uid_hi: u16,
    gid_hi: u16,
    checksum_lo: u16,
    reserved: [u8; 12],
    checksum_hi: u32,
    extra_isize: u16,
    checksum_extra: u16,
    ctime_extra: u32,
    mtime_extra: u32,
    atime_extra: u32,
    crtime: u32,
    crtime_extra: u32,
    version_hi: u32,
    projid: u32,
}

impl Ext4Inode {
    pub fn size(&self) -> u64 {
        ((self.size_hi as u64) << 32) | (self.size_lo as u64)
    }

    pub fn is_dir(&self) -> bool {
        self.mode & 0x4000 != 0
    }

    pub fn is_file(&self) -> bool {
        self.mode & 0x8000 != 0
    }

    pub fn is_symlink(&self) -> bool {
        self.mode & 0xA000 == 0xA000
    }

    pub fn uses_extents(&self) -> bool {
        self.flags & 0x80000 != 0
    }
}

#[repr(C, packed)]
pub struct Ext4ExtentHeader {
    magic: u16,
    entries: u16,
    max: u16,
    depth: u16,
    generation: u32,
}

#[repr(C, packed)]
pub struct Ext4ExtentIdx {
    block: u32,
    leaf_lo: u32,
    leaf_hi: u16,
    unused: u16,
}

impl Ext4ExtentIdx {
    pub fn leaf(&self) -> u64 {
        ((self.leaf_hi as u64) << 32) | (self.leaf_lo as u64)
    }
}

#[repr(C, packed)]
pub struct Ext4Extent {
    block: u32,
    len: u16,
    start_lo: u32,
    start_hi: u16,
}

impl Ext4Extent {
    pub fn start(&self) -> u64 {
        ((self.start_hi as u64) << 32) | (self.start_lo as u64)
    }
}

#[repr(C, packed)]
pub struct Ext4DirEntry {
    inode: u32,
    rec_len: u16,
    name_len: u8,
    file_type: u8,
}

pub struct Ext4Filesystem {
    superblock: Ext4Superblock,
    block_size: u32,
    block_groups: Vec<Ext4BlockGroupDescriptor>,
    inode_table_cache: Vec<u8>,
    group_desc_blocks: u32,
}

impl Ext4Filesystem {
    pub fn mount(device_offset: u64) -> Result<Self, &'static str> {
        let superblock = Ext4Superblock::read(device_offset)?;
        if superblock.blocks_per_group == 0 || superblock.blocks_count() == 0 {
            return Err("ext4 superblock has invalid geometry");
        }
        if superblock.desc_size != 0 && superblock.desc_size != 32 && superblock.desc_size != 64 {
            return Err("ext4 unsupported descriptor size");
        }
        let block_size = superblock.block_size();

        let blocks_per_group = superblock.blocks_per_group;
        let total_blocks = superblock.blocks_count();
        let group_count = ((total_blocks - superblock.first_data_block as u64) + blocks_per_group as u64 - 1) / blocks_per_group as u64;

        if group_count > 1024 {
            return Err("ext4 too many block groups");
        }
        let gdt_start_block = if block_size == 1024 { 2 } else { 1 };
        let desc_size = superblock.desc_size.max(32) as u32;
        let group_desc_blocks = (group_count * desc_size as u64 + block_size as u64 - 1) / block_size as u64;

        let mut group_desc_data = vec![0u8; group_desc_blocks as usize * block_size as usize];

        for i in 0..group_desc_blocks {
            let sector_idx = (gdt_start_block + i) * (block_size / SECTOR_SIZE as u32) as u64;
            let sectors_per_block = (block_size / SECTOR_SIZE as u32) as u64;
            for j in 0..sectors_per_block {
                let mut sector = [0u8; SECTOR_SIZE];
                read_sector(sector_idx + j, &mut sector)?;
                let offset = (i * block_size as u64 + j * SECTOR_SIZE as u64) as usize;
                let count = (group_desc_data.len() - offset).min(SECTOR_SIZE);
                if count > 0 {
                    group_desc_data[offset..offset + count].copy_from_slice(&sector[..count]);
                }
            }
        }

        let mut block_groups = Vec::new();
        for i in 0..group_count as usize {
            let offset = i * desc_size as usize;
            if offset + 32 <= group_desc_data.len() {
                let desc = Ext4BlockGroupDescriptor {
                    block_bitmap_lo: u32::from_le_bytes([
                        group_desc_data[offset], group_desc_data[offset+1],
                        group_desc_data[offset+2], group_desc_data[offset+3]
                    ]),
                    inode_bitmap_lo: u32::from_le_bytes([
                        group_desc_data[offset+4], group_desc_data[offset+5],
                        group_desc_data[offset+6], group_desc_data[offset+7]
                    ]),
                    inode_table_lo: u32::from_le_bytes([
                        group_desc_data[offset+8], group_desc_data[offset+9],
                        group_desc_data[offset+10], group_desc_data[offset+11]
                    ]),
                    free_blocks_count_lo: u16::from_le_bytes([
                        group_desc_data[offset+12], group_desc_data[offset+13]
                    ]),
                    free_inodes_count_lo: u16::from_le_bytes([
                        group_desc_data[offset+14], group_desc_data[offset+15]
                    ]),
                    used_dirs_count_lo: u16::from_le_bytes([
                        group_desc_data[offset+16], group_desc_data[offset+17]
                    ]),
                    flags: u16::from_le_bytes([
                        group_desc_data[offset+18], group_desc_data[offset+19]
                    ]),
                    exclude_bitmap_lo: u32::from_le_bytes([
                        group_desc_data[offset+20], group_desc_data[offset+21],
                        group_desc_data[offset+22], group_desc_data[offset+23]
                    ]),
                    block_bitmap_hi: u32::from_le_bytes([
                        group_desc_data[offset+24], group_desc_data[offset+25],
                        group_desc_data[offset+26], group_desc_data[offset+27]
                    ]),
                    inode_bitmap_hi: u32::from_le_bytes([
                        group_desc_data[offset+28], group_desc_data[offset+29],
                        group_desc_data[offset+30], group_desc_data[offset+31]
                    ]),
                    inode_table_hi: 0,
                    free_blocks_count_hi: 0,
                    free_inodes_count_hi: 0,
                    used_dirs_count_hi: 0,
                    itable_unused_lo: 0,
                    checksum: 0,
                };
                block_groups.push(desc);
            }
        }

        Ok(Self {
            superblock,
            block_size,
            block_groups,
            inode_table_cache: Vec::new(),
            group_desc_blocks: group_desc_blocks as u32,
        })
    }

    pub fn read_block(&self, block: u64, output: &mut [u8]) -> Result<(), &'static str> {
        let sector = block * (self.block_size / SECTOR_SIZE as u32) as u64;
        let sectors_per_block = (self.block_size / SECTOR_SIZE as u32) as u64;

        for i in 0..sectors_per_block {
            let mut sector_data = [0u8; SECTOR_SIZE];
            read_sector(sector + i, &mut sector_data)?;
            let offset = (i * SECTOR_SIZE as u64) as usize;
            let count = (output.len() - offset).min(SECTOR_SIZE);
            if count > 0 {
                output[offset..offset + count].copy_from_slice(&sector_data[..count]);
            }
        }
        Ok(())
    }

    pub fn read_inode(&self, inode_num: u32) -> Result<Ext4Inode, &'static str> {
        // inode 编号从 1 开始（1..10 是保留 inode，2 是根目录），下标 = ino - 1。
        if inode_num == 0 || inode_num > self.superblock.inodes_count {
            return Err("Invalid inode number");
        }
        let inode_index = inode_num - 1;
        let inodes_per_group = self.superblock.inodes_per_group;
        if inodes_per_group == 0 {
            return Err("ext4 superblock has zero inodes per group");
        }
        let group = inode_index / inodes_per_group;
        let index = inode_index % inodes_per_group;
        if group as usize >= self.block_groups.len() {
            return Err("Inode group out of range");
        }

        let inode_table = self.block_groups[group as usize].inode_table();
        let inode_size = self.superblock.inode_size as u64;
        let byte_offset = index as u64 * inode_size;
        let inode_block = inode_table + byte_offset / self.block_size as u64;
        let inode_offset = (byte_offset % self.block_size as u64) as usize;

        let mut block_data = vec![0u8; self.block_size as usize];
        self.read_block(inode_block, &mut block_data)?;
        if inode_offset + 160 > block_data.len() {
            // 256 字节 inode 在 1 KiB 块上会跨块；本内核只支持不跨块的情形。
            return Err("Inode crosses a block boundary");
        }
        let inode_bytes = &block_data[inode_offset..inode_offset + 160];

        // 真实 ext4 inode 布局（偏移量按 ext4 规范，之前的实现把 i_block 当成 u64 数组、
        // 各字段偏移整体错位，读大文件时会拿到垃圾 size 与 extent）。
        let u16_at = |offset: usize| {
            u16::from_le_bytes([inode_bytes[offset], inode_bytes[offset + 1]])
        };
        let u32_at = |offset: usize| {
            u32::from_le_bytes([
                inode_bytes[offset],
                inode_bytes[offset + 1],
                inode_bytes[offset + 2],
                inode_bytes[offset + 3],
            ])
        };
        let mut i_block = [0u8; 60];
        i_block.copy_from_slice(&inode_bytes[40..100]);

        Ok(Ext4Inode {
            mode: u16_at(0),
            uid: u16_at(2),
            size_lo: u32_at(4),
            atime: u32_at(8),
            ctime: u32_at(12),
            mtime: u32_at(16),
            dtime: u32_at(20),
            gid: u16_at(24),
            links_count: u16_at(26),
            blocks_lo: u32_at(28),
            flags: u32_at(32),
            osd1: u32_at(36),
            i_block,
            generation: u32_at(100),
            file_acl_lo: u32_at(104),
            size_hi: u32_at(108),
            obf_addr: u32_at(112),
            blocks_hi: u16_at(116),
            file_acl_hi: u16_at(118),
            uid_hi: u16_at(120),
            gid_hi: u16_at(122),
            checksum_lo: u16_at(124),
            reserved: [0; 12],
            extra_isize: u16_at(128),
            checksum_hi: 0,
            checksum_extra: 0,
            ctime_extra: u32_at(132),
            mtime_extra: u32_at(136),
            atime_extra: u32_at(140),
            crtime: u32_at(144),
            crtime_extra: u32_at(148),
            version_hi: u32_at(152),
            projid: u32_at(156),
        })
    }

    pub fn read_extent_data(&self, extent: &Ext4Extent, output: &mut [u8]) -> Result<(), &'static str> {
        let start_block = extent.start();
        let block_count = extent.len as u64;
        let mut offset = 0;

        for i in 0..block_count {
            if offset >= output.len() {
                break;
            }
            let mut block_data = vec![0u8; self.block_size as usize];
            self.read_block(start_block + i, &mut block_data)?;
            let count = (output.len() - offset).min(self.block_size as usize);
            output[offset..offset + count].copy_from_slice(&block_data[..count]);
            offset += count;
        }
        Ok(())
    }

    fn parse_extent_header(bytes: &[u8]) -> Result<Ext4ExtentHeader, &'static str> {
        if bytes.len() < 12 {
            return Err("extent header truncated");
        }
        Ok(Ext4ExtentHeader {
            magic: u16::from_le_bytes([bytes[0], bytes[1]]),
            entries: u16::from_le_bytes([bytes[2], bytes[3]]),
            max: u16::from_le_bytes([bytes[4], bytes[5]]),
            depth: u16::from_le_bytes([bytes[6], bytes[7]]),
            generation: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        })
    }

    fn extent_at(bytes: &[u8], index: usize) -> Result<Ext4Extent, &'static str> {
        let offset = 12 + index * 12;
        if bytes.len() < offset + 12 {
            return Err("extent entry truncated");
        }
        Ok(Ext4Extent {
            block: u32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ]),
            len: u16::from_le_bytes([bytes[offset + 4], bytes[offset + 5]]),
            // ee_start_hi @+6 (u16), ee_start_lo @+8 (u32)。原实现两者错位 +6/+10，
            // 把 start_lo 读成了 start_hi 开头，物理块号被放大 65536 倍。
            start_hi: u16::from_le_bytes([bytes[offset + 6], bytes[offset + 7]]),
            start_lo: u32::from_le_bytes([
                bytes[offset + 8],
                bytes[offset + 9],
                bytes[offset + 10],
                bytes[offset + 11],
            ]),
        })
    }

    fn extent_index_at(bytes: &[u8], index: usize) -> Result<u64, &'static str> {
        let offset = 12 + index * 12;
        if bytes.len() < offset + 12 {
            return Err("extent index truncated");
        }
        let leaf_lo = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]);
        let leaf_hi = u16::from_le_bytes([bytes[offset + 8], bytes[offset + 9]]);
        Ok(((leaf_hi as u64) << 32) | (leaf_lo as u64))
    }

    /// 读 extent 树：depth 0 直接映射，depth 1 走一层索引块。
    pub fn read_extent_tree(&self, inode: &Ext4Inode, output: &mut [u8]) -> Result<(), &'static str> {
        if !inode.uses_extents() {
            return Err("Inode does not use extents");
        }
        let header = Self::parse_extent_header(&inode.i_block)?;
        if header.magic != 0xF30A {
            return Err("Invalid extent header magic");
        }
        if header.depth == 0 {
            for index in 0..header.entries as usize {
                let extent = Self::extent_at(&inode.i_block, index)?;
                let offset = extent.block as usize * self.block_size as usize;
                if offset >= output.len() {
                    break;
                }
                let mut chunk = vec![0u8; self.block_size as usize];
                self.read_extent_data(&extent, &mut chunk)?;
                let count = (output.len() - offset).min(chunk.len());
                output[offset..offset + count].copy_from_slice(&chunk[..count]);
            }
            return Ok(());
        }
        for index in 0..header.entries as usize {
            let leaf = Self::extent_index_at(&inode.i_block, index)?;
            let mut block = vec![0u8; self.block_size as usize];
            self.read_block(leaf, &mut block)?;
            let leaf_header = Self::parse_extent_header(&block)?;
            if leaf_header.magic != 0xF30A {
                return Err("Invalid leaf extent header magic");
            }
            for leaf_index in 0..leaf_header.entries as usize {
                let extent = Self::extent_at(&block, leaf_index)?;
                let offset = extent.block as usize * self.block_size as usize;
                if offset >= output.len() {
                    continue;
                }
                let mut chunk = vec![0u8; self.block_size as usize];
                self.read_extent_data(&extent, &mut chunk)?;
                let count = (output.len() - offset).min(chunk.len());
                output[offset..offset + count].copy_from_slice(&chunk[..count]);
            }
        }
        Ok(())
    }

    pub fn read_directory(&self, inode: &Ext4Inode, output: &mut [Ext4FileInfo]) -> Result<usize, &'static str> {
        let mut dir_data = vec![0u8; inode.size() as usize];
        self.read_inode_data(inode, &mut dir_data)?;

        let mut count = 0;
        let mut offset = 0;

        while offset < dir_data.len() && count < output.len() {
            if offset + 8 > dir_data.len() {
                break;
            }

            let entry = Ext4DirEntry {
                inode: u32::from_le_bytes([
                    dir_data[offset], dir_data[offset+1], dir_data[offset+2], dir_data[offset+3]
                ]),
                rec_len: u16::from_le_bytes([dir_data[offset+4], dir_data[offset+5]]),
                name_len: dir_data[offset+6],
                file_type: dir_data[offset+7],
            };

            if entry.rec_len == 0 {
                break;
            }

            if entry.inode != 0 && entry.name_len > 0 {
                let name_start = offset + 8;
                let name_end = name_start + entry.name_len as usize;
                if name_end <= dir_data.len() {
                    let info = &mut output[count];
                    info.name.fill(0);
                    let copy_len = core::cmp::min(entry.name_len as usize, 255);
                    info.name[..copy_len].copy_from_slice(&dir_data[name_start..name_start + copy_len]);
                    info.name_length = copy_len;
                    info.inode = entry.inode;
                    info.is_dir = entry.file_type == EXT4_FT_DIR;

                    if let Ok(child_inode) = self.read_inode(entry.inode) {
                        info.size = child_inode.size();
                    }

                    count += 1;
                }
            }

            offset += entry.rec_len as usize;
        }

        Ok(count)
    }

    pub fn read_inode_data(&self, inode: &Ext4Inode, output: &mut [u8]) -> Result<(), &'static str> {
        if inode.uses_extents() {
            self.read_extent_tree(inode, output)
        } else {
            Err("Non-extent inodes not supported")
        }
    }

    // =========================================================================
    // 可写挂载：块分配 / inode 分配 / 目录项追加 / 文件创建
    // =========================================================================

    fn block_sectors(&self) -> u64 {
        (self.block_size / SECTOR_SIZE as u32) as u64
    }

    /// 写一个文件系统块（按扇区下发，末尾不足一块补零）。
    fn write_block(&self, block: u64, data: &[u8]) -> Result<(), &'static str> {
        let sectors = self.block_sectors();
        let start = block * sectors;
        let mut offset = 0usize;
        for index in 0..sectors {
            let mut sector = [0u8; SECTOR_SIZE];
            if offset < data.len() {
                let count = (data.len() - offset).min(SECTOR_SIZE);
                sector[..count].copy_from_slice(&data[offset..offset + count]);
                offset += count;
            }
            write_sector(start + index, &sector)?;
        }
        Ok(())
    }

    fn group_first_block(&self, group: u32) -> u64 {
        self.superblock.first_data_block as u64
            + group as u64 * self.superblock.blocks_per_group as u64
    }

    fn group_block_count(&self, group: u32) -> u64 {
        let first = self.group_first_block(group);
        let total = self.superblock.blocks_count();
        if first >= total {
            0
        } else {
            (total - first).min(self.superblock.blocks_per_group as u64)
        }
    }

    /// 块分配：扫块组的块位图找第一个 0 位，置 1 后回写位图、块组描述符与超级块。
    /// 位图里置 1 的元数据块（超级块/位图/inode 表）自然被跳过。
    pub fn alloc_block(&mut self) -> Result<u64, &'static str> {
        for group in 0..self.block_groups.len() {
            let bitmap = self.block_groups[group].block_bitmap();
            let mut buffer = vec![0u8; self.block_size as usize];
            self.read_block(bitmap, &mut buffer)?;
            let block_count = self.group_block_count(group as u32);
            for bit in 0..block_count {
                let byte = (bit / 8) as usize;
                if byte >= buffer.len() {
                    break;
                }
                let mask = 1u8 << (bit % 8);
                if buffer[byte] & mask == 0 {
                    buffer[byte] |= mask;
                    self.write_block(bitmap, &buffer)?;
                    self.block_groups[group].free_blocks_count_lo =
                        self.block_groups[group].free_blocks_count_lo.saturating_sub(1);
                    self.sync_group_descriptor(group as u32)?;
                    self.superblock.free_blocks_count_lo =
                        self.superblock.free_blocks_count_lo.saturating_sub(1);
                    self.sync_superblock()?;
                    return Ok(self.group_first_block(group as u32) + bit);
                }
            }
        }
        Err("ext4: no free blocks")
    }

    /// 归还一个数据块：位图清 0 并补回计数。
    pub fn free_block(&mut self, block: u64) -> Result<(), &'static str> {
        let blocks_per_group = self.superblock.blocks_per_group as u64;
        if block < self.superblock.first_data_block as u64 || blocks_per_group == 0 {
            return Err("ext4: invalid block to free");
        }
        let group = (block - self.superblock.first_data_block as u64) / blocks_per_group;
        if group as usize >= self.block_groups.len() {
            return Err("ext4: block group out of range");
        }
        let bit = block - self.group_first_block(group as u32);
        let bitmap = self.block_groups[group as usize].block_bitmap();
        let mut buffer = vec![0u8; self.block_size as usize];
        self.read_block(bitmap, &mut buffer)?;
        let byte = (bit / 8) as usize;
        if byte < buffer.len() {
            let mask = 1u8 << (bit % 8);
            if buffer[byte] & mask != 0 {
                buffer[byte] &= !mask;
                self.write_block(bitmap, &buffer)?;
                self.block_groups[group as usize].free_blocks_count_lo =
                    self.block_groups[group as usize].free_blocks_count_lo.saturating_add(1);
                self.sync_group_descriptor(group as u32)?;
                self.superblock.free_blocks_count_lo =
                    self.superblock.free_blocks_count_lo.saturating_add(1);
                self.sync_superblock()?;
            }
        }
        Ok(())
    }

    /// inode 分配：扫 inode 位图，返回新 inode 号。
    pub fn alloc_inode(&mut self) -> Result<u32, &'static str> {
        for group in 0..self.block_groups.len() {
            let bitmap = self.block_groups[group].inode_bitmap();
            let mut buffer = vec![0u8; self.block_size as usize];
            self.read_block(bitmap, &mut buffer)?;
            let per_group = self.superblock.inodes_per_group as usize;
            for bit in 0..per_group {
                let byte = bit / 8;
                if byte >= buffer.len() {
                    break;
                }
                let mask = 1u8 << (bit % 8);
                if buffer[byte] & mask == 0 {
                    buffer[byte] |= mask;
                    self.write_block(bitmap, &buffer)?;
                    self.block_groups[group].free_inodes_count_lo =
                        self.block_groups[group].free_inodes_count_lo.saturating_sub(1);
                    self.sync_group_descriptor(group as u32)?;
                    self.superblock.free_inodes_count =
                        self.superblock.free_inodes_count.saturating_sub(1);
                    self.sync_superblock()?;
                    return Ok(group as u32 * self.superblock.inodes_per_group + bit as u32 + 1);
                }
            }
        }
        Err("ext4: no free inodes")
    }

    fn sync_group_descriptor(&mut self, group: u32) -> Result<(), &'static str> {
        let free_blocks = self.block_groups[group as usize].free_blocks_count_lo;
        let free_inodes = self.block_groups[group as usize].free_inodes_count_lo;
        let used_dirs = self.block_groups[group as usize].used_dirs_count_lo;
        let desc_size = self.superblock.desc_size.max(32) as u64;
        let gdt_start = if self.block_size == 1024 { 2u64 } else { 1u64 };
        let byte_offset = gdt_start * self.block_size as u64 + group as u64 * desc_size;
        let block = byte_offset / self.block_size as u64;
        let within = (byte_offset % self.block_size as u64) as usize;
        let mut buffer = vec![0u8; self.block_size as usize];
        self.read_block(block, &mut buffer)?;
        buffer[within + 12..within + 14].copy_from_slice(&free_blocks.to_le_bytes());
        buffer[within + 14..within + 16].copy_from_slice(&free_inodes.to_le_bytes());
        buffer[within + 16..within + 18].copy_from_slice(&used_dirs.to_le_bytes());
        self.write_block(block, &buffer)
    }

    fn sync_superblock(&mut self) -> Result<(), &'static str> {
        let sb_block = 1024u64 / self.block_size as u64;
        let mut buffer = vec![0u8; self.block_size as usize];
        self.read_block(sb_block, &mut buffer)?;
        buffer[12..16].copy_from_slice(&self.superblock.free_blocks_count_lo.to_le_bytes());
        buffer[16..20].copy_from_slice(&self.superblock.free_inodes_count.to_le_bytes());
        self.write_block(sb_block, &buffer)
    }

    fn write_inode_bytes(&self, inode_num: u32, bytes: &[u8]) -> Result<(), &'static str> {
        // inode 编号从 1 开始，first_ino(11) 只是「第一个普通 inode」，不能当下标基线。
        let inode_index = inode_num - 1;
        let group = inode_index / self.superblock.inodes_per_group;
        let index = inode_index % self.superblock.inodes_per_group;
        let inode_table = self.block_groups[group as usize].inode_table();
        let inode_size = self.superblock.inode_size as u64;
        let byte_offset = index as u64 * inode_size;
        let block = inode_table + byte_offset / self.block_size as u64;
        let offset = (byte_offset % self.block_size as u64) as usize;
        let mut buffer = vec![0u8; self.block_size as usize];
        self.read_block(block, &mut buffer)?;
        let count = bytes.len().min(self.block_size as usize - offset);
        buffer[offset..offset + count].copy_from_slice(&bytes[..count]);
        self.write_block(block, &buffer)
    }

    fn inode_bytes(&self, inode_num: u32) -> Result<Vec<u8>, &'static str> {
        // inode 编号从 1 开始，first_ino(11) 只是「第一个普通 inode」，不能当下标基线。
        let inode_index = inode_num - 1;
        let group = inode_index / self.superblock.inodes_per_group;
        let index = inode_index % self.superblock.inodes_per_group;
        let inode_table = self.block_groups[group as usize].inode_table();
        let inode_size = self.superblock.inode_size as u64;
        let byte_offset = index as u64 * inode_size;
        let block = inode_table + byte_offset / self.block_size as u64;
        let offset = (byte_offset % self.block_size as u64) as usize;
        let mut buffer = vec![0u8; self.block_size as usize];
        self.read_block(block, &mut buffer)?;
        let count = (inode_size as usize).min(self.block_size as usize - offset);
        Ok(buffer[offset..offset + count].to_vec())
    }

    /// 在目录里找一条名字匹配的目录项，返回 (inode, 目录内偏移)。
    pub fn find_dir_entry(
        &self,
        dir_inode: &Ext4Inode,
        name: &str,
    ) -> Result<Option<(u32, usize)>, &'static str> {
        let mut data = vec![0u8; dir_inode.size() as usize];
        self.read_inode_data(dir_inode, &mut data)?;
        let mut offset = 0usize;
        while offset + 8 <= data.len() {
            let inode = u32::from_le_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ]);
            let rec_len = u16::from_le_bytes([data[offset + 4], data[offset + 5]]) as usize;
            let name_len = data[offset + 6] as usize;
            if rec_len < 8 || offset + rec_len > data.len() {
                break;
            }
            if inode != 0 && name_len == name.len() && offset + 8 + name_len <= data.len() {
                if &data[offset + 8..offset + 8 + name_len] == name.as_bytes() {
                    return Ok(Some((inode, offset)));
                }
            }
            offset += rec_len;
        }
        Ok(None)
    }

    /// 追加目录项：优先切分最后一条目录项的 rec_len 空隙，切不出来再报错。
    fn append_dir_entry(
        &mut self,
        dir_inode_num: u32,
        dir_inode: &mut Ext4Inode,
        child_inode: u32,
        name: &str,
        file_type: u8,
    ) -> Result<(), &'static str> {
        let size = dir_inode.size() as usize;
        let mut data = vec![0u8; size];
        self.read_inode_data(dir_inode, &mut data)?;
        let needed = 8 + name.len();
        let aligned = (needed + 3) & !3;
        let mut offset = 0usize;
        let mut slot: Option<(usize, usize)> = None;
        while offset + 8 <= data.len() {
            let rec_len = u16::from_le_bytes([data[offset + 4], data[offset + 5]]) as usize;
            let name_len = data[offset + 6] as usize;
            if rec_len < 8 || offset + rec_len > data.len() {
                break;
            }
            let used = 8 + ((name_len + 3) & !3);
            if rec_len >= used + aligned {
                slot = Some((offset, used));
            }
            offset += rec_len;
        }
        let Some((entry_offset, used)) = slot else {
            return Err("ext4: no free directory slot in the target directory");
        };
        let new_offset = entry_offset + used;
        let new_rec_len = {
            let old = u16::from_le_bytes([data[entry_offset + 4], data[entry_offset + 5]]) as usize;
            old - used
        };
        data[entry_offset + 4..entry_offset + 6]
            .copy_from_slice(&(used as u16).to_le_bytes());
        let entry = &mut data[new_offset..new_offset + new_rec_len];
        entry[0..4].copy_from_slice(&child_inode.to_le_bytes());
        entry[4..6].copy_from_slice(&(new_rec_len as u16).to_le_bytes());
        entry[6] = name.len() as u8;
        entry[7] = file_type;
        entry[8..8 + name.len()].copy_from_slice(name.as_bytes());

        // 把改动写回目录的数据块（目录数据同样按 extent 定位）。
        self.write_inode_data(dir_inode, &data)?;
        let mut raw = self.inode_bytes(dir_inode_num)?;
        let now = crate::interrupts::ticks() as u32;
        raw[16..20].copy_from_slice(&now.to_le_bytes());
        self.write_inode_bytes(dir_inode_num, &raw)?;
        Ok(())
    }

    /// 覆盖写目录/文件的数据区（只处理调用者已经分配好的 extent 范围）。
    fn write_inode_data(&mut self, inode: &Ext4Inode, data: &[u8]) -> Result<(), &'static str> {
        let mut copied = 0usize;
        let header = Self::parse_extent_header(&inode.i_block)?;
        if header.magic != 0xF30A {
            return Err("ext4: inode has no extent header");
        }
        for index in 0..header.entries as usize {
            let extent = Self::extent_at(&inode.i_block, index)?;
            let start_block = extent.start();
            for block_index in 0..extent.len as u64 {
                let offset = (extent.block as u64 + block_index) as usize * self.block_size as usize;
                if offset >= data.len() {
                    break;
                }
                let count = (data.len() - offset).min(self.block_size as usize);
                self.write_block(
                    start_block + block_index,
                    &data[offset..offset + count],
                )?;
                copied += count;
            }
        }
        if copied == 0 && !data.is_empty() {
            return Err("ext4: inode has no data extents");
        }
        Ok(())
    }

    /// 释放 inode 数据区占用的全部块（覆盖写之前调用）。
    fn free_inode_data(&mut self, inode: &Ext4Inode) -> Result<u32, &'static str> {
        let mut freed = 0u32;
        if !inode.uses_extents() {
            return Ok(0);
        }
        let header = Self::parse_extent_header(&inode.i_block)?;
        if header.magic != 0xF30A {
            return Ok(0);
        }
        for index in 0..header.entries as usize {
            let extent = Self::extent_at(&inode.i_block, index)?;
            let start = extent.start();
            for block_index in 0..extent.len as u64 {
                self.free_block(start + block_index)?;
                freed += 1;
            }
        }
        Ok(freed)
    }

    /// 把 `data` 写进一个 inode：分配块、拼 extent 树、写 inode（新建或覆盖）。
    fn write_inode_data_blocks(&mut self, inode_num: u32, data: &[u8]) -> Result<u64, &'static str> {
        let block_size = self.block_size as usize;
        let block_count = if data.is_empty() {
            0
        } else {
            (data.len() + block_size - 1) / block_size
        };
        let mut extents: Vec<(u64, u16)> = Vec::new();
        let mut blocks_written = 0u64;
        for index in 0..block_count {
            let block = self.alloc_block()?;
            blocks_written += 1;
            let start = index * block_size;
            let end = (start + block_size).min(data.len());
            self.write_block(block, &data[start..end])?;
            // 连续块合并成一个 extent（extent.len 到 32768 封顶）。
            match extents.last_mut() {
                Some((last_start, last_len))
                    if *last_start + *last_len as u64 == block && *last_len < 32_768 =>
                {
                    *last_len += 1;
                }
                _ => {
                    if extents.len() >= 4 {
                        return Err("ext4: file needs more than 4 extents (grow the tree first)");
                    }
                    extents.push((block, 1));
                }
            }
        }

        let mut raw = self.inode_bytes(inode_num)?;
        let size = data.len() as u32;
        raw[4..8].copy_from_slice(&size.to_le_bytes());
        raw[108..112].copy_from_slice(&0u32.to_le_bytes());
        let sectors = (blocks_written * self.block_sectors()) as u32;
        raw[28..32].copy_from_slice(&sectors.to_le_bytes());
        // extent 头 + 最多 4 个 extent
        raw[40..42].copy_from_slice(&0xF30Au16.to_le_bytes());
        raw[42..44].copy_from_slice(&(extents.len() as u16).to_le_bytes());
        raw[44..46].copy_from_slice(&4u16.to_le_bytes());
        raw[46..48].copy_from_slice(&0u16.to_le_bytes());
        raw[48..52].copy_from_slice(&0u32.to_le_bytes());
        for (index, (start, len)) in extents.iter().enumerate() {
            let offset = 52 + index * 12;
            raw[offset..offset + 4].copy_from_slice(&0u32.to_le_bytes());
            raw[offset + 4..offset + 6].copy_from_slice(&len.to_le_bytes());
            // ee_start_hi @+6（u16）、ee_start_lo @+8（u32）；原实现写成 lo@+6 / hi@+10，
            // 与解析侧同样错位，导致写出的 extent 块号在外部工具看来是垃圾。
            raw[offset + 6..offset + 8]
                .copy_from_slice(&(((*start >> 32) & 0xFFFF) as u16).to_le_bytes());
            raw[offset + 8..offset + 12]
                .copy_from_slice(&((*start & 0xFFFF_FFFF) as u32).to_le_bytes());
        }
        self.write_inode_bytes(inode_num, &raw)?;
        Ok(blocks_written)
    }

    /// 在根目录下写入 `name`：不存在则新建 inode，存在则覆盖数据区。
    pub fn write_file(&mut self, name: &str, data: &[u8]) -> Result<(u32, u64), &'static str> {
        let name = name.trim_start_matches('/');
        if name.is_empty() || name.contains('/') || name.len() > 200 {
            return Err("ext4: only single-component names are supported");
        }
        let root_num = 2u32;
        let mut root = self.read_inode(root_num)?;
        if !root.is_dir() {
            return Err("ext4: inode 2 is not a directory");
        }
        match self.find_dir_entry(&root, name)? {
            Some((existing, _offset)) => {
                let mut target = self.read_inode(existing)?;
                self.free_inode_data(&target)?;
                let blocks = self.write_inode_data_blocks(existing, data)?;
                target = self.read_inode(existing)?;
                let now = crate::interrupts::ticks() as u32;
                let mut raw = self.inode_bytes(existing)?;
                raw[16..20].copy_from_slice(&now.to_le_bytes());
                self.write_inode_bytes(existing, &raw)?;
                return Ok((existing, blocks));
            }
            None => {}
        }
        let inode_num = self.alloc_inode()?;
        let mut raw = self.inode_bytes(inode_num)?;
        raw.fill(0);
        raw[0..2].copy_from_slice(&0x81A4u16.to_le_bytes());
        raw[26..28].copy_from_slice(&1u16.to_le_bytes());
        raw[32..36].copy_from_slice(&0x0008_0000u32.to_le_bytes());
        if raw.len() >= 130 {
            raw[128..130].copy_from_slice(&32u16.to_le_bytes());
        }
        let now = crate::interrupts::ticks() as u32;
        raw[8..12].copy_from_slice(&now.to_le_bytes());
        raw[12..16].copy_from_slice(&now.to_le_bytes());
        raw[16..20].copy_from_slice(&now.to_le_bytes());
        raw[144..148].copy_from_slice(&now.to_le_bytes());
        self.write_inode_bytes(inode_num, &raw)?;
        let blocks = self.write_inode_data_blocks(inode_num, data)?;
        let mut dir_inode = self.read_inode(root_num)?;
        self.append_dir_entry(root_num, &mut dir_inode, inode_num, name, 1)?;
        Ok((inode_num, blocks))
    }

    pub fn read_file(&self, path: &str, output: &mut [u8]) -> Result<Option<usize>, &'static str> {
        let components: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let mut current_inode = 2;

        for (i, component) in components.iter().enumerate() {
            let inode = self.read_inode(current_inode)?;

            if !inode.is_dir() {
                return Err("Not a directory");
            }

            let mut entries = [Ext4FileInfo::empty(); 128];
            let count = self.read_directory(&inode, &mut entries)?;

            let mut found = false;
            for j in 0..count {
                let name = core::str::from_utf8(&entries[j].name[..entries[j].name_length])
                    .map_err(|_| "Invalid UTF-8")?;
                if name == *component {
                    current_inode = entries[j].inode;
                    found = true;

                    if i == components.len() - 1 {
                        let file_inode = self.read_inode(current_inode)?;
                        if file_inode.is_dir() {
                            return Err("Path is a directory");
                        }
                        let size = file_inode.size() as usize;
                        if size > output.len() {
                            return Err("Buffer too small");
                        }
                        self.read_inode_data(&file_inode, output)?;
                        return Ok(Some(size));
                    }
                    break;
                }
            }

            if !found {
                return Ok(None);
            }
        }

        Ok(None)
    }

    pub fn list_files(&self, inode_num: u32, output: &mut [Ext4FileInfo]) -> Result<usize, &'static str> {
        let inode = self.read_inode(inode_num)?;
        if !inode.is_dir() {
            return Err("Not a directory");
        }
        self.read_directory(&inode, output)
    }
}

static EXT4_FS: spin::Once<crate::sync::Mutex<Option<Ext4Filesystem>>> = spin::Once::new();

pub fn init_ext4(device_offset: u64) -> Result<(), &'static str> {
    let fs = Ext4Filesystem::mount(device_offset)?;
    EXT4_FS.call_once(|| crate::sync::Mutex::new(Some(fs)));
    crate::serial::write_str("ext4 filesystem mounted (read-only)\n");
    Ok(())
}

pub fn ext4_read_file(path: &str, output: &mut [u8]) -> Result<Option<usize>, &'static str> {
    EXT4_FS.get()
        .ok_or("ext4 not mounted")?
        .lock()
        .as_ref()
        .ok_or("ext4 not initialized")?
        .read_file(path, output)
}

pub fn ext4_list_files(inode: u32, output: &mut [Ext4FileInfo]) -> Result<usize, &'static str> {
    EXT4_FS.get()
        .ok_or("ext4 not mounted")?
        .lock()
        .as_ref()
        .ok_or("ext4 not initialized")?
        .list_files(inode, output)
}

pub fn ext4_is_mounted() -> bool {
    EXT4_FS.get().is_some()
}

pub struct Ext4Geometry {
    pub block_size: u32,
    pub groups: usize,
    pub free_blocks: u64,
    pub free_inodes: u32,
}

pub fn ext4_geometry() -> Result<Ext4Geometry, &'static str> {
    let guard = EXT4_FS.get().ok_or("ext4 not mounted")?.lock();
    let fs = guard.as_ref().ok_or("ext4 not initialized")?;
    Ok(Ext4Geometry {
        block_size: fs.block_size,
        groups: fs.block_groups.len(),
        free_blocks: fs.superblock.free_blocks_count(),
        free_inodes: fs.superblock.free_inodes_count,
    })
}

pub struct Ext4WriteOutcome {
    pub path: &'static str,
    pub inode: u32,
    pub blocks: u64,
    pub free_blocks_before: u64,
    pub free_blocks_after: u64,
    pub free_inodes_before: u32,
    pub free_inodes_after: u32,
    pub bytes_written: usize,
    pub read_back: usize,
    pub content_match: bool,
    pub dir_listed: bool,
}

const DEMO_PATH: &str = "CREAMOS.TXT";
const DEMO_PAYLOAD: &[u8] = b"CREAMOS-EXT4-WRITABLE-0123456789\nsecond line survives too\n";

/// `ext4write` 的自检：写文件 -> 读回比对 -> 目录里能看到。
pub fn ext4_write_demo() -> Result<Ext4WriteOutcome, &'static str> {
    let (inode, blocks, free_blocks_before, free_inodes_before) = {
        let mut guard = EXT4_FS.get().ok_or("ext4 not mounted")?.lock();
        let fs = guard.as_mut().ok_or("ext4 not initialized")?;
        let before_blocks = fs.superblock.free_blocks_count();
        let before_inodes = fs.superblock.free_inodes_count;
        let (inode, blocks) = fs.write_file(DEMO_PATH, DEMO_PAYLOAD)?;
        (inode, blocks, before_blocks, before_inodes)
    };

    let mut buffer = vec![0u8; 4096];
    let read_back = ext4_read_file(DEMO_PATH, &mut buffer)?.unwrap_or(0);
    let content_match =
        read_back == DEMO_PAYLOAD.len() && &buffer[..read_back] == DEMO_PAYLOAD;

    let mut dir_listed = false;
    let mut entries: Vec<Ext4FileInfo> = (0..16).map(|_| Ext4FileInfo::empty()).collect();
    if let Ok(count) = ext4_list_files(2, &mut entries) {
        for entry in entries.iter().take(count.min(entries.len())) {
            if entry.name_length == DEMO_PATH.len()
                && &entry.name[..entry.name_length] == DEMO_PATH.as_bytes()
            {
                dir_listed = true;
            }
        }
    }

    let guard = EXT4_FS.get().ok_or("ext4 not mounted")?.lock();
    let fs = guard.as_ref().ok_or("ext4 not initialized")?;
    Ok(Ext4WriteOutcome {
        path: DEMO_PATH,
        inode,
        blocks,
        free_blocks_before,
        free_blocks_after: fs.superblock.free_blocks_count(),
        free_inodes_before,
        free_inodes_after: fs.superblock.free_inodes_count,
        bytes_written: DEMO_PAYLOAD.len(),
        read_back,
        content_match,
        dir_listed,
    })
}

