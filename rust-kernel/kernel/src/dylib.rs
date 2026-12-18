//! dylib.rs — ELF64 装载与动态符号重定位。
//!
//! 支持两种映像：
//!
//! * `ET_EXEC`：主程序，固定链接在 `vm::IMAGE_BASE`；
//! * `ET_DYN`：共享库（`.so`），由装载器选择基址，再按 `PT_LOAD` 复制、
//!   按 `.rela.dyn` / `.rela.plt` 逐条重定位。
//!
//! 符号解析：共享库里 `st_shndx == SHN_UNDEF` 的符号按名字到“可执行文件 +
//! 已装载库”的导出表里查；导出表来自 ELF 的 `.symtab`（可执行文件）或
//! `.dynsym`（共享库）。这样 guest 里静态链接的运行时（`cream_write` 等）
//! 就能被 `.so` 引用到。
//!
//! 支持的重定位类型：`R_X86_64_NONE(0)`、`R_X86_64_64(1)`、`R_X86_64_PC32(2)`、
//! `R_X86_64_COPY(5)`（跳过）、`R_X86_64_GLOB_DAT(6)`、`R_X86_64_JUMP_SLOT(7)`、
//! `R_X86_64_RELATIVE(8)`。

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::vm::{flush_tlb, Space, PAGE_MASK, PAGE_SIZE};

const PT_LOAD: u32 = 1;
const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const EM_X86_64: u16 = 0x3e;

const SHT_SYMTAB: u32 = 2;
const SHT_RELA: u32 = 4;
const SHT_DYNSYM: u32 = 11;
const SHN_UNDEF: u16 = 0;
const STB_GLOBAL: u8 = 1;
const STB_WEAK: u8 = 2;

const R_X86_64_NONE: u32 = 0;
const R_X86_64_64: u32 = 1;
const R_X86_64_PC32: u32 = 2;
const R_X86_64_COPY: u32 = 5;
const R_X86_64_GLOB_DAT: u32 = 6;
const R_X86_64_JUMP_SLOT: u32 = 7;
const R_X86_64_RELATIVE: u32 = 8;

/// 内嵌的动态库镜像：名字 → 字节。也支持从 VFS 读取同名文件（见 `image_for`）。
static EMBEDDED_LIBRARY: &[u8] = include_bytes!("../assets/libgreet.so");
const EMBEDDED_LIBRARY_NAME: &str = "libgreet.so";

#[derive(Clone, Copy)]
struct ProgramHeader {
    p_type: u32,
    p_flags: u32,
    p_offset: u64,
    p_vaddr: u64,
    p_filesz: u64,
    p_memsz: u64,
}

#[derive(Clone, Copy)]
struct SectionHeader {
    sh_type: u32,
    sh_offset: u64,
    sh_size: u64,
    sh_link: u32,
    sh_entsize: u64,
}

fn read_u16(image: &[u8], offset: usize) -> Result<u16, &'static str> {
    let bytes = image.get(offset..offset + 2).ok_or("truncated ELF image")?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(image: &[u8], offset: usize) -> Result<u32, &'static str> {
    let bytes = image.get(offset..offset + 4).ok_or("truncated ELF image")?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_u64(image: &[u8], offset: usize) -> Result<u64, &'static str> {
    let bytes = image.get(offset..offset + 8).ok_or("truncated ELF image")?;
    Ok(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

fn align_up(value: u64) -> u64 {
    (value + (PAGE_SIZE as u64 - 1)) & !(PAGE_SIZE as u64 - 1)
}

fn parse_program_headers(image: &[u8]) -> Result<Vec<ProgramHeader>, &'static str> {
    let phoff = read_u64(image, 32)? as usize;
    let phentsize = read_u16(image, 54)? as usize;
    let phnum = read_u16(image, 56)? as usize;
    if phentsize < 56 {
        return Err("unexpected program-header entry size");
    }
    let mut headers = Vec::with_capacity(phnum);
    for index in 0..phnum {
        let base = phoff + index * phentsize;
        headers.push(ProgramHeader {
            p_type: read_u32(image, base)?,
            p_flags: read_u32(image, base + 4)?,
            p_offset: read_u64(image, base + 8)?,
            p_vaddr: read_u64(image, base + 16)?,
            p_filesz: read_u64(image, base + 32)?,
            p_memsz: read_u64(image, base + 40)?,
        });
    }
    Ok(headers)
}

fn parse_section_headers(image: &[u8]) -> Result<Vec<SectionHeader>, &'static str> {
    let shoff = read_u64(image, 40)? as usize;
    let shentsize = read_u16(image, 58)? as usize;
    let shnum = read_u16(image, 60)? as usize;
    if shoff == 0 || shnum == 0 {
        return Ok(Vec::new());
    }
    if shentsize < 64 {
        return Err("unexpected section-header entry size");
    }
    let mut sections = Vec::with_capacity(shnum);
    for index in 0..shnum {
        let base = shoff + index * shentsize;
        sections.push(SectionHeader {
            sh_type: read_u32(image, base + 4)?,
            sh_offset: read_u64(image, base + 24)?,
            sh_size: read_u64(image, base + 32)?,
            sh_link: read_u32(image, base + 40)?,
            sh_entsize: read_u64(image, base + 56)?,
        });
    }
    Ok(sections)
}

fn parse_elf(image: &[u8]) -> Result<(u16, u64, Vec<ProgramHeader>, Vec<SectionHeader>), &'static str> {
    if image.len() < 64 || &image[0..4] != b"\x7fELF" {
        return Err("not an ELF file");
    }
    if image[4] != 2 {
        return Err("only 64-bit ELF images are supported");
    }
    if image[5] != 1 {
        return Err("only little-endian ELF images are supported");
    }
    let e_type = read_u16(image, 16)?;
    let e_machine = read_u16(image, 18)?;
    if e_machine != EM_X86_64 {
        return Err("elf machine is not x86_64");
    }
    let entry = read_u64(image, 24)?;
    Ok((e_type, entry, parse_program_headers(image)?, parse_section_headers(image)?))
}

/// 把一段 PT_LOAD 按页装入用户地址空间；同一页被多个段共享时先合并再拷贝。
fn load_segments(
    space: &mut Space,
    image: &[u8],
    headers: &[ProgramHeader],
    base: u64,
) -> Result<(u64, u64), &'static str> {
    struct PageData {
        data: Vec<u8>,
        writable: bool,
        executable: bool,
    }
    let mut pages: BTreeMap<u64, PageData> = BTreeMap::new();
    let mut lowest = u64::MAX;
    let mut highest = 0u64;
    for header in headers {
        if header.p_type != PT_LOAD || header.p_memsz == 0 {
            continue;
        }
        let segment_start = base
            .checked_add(header.p_vaddr)
            .ok_or("PT_LOAD address overflow")?;
        let segment_end = segment_start
            .checked_add(header.p_memsz)
            .ok_or("PT_LOAD address overflow")?;
        let file_end = segment_start
            .checked_add(header.p_filesz)
            .ok_or("PT_LOAD address overflow")?;
        if header.p_offset.checked_add(header.p_filesz).ok_or("PT_LOAD overflow")?
            > image.len() as u64
        {
            return Err("PT_LOAD points past the end of the image");
        }
        let mut address = segment_start & PAGE_MASK;
        let end = align_up(segment_end);
        while address < end {
            pages.entry(address).or_insert_with(|| PageData {
                data: vec![0u8; PAGE_SIZE],
                writable: false,
                executable: false,
            });
            address += PAGE_SIZE as u64;
        }
        // 拷贝落在该页里的文件字节（.bss 部分保持为零）。
        let mut cursor = segment_start;
        while cursor < file_end {
            let page_address = cursor & PAGE_MASK;
            let offset_in_page = (cursor - page_address) as usize;
            let amount = core::cmp::min(
                PAGE_SIZE - offset_in_page,
                (file_end - cursor) as usize,
            );
            let source_offset = (header.p_offset + (cursor - segment_start)) as usize;
            let page = pages.get_mut(&page_address).ok_or("missing page")?;
            page.data[offset_in_page..offset_in_page + amount]
                .copy_from_slice(&image[source_offset..source_offset + amount]);
            cursor += amount as u64;
        }
        // 权限按段设置（后面的段覆盖前面的，与 cxxldr 的合并语义一致）。
        let mut address = segment_start & PAGE_MASK;
        while address < align_up(segment_end) {
            if let Some(page) = pages.get_mut(&address) {
                page.writable |= header.p_flags & 0b010 != 0;
                page.executable |= header.p_flags & 0b001 != 0;
            }
            address += PAGE_SIZE as u64;
        }
        lowest = lowest.min(segment_start & PAGE_MASK);
        highest = highest.max(align_up(segment_end));
    }
    if pages.is_empty() {
        return Err("ELF image has no loadable segments");
    }
    for (address, page) in pages {
        let (physical, _) = space.alloc_page()?;
        space.map_page(address, physical, page.writable, page.executable)?;
        space.write(address, &page.data)?;
    }
    flush_tlb();
    Ok((lowest, highest))
}

fn symbol_name(image: &[u8], string_table: &SectionHeader, name_offset: u32) -> Result<String, &'static str> {
    let start = string_table.sh_offset as usize + name_offset as usize;
    if start >= image.len() {
        return Err("symbol name is outside the string table");
    }
    let mut end = start;
    while end < image.len() && image[end] != 0 {
        end += 1;
    }
    core::str::from_utf8(&image[start..end])
        .map(String::from)
        .map_err(|_| "symbol name is not UTF-8")
}

fn record_exports(
    space: &mut Space,
    image: &[u8],
    sections: &[SectionHeader],
    base: u64,
    dynamic_only: bool,
) -> Result<usize, &'static str> {
    let mut count = 0usize;
    for section in sections {
        let wanted = if dynamic_only {
            section.sh_type == SHT_DYNSYM
        } else {
            section.sh_type == SHT_SYMTAB || section.sh_type == SHT_DYNSYM
        };
        if !wanted {
            continue;
        }
        let string_table = sections
            .get(section.sh_link as usize)
            .ok_or("symbol table has no string table")?;
        let entry_size = if section.sh_entsize == 0 { 24 } else { section.sh_entsize } as usize;
        let count_entries = (section.sh_size as usize) / entry_size;
        for index in 0..count_entries {
            let offset = section.sh_offset as usize + index * entry_size;
            let name_offset = read_u32(image, offset)?;
            let info = *image.get(offset + 4).ok_or("truncated symbol")?;
            let shndx = read_u16(image, offset + 6)?;
            let value = read_u64(image, offset + 8)?;
            if name_offset == 0 || shndx == SHN_UNDEF {
                continue;
            }
            let binding = info >> 4;
            if binding != STB_GLOBAL && binding != STB_WEAK {
                continue;
            }
            let name = symbol_name(image, string_table, name_offset)?;
            if name.is_empty() {
                continue;
            }
            let address = if dynamic_only { base.wrapping_add(value) } else { value };
            // 后出现的定义覆盖前面的（同名弱符号/重复导出）。
            if let Some(slot) = space.exports.iter_mut().find(|(existing, _)| *existing == name) {
                slot.1 = address;
            } else {
                space.exports.push((name, address));
            }
            count += 1;
        }
    }
    Ok(count)
}

fn lookup_export(space: &Space, name: &str) -> Option<u64> {
    space
        .exports
        .iter()
        .rev()
        .find(|(existing, _)| existing == name)
        .map(|(_, address)| *address)
}

fn symbol_value(
    space: &Space,
    image: &[u8],
    sections: &[SectionHeader],
    symbol_table_index: usize,
    symbol_index: usize,
    base: u64,
) -> Result<u64, &'static str> {
    let table = sections
        .get(symbol_table_index)
        .ok_or("relocation references a missing symbol table")?;
    let string_table = sections
        .get(table.sh_link as usize)
        .ok_or("symbol table has no string table")?;
    let entry_size = if table.sh_entsize == 0 { 24 } else { table.sh_entsize } as usize;
    let offset = table.sh_offset as usize + symbol_index * entry_size;
    let name_offset = read_u32(image, offset)?;
    let shndx = read_u16(image, offset + 6)?;
    let value = read_u64(image, offset + 8)?;
    if shndx == SHN_UNDEF {
        let name = symbol_name(image, string_table, name_offset)?;
        if name.is_empty() {
            return Ok(0);
        }
        lookup_export(space, &name).ok_or("undefined symbol in shared library")
    } else {
        Ok(base.wrapping_add(value))
    }
}

fn apply_relocations(
    space: &mut Space,
    image: &[u8],
    sections: &[SectionHeader],
    base: u64,
) -> Result<u32, &'static str> {
    let mut applied = 0u32;
    for (section_index, section) in sections.iter().enumerate() {
        if section.sh_type != SHT_RELA {
            continue;
        }
        let entry_size = if section.sh_entsize == 0 { 24 } else { section.sh_entsize } as usize;
        let count = (section.sh_size as usize) / entry_size;
        for index in 0..count {
            let offset = section.sh_offset as usize + index * entry_size;
            let r_offset = read_u64(image, offset)?;
            let r_info = read_u64(image, offset + 8)?;
            let r_addend = read_u64(image, offset + 16)? as i64;
            let r_type = (r_info & 0xffff_ffff) as u32;
            let symbol_index = (r_info >> 32) as usize;
            let place = base.wrapping_add(r_offset);
            match r_type {
                R_X86_64_NONE => {}
                R_X86_64_RELATIVE => {
                    let value = base.wrapping_add(r_addend as u64);
                    space.write(place, &value.to_le_bytes())?;
                }
                R_X86_64_64 => {
                    let symbol = symbol_value(
                        space,
                        image,
                        sections,
                        section.sh_link as usize,
                        symbol_index,
                        base,
                    )?;
                    let value = symbol.wrapping_add(r_addend as u64);
                    space.write(place, &value.to_le_bytes())?;
                }
                R_X86_64_GLOB_DAT | R_X86_64_JUMP_SLOT => {
                    let symbol = symbol_value(
                        space,
                        image,
                        sections,
                        section.sh_link as usize,
                        symbol_index,
                        base,
                    )?;
                    space.write(place, &symbol.to_le_bytes())?;
                }
                R_X86_64_PC32 => {
                    let symbol = symbol_value(
                        space,
                        image,
                        sections,
                        section.sh_link as usize,
                        symbol_index,
                        base,
                    )?;
                    let value = symbol.wrapping_add(r_addend as u64).wrapping_sub(place);
                    space.write(place, &(value as u32).to_le_bytes())?;
                }
                R_X86_64_COPY => {
                    // 演示程序不做 copy relocation；保留为空实现。
                }
                other => {
                    let _ = section_index;
                    crate::serial::write_str("dylib: unsupported relocation type ");
                    crate::serial::write_u64(other as u64);
                    crate::serial::write_str("\n");
                    return Err("unsupported relocation type");
                }
            }
            applied += 1;
        }
    }
    Ok(applied)
}

/// 装载 ET_EXEC 主程序，返回入口地址。
pub fn load_executable(space: &mut Space, image: &[u8]) -> Result<u64, &'static str> {
    let (e_type, entry, headers, sections) = parse_elf(image)?;
    if e_type != ET_EXEC {
        return Err("main program is not ET_EXEC");
    }
    let (lowest, highest) = load_segments(space, image, &headers, 0)?;
    let entry_ok = headers.iter().any(|header| {
        header.p_type == PT_LOAD
            && entry >= header.p_vaddr
            && entry < header.p_vaddr + header.p_memsz
    });
    if !entry_ok {
        return Err("entry point is not inside any loadable segment");
    }
    space.regions.push(crate::vm::Region {
        base: lowest,
        len: highest - lowest,
        kind: crate::vm::RegionKind::Image,
        writable: false,
        executable: true,
        path: None,
        file_len: 0,
        shared: false,
        phys: Vec::new(),
        shm_id: None,
    });
    // 主程序符号进导出表（共享库的 undefined 符号靠它解析）。
    let exports = record_exports(space, image, &sections, 0, false)?;
    // 主程序自身的重定位（静态可执行文件通常没有，但保留通路）。
    let applied = apply_relocations(space, image, &sections, 0)?;
    crate::serial::write_str("dylib: exec loaded entry=0x");
    crate::serial::write_hex(entry);
    crate::serial::write_str(" exports=");
    crate::serial::write_u64(exports as u64);
    crate::serial::write_str(" relocations=");
    crate::serial::write_u64(applied as u64);
    crate::serial::write_str("\n");
    Ok(entry)
}

/// 装载 ET_DYN 共享库，返回装载基址（同时作为 dlopen 的 handle）。
pub fn load_shared(space: &mut Space, image: &[u8], name: &str) -> Result<u64, &'static str> {
    let (e_type, _entry, headers, sections) = parse_elf(image)?;
    if e_type != ET_DYN {
        return Err("shared library is not ET_DYN");
    }
    let mut total: u64 = 0;
    for header in &headers {
        if header.p_type == PT_LOAD {
            total = total.max(header.p_vaddr + header.p_memsz);
        }
    }
    // 所有 PT_LOAD 段按 4 KiB 页装载，基址按页对齐即可。
    let alignment: u64 = PAGE_SIZE as u64;
    let base = (space.next_lib + alignment - 1) & !(alignment - 1);
    let limit = base
        .checked_add(align_up(total))
        .ok_or("shared library address overflow")?;
    if limit > crate::vm::LIB_LIMIT {
        return Err("shared library does not fit in the library window");
    }
    space.next_lib = limit;
    let _ = name;
    let (lowest, highest) = load_segments(space, image, &headers, base)?;
    space.regions.push(crate::vm::Region {
        base: lowest,
        len: highest - lowest,
        kind: crate::vm::RegionKind::Lib,
        writable: false,
        executable: true,
        path: None,
        file_len: 0,
        shared: false,
        phys: Vec::new(),
        shm_id: None,
    });
    let relocations = apply_relocations(space, image, &sections, base)?;
    let exports = record_exports(space, image, &sections, base, true)?;
    space.libraries.push((String::from(name), base));
    crate::serial::write_str("dylib: loaded ");
    crate::serial::write_str(name);
    crate::serial::write_str(" base=0x");
    crate::serial::write_hex(base);
    crate::serial::write_str(" relocations=");
    crate::serial::write_u64(relocations as u64);
    crate::serial::write_str(" exports=");
    crate::serial::write_u64(exports as u64);
    crate::serial::write_str("\n");
    Ok(base)
}

/// 按名字取共享库镜像：优先内嵌，其次 VFS 上的 `/fat32/<name>`。
pub fn image_for(name: &str) -> Result<Vec<u8>, &'static str> {
    if name == EMBEDDED_LIBRARY_NAME {
        return Ok(EMBEDDED_LIBRARY.to_vec());
    }
    let path = alloc::format!("/fat32/{}", name);
    crate::VFS.lock().read_all(&path)
}

/// 解析共享库里的符号地址。
pub fn resolve_symbol(space: &Space, handle: u64, name: &str) -> Option<u64> {
    let _ = handle;
    lookup_export(space, name)
}
