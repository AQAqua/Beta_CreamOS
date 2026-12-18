//! gfx.rs — 帧缓冲图层合成器。
//!
//! 这一层负责三件事：
//! 1. `Surface`：一块 32 位 ARGB 离屏图层（不依赖帧缓冲像素格式）。
//! 2. 图元：矩形、圆角矩形（带抗锯齿）、圆、描边、垂直渐变。
//! 3. 合成器：把图层按 圆角遮罩 / 不透明度 / 背景高斯模糊 / 投影 / 高光 混合到下层，
//!    并把整帧一次性提交到真实帧缓冲（负责 RGB/BGR/U8 的格式转换）。
//!
//! 设计约定：像素是 `0x00RRGGBB`（alpha 由调用方显式传入），这样混合公式只有一份。

use super::*;
use crate::sync::Mutex;

/// 合成器运行期统计，串口 `ui stats` 可以读出来验证合成真的发生了。
static LAYERS_COMPOSED: AtomicU64 = AtomicU64::new(0);
static PIXELS_BLENDED: AtomicU64 = AtomicU64::new(0);
static THUMB_LAYERS: AtomicU64 = AtomicU64::new(0);

/// 走缩略图合成的大图层数量（累计），用于核对新路径确实生效。
pub fn thumb_layers() -> u64 {
    THUMB_LAYERS.load(Ordering::Relaxed)
}

static FLAT_LAYERS: AtomicU64 = AtomicU64::new(0);
static MATERIALS_FLAT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

/// 关闭「高级材质」：不做背景模糊取样、不高光、不投影，玻璃层直接用实色填充。
pub fn set_materials_flat(flat: bool) {
    MATERIALS_FLAT.store(flat, Ordering::Relaxed);
}

pub fn materials_flat() -> bool {
    MATERIALS_FLAT.load(Ordering::Relaxed)
}

/// 走实色快速填充的图层数量（累计）。
pub fn flat_layers() -> u64 {
    FLAT_LAYERS.load(Ordering::Relaxed)
}

static SKIPPED_LAYERS: AtomicU64 = AtomicU64::new(0);
static FILLS: Mutex<([RectI; 48], [u32; 48], usize)> =
    Mutex::new(([RectI::new(0, 0, 0, 0); 48], [0; 48], 0));

/// 每帧开头清空「已实色填充」记录，帧内才能做去重。
pub fn begin_frame() {
    let mut fills = FILLS.lock();
    fills.2 = 0;
}

static WALLPAPER_PAINTED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// 壁纸是静态的：画过一次就不再每帧重画（全帧重绘时能省下整屏渐变计算）。
pub fn wallpaper_painted() -> bool {
    WALLPAPER_PAINTED.load(Ordering::Relaxed)
}

pub fn forget_wallpaper() {
    WALLPAPER_PAINTED.store(false, Ordering::Relaxed);
}

pub fn mark_wallpaper_painted() {
    WALLPAPER_PAINTED.store(true, Ordering::Relaxed);
}

pub fn skipped_layers() -> u64 {
    SKIPPED_LAYERS.load(Ordering::Relaxed)
}

fn close_color(left: u32, right: u32) -> bool {
    let channel = |value: u32, shift: u32| ((value >> shift) & 0xff) as i32;
    let mut shift = 0;
    while shift < 24 {
        if (channel(left, shift) - channel(right, shift)).abs() > 20 {
            return false;
        }
        shift += 8;
    }
    true
}

/// 这一块是不是已经被帧内相近颜色的实色矩形盖住；已盖住就不必再画。
/// 平面模式下同一窗口的嵌套面板颜色几乎相同，这条规则能直接消掉 overdraw。
fn already_filled(rect: RectI, color: u32) -> bool {
    let mut fills = FILLS.lock();
    for index in 0..fills.2 {
        if close_color(fills.1[index], color) {
            let covered = fills.0[index];
            if covered.x <= rect.x
                && covered.y <= rect.y
                && covered.right() >= rect.right()
                && covered.bottom() >= rect.bottom()
            {
                return true;
            }
        }
    }
    let slot = fills.2;
    if slot < 48 {
        fills.0[slot] = rect;
        fills.1[slot] = color;
        fills.2 = slot + 1;
    }
    false
}
static BLUR_PIXELS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct RectI {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl RectI {
    pub const fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn right(&self) -> usize {
        self.x.saturating_add(self.width)
    }
    pub fn bottom(&self) -> usize {
        self.y.saturating_add(self.height)
    }
    pub fn area(&self) -> usize {
        self.width.saturating_mul(self.height)
    }
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
    pub fn contains(&self, x: usize, y: usize) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn intersect(&self, other: RectI) -> RectI {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        RectI::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
    }
    pub fn inflate(&self, amount: usize) -> RectI {
        RectI::new(
            self.x.saturating_sub(amount),
            self.y.saturating_sub(amount),
            self.width + amount * 2,
            self.height + amount * 2,
        )
    }
}

fn pack(color: [u8; 3]) -> u32 {
    ((color[0] as u32) << 16) | ((color[1] as u32) << 8) | color[2] as u32
}

fn unpack(value: u32) -> [u8; 3] {
    [
        ((value >> 16) & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        (value & 0xff) as u8,
    ]
}

/// 源色按 alpha 覆盖到目标色上。
pub fn blend_over(dst: [u8; 3], src: [u8; 3], alpha: u8) -> [u8; 3] {
    if alpha == 0 {
        return dst;
    }
    if alpha == 255 {
        return src;
    }
    let a = alpha as u32;
    let inv = 255 - a;
    [
        ((src[0] as u32 * a + dst[0] as u32 * inv) / 255) as u8,
        ((src[1] as u32 * a + dst[1] as u32 * inv) / 255) as u8,
        ((src[2] as u32 * a + dst[2] as u32 * inv) / 255) as u8,
    ]
}

/// 离屏图层。
pub struct Surface {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}

impl Surface {
    pub fn new(width: usize, height: usize) -> Self {
        let mut surface = Self {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        };
        surface.resize(width, height);
        surface
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        if self.width == width && self.height == height && !self.pixels.is_empty() {
            return;
        }
        self.width = width;
        self.height = height;
        self.pixels.clear();
        self.pixels.resize(width.saturating_mul(height), 0);
    }

    pub fn clear(&mut self, color: [u8; 3]) {
        let value = pack(color);
        for pixel in self.pixels.iter_mut() {
            *pixel = value;
        }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> [u8; 3] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0];
        }
        unpack(self.pixels[y * self.width + x])
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, color: [u8; 3]) {
        if x < self.width && y < self.height {
            self.pixels[y * self.width + x] = pack(color);
        }
    }

    #[inline]
    pub fn blend(&mut self, x: usize, y: usize, color: [u8; 3], alpha: u8) {
        if alpha == 0 || x >= self.width || y >= self.height {
            return;
        }
        let index = y * self.width + x;
        if alpha == 255 {
            self.pixels[index] = pack(color);
            return;
        }
        let dst = unpack(self.pixels[index]);
        self.pixels[index] = pack(blend_over(dst, color, alpha));
    }

    /// 矩形填充，不抗锯齿（轴对齐时不需要）。
    pub fn fill_rect(&mut self, rect: RectI, color: [u8; 3], alpha: u8) {
        if rect.is_empty() || alpha == 0 {
            return;
        }
        let right = rect.right().min(self.width);
        let bottom = rect.bottom().min(self.height);
        let left = rect.x.min(self.width);
        let top = rect.y.min(self.height);
        if alpha == 255 {
            let value = pack(color);
            for y in top..bottom {
                let row = y * self.width;
                for x in left..right {
                    self.pixels[row + x] = value;
                }
            }
            return;
        }
        for y in top..bottom {
            let row = y * self.width;
            for x in left..right {
                let dst = unpack(self.pixels[row + x]);
                self.pixels[row + x] = pack(blend_over(dst, color, alpha));
            }
        }
    }

    pub fn fill_circle(&mut self, cx: usize, cy: usize, radius: usize, color: [u8; 3], alpha: u8) {
        if radius == 0 {
            return;
        }
        let rect = RectI::new(
            cx.saturating_sub(radius),
            cy.saturating_sub(radius),
            radius * 2,
            radius * 2,
        );
        for y in rect.y..rect.bottom().min(self.height) {
            for x in rect.x..rect.right().min(self.width) {
                let coverage = circle_coverage(x, y, cx, cy, radius);
                if coverage > 0 {
                    self.blend(x, y, color, scale_alpha(alpha, coverage));
                }
            }
        }
    }

    /// 圆角矩形填充：圆角用 4 点超采样做抗锯齿，直边保持整像素。
    pub fn fill_round_rect(
        &mut self,
        rect: RectI,
        radius: usize,
        color: [u8; 3],
        alpha: u8,
    ) {
        if rect.is_empty() || alpha == 0 {
            return;
        }
        let radius = radius.min(rect.width / 2).min(rect.height / 2);
        for y in rect.y..rect.bottom().min(self.height) {
            for x in rect.x..rect.right().min(self.width) {
                let coverage = round_rect_coverage(x, y, rect, radius);
                if coverage > 0 {
                    self.blend(x, y, color, scale_alpha(alpha, coverage));
                }
            }
        }
    }

    pub fn stroke_round_rect(
        &mut self,
        rect: RectI,
        radius: usize,
        color: [u8; 3],
        alpha: u8,
        thickness: usize,
    ) {
        if rect.is_empty() || alpha == 0 {
            return;
        }
        let radius = radius.min(rect.width / 2).min(rect.height / 2);
        for y in rect.y..rect.bottom().min(self.height) {
            for x in rect.x..rect.right().min(self.width) {
                let outer = round_rect_coverage(x, y, rect, radius);
                if outer == 0 {
                    continue;
                }
                let inner = if rect.width > thickness * 2 && rect.height > thickness * 2 {
                    let inner_rect = RectI::new(
                        rect.x + thickness,
                        rect.y + thickness,
                        rect.width - thickness * 2,
                        rect.height - thickness * 2,
                    );
                    let inner_radius = radius.saturating_sub(thickness);
                    round_rect_coverage(x, y, inner_rect, inner_radius)
                } else {
                    0
                };
                let edge = outer.saturating_sub(inner);
                if edge > 0 {
                    self.blend(x, y, color, scale_alpha(alpha, edge));
                }
            }
        }
    }

    /// 竖直渐变填充（液态玻璃的高光层用它）。
    pub fn fill_vertical_gradient(
        &mut self,
        rect: RectI,
        top: [u8; 3],
        top_alpha: u8,
        bottom_alpha: u8,
        radius: usize,
    ) {
        if rect.is_empty() || rect.height == 0 {
            return;
        }
        let radius = radius.min(rect.width / 2).min(rect.height / 2);
        for y in rect.y..rect.bottom().min(self.height) {
            let t = (y - rect.y) as u32;
            let alpha = (top_alpha as u32 * (rect.height as u32 - t) / rect.height as u32
                + bottom_alpha as u32 * t / rect.height as u32) as u8;
            if alpha == 0 {
                continue;
            }
            for x in rect.x..rect.right().min(self.width) {
                let coverage = round_rect_coverage(x, y, rect, radius);
                if coverage > 0 {
                    self.blend(x, y, top, scale_alpha(alpha, coverage));
                }
            }
        }
    }

    /// 水平/垂直三遍盒式模糊，近似高斯模糊（sigma ≈ radius）。
    pub fn blur(&mut self, radius: usize) {
        if radius == 0 || self.width == 0 || self.height == 0 {
            return;
        }
        let passes = 3;
        let box_radius = (radius / 2).max(1);
        for _ in 0..passes {
            self.blur_horizontal(box_radius);
            self.blur_vertical(box_radius);
        }
        BLUR_PIXELS.fetch_add((self.width * self.height) as u64, Ordering::Relaxed);
    }

    fn blur_horizontal(&mut self, radius: usize) {
        let width = self.width;
        let height = self.height;
        let window = radius * 2 + 1;
        let reciprocal = reciprocal_for_average(window as u32);
        let mut row = alloc::vec![0u32; width];
        for y in 0..height {
            let base = y * width;
            row.copy_from_slice(&self.pixels[base..base + width]);
            let mut sums = [0u32; 3];
            for index in 0..=radius.min(width - 1) {
                let [r, g, b] = unpack(row[index]);
                sums[0] += r as u32;
                sums[1] += g as u32;
                sums[2] += b as u32;
            }
            for x in 0..width {
                let out = [
                    fast_average(sums[0], reciprocal),
                    fast_average(sums[1], reciprocal),
                    fast_average(sums[2], reciprocal),
                ];
                self.pixels[base + x] = pack(out);
                let add = x + radius + 1;
                if add < width {
                    let [r, g, b] = unpack(row[add]);
                    sums[0] += r as u32;
                    sums[1] += g as u32;
                    sums[2] += b as u32;
                }
                if x >= radius {
                    let [r, g, b] = unpack(row[x - radius]);
                    sums[0] -= r as u32;
                    sums[1] -= g as u32;
                    sums[2] -= b as u32;
                }
            }
        }
    }

    fn blur_vertical(&mut self, radius: usize) {
        let width = self.width;
        let height = self.height;
        let window = radius * 2 + 1;
        let reciprocal = reciprocal_for_average(window as u32);
        let mut column = alloc::vec![0u32; height];
        for x in 0..width {
            for (y, slot) in column.iter_mut().enumerate() {
                *slot = self.pixels[y * width + x];
            }
            let mut sums = [0u32; 3];
            for index in 0..=radius.min(height - 1) {
                let [r, g, b] = unpack(column[index]);
                sums[0] += r as u32;
                sums[1] += g as u32;
                sums[2] += b as u32;
            }
            for y in 0..height {
                let out = [
                    fast_average(sums[0], reciprocal),
                    fast_average(sums[1], reciprocal),
                    fast_average(sums[2], reciprocal),
                ];
                self.pixels[y * width + x] = pack(out);
                let add = y + radius + 1;
                if add < height {
                    let [r, g, b] = unpack(column[add]);
                    sums[0] += r as u32;
                    sums[1] += g as u32;
                    sums[2] += b as u32;
                }
                if y >= radius {
                    let [r, g, b] = unpack(column[y - radius]);
                    sums[0] -= r as u32;
                    sums[1] -= g as u32;
                    sums[2] -= b as u32;
                }
            }
        }
    }

    /// 盒式降采样，用于背景模糊和投影的低成本计算。
    pub fn downsample(&self, factor: usize) -> Surface {
        let mut small = Surface::new(1, 1);
        self.downsample_into(factor, &mut small);
        small
    }

    /// 把降采样结果写进既有缓冲区，避免每帧重复分配。
    pub fn downsample_into(&self, factor: usize, output: &mut Surface) {
        let factor = factor.max(1);
        let width = (self.width / factor).max(1);
        let height = (self.height / factor).max(1);
        output.resize(width, height);
        if factor == 4 && width * factor == self.width && height * factor == self.height {
            for y in 0..height {
                let source_top = y * factor * self.width;
                let output_row = y * width;
                for x in 0..width {
                    let mut sums = [0u32; 3];
                    for dy in 0..4 {
                        let row = source_top + dy * self.width + x * 4;
                        for dx in 0..4 {
                            let [r, g, b] = unpack(self.pixels[row + dx]);
                            sums[0] += r as u32;
                            sums[1] += g as u32;
                            sums[2] += b as u32;
                        }
                    }
                    output.pixels[output_row + x] = pack([
                        (sums[0] >> 4) as u8,
                        (sums[1] >> 4) as u8,
                        (sums[2] >> 4) as u8,
                    ]);
                }
            }
            return;
        }
        for y in 0..height {
            for x in 0..width {
                let mut sums = [0u32; 3];
                let mut count = 0u32;
                for dy in 0..factor {
                    let sy = y * factor + dy;
                    if sy >= self.height {
                        break;
                    }
                    let row = sy * self.width;
                    for dx in 0..factor {
                        let sx = x * factor + dx;
                        if sx >= self.width {
                            break;
                        }
                        let [r, g, b] = unpack(self.pixels[row + sx]);
                        sums[0] += r as u32;
                        sums[1] += g as u32;
                        sums[2] += b as u32;
                        count += 1;
                    }
                }
                let count = count.max(1);
                output.pixels[y * width + x] = pack([
                    (sums[0] / count) as u8,
                    (sums[1] / count) as u8,
                    (sums[2] / count) as u8,
                ]);
            }
        }
    }

    fn downsample_nearest_into(&self, factor: usize, output: &mut Surface) {
        let factor = factor.max(1);
        let width = (self.width / factor).max(1);
        let height = (self.height / factor).max(1);
        output.resize(width, height);
        if self.width == 0 || self.height == 0 {
            return;
        }
        for y in 0..height {
            let source_y = (y * factor + factor / 2).min(self.height - 1);
            let source_row = source_y * self.width;
            let output_row = y * width;
            for x in 0..width {
                let source_x = (x * factor + factor / 2).min(self.width - 1);
                output.pixels[output_row + x] = self.pixels[source_row + source_x];
            }
        }
    }

    /// 双线性采样（放大低分辨率图层时用）。
    pub fn sample_bilinear(&self, x: f32, y: f32) -> [u8; 3] {
        if self.width == 0 || self.height == 0 {
            return [0, 0, 0];
        }
        let max_x = (self.width - 1) as f32;
        let max_y = (self.height - 1) as f32;
        let x = x.max(0.0).min(max_x);
        let y = y.max(0.0).min(max_y);
        let x0 = x as usize;
        let y0 = y as usize;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let c00 = unpack(self.pixels[y0 * self.width + x0]);
        let c10 = unpack(self.pixels[y0 * self.width + x1]);
        let c01 = unpack(self.pixels[y1 * self.width + x0]);
        let c11 = unpack(self.pixels[y1 * self.width + x1]);
        let mut out = [0u8; 3];
        for channel in 0..3 {
            let top = c00[channel] as f32 * (1.0 - fx) + c10[channel] as f32 * fx;
            let bottom = c01[channel] as f32 * (1.0 - fx) + c11[channel] as f32 * fx;
            out[channel] = (top * (1.0 - fy) + bottom * fy) as u8;
        }
        out
    }
}

fn scale_alpha(alpha: u8, coverage: u8) -> u8 {
    ((alpha as u32 * coverage as u32) / 255) as u8
}

#[inline]
fn reciprocal_for_average(divisor: u32) -> u64 {
    ((1u64 << 24) + divisor as u64 - 1) / divisor as u64
}

#[inline]
fn fast_average(sum: u32, reciprocal: u64) -> u8 {
    ((sum as u64 * reciprocal) >> 24) as u8
}

fn circle_coverage(x: usize, y: usize, cx: usize, cy: usize, radius: usize) -> u8 {
    let cx = cx as f32;
    let cy = cy as f32;
    let radius = radius as f32;
    let mut inside = 0u32;
    for dy in [0.25f32, 0.75] {
        for dx in [0.25f32, 0.75] {
            let px = x as f32 + dx - cx;
            let py = y as f32 + dy - cy;
            if px * px + py * py <= radius * radius {
                inside += 1;
            }
        }
    }
    (inside * 64).min(255) as u8
}

/// 圆角矩形的像素覆盖率（0..=255）。
pub fn round_rect_coverage(x: usize, y: usize, rect: RectI, radius: usize) -> u8 {
    if !rect.contains(x, y) {
        return 0;
    }
    if radius == 0 {
        return 255;
    }
    let left = rect.x + radius;
    let right = rect.right().saturating_sub(radius);
    let top = rect.y + radius;
    let bottom = rect.bottom().saturating_sub(radius);
    // 在中间横带或中间竖带内：四条直边内，全覆盖。
    if x >= left && x < right || y >= top && y < bottom {
        return 255;
    }
    let cx = if x < left { left } else { right } as f32;
    let cy = if y < top { top } else { bottom } as f32;
    let radius_f = radius as f32;
    let mut inside = 0u32;
    for dy in [0.25f32, 0.75] {
        for dx in [0.25f32, 0.75] {
            let px = x as f32 + dx - cx;
            let py = y as f32 + dy - cy;
            if px * px + py * py <= radius_f * radius_f {
                inside += 1;
            }
        }
    }
    (inside * 64).min(255) as u8
}

// ============================================================================
// 背景模糊缓存：整帧先降采样，再模糊，供所有玻璃面板采样。
// ============================================================================

struct Backdrop {
    surface: Surface,
    factor: usize,
    frame_width: usize,
    frame_height: usize,
    blur: usize,
    wallpaper: Wallpaper,
}

static BACKDROP: Mutex<Option<Backdrop>> = Mutex::new(None);

/// 重建背景模糊图层。`blur` 为设计像素级模糊半径。
pub fn refresh_backdrop(frame: &Surface, blur: usize, wallpaper: Wallpaper) {
    if frame.width == 0 || frame.height == 0 {
        return;
    }
    let factor = 8usize;
    let effective = if blur > 0 {
        (blur.min(24) * 4 / factor).max(1)
    } else {
        0
    };
    let mut guard = BACKDROP.lock();
    if guard.as_ref().is_some_and(|backdrop| {
        backdrop.frame_width == frame.width
            && backdrop.frame_height == frame.height
            && backdrop.blur == blur
            && backdrop.wallpaper == wallpaper
    }) {
        return;
    }
    match guard.as_mut() {
        Some(backdrop) => {
            backdrop.frame_width = frame.width;
            backdrop.frame_height = frame.height;
            backdrop.blur = blur;
            backdrop.wallpaper = wallpaper;
            frame.downsample_nearest_into(factor, &mut backdrop.surface);
            if effective > 0 {
                backdrop.surface.blur(effective);
            }
        }
        None => {
            let mut surface = Surface::new(1, 1);
            frame.downsample_nearest_into(factor, &mut surface);
            if effective > 0 {
                surface.blur(effective);
            }
            *guard = Some(Backdrop {
                surface,
                factor,
                frame_width: frame.width,
                frame_height: frame.height,
                blur,
                wallpaper,
            });
        }
    }
}

fn sample_backdrop(backdrop: &Backdrop, x: usize, y: usize) -> [u8; 3] {
    let surface = &backdrop.surface;
    if surface.width == 0 || surface.height == 0 {
        return [0, 0, 0];
    }
    // 背景已经是 1/8 降采样 + 模糊过的图，再对它做双线性插值没有可见收益，
    // 只带来 4 次取样 + 6 次整数除法/乘法的开销；直接最近邻取一个像素。
    let factor = backdrop.factor.max(1);
    let sx = (x / factor).min(surface.width - 1);
    let sy = (y / factor).min(surface.height - 1);
    unpack(surface.pixels[sy * surface.width + sx])
}

/// 从背景模糊图层取色；没有缓存时退回原始颜色。
pub fn backdrop_at(frame: &Surface, x: usize, y: usize) -> [u8; 3] {
    let guard = BACKDROP.lock();
    match guard.as_ref() {
        Some(backdrop) if backdrop.surface.width > 0 => sample_backdrop(backdrop, x, y),
        _ => frame.get(x, y),
    }
}

// ============================================================================
// 图层合成
// ============================================================================

#[derive(Clone, Copy)]
pub struct LayerStyle {
    pub radius: usize,
    pub opacity: u8,
    pub tint: [u8; 3],
    pub tint_alpha: u8,
    /// 背景模糊半径（0 表示不模糊）。
    pub blur: usize,
    /// 投影强度 0..=100。
    pub shadow: u8,
    pub shadow_offset: isize,
    /// 1px 高光边框强度 0..=255。
    pub border: u8,
    /// 液态玻璃高光强度 0..=255。
    pub sheen: u8,
}

impl Default for LayerStyle {
    fn default() -> Self {
        Self {
            radius: 12,
            opacity: 255,
            tint: [24, 30, 48],
            tint_alpha: 180,
            blur: 8,
            shadow: 40,
            shadow_offset: 8,
            border: 20,
            sheen: 40,
        }
    }
}

static SHADOW_TICKS: AtomicU64 = AtomicU64::new(0);
static PIXEL_TICKS: AtomicU64 = AtomicU64::new(0);

/// 开始统计本帧里玻璃图层合成的耗时拆分。
pub fn begin_layer_stats() {
    SHADOW_TICKS.store(0, Ordering::Relaxed);
    PIXEL_TICKS.store(0, Ordering::Relaxed);
}

/// 读取并清零本帧图层合成的耗时（毫秒）：(投影, 逐像素合成)。
pub fn take_layer_stats_ms() -> (u32, u32) {
    let shadow = SHADOW_TICKS.swap(0, Ordering::Relaxed).saturating_mul(10);
    let pixels = PIXEL_TICKS.swap(0, Ordering::Relaxed).saturating_mul(10);
    (
        shadow.min(u64::from(u32::MAX)) as u32,
        pixels.min(u64::from(u32::MAX)) as u32,
    )
}

/// 把一块圆角玻璃图层合成到 `frame` 上，返回覆盖的像素数。
pub fn compose_layer(frame: &mut Surface, rect: RectI, style: &LayerStyle) -> usize {
    let rect = rect.intersect(RectI::new(0, 0, frame.width, frame.height));
    if rect.is_empty() {
        return 0;
    }
    LAYERS_COMPOSED.fetch_add(1, Ordering::Relaxed);

    let layer_start = crate::interrupts::ticks();
    if style.shadow > 0 && !materials_flat() {
        draw_shadow(frame, rect, style);
    }
    let shadow_done = crate::interrupts::ticks();
    SHADOW_TICKS.fetch_add(shadow_done.saturating_sub(layer_start), Ordering::Relaxed);

    let radius = style
        .radius
        .min(rect.width / 2)
        .min(rect.height / 2);
    // 大图层改走缩略图合成：贵的那几步（背景取样、tint、高光、透明度、描边）
    // 先在 1/2 分辨率上算完，再最近邻放大贴回。思路同 MIUI 12.5 的模糊缩略图：
    // 真正花时间的合成只在小图上做，全分辨率只负责拷贝。
    if materials_flat() && (style.blur > 0 || rect.area() >= 20_000) {
        return compose_layer_flat(frame, rect, style, radius);
    }
    if rect.area() >= THUMB_MIN_AREA && style.blur > 0 {
        return compose_layer_thumb(frame, rect, style, radius);
    }
    let backdrop_cache = BACKDROP.lock();
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            let coverage = round_rect_coverage(x, y, rect, radius);
            if coverage == 0 {
                continue;
            }
            let backdrop = if style.blur > 0 {
                match backdrop_cache.as_ref() {
                    Some(backdrop) if backdrop.surface.width > 0 => {
                        sample_backdrop(backdrop, x, y)
                    }
                    _ => frame.get(x, y),
                }
            } else {
                frame.get(x, y)
            };
            let mut color = blend_over(backdrop, style.tint, style.tint_alpha);
            if style.sheen > 0 {
                // 上部高光：越靠上越亮，模拟液态玻璃的折射边缘。
                let depth = y.saturating_sub(rect.y);
                if depth * 2 < rect.height {
                    let fade = 255 - (depth * 255 / (rect.height / 2).max(1)) as u32;
                    let alpha = (style.sheen as u32 * fade / 255) as u8;
                    color = blend_over(color, [255, 255, 255], scale_alpha(alpha, coverage) / 2);
                }
            }
            let alpha = scale_alpha(style.opacity, coverage);
            frame.blend(x, y, color, alpha);
            if style.border > 0 && coverage < 255 {
                frame.blend(x, y, [255, 255, 255], scale_alpha(style.border, coverage));
            }
        }
    }
    let pixels_done = crate::interrupts::ticks();
    PIXELS_BLENDED.fetch_add(rect.area() as u64, Ordering::Relaxed);
    rect.area()
}

/// 实色快速路径：大图层用行填充（memcpy 级），小的半透明层保留 alpha 混合。
fn compose_layer_flat(
    frame: &mut Surface,
    rect: RectI,
    style: &LayerStyle,
    radius: usize,
) -> usize {
    FLAT_LAYERS.fetch_add(1, Ordering::Relaxed);
    if rect.area() >= 20_000 {
        // 取一次背景色定调，整层用实色填：没有模糊、没有逐像素混合。
        // tint 自身很淡时按 170/255 强行提上去，否则实色面板会退化成壁纸色、文字失去对比。
        // 大面积层只取一次背景色，再按本层真实的 alpha 把 tint 混上去。
        // 以前用 opacity.max(200) 当作混合力度，等于把「背景色」铺满整层：不透明面板
        // 也变成壁纸色，任务管理器/文件管理器整片空白就是这么来的。
        let center = backdrop_at(frame, rect.x + rect.width / 2, rect.y + rect.height / 2);
        let alpha = if style.blur > 0 {
            style.tint_alpha as u32
        } else {
            style.opacity as u32
        };
        let mix = |base: u8, tint: u8| -> u8 {
            ((base as u32 * (255 - alpha) + tint as u32 * alpha) / 255) as u8
        };
        let color = [
            mix(center[0], style.tint[0]),
            mix(center[1], style.tint[1]),
            mix(center[2], style.tint[2]),
        ];
        let value = pack(color);
        if already_filled(rect, value) {
            SKIPPED_LAYERS.fetch_add(1, Ordering::Relaxed);
            return rect.area();
        }
        let middle = rect.x + rect.width / 2;
        for y in rect.y..rect.bottom() {
            if round_rect_coverage(middle, y, rect, radius) == 255 {
                let row = y * frame.width;
                let start = row + rect.x;
                let end = row + rect.right();
                frame.pixels[start..end].fill(value);
            } else {
                for x in rect.x..rect.right() {
                    let coverage = round_rect_coverage(x, y, rect, radius);
                    if coverage > 0 {
                        frame.blend(x, y, color, coverage);
                    }
                }
            }
        }
    } else {
        // 半透明小层：保留 alpha 混合，但不做背景模糊与高光。
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let coverage = round_rect_coverage(x, y, rect, radius);
                if coverage == 0 {
                    continue;
                }
                let color = blend_over(frame.get(x, y), style.tint, style.tint_alpha);
                frame.blend(x, y, color, scale_alpha(style.opacity, coverage));
            }
        }
    }
    PIXELS_BLENDED.fetch_add(rect.area() as u64, Ordering::Relaxed);
    rect.area()
}

/// 小于这个面积就不值得走缩略图（边缘像素的量化误差会看得见）。
const THUMB_MIN_AREA: usize = 40_000;

/// 缩略图合成的缩放倍数：2 表示 1/4 像素量，边缘台阶也只有 2 px。
const THUMB_FACTOR: usize = 2;

fn compose_layer_thumb(
    frame: &mut Surface,
    rect: RectI,
    style: &LayerStyle,
    radius: usize,
) -> usize {
    THUMB_LAYERS.fetch_add(1, Ordering::Relaxed);
    let thumb_w = ((rect.width + THUMB_FACTOR - 1) / THUMB_FACTOR).max(1);
    let thumb_h = ((rect.height + THUMB_FACTOR - 1) / THUMB_FACTOR).max(1);
    let mut thumb = Surface::new(thumb_w, thumb_h);
    let mut thumb_alpha = Surface::new(thumb_w, thumb_h);
    let last_x = rect.right() - 1;
    let last_y = rect.bottom() - 1;
    let backdrop_cache = BACKDROP.lock();
    for ty in 0..thumb_h {
        let fy = (rect.y + ty * THUMB_FACTOR + THUMB_FACTOR / 2).min(last_y);
        for tx in 0..thumb_w {
            let fx = (rect.x + tx * THUMB_FACTOR + THUMB_FACTOR / 2).min(last_x);
            let coverage = round_rect_coverage(fx, fy, rect, radius);
            let backdrop = if style.blur > 0 {
                match backdrop_cache.as_ref() {
                    Some(backdrop) if backdrop.surface.width > 0 => {
                        sample_backdrop(backdrop, fx, fy)
                    }
                    _ => frame.get(fx, fy),
                }
            } else {
                frame.get(fx, fy)
            };
            let mut color = blend_over(backdrop, style.tint, style.tint_alpha);
            if style.sheen > 0 {
                let depth = fy.saturating_sub(rect.y);
                if depth * 2 < rect.height {
                    let fade = 255 - (depth * 255 / (rect.height / 2).max(1)) as u32;
                    let alpha = (style.sheen as u32 * fade / 255) as u8;
                    color = blend_over(color, [255, 255, 255], scale_alpha(alpha, coverage) / 2);
                }
            }
            let alpha = scale_alpha(style.opacity, coverage);
            thumb.set(tx, ty, color);
            thumb_alpha.set(tx, ty, [alpha, alpha, alpha]);
        }
    }
    drop(backdrop_cache);
    // 缩略图只负责「算出玻璃颜色」，真正的混合仍在全分辨率上做：
    // 这样 1/2 采样只作用在色彩上，透明度语义和逐像素路径完全一致。
    for y in 0..rect.height {
        let ty = (y / THUMB_FACTOR).min(thumb_h - 1);
        let row = rect.y + y;
        for x in 0..rect.width {
            let tx = (x / THUMB_FACTOR).min(thumb_w - 1);
            let color = thumb.get(tx, ty);
            let alpha = thumb_alpha.get(tx, ty)[0];
            if alpha == 0 {
                continue;
            }
            frame.blend(rect.x + x, row, color, alpha);
            if style.border > 0 {
                let coverage = round_rect_coverage(rect.x + x, row, rect, radius);
                if coverage < 255 {
                    frame.blend(rect.x + x, row, [255, 255, 255], scale_alpha(style.border, coverage));
                }
            }
        }
    }
    PIXELS_BLENDED.fetch_add(rect.area() as u64, Ordering::Relaxed);
    rect.area()
}

/// Skia 构建期烘好的投影 9-patch：圆角矩形 + 高斯模糊的 alpha 贴图。
/// 运行期只需查表 + 混合，不再每次现算遮罩再做模糊。
const SHADOW_TILE_RAW: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/skia/shadow9.raw"));

fn shadow_tile() -> (usize, usize, &'static [u8]) {
    if SHADOW_TILE_RAW.len() < 12 {
        return (0, 0, &[]);
    }
    let tile = u16::from_le_bytes([SHADOW_TILE_RAW[8], SHADOW_TILE_RAW[9]]) as usize;
    let corner = u16::from_le_bytes([SHADOW_TILE_RAW[10], SHADOW_TILE_RAW[11]]) as usize;
    let data = &SHADOW_TILE_RAW[12..];
    if tile == 0 || corner == 0 || data.len() < tile * tile {
        return (0, 0, &[]);
    }
    (tile, corner, &data[..tile * tile])
}

fn nine_patch_index(position: usize, total: usize, corner: usize, tile: usize) -> usize {
    let index = if position < corner {
        position
    } else if position + corner >= total {
        tile.saturating_sub(total.saturating_sub(position))
    } else {
        corner
    };
    index.min(tile - 1)
}

/// 累计的合成统计：(图层调用次数, 累计合成像素)。
pub fn layer_totals() -> (u64, u64) {
    (
        LAYERS_COMPOSED.load(Ordering::Relaxed),
        PIXELS_BLENDED.load(Ordering::Relaxed),
    )
}

/// 投影：查预先烘好的模糊 9-patch，再按不透明度叠加。
fn draw_shadow(frame: &mut Surface, rect: RectI, style: &LayerStyle) {
    let (tile, corner, data) = shadow_tile();
    if tile == 0 {
        return;
    }
    let blur = (style.blur.max(4) / 2).clamp(2, 18);
    let spread = blur * 2 + 2;
    let mask_rect = RectI::new(rect.x, rect.y, rect.width, rect.height).inflate(spread);
    let factor = 4usize;
    let width = (mask_rect.width / factor).max(1);
    let height = (mask_rect.height / factor).max(1);
    let strength = (style.shadow as u32 * 90 / 100) as u8;
    let offset = style.shadow_offset as isize / factor as isize;
    for y in 0..height {
        let sy = nine_patch_index(y * factor, mask_rect.height, corner, tile);
        for x in 0..width {
            let sx = nine_patch_index(x * factor, mask_rect.width, corner, tile);
            let coverage = data[sy * tile + sx];
            if coverage == 0 {
                continue;
            }
            let target_x = mask_rect.x + x * factor;
            let target_y = (mask_rect.y as isize + (y * factor) as isize + offset)
                .max(0) as usize;
            if target_x >= frame.width || target_y >= frame.height {
                continue;
            }
            let alpha = scale_alpha(strength, coverage);
            frame.blend(target_x, target_y, [4, 6, 16], alpha);
        }
    }
}

static PRESENT_CALLS: AtomicU64 = AtomicU64::new(0);
static PRESENT_PIXELS: AtomicU64 = AtomicU64::new(0);
static FULL_FRAME_PIXELS: AtomicU64 = AtomicU64::new(0);

/// 提交统计：(提交次数, 累计提交像素, 最近一次整帧像素数)。
pub fn present_stats() -> (u64, u64, u64) {
    (
        PRESENT_CALLS.load(Ordering::Relaxed),
        PRESENT_PIXELS.load(Ordering::Relaxed),
        FULL_FRAME_PIXELS.load(Ordering::Relaxed),
    )
}

/// 把整帧提交到真实帧缓冲，负责像素格式转换。
pub fn present(surface: &Surface, pixels: &mut [u8], info: FrameBufferInfo) {
    present_region(surface, pixels, info, 0, 0, surface.width, surface.height);
}

pub fn present_region(
    surface: &Surface,
    pixels: &mut [u8],
    info: FrameBufferInfo,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) {
    let bytes = info.bytes_per_pixel;
    if bytes == 0 || surface.width == 0 || surface.height == 0 {
        return;
    }
    let left = x.min(info.width).min(surface.width);
    let top = y.min(info.height).min(surface.height);
    let right = x.saturating_add(width).min(info.width).min(surface.width);
    let bottom = y.saturating_add(height).min(info.height).min(surface.height);
    PRESENT_CALLS.fetch_add(1, Ordering::Relaxed);
    PRESENT_PIXELS.fetch_add(
        right.saturating_sub(left).saturating_mul(bottom.saturating_sub(top)) as u64,
        Ordering::Relaxed,
    );
    FULL_FRAME_PIXELS.store((info.width * info.height) as u64, Ordering::Relaxed);
    if bytes == 4 && matches!(info.pixel_format, PixelFormat::Bgr) {
        for row_y in top..bottom {
            let source_row = row_y * surface.width;
            let target_start = (row_y * info.stride + left) * bytes;
            let visible_pixels = pixels.len().saturating_sub(target_start) / bytes;
            let row_width = (right - left).min(visible_pixels);
            for offset in 0..row_width {
                let color = surface.pixels[source_row + left + offset];
                let target = target_start + offset * bytes;
                pixels[target] = color as u8;
                pixels[target + 1] = (color >> 8) as u8;
                pixels[target + 2] = (color >> 16) as u8;
            }
        }
        return;
    }
    for row_y in top..bottom {
        let row = row_y * surface.width;
        let target_row = row_y * info.stride;
        for column_x in left..right {
            let color = unpack(surface.pixels[row + column_x]);
            let start = (target_row + column_x) * bytes;
            let Some(pixel) = pixels.get_mut(start..start + bytes) else {
                continue;
            };
            match info.pixel_format {
                PixelFormat::Rgb => {
                    pixel[0] = color[0];
                    pixel[1] = color[1];
                    pixel[2] = color[2];
                }
                PixelFormat::Bgr => {
                    pixel[0] = color[2];
                    pixel[1] = color[1];
                    pixel[2] = color[0];
                }
                PixelFormat::U8 => {
                    pixel[0] = ((color[0] as u16 + color[1] as u16 + color[2] as u16) / 3) as u8
                }
                PixelFormat::Unknown {
                    red_position,
                    green_position,
                    blue_position,
                } if bytes >= 4 => {
                    let packed = ((color[0] as u32) << red_position)
                        | ((color[1] as u32) << green_position)
                        | ((color[2] as u32) << blue_position);
                    pixel[..4].copy_from_slice(&packed.to_le_bytes());
                }
                _ => {
                    pixel[0] = color[2];
                    pixel[1] = color[1];
                    pixel[2] = color[0];
                }
            }
        }
    }
}

pub fn stats() -> (u64, u64, u64) {
    (
        LAYERS_COMPOSED.load(Ordering::Relaxed),
        PIXELS_BLENDED.load(Ordering::Relaxed),
        BLUR_PIXELS.load(Ordering::Relaxed),
    )
}


/// 单个像素写入真实帧缓冲（光标等叠加元素使用）。
pub fn put_pixel(pixels: &mut [u8], info: FrameBufferInfo, x: usize, y: usize, color: [u8; 3]) {
    if x >= info.width || y >= info.height {
        return;
    }
    let bytes = info.bytes_per_pixel;
    if bytes == 0 {
        return;
    }
    let start = (y * info.stride + x) * bytes;
    let Some(pixel) = pixels.get_mut(start..start + bytes) else {
        return;
    };
    match info.pixel_format {
        PixelFormat::Rgb => {
            pixel[0] = color[0];
            pixel[1] = color[1];
            pixel[2] = color[2];
        }
        PixelFormat::Bgr => {
            pixel[0] = color[2];
            pixel[1] = color[1];
            pixel[2] = color[0];
        }
        PixelFormat::U8 => {
            pixel[0] = ((color[0] as u16 + color[1] as u16 + color[2] as u16) / 3) as u8
        }
        PixelFormat::Unknown {
            red_position,
            green_position,
            blue_position,
        } if bytes >= 4 => {
            let packed = ((color[0] as u32) << red_position)
                | ((color[1] as u32) << green_position)
                | ((color[2] as u32) << blue_position);
            pixel[..4].copy_from_slice(&packed.to_le_bytes());
        }
        _ => {
            pixel[0] = color[2];
            pixel[1] = color[1];
            pixel[2] = color[0];
        }
    }
}

static FRAME_SURFACE: Mutex<Option<Surface>> = Mutex::new(None);

/// 诊断用：读取离屏帧图层上一个像素，不改尺寸、不触发重分配。
///
/// 用来区分两类缺陷：图层里还是脏的（没重画），和图层干净但没贴上屏幕（present 丢了）。
pub fn frame_pixel(x: usize, y: usize) -> Option<[u8; 3]> {
    let guard = FRAME_SURFACE.lock();
    guard.as_ref().map(|surface| surface.get(x, y))
}

/// 取（必要时重新分配）整帧离屏图层。
pub fn frame_surface(
    width: usize,
    height: usize,
) -> crate::sync::MutexGuard<'static, Option<Surface>> {
    let mut guard = FRAME_SURFACE.lock();
    match guard.as_mut() {
        Some(surface) => surface.resize(width, height),
        None => *guard = Some(Surface::new(width, height)),
    }
    guard
}
