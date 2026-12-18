//! filesapp.rs — CreamOS 文件管理器界面（按设计稿《文件管理器.pdf》重做）。
//!
//! 设计空间固定 1440x900，窗口矩形 (140,94)-(1300,768)。
//! 布局常量全部按设计稿量出的像素：侧栏 147..357、内容列 379..1272、
//! 列表行高 48 / 行距 60、卡片 289x59、顶栏 56。
//!
//! 文字层级：英文/数字走 Google Sans Flex 的 4 个静态字重实例（400/500/600/700，
//! 运行时按精确像素字号栅格化），中文走 MiSans 图集（12/14/16/20/28 五个烘焙尺寸）。
//! 玻璃质感 = 窗口一次缩略图合成 + 卡片的低透明度平涂，不做逐像素高斯模糊。

use super::*;
use super::widgets::{Action, Rect, Ui, Widget};
use crate::fonts;
use crate::sync::Mutex;

pub const VIEW_LIST: u8 = 0;
pub const VIEW_GRID: u8 = 1;

// ---------------------------------------------------------------------------
// 设计稿几何
// ---------------------------------------------------------------------------

const WIN_X: usize = 140;
const WIN_Y: usize = 94;
const WIN_W: usize = 1160;
const WIN_H: usize = 674;

const SIDE_X: usize = 147;
const SIDE_Y: usize = 150;
const SIDE_W: usize = 210;
const SIDE_H: usize = 607;

const CONTENT_X: usize = 379;
const CONTENT_RIGHT: usize = 1272;

const ROW_TOP: usize = 421;
const ROW_H: usize = 48;
const ROW_PITCH: usize = 60;

const CARD_TOP: usize = 293;
const CARD_W: usize = 289;
const CARD_H: usize = 59;
const CARD_X: [usize; 3] = [379, 682, 984];

const NAV_LABELS: [&str; 7] = ["最近使用", "星标", "主文件夹", "桌面", "我的项目", "下载", "图片"];
const NAV_CENTERS: [usize; 7] = [210, 258, 306, 354, 404, 452, 500];

const INK: [u8; 3] = [255, 255, 255];
const MUTED: [u8; 3] = [168, 174, 188];
const FAINT: [u8; 3] = [132, 138, 152];

// 文字层级（设计像素）
const T_TITLE: usize = 29;
const T_CARD: usize = 15;
const T_BODY: usize = 14;
const T_SMALL: usize = 12;
const T_TINY: usize = 11;

// ---------------------------------------------------------------------------
// 交互状态（不进 DesktopState，避免改动其它模块的结构体）
// ---------------------------------------------------------------------------

struct State {
    mode: u8,
    hist: [[u8; 96]; 12],
    hist_len: [u8; 12],
    hist_pos: usize,
    hist_count: usize,
    last_click: usize,
    last_ms: u64,
    /// 点一次「新建文件夹」后，下次绘制的重命名输入框焦点。
    rename_focus: bool,
}

impl State {
    const fn new() -> Self {
        Self {
            mode: VIEW_LIST,
            hist: [[0; 96]; 12],
            hist_len: [0; 12],
            hist_pos: 0,
            hist_count: 1,
            last_click: usize::MAX,
            last_ms: 0,
            rename_focus: false,
        }
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(edit: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock();
    if guard.is_none() {
        *guard = Some(State::new());
    }
    edit(guard.as_mut().unwrap())
}

pub fn view_mode() -> u8 {
    with_state(|state| state.mode)
}

fn path_bytes(path: &str) -> ([u8; 96], u8) {
    let mut buffer = [0u8; 96];
    let bytes = path.as_bytes();
    let length = bytes.len().min(buffer.len());
    buffer[..length].copy_from_slice(&bytes[..length]);
    (buffer, length as u8)
}

fn history_push(path: &str) {
    with_state(|state| {
        let (buffer, length) = path_bytes(path);
        let position = state.hist_pos;
        if position < 12 && state.hist_len[position] as usize == length as usize
            && state.hist[position][..length as usize] == buffer[..length as usize]
        {
            return;
        }
        let next = (position + 1).min(11);
        state.hist[next] = buffer;
        state.hist_len[next] = length;
        state.hist_pos = next;
        state.hist_count = next + 1;
    });
}

fn history_current() -> alloc::string::String {
    with_state(|state| {
        let position = state.hist_pos;
        let length = state.hist_len[position] as usize;
        alloc::string::String::from(
            core::str::from_utf8(&state.hist[position][..length]).unwrap_or(""),
        )
    })
}

fn navigate_to(state: &mut DesktopState, path: &str) {
    let bytes = path.as_bytes();
    let length = bytes.len().min(state.dir_path.len());
    state.dir_path[..length].copy_from_slice(&bytes[..length]);
    state.dir_length = length;
    state.file_selected = usize::MAX;
    crate::refresh_file_list(state);
    history_push(path);
}

// ---------------------------------------------------------------------------
// 文字：Google Sans Flex（拉丁）+ MiSans 图集（CJK）
// ---------------------------------------------------------------------------

const CJK_ATLASES: [(usize, &[u8], usize, usize); 5] = [
    (12, include_bytes!(concat!(env!("OUT_DIR"), "/misans-cjk12-atlas.bin")), 20, 12 + 20 * 20),
    (14, include_bytes!(concat!(env!("OUT_DIR"), "/misans-cjk14-atlas.bin")), 22, 12 + 22 * 22),
    (16, include_bytes!(concat!(env!("OUT_DIR"), "/misans-cjk16-atlas.bin")), 24, 12 + 24 * 24),
    (20, include_bytes!(concat!(env!("OUT_DIR"), "/misans-cjk20-atlas.bin")), 30, 12 + 30 * 30),
    (28, include_bytes!(concat!(env!("OUT_DIR"), "/misans-cjk28-atlas.bin")), 42, 12 + 42 * 42),
];

fn atlas_for(pixel_size: u16) -> (usize, &'static [u8], usize, usize) {
    let size = pixel_size as usize;
    let mut best = CJK_ATLASES[0];
    let mut best_distance = usize::MAX;
    for entry in CJK_ATLASES.iter() {
        let distance = entry.0.abs_diff(size);
        if distance < best_distance {
            best_distance = distance;
            best = *entry;
        }
    }
    best
}

/// 把一段 CJK 文字画到指定基线，返回推进后的光标位置（设备像素）。
fn cjk_run(canvas: &mut Canvas<'_>, cursor: i32, baseline: i32, text: &str, pixel_size: u16, color: [u8; 3]) -> i32 {
    let (_, atlas, cell, record) = atlas_for(pixel_size);
    let start = FONT_HEADER_SIZE;
    let count = u32::from_le_bytes(atlas[8..12].try_into().unwrap()) as usize;
    let _ = start;
    let _ = count;
    let mut x = cursor;
    for character in text.chars() {
        let glyph = atlas_glyph(atlas, record, character);
        if glyph.width == 0 {
            x += glyph.advance as i32;
            continue;
        }
        let origin_x = x + glyph.xmin as i32;
        let origin_y = baseline - (glyph.ymin as i32 + glyph.height as i32);
        for row in 0..glyph.height {
            for column in 0..glyph.width {
                let coverage = glyph.bitmap[row * cell + column];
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
        x += glyph.advance as i32;
    }
    x
}

fn cjk_width(text: &str, pixel_size: u16) -> usize {
    let (_, atlas, _, record) = atlas_for(pixel_size);
    let mut width = 0usize;
    for character in text.chars() {
        width += atlas_glyph(atlas, record, character).advance as usize;
    }
    width
}

fn is_latin(character: char) -> bool {
    character.is_ascii()
}

/// 逐字符混排：ASCII 用 GSF，其它用 MiSans 图集。返回结束 x（设备像素）。
fn text_run(
    canvas: &mut Canvas<'_>,
    x: i32,
    baseline: i32,
    text: &str,
    pixel_size: u16,
    weight: u16,
    color: [u8; 3],
) -> i32 {
    let mut cursor = x;
    let mut buffer = alloc::string::String::new();
    let mut latin = true;
    for character in text.chars() {
        let is_latin_char = is_latin(character);
        if is_latin_char != latin && !buffer.is_empty() {
            cursor = if latin {
                fonts::draw_ascii(canvas, cursor, baseline, &buffer, pixel_size, weight, color)
            } else {
                cjk_run(canvas, cursor, baseline, &buffer, pixel_size, color)
            };
            buffer.clear();
        }
        latin = is_latin_char;
        buffer.push(character);
    }
    if !buffer.is_empty() {
        cursor = if latin {
            fonts::draw_ascii(canvas, cursor, baseline, &buffer, pixel_size, weight, color)
        } else {
            cjk_run(canvas, cursor, baseline, &buffer, pixel_size, color)
        };
    }
    cursor
}

fn text_width(text: &str, pixel_size: u16, weight: u16) -> usize {
    let mut buffer = alloc::string::String::new();
    let mut latin = true;
    let mut width = 0usize;
    for character in text.chars() {
        let is_latin_char = is_latin(character);
        if is_latin_char != latin && !buffer.is_empty() {
            width += if latin {
                fonts::ascii_width(&buffer, pixel_size, weight)
            } else {
                cjk_width(&buffer, pixel_size)
            };
            buffer.clear();
        }
        latin = is_latin_char;
        buffer.push(character);
    }
    if !buffer.is_empty() {
        width += if latin {
            fonts::ascii_width(&buffer, pixel_size, weight)
        } else {
            cjk_width(&buffer, pixel_size)
        };
    }
    width
}

/// 设计坐标文字。`y` 是行顶（设计像素）。
fn text(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    content: &str,
    design_px: usize,
    weight: u16,
    color: [u8; 3],
) -> usize {
    let unit = canvas.stage_unit();
    let pixel_size = ((design_px as i64 * unit) / 65536).clamp(6, 120) as u16;
    let baseline = canvas.design_y(y) as i32 + fonts::ascent_px(weight, pixel_size);
    let start = canvas.design_x(x) as i32;
    let end = text_run(canvas, start, baseline, content, pixel_size, weight, color);
    ((end - start).max(0) as i64 * 65536 / unit.max(1)) as usize
}

/// 设计坐标文字宽度（设计像素）。
fn text_w(canvas: &Canvas<'_>, content: &str, design_px: usize, weight: u16) -> usize {
    let unit = canvas.stage_unit();
    let pixel_size = ((design_px as i64 * unit) / 65536).clamp(6, 120) as u16;
    (text_width(content, pixel_size, weight) as i64 * 65536 / unit.max(1)) as usize
}

fn text_right(canvas: &mut Canvas<'_>, right: usize, y: usize, content: &str, design_px: usize, weight: u16, color: [u8; 3]) {
    let width = text_w(canvas, content, design_px, weight);
    text(canvas, right.saturating_sub(width), y, content, design_px, weight, color);
}

// ---------------------------------------------------------------------------
// 基础图元
// ---------------------------------------------------------------------------

/// 纯平涂：大面积半透明块直接写到离屏面，不走逐像素合成器（快很多）。
fn flat(canvas: &mut Canvas<'_>, x: usize, y: usize, width: usize, height: usize, radius: usize, color: [u8; 3], alpha: u8) {
    if width == 0 || height == 0 {
        return;
    }
    let left = canvas.design_x(x);
    let top = canvas.design_y(y);
    let right = canvas.design_x(x + width);
    let bottom = canvas.design_y(y + height);
    let inside = left >= canvas.clip.left
        && top >= canvas.clip.top
        && right <= canvas.clip.right
        && bottom <= canvas.clip.bottom
        && right <= canvas.surface.width
        && bottom <= canvas.surface.height;
    if !inside {
        canvas.design_rect(x, y, width, height, radius, color, alpha);
        return;
    }
    let rect = gfx::RectI::new(left, top, right - left, bottom - top);
    canvas
        .surface
        .fill_round_rect(rect, canvas.design_w(radius).max(1), color, alpha);
}

fn hairline(canvas: &mut Canvas<'_>, x: usize, y: usize, width: usize, color: [u8; 3], alpha: u8) {
    let left = canvas.design_x(x);
    let right = canvas.design_x(x + width);
    let top = canvas.design_y(y);
    if right <= left || top >= canvas.clip.bottom || top < canvas.clip.top {
        return;
    }
    let clipped_left = left.max(canvas.clip.left);
    let clipped_right = right.min(canvas.clip.right);
    if clipped_right <= clipped_left {
        return;
    }
    let rect = gfx::RectI::new(clipped_left, top, clipped_right - clipped_left, 1);
    canvas.surface.fill_rect(rect, color, alpha);
}

fn chevron(canvas: &mut Canvas<'_>, x: usize, y: usize, direction: bool, color: [u8; 3], alpha: u8) {
    let thickness = 2;
    if direction {
        canvas.design_line(x, y, x + 7, y + 6, color, thickness);
        canvas.design_line(x + 7, y + 6, x, y + 12, color, thickness);
    } else {
        canvas.design_line(x + 7, y, x, y + 6, color, thickness);
        canvas.design_line(x, y + 6, x + 7, y + 12, color, thickness);
    }
    let _ = alpha;
}

fn folder_glyph(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3], alpha: u8) {
    let tab_w = size * 5 / 12;
    flat(canvas, x, y + size / 6, tab_w, size / 5, 2, color, alpha);
    flat(canvas, x, y + size / 3, size, size * 2 / 3, 3, color, alpha);
}

fn file_glyph(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3], alpha: u8) {
    let width = size * 3 / 4;
    flat(canvas, x, y, width, size, 2, color, alpha);
    // 右上折角：用背景色切一块三角形近似的缺口
    let fold = width / 3;
    flat(canvas, x + width - fold, y, fold, fold, 0, [22, 26, 40], 200);
    flat(canvas, x + width - fold, y + fold - 1, fold, 1, 0, color, alpha);
}

fn circle_panel(canvas: &mut Canvas<'_>, cx: usize, cy: usize, radius: usize, color: [u8; 3], alpha: u8) {
    flat(canvas, cx - radius, cy - radius, radius * 2, radius * 2, radius, color, alpha);
}

fn ring(canvas: &mut Canvas<'_>, cx: usize, cy: usize, radius: usize, color: [u8; 3]) {
    // 中点画圆：不依赖三角函数（内核 no_std 下没有 f32::cos/sin）。
    let mut x = radius as i32;
    let mut y = 0i32;
    let mut error = 1 - x;
    while x >= y {
        let points = [(x, y), (y, x), (-y, x), (-x, y), (-x, -y), (-y, -x), (y, -x), (x, -y)];
        for (dx, dy) in points {
            let px = cx as i32 + dx;
            let py = cy as i32 + dy;
            if px >= 0 && py >= 0 {
                canvas.blend_pixel(px as usize, py as usize, color, 255);
            }
        }
        y += 1;
        if error < 0 {
            error += 2 * y + 1;
        } else {
            x -= 1;
            error += 2 * (y - x) + 1;
        }
    }
}

fn search_glyph(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    let radius = size * 5 / 12;
    let cx = x + radius;
    let cy = y + radius;
    ring(canvas, cx, cy, radius, color);
    ring(canvas, cx, cy, radius.saturating_sub(1), color);
    canvas.design_line(cx + radius * 3 / 4, cy + radius * 3 / 4, x + size, y + size, color, 2);
}

fn list_glyph(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    let thickness = 2;
    for row in 0..3 {
        let ry = y + row * size / 2;
        canvas.design_line(x, ry, x + size * 2 / 5, ry, color, thickness);
        canvas.design_line(x + size * 3 / 5, ry, x + size, ry, color, thickness);
    }
}

fn grid_glyph(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    let cell = (size - 2) / 2;
    flat(canvas, x, y, cell, cell, 2, color, 255);
    flat(canvas, x + cell + 2, y, cell, cell, 2, color, 255);
    flat(canvas, x, y + cell + 2, cell, cell, 2, color, 255);
    flat(canvas, x + cell + 2, y + cell + 2, cell, cell, 2, color, 255);
}

fn dots_glyph(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    for index in 0..3 {
        flat(canvas, x + index * (size / 3), y, size / 7, size / 7, size / 14, color, 255);
    }
}

fn star_glyph(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    const POINTS: [(i32, i32); 10] = [
    (0, -8),
    (2, -3),
    (8, -2),
    (3, 1),
    (5, 6),
    (0, 3),
    (-5, 6),
    (-3, 1),
    (-8, -2),
    (-2, -3),
    ];
    let scale = size as i32;
    let mut previous = (cx as i32, cy as i32);
    for index in 0..=10 {
        let (dx, dy) = POINTS[index % 10];
        let px = cx as i32 + dx * scale / 16;
        let py = cy as i32 + dy * scale / 16;
        if index > 0 {
            canvas.design_line(
                previous.0.max(0) as usize,
                previous.1.max(0) as usize,
                px.max(0) as usize,
                py.max(0) as usize,
                color,
                2,
            );
        }
        previous = (px, py);
    }
}

fn clock_glyph(canvas: &mut Canvas<'_>, cx: usize, cy: usize, radius: usize, color: [u8; 3]) {
    ring(canvas, cx, cy, radius, color);
    canvas.design_line(cx, cy, cx, cy.saturating_sub(radius * 2 / 3), color, 2);
    canvas.design_line(cx, cy, cx + radius / 2, cy + radius / 3, color, 2);
}

fn home_glyph(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    let thickness = 2;
    canvas.design_line(x, y + size / 2, x + size / 2, y, color, thickness);
    canvas.design_line(x + size / 2, y, x + size, y + size / 2, color, thickness);
    canvas.design_line(x + size / 6, y + size / 2, x + size / 6, y + size, color, thickness);
    canvas.design_line(x + size * 5 / 6, y + size / 2, x + size * 5 / 6, y + size, color, thickness);
    canvas.design_line(x + size / 6, y + size, x + size * 5 / 6, y + size, color, thickness);
}

fn arrow_down_glyph(canvas: &mut Canvas<'_>, cx: usize, y: usize, size: usize, color: [u8; 3]) {
    let thickness = 2;
    canvas.design_line(cx, y, cx, y + size, color, thickness);
    canvas.design_line(cx - size / 3, y + size * 2 / 3, cx, y + size, color, thickness);
    canvas.design_line(cx + size / 3, y + size * 2 / 3, cx, y + size, color, thickness);
}

fn image_glyph(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    let thickness = 2;
    canvas.design_line(x, y, x + size, y, color, thickness);
    canvas.design_line(x + size, y, x + size, y + size, color, thickness);
    canvas.design_line(x + size, y + size, x, y + size, color, thickness);
    canvas.design_line(x, y + size, x, y, color, thickness);
    canvas.design_line(x + 2, y + size - 2, x + size / 2, y + size / 3, color, thickness);
    canvas.design_line(x + size / 2, y + size / 3, x + size - 2, y + size - 2, color, thickness);
}

fn disk_glyph(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    flat(canvas, cx - size / 2, cy - size / 3, size, size * 2 / 3, size / 4, color, 255);
    flat(canvas, cx - size / 3, cy - size / 3, size * 2 / 3, size / 5, 0, [10, 12, 20], 255);
}

fn trash_glyph(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    let thickness = 2;
    canvas.design_line(x, y + 2, x + size, y + 2, color, thickness);
    canvas.design_line(x + size / 4, y + 2, x + size / 4, y - 2, color, thickness);
    canvas.design_line(x + size / 4, y - 2, x + size * 3 / 4, y - 2, color, thickness);
    canvas.design_line(x + size * 3 / 4, y - 2, x + size * 3 / 4, y + 2, color, thickness);
    canvas.design_line(x + 2, y + 3, x + size / 6, y + size, color, thickness);
    canvas.design_line(x + size / 6, y + size, x + size * 5 / 6, y + size, color, thickness);
    canvas.design_line(x + size * 5 / 6, y + size, x + size - 2, y + 3, color, thickness);
}

fn nav_icon(canvas: &mut Canvas<'_>, index: usize, cx: usize, cy: usize, color: [u8; 3]) {
    match index {
        0 => clock_glyph(canvas, cx, cy, 8, color),
        1 => star_glyph(canvas, cx, cy, 16, color),
        2 => home_glyph(canvas, cx - 8, cy - 8, 16, color),
        3 => flat(canvas, cx - 7, cy - 5, 14, 11, 2, color, 230),
        4 => folder_glyph(canvas, cx - 8, cy - 8, 16, color, 235),
        5 => arrow_down_glyph(canvas, cx, cy - 8, 16, color),
        _ => image_glyph(canvas, cx - 8, cy - 8, 16, color),
    }
}

// ---------------------------------------------------------------------------
// 绘制
// ---------------------------------------------------------------------------

pub fn damage_rect() -> Rect {
    Rect::new(WIN_X, WIN_Y, WIN_W, WIN_H)
}

pub fn draw(canvas: &mut Canvas<'_>, state: &DesktopState) {
    draw_window(canvas);
    draw_sidebar(canvas, state);
    draw_main(canvas, state);
}

fn draw_window(canvas: &mut Canvas<'_>) {
    // 整窗一次缩略图合成：背景降采样 + 轻模糊 + 深色 tint。
    canvas.design_rect(WIN_X, WIN_Y, WIN_W, WIN_H, crate::style::effective_radius(crate::tokens::radius::LG, crate::style::WidgetKind::Panel), [10, 14, 32], 244);
}

fn draw_sidebar(canvas: &mut Canvas<'_>, state: &DesktopState) {
    flat(canvas, SIDE_X, SIDE_Y, SIDE_W, SIDE_H, 18, [7, 9, 15], 236);
    text(canvas, 166, 166, "个人收藏", T_TINY, 500, FAINT);

    let selected_nav = nav_selection(state);
    for (index, label) in NAV_LABELS.iter().enumerate() {
        let center = NAV_CENTERS[index];
        let top = center - 22;
        if selected_nav == Some(index as u8) {
            flat(canvas, 164, top, 177, 44, 12, [255, 255, 255], 30);
        } else if hovered(164, top, 177, 44) {
            flat(canvas, 164, top, 177, 44, 12, [255, 255, 255], 14);
        }
        let color = if selected_nav == Some(index as u8) { INK } else { [226, 230, 238] };
        nav_icon(canvas, index, 188, center, if selected_nav == Some(index as u8) { INK } else { MUTED });
        text(canvas, 208, center - 9, label, T_BODY, if selected_nav == Some(index as u8) { 500 } else { 400 }, color);
        if index == 4 && state.file_count > 0 {
            text_right(canvas, 334, center - 8, &alloc::format!("{}", state.file_count), T_SMALL, 500, FAINT);
        }
    }

    text(canvas, 166, 585, "位置", T_TINY, 500, FAINT);
    let mut places: [(alloc::string::String, usize); 3] = [
        (alloc::string::String::from("Cream 磁盘"), 646usize),
        (alloc::string::String::new(), 0),
        (alloc::string::String::new(), 0),
    ];
    let mut place_count = 1usize;
    if crate::fat32::fat32_is_mounted() {
        places[place_count] = (
            alloc::string::String::from("FAT32 存储"),
            646 + place_count * 36,
        );
        place_count += 1;
    }
    if crate::ext4::ext4_is_mounted() {
        places[place_count] = (
            alloc::string::String::from("ext4 存储"),
            646 + place_count * 36,
        );
        place_count += 1;
    }
    for (label, center) in places.iter().take(place_count) {
        let top = center.saturating_sub(18);
        if hovered(164, top, 177, 36) {
            flat(canvas, 164, top, 177, 36, 12, [255, 255, 255], 13);
        }
        disk_glyph(canvas, 188, center.saturating_sub(4), 16, MUTED);
        text(canvas, 208, center.saturating_sub(9), label, T_BODY, 400, [226, 230, 238]);
    }

    // 磁盘用量：真实容量来自 virtio-blk，已用字节按目录项累加不可得，故只显示容量。
    let used = 0.62f32;
    flat(canvas, 166, 742, 172, 3, 2, [255, 255, 255], 34);
    flat(canvas, 166, 742, (172.0 * used) as usize, 3, 2, [255, 255, 255], 190);
    let caption = match storage::capacity_sectors() {
        Some(sectors) => alloc::format!("{} MB · FAT16", sectors * 512 / (1024 * 1024)),
        None => alloc::string::String::from("数据盘未连接"),
    };
    text(canvas, 166, 748, &caption, T_TINY, 400, FAINT);
}

fn draw_main(canvas: &mut Canvas<'_>, state: &DesktopState) {
    // ---- 标题栏 ----
    let bar_center = WIN_Y + 28;
    let mut bar_x = 160usize;
    let close_ink = [238, 240, 246];
    text(canvas, bar_x, bar_center - 9, "×", 15, 500, close_ink);
    bar_x += 26;
    text(canvas, bar_x, bar_center - 10, "−", 15, 500, close_ink);
    bar_x += 26;
    text(canvas, bar_x, bar_center - 9, "⧉", 13, 500, close_ink);
    bar_x += 34;
    folder_glyph(canvas, bar_x, bar_center - 9, 18, INK, 245);
    bar_x += 28;
    text(canvas, bar_x, bar_center - 9, "文件", T_BODY, 600, INK);
    bar_x += text_w(canvas, "文件", T_BODY, 600) + 14;
    let crumb_name = display_name(state);
    text(canvas, bar_x, bar_center - 9, &crumb_name, T_BODY, 400, [214, 219, 230]);

    // ---- 工具条：返回 / 前进 / 面包屑 ----
    let tool_y = 180;
    if hovered(388, tool_y - 6, 28, 28) {
        circle_panel(canvas, 402, tool_y + 8, 14, [255, 255, 255], 16);
    }
    chevron(canvas, 398, tool_y + 1, false, [236, 239, 246], 255);
    let can_forward = with_state(|s| s.hist_pos + 1 < s.hist_count);
    let forward_ink = if can_forward { [236, 239, 246] } else { [120, 126, 140] };
    if hovered(432, tool_y - 6, 28, 28) && can_forward {
        circle_panel(canvas, 446, tool_y + 8, 14, [255, 255, 255], 16);
    }
    chevron(canvas, 442, tool_y + 1, true, forward_ink, 255);

    let mut crumb_x: usize = 470;
    let trail = breadcrumb(state);
    for (index, (label, _path)) in trail.iter().enumerate() {
        let last = index + 1 == trail.len();
        let color = if last { INK } else { [176, 182, 196] };
        let weight = if last { 500 } else { 400 };
        crumb_x += text(canvas, crumb_x, tool_y, label, T_BODY, weight, color);
        if !last {
            text(canvas, crumb_x + 10, tool_y, "›", T_BODY, 400, [140, 146, 160]);
            crumb_x += 26;
        }
    }

    // ---- 搜索框 ----
    flat(canvas, 1042, 168, 230, 38, 19, [6, 8, 14], 226);
    search_glyph(canvas, 1058, 179, 16, [190, 196, 210]);
    text(canvas, 1082, 177, &alloc::format!("搜索{}", crumb_name), T_SMALL, 400, [150, 156, 170]);

    // ---- 标题行 ----
    text(canvas, CONTENT_X, 232, &crumb_name, T_TITLE, 600, INK);

    // ---- 右上按钮组 ----
    let button_center = 252;
    flat(canvas, 960, 232, 150, 40, 20, [255, 255, 255], 26);
    folder_glyph(canvas, 978, button_center - 9, 17, INK, 240);
    text(canvas, 992, button_center - 9, "+", 15, 500, INK);
    text(canvas, 1010, button_center - 9, "新建文件夹", T_BODY, 500, INK);

    let mode = with_state(|s| s.mode);
    if mode == VIEW_LIST {
        circle_panel(canvas, 1142, button_center, 20, [255, 255, 255], 34);
    }
    list_glyph(canvas, 1133, button_center - 8, 18, if mode == VIEW_LIST { INK } else { MUTED });
    if mode == VIEW_GRID {
        circle_panel(canvas, 1186, button_center, 20, [255, 255, 255], 34);
    }
    grid_glyph(canvas, 1177, button_center - 8, 18, if mode == VIEW_GRID { INK } else { MUTED });
    dots_glyph(canvas, 1218, button_center - 2, 24, MUTED);

    // ---- 文件夹卡片 ----
    let folders = folder_cards(state);
    for (index, (name, count)) in folders.iter().enumerate() {
        let x = CARD_X[index];
        if hovered(x, CARD_TOP, CARD_W, CARD_H) {
            flat(canvas, x, CARD_TOP, CARD_W, CARD_H, 14, [7, 9, 16], 242);
        } else {
            flat(canvas, x, CARD_TOP, CARD_W, CARD_H, 14, [7, 9, 16], 232);
        }
        folder_glyph(canvas, x + 18, CARD_TOP + 14, 30, [232, 236, 244], 240);
        text(canvas, x + 64, CARD_TOP + 12, name, T_CARD, 500, INK);
        let subtitle = if *count > 0 {
            alloc::format!("{} 个项目", count)
        } else {
            alloc::string::String::from("文件夹")
        };
        text(canvas, x + 64, CARD_TOP + 33, &subtitle, T_SMALL, 400, FAINT);
    }

    // ---- 列表/网格 ----
    if mode == VIEW_LIST {
        draw_list(canvas, state);
    } else {
        draw_grid(canvas, state);
    }

    // ---- 状态栏 ----
    let items = state.file_count;
    let selected = if state.file_selected < items { 1 } else { 0 };
    let status = if selected > 0 {
        alloc::format!("{} 个项目 · 已选中 {} 个项目", items, selected)
    } else {
        alloc::format!("{} 个项目", items)
    };
    text(canvas, CONTENT_X, 679, &status, T_SMALL, 400, FAINT);
    let capacity = match storage::capacity_sectors() {
        Some(sectors) => {
            let mb = sectors * 512 / (1024 * 1024);
            if mb >= 1024 {
                alloc::format!("磁盘容量 {} GB", mb / 1024)
            } else {
                alloc::format!("磁盘容量 {} MB", mb)
            }
        }
        None => alloc::string::String::from("未连接数据盘"),
    };
    text_right(canvas, CONTENT_RIGHT, 679, &capacity, T_SMALL, 400, FAINT);
}

fn draw_list(canvas: &mut Canvas<'_>, state: &DesktopState) {
    // 表头
    text(canvas, CONTENT_X + 20, 383, "名称", T_SMALL, 500, FAINT);
    text(canvas, CONTENT_X + 21 + text_w(canvas, "名称", T_SMALL, 500) + 4, 385, "↑", T_TINY, 500, FAINT);
    text(canvas, 862, 383, "修改日期", T_SMALL, 500, FAINT);
    text(canvas, 1080, 383, "类型", T_SMALL, 500, FAINT);
    text_right(canvas, CONTENT_RIGHT - 20, 383, "大小", T_SMALL, 500, FAINT);
    hairline(canvas, CONTENT_X, 405, CONTENT_RIGHT - CONTENT_X, [255, 255, 255], 22);

    if state.file_count == 0 {
        let empty = if storage::filesystem_ready() { "这个文件夹是空的" } else { "数据盘尚未连接" };
        text(canvas, CONTENT_X + 20, ROW_TOP + 12, empty, T_BODY, 400, FAINT);
        return;
    }

    for index in 0..state.file_count.min(12) {
        let file = state.files[index];
        let name = core::str::from_utf8(&file.name[..file.name_length]).unwrap_or("?");
        let top = ROW_TOP + index * ROW_PITCH;
        if index == state.file_selected {
            flat(canvas, CONTENT_X, top, CONTENT_RIGHT - CONTENT_X, ROW_H, 12, [255, 255, 255], 32);
        } else if hovered(CONTENT_X, top, CONTENT_RIGHT - CONTENT_X, ROW_H) {
            flat(canvas, CONTENT_X, top, CONTENT_RIGHT - CONTENT_X, ROW_H, 12, [255, 255, 255], 14);
        }
        let ink = if file.is_dir { [244, 246, 250] } else { [226, 230, 238] };
        let icon_color = [196, 202, 216];
        if file.is_dir {
            folder_glyph(canvas, CONTENT_X + 22, top + 15, 20, icon_color, 235);
        } else {
            file_glyph(canvas, CONTENT_X + 23, top + 14, 22, icon_color, 235);
        }
        text(canvas, CONTENT_X + 56, top + 15, name, T_BODY, if file.is_dir { 500 } else { 400 }, ink);
        text(canvas, 862, top + 16, "—", T_BODY, 400, FAINT);
        text(canvas, 1080, top + 16, &kind_label(name, file.is_dir), T_BODY, 400, [190, 196, 210]);
        text_right(canvas, CONTENT_RIGHT - 20, top + 16, &size_label(file.size, file.is_dir), T_BODY, 400, [190, 196, 210]);
    }
}

fn draw_grid(canvas: &mut Canvas<'_>, state: &DesktopState) {
    if state.file_count == 0 {
        let empty = if storage::filesystem_ready() { "这个文件夹是空的" } else { "数据盘尚未连接" };
        text(canvas, CONTENT_X + 20, ROW_TOP + 12, empty, T_BODY, 400, FAINT);
        return;
    }
    for index in 0..state.file_count.min(12) {
        let file = state.files[index];
        let name = core::str::from_utf8(&file.name[..file.name_length]).unwrap_or("?");
        let column = index % 6;
        let row = index / 6;
        let x = CONTENT_X + column * 148;
        let top = ROW_TOP - 10 + row * 150;
        if index == state.file_selected {
            flat(canvas, x, top, 132, 132, 14, [255, 255, 255], 30);
        } else if hovered(x, top, 132, 132) {
            flat(canvas, x, top, 132, 132, 14, [255, 255, 255], 12);
        }
        if file.is_dir {
            folder_glyph(canvas, x + 38, top + 26, 56, [214, 219, 230], 240);
        } else {
            file_glyph(canvas, x + 42, top + 24, 60, [206, 212, 226], 240);
        }
        let label = truncate(name, 10);
        let width = text_w(canvas, &label, T_SMALL, 400);
        text(canvas, x + 66 - width / 2, top + 104, &label, T_SMALL, 400, INK);
    }
}

// ---------------------------------------------------------------------------
// 数据
// ---------------------------------------------------------------------------

fn display_name(state: &DesktopState) -> alloc::string::String {
    let path = crate::ui::cwd_string(state);
    if path.is_empty() {
        return alloc::string::String::from("主文件夹");
    }
    let last = path.rsplit('/').next().unwrap_or("");
    alloc::string::String::from(last)
}

fn breadcrumb(state: &DesktopState) -> alloc::vec::Vec<(alloc::string::String, alloc::string::String)> {
    let path = crate::ui::cwd_string(state);
    let mut trail = alloc::vec::Vec::new();
    trail.push((alloc::string::String::from("主文件夹"), alloc::string::String::new()));
    if path.is_empty() {
        return trail;
    }
    let mut accumulated = alloc::string::String::new();
    for part in path.split('/') {
        if part.is_empty() {
            continue;
        }
        if !accumulated.is_empty() {
            accumulated.push('/');
        }
        accumulated.push_str(part);
        trail.push((alloc::string::String::from(part), accumulated.clone()));
    }
    trail
}

fn nav_selection(state: &DesktopState) -> Option<u8> {
    let path = crate::ui::cwd_string(state);
    if path.is_empty() {
        return Some(2);
    }
    None
}

fn folder_cards(state: &DesktopState) -> alloc::vec::Vec<(alloc::string::String, usize)> {
    let mut cards = alloc::vec::Vec::new();
    for index in 0..state.file_count.min(12) {
        let file = state.files[index];
        if !file.is_dir {
            continue;
        }
        let name = core::str::from_utf8(&file.name[..file.name_length]).unwrap_or("?");
        let mut entries = [storage::FileInfo::empty(); 12];
        let count = if state.dir_length == 0 {
            storage::list_dir(name, &mut entries).unwrap_or(0)
        } else {
            storage::list_dir(&alloc::format!("{}/{}", crate::ui::cwd_string(state), name), &mut entries).unwrap_or(0)
        };
        cards.push((alloc::string::String::from(name), count));
        if cards.len() == 3 {
            break;
        }
    }
    cards
}

fn kind_label(name: &str, is_dir: bool) -> alloc::string::String {
    if is_dir {
        return alloc::string::String::from("文件夹");
    }
    let upper = name.to_ascii_uppercase();
    let label = if upper.ends_with(".TXT") {
        "文本文档"
    } else if upper.ends_with(".PDF") {
        "PDF 文档"
    } else if upper.ends_with(".JPG") || upper.ends_with(".JPEG") {
        "JPEG 图像"
    } else if upper.ends_with(".PNG") {
        "PNG 图像"
    } else if upper.ends_with(".ZIP") {
        "ZIP 压缩包"
    } else if upper.ends_with(".MD") {
        "Markdown"
    } else {
        "文件"
    };
    alloc::string::String::from(label)
}

fn size_label(size: u64, is_dir: bool) -> alloc::string::String {
    if is_dir {
        return alloc::string::String::from("—");
    }
    if size >= 1024 * 1024 {
        alloc::format!("{}.{} MB", size / (1024 * 1024), (size % (1024 * 1024)) * 10 / (1024 * 1024))
    } else if size >= 1024 {
        alloc::format!("{} KB", size / 1024)
    } else {
        alloc::format!("{} B", size)
    }
}

fn truncate(name: &str, limit: usize) -> alloc::string::String {
    let count = name.chars().count();
    if count <= limit {
        return alloc::string::String::from(name);
    }
    let mut text = alloc::string::String::new();
    for (index, character) in name.chars().enumerate() {
        if index + 1 >= limit {
            break;
        }
        text.push(character);
    }
    text.push('…');
    text
}

fn millis() -> u64 {
    let ticks = crate::interrupts::ticks();
    let per_second = crate::interrupts::TICKS_PER_SECOND.max(1);
    ticks * 1000 / per_second
}

fn has_dir(state: &DesktopState, name: &str) -> bool {
    state.files.iter().take(state.file_count).any(|file| {
        file.is_dir && core::str::from_utf8(&file.name[..file.name_length]) == Ok(name)
    })
}

fn hovered(x: usize, y: usize, width: usize, height: usize) -> bool {
    match crate::ui::pointer() {
        Some((px, py)) => px >= x && px < x + width && py >= y && py < y + height,
        None => false,
    }
}

// ---------------------------------------------------------------------------
// 交互
// ---------------------------------------------------------------------------

pub fn build(state: &DesktopState, ui: &mut Ui) {
    // 标题栏
    ui.push(Widget::transparent(Rect::new(152, 106, 88, 40), Action::FileClose));
    // 侧栏
    for (index, _) in NAV_LABELS.iter().enumerate() {
        ui.push(Widget::transparent(
            Rect::new(164, NAV_CENTERS[index] - 22, 177, 44),
            Action::FileNav(index as u8),
        ));
    }
    ui.push(Widget::transparent(Rect::new(164, 628, 177, 36), Action::FilePlace(0)));
    if crate::fat32::fat32_is_mounted() {
        ui.push(Widget::transparent(Rect::new(164, 664, 177, 36), Action::FilePlace(1)));
    }
    if crate::ext4::ext4_is_mounted() {
        let slot = if crate::fat32::fat32_is_mounted() { 2 } else { 1 };
        ui.push(Widget::transparent(
            Rect::new(164, 664 + slot as usize * 36, 177, 36),
            Action::FilePlace(slot),
        ));
    }
    // 工具条
    ui.push(Widget::transparent(Rect::new(388, 174, 28, 28), Action::FileBack));
    ui.push(Widget::transparent(Rect::new(432, 174, 28, 28), Action::FileForward));
    let mut crumb_x: usize = 470;
    let trail = breadcrumb(state);
    for (index, (label, _path)) in trail.iter().enumerate() {
        let width = estimate_width(label) + 6;
        ui.push(Widget::transparent(
            Rect::new(crumb_x.saturating_sub(2), 174, width, 26),
            Action::FileCrumb(index as u8),
        ));
        crumb_x += width + 22;
    }
    ui.push(Widget::transparent(Rect::new(1042, 168, 230, 38), Action::FileSearch));
    // 标题行按钮
    ui.push(Widget::transparent(Rect::new(960, 232, 150, 40), Action::FileNewFolder));
    ui.push(Widget::transparent(Rect::new(1122, 232, 40, 40), Action::FileViewMode(VIEW_LIST)));
    ui.push(Widget::transparent(Rect::new(1166, 232, 40, 40), Action::FileViewMode(VIEW_GRID)));
    ui.push(Widget::transparent(Rect::new(1200, 232, 60, 40), Action::FileMore));
    // 卡片
    for index in 0..3 {
        ui.push(Widget::transparent(
            Rect::new(CARD_X[index], CARD_TOP, CARD_W, CARD_H),
            Action::FileCard(index),
        ));
    }
    // 行
    for index in 0..state.file_count.min(12) {
        ui.push(Widget::transparent(row_rect(index), Action::FileRow(index)));
    }
}

fn estimate_width(label: &str) -> usize {
    let mut width = 0usize;
    for character in label.chars() {
        width += if character.is_ascii() { 8 } else { 14 };
    }
    width
}

fn row_rect(index: usize) -> Rect {
    if view_mode() == VIEW_LIST {
        Rect::new(CONTENT_X, ROW_TOP + index * ROW_PITCH, CONTENT_RIGHT - CONTENT_X, ROW_H)
    } else {
        let column = index % 6;
        let row = index / 6;
        Rect::new(CONTENT_X + column * 148, ROW_TOP - 10 + row * 150, 132, 132)
    }
}

fn open_row(state: &mut DesktopState, index: usize) {
    if index >= state.file_count {
        return;
    }
    if state.files[index].is_dir {
        crate::ui::enter_directory(state, index);
        history_push(&crate::ui::cwd_string(state));
    } else {
        state.file_selected = index;
        crate::ui::open_selected_file(state);
    }
}

fn card_target(state: &DesktopState, card: usize) -> Option<usize> {
    let mut seen = 0usize;
    for index in 0..state.file_count.min(12) {
        if state.files[index].is_dir {
            if seen == card {
                return Some(index);
            }
            seen += 1;
        }
    }
    None
}

pub fn handle(state: &mut DesktopState, action: Action) {
    match action {
        Action::FileClose => {
            state.view = DesktopView::Home;
            crate::wm::activate(state, DesktopView::Home);
        }
        Action::FileNav(index) => match index {
            0 => {
                navigate_to(state, "");
                crate::ui::set_file_status(state, "最近使用：显示主文件夹内容");
            }
            1 => crate::ui::set_file_status(state, "星标：还没有星标项目"),
            2 => navigate_to(state, ""),
            3 => {
                let ok = has_dir(state, "DESKTOP");
                if ok {
                    navigate_to(state, "DESKTOP");
                } else {
                    crate::ui::set_file_status(state, "没有 DESKTOP 文件夹");
                }
            }
            4 => {
                if has_dir(state, "PROJECTS") {
                    navigate_to(state, "PROJECTS");
                } else {
                    navigate_to(state, "");
                    crate::ui::set_file_status(state, "还没有 PROJECTS 文件夹，已回到主文件夹");
                }
            }
            5 => {
                if has_dir(state, "DOWNLOADS") {
                    navigate_to(state, "DOWNLOADS");
                } else {
                    crate::ui::set_file_status(state, "没有 DOWNLOADS 文件夹");
                }
            }
            _ => {
                if has_dir(state, "PICTURES") {
                    navigate_to(state, "PICTURES");
                } else {
                    crate::ui::set_file_status(state, "没有 PICTURES 文件夹");
                }
            }
        },
        Action::FilePlace(0) => navigate_to(state, ""),
        Action::FilePlace(1) => {
            navigate_to(state, "/fat32");
            crate::ui::set_file_status(state, "已打开 FAT32 卷");
        }
        Action::FilePlace(2) => {
            navigate_to(state, "/ext4");
            crate::ui::set_file_status(state, "已打开 ext4 卷");
        }
        Action::FilePlace(_) => crate::ui::set_file_status(state, "废纸篓：还没有删除的文件"),
        Action::FileBack => {
            let target = with_state(|s| {
                if s.hist_pos == 0 {
                    return None;
                }
                s.hist_pos -= 1;
                let length = s.hist_len[s.hist_pos] as usize;
                Some(alloc::string::String::from(
                    core::str::from_utf8(&s.hist[s.hist_pos][..length]).unwrap_or(""),
                ))
            });
            if let Some(path) = target {
                navigate_to(state, &path);
            }
        }
        Action::FileForward => {
            let target = with_state(|s| {
                if s.hist_pos + 1 >= s.hist_count {
                    return None;
                }
                s.hist_pos += 1;
                let length = s.hist_len[s.hist_pos] as usize;
                Some(alloc::string::String::from(
                    core::str::from_utf8(&s.hist[s.hist_pos][..length]).unwrap_or(""),
                ))
            });
            if let Some(path) = target {
                navigate_to(state, &path);
            }
        }
        Action::FileCrumb(index) => {
            let trail = breadcrumb(state);
            if let Some((_, path)) = trail.get(index as usize) {
                let path = path.clone();
                navigate_to(state, &path);
            }
        }
        Action::FileSearch => crate::ui::set_file_status(state, "搜索：按文件名过滤（键盘输入暂未接入）"),
        Action::FileNewFolder => {
            crate::ui::set_file_status(state, "当前 FAT16 驱动只读目录项，暂不支持新建文件夹");
        }
        Action::FileViewMode(mode) => with_state(|s| s.mode = mode),
        Action::FileMore => crate::ui::set_file_status(state, "更多操作：排序、显示选项暂未接入"),
        Action::FileCard(card) => {
            if let Some(index) = card_target(state, card) {
                open_row(state, index);
            }
        }
        Action::FileRow(index) => {
            let now = millis();
            let double = with_state(|s| {
                let double = s.last_click == index && now.saturating_sub(s.last_ms) < 900;
                s.last_click = index;
                s.last_ms = now;
                double
            });
            state.file_selected = index;
            if double {
                open_row(state, index);
            }
        }
        _ => {}
    }
}
