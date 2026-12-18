//! wm.rs — CreamOS 桌面窗口管理器
//!
//! 每个应用是一个独立窗口：可移动、可缩放、可最小化/最大化、有焦点态与层级。
//! 应用内容按自己的原生设计布局绘制，再由窗口矩形统一做等比缩放与裁剪，
//! 所以所有界面共享同一套窗口外观（标题栏、红绿灯、焦点描边），不会再各写一套。

use super::*;
use crate::animation::Tween;
use crate::sync::Mutex;

/// 顶栏高度（设计像素）。
pub const TOP_BAR_H: i32 = 48;
/// 窗口标题栏高度。
pub const CHROME_H: i32 = 44;
/// 应用自带标题条的高度：统一外观后从内容层裁掉。
pub const CHROME_CROP: i32 = 46;
/// Dock 顶边。
pub const DOCK_TOP: i32 = 800;
/// 缩放下限。
pub const MIN_W: i32 = 460;
pub const MIN_H: i32 = 340;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Body,
    Title,
    Close,
    Minimize,
    Maximize,
    Grip,
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Frame {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn deflate(&self, amount: i32) -> Self {
        Self::new(
            self.x + amount,
            self.y + amount,
            (self.w - amount * 2).max(1),
            (self.h - amount * 2).max(1),
        )
    }
}

/// 可开窗的应用集合。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum App {
    Settings,
    Files,
    Notes,
    Browser,
    Writer,
    Calculator,
    Calendar,
    Terminal,
    Tasks,
}

pub const APP_COUNT: usize = 9;

pub const APPS: [App; APP_COUNT] = [
    App::Settings,
    App::Files,
    App::Notes,
    App::Browser,
    App::Writer,
    App::Calculator,
    App::Calendar,
    App::Terminal,
    App::Tasks,
];

impl App {
    pub fn index(self) -> usize {
        match self {
            App::Settings => 0,
            App::Files => 1,
            App::Notes => 2,
            App::Browser => 3,
            App::Writer => 4,
            App::Calculator => 5,
            App::Calendar => 6,
            App::Terminal => 7,
            App::Tasks => 8,
        }
    }

    pub fn view(self) -> DesktopView {
        match self {
            App::Settings => DesktopView::Settings,
            App::Files => DesktopView::Files,
            App::Notes => DesktopView::Notes,
            App::Browser => DesktopView::Browser,
            App::Writer => DesktopView::Writer,
            App::Calculator => DesktopView::Calculator,
            App::Calendar => DesktopView::Calendar,
            App::Terminal => DesktopView::Terminal,
            App::Tasks => DesktopView::Tasks,
        }
    }

    pub fn from_view(view: DesktopView) -> Option<Self> {
        match view {
            DesktopView::Settings => Some(App::Settings),
            DesktopView::Files => Some(App::Files),
            DesktopView::Notes => Some(App::Notes),
            DesktopView::Browser => Some(App::Browser),
            DesktopView::Writer => Some(App::Writer),
            DesktopView::Calculator => Some(App::Calculator),
            DesktopView::Calendar => Some(App::Calendar),
            DesktopView::Terminal => Some(App::Terminal),
            DesktopView::Tasks => Some(App::Tasks),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            App::Settings => "系统设置",
            App::Files => "文件",
            App::Notes => "便笺",
            App::Browser => "浏览器",
            App::Writer => "文稿",
            App::Calculator => "计算器",
            App::Calendar => "日历",
            App::Terminal => "终端",
            App::Tasks => "任务管理器",
        }
    }

    /// 应用原生布局所在的矩形（各应用 draw_* 里写死的窗口位置）。
    pub fn native(self) -> Frame {
        match self {
            App::Settings => Frame::new(176, 56, 1088, 764),
            App::Files => Frame::new(144, 96, 1152, 684),
            App::Notes => Frame::new(144, 96, 1152, 672),
            App::Browser => Frame::new(96, 56, 1248, 788),
            App::Writer => Frame::new(96, 56, 1248, 788),
            App::Calculator => Frame::new(480, 88, 480, 720),
            App::Calendar => Frame::new(144, 72, 1152, 752),
            App::Terminal => Frame::new(180, 72, 1080, 620),
            App::Tasks => Frame::new(180, 72, 1080, 620),
        }
    }

    /// 初始窗口位置：略作错位，避免多个窗口完全重叠。
    pub fn default_frame(self) -> Frame {
        let native = self.native();
        match self {
            App::Settings => Frame::new(176, 64, 1088, 732),
            App::Files => Frame::new(152, 96, 1136, 668),
            App::Notes => Frame::new(196, 120, 1104, 640),
            App::Browser => Frame::new(96, 56, 1248, 736),
            App::Writer => Frame::new(120, 64, 1200, 720),
            App::Calculator => Frame::new(848, 128, 420, 630),
            App::Calendar => Frame::new(152, 88, 1136, 700),
            App::Terminal => Frame::new(190, 96, 1040, 596),
            App::Tasks => Frame::new(200, 110, 1030, 590),
        }
    }
}

#[derive(Clone, Copy)]
struct Window {
    app: App,
    rect: Frame,
    restore: Frame,
    open: bool,
    minimized: bool,
    maximized: bool,
}

#[derive(Clone, Copy)]
struct Drag {
    app: App,
    resize: bool,
    grab_x: i32,
    grab_y: i32,
    start: Frame,
}

struct Wm {
    windows: [Window; APP_COUNT],
    /// 自底向顶的层级顺序。
    order: [App; APP_COUNT],
    order_len: usize,
    focus: Option<App>,
    drag: Option<Drag>,
    /// 最近一次点击落点，用于标题栏按钮的悬停反馈。
    hover: (i32, i32),
    /// 每个窗口的开窗动画进度（0 = 刚开始，1000 = 完成）。
    anim: [Tween; APP_COUNT],
    /// 上一帧动画推进覆盖的区域（起止两帧的并集），供局部提交。
    advance_damage: Option<Frame>,
    /// 拖拽/缩放时窗口位移覆盖的区域（旧位置 ∪ 新位置）。
    drag_damage: Option<Frame>,
}

impl Wm {
    const fn new() -> Self {
        let mut windows = [Window {
            app: App::Settings,
            rect: Frame::new(0, 0, 1, 1),
            restore: Frame::new(0, 0, 1, 1),
            open: false,
            minimized: false,
            maximized: false,
        }; APP_COUNT];
        let mut index = 0;
        while index < APP_COUNT {
            let app = APPS[index];
            windows[index] = Window {
                app,
                rect: Frame::new(0, 0, 1, 1),
                restore: Frame::new(0, 0, 1, 1),
                open: false,
                minimized: false,
                maximized: false,
            };
            index += 1;
        }
        let mut order = [App::Settings; APP_COUNT];
        let mut index = 0;
        while index < APP_COUNT {
            order[index] = APPS[index];
            index += 1;
        }
        Self {
            windows,
            order,
            order_len: 0,
            focus: None,
            drag: None,
            hover: (0, 0),
            anim: [Tween::completed(1000); APP_COUNT],
            advance_damage: None,
            drag_damage: None,
        }
    }

    fn slot(&mut self, app: App) -> &mut Window {
        &mut self.windows[app.index()]
    }

    fn window(&self, app: App) -> &Window {
        &self.windows[app.index()]
    }

    fn raise(&mut self, app: App) {
        let mut kept = [App::Settings; APP_COUNT];
        let mut length = 0;
        let mut index = 0;
        while index < self.order_len {
            let candidate = self.order[index];
            if candidate != app {
                kept[length] = candidate;
                length += 1;
            }
            index += 1;
        }
        kept[length] = app;
        self.order = kept;
        self.order_len = length + 1;
        self.focus = Some(app);
    }
}

static WM: Mutex<Wm> = Mutex::new(Wm::new());

/// 打开（或聚焦）一个应用窗口。
pub fn open(app: App) {
    let mut wm = WM.lock();
    if !wm.window(app).open {
        let slot = app.index();
        // 两段关键帧：先轻微过冲再回落，曲线由动画引擎的 keyframe 函数提供。
        wm.anim[slot] = Tween::overshoot(0, 1000, 240);
    }
    let work = work_area();
    {
        let window = wm.slot(app);
        if !window.open {
            window.open = true;
            window.minimized = false;
            window.maximized = false;
            window.rect = app.default_frame();
            if window.rect.bottom() > work.bottom() {
                window.rect.y = (work.bottom() - window.rect.h).max(TOP_BAR_H + 8);
            }
            if window.rect.right() > work.right() {
                window.rect.x = (work.right() - window.rect.w).max(8);
            }
        }
        window.minimized = false;
    }
    wm.raise(app);
}

pub fn close(app: App) {
    let mut wm = WM.lock();
    wm.slot(app).open = false;
    wm.slot(app).minimized = false;
    let mut kept = [App::Settings; APP_COUNT];
    let mut length = 0;
    let mut index = 0;
    while index < wm.order_len {
        let candidate = wm.order[index];
        if candidate != app {
            kept[length] = candidate;
            length += 1;
        }
        index += 1;
    }
    wm.order = kept;
    wm.order_len = length;
    wm.focus = top_visible(&wm);
}

pub fn minimize(app: App) {
    let mut wm = WM.lock();
    wm.slot(app).minimized = true;
    wm.focus = top_visible(&wm);
}

pub fn toggle_maximize(app: App) {
    let work = work_area();
    let mut wm = WM.lock();
    let window = wm.slot(app);
    if window.maximized {
        window.rect = window.restore;
        window.maximized = false;
    } else {
        window.restore = window.rect;
        window.rect = Frame::new(work.x, work.y, work.w, work.h);
        window.maximized = true;
    }
    window.minimized = false;
    wm.raise(app);
}

pub fn focus(app: App) {
    WM.lock().raise(app);
}

pub fn focused() -> Option<App> {
    WM.lock().focus
}

pub fn is_open(app: App) -> bool {
    let wm = WM.lock();
    let window = wm.window(app);
    window.open && !window.minimized
}

pub fn any_open(app: App) -> bool {
    let wm = WM.lock();
    wm.window(app).open
}

/// 窗口进度条动画：0 → 1000。用于开窗时的一小段「长出」过渡。
pub fn anim_of(app: App) -> u16 {
    WM.lock().anim[app.index()].value().clamp(0, 1000) as u16
}

/// 推进所有正在进行的窗口动画；返回本帧是否有窗口需要重绘。
///
/// `elapsed_ms` 是帧调度器给出的实测间隔，掉帧时会自动追平进度。
/// 本帧变化的起止几何取并集记到 `advance_damage`，供合成器局部提交。
pub fn advance_anim(elapsed_ms: u32) -> bool {
    let mut wm = WM.lock();
    let mut changed = false;
    wm.advance_damage = None;
    let mut index = 0;
    while index < 8 {
        let window = wm.windows[index];
        if window.open && wm.anim[index].is_running() {
            let before = wm.anim[index].value().clamp(0, 1000) as u16;
            let stepped = wm.anim[index].advance(elapsed_ms);
            let after = wm.anim[index].value().clamp(0, 1000) as u16;
            if stepped || before != after {
                let covered = union_frame(anim_frame(window.rect, before), window.rect);
                let covered = union_frame(covered, anim_frame(window.rect, after));
                wm.advance_damage = Some(match wm.advance_damage {
                    Some(previous) => union_frame(previous, covered),
                    None => covered,
                });
                changed = true;
            }
        }
        index += 1;
    }
    changed
}

pub fn finish_animations() -> bool {
    let mut wm = WM.lock();
    let mut changed = false;
    wm.advance_damage = None;
    for index in 0..wm.anim.len() {
        let window = wm.windows[index];
        if window.open && wm.anim[index].is_running() {
            let before = wm.anim[index].value().clamp(0, 1000) as u16;
            if wm.anim[index].finish() {
                let covered = union_frame(anim_frame(window.rect, before), window.rect);
                wm.advance_damage = Some(match wm.advance_damage {
                    Some(previous) => union_frame(previous, covered),
                    None => covered,
                });
                changed = true;
            }
        }
    }
    changed
}

/// 动画中的过渡矩形：以窗口中心为原点等比缩放。
fn anim_frame(frame: Frame, t: u16) -> Frame {
    if t >= 1000 {
        return frame;
    }
    let s = 940 + 60 * i32::from(t) / 1000;
    let w = (frame.w * s / 1000).max(1);
    let h = (frame.h * s / 1000).max(1);
    Frame::new(
        frame.x + (frame.w - w) / 2,
        frame.y + (frame.h - h) / 2,
        w,
        h,
    )
}

/// 本帧动画推进覆盖的区域（设计坐标），含阴影余量，供局部重绘裁剪。
///
/// 包含动画起止两帧的几何，动画刚好结束的那一帧也能把最终位置画完。
pub fn animation_damage() -> Option<Frame> {
    WM.lock()
        .advance_damage
        .map(|frame| Frame::new(frame.x - 34, frame.y - 34, frame.w + 68, frame.h + 68))
}

/// 本帧拖拽/缩放位移覆盖的区域（设计坐标），含阴影余量。
pub fn drag_damage() -> Option<Frame> {
    WM.lock()
        .drag_damage
        .map(|frame| Frame::new(frame.x - 34, frame.y - 34, frame.w + 68, frame.h + 68))
}

fn union_frame(a: Frame, b: Frame) -> Frame {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    Frame::new(x, y, right - x, bottom - y)
}

pub fn dragging() -> bool {
    WM.lock().drag.is_some()
}

/// 桌面可用区域（顶栏之下、Dock 之上）。
pub fn work_area() -> Frame {
    Frame::new(14, TOP_BAR_H + 8, 1412, 728)
}

fn top_visible(wm: &Wm) -> Option<App> {
    let mut index = wm.order_len;
    while index > 0 {
        index -= 1;
        let app = wm.order[index];
        let window = wm.window(app);
        if window.open && !window.minimized {
            return Some(app);
        }
    }
    None
}

pub fn visible_windows() -> [Option<App>; 8] {
    let wm = WM.lock();
    let mut list = [None; 8];
    let mut index = 0;
    while index < wm.order_len && index < 8 {
        let app = wm.order[index];
        let window = wm.window(app);
        if window.open && !window.minimized {
            list[index] = Some(app);
        }
        index += 1;
    }
    list
}

pub fn frame_of(app: App) -> Option<Frame> {
    let wm = WM.lock();
    let window = wm.window(app);
    if window.open && !window.minimized {
        Some(window.rect)
    } else {
        None
    }
}

/// 顶部可见窗口在指定点的命中区域。
pub fn zone_at(x: i32, y: i32) -> Option<(App, Zone)> {
    let wm = WM.lock();
    let mut index = wm.order_len;
    while index > 0 {
        index -= 1;
        let app = wm.order[index];
        let window = wm.window(app);
        if !window.open || window.minimized {
            continue;
        }
        let rect = window.rect;
        if !rect.contains(x, y) {
            continue;
        }
        // 右下角缩放手柄。
        if x >= rect.right() - 26 && y >= rect.bottom() - 26 {
            return Some((app, Zone::Grip));
        }
        let title_bottom = rect.y + CHROME_H;
        if y < title_bottom {
            let lights_x = rect.x + 20;
            if y >= rect.y + 10 && y <= rect.y + 34 {
                if x >= lights_x - 8 && x < lights_x + 10 {
                    return Some((app, Zone::Close));
                }
                if x >= lights_x + 10 && x < lights_x + 28 {
                    return Some((app, Zone::Minimize));
                }
                if x >= lights_x + 28 && x < lights_x + 46 {
                    return Some((app, Zone::Maximize));
                }
            }
            return Some((app, Zone::Title));
        }
        return Some((app, Zone::Body));
    }
    None
}

/// 窗口内容映射：stage = (app_design + offset) * zoom / 1000。
pub fn mapping(app: App) -> Option<(i32, i32, u16)> {
    let frame = frame_of(app)?;
    Some(mapping_for(app, frame))
}

/// 按给定矩形算内容映射（动画期间用过渡矩形）。
fn mapping_for(app: App, frame: Frame) -> (i32, i32, u16) {
    let native = app.native();
    // 应用自己也会画一条标题条（玻璃底 + 红绿灯 + 标题）。
    // 窗口管理器统一接管外观后，这条自带标题条要裁掉，否则它会从
    // 统一标题栏下面露出来，出现「两层标题」。
    // 文件管理器按设计稿整窗自绘（含标题栏），不再由窗口管理器加统一标题条。
    let full_bleed = app.view() == DesktopView::Files;
    let crop = if full_bleed {
        0
    } else {
        CHROME_CROP.min(native.h.saturating_sub(120))
    };
    let content = Frame {
        x: native.x,
        y: native.y + crop,
        w: native.w,
        h: native.h - crop,
    };
    let body = if full_bleed {
        Frame::new(frame.x, frame.y, frame.w, frame.h)
    } else {
        Frame {
            x: frame.x,
            y: frame.y + CHROME_H,
            w: frame.w,
            h: frame.h - CHROME_H,
        }
    };
    let zoom_w = body.w * 1000 / content.w.max(1);
    let zoom_h = body.h * 1000 / content.h.max(1);
    // 用较大的比例让内容铺满窗口：多出来的那一轴由子画布裁掉，
    // 否则四周会留出一圈壁纸色，窗口看起来像浮在玻璃板里。
    let zoom = zoom_w.max(zoom_h).clamp(300, 2200);
    let content_w = content.w * zoom / 1000;
    let content_h = content.h * zoom / 1000;
    let pad_x = (body.w - content_w) / 2;
    let pad_y = (body.h - content_h) / 2;
    let ox = -content.x + (body.x + pad_x) * 1000 / zoom;
    let oy = -content.y + (body.y + pad_y) * 1000 / zoom;
    (ox, oy, zoom as u16)
}

/// 把舞台坐标换算回应用自己的设计坐标（用于命中测试）。
pub fn to_app(app: App, x: i32, y: i32) -> Option<(usize, usize)> {
    let (ox, oy, zoom) = mapping(app)?;
    let zoom = zoom as i32;
    let local_x = x * 1000 / zoom - ox;
    let local_y = y * 1000 / zoom - oy;
    Some((local_x.max(0) as usize, local_y.max(0) as usize))
}

pub fn begin_drag(app: App, resize: bool, x: i32, y: i32) {
    let mut wm = WM.lock();
    let start = wm.window(app).rect;
    wm.drag = Some(Drag {
        app,
        resize,
        grab_x: x,
        grab_y: y,
        start,
    });
    wm.raise(app);
}

pub fn drag_to(x: i32, y: i32) {
    let mut wm = WM.lock();
    let Some(drag) = wm.drag else {
        return;
    };
    let before = wm.window(drag.app).rect;
    let dx = x - drag.grab_x;
    let dy = y - drag.grab_y;
    let area = work_area();
    if drag.resize {
        let width = (drag.start.w + dx).clamp(MIN_W, area.w.min(1420));
        let height = (drag.start.h + dy).clamp(MIN_H, area.h.min(760));
        let left = drag.start.x.clamp(area.x, area.right() - width);
        let top = drag.start.y.clamp(area.y, area.bottom() - height);
        let window = wm.slot(drag.app);
        window.rect = Frame::new(left, top, width, height);
        window.maximized = false;
    } else {
        let width = drag.start.w;
        let height = drag.start.h;
        let nx = (drag.start.x + dx).clamp(area.x, (area.right() - width).max(area.x));
        let ny = (drag.start.y + dy).clamp(area.y, (area.bottom() - height).max(area.y));
        let window = wm.slot(drag.app);
        window.rect = Frame::new(nx, ny, width, height);
        window.maximized = false;
    }
    let after = wm.window(drag.app).rect;
    wm.drag_damage = Some(union_frame(before, after));
}

pub fn end_drag() {
    let mut wm = WM.lock();
    wm.drag = None;
    wm.drag_damage = None;
}

pub fn set_hover(x: i32, y: i32) {
    WM.lock().hover = (x, y);
}

/// 绘制所有可见窗口：内容 + 统一窗口外观。
pub fn draw(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let list = visible_windows();
    let focused = focused();
    for entry in list.into_iter().flatten() {
        let Some(real) = frame_of(entry) else {
            continue;
        };
        // 开窗过渡：几何等比放大到最终尺寸，标题栏与内容一起长出来。
        let frame = anim_frame(real, anim_of(entry));
        let (ox, oy, zoom) = mapping_for(entry, frame);
        let focused_here = focused == Some(entry);
        let theme = tokens::of(state);

        // 柔和投影：三层递进，窗口从壁纸上浮起来。
        for (spread, alpha) in [(26usize, 10u8), (16, 16), (7, 20)] {
            let grow = spread as i32;
            canvas.design_rect(
                (frame.x - grow / 2).max(0) as usize,
                (frame.y + 8 - grow / 3).max(0) as usize,
                (frame.w + grow).max(0) as usize,
                (frame.h + grow / 2).max(0) as usize,
                tokens::radius::LG + spread / 2,
                [6, 12, 30],
                alpha,
            );
        }

        // 窗口底板：先铺一层接近不透明的面，壁纸与桌面小组件不会透进内容，
        // 玻璃感只留在标题栏与面板上，文字才清楚。
        if entry.view() != DesktopView::Files {
            canvas.design_rect(
                frame.x.max(0) as usize,
                (frame.y + CHROME_H).max(0) as usize,
                frame.w.max(0) as usize,
                (frame.h - CHROME_H).max(0) as usize,
                0,
                theme.surface,
                240,
            );
        }

        // 内容层：按窗口映射绘制应用自己的布局，裁剪到窗口外扩一点，
        // 让应用自带的面板投影能自然溢出到桌面。
        let clip_pad = 26;
        let clip_left = (frame.x - clip_pad).max(0) as usize;
        let clip_top = (frame.y - clip_pad).max(0) as usize;
        let clip_right = (frame.right() + clip_pad).min(1440).max(0) as usize;
        let clip_bottom = (frame.bottom() + clip_pad).min(900).max(0) as usize;
        {
            let mut sub = canvas.sub(
                Map {
                    ox,
                    oy,
                    zoom,
                },
                ClipRect::new(clip_left, clip_top, clip_right, clip_bottom),
            );
            ui::draw_app_content(&mut sub, state, entry.view());
            ui::draw_app_overlay(&mut sub, state, entry.view(), focused_here);
        }

        // 非焦点窗口压暗：只压四周一圈，绝不整窗铺色。
        // 整窗铺一层半透明色会命中 gfx 的大面积实色快路径，把已经画好的
        // 内容（侧栏、列表、标题栏）整片抹掉——就是桌面「一块纯色矩形」的真因。
        if !focused_here {
            let sx = frame.x.max(0) as usize;
            let sy = frame.y.max(0) as usize;
            let sw = frame.w.max(0) as usize;
            let sh = frame.h.max(0) as usize;
            let edge = 6usize;
            canvas.design_rect(sx, sy, sw, edge, 0, theme.scrim, 70);
            canvas.design_rect(sx, sy + sh.saturating_sub(edge), sw, edge, 0, theme.scrim, 70);
            canvas.design_rect(sx, sy, edge, sh, 0, theme.scrim, 70);
            canvas.design_rect(sx + sw.saturating_sub(edge), sy, edge, sh, 0, theme.scrim, 70);
        }
        draw_chrome(canvas, state, entry, frame, &theme, focused_here);
    }
}

fn draw_chrome(
    canvas: &mut Canvas<'_>,
    state: &DesktopState,
    app: App,
    frame: Frame,
    theme: &tokens::Theme,
    focused: bool,
) {
    if app.view() == DesktopView::Files {
        return;
    }
    let radius = style::effective_radius(tokens::radius::LG, style::WidgetKind::Panel);
    let bar_alpha = if focused { 248 } else { 214 };
    // 标题栏：上方圆角用「圆角矩形 + 直角补齐」拼出来，保证和窗口同一条弧线。
    canvas.design_rect(
        frame.x.max(0) as usize,
        frame.y.max(0) as usize,
        frame.w as usize,
        (CHROME_H as usize) + radius,
        radius,
        theme.chrome,
        bar_alpha,
    );
    canvas.design_rect(
        frame.x.max(0) as usize,
        frame.y.max(0) as usize + radius,
        frame.w as usize,
        CHROME_H as usize,
        0,
        theme.chrome,
        bar_alpha,
    );
    // 标题栏底部发丝线。
    canvas.design_rect(
        frame.x.max(0) as usize,
        frame.y.max(0) as usize + CHROME_H as usize,
        frame.w as usize,
        1,
        0,
        theme.text,
        if focused { 34 } else { 20 },
    );
    // 焦点描边。
    if focused {
        canvas.stroke_design(
            frame.x,
            frame.y,
            frame.w,
            frame.h,
            radius,
            2,
            theme.focus_ring,
            190,
        );
    }

    let title = app.title();
    let title_width = canvas.text_width(title, 1);
    let title_x = frame.x + (frame.w - title_width as i32) / 2;
    canvas.design_text(
        title_x.max(frame.x + 70) as usize,
        (frame.y + 13) as usize,
        title,
        if focused { theme.text } else { theme.text_muted },
    );

    // 红绿灯：关 / 最小化 / 最大化，悬停时显示符号。
    let (hover_x, hover_y) = WM.lock().hover;
    let lights = [
        ([232, 118, 110], 0usize),
        ([232, 190, 110], 1usize),
        ([104, 196, 132], 2usize),
    ];
    for (color, index) in lights {
        let cx = frame.x + 20 + index as i32 * 18;
        let cy = frame.y + 22;
        let hovered = (hover_x - cx).abs() <= 9 && (hover_y - cy).abs() <= 9;
        let radius = if hovered { 7 } else { 6 };
        canvas.design_circle(cx as usize, cy as usize, radius as usize, color, 255);
        if hovered {
            let ink = [40, 44, 40];
            match index {
                0 => {
                    canvas.design_line(
                        (cx - 3) as usize,
                        (cy - 3) as usize,
                        (cx + 3) as usize,
                        (cy + 3) as usize,
                        ink,
                        1,
                    );
                    canvas.design_line(
                        (cx + 3) as usize,
                        (cy - 3) as usize,
                        (cx - 3) as usize,
                        (cy + 3) as usize,
                        ink,
                        1,
                    );
                }
                1 => {
                    canvas.design_rect((cx - 4) as usize, (cy + 1) as usize, 8, 2, 0, ink, 255);
                }
                _ => {
                    canvas.design_rect((cx - 4) as usize, (cy - 4) as usize, 8, 1, 0, ink, 255);
                    canvas.design_rect((cx - 4) as usize, (cy + 3) as usize, 8, 1, 0, ink, 255);
                    canvas.design_rect((cx - 4) as usize, (cy - 4) as usize, 1, 8, 0, ink, 255);
                    canvas.design_rect((cx + 3) as usize, (cy - 4) as usize, 1, 8, 0, ink, 255);
                }
            }
        }
    }

    // 右下角缩放手柄。
    if focused {
        for step in 0..3 {
            let offset = 10 + step * 5;
            canvas.design_line(
                (frame.right() - offset) as usize,
                (frame.bottom() - 6) as usize,
                (frame.right() - 6) as usize,
                (frame.bottom() - offset) as usize,
                theme.text_muted,
                1,
            );
        }
    }
    // 收口：应用内容是按直角裁剪的，窗口这一圈弧线描边把四角盖住，
    // 整窗看起来才是同一个圆角；焦点窗口再叠一圈主色细线。
    let radius = style::effective_radius(tokens::radius::LG, style::WidgetKind::Panel);
    canvas.stroke_design(frame.x, frame.y, frame.w, frame.h, radius, 3, theme.chrome, 248);
    canvas.stroke_design(frame.x, frame.y, frame.w, frame.h, radius, 1, theme.border, 110);
    if focused {
        canvas.stroke_design(frame.x, frame.y, frame.w, frame.h, radius, 1, theme.focus_ring, 160);
    }
    let _ = state;
}

/// 处理一次点击，返回是否消费了事件。
pub fn click(state: &mut DesktopState, x: i32, y: i32, right: bool) {
    set_hover(x, y);
    if state.launcher_open {
        if right {
            state.launcher_open = false;
            return;
        }
        ui::handle_launcher_click(state, x as usize, y as usize);
        sync(state);
        return;
    }
    if state.menu_open != 255 || state.ctx_open {
        if ui::handle_overlay_click(state, x as usize, y as usize) {
            sync(state);
            return;
        }
    }
    if right {
        state.ctx_open = true;
        state.ctx_x = x.clamp(8, 1180) as u16;
        state.ctx_y = y.clamp(56, 700) as u16;
        return;
    }
    // 顶栏与 Dock 优先。
    if y < TOP_BAR_H && ui::handle_bar_click(state, x as usize, y as usize) {
        sync(state);
        return;
    }
    if y >= DOCK_TOP && ui::handle_dock_click(state, x as usize, y as usize) {
        sync(state);
        return;
    }
    // 窗口层。
    if let Some((app, zone)) = zone_at(x, y) {
        match zone {
            Zone::Close => {
                close(app);
                sync(state);
                return;
            }
            Zone::Minimize => {
                minimize(app);
                sync(state);
                return;
            }
            Zone::Maximize => {
                toggle_maximize(app);
                sync(state);
                return;
            }
            Zone::Title => {
                begin_drag(app, false, x, y);
                focus(app);
                sync(state);
                return;
            }
            Zone::Grip => {
                begin_drag(app, true, x, y);
                focus(app);
                sync(state);
                return;
            }
            Zone::Body => {
                focus(app);
                state.view = app.view();
                if let Some((local_x, local_y)) = to_app(app, x, y) {
                    ui::dispatch_view_click(state, app.view(), local_x, local_y);
                }
                sync(state);
                return;
            }
        }
    }
    // 桌面图标与应用启动。
    if ui::handle_desktop_click(state, x as usize, y as usize) {
        sync(state);
        return;
    }
    // 空白处点击：焦点回到桌面。
    WM.lock().focus = None;
    state.view = DesktopView::Home;
    state.note_editing = false;
    state.document_editing = false;
    state.browser_editing = false;
}

/// 把窗口管理器的焦点同步回桌面状态。
pub fn sync(state: &mut DesktopState) {
    let focus = focused();
    match focus {
        Some(app) => state.view = app.view(),
        None => {
            if matches!(
                state.view,
                DesktopView::Settings
                    | DesktopView::Files
                    | DesktopView::Notes
                    | DesktopView::Browser
                    | DesktopView::Writer
                    | DesktopView::Calculator
                    | DesktopView::Calendar
                    | DesktopView::Terminal
                    | DesktopView::Tasks
            ) {
                state.view = DesktopView::Home;
            }
        }
    }
    state.note_editing = state.note_editing && state.view == DesktopView::Notes;
    state.document_editing = state.document_editing && state.view == DesktopView::Writer;
    state.browser_editing = state.browser_editing && state.view == DesktopView::Browser;
}

/// 应用层导航：菜单、Dock、应用内关闭按钮都走这里。
pub fn activate(state: &mut DesktopState, view: DesktopView) {
    match view {
        DesktopView::Home => {
            let focused = focused();
            if let Some(app) = focused {
                close(app);
            }
            state.view = DesktopView::Home;
        }
        DesktopView::QuickSettings | DesktopView::Login | DesktopView::Utilities => {
            state.view = view;
        }
        other => {
            if let Some(app) = App::from_view(other) {
                open(app);
                state.view = other;
            }
        }
    }
    state.note_editing = false;
    state.document_editing = false;
    state.browser_editing = false;
}

/// 让窗口状态跟上 `state.view`：串口/快捷键直接改视图时，窗口也要真的开出来。
pub fn ensure(view: DesktopView) {
    if let Some(app) = App::from_view(view) {
        if !any_open(app) {
            open(app);
        }
    }
}

/// Dock 上的运行指示：窗口已打开的应用。
pub fn running(app: App) -> bool {
    let wm = WM.lock();
    wm.window(app).open
}
