//! fonts.rs — TrueType (.ttf) 字体加载、字形栅格化与系统字体切换。
//!
//! 只用 `alloc`，不依赖任何 C 库或 POSIX：
//! * 解析 sfnt 表目录、`head`/`maxp`/`hhea`/`hmtx`/`cmap`/`loca`/`glyf`/`name`；
//! * 把二次贝塞尔轮廓展平成线段，再用「4 条子扫描线 + 精确横向覆盖」做抗锯齿填充；
//! * 字形结果按 (字体槽, 码位, 像素尺寸) 缓存，避免每帧重算。
//!
//! 内置图集字体仍然可用；一旦从磁盘加载并启用 TTF，全系统文字都改走这里。

use super::*;
use alloc::string::String;
use alloc::vec::Vec;
use crate::sync::Mutex;

// no_std 下 `f32::floor/ceil/round` 属于 std，这里用整数转换实现等价语义。
pub fn float_floor(value: f32) -> f32 {
    let truncated = value as i32 as f32;
    if truncated > value {
        truncated - 1.0
    } else {
        truncated
    }
}

pub fn float_ceil(value: f32) -> f32 {
    let truncated = value as i32 as f32;
    if truncated < value {
        truncated + 1.0
    } else {
        truncated
    }
}

pub fn float_round(value: f32) -> f32 {
    let truncated = value as i32 as f32;
    if value - truncated >= 0.5 {
        truncated + 1.0
    } else {
        truncated
    }
}

/// 最多同时加载的 TTF 数量。
pub const MAX_TTF_FACES: usize = 8;
/// 字形缓存条目上限，超出后整体清空重建。
pub const GLYPH_CACHE_LIMIT: usize = 1200;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ActiveFont {
    /// 内置 MiSans 图集（默认）。
    Builtin,
    /// 已加载的 TTF 槽位。
    Ttf(u8),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct GlyphKey {
    pub face: u8,
    pub codepoint: u32,
    pub pixel_size: u16,
}

pub struct RasterGlyph {
    pub width: usize,
    pub height: usize,
    /// 位图左上角相对基线的偏移（x 向右，y 向下为正）。
    pub bearing_x: i16,
    pub bearing_y: i16,
    pub advance: i32,
    pub coverage: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Point {
    x: f32,
    y: f32,
    on_curve: bool,
}

#[derive(Clone, Copy)]
struct Edge {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

pub struct FontFace {
    data: Vec<u8>,
    pub name: String,
    pub byte_len: usize,
    units_per_em: u16,
    index_to_loc_format: i16,
    num_glyphs: u16,
    num_h_metrics: u16,
    ascender: i16,
    descender: i16,
    loca_offset: usize,
    glyf_offset: usize,
    hmtx_offset: usize,
    cmap_offset: usize,
    cmap_format: u16,
}

impl FontFace {
    fn u8_at(&self, offset: usize) -> Result<u8, &'static str> {
        self.data.get(offset).copied().ok_or("TTF 越界读取")
    }

    fn u16_at(&self, offset: usize) -> Result<u16, &'static str> {
        let bytes = self.data.get(offset..offset + 2).ok_or("TTF 越界读取")?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn i16_at(&self, offset: usize) -> Result<i16, &'static str> {
        Ok(self.u16_at(offset)? as i16)
    }

    fn u32_at(&self, offset: usize) -> Result<u32, &'static str> {
        let bytes = self.data.get(offset..offset + 4).ok_or("TTF 越界读取")?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn table(&self, tag: &[u8; 4]) -> Result<Option<(usize, usize)>, &'static str> {
        let count = self.u16_at(4)? as usize;
        for index in 0..count {
            let record = 12 + index * 16;
            if record + 16 > self.data.len() {
                break;
            }
            if &self.data[record..record + 4] == tag {
                let offset = self.u32_at(record + 8)? as usize;
                let length = self.u32_at(record + 12)? as usize;
                return Ok(Some((offset, length)));
            }
        }
        Ok(None)
    }

    pub fn parse(data: Vec<u8>) -> Result<Self, &'static str> {
        if data.len() < 12 {
            return Err("TTF 文件过小");
        }
        let version = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        if version != 0x0001_0000 && version != 0x7472_7565 && version != 0x4f54_544f {
            return Err("不是 TrueType/OpenType 轮廓字体");
        }
        let byte_len = data.len();
        let mut face = Self {
            data,
            name: String::from("TTF"),
            byte_len,
            units_per_em: 1000,
            index_to_loc_format: 0,
            num_glyphs: 0,
            num_h_metrics: 0,
            ascender: 800,
            descender: -200,
            loca_offset: 0,
            glyf_offset: 0,
            hmtx_offset: 0,
            cmap_offset: 0,
            cmap_format: 0,
        };

        let (head, _) = face.table(b"head")?.ok_or("缺少 head 表")?;
        face.units_per_em = face.u16_at(head + 18)?.max(16);
        face.index_to_loc_format = face.i16_at(head + 50)?;

        let (maxp, _) = face.table(b"maxp")?.ok_or("缺少 maxp 表")?;
        face.num_glyphs = face.u16_at(maxp + 4)?;

        let (hhea, _) = face.table(b"hhea")?.ok_or("缺少 hhea 表")?;
        face.ascender = face.i16_at(hhea + 4)?;
        face.descender = face.i16_at(hhea + 6)?;
        face.num_h_metrics = face.u16_at(hhea + 34)?;

        if let Some((hmtx, _)) = face.table(b"hmtx")? {
            face.hmtx_offset = hmtx;
        }
        if let Some((loca, _)) = face.table(b"loca")? {
            face.loca_offset = loca;
        }
        if let Some((glyf, _)) = face.table(b"glyf")? {
            face.glyf_offset = glyf;
        }
        let (cmap, _) = face.table(b"cmap")?.ok_or("缺少 cmap 表")?;
        face.cmap_offset = cmap;
        face.cmap_format = face.pick_cmap(cmap)?;
        if let Some((name_table, _)) = face.table(b"name")? {
            if let Some(name) = face.read_name(name_table) {
                face.name = name;
            }
        }
        Ok(face)
    }

    /// 选择 Unicode 子表：优先 format 12（全平面），其次 format 4（BMP）。
    fn pick_cmap(&self, cmap: usize) -> Result<u16, &'static str> {
        let count = self.u16_at(cmap + 2)? as usize;
        let mut best: Option<(u16, usize)> = None;
        for index in 0..count {
            let record = cmap + 4 + index * 8;
            let platform = self.u16_at(record)?;
            let encoding = self.u16_at(record + 2)?;
            let offset = self.u32_at(record + 4)? as usize;
            let format = self.u16_at(cmap + offset)?;
            let unicode = platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10));
            if !unicode {
                continue;
            }
            let candidate = (format, cmap + offset);
            match best {
                Some((best_format, _)) => {
                    if format > best_format && (format == 4 || format == 12) {
                        best = Some(candidate);
                    }
                }
                None if format == 4 || format == 12 => best = Some(candidate),
                None => {}
            }
        }
        best.map(|(format, _)| format).ok_or("没有可用的 Unicode cmap 子表")
    }

    fn cmap_subtable(&self) -> Result<usize, &'static str> {
        let count = self.u16_at(self.cmap_offset + 2)? as usize;
        for index in 0..count {
            let record = self.cmap_offset + 4 + index * 8;
            let platform = self.u16_at(record)?;
            let encoding = self.u16_at(record + 2)?;
            let offset = self.u32_at(record + 4)? as usize;
            let format = self.u16_at(self.cmap_offset + offset)?;
            let unicode = platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10));
            if unicode && format == self.cmap_format {
                return Ok(self.cmap_offset + offset);
            }
        }
        Err("cmap 子表丢失")
    }

    fn read_name(&self, table: usize) -> Option<String> {
        let count = self.u16_at(table + 2).ok()? as usize;
        let storage = table + self.u16_at(table + 4).ok()? as usize;
        let mut best: Option<(u16, String)> = None;
        for index in 0..count {
            let record = table + 6 + index * 12;
            let platform = self.u16_at(record).ok()?;
            let name_id = self.u16_at(record + 6).ok()?;
            if name_id != 4 && name_id != 1 {
                continue;
            }
            let length = self.u16_at(record + 8).ok()? as usize;
            let offset = self.u16_at(record + 10).ok()? as usize;
            let start = storage + offset;
            let end = start.checked_add(length)?;
            let raw = self.data.get(start..end)?;
            let mut text = String::new();
            if platform == 3 || platform == 0 {
                for chunk in raw.chunks_exact(2) {
                    let code = u16::from_be_bytes([chunk[0], chunk[1]]);
                    if code == 0 {
                        break;
                    }
                    text.push(char::from_u32(code as u32).unwrap_or('?'));
                }
            } else {
                for byte in raw.iter().take(64) {
                    if *byte == 0 {
                        break;
                    }
                    text.push(*byte as char);
                }
            }
            if text.is_empty() {
                continue;
            }
            let priority = if name_id == 4 { 0 } else { 1 };
            match &best {
                Some((current, _)) if *current <= priority => {}
                _ => best = Some((priority, text)),
            }
        }
        best.map(|(_, text)| text)
    }

    pub fn glyph_index(&self, codepoint: char) -> u16 {
        let value = codepoint as u32;
        match self.cmap_format {
            4 => self.lookup_format4(value),
            12 => self.lookup_format12(value),
            _ => 0,
        }
    }

    fn lookup_format4(&self, codepoint: u32) -> u16 {
        if codepoint > 0xffff {
            return 0;
        }
        let table = match self.cmap_subtable() {
            Ok(table) => table,
            Err(_) => return 0,
        };
        let segments = match self.u16_at(table + 6) {
            Ok(value) => value as usize / 2,
            Err(_) => return 0,
        };
        let end_codes = table + 14;
        let start_codes = end_codes + segments * 2 + 2;
        let id_deltas = start_codes + segments * 2;
        let id_range_offsets = id_deltas + segments * 2;
        let code = codepoint as u16;
        for index in 0..segments {
            let end = match self.u16_at(end_codes + index * 2) {
                Ok(value) => value,
                Err(_) => return 0,
            };
            if code > end {
                continue;
            }
            let start = match self.u16_at(start_codes + index * 2) {
                Ok(value) => value,
                Err(_) => return 0,
            };
            if code < start {
                return 0;
            }
            let delta = match self.i16_at(id_deltas + index * 2) {
                Ok(value) => value,
                Err(_) => return 0,
            };
            let range_offset = match self.u16_at(id_range_offsets + index * 2) {
                Ok(value) => value,
                Err(_) => return 0,
            };
            if range_offset == 0 {
                return (code.wrapping_add(delta as u16)) as u16;
            }
            let glyph_address = id_range_offsets + index * 2 + range_offset as usize
                + (code - start) as usize * 2;
            return match self.u16_at(glyph_address) {
                Ok(0) => 0,
                Ok(glyph) => (glyph.wrapping_add(delta as u16)) as u16,
                Err(_) => 0,
            };
        }
        0
    }

    fn lookup_format12(&self, codepoint: u32) -> u16 {
        let table = match self.cmap_subtable() {
            Ok(table) => table,
            Err(_) => return 0,
        };
        let groups = match self.u32_at(table + 12) {
            Ok(value) => value as usize,
            Err(_) => return 0,
        };
        for index in 0..groups {
            let record = table + 16 + index * 12;
            let start = match self.u32_at(record) {
                Ok(value) => value,
                Err(_) => return 0,
            };
            let end = match self.u32_at(record + 4) {
                Ok(value) => value,
                Err(_) => return 0,
            };
            if codepoint < start || codepoint > end {
                continue;
            }
            let glyph = match self.u32_at(record + 8) {
                Ok(value) => value,
                Err(_) => return 0,
            };
            return (glyph + (codepoint - start)) as u16;
        }
        0
    }

    fn advance(&self, glyph: u16) -> u16 {
        if self.hmtx_offset == 0 || self.num_h_metrics == 0 {
            return self.units_per_em / 2;
        }
        let index = glyph.min(self.num_h_metrics.saturating_sub(1)) as usize;
        self.u16_at(self.hmtx_offset + index * 4).unwrap_or(self.units_per_em / 2)
    }

    fn glyph_range(&self, glyph: u16) -> Option<(usize, usize)> {
        if glyph >= self.num_glyphs || self.loca_offset == 0 || self.glyf_offset == 0 {
            return None;
        }
        let index = glyph as usize;
        let (start, end) = if self.index_to_loc_format == 0 {
            let start = self.u16_at(self.loca_offset + index * 2).ok()? as usize * 2;
            let end = self.u16_at(self.loca_offset + index * 2 + 2).ok()? as usize * 2;
            (start, end)
        } else {
            let start = self.u32_at(self.loca_offset + index * 4).ok()? as usize;
            let end = self.u32_at(self.loca_offset + index * 4 + 4).ok()? as usize;
            (start, end)
        };
        if end <= start {
            return None;
        }
        Some((self.glyf_offset + start, self.glyf_offset + end))
    }

    /// 读取字形轮廓；复合字形会递归展开（最多 4 层）。
    fn outline(&self, glyph: u16, depth: u8) -> Vec<Vec<Point>> {
        let mut contours: Vec<Vec<Point>> = Vec::new();
        if depth > 4 {
            return contours;
        }
        let Some((start, end)) = self.glyph_range(glyph) else {
            return contours;
        };
        let contour_count = match self.i16_at(start) {
            Ok(value) => value,
            Err(_) => return contours,
        };
        if contour_count >= 0 {
            let count = contour_count as usize;
            let mut ends = Vec::with_capacity(count);
            for index in 0..count {
                match self.u16_at(start + 10 + index * 2) {
                    Ok(value) => ends.push(value as usize),
                    Err(_) => return contours,
                }
            }
            let instruction_offset = start + 10 + count * 2;
            let instruction_length = match self.u16_at(instruction_offset) {
                Ok(value) => value as usize,
                Err(_) => return contours,
            };
            let mut cursor = instruction_offset + 2 + instruction_length;
            let point_count = ends.last().map_or(0, |value| value + 1);
            let mut flags = Vec::with_capacity(point_count);
            while flags.len() < point_count {
                let flag = match self.u8_at(cursor) {
                    Ok(value) => value,
                    Err(_) => return contours,
                };
                cursor += 1;
                flags.push(flag);
                if flag & 0x08 != 0 {
                    let repeat = match self.u8_at(cursor) {
                        Ok(value) => value,
                        Err(_) => return contours,
                    };
                    cursor += 1;
                    for _ in 0..repeat {
                        flags.push(flag);
                    }
                }
            }
            let mut xs = Vec::with_capacity(point_count);
            let mut value = 0i32;
            for flag in &flags {
                let delta = if flag & 0x02 != 0 {
                    let byte = self.u8_at(cursor).unwrap_or(0) as i32;
                    cursor += 1;
                    if flag & 0x10 != 0 {
                        byte
                    } else {
                        -byte
                    }
                } else if flag & 0x10 != 0 {
                    0
                } else {
                    let raw = self.i16_at(cursor).unwrap_or(0) as i32;
                    cursor += 2;
                    raw
                };
                value += delta;
                xs.push(value);
            }
            let mut ys = Vec::with_capacity(point_count);
            let mut value = 0i32;
            for flag in &flags {
                let delta = if flag & 0x04 != 0 {
                    let byte = self.u8_at(cursor).unwrap_or(0) as i32;
                    cursor += 1;
                    if flag & 0x20 != 0 {
                        byte
                    } else {
                        -byte
                    }
                } else if flag & 0x20 != 0 {
                    0
                } else {
                    let raw = self.i16_at(cursor).unwrap_or(0) as i32;
                    cursor += 2;
                    raw
                };
                value += delta;
                ys.push(value);
            }
            let mut begin = 0usize;
            for end_point in ends {
                if end_point < begin || end_point >= xs.len() {
                    begin = end_point + 1;
                    continue;
                }
                let mut contour = Vec::with_capacity(end_point - begin + 1);
                for index in begin..=end_point {
                    contour.push(Point {
                        x: xs[index] as f32,
                        y: ys[index] as f32,
                        on_curve: flags[index] & 0x01 != 0,
                    });
                }
                contours.push(contour);
                begin = end_point + 1;
            }
            let _ = end;
            return contours;
        }

        // 复合字形
        let mut cursor = start + 10;
        loop {
            let flags = match self.u16_at(cursor) {
                Ok(value) => value,
                Err(_) => break,
            };
            let component = match self.u16_at(cursor + 2) {
                Ok(value) => value,
                Err(_) => break,
            };
            cursor += 4;
            let (arg1, arg2) = if flags & 0x0001 != 0 {
                let a = self.i16_at(cursor).unwrap_or(0) as i32;
                let b = self.i16_at(cursor + 2).unwrap_or(0) as i32;
                cursor += 4;
                (a, b)
            } else {
                let a = self.u8_at(cursor).unwrap_or(0) as i8 as i32;
                let b = self.u8_at(cursor + 1).unwrap_or(0) as i8 as i32;
                cursor += 2;
                (a, b)
            };
            let mut xx = 1.0f32;
            let mut xy = 0.0f32;
            let mut yx = 0.0f32;
            let mut yy = 1.0f32;
            if flags & 0x0008 != 0 {
                let scale = self.i16_at(cursor).unwrap_or(0) as f32 / 16384.0;
                cursor += 2;
                xx = scale;
                yy = scale;
            } else if flags & 0x0040 != 0 {
                xx = self.i16_at(cursor).unwrap_or(0) as f32 / 16384.0;
                yy = self.i16_at(cursor + 2).unwrap_or(0) as f32 / 16384.0;
                cursor += 4;
            } else if flags & 0x0080 != 0 {
                xx = self.i16_at(cursor).unwrap_or(0) as f32 / 16384.0;
                xy = self.i16_at(cursor + 2).unwrap_or(0) as f32 / 16384.0;
                yx = self.i16_at(cursor + 4).unwrap_or(0) as f32 / 16384.0;
                yy = self.i16_at(cursor + 6).unwrap_or(0) as f32 / 16384.0;
                cursor += 8;
            }
            let (dx, dy) = if flags & 0x0002 != 0 {
                (arg1 as f32, arg2 as f32)
            } else {
                (0.0, 0.0)
            };
            let child = self.outline(component, depth + 1);
            for contour in child {
                let mut moved = Vec::with_capacity(contour.len());
                for point in contour {
                    moved.push(Point {
                        x: point.x * xx + point.y * xy + dx,
                        y: point.x * yx + point.y * yy + dy,
                        on_curve: point.on_curve,
                    });
                }
                contours.push(moved);
            }
            if flags & 0x0020 == 0 {
                break;
            }
        }
        contours
    }

    /// 把轮廓栅格化成 8 位覆盖率位图。
    pub fn rasterize(&self, glyph: u16, pixel_size: u16) -> Option<RasterGlyph> {
        let scale = pixel_size as f32 / self.units_per_em as f32;
        let contours = self.outline(glyph, 0);
        if contours.is_empty() {
            return Some(RasterGlyph {
                width: 0,
                height: 0,
                bearing_x: 0,
                bearing_y: 0,
                advance: float_round(self.advance(glyph) as f32 * scale) as i32,
                coverage: Vec::new(),
            });
        }

        let mut edges: Vec<Edge> = Vec::new();
        let mut min_x = f32::MAX;
        let mut max_x = f32::MIN;
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;
        for contour in &contours {
            let points: Vec<Point> = contour
                .iter()
                .map(|point| Point {
                    x: point.x * scale,
                    y: -point.y * scale,
                    on_curve: point.on_curve,
                })
                .collect();
            flatten_contour(&points, &mut edges);
            for point in &points {
                min_x = min_x.min(point.x);
                max_x = max_x.max(point.x);
                min_y = min_y.min(point.y);
                max_y = max_y.max(point.y);
            }
        }
        if edges.is_empty() {
            return Some(RasterGlyph {
                width: 0,
                height: 0,
                bearing_x: 0,
                bearing_y: 0,
                advance: float_round(self.advance(glyph) as f32 * scale) as i32,
                coverage: Vec::new(),
            });
        }

        let left = float_floor(min_x) as i32 - 1;
        let top = float_floor(min_y) as i32 - 1;
        let right = float_ceil(max_x) as i32 + 1;
        let bottom = float_ceil(max_y) as i32 + 1;
        let width = (right - left).clamp(1, 512) as usize;
        let height = (bottom - top).clamp(1, 512) as usize;
        let mut coverage = alloc::vec![0u8; width * height];
        let mut accumulator = alloc::vec![0u32; width];

        const SUB_ROWS: usize = 4;
        for row in 0..height {
            for value in accumulator.iter_mut() {
                *value = 0;
            }
            for sub in 0..SUB_ROWS {
                let y = top as f32 + row as f32 + (sub as f32 + 0.5) / SUB_ROWS as f32;
                let mut crossings: Vec<(f32, i32)> = Vec::new();
                for edge in &edges {
                    let (y0, y1) = (edge.y0, edge.y1);
                    let dir = if y1 > y0 { 1 } else { -1 };
                    let (low, high) = if y0 < y1 { (y0, y1) } else { (y1, y0) };
                    if y < low || y >= high {
                        continue;
                    }
                    let t = (y - y0) / (y1 - y0);
                    crossings.push((edge.x0 + (edge.x1 - edge.x0) * t, dir));
                }
                if crossings.len() < 2 {
                    continue;
                }
                crossings.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
                let mut winding = 0i32;
                for index in 0..crossings.len() - 1 {
                    winding += crossings[index].1;
                    if winding == 0 {
                        continue;
                    }
                    let x_start = crossings[index].0 - left as f32;
                    let x_end = crossings[index + 1].0 - left as f32;
                    add_span(&mut accumulator, x_start, x_end, width);
                }
            }
            let row_start = row * width;
            for x in 0..width {
                let value = accumulator[x].min(255) as u8;
                coverage[row_start + x] = value;
            }
        }

        Some(RasterGlyph {
            width,
            height,
            bearing_x: left as i16,
            bearing_y: (-top) as i16,
            advance: float_round(self.advance(glyph) as f32 * scale) as i32,
            coverage,
        })
    }
}

fn add_span(accumulator: &mut [u32], x_start: f32, x_end: f32, width: usize) {
    let x_start = x_start.max(0.0);
    let x_end = x_end.min(width as f32);
    if x_end <= x_start {
        return;
    }
    const WEIGHT: u32 = 64;
    let first = float_floor(x_start) as usize;
    let last = (float_ceil(x_end) as usize).min(width);
    for pixel in first..last {
        let left = (pixel as f32).max(x_start);
        let right = ((pixel + 1) as f32).min(x_end);
        if right <= left {
            continue;
        }
        accumulator[pixel] += ((right - left) * WEIGHT as f32) as u32;
    }
}

/// 把一条轮廓（二次贝塞尔）展平成线段。
///
/// TrueType 的轮廓允许连续出现 off-curve 点，规范约定相邻两个 off-curve 点之间
/// 隐含一个 on-curve 中点；这里先展开成 on/off 交替的点列，再统一走直线/二次曲线。
fn flatten_contour(points: &[Point], edges: &mut Vec<Edge>) {
    let count = points.len();
    if count < 2 {
        return;
    }
    let mut expanded: Vec<Point> = Vec::with_capacity(count + count / 2);
    for index in 0..count {
        let point = points[index];
        let next = points[(index + 1) % count];
        expanded.push(point);
        if !point.on_curve && !next.on_curve {
            expanded.push(Point {
                x: (point.x + next.x) * 0.5,
                y: (point.y + next.y) * 0.5,
                on_curve: true,
            });
        }
    }
    let total = expanded.len();
    let mut start_index = None;
    for (index, point) in expanded.iter().enumerate() {
        if point.on_curve {
            start_index = Some(index);
            break;
        }
    }
    let (start, mut cursor) = match start_index {
        Some(index) => (expanded[index], index + 1),
        None => {
            let first = expanded[0];
            let last = expanded[total - 1];
            (
                Point {
                    x: (first.x + last.x) * 0.5,
                    y: (first.y + last.y) * 0.5,
                    on_curve: true,
                },
                0,
            )
        }
    };
    let mut current = start;
    let mut remaining = total;
    while remaining > 0 {
        let point = expanded[cursor % total];
        if point.on_curve {
            push_line(edges, current, point);
            current = point;
            cursor += 1;
            remaining -= 1;
        } else {
            let next = expanded[(cursor + 1) % total];
            push_quad(edges, current, point, next);
            current = next;
            cursor += 2;
            remaining -= 2;
        }
    }
    push_line(edges, current, start);
}

fn push_line(edges: &mut Vec<Edge>, from: Point, to: Point) {
    if (from.y - to.y).abs() < 0.01 && (from.x - to.x).abs() < 0.01 {
        return;
    }
    edges.push(Edge {
        x0: from.x,
        y0: from.y,
        x1: to.x,
        y1: to.y,
    });
}

fn push_quad(edges: &mut Vec<Edge>, from: Point, control: Point, to: Point) {
    let length = ((control.x - from.x).abs() + (control.y - from.y).abs())
        + ((to.x - control.x).abs() + (to.y - control.y).abs());
    let steps = (float_ceil(length / 2.0) as usize).clamp(3, 24);
    let mut previous = from;
    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let inv = 1.0 - t;
        let point = Point {
            x: inv * inv * from.x + 2.0 * inv * t * control.x + t * t * to.x,
            y: inv * inv * from.y + 2.0 * inv * t * control.y + t * t * to.y,
            on_curve: true,
        };
        push_line(edges, previous, point);
        previous = point;
    }
}

// ============================================================================
// 字体注册表 + 字形缓存
// ============================================================================

struct Cached {
    key: GlyphKey,
    glyph: RasterGlyph,
    used: u64,
}

struct Registry {
    faces: Vec<Option<FontFace>>,
    active: ActiveFont,
    cache: Vec<Cached>,
    clock: u64,
    rasterized: u64,
    cache_hits: u64,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn with_registry<R>(edit: impl FnOnce(&mut Registry) -> R) -> R {
    let mut guard = REGISTRY.lock();
    if guard.is_none() {
        *guard = Some(Registry {
            faces: Vec::new(),
            active: ActiveFont::Builtin,
            cache: Vec::new(),
            clock: 0,
            rasterized: 0,
            cache_hits: 0,
        });
    }
    edit(guard.as_mut().unwrap())
}

pub fn active() -> ActiveFont {
    with_registry(|registry| registry.active)
}

pub fn set_active(font: ActiveFont) {
    with_registry(|registry| {
        registry.active = font;
        registry.cache.clear();
    });
}

/// 从已挂载的文件系统加载一个 .ttf，返回字体槽位。
pub fn load_ttf(path: &str) -> Result<u8, &'static str> {
    let mut data: Vec<u8> = Vec::new();
    {
        let vfs = crate::vfs::VFS.lock();
        let mut file = vfs.open(path, 0)?;
        let mut buffer = alloc::vec![0u8; 8192];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            data.extend_from_slice(&buffer[..read]);
            if data.len() > 32 * 1024 * 1024 {
                return Err("字体文件过大");
            }
        }
    }
    if data.is_empty() {
        return Err("字体文件为空");
    }
    let face = FontFace::parse(data)?;
    with_registry(|registry| {
        if registry.faces.len() >= MAX_TTF_FACES {
            return Err("字体槽位已满");
        }
        registry.faces.push(Some(face));
        registry.cache.clear();
        Ok((registry.faces.len() - 1) as u8)
    })
}

pub fn loaded_names() -> Vec<(u8, String, usize)> {
    with_registry(|registry| {
        registry
            .faces
            .iter()
            .enumerate()
            .filter_map(|(index, face)| {
                face.as_ref()
                    .map(|face| (index as u8, face.name.clone(), face.byte_len))
            })
            .collect()
    })
}

pub fn unload(slot: u8) -> bool {
    with_registry(|registry| {
        let index = slot as usize;
        if index >= registry.faces.len() || registry.faces[index].is_none() {
            return false;
        }
        registry.faces[index] = None;
        if registry.active == ActiveFont::Ttf(slot) {
            registry.active = ActiveFont::Builtin;
        }
        registry.cache.clear();
        true
    })
}

/// 在注册表内部取（或生成）字形，避免为每个字符克隆位图。
fn cached_index(registry: &mut Registry, face: u8, codepoint: char, pixel_size: u16) -> Option<usize> {
    registry.clock += 1;
    let clock = registry.clock;
    if let Some(index) = registry
        .cache
        .iter()
        .position(|entry| {
            entry.key.face == face
                && entry.key.codepoint == codepoint as u32
                && entry.key.pixel_size == pixel_size
        })
    {
        registry.cache[index].used = clock;
        registry.cache_hits += 1;
        return Some(index);
    }
    {
        let font = registry.faces.get(face as usize)?.as_ref()?;
        let glyph_index = font.glyph_index(codepoint);
        let raster = font.rasterize(glyph_index, pixel_size)?;
        registry.rasterized += 1;
        if registry.cache.len() >= GLYPH_CACHE_LIMIT {
            registry.cache.clear();
        }
        registry.cache.push(Cached {
            key: GlyphKey {
                face,
                codepoint: codepoint as u32,
                pixel_size,
            },
            glyph: raster,
            used: clock,
        });
    }
    Some(registry.cache.len() - 1)
}

pub fn stats() -> (u64, u64, usize) {
    with_registry(|registry| {
        (
            registry.rasterized,
            registry.cache_hits,
            registry.cache.len(),
        )
    })
}

/// 当前是否有 TTF 接管文字渲染。
pub fn ttf_active() -> Option<u8> {
    match active() {
        ActiveFont::Ttf(slot) => Some(slot),
        ActiveFont::Builtin => None,
    }
}

/// 计算像素字号：基础字号 × 调用方缩放 × 全局字号百分比。
pub fn pixel_size(base: usize, scale: usize) -> u16 {
    let percent = crate::style::visuals().font_scale as usize;
    ((base * scale.max(1) * percent) / 100).clamp(6, 120) as u16
}

/// 计算像素字号（16.16 定点缩放）：基础字号 × 画布缩放 × 全局字号百分比。
///
/// 设计空间（1440x900）到真实 framebuffer 的比例很少是整数。位置按这个
/// 比例缩放、字号却按 round() 取整后保持原大时，行距会被压缩、每一行都
/// 叠到上一行上。UI 画布统一走这个定点版本，字形和位置使用同一个比例。
pub fn pixel_size_scaled(base: usize, scale: i64) -> u16 {
    let percent = crate::style::visuals().font_scale as i64;
    let px = base as i64 * scale.max(1) / 65536 * percent / 100;
    px.clamp(6, 120) as u16
}

pub fn measure(slot: u8, text: &str, base: usize, scale: usize) -> usize {
    measure_scaled(slot, text, base, scale as i64 * 65536)
}

/// 同 `measure`，但缩放是 16.16 定点，能表达非整数比例。
pub fn measure_scaled(slot: u8, text: &str, base: usize, scale: i64) -> usize {
    let size = pixel_size_scaled(base, scale);
    with_registry(|registry| {
        let mut width = 0i32;
        for character in text.chars() {
            if let Some(index) = cached_index(registry, slot, character, size) {
                width += registry.cache[index].glyph.advance;
            }
        }
        width.max(0) as usize
    })
}

/// 用 TTF 把一段文字画到画布上（`y` 是行顶，与内置图集语义一致）。
pub fn draw(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    text: &str,
    base: usize,
    scale: usize,
    color: [u8; 3],
) {
    draw_scaled(canvas, x, y, text, base, scale as i64 * 65536, color)
}

/// 同 `draw`，但缩放是 16.16 定点，能表达非整数比例。
pub fn draw_scaled(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    text: &str,
    base: usize,
    scale: i64,
    color: [u8; 3],
) {
    let Some(slot) = ttf_active() else {
        return;
    };
    let size = pixel_size_scaled(base, scale);
    let ascent = with_registry(|registry| {
        registry
            .faces
            .get(slot as usize)
            .and_then(|face| face.as_ref())
            .map(|face| {
                float_round(face.ascender as f32 * size as f32 / face.units_per_em as f32) as i32
            })
            .unwrap_or(size as i32)
    });
    let baseline = y as i32 + ascent;
    with_registry(|registry| {
        let mut cursor = x as i32;
        for character in text.chars() {
            let Some(index) = cached_index(registry, slot, character, size) else {
                continue;
            };
            let glyph = &registry.cache[index].glyph;
            let origin_x = cursor + glyph.bearing_x as i32;
            let origin_y = baseline - glyph.bearing_y as i32;
            for row in 0..glyph.height {
                for column in 0..glyph.width {
                    let coverage = glyph.coverage[row * glyph.width + column];
                    if coverage == 0 {
                        continue;
                    }
                    let px = origin_x + column as i32;
                    let py = origin_y + row as i32;
                    if px >= 0 && py >= 0 {
                        canvas.blend_pixel(px as usize, py as usize, color, coverage);
                    }
                }
            }
            cursor += glyph.advance;
        }
    });
}

// ============================================================================
// Google Sans Flex：嵌入的静态字重实例（400/500/600/700）
// ============================================================================
//
// 可变字体在内核里没法调轴，所以在构建期就按层级需要的字重取静态实例，
// 运行期按精确像素字号栅格化并进字形缓存；中文仍由 MiSans 图集负责。

use core::sync::atomic::{AtomicBool, AtomicI8, Ordering as AtomicOrdering};

const LATIN_400: &[u8] = include_bytes!("../../../vendor/fonts/GoogleSansFlex-400.ttf");
const LATIN_500: &[u8] = include_bytes!("../../../vendor/fonts/GoogleSansFlex-500.ttf");
const LATIN_600: &[u8] = include_bytes!("../../../vendor/fonts/GoogleSansFlex-600.ttf");
const LATIN_700: &[u8] = include_bytes!("../../../vendor/fonts/GoogleSansFlex-700.ttf");

static LATIN_SLOTS: [AtomicI8; 4] = [
    const { AtomicI8::new(-1) },
    const { AtomicI8::new(-1) },
    const { AtomicI8::new(-1) },
    const { AtomicI8::new(-1) },
];
static LATIN_READY: AtomicBool = AtomicBool::new(false);

/// 把一个已经在内存里的字形数据注册成字体槽位。
pub fn register_face(name: &'static str, data: Vec<u8>) -> Result<u8, &'static str> {
    if data.is_empty() {
        return Err("字体数据为空");
    }
    let face = FontFace::parse(data)?;
    let _ = name;
    with_registry(|registry| {
        if registry.faces.len() >= MAX_TTF_FACES {
            return Err("字体槽位已满");
        }
        registry.faces.push(Some(face));
        registry.cache.clear();
        Ok((registry.faces.len() - 1) as u8)
    })
}

fn ensure_latin() {
    if LATIN_READY.load(AtomicOrdering::Relaxed) {
        return;
    }
    let sources: [&'static [u8]; 4] = [LATIN_400, LATIN_500, LATIN_600, LATIN_700];
    for (index, data) in sources.iter().enumerate() {
        if let Ok(slot) = register_face("Google Sans Flex", data.to_vec()) {
            LATIN_SLOTS[index].store(slot as i8, AtomicOrdering::Relaxed);
        }
    }
    LATIN_READY.store(true, AtomicOrdering::Relaxed);
}

/// 按字重选择静态实例槽位（400/500/600/700）。
pub fn latin_slot(weight: u16) -> Option<u8> {
    ensure_latin();
    let index = match weight {
        0..=449 => 0,
        450..=549 => 1,
        550..=649 => 2,
        _ => 3,
    };
    let slot = LATIN_SLOTS[index].load(AtomicOrdering::Relaxed);
    if slot < 0 {
        None
    } else {
        Some(slot as u8)
    }
}

/// 拉丁字体的行顶到基线的距离（设备像素）。
pub fn ascent_px(weight: u16, pixel_size: u16) -> i32 {
    let fallback = (pixel_size as i32 * 4) / 5;
    let Some(slot) = latin_slot(weight) else {
        return fallback;
    };
    with_registry(|registry| {
        registry
            .faces
            .get(slot as usize)
            .and_then(|face| face.as_ref())
            .map(|face| {
                float_round(face.ascender as f32 * pixel_size as f32 / face.units_per_em as f32)
                    as i32
            })
            .unwrap_or(fallback)
    })
}

/// 用指定字重画一段拉丁文字，`baseline` 是设备像素基线，返回结束光标。
pub fn draw_ascii(
    canvas: &mut Canvas<'_>,
    x: i32,
    baseline: i32,
    text: &str,
    pixel_size: u16,
    weight: u16,
    color: [u8; 3],
) -> i32 {
    let Some(slot) = latin_slot(weight) else {
        return x + (text.chars().count() as i32 * pixel_size as i32) / 2;
    };
    with_registry(|registry| {
        let mut cursor = x;
        for character in text.chars() {
            let Some(index) = cached_index(registry, slot, character, pixel_size) else {
                cursor += pixel_size as i32 / 2;
                continue;
            };
            let glyph = &registry.cache[index].glyph;
            let origin_x = cursor + glyph.bearing_x as i32;
            let origin_y = baseline - glyph.bearing_y as i32;
            for row in 0..glyph.height {
                for column in 0..glyph.width {
                    let coverage = glyph.coverage[row * glyph.width + column];
                    if coverage == 0 {
                        continue;
                    }
                    let px = origin_x + column as i32;
                    let py = origin_y + row as i32;
                    if px >= 0 && py >= 0 {
                        canvas.blend_pixel(px as usize, py as usize, color, coverage);
                    }
                }
            }
            cursor += glyph.advance;
        }
        cursor
    })
}

/// 拉丁文字的像素宽度。
pub fn ascii_width(text: &str, pixel_size: u16, weight: u16) -> usize {
    let Some(slot) = latin_slot(weight) else {
        return text.chars().count() * pixel_size as usize / 2;
    };
    with_registry(|registry| {
        let mut width = 0i32;
        for character in text.chars() {
            if let Some(index) = cached_index(registry, slot, character, pixel_size) {
                width += registry.cache[index].glyph.advance;
            }
        }
        width.max(0) as usize
    })
}

// ---------------------------------------------------------------------------
// 全系统混排：拉丁走 Google Sans Flex（按字号取字重），其余走 MiSans 图集。
// ---------------------------------------------------------------------------

/// 按设备像素字号选字重：正文 Regular，标题随层级加粗。
/// 这样界面层级靠字重区分，而不是整句加粗。
pub fn weight_for_size(pixel_size: u16) -> u16 {
    match pixel_size {
        0..=13 => 400,
        14..=21 => 400,
        22..=31 => 600,
        _ => 700,
    }
}

fn misans_ascent(size: u16) -> i32 {
    let Some(slot) = ttf_active() else {
        return size as i32;
    };
    with_registry(|registry| {
        registry
            .faces
            .get(slot as usize)
            .and_then(|face| face.as_ref())
            .map(|face| {
                float_round(face.ascender as f32 * size as f32 / face.units_per_em as f32) as i32
            })
            .unwrap_or(size as i32)
    })
}

fn misans_run_width(text: &str, base: usize, scale: i64) -> usize {
    match ttf_active() {
        Some(slot) => measure_scaled(slot, text, base, scale),
        None => 0,
    }
}

/// 混合绘制：ASCII 段用 Google Sans Flex，非 ASCII 段用车 MiSans 字形。
/// `y` 是行顶、`base`/`scale` 与 `draw_scaled` 同义。
pub fn draw_mixed(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    text: &str,
    base: usize,
    scale: i64,
    color: [u8; 3],
) {
    let size = pixel_size_scaled(base, scale);
    let weight = weight_for_size(size);
    let latin_ready = latin_slot(weight).is_some();
    let baseline = y as i32 + misans_ascent(size);
    let mut cursor = x as i32;
    let mut run = alloc::string::String::new();
    let mut run_is_latin = false;
    for character in text.chars() {
        let is_latin_char = character.is_ascii();
        if !run.is_empty() && is_latin_char != run_is_latin {
            cursor = flush_run(canvas, cursor, y, &run, run_is_latin, size, weight, latin_ready, base, scale, baseline, color);
            run.clear();
        }
        run_is_latin = is_latin_char;
        run.push(character);
    }
    if !run.is_empty() {
        let _ = flush_run(canvas, cursor, y, &run, run_is_latin, size, weight, latin_ready, base, scale, baseline, color);
    }
}

#[allow(clippy::too_many_arguments)]
fn flush_run(
    canvas: &mut Canvas<'_>,
    cursor: i32,
    y: usize,
    run: &str,
    is_latin_run: bool,
    size: u16,
    weight: u16,
    latin_ready: bool,
    base: usize,
    scale: i64,
    baseline: i32,
    color: [u8; 3],
) -> i32 {
    if is_latin_run && latin_ready {
        draw_ascii(canvas, cursor, baseline, run, size, weight, color)
    } else {
        let start = cursor.max(0) as usize;
        draw_scaled(canvas, start, y, run, base, scale, color);
        cursor + misans_run_width(run, base, scale) as i32
    }
}

/// 与 `draw_mixed` 一致的文字宽度（设备像素）。
pub fn measure_mixed(text: &str, base: usize, scale: i64) -> usize {
    let size = pixel_size_scaled(base, scale);
    let weight = weight_for_size(size);
    let latin_ready = latin_slot(weight).is_some();
    let mut width = 0usize;
    let mut run = alloc::string::String::new();
    let mut run_is_latin = false;
    for character in text.chars() {
        let is_latin_char = character.is_ascii();
        if !run.is_empty() && is_latin_char != run_is_latin {
            width += if run_is_latin && latin_ready {
                ascii_width(&run, size, weight)
            } else {
                misans_run_width(&run, base, scale)
            };
            run.clear();
        }
        run_is_latin = is_latin_char;
        run.push(character);
    }
    if !run.is_empty() {
        width += if run_is_latin && latin_ready {
            ascii_width(&run, size, weight)
        } else {
            misans_run_width(&run, base, scale)
        };
    }
    width
}
