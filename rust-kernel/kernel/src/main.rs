#![no_std]
#![no_main]
#![feature(alloc_error_handler)]
#![feature(abi_x86_interrupt)]
use alloc::sync::Arc;
use alloc::vec::Vec;
extern crate alloc;

use bootloader_api::{
    entry_point,
    info::{FrameBuffer, FrameBufferInfo, PixelFormat},
    BootInfo, BootloaderConfig,
};
use core::alloc::{GlobalAlloc, Layout};
use core::mem::MaybeUninit;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use linked_list_allocator::LockedHeap;

mod interrupts;
mod ahci;
mod xhci;
mod uhci;
mod ehci;
mod ps2;
mod fat32;
mod installer;
mod usb_msc;
mod ext4;
mod network;
mod serial;
mod storage;
mod ui;
mod filesapp;
mod widgets;
mod gfx;
mod animation;
mod framesched;
mod display;
mod style;
mod tokens;
mod wm;
mod fonts;
mod browser;
mod bootflow;
mod installui;
mod console;
mod asmx;
mod kmacros;
mod userland;
mod cxxldr;
mod proc;
mod vm;
mod mmap;
mod dylib;
mod sync;
mod threads;

use crate::arch::io_delay;
use crate::vfs::VFS;
pub mod arch;
pub mod paging;
pub mod task;
pub mod vfs;

// ============================================================================
// 资源与常量定义
// ============================================================================
const FONT_ATLAS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/misans-body-atlas.bin"));
const FONT_CELL_SIZE: usize = 24;
const HEADING_FONT_ATLAS: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/misans-heading-atlas.bin"));
const HEADING_FONT_CELL_SIZE: usize = 34;
const TITLE_FONT_ATLAS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/misans-title-atlas.bin"));
const TITLE_FONT_CELL_SIZE: usize = 56;
const FONT_HEADER_SIZE: usize = 16;
const FONT_RECORD_SIZE: usize = 12 + FONT_CELL_SIZE * FONT_CELL_SIZE;
const HEADING_FONT_RECORD_SIZE: usize = 12 + HEADING_FONT_CELL_SIZE * HEADING_FONT_CELL_SIZE;
const TITLE_FONT_RECORD_SIZE: usize = 12 + TITLE_FONT_CELL_SIZE * TITLE_FONT_CELL_SIZE;
/// 切换到 TTF 系统字体后，正文/小标题/大标题的基准像素字号。
const BODY_FONT_PX: usize = 17;
const HEADING_FONT_PX: usize = 24;
const TITLE_FONT_PX: usize = 40;
const DESIGN_WIDTH: usize = 1440;
const DESIGN_HEIGHT: usize = 900;
const WALLPAPER_WIDTH: usize = 1280;
const WALLPAPER_HEIGHT: usize = 720;
const CURSOR_WIDTH: usize = 12;
const CURSOR_HEIGHT: usize = 12;
/// 鼠标灵敏度：HID 位移计数 → 屏幕像素的倍数。1 = 原生 1:1 映射（正常手感）。
const MOUSE_SENSITIVITY: isize = 1;
const BLUE_WALLPAPER: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/rust-wallpaper/blue_1280x720.rgb"));
const CREAM_WALLPAPER: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/rust-wallpaper/cream_1280x720.rgb"));

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wallpaper {
    Blue,
    Cream,
    /// 用户从 FAT16 数据盘 /WALL.BMP 载入的自定义壁纸。
    Custom,
}

/// 自定义壁纸解码缓冲：1280×720 24 位 RGB，与内置壁纸同尺寸，
/// 因此绘制、取色、模糊链路完全复用。仅在加载壁纸时写入，绘制期只读。
struct CustomWall {
    data: core::cell::UnsafeCell<[u8; WALLPAPER_WIDTH * WALLPAPER_HEIGHT * 3]>,
    ready: AtomicBool,
}
unsafe impl Sync for CustomWall {}
static CUSTOM_WALL: CustomWall = CustomWall {
    data: core::cell::UnsafeCell::new([0; WALLPAPER_WIDTH * WALLPAPER_HEIGHT * 3]),
    ready: AtomicBool::new(false),
};

/// WALL.BMP 源文件缓冲（静态 BSS，不走堆）：read_file 要求缓冲不小于文件，
/// 而内核堆无法一次分配数 MiB，故用静态区承载原始 BMP。上限 4 MiB。
struct WallSource {
    data: core::cell::UnsafeCell<[u8; 4 * 1024 * 1024]>,
}
unsafe impl Sync for WallSource {}
static WALL_SOURCE: WallSource = WallSource {
    data: core::cell::UnsafeCell::new([0; 4 * 1024 * 1024]),
};

impl Wallpaper {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Blue => BLUE_WALLPAPER,
            Self::Cream => CREAM_WALLPAPER,
            Self::Custom => unsafe { &*CUSTOM_WALL.data.get() },
        }
    }
}

/// 从 FAT16 数据盘读取 /WALL.BMP（24/32 位未压缩 BMP），等比缩放居中后
/// 解码进 1280×720 RGB 缓冲。失败时返回错误，调用方保持原壁纸不变。
fn load_custom_wallpaper() -> Result<(), &'static str> {
    // read_file 要求缓冲不小于文件本身，直接用静态 BSS 缓冲一次性读入，
    // 避免内核堆无法一次分配数 MiB 的问题。
    let file = unsafe { &mut *WALL_SOURCE.data.get() };
    let len = match storage::read_file("/WALL.BMP", file) {
        Ok(Some(n)) => n,
        Ok(None) => return Err("WALL.BMP not found on data disk"),
        Err(e) => return Err(e),
    };
    let data = &file[..len];
    if data.len() < 54 || &data[0..2] != b"BM" {
        return Err("not a BMP file");
    }
    let pixel_offset = u32::from_le_bytes([data[10], data[11], data[12], data[13]]) as usize;
    let width = i32::from_le_bytes([data[18], data[19], data[20], data[21]]);
    let height = i32::from_le_bytes([data[22], data[23], data[24], data[25]]);
    let bpp = u16::from_le_bytes([data[28], data[29]]);
    let compression = u32::from_le_bytes([data[30], data[31], data[32], data[33]]);
    if width <= 0 || height == 0 {
        return Err("bad BMP dimensions");
    }
    if (bpp != 24 && bpp != 32) || compression != 0 {
        return Err("need 24/32-bit uncompressed BMP");
    }
    let w = width as usize;
    let h = height.unsigned_abs() as usize;
    let top_down = height < 0;
    let bpp_bytes = (bpp / 8) as usize;
    let stride = (w * bpp_bytes + 3) & !3;
    let needed = pixel_offset
        .checked_add(stride.checked_mul(h).ok_or("BMP too large")?)
        .ok_or("BMP too large")?;
    if needed > data.len() {
        return Err("truncated BMP data");
    }
    // cover-fit：等比放大到铺满 1280×720，再居中裁切，不拉伸、不只看左上角。
    let scale_x = (WALLPAPER_WIDTH * 1024) / w;
    let scale_y = (WALLPAPER_HEIGHT * 1024) / h;
    let scale = scale_x.max(scale_y).max(1);
    let scaled_w = (w * scale) / 1024;
    let scaled_h = (h * scale) / 1024;
    let offset_x = scaled_w.saturating_sub(WALLPAPER_WIDTH) / 2;
    let offset_y = scaled_h.saturating_sub(WALLPAPER_HEIGHT) / 2;
    let dst = unsafe { &mut *CUSTOM_WALL.data.get() };
    for y in 0..WALLPAPER_HEIGHT {
        let sy = ((y + offset_y) * 1024) / scale;
        for x in 0..WALLPAPER_WIDTH {
            let sx = ((x + offset_x) * 1024) / scale;
            let out = (y * WALLPAPER_WIDTH + x) * 3;
            if sx >= w || sy >= h {
                dst[out] = 16;
                dst[out + 1] = 20;
                dst[out + 2] = 34;
                continue;
            }
            let src_x = sx.min(w - 1);
            let src_y = if top_down { sy } else { h - 1 - sy };
            let p = pixel_offset + src_y * stride + src_x * bpp_bytes;
            dst[out] = data[p + 2];
            dst[out + 1] = data[p + 1];
            dst[out + 2] = data[p];
        }
    }
    CUSTOM_WALL.ready.store(true, Ordering::Release);
    Ok(())
}

/// 在设置页展示壁纸加载结果，便于用户判断 WALL.BMP 是否成功载入。
pub(crate) fn set_wall_status(state: &mut DesktopState, message: &[u8]) {
    let len = message.len().min(state.wall_status.len());
    state.wall_status[..len].copy_from_slice(&message[..len]);
    state.wall_status_length = len;
}

/// 应用壁纸：Custom 先解码 WALL.BMP，成功后才切换并更新莫奈主题色。
pub(crate) fn apply_wallpaper(
    state: &mut DesktopState,
    wallpaper: Wallpaper,
) -> Result<(), &'static str> {
    if wallpaper == Wallpaper::Custom {
        load_custom_wallpaper()?;
    }
    state.wallpaper = wallpaper;
    state.accent = accent_from_wallpaper(wallpaper);
    Ok(())
}

fn accent_from_wallpaper(wallpaper: Wallpaper) -> [u8; 3] {
    let bytes = wallpaper.bytes();
    // 莫奈取色：按色相直方图投票取壁纸主体色相，比直接求平均更稳，
    // 不会被大片天空/背景稀释；饱和度加权让鲜艳的主体色更有话语权。
    let mut bins = [0u64; 24];
    let mut index = 0usize;
    while index + 2 < bytes.len() {
        let r = u64::from(bytes[index]);
        let g = u64::from(bytes[index + 1]);
        let b = u64::from(bytes[index + 2]);
        let maximum = r.max(g).max(b);
        let minimum = r.min(g).min(b);
        if maximum - minimum > 16 && maximum > 40 {
            let (hue, sat, _) = rgb_to_hsl(
                r as f32 / 255.0,
                g as f32 / 255.0,
                b as f32 / 255.0,
            );
            let bin = ((hue * 24.0) as usize).min(23);
            bins[bin] += 1 + (sat * 255.0) as u64;
        }
        index += 3 * 24;
    }
    let mut best = 0usize;
    for i in 1..24 {
        if bins[i] > bins[best] {
            best = i;
        }
    }
    if bins[best] == 0 {
        return hsl_to_rgb(0.58, 0.42, 0.54); // 无彩色壁纸：柔和莫奈蓝兜底
    }
    let hue = (best as f32 + 0.5) / 24.0;
    // 莫奈风格主色：中低饱和 + 中等明度，柔和而不刺眼。
    // 其余协调色（soft/strong/hover/on_accent/focus_ring）由 tokens.rs 统一派生。
    hsl_to_rgb(hue, 0.42, 0.54)
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let maximum = r.max(g).max(b);
    let minimum = r.min(g).min(b);
    let lightness = (maximum + minimum) / 2.0;
    if maximum == minimum {
        return (0.0, 0.0, lightness);
    }
    let delta = maximum - minimum;
    let saturation = if lightness > 0.5 {
        delta / (2.0 - maximum - minimum)
    } else {
        delta / (maximum + minimum)
    };
    let hue = if maximum == r {
        ((g - b) / delta + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if maximum == g {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    (hue, saturation, lightness)
}

fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> [u8; 3] {
    let hue = hue % 1.0;
    let hue = if hue < 0.0 { hue + 1.0 } else { hue };
    let q = if lightness < 0.5 {
        lightness * (1.0 + saturation)
    } else {
        lightness + saturation - lightness * saturation
    };
    let p = 2.0 * lightness - q;
    let channel = |offset: f32| {
        let value = hue + offset;
        let value = if value < 0.0 {
            value + 1.0
        } else if value > 1.0 {
            value - 1.0
        } else {
            value
        };
        let channel = if value < 1.0 / 6.0 {
            p + (q - p) * 6.0 * value
        } else if value < 0.5 {
            q
        } else if value < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - value) * 6.0
        } else {
            p
        };
        (channel.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    };
    [channel(1.0 / 3.0), channel(0.0), channel(-1.0 / 3.0)]
}

static USABLE_MEMORY_MIB: AtomicU64 = AtomicU64::new(0);
const HEAP_SIZE: usize = 32 * 1024 * 1024;
/// 堆区大小对外暴露：`membudget` 命令要报真实数字，不能再抄一份常量。
pub const KERNEL_HEAP_SIZE: usize = HEAP_SIZE;
#[repr(align(4096))]
struct KernelHeap([MaybeUninit<u8>; HEAP_SIZE]);
static mut HEAP_SPACE: KernelHeap = KernelHeap([MaybeUninit::uninit(); HEAP_SIZE]);

#[global_allocator]
static KERNEL_ALLOCATOR: KernelAllocator = KernelAllocator(LockedHeap::empty());

struct KernelAllocator(LockedHeap);

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _preemption = threads::PreemptionGuard::new();
        GlobalAlloc::alloc(&self.0, layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let _preemption = threads::PreemptionGuard::new();
        GlobalAlloc::dealloc(&self.0, pointer, layout);
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _preemption = threads::PreemptionGuard::new();
        GlobalAlloc::realloc(&self.0, pointer, layout, new_size)
    }
}

impl KernelAllocator {
    unsafe fn init(&self, heap_start: *mut u8, heap_size: usize) {
        let _preemption = threads::PreemptionGuard::new();
        self.0.lock().init(heap_start, heap_size);
    }
}

const BLUR_CACHE_WIDTH: usize = 320;
const BLUR_CACHE_HEIGHT: usize = 200;
static BLUR_CACHE: [AtomicU32; BLUR_CACHE_WIDTH * BLUR_CACHE_HEIGHT] =
    [const { AtomicU32::new(0) }; BLUR_CACHE_WIDTH * BLUR_CACHE_HEIGHT];
static BLUR_CACHE_KEY: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum DesktopView {
    Login,
    Home,
    QuickSettings,
    Files,
    Notes,
    Settings,
    Browser,
    Writer,
    Calculator,
    Calendar,
    Terminal,
    Tasks,
    Utilities,
}

#[derive(Clone, Copy)]
struct Rtc {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    weekday: u8,
}

impl Rtc {
    const fn empty() -> Self {
        Self { year: 2026, month: 1, day: 1, hour: 0, minute: 0, second: 0, weekday: 1 }
    }
}

struct DesktopState {
    view: DesktopView,
    wifi_enabled: bool,
    bluetooth_enabled: bool,
    focus_mode: bool,
    volume: u8,
    brightness: u8,
    dark_theme: bool,
    note: [u8; 1024],
    note_length: usize,
    note_editing: bool,
    document: [u8; 4096],
    document_length: usize,
    document_editing: bool,
    browser_url: [u8; 96],
    browser_url_length: usize,
    browser_editing: bool,
    browser_content: [u8; 1024],
    browser_content_length: usize,
    browser_status: [u8; 80],
    browser_status_length: usize,
    files: [storage::FileInfo; 12],
    file_count: usize,
    file_selected: usize,
    /// 任务管理器选中的行（usize::MAX = 未选）。
    task_selected: usize,
    file_status: [u8; 64],
    file_status_length: usize,
    wall_status: [u8; 64],
    wall_status_length: usize,
    /// 文件管理器当前目录（相对 FAT16 根目录，空表示根）。
    dir_path: [u8; 96],
    dir_length: usize,
    calculator_display: [u8; 32],
    calculator_length: usize,
    calculator_total: i64,
    calculator_operator: u8,
    calculator_replace: bool,
    calculator_error: bool,
    calendar_day: u8,
    wallpaper: Wallpaper,
    accent: [u8; 3],
    calendar_events: [[u8; 48]; 16],
    calendar_event_days: [u8; 16],
    calendar_event_count: usize,
    calendar_event_selected: usize,
    clock: Rtc,
    terminal_lines: [[u8; 80]; 12],
    terminal_lengths: [usize; 12],
    terminal_count: usize,
    terminal_input: [u8; 128],
    terminal_input_length: usize,
    launcher_open: bool,
    launcher_selected: usize,
    launcher_query: [u8; 24],
    launcher_query_len: usize,
    /// 设置页滑块的预览值：拖动只改这里，按「应用」才写回 style。
    pending_param: [i32; 5],
    pending_valid: [bool; 5],
    /// 正被拖动的滑块下标（-1 = 没有）。
    slider_drag: i8,
    menu_open: u8,
    drag_active: bool,
    ctx_open: bool,
    /// 显示模式：false = 等比留边，true = 铺满裁切。
    display_fill: bool,
    ctx_x: u16,
    ctx_y: u16,
    settings_page: u8,
    login_password: [u8; 64],
    login_length: usize,
    reduce_motion: bool,
    utility_selected: Option<usize>,
    mouse_x: usize,
    mouse_y: usize,
    mouse_buttons: u8,
    mouse_packets: u64,
    cursor_valid: bool,
    cursor_saved_x: usize,
    cursor_saved_y: usize,
    cursor_saved: [u8; CURSOR_WIDTH * CURSOR_HEIGHT * 4],
}

struct MousePacketParser {
    packet: [u8; 3],
    length: usize,
}

#[derive(Clone, Copy)]
struct MouseEvent {
    dx: i16,
    dy: i16,
    buttons: u8,
}

enum InputEvent {
    Key(u8),
    Serial(u8),
    Mouse(MouseEvent),
    Frame,
    Tick,
}

const KEY_LAUNCHER: u8 = 0xf1;
const KEY_UP: u8 = 0x80;
const KEY_DOWN: u8 = 0x81;
const KEY_LEFT: u8 = 0x82;
const KEY_RIGHT: u8 = 0x83;
static LAST_CLOCK_SECOND: AtomicU64 = AtomicU64::new(0);
static FULL_RENDERS: AtomicU64 = AtomicU64::new(0);
static PARTIAL_RENDERS: AtomicU64 = AtomicU64::new(0);
static ALT_DOWN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static SUPER_DOWN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static EXTENDED_KEY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

impl DesktopState {
    const fn new(width: usize, height: usize) -> Self {
        Self {
            view: DesktopView::Login,
            wifi_enabled: false,
            bluetooth_enabled: false,
            focus_mode: false,
            volume: 68,
            brightness: 82,
            dark_theme: false,
            note: [0; 1024],
            note_length: 0,
            note_editing: false,
            document: [0; 4096],
            document_length: 0,
            document_editing: false,
            browser_url: [0; 96],
            browser_url_length: 0,
            browser_editing: false,
            browser_content: [0; 1024],
            browser_content_length: 0,
            browser_status: [0; 80],
            browser_status_length: 0,
            files: [storage::FileInfo::empty(); 12],
            dir_path: [0; 96],
            dir_length: 0,
            file_count: 0,
            file_selected: 0,
            task_selected: usize::MAX,
            file_status: [0; 64],
            file_status_length: 0,
            wall_status: [0; 64],
            wall_status_length: 0,
            calculator_display: [0; 32],
            calculator_length: 0,
            calculator_total: 0,
            calculator_operator: 0,
            calculator_replace: false,
            calculator_error: false,
            calendar_day: 8,
            wallpaper: Wallpaper::Blue,
            accent: [110, 160, 220],
            calendar_events: [[0; 48]; 16],
            calendar_event_days: [0; 16],
            calendar_event_count: 0,
            calendar_event_selected: 0,
            clock: Rtc::empty(),
            terminal_lines: [[0; 80]; 12],
            terminal_lengths: [0; 12],
            terminal_count: 0,
            terminal_input: [0; 128],
            terminal_input_length: 0,
            launcher_open: false,
            launcher_query: [0u8; 24],
            launcher_query_len: 0,
            pending_param: [0; 5],
            pending_valid: [false; 5],
            slider_drag: -1,
            launcher_selected: 0,
            menu_open: 255,
            drag_active: false,
            ctx_open: false,
            display_fill: false,
            ctx_x: 320,
            ctx_y: 240,
            settings_page: 0,
            login_password: [0; 64],
            login_length: 0,
            reduce_motion: false,
            utility_selected: None,
            mouse_x: width / 2,
            mouse_y: height / 2,
            mouse_buttons: 0,
            mouse_packets: 0,
            cursor_valid: false,
            cursor_saved_x: 0,
            cursor_saved_y: 0,
            cursor_saved: [0; CURSOR_WIDTH * CURSOR_HEIGHT * 4],
        }
    }

    fn set_note(&mut self, text: &[u8]) {
        self.note_length = text.len().min(self.note.len());
        self.note[..self.note_length].copy_from_slice(&text[..self.note_length]);
    }

    fn push_note(&mut self, byte: u8) {
        if self.note_length < self.note.len() {
            self.note[self.note_length] = byte;
            self.note_length += 1;
        }
    }

    fn backspace_note(&mut self) {
        self.note_length = self.note_length.saturating_sub(1);
    }

    fn push_document(&mut self, byte: u8) {
        if self.document_length < self.document.len() {
            self.document[self.document_length] = byte;
            self.document_length += 1;
        }
    }

    fn backspace_document(&mut self) {
        self.document_length = self.document_length.saturating_sub(1);
    }

    fn push_browser_url(&mut self, byte: u8) {
        if self.browser_url_length < self.browser_url.len() {
            self.browser_url[self.browser_url_length] = byte;
            self.browser_url_length += 1;
        }
    }

    fn backspace_browser_url(&mut self) {
        self.browser_url_length = self.browser_url_length.saturating_sub(1);
    }

    fn terminal_push(&mut self, text: &str) {
        let index = if self.terminal_count < self.terminal_lines.len() {
            let index = self.terminal_count;
            self.terminal_count += 1;
            index
        } else {
            for line in 1..self.terminal_lines.len() {
                self.terminal_lines[line - 1] = self.terminal_lines[line];
                self.terminal_lengths[line - 1] = self.terminal_lengths[line];
            }
            self.terminal_lines.len() - 1
        };
        let bytes = text.as_bytes();
        let length = bytes.len().min(80);
        self.terminal_lines[index][..length].copy_from_slice(&bytes[..length]);
        self.terminal_lengths[index] = length;
    }

    fn terminal_write(&mut self, text: &str) {
        for line in text.split('\n') {
            self.terminal_push(line);
        }
    }

    fn terminal_clear(&mut self) {
        self.terminal_count = 0;
        self.terminal_lengths = [0; 12];
    }

    fn terminal_push_input(&mut self, byte: u8) {
        if self.terminal_input_length < self.terminal_input.len() {
            self.terminal_input[self.terminal_input_length] = byte;
            self.terminal_input_length += 1;
        }
    }

    fn terminal_backspace(&mut self) {
        self.terminal_input_length = self.terminal_input_length.saturating_sub(1);
    }
}

fn load_persistent_documents(desktop: &mut DesktopState) {
    match storage::read_file("NOTE.TXT", &mut desktop.note) {
        Ok(Some(length)) => {
            desktop.note_length = length;
            serial::write_str("Restored NOTE.TXT from the data disk.\n");
        }
        Ok(None) => {}
        Err(error) => {
            serial::write_str("Could not restore NOTE.TXT: ");
            serial::write_str(error);
            serial::write_str(".\n");
        }
    }
    match storage::read_file("DOCUMENT.TXT", &mut desktop.document) {
        Ok(Some(length)) => {
            desktop.document_length = length;
            serial::write_str("Restored DOCUMENT.TXT from the data disk.\n");
        }
        Ok(None) => {}
        Err(error) => {
            serial::write_str("Could not restore DOCUMENT.TXT: ");
            serial::write_str(error);
            serial::write_str(".\n");
        }
    }
    refresh_file_list(desktop);
}

fn refresh_file_list(desktop: &mut DesktopState) {
    let mut files = [storage::FileInfo::empty(); 12];
    let directory = {
        let path = core::str::from_utf8(&desktop.dir_path[..desktop.dir_length]).unwrap_or("");
        alloc::string::String::from(path)
    };
    match storage::list_dir(&directory, &mut files) {
        Ok(count) => {
            desktop.files = files;
            desktop.file_count = count;
        }
        Err(error) if storage::filesystem_ready() => {
            serial::write_str("Could not refresh the Files view: ");
            serial::write_str(error);
            serial::write_str(".\n");
        }
        Err(_) => {
            desktop.files = [storage::FileInfo::empty(); 12];
            desktop.file_count = 0;
        }
    }
}

fn save_note(desktop: &mut DesktopState) -> Result<(), &'static str> {
    storage::write_file("NOTE.TXT", &desktop.note[..desktop.note_length])?;
    refresh_file_list(desktop);
    Ok(())
}

fn save_document(desktop: &mut DesktopState) -> Result<(), &'static str> {
    storage::write_file("DOCUMENT.TXT", &desktop.document[..desktop.document_length])?;
    refresh_file_list(desktop);
    Ok(())
}

impl MousePacketParser {
    const fn new() -> Self {
        Self {
            packet: [0; 3],
            length: 0,
        }
    }

    fn push(&mut self, byte: u8) -> Option<MouseEvent> {
        if self.length == 0 && byte & 0x08 == 0 {
            return None;
        }
        self.packet[self.length] = byte;
        self.length += 1;
        if self.length != self.packet.len() {
            return None;
        }
        self.length = 0;
        if self.packet[0] & 0xc0 != 0 {
            return None;
        }
        Some(MouseEvent {
            dx: (self.packet[1] as i8) as i16,
            dy: (self.packet[2] as i8) as i16,
            buttons: self.packet[0] & 0x07,
        })
    }
}

pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(bootloader_api::config::Mapping::Dynamic);
    config
};

entry_point!(kernel_main, config = &BOOTLOADER_CONFIG);

fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    serial::init();
    serial::write_str("KBRD: kernel main entered\n");
    // 先把带 #PF/#DF/#GP 的 IDT 装上，否则任何一次早期缺页都是静默三重故障。
    interrupts::init_early();
    init_heap();
    serial::write_str("KBRD: heap ready\n");
    report_memory(boot_info);
    let physical_memory_offset = boot_info.physical_memory_offset.into_option();
    if let Some(offset) = physical_memory_offset {
        installer::note_kernel_image(
            (boot_info.kernel_addr + offset) as usize,
            boot_info.kernel_len as usize,
        );
    }
    let _ = storage::init(&boot_info.memory_regions, physical_memory_offset);
    serial::write_str("KBRD: storage ready\n");
    // 启动存储子系统：FAT16（VirtIO）、ext4（只读）、网络、XHCI/USB MSC
    // XHCI 初始化有防御性错误处理：未找到 USB 控制器时安全退出，不会导致内核 panic
    serial::write_str("ext4: probing device offset 0\n");
    match ext4::init_ext4(0) {
        Ok(()) => {}
        Err(error) => {
            serial::write_str("ext4 mount failed: ");
            serial::write_str(error);
            serial::write_str("\n");
        }
    }
    
    // 启用 XHCI 控制器（USB 鼠标/键盘/存储设备）
    match xhci::init(&boot_info.memory_regions) {
        Ok(()) => {
            serial::write_str("XHCI controller initialized
");
        }
        Err(e) => {
            serial::write_str("XHCI init skipped: ");
            serial::write_str(e);
            serial::write_str("
");
        }
    }
    
    // 枚举 USB 大容量存储设备（用于 FAT32/ext4 挂载）
    match usb_msc::init_msc() {
        Ok(()) => {
            serial::write_str("USB MSC devices enumerated
");
            match storage::mount_msc_disk() {
                Ok(()) => serial::write_str("USB MSC disk ready
"),
                Err(e) => {
                    serial::write_str("USB MSC disk mount skipped: ");
                    serial::write_str(e);
                    serial::write_str("
");
                }
            }
        }
        Err(e) => {
            serial::write_str("USB MSC init skipped: ");
            serial::write_str(e);
            serial::write_str("
");
        }
    }

    // 枚举 USB HID 设备（键盘/鼠标），供无 PS/2 主板使用
    match xhci::usb_hid_init() {
        Ok(()) => {
            serial::write_str("USB HID enumeration complete\n");
        }
        Err(e) => {
            serial::write_str("USB HID init skipped: ");
            serial::write_str(e);
            serial::write_str("\n");
        }
    }
    
    // EHCI must hand full-/low-speed devices to its UHCI companion before
    // UHCI scans its root ports.
    match ehci::init() {
        Ok(()) => {
            serial::write_str("EHCI controller initialized
");
        }
        Err(e) => {
            serial::write_str("EHCI init skipped: ");
            serial::write_str(e);
            serial::write_str("
");
        }
    }

    // Bring up UHCI after EHCI has completed any companion handoffs.
    match uhci::init() {
        Ok(()) => {
            serial::write_str("UHCI controller initialized
");
        }
        Err(e) => {
            serial::write_str("UHCI init skipped: ");
            serial::write_str(e);
            serial::write_str("
");
        }
    }

    network::init(&boot_info.memory_regions, physical_memory_offset);

    // 挂载文件系统到 VFS
    use crate::vfs::{Fat16Adapter, Fat32Adapter, Ext4Adapter};
    if storage::filesystem_ready() {
        VFS.lock().mount("/", Arc::new(Fat16Adapter));
    }
    // 尝试挂载 FAT32（在同一块设备上）
    let _ = fat32::init_fat32();
    if crate::fat32::fat32_is_mounted() {
        VFS.lock().mount("/fat32", Arc::new(Fat32Adapter));
    }
    // 尝试挂载 ext4（在同一块设备上）
    if crate::ext4::ext4_is_mounted() {
        VFS.lock().mount("/ext4", Arc::new(Ext4Adapter));
    }
    disable_pci_interrupts();
    match userland::init(physical_memory_offset) {
        Ok(()) => serial::write_str("Ring3 syscall boundary initialized\n"),
        Err(error) => {
            serial::write_str("Ring3 initialization skipped: ");
            serial::write_str(error);
            serial::write_str("\n");
        }
    }
    if let Some(offset) = physical_memory_offset {
        proc::init(offset);
        serial::write_str("Process subsystem ready: per-process page tables\n");
    }
    match threads::init() {
        Ok(()) => serial::write_str("Preemptive kernel scheduler initialized\n"),
        Err(_) => serial::write_str("Kernel scheduler init failed; continuing without task switching\n"),
    }
    interrupts::init();

    if let Some(framebuffer) = boot_info.framebuffer.as_mut() {
        let info = framebuffer.info();
        
        display::init(Some((info.width, info.height)));
        // 【看这里】：获取到了真实的屏幕分辨率，直接传给鼠标
        let mut mouse = Ps2Mouse::new(info.width as i32, info.height as i32);
        mouse.poll();
        
        let mut desktop = DesktopState::new(info.width, info.height);
        // ... 接下来的代码保持不变 ...
        desktop.clock = read_rtc();
        desktop.calendar_day = desktop
            .clock
            .day
            .min(ui::days_in_month(desktop.clock.year, desktop.clock.month));
        desktop.accent = accent_from_wallpaper(desktop.wallpaper);
        desktop.terminal_write("CreamOS Terminal\n输入 help 查看可用命令。");
        load_persistent_documents(&mut desktop);
        // 启动菜单支持鼠标点击，因此必须在进入 bootflow 之前初始化 PS/2 鼠标。
        // ps2d-style controller init; masks IRQ1/IRQ12 and polls port 0x60 itself.
        let _ps2_mouse = ps2::init();
        serial::write_str("PS2 initialised by ps2 module.\n");
        match bootflow::run(framebuffer, info, &mut desktop) {
            bootflow::BootAction::Live => {
                serial_shell(Some(framebuffer), Some(info), &mut desktop)
            }
            bootflow::BootAction::Terminal => console::run(framebuffer, info, &mut desktop),
            bootflow::BootAction::Firmware => reboot_to_firmware(),
        }
    } else {
        let mut desktop = DesktopState::new(0, 0);
        serial::write_str(
            "No framebuffer is available; startup menu is unavailable, continuing in serial-only mode.\n",
        );
        serial_shell(None, None, &mut desktop)
    }
}

fn reboot_to_firmware() -> ! {
    serial::write_str("Restarting; press Del, F2, or Esc to enter firmware setup.\n");
    unsafe {
        core::arch::asm!("out dx, al", in("dx") 0x64u16, in("al") 0xfeu8);
    }
    loop {
        unsafe {
            core::arch::asm!("hlt");
        }
    }
}

fn disable_pci_interrupts() {
    for device in 0u32..32 {
        for function in 0u32..8 {
            let address = 0x8000_0000 | (device << 11) | (function << 8);
            let vendor = pci_read_u32(address, 0x00);
            if vendor & 0xffff == 0xffff {
                continue;
            }
            let command = pci_read_u32(address, 0x04);
            pci_write_u32(address, 0x04, command | 0x0400);
        }
    }
}

fn pci_read_u32(address: u32, offset: u32) -> u32 {
    let port = 0xcf8u16;
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") port, in("eax") address | (offset & 0xfc));
        let value: u32;
        core::arch::asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value);
        value
    }
}

fn pci_write_u32(address: u32, offset: u32, value: u32) {
    let port = 0xcf8u16;
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") port, in("eax") address | (offset & 0xfc));
        core::arch::asm!("out dx, eax", in("dx") 0xcfcu16, in("eax") value);
    }
}

fn init_heap() {
    unsafe {
        let heap_start = core::ptr::addr_of_mut!(HEAP_SPACE.0).cast::<u8>();
        KERNEL_ALLOCATOR.init(heap_start, HEAP_SIZE);
    }

    let mut allocation_probe = Vec::with_capacity(64);
    allocation_probe.extend(0u8..64);
    assert_eq!(allocation_probe.len(), 64);
    assert_eq!(allocation_probe[0], 0);
    assert_eq!(allocation_probe[63], 63);
    drop(allocation_probe);
    serial::write_str("Kernel heap ready: 32768 KiB; allocator self-check passed.\n");
}

fn render(framebuffer: &mut FrameBuffer, info: FrameBufferInfo, state: &mut DesktopState) {
    FULL_RENDERS.fetch_add(1, Ordering::Relaxed);
    render_clipped(
        framebuffer,
        info,
        state,
        ClipRect::new(0, 0, info.width, info.height),
    );
}

fn design_rect_clip(rect: widgets::Rect, width: usize, height: usize) -> ClipRect {
    let (scale, offset_x, offset_y) = stage_metrics(width, height);
    let floor = |value: usize| value.saturating_mul(scale) / 65536;
    let ceil = |value: usize| value.saturating_mul(scale).saturating_add(65535) / 65536;
    ClipRect::new(
        floor(rect.x).saturating_add(offset_x).min(width),
        floor(rect.y).saturating_add(offset_y).min(height),
        ceil(rect.right()).saturating_add(offset_x).min(width),
        ceil(rect.bottom()).saturating_add(offset_y).min(height),
    )
}

fn render_clipped(
    framebuffer: &mut FrameBuffer,
    info: FrameBufferInfo,
    state: &mut DesktopState,
    clip: ClipRect,
) {
    let width = info.width;
    let height = info.height;
    if width == 0 || height == 0 {
        return;
    }
    PARTIAL_RENDERS.fetch_add(1, Ordering::Relaxed);
    // 舞台几何（帧缓冲尺寸、缩放、留边）一变，整屏内容都会换位置：局部损伤只覆盖
    // 新位置，旧位置的上一帧没有任何图元覆盖它，就成了顶栏/日历/日期块的重影。
    // 所以几何一变就升级为整帧，并由下面的 covers_full_frame 走壁纸重置 + 全屏提交。
    let stage_key_now = stage_key(width, height);
    let stage_changed = LAST_STAGE_KEY.swap(stage_key_now, Ordering::Relaxed) != stage_key_now;
    let clip = if stage_changed {
        ClipRect::new(0, 0, width, height)
    } else {
        clip
    };
    // 整帧重绘时壁纸必须重画：壁纸缓存会让没被其他图元覆盖的区域留着上一画面（重影）。
    let covers_full_frame =
        clip.left == 0 && clip.top == 0 && clip.right >= width && clip.bottom >= height;
    if covers_full_frame {
        gfx::forget_wallpaper();
    }
    let render_start_tick = interrupts::ticks();
    gfx::begin_layer_stats();
    let mut draw_done_tick = render_start_tick;
    set_stage_fill(state.display_fill);
    let (design_x, design_y) = screen_to_design(width, height, state.mouse_x, state.mouse_y);
    ui::set_pointer(design_x, design_y);
    // 局部重绘时先把上一帧的光标区域还原，避免光标拖影。
    hide_cursor(framebuffer, info, state);
    let wallpaper = ui::wallpaper_for(state);
    let mut frame_guard = gfx::frame_surface(width, height);
    let utilities = state.view == DesktopView::Utilities;
    {
        let surface = frame_guard.as_mut().expect("frame surface is allocated");
        let mut canvas = Canvas {
            surface,
            info,
            wallpaper,
            clip,
            map: Map::IDENTITY,
        };
        gfx::begin_frame();
        if utilities {
            draw_utility_center(&mut canvas, state);
        } else {
            // 局部提交同样是「重画损伤区」。离屏图层在帧之间保留、壁纸缓存又是粘性的，
            // 若这里只跳过壁纸、损伤区里又没有新图元覆盖，上一帧画上去的浮层
            // （Dock 悬停提示、放大图标）就会原样留在图层里被反复贴上屏幕。
            // 局部提交也必须重画损伤区里的壁纸：离屏图层跨帧保留，粘性标记
            // 「画过一次就不再画」会让损伤区内的上一帧浮层（Dock 气泡、放大
            // 图标）没有新图元覆盖，原样留在图层里被反复贴上屏幕。
            canvas.draw_wallpaper();
            gfx::mark_wallpaper_painted();
            let _ = covers_full_frame;
            if !gfx::materials_flat() {
                canvas.prepare_blur_cache();
            }
            ui::draw_view(&mut canvas, state);
        }
        draw_done_tick = interrupts::ticks();
    }
    if let Some(surface) = frame_guard.as_ref() {
        gfx::present_region(
            surface,
            framebuffer.buffer_mut(),
            info,
            clip.left,
            clip.top,
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
    }
    drop(frame_guard);
    show_cursor(framebuffer, info, state);
    let end_tick = interrupts::ticks();
    let render_ms = end_tick
        .saturating_sub(render_start_tick)
        .saturating_mul(10)
        .min(u64::from(u32::MAX)) as u32;
    let view_ms = draw_done_tick
        .saturating_sub(render_start_tick)
        .saturating_mul(10)
        .min(u64::from(u32::MAX)) as u32;
    let present_ms = end_tick
        .saturating_sub(draw_done_tick)
        .saturating_mul(10)
        .min(u64::from(u32::MAX)) as u32;
    framesched::note_commit_time(render_ms);
    framesched::note_commit_segments(view_ms, present_ms);
    let (shadow_ms, glass_ms) = gfx::take_layer_stats_ms();
    framesched::note_layer_ms(shadow_ms, glass_ms);
}

/// 会改变全局布局的状态快照。任一字段变化都意味着必须整帧重绘，
/// 而不是只重绘单个控件。
type DesktopGlobals = (
    DesktopView,
    bool,
    u8,
    u8,
    bool,
    Wallpaper,
    [u8; 3],
    bool,
    bool,
);

/// `fstest`：在真实挂载点上跑一遍 create / stat / read / copy / rename / remove。
fn fs_selftest() {
    let vfs = vfs::VFS.lock();
    let mount_list = vfs.mounts();
    serial::write_str("fstest: mounts");
    for (path, writable) in &mount_list {
        serial::write_str(" ");
        serial::write_str(path);
        serial::write_str(if *writable { "(rw)" } else { "(ro)" });
    }
    serial::write_str("\n");
    let base = if mount_list.iter().any(|(path, _)| path == "/fat32") {
        "/fat32"
    } else {
        "/"
    };
    let mut first = alloc::string::String::from(base);
    first.push_str("/vfs-selftest.txt");
    let mut second = alloc::string::String::from(base);
    second.push_str("/vfs-selftest.copy");
    let mut third = alloc::string::String::from(base);
    third.push_str("/vfs-selftest.renamed");
    let payload = b"CreamOS VFS selftest payload 0123456789\n";
    serial::write_str("fstest: base ");
    serial::write_str(base);
    serial::write_str("\n");
    let mut failures = 0u32;
    match vfs.create(&first, payload) {
        Ok(()) => serial::write_str("fstest: create ok\n"),
        Err(error) => {
            failures += 1;
            serial::write_str("fstest: create FAILED ");
            serial::write_str(error);
            serial::write_str("\n");
        }
    }
    match vfs.stat(&first) {
        Ok((kind, size)) => {
            serial::write_str("fstest: stat ");
            serial::write_str(kind);
            serial::write_str(" size ");
            serial::write_u64(size as u64);
            serial::write_str("\n");
        }
        Err(error) => {
            failures += 1;
            serial::write_str("fstest: stat FAILED ");
            serial::write_str(error);
            serial::write_str("\n");
        }
    }
    match vfs.read_all(&first) {
        Ok(data) => {
            let same = data.as_slice() == payload;
            serial::write_str("fstest: read_back ");
            serial::write_u64(data.len() as u64);
            serial::write_str(" bytes ");
            serial::write_str(if same { "match" } else { "MISMATCH" });
            serial::write_str("\n");
            if !same {
                failures += 1;
            }
        }
        Err(error) => {
            failures += 1;
            serial::write_str("fstest: read FAILED ");
            serial::write_str(error);
            serial::write_str("\n");
        }
    }
    match vfs.copy(&first, &second) {
        Ok(size) => {
            serial::write_str("fstest: copy ");
            serial::write_u64(size as u64);
            serial::write_str(" bytes\n");
        }
        Err(error) => {
            failures += 1;
            serial::write_str("fstest: copy FAILED ");
            serial::write_str(error);
            serial::write_str("\n");
        }
    }
    match vfs.rename(&second, &third) {
        Ok(size) => {
            serial::write_str("fstest: rename ");
            serial::write_u64(size as u64);
            serial::write_str(" bytes, old_gone ");
            serial::write_str(if vfs.exists(&second) { "false" } else { "true" });
            serial::write_str(" new_present ");
            serial::write_str(if vfs.exists(&third) { "true" } else { "false" });
            serial::write_str("\n");
        }
        Err(error) => {
            failures += 1;
            serial::write_str("fstest: rename FAILED ");
            serial::write_str(error);
            serial::write_str("\n");
        }
    }
    for path in [&first, &third] {
        if let Err(error) = vfs.remove(path) {
            failures += 1;
            serial::write_str("fstest: cleanup FAILED ");
            serial::write_str(error);
            serial::write_str("\n");
        }
    }
    serial::write_str("fstest: result ");
    serial::write_str(if failures == 0 { "PASS" } else { "FAIL" });
    serial::write_str(" failures ");
    serial::write_u64(failures as u64);
    serial::write_str("\n");
}

/// `ps`：打印最近一次用户态会话的进程快照。
fn proc_status() {
    serial::write_str("ps: session ");
    serial::write_str(if proc::active() { "running" } else { "idle" });
    serial::write_str("\n");
    match proc::last_report() {
        Some((rows, ticks, switches, wall)) => {
            serial::write_str("ps: pid name ticks switches writes exit\n");
            for row in rows {
                serial::write_str("ps: ");
                serial::write_u64(row.pid);
                serial::write_str(" ");
                serial::write_str(row.name);
                serial::write_str(" ");
                serial::write_u64(row.ticks);
                serial::write_str(" ");
                serial::write_u64(row.switches);
                serial::write_str(" ");
                serial::write_u64(row.writes);
                serial::write_str(" ");
                match row.exit_code {
                    Some(code) => serial::write_u64(code),
                    None => serial::write_str("running"),
                }
                serial::write_str("\n");
            }
            serial::write_str("ps: totals ticks ");
            serial::write_u64(ticks);
            serial::write_str(" switches ");
            serial::write_u64(switches);
            serial::write_str(" wall ");
            serial::write_u64(wall);
            serial::write_str("\n");
        }
        None => {
            serial::write_str("ps: no user session yet\n");
        }
    }
}

fn desktop_globals(state: &DesktopState) -> DesktopGlobals {
    (
        state.view,
        state.launcher_open,
        state.menu_open,
        state.settings_page,
        state.ctx_open,
        state.wallpaper,
        state.accent,
        state.dark_theme,
        state.display_fill,
    )
}

/// 输入处理后的重绘：全局布局没变就只重绘受影响控件，变了才整帧重绘。
fn redraw_for_input(desktop: &mut DesktopState, before: DesktopGlobals, damage: widgets::Rect) {
    if before != desktop_globals(desktop) {
        framesched::request_full();
    } else {
        framesched::request(damage);
    }
}

// ... 后面的代码保持你原有的 draw_browser_view 到文件末尾 ...

// 这里我直接把你提供的剩余代码全部贴进来，不做任何删减
fn draw_browser_view(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    scale: usize,
    state: &DesktopState,
    panel: [u8; 3],
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
) {
    draw_window(
        canvas,
        width,
        height,
        scale,
        panel,
        ink,
        muted,
        accent,
        "浏览器",
    );
    let (x, y, window_width) = window_origin(width, height, scale);
    let address_width = window_width.saturating_sub(154 * scale);
    canvas.rounded_rect(
        x + 20 * scale,
        y + 56 * scale,
        address_width,
        34 * scale,
        10 * scale,
        panel,
        255,
    );
    canvas.text(x + 32 * scale, y + 66 * scale, "地址", scale, muted);
    let url_start = x + 72 * scale;
    if state.browser_url_length == 0 && !state.browser_editing {
        canvas.text(url_start, y + 66 * scale, "尚未输入网址", scale, muted);
    } else {
        canvas.text_bytes(
            url_start,
            y + 66 * scale,
            &state.browser_url[..state.browser_url_length],
            scale,
            ink,
        );
    }
    if state.browser_editing {
        let current =
            core::str::from_utf8(&state.browser_url[..state.browser_url_length]).unwrap_or("");
        let cursor_x = url_start + canvas.text_width(current, scale);
        canvas.rounded_rect(
            cursor_x,
            y + 64 * scale,
            2 * scale,
            20 * scale,
            0,
            accent,
            255,
        );
    }
    let button_x = x + window_width.saturating_sub(112 * scale);
    canvas.rounded_rect(
        button_x,
        y + 56 * scale,
        92 * scale,
        34 * scale,
        10 * scale,
        accent,
        255,
    );
    canvas.text(button_x + 24 * scale, y + 66 * scale, "打开", scale, panel);
    canvas.text(x + 24 * scale, y + 124 * scale, "网页预览", scale, accent);
    canvas.text(
        x + 24 * scale,
        y + 158 * scale,
        if network::mac_address().is_some() {
            "网卡已初始化，但 IP、DNS、TCP 和 HTTP 尚未实现。"
        } else {
            "未检测到网络设备；网页加载不可用。"
        },
        scale,
        muted,
    );
    canvas.text(
        x + 24 * scale,
        y + 192 * scale,
        "输入网址后按回车可确认；当前不会伪造网页加载结果。",
        scale,
        muted,
    );
}

fn draw_writer_view(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    scale: usize,
    state: &DesktopState,
    panel: [u8; 3],
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
) {
    draw_window(
        canvas, width, height, scale, panel, ink, muted, accent, "文稿",
    );
    let (x, y, window_width) = window_origin(width, height, scale);
    canvas.text(x + 24 * scale, y + 58 * scale, "DOCUMENT.TXT", scale, muted);
    let save_x = x + window_width.saturating_sub(112 * scale);
    canvas.rounded_rect(
        save_x,
        y + 52 * scale,
        88 * scale,
        34 * scale,
        10 * scale,
        accent,
        255,
    );
    canvas.text(save_x + 22 * scale, y + 62 * scale, "保存", scale, panel);

    let editor_x = x + 20 * scale;
    let editor_y = y + 98 * scale;
    let editor_width = window_width.saturating_sub(40 * scale);
    let editor_height = (height * 2 / 3).saturating_sub(144 * scale).max(64 * scale);
    canvas.rounded_rect(
        editor_x,
        editor_y,
        editor_width,
        editor_height,
        8 * scale,
        if state.dark_theme {
            [35, 40, 52]
        } else {
            [255, 255, 252]
        },
        255,
    );
    if state.document_length == 0 {
        canvas.text(
            editor_x + 16 * scale,
            editor_y + 16 * scale,
            if state.document_editing {
                "开始输入文稿..."
            } else {
                "点击此处编辑文稿"
            },
            scale,
            muted,
        );
    } else {
        let columns = (editor_width / (10 * scale)).max(1);
        for (line, chunk) in state.document[..state.document_length]
            .chunks(columns)
            .take(editor_height / (20 * scale).max(1))
            .enumerate()
        {
            canvas.text_bytes(
                editor_x + 16 * scale,
                editor_y + 16 * scale + line * 20 * scale,
                chunk,
                scale,
                ink,
            );
        }
    }
    canvas.text(
        x + 24 * scale,
        y + (height * 2 / 3).saturating_sub(34 * scale),
        if storage::filesystem_ready() {
            "按回车保存到 FAT 数据盘 · DOCUMENT.TXT"
        } else {
            "存储设备不可用，无法持久保存"
        },
        scale,
        muted,
    );
}

fn draw_calculator_view(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    scale: usize,
    state: &DesktopState,
    panel: [u8; 3],
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
) {
    draw_window(
        canvas,
        width,
        height,
        scale,
        panel,
        ink,
        muted,
        accent,
        "计算器",
    );
    let (x, y, window_width) = window_origin(width, height, scale);
    let grid_width = (window_width * 2 / 3).clamp(240 * scale, 360 * scale);
    let grid_x = x + window_width.saturating_sub(grid_width) / 2;
    let grid_y = y + 70 * scale;
    let display = if state.calculator_error {
        "错误"
    } else if state.calculator_length == 0 {
        "0"
    } else {
        core::str::from_utf8(&state.calculator_display[..state.calculator_length]).unwrap_or("?")
    };
    canvas.rounded_rect(
        grid_x,
        grid_y,
        grid_width,
        48 * scale,
        10 * scale,
        panel,
        255,
    );
    let display_width = canvas.text_width(display, 2 * scale);
    canvas.text(
        grid_x + grid_width.saturating_sub(display_width + 16 * scale),
        grid_y + 12 * scale,
        display,
        2 * scale,
        ink,
    );
    let keys = *b"789/456*123-0.=+";
    let gap = 8 * scale;
    let key_width = grid_width.saturating_sub(gap * 3) / 4;
    let key_height = 48 * scale;
    for (index, key) in keys.iter().copied().enumerate() {
        let column = index % 4;
        let row = index / 4;
        let key_x = grid_x + column * (key_width + gap);
        let key_y = grid_y + 60 * scale + row * (key_height + gap);
        let key_color = if b"/ *-+=".contains(&key) {
            accent
        } else {
            panel
        };
        canvas.rounded_rect(
            key_x,
            key_y,
            key_width,
            key_height,
            10 * scale,
            key_color,
            255,
        );
        let label_bytes = [key];
        let label = core::str::from_utf8(&label_bytes).unwrap_or("?");
        let label_width = canvas.text_width(label, scale);
        canvas.text(
            key_x + key_width.saturating_sub(label_width) / 2,
            key_y + 14 * scale,
            &label,
            scale,
            if key_color == accent { panel } else { ink },
        );
    }
    let _ = (height, muted);
}

fn draw_calendar_view(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    scale: usize,
    state: &DesktopState,
    panel: [u8; 3],
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
) {
    draw_window(
        canvas, width, height, scale, panel, ink, muted, accent, "日历",
    );
    let (x, y, window_width) = window_origin(width, height, scale);
    canvas.text(
        x + 24 * scale,
        y + 58 * scale,
        "2026 年 11 月",
        2 * scale,
        ink,
    );
    canvas.text(
        x + window_width.saturating_sub(184 * scale),
        y + 66 * scale,
        "选择日期",
        scale,
        muted,
    );
    let grid_x = x + 22 * scale;
    let grid_y = y + 116 * scale;
    let cell_width = window_width.saturating_sub(44 * scale) / 7;
    let cell_height = 42 * scale;
    for (column, weekday) in ["日", "一", "二", "三", "四", "五", "六"]
        .into_iter()
        .enumerate()
    {
        canvas.text(
            grid_x + column * cell_width + 12 * scale,
            grid_y,
            weekday,
            scale,
            muted,
        );
    }
    for day in 1u8..=30 {
        let index = usize::from(day - 1);
        let column = index % 7;
        let row = index / 7;
        let cell_x = grid_x + column * cell_width;
        let cell_y = grid_y + 28 * scale + row * cell_height;
        if day == state.calendar_day {
            canvas.rounded_rect(
                cell_x + 4 * scale,
                cell_y,
                cell_width.saturating_sub(8 * scale),
                34 * scale,
                10 * scale,
                accent,
                255,
            );
        }
        let label = alloc::format!("{day}");
        canvas.text(
            cell_x + cell_width / 2,
            cell_y + 9 * scale,
            &label,
            scale,
            if day == state.calendar_day {
                panel
            } else {
                ink
            },
        );
    }
    canvas.text(
        x + 24 * scale,
        y + (height * 2 / 3).saturating_sub(36 * scale),
        "所选日期",
        scale,
        muted,
    );
    let selected = alloc::format!("2026 年 11 月 {}", state.calendar_day);
    canvas.text(
        x + 96 * scale,
        y + (height * 2 / 3).saturating_sub(36 * scale),
        &selected,
        scale,
        accent,
    );
}

fn design_render_geometry(width: usize, height: usize) -> (usize, usize, isize, isize) {
    let (render_width, render_height) =
        if width.saturating_mul(DESIGN_HEIGHT) <= height.saturating_mul(DESIGN_WIDTH) {
            (width, width.saturating_mul(DESIGN_HEIGHT) / DESIGN_WIDTH)
        } else {
            (height.saturating_mul(DESIGN_WIDTH) / DESIGN_HEIGHT, height)
        };
    (
        render_width,
        render_height,
        (width as isize - render_width as isize) / 2,
        (height as isize - render_height as isize) / 2,
    )
}

fn design_to_screen(info: FrameBufferInfo, x: usize, y: usize) -> (usize, usize) {
    (
        x.saturating_mul(info.width) / DESIGN_WIDTH,
        y.saturating_mul(info.height) / DESIGN_HEIGHT,
    )
}

/// 设计空间 → 物理像素的统一缩放（16.16 定点）。
///
/// 设计空间固定 1440x900。显示比例不是 16:10 时（16:9、21:9 等），
/// 横纵分别缩放会把圆画成椭圆、图标压扁，所以统一取两个方向里更小的
/// 那个比例，再把内容居中留边：形状永远是相似变换，圆还是圆。
/// 「铺满」显示模式：用较大的比例填满屏，多出来的部分被裁掉。
/// 由设置里的显示页切换，渲染与命中测试共用同一份状态。
static STAGE_FILL: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn set_stage_fill(fill: bool) {
    STAGE_FILL.store(fill, core::sync::atomic::Ordering::Relaxed);
}

pub fn stage_fill() -> bool {
    STAGE_FILL.load(core::sync::atomic::Ordering::Relaxed)
}

/// 上一帧的舞台几何指纹：帧缓冲尺寸、缩放、留边偏移。任何一项变了都说明画面
/// 换了几何，旧内容不会被新位置的局部损伤覆盖，必须整帧重画才不会留重影。
static LAST_STAGE_KEY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn stage_key(width: usize, height: usize) -> u64 {
    let (scale, offset_x, offset_y) = stage_metrics(width, height);
    let mut key = 0xcbf2_9ce4_8422_2325u64;
    for value in [width, height, scale, offset_x, offset_y] {
        key ^= value as u64;
        key = key.wrapping_mul(0x0000_0100_0000_01b3);
    }
    key
}

fn stage_metrics(width: usize, height: usize) -> (usize, usize, usize) {
    let width = width.max(1);
    let height = height.max(1);
    let sx = width as i64 * 65536 / DESIGN_WIDTH as i64;
    let sy = height as i64 * 65536 / DESIGN_HEIGHT as i64;
    let scale = if stage_fill() {
        sx.max(sy).max(1) as usize
    } else {
        sx.min(sy).max(1) as usize
    };
    // 渲染缩放：整体等比缩放，控件与图标不会被拉伸；超出屏幕时钳到能完整容纳的大小。
    let fit = sx.min(sy).max(1) as usize;
    let scale = (scale * style::ui_scale() / 1000).min(fit).max(1);
    let used_width = DESIGN_WIDTH * scale / 65536;
    let used_height = DESIGN_HEIGHT * scale / 65536;
    let offset_x = width.saturating_sub(used_width) / 2;
    let offset_y = height.saturating_sub(used_height) / 2;
    (scale, offset_x, offset_y)
}

fn screen_to_design(width: usize, height: usize, x: usize, y: usize) -> (usize, usize) {
    let (scale, offset_x, offset_y) = stage_metrics(width, height);
    let dx = x.saturating_sub(offset_x).saturating_mul(65536) / scale.max(1);
    let dy = y.saturating_sub(offset_y).saturating_mul(65536) / scale.max(1);
    (dx.min(DESIGN_WIDTH), dy.min(DESIGN_HEIGHT))
}

const UTILITY_NAMES: [&str; 28] = [
    "便笺",
    "词典",
    "磁盘工具",
    "打印中心",
    "调度中心",
    "活动监视器",
    "脚本编辑器",
    "截屏",
    "控制台",
    "快捷指令",
    "蓝牙文件交换",
    "旁白实用工具",
    "屏幕共享",
    "迁移助理",
    "色彩同步实用工具",
    "时间机器",
    "数码测色计",
    "提示",
    "图像捕捉",
    "文本编辑",
    "系统信息",
    "音频 MIDI 设置",
    "预览",
    "终端",
    "字体册",
    "自动操作",
    "AirPort 实用工具",
    "Grapher",
];

const UTILITY_MARKS: [&str; 28] = [
    "N", "词", "D", "P", "M", "A", "S", "C", ">", "S", "B", "A", "↗", "M", "C", "T", "1", "?", "I",
    "T", "i", "M", "P", ">", "字", "A", "Wi", "G",
];

const UTILITY_COLORS: [[u8; 3]; 28] = [
    [241, 197, 50],
    [202, 25, 55],
    [188, 193, 199],
    [92, 176, 142],
    [230, 230, 230],
    [73, 203, 151],
    [202, 207, 213],
    [227, 231, 236],
    [233, 196, 44],
    [228, 70, 130],
    [72, 152, 255],
    [178, 181, 185],
    [87, 181, 238],
    [212, 219, 228],
    [70, 209, 157],
    [50, 180, 161],
    [246, 191, 48],
    [249, 220, 111],
    [74, 175, 112],
    [216, 223, 229],
    [78, 162, 240],
    [71, 185, 241],
    [98, 181, 229],
    [219, 224, 229],
    [221, 225, 230],
    [214, 87, 172],
    [30, 147, 249],
    [185, 106, 52],
];

fn draw_utility_center(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let width = canvas.info.width;
    let height = canvas.info.height;
    let left = canvas.clip.left.min(width);
    let right = canvas.clip.right.min(width);
    let top = canvas.clip.top.min(height);
    let bottom = canvas.clip.bottom.min(height);

    for y in top..bottom {
        let vertical = y.saturating_mul(255) / height.max(1);
        let shade = (10 + vertical * 7 / 255) as u8;
        for x in left..right {
            let glow = (x.saturating_mul(10) / width.max(1)).min(10) as u8;
            canvas.pixel(x, y, [shade.saturating_add(glow / 3), shade, shade]);
        }
    }

    if let Some(selected) = state.utility_selected {
        draw_utility_detail(canvas, selected.min(UTILITY_NAMES.len() - 1));
        return;
    }

    for (index, name) in UTILITY_NAMES.iter().enumerate() {
        let column = index % 7;
        let row = index / 7;
        let center_x = 96 + column * 205;
        let icon_y = 56 + row * 204;
        let color = UTILITY_COLORS[index];

        draw_design_rect(
            canvas,
            center_x - 46,
            icon_y - 2,
            92,
            92,
            19,
            [105, 108, 112],
            255,
        );
        draw_design_rect(canvas, center_x - 44, icon_y, 88, 88, 17, [26, 28, 30], 255);
        draw_design_rect(
            canvas,
            center_x - 40,
            icon_y + 4,
            80,
            39,
            13,
            [42, 44, 47],
            255,
        );

        draw_utility_symbol(canvas, index, center_x, icon_y + 44, color);
        let (label_x, label_y) = design_to_screen(canvas.info, center_x, icon_y + 98);
        let label_width = canvas.text_width(name, 1);
        canvas.text(
            label_x.saturating_sub(label_width / 2),
            label_y,
            name,
            1,
            [238, 239, 241],
        );
    }
}

fn draw_utility_symbol(
    canvas: &mut Canvas<'_>,
    index: usize,
    cx: usize,
    cy: usize,
    color: [u8; 3],
) {
    let paper = [235, 236, 232];
    match index {
        0 => {
            draw_design_rect(canvas, cx - 25, cy - 25, 42, 48, 5, [228, 185, 35], 255);
            draw_design_rect(canvas, cx - 19, cy - 14, 34, 39, 4, [179, 215, 54], 255);
            for row in 0..3 {
                draw_design_rect(
                    canvas,
                    cx - 13,
                    cy - 7 + row * 9,
                    21,
                    2,
                    1,
                    [88, 125, 53],
                    255,
                );
            }
        }
        1 | 24 => {
            draw_design_rect(canvas, cx - 24, cy - 24, 48, 48, 5, paper, 255);
            draw_design_rect(canvas, cx - 2, cy - 23, 3, 46, 1, [118, 120, 122], 255);
            draw_design_rect(canvas, cx + 12, cy - 24, 9, 15, 2, color, 255);
            let glyph = if index == 1 { "词" } else { "字" };
            draw_design_text(canvas, cx - 9, cy - 13, glyph, [46, 49, 52]);
        }
        2 => {
            design_circle(canvas, cx, cy - 2, 24, [150, 155, 161]);
            design_circle(canvas, cx, cy - 2, 18, [53, 57, 61]);
            design_circle(canvas, cx, cy - 2, 10, [204, 207, 210]);
            design_circle(canvas, cx, cy - 2, 4, [85, 89, 94]);
        }
        3 => {
            draw_design_rect(canvas, cx - 24, cy - 10, 48, 30, 5, [177, 181, 184], 255);
            draw_design_rect(canvas, cx - 17, cy - 24, 34, 18, 3, paper, 255);
            draw_design_rect(canvas, cx - 16, cy + 10, 32, 21, 2, paper, 255);
            draw_design_rect(canvas, cx - 10, cy + 15, 20, 2, 1, [106, 111, 115], 255);
            design_circle(canvas, cx + 17, cy - 1, 3, [67, 197, 128]);
        }
        4 | 12 => {
            draw_design_rect(canvas, cx - 25, cy - 21, 30, 34, 5, [212, 217, 220], 255);
            draw_design_rect(canvas, cx - 20, cy - 15, 19, 13, 2, [104, 151, 221], 255);
            draw_design_rect(canvas, cx + 1, cy - 13, 24, 30, 5, [186, 192, 198], 255);
            draw_design_rect(canvas, cx + 6, cy - 8, 14, 20, 2, [117, 153, 212], 255);
            if index == 12 {
                design_line(canvas, cx - 6, cy + 19, cx + 15, cy + 26, color, 3);
                design_line(canvas, cx + 15, cy + 26, cx + 22, cy + 19, color, 3);
            }
        }
        5 | 27 => {
            design_line(
                canvas,
                cx - 27,
                cy + 22,
                cx - 27,
                cy - 22,
                [104, 111, 115],
                2,
            );
            design_line(
                canvas,
                cx - 27,
                cy + 22,
                cx + 27,
                cy + 22,
                [104, 111, 115],
                2,
            );
            let points = [
                (cx - 24, cy + 3),
                (cx - 17, cy + 3),
                (cx - 12, cy - 18),
                (cx - 6, cy + 16),
                (cx, cy - 6),
                (cx + 7, cy + 4),
                (cx + 13, cy - 4),
                (cx + 20, cy - 4),
                (cx + 26, cy - 10),
            ];
            for pair in points.windows(2) {
                design_line(canvas, pair[0].0, pair[0].1, pair[1].0, pair[1].1, color, 3);
            }
        }
        6 | 9 | 25 => {
            draw_design_rect(canvas, cx - 23, cy - 24, 46, 48, 7, [214, 218, 222], 255);
            draw_design_rect(canvas, cx - 16, cy - 16, 32, 7, 3, color, 255);
            draw_design_text(
                canvas,
                cx - 13,
                cy - 2,
                if index == 6 { "</>" } else { "•••" },
                [52, 57, 61],
            );
            draw_design_rect(canvas, cx - 13, cy + 12, 26, 3, 1, [125, 131, 136], 255);
        }
        7 | 18 => {
            draw_design_rect(canvas, cx - 24, cy - 20, 48, 40, 8, [129, 135, 140], 255);
            draw_design_rect(canvas, cx - 18, cy - 14, 36, 28, 4, [42, 47, 51], 255);
            if index == 7 {
                for (x1, y1, x2, y2) in [
                    (cx - 20, cy - 17, cx - 10, cy - 17),
                    (cx - 20, cy - 17, cx - 20, cy - 7),
                    (cx + 20, cy - 17, cx + 10, cy - 17),
                    (cx + 20, cy - 17, cx + 20, cy - 7),
                    (cx - 20, cy + 17, cx - 10, cy + 17),
                    (cx - 20, cy + 17, cx - 20, cy + 7),
                    (cx + 20, cy + 17, cx + 10, cy + 17),
                    (cx + 20, cy + 17, cx + 20, cy + 7),
                ] {
                    design_line(canvas, x1, y1, x2, y2, paper, 2);
                }
                design_circle(canvas, cx, cy, 9, [196, 201, 205]);
                design_circle(canvas, cx, cy, 5, [73, 78, 82]);
            } else {
                draw_design_rect(canvas, cx - 14, cy + 2, 28, 9, 3, [73, 151, 93], 255);
                design_line(canvas, cx - 17, cy + 12, cx - 3, cy - 4, [239, 191, 81], 5);
                design_line(canvas, cx - 3, cy - 4, cx + 2, cy + 2, [239, 191, 81], 5);
                design_line(canvas, cx + 2, cy + 2, cx + 15, cy - 12, [99, 161, 219], 5);
            }
        }
        8 | 23 => {
            draw_design_rect(canvas, cx - 25, cy - 21, 50, 42, 7, [46, 49, 52], 255);
            draw_design_text(
                canvas,
                cx - 18,
                cy - 8,
                if index == 8 { "!" } else { ">_" },
                color,
            );
            draw_design_rect(canvas, cx - 17, cy + 10, 33, 2, 1, [111, 116, 121], 255);
        }
        10 => {
            draw_design_text(canvas, cx - 12, cy - 22, "B", [44, 148, 255]);
            design_line(
                canvas,
                cx - 10,
                cy - 20,
                cx + 10,
                cy + 19,
                [44, 148, 255],
                3,
            );
            design_line(
                canvas,
                cx - 10,
                cy + 20,
                cx + 10,
                cy - 19,
                [44, 148, 255],
                3,
            );
        }
        11 => {
            design_circle(canvas, cx, cy - 16, 8, [171, 176, 180]);
            design_circle(canvas, cx - 17, cy + 13, 8, [171, 176, 180]);
            design_circle(canvas, cx + 17, cy + 13, 8, [171, 176, 180]);
            design_line(canvas, cx, cy - 6, cx, cy + 17, [171, 176, 180], 5);
            design_line(canvas, cx - 17, cy + 1, cx + 17, cy + 1, [171, 176, 180], 4);
        }
        13 => {
            design_circle(canvas, cx, cy, 23, [81, 85, 89]);
            design_circle(canvas, cx, cy, 18, [34, 38, 42]);
            design_line(canvas, cx - 13, cy, cx + 14, cy, color, 4);
            design_line(canvas, cx + 14, cy, cx + 4, cy - 10, color, 4);
            design_line(canvas, cx + 14, cy, cx + 4, cy + 10, color, 4);
        }
        14 => {
            for (offset, shade) in [
                (-18isize, [241, 74, 101]),
                (-9, [248, 162, 62]),
                (0, [238, 216, 63]),
                (9, [87, 190, 110]),
                (18, [64, 154, 237]),
            ] {
                let offset_x = (cx as isize - 22 + offset) as usize;
                draw_design_rect(canvas, offset_x, cy - 15, 15, 31, 8, shade, 255);
            }
            design_circle(canvas, cx, cy, 5, [35, 38, 41]);
        }
        15 => {
            design_circle(canvas, cx, cy, 22, [47, 163, 145]);
            design_circle(canvas, cx, cy, 15, [30, 39, 41]);
            design_line(canvas, cx, cy, cx, cy - 10, paper, 3);
            design_line(canvas, cx, cy, cx + 10, cy + 4, paper, 3);
            design_line(canvas, cx - 25, cy - 21, cx - 25, cy - 8, color, 3);
            design_line(canvas, cx - 25, cy - 21, cx - 12, cy - 21, color, 3);
        }
        16 => {
            design_circle(canvas, cx, cy, 21, [76, 80, 84]);
            design_circle(canvas, cx, cy, 14, [34, 38, 42]);
            design_line(
                canvas,
                cx - 17,
                cy + 17,
                cx + 18,
                cy - 18,
                [236, 191, 54],
                5,
            );
            design_line(canvas, cx - 22, cy, cx + 22, cy, [231, 234, 237], 1);
            design_line(canvas, cx, cy - 22, cx, cy + 22, [231, 234, 237], 1);
        }
        17 => {
            design_circle(canvas, cx, cy - 6, 18, [241, 214, 121]);
            draw_design_rect(canvas, cx - 8, cy + 7, 16, 12, 3, [203, 169, 82], 255);
            draw_design_rect(canvas, cx - 6, cy + 21, 12, 3, 1, [171, 143, 73], 255);
            design_line(canvas, cx - 27, cy - 5, cx - 21, cy - 5, color, 2);
            design_line(canvas, cx + 21, cy - 5, cx + 27, cy - 5, color, 2);
        }
        19 => {
            draw_design_rect(canvas, cx - 19, cy - 24, 38, 49, 4, paper, 255);
            draw_design_rect(canvas, cx - 12, cy - 13, 23, 2, 1, [135, 141, 146], 255);
            draw_design_rect(canvas, cx - 12, cy - 4, 23, 2, 1, [135, 141, 146], 255);
            draw_design_rect(canvas, cx - 12, cy + 5, 23, 2, 1, [135, 141, 146], 255);
            draw_design_rect(canvas, cx - 12, cy + 14, 16, 2, 1, [135, 141, 146], 255);
        }
        20 => {
            draw_design_rect(canvas, cx - 22, cy - 22, 44, 44, 8, [78, 153, 222], 255);
            design_circle(canvas, cx, cy - 10, 3, paper);
            draw_design_rect(canvas, cx - 2, cy - 3, 4, 20, 2, paper, 255);
        }
        21 => {
            draw_design_rect(canvas, cx - 26, cy - 20, 52, 40, 5, [52, 56, 60], 255);
            for key in 0..7 {
                let key_x = cx - 24 + key * 7;
                draw_design_rect(canvas, key_x, cy - 17, 6, 34, 1, paper, 255);
            }
            for key in [4, 11, 25, 32, 39] {
                draw_design_rect(canvas, cx - 24 + key, cy - 17, 4, 19, 1, [42, 46, 49], 255);
            }
        }
        22 => {
            draw_design_rect(canvas, cx - 25, cy - 22, 50, 44, 6, [90, 151, 199], 255);
            design_circle(canvas, cx + 13, cy - 11, 5, [246, 209, 94]);
            design_line(canvas, cx - 20, cy + 15, cx - 5, cy - 1, [99, 186, 126], 7);
            design_line(canvas, cx - 5, cy - 1, cx + 5, cy + 10, [99, 186, 126], 7);
            design_line(canvas, cx + 5, cy + 10, cx + 16, cy - 1, [99, 186, 126], 7);
            design_line(canvas, cx + 16, cy - 1, cx + 22, cy + 15, [99, 186, 126], 7);
        }
        26 => {
            for radius in [10, 20, 30] {
                design_wifi_arc(canvas, cx, cy + 15, radius, color);
            }
            design_circle(canvas, cx, cy + 15, 4, color);
        }
        _ => {
            draw_design_rect(canvas, cx - 24, cy - 20, 48, 40, 6, [45, 50, 54], 255);
            draw_design_text(canvas, cx - 13, cy - 8, UTILITY_MARKS[index], color);
            design_line(
                canvas,
                cx - 18,
                cy + 13,
                cx + 18,
                cy + 13,
                [135, 142, 147],
                2,
            );
        }
    }
}

fn design_circle(canvas: &mut Canvas<'_>, x: usize, y: usize, radius: usize, color: [u8; 3]) {
    let (screen_x, screen_y) = design_to_screen(canvas.info, x, y);
    let (render_width, _, _, _) = design_render_geometry(canvas.info.width, canvas.info.height);
    let scaled_radius = (radius * render_width / DESIGN_WIDTH).max(1);
    canvas.circle(screen_x, screen_y, scaled_radius, color);
}

fn design_line(
    canvas: &mut Canvas<'_>,
    x1: usize,
    y1: usize,
    x2: usize,
    y2: usize,
    color: [u8; 3],
    thickness: usize,
) {
    let (screen_x1, screen_y1) = design_to_screen(canvas.info, x1, y1);
    let (screen_x2, screen_y2) = design_to_screen(canvas.info, x2, y2);
    let (render_width, _, _, _) = design_render_geometry(canvas.info.width, canvas.info.height);
    canvas.line(
        screen_x1,
        screen_y1,
        screen_x2,
        screen_y2,
        color,
        (thickness * render_width / DESIGN_WIDTH).max(1),
    );
}

fn design_wifi_arc(canvas: &mut Canvas<'_>, cx: usize, cy: usize, width: usize, color: [u8; 3]) {
    let mut previous = None;
    for step in 0..=12 {
        let x_offset = step * width / 12;
        let normalized = (step as isize - 6).unsigned_abs();
        let y_offset = normalized * width / 12;
        let point = (cx - width / 2 + x_offset, cy - y_offset);
        if let Some((x, y)) = previous {
            design_line(canvas, x, y, point.0, point.1, color, 3);
        }
        previous = Some(point);
    }
}

fn draw_utility_detail(canvas: &mut Canvas<'_>, index: usize) {
    let name = UTILITY_NAMES[index];
    let color = UTILITY_COLORS[index];
    draw_design_rect(canvas, 34, 30, 120, 42, 13, [43, 46, 50], 255);
    draw_design_text(canvas, 58, 42, "‹ 返回", [235, 239, 242]);

    draw_design_rect(canvas, 220, 120, 1000, 620, 28, [24, 27, 30], 255);
    draw_design_rect(canvas, 264, 170, 100, 100, 22, [40, 43, 46], 255);
    let (mark_x, mark_y) = design_to_screen(canvas.info, 314, 203);
    let mark = UTILITY_MARKS[index];
    let mark_width = canvas.text_width(mark, 3);
    canvas.text(
        mark_x.saturating_sub(mark_width / 2),
        mark_y,
        mark,
        3,
        color,
    );
    draw_design_text(canvas, 402, 180, name, [244, 246, 248]);
    draw_design_text(canvas, 402, 218, utility_category(index), [158, 165, 172]);

    draw_design_rect(canvas, 264, 310, 910, 1, 0, [81, 85, 90], 255);
    draw_design_text(canvas, 286, 348, utility_status(index), color);
    draw_design_text(
        canvas,
        286,
        398,
        utility_detail_line(index),
        [211, 216, 221],
    );
    let runtime_line = match index {
        2 => storage::capacity_sectors().map(|sectors| {
            alloc::format!(
                "数据盘容量：{} MiB；FAT16：{}",
                sectors.saturating_mul(512) / (1024 * 1024),
                if storage::filesystem_ready() {
                    "已挂载"
                } else {
                    "不可用"
                }
            )
        }),
        5 => Some(alloc::format!(
            "可用内存：{} MiB；运行时间：{} 秒",
            USABLE_MEMORY_MIB.load(Ordering::Relaxed),
            interrupts::ticks() / interrupts::TICKS_PER_SECOND
        )),
        20 => Some(alloc::format!(
            "可用内存：{} MiB；启动时间：{} 秒",
            USABLE_MEMORY_MIB.load(Ordering::Relaxed),
            interrupts::ticks() / interrupts::TICKS_PER_SECOND
        )),
        26 => network::mac_address().map(|mac| {
            alloc::format!(
                "MAC：{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}；TX/RX：{}/{}",
                mac[0],
                mac[1],
                mac[2],
                mac[3],
                mac[4],
                mac[5],
                network::tx_frames(),
                network::rx_frames()
            )
        }),
        _ => None,
    };
    draw_design_text(
        canvas,
        286,
        438,
        runtime_line
            .as_deref()
            .unwrap_or_else(|| utility_capability_line(index)),
        [170, 177, 184],
    );
    draw_design_text(
        canvas,
        286,
        498,
        if utility_destination(index).is_some() {
            "此工具已连接到可运行的桌面应用。"
        } else {
            "此内核尚未接入对应功能或硬件，不会伪造运行状态。"
        },
        [143, 151, 158],
    );

    if let Some(action) = utility_action_label(index) {
        draw_design_rect(canvas, 264, 636, 204, 52, 16, color, 255);
        let (x, y) = design_to_screen(canvas.info, 366, 652);
        let text_width = canvas.text_width(action, 1);
        canvas.text(x.saturating_sub(text_width / 2), y, action, 1, [20, 23, 26]);
    }
}

fn utility_category(index: usize) -> &'static str {
    match index {
        0 | 19 => "文本与文稿",
        2 | 15 => "存储",
        5 | 20 => "系统",
        8 | 23 => "开发者工具",
        11 => "辅助功能",
        26 => "网络",
        _ => "系统工具",
    }
}

fn utility_status(index: usize) -> &'static str {
    match index {
        0 | 19 => "可用 · Rust 桌面应用",
        2 if storage::capacity_sectors().is_some() => "已连接 · VirtIO 块设备",
        2 => "未连接 · 找不到 VirtIO 块设备",
        5 | 20 => "可用 · 正在读取内核状态",
        8 | 23 => "可用 · 串口命令行",
        11 => "可用 · 打开系统设置",
        22 => "可用 · 打开文件管理器",
        26 if network::mac_address().is_some() => "已连接 · VirtIO 以太网",
        26 => "未连接 · 找不到 VirtIO 网卡",
        4 => "可用 · 返回桌面",
        _ => "尚不可用 · 所需驱动或服务未实现",
    }
}

fn utility_detail_line(index: usize) -> &'static str {
    match index {
        0 => "便笺内容保存在 NOTE.TXT，可通过数据盘在重启后恢复。",
        2 if storage::filesystem_ready() => "FAT16 数据卷已挂载，可在文件管理器中查看文件。",
        2 => "数据盘容量与 FAT16 文件系统状态可在此查看。",
        5 => "内核可用内存以启动器提供的内存映射为准。",
        8 | 23 => "串口终端支持 help、disk、net、note 和 writer 等命令。",
        11 => "可用的辅助设置包括浅色/深色外观与基础界面控制。",
        19 => "文本编辑器保存至 DOCUMENT.TXT。",
        20 => "系统信息来自当前启动器、内存映射和已初始化的 VirtIO 设备。",
        22 => "文件预览通过文件管理器访问已挂载数据卷。",
        26 => "当前驱动提供以太网帧收发；尚无 IP、TCP、DNS 或 HTTP。",
        _ => "此工具的界面入口已提供，具体功能仍待相应系统服务。",
    }
}

fn utility_capability_line(index: usize) -> &'static str {
    match index {
        2 => "支持状态：扇区读写、FAT16 根目录与文本文件",
        5 => "CPU 百分比、进程列表和调度统计尚未实现",
        8 | 23 => "当前终端由 COM1 串口提供，不是独立的窗口终端",
        20 => "显示适配器：帧缓冲；内核：x86_64 Rust",
        26 => "仅链路层；网页浏览与互联网连接尚未实现",
        _ => "仅展示当前内核中确实已接通的能力",
    }
}

fn utility_destination(index: usize) -> Option<DesktopView> {
    match index {
        0 => Some(DesktopView::Notes),
        2 | 22 => Some(DesktopView::Files),
        4 => Some(DesktopView::Home),
        6 | 19 => Some(DesktopView::Writer),
        11 => Some(DesktopView::Settings),
        _ => None,
    }
}

fn utility_action_label(index: usize) -> Option<&'static str> {
    utility_destination(index).map(|view| match view {
        DesktopView::Notes => "打开便笺",
        DesktopView::Files => "打开文件管理器",
        DesktopView::Home => "返回桌面",
        DesktopView::Writer => "打开文稿",
        DesktopView::Settings => "打开系统设置",
        _ => "打开",
    })
}

fn draw_design_text(canvas: &mut Canvas<'_>, x: usize, y: usize, text: &str, color: [u8; 3]) {
    let (screen_x, screen_y) = design_to_screen(canvas.info, x, y);
    canvas.text(screen_x, screen_y, text, 1, color);
}

fn draw_design_text_bytes(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    text: &[u8],
    color: [u8; 3],
) {
    let (screen_x, screen_y) = design_to_screen(canvas.info, x, y);
    canvas.text_bytes(screen_x, screen_y, text, 1, color);
}

fn draw_design_wrapped_bytes(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    text: &[u8],
    columns: usize,
    line_height: usize,
    max_lines: usize,
    color: [u8; 3],
) {
    for (line, chunk) in text.chunks(columns).take(max_lines).enumerate() {
        draw_design_text_bytes(canvas, x, y + line * line_height, chunk, color);
    }
}

fn draw_design_number(canvas: &mut Canvas<'_>, x: usize, y: usize, value: u8, color: [u8; 3]) {
    let mut digits = [0; 3];
    let mut number = value;
    let mut length = 0;
    loop {
        digits[digits.len() - 1 - length] = b'0' + number % 10;
        length += 1;
        number /= 10;
        if number == 0 {
            break;
        }
    }
    draw_design_text_bytes(canvas, x, y, &digits[digits.len() - length..], color);
}

fn draw_design_rect(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    radius: usize,
    color: [u8; 3],
    alpha: u8,
) {
    let (screen_x, screen_y) = design_to_screen(canvas.info, x, y);
    let (right, bottom) = design_to_screen(canvas.info, x + width, y + height);
    canvas.rounded_rect(
        screen_x,
        screen_y,
        right.saturating_sub(screen_x).max(1),
        bottom.saturating_sub(screen_y).max(1),
        radius,
        color,
        alpha,
    );
}

fn draw_design_overlays(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let ink = [48, 56, 47];
    let muted = [102, 111, 100];
    let accent = [82, 109, 78];
    match state.view {
        DesktopView::Tasks => {},
        DesktopView::Browser => {
            draw_design_text(canvas, 320, 94, "输入网址或搜索", muted);
            draw_design_text(canvas, 1184, 94, "打开", [255, 255, 255]);
            draw_design_text(canvas, 140, 180, "浏览器", ink);
            draw_design_text(canvas, 140, 252, "新建标签页", ink);
            draw_design_text(canvas, 140, 306, "历史记录", ink);
            draw_design_text(canvas, 140, 360, "书签", ink);
            if state.browser_url_length > 0 {
                draw_design_text_bytes(
                    canvas,
                    326,
                    94,
                    &state.browser_url[..state.browser_url_length],
                    ink,
                );
            }
            draw_design_text(canvas, 560, 474, "CreamOS 浏览器预览", ink);
            draw_design_text(canvas, 535, 510, "网页加载和互联网协议栈尚未实现", muted);
            draw_design_text(canvas, 560, 548, "网络设备状态：", muted);
            draw_design_text(
                canvas,
                690,
                548,
                if network::mac_address().is_some() {
                    "VirtIO 网卡已初始化"
                } else {
                    "未检测到 VirtIO 网卡"
                },
                accent,
            );
            if state.browser_editing {
                let cursor_x = 326
                    + canvas.text_width(
                        core::str::from_utf8(&state.browser_url[..state.browser_url_length])
                            .unwrap_or(""),
                        1,
                    );
                draw_design_rect(canvas, cursor_x, 92, 1, 21, 0, ink, 255);
            }
        }
        DesktopView::Writer => {
            draw_design_text(canvas, 292, 88, "文件", ink);
            draw_design_text(canvas, 354, 88, "编辑", ink);
            draw_design_text(canvas, 418, 88, "格式", ink);
            draw_design_text(canvas, 1218, 88, "保存", [255, 255, 255]);
            if state.document_length > 0 || state.document_editing {
                draw_design_rect(canvas, 418, 300, 722, 500, 0, [255, 255, 255], 255);
                draw_design_text(canvas, 426, 320, "无标题文稿", ink);
                if state.document_length == 0 {
                    draw_design_text(canvas, 426, 378, "在此处输入文稿内容", muted);
                } else {
                    for (line, text) in state.document[..state.document_length]
                        .chunks(68)
                        .take(18)
                        .enumerate()
                    {
                        draw_design_text_bytes(canvas, 426, 372 + line * 24, text, ink);
                    }
                }
                if state.document_editing {
                    let line = state.document_length / 68;
                    let column = state.document_length % 68;
                    let line_start = line * 68;
                    let cursor_x = 426
                        + canvas.text_width(
                            core::str::from_utf8(&state.document[line_start..line_start + column])
                                .unwrap_or(""),
                            1,
                        );
                    draw_design_rect(canvas, cursor_x, 372 + line * 24, 1, 20, 0, accent, 255);
                }
            } else {
                draw_design_text(canvas, 426, 354, "点击页面开始编辑", muted);
            }
        }
        DesktopView::Calculator => {
            draw_design_text(canvas, 642, 142, "计算器", ink);
            let display = if state.calculator_error {
                "错误"
            } else if state.calculator_length == 0 {
                "0"
            } else {
                core::str::from_utf8(&state.calculator_display[..state.calculator_length])
                    .unwrap_or("?")
            };
            draw_design_text(canvas, 828, 268, display, ink);
            for (row, keys) in ["789/", "456*", "123-", "0.=+"].into_iter().enumerate() {
                for (column, key) in keys.bytes().enumerate() {
                    let label = match key {
                        b'/' => "÷",
                        b'*' => "×",
                        b'0' => "0",
                        b'.' => ".",
                        b'=' => "=",
                        b'+' => "+",
                        b'-' => "-",
                        _ => "?",
                    };
                    let x = 520 + column * 104 + 44;
                    let y = 372 + row * 92;
                    let (screen_x, screen_y) = design_to_screen(canvas.info, x, y);
                    let text_width = canvas.text_width(label, 1);
                    canvas.text(
                        screen_x.saturating_sub(text_width / 2),
                        screen_y,
                        label,
                        1,
                        ink,
                    );
                }
            }
            draw_design_text(canvas, 602, 732, "0", ink);
            draw_design_text(canvas, 810, 732, "=", [255, 255, 255]);
        }
        DesktopView::Calendar => {
            draw_design_text(canvas, 204, 106, "11月", ink);
            for (column, weekday) in ["日", "一", "二", "三", "四", "五", "六"]
                .into_iter()
                .enumerate()
            {
                draw_design_text(canvas, 238 + column * 94, 278, weekday, muted);
            }
            draw_design_rect(canvas, 392, 480, 84, 74, 16, [232, 233, 227], 255);
            let selected_index = usize::from(state.calendar_day.saturating_sub(1)).min(30);
            let selected_x = 204 + selected_index % 7 * 94;
            let selected_y = 300 + selected_index / 7 * 90;
            draw_design_rect(canvas, selected_x, selected_y, 84, 74, 16, accent, 255);
            for day in 1u8..=31 {
                let index = usize::from(day - 1);
                let x = 246 + index % 7 * 94;
                let y = 326 + index / 7 * 90;
                let color = if day == state.calendar_day {
                    [255, 255, 255]
                } else {
                    ink
                };
                draw_design_number(canvas, x, y, day, color);
            }
            draw_design_text(canvas, 964, 246, "日期", ink);
            draw_design_text(canvas, 964, 342, "已选择", muted);
            draw_design_number(canvas, 964, 374, state.calendar_day, accent);
        }
        DesktopView::QuickSettings => {
            draw_design_text(
                canvas,
                1050,
                208,
                if state.wifi_enabled {
                    "Wi-Fi 已开启"
                } else {
                    "Wi-Fi 关闭"
                },
                ink,
            );
            draw_design_text(
                canvas,
                1240,
                208,
                if state.bluetooth_enabled {
                    "蓝牙已开启"
                } else {
                    "蓝牙关闭"
                },
                ink,
            );
            draw_design_text(
                canvas,
                1050,
                292,
                if state.focus_mode {
                    "专注模式已开启"
                } else {
                    "专注模式关闭"
                },
                muted,
            );
            draw_design_text(
                canvas,
                1240,
                292,
                if state.dark_theme {
                    "深色外观"
                } else {
                    "浅色外观"
                },
                muted,
            );
            draw_design_rect(
                canvas,
                1024,
                357,
                368 * usize::from(state.brightness) / 100,
                28,
                14,
                accent,
                255,
            );
            draw_design_rect(
                canvas,
                1024,
                432,
                368 * usize::from(state.volume) / 100,
                28,
                14,
                accent,
                255,
            );
            draw_design_text(canvas, 1060, 397, "亮度", ink);
            draw_design_text(canvas, 1060, 472, "音量", ink);
            draw_design_text(
                canvas,
                1050,
                620,
                if network::mac_address().is_some() {
                    "VirtIO 以太网已初始化"
                } else {
                    "未检测到网卡"
                },
                muted,
            );
        }
        DesktopView::Settings => {
            draw_design_text(canvas, 445, 178, "外观与个性化", ink);
            draw_design_text(
                canvas,
                445,
                204,
                if state.dark_theme {
                    "当前：深色模式"
                } else {
                    "当前：浅色模式"
                },
                accent,
            );
            draw_design_text(canvas, 516, 344, "浅色", ink);
            draw_design_text(canvas, 782, 344, "深色", ink);
            draw_design_text(canvas, 1052, 344, "自动", ink);
            draw_design_rect(
                canvas,
                if state.dark_theme { 714 } else { 445 },
                338,
                90,
                28,
                14,
                accent,
                54,
            );
        }
        DesktopView::Files => {
            draw_design_text(
                canvas,
                446,
                178,
                if storage::filesystem_ready() {
                    "数据盘 /"
                } else {
                    "请连接空白 VirtIO 数据盘"
                },
                ink,
            );
            let mut files = [storage::FileInfo::empty(); 12];
            match storage::list_files(&mut files) {
                Ok(count) => {
                    if count == 0 {
                        draw_design_text(canvas, 446, 222, "文件夹为空", muted);
                    }
                    for (index, file) in files.iter().take(count).enumerate() {
                        let name =
                            core::str::from_utf8(&file.name[..file.name_length]).unwrap_or("?");
                        let line = alloc::format!("{name}    {} B", file.size);
                        draw_design_text(canvas, 446, 222 + index * 36, &line, ink);
                    }
                }
                Err(error) => draw_design_text(canvas, 446, 222, error, muted),
            }
        }
        DesktopView::Notes => {
            if state.note_length > 0 || state.note_editing {
                draw_design_rect(canvas, 810, 340, 480, 400, 0, [244, 243, 234], 255);
                if state.note_length == 0 {
                    draw_design_text(canvas, 830, 360, "输入便笺内容", muted);
                } else {
                    draw_design_wrapped_bytes(
                        canvas,
                        830,
                        360,
                        &state.note[..state.note_length],
                        52,
                        24,
                        12,
                        ink,
                    );
                }
                if state.note_editing {
                    let line = state.note_length / 52;
                    let column = state.note_length % 52;
                    let line_start = line * 52;
                    let cursor_x = 830
                        + canvas.text_width(
                            core::str::from_utf8(&state.note[line_start..line_start + column])
                                .unwrap_or(""),
                            1,
                        );
                    draw_design_rect(canvas, cursor_x, 358 + line * 24, 1, 20, 0, accent, 255);
                }
            }
            draw_design_text(canvas, 830, 760, "按回车保存到 NOTE.TXT", muted);
        }
        DesktopView::Home => {
            draw_design_rect(canvas, 344, 10, 112, 38, 15, [255, 255, 255], 255);
            draw_design_text(canvas, 360, 20, "工具中心", ink);
        }
        DesktopView::Login | DesktopView::Terminal => {}
        DesktopView::Utilities => {}
    }
}

fn draw_status_bar(
    canvas: &mut Canvas<'_>,
    width: usize,
    scale: usize,
    state: &DesktopState,
    panel: [u8; 3],
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
) {
    canvas.rounded_rect(0, 0, width, 42 * scale, 0, panel, 145);
    canvas.rounded_rect(
        18 * scale,
        6 * scale,
        116 * scale,
        30 * scale,
        12 * scale,
        panel,
        188,
    );
    canvas.circle(25 * scale, 21 * scale, 3 * scale, accent);
    canvas.text(28 * scale, 12 * scale, "CreamOS", scale, ink);
    for (index, label) in ["桌面", "文件", "便笺", "设置"].into_iter().enumerate() {
        let x = 164 * scale + index * 54 * scale;
        let active = matches!(
            (index, state.view),
            (0, DesktopView::Home)
                | (1, DesktopView::Files)
                | (2, DesktopView::Notes)
                | (3, DesktopView::Settings)
        );
        if active {
            canvas.rounded_rect(
                x.saturating_sub(8 * scale),
                7 * scale,
                48 * scale,
                28 * scale,
                10 * scale,
                panel,
                120,
            );
        }
        let utilities_x = 384 * scale;
        let utilities_active = state.view == DesktopView::Utilities;
        if utilities_active {
            canvas.rounded_rect(
                utilities_x.saturating_sub(8 * scale),
                7 * scale,
                72 * scale,
                28 * scale,
                10 * scale,
                panel,
                120,
            );
        }
        canvas.text(
            utilities_x,
            12 * scale,
            "工具中心",
            scale,
            if utilities_active { ink } else { muted },
        );
        canvas.text(
            x,
            12 * scale,
            label,
            scale,
            if active { ink } else { muted },
        );
    }

    let status_x = width.saturating_sub(168 * scale);
    let status_y = 21 * scale;
    draw_wifi_icon(
        canvas,
        status_x,
        status_y,
        10 * scale,
        if state.wifi_enabled { accent } else { muted },
    );
    draw_volume_icon(canvas, status_x + 28 * scale, status_y, 9 * scale, muted);
    canvas.text(
        status_x + 46 * scale,
        12 * scale,
        if state.dark_theme { "深色" } else { "浅色" },
        scale,
        accent,
    );
    canvas.rounded_rect(
        status_x + 102 * scale,
        13 * scale,
        20 * scale,
        10 * scale,
        3 * scale,
        muted,
        255,
    );
    canvas.rounded_rect(
        status_x + 122 * scale,
        16 * scale,
        3 * scale,
        4 * scale,
        1 * scale,
        muted,
        255,
    );
    canvas.rounded_rect(
        status_x + 104 * scale,
        15 * scale,
        13 * scale,
        6 * scale,
        1 * scale,
        accent,
        255,
    );
}

fn theme_background(dark_theme: bool) -> ([u8; 3], [u8; 3], [u8; 3], [u8; 3]) {
    if dark_theme {
        ([15, 25, 68], [48, 65, 142], [15, 50, 117], [73, 99, 202])
    } else {
        (
            [248, 246, 239],
            [227, 221, 207],
            [237, 232, 221],
            [219, 211, 194],
        )
    }
}

fn draw_note_text(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    window_width: usize,
    scale: usize,
    state: &DesktopState,
    ink: [u8; 3],
    muted: [u8; 3],
) {
    if state.note_length == 0 {
        canvas.text(
            x + 24 * scale,
            y + 78 * scale,
            "你的便笺会显示在这里",
            scale,
            muted,
        );
    } else {
        let columns = (window_width.saturating_sub(48 * scale) / (6 * scale)).max(1);
        for (line, text) in state.note[..state.note_length]
            .chunks(columns)
            .take(3)
            .enumerate()
        {
            canvas.text_bytes(
                x + 24 * scale,
                y + 78 * scale + line * 16 * scale,
                text,
                scale,
                ink,
            );
        }
    }
}

fn render_note_text(framebuffer: &mut FrameBuffer, info: FrameBufferInfo, state: &mut DesktopState) {
    if state.view != DesktopView::Notes || info.width == 0 || info.height == 0 {
        return;
    }
    let scale = (info.height / 450).clamp(1, 2);
    let (x, y, window_width) = window_origin(info.width, info.height, scale);
    render_clipped(
        framebuffer,
        info,
        state,
        ClipRect::new(
            x + 16 * scale,
            y + 64 * scale,
            x + window_width.saturating_sub(16 * scale),
            y + 218 * scale,
        ),
    );
}

#[derive(Clone, Copy)]
struct ClipRect {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl ClipRect {
    const fn new(left: usize, top: usize, right: usize, bottom: usize) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
}

#[derive(Clone, Copy)]
struct Glyph<'a> {
    width: usize,
    height: usize,
    xmin: i16,
    ymin: i16,
    advance: usize,
    bitmap: &'a [u8],
}

fn atlas_glyph(atlas: &'static [u8], record_size: usize, character: char) -> Glyph<'static> {
    let count = u32::from_le_bytes(atlas[8..12].try_into().unwrap()) as usize;
    let codepoint = character as u32;
    let mut lower = 0;
    let mut upper = count;
    let mut found = None;
    while lower < upper {
        let index = lower + (upper - lower) / 2;
        let start = FONT_HEADER_SIZE + index * record_size;
        let candidate = u32::from_le_bytes(atlas[start..start + 4].try_into().unwrap());
        match codepoint.cmp(&candidate) {
            core::cmp::Ordering::Less => upper = index,
            core::cmp::Ordering::Greater => lower = index + 1,
            core::cmp::Ordering::Equal => {
                found = Some(start);
                break;
            }
        }
    }
    let start = found.unwrap_or_else(|| {
        let mut lower = 0;
        let mut upper = count;
        let fallback = b'?' as u32;
        while lower < upper {
            let index = lower + (upper - lower) / 2;
            let offset = FONT_HEADER_SIZE + index * record_size;
            let candidate = u32::from_le_bytes(atlas[offset..offset + 4].try_into().unwrap());
            if candidate < fallback {
                lower = index + 1;
            } else {
                upper = index;
            }
        }
        FONT_HEADER_SIZE + lower.min(count.saturating_sub(1)) * record_size
    });
    Glyph {
        width: atlas[start + 4] as usize,
        height: atlas[start + 5] as usize,
        xmin: i16::from_le_bytes(atlas[start + 6..start + 8].try_into().unwrap()),
        ymin: i16::from_le_bytes(atlas[start + 8..start + 10].try_into().unwrap()),
        advance: u16::from_le_bytes(atlas[start + 10..start + 12].try_into().unwrap()) as usize,
        bitmap: &atlas[start + 12..start + record_size],
    }
}

/// 设计坐标 → 舞台坐标的映射：stage = (design + offset) * zoom / 1000。
///
/// 窗口内容用非恒等映射绘制，就能让同一个应用在任意窗口尺寸里等比缩放；
/// 桌面层与顶栏始终使用恒等映射。
#[derive(Clone, Copy)]
pub struct Map {
    pub ox: i32,
    pub oy: i32,
    pub zoom: u16,
}

impl Map {
    pub const IDENTITY: Map = Map {
        ox: 0,
        oy: 0,
        zoom: 1000,
    };
}

struct Canvas<'a> {
    /// 离屏图层：所有图元先画在这里，最后一次性合成到帧缓冲。
    surface: &'a mut gfx::Surface,
    info: FrameBufferInfo,
    wallpaper: Wallpaper,
    clip: ClipRect,
    map: Map,
}

impl Canvas<'_> {
    fn pixel(&mut self, x: usize, y: usize, color: [u8; 3]) {
        if x < self.clip.left
            || x >= self.clip.right
            || y < self.clip.top
            || y >= self.clip.bottom
            || x >= self.info.width
            || y >= self.info.height
            || x >= self.surface.width
            || y >= self.surface.height
        {
            return;
        }
        self.surface.set(x, y, color);
    }

    fn blend_pixel(&mut self, x: usize, y: usize, color: [u8; 3], alpha: u8) {
        if alpha == 0
            || x < self.clip.left
            || x >= self.clip.right
            || y < self.clip.top
            || y >= self.clip.bottom
            || x >= self.info.width
            || y >= self.info.height
            || x >= self.surface.width
            || y >= self.surface.height
        {
            return;
        }
        self.surface.blend(x, y, color, alpha);
    }

    fn rounded_rect(
        &mut self,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
        radius: usize,
        color: [u8; 3],
        alpha: u8,
    ) {
        if width == 0 || height == 0 || alpha == 0 {
            return;
        }
        let left = x.max(self.clip.left);
        let top = y.max(self.clip.top);
        let right = x
            .saturating_add(width)
            .min(self.info.width)
            .min(self.clip.right);
        let bottom = y
            .saturating_add(height)
            .min(self.info.height)
            .min(self.clip.bottom);
        if right <= left || bottom <= top {
            return;
        }
        let rect = gfx::RectI::new(left, top, right - left, bottom - top);
        // 全局「不透明度」和「圆角」在这里统一生效：所有面板、卡片、玻璃窗口都经过这里。
        let alpha = style::modulate_alpha(alpha, style::WidgetKind::Panel);
        let radius = style::effective_radius(radius, style::WidgetKind::Panel)
            .min(width / 2)
            .min(height / 2);
        if alpha == 0 {
            return;
        }
        let visuals = style::visuals();
        // 小面积色块或实心面板直接填充；大面积半透明面板交给图层合成器，
        // 这样「模糊 / 阴影 / 液态玻璃」滑块会真实作用到每一个面板上。
        if alpha >= 250 || rect.area() < 2400 {
            self.surface.fill_round_rect(rect, radius, color, alpha);
            return;
        }
        let layer = gfx::LayerStyle {
            radius,
            opacity: alpha,
            tint: color,
            tint_alpha: alpha,
            blur: visuals.blur as usize,
            shadow: if rect.area() >= 20000 {
                visuals.shadow
            } else {
                0
            },
            shadow_offset: 10,
            border: 0,
            sheen: visuals.glass,
        };
        gfx::compose_layer(self.surface, rect, &layer);
    }

    fn background_at(&self, x: usize, y: usize) -> [u8; 3] {
        let width = self.info.width.max(1);
        let height = self.info.height.max(1);
        let source_x = x.saturating_mul(WALLPAPER_WIDTH) / width;
        let source_y = y.saturating_mul(WALLPAPER_HEIGHT) / height;
        let index = (source_y.min(WALLPAPER_HEIGHT - 1) * WALLPAPER_WIDTH
            + source_x.min(WALLPAPER_WIDTH - 1))
            * 3;
        let bytes = self.wallpaper.bytes();
        [bytes[index], bytes[index + 1], bytes[index + 2]]
    }

    fn draw_wallpaper(&mut self) {
        let width = self.info.width.max(1);
        let height = self.info.height.max(1);
        let bytes = self.wallpaper.bytes();
        let top = self.clip.top.min(height);
        let bottom = self.clip.bottom.min(height);
        let left = self.clip.left.min(width);
        let right = self.clip.right.min(width);
        for y in top..bottom {
            let source_y = y.saturating_mul(WALLPAPER_HEIGHT) / height;
            let source_row = source_y.min(WALLPAPER_HEIGHT - 1) * WALLPAPER_WIDTH;
            let mut index = y * self.surface.width + left;
            let source_x_numerator = left.saturating_mul(WALLPAPER_WIDTH);
            let mut source_x = source_x_numerator / width;
            let mut source_x_remainder = source_x_numerator % width;
            let source_x_step = WALLPAPER_WIDTH / width;
            let source_x_remainder_step = WALLPAPER_WIDTH % width;
            for x in left..right {
                let source = (source_row + source_x.min(WALLPAPER_WIDTH - 1)) * 3;
                self.surface.pixels[index] = ((bytes[source] as u32) << 16)
                    | ((bytes[source + 1] as u32) << 8)
                    | bytes[source + 2] as u32;
                index += 1;
                source_x += source_x_step;
                source_x_remainder += source_x_remainder_step;
                if source_x_remainder >= width {
                    source_x += 1;
                    source_x_remainder -= width;
                }
            }
        }
    }

    /// 重建整帧的背景模糊图层（图层合成器的「背板」）。
    fn prepare_blur_cache(&self) {
        gfx::refresh_backdrop(self.surface, style::visuals().blur as usize, self.wallpaper);
    }

    fn blurred_background_at(&self, x: usize, y: usize) -> [u8; 3] {
        gfx::backdrop_at(self.surface, x, y)
    }

    fn circle(&mut self, cx: usize, cy: usize, radius: usize, color: [u8; 3]) {
        let radius_squared = radius * radius;
        let left = cx.saturating_sub(radius).max(self.clip.left);
        let top = cy.saturating_sub(radius).max(self.clip.top);
        let right = cx
            .saturating_add(radius)
            .min(self.info.width)
            .min(self.clip.right);
        let bottom = cy
            .saturating_add(radius)
            .min(self.info.height)
            .min(self.clip.bottom);

        for y in top..bottom {
            for x in left..right {
                let dx = x.abs_diff(cx);
                let dy = y.abs_diff(cy);
                if dx * dx + dy * dy <= radius_squared {
                    self.pixel(x, y, color);
                }
            }
        }
    }

    fn text(&mut self, x: usize, y: usize, text: &str, scale: usize, color: [u8; 3]) {
        let fixed = (self.stage_unit() * scale as i64).max(1);
        if fonts::ttf_active().is_some() {
            // 系统字体已切换到磁盘上的 TTF：正文、标题、大标题都走字形缓存。
            fonts::draw_mixed(self, x, y, text, BODY_FONT_PX, fixed, color);
            return;
        }
        let density = ((fixed + 32768) / 65536).max(1) as usize;
        self.text_with_atlas(
            x,
            y,
            text,
            density,
            color,
            FONT_ATLAS,
            FONT_CELL_SIZE,
            FONT_RECORD_SIZE,
        );
    }

    /// 设计空间 → 屏幕的统一定点缩放（16.16），已含窗口自身的 zoom。
    ///
    /// 位置、尺寸和字号必须共用这一个比例：只要字号单独取整，非 1440x900 的
    /// framebuffer 上就会“位置缩了、字没缩”，行距被压扁、每行都叠在一起。
    fn stage_unit(&self) -> i64 {
        let (stage_scale, _, _) = self.stage();
        (stage_scale * self.map.zoom as i64 / 1000).max(1)
    }

    /// 与 `stage_unit` 同一个密度因子：高分辨率下标题也要跟着放大。
    fn density(&self) -> usize {
        ((self.stage_unit() + 32768) / 65536).max(1) as usize
    }

    fn title_text(&mut self, x: usize, y: usize, text: &str, color: [u8; 3]) {
        let density = self.density();
        if fonts::ttf_active().is_some() {
            fonts::draw_mixed(self, x, y, text, TITLE_FONT_PX, self.stage_unit(), color);
            return;
        }
        self.text_with_atlas(
            x,
            y,
            text,
            density,
            color,
            TITLE_FONT_ATLAS,
            TITLE_FONT_CELL_SIZE,
            TITLE_FONT_RECORD_SIZE,
        );
    }

    fn heading_text(&mut self, x: usize, y: usize, text: &str, color: [u8; 3]) {
        let density = self.density();
        if fonts::ttf_active().is_some() {
            fonts::draw_mixed(self, x, y, text, HEADING_FONT_PX, self.stage_unit(), color);
            return;
        }
        self.text_with_atlas(
            x,
            y,
            text,
            density,
            color,
            HEADING_FONT_ATLAS,
            HEADING_FONT_CELL_SIZE,
            HEADING_FONT_RECORD_SIZE,
        );
    }

    /// 生成一个使用独立映射与裁剪的子画布（窗口内容层）。
    fn sub<'b>(&'b mut self, map: Map, clip: ClipRect) -> Canvas<'b> {
        Canvas {
            surface: &mut *self.surface,
            info: self.info,
            wallpaper: self.wallpaper,
            clip,
            map,
        }
    }

    /// 本帧的统一缩放与居中留边（16.16 定点 + 像素偏移）。
    fn stage(&self) -> (i64, i64, i64) {
        let (scale, offset_x, offset_y) = stage_metrics(self.info.width, self.info.height);
        (scale as i64, offset_x as i64, offset_y as i64)
    }

    fn design_x(&self, x: usize) -> usize {
        let (scale, offset_x, _) = self.stage();
        let stage = (x as i64 + self.map.ox as i64) * self.map.zoom as i64 / 1000;
        (stage.max(0) * scale / 65536 + offset_x).max(0) as usize
    }

    fn design_y(&self, y: usize) -> usize {
        let (scale, _, offset_y) = self.stage();
        let stage = (y as i64 + self.map.oy as i64) * self.map.zoom as i64 / 1000;
        (stage.max(0) * scale / 65536 + offset_y).max(0) as usize
    }

    /// 长度按统一比例缩放：宽度和高度用同一个因子，圆形与图标不会被拉扁。
    fn design_w(&self, width: usize) -> usize {
        let (scale, _, _) = self.stage();
        (width as i64 * self.map.zoom as i64 / 1000 * scale / 65536).max(0) as usize
    }

    fn design_h(&self, height: usize) -> usize {
        self.design_w(height)
    }

    /// 设计坐标下的圆角描边（焦点环用）。
    fn stroke_design(
        &mut self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        radius: usize,
        thickness: usize,
        color: [u8; 3],
        alpha: u8,
    ) {
        let left = self.design_x(x.max(0) as usize);
        let top = self.design_y(y.max(0) as usize);
        let right = self.design_x((x + width).max(0) as usize);
        let bottom = self.design_y((y + height).max(0) as usize);
        let rect = gfx::RectI::new(left, top, right.saturating_sub(left), bottom.saturating_sub(top));
        self.surface
            .stroke_round_rect(rect, self.design_w(radius), color, alpha, thickness.max(1));
    }

    fn design_rect(
        &mut self,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
        radius: usize,
        color: [u8; 3],
        alpha: u8,
    ) {
        self.rounded_rect(
            self.design_x(x),
            self.design_y(y),
            self.design_w(width),
            self.design_h(height),
            self.design_w(radius),
            color,
            alpha,
        );
    }

    /// 设计坐标下的圆。半透明时同样画圆（早期实现退化成圆角矩形，会把图标拉成方块）。
    fn design_circle(&mut self, cx: usize, cy: usize, radius: usize, color: [u8; 3], alpha: u8) {
        let px = self.design_x(cx);
        let py = self.design_y(cy);
        let pr = self.design_w(radius).max(1) as isize;
        if alpha >= 255 {
            self.circle(px, py, pr as usize, color);
            return;
        }
        let r2 = pr * pr;
        let left = (px as isize - pr).max(self.clip.left as isize) as usize;
        let right = ((px as isize + pr) as usize).min(self.info.width).min(self.clip.right);
        let top = (py as isize - pr).max(self.clip.top as isize) as usize;
        let bottom = ((py as isize + pr) as usize).min(self.info.height).min(self.clip.bottom);
        for y in top..bottom {
            for x in left..right {
                let dx = x as isize - px as isize;
                let dy = y as isize - py as isize;
                if dx * dx + dy * dy <= r2 {
                    self.blend_pixel(x, y, color, alpha);
                }
            }
        }
    }

    fn design_text(&mut self, x: usize, y: usize, text: &str, color: [u8; 3]) {
        self.text(self.design_x(x), self.design_y(y), text, 1, color);
    }

    fn design_heading(&mut self, x: usize, y: usize, text: &str, color: [u8; 3]) {
        self.heading_text(self.design_x(x), self.design_y(y), text, color);
    }

    fn design_title(&mut self, x: usize, y: usize, text: &str, scale: usize, color: [u8; 3]) {
        if fonts::ttf_active().is_some() {
            // 必须和其它设计元素用同一套等比变换：design_to_screen 是
            // 非等比、且不带留边偏移的，大时钟会跟日期错位、叠在一起。
            self.title_text(self.design_x(x), self.design_y(y), text, color);
            return;
        }
        self.text_with_atlas(
            self.design_x(x),
            self.design_y(y),
            text,
            scale,
            color,
            TITLE_FONT_ATLAS,
            TITLE_FONT_CELL_SIZE,
            TITLE_FONT_RECORD_SIZE,
        );
    }

    fn design_line(
        &mut self,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        color: [u8; 3],
        thickness: usize,
    ) {
        self.line(
            self.design_x(x0),
            self.design_y(y0),
            self.design_x(x1),
            self.design_y(y1),
            color,
            self.design_w(thickness).max(1),
        );
    }

    fn text_with_atlas(
        &mut self,
        x: usize,
        y: usize,
        text: &str,
        scale: usize,
        color: [u8; 3],
        atlas: &'static [u8],
        cell_size: usize,
        record_size: usize,
    ) {
        let ascent = u16::from_le_bytes(atlas[14..16].try_into().unwrap()) as isize;
        let baseline = y as isize + ascent * scale as isize;
        let mut cursor = x as isize;
        for character in text.chars() {
            let glyph = atlas_glyph(atlas, record_size, character);
            let glyph_x = cursor + glyph.xmin as isize * scale as isize;
            let glyph_y = baseline - (glyph.ymin as isize + glyph.height as isize) * scale as isize;
            for row in 0..glyph.height {
                for column in 0..glyph.width {
                    let coverage = glyph.bitmap[row * cell_size + column];
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let px = glyph_x + (column * scale + dx) as isize;
                            let py = glyph_y + (row * scale + dy) as isize;
                            if px >= 0 && py >= 0 {
                                self.blend_pixel(px as usize, py as usize, color, coverage);
                            }
                        }
                    }
                }
            }
            cursor += glyph.advance as isize * scale as isize;
        }
    }

    fn text_bytes(&mut self, x: usize, y: usize, text: &[u8], scale: usize, color: [u8; 3]) {
        if let Ok(text) = core::str::from_utf8(text) {
            self.text(x, y, text, scale, color);
        } else {
            let mut cursor = x;
            for &character in text {
                self.text(
                    cursor,
                    y,
                    core::str::from_utf8(&[character]).unwrap_or("?"),
                    scale,
                    color,
                );
                cursor += atlas_glyph(FONT_ATLAS, FONT_RECORD_SIZE, '?').advance * scale;
            }
        }
    }

    /// 文本在设计空间里的宽度（用于居中、气泡宽度）。密度因子不影响设计尺寸。
    fn text_width(&self, text: &str, scale: usize) -> usize {
        if fonts::ttf_active().is_some() {
            return fonts::measure_mixed(text, BODY_FONT_PX, (self.stage_unit() * scale as i64).max(1),
            );
        }
        text.chars()
            .map(|character| atlas_glyph(FONT_ATLAS, FONT_RECORD_SIZE, character).advance * scale)
            .sum()
    }

    /// 设计空间（100% 缩放）下的文字宽度，用来做右对齐/居中的布局计算。
    fn design_text_width(&self, text: &str) -> usize {
        // 必须用和真正绘制同一个密度去量，再换算回设计空间（向上取整）：
        // 如果直接用 100% 密度量宽度，和实际画出来的字形宽度会差几个像素，
        // 右对齐时日期就会被时钟压住。
        let unit = self.stage_unit() as usize;
        let screen = self.text_width(text, 1);
        (screen * 65536 + unit - 1) / unit
    }

    fn heading_text_width(&self, text: &str) -> usize {
        if fonts::ttf_active().is_some() {
            return fonts::measure_mixed(text, HEADING_FONT_PX, self.stage_unit());
        }
        text.chars()
            .map(|character| atlas_glyph(HEADING_FONT_ATLAS, HEADING_FONT_RECORD_SIZE, character).advance)
            .sum()
    }

    fn line(
        &mut self,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        color: [u8; 3],
        thickness: usize,
    ) {
        let x0 = x0 as isize;
        let y0 = y0 as isize;
        let x1 = x1 as isize;
        let y1 = y1 as isize;
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut error = dx + dy;
        let (mut x, mut y) = (x0, y0);
        loop {
            let half = (thickness / 2) as isize;
            for offset_y in -half..=half {
                for offset_x in -half..=half {
                    if x + offset_x >= 0 && y + offset_y >= 0 {
                        self.pixel((x + offset_x) as usize, (y + offset_y) as usize, color);
                    }
                }
            }
            if x == x1 && y == y1 {
                break;
            }
            let twice = 2 * error;
            if twice >= dy {
                error += dy;
                x += sx;
            }
            if twice <= dx {
                error += dx;
                y += sy;
            }
        }
    }
}

fn draw_wifi_icon(
    canvas: &mut Canvas<'_>,
    center_x: usize,
    center_y: usize,
    size: usize,
    color: [u8; 3],
) {
    for radius in [size, size * 2 / 3, size / 3] {
        let mut previous = None;
        for step in 0..=8 {
            let offset = -(radius as isize) + (2 * radius * step / 8) as isize;
            let y = center_y as isize + radius as isize / 2
                - offset * offset / (radius as isize).max(1);
            let x = center_x as isize + offset;
            if let Some((old_x, old_y)) = previous {
                if x >= 0 && y >= 0 && old_x >= 0 && old_y >= 0 {
                    canvas.line(
                        old_x as usize,
                        old_y as usize,
                        x as usize,
                        y as usize,
                        color,
                        1,
                    );
                }
            }
            previous = Some((x, y));
        }
    }
    canvas.circle(center_x, center_y + size / 2, (size / 5).max(1), color);
}

fn draw_volume_icon(
    canvas: &mut Canvas<'_>,
    center_x: usize,
    center_y: usize,
    size: usize,
    color: [u8; 3],
) {
    let left = center_x.saturating_sub(size / 2);
    let top = center_y.saturating_sub(size / 3);
    canvas.line(
        left,
        top + size / 3,
        left + size / 4,
        top + size / 3,
        color,
        2,
    );
    canvas.line(
        left + size / 4,
        top + size / 3,
        left + size / 2,
        top,
        color,
        2,
    );
    canvas.line(left + size / 2, top, left + size / 2, top + size, color, 2);
    canvas.line(
        left + size / 2,
        top + size,
        left + size / 4,
        top + size * 2 / 3,
        color,
        2,
    );
    canvas.line(
        left + size / 4,
        top + size * 2 / 3,
        left,
        top + size * 2 / 3,
        color,
        2,
    );
    for inset in [size / 5, size / 2] {
        canvas.line(
            center_x + size / 3,
            center_y.saturating_sub(inset),
            center_x + size / 3 + inset / 2,
            center_y,
            color,
            1,
        );
        canvas.line(
            center_x + size / 3 + inset / 2,
            center_y,
            center_x + size / 3,
            center_y + inset,
            color,
            1,
        );
    }
}

fn draw_home(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    scale: usize,
    state: &DesktopState,
    panel: [u8; 3],
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
) {
    let margin = 24 * scale;
    let widget_width = (width / 3)
        .clamp(250 * scale, 330 * scale)
        .min(width.saturating_sub(margin * 2));
    let widget_height = 244 * scale;
    let widget_x = width.saturating_sub(widget_width + margin);
    let widget_y = 68 * scale;
    canvas.rounded_rect(
        widget_x,
        widget_y,
        widget_width,
        widget_height,
        20 * scale,
        panel,
        164,
    );
    canvas.text(
        widget_x + 18 * scale,
        widget_y + 18 * scale,
        "系统状态",
        scale,
        accent,
    );
    canvas.text(
        widget_x + 18 * scale,
        widget_y + 50 * scale,
        "CreamOS 原生桌面",
        scale,
        ink,
    );
    canvas.text(
        widget_x + 18 * scale,
        widget_y + 82 * scale,
        "Rust 内核 · 早期预览",
        scale,
        muted,
    );
    canvas.rounded_rect(
        widget_x + 18 * scale,
        widget_y + 108 * scale,
        widget_width.saturating_sub(36 * scale),
        1 * scale,
        0,
        muted,
        70,
    );
    canvas.text(
        widget_x + 18 * scale,
        widget_y + 128 * scale,
        "桌面界面",
        scale,
        muted,
    );
    canvas.text(
        widget_x + 18 * scale,
        widget_y + 156 * scale,
        if state.wifi_enabled {
            "Wi-Fi 已开启"
        } else {
            "Wi-Fi 未连接"
        },
        scale,
        muted,
    );
    canvas.text(
        widget_x + 18 * scale,
        widget_y + 184 * scale,
        if storage::capacity_sectors().is_some() {
            "VirtIO 磁盘已连接"
        } else {
            "正在等待存储设备"
        },
        scale,
        muted,
    );

    let hero_width = (width * 3 / 5)
        .max(320 * scale)
        .min(width.saturating_sub(margin * 2));
    let hero_height = 250 * scale;
    let hero_x = margin;
    let hero_y = height.saturating_sub(hero_height) / 2 + 12 * scale;
    canvas.rounded_rect(
        hero_x,
        hero_y,
        hero_width,
        hero_height,
        26 * scale,
        panel,
        148,
    );
    canvas.rounded_rect(
        hero_x + 24 * scale,
        hero_y + 24 * scale,
        42 * scale,
        42 * scale,
        14 * scale,
        accent,
        255,
    );
    draw_home_icon(
        canvas,
        hero_x + 45 * scale,
        hero_y + 45 * scale,
        12 * scale,
        panel,
    );
    canvas.rounded_rect(
        hero_x + 80 * scale,
        hero_y + 34 * scale,
        104 * scale,
        22 * scale,
        11 * scale,
        accent,
        38,
    );
    canvas.text(
        hero_x + 94 * scale,
        hero_y + 37 * scale,
        "RUST DESKTOP",
        scale,
        accent,
    );
    canvas.title_text(hero_x + 40 * scale, hero_y + 86 * scale, "CreamOS", ink);
    canvas.text(
        hero_x + 40 * scale,
        hero_y + 150 * scale,
        "为桌面而生，由 Rust 驱动。",
        scale,
        muted,
    );
    canvas.text(
        hero_x + 40 * scale,
        hero_y + 190 * scale,
        "探索你的新桌面",
        scale,
        accent,
    );
    canvas.text(
        hero_x + 40 * scale,
        hero_y + 218 * scale,
        "快捷控制   文件   便笺   设置",
        scale,
        muted,
    );
    canvas.rounded_rect(
        widget_x + 18 * scale,
        widget_y + 218 * scale,
        8 * scale,
        8 * scale,
        4 * scale,
        accent,
        210,
    );
    canvas.text(
        widget_x + 34 * scale,
        widget_y + 214 * scale,
        if state.note_length == 0 {
            "便笺已就绪"
        } else {
            "有一条便笺"
        },
        scale,
        accent,
    );
}

fn draw_quick_settings(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    scale: usize,
    state: &DesktopState,
    panel: [u8; 3],
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
) {
    let panel_width = (width / 3)
        .clamp(280 * scale, 400 * scale)
        .min(width.saturating_sub(32 * scale));
    let panel_height = (height * 3 / 5)
        .max(380 * scale)
        .min(height.saturating_sub(90 * scale));
    let x = width.saturating_sub(panel_width + 24 * scale);
    let y = 52 * scale;
    canvas.rounded_rect(x, y, panel_width, panel_height, 22 * scale, panel, 174);
    canvas.text(x + 22 * scale, y + 22 * scale, "控制中心", scale, ink);
    canvas.text(x + 22 * scale, y + 52 * scale, "快捷设置", scale, muted);
    draw_toggle(
        canvas,
        x + 22 * scale,
        y + 82 * scale,
        panel_width - 44 * scale,
        scale,
        "无线网络",
        state.wifi_enabled,
        ink,
        muted,
        accent,
    );
    draw_toggle(
        canvas,
        x + 22 * scale,
        y + 130 * scale,
        panel_width - 44 * scale,
        scale,
        "蓝牙",
        state.bluetooth_enabled,
        ink,
        muted,
        accent,
    );
    canvas.text(x + 22 * scale, y + 194 * scale, "音量", scale, ink);
    draw_meter(
        canvas,
        x + 22 * scale,
        y + 210 * scale,
        panel_width - 44 * scale,
        8 * scale,
        state.volume,
        accent,
        muted,
    );
    canvas.text(x + 22 * scale, y + 242 * scale, "亮度", scale, ink);
    draw_meter(
        canvas,
        x + 22 * scale,
        y + 258 * scale,
        panel_width - 44 * scale,
        8 * scale,
        state.brightness,
        accent,
        muted,
    );
    canvas.text(x + 22 * scale, y + 294 * scale, "网络与连接", scale, muted);
    canvas.text(
        x + 22 * scale,
        y + 318 * scale,
        "拖动滑块以调整",
        scale,
        muted,
    );
}

fn draw_window(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    scale: usize,
    panel: [u8; 3],
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
    title: &str,
) {
    let (x, y, window_width) = window_origin(width, height, scale);
    let window_height = (height * 2 / 3)
        .max(280 * scale)
        .min(height.saturating_sub(110 * scale));
    canvas.rounded_rect(x, y, window_width, window_height, 24 * scale, panel, 154);
    canvas.circle(x + 22 * scale, y + 22 * scale, 5 * scale, [218, 123, 112]);
    canvas.circle(x + 38 * scale, y + 22 * scale, 5 * scale, [222, 187, 105]);
    canvas.circle(x + 54 * scale, y + 22 * scale, 5 * scale, [119, 166, 121]);
    canvas.text(x + 76 * scale, y + 14 * scale, title, scale, ink);
    canvas.rounded_rect(
        x + 18 * scale,
        y + 42 * scale,
        window_width - 36 * scale,
        1 * scale,
        1,
        muted,
        90,
    );
    canvas.text(
        x + 24 * scale,
        y + window_height.saturating_sub(30 * scale),
        "按 Esc 或点击红点关闭",
        scale,
        accent,
    );
}

fn window_origin(width: usize, height: usize, scale: usize) -> (usize, usize, usize) {
    let margin = 24 * scale;
    let window_width = (width * 3 / 5)
        .max(300 * scale)
        .min(width.saturating_sub(margin * 2));
    let window_height = (height * 2 / 3)
        .max(280 * scale)
        .min(height.saturating_sub(110 * scale));
    (
        width.saturating_sub(window_width) / 2,
        (height.saturating_sub(window_height)) / 2,
        window_width,
    )
}

fn draw_dock(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    scale: usize,
    state: &DesktopState,
    panel: [u8; 3],
    ink: [u8; 3],
    accent: [u8; 3],
) {
    let (x, y, dock_width, dock_height) = dock_geometry(width, height, scale);
    canvas.rounded_rect(x, y, dock_width, dock_height, 26 * scale, panel, 112);
    let labels = [
        "桌面",
        "文件",
        "便笺",
        "浏览器",
        "文稿",
        "日历",
        "计算器",
        "设置",
    ];
    let colors = [
        [119, 137, 107],
        [137, 119, 177],
        [107, 145, 171],
        [196, 150, 104],
        [93, 150, 193],
        [60, 169, 151],
        [92, 130, 202],
        [113, 144, 129],
    ];
    for (index, label) in labels.into_iter().enumerate() {
        let center = x + dock_width * (index + 1) / 9;
        let active = matches!(
            (index, state.view),
            (0, DesktopView::Home)
                | (1, DesktopView::Files)
                | (2, DesktopView::Notes)
                | (3, DesktopView::Browser)
                | (4, DesktopView::Writer)
                | (5, DesktopView::Calendar)
                | (6, DesktopView::Calculator)
                | (7, DesktopView::Settings)
        );
        canvas.circle(
            center,
            y + 21 * scale,
            if active { 19 * scale } else { 17 * scale },
            if active { accent } else { colors[index] },
        );
        match index {
            0 => draw_home_icon(canvas, center, y + 21 * scale, 9 * scale, panel),
            1 => draw_folder_icon(canvas, center, y + 21 * scale, 10 * scale, panel),
            2 | 4 => draw_note_icon(canvas, center, y + 21 * scale, 9 * scale, panel),
            3 => draw_browser_icon(canvas, center, y + 21 * scale, 10 * scale, panel),
            5 => draw_calendar_icon(canvas, center, y + 21 * scale, 10 * scale, panel),
            6 => draw_calculator_icon(canvas, center, y + 21 * scale, 10 * scale, panel),
            _ => draw_settings_icon(
                canvas,
                center,
                y + 21 * scale,
                10 * scale,
                panel,
                if ink == [48, 56, 47] {
                    [252, 251, 245]
                } else {
                    [48, 54, 69]
                },
            ),
        }
        let label_width = canvas.text_width(label, scale);
        canvas.text(
            center.saturating_sub(label_width / 2),
            y + 48 * scale,
            label,
            scale,
            if active { accent } else { ink },
        );
        if active {
            canvas.rounded_rect(
                center.saturating_sub(3 * scale),
                y + 67 * scale,
                6 * scale,
                3 * scale,
                2 * scale,
                accent,
                255,
            );
        }
    }
}

fn dock_geometry(width: usize, height: usize, scale: usize) -> (usize, usize, usize, usize) {
    let dock_width = (width * 3 / 5)
        .max(540 * scale)
        .min(width.saturating_sub(32 * scale));
    let dock_height = 78 * scale;
    (
        width.saturating_sub(dock_width) / 2,
        height.saturating_sub(dock_height + 14 * scale),
        dock_width,
        dock_height,
    )
}

fn draw_home_icon(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.line(
        cx,
        cy.saturating_sub(size),
        cx.saturating_sub(size),
        cy,
        color,
        2,
    );
    canvas.line(cx, cy.saturating_sub(size), cx + size, cy, color, 2);
    canvas.line(
        cx.saturating_sub(size * 2 / 3),
        cy,
        cx.saturating_sub(size * 2 / 3),
        cy + size,
        color,
        2,
    );
    canvas.line(
        cx + size * 2 / 3,
        cy,
        cx + size * 2 / 3,
        cy + size,
        color,
        2,
    );
    canvas.line(
        cx.saturating_sub(size * 2 / 3),
        cy + size,
        cx + size * 2 / 3,
        cy + size,
        color,
        2,
    );
    canvas.line(cx, cy + size / 3, cx, cy + size, color, 2);
}

fn draw_folder_icon(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    let left = cx.saturating_sub(size);
    let right = cx + size;
    let top = cy.saturating_sub(size / 2);
    let bottom = cy + size / 2;
    canvas.line(left, top, cx.saturating_sub(size / 4), top, color, 2);
    canvas.line(
        cx.saturating_sub(size / 4),
        top,
        cx,
        top + size / 4,
        color,
        2,
    );
    canvas.line(cx, top + size / 4, right, top + size / 4, color, 2);
    canvas.line(right, top + size / 4, right, bottom, color, 2);
    canvas.line(right, bottom, left, bottom, color, 2);
    canvas.line(left, bottom, left, top, color, 2);
}

fn draw_note_icon(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    let left = cx.saturating_sub(size * 2 / 3);
    let right = cx + size * 2 / 3;
    let top = cy.saturating_sub(size);
    let bottom = cy + size;
    canvas.line(left, top, right - size / 3, top, color, 2);
    canvas.line(right - size / 3, top, right, top + size / 3, color, 2);
    canvas.line(right, top + size / 3, right, bottom, color, 2);
    canvas.line(right, bottom, left, bottom, color, 2);
    canvas.line(left, bottom, left, top, color, 2);
    for row in 0..3 {
        let line_y = cy.saturating_sub(size / 3) + row * (size / 3);
        canvas.line(left + 3, line_y, right.saturating_sub(3), line_y, color, 1);
    }
}

fn draw_browser_icon(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.circle(cx, cy, size, color);
    canvas.circle(cx, cy, size.saturating_sub(2), [42, 48, 56]);
    canvas.line(cx - size + 3, cy, cx + size - 3, cy, color, 1);
    canvas.line(cx, cy - size + 3, cx, cy + size - 3, color, 1);
    canvas.line(
        cx - size / 2,
        cy - size + 4,
        cx - size / 2,
        cy + size - 4,
        color,
        1,
    );
    canvas.line(
        cx + size / 2,
        cy - size + 4,
        cx + size / 2,
        cy + size - 4,
        color,
        1,
    );
}

fn draw_calendar_icon(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    let left = cx - size;
    let top = cy - size;
    canvas.rounded_rect(left, top, size * 2, size * 2, 3, color, 255);
    canvas.rounded_rect(
        left + 2,
        top + 5,
        size * 2 - 4,
        size * 2 - 7,
        2,
        [42, 48, 56],
        255,
    );
    for row in 0..2 {
        for column in 0..3 {
            canvas.circle(left + 5 + column * 5, top + 10 + row * 5, 1, color);
        }
    }
}

fn draw_calculator_icon(
    canvas: &mut Canvas<'_>,
    cx: usize,
    cy: usize,
    size: usize,
    color: [u8; 3],
) {
    let left = cx - size;
    let top = cy - size;
    canvas.rounded_rect(left, top, size * 2, size * 2, 3, color, 255);
    canvas.rounded_rect(left + 3, top + 3, size * 2 - 6, 5, 1, [42, 48, 56], 255);
    for row in 0..2 {
        for column in 0..2 {
            canvas.circle(left + 5 + column * 7, top + 12 + row * 6, 2, [42, 48, 56]);
        }
    }
}

fn draw_settings_icon(
    canvas: &mut Canvas<'_>,
    cx: usize,
    cy: usize,
    size: usize,
    color: [u8; 3],
    background: [u8; 3],
) {
    canvas.circle(cx, cy, size, color);
    canvas.circle(cx, cy, size / 2, background);
    for angle in 0..8 {
        let (dx, dy) = match angle {
            0 => (0, -(size as isize)),
            1 => (size as isize * 3 / 4, -(size as isize * 3 / 4)),
            2 => (size as isize, 0),
            3 => (size as isize * 3 / 4, size as isize * 3 / 4),
            4 => (0, size as isize),
            5 => (-(size as isize * 3 / 4), size as isize * 3 / 4),
            6 => (-(size as isize), 0),
            _ => (-(size as isize * 3 / 4), -(size as isize * 3 / 4)),
        };
        let x = cx as isize + dx;
        let y = cy as isize + dy;
        if x >= 0 && y >= 0 {
            canvas.circle(x as usize, y as usize, (size / 5).max(1), color);
        }
    }
}

fn hide_cursor(framebuffer: &mut FrameBuffer, info: FrameBufferInfo, state: &mut DesktopState) {
    if !state.cursor_valid {
        return;
    }
    let bpp = info.bytes_per_pixel;
    let stride = info.stride;
    let width = info.width;
    let height = info.height;
    let pixels = framebuffer.buffer_mut();
    for row in 0..CURSOR_HEIGHT {
        let y = state.cursor_saved_y + row;
        if y >= height {
            continue;
        }
        for column in 0..CURSOR_WIDTH {
            let x = state.cursor_saved_x + column;
            if x >= width {
                continue;
            }
            let target = (y * stride + x) * bpp;
            let source = (row * CURSOR_WIDTH + column) * bpp;
            if target + bpp <= pixels.len() {
                pixels[target..target + bpp]
                    .copy_from_slice(&state.cursor_saved[source..source + bpp]);
            }
        }
    }
    state.cursor_valid = false;
}

fn show_cursor(framebuffer: &mut FrameBuffer, info: FrameBufferInfo, state: &mut DesktopState) {
    let bpp = info.bytes_per_pixel;
    let stride = info.stride;
    let width = info.width;
    let height = info.height;
    let x = state.mouse_x;
    let y = state.mouse_y;
    {
        let pixels = framebuffer.buffer_mut();
        for row in 0..CURSOR_HEIGHT {
            let target_y = y + row;
            for column in 0..CURSOR_WIDTH {
                let target_x = x + column;
                let saved = (row * CURSOR_WIDTH + column) * bpp;
                if target_x < width && target_y < height {
                    let source = (target_y * stride + target_x) * bpp;
                    if source + bpp <= pixels.len() {
                        state.cursor_saved[saved..saved + bpp]
                            .copy_from_slice(&pixels[source..source + bpp]);
                    }
                }
            }
        }
    }
    state.cursor_saved_x = x;
    state.cursor_saved_y = y;
    state.cursor_valid = true;
    let mut writer = FrameWriter {
        pixels: framebuffer.buffer_mut(),
        info,
    };
    draw_cursor(&mut writer, x, y, [250, 250, 248], [24, 28, 40]);
}

/// 直接写帧缓冲的像素目标（光标叠在最终画面上，不进图层）。
struct FrameWriter<'a> {
    pixels: &'a mut [u8],
    info: FrameBufferInfo,
}

impl FrameWriter<'_> {
    fn pixel(&mut self, x: usize, y: usize, color: [u8; 3]) {
        gfx::put_pixel(self.pixels, self.info, x, y, color);
    }
}

/// 让光标绘制既能作用于离屏图层，也能作用于帧缓冲。
trait PixelSink {
    fn put(&mut self, x: usize, y: usize, color: [u8; 3]);
}

impl PixelSink for Canvas<'_> {
    fn put(&mut self, x: usize, y: usize, color: [u8; 3]) {
        self.pixel(x, y, color);
    }
}

impl PixelSink for FrameWriter<'_> {
    fn put(&mut self, x: usize, y: usize, color: [u8; 3]) {
        self.pixel(x, y, color);
    }
}

fn draw_cursor(sink: &mut dyn PixelSink, x: usize, y: usize, ink: [u8; 3], panel: [u8; 3]) {
    const SHAPE: [&[u8]; 12] = [
        b"X",
        b"XX",
        b"X.X",
        b"X..X",
        b"X...X",
        b"X....X",
        b"X.....X",
        b"X......X",
        b"X...XXXX",
        b"X..X",
        b"X.X",
        b"XX",
    ];
    for (row, pixels) in SHAPE.iter().enumerate() {
        for (column, pixel) in pixels.iter().enumerate() {
            if *pixel == b'X' {
                sink.put(x + column, y + row, panel);
                if column > 0 && pixels[column - 1] == b'.' {
                    sink.put(x + column - 1, y + row, ink);
                }
            } else if *pixel == b'.' {
                sink.put(x + column, y + row, ink);
            }
        }
    }
}

fn handle_mouse_event(
    state: &mut DesktopState,
    event: MouseEvent,
    width: usize,
    height: usize,
) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    let old_x = state.mouse_x;
    let old_y = state.mouse_y;
    // 光标是 12x12 的精灵，以左上角 (mouse_x, mouse_y) 为锚点绘制。
    // 可移动范围必须留出整个精灵的尺寸，否则在右/下边缘时 12 列/行里有 11 列/行
    // 落在 framebuffer 之外，只剩 1 像素细条，看起来就像「鼠标不见了」。
    // 把上界收紧到 width-CURSOR_WIDTH / height-CURSOR_HEIGHT，保证光标始终完整可见。
    let max_x = width.saturating_sub(CURSOR_WIDTH) as isize;
    let max_y = height.saturating_sub(CURSOR_HEIGHT) as isize;
    state.mouse_x = (state.mouse_x as isize + event.dx as isize * MOUSE_SENSITIVITY)
        .clamp(0, max_x) as usize;
    state.mouse_y = (state.mouse_y as isize - event.dy as isize * MOUSE_SENSITIVITY)
        .clamp(0, max_y) as usize;
    let (design_x, design_y) = screen_to_design(width, height, state.mouse_x, state.mouse_y);
    ui::set_pointer(design_x, design_y);

    // 设置页滑块 / 应用按钮优先吃掉指针事件：拖动只改预览值。
    if ui::settings_pointer(state, design_x, design_y, event.buttons) {
        return true;
    }

    // 左右键都要在覆盖 mouse_buttons 之前取「上一次」状态，否则
    // was_right_button_down 永远等于 right_button_down，右键永远不会触发。
    let left_button_down = (event.buttons & 1) != 0;
    let was_left_button_down = (state.mouse_buttons & 1) != 0;
    let right_button_down = (event.buttons & 2) != 0;
    let was_right_button_down = (state.mouse_buttons & 2) != 0;
    let clicked = left_button_down && !was_left_button_down;
    state.mouse_buttons = event.buttons;
    wm::set_hover(design_x as i32, design_y as i32);
    if wm::dragging() && left_button_down {
        // 按住标题栏拖动 / 右下角缩放：鼠标移动即重排窗口。
        wm::drag_to(design_x as i32, design_y as i32);
        state.drag_active = true;
    } else {
        state.drag_active = false;
        if !left_button_down {
            wm::end_drag();
        }
        if right_button_down && !was_right_button_down {
            wm::click(state, design_x as i32, design_y as i32, true);
        } else if clicked {
            wm::click(state, design_x as i32, design_y as i32, false);
        }
    }
    old_x != state.mouse_x
        || old_y != state.mouse_y
        || clicked
        || right_button_down && !was_right_button_down
}
fn handle_click(state: &mut DesktopState, width: usize, height: usize) {
    let (design_x, design_y) = screen_to_design(width, height, state.mouse_x, state.mouse_y);
    if state.view == DesktopView::Utilities {
        handle_design_click(state, design_x, design_y);
    } else {
        ui::handle_click(state, design_x, design_y);
    }
    return;
    #[allow(unreachable_code)]
    if state.view == DesktopView::Utilities {
        let (design_x, design_y) = screen_to_design(width, height, state.mouse_x, state.mouse_y);
        handle_design_click(state, design_x, design_y);
        return;
    }

    let scale = (height / 450).clamp(1, 2);
    let (dock_x, dock_y, dock_width, dock_height) = dock_geometry(width, height, scale);
    if state.mouse_y >= dock_y
        && state.mouse_y < dock_y + dock_height
        && state.mouse_x >= dock_x
        && state.mouse_x < dock_x + dock_width
    {
        let index = (((state.mouse_x - dock_x) * 9 + dock_width / 2) / dock_width)
            .saturating_sub(1)
            .min(7);
        state.view = match index {
            0 => DesktopView::Home,
            1 => DesktopView::Files,
            2 => DesktopView::Notes,
            3 => DesktopView::Browser,
            4 => DesktopView::Writer,
            5 => DesktopView::Calendar,
            6 => DesktopView::Calculator,
            _ => DesktopView::Settings,
        };
        state.note_editing = false;
        state.document_editing = false;
        state.browser_editing = false;
        return;
    }

    if state.mouse_y < 42 * scale {
        state.view = if state.mouse_x >= width.saturating_sub(170 * scale) {
            DesktopView::QuickSettings
        } else {
            match state.mouse_x / scale {
                140..=207 => DesktopView::Home,
                208..=261 => DesktopView::Files,
                262..=315 => DesktopView::Notes,
                316..=380 => DesktopView::Settings,
                384..=458 => DesktopView::Utilities,
                _ => return,
            }
        };
        state.note_editing = false;
        return;
    }

    match state.view {
        DesktopView::Home => {}
        DesktopView::Tasks => {}
        DesktopView::QuickSettings => {
            let panel_width = (width / 3)
                .clamp(280 * scale, 400 * scale)
                .min(width.saturating_sub(32 * scale));
            let panel_x = width.saturating_sub(panel_width + 24 * scale);
            let panel_y = 52 * scale;
            let content_x = panel_x + 22 * scale;
            let content_width = panel_width.saturating_sub(44 * scale);
            if state.mouse_x < content_x
                || state.mouse_x >= content_x + content_width
                || state.mouse_y < panel_y
            {
                return;
            }
            let row = (state.mouse_y - panel_y) / (48 * scale);
            match row {
                1 => state.wifi_enabled = !state.wifi_enabled,
                2 => state.bluetooth_enabled = !state.bluetooth_enabled,
                4 => {
                    state.volume = percentage_from_position(
                        state.mouse_x.saturating_sub(content_x),
                        content_width,
                    );
                }
                5 => {
                    state.brightness = percentage_from_position(
                        state.mouse_x.saturating_sub(content_x),
                        content_width,
                    );
                }
                _ => {}
            }
        }
        DesktopView::Files | DesktopView::Notes | DesktopView::Settings => {
            let (x, y, window_width) = window_origin(width, height, scale);
            if state.mouse_x >= x
                && state.mouse_x < x + 70 * scale
                && state.mouse_y >= y
                && state.mouse_y < y + 42 * scale
            {
                state.view = DesktopView::Home;
                state.note_editing = false;
                return;
            }
            if state.view == DesktopView::Notes
                && state.mouse_x >= x + 18 * scale
                && state.mouse_x < x + window_width.saturating_sub(18 * scale)
                && state.mouse_y >= y + 58 * scale
            {
                state.note_editing = true;
            } else if state.view == DesktopView::Settings
                && state.mouse_y >= y + 90 * scale
                && state.mouse_y < y + 160 * scale
            {
                state.dark_theme = !state.dark_theme;
            }
        }
        DesktopView::Browser
        | DesktopView::Writer
        | DesktopView::Calculator
        | DesktopView::Calendar => {
            let (x, y, _) = window_origin(width, height, scale);
            if state.mouse_x >= x
                && state.mouse_x < x + 70 * scale
                && state.mouse_y >= y
                && state.mouse_y < y + 42 * scale
            {
                state.view = DesktopView::Home;
                state.document_editing = false;
                state.browser_editing = false;
                return;
            }
            match state.view {
                DesktopView::Browser => {
                    let (_, y, window_width) = window_origin(width, height, scale);
                    if state.mouse_y >= y + 56 * scale && state.mouse_y < y + 90 * scale {
                        if state.mouse_x < x + window_width.saturating_sub(132 * scale) {
                            state.browser_editing = true;
                        } else {
                            state.browser_editing = false;
                        }
                    }
                }
                DesktopView::Writer => {
                    let (_, y, window_width) = window_origin(width, height, scale);
                    if state.mouse_y >= y + 52 * scale
                        && state.mouse_y < y + 86 * scale
                        && state.mouse_x >= x + window_width.saturating_sub(112 * scale)
                    {
                        state.document_editing = false;
                        match save_document(state) {
                            Ok(()) => {
                                serial::write_str("Saved DOCUMENT.TXT to the FAT data disk.\n")
                            }
                            Err(error) => {
                                serial::write_str("Could not save DOCUMENT.TXT: ");
                                serial::write_str(error);
                                serial::write_str(".\n");
                            }
                        }
                    } else if state.mouse_y >= y + 98 * scale {
                        state.document_editing = true;
                    }
                }
                DesktopView::Calculator => {
                    let (x, y, window_width) = window_origin(width, height, scale);
                    let grid_width = (window_width * 2 / 3).clamp(240 * scale, 360 * scale);
                    let grid_x = x + window_width.saturating_sub(grid_width) / 2;
                    let grid_y = y + 70 * scale;
                    let gap = 8 * scale;
                    let key_width = grid_width.saturating_sub(gap * 3) / 4;
                    let key_height = 48 * scale;
                    let keys = *b"789/456*123-0.=+";
                    if state.mouse_x >= grid_x
                        && state.mouse_x < grid_x + grid_width
                        && state.mouse_y >= grid_y + 60 * scale
                    {
                        let relative_x = state.mouse_x - grid_x;
                        let relative_y = state.mouse_y - (grid_y + 60 * scale);
                        let column = (relative_x / (key_width + gap)).min(3);
                        let row = (relative_y / (key_height + gap)).min(3);
                        if relative_x % (key_width + gap) < key_width
                            && relative_y % (key_height + gap) < key_height
                        {
                            calculator_key(state, keys[row * 4 + column]);
                        }
                    }
                }
                DesktopView::Calendar => {
                    let (x, y, window_width) = window_origin(width, height, scale);
                    let grid_x = x + 22 * scale;
                    let grid_y = y + 116 * scale + 28 * scale;
                    let cell_width = window_width.saturating_sub(44 * scale) / 7;
                    let cell_height = 42 * scale;
                    if state.mouse_x >= grid_x
                        && state.mouse_x < grid_x + cell_width * 7
                        && state.mouse_y >= grid_y
                        && state.mouse_y < grid_y + cell_height * 5
                    {
                        let column = (state.mouse_x - grid_x) / cell_width;
                        let row = (state.mouse_y - grid_y) / cell_height;
                        let day = row * 7 + column + 1;
                        if day <= 30 {
                            state.calendar_day = day as u8;
                        }
                    }
                }
                _ => {}
            }
        }
        DesktopView::Login | DesktopView::Terminal => {}
        DesktopView::Utilities => {}
    }
}

fn handle_design_click(state: &mut DesktopState, x: usize, y: usize) {
    if state.view == DesktopView::Utilities {
        if let Some(selected) = state.utility_selected {
            if (34..154).contains(&x) && (30..72).contains(&y) {
                state.utility_selected = None;
                return;
            }
            if (264..468).contains(&x) && (636..688).contains(&y) {
                if let Some(view) = utility_destination(selected) {
                    state.view = view;
                    state.utility_selected = None;
                    return;
                }
            }
        } else if x < DESIGN_WIDTH && y < DESIGN_HEIGHT {
            let column = x / 205;
            let row = y.saturating_sub(54) / 204;
            if column < 7 && row < 4 {
                let center_x = 96 + column * 205;
                let icon_y = 56 + row * 204;
                if x.abs_diff(center_x) <= 68
                    && (icon_y.saturating_sub(8)..icon_y + 132).contains(&y)
                {
                    let index = row * 7 + column;
                    if index < UTILITY_NAMES.len() {
                        state.utility_selected = Some(index);
                    }
                }
            }
        }
        return;
    }

    if (802..869).contains(&y) && (479..960).contains(&x) {
        let index = if x >= 914 { 7 } else { (x - 479) / 60 };
        state.view = match index {
            0 | 7 => DesktopView::QuickSettings,
            1 => DesktopView::Files,
            2 => DesktopView::Browser,
            3 => DesktopView::Writer,
            4 => DesktopView::Calendar,
            5 => DesktopView::Calculator,
            6 => DesktopView::Settings,
            _ => state.view,
        };
        state.note_editing = false;
        state.document_editing = false;
        state.browser_editing = false;
        return;
    }

    if state.view == DesktopView::Home {
        if (344..456).contains(&x) && (10..48).contains(&y) {
            state.view = DesktopView::Utilities;
            state.utility_selected = None;
        } else if (1080..1380).contains(&x) && (96..204).contains(&y) {
            state.view = DesktopView::Calendar;
        } else if (1080..1380).contains(&x) && (210..330).contains(&y) {
            state.view = DesktopView::Notes;
        } else if (135..180).contains(&x) && (12..48).contains(&y) {
            state.view = DesktopView::Settings;
        } else if (185..232).contains(&x) && (12..48).contains(&y) {
            state.view = DesktopView::Files;
        } else if (238..282).contains(&x) && (12..48).contains(&y) {
            state.view = DesktopView::Writer;
        } else if (286..340).contains(&x) && (12..48).contains(&y) {
            state.view = DesktopView::QuickSettings;
        } else if (82..142).contains(&x) && (420..480).contains(&y) {
            state.view = DesktopView::Files;
        } else if (178..238).contains(&x) && (420..480).contains(&y) {
            state.view = DesktopView::Notes;
        } else if x >= 1130 && y < 48 {
            state.view = DesktopView::QuickSettings;
        } else {
            return;
        }
        state.note_editing = false;
        state.document_editing = false;
        state.browser_editing = false;
        return;
    }

    match state.view {
        DesktopView::Tasks => {}
        DesktopView::QuickSettings => {
            if (1024..1202).contains(&x) && (140..246).contains(&y) {
                state.wifi_enabled = !state.wifi_enabled;
            } else if (1214..1392).contains(&x) && (140..246).contains(&y) {
                state.bluetooth_enabled = !state.bluetooth_enabled;
            } else if (1024..1202).contains(&x) && (258..310).contains(&y) {
                state.focus_mode = !state.focus_mode;
            } else if (1214..1392).contains(&x) && (258..310).contains(&y) {
                state.dark_theme = !state.dark_theme;
            } else if (1024..1392).contains(&x) && (357..385).contains(&y) {
                state.brightness = percentage_from_position(x - 1024, 368);
            } else if (1024..1392).contains(&x) && (432..460).contains(&y) {
                state.volume = percentage_from_position(x - 1024, 368);
            }
        }
        DesktopView::Browser => {
            if (292..1132).contains(&x) && (78..120).contains(&y) {
                state.browser_editing = true;
                state.browser_url_length = 0;
            } else if (1150..1310).contains(&x) && (78..120).contains(&y) {
                state.browser_editing = false;
            } else if (94..144).contains(&x) && (58..142).contains(&y) {
                state.view = DesktopView::Home;
            }
        }
        DesktopView::Writer => {
            if (160..200).contains(&x) && (92..132).contains(&y) {
                state.view = DesktopView::Home;
                state.document_editing = false;
            } else if (426..1112).contains(&x) && (276..806).contains(&y) {
                state.document_editing = true;
            } else if (1192..1320).contains(&x) && (74..124).contains(&y) {
                state.document_editing = false;
                match save_document(state) {
                    Ok(()) => serial::write_str("Saved DOCUMENT.TXT to the FAT data disk.\n"),
                    Err(error) => {
                        serial::write_str("Could not save DOCUMENT.TXT: ");
                        serial::write_str(error);
                        serial::write_str(".\n");
                    }
                }
            }
        }
        DesktopView::Calendar => {
            if (204..848).contains(&x) && (300..734).contains(&y) {
                let column = ((x - 204) / 94).min(6);
                let row = ((y - 300) / 90).min(4);
                let day = row * 7 + column + 1;
                if day <= 31 {
                    state.calendar_day = day as u8;
                }
            } else if (160..200).contains(&x) && (92..132).contains(&y) {
                state.view = DesktopView::Home;
            }
        }
        DesktopView::Calculator => {
            if (500..540).contains(&x) && (120..164).contains(&y) {
                state.view = DesktopView::Home;
            } else if (520..920).contains(&x) && (712..772).contains(&y) {
                calculator_key(state, if x < 712 { b'0' } else { b'=' });
            } else if (520..920).contains(&x) && (344..696).contains(&y) {
                if (520..920).contains(&x) {
                    let column = ((x - 520) / 104).min(3);
                    let row = ((y - 344) / 92).min(3);
                    let key = b"789/456*123-0.=+".get(row * 4 + column).copied();
                    if let Some(key) = key {
                        calculator_key(state, key);
                    }
                }
            }
        }
        DesktopView::Notes => {
            if (810..1290).contains(&x) && (340..740).contains(&y) {
                state.note_editing = true;
            } else if (140..1300).contains(&x) && (94..152).contains(&y) {
                state.view = DesktopView::Home;
            }
        }
        DesktopView::Files => {
            if (140..210).contains(&x) && (94..152).contains(&y) {
                state.view = DesktopView::Home;
            }
        }
        DesktopView::Settings => {
            if (160..200).contains(&x) && (92..132).contains(&y) {
                state.view = DesktopView::Home;
            } else if (445..697).contains(&x) && (230..328).contains(&y) {
                state.dark_theme = false;
            } else if (714..968).contains(&x) && (230..328).contains(&y) {
                state.dark_theme = true;
            } else if (984..1238).contains(&x) && (230..328).contains(&y) {
                state.dark_theme = false;
            }
        }
        DesktopView::Home => {}
        DesktopView::Login | DesktopView::Terminal => {}
        DesktopView::Utilities => {}
    }
}

/// Translate a decoded keyboard byte into a calculator key.
/// Returns `None` for keys the basic calculator does not use.
fn calculator_key_from_input(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte),
        b'.' | b',' => Some(b'.'),
        b'+' => Some(b'+'),
        b'-' => Some(b'-'),
        b'*' => Some(b'*'),
        b'/' => Some(b'/'),
        b'%' => Some(b'%'),
        b'=' | b'\r' | b'\n' => Some(b'='),
        8 | 127 => Some(8),
        b'c' | b'C' => Some(b'c'),
        _ => None,
    }
}

fn calculator_key(state: &mut DesktopState, key: u8) {
    // C always works, even from the error state.
    if key == b'c' || key == b'C' {
        calculator_clear(state);
        return;
    }
    if state.calculator_error {
        if !key.is_ascii_digit() && key != b'.' {
            return;
        }
        state.calculator_error = false;
        state.calculator_length = 0;
        state.calculator_operator = 0;
        state.calculator_replace = false;
    }

    match key {
        8 | 127 => {
            // Backspace from a keyboard: drop the last digit of the entry.
            if state.calculator_replace {
                state.calculator_replace = false;
                state.calculator_length = 0;
            } else if state.calculator_length > 0 {
                state.calculator_length -= 1;
            }
        }
        b'~' | b'n' | b'N' => {
            // ± toggles the sign of the current entry.
            if state.calculator_length == 0 || state.calculator_replace {
                state.calculator_length = 0;
                state.calculator_replace = false;
                state.calculator_display[0] = b'-';
                state.calculator_length = 1;
            } else if state.calculator_display[0] == b'-' {
                state.calculator_display[..state.calculator_length - 1]
                    .copy_within(1..state.calculator_length, 0);
                state.calculator_length -= 1;
            } else if state.calculator_length < state.calculator_display.len() - 1 {
                state.calculator_display
                    .copy_within(0..state.calculator_length, 1);
                state.calculator_display[0] = b'-';
                state.calculator_length += 1;
            }
        }
        b'%' => {
            // Percent: with a pending operator it means "percent of the
            // accumulator" (e.g. 200 + 10 % -> 200 + 20); otherwise it is a
            // plain value/100 conversion.
            let Some(operand) =
                parse_calculator_value(&state.calculator_display[..state.calculator_length])
            else {
                state.calculator_error = true;
                return;
            };
            let result = if state.calculator_operator != 0 {
                match state.calculator_total.checked_mul(operand) {
                    Some(product) => product / 100_000,
                    None => {
                        state.calculator_error = true;
                        return;
                    }
                }
            } else {
                operand / 100
            };
            set_calculator_display(state, result);
            state.calculator_replace = false;
        }
        b'0'..=b'9' => {
            if state.calculator_replace {
                state.calculator_length = 0;
                state.calculator_replace = false;
            }
            if state.calculator_length < state.calculator_display.len() - 1 {
                state.calculator_display[state.calculator_length] = key;
                state.calculator_length += 1;
            }
        }
        b'.' => {
            if state.calculator_replace {
                state.calculator_length = 0;
                state.calculator_display[0] = b'0';
                state.calculator_length = 1;
                state.calculator_replace = false;
            }
            if !state.calculator_display[..state.calculator_length].contains(&b'.')
                && state.calculator_length < state.calculator_display.len() - 1
            {
                if state.calculator_length == 0 {
                    state.calculator_display[0] = b'0';
                    state.calculator_length = 1;
                }
                state.calculator_display[state.calculator_length] = b'.';
                state.calculator_length += 1;
            }
        }
        b'+' | b'-' | b'*' | b'/' => {
            let Some(operand) =
                parse_calculator_value(&state.calculator_display[..state.calculator_length])
            else {
                state.calculator_error = true;
                return;
            };
            if state.calculator_operator != 0 && !state.calculator_replace {
                let Some(result) =
                    calculate(state.calculator_total, operand, state.calculator_operator)
                else {
                    state.calculator_error = true;
                    return;
                };
                state.calculator_total = result;
                set_calculator_display(state, result);
            } else {
                state.calculator_total = operand;
            }
            state.calculator_operator = key;
            state.calculator_replace = true;
        }
        b'=' => {
            if state.calculator_operator == 0 || state.calculator_length == 0 {
                return;
            }
            let Some(operand) =
                parse_calculator_value(&state.calculator_display[..state.calculator_length])
            else {
                state.calculator_error = true;
                return;
            };
            let Some(result) =
                calculate(state.calculator_total, operand, state.calculator_operator)
            else {
                state.calculator_error = true;
                return;
            };
            state.calculator_operator = 0;
            state.calculator_replace = true;
            set_calculator_display(state, result);
        }
        _ => {}
    }
}

fn calculator_clear(state: &mut DesktopState) {
    state.calculator_length = 0;
    state.calculator_total = 0;
    state.calculator_operator = 0;
    state.calculator_replace = false;
    state.calculator_error = false;
}

fn parse_calculator_value(input: &[u8]) -> Option<i64> {
    if input.is_empty() {
        return Some(0);
    }
    let negative = input.first() == Some(&b'-');
    let mut whole = 0i64;
    let mut fraction = 0i64;
    let mut fraction_digits = 0;
    let mut decimal = false;
    let start = if negative { 1 } else { 0 };
    for &byte in input.iter().skip(start) {
        if byte == b'.' && !decimal {
            decimal = true;
        } else if byte.is_ascii_digit() {
            let digit = i64::from(byte - b'0');
            if decimal {
                if fraction_digits == 3 {
                    return None;
                }
                fraction = fraction.checked_mul(10)?.checked_add(digit)?;
                fraction_digits += 1;
            } else {
                whole = whole.checked_mul(10)?.checked_add(digit)?;
            }
        } else {
            return None;
        }
    }
    while fraction_digits < 3 {
        fraction = fraction.checked_mul(10)?;
        fraction_digits += 1;
    }
    let value = whole.checked_mul(1000)?.checked_add(fraction)?;
    Some(if negative { -value } else { value })
}

fn calculate(left: i64, right: i64, operator: u8) -> Option<i64> {
    match operator {
        b'+' => left.checked_add(right),
        b'-' => left.checked_sub(right),
        b'*' => left.checked_mul(right)?.checked_div(1000),
        b'/' => left.checked_mul(1000)?.checked_div(right),
        _ => None,
    }
}

fn set_calculator_display(state: &mut DesktopState, value: i64) {
    let mut output = [0u8; 32];
    let mut length = 0;
    let magnitude = value.unsigned_abs();
    if value < 0 {
        output[length] = b'-';
        length += 1;
    }
    let mut digits = [0u8; 20];
    let mut digits_length = 0;
    let mut integer = magnitude / 1000;
    loop {
        digits[digits_length] = b'0' + (integer % 10) as u8;
        digits_length += 1;
        integer /= 10;
        if integer == 0 {
            break;
        }
    }
    while digits_length > 0 {
        digits_length -= 1;
        output[length] = digits[digits_length];
        length += 1;
    }

    let fraction = (magnitude % 1000) as u16;
    if fraction > 0 {
        let tenths = fraction / 100;
        let hundredths = (fraction / 10) % 10;
        let thousandths = fraction % 10;
        output[length] = b'.';
        length += 1;
        output[length] = b'0' + tenths as u8;
        length += 1;
        // Only emit lower digits that carry information, so results read as
        // 12.5 rather than 12.50.
        if hundredths > 0 || thousandths > 0 {
            output[length] = b'0' + hundredths as u8;
            length += 1;
        }
        if thousandths > 0 {
            output[length] = b'0' + thousandths as u8;
            length += 1;
        }
    }
    state.calculator_display[..length].copy_from_slice(&output[..length]);
    state.calculator_length = length;
}

fn percentage_from_position(position: usize, width: usize) -> u8 {
    if width == 0 {
        0
    } else {
        (position.min(width) * 100 / width) as u8
    }
}

fn draw_toggle(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    scale: usize,
    label: &str,
    enabled: bool,
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
) {
    canvas.text(x, y + 7 * scale, label, scale, ink);
    canvas.text(
        x + width.saturating_sub(94 * scale),
        y + 7 * scale,
        if enabled { "已开启" } else { "已关闭" },
        scale,
        if enabled { accent } else { muted },
    );
}

fn draw_meter(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    value: u8,
    accent: [u8; 3],
    muted: [u8; 3],
) {
    canvas.rounded_rect(x, y, width, height, height / 2, muted, 100);
    let filled = width.saturating_mul(value as usize) / 100;
    canvas.rounded_rect(x, y, filled, height, height / 2, accent, 255);
}

fn mix(from: [u8; 3], to: [u8; 3], alpha: u8) -> [u8; 3] {
    let alpha = alpha as u16;
    let inverse = 255 - alpha;
    [
        ((from[0] as u16 * inverse + to[0] as u16 * alpha) / 255) as u8,
        ((from[1] as u16 * inverse + to[1] as u16 * alpha) / 255) as u8,
        ((from[2] as u16 * inverse + to[2] as u16 * alpha) / 255) as u8,
    ]
}

fn lerp_channel(from: usize, to: usize, fraction: usize) -> usize {
    (from * (256 - fraction) + to * fraction) / 256
}

fn halt() -> ! {
    x86_64::instructions::interrupts::disable();
    loop {
        interrupts::wait_for_interrupt();
    }
}

fn desktop_session(
    framebuffer: Option<&mut FrameBuffer>,
    mut info: Option<FrameBufferInfo>,
    desktop: &mut DesktopState,
) {
    let mut framebuffer = framebuffer;
    let mut mouse_parser = MousePacketParser::new();
    serial::write_str("\nCreamOS Rust OS 0.1.11\nType 'help' for commands.\n");
    let mut shift = false;
    if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
        render(framebuffer, info, desktop);
    }

    loop {
        serial::write_str("cream> ");
        let mut command = [0u8; 128];
        let mut length = 0;
        let mut canceled = false;

        loop {
            // 每轮重读帧缓冲几何：真实硬件换分辨率后，旧 info 会让渲染与呈现继续按
            // 启动时的尺寸走，新旧两套几何叠在屏幕上就是「上一帧没被擦掉」的重影。
            // 尺寸一变立刻请求整帧（几何护栏也会在 render_clipped 里兜一层）。
            if let Some(buffer) = framebuffer.as_ref() {
                let fresh = buffer.info();
                let stale = info.map_or(true, |current| {
                    current.width != fresh.width
                        || current.height != fresh.height
                        || current.bytes_per_pixel != fresh.bytes_per_pixel
                });
                if stale {
                    serial::write_str("[fb] 尺寸变化，整帧重绘\n");
                    info = Some(fresh);
                    framesched::request_full();
                }
            }
            match read_input_event(&mut shift, &mut mouse_parser) {
                InputEvent::Mouse(event) => {
                    desktop.mouse_packets = desktop.mouse_packets.saturating_add(1);
                    let old_x = desktop.mouse_x;
                    let old_y = desktop.mouse_y;
                    let old_hover_target = info.map_or(usize::MAX, |info| {
                        ui::hover_target(desktop, old_x, old_y, info.width, info.height)
                    });
                    let old_dock_hover = info.and_then(|info| {
                        ui::dock_hover_target(desktop, old_x, old_y, info.width, info.height)
                    });
                    let clicked = event.buttons & 1 != 0 && desktop.mouse_buttons & 1 == 0;
                    let right_clicked = event.buttons & 2 != 0 && desktop.mouse_buttons & 2 == 0;
                    let globals_before = desktop_globals(desktop);
                    let changed = handle_mouse_event(
                        desktop,
                        event,
                        info.map_or(0, |info| info.width),
                        info.map_or(0, |info| info.height),
                    );
                    if changed {
                        if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info)
                        {
                            let new_hover_target = ui::hover_target(
                                desktop,
                                desktop.mouse_x,
                                desktop.mouse_y,
                                info.width,
                                info.height,
                            );
                            let new_dock_hover = ui::dock_hover_target(
                                desktop,
                                desktop.mouse_x,
                                desktop.mouse_y,
                                info.width,
                                info.height,
                            );
                            let pointer_crossed_widget = old_hover_target != new_hover_target;
                            let dock_hover_changed = old_dock_hover != new_dock_hover;
                            // 只要指针这次移动的起点或终点落在 Dock 悬停带里（包含
                            // 提示气泡那一条），就必须重画整条带。只比较
                            // `dock_hover_target` 会漏掉「一次移动跨出 Dock」的情况：
                            // 起点在带内、终点在带外时旧气泡没人重画，就留在屏幕上。
                            let dock_band_touched = {
                                let in_band = |x: usize, y: usize| {
                                    (732..866).contains(&y) && (398..1040).contains(&x)
                                };
                                let (ox, oy) = screen_to_design(info.width, info.height, old_x, old_y);
                                let (nx, ny) = screen_to_design(
                                    info.width,
                                    info.height,
                                    desktop.mouse_x,
                                    desktop.mouse_y,
                                );
                                in_band(ox, oy) || in_band(nx, ny)
                            };
                            if desktop.drag_active {
                                hide_cursor(framebuffer, info, desktop);
                                show_cursor(framebuffer, info, desktop);
                            } else if clicked || right_clicked {
                                let (damage, pointer_global) = ui::pointer_damage(
                                    desktop,
                                    desktop.mouse_x,
                                    desktop.mouse_y,
                                    info.width,
                                    info.height,
                                );
                                if globals_before != desktop_globals(desktop) || pointer_global {
                                    framesched::request_full();
                                } else {
                                    framesched::request(damage);
                                }
                            } else if pointer_crossed_widget && desktop.launcher_open {
                                framesched::request(ui::view_damage(desktop));
                            } else if dock_hover_changed || dock_band_touched {
                                // 旧悬停项和新悬停项的提示气泡/放大图标都要重画，
                                // 只登记新项会把旧气泡留在屏幕上。
                                let dock_damage = framesched::union_rect(
                                    ui::dock_hover_damage(old_dock_hover, new_dock_hover),
                                    ui::DOCK_HOVER_DAMAGE,
                                );
                                framesched::request(dock_damage);
                            } else {
                                hide_cursor(framebuffer, info, desktop);
                                show_cursor(framebuffer, info, desktop);
                            }
                        }
                    }
                }
                InputEvent::Frame => {
                    // 帧时钟：动画按实测经过时间推进（掉帧时自动追平），
                    // 输入分支登记的损伤在本帧取并集后只提交一次。
                    let delta_ms = framesched::frame_delta_ms();
                    let animation_changed = if desktop.reduce_motion {
                        wm::finish_animations()
                    } else {
                        wm::advance_anim(delta_ms)
                    };
                    let (full_frame, mut damage, requests) = framesched::take();
                    if let Some(anim) = wm::animation_damage() {
                        let rect = widgets::Rect::new(
                            anim.x.max(0) as usize,
                            anim.y.max(0) as usize,
                            anim.w.max(1) as usize,
                            anim.h.max(1) as usize,
                        );
                        damage = Some(match damage {
                            Some(previous) => framesched::union_rect(previous, rect),
                            None => rect,
                        });
                    }
                    if let Some(drag) = wm::drag_damage() {
                        let rect = widgets::Rect::new(
                            drag.x.max(0) as usize,
                            drag.y.max(0) as usize,
                            drag.w.max(1) as usize,
                            drag.h.max(1) as usize,
                        );
                        damage = Some(match damage {
                            Some(previous) => framesched::union_rect(previous, rect),
                            None => rect,
                        });
                    }
                    let _ = animation_changed;
                    if full_frame || damage.is_some() {
                        if let (Some(framebuffer), Some(info)) =
                            (framebuffer.as_deref_mut(), info)
                        {
                            if full_frame {
                                render(framebuffer, info, desktop);
                                framesched::note_commit(true, requests);
                            } else if let Some(damage) = damage {
                                render_clipped(
                                    framebuffer,
                                    info,
                                    desktop,
                                    design_rect_clip(damage, info.width, info.height),
                                );
                                framesched::note_commit(false, requests);
                            }
                        }
                    }
                }
                InputEvent::Tick => {
                    let old_minute = desktop.clock.minute;
                    desktop.clock = read_rtc();
                    if old_minute != desktop.clock.minute
                        && matches!(desktop.view, DesktopView::Home | DesktopView::Login)
                    {
                        framesched::request(ui::clock_damage(desktop));
                    }
                }
                InputEvent::Key(KEY_LAUNCHER) => {
                    desktop.launcher_open = !desktop.launcher_open;
                    if desktop.launcher_open {
                        desktop.launcher_selected = 0;
                    }
                    if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                        render(framebuffer, info, desktop);
                    }
                }
                InputEvent::Key(byte) if desktop.launcher_open => {
                    let globals_before = desktop_globals(desktop);
                    match byte {
                        27 => {
                            if desktop.launcher_query_len > 0 {
                                ui::launcher_clear_query(desktop);
                            } else {
                                desktop.launcher_open = false;
                            }
                        }
                        b'\r' | b'\n' => ui::launcher_open_selected(desktop),
                        8 | 127 => ui::launcher_backspace(desktop),
                        KEY_UP => ui::launcher_move(desktop, -4),
                        KEY_DOWN => ui::launcher_move(desktop, 4),
                        KEY_LEFT => ui::launcher_move(desktop, -1),
                        KEY_RIGHT => ui::launcher_move(desktop, 1),
                        other => {
                            if other.is_ascii_graphic() || other == b' ' {
                                ui::launcher_push_char(desktop, other as char);
                            }
                        }
                    }
                    if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                        let damage = ui::view_damage(desktop);
                        redraw_for_input(desktop, globals_before, damage);
                    }
                }
                InputEvent::Key(byte) if desktop.view == DesktopView::Login => {
                    let globals_before = desktop_globals(desktop);
                    ui::handle_login_key(desktop, byte);
                    if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                        let damage = ui::view_damage(desktop);
                        redraw_for_input(desktop, globals_before, damage);
                    }
                }
                InputEvent::Key(byte) if desktop.view == DesktopView::Calculator => {
                    let previous = (
                        desktop.calculator_display,
                        desktop.calculator_length,
                        desktop.calculator_total,
                        desktop.calculator_operator,
                        desktop.calculator_replace,
                        desktop.calculator_error,
                    );
                    if byte == 27 {
                        desktop.view = DesktopView::Home;
                    } else if let Some(key) = calculator_key_from_input(byte) {
                        calculator_key(desktop, key);
                    }
                    let changed = previous != (
                        desktop.calculator_display,
                        desktop.calculator_length,
                        desktop.calculator_total,
                        desktop.calculator_operator,
                        desktop.calculator_replace,
                        desktop.calculator_error,
                    );
                    if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                        if desktop.view != DesktopView::Calculator {
                            render(framebuffer, info, desktop);
                        } else if changed {
                            // 只重绘显示条，按键面板的像素保持不动。
                            let damage = ui::view_damage(desktop);
                            render_clipped(
                                framebuffer,
                                info,
                                desktop,
                                design_rect_clip(damage, info.width, info.height),
                            );
                        }
                    }
                }
                InputEvent::Key(byte) if desktop.view == DesktopView::Files => {
                    // 文件管理器键盘导航：1-8 选中行，Enter 打开/进入，Backspace 返回上级。
                    let mut redraw = true;
                    let globals_before = desktop_globals(desktop);
                    match byte {
                        b'1'..=b'8' => {
                            let index = (byte - b'1') as usize;
                            if index < desktop.file_count {
                                desktop.file_selected = index;
                            }
                        }
                        b'\r' | b'\n' => {
                            if desktop.file_selected < desktop.file_count {
                                if desktop.files[desktop.file_selected].is_dir {
                                    ui::enter_directory(desktop, desktop.file_selected);
                                } else {
                                    ui::open_selected_file(desktop);
                                }
                            }
                        }
                        8 | 127 => ui::go_up_directory(desktop),
                        27 => desktop.view = DesktopView::Home,
                        _ => redraw = false,
                    }
                    if redraw {
                        if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                            let damage = ui::view_damage(desktop);
                            redraw_for_input(desktop, globals_before, damage);
                        }
                    }
                }
                InputEvent::Key(byte) if desktop.view == DesktopView::Terminal => {
                    let globals_before = desktop_globals(desktop);
                    match byte {
                        b'\r' | b'\n' => run_terminal_command(desktop),
                        8 | 127 => desktop.terminal_backspace(),
                        27 => desktop.view = DesktopView::Home,
                        value if (0x20..=0x7e).contains(&value) => desktop.terminal_push_input(value),
                        _ => {}
                    }
                    if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                        if desktop.view != DesktopView::Terminal {
                            render(framebuffer, info, desktop);
                        } else {
                            let damage = ui::view_damage(desktop);
                            redraw_for_input(desktop, globals_before, damage);
                        }
                    }
                }
                InputEvent::Key(byte) if desktop.note_editing => {
                    match byte {
                        b'\r' | b'\n' => {
                            desktop.note_editing = false;
                            match save_note(desktop) {
                                Ok(()) => {
                                    serial::write_str("\nSaved NOTE.TXT to the FAT data disk.\n")
                                }
                                Err(error) => {
                                    serial::write_str("\nCould not save NOTE.TXT: ");
                                    serial::write_str(error);
                                    serial::write_str(".\n");
                                }
                            }
                        }
                        8 | 127 => desktop.backspace_note(),
                        27 => desktop.note_editing = false,
                        value if (0x20..=0x7e).contains(&value) => desktop.push_note(value),
                        _ => {}
                    }
                    if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                        let left = 650 * info.width / DESIGN_WIDTH;
                        let right = 1210 * info.width / DESIGN_WIDTH;
                        let top = 284 * info.height / DESIGN_HEIGHT;
                        let bottom = 548 * info.height / DESIGN_HEIGHT;
                        render_clipped(
                            framebuffer,
                            info,
                            desktop,
                            ClipRect::new(left, top, right.min(info.width), bottom.min(info.height)),
                        );
                    }
                }
                InputEvent::Key(byte) if desktop.document_editing || desktop.browser_editing => {
                    let editing_document = desktop.document_editing;
                    let editing_browser = desktop.browser_editing;
                    match byte {
                        b'\r' | b'\n' => {
                            desktop.document_editing = false;
                            desktop.browser_editing = false;
                            if editing_browser {
                                browser_go(desktop);
                            }
                        }
                        8 | 127 if editing_document => desktop.backspace_document(),
                        8 | 127 => desktop.backspace_browser_url(),
                        27 => {
                            desktop.document_editing = false;
                            desktop.browser_editing = false;
                        }
                        value if (0x20..=0x7e).contains(&value) && editing_document => {
                            desktop.push_document(value)
                        }
                        value if (0x20..=0x7e).contains(&value) => desktop.push_browser_url(value),
                        _ => {}
                    }
                    if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                        if editing_document {
                            let left = 338 * info.width / DESIGN_WIDTH;
                            let right = 1082 * info.width / DESIGN_WIDTH;
                            let top = 200 * info.height / DESIGN_HEIGHT;
                            let bottom = 720 * info.height / DESIGN_HEIGHT;
                            render_clipped(
                                framebuffer,
                                info,
                                desktop,
                                ClipRect::new(left, top, right.min(info.width), bottom.min(info.height)),
                            );
                        } else if editing_browser {
                            let left = 180 * info.width / DESIGN_WIDTH;
                            let right = 1260 * info.width / DESIGN_WIDTH;
                            let top = 530 * info.height / DESIGN_HEIGHT;
                            let bottom = 590 * info.height / DESIGN_HEIGHT;
                            render_clipped(
                                framebuffer,
                                info,
                                desktop,
                                ClipRect::new(left, top, right.min(info.width), bottom.min(info.height)),
                            );
                        } else {
                            // 编辑提交（回车）后只重绘该编辑区。
                            let damage = ui::commit_damage(desktop);
                            render_clipped(
                                framebuffer,
                                info,
                                desktop,
                                design_rect_clip(damage, info.width, info.height),
                            );
                        }
                    }
                }
                InputEvent::Key(b'\r' | b'\n') | InputEvent::Serial(b'\r' | b'\n') => {
                    serial::write_str("\n");
                    break;
                }
                InputEvent::Key(8 | 127) | InputEvent::Serial(8 | 127) if length > 0 => {
                    length -= 1;
                    serial::write_str("\x08 \x08");
                }
                InputEvent::Key(27) | InputEvent::Serial(27) => {
                    if length == 0 {
                        // 空命令行按 Esc：退出图形会话，回到文本控制台。
                        serial::write_str("Leaving the graphical session.\n");
                        return;
                    }
                    desktop.view = DesktopView::Home;
                    desktop.note_editing = false;
                    desktop.document_editing = false;
                    desktop.browser_editing = false;
                    if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                        render(framebuffer, info, desktop);
                    }
                    serial::write_str("\n");
                    canceled = true;
                    break;
                }
                InputEvent::Key(byte) | InputEvent::Serial(byte)
                    if (0x20..=0x7e).contains(&byte) && length < command.len() =>
                {
                    command[length] = byte;
                    length += 1;
                    serial::write_bytes(&[byte]);
                }
                _ => {}
            }
        }

        if canceled {
            continue;
        }
        let input = &command[..length];
        let redraw = run_shell_command(input, desktop);
        if redraw {
            if let (Some(framebuffer), Some(info)) = (framebuffer.as_deref_mut(), info) {
                render(framebuffer, info, desktop);
            }
        }
    }
}

/// 串口/图形会话入口：保持旧的“永不返回”语义，内部按 Esc 可回落到控制台。
fn serial_shell(
    mut framebuffer: Option<&mut FrameBuffer>,
    info: Option<FrameBufferInfo>,
    desktop: &mut DesktopState,
) -> ! {
    loop {
        match framebuffer.as_mut() {
            Some(buffer) => desktop_session(Some(&mut **buffer), info, desktop),
            None => desktop_session(None, info, desktop),
        }
    }
}

fn set_browser_status(desktop: &mut DesktopState, text: &str) {
    let bytes = text.as_bytes();
    desktop.browser_status_length = bytes.len().min(desktop.browser_status.len());
    desktop.browser_status[..desktop.browser_status_length]
        .copy_from_slice(&bytes[..desktop.browser_status_length]);
}

fn browser_go(desktop: &mut DesktopState) {
    let raw_owned = core::str::from_utf8(&desktop.browser_url[..desktop.browser_url_length])
        .map(alloc::string::String::from)
        .unwrap_or_default();
    let raw = raw_owned.trim();
    if raw.is_empty() {
        set_browser_status(desktop, "请输入 http:// 地址");
        return;
    }
    if raw.starts_with("https://") {
        set_browser_status(desktop, "HTTPS 尚未支持，请使用 http://");
        return;
    }
    let target = raw.strip_prefix("http://").unwrap_or(raw);
    let (host, path) = match target.find('/') {
        Some(index) => (&target[..index], &target[index..]),
        None => (target, "/"),
    };
    if host.is_empty() {
        set_browser_status(desktop, "地址无效");
        return;
    }
    let _ = host;
    let _ = path;
    set_browser_status(desktop, "HTTP 网络栈尚未启用");
    desktop.browser_content_length = 0;
}

fn run_terminal_command(desktop: &mut DesktopState) {
    let input_owned = core::str::from_utf8(&desktop.terminal_input[..desktop.terminal_input_length])
        .map(alloc::string::String::from)
        .unwrap_or_default();
    let input = input_owned.trim();
    let prompt = alloc::format!("cream> {input}");
    desktop.terminal_push(&prompt);
    desktop.terminal_input_length = 0;
    if input.is_empty() {
        return;
    }
    let mut parts = input.split_whitespace();
    let command = parts.next().unwrap_or("");
    match command {
        "help" => {
            desktop.terminal_push("可用命令：");
            desktop.terminal_push("  help  ls  cat FILE  echo TEXT  date  time");
            desktop.terminal_push("  mem  disk  net  clear  theme light|dark");
            desktop.terminal_push("  open files|notes|settings|calculator|calendar|browser|writer");
            desktop.terminal_push("  note TEXT  home  reboot");
        }
        "clear" => desktop.terminal_clear(),
        "home" | "exit" => desktop.view = DesktopView::Home,
        "ls" | "files" => {
            let mut files = [storage::FileInfo::empty(); 12];
            match storage::list_files(&mut files) {
                Ok(count) => {
                    if count == 0 {
                        desktop.terminal_push("（根目录为空）");
                    }
                    for file in files.iter().take(count) {
                        let name = core::str::from_utf8(&file.name[..file.name_length]).unwrap_or("?");
                        desktop.terminal_push(&alloc::format!("{name:<12} {:>8} B", file.size));
                    }
                }
                Err(error) => desktop.terminal_push(error),
            }
        }
        "cat" => {
            let Some(name) = parts.next() else {
                desktop.terminal_push("用法：cat FILE");
                return;
            };
            let mut upper = [0u8; 64];
            let length = name.len().min(upper.len());
            for (index, byte) in name.bytes().take(length).enumerate() {
                upper[index] = byte.to_ascii_uppercase();
            }
            let name = core::str::from_utf8(&upper[..length]).unwrap_or("");
            let mut buffer = [0u8; 2048];
            match storage::read_file(name, &mut buffer) {
                Ok(Some(length)) => {
                    let text = core::str::from_utf8(&buffer[..length]).unwrap_or("（二进制数据）");
                    for line in text.split('\n') {
                        desktop.terminal_push(line);
                    }
                }
                Ok(None) => desktop.terminal_push("文件不存在"),
                Err(error) => desktop.terminal_push(error),
            }
        }
        "echo" => {
            let text = input.strip_prefix("echo ").unwrap_or("");
            desktop.terminal_push(text);
        }
        "date" => desktop.terminal_push(&alloc::format!(
            "{:04}-{:02}-{:02} 星期{}",
            desktop.clock.year,
            desktop.clock.month,
            desktop.clock.day,
            ["日", "一", "二", "三", "四", "五", "六"][usize::from(desktop.clock.weekday.saturating_sub(1)).min(6)]
        )),
        "time" => desktop.terminal_push(&alloc::format!(
            "{:02}:{:02}:{:02}",
            desktop.clock.hour, desktop.clock.minute, desktop.clock.second
        )),
        "mem" => desktop.terminal_push(&alloc::format!(
            "可用内存约 {} MiB（内核堆 4096 KiB）",
            USABLE_MEMORY_MIB.load(Ordering::Relaxed)
        )),
        "disk" => match storage::capacity_sectors() {
            Some(sectors) => desktop.terminal_push(&alloc::format!(
                "VirtIO 磁盘 {} MiB，{} 扇区",
                sectors.saturating_mul(512) / (1024 * 1024),
                sectors
            )),
            None => desktop.terminal_push("未连接 VirtIO 磁盘"),
        },
        "net" => match network::mac_address() {
            Some(mac) => desktop.terminal_push(&alloc::format!(
                "VirtIO 网卡 {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}，RX {} TX {}",
                mac[0], mac[1], mac[2], mac[3], mac[4], mac[5],
                network::rx_frames(), network::tx_frames()
            )),
            None => desktop.terminal_push("未检测到 VirtIO 网卡"),
        },
        "theme" => match parts.next() {
            Some("dark") => {
                desktop.dark_theme = true;
                desktop.terminal_push("外观：深色");
            }
            Some("light") => {
                desktop.dark_theme = false;
                desktop.terminal_push("外观：浅色");
            }
            _ => desktop.terminal_push("用法：theme light|dark"),
        },
        "note" => {
            let text = input.strip_prefix("note ").unwrap_or("");
            desktop.set_note(text.as_bytes());
            desktop.terminal_push("便笺已更新；在便笺中按回车可保存到磁盘");
        }
        "open" => {
            let Some(target) = parts.next() else {
                desktop.terminal_push("用法：open files|notes|settings|calculator|calendar|browser|writer");
                return;
            };
            desktop.view = match target {
                "files" => DesktopView::Files,
                "notes" => DesktopView::Notes,
                "settings" => DesktopView::Settings,
                "calculator" => DesktopView::Calculator,
                "calendar" => DesktopView::Calendar,
                "browser" => DesktopView::Browser,
                "writer" => DesktopView::Writer,
                "terminal" => DesktopView::Terminal,
                "tasks" => DesktopView::Tasks,
                "home" => DesktopView::Home,
                _ => {
                    desktop.terminal_push("未知应用");
                    return;
                }
            };
            if desktop.view != DesktopView::Terminal {
                desktop.note_editing = false;
                desktop.document_editing = false;
                desktop.browser_editing = false;
            }
        }
        "reboot" => {
            desktop.terminal_push("正在重启...");
            unsafe {
                core::arch::asm!("out dx, al", in("dx") 0x64u16, in("al") 0xfeu8);
            }
        }
        _ => desktop.terminal_push("未知命令。输入 help 查看帮助。"),
    }
}

fn run_shell_command(input: &[u8], desktop: &mut DesktopState) -> bool {
    // 修复：去除输入尾部的 \r、\n 和空格，防止串口终端的换行符导致命令匹配失败
    let mut len = input.len();
    while len > 0 && (input[len - 1] == b'\r' || input[len - 1] == b'\n' || input[len - 1] == b' ') {
        len -= 1;
    }
    let input = &input[..len];

    if input == b"help" {
        serial::write_str(
            "help about clear echo TEXT uptime mem frames sched anim\n\
home | open quick|files|notes|settings|browser|writer|calculator|calendar|utilities\n\
disk | disk read LBA | files list\n\
note TEXT | note save|load|show|clear | writer save|load\n\
net | net probe | net receive | wifi on|off|toggle | bluetooth on|off|toggle\n\
volume 0-100 | brightness 0-100 | theme light|dark | view | mouse\n",
        );
    } else if input == b"about" || input == b"version" {
        serial::write_str("CreamOS native x86_64 Rust kernel; no Debian userspace.\n");
    } else if input == b"clear" {
        serial::write_str("\x1b[2J\x1b[H");
    } else if input == b"uptime" {
        serial::write_str("uptime: ");
        serial::write_u64(interrupts::ticks() / interrupts::TICKS_PER_SECOND);
        serial::write_str(" seconds\n");
    } else if input == b"userdemo" {
        match userland::run_smoke_test() {
            Ok(code) => {
                serial::write_str("ring3 user task exited with code ");
                serial::write_u64(code);
                serial::write_str("\n");
            }
            Err(error) => {
                serial::write_str("userdemo failed: ");
                serial::write_str(error);
                serial::write_str("\n");
            }
        }
    } else if input == b"mmapdemo" {
        run_guest_elf_session(&[MMAP_DEMO_ELF]);
    } else if input == b"shmdemo" {
        run_guest_elf_session(&[SHM_DEMO_ELF, SHM_DEMO_ELF]);
        serial::write_str("shared memory regions after the session:\n");
        for line in mmap::shm_report() {
            serial::write_str(&line);
            serial::write_str("\n");
        }
    } else if input == b"dldemo" {
        run_guest_elf_session(&[DL_DEMO_ELF]);
    } else if input == b"shm" {
        for line in mmap::shm_report() {
            serial::write_str(&line);
            serial::write_str("\n");
        }
    } else if input.starts_with(b"procs") {
        let requested = core::str::from_utf8(&input[5..])
            .ok()
            .and_then(|text| text.trim().parse::<usize>().ok())
            .unwrap_or(3);
        match proc::run(requested) {
            Ok(report) => {
                serial::write_str("procs: wall ");
                serial::write_u64(report.wall_ticks);
                serial::write_str(" ticks, total switches ");
                serial::write_u64(report.switches);
                serial::write_str("\n");
                for process in &report.processes {
                    serial::write_str("procs: pid ");
                    serial::write_u64(process.pid);
                    serial::write_str(" ");
                    serial::write_str(process.name);
                    serial::write_str(" ticks ");
                    serial::write_u64(process.ticks);
                    serial::write_str(" switches ");
                    serial::write_u64(process.switches);
                    serial::write_str(" writes ");
                    serial::write_u64(process.writes);
                    serial::write_str(" exit ");
                    match process.exit_code {
                        Some(code) => serial::write_u64(code),
                        None => serial::write_str("unreaped"),
                    }
                    serial::write_str("\n");
                }
            }
            Err(error) => {
                serial::write_str("procs failed: ");
                serial::write_str(error);
                serial::write_str("\n");
            }
        }
    } else if input == b"anim" {
        // 动画引擎自检：打印每条曲线在 0/25/50/75/100% 的千分比采样。
        for (easing, samples) in animation::curve_samples() {
            serial::write_str("anim ");
            serial::write_str(easing.label());
            for value in samples {
                serial::write_str(" ");
                serial::write_u64(u64::from(value));
            }
            serial::write_str("\n");
        }
        // 开窗轨道自检：按 20 ms 帧距把两段关键帧走一遍，能直接看到过冲再回落。
        let mut track = animation::Tween::overshoot(0, 1000, 240);
        serial::write_str("anim open-track");
        let mut guard = 0;
        while guard < 16 {
            serial::write_str(" ");
            serial::write_u64(track.value().max(0) as u64);
            if !track.advance(20) {
                guard = 16;
            }
            guard += 1;
        }
        serial::write_str(" ");
        serial::write_u64(track.value().max(0) as u64);
        serial::write_str("\n");
    } else if input == b"materials" {
        serial::write_str("materials ");
        serial::write_str(if gfx::materials_flat() { "flat" } else { "glass" });
        serial::write_str(" (flat layers ");
        serial::write_u64(gfx::flat_layers());
        serial::write_str(", thumb layers ");
        serial::write_u64(gfx::thumb_layers());
        serial::write_str(")\n");
    } else if input == b"materials flat" {
        gfx::set_materials_flat(true);
        serial::write_str("materials flat; 发 home 重绘生效\n");
    } else if input == b"materials glass" {
        gfx::set_materials_flat(false);
        serial::write_str("materials glass; 发 home 重绘生效\n");
    } else if input == b"fstest" {
        fs_selftest();
    } else if input == b"ps" {
        proc_status();
    } else if input.starts_with(b"probe ") {
        // 诊断：打印离屏帧图层上某点像素，判断残影是「没重画」还是「没贴上屏幕」。
        let mut parts = input[6..].split(|byte| *byte == b' ');
        let mut num = || -> Option<usize> {
            let raw = parts.next()?;
            core::str::from_utf8(raw).ok()?.trim().parse().ok()
        };
        let x = num();
        let y = num();
        match (x, y) {
            (Some(x), Some(y)) => match gfx::frame_pixel(x, y) {
                Some(rgb) => {
                    serial::write_str("probe ");
                    serial::write_u64(x as u64);
                    serial::write_str(" ");
                    serial::write_u64(y as u64);
                    serial::write_str(" rgb ");
                    serial::write_u64(rgb[0] as u64);
                    serial::write_str(",");
                    serial::write_u64(rgb[1] as u64);
                    serial::write_str(",");
                    serial::write_u64(rgb[2] as u64);
                    serial::write_str("\n");
                }
                None => serial::write_str("probe: 没有离屏图层\n"),
            },
            _ => serial::write_str("usage: probe x y\n"),
        }
    } else if input == b"sched" {
        let stats = framesched::stats();
        let (layers, blended) = gfx::layer_totals();
        serial::write_str("layers ");
        serial::write_u64(layers);
        serial::write_str(", blended pixels ");
        serial::write_u64(blended);
        serial::write_str(", thumb layers ");
        serial::write_u64(gfx::thumb_layers());
        serial::write_str("; sched: period ");
        serial::write_u64(framesched::period_ns());
        serial::write_str(" ns, tsc ");
        serial::write_u64(framesched::tsc_per_ms());
        serial::write_str(" kHz, target ");
        serial::write_u64(u64::from(stats.target_ms));
        serial::write_str(" ms (");
        serial::write_u64(stats.target_hz);
        serial::write_str(" fps), frame ");
        serial::write_u64(stats.frame);
        serial::write_str(", last delta ");
        serial::write_u64(u64::from(stats.last_delta_ms));
        serial::write_str(" ms, max delta ");
        serial::write_u64(u64::from(stats.max_delta_ms));
        serial::write_str(" ms, missed ");
        serial::write_u64(stats.missed);
        serial::write_str(", damage requests ");
        serial::write_u64(stats.requests);
        serial::write_str(", coalesced frames ");
        serial::write_u64(stats.coalesced_frames);
        serial::write_str(", commits ");
        serial::write_u64(stats.commits);
        serial::write_str(" (full ");
        serial::write_u64(stats.full_commits);
        serial::write_str("), commit time last ");
        serial::write_u64(u64::from(stats.last_commit_ms));
        serial::write_str(" ms, max ");
        serial::write_u64(u64::from(stats.max_commit_ms));
        serial::write_str(" ms; draw ");
        serial::write_u64(u64::from(stats.view_ms));
        serial::write_str(" ms, present ");
        serial::write_u64(u64::from(stats.present_ms));
        serial::write_str(" ms; shadow ");
        serial::write_u64(u64::from(stats.shadow_ms));
        serial::write_str(" ms, glass ");
        serial::write_u64(u64::from(stats.glass_ms));
        serial::write_str(" ms\n");
    } else if input == b"frames" {
        let (calls, pixels, full_pixels) = gfx::present_stats();
        serial::write_str("frames: renders ");
        serial::write_u64(PARTIAL_RENDERS.load(Ordering::Relaxed));
        serial::write_str(" (full ");
        serial::write_u64(FULL_RENDERS.load(Ordering::Relaxed));
        serial::write_str("), presents ");
        serial::write_u64(calls);
        serial::write_str(", presented pixels ");
        serial::write_u64(pixels);
        serial::write_str(", full frame pixels ");
        serial::write_u64(full_pixels);
        serial::write_str(", coverage ");
        let denominator = calls.saturating_mul(full_pixels);
        if denominator != 0 {
            serial::write_u64(pixels.saturating_mul(1000) / denominator);
            serial::write_str(" permille of a full frame per present\n");
        } else {
            serial::write_str("n/a\n");
        }
    } else if display::handle(input) {
    } else if input == b"mem" {
        serial::write_str("usable RAM: ");
        serial::write_u64(USABLE_MEMORY_MIB.load(Ordering::Relaxed));
        serial::write_str(" MiB (bootloader memory map)\n");
    } else if input == b"disk" {
        match storage::capacity_sectors() {
            Some(sectors) => {
                serial::write_str("VirtIO block device: ");
                serial::write_u64(sectors.saturating_mul(512) / (1024 * 1024));
                serial::write_str(" MiB, ");
                serial::write_u64(sectors);
                serial::write_str(" sectors; writable block I/O is available.\n");
            }
            None => serial::write_str("No VirtIO block device is connected.\n"),
        }
    } else if input == b"net" {
        match network::mac_address() {
            Some(mac) => {
                serial::write_str("VirtIO Ethernet initialized; MAC ");
                for (index, byte) in mac.iter().enumerate() {
                    if index != 0 {
                        serial::write_str(":");
                    }
                    serial::write_hex_byte(*byte);
                }
                serial::write_str("; RX frames ");
                serial::write_u64(network::rx_frames());
                serial::write_str(", TX frames ");
                serial::write_u64(network::tx_frames());
                serial::write_str(". No IP/TCP/DNS/HTTP stack is configured.\n");
            }
            None => serial::write_str("No VirtIO network device is initialized.\n"),
        }
    } else if input == b"net probe" {
        match network::send_gateway_arp_probe() {
            Ok(()) => serial::write_str("Gateway ARP probe sent; check with 'net receive'.\n"),
            Err(error) => {
                serial::write_str(error);
                serial::write_str(".\n");
            }
        }
    } else if input == b"net receive" {
        let mut frame = [0u8; 1518];
        match network::receive_frame(&mut frame) {
            Ok(Some(length)) => {
                serial::write_str("Received Ethernet frame: ");
                serial::write_u64(length as u64);
                if length >= 14 {
                    serial::write_str(" bytes; EtherType 0x");
                    serial::write_hex_byte(frame[12]);
                    serial::write_hex_byte(frame[13]);
                }
                serial::write_str(".\n");
            }
            Ok(None) => serial::write_str("No Ethernet frame is pending.\n"),
            Err(error) => {
                serial::write_str("Could not receive Ethernet frame: ");
                serial::write_str(error);
                serial::write_str(".\n");
            }
        }
    } else if input.starts_with(b"disk read ") {
        match core::str::from_utf8(&input[10..])
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
        {
            Some(lba) => {
                let mut sector = [0; 512];
                match storage::read_sector(lba, &mut sector) {
                    Ok(()) => {
                        serial::write_str("Sector ");
                        serial::write_u64(lba);
                        serial::write_str(" first 16 bytes:");
                        for byte in &sector[..16] {
                            serial::write_str(" ");
                            serial::write_hex_byte(*byte);
                        }
                        serial::write_str("\n");
                    }
                    Err(error) => {
                        serial::write_str("Disk read failed: ");
                        serial::write_str(error);
                        serial::write_str("\n");
                    }
                }
            }
            None => serial::write_str("Usage: disk read LBA (decimal sector number).\n"),
        }
    } else if input == b"mouse" {
        serial::write_str("PS/2 bytes/events: ");
        serial::write_u64(interrupts::mouse_interrupts());
        serial::write_str("/");
        serial::write_u64(desktop.mouse_packets);
        serial::write_str("; cursor: ");
        serial::write_u64(desktop.mouse_x as u64);
        serial::write_str(",");
        serial::write_u64(desktop.mouse_y as u64);
        serial::write_str("\n");
    } else if input == b"files" || input.starts_with(b"files ") {
        let mut parts = core::str::from_utf8(input).unwrap_or("").split_whitespace();
        let _ = parts.next();
        let mut arg = parts.next().unwrap_or("");
        if arg == "list" || arg == "ls" {
            arg = parts.next().unwrap_or("");
        }
        if arg == "enter" || arg == "up" {
            let step = if arg == "enter" {
                parts.next().and_then(|value| value.parse::<usize>().ok())
            } else {
                None
            };
            wm::activate(desktop, DesktopView::Files);
            match step {
                Some(index) => ui::enter_directory(desktop, index),
                None => ui::go_up_directory(desktop),
            }
            serial::write_str(&alloc::format!(
                "cwd=[{}] entries={}
",
                ui::cwd_string(desktop),
                desktop.file_count
            ));
            return true;
        }
        let mut entries = [storage::FileInfo::empty(); 64];
        match storage::list_dir(arg, &mut entries) {
            Ok(count) => {
                serial::write_str(&alloc::format!("dir [{}] -> {} entries\n", arg, count));
                for entry in entries.iter().take(count) {
                    let name = core::str::from_utf8(&entry.name[..entry.name_length]).unwrap_or("?");
                    let kind = if entry.is_dir { "DIR " } else { "FILE" };
                    serial::write_str(&alloc::format!("{} {:>8} {}\n", kind, entry.size, name));
                }
            }
            Err(error) => {
                serial::write_str("files list failed: ");
                serial::write_str(error);
                serial::write_str("\n");
            }
        }
        return true;
    } else if input == b"display" || input.starts_with(b"display ") {
        let arg = core::str::from_utf8(input).unwrap_or("").split_whitespace().nth(1).unwrap_or("");
        let permille = match arg {
            "720" => 800,
            "900" => 1000,
            "1080" => 1200,
            "1440" => 1333,
            _ => style::ui_scale(),
        };
        style::set_ui_scale(permille);
        framesched::request_full();
        serial::write_str(&alloc::format!(
            "display: {} ({} per mille)
",
            style::ui_scale_label(),
            style::ui_scale()
        ));
        return true;
    } else if input == b"refresh" || input.starts_with(b"refresh ") {
        let arg = core::str::from_utf8(input).unwrap_or("").split_whitespace().nth(1).unwrap_or("");
        let hz: u64 = arg.parse().unwrap_or(framesched::refresh_hz() as u64);
        let ms = framesched::set_refresh_hz(hz);
        serial::write_str(&alloc::format!(
            "refresh: {} Hz, {} ms
",
            framesched::refresh_hz(),
            ms
        ));
        return true;
    } else if input == b"settingspage" || input.starts_with(b"settingspage ") {
        let arg = core::str::from_utf8(input).unwrap_or("").split_whitespace().nth(1).unwrap_or("");
        let page: u8 = arg.parse().unwrap_or(0);
        wm::activate(desktop, DesktopView::Settings);
        desktop.settings_page = page.min(6);
        framesched::request_full();
        serial::write_str(&alloc::format!("settings page: {}
", desktop.settings_page));
        return true;
    } else if input == b"view" {
        serial::write_str("Current view: ");
        serial::write_str(match desktop.view {
            DesktopView::Home => "home",
            DesktopView::QuickSettings => "quick controls",
            DesktopView::Files => "files",
            DesktopView::Notes => "notes",
            DesktopView::Settings => "settings",
            DesktopView::Browser => "browser",
            DesktopView::Writer => "writer",
            DesktopView::Calculator => "calculator",
            DesktopView::Calendar => "calendar",
            DesktopView::Utilities => "utilities",
            DesktopView::Login => "login",
            DesktopView::Tasks => "tasks",
            DesktopView::Terminal => "terminal",
        });
        serial::write_str("\n");
    } else if input.starts_with(b"echo ") {
        serial::write_bytes(&input[5..]);
        serial::write_str("\n");
    } else if input == b"home" || input == b"desktop" || input == b"0" {
        wm::activate(desktop, DesktopView::Home);
        return true;
    } else if input == b"login" {
        wm::activate(desktop, DesktopView::Login);
        desktop.login_length = 0;
        return true;
    } else if input == b"quick" || input == b"open quick" || input == b"1" {
        wm::activate(desktop, DesktopView::QuickSettings);
        return true;
    } else if input == b"files" || input == b"open files" || input == b"2" {
        wm::activate(desktop, DesktopView::Files);
        return true;
    } else if input == b"notes" || input == b"open notes" || input == b"3" {
        wm::activate(desktop, DesktopView::Notes);
        return true;
    } else if input == b"settings" || input == b"open settings" || input == b"4" {
        wm::activate(desktop, DesktopView::Settings);
        return true;
    } else if input == b"open browser" {
        desktop.view = DesktopView::Browser;
        desktop.browser_editing = false;
        return true;
    } else if input == b"open writer" || input == b"open document" {
        desktop.view = DesktopView::Writer;
        desktop.document_editing = false;
        return true;
    } else if input == b"open calculator" {
        wm::activate(desktop, DesktopView::Calculator);
        return true;
    } else if input == b"open tasks" || input == b"tasks" {
        wm::activate(desktop, DesktopView::Tasks);
        return true;
    } else if input == b"open calendar" {
        wm::activate(desktop, DesktopView::Calendar);
        return true;
    } else if input == b"open utilities" || input == b"utilities" {
        desktop.view = DesktopView::Utilities;
        desktop.utility_selected = None;
        return true;
    } else if input == b"wifi on" || input == b"wifi off" || input == b"wifi toggle" {
        desktop.wifi_enabled = switch_value(input, desktop.wifi_enabled);
        desktop.view = DesktopView::QuickSettings;
        serial::write_str("Wi-Fi toggle is UI-only; the VirtIO adapter provides wired Ethernet.\n");
        return true;
    } else if input == b"bluetooth on" || input == b"bluetooth off" || input == b"bluetooth toggle"
    {
        desktop.bluetooth_enabled = switch_value(input, desktop.bluetooth_enabled);
        desktop.view = DesktopView::QuickSettings;
        serial::write_str(
            "Bluetooth state updated in the UI preview; no device driver is connected.\n",
        );
        return true;
    } else if input.starts_with(b"volume ") {
        if let Some(value) = parse_percentage(&input[7..]) {
            desktop.volume = value;
            desktop.view = DesktopView::QuickSettings;
            serial::write_str("Volume preview updated; audio output is not available yet.\n");
            return true;
        }
        serial::write_str("Invalid volume. Enter a value from 0 to 100.\n");
    } else if input.starts_with(b"brightness ") {
        if let Some(value) = parse_percentage(&input[11..]) {
            desktop.brightness = value;
            desktop.view = DesktopView::QuickSettings;
            serial::write_str(
                "Brightness preview updated; display hardware control is unavailable.\n",
            );
            return true;
        }
        serial::write_str("Invalid brightness. Enter a value from 0 to 100.\n");
    } else if input == b"theme light" || input == b"theme dark" {
        desktop.dark_theme = input == b"theme dark";
        wm::activate(desktop, DesktopView::Settings);
        return true;
    } else if input == b"note clear" {
        desktop.note_length = 0;
        desktop.note_editing = false;
        desktop.view = DesktopView::Notes;
        match save_note(desktop) {
            Ok(()) => serial::write_str("Cleared NOTE.TXT on the FAT data disk.\n"),
            Err(error) => {
                serial::write_str("Could not clear NOTE.TXT: ");
                serial::write_str(error);
                serial::write_str(".\n");
            }
        }
        return true;
    } else if input == b"note save" {
        match save_note(desktop) {
            Ok(()) => serial::write_str("Saved NOTE.TXT to the FAT data disk.\n"),
            Err(error) => {
                serial::write_str("Could not save NOTE.TXT: ");
                serial::write_str(error);
                serial::write_str(".\n");
            }
        }
    } else if input == b"note load" {
        match storage::read_file("NOTE.TXT", &mut desktop.note) {
            Ok(Some(length)) => {
                desktop.note_length = length;
                serial::write_str("Loaded NOTE.TXT from the FAT data disk.\n");
            }
            Ok(None) => serial::write_str("NOTE.TXT does not exist on the data disk.\n"),
            Err(error) => {
                serial::write_str("Could not load NOTE.TXT: ");
                serial::write_str(error);
                serial::write_str(".\n");
            }
        }
        wm::activate(desktop, DesktopView::Notes);
        return true;
    } else if input == b"writer save" {
        match save_document(desktop) {
            Ok(()) => serial::write_str("Saved DOCUMENT.TXT to the FAT data disk.\n"),
            Err(error) => {
                serial::write_str("Could not save DOCUMENT.TXT: ");
                serial::write_str(error);
                serial::write_str(".\n");
            }
        }
        // 修复：让文档保存后触发一次 UI 刷新，以确保任何状态变化都能体现在界面上
        return true;
    } else if input == b"writer load" {
        match storage::read_file("DOCUMENT.TXT", &mut desktop.document) {
            Ok(Some(length)) => {
                desktop.document_length = length;
                serial::write_str("Loaded DOCUMENT.TXT from the FAT data disk.\n");
            }
            Ok(None) => serial::write_str("DOCUMENT.TXT does not exist on the data disk.\n"),
            Err(error) => {
                serial::write_str("Could not load DOCUMENT.TXT: ");
                serial::write_str(error);
                serial::write_str(".\n");
            }
        }
        wm::activate(desktop, DesktopView::Writer);
        return true;
    } else if input == b"files list" {
        let mut files = [storage::FileInfo::empty(); 32];
        match storage::list_files(&mut files) {
            Ok(count) => {
                serial::write_str("FAT directory:\n");
                for file in files.iter().take(count) {
                    serial::write_bytes(&file.name[..file.name_length]);
                    serial::write_str("  ");
                    serial::write_u64(file.size);
                    serial::write_str(" bytes\n");
                }
            }
            Err(error) => {
                serial::write_str("Could not list files: ");
                serial::write_str(error);
                serial::write_str(".\n");
            }
        }
    } else if input == b"note show" {
        serial::write_str("NOTE.TXT: ");
        serial::write_bytes(&desktop.note[..desktop.note_length]);
        serial::write_str("\n");
    } else if input.starts_with(b"note ") {
        let note = &input[5..];
        if note.is_empty() {
            serial::write_str("Note text cannot be empty. Use 'note clear' to erase it.\n");
        } else {
            desktop.set_note(note);
            desktop.note_editing = false;
            desktop.view = DesktopView::Notes;
            match save_note(desktop) {
                Ok(()) => serial::write_str("Saved NOTE.TXT to the FAT data disk.\n"),
                Err(error) => {
                    serial::write_str("Could not save NOTE.TXT: ");
                    serial::write_str(error);
                    serial::write_str(".\n");
                }
            }
            return true;
        }
    } else if input == b"ui" || input == b"ui show" {
        serial::write_str("style: ");
        serial::write_str(&style::describe());
        serial::write_str("\n");
        report_ui_kinds();
        report_ui_stats();
    } else if input.starts_with(b"ui ") {
        handle_ui_command(&input[3..], desktop);
        return true;
    } else if input == b"font" || input == b"font list" {
        report_fonts();
    } else if input.starts_with(b"font ") {
        handle_font_command(&input[5..], desktop);
        return true;
    } else if input.starts_with(b"accent ") {
        match parse_hex_color(&input[7..]) {
            Some(color) => {
                desktop.accent = color;
                desktop.view = DesktopView::Settings;
                desktop.settings_page = 0;
                serial::write_str("主题色已更新。\n");
                return true;
            }
            None => serial::write_str("用法：accent RRGGBB\n"),
        }
    } else if input == b"wallpaper blue"
        || input == b"wallpaper cream"
        || input == b"wallpaper custom"
    {
        let target = if input.ends_with(b"custom") {
            Wallpaper::Custom
        } else if input.ends_with(b"cream") {
            Wallpaper::Cream
        } else {
            Wallpaper::Blue
        };
        match apply_wallpaper(desktop, target) {
            Ok(()) => {
                set_wall_status(desktop, b"Wallpaper applied");
                serial::write_str("wallpaper: applied\n");
            }
            Err(error) => {
                set_wall_status(desktop, error.as_bytes());
                serial::write_str("wallpaper: ");
                serial::write_str(error);
                serial::write_str("\n");
            }
        }
        desktop.view = DesktopView::Settings;
        desktop.settings_page = 1;
        return true;
    } else if input.starts_with(b"settings page ") {
        if let Some(page) = core::str::from_utf8(&input[14..])
            .ok()
            .and_then(|value| value.parse::<u8>().ok())
        {
            desktop.settings_page = page.min(6);
            desktop.view = DesktopView::Settings;
            return true;
        }
        serial::write_str("用法：settings page 0-6\n");
    } else if input == b"macro" || input.starts_with(b"macro ") {
        stage2_macro(input, desktop);
        return true;
    } else if input == b"cluster"
        || input == b"forkdemo"
        || input == b"ext4write"
        || input == b"asmdemo"
        || input == b"membudget"
    {
        stage2_report(input);
        return true;
    } else if !input.is_empty() {
        serial::write_str("Unknown command. Type 'help'.\n");
    }
    false
}

fn report_ui_kinds() {
    serial::write_str("widgets: ");
    for kind in style::WidgetKind::ALL {
        let skin = style::skin(kind);
        serial::write_str(kind.name());
        serial::write_str("(r");
        serial::write_u64(skin.radius as u64);
        serial::write_str(",a");
        serial::write_u64(skin.alpha as u64);
        serial::write_str(",p");
        serial::write_u64(skin.padding as u64);
        serial::write_str(",t");
        serial::write_u64(skin.text_scale as u64);
        serial::write_str(",h");
        serial::write_u64(skin.hover as u64);
        serial::write_str(",b");
        serial::write_u64(skin.border as u64);
        serial::write_str(") ");
    }
    serial::write_str("\n");
}

fn report_ui_stats() {
    let (layers, pixels, blur) = gfx::stats();
    serial::write_str("compositor: layers ");
    serial::write_u64(layers);
    serial::write_str(", blended px ");
    serial::write_u64(pixels);
    serial::write_str(", blur px ");
    serial::write_u64(blur);
    serial::write_str("\n");
}

fn report_fonts() {
    serial::write_str("active font: ");
    match fonts::active() {
        fonts::ActiveFont::Builtin => serial::write_str("builtin (MiSans atlas)"),
        fonts::ActiveFont::Ttf(slot) => {
            serial::write_str("ttf slot ");
            serial::write_u64(slot as u64);
        }
    }
    serial::write_str("\nloaded:\n");
    let faces = fonts::loaded_names();
    if faces.is_empty() {
        serial::write_str("  (none)\n");
    }
    for (slot, name, bytes) in faces {
        serial::write_str("  [");
        serial::write_u64(slot as u64);
        serial::write_str("] ");
        serial::write_str(&name);
        serial::write_str(" ");
        serial::write_u64(bytes as u64);
        serial::write_str(" bytes\n");
    }
    let (rasterized, hits, cached) = fonts::stats();
    serial::write_str("glyphs: rasterized ");
    serial::write_u64(rasterized);
    serial::write_str(", cache hits ");
    serial::write_u64(hits);
    serial::write_str(", cached ");
    serial::write_u64(cached as u64);
    serial::write_str("\n");
}

fn handle_font_command(args: &[u8], desktop: &mut DesktopState) {
    let text = core::str::from_utf8(args).unwrap_or("").trim();
    let mut parts = text.split_whitespace();
    match parts.next().unwrap_or("") {
        "load" => {
            let Some(name) = parts.next() else {
                serial::write_str("用法：font load FILE.TTF\n");
                return;
            };
            match fonts::load_ttf(name) {
                Ok(slot) => {
                    fonts::set_active(fonts::ActiveFont::Ttf(slot));
                    serial::write_str("已加载并启用 ");
                    serial::write_str(name);
                    serial::write_str("（槽位 ");
                    serial::write_u64(slot as u64);
                    serial::write_str("）\n");
                    desktop.view = DesktopView::Settings;
                    desktop.settings_page = 0;
                }
                Err(error) => {
                    serial::write_str("字体加载失败：");
                    serial::write_str(error);
                    serial::write_str("\n");
                }
            }
        }
        "use" => match parts.next().unwrap_or("") {
            "builtin" | "0b" => fonts::set_active(fonts::ActiveFont::Builtin),
            value => match value.parse::<u8>() {
                Ok(slot) => fonts::set_active(fonts::ActiveFont::Ttf(slot)),
                Err(_) => serial::write_str("用法：font use builtin|<槽位>\n"),
            },
        },
        "size" => {
            if let Some(value) = parts.next().and_then(|value| value.parse::<i32>().ok()) {
                style::update(|visuals| {
                    visuals.font_scale = value.clamp(80, 160) as u8;
                });
                serial::write_str("字号已更新。\n");
            } else {
                serial::write_str("用法：font size 80-160\n");
            }
        }
        "stats" => {
            let (rasterized, hits, cached) = fonts::stats();
            serial::write_str("glyphs: rasterized ");
            serial::write_u64(rasterized);
            serial::write_str(", cache hits ");
            serial::write_u64(hits);
            serial::write_str(", cached ");
            serial::write_u64(cached as u64);
            serial::write_str("\n");
        }
        _ => report_fonts(),
    }
    desktop.view = DesktopView::Settings;
}

fn parse_hex_color(input: &[u8]) -> Option<[u8; 3]> {
    let text = core::str::from_utf8(input).ok()?.trim();
    if text.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(text, 16).ok()?;
    Some([
        ((value >> 16) & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        (value & 0xff) as u8,
    ])
}

fn handle_ui_command(args: &[u8], desktop: &mut DesktopState) {
    let text = core::str::from_utf8(args).unwrap_or("").trim();
    let mut parts = text.split_whitespace();
    let command = parts.next().unwrap_or("");
    if command == "reset" {
        style::reset();
        serial::write_str("视觉参数已恢复默认。\n");
        return;
    }
    if command == "stats" {
        report_ui_stats();
        return;
    }
    if command == "kinds" {
        report_ui_kinds();
        return;
    }
    if command == "kind" {
        let kind_name = parts.next().unwrap_or("");
        let kind = match kind_name {
            "panel" | "0" => Some(style::WidgetKind::Panel),
            "button" | "1" => Some(style::WidgetKind::Button),
            "label" | "2" => Some(style::WidgetKind::Label),
            "list" | "3" => Some(style::WidgetKind::List),
            "slider" | "4" => Some(style::WidgetKind::Slider),
            _ => None,
        };
        let Some(kind) = kind else {
            serial::write_str("用法：ui kind panel|button|label|list|slider PARAM VALUE\n");
            return;
        };
        let param_name = parts.next().unwrap_or("");
        let value = parts.next().and_then(|value| value.parse::<i32>().ok());
        let param = match param_name {
            "radius" => Some(style::Param::SkinRadius),
            "alpha" => Some(style::Param::SkinAlpha),
            "padding" => Some(style::Param::SkinPadding),
            "text" => Some(style::Param::SkinText),
            "hover" => Some(style::Param::SkinHover),
            "border" => Some(style::Param::SkinBorder),
            _ => None,
        };
        if let (Some(param), Some(value)) = (param, value) {
            style::update(|visuals| param.set(visuals, kind, value));
            serial::write_str("控件参数已更新。\n");
        } else {
            serial::write_str("用法：ui kind panel radius 20 / alpha 200 / padding 12 / text 100 / hover 20 / border 10\n");
        }
        return;
    }
    let param = match command {
        "opacity" => Some(style::Param::Opacity),
        "blur" => Some(style::Param::Blur),
        "shadow" => Some(style::Param::Shadow),
        "radius" => Some(style::Param::Radius),
        "glass" => Some(style::Param::Glass),
        "font" => Some(style::Param::FontScale),
        "dock" => Some(style::Param::DockAlpha),
        "icons" => Some(style::Param::IconScale),
        _ => None,
    };
    let Some(param) = param else {
        serial::write_str("用法：ui opacity|blur|shadow|radius|glass|font|dock|icons VALUE\n");
        return;
    };
    let Some(value) = parts.next().and_then(|value| value.parse::<i32>().ok()) else {
        serial::write_str("缺少数值。\n");
        return;
    };
    style::update(|visuals| param.set(visuals, style::WidgetKind::Panel, value));
    serial::write_str(&alloc::format!("{} = {}\n", param.name(), value));
    desktop.view = DesktopView::Settings;
}

fn switch_value(input: &[u8], current: bool) -> bool {
    if input.ends_with(b"on") {
        true
    } else if input.ends_with(b"off") {
        false
    } else {
        !current
    }
}

fn parse_percentage(input: &[u8]) -> Option<u8> {
    let value = core::str::from_utf8(input).ok()?.parse::<u8>().ok()?;
    (value <= 100).then_some(value)
}

fn cmos_read(register: u8) -> u8 {
    unsafe {
        core::arch::asm!("out dx, al", in("dx") 0x70u16, in("al") register);
        let value: u8;
        core::arch::asm!("in al, dx", in("dx") 0x71u16, out("al") value);
        value
    }
}

fn read_rtc() -> Rtc {
    for _ in 0..100_000 {
        if cmos_read(0x0a) & 0x80 == 0 {
            break;
        }
    }
    let second = cmos_read(0x00);
    let minute = cmos_read(0x02);
    let hour = cmos_read(0x04);
    let weekday = cmos_read(0x06);
    let day = cmos_read(0x07);
    let month = cmos_read(0x08);
    let year = cmos_read(0x09);
    let status_b = cmos_read(0x0b);
    let binary = status_b & 0x04 != 0;
    let hour_24 = status_b & 0x02 != 0;
    let convert = |value: u8| -> u8 {
        if binary {
            value
        } else {
            (value >> 4) * 10 + (value & 0x0f)
        }
    };
    let mut hour = convert(hour);
    if !hour_24 {
        let pm = hour & 0x80 != 0;
        hour &= 0x7f;
        if pm && hour < 12 {
            hour += 12;
        }
    }
    Rtc {
        year: 2000 + u16::from(convert(year)),
        month: convert(month),
        day: convert(day),
        hour,
        minute: convert(minute),
        second: convert(second),
        weekday: convert(weekday),
    }
}

fn report_memory(boot_info: &BootInfo) {
    let usable_bytes = boot_info
        .memory_regions
        .iter()
        .filter(|region| region.kind == bootloader_api::info::MemoryRegionKind::Usable)
        .fold(0u64, |total, region| {
            total.saturating_add(region.end.saturating_sub(region.start))
        });
    USABLE_MEMORY_MIB.store(usable_bytes / (1024 * 1024), Ordering::Relaxed);
    serial::write_str("usable RAM: ");
    serial::write_u64(usable_bytes / (1024 * 1024));
    serial::write_str(" MiB across bootloader-reported regions\n");
}

fn scancode_to_input(code: u8, shift: &mut bool) -> Option<u8> {
    if EXTENDED_KEY.swap(false, Ordering::Relaxed) {
        return match code {
            0x48 => Some(KEY_UP),
            0x50 => Some(KEY_DOWN),
            0x4b => Some(KEY_LEFT),
            0x4d => Some(KEY_RIGHT),
            0x5b | 0x5c => {
                SUPER_DOWN.store(true, Ordering::Relaxed);
                None
            }
            0xdb | 0xdc => {
                SUPER_DOWN.store(false, Ordering::Relaxed);
                None
            }
            0x38 => {
                if !ALT_DOWN.swap(true, Ordering::Relaxed) {
                    Some(KEY_LAUNCHER)
                } else {
                    None
                }
            }
            0xb8 => {
                ALT_DOWN.store(false, Ordering::Relaxed);
                None
            }
            _ => None,
        };
    }
    match code {
        0xe0 => {
            EXTENDED_KEY.store(true, Ordering::Relaxed);
            None
        }
        0x38 => {
            if !ALT_DOWN.swap(true, Ordering::Relaxed) {
                Some(KEY_LAUNCHER)
            } else {
                None
            }
        }
        0xb8 => {
            ALT_DOWN.store(false, Ordering::Relaxed);
            None
        }
        0x13 if SUPER_DOWN.load(Ordering::Relaxed) => Some(KEY_LAUNCHER),
        0x2a | 0x36 => {
            *shift = true;
            None
        }
        0xaa | 0xb6 => {
            *shift = false;
            None
        }
        0x0f => Some(9), // Tab
        0x01 => Some(27),
        0x1c => Some(b'\n'),
        0x0e => Some(8),
        code if code < 0x80 => scancode_to_ascii(code, *shift),
        _ => None,
    }
}

fn poll_ps2_event(
    shift: &mut bool,
    mouse: &mut MousePacketParser,
) -> Option<InputEvent> {
    for _ in 0..16 {
        let Some((is_mouse, byte)) = interrupts::poll_ps2_output() else {
            break;
        };
        if is_mouse {
            if let Some(event) = mouse.push(byte) {
                return Some(InputEvent::Mouse(event));
            }
        } else if let Some(key) = scancode_to_input(byte, shift) {
            return Some(InputEvent::Key(key));
        }
    }
    None
}

fn read_input_event(shift: &mut bool, mouse: &mut MousePacketParser) -> InputEvent {
    loop {
        network::poll();
        xhci::poll();
        uhci::poll();
        ehci::poll();
        ps2::poll();
        if let Some(scancode) = interrupts::pop_scancode() {
            if let Some(key) = scancode_to_input(scancode, shift) {
                return InputEvent::Key(key);
            }
        }
        if let Some(byte) = serial::try_read_byte() {
            return InputEvent::Serial(byte);
        }
        if let Some(byte) = interrupts::pop_mouse_byte() {
            if let Some(event) = mouse.push(byte) {
                return InputEvent::Mouse(event);
            }
        }
        let ticks = interrupts::ticks();
        if framesched::poll(ticks).is_some() {
            return InputEvent::Frame;
        }
        let second = ticks / interrupts::TICKS_PER_SECOND;
        if LAST_CLOCK_SECOND.load(Ordering::Relaxed) != second {
            LAST_CLOCK_SECOND.store(second, Ordering::Relaxed);
            return InputEvent::Tick;
        }
        interrupts::wait_for_interrupt();
    }
}

fn scancode_to_ascii(code: u8, shift: bool) -> Option<u8> {
    let (normal, shifted) = match code {
        0x02..=0x0b => {
            let index = (code - 0x02) as usize;
            (
                [b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0'][index],
                [b'!', b'@', b'#', b'$', b'%', b'^', b'&', b'*', b'(', b')'][index],
            )
        }
        0x10..=0x19 => letter_row(b"qwertyuiop", code - 0x10),
        0x1e..=0x26 => letter_row(b"asdfghjkl", code - 0x1e),
        0x2c..=0x32 => letter_row(b"zxcvbnm", code - 0x2c),
        0x39 => (b' ', b' '),
        0x0c => (b'-', b'_'),
        0x0d => (b'=', b'+'),
        0x1a => (b'[', b'{'),
        0x1b => (b']', b'}'),
        0x27 => (b';', b':'),
        0x28 => (b'\'', b'"'),
        0x29 => (b'`', b'~'),
        0x2b => (b'\\', b'|'),
        0x33 => (b',', b'<'),
        0x34 => (b'.', b'>'),
        0x35 => (b'/', b'?'),
        _ => return None,
    };
    Some(if shift { shifted } else { normal })
}

fn letter_row(row: &[u8], index: u8) -> (u8, u8) {
    let lower = row[index as usize];
    (lower, lower - b'a' + b'A')
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    serial::write_str("PANIC: ");
    if let Some(location) = info.location() {
        serial::write_str(location.file());
        serial::write_str(":");
        serial::write_u64(location.line() as u64);
        serial::write_str(" ");
    }
    serial::write_str(info.message().as_str().unwrap_or("<non-str>"));
    serial::write_str("\n");
    halt()
}

#[alloc_error_handler]
fn allocation_error(layout: Layout) -> ! {
    serial::write_str("Kernel heap allocation failed for ");
    serial::write_u64(layout.size() as u64);
    serial::write_str(" bytes.\n");
    halt()
}
// kernel/src/mouse_driver.rs
use core::arch::global_asm;

global_asm!(include_str!("ps2.asm"));

extern "C" {
    fn ps2_read(port: u16) -> u8;
    fn ps2_write(port: u16, data: u8);
}

const PS2_DATA_PORT: u16 = 0x60;
const PS2_STATUS_PORT: u16 = 0x64;
const PS2_COMMAND_PORT: u16 = 0x64;

#[derive(Debug, Clone, Copy)]
pub struct MouseState {
    pub x: i32,
    pub y: i32,
    pub left_click: bool,
    pub right_click: bool,
}

// ==========================================
// 鼠标驱动
// ==========================================
pub struct Ps2Mouse {
    packet: [u8; 3],
    packet_index: usize,
    pub state: MouseState,
    screen_width: i32,
    screen_height: i32,
}

impl Ps2Mouse {
    pub const fn new(width: i32, height: i32) -> Self {
        Self {
            packet: [0; 3],
            packet_index: 0,
            state: MouseState { x: width / 2, y: height / 2, left_click: false, right_click: false },
            screen_width: width,
            screen_height: height,
        }
    }

    /// 初始化 PS/2 鼠标
    pub fn init(&mut self) -> bool {
        unsafe {
            ps2_write(PS2_COMMAND_PORT, 0xA8);
            io_delay();

            ps2_write(PS2_COMMAND_PORT, 0x20);
            io_delay();
            let mut status = ps2_read(PS2_DATA_PORT);
            status |= 0x02; 
            status &= !0x20; 
            ps2_write(PS2_COMMAND_PORT, 0x60);
            io_delay();
            ps2_write(PS2_DATA_PORT, status);
            io_delay();

            self.write_mouse(0xF6);
            if self.read_mouse() != 0xFA { return false; }

            self.write_mouse(0xF4);
            if self.read_mouse() != 0xFA { return false; }

            true
        }
    }

    unsafe fn write_mouse(&self, data: u8) {
        ps2_write(PS2_COMMAND_PORT, 0xD4);
        io_delay();
        ps2_write(PS2_DATA_PORT, data);
        io_delay();
    }

    unsafe fn read_mouse(&self) -> u8 {
        for _ in 0..100_000 {
            if ps2_read(PS2_STATUS_PORT) & 0x01 != 0 {
                return ps2_read(PS2_DATA_PORT);
            }
        }
        0
    }

    /// 在系统主循环中不断调用此函数，用来处理鼠标移动和点击
    pub fn poll(&mut self) {
        unsafe {
            if ps2_read(PS2_STATUS_PORT) & 0x01 != 0 {
                let byte = ps2_read(PS2_DATA_PORT);

                if self.packet_index == 0 && (byte & 0x08) == 0 {
                    return; 
                }

                self.packet[self.packet_index] = byte;
                self.packet_index += 1;

                if self.packet_index == 3 {
                    self.packet_index = 0;
                    self.process_packet();
                }
            }
        }
    }

    fn process_packet(&mut self) {
        let flags = self.packet[0];
        self.state.left_click = (flags & 0x01) != 0;
        self.state.right_click = (flags & 0x02) != 0;

        let dx = self.packet[1] as i8 as i32;
        let dy = self.packet[2] as i8 as i32;

        self.state.x = (self.state.x + dx).clamp(0, self.screen_width - 1);
        self.state.y = (self.state.y - dy).clamp(0, self.screen_height - 1);
    }
}
// ---------------------------------------------------------------------------
// 2026-12-13：mmap / 共享内存 / 动态链接演示（串口 shell）
// ---------------------------------------------------------------------------

/// 演示程序由 `cxx/build-vm-demos.sh` 构建后嵌进内核。
static MMAP_DEMO_ELF: &[u8] = include_bytes!("../assets/mmapdemo.elf");
static SHM_DEMO_ELF: &[u8] = include_bytes!("../assets/shmdemo.elf");
static DL_DEMO_ELF: &[u8] = include_bytes!("../assets/dldemo.elf");

/// 跑一轮 ring3 ELF 会话并把用户态输出打印到串口。
fn run_guest_elf_session(images: &[&[u8]]) {
    match proc::run_elf_session(images) {
        Ok(report) => {
            serial::write_str("--- guest output ---\n");
            serial::write_str(&report.output);
            serial::write_str("--- processes=");
            serial::write_u64(report.processes.len() as u64);
            serial::write_str(" switches=");
            serial::write_u64(report.switches);
            serial::write_str(" ticks=");
            serial::write_u64(report.ticks);
            serial::write_str(" wall_ticks=");
            serial::write_u64(report.wall_ticks);
            serial::write_str("\n");
            let mut failed = 0u64;
            for process in &report.processes {
                if process.exit_code != Some(0) {
                    failed = failed.saturating_add(1);
                }
            }
            serial::write_str(if failed == 0 {
                "result: all guest processes exited with code 0\n"
            } else {
                "result: some guest processes did not exit cleanly\n"
            });
        }
        Err(error) => {
            serial::write_str("guest session failed: ");
            serial::write_str(error);
            serial::write_str("\n");
        }
    }
}


// ===========================================================================
// 第二阶段的串口命令（簇 / 进程生命周期 / ext4 写入 / 汇编混编 / 资源预算）
// 落在 Live 桌面的串口 shell 里：不依赖 Console 与帧缓冲，串口日志就是证据。
// ===========================================================================

fn stage2_num(label: &str, value: u64) {
    serial::write_str(label);
    serial::write_u64(value);
    serial::write_str("\n");
}

fn stage2_report(input: &[u8]) {
    match input {
        b"cluster" => {
            if !fat32::fat32_is_mounted() {
                serial::write_str("cluster: FAT32 not mounted\n");
                return;
            }
            match fat32::fat32_cluster_stats() {
                Ok(stats) => {
                    stage2_num("cluster: total=", stats.total as u64);
                    stage2_num("cluster: free=", stats.free as u64);
                    stage2_num("cluster: used=", stats.used as u64);
                    stage2_num("cluster: bad=", stats.bad as u64);
                    stage2_num("cluster: free%=", stats.free_percent() as u64);
                    stage2_num("cluster: free_runs=", stats.free_runs as u64);
                    stage2_num("cluster: longest_run=", stats.largest_free_run as u64);
                    stage2_num("cluster: fragment=", stats.fragment_score() as u64);
                }
                Err(error) => {
                    serial::write_str("cluster: stats failed: ");
                    serial::write_str(error);
                    serial::write_str("\n");
                    return;
                }
            }
            match fat32::fat32_cluster_selftest() {
                Ok(test) => {
                    stage2_num("cluster: alloc_first=", test.first_cluster as u64);
                    stage2_num("cluster: chain_len=", test.chain_len as u64);
                    stage2_num("cluster: free_before=", test.stats_before.free as u64);
                    stage2_num("cluster: free_after_alloc=", test.stats_after_alloc.free as u64);
                    stage2_num("cluster: free_after_free=", test.stats_after_free.free as u64);
                    stage2_num("cluster: fsinfo_free=", test.fsinfo_free as u64);
                    if test.refilled && test.chain_len == test.requested {
                        serial::write_str("cluster: RESULT PASS\n");
                    } else {
                        serial::write_str("cluster: RESULT FAIL\n");
                    }
                }
                Err(error) => {
                    serial::write_str("cluster: selftest failed: ");
                    serial::write_str(error);
                    serial::write_str("\n");
                }
            }
        }
        b"asmdemo" => {
            let demo = asmx::run_demo();
            stage2_num("asmdemo: add3(7,11,13)=", demo.sum);
            stage2_num("asmdemo: callee_saved_preserved=", demo.callee_saved);
            stage2_num("asmdemo: entry_rsp_mod16=", demo.stack_align);
            stage2_num("asmdemo: stub_hits_before=", demo.stub_hits_before);
            stage2_num("asmdemo: stub_hits_after=", demo.stub_hits_after);
            stage2_num("asmdemo: stub_frame_rsp=", demo.frame_rsp);
            if demo.sum == 31
                && demo.callee_saved == 1
                && demo.stub_hits_after == demo.stub_hits_before + 2
            {
                serial::write_str("asmdemo: RESULT PASS\n");
            } else {
                serial::write_str("asmdemo: RESULT FAIL\n");
            }
        }
        b"forkdemo" => match proc::fork_demo() {
            Ok(report) => {
                stage2_num("fork: parent_pid=", report.parent);
                stage2_num("fork: child_pid=", report.child);
                stage2_num("fork: wait_status=", report.wait_status);
                stage2_num("fork: child_exit=", report.child_exit.unwrap_or(u64::MAX));
                stage2_num("fork: parent_exit=", report.parent_exit.unwrap_or(u64::MAX));
                stage2_num("fork: zombies=", report.zombies as u64);
                stage2_num("fork: switches=", report.switches);
                for line in report.output.iter() {
                    serial::write_str("fork: guest| ");
                    serial::write_str(line);
                    serial::write_str("\n");
                }
                if report.reaped {
                    serial::write_str("fork: RESULT PASS\n");
                } else {
                    serial::write_str("fork: RESULT FAIL\n");
                }
            }
            Err(error) => {
                serial::write_str("fork: failed: ");
                serial::write_str(error);
                serial::write_str("\n");
            }
        },
        b"ext4write" => {
            // 启动早期 ext4 试探发生在块设备就绪之前，这里按需重试挂载。
            if !ext4::ext4_is_mounted() {
                // 启动早期的 ext4 试探早于块设备就绪，这里按需挂载一次。
                match ext4::init_ext4(0) {
                    Ok(()) => serial::write_str("ext4write: mounted on demand\n"),
                    Err(error) => {
                        serial::write_str("ext4write: mount failed: ");
                        serial::write_str(error);
                        serial::write_str("\n");
                        return;
                    }
                }
            }
            match ext4::ext4_write_demo() {
                Ok(report) => {
                    serial::write_str("ext4write: path=");
                    serial::write_str(report.path);
                    serial::write_str("\n");
                    stage2_num("ext4write: inode=", report.inode as u64);
                    stage2_num("ext4write: blocks=", report.blocks);
                    stage2_num("ext4write: free_blocks_before=", report.free_blocks_before);
                    stage2_num("ext4write: free_blocks_after=", report.free_blocks_after);
                    stage2_num("ext4write: free_inodes_before=", report.free_inodes_before as u64);
                    stage2_num("ext4write: free_inodes_after=", report.free_inodes_after as u64);
                    stage2_num("ext4write: wrote_bytes=", report.bytes_written as u64);
                    stage2_num("ext4write: read_back=", report.read_back as u64);
                    stage2_num("ext4write: dir_listed=", report.dir_listed as u64);
                    if report.content_match && report.dir_listed {
                        serial::write_str("ext4write: RESULT PASS\n");
                    } else {
                        serial::write_str("ext4write: RESULT FAIL\n");
                    }
                }
                Err(error) => {
                    serial::write_str("ext4write: failed: ");
                    serial::write_str(error);
                    serial::write_str("\n");
                }
            }
        }
        b"membudget" => {
            stage2_num("budget: heap_kib=", (KERNEL_HEAP_SIZE / 1024) as u64);
            if let Ok(stats) = fat32::fat32_cluster_stats() {
                stage2_num("budget: fat32_map_kib=", (stats.total as u64 * 4) / 1024);
                stage2_num("budget: fat32_clusters=", stats.total as u64);
            }
            if let Ok(geometry) = ext4::ext4_geometry() {
                stage2_num("budget: ext4_block_size=", geometry.block_size as u64);
                stage2_num("budget: ext4_groups=", geometry.groups as u64);
                stage2_num("budget: ext4_free_blocks=", geometry.free_blocks);
                stage2_num("budget: ext4_free_inodes=", geometry.free_inodes as u64);
            }
            stage2_num("budget: per_process_floor_kib=", 12);
            stage2_num("budget: task_stack_kib=", (threads::TASK_STACK_SIZE / 1024) as u64);
            stage2_num("budget: task_slots=", threads::TASK_SLOTS as u64);
        }
        _ => serial::write_str("stage2: unknown\n"),
    }
}


// ---------------------------------------------------------------------------
// 运行期 shell 宏：define/list/run，回放走同一个分派函数。
// ---------------------------------------------------------------------------
static mut SHELL_MACRO: Option<(alloc::string::String, alloc::string::String)> = None;
static mut SHELL_MACRO_DEPTH: u8 = 0;

fn stage2_macro(input: &[u8], desktop: &mut DesktopState) {
    let text = match core::str::from_utf8(input) {
        Ok(value) => value,
        Err(_) => {
            serial::write_str("macro: 命令必须是 ASCII\n");
            return;
        }
    };
    let mut parts = text.splitn(3, ' ');
    let _ = parts.next();
    let sub = parts.next().unwrap_or("").trim();
    match sub {
        "define" => {
            let rest = parts.next().unwrap_or("").trim();
            let mut pair = rest.splitn(2, ' ');
            let name = pair.next().unwrap_or("").trim();
            let body = pair.next().unwrap_or("").trim();
            if name.is_empty() || body.is_empty() {
                serial::write_str("macro: 用法 macro define NAME cmd1;cmd2\n");
                return;
            }
            unsafe {
                SHELL_MACRO = Some((
                    alloc::string::String::from(name),
                    alloc::string::String::from(body),
                ));
            }
            serial::write_str("macro: 已定义 ");
            serial::write_str(name);
            serial::write_str(" => ");
            serial::write_str(body);
            serial::write_str("\n");
        }
        "list" => {
            let saved = unsafe { SHELL_MACRO.clone() };
            match saved {
                Some((name, body)) => {
                    serial::write_str("macro: 1 个宏\n");
                    serial::write_str("macro:   ");
                    serial::write_str(&name);
                    serial::write_str(" => ");
                    serial::write_str(&body);
                    serial::write_str("\n");
                }
                None => serial::write_str("macro: 没有定义任何宏\n"),
            }
        }
        "run" => {
            let want = parts.next().unwrap_or("").trim();
            let saved = unsafe { SHELL_MACRO.clone() };
            let (name, body) = match saved {
                Some(entry) if entry.0 == want => entry,
                _ => {
                    serial::write_str("macro: 没有这个宏: ");
                    serial::write_str(want);
                    serial::write_str("\n");
                    return;
                }
            };
            let depth = unsafe { SHELL_MACRO_DEPTH };
            if depth >= 3 {
                serial::write_str("macro: 递归过深，已中止\n");
                return;
            }
            unsafe { SHELL_MACRO_DEPTH = depth + 1; }
            serial::write_str("macro: 回放 ");
            serial::write_str(&name);
            serial::write_str("\n");
            let mut steps = 0u64;
            for step in body.split(';') {
                let step = step.trim();
                if step.is_empty() {
                    continue;
                }
                steps += 1;
                serial::write_str("macro> ");
                serial::write_str(step);
                serial::write_str("\n");
                run_shell_command(step.as_bytes(), desktop);
            }
            unsafe { SHELL_MACRO_DEPTH = depth; }
            serial::write_str("macro: 回放结束 steps=");
            serial::write_u64(steps);
            serial::write_str("\n");
        }
        _ => serial::write_str("macro: 用法 macro define|list|run\n"),
    }
}
