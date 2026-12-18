use super::*;
use super::widgets::{Action, Rect, Ui, Widget};

/// Latest pointer position in design space, used only for hover feedback.
///
/// The renderer sets this once per frame; widgets read it while painting so
/// that hit testing (`handle_click`) never depends on presentation state.
static POINTER: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);

/// Record the pointer position for the next paint, in design coordinates.
pub fn set_pointer(x: usize, y: usize) {
    let packed = ((x.min(0xffff) as u32) << 16) | y.min(0xffff) as u32;
    POINTER.store(packed, core::sync::atomic::Ordering::Relaxed);
}

/// The pointer captured by the previous `set_pointer`, if any.
pub fn pointer() -> Option<(usize, usize)> {
    let packed = POINTER.load(core::sync::atomic::Ordering::Relaxed);
    if packed == u32::MAX {
        None
    } else {
        Some(((packed >> 16) as usize, (packed & 0xffff) as usize))
    }
}

trait Trig {
    fn sin(self) -> f32;
    fn cos(self) -> f32;
}

impl Trig for f32 {
    fn sin(self) -> f32 {
        let mut x = self;
        while x > core::f32::consts::PI {
            x -= core::f32::consts::TAU;
        }
        while x < -core::f32::consts::PI {
            x += core::f32::consts::TAU;
        }
        let x2 = x * x;
        x * (1.0 - x2 / 6.0 + x2 * x2 / 120.0 - x2 * x2 * x2 / 5040.0)
    }

    fn cos(self) -> f32 {
        (self + core::f32::consts::FRAC_PI_2).sin()
    }
}

const WHITE: [u8; 3] = [246, 247, 251];
const DIM: [u8; 3] = [190, 199, 216];
const DARK_INK: [u8; 3] = [52, 60, 49];
const DARK_MUTED: [u8; 3] = [112, 121, 108];
const GLASS_DARK: [u8; 3] = [20, 27, 54];
const GLASS_CREAM: [u8; 3] = [250, 248, 240];

pub fn wallpaper_for(state: &DesktopState) -> Wallpaper {
    state.wallpaper
}

fn is_cream(state: &DesktopState) -> bool {
    !state.dark_theme
}

fn accent_color(state: &DesktopState) -> [u8; 3] {
    state.accent
}

fn accent_dark(state: &DesktopState) -> [u8; 3] {
    tokens::of(state).accent_strong
}

fn app_panel(state: &DesktopState) -> [u8; 3] {
    tokens::of(state).surface
}

fn app_card(state: &DesktopState) -> [u8; 3] {
    tokens::of(state).raised
}

fn app_card_soft(state: &DesktopState) -> [u8; 3] {
    tokens::of(state).sunken
}

fn app_ink_color(state: &DesktopState) -> [u8; 3] {
    tokens::of(state).text
}

fn app_muted_color(state: &DesktopState) -> [u8; 3] {
    tokens::of(state).text_muted
}

/// 当前主题的语义色板（新组件统一从这里取色）。
pub fn theme(state: &DesktopState) -> tokens::Theme {
    tokens::of(state)
}

fn weekday_name(index: usize) -> &'static str {
    ["日", "一", "二", "三", "四", "五", "六"]
        .get(index % 7)
        .copied()
        .unwrap_or("?")
}

fn weekday_index(rtc: Rtc) -> usize {
    let index = if rtc.weekday == 0 {
        0
    } else {
        usize::from(rtc.weekday - 1)
    };
    index.min(6)
}

fn weekday_for_date(year: u16, month: u8, day: u8) -> usize {
    const TABLE: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let month = month.clamp(1, 12) as usize;
    let mut y = i32::from(year);
    if month < 3 {
        y -= 1;
    }
    let value = y + y / 4 - y / 100 + y / 400 + TABLE[month - 1] + i32::from(day);
    value.rem_euclid(7) as usize
}

pub fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 30,
    }
}

fn time_text(state: &DesktopState) -> alloc::string::String {
    alloc::format!("{:02}:{:02}", state.clock.hour, state.clock.minute)
}

fn date_text(state: &DesktopState) -> alloc::string::String {
    alloc::format!(
        "{}月{}日，星期{}",
        state.clock.month,
        state.clock.day,
        weekday_name(weekday_index(state.clock))
    )
}

fn date_short(state: &DesktopState) -> alloc::string::String {
    alloc::format!(
        "{}月{}日 周{}",
        state.clock.month,
        state.clock.day,
        weekday_name(weekday_index(state.clock))
    )
}

fn ink(state: &DesktopState) -> [u8; 3] {
    let theme = tokens::of(state);
    if is_cream(state) {
        theme.text
    } else {
        theme.on_wallpaper
    }
}

fn muted(state: &DesktopState) -> [u8; 3] {
    let theme = tokens::of(state);
    if is_cream(state) {
        theme.text_muted
    } else {
        theme.on_wallpaper_muted
    }
}

fn cream_ink(state: &DesktopState) -> [u8; 3] {
    app_ink_color(state)
}

fn cream_muted(state: &DesktopState) -> [u8; 3] {
    app_muted_color(state)
}

pub fn draw_view(canvas: &mut Canvas<'_>, state: &DesktopState) {
    if state.view == DesktopView::Utilities {
        return;
    }
    if state.view == DesktopView::Login {
        draw_login(canvas, state);
        draw_status_bar(canvas, state);
        return;
    }
    wm::ensure(state.view);
    // 桌面层：壁纸上的图标、小组件与时钟始终在位，窗口浮在它上面。
    draw_home(canvas, state);
    // 窗口层：统一窗口外观 + 各应用自己的内容。
    wm::draw(canvas, state);
    // 模态层。
    if state.view == DesktopView::QuickSettings {
        draw_quick_settings(canvas, state);
    }
    draw_status_bar(canvas, state);
    draw_dock(canvas, state);
    if state.launcher_open {
        draw_launcher(canvas, state);
    }
    draw_menu_layer(canvas, state);
    // 外壳命中层（顶栏、Dock、桌面图标）。
    let ui = build_shell(state);
    ui.paint(canvas, pointer());
}

// 启动台条目：(目标视图, 显示名, 拼音首字母)。第三项只用于搜索，不再显示描述。
const LAUNCHER_APPS: [(DesktopView, &str, &str); 9] = [
    (DesktopView::Terminal, "终端", "zd"),
    (DesktopView::Files, "文件", "wj"),
    (DesktopView::Notes, "便笺", "bj"),
    (DesktopView::Settings, "设置", "sz"),
    (DesktopView::Browser, "浏览器", "llq"),
    (DesktopView::Writer, "文稿", "wg"),
    (DesktopView::Calculator, "计算器", "jsq"),
    (DesktopView::Calendar, "日历", "rl"),
    (DesktopView::Tasks, "任务管理器", "rw"),
];

pub fn launcher_count() -> usize {
    LAUNCHER_APPS.len()
}

pub fn launcher_query(state: &DesktopState) -> alloc::string::String {
    let len = state.launcher_query_len.min(state.launcher_query.len());
    let mut text = alloc::string::String::new();
    for byte in &state.launcher_query[..len] {
        if *byte >= 0x20 && *byte < 0x7f {
            text.push(*byte as char);
        }
    }
    text
}

/// 匹配规则：空查询全选；否则按「拼音首字母前缀」或「名称包含」匹配。
pub fn launcher_matches(state: &DesktopState) -> alloc::vec::Vec<usize> {
    let query = launcher_query(state).to_ascii_lowercase();
    let mut matched = alloc::vec::Vec::new();
    for (index, (_view, title, initials)) in LAUNCHER_APPS.iter().enumerate() {
        if query.is_empty()
            || initials.to_ascii_lowercase().starts_with(&query)
            || title.contains(query.as_str())
        {
            matched.push(index);
        }
    }
    matched
}

pub fn launcher_push_char(state: &mut DesktopState, ch: char) {
    let code = ch as u32;
    if !(0x20..0x7f).contains(&code) || state.launcher_query_len >= state.launcher_query.len() {
        return;
    }
    state.launcher_query[state.launcher_query_len] = code as u8;
    state.launcher_query_len += 1;
    state.launcher_selected = launcher_matches(state).first().copied().unwrap_or(0);
}

pub fn launcher_backspace(state: &mut DesktopState) {
    if state.launcher_query_len > 0 {
        state.launcher_query_len -= 1;
    }
    state.launcher_selected = launcher_matches(state).first().copied().unwrap_or(0);
}

pub fn launcher_clear_query(state: &mut DesktopState) {
    state.launcher_query_len = 0;
    state.launcher_selected = 0;
}

pub fn launcher_open_selected(state: &mut DesktopState) {
    let matched = launcher_matches(state);
    let target = matched
        .iter()
        .copied()
        .find(|index| *index == state.launcher_selected)
        .or_else(|| matched.first().copied());
    if let Some(index) = target {
        open_launcher_app(state, index);
    }
}

pub fn launcher_move(state: &mut DesktopState, delta: isize) {
    let matched = launcher_matches(state);
    if matched.is_empty() {
        return;
    }
    let position = matched
        .iter()
        .position(|index| *index == state.launcher_selected)
        .unwrap_or(0) as isize;
    let next = (position + delta).clamp(0, matched.len() as isize - 1);
    state.launcher_selected = matched[next as usize];
}

pub fn open_launcher_app(state: &mut DesktopState, index: usize) {
    let Some((view, _, _)) = LAUNCHER_APPS.get(index) else {
        return;
    };
    state.view = *view;
    state.launcher_open = false;
    state.note_editing = false;
    state.document_editing = false;
    state.browser_editing = false;
    if *view == DesktopView::Terminal {
        state.terminal_input_length = 0;
    }
}

/// 启动台网格：4 列 × 2 行，每格只有图标 + 名称。
fn launcher_tile_rect(slot: usize) -> Rect {
    let column = slot % 4;
    let row = slot / 4;
    Rect::new(396 + column * 162, 236 + row * 156, 150, 140)
}

fn build_launcher(state: &DesktopState, ui: &mut Ui) {
    for (slot, index) in launcher_matches(state).iter().enumerate() {
        ui.push(
            Widget::transparent(launcher_tile_rect(slot), Action::LauncherItem(*index))
                .with_active(*index == state.launcher_selected),
        );
    }
    ui.push(Widget::transparent(
        Rect::new(0, 48, 1440, 752),
        Action::CloseLauncher,
    ));
}

fn draw_launcher(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let theme = tokens::of(state);
    canvas.design_rect(0, 48, 1440, 852, 0, theme.scrim, 120);
    canvas.design_rect(360, 96, 720, 588, tokens::radius::XL, theme.chrome, 254);

    canvas.design_heading(396, 118, "启动台", theme.text);
    // 搜索框：输入拼音首字母或名称即可过滤。
    canvas.design_rect(396, 162, 648, 44, 22, theme.sunken, 235);
    draw_search(canvas, 418, 183, 6, theme.text_faint);
    let query = launcher_query(state);
    if query.is_empty() {
        canvas.design_text(442, 174, "搜索应用：拼音首字母或名称", theme.text_faint);
    } else {
        canvas.design_text(442, 174, query.as_str(), theme.text);
    }

    let matched = launcher_matches(state);
    if matched.is_empty() {
        canvas.design_text(396, 250, "没有匹配的应用", theme.text_muted);
        return;
    }
    for (slot, index) in matched.iter().enumerate() {
        let (view, title, _initials) = LAUNCHER_APPS[*index];
        let rect = launcher_tile_rect(slot);
        let selected = *index == state.launcher_selected;
        let hovered = pointer().is_some_and(|(x, y)| rect.contains(x, y));
        if selected || hovered {
            canvas.design_rect(
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                tokens::radius::LG,
                if selected { theme.accent_soft } else { theme.raised },
                if selected { 255 } else { 200 },
            );
        }
        draw_app_tile(
            canvas,
            rect.x + rect.width / 2,
            rect.y + 52,
            64,
            view,
            false,
        );
        let width = canvas.text_width(title, 1);
        canvas.design_text(
            rect.x + rect.width.saturating_sub(width) / 2,
            rect.y + 100,
            title,
            theme.text,
        );
    }
}

pub fn handle_launcher_click(state: &mut DesktopState, x: usize, y: usize) -> bool {
    let mut ui = Ui::new();
    build_launcher(state, &mut ui);
    match ui.action_at(x, y) {
        Action::LauncherItem(index) => open_launcher_app(state, index),
        Action::LauncherSearch => {
            launcher_clear_query(state);
        }
        Action::CloseLauncher => state.launcher_open = false,
        _ => {}
    }
    true
}

/// Top menu bar tabs: (label, x, width, destination).
///
/// These used to be duplicated between `draw_status_bar` and `handle_click`,
/// and the two lists disagreed — clicking "编辑" opened Notes. Layout and
/// destination now live together.
const SETTINGS_NAV: [(&str, u8, usize); 7] = [
    ("外观", 0, 226),
    ("桌面", 1, 274),
    ("控件", 2, 322),
    ("显示", 3, 370),
    ("声音", 4, 418),
    ("网络与连接", 5, 466),
    ("关于", 6, 514),
];

/// 设置页里「一条滑块」的几何：标题行高 74，滑块热区在行内下部。
fn slider_row(index: usize) -> Rect {
    Rect::new(445, 280 + index * 84, 792, 74)
}

fn slider_hit(row: Rect) -> Rect {
    Rect::new(row.x + 20, row.y + 30, row.width - 40, 34)
}

fn control_row(index: usize) -> Rect {
    Rect::new(445, 196 + index * 88, 792, 76)
}

/// 主题色预设：点一下就把全局强调色换掉，所有开关/按钮/选中项跟着变。
const ACCENT_PRESETS: [[u8; 3]; 4] = [
    [110, 160, 220],
    [232, 140, 120],
    [138, 196, 160],
    [196, 150, 232],
];

fn param_fraction(param: style::Param) -> usize {
    let (low, high) = param.range();
    if high <= low {
        return 0;
    }
    let value = style::value(param);
    (((value - low).max(0) as usize) * 100 / (high - low) as usize).min(100)
}

fn skin_fraction(kind: style::WidgetKind, param: style::Param) -> usize {
    let (low, high) = param.range();
    if high <= low {
        return 0;
    }
    let value = style::skin_value(kind, param);
    (((value - low).max(0) as usize) * 100 / (high - low) as usize).min(100)
}

fn param_text(param: style::Param) -> alloc::string::String {
    let value = style::value(param);
    match param {
        style::Param::Blur => alloc::format!("{} px", value),
        style::Param::Radius => alloc::format!("{} px", value),
        _ => alloc::format!("{}%", value),
    }
}

fn apply_param_from_x(param: style::Param, rect: Rect, x: usize) {
    let (low, high) = param.range();
    if rect.width == 0 || high <= low {
        return;
    }
    let offset = x.saturating_sub(rect.x).min(rect.width);
    let value = low + ((high - low) * offset as i32) / rect.width as i32;
    style::update(|visuals| param.set(visuals, style::WidgetKind::Panel, value));
}

fn apply_skin_from_x(kind: style::WidgetKind, param: style::Param, rect: Rect, x: usize) {
    let (low, high) = param.range();
    if rect.width == 0 || high <= low {
        return;
    }
    let offset = x.saturating_sub(rect.x).min(rect.width);
    let value = low + ((high - low) * offset as i32) / rect.width as i32;
    style::update(|visuals| param.set(visuals, kind, value));
}

fn build_settings(state: &DesktopState, ui: &mut Ui) {
    use style::Param;
    // Window close button.
    ui.push(Widget::transparent(
        Rect::new(192, 64, 50, 40),
        Action::Navigate(DesktopView::Home),
    ));
    // Navigation rail: the same rectangles are used to paint the selection.
    for (_, page, y) in SETTINGS_NAV {
        let y = y - 8;
        ui.push(
            Widget::transparent(Rect::new(198, y, 212, 40), Action::SetSettingsPage(page))
                .with_active(state.settings_page == page),
        );
    }

    match state.settings_page {
        0 => {
            // 深色模式开关。
            ui.push(Widget::transparent(
                Rect::new(1130, 210, 80, 40),
                Action::ToggleDarkTheme,
            ));
            // 五个全局视觉参数：圆角、不透明度、模糊、阴影、液态玻璃。
            for (index, param) in [
                Param::Radius,
                Param::Opacity,
                Param::Blur,
                Param::Shadow,
                Param::Glass,
            ]
            .iter()
            .enumerate()
            {
                ui.push(Widget::transparent(
                    slider_hit(slider_row(index)),
                    Action::SetVisual(*param),
                ));
            }
        }
        1 => {
            // 壁纸切换。
            ui.push(
                Widget::transparent(
                    Rect::new(465, 196, 180, 74),
                    Action::SetWallpaper(Wallpaper::Blue),
                )
                .with_active(state.wallpaper == Wallpaper::Blue),
            );
            ui.push(
                Widget::transparent(
                    Rect::new(665, 196, 180, 74),
                    Action::SetWallpaper(Wallpaper::Cream),
                )
                .with_active(state.wallpaper == Wallpaper::Cream),
            );
            // 自定义壁纸：从数据盘 /WALL.BMP 载入。
            ui.push(
                Widget::transparent(
                    Rect::new(865, 196, 180, 74),
                    Action::SetWallpaper(Wallpaper::Custom),
                )
                .with_active(state.wallpaper == Wallpaper::Custom),
            );
            // Dock 透明度、图标大小、系统字号。
            for (index, param) in [
                Param::DockAlpha,
                Param::IconScale,
                Param::FontScale,
            ]
            .iter()
            .enumerate()
            {
                ui.push(Widget::transparent(
                    slider_hit(slider_row(index)),
                    Action::SetVisual(*param),
                ));
            }
            // 字体切换：内置图集 / 已加载的 TTF 槽位。
            ui.push(Widget::transparent(
                Rect::new(880, 548, 150, 40),
                Action::UseFont(255),
            ));
            ui.push(Widget::transparent(
                Rect::new(1042, 548, 175, 40),
                Action::UseFont(0),
            ));
            // 主题色：四个预设 + 自动取色。
            for (index, color) in ACCENT_PRESETS.iter().enumerate() {
                ui.push(Widget::transparent(
                    Rect::new(880 + index * 52, 630, 44, 44),
                    Action::SetAccent(*color),
                ));
            }
            ui.push(Widget::transparent(
                Rect::new(1104, 630, 86, 44),
                Action::AccentAuto,
            ));
        }
        2 => {
            // 五类控件，每类两个运行期参数。
            for (index, kind) in style::WidgetKind::ALL.iter().enumerate() {
                let row = control_row(index);
                ui.push(Widget::transparent(
                    Rect::new(760, row.y + 34, 200, 34),
                    Action::SetSkin(*kind, Param::SkinRadius),
                ));
                ui.push(Widget::transparent(
                    Rect::new(1000, row.y + 34, 210, 34),
                    Action::SetSkin(*kind, Param::SkinAlpha),
                ));
            }
        }
        3 => {
            ui.push(Widget::transparent(
                Rect::new(465, 248, 752, 36),
                Action::SetBrightness,
            ));
            // 缩放模式：等比留边 / 铺满裁切。
            ui.push(Widget::transparent(
                Rect::new(1130, 370, 80, 40),
                Action::ToggleDisplayFill,
            ));
            // 深浅色切换。
            ui.push(Widget::transparent(
                Rect::new(1130, 458, 80, 40),
                Action::ToggleDarkTheme,
            ));
            // 显示页也能直接调圆角（和外观页同一个参数）。
            ui.push(Widget::transparent(
                slider_hit(Rect::new(445, 536, 792, 74)),
                Action::SetVisual(style::Param::Radius),
            ));
        }
        4 => {
            ui.push(Widget::transparent(
                Rect::new(465, 248, 752, 36),
                Action::SetVolume,
            ));
        }
        5 => {
            ui.push(Widget::transparent(
                Rect::new(1130, 210, 80, 40),
                Action::ToggleWifi,
            ));
            ui.push(Widget::transparent(
                Rect::new(1130, 300, 80, 40),
                Action::ToggleBluetooth,
            ));
        }
        _ => {}
    }
}

/// 一条参数滑块：左侧标题、右侧数值、下方轨道。
/// 顶栏菜单：标签、位置、下拉项。
pub struct MenuDef {
    pub label: &'static str,
    pub x: usize,
    pub width: usize,
    pub items: &'static [(&'static str, Action)],
}

pub const MENUS: [MenuDef; 4] = [
    MenuDef {
        label: "桌面",
        x: 132,
        width: 64,
        items: &[
            ("更换壁纸 · 蓝色", Action::SetWallpaper(Wallpaper::Blue)),
            ("更换壁纸 · 奶油", Action::SetWallpaper(Wallpaper::Cream)),
            ("自定义壁纸 WALL.BMP", Action::SetWallpaper(Wallpaper::Custom)),
            ("深色模式", Action::ToggleDarkTheme),
            ("个性化设置…", Action::Navigate(DesktopView::Settings)),
        ],
    },
    MenuDef {
        label: "文件",
        x: 204,
        width: 64,
        items: &[
            ("文件管理器", Action::Navigate(DesktopView::Files)),
            ("便笺", Action::Navigate(DesktopView::Notes)),
            ("文稿", Action::Navigate(DesktopView::Writer)),
            ("终端", Action::Navigate(DesktopView::Terminal)),
        ],
    },
    MenuDef {
        label: "视图",
        x: 276,
        width: 64,
        items: &[
            ("启动台", Action::LauncherItem(usize::MAX)),
            ("控制中心", Action::Navigate(DesktopView::QuickSettings)),
            ("减少动效", Action::ToggleReduceMotion),
        ],
    },
    MenuDef {
        label: "帮助",
        x: 348,
        width: 64,
        items: &[("快捷键", Action::Noop), ("关于 CreamOS", Action::Noop)],
    },
];

/// 下拉面板几何：与命中测试共用同一份计算。
pub fn menu_panel(index: usize) -> Rect {
    let menu = &MENUS[index];
    let height = menu.items.len() * 34 + 16;
    Rect::new(menu.x - 16, 54, 236, height)
}

pub fn menu_item_rect(index: usize, item: usize) -> Rect {
    let panel = menu_panel(index);
    Rect::new(panel.x + 8, panel.y + 8 + item * 34, panel.width - 16, 30)
}

/// 右键菜单项。
pub const CONTEXT_ITEMS: [(&str, Action); 5] = [
    ("新建便笺", Action::Navigate(DesktopView::Notes)),
    ("更换壁纸", Action::SetWallpaper(Wallpaper::Cream)),
    ("切换深浅色", Action::ToggleDarkTheme),
    ("显示设置…", Action::Navigate(DesktopView::Settings)),
    ("打开终端", Action::Navigate(DesktopView::Terminal)),
];

pub fn context_panel(state: &DesktopState) -> Rect {
    Rect::new(
        state.ctx_x as usize,
        state.ctx_y as usize,
        212,
        CONTEXT_ITEMS.len() * 34 + 16,
    )
}

fn build_status_bar(state: &DesktopState, ui: &mut Ui) {
    if state.view == DesktopView::Login {
        return;
    }
    for (index, menu) in MENUS.iter().enumerate() {
        ui.push(Widget::transparent(
            Rect::new(menu.x - 18, 6, menu.width + 20, 36),
            Action::MenuOpen(index as u8),
        ));
    }
    // Quick settings lives at the far right of the bar.
    ui.push(Widget::transparent(
        Rect::new(1080, 6, 352, 36),
        Action::Navigate(DesktopView::QuickSettings),
    ));
}

/// 外壳命中层：顶栏、Dock、桌面图标、启动台。
pub fn build_shell(state: &DesktopState) -> Ui {
    let mut ui = Ui::new();
    if state.launcher_open {
        build_launcher(state, &mut ui);
        return ui;
    }
    build_status_bar(state, &mut ui);
    build_dock(state, &mut ui);
    if state.view != DesktopView::Login {
        build_home(&mut ui);
    }
    ui
}

/// 单个应用内部的控件列表（应用自身设计坐标）。
pub fn build_app(state: &DesktopState, view: DesktopView, ui: &mut Ui) {
    match view {
        DesktopView::QuickSettings => build_quick_settings(state, ui),
        DesktopView::Files => build_files(state, ui),
        DesktopView::Notes => build_notes(state, ui),
        DesktopView::Settings => build_settings(state, ui),
        DesktopView::Browser => build_browser(state, ui),
        DesktopView::Writer => build_writer(state, ui),
        DesktopView::Calculator => build_calculator(state, ui),
        DesktopView::Calendar => build_calendar(state, ui),
        DesktopView::Terminal => {
            ui.push(Widget::transparent(
                Rect::new(180, 72, 80, 44),
                Action::Navigate(DesktopView::Home),
            ));
        }
        _ => {}
    }
}

/// Construct the same widget list used for painting, hit testing, and hover.
pub fn build_view(state: &DesktopState) -> Ui {
    let mut ui = Ui::new();
    if state.launcher_open {
        build_launcher(state, &mut ui);
        return ui;
    }
    build_status_bar(state, &mut ui);
    build_dock(state, &mut ui);
    match state.view {
        DesktopView::Home => build_home(&mut ui),
        DesktopView::QuickSettings => build_quick_settings(state, &mut ui),
        DesktopView::Files => build_files(state, &mut ui),
        DesktopView::Notes => build_notes(state, &mut ui),
        DesktopView::Settings => build_settings(state, &mut ui),
        DesktopView::Browser => build_browser(state, &mut ui),
        DesktopView::Writer => build_writer(state, &mut ui),
        DesktopView::Calculator => build_calculator(state, &mut ui),
        DesktopView::Calendar => build_calendar(state, &mut ui),
        DesktopView::Login | DesktopView::Terminal | DesktopView::Utilities | DesktopView::Tasks => {}
    }
    ui
}

/// Identify the visible hit target under a pointer in physical coordinates.
///
/// Returning a stable key lets the input loop redraw only when a hover
/// transition needs new pixels, rather than repainting for every mouse packet.
pub fn hover_target(
    state: &DesktopState,
    screen_x: usize,
    screen_y: usize,
    width: usize,
    height: usize,
) -> usize {
    if state.view == DesktopView::Utilities {
        return usize::MAX;
    }
    let (x, y) = screen_to_design(width, height, screen_x, screen_y);
    build_shell(state).hit(x, y).map_or(usize::MAX, |widget| {
        let rect = widget.rect;
        (rect.x << 20) ^ (rect.y << 10) ^ rect.width ^ (rect.height << 5)
    })
}

pub const DOCK_HOVER_DAMAGE: Rect = Rect::new(420, 736, 600, 132);

/// Dock 悬停要重画的区域：悬停气泡 + 放大的图标 + 下沿高亮。
///
/// 鼠标移出时必须把**旧**悬停项和**新**悬停项两处一起并入损伤，
/// 只登记新区域就会把旧气泡留在屏幕上。索引来自 `dock_hover_target`。
pub fn dock_hover_damage(old: Option<usize>, new: Option<usize>) -> Rect {
    let centers = dock_centers();
    let mut damage: Option<Rect> = None;
    for index in old.into_iter().chain(new) {
        let Some(center) = centers.get(index) else {
            continue;
        };
        // 气泡最高到胶囊条上方 38 设计像素，图标与底座最下到胶囊条下沿。
        let item = Rect::new(center.saturating_sub(80), 744, 160, 128);
        damage = Some(match damage {
            Some(previous) => union(previous, item),
            None => item,
        });
    }
    damage.unwrap_or(DOCK_HOVER_DAMAGE)
}

pub fn dock_hover_target(
    state: &DesktopState,
    screen_x: usize,
    screen_y: usize,
    width: usize,
    height: usize,
) -> Option<usize> {
    if matches!(state.view, DesktopView::Login | DesktopView::Utilities) {
        return None;
    }
    let (x, y) = screen_to_design(width, height, screen_x, screen_y);
    let (top, bottom) = dock_hit_band();
    if !(top..bottom).contains(&y) {
        return None;
    }
    dock_centers()
        .iter()
        .position(|center| dock_item_hovered(*center, x, y))
}
/// 局部重绘向外扩的像素数：覆盖圆角、描边与投影，避免边框缺口。
pub const DAMAGE_MARGIN: usize = 4;

/// 启动台面板：悬停切换与键盘选择只需要重绘它。
const LAUNCHER_DAMAGE: Rect = Rect::new(360, 96, 720, 588);
/// 登录卡片：键盘输入只改变卡片里的密码字段。
const LOGIN_DAMAGE: Rect = Rect::new(534, 274, 372, 372);
/// 终端窗口整体：回车执行命令会改写整块文本区。
const TERMINAL_DAMAGE: Rect = Rect::new(180, 72, 1080, 620);
/// 计算器显示条。
const CALCULATOR_DAMAGE: Rect = Rect::new(496, 150, 448, 140);
/// 便笺卡片。
const NOTES_DAMAGE: Rect = Rect::new(650, 284, 560, 264);
/// 文稿编辑区。
const WRITER_DAMAGE: Rect = Rect::new(338, 200, 744, 520);
/// 浏览器地址栏（逐字输入时只需要这一条）。
const BROWSER_URL_DAMAGE: Rect = Rect::new(180, 530, 1080, 60);
/// 浏览器窗口整体：提交地址后状态行与内容区都可能变化。
const BROWSER_WINDOW_DAMAGE: Rect = Rect::new(168, 64, 1104, 644);
/// 顶栏右侧状态簇（时钟与状态图标）。
const STATUS_CLOCK_DAMAGE: Rect = Rect::new(1000, 0, 440, 48);

/// 日历窗口：点选某天会同时改动月份头、日期格与右侧日程列表。
const CALENDAR_DAMAGE: Rect = Rect::new(144, 72, 1152, 752);

fn inflate(rect: Rect, amount: usize) -> Rect {
    Rect::new(
        rect.x.saturating_sub(amount),
        rect.y.saturating_sub(amount),
        rect.width.saturating_add(amount * 2),
        rect.height.saturating_add(amount * 2),
    )
}

/// 文件列表里所有可见行的并集。
fn files_damage(state: &DesktopState) -> Rect {
    let _ = state;
    crate::filesapp::damage_rect()
}

/// 不改变全局布局的操作（键盘输入、悬停切换、时钟走字）需要重绘的交互区。
/// 真正全局的变化（启动、窗口开关、主题与视觉参数）不在这里，仍走整帧重绘。
pub fn view_damage(state: &DesktopState) -> Rect {
    if state.launcher_open {
        return LAUNCHER_DAMAGE;
    }
    match state.view {
        DesktopView::Login => LOGIN_DAMAGE,
        DesktopView::Terminal => TERMINAL_DAMAGE,
        DesktopView::Files => files_damage(state),
        DesktopView::Calculator => CALCULATOR_DAMAGE,
        DesktopView::Notes => NOTES_DAMAGE,
        DesktopView::Writer => WRITER_DAMAGE,
        DesktopView::Browser => BROWSER_URL_DAMAGE,
        _ => Rect::new(0, 0, 1440, 900),
    }
}

/// 时钟走字：桌面时间在顶栏右侧，登录页的时间与日期画在页面中部。
pub fn clock_damage(state: &DesktopState) -> Rect {
    if state.view == DesktopView::Login {
        Rect::new(500, 60, 440, 220)
    } else {
        STATUS_CLOCK_DAMAGE
    }
}

/// 编辑提交（回车）后需要重绘的区域：文稿与浏览器提交会同时改动多处。
pub fn commit_damage(state: &DesktopState) -> Rect {
    match state.view {
        DesktopView::Writer => WRITER_DAMAGE,
        DesktopView::Browser => BROWSER_WINDOW_DAMAGE,
        _ => view_damage(state),
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    Rect::new(x, y, right.saturating_sub(x), bottom.saturating_sub(y))
}

/// 有些操作的可见结果不在被点的控件里：计算器按键改的是显示条，文件管理器
/// 按钮改的是列表，日历点选改的是日期格与日程列表。这些必须把结果区一并并入
/// 损伤范围，否则被点控件重绘了、结果区还是旧像素（残影）。
fn content_damage(state: &DesktopState, action: Action) -> Option<Rect> {
    match action {
        Action::CalculatorKey(_)
        | Action::CalculatorBackspace
        | Action::CalculatorClear
        | Action::CalculatorSign
        | Action::CalculatorPercent => Some(CALCULATOR_DAMAGE),
        Action::NewFile
        | Action::OpenFile
        | Action::DeleteFile
        | Action::RefreshFiles
        | Action::GoUp
        | Action::EnterDir(_)
        | Action::SelectFile(_) => Some(files_damage(state)),
        Action::StartNoteEditing => Some(NOTES_DAMAGE),
        Action::StartDocumentEditing | Action::SaveDocument => Some(WRITER_DAMAGE),
        Action::StartBrowserEditing | Action::BrowserGo => Some(BROWSER_WINDOW_DAMAGE),
        Action::SelectCalendarDay(_) => Some(CALENDAR_DAMAGE),
        _ => None,
    }
}

/// 指针操作的影响范围，以及它是否属于必须整帧重绘的全局变化
/// （换壁纸、主题色、全局视觉参数、显示模式、下拉面板等）。
pub fn pointer_damage(
    state: &DesktopState,
    screen_x: usize,
    screen_y: usize,
    width: usize,
    height: usize,
) -> (Rect, bool) {
    let (x, y) = screen_to_design(width, height, screen_x, screen_y);
    let ui = build_view(state);
    let widget = ui.hit(x, y);
    let global = widget.is_some_and(|widget| {
        matches!(
            widget.action,
            Action::Navigate(_)
                | Action::MenuOpen(_)
                | Action::SetWallpaper(_)
                | Action::SetVisual(_)
                | Action::SetSkin(..)
                | Action::SetAccent(_)
                | Action::AccentAuto
                | Action::UseFont(_)
                | Action::ToggleDarkTheme
                | Action::ToggleDisplayFill
                | Action::ToggleReduceMotion
                | Action::SetSettingsPage(_)
                | Action::SetBrightness
                | Action::SetVolume
                | Action::PowerOff
                | Action::LauncherItem(_)
                | Action::LauncherSearch
                | Action::CloseLauncher
        )
    });
    let rect = match widget {
        Some(widget) => {
            let base = inflate(widget.rect, DAMAGE_MARGIN);
            match content_damage(state, widget.action) {
                Some(result) => union(base, result),
                None => base,
            }
        }
        None => view_damage(state),
    };
    (rect, global)
}

fn draw_status_bar(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let theme = tokens::of(state);
    let bar_alpha = if state.dark_theme { 216 } else { 228 };
    canvas.design_rect(0, 0, 1440, 48, 0, theme.chrome, bar_alpha);
    canvas.design_rect(0, 47, 1440, 1, 0, theme.text, 26);
    canvas.design_circle(30, 24, 7, theme.accent, 255);
    canvas.design_text(44, 15, "CreamOS", theme.text);
    // 菜单从 “CreamOS” 字标实际宽度之后排，不能写死：字宽随 framebuffer
    // 缩放变化，写死就会在 1024 宽上把字标压住。
    let menu_left = 44 + canvas.design_text_width("CreamOS") + 28;
    MENU_SHIFT.store(
        menu_left.saturating_sub(MENUS[0].x),
        core::sync::atomic::Ordering::Relaxed,
    );
    if state.view != DesktopView::Login {
        let shift = MENU_SHIFT.load(core::sync::atomic::Ordering::Relaxed);
        for (index, menu) in MENUS.iter().enumerate() {
            let menu_x = menu.x + shift;
            let active = state.menu_open as usize == index;
            let hovered = hovered_menu_tab(index);
            if active || hovered {
                canvas.design_rect(
                    menu_x - 18,
                    8,
                    menu.width + 20,
                    32,
                    tokens::radius::SM,
                    if active { theme.accent_soft } else { theme.raised },
                    if active { 255 } else { 96 },
                );
            }
            canvas.design_text(
                menu_x,
                15,
                menu.label,
                if active { theme.text } else { theme.text_muted },
            );
        }
    }
    draw_status_icons(canvas, state, &theme);
}

fn hovered_menu_tab(index: usize) -> bool {
    let Some((x, y)) = pointer() else {
        return false;
    };
    if !(6..42).contains(&y) {
        return false;
    }
    let Some(menu) = MENUS.get(index) else {
        return false;
    };
    let shift = MENU_SHIFT.load(core::sync::atomic::Ordering::Relaxed);
    x >= (menu.x + shift).saturating_sub(18) && x < menu.x + shift + menu.width + 2
}

/// 有没有电池。
///
/// 现在跑的是直插电主机（UTM / iMac），没有 ACPI 电池对象，所以整段电量
/// （电池图标 + 百分比）都不画，不再假装显示一个 86%。笔记本要等 ACPI
/// 电池读取接上以后，在这里按实际探测结果返回 true。
pub fn battery_present() -> bool {
    false
}

/// 菜单项整体向右的偏移量（顶栏字标宽度不是固定的）。
static MENU_SHIFT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

fn draw_status_icons(canvas: &mut Canvas<'_>, state: &DesktopState, theme: &tokens::Theme) {
    let muted = theme.text_muted;
    let ink = theme.text;
    // 右侧状态簇从右边缘往左排：先量出时间、日期的实际宽度再右对齐。
    // 写死设计坐标的话，只要 framebuffer 不是 1440x900，日期就会和时钟叠在
    // 一起、甚至被右边缘切掉。
    const RIGHT_EDGE: usize = 1404;
    const GAP: usize = 26;
    // 图标簇（蓝牙/ Wi-Fi / 音量）在设计空间里的右端基准。
    const ICON_ANCHOR: usize = 1129;
    let time = time_text(state);
    let date = date_short(state);
    let time_x = RIGHT_EDGE.saturating_sub(canvas.design_text_width(&time));
    let date_x = time_x.saturating_sub(GAP + canvas.design_text_width(&date));
    let icons_right = if battery_present() {
        let percent = "86%";
        let percent_x = date_x.saturating_sub(GAP + canvas.design_text_width(percent));
        canvas.design_text(percent_x, 15, percent, muted);
        let divider_x = percent_x.saturating_sub(18);
        canvas.design_rect(divider_x, 14, 1, 20, 0, muted, 60);
        draw_battery(canvas, percent_x.saturating_sub(30), 20, 24, 10, muted);
        percent_x.saturating_sub(40)
    } else {
        date_x.saturating_sub(GAP)
    };
    let shift = icons_right as i64 - ICON_ANCHOR as i64;
    draw_bluetooth(canvas, (1052i64 + shift).max(0) as usize, 24, 7, muted);
    draw_wifi_design(canvas, (1088i64 + shift).max(0) as usize, 25, 9, muted);
    draw_speaker(canvas, (1122i64 + shift).max(0) as usize, 24, 7, muted);
    canvas.design_text(date_x, 15, &date, muted);
    canvas.design_text(time_x, 15, &time, ink);
}

/// 音量图标：小喇叭 + 两道声波。
fn draw_speaker(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_rect(cx - size, cy - 3, 4, 6, 1, color, 255);
    canvas.design_line(cx - size + 4, cy - 3, cx - size + 7, cy - 6, color, 1);
    canvas.design_line(cx - size + 7, cy - 6, cx - size + 7, cy + 6, color, 1);
    canvas.design_line(cx - size + 7, cy + 6, cx - size + 4, cy + 3, color, 1);
    for step in 0..2 {
        let offset = 10 + step * 4;
        canvas.design_line(cx - size + offset, cy - 3 - step * 2, cx - size + offset + 3, cy, color, 1);
        canvas.design_line(cx - size + offset + 3, cy, cx - size + offset, cy + 3 + step * 2, color, 1);
    }
}


fn draw_headphones(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    for index in 0..9 {
        let x0 = cx - size + index * size / 5;
        let y0 = cy + 2 - (index * (9 - index)) / 8;
        let x1 = cx - size + (index + 1) * size / 5;
        let y1 = cy + 2 - ((index + 1) * (8 - index)) / 8;
        canvas.design_line(x0, y0, x1, y1, color, 1);
    }
    canvas.design_rect(cx - size, cy + 1, 3, 9, 2, color, 255);
    canvas.design_rect(cx + size - 2, cy + 1, 3, 9, 2, color, 255);
}

fn draw_mic(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_rect(cx - 3, cy - size, 6, size + 4, 3, color, 255);
    canvas.design_line(cx - 6, cy, cx, cy + 7, color, 1);
    canvas.design_line(cx + 6, cy, cx, cy + 7, color, 1);
    canvas.design_line(cx, cy + 7, cx, cy + 11, color, 1);
}

fn draw_wifi_design(
    canvas: &mut Canvas<'_>,
    cx: usize,
    cy: usize,
    size: usize,
    color: [u8; 3],
) {
    for radius in [size, size * 2 / 3, size / 3] {
        let mut previous: Option<(isize, isize)> = None;
        for step in 0..=8 {
            let angle = core::f32::consts::PI + step as f32 * core::f32::consts::PI / 16.0;
            let x = cx as isize + (radius as f32 * angle.cos()) as isize;
            let y = cy as isize + 5 + (radius as f32 * angle.sin()) as isize;
            if let Some((px, py)) = previous {
                canvas.design_line(
                    px.max(0) as usize,
                    py.max(0) as usize,
                    x.max(0) as usize,
                    y.max(0) as usize,
                    color,
                    1,
                );
            }
            previous = Some((x, y));
        }
    }
    canvas.design_circle(cx, cy + 5, 2, color, 255);
}

fn draw_battery(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    color: [u8; 3],
) {
    canvas.design_rect(x, y, width, height, 3, color, 255);
    canvas.design_rect(x + 2, y + 2, width.saturating_sub(5), height.saturating_sub(4), 1, color, 140);
    canvas.design_rect(x + width, y + 3, 2, height.saturating_sub(6), 1, color, 255);
}

/// 桌面文字要压在壁纸上：浅色壁纸用深墨，深色壁纸用白字，避免看不清。
fn wallpaper_ink(state: &DesktopState) -> [u8; 3] {
    let bytes = state.wallpaper.bytes();
    let mut sum: u64 = 0;
    let mut count: u64 = 0;
    let mut i = 0;
    while i + 2 < bytes.len() {
        sum += (bytes[i] as u64 * 299 + bytes[i + 1] as u64 * 587 + bytes[i + 2] as u64 * 114) / 1000;
        count += 1;
        i += 3 * 97; // 稀疏采样即可判断明暗
    }
    if count > 0 && sum / count > 150 {
        DARK_INK
    } else {
        WHITE
    }
}

fn draw_home(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let white = wallpaper_ink(state);
    // 大时钟保留显示型排版（PixelOS 的时钟组件同样不是胶囊），
    // 日期与天气收进一颗「晨间概览」胶囊。
    canvas.design_title(82, 92, &time_text(state), 2, white);
    draw_glance_capsule(canvas, state);

    draw_desktop_icon(canvas, 109, 396, 24, DesktopView::Files, "我的项目", white);
    draw_desktop_icon(canvas, 222, 396, 24, DesktopView::Notes, "生活存档", white);

    draw_calendar_widget(canvas, state);
    draw_note_widget(canvas, state);
}

/// 晨间概览胶囊：天气 + 日期，形态对照 PixelOS 的 At a Glance。
const GLANCE_HEIGHT: usize = 44;
const GLANCE_LEFT: usize = 82;
const GLANCE_TOP: usize = 222;

/// 日历组件：胶囊卡，圆角 = 高度的一半。
const CALENDAR_WIDGET: Rect = Rect::new(1086, 96, 292, 132);
/// 便笺组件：胶囊卡。
const NOTE_WIDGET: Rect = Rect::new(1086, 244, 292, 116);

/// Home-screen shortcuts and widgets: (rect, destination).
const HOME_TARGETS: [(Rect, DesktopView); 4] = [
    // Two desktop icons.
    (Rect::new(83, 376, 52, 92), DesktopView::Files),
    (Rect::new(196, 376, 52, 92), DesktopView::Notes),
    // Calendar and note capsules.
    (CALENDAR_WIDGET, DesktopView::Calendar),
    (NOTE_WIDGET, DesktopView::Notes),
];

fn build_home(ui: &mut Ui) {
    for (rect, view) in HOME_TARGETS {
        ui.push(Widget::transparent(rect, Action::Navigate(view)));
    }
}

fn draw_glance_capsule(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let theme = tokens::of(state);
    let height = GLANCE_HEIGHT;
    let pad = tokens::capsule::pad(height);
    let gap = tokens::capsule::gap(height);
    let sun = height / 4;
    let weather = "19° 多云";
    let date = date_text(state);
    let weather_width = canvas.design_text_width(weather);
    let date_width = canvas.design_text_width(&date);
    // 宽度由内容推导，内边距与图标都按胶囊高度等比。
    let width = pad * 2 + sun * 2 + gap * 2 + weather_width + date_width + 10;
    capsule_fill(canvas, GLANCE_LEFT, GLANCE_TOP, width, height, DOCK_SURFACE, 190);
    let cy = GLANCE_TOP + height / 2;
    draw_sun(canvas, GLANCE_LEFT + pad + sun, cy, sun / 2 + 2, WHITE);
    let mut x = GLANCE_LEFT + pad + sun * 2 + gap;
    canvas.design_text(x, cy - 7, weather, DOCK_INK);
    x += weather_width + gap;
    canvas.design_circle(x, cy, 2, DOCK_INK, 160);
    x += gap * 2;
    canvas.design_text(x, cy - 7, &date, DOCK_INK);
}

fn draw_desktop_icon(
    canvas: &mut Canvas<'_>,
    cx: usize,
    cy: usize,
    size: usize,
    view: DesktopView,
    label: &str,
    color: [u8; 3],
) {
    draw_app_tile(canvas, cx, cy, size * 2, view, false);
    let width = canvas.text_width(label, 1);
    canvas.design_text(cx.saturating_sub(width / 2), cy + size + 14, label, color);
}

/// 日历组件改为胶囊卡：圆角 = 高度/2，内边距按高度推导。
fn draw_calendar_widget(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let theme = tokens::of(state);
    let left = CALENDAR_WIDGET.x;
    let top = CALENDAR_WIDGET.y;
    let width = CALENDAR_WIDGET.width;
    let height = CALENDAR_WIDGET.height;
    let radius = tokens::capsule::radius(height);
    let pad = tokens::capsule::pad(height) + height / 8;

    capsule_fill(canvas, left, top, width, height, theme.chrome, 165);
    canvas.design_rect(
        left + radius,
        top + 1,
        width.saturating_sub(radius * 2),
        1,
        0,
        theme.border,
        44,
    );

    // 标题行：月份 + 今天星期。
    let month = alloc::format!("{}月", state.clock.month);
    canvas.design_text(left + pad, top + height / 4, &month, theme.text);
    let weekday = weekday_name(weekday_index(state.clock));
    let weekday_width = canvas.design_text_width(weekday);
    canvas.design_text(
        left + width - pad - weekday_width,
        top + height / 4,
        weekday,
        theme.text_muted,
    );

    // 本周七天：星期首字 + 日期，今天实心描出。
    let columns = 7;
    let chip = width.saturating_sub(pad * 2) / columns;
    let grid_left = left + width.saturating_sub(chip * columns) / 2;
    let today_index = weekday_index(state.clock);
    let days = days_in_month(state.clock.year, state.clock.month);
    for column in 0..columns {
        let center = grid_left + column * chip + chip / 2;
        let initial = ["日", "一", "二", "三", "四", "五", "六"][column];
        let initial_width = canvas.design_text_width(initial);
        canvas.design_text(
            center.saturating_sub(initial_width / 2),
            top + height / 2,
            initial,
            theme.text_muted,
        );
        let day = state.clock.day as isize - today_index as isize + column as isize;
        if day < 1 || day > isize::from(days) {
            continue;
        }
        let label = alloc::format!("{}", day);
        let label_width = canvas.design_text_width(&label);
        let number_y = top + height * 3 / 4 - 4;
        if column == today_index {
            canvas.design_circle(
                center,
                number_y + 7,
                (chip / 3).max(9),
                theme.accent,
                255,
            );
            canvas.design_text(
                center.saturating_sub(label_width / 2),
                number_y,
                &label,
                theme.on_accent,
            );
        } else {
            canvas.design_text(
                center.saturating_sub(label_width / 2),
                number_y,
                &label,
                theme.text,
            );
        }
    }
}

/// 便笺组件改为胶囊卡。
fn draw_note_widget(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let theme = tokens::of(state);
    let left = NOTE_WIDGET.x;
    let top = NOTE_WIDGET.y;
    let width = NOTE_WIDGET.width;
    let height = NOTE_WIDGET.height;
    let radius = tokens::capsule::radius(height);
    let pad = tokens::capsule::pad(height) + height / 10;
    capsule_fill(canvas, left, top, width, height, theme.chrome, 165);
    canvas.design_rect(
        left + radius,
        top + 1,
        width.saturating_sub(radius * 2),
        1,
        0,
        theme.border,
        44,
    );
    canvas.design_text(left + pad, top + 20, "随手记", theme.text);
    draw_arrow(canvas, left + width - pad, top + 28, 7, theme.text_muted);
    let snippet = if state.note_length > 0 {
        core::str::from_utf8(&state.note[..state.note_length]).unwrap_or("慢一点，你也能走得很远。")
    } else {
        "慢一点，你也能走得很远。"
    };
    let snippet: alloc::string::String = snippet.chars().take(16).collect();
    canvas.design_text(left + pad, top + 48, &snippet, theme.text);
    canvas.design_text(
        left + pad,
        top + 74,
        &alloc::format!("今天 {} · 便笺", time_text(state)),
        theme.text_muted,
    );
}
fn draw_login(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let theme = tokens::of(state);
    let white = WHITE;
    let dim = DIM;
    canvas.design_title(590, 92, &time_text(state), 2, white);
    let date = date_text(state);
    let date_width = canvas.heading_text_width(&date);
    canvas.design_text(720usize.saturating_sub(date_width / 2), 228, &date, dim);

    let card_left = 540;
    let card_width = 360;
    canvas.design_rect(card_left, 280, card_width, 360, 28, GLASS_DARK, 140);
    canvas.design_rect(card_left + 1, 281, card_width - 2, 1, 0, [255, 255, 255], 46);

    canvas.design_circle(720, 352, 40, [150, 190, 240], 235);
    canvas.design_circle(720, 352, 33, [172, 208, 250], 255);
    let letter = "A";
    let letter_width = canvas.heading_text_width(letter);
    canvas.design_heading(720usize.saturating_sub(letter_width / 2), 336, letter, [28, 42, 74]);

    let greeting = if state.clock.hour < 12 {
        "早上好，Aqua"
    } else if state.clock.hour < 18 {
        "下午好，Aqua"
    } else {
        "晚上好，Aqua"
    };
    let greeting_width = canvas.heading_text_width(greeting);
    canvas.design_text(720usize.saturating_sub(greeting_width / 2), 410, greeting, white);
    canvas.design_text(614, 440, "留一点空间，给今天的灵感。", dim);

    let field_left = 580;
    let field_width = 280;
    canvas.design_rect(field_left, 470, field_width, 52, 14, [26, 38, 30], 210);
    canvas.design_rect(field_left + 1, 471, field_width - 2, 1, 0, [255, 255, 255], 30);
    if state.login_length == 0 {
        canvas.design_text(field_left + 18, 484, "输入登录密码", [170, 186, 154]);
    } else {
        let mut password = alloc::string::String::new();
        for _ in 0..state.login_length.min(20) {
            password.push('*');
        }
        canvas.design_text(field_left + 18, 484, &password, WHITE);
    }
    canvas.design_circle(field_left + field_width - 30, 496, 18, [122, 156, 118], 255);
    draw_arrow(canvas, field_left + field_width - 36, 496, 6, WHITE);

    let check_x = field_left + 4;
    let check_y = 546;
    let checked = true;
    if checked {
        canvas.design_rect(check_x, check_y, 16, 16, 5, [122, 156, 118], 235);
        canvas.design_line(check_x + 4, check_y + 8, check_x + 7, check_y + 11, WHITE, 2);
        canvas.design_line(check_x + 7, check_y + 11, check_x + 12, check_y + 5, WHITE, 2);
    } else {
        canvas.design_rect(check_x, check_y, 16, 16, 5, [255, 255, 255], 40);
    }
    canvas.design_text(check_x + 26, check_y - 4, "登录后恢复工作空间", dim);

    canvas.design_text(574, 596, "按 Enter 或点击任意处进入桌面", dim);
}

/// Quick-settings hit areas, in the same order as the cards are drawn.
fn build_quick_settings(state: &DesktopState, ui: &mut Ui) {
    let _ = state;
    // Wi-Fi and Bluetooth cards.
    ui.push(Widget::transparent(
        Rect::new(1024, 136, 174, 112),
        Action::ToggleWifi,
    ));
    ui.push(Widget::transparent(
        Rect::new(1216, 136, 176, 112),
        Action::ToggleBluetooth,
    ));
    // Focus mode and dark theme rows.
    ui.push(Widget::transparent(
        Rect::new(1024, 264, 174, 48),
        Action::ToggleFocusMode,
    ));
    ui.push(Widget::transparent(
        Rect::new(1216, 264, 176, 48),
        Action::ToggleDarkTheme,
    ));
    // Brightness and volume sliders.
    ui.push(Widget::transparent(
        Rect::new(1024, 364, 368, 26),
        Action::SetBrightness,
    ));
    ui.push(Widget::transparent(
        Rect::new(1024, 434, 368, 26),
        Action::SetVolume,
    ));
    // Footer buttons: settings, log out, power.
    ui.push(Widget::transparent(
        Rect::new(1268, 632, 34, 36),
        Action::Navigate(DesktopView::Settings),
    ));
    ui.push(Widget::transparent(
        Rect::new(1308, 632, 30, 36),
        Action::Navigate(DesktopView::Login),
    ));
    ui.push(Widget::transparent(
        Rect::new(1346, 632, 32, 36),
        Action::PowerOff,
    ));
    // Clicking the empty desktop area dismisses the panel.
    ui.push(Widget::transparent(
        Rect::new(0, 48, 1000, 780),
        Action::DismissQuickSettings,
    ));
}

fn draw_quick_settings(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let cream = !state.dark_theme;
    let panel_ink = if cream { DARK_INK } else { WHITE };
    let panel_muted = if cream { DARK_MUTED } else { DIM };

    canvas.design_text(84, 104, &date_text(state), if cream { DARK_INK } else { WHITE });
    canvas.design_title(82, 144, &time_text(state), 2, if cream { DARK_INK } else { WHITE });
    draw_sun(canvas, 92, 289, 8, if cream { DARK_INK } else { WHITE });
    canvas.design_text(116, 280, "杭州   19°   多云", panel_muted);
    draw_desktop_icon(canvas, 109, 402, 26, DesktopView::Files, "我的项目", panel_ink);
    draw_desktop_icon(canvas, 222, 402, 26, DesktopView::Notes, "生活存档", panel_ink);

    canvas.design_text(680, 80, "通知", panel_ink);
    canvas.design_text(914, 80, if state.focus_mode { "已静音" } else { "2 条通知" }, panel_muted);
    if state.focus_mode {
        canvas.design_rect(680, 118, 320, 98, 18, if cream { app_card_soft(state) } else { [26, 34, 62] }, 200);
        canvas.design_text(698, 138, "专注模式已开启", panel_ink);
        canvas.design_text(698, 166, "通知已静音，桌面保持安静。", panel_muted);
    } else {
        draw_notification_card(
            canvas,
            680,
            118,
            320,
            98,
            "文件",
            "下载已完成",
            "设计说明.pdf 已保存至“下载”",
            "5 分钟前",
            panel_ink,
            panel_muted,
            cream,
        );
        draw_notification_card(
            canvas,
            680,
            232,
            320,
            98,
            "系统更新",
            "一切都是最新",
            "CreamOS 1.0.2 · 已自动检查",
            "今天",
            panel_ink,
            panel_muted,
            cream,
        );
    }

    canvas.design_rect(1000, 64, 420, 684, 26, if cream { app_card(state) } else { [16, 22, 46] }, 55);
    canvas.design_text(1024, 86, "控制中心", panel_ink);

    draw_control_card(
        canvas,
        1024,
        136,
        174,
        112,
        "无线网络",
        if state.wifi_enabled { "Cream Home · 已连接" } else { "未连接" },
        panel_ink,
        panel_muted,
        cream,
    );
    draw_wifi_design(canvas, 1056, 164, 10, if state.wifi_enabled { accent_color(state) } else { panel_muted });
    draw_control_card(
        canvas,
        1216,
        136,
        176,
        112,
        "蓝牙",
        if state.bluetooth_enabled { "耳机已连接" } else { "已关闭" },
        panel_ink,
        panel_muted,
        cream,
    );
    draw_bluetooth(canvas, 1248, 164, 9, if state.bluetooth_enabled { accent_color(state) } else { panel_muted });

    draw_toggle_card(
        canvas,
        1024,
        264,
        174,
        48,
        "专注模式",
        if state.focus_mode { "已开启" } else { "未开启" },
        panel_ink,
        panel_muted,
        cream,
    );
    draw_toggle_card(
        canvas,
        1216,
        264,
        176,
        48,
        "夜间显示",
        if state.dark_theme { "已开启" } else { "日落开启" },
        panel_ink,
        panel_muted,
        cream,
    );

    canvas.design_text(1024, 342, "显示亮度", panel_ink);
    canvas.design_text(1350, 342, &alloc::format!("{}%", state.brightness), panel_muted);
    canvas.design_rect(1024, 364, 368, 26, 13, if cream { [230, 230, 219] } else { [40, 48, 76] }, 230);
    canvas.design_rect(
        1024,
        364,
        368 * usize::from(state.brightness) / 100,
        26,
        13,
        if cream { accent_color(state) } else { [110, 142, 190] },
        255,
    );

    canvas.design_text(1024, 412, "音量 · Earphone", panel_ink);
    canvas.design_text(1350, 412, &alloc::format!("{}%", state.volume), panel_muted);
    canvas.design_rect(1024, 434, 368, 26, 13, if cream { [230, 230, 219] } else { [40, 48, 76] }, 230);
    canvas.design_rect(
        1024,
        434,
        368 * usize::from(state.volume) / 100,
        26,
        13,
        if cream { accent_color(state) } else { [110, 142, 190] },
        255,
    );

    canvas.design_rect(1024, 486, 368, 106, 18, if cream { app_card_soft(state) } else { [30, 38, 66] }, 190);
    canvas.design_text(1042, 504, "系统状态", panel_ink);
    canvas.design_text(1042, 532, if state.wifi_enabled { "Wi-Fi 已开启" } else { "Wi-Fi 未连接" }, panel_muted);
    canvas.design_text(1042, 558, if storage::filesystem_ready() { "FAT16 已挂载" } else { "数据盘未连接" }, panel_muted);

    canvas.design_rect(1024, 620, 368, 1, 0, panel_muted, 80);
    canvas.design_text(
        1024,
        640,
        if battery_present() { "86% · 电池" } else { "交流电供电" },
        panel_ink,
    );
    if battery_present() {
        canvas.design_text(1024, 664, "预计还能使用 8 小时", panel_muted);
    }
    draw_gear(canvas, 1284, 648, 9, panel_ink);
    draw_lock(canvas, 1322, 648, 8, panel_ink);
    draw_power(canvas, 1360, 648, 8, panel_ink);
}

fn draw_notification_card(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    source: &str,
    title: &str,
    body: &str,
    time: &str,
    panel_ink: [u8; 3],
    panel_muted: [u8; 3],
    cream: bool,
) {
    canvas.design_rect(x, y, width, height, 18, if cream { [255, 253, 247] } else { [26, 34, 62] }, 200);
    canvas.design_text(x + 16, y + 14, source, panel_muted);
    let time_width = canvas.text_width(time, 1);
    canvas.design_text(x + width.saturating_sub(18 + time_width), y + 14, time, panel_muted);
    canvas.design_text(x + 16, y + 38, title, panel_ink);
    canvas.design_text(x + 16, y + 64, body, panel_muted);
}

fn draw_control_card(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    title: &str,
    subtitle: &str,
    panel_ink: [u8; 3],
    panel_muted: [u8; 3],
    cream: bool,
) {
    canvas.design_rect(x, y, width, height, 18, if cream { [214, 221, 205] } else { [62, 76, 106] }, 150);
    canvas.design_text(x + 18, y + height - 42, title, panel_ink);
    canvas.design_text(x + 18, y + height - 20, subtitle, panel_muted);
    draw_arrow(canvas, x + width - 18, y + 16, 6, panel_muted);
}

fn draw_toggle_card(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    title: &str,
    subtitle: &str,
    panel_ink: [u8; 3],
    panel_muted: [u8; 3],
    cream: bool,
) {
    canvas.design_rect(x, y, width, height, 14, if cream { [255, 253, 247] } else { [42, 52, 82] }, 180);
    canvas.design_text(x + 14, y + 8, title, panel_ink);
    let subtitle_width = canvas.text_width(subtitle, 1);
    canvas.design_text(x + width - subtitle_width - 14, y + 26, subtitle, panel_muted);
}

/// 设置页「外观」三个字下面那五条滑块对应的参数。
pub const SETTINGS_SLIDERS: [style::Param; 5] = [
    style::Param::Radius,
    style::Param::Opacity,
    style::Param::Blur,
    style::Param::Shadow,
    style::Param::Glass,
];

fn settings_apply_rect() -> Rect {
    Rect::new(1128, 726, 112, 44)
}

fn pending_fraction(state: &DesktopState, index: usize) -> usize {
    let (low, high) = SETTINGS_SLIDERS[index].range();
    if high <= low {
        return 0;
    }
    let value = state.pending_param[index];
    (((value - low).max(0) as usize) * 100 / (high - low) as usize).min(100)
}

fn pending_text(index: usize, value: i32) -> alloc::string::String {
    match SETTINGS_SLIDERS[index] {
        style::Param::Radius => alloc::format!("{} px", value),
        style::Param::Blur => alloc::format!("{} px", value),
        other => {
            let (low, high) = other.range();
            if high <= low {
                alloc::format!("{}", value)
            } else {
                alloc::format!("{}%", (value - low) * 100 / (high - low))
            }
        }
    }
}

/// 当前滑块该显示的文案与百分比：有预览值就用预览值。
fn slider_display(
    state: &DesktopState,
    index: usize,
    param: style::Param,
) -> (alloc::string::String, usize) {
    if state.pending_valid[index] {
        (
            pending_text(index, state.pending_param[index]),
            pending_fraction(state, index),
        )
    } else {
        (param_text(param), param_fraction(param))
    }
}

fn has_pending(state: &DesktopState) -> bool {
    state.pending_valid.iter().any(|flag| *flag)
}

fn draw_apply_button(canvas: &mut Canvas<'_>, state: &DesktopState, accent: [u8; 3]) {
    let rect = settings_apply_rect();
    let active = has_pending(state);
    canvas.design_rect(
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        rect.height / 2,
        if active { accent } else { app_card_soft(state) },
        255,
    );
    let label = if active { "应用" } else { "已应用" };
    let width = canvas.text_width(label, 1);
    canvas.design_text(
        rect.x + rect.width.saturating_sub(width) / 2,
        rect.y + 12,
        label,
        if active { WHITE } else { cream_muted(state) },
    );
}

/// 设置页指针：命中滑块就进入拖动（只改预览值），命中「应用」才写回。
/// 显示页的控制胶囊：前四个是渲染分辨率，后四个是刷新率。
const DISPLAY_SCALES: [usize; 4] = [800, 1000, 1200, 1333];
const DISPLAY_HZ: [u64; 6] = [30, 50, 60, 120, 144, 240];

fn display_pill(index: usize) -> Rect {
    if index < 4 {
        Rect::new(860 + index * 84, 704, 76, 36)
    } else {
        let col = index - 4;
        Rect::new(860 + col * 62, 748, 56, 36)
    }
}

fn draw_display_controls(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let theme = tokens::of(state);
    let ink = theme.text;
    let muted = theme.text_muted;
    let accent = theme.accent_strong;
    canvas.design_rect(445, 700, 792, 96, 24, app_card(state), 255);
    canvas.design_text(465, 712, "渲染分辨率", ink);
    canvas.design_text(465, 754, "刷新率", ink);
    for index in 0..10 {
        let rect = display_pill(index);
        let (label, active) = if index < 4 {
            (
                match DISPLAY_SCALES[index] {
                    800 => "720p",
                    1000 => "900p",
                    1200 => "1080p",
                    _ => "1440p",
                },
                style::ui_scale() == DISPLAY_SCALES[index],
            )
        } else {
            let hz = DISPLAY_HZ[index - 4];
            (
                match hz {
                    30 => "30",
                    50 => "50",
                    60 => "60",
                    120 => "120",
                    144 => "144",
                    _ => "240",
                },
                crate::framesched::refresh_hz() as u64 == hz,
            )
        };
        canvas.design_rect(
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            16,
            if active { accent } else { app_card_soft(state) },
            255,
        );
        canvas.design_text(rect.x + 14, rect.y + 10, label, if active { WHITE } else { muted });
    }
}

pub fn settings_pointer(
    state: &mut DesktopState,
    design_x: usize,
    design_y: usize,
    buttons: u8,
) -> bool {
    if state.view == DesktopView::Settings && state.settings_page == 3 && buttons & 1 != 0 {
        for index in 0..10 {
            if display_pill(index).contains(design_x, design_y) {
                if index < 4 {
                    style::set_ui_scale(DISPLAY_SCALES[index]);
                } else {
                    crate::framesched::set_refresh_hz(DISPLAY_HZ[index - 4]);
                }
                crate::framesched::request_full();
                return true;
            }
        }
        return false;
    }
    if state.view != DesktopView::Settings || state.settings_page != 0 {
        state.slider_drag = -1;
        return false;
    }
    if buttons & 1 == 0 {
        state.slider_drag = -1;
        return false;
    }
    if state.slider_drag < 0 {
        if settings_apply_rect().contains(design_x, design_y) {
            let mut applied = false;
            for index in 0..SETTINGS_SLIDERS.len() {
                if state.pending_valid[index] {
                    let (low, high) = SETTINGS_SLIDERS[index].range();
                    if high > low {
                        let percent = (((state.pending_param[index] - low).max(0)) * 100
                            / (high - low))
                            .min(100) as u8;
                        style::set_percent(
                            SETTINGS_SLIDERS[index],
                            style::WidgetKind::Panel,
                            percent,
                        );
                    }
                    state.pending_valid[index] = false;
                    applied = true;
                }
            }
            return applied;
        }
        for index in 0..SETTINGS_SLIDERS.len() {
            if slider_hit(slider_row(index)).contains(design_x, design_y) {
                state.slider_drag = index as i8;
                break;
            }
        }
        if state.slider_drag < 0 {
            return false;
        }
    }
    let index = state.slider_drag as usize;
    let hit = slider_hit(slider_row(index));
    let fraction = (design_x.saturating_sub(hit.x) * 100 / hit.width.max(1)).min(100) as i32;
    let (low, high) = SETTINGS_SLIDERS[index].range();
    state.pending_param[index] = low + (high - low) * fraction / 100;
    state.pending_valid[index] = true;
    true
}

fn draw_param_slider(
    canvas: &mut Canvas<'_>,
    state: &DesktopState,
    row: Rect,
    label: &str,
    hint: &str,
    value_text: &str,
    fraction: usize,
    accent: [u8; 3],
) {
    let ink = cream_ink(state);
    let muted = cream_muted(state);
    let radius = style::effective_radius(14, style::WidgetKind::Panel);
    canvas.design_rect(row.x, row.y, row.width, row.height, radius, app_card(state), 255);
    canvas.design_text(row.x + 20, row.y + 12, label, ink);
    if !hint.is_empty() {
        canvas.design_text(row.x + 20 + canvas.text_width(label, 1) + 14, row.y + 12, hint, muted);
    }
    let width = canvas.text_width(value_text, 1);
    canvas.design_text(row.right().saturating_sub(20 + width), row.y + 12, value_text, muted);
    draw_style_meter(
        canvas,
        row.x + 20,
        row.y + 44,
        row.width - 40,
        fraction,
        accent,
        muted,
        style::WidgetKind::Slider,
    );
}

/// 用「滑块」控件的皮肤绘制轨道 + 旋钮，所以控件页里的滑块参数会直接反映在这里。
fn draw_style_meter(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    fraction: usize,
    accent: [u8; 3],
    muted: [u8; 3],
    kind: style::WidgetKind,
) {
    let skin = style::skin(kind);
    let thickness = style::slider_track(kind);
    let radius = style::effective_radius(thickness / 2, kind);
    let alpha = style::modulate_alpha(skin.alpha, kind);
    canvas.design_rect(x, y, width, thickness, radius, muted, alpha.min(140));
    let filled = width.saturating_mul(fraction).min(width * 100) / 100;
    if filled > 0 {
        canvas.design_rect(x, y, filled, thickness, radius, accent, 255);
    }
    let knob = skin.radius as usize + 6;
    let knob_x = x + filled.saturating_sub(knob / 2);
    canvas.design_circle(knob_x, y + thickness / 2, knob / 2, [250, 250, 248], 255);
    canvas.design_circle(knob_x, y + thickness / 2, knob / 4, accent, 255);
}

fn draw_wallpaper_card(
    canvas: &mut Canvas<'_>,
    state: &DesktopState,
    x: usize,
    y: usize,
    width: usize,
    label: &str,
    wallpaper: Wallpaper,
    selected: bool,
    ink: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
) {
    canvas.design_rect(
        x,
        y,
        width,
        74,
        style::effective_radius(14, style::WidgetKind::Panel),
        if selected { accent } else { app_card(state) },
        255,
    );
    let preview = wallpaper.bytes();
    canvas.design_rect(x + 12, y + 12, 40, 50, 10, [preview[0], preview[1], preview[2]], 255);
    canvas.design_text(x + 62, y + 16, label, if selected { WHITE } else { ink });
    canvas.design_text(
        x + 62,
        y + 42,
        if selected { "当前壁纸" } else { "点击切换" },
        if selected { WHITE } else { muted },
    );
}

/// 设计画布到真实像素的缩放百分比，显示页用来展示当前比例。
fn stage_percent(canvas: &Canvas<'_>) -> usize {
    let width = canvas.info.width.max(1);
    let height = canvas.info.height.max(1);
    let sx = width * 100 / 1440;
    let sy = height * 100 / 900;
    if crate::stage_fill() {
        sx.max(sy)
    } else {
        sx.min(sy)
    }
}

fn draw_settings_page(canvas: &mut Canvas<'_>, state: &DesktopState) {
    use style::Param;
    let ink = cream_ink(state);
    let muted = cream_muted(state);
    let accent = accent_color(state);
    glass_window(canvas, 176, 56, 1088, 764, 56, app_panel(state), 246);
    traffic_lights(canvas, 192, 76);
    canvas.design_rect(192, 104, 224, 684, 34, app_card(state), 255);
    if state.settings_page == 3 {
        draw_display_controls(canvas, state);
    }
    canvas.design_circle(224, 144, 22, app_card_soft(state), 255);
    canvas.design_text(220, 135, "A", accent_dark(state));
    canvas.design_text(258, 132, "Aqua", ink);
    canvas.design_text(258, 154, "本地账户", muted);
    for (label, page, y) in SETTINGS_NAV {
        if state.settings_page == page {
            canvas.design_rect(198, y - 8, 212, 36, 12, mix(app_card(state), accent, 34), 255);
            canvas.design_rect(198, y - 3, 3, 26, 1, accent, 255);
        }
        canvas.design_text(220, y, label, if state.settings_page == page { ink } else { muted });
    }

    match state.settings_page {
        0 => {
            canvas.design_heading(445, 112, "外观", ink);
            // 深色模式行。
            canvas.design_rect(
                445,
                196,
                792,
                74,
                style::effective_radius(14, style::WidgetKind::Panel),
                app_card(state),
                255,
            );
            canvas.design_text(465, 210, "深色模式", ink);
            canvas.design_text(
                465,
                238,
                if state.dark_theme { "已开启" } else { "已关闭" },
                muted,
            );
            draw_switch(canvas, 1150, 218, 46, 22, state.dark_theme, accent);

            for (index, param) in [
                Param::Radius,
                Param::Opacity,
                Param::Blur,
                Param::Shadow,
                Param::Glass,
            ]
            .iter()
            .enumerate()
            {
                let hint = "";
                let (value_text, fraction) = slider_display(state, index, *param);
                draw_param_slider(
                    canvas,
                    state,
                    slider_row(index),
                    param.name(),
                    hint,
                    &value_text,
                    fraction,
                    accent,
                );
            }
            draw_apply_button(canvas, state, accent);
        }
        1 => {
            canvas.design_heading(445, 112, "桌面", ink);
            canvas.design_text(445, 154, "壁纸、Dock、图标与系统字体。", muted);
            draw_wallpaper_card(
                canvas,
                state,
                465,
                196,
                180,
                "蓝色斜纹",
                Wallpaper::Blue,
                state.wallpaper == Wallpaper::Blue,
                ink,
                muted,
                accent,
            );
            draw_wallpaper_card(
                canvas,
                state,
                665,
                196,
                180,
                "奶油山丘",
                Wallpaper::Cream,
                state.wallpaper == Wallpaper::Cream,
                ink,
                muted,
                accent,
            );
            draw_wallpaper_card(
                canvas,
                state,
                865,
                196,
                180,
                "自定义 WALL.BMP",
                Wallpaper::Custom,
                state.wallpaper == Wallpaper::Custom,
                ink,
                muted,
                accent,
            );
            // 自定义壁纸加载结果 / 操作提示。
            if state.wall_status_length > 0 {
                let status = core::str::from_utf8(&state.wall_status[..state.wall_status_length])
                    .unwrap_or("");
                canvas.design_text(465, 286, status, muted);
            } else {
                canvas.design_text(465, 286, "把 WALL.BMP 放到数据盘根目录后点「自定义」", muted);
            }
            for (index, param) in [Param::DockAlpha, Param::IconScale, Param::FontScale]
                .iter()
                .enumerate()
            {
                let hint = match param {
                    Param::DockAlpha => "底部 Dock 的玻璃底",
                    Param::IconScale => "桌面图标与 Dock 图标",
                    _ => "TTF 系统字体字号",
                };
                draw_param_slider(
                    canvas,
                    state,
                    slider_row(index),
                    param.name(),
                    hint,
                    &param_text(*param),
                    param_fraction(*param),
                    accent,
                );
            }
            // 字体行。
            let row = Rect::new(445, 532, 792, 74);
            canvas.design_rect(
                row.x,
                row.y,
                row.width,
                row.height,
                style::effective_radius(14, style::WidgetKind::Panel),
                app_card(state),
                255,
            );
            canvas.design_text(465, 546, "系统字体", ink);
            let active_label = match fonts::active() {
                fonts::ActiveFont::Builtin => alloc::string::String::from("内置 MiSans 图集"),
                fonts::ActiveFont::Ttf(slot) => alloc::format!("TTF 槽位 {}", slot),
            };
            canvas.design_text(465, 574, &active_label, muted);
            let builtin_selected = matches!(fonts::active(), fonts::ActiveFont::Builtin);
            let ttf_selected = !builtin_selected;
            canvas.design_rect(
                880,
                548,
                150,
                40,
                10,
                if builtin_selected { accent } else { app_card_soft(state) },
                255,
            );
            canvas.design_text(900, 560, "内置", if builtin_selected { WHITE } else { ink });
            let loaded = fonts::loaded_names();
            canvas.design_rect(
                1042,
                548,
                175,
                40,
                10,
                if ttf_selected { accent } else { app_card_soft(state) },
                255,
            );
            let ttf_label = if loaded.is_empty() {
                alloc::string::String::from("TTF 未加载")
            } else {
                alloc::format!("TTF {}", loaded[0].1)
            };
            let short: alloc::string::String = ttf_label.chars().take(14).collect();
            canvas.design_text(1056, 560, &short, if ttf_selected { WHITE } else { ink });

            // 主题色行。
            let row = Rect::new(445, 616, 792, 74);
            canvas.design_rect(
                row.x,
                row.y,
                row.width,
                row.height,
                style::effective_radius(14, style::WidgetKind::Panel),
                app_card(state),
                255,
            );
            canvas.design_text(465, 630, "主题色", ink);
            canvas.design_text(
                465,
                658,
                &alloc::format!(
                    "当前 #{:02X}{:02X}{:02X}",
                    state.accent[0],
                    state.accent[1],
                    state.accent[2]
                ),
                muted,
            );
            for (index, color) in ACCENT_PRESETS.iter().enumerate() {
                let x = 880 + index * 52;
                let selected = state.accent == *color;
                canvas.design_circle(x + 18, 652, 16, *color, 255);
                if selected {
                    canvas.design_circle(x + 18, 652, 20, accent, 90);
                }
            }
            canvas.design_rect(1104, 630, 86, 44, 10, app_card_soft(state), 255);
            canvas.design_text(1116, 644, "自动取色", ink);
        }
        2 => {
            canvas.design_heading(445, 112, "控件", ink);
            canvas.design_text(
                445,
                154,
                "五类基础控件各有独立参数，点击轨道即改，全部控件立刻重绘。",
                muted,
            );
            for (index, kind) in style::WidgetKind::ALL.iter().enumerate() {
                let row = control_row(index);
                let radius = style::effective_radius(14, style::WidgetKind::Panel);
                canvas.design_rect(
                    row.x,
                    row.y,
                    row.width,
                    row.height,
                    radius,
                    app_card(state),
                    255,
                );
                canvas.design_text(row.x + 20, row.y + 14, kind.name(), ink);
                let skin = style::skin(*kind);
                canvas.design_text(
                    row.x + 20,
                    row.y + 42,
                    &alloc::format!(
                        "圆角 {} · 不透明度 {} · 内边距 {}",
                        skin.radius as i32 - 12,
                        skin.alpha,
                        skin.padding
                    ),
                    muted,
                );
                // 圆角轨道
                canvas.design_text(760, row.y + 14, "圆角", muted);
                draw_style_meter(
                    canvas,
                    760,
                    row.y + 50,
                    200,
                    skin_fraction(*kind, Param::SkinRadius),
                    accent,
                    muted,
                    style::WidgetKind::Slider,
                );
                // 不透明度轨道
                canvas.design_text(1000, row.y + 14, "不透明度", muted);
                draw_style_meter(
                    canvas,
                    1000,
                    row.y + 50,
                    210,
                    skin_fraction(*kind, Param::SkinAlpha),
                    accent,
                    muted,
                    style::WidgetKind::Slider,
                );
            }
            canvas.design_text(465, 660, "点击轨道左右两端可快速取极值；数值由 style 模块统一保存。", muted);
        }
        3 => {
            canvas.design_heading(445, 112, "显示", ink);
            canvas.design_text(445, 154, "分辨率、缩放模式、深浅色与亮度，改完立刻重绘。", muted);

            // 亮度。
            let card = style::effective_radius(14, style::WidgetKind::Panel);
            canvas.design_rect(445, 196, 792, 150, card, app_card(state), 255);
            canvas.design_text(465, 216, "显示亮度", ink);
            canvas.design_text(
                1150,
                216,
                &alloc::format!("{}%", state.brightness),
                muted,
            );
            draw_meter(canvas, 465, 260, 752, 18, state.brightness, accent, muted);
            canvas.design_text(465, 292, "点击进度条调整，控制中心的滑杆同步", muted);

            // 缩放模式。
            canvas.design_rect(445, 360, 792, 84, card, app_card(state), 255);
            canvas.design_text(465, 374, "缩放模式", ink);
            canvas.design_text(
                465,
                402,
                if state.display_fill {
                    "铺满裁切：不同比例下画面填满整屏，边缘会被裁掉"
                } else {
                    "等比留边：保持 16:10 设计比例，居中留出黑边"
                },
                muted,
            );
            draw_switch(canvas, 1150, 382, 46, 22, state.display_fill, accent);

            // 深浅色。
            canvas.design_rect(445, 448, 792, 84, card, app_card(state), 255);
            canvas.design_text(465, 462, "外观", ink);
            canvas.design_text(
                465,
                490,
                if state.dark_theme { "深色：夜间与低光环境" } else { "浅色：白天与明亮环境" },
                muted,
            );
            draw_switch(canvas, 1150, 470, 46, 22, state.dark_theme, accent);

            // 全局圆角。
            draw_param_slider(
                canvas,
                state,
                Rect::new(445, 536, 792, 74),
                Param::Radius.name(),
                "所有窗口、菜单、Dock 与控件的基准圆角",
                &param_text(Param::Radius),
                param_fraction(Param::Radius),
                accent,
            );

            // 分辨率：只读信息，来自固件/显示设备的真实模式。
            canvas.design_rect(445, 624, 792, 76, card, app_card(state), 255);
            canvas.design_text(465, 638, "分辨率", ink);
            canvas.design_text(
                465,
                666,
                &alloc::format!(
                    "{} × {} · 设计基准 1440 × 900 · 当前缩放 {}%",
                    canvas.info.width,
                    canvas.info.height,
                    stage_percent(canvas)
                ),
                muted,
            );
        }
        4 => {
            canvas.design_heading(445, 112, "声音", ink);
            canvas.design_text(445, 154, "音量预览值，会同步到控制中心。", muted);
            canvas.design_rect(445, 196, 792, 150, 14, app_card(state), 255);
            canvas.design_text(465, 216, "输出音量", ink);
            canvas.design_text(1150, 216, &alloc::format!("{}%", state.volume), muted);
            draw_meter(canvas, 465, 260, 752, 18, state.volume, accent, muted);
            canvas.design_text(465, 292, "点击进度条调整", muted);
        }
        5 => {
            canvas.design_heading(445, 112, "网络与连接", ink);
            canvas.design_text(445, 154, "开关会立即同步控制中心。", muted);
            canvas.design_rect(445, 196, 792, 76, 14, app_card(state), 255);
            canvas.design_text(465, 210, "无线网络", ink);
            canvas.design_text(465, 236, if state.wifi_enabled { "已开启" } else { "已关闭" }, muted);
            draw_switch(canvas, 1150, 218, 46, 22, state.wifi_enabled, accent);
            canvas.design_rect(445, 286, 792, 76, 14, app_card(state), 255);
            canvas.design_text(465, 300, "蓝牙", ink);
            canvas.design_text(465, 326, if state.bluetooth_enabled { "已开启" } else { "已关闭" }, muted);
            draw_switch(canvas, 1150, 308, 46, 22, state.bluetooth_enabled, accent);
            canvas.design_text(465, 394, if network::mac_address().is_some() { "VirtIO 网卡已初始化" } else { "未检测到网卡" }, muted);
        }
        _ => {
            canvas.design_heading(445, 112, "关于 CreamOS", ink);
            canvas.design_text(445, 154, "原生 Rust 内核与桌面。", muted);
            let (layers, pixels, _) = gfx::stats();
            let font_name = match fonts::active() {
                fonts::ActiveFont::Builtin => alloc::string::String::from("MiSans 图集"),
                fonts::ActiveFont::Ttf(slot) => alloc::format!("TTF 槽位 {}", slot),
            };
            let rows = [
                (alloc::string::String::from("版本"), alloc::string::String::from("CreamOS 0.1.11")),
                (alloc::string::String::from("内核"), alloc::string::String::from("x86_64 no_std Rust")),
                (alloc::string::String::from("合成器"), alloc::format!("{} 图层 / {} 像素", layers, pixels)),
                (alloc::string::String::from("字体"), font_name),
                (alloc::string::String::from("磁盘"), if storage::filesystem_ready() { alloc::string::String::from("FAT16 已挂载") } else { alloc::string::String::from("未连接") }),
                (alloc::string::String::from("网络"), if network::mac_address().is_some() { alloc::string::String::from("VirtIO Ethernet") } else { alloc::string::String::from("未连接") }),
            ];
            for (index, (label, value)) in rows.iter().enumerate() {
                let y = 196 + index * 52;
                canvas.design_rect(445, y, 792, 42, 12, app_card(state), 255);
                canvas.design_text(465, y + 11, label, muted);
                canvas.design_text(600, y + 11, value, ink);
            }
            canvas.design_text(445, 520, &alloc::format!("浏览器引擎：{}", browser::describe().0), muted);
        }
    }
}

fn draw_settings(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let ink = cream_ink(state);
    let muted = cream_muted(state);
    glass_window(canvas, 176, 56, 1088, 764, 34, app_panel(state), 246);
    traffic_lights(canvas, 192, 76);
    canvas.design_text(400, 72, "设置 > 个性化", ink);

    canvas.design_rect(192, 104, 224, 684, 18, app_card(state), 150);
    canvas.design_circle(224, 144, 22, [224, 226, 213], 255);
    canvas.design_text(220, 135, "A", accent_dark(state));
    canvas.design_text(258, 132, "Aqua", ink);
    canvas.design_text(258, 154, "本地账户", muted);
    canvas.design_rect(204, 180, 200, 34, 10, app_card_soft(state), 210);
    draw_search(canvas, 220, 197, 6, muted);
    canvas.design_text(234, 190, "搜索设置", muted);

    let nav = [
        ("网络与连接", 226usize),
        ("个性化", 264),
        ("显示与亮度", 302),
        ("声音", 340),
        ("通知与专注", 378),
        ("隐私与安全", 416),
        ("键盘与触控板", 454),
        ("辅助功能", 492),
        ("关于 CreamOS", 530),
    ];
    for (label, y) in nav {
        if label == "个性化" {
            canvas.design_rect(198, y - 6, 212, 32, 10, [206, 214, 198], 210);
        }
        draw_nav_dot(canvas, 214, y + 8, 4, if label == "个性化" { accent_color(state) } else { muted });
        canvas.design_text(230, y, label, if label == "个性化" { ink } else { muted });
    }
    canvas.design_rect(208, 574, 192, 1, 0, muted, 90);
    draw_cloud_disk(canvas, 218, 600, 7, muted);
    canvas.design_text(232, 592, "已保存到本设备", muted);

    canvas.design_heading(445, 112, "个性化", ink);
    canvas.design_text(445, 154, "让 CreamOS 更像你喜欢的样子。", muted);
    canvas.design_text(445, 196, "外观", ink);

    draw_theme_card(canvas, 445, 228, 252, 104, "浅色", false, !state.dark_theme, ink, muted);
    draw_theme_card(canvas, 713, 228, 252, 104, "深色", true, state.dark_theme, ink, muted);
    draw_theme_card(canvas, 981, 228, 252, 104, "自动", false, false, ink, muted);

    canvas.design_text(445, 372, "主题色", ink);
    canvas.design_text(445, 396, "鼠尾草 · 与壁纸和谐相衬", muted);
    let swatches = [
        ([86, 112, 82], 1045usize),
        ([190, 172, 148], 1085),
        ([118, 142, 168], 1125),
        ([156, 140, 168], 1165),
        ([140, 148, 138], 1205),
    ];
    for (color, x) in swatches {
        canvas.design_circle(x, 398, 12, color, 255);
    }
    draw_check(canvas, 1045, 398, 5, WHITE);

    canvas.design_rect(445, 424, 792, 224, 16, app_card(state), 160);
    draw_settings_row(canvas, 465, 440, 752, "桌面壁纸", "奶油山丘 · 系统壁纸", "更换壁纸", ink, muted);
    draw_settings_row(canvas, 465, 510, 752, "圆角与窗口", "", "默认 · 柔和", ink, muted);
    canvas.design_rect(465, 580, 752, 1, 0, muted, 60);
    canvas.design_text(465, 598, "减少动态效果", ink);
    canvas.design_text(465, 622, "减少窗口缩放与空间切换时的动画", muted);
    draw_switch(canvas, 1160, 604, 34, 16, state.reduce_motion, accent_color(state));
    canvas.design_text(465, 676, "主题与外观由全局变量统一管理", muted);
}

fn draw_theme_card(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    label: &str,
    dark: bool,
    selected: bool,
    ink: [u8; 3],
    muted: [u8; 3],
) {
    if selected {
        canvas.design_rect(x, y, width, height, 12, [248, 247, 238], 255);
    }
    let preview = if dark { [34, 42, 42] } else { [246, 246, 240] };
    canvas.design_rect(x + 2, y + 2, width - 4, height - 4, 11, preview, 255);
    canvas.design_rect(x + 18, y + 34, 60, 54, 8, if dark { [56, 70, 70] } else { [206, 218, 201] }, 255);
    canvas.design_rect(x + 88, y + 34, width - 106, 54, 8, if dark { [24, 31, 31] } else { [255, 255, 252] }, 255);
    canvas.design_rect(x + 108, y + 62, 52, 10, 5, if dark { [110, 134, 106] } else { [102, 128, 98] }, 255);
    canvas.design_text(x + 20, y + 108, label, muted);
    if selected {
        draw_check(canvas, x + 8, y + 108, 5, [86, 112, 82]);
    } else {
        draw_empty_check(canvas, x + 8, y + 108, 5, muted);
    }
    let _ = ink;
}

fn draw_settings_row(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    title: &str,
    subtitle: &str,
    right: &str,
    ink: [u8; 3],
    muted: [u8; 3],
) {
    canvas.design_text(x, y, title, ink);
    if !subtitle.is_empty() {
        canvas.design_text(x, y + 24, subtitle, muted);
    }
    let right_width = canvas.text_width(right, 1);
    canvas.design_text(x + width.saturating_sub(right_width + 18), y + 10, right, muted);
    draw_chevron(canvas, x + width, y + 16, 4, muted);
    if title == "桌面壁纸" {
        canvas.design_rect(x, y + 56, width, 1, 0, muted, 60);
    }
}

fn draw_notes(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let ink = cream_ink(state);
    let muted = cream_muted(state);
    glass_window(canvas, 144, 96, 1152, 672, 34, app_panel(state), 246);
    traffic_lights(canvas, 160, 116);
    canvas.design_text(218, 112, "便笺", muted);

    canvas.design_rect(160, 148, 180, 596, 16, app_card(state), 110);
    canvas.design_rect(170, 160, 160, 38, 12, accent_color(state), 255);
    canvas.design_text(208, 168, "+  新建便笺", WHITE);
    canvas.design_rect(170, 214, 160, 32, 10, [210, 218, 202], 200);
    canvas.design_text(186, 222, "所有便笺", ink);
    canvas.design_text(308, 222, "12", muted);
    canvas.design_text(186, 262, "已置顶", muted);
    canvas.design_text(308, 262, "3", muted);
    canvas.design_text(186, 300, "最近删除", muted);
    canvas.design_text(170, 354, "标签", muted);
    for (index, (tag, count)) in [("生活", "6"), ("灵感", "4"), ("阅读", "2")].iter().enumerate() {
        canvas.design_text(182, 386 + index * 38, "#", muted);
        canvas.design_text(198, 386 + index * 38, tag, ink);
        canvas.design_text(308, 386 + index * 38, count, muted);
    }
    canvas.design_rect(174, 704, 152, 1, 0, muted, 70);
    draw_cloud_disk(canvas, 182, 728, 6, muted);
    canvas.design_text(196, 720, "已保存在此设备", muted);

    canvas.design_rect(346, 148, 274, 596, 16, app_card_soft(state), 160);
    canvas.design_rect(360, 162, 246, 34, 10, app_card_soft(state), 200);
    draw_search(canvas, 376, 179, 6, muted);
    canvas.design_text(390, 172, "搜索便笺", muted);
    canvas.design_text(360, 210, "按编辑时间排序", muted);
    draw_sort(canvas, 594, 218, 6, muted);

    let cards = [
        ("周末的小计划", "把时间留给喜欢的小事。", "09:28", true),
        ("慢一点，也很好", "慢一点，也能走得很远。", "09:12", false),
        ("十一月阅读清单", "《山茶文具店》《日日是好日》", "昨天", false),
        ("CreamOS 灵感", "像纸张一样温柔的数字空间。", "11月6日", false),
        ("想去的地方", "天目山、海边，还有一家小书店。", "11月4日", false),
    ];
    for (index, (title, subtitle, time, selected)) in cards.iter().enumerate() {
        let y = 236 + index * 94;
        if *selected {
            canvas.design_rect(354, y, 258, 86, 12, [204, 212, 199], 220);
        }
        if *selected {
            draw_pin(canvas, 594, y + 12, 5, accent_color(state));
        }
        canvas.design_text(368, y + 12, title, ink);
        canvas.design_text(368, y + 36, subtitle, muted);
        canvas.design_text(368, y + 60, time, muted);
    }

    canvas.design_text(650, 168, "T", muted);
    canvas.design_text(694, 168, "≡", muted);
    draw_image_icon(canvas, 742, 176, 7, muted);
    draw_link(canvas, 786, 176, 6, muted);
    draw_pin(canvas, 1202, 176, 6, muted);
    canvas.design_text(1238, 168, "...", muted);

    canvas.design_heading(650, 210, "周末的小计划", ink);
    canvas.design_text(650, 246, "11月8日，星期日   09:28 编辑", muted);
    if state.note_length > 0 {
        let text = core::str::from_utf8(&state.note[..state.note_length]).unwrap_or("");
        draw_wrapped(canvas, 650, 284, text, 36, 26, ink);
    } else {
        canvas.design_text(650, 284, "不赶时间，也不安排太满。把时间留给喜欢的小事。", ink);
        for (index, item) in [
            "给阳台的植物浇水",
            "去河边散步，带上相机",
            "买一束花，放在书桌上",
            "整理这一周的照片",
            "读完《山茶文具店》的最后一章",
        ]
        .iter()
        .enumerate()
        {
            let y = 330 + index * 38;
            draw_circle_check(canvas, 658, y + 7, 6, if index == 0 { accent_color(state) } else { muted }, index == 0);
            canvas.design_text(676, y, item, ink);
        }
        canvas.design_rect(650, 548, 560, 92, 12, [255, 252, 243], 150);
        canvas.design_text(666, 562, "给自己的提醒", ink);
        canvas.design_text(666, 594, "完成多少都没关系。休息本身，就是一件很重要的事。", muted);
    }
    canvas.design_text(650, 704, "# 生活", muted);
    canvas.design_text(
        1074,
        704,
        if state.note_editing {
            "正在编辑 · 按回车保存"
        } else {
            "已保存 · 142 字"
        },
        muted,
    );
}

pub fn set_file_status(state: &mut DesktopState, text: &str) {
    let bytes = text.as_bytes();
    state.file_status_length = bytes.len().min(state.file_status.len());
    state.file_status[..state.file_status_length].copy_from_slice(&bytes[..state.file_status_length]);
}

pub fn cwd_string(state: &DesktopState) -> alloc::string::String {
    alloc::string::String::from(core::str::from_utf8(&state.dir_path[..state.dir_length]).unwrap_or(""))
}

fn join_cwd(state: &DesktopState, name: &str) -> alloc::string::String {
    let cwd = cwd_string(state);
    if cwd.is_empty() {
        alloc::string::String::from(name)
    } else {
        alloc::format!("{cwd}/{name}")
    }
}

fn set_cwd(state: &mut DesktopState, path: &str) {
    let bytes = path.as_bytes();
    let length = bytes.len().min(state.dir_path.len());
    state.dir_path[..length].copy_from_slice(&bytes[..length]);
    state.dir_length = length;
}

pub fn enter_directory(state: &mut DesktopState, index: usize) {
    if index >= state.file_count {
        return;
    }
    let file = state.files[index];
    let name = core::str::from_utf8(&file.name[..file.name_length]).unwrap_or("");
    if !file.is_dir {
        return;
    }
    let mut path = cwd_string(state);
    if !path.is_empty() {
        path.push('/');
    }
    path.push_str(name);
    set_cwd(state, &path);
    state.file_selected = usize::MAX;
    crate::refresh_file_list(state);
    let status = alloc::format!("已进入 {}", path);
    set_file_status(state, &status);
}

pub fn go_up_directory(state: &mut DesktopState) {
    if state.dir_length == 0 {
        set_file_status(state, "已经在根目录");
        return;
    }
    let path = cwd_string(state);
    let parent = match path.rfind('/') {
        Some(index) => alloc::string::String::from(&path[..index]),
        None => alloc::string::String::new(),
    };
    set_cwd(state, &parent);
    state.file_selected = usize::MAX;
    crate::refresh_file_list(state);
    set_file_status(state, "已返回上一级");
}

pub fn open_selected_file(state: &mut DesktopState) {
    if state.file_selected >= state.file_count {
        set_file_status(state, "请先选择一个文件");
        return;
    }
    let file = state.files[state.file_selected];
    let name = core::str::from_utf8(&file.name[..file.name_length]).unwrap_or("");
    state.document = [0; 4096];
    let path = join_cwd(state, name);
    match storage::read_file(&path, &mut state.document) {
        Ok(Some(length)) => {
            state.document_length = length;
            state.document_editing = false;
            state.view = DesktopView::Writer;
        }
        Ok(None) => set_file_status(state, "文件不存在"),
        Err(error) => set_file_status(state, error),
    }
}

fn delete_selected_file(state: &mut DesktopState) {
    if state.file_selected >= state.file_count {
        set_file_status(state, "请先选择一个文件");
        return;
    }
    let file = state.files[state.file_selected];
    let name = core::str::from_utf8(&file.name[..file.name_length]).unwrap_or("");
    let path = join_cwd(state, name);
    match storage::delete_file(&path) {
        Ok(()) => {
            refresh_file_list(state);
            if state.file_selected >= state.file_count {
                state.file_selected = state.file_count.saturating_sub(1);
            }
            set_file_status(state, &alloc::format!("已删除 {name}"));
        }
        Err(error) => set_file_status(state, error),
    }
}

fn file_row_rect(index: usize) -> Rect {
    Rect::new(400, 284 + index * 44, 860, 38)
}

/// Files page: toolbar buttons, the file list, and the close button.
fn build_files(state: &DesktopState, ui: &mut Ui) {
    crate::filesapp::build(state, ui);
}

/// 已挂载的文件系统，供 Files 应用的“位置”栏展示多挂载点。
/// 使用 try_lock，避免渲染路径与 VFS 锁交叉。
fn mount_entries() -> alloc::vec::Vec<(alloc::string::String, bool)> {
    let mut entries = alloc::vec::Vec::new();
    if let Some(vfs) = crate::vfs::VFS.try_lock() {
        for (path, _) in vfs.mounts() {
            let (label, available) = match path.as_str() {
                "/" => ("Cream 磁盘 · FAT16", storage::filesystem_ready()),
                "/fat32" => ("FAT32 分区", crate::fat32::fat32_is_mounted()),
                "/ext4" => ("ext4 分区 · 只读", crate::ext4::ext4_is_mounted()),
                other => (other, false),
            };
            entries.push((alloc::string::String::from(label), available));
        }
    }
    if entries.is_empty() {
        entries.push((alloc::string::String::from("Cream 磁盘 · 未挂载"), false));
    }
    entries
}

fn draw_files_page(canvas: &mut Canvas<'_>, state: &DesktopState) {
    crate::filesapp::draw(canvas, state);
}

fn draw_files_button(canvas: &mut Canvas<'_>, x: usize, y: usize, width: usize, label: &str, color: [u8; 3]) {
    canvas.design_rect(x, y, width, 38, 12, color, 255);
    let text_width = canvas.text_width(label, 1);
    canvas.design_text(x + width.saturating_sub(text_width) / 2, y + 10, label, WHITE);
}

fn draw_files(canvas: &mut Canvas<'_>, state: &DesktopState) {
    glass_window(canvas, 144, 96, 1152, 684, 34, [12, 18, 40], 246);
    traffic_lights(canvas, 160, 116);
    canvas.design_text(216, 112, "文件", WHITE);
    draw_file_tab(canvas, 252, 112, 8, DIM);
    canvas.design_text(272, 112, "我的项目", WHITE);
    canvas.design_rect(160, 148, 200, 620, 18, [8, 14, 32], 120);
    canvas.design_text(176, 166, "个人收藏", DIM);
    let nav = [
        ("最近使用", 198usize, false),
        ("星标", 236, false),
        ("主文件夹", 274, false),
        ("桌面", 312, false),
        ("我的项目", 350, true),
        ("下载", 400, false),
        ("图片", 438, false),
    ];
    for (label, y, selected) in nav {
        if selected {
            canvas.design_rect(170, y - 8, 180, 32, 10, [255, 255, 255], 36);
        }
        draw_nav_dot(canvas, 186, y + 8, 4, if selected { WHITE } else { DIM });
        canvas.design_text(202, y, label, if selected { WHITE } else { DIM });
        if label == "我的项目" {
            canvas.design_text(326, y, "6", DIM);
        }
    }
    canvas.design_text(176, 484, "位置", DIM);
    draw_cloud_disk(canvas, 184, 516, 7, DIM);
    canvas.design_text(202, 508, "Cream 磁盘", DIM);
    draw_trash(canvas, 186, 552, 6, DIM);
    canvas.design_text(202, 544, "废纸篓", DIM);
    canvas.design_rect(174, 704, 172, 2, 0, DIM, 70);
    canvas.design_rect(174, 704, 92, 2, 0, WHITE, 200);
    canvas.design_text(174, 720, "已使用 128 GB / 512 GB", DIM);

    canvas.design_text(400, 120, "‹", WHITE);
    canvas.design_text(430, 120, "›", DIM);
    canvas.design_text(470, 120, "主文件夹  ›  我的项目", WHITE);
    canvas.design_rect(1062, 122, 210, 34, 12, [10, 16, 34], 180);
    draw_search(canvas, 1080, 139, 6, DIM);
    canvas.design_text(1094, 132, "搜索我的项目", DIM);

    canvas.design_heading(400, 172, "我的项目", WHITE);
    canvas.design_rect(1018, 166, 120, 36, 10, [255, 255, 255], 30);
    let new_folder_x = canvas.design_x(1038);
    let new_folder_y = canvas.design_y(184);
    let new_folder_size = canvas.design_w(10);
    draw_folder_icon(canvas, new_folder_x, new_folder_y, new_folder_size, WHITE);
    canvas.design_text(1052, 176, "新建文件夹", WHITE);
    canvas.design_text(1160, 176, "≡", WHITE);
    canvas.design_text(1198, 176, "▦", WHITE);
    canvas.design_text(1244, 176, "...", WHITE);

    let folders = [
        ("CreamOS", "12 个项目 · 今天", 400usize),
        ("灵感收集", "28 个项目 · 昨天", 698),
        ("生活记录", "8 个项目 · 11月4日", 996),
    ];
    for (title, subtitle, x) in folders {
        canvas.design_rect(x, 218, 286, 84, 14, [6, 12, 28], 130);
        let icon_x = canvas.design_x(x + 34);
        let icon_y = canvas.design_y(260);
        let icon_size = canvas.design_w(13);
        draw_folder_icon(canvas, icon_x, icon_y, icon_size, WHITE);
        canvas.design_text(x + 66, 236, title, WHITE);
        canvas.design_text(x + 66, 262, subtitle, DIM);
    }
    canvas.design_text(400, 330, "名称", DIM);
    canvas.design_text(840, 330, "修改日期", DIM);
    canvas.design_text(1048, 330, "类型", DIM);
    canvas.design_text(1210, 330, "大小", DIM);

    let mut rows = 0usize;
    for file in state.files.iter().take(state.file_count) {
        if rows >= 6 {
            break;
        }
        let name = core::str::from_utf8(&file.name[..file.name_length]).unwrap_or("?");
        let y = 360 + rows * 52;
        if rows == 0 {
            canvas.design_rect(382, y - 10, 882, 44, 10, [255, 255, 255], 30);
        }
        draw_file_tab(canvas, 402, y + 4, 7, DIM);
        canvas.design_text(424, y, name, WHITE);
        canvas.design_text(840, y, "今天 09:24", DIM);
        canvas.design_text(1048, y, if name.ends_with(".TXT") { "文本文件" } else { "文件" }, DIM);
        canvas.design_text(1210, y, &alloc::format!("{} B", file.size), DIM);
        rows += 1;
    }
    if rows == 0 {
        let empty = if storage::filesystem_ready() {
            "文件夹为空"
        } else {
            "数据盘尚未连接"
        };
        draw_file_tab(canvas, 402, 364, 7, DIM);
        canvas.design_text(424, 360, empty, DIM);
        canvas.design_text(840, 360, "—", DIM);
        canvas.design_text(1048, 360, "—", DIM);
        canvas.design_text(1210, 360, "—", DIM);
    }
    canvas.design_text(400, 748, "7 个项目 · 已选中 1 个项目", DIM);
    canvas.design_text(1152, 748, "可用空间 384 GB", DIM);
}

fn draw_browser_page(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let ink = cream_ink(state);
    let muted = cream_muted(state);
    let accent = accent_color(state);
    glass_window(canvas, 96, 56, 1248, 788, 34, app_panel(state), 246);
    traffic_lights(canvas, 112, 76);
    canvas.design_text(172, 72, "浏览器", muted);
    canvas.design_rect(296, 78, 832, 36, 12, app_card_soft(state), 255);
    if state.browser_url_length == 0 && !state.browser_editing {
        canvas.design_text(312, 90, "输入 http:// 地址", muted);
    } else {
        let text = core::str::from_utf8(&state.browser_url[..state.browser_url_length]).unwrap_or("");
        canvas.design_text(312, 90, text, ink);
        if state.browser_editing {
            let width = canvas.text_width(text, 1);
            canvas.design_rect(312 + width, 88, 2, 18, 0, ink, 255);
        }
    }
    canvas.design_rect(1152, 78, 160, 38, 12, accent, 255);
    canvas.design_text(1216, 90, "打开", WHITE);

    canvas.design_rect(112, 140, 1216, 620, 16, app_card_soft(state), 235);
    if state.browser_content_length == 0 {
        canvas.design_heading(160, 190, "CreamOS 浏览器", ink);
        canvas.design_text(160, 238, "输入一个 http:// 地址，按 Enter 或点击“打开”。", muted);
        canvas.design_text(160, 268, "支持 DNS、TCP 与 HTTP/1.0；HTTPS 尚未实现。", muted);
    } else {
        draw_web_text(canvas, state, 152, 176, 76, 22, ink);
    }
    let status = core::str::from_utf8(&state.browser_status[..state.browser_status_length]).unwrap_or("");
    canvas.design_text(112, 782, if status.is_empty() { "HTTP/1.0 · 无 TLS" } else { status }, muted);
}

fn draw_web_text(
    canvas: &mut Canvas<'_>,
    state: &DesktopState,
    x: usize,
    y: usize,
    max_chars: usize,
    line_height: usize,
    color: [u8; 3],
) {
    let raw = core::str::from_utf8(&state.browser_content[..state.browser_content_length]).unwrap_or("");
    let mut text = alloc::string::String::new();
    let mut in_tag = false;
    let mut chars = raw.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '<' {
            in_tag = true;
        } else if character == '>' {
            in_tag = false;
        } else if !in_tag {
            if character == '&' {
                let mut entity = alloc::string::String::new();
                while let Some(next) = chars.peek().copied() {
                    chars.next();
                    if next == ';' || entity.len() > 8 {
                        break;
                    }
                    entity.push(next);
                }
                match entity.as_str() {
                    "amp" => text.push('&'),
                    "lt" => text.push('<'),
                    "gt" => text.push('>'),
                    "quot" => text.push('"'),
                    "apos" | "#39" => text.push('\''),
                    "nbsp" => text.push(' '),
                    _ => {}
                }
            } else if character == '\r' {
            } else {
                text.push(character);
            }
        }
    }
    let mut line = alloc::string::String::new();
    let mut row = 0usize;
    for character in text.chars() {
        if character == '\n' || line.chars().count() >= max_chars {
            canvas.design_text(x, y + row * line_height, line.trim_end(), color);
            line.clear();
            row += 1;
            if row >= 22 {
                return;
            }
            if character == '\n' {
                continue;
            }
        }
        if character == '\t' {
            line.push_str("    ");
        } else if character != '\n' {
            line.push(character);
        }
    }
    if !line.is_empty() && row < 22 {
        canvas.design_text(x, y + row * line_height, line.trim_end(), color);
    }
}

fn draw_browser(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let ink = cream_ink(state);
    let muted = cream_muted(state);
    glass_window(canvas, 96, 56, 1248, 788, 34, app_panel(state), 246);
    traffic_lights(canvas, 112, 76);
    canvas.design_rect(296, 78, 832, 36, 12, app_card_soft(state), 230);
    if state.browser_url_length == 0 && !state.browser_editing {
        canvas.design_text(312, 90, "输入网址或搜索", muted);
    } else {
        let text = core::str::from_utf8(&state.browser_url[..state.browser_url_length]).unwrap_or("");
        canvas.design_text(312, 90, text, ink);
        if state.browser_editing {
            let width = canvas.text_width(text, 1);
            canvas.design_rect(312 + width, 88, 2, 18, 0, ink, 255);
        }
    }
    canvas.design_rect(1152, 78, 160, 38, 12, accent_color(state), 255);
    canvas.design_text(1216, 90, "打开", WHITE);

    canvas.design_rect(112, 140, 188, 676, 16, app_card_soft(state), 120);
    canvas.design_rect(122, 152, 168, 40, 12, accent_color(state), 255);
    canvas.design_text(156, 166, "+  新建标签页", WHITE);
    for (index, label) in ["历史记录", "书签", "下载内容"].iter().enumerate() {
        let y = 214 + index * 40;
        canvas.design_rect(122, y, 168, 28, 10, [231, 233, 222], 220);
        canvas.design_text(138, y + 6, label, muted);
    }

    canvas.design_rect(336, 140, 976, 676, 16, app_card_soft(state), 220);
    canvas.design_rect(388, 186, 872, 410, 18, [247, 247, 239], 255);
    canvas.design_circle(790, 300, 34, [221, 228, 214], 255);
    draw_search(canvas, 790, 300, 16, accent_dark(state));
    canvas.design_line(802, 314, 818, 332, accent_dark(state), 3);
    canvas.design_rect(550, 398, 500, 44, 16, [255, 255, 255], 240);
    canvas.design_rect(566, 414, 350, 12, 6, [198, 208, 192], 255);
    canvas.design_rect(730, 480, 180, 40, 14, accent_color(state), 255);
    canvas.design_text(800, 492, "搜索", WHITE);

    for index in 0..3 {
        let x = 450 + index * 240;
        canvas.design_rect(x, 618, 216, 86, 14, [247, 246, 237], 255);
        draw_image_icon(canvas, x + 24, 660, 12, [204, 212, 199]);
    }
    canvas.design_text(336, 772, if network::mac_address().is_some() { "VirtIO 网卡已初始化 · 网页协议栈尚未实现" } else { "未检测到网卡 · 网页加载不可用" }, muted);
}

fn draw_writer(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let ink = cream_ink(state);
    let muted = cream_muted(state);
    glass_window(canvas, 96, 56, 1248, 788, 34, app_panel(state), 246);
    traffic_lights(canvas, 112, 76);
    for (index, label) in ["文件", "编辑", "格式"].iter().enumerate() {
        canvas.design_rect(258 + index * 104, 66, 92, 26, 10, [239, 239, 229], 210);
        canvas.design_text(288 + index * 104, 70, label, muted);
    }
    canvas.design_rect(1152, 64, 160, 36, 12, accent_color(state), 255);
    canvas.design_text(1218, 74, "保存", WHITE);

    canvas.design_rect(112, 170, 188, 646, 16, app_card_soft(state), 120);
    canvas.design_rect(122, 182, 168, 38, 12, accent_color(state), 255);
    canvas.design_text(156, 194, "+  新建文稿", WHITE);
    for (index, label) in ["最近使用", "模板", "已归档"].iter().enumerate() {
        let y = 242 + index * 40;
        canvas.design_rect(122, y, 168, 28, 10, [231, 233, 222], 220);
        canvas.design_text(138, y + 6, label, muted);
    }
    canvas.design_rect(338, 200, 744, 520, 6, app_card_soft(state), 255);
    if state.document_length == 0 {
        canvas.design_heading(370, 238, "无标题文稿", ink);
        let mut line = 292usize;
        for width in [650usize, 610, 680, 600, 660, 590, 640, 520] {
            canvas.design_rect(370, line, width, 10, 5, [225, 228, 218], 255);
            line += 32;
        }
        canvas.design_text(370, 672, if state.document_editing { "开始输入文稿..." } else { "点击页面开始编辑" }, muted);
    } else {
        let text = core::str::from_utf8(&state.document[..state.document_length]).unwrap_or("");
        draw_wrapped(canvas, 370, 238, text, 44, 28, ink);
    }
    canvas.design_rect(1110, 200, 184, 520, 14, app_card_soft(state), 130);
    canvas.design_text(1128, 220, "文档信息", muted);
    for index in 0..6 {
        canvas.design_rect(1128, 250 + index * 34, if index == 0 { 130 } else { 110 }, 8, 4, [218, 222, 211], 255);
    }
    canvas.design_text(96, 770, if storage::filesystem_ready() { "回车保存 DOCUMENT.TXT" } else { "未连接数据盘" }, muted);
}

/// Calculator key layout: (label, action, column span).
///
/// This table is the single source of truth for both drawing and clicking, so
/// the ± and % keys can no longer render without a working hit target.
const CALCULATOR_KEYS: [(&str, Action, usize); 19] = [
    ("C", Action::CalculatorClear, 1),
    ("±", Action::CalculatorSign, 1),
    ("%", Action::CalculatorPercent, 1),
    ("÷", Action::CalculatorKey(b'/'), 1),
    ("7", Action::CalculatorKey(b'7'), 1),
    ("8", Action::CalculatorKey(b'8'), 1),
    ("9", Action::CalculatorKey(b'9'), 1),
    ("×", Action::CalculatorKey(b'*'), 1),
    ("4", Action::CalculatorKey(b'4'), 1),
    ("5", Action::CalculatorKey(b'5'), 1),
    ("6", Action::CalculatorKey(b'6'), 1),
    ("−", Action::CalculatorKey(b'-'), 1),
    ("1", Action::CalculatorKey(b'1'), 1),
    ("2", Action::CalculatorKey(b'2'), 1),
    ("3", Action::CalculatorKey(b'3'), 1),
    ("+", Action::CalculatorKey(b'+'), 1),
    ("0", Action::CalculatorKey(b'0'), 2),
    (".", Action::CalculatorKey(b'.'), 1),
    ("=", Action::CalculatorKey(b'='), 1),
];

fn build_calculator(state: &DesktopState, ui: &mut Ui) {
    let ink = cream_ink(state);
    let x0 = 512usize;
    let y0 = 296usize;
    let key_width = 95usize;
    let key_height = 76usize;
    let gap = 12usize;

    // Only the red traffic light closes the calculator, not the title bar.
    ui.push(Widget::transparent(
        Rect::new(500, 102, 20, 24),
        Action::Navigate(DesktopView::Home),
    ));

    // Keys. `column` advances by the key's span so "0" is double width.
    let mut column = 0usize;
    let mut row = 0usize;
    for (label, action, span) in CALCULATOR_KEYS {
        let width = key_width * span + gap * (span - 1);
        let x = x0 + column * (key_width + gap);
        let y = y0 + row * (key_height + gap);
        let rect = Rect::new(x, y, width, key_height);
        let fill = match label {
            "=" => accent_color(state),
            "÷" | "×" | "−" | "+" | "%" | "C" | "±" => [240, 240, 231],
            _ => app_card_soft(state),
        };
        let color = if label == "=" { WHITE } else { ink };
        ui.button(rect, action, 14, fill, 235, label, color);
        column += span;
        if column >= 4 {
            column = 0;
            row += 1;
        }
    }
}

fn draw_calculator(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let ink = cream_ink(state);
    let muted = cream_muted(state);
    glass_window(canvas, 480, 88, 480, 720, 34, app_panel(state), 246);
    traffic_lights(canvas, 496, 108);
    canvas.design_text(540, 104, "计算器", muted);

    canvas.design_rect(512, 160, 416, 112, 16, app_card_soft(state), 160);
    canvas.design_text(868, 178, if state.calculator_operator == 0 { "标准" } else { "运算中" }, muted);
    let display = if state.calculator_error {
        "错误"
    } else if state.calculator_length == 0 {
        "0"
    } else {
        core::str::from_utf8(&state.calculator_display[..state.calculator_length]).unwrap_or("?")
    };
    let display_width = canvas.heading_text_width(display);
    canvas.design_heading(912usize.saturating_sub(display_width), 220, display, ink);
    // Buttons are painted once by `draw_view` through `build_view`.
}

fn draw_calendar(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let ink = cream_ink(state);
    let muted = cream_muted(state);
    glass_window(canvas, 144, 72, 1152, 752, 34, app_panel(state), 246);
    traffic_lights(canvas, 160, 82);

    canvas.design_rect(176, 96, 696, 704, 18, app_card_soft(state), 220);
    canvas.design_rect(198, 118, 652, 42, 12, [246, 245, 235], 255);
    canvas.design_text(216, 130, &alloc::format!("{}年{}月", state.clock.year, state.clock.month), ink);
    draw_chevron(canvas, 806, 139, 6, muted);
    draw_chevron_left(canvas, 774, 139, 6, muted);
    for (column, weekday) in ["日", "一", "二", "三", "四", "五", "六"].iter().enumerate() {
        canvas.design_text(216 + column * 88, 186, weekday, muted);
    }
    for day in 1u8..=days_in_month(state.clock.year, state.clock.month) {
        let cell = calendar_day_rect(day);
        let selected = day == state.calendar_day;
        canvas.design_rect(cell.x, cell.y, cell.width, cell.height, 12, if selected { accent_color(state) } else { [244, 243, 233] }, 255);
        let label = alloc::format!("{day}");
        let width = canvas.text_width(&label, 1);
        canvas.design_text(cell.x + (cell.width - width) / 2, cell.y + 30, &label, if selected { WHITE } else { ink });
    }

    canvas.design_rect(892, 110, 372, 676, 18, app_card_soft(state), 130);
    canvas.design_heading(920, 134, "日期", ink);
    canvas.design_heading(920, 174, &alloc::format!("{}月{}日", state.clock.month, state.calendar_day), ink);
    canvas.design_text(
        920,
        212,
        &alloc::format!(
            "星期{}",
            weekday_name(weekday_for_date(state.clock.year, state.clock.month, state.calendar_day))
        ),
        muted,
    );
    canvas.design_text(920, 260, "今日日程", ink);
    for index in 0..3 {
        let y = 292 + index * 94;
        canvas.design_rect(920, y, 316, 78, 14, app_card_soft(state), 200);
        canvas.design_rect(936, y + 16, 3, 46, 1, if index == 0 { accent_color(state) } else { [200, 206, 194] }, 255);
        canvas.design_text(952, y + 14, ["晨间散步", "设计评审", "阅读时间"][index], ink);
        canvas.design_text(952, y + 40, ["08:00 - 08:30", "14:00 - 15:00", "20:00 - 21:00"][index], muted);
    }
    canvas.design_rect(920, 596, 316, 42, 14, accent_color(state), 255);
    canvas.design_text(1030, 608, "+ 添加日程", WHITE);
    canvas.design_rect(1080, 86, 150, 40, 12, accent_color(state), 255);
    canvas.design_text(1120, 98, "+ 新建日程", WHITE);
}

fn draw_terminal(canvas: &mut Canvas<'_>, state: &DesktopState) {
    canvas.design_rect(180, 72, 1080, 620, 24, [10, 16, 30], 255);
    traffic_lights(canvas, 200, 92);
    canvas.design_text(260, 88, "Terminal", DIM);
    canvas.design_text(1220, 88, "xterm", DIM);
    canvas.design_rect(200, 120, 1040, 1, 0, [70, 86, 112], 140);
    for (index, line) in state.terminal_lines.iter().take(state.terminal_count).enumerate() {
        let length = state.terminal_lengths[index].min(80);
        let text = core::str::from_utf8(&line[..length]).unwrap_or("?");
        canvas.design_text(208, 140 + index * 26, text, [218, 228, 242]);
    }
    canvas.design_text(208, 548, "cream>", [128, 206, 154]);
    let input = core::str::from_utf8(&state.terminal_input[..state.terminal_input_length]).unwrap_or("");
    canvas.design_text(286, 548, input, WHITE);
    let input_width = canvas.text_width(input, 1);
    canvas.design_rect(286 + input_width + 2, 548, 2, 18, 0, [128, 206, 154], 255);
    canvas.design_text(208, 640, "help · ls · cat FILE · date · time · mem · open files · clear", DIM);
}

// ── Dock ────────────────────────────────────────────────────────────────────
// 全部尺寸都是设计空间（1440×900）单位，由 Canvas 的统一缩放换算成屏幕像素：
// 16:9 与高分辨率下图标大小、宽高比与圆角关系都不变。
/// 图标底座圆直径。
const DOCK_SLOT: usize = 44;
/// 相邻图标中心距。
const DOCK_PITCH: usize = 52;
/// 字形方框边长（始终小于底座，留出与设计稿一致的内边距）。
const DOCK_GLYPH: usize = 20;
/// 线性图标线宽。
const DOCK_STROKE: usize = 2;
/// 胶囊条高度；圆角恒为高度的一半。
const DOCK_BAR_HEIGHT: usize = 62;
/// 胶囊条下沿。
const DOCK_BAR_BOTTOM: usize = 864;
/// 末位（启动台）之前的分隔间隙。4 槽 Dock 不放分隔线。
const DOCK_SEPARATOR_GAP: usize = 0;
/// 槽位数，必须与 DOCK_ITEMS 的长度一致。
const DOCK_SLOTS: usize = 4;
/// Dock 底色：深色玻璃，两种主题下都用同一块（设计稿的 Dock 就是深色）。
const DOCK_SURFACE: [u8; 3] = [14, 17, 27];
/// Dock 线性图标与桌面胶囊上的前景色。
const DOCK_INK: [u8; 3] = [240, 244, 251];

/// 胶囊底板：`design_rect` 会经过全局面板样式，圆角被 `effective_radius`
/// 钳到 48——高胶囊就画不出两端半圆。这里直接填充离屏图层，半径由高度推导，
/// 保证「胶囊」在任何分辨率下都是真正的 stadium。
fn capsule_fill(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    color: [u8; 3],
    alpha: u8,
) {
    if width == 0 || height == 0 || alpha == 0 {
        return;
    }
    let left = canvas.design_x(x);
    let top = canvas.design_y(y);
    let right = canvas.design_x(x + width);
    let bottom = canvas.design_y(y + height);
    if right <= left || bottom <= top {
        return;
    }
    let rect = gfx::RectI::new(left, top, right - left, bottom - top);
    let radius = canvas
        .design_w(tokens::capsule::radius(height))
        .min(rect.width / 2)
        .min(rect.height / 2);
    canvas.surface.fill_round_rect(rect, radius, color, alpha);
}

/// Dock 胶囊条矩形：宽度由槽位数与内边距推导，水平居中。
fn dock_bar() -> Rect {
    let pad = tokens::capsule::pad(DOCK_BAR_HEIGHT);
    let span = (DOCK_SLOTS - 1) * DOCK_PITCH + DOCK_SEPARATOR_GAP;
    let width = span + DOCK_SLOT + pad * 2;
    Rect::new(
        DESIGN_WIDTH.saturating_sub(width) / 2,
        DOCK_BAR_BOTTOM.saturating_sub(DOCK_BAR_HEIGHT),
        width,
        DOCK_BAR_HEIGHT,
    )
}

fn dock_centers() -> [usize; DOCK_SLOTS] {
    let bar = dock_bar();
    let first = bar.x + tokens::capsule::pad(bar.height) + DOCK_SLOT / 2;
    let mut centers = [0usize; DOCK_SLOTS];
    for (index, center) in centers.iter_mut().enumerate() {
        let separator = if index + 1 == DOCK_SLOTS {
            DOCK_SEPARATOR_GAP
        } else {
            0
        };
        *center = first + index * DOCK_PITCH + separator;
    }
    centers
}

/// Dock 水平命中带：胶囊条上下各留 6 设计像素。
fn dock_hit_band() -> (usize, usize) {
    let bar = dock_bar();
    (bar.y.saturating_sub(6), bar.y + bar.height + 6)
}

/// 任务栏上的一个格子：启动台、搜索，或直接打开某个应用。
///
/// 任务栏刻意只留这四项，其余应用统一从启动台进入，不被图标塞满。
#[derive(Clone, Copy, PartialEq, Eq)]
enum DockItem {
    /// 启动台（火箭）：打开面板式启动器。
    Launcher,
    /// 搜索：打开启动器并把焦点落在搜索框，输入即搜。
    Search,
    /// 直接打开一个应用窗口。
    App(DesktopView),
}

const DOCK_ITEMS: [DockItem; DOCK_SLOTS] = [
    DockItem::Launcher,
    DockItem::Search,
    DockItem::App(DesktopView::Files),
    DockItem::App(DesktopView::Browser),
];

impl DockItem {
    fn action(self) -> Action {
        match self {
            DockItem::Launcher => Action::LauncherItem(usize::MAX),
            DockItem::Search => Action::LauncherSearch,
            DockItem::App(view) => Action::Navigate(view),
        }
    }

    fn active(self, view: DesktopView) -> bool {
        match self {
            DockItem::App(target) => view == target,
            _ => false,
        }
    }

    fn label(self) -> &'static str {
        match self {
            DockItem::Launcher => "启动台",
            DockItem::Search => "搜索",
            DockItem::App(view) => dock_label(view),
        }
    }
}

fn build_dock(state: &DesktopState, ui: &mut Ui) {
    let centers = dock_centers();
    let bar = dock_bar();
    for (index, center) in centers.iter().enumerate() {
        let item = DOCK_ITEMS[index];
        ui.push(
            Widget::transparent(
                Rect::new(
                    center.saturating_sub(DOCK_PITCH / 2),
                    bar.y,
                    DOCK_PITCH,
                    bar.height,
                ),
                item.action(),
            )
            .with_active(item.active(state.view)),
        );
    }
}

fn dock_label(view: DesktopView) -> &'static str {
    match view {
        DesktopView::Home => "桌面",
        DesktopView::Terminal => "终端",
        DesktopView::Files => "文件",
        DesktopView::Notes => "便笺",
        DesktopView::Browser => "浏览器",
        DesktopView::Writer => "文稿",
        DesktopView::Calculator => "计算器",
        DesktopView::Calendar => "日历",
        DesktopView::Settings => "系统设置",
        DesktopView::Utilities => "启动台",
        DesktopView::QuickSettings => "控制中心",
        DesktopView::Login => "登录",
        DesktopView::Tasks => "任务管理器",
    }
}

fn draw_dock(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let theme = tokens::of(state);
    let visuals = style::visuals();
    let alpha = ((visuals.dock_alpha as u32 * 235) / 100).clamp(70, 245) as u8;
    let bar = dock_bar();
    let radius = tokens::capsule::radius(bar.height);

    // 胶囊条：两端是完整半圆，圆角由高度推导。Dock 固定用深色玻璃，
    // 与设计稿一致，也让白色线性图标在亮色主题下同样清晰。
    capsule_fill(canvas, bar.x, bar.y, bar.width, bar.height, DOCK_SURFACE, alpha);
    // 顶沿高光只铺直段，避免压到两端圆角。
    canvas.design_rect(
        bar.x + radius,
        bar.y + 1,
        bar.width.saturating_sub(radius * 2),
        1,
        0,
        theme.border,
        44,
    );

    let centers = dock_centers();
    let focused = wm::focused();
    let cy = bar.y + bar.height / 2;

    // 4 槽 Dock 不需要分隔线：启动台在首槽，DOCK_SEPARATOR_GAP 为 0。
    if DOCK_SEPARATOR_GAP > 0 && DOCK_SLOTS >= 2 {
        let separator_x = (centers[DOCK_SLOTS - 2] + centers[DOCK_SLOTS - 1]) / 2;
        canvas.design_rect(
            separator_x,
            cy - bar.height * 26 / 100,
            1,
            bar.height * 52 / 100,
            0,
            theme.border,
            90,
        );
    }

    for (index, item) in DOCK_ITEMS.iter().enumerate() {
        let cx = centers[index];
        let view = match item {
            DockItem::App(view) => Some(*view),
            _ => None,
        };
        let app = view.and_then(wm::App::from_view);
        let is_focused = app.is_some() && focused == app;
        let running = app.is_some_and(wm::running);
        let hovered = dock_hovered(cx);
        let active = item.active(state.view);
        // 悬停时底座放大 6 设计像素。
        let slot = if hovered { DOCK_SLOT + 6 } else { DOCK_SLOT };

        if active {
            // 选中项：白色圆底 + 深色字形（设计稿里「文件」就是这个状态）。
            canvas.design_circle(cx, cy, slot / 2, [255, 255, 255], 255);
            draw_dock_item(canvas, cx, cy, DOCK_GLYPH, *item, theme.scrim, DOCK_STROKE, true);
        } else {
            // 未选中：深色圆槽 + 线性字形。
            canvas.design_circle(cx, cy, slot / 2, theme.scrim, if hovered { 130 } else { 70 });
            let ink = if hovered { [255, 255, 255] } else { DOCK_INK };
            draw_dock_item(canvas, cx, cy, DOCK_GLYPH, *item, ink, DOCK_STROKE, false);
        }

        if running {
            let dot = if is_focused { theme.accent } else { theme.text_muted };
            canvas.design_circle(cx, bar.y + bar.height - 6, 2, dot, 220);
        }
        if hovered {
            draw_dock_tooltip(canvas, cx, bar, item.label());
        }
    }
}

/// 任务栏字形入口：区分「启动台 / 搜索 / 应用」三类。
fn draw_dock_item(
    canvas: &mut Canvas<'_>,
    cx: usize,
    cy: usize,
    size: usize,
    item: DockItem,
    ink: [u8; 3],
    stroke: usize,
    filled: bool,
) {
    match item {
        DockItem::Launcher => draw_launcher_glyph(canvas, cx, cy, size, ink, stroke, filled),
        DockItem::Search => draw_search_glyph(canvas, cx, cy, size, ink, stroke),
        DockItem::App(view) => draw_dock_glyph(canvas, cx, cy, size, view, ink, stroke, filled),
    }
}

/// 启动台图标：火箭。船体是胶囊，尾焰两道短线，舷窗一个小圆。
fn draw_launcher_glyph(
    canvas: &mut Canvas<'_>,
    cx: usize,
    _cy: usize,
    size: usize,
    ink: [u8; 3],
    stroke: usize,
    filled: bool,
) {
    let h = (size / 2) as f32;
    let cxf = cx as f32;
    let cyf = _cy as f32;
    // 45° 斜置的船体：用一系列圆点排成胶囊，避免额外的旋转变换。
    let body_len = h * 1.55;
    let dx = body_len * 0.707;
    let dy = body_len * 0.707;
    let steps = (size * 2).max(8);
    for step in 0..=steps {
        let t = step as f32 / steps as f32 - 0.5;
        let px = cxf + dx * t;
        let py = cyf + dy * t;
        // 中间粗、两头收，形成纺锤形船体。
        let shape = t.abs() * 2.0;
        // 用整数次幂拼出 2.4 次方的收束感，避免引入浮点 powf（no_std 无 libm）。
        let taper = 1.0 - shape * shape * (1.0 + 0.4 * (1.0 - shape));
        let radius = (h * 0.42 * taper).max(0.0);
        if radius < 0.5 {
            continue;
        }
        if px < 0.0 || py < 0.0 {
            continue;
        }
        if filled {
            canvas.design_circle(px as usize, py as usize, radius as usize, ink, 255);
        } else {
            canvas.design_circle(px as usize, py as usize, radius as usize, ink, 120);
        }
    }
    // 舷窗。
    let porthole = (h * 0.26).max(1.0);
    let px = (cxf - dx * 0.16) as usize;
    let py = (cyf - dy * 0.16) as usize;
    canvas.design_circle(px, py, porthole as usize, ink, if filled { 255 } else { 200 });
    // 尾焰：船体尾端外侧两道分开的短线。
    let tail_x = cxf + dx * 0.52;
    let tail_y = cyf + dy * 0.52;
    let flare = (h * 0.5) as isize;
    dock_line(
        canvas,
        (tail_x - flare as f32 * 0.5) as isize,
        (tail_y + flare as f32 * 0.5) as isize,
        (tail_x + flare as f32 * 0.2) as isize,
        (tail_y + flare as f32 * 1.2) as isize,
        ink,
        stroke.max(1),
    );
    dock_line(
        canvas,
        (tail_x + flare as f32 * 0.5) as isize,
        (tail_y - flare as f32 * 0.5) as isize,
        (tail_x + flare as f32 * 1.2) as isize,
        (tail_y + flare as f32 * 0.2) as isize,
        ink,
        stroke.max(1),
    );
}

/// 搜索图标：一个圆环加一条 45° 手柄。
fn draw_search_glyph(
    canvas: &mut Canvas<'_>,
    cx: usize,
    cy: usize,
    size: usize,
    ink: [u8; 3],
    stroke: usize,
) {
    let h = (size / 2) as isize;
    let ring = (h * 3 / 5).max(3);
    let cxi = cx as isize;
    let cyi = cy as isize;
    canvas.stroke_design(
        (cxi - ring) as i32,
        (cyi - ring) as i32,
        (ring * 2) as i32,
        (ring * 2) as i32,
        ring as usize,
        stroke,
        ink,
        255,
    );
    dock_line(
        canvas,
        cxi + ring / 2 + ring / 4,
        cyi + ring / 2 + ring / 4,
        cxi + h,
        cyi + h,
        ink,
        stroke,
    );
}

/// 悬停气泡：胶囊形，宽度按设计空间量出的文字宽度 + 等比内边距。
fn draw_dock_tooltip(canvas: &mut Canvas<'_>, cx: usize, bar: Rect, label: &str) {
    let height = 28;
    let pad = tokens::capsule::pad(height);
    let width = canvas.design_text_width(label) + pad * 2;
    let left = cx.saturating_sub(width / 2);
    let top = bar.y.saturating_sub(height + 10);
    capsule_fill(canvas, left, top, width, height, DOCK_SURFACE, 242);
    canvas.design_text(left + pad, top + (height - 13) / 2, label, DOCK_INK);
}

fn dock_hovered(center: usize) -> bool {
    pointer().is_some_and(|(x, y)| dock_item_hovered(center, x, y))
}

fn dock_item_hovered(center: usize, x: usize, y: usize) -> bool {
    let (top, bottom) = dock_hit_band();
    (top..bottom).contains(&y)
        && x.saturating_add(DOCK_PITCH / 2) >= center
        && x <= center + DOCK_PITCH / 2
}

/// Dock 字形里的一条描边；负坐标钳到 0，避免小尺寸图标在边缘翻转。
fn dock_line(
    canvas: &mut Canvas<'_>,
    x0: isize,
    y0: isize,
    x1: isize,
    y1: isize,
    ink: [u8; 3],
    thickness: usize,
) {
    canvas.design_line(
        x0.max(0) as usize,
        y0.max(0) as usize,
        x1.max(0) as usize,
        y1.max(0) as usize,
        ink,
        thickness,
    );
}

/// Dock 字形：设计稿的线性图标语言——等宽细描边、圆角端点、方框内留边。
/// `filled` 是白色选中圆上的实心变体。
fn draw_dock_glyph(
    canvas: &mut Canvas<'_>,
    cx: usize,
    cy: usize,
    size: usize,
    view: DesktopView,
    ink: [u8; 3],
    stroke: usize,
    filled: bool,
) {
    let h = (size / 2) as isize;
    let cxi = cx as isize;
    let cyi = cy as isize;
    let thin = (stroke / 2).max(1);
    match view {
        DesktopView::Home => {
            // 屋顶 + 屋身轮廓。
            dock_line(canvas, cxi - h, cyi - h / 4, cxi, cyi - h, ink, stroke);
            dock_line(canvas, cxi, cyi - h, cxi + h, cyi - h / 4, ink, stroke);
            dock_line(canvas, cxi - h + 2, cyi - h / 4, cxi - h + 2, cyi + h, ink, stroke);
            dock_line(canvas, cxi + h - 2, cyi - h / 4, cxi + h - 2, cyi + h, ink, stroke);
            dock_line(canvas, cxi - h + 2, cyi + h, cxi + h - 2, cyi + h, ink, stroke);
            dock_line(canvas, cxi - h / 4, cyi + h, cxi - h / 4, cyi + h / 3, ink, stroke);
            dock_line(canvas, cxi + h / 4, cyi + h, cxi + h / 4, cyi + h / 3, ink, thin);
        }
        DesktopView::Tasks => {},
        DesktopView::Terminal => {
            canvas.stroke_design(
                (cxi - h) as i32,
                (cyi - h * 3 / 4) as i32,
                (h * 2) as i32,
                (h * 3 / 2) as i32,
                (h as usize) / 3,
                stroke,
                ink,
                255,
            );
            dock_line(canvas, cxi - h / 2, cyi - h / 3, cxi - h / 6, cyi, ink, stroke);
            dock_line(canvas, cxi - h / 6, cyi, cxi - h / 2, cyi + h / 3, ink, stroke);
            dock_line(canvas, cxi + h / 8, cyi + h / 3, cxi + h / 2, cyi + h / 3, ink, stroke);
        }
        DesktopView::Files => {
            if filled {
                // 选中态：实心文件夹（与设计稿的白色圆底一致）。
                canvas.design_rect(
                    (cxi - h).max(0) as usize,
                    (cyi - h / 2).max(0) as usize,
                    h as usize,
                    h as usize / 3,
                    1,
                    ink,
                    255,
                );
                canvas.design_rect(
                    (cxi - h).max(0) as usize,
                    (cyi - h / 4).max(0) as usize,
                    (h * 2) as usize,
                    (h + h / 2) as usize,
                    (h as usize) / 5,
                    ink,
                    255,
                );
            } else {
                canvas.stroke_design(
                    (cxi - h) as i32,
                    (cyi - h / 3) as i32,
                    (h * 2) as i32,
                    (h * 4 / 3) as i32,
                    (h as usize) / 5,
                    stroke,
                    ink,
                    255,
                );
                dock_line(canvas, cxi - h, cyi - h / 3, cxi - h, cyi - h / 2, ink, stroke);
                dock_line(canvas, cxi - h, cyi - h / 2, cxi - h / 2, cyi - h / 2, ink, stroke);
                dock_line(canvas, cxi - h / 2, cyi - h / 2, cxi - h / 2, cyi - h / 3, ink, stroke);
            }
        }
        DesktopView::Notes => {
            canvas.stroke_design(
                (cxi - h + 1) as i32,
                (cyi - h) as i32,
                (h * 2 - 2) as i32,
                (h * 2) as i32,
                2,
                stroke,
                ink,
                255,
            );
            for row in 0..3 {
                dock_line(
                    canvas,
                    cxi - h + 5,
                    cyi - h / 3 + row as isize * (h / 2),
                    cxi + h - 5,
                    cyi - h / 3 + row as isize * (h / 2),
                    ink,
                    thin,
                );
            }
        }
        DesktopView::Browser => {
            // 罗盘：圆环 + 指针。
            canvas.stroke_design(
                (cxi - h + 1) as i32,
                (cyi - h + 1) as i32,
                (h * 2 - 2) as i32,
                (h * 2 - 2) as i32,
                h as usize,
                stroke,
                ink,
                255,
            );
            dock_line(canvas, cxi - h / 2, cyi + h / 3, cxi + h / 3, cyi - h / 3, ink, stroke);
            canvas.design_circle(
                (cxi + h / 4).max(0) as usize,
                (cyi - h / 4).max(0) as usize,
                2,
                ink,
                255,
            );
        }
        DesktopView::Writer => {
            // 钢笔：笔身斜线 + 笔尖。
            dock_line(canvas, cxi - h + 1, cyi + h - 1, cxi + h - 3, cyi - h + 3, ink, stroke);
            dock_line(canvas, cxi - h + 1, cyi + h - 1, cxi - h + h / 2, cyi + h - 3, ink, thin);
            dock_line(canvas, cxi + h - 3, cyi - h + 3, cxi + h - 1, cyi - h + 1, ink, thin);
            dock_line(canvas, cxi - h + 1, cyi + h - 1, cxi - h + 4, cyi + 2, ink, thin);
        }
        DesktopView::Calculator => {
            canvas.stroke_design(
                (cxi - h + 1) as i32,
                (cyi - h) as i32,
                (h * 2 - 2) as i32,
                (h * 2) as i32,
                3,
                stroke,
                ink,
                255,
            );
            // 显示条 + 2×2 按键。
            canvas.design_rect(
                (cxi - h + 4).max(0) as usize,
                (cyi - h + 3).max(0) as usize,
                (h * 2 - 8) as usize,
                3,
                1,
                ink,
                if filled { 255 } else { 200 },
            );
            for row in 0..2 {
                for column in 0..2 {
                    canvas.design_rect(
                        (cxi - h + 5 + column as isize * h / 2).max(0) as usize,
                        (cyi + 1 + row as isize * h / 2).max(0) as usize,
                        3,
                        3,
                        1,
                        ink,
                        if filled { 255 } else { 200 },
                    );
                }
            }
        }
        DesktopView::Calendar => {
            canvas.stroke_design(
                (cxi - h + 1) as i32,
                (cyi - h + 3) as i32,
                (h * 2 - 2) as i32,
                (h * 2 - 3) as i32,
                3,
                stroke,
                ink,
                255,
            );
            dock_line(canvas, cxi - h + 1, cyi - h / 3, cxi + h - 1, cyi - h / 3, ink, stroke);
            dock_line(canvas, cxi - h / 3, cyi - h, cxi - h / 3, cyi - h + 5, ink, stroke);
            dock_line(canvas, cxi + h / 3, cyi - h, cxi + h / 3, cyi - h + 5, ink, stroke);
        }
        DesktopView::Settings => {
            canvas.stroke_design(
                (cxi - h + 2) as i32,
                (cyi - h + 2) as i32,
                (h * 2 - 4) as i32,
                (h * 2 - 4) as i32,
                (h - 2) as usize,
                stroke,
                ink,
                255,
            );
            // 八个齿。
            for index in 0..8 {
                let angle = index as f32 * core::f32::consts::TAU / 8.0;
                dock_line(
                    canvas,
                    cxi + (h as f32 * 0.95 * angle.cos()) as isize,
                    cyi + (h as f32 * 0.95 * angle.sin()) as isize,
                    cxi + (h as f32 * 1.18 * angle.cos()) as isize,
                    cyi + (h as f32 * 1.18 * angle.sin()) as isize,
                    ink,
                    stroke,
                );
            }
        }
        DesktopView::Utilities => {
            // 启动台：2×2 方框。
            for row in 0..2 {
                for column in 0..2 {
                    canvas.stroke_design(
                        (cxi - h + column as isize * (h - 1)) as i32,
                        (cyi - h + row as isize * (h - 1)) as i32,
                        (h - 3) as i32,
                        (h - 3) as i32,
                        2,
                        stroke,
                        ink,
                        255,
                    );
                }
            }
        }
        DesktopView::QuickSettings | DesktopView::Login => {}
    }
}

fn draw_writer_icon(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    let left = cx.saturating_sub(size);
    let right = cx + size;
    let top = cy.saturating_sub(size - 1);
    let bottom = cy + size;
    canvas.design_line(left, top, right, top, color, 1);
    canvas.design_line(right, top, right, bottom, color, 1);
    canvas.design_line(right, bottom, left, bottom, color, 1);
    canvas.design_line(left, bottom, left, top, color, 1);
    for index in 0..3 {
        let y = top + 5 + index * 5;
        canvas.design_line(left + 4, y, right - 4, y, color, 1);
    }
}

fn draw_calendar_glyph(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    let left = cx.saturating_sub(size);
    let right = cx + size;
    let top = cy.saturating_sub(size);
    let bottom = cy + size;
    canvas.design_line(left, top, right, top, color, 1);
    canvas.design_line(right, top, right, bottom, color, 1);
    canvas.design_line(right, bottom, left, bottom, color, 1);
    canvas.design_line(left, bottom, left, top, color, 1);
    canvas.design_line(left, top + 5, right, top + 5, color, 1);
    canvas.design_line(left + 4, top.saturating_sub(2), left + 4, top + 2, color, 1);
    canvas.design_line(right - 4, top.saturating_sub(2), right - 4, top + 2, color, 1);
}

fn draw_search(canvas: &mut Canvas<'_>, cx: usize, cy: usize, radius: usize, color: [u8; 3]) {
    for angle in 0..24 {
        let a = angle as f32 * core::f32::consts::TAU / 24.0;
        let b = (angle + 1) as f32 * core::f32::consts::TAU / 24.0;
        canvas.design_line(
            (cx as f32 + radius as f32 * a.cos()) as usize,
            (cy as f32 + radius as f32 * a.sin()) as usize,
            (cx as f32 + radius as f32 * b.cos()) as usize,
            (cy as f32 + radius as f32 * b.sin()) as usize,
            color,
            1,
        );
    }
    canvas.design_line(cx + radius * 2 / 3, cy + radius * 2 / 3, cx + radius * 2, cy + radius * 2, color, 1);
}

fn draw_sun(canvas: &mut Canvas<'_>, cx: usize, cy: usize, radius: usize, color: [u8; 3]) {
    canvas.design_circle(cx, cy, radius, color, 255);
    for index in 0..8 {
        let angle = index as f32 * core::f32::consts::TAU / 8.0;
        canvas.design_line(
            (cx as f32 + radius as f32 * 1.4 * angle.cos()) as usize,
            (cy as f32 + radius as f32 * 1.4 * angle.sin()) as usize,
            (cx as f32 + radius as f32 * 2.0 * angle.cos()) as usize,
            (cy as f32 + radius as f32 * 2.0 * angle.sin()) as usize,
            color,
            1,
        );
    }
}

fn draw_arrow(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    canvas.design_line(x.saturating_sub(size), y.saturating_sub(size), x, y, color, 1);
    canvas.design_line(x, y, x.saturating_sub(size), y + size, color, 1);
}

fn draw_chevron(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    canvas.design_line(x.saturating_sub(size), y.saturating_sub(size), x, y, color, 1);
    canvas.design_line(x, y, x.saturating_sub(size), y + size, color, 1);
}

fn draw_chevron_left(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    canvas.design_line(x, y.saturating_sub(size), x.saturating_sub(size), y, color, 1);
    canvas.design_line(x.saturating_sub(size), y, x, y + size, color, 1);
}

fn draw_check(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    canvas.design_line(x.saturating_sub(size), y, x.saturating_sub(size / 2), y + size, color, 1);
    canvas.design_line(x.saturating_sub(size / 2), y + size, x + size, y.saturating_sub(size), color, 1);
}

fn draw_empty_check(canvas: &mut Canvas<'_>, cx: usize, cy: usize, radius: usize, color: [u8; 3]) {
    for angle in 0..16 {
        let a = angle as f32 * core::f32::consts::TAU / 16.0;
        let b = (angle + 1) as f32 * core::f32::consts::TAU / 16.0;
        canvas.design_line(
            (cx as f32 + radius as f32 * a.cos()) as usize,
            (cy as f32 + radius as f32 * a.sin()) as usize,
            (cx as f32 + radius as f32 * b.cos()) as usize,
            (cy as f32 + radius as f32 * b.sin()) as usize,
            color,
            1,
        );
    }
}

fn draw_switch(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    enabled: bool,
    accent: [u8; 3],
) {
    canvas.design_rect(x, y, width, height, height / 2, if enabled { accent } else { [190, 196, 184] }, 255);
    let knob = height.saturating_sub(4);
    let knob_x = if enabled { x + width - knob - 2 } else { x + 2 };
    canvas.design_circle(knob_x + knob / 2, y + height / 2, knob / 2, WHITE, 255);
}

fn draw_circle_check(
    canvas: &mut Canvas<'_>,
    cx: usize,
    cy: usize,
    radius: usize,
    color: [u8; 3],
    filled: bool,
) {
    if filled {
        canvas.design_circle(cx, cy, radius, color, 255);
        draw_check(canvas, cx, cy, radius / 2, WHITE);
    } else {
        for angle in 0..16 {
            let a = angle as f32 * core::f32::consts::TAU / 16.0;
            let b = (angle + 1) as f32 * core::f32::consts::TAU / 16.0;
            canvas.design_line(
                (cx as f32 + radius as f32 * a.cos()) as usize,
                (cy as f32 + radius as f32 * a.sin()) as usize,
                (cx as f32 + radius as f32 * b.cos()) as usize,
                (cy as f32 + radius as f32 * b.sin()) as usize,
                color,
                1,
            );
        }
    }
}

fn draw_pin(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    canvas.design_line(x.saturating_sub(size), y.saturating_sub(size), x, y, color, 2);
    canvas.design_line(x.saturating_sub(size), y.saturating_sub(size), x + size / 2, y.saturating_sub(size), color, 2);
    canvas.design_line(x, y, x + size, y + size, color, 1);
}

fn draw_image_icon(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_rect(cx.saturating_sub(size), cy.saturating_sub(size), size * 2, size * 2, 2, color, 255);
    canvas.design_circle(cx.saturating_sub(size / 2), cy.saturating_sub(size / 2), 2, [255, 255, 255], 255);
    canvas.design_line(cx.saturating_sub(size), cy + size, cx.saturating_sub(size / 4), cy, color, 1);
    canvas.design_line(cx.saturating_sub(size / 4), cy, cx + size, cy + size, color, 1);
}

fn draw_link(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_circle(cx.saturating_sub(size / 2), cy, size / 2, color, 255);
    canvas.design_circle(cx + size / 2, cy, size / 2, color, 255);
    canvas.design_rect(cx.saturating_sub(size / 2), cy.saturating_sub(1), size, 2, 1, color, 255);
}

fn draw_sort(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize, color: [u8; 3]) {
    canvas.design_line(x, y, x, y + size * 2, color, 1);
    canvas.design_line(x, y + size * 2, x.saturating_sub(size / 2), y + size + size / 2, color, 1);
    canvas.design_line(x, y + size * 2, x + size / 2, y + size + size / 2, color, 1);
}

fn draw_gear(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    for angle in 0..12 {
        let a = angle as f32 * core::f32::consts::TAU / 12.0;
        canvas.design_line(
            (cx as f32 + size as f32 * 0.6 * a.cos()) as usize,
            (cy as f32 + size as f32 * 0.6 * a.sin()) as usize,
            (cx as f32 + size as f32 * a.cos()) as usize,
            (cy as f32 + size as f32 * a.sin()) as usize,
            color,
            2,
        );
    }
    draw_circle_outline(canvas, cx, cy, size * 2 / 3, color);
    draw_circle_outline(canvas, cx, cy, size / 3, color);
}

fn draw_circle_outline(canvas: &mut Canvas<'_>, cx: usize, cy: usize, radius: usize, color: [u8; 3]) {
    for angle in 0..20 {
        let a = angle as f32 * core::f32::consts::TAU / 20.0;
        let b = (angle + 1) as f32 * core::f32::consts::TAU / 20.0;
        canvas.design_line(
            (cx as f32 + radius as f32 * a.cos()) as usize,
            (cy as f32 + radius as f32 * a.sin()) as usize,
            (cx as f32 + radius as f32 * b.cos()) as usize,
            (cy as f32 + radius as f32 * b.sin()) as usize,
            color,
            1,
        );
    }
}

fn draw_lock(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_rect(cx.saturating_sub(size), cy.saturating_sub(2), size * 2, size + 4, 2, color, 255);
    for angle in 0..12 {
        let a = core::f32::consts::PI + angle as f32 * core::f32::consts::PI / 12.0;
        let b = core::f32::consts::PI + (angle + 1) as f32 * core::f32::consts::PI / 12.0;
        canvas.design_line(
            (cx as f32 + size as f32 / 2.0 * a.cos()) as usize,
            (cy as f32 - 2.0 + size as f32 / 2.0 * a.sin()) as usize,
            (cx as f32 + size as f32 / 2.0 * b.cos()) as usize,
            (cy as f32 - 2.0 + size as f32 / 2.0 * b.sin()) as usize,
            color,
            1,
        );
    }
}

fn draw_power(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    for angle in 0..20 {
        let a = -core::f32::consts::FRAC_PI_2 + 0.7 + angle as f32 * (core::f32::consts::TAU - 1.4) / 20.0;
        let b = -core::f32::consts::FRAC_PI_2 + 0.7 + (angle + 1) as f32 * (core::f32::consts::TAU - 1.4) / 20.0;
        canvas.design_line(
            (cx as f32 + size as f32 * a.cos()) as usize,
            (cy as f32 + size as f32 * a.sin()) as usize,
            (cx as f32 + size as f32 * b.cos()) as usize,
            (cy as f32 + size as f32 * b.sin()) as usize,
            color,
            1,
        );
    }
    canvas.design_line(cx, cy.saturating_sub(size), cx, cy, color, 1);
}

fn draw_pause(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_rect(cx.saturating_sub(size), cy.saturating_sub(size), size / 2, size * 2, 1, color, 255);
    canvas.design_rect(cx + size / 2, cy.saturating_sub(size), size / 2, size * 2, 1, color, 255);
}

fn draw_music_note(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_circle(cx.saturating_sub(size), cy + size, size / 2, color, 255);
    canvas.design_line(cx.saturating_sub(size) + size / 2, cy + size, cx.saturating_sub(size) + size / 2, cy.saturating_sub(size), color, 1);
    canvas.design_line(cx.saturating_sub(size) + size / 2, cy.saturating_sub(size), cx + size / 2, cy.saturating_sub(size) + 2, color, 1);
}

fn draw_bluetooth(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_line(cx, cy.saturating_sub(size), cx, cy + size, color, 1);
    canvas.design_line(cx, cy.saturating_sub(size), cx + size, cy.saturating_sub(size / 2), color, 1);
    canvas.design_line(cx + size, cy.saturating_sub(size / 2), cx.saturating_sub(size), cy + size / 2, color, 1);
    canvas.design_line(cx.saturating_sub(size), cy.saturating_sub(size / 2), cx + size, cy + size / 2, color, 1);
    canvas.design_line(cx + size, cy + size / 2, cx, cy + size, color, 1);
}

fn draw_sort_icon(canvas: &mut Canvas<'_>, x: usize, y: usize, size: usize) {
    draw_sort(canvas, x, y, size, DIM);
}

fn draw_edit(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_line(cx.saturating_sub(size), cy + size, cx + size, cy.saturating_sub(size), color, 2);
    canvas.design_line(cx + size, cy.saturating_sub(size), cx + size / 2, cy.saturating_sub(size / 2), color, 1);
}

fn draw_nav_dot(canvas: &mut Canvas<'_>, cx: usize, cy: usize, radius: usize, color: [u8; 3]) {
    canvas.design_circle(cx, cy, radius, color, 160);
}

fn draw_cloud_disk(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_rect(cx.saturating_sub(size), cy.saturating_sub(size / 2), size * 2, size, size / 2, color, 220);
    canvas.design_rect(cx.saturating_sub(size), cy.saturating_sub(size), size * 2, size / 2, size / 3, color, 220);
}

fn draw_trash(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_rect(cx.saturating_sub(size / 2), cy.saturating_sub(size), size, size / 4, 1, color, 220);
    canvas.design_rect(cx.saturating_sub(size * 2 / 3), cy.saturating_sub(size * 3 / 4), size * 4 / 3, size * 7 / 4, 2, color, 160);
}

fn draw_file_tab(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    canvas.design_rect(cx.saturating_sub(size), cy.saturating_sub(size - 2), size * 2, size * 2 - 2, 1, color, 180);
    canvas.design_line(cx.saturating_sub(size - 2), cy - 2, cx + size - 2, cy - 2, color, 1);
}

fn draw_terminal_icon(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    let left = cx.saturating_sub(size);
    let right = cx + size;
    let top = cy.saturating_sub(size);
    let bottom = cy + size;
    canvas.design_line(left, top, right, top, color, 1);
    canvas.design_line(right, top, right, bottom, color, 1);
    canvas.design_line(right, bottom, left, bottom, color, 1);
    canvas.design_line(left, bottom, left, top, color, 1);
    canvas.design_line(left + 4, top + 5, left + 9, cy, color, 1);
    canvas.design_line(left + 9, cy, left + 4, bottom - 4, color, 1);
    canvas.design_line(left + 13, bottom - 4, right - 4, bottom - 4, color, 1);
}

fn draw_grid(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, color: [u8; 3]) {
    for row in 0..2 {
        for column in 0..2 {
            canvas.design_rect(
                cx.saturating_sub(size) + column * (size + 2),
                cy.saturating_sub(size) + row * (size + 2),
                size - 2,
                size - 2,
                2,
                color,
                220,
            );
        }
    }
}

fn draw_wrapped(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    text: &str,
    max_chars: usize,
    line_height: usize,
    color: [u8; 3],
) {
    let mut line = alloc::string::String::new();
    let mut line_index = 0usize;
    for character in text.chars() {
        if character == '\n' || line.chars().count() >= max_chars {
            canvas.design_text(x, y + line_index * line_height, &line, color);
            line.clear();
            line_index += 1;
            if line_index > 18 {
                return;
            }
        }
        if character != '\n' {
            line.push(character);
        }
    }
    if !line.is_empty() && line_index <= 18 {
        canvas.design_text(x, y + line_index * line_height, &line, color);
    }
}

fn glass_window(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    radius: usize,
    color: [u8; 3],
    alpha: u8,
) {
    // 整窗只合成一次：投影已由 compose_layer 用 Skia 烘好的 9-patch 画，
    // 原先的偏移暗层与盖在整窗上的白纱（alpha 6）都是再合成一遍整窗，
    // 在 TCG 下每遍就是百万像素。白纱并入主色，视觉上等价。
    let veil = [
        (color[0] as u32 + 6).min(255) as u8,
        (color[1] as u32 + 6).min(255) as u8,
        (color[2] as u32 + 6).min(255) as u8,
    ];
    canvas.design_rect(x, y, width, height, radius, veil, alpha);
}

fn traffic_lights(canvas: &mut Canvas<'_>, x: usize, y: usize) {
    let cy = y + 12;
    let r = 7;
    // 关闭：红点里一个 ×
    canvas.design_circle(x + 15, cy, r, [232, 106, 94], 255);
    let close_ink = [86, 26, 22];
    canvas.design_line(x + 12, cy - 3, x + 18, cy + 3, close_ink, 2);
    canvas.design_line(x + 18, cy - 3, x + 12, cy + 3, close_ink, 2);
    // 最小化：黄点里一条横线
    canvas.design_circle(x + 37, cy, r, [240, 196, 86], 255);
    canvas.design_line(x + 33, cy, x + 41, cy, [92, 66, 12], 2);
    // 最大化：绿点里一个方框
    canvas.design_circle(x + 59, cy, r, [96, 190, 110], 255);
    let max_ink = [22, 72, 32];
    canvas.design_line(x + 55, cy - 3, x + 63, cy - 3, max_ink, 2);
    canvas.design_line(x + 55, cy + 3, x + 63, cy + 3, max_ink, 2);
    canvas.design_line(x + 55, cy - 3, x + 55, cy + 3, max_ink, 2);
    canvas.design_line(x + 63, cy - 3, x + 63, cy + 3, max_ink, 2);
}

fn draw_design_text_placeholder() {}

/// Notes page: close button, new-note button, and editor area.
fn build_notes(_state: &DesktopState, ui: &mut Ui) {
    ui.push(Widget::transparent(
        Rect::new(160, 104, 50, 44),
        Action::Navigate(DesktopView::Home),
    ));
    ui.push(Widget::transparent(
        Rect::new(170, 160, 160, 38),
        Action::StartNoteEditing,
    ));
    ui.push(Widget::transparent(
        Rect::new(650, 210, 590, 530),
        Action::StartNoteEditing,
    ));
}

/// Browser page: close, address bar, and go button.
fn build_browser(_state: &DesktopState, ui: &mut Ui) {
    ui.push(Widget::transparent(
        Rect::new(112, 64, 50, 40),
        Action::Navigate(DesktopView::Home),
    ));
    ui.push(Widget::transparent(
        Rect::new(296, 78, 832, 36),
        Action::StartBrowserEditing,
    ));
    ui.push(Widget::transparent(
        Rect::new(1152, 78, 160, 38),
        Action::BrowserGo,
    ));
}

/// Writer page: close button, save button, and editor area.
fn build_writer(_state: &DesktopState, ui: &mut Ui) {
    ui.push(Widget::transparent(
        Rect::new(112, 64, 50, 40),
        Action::Navigate(DesktopView::Home),
    ));
    ui.push(Widget::transparent(
        Rect::new(1152, 64, 160, 36),
        Action::SaveDocument,
    ));
    ui.push(Widget::transparent(
        Rect::new(338, 200, 744, 520),
        Action::StartDocumentEditing,
    ));
}

const CALENDAR_GRID_X: usize = 200;
const CALENDAR_GRID_Y: usize = 214;
const CALENDAR_CELL_WIDTH: usize = 84;
const CALENDAR_CELL_HEIGHT: usize = 84;
const CALENDAR_CELL_GAP: usize = 6;

fn calendar_day_rect(day: u8) -> Rect {
    let index = usize::from(day.saturating_sub(1));
    Rect::new(
        CALENDAR_GRID_X + index % 7 * (CALENDAR_CELL_WIDTH + CALENDAR_CELL_GAP),
        CALENDAR_GRID_Y + index / 7 * (CALENDAR_CELL_HEIGHT + CALENDAR_CELL_GAP),
        CALENDAR_CELL_WIDTH,
        CALENDAR_CELL_HEIGHT,
    )
}

/// Calendar page: close button and one hit target per visible day.
fn build_calendar(state: &DesktopState, ui: &mut Ui) {
    ui.push(Widget::transparent(
        Rect::new(160, 80, 50, 40),
        Action::Navigate(DesktopView::Home),
    ));
    for day in 1..=days_in_month(state.clock.year, state.clock.month) {
        ui.push(Widget::transparent(
            calendar_day_rect(day),
            Action::SelectCalendarDay(usize::from(day)),
        ));
    }
}

/// Switch to a view and clear any in-flight text editing in other apps.
fn activate_view(state: &mut DesktopState, view: DesktopView) {
    if view == DesktopView::Terminal {
        state.terminal_input_length = 0;
    }
    wm::activate(state, view);
}

/// 应用内部的点击分发（坐标为应用自身设计坐标）。
pub fn dispatch_view_click(
    state: &mut DesktopState,
    view: DesktopView,
    x: usize,
    y: usize,
) {
    let _ = view;
    match view {
        DesktopView::Login => {
            state.view = DesktopView::Home;
            state.login_length = 0;
        }
        DesktopView::Tasks => tasks_click(state, x, y),
        DesktopView::Home => {
            let mut ui = Ui::new();
            build_home(&mut ui);
            if let Action::Navigate(view) = ui.action_at(x, y) {
                activate_view(state, view);
            }
        }
        DesktopView::QuickSettings => {
            let mut ui = Ui::new();
            build_quick_settings(state, &mut ui);
            match ui.action_at(x, y) {
                Action::ToggleWifi => state.wifi_enabled = !state.wifi_enabled,
                Action::ToggleBluetooth => state.bluetooth_enabled = !state.bluetooth_enabled,
                Action::ToggleFocusMode => state.focus_mode = !state.focus_mode,
                Action::ToggleDarkTheme => state.dark_theme = !state.dark_theme,
                Action::SetBrightness => {
                    state.brightness = percentage_from_position(x.saturating_sub(1024), 368);
                }
                Action::SetVolume => {
                    state.volume = percentage_from_position(x.saturating_sub(1024), 368);
                }
                Action::Navigate(view) => activate_view(state, view),
                Action::DismissQuickSettings => activate_view(state, DesktopView::Home),
                Action::PowerOff => unsafe {
                    core::arch::asm!("out dx, al", in("dx") 0x64u16, in("al") 0xfeu8);
                },
                _ => {}
            }
        }
        DesktopView::Files => {
            let mut ui = Ui::new();
            build_files(state, &mut ui);
            let action = ui.action_at(x, y);
            if let Action::Navigate(view) = action {
                activate_view(state, view);
            } else {
                crate::filesapp::handle(state, action);
            }
        }
        DesktopView::Notes => {
            let mut ui = Ui::new();
            build_notes(state, &mut ui);
            match ui.action_at(x, y) {
                Action::Navigate(view) => activate_view(state, view),
                Action::StartNoteEditing => {
                    state.note_editing = true;
                }
                _ => {}
            }
        }
        DesktopView::Settings => {
            let mut ui = Ui::new();
            build_settings(state, &mut ui);
            match ui.action_at(x, y) {
                Action::Navigate(view) => activate_view(state, view),
                Action::SetSettingsPage(page) => state.settings_page = page,
                Action::ToggleDarkTheme => state.dark_theme = !state.dark_theme,
                Action::ToggleWifi => state.wifi_enabled = !state.wifi_enabled,
                Action::ToggleBluetooth => state.bluetooth_enabled = !state.bluetooth_enabled,
                Action::SetWallpaper(wallpaper) => {
                    match crate::apply_wallpaper(state, wallpaper) {
                        Ok(()) => crate::set_wall_status(state, b"Wallpaper applied"),
                        Err(error) => crate::set_wall_status(state, error.as_bytes()),
                    }
                }
                Action::SetBrightness => {
                    state.brightness = percentage_from_position(x.saturating_sub(465), 752);
                }
                Action::SetVolume => {
                    state.volume = percentage_from_position(x.saturating_sub(465), 752);
                }
                Action::SetVisual(param) => {
                    if let Some(widget) = ui.hit(x, y) {
                        let rect = widget.rect;
                        apply_param_from_x(param, rect, x);
                    }
                }
                Action::SetSkin(kind, param) => {
                    if let Some(widget) = ui.hit(x, y) {
                        let rect = widget.rect;
                        apply_skin_from_x(kind, param, rect, x);
                    }
                }
                Action::SetAccent(color) => state.accent = color,
                Action::AccentAuto => state.accent = accent_from_wallpaper(state.wallpaper),
                Action::UseFont(slot) => {
                    let font = if slot == 255 {
                        fonts::ActiveFont::Builtin
                    } else {
                        fonts::ActiveFont::Ttf(slot)
                    };
                    fonts::set_active(font);
                }
                _ => {}
            }
        }
        DesktopView::Browser => {
            let mut ui = Ui::new();
            build_browser(state, &mut ui);
            match ui.action_at(x, y) {
                Action::Navigate(view) => activate_view(state, view),
                Action::StartBrowserEditing => {
                    state.browser_editing = true;
                }
                Action::BrowserGo => {
                    state.browser_editing = false;
                    browser_go(state);
                }
                _ => {}
            }
        }
        DesktopView::Writer => {
            let mut ui = Ui::new();
            build_writer(state, &mut ui);
            match ui.action_at(x, y) {
                Action::Navigate(view) => activate_view(state, view),
                Action::SaveDocument => {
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
                Action::StartDocumentEditing => {
                    state.document_editing = true;
                }
                _ => {}
            }
        }
        DesktopView::Calculator => {
            let mut ui = Ui::new();
            build_calculator(state, &mut ui);
            match ui.action_at(x, y) {
                Action::CalculatorKey(key) => calculator_key(state, key),
                Action::CalculatorClear => calculator_clear(state),
                Action::CalculatorSign => calculator_key(state, b'~'),
                Action::CalculatorPercent => calculator_key(state, b'%'),
                Action::CalculatorBackspace => calculator_key(state, 8),
                Action::Navigate(view) => {
                    state.view = view;
                    state.note_editing = false;
                    state.document_editing = false;
                    state.browser_editing = false;
                }
                _ => {}
            }
        }
        DesktopView::Calendar => {
            let mut ui = Ui::new();
            build_calendar(state, &mut ui);
            match ui.action_at(x, y) {
                Action::Navigate(view) => activate_view(state, view),
                Action::SelectCalendarDay(day) => {
                    state.calendar_day = day as u8;
                }
                _ => {}
            }
        }
        DesktopView::Terminal => {
            let mut ui = Ui::new();
            ui.push(Widget::transparent(
                Rect::new(180, 72, 80, 48),
                Action::Navigate(DesktopView::Home),
            ));
            match ui.action_at(x, y) {
                Action::Navigate(view) => activate_view(state, view),
                _ => {}
            }
        }
        DesktopView::Utilities => {}
    }
}

pub fn handle_click(state: &mut DesktopState, x: usize, y: usize) {
    wm::click(state, x as i32, y as i32, false);
}

/// 顶栏点击：菜单标签、状态区（控制中心）。
pub fn handle_bar_click(state: &mut DesktopState, x: usize, y: usize) -> bool {
    let mut bar = Ui::new();
    build_status_bar(state, &mut bar);
    let action = bar.action_at(x, y);
    let hit = bar.hit(x, y).is_some();
    match action {
        Action::MenuOpen(index) => {
            let index = index as u8;
            state.menu_open = if state.menu_open == index { 255 } else { index };
            state.ctx_open = false;
            return true;
        }
        Action::Navigate(view) => {
            state.menu_open = 255;
            wm::activate(state, view);
            return true;
        }
        _ => {}
    }
    if hit {
        state.menu_open = 255;
    }
    hit
}

/// Dock 点击：启动应用 / 回到桌面 / 启动台。
pub fn handle_dock_click(state: &mut DesktopState, x: usize, y: usize) -> bool {
    let mut dock = Ui::new();
    build_dock(state, &mut dock);
    let hit = dock.hit(x, y).is_some();
    match dock.action_at(x, y) {
        Action::LauncherItem(_) => {
            state.launcher_open = true;
            state.launcher_selected = 0;
            state.menu_open = 255;
        }
        Action::LauncherSearch => {
            // 「搜索」直接打开启动台并清空旧查询，键盘输入即开始过滤。
            state.menu_open = 255;
            launcher_clear_query(state);
            state.launcher_open = true;
        }
        Action::Navigate(view) => wm::activate(state, view),
        _ => {}
    }
    hit
}

/// 桌面图标与应用小组件点击。
pub fn handle_desktop_click(state: &mut DesktopState, x: usize, y: usize) -> bool {
    let mut home = Ui::new();
    build_home(&mut home);
    if home.hit(x, y).is_none() {
        return false;
    }
    if let Action::Navigate(view) = home.action_at(x, y) {
        wm::activate(state, view);
    }
    true
}

/// 下拉菜单与右键菜单的点击（最上层）。
pub fn handle_overlay_click(state: &mut DesktopState, x: usize, y: usize) -> bool {
    if state.menu_open != 255 {
        let index = state.menu_open as usize;
        if let Some(menu) = MENUS.get(index) {
            for (item, (_, action)) in menu.items.iter().enumerate() {
                if menu_item_rect(index, item).contains(x, y) {
                    let action = *action;
                    state.menu_open = 255;
                    apply_menu_action(state, action);
                    return true;
                }
            }
        }
        state.menu_open = 255;
        return true;
    }
    if state.ctx_open {
        let panel = context_panel(state);
        for (index, (_, action)) in CONTEXT_ITEMS.iter().enumerate() {
            let rect = Rect::new(panel.x + 8, panel.y + 8 + index * 34, panel.width - 16, 30);
            if rect.contains(x, y) {
                let action = *action;
                state.ctx_open = false;
                apply_menu_action(state, action);
                return true;
            }
        }
        state.ctx_open = false;
        return true;
    }
    false
}

fn apply_menu_action(state: &mut DesktopState, action: Action) {
    match action {
        Action::SetWallpaper(wallpaper) => {
            match crate::apply_wallpaper(state, wallpaper) {
                Ok(()) => crate::set_wall_status(state, b"Wallpaper applied"),
                Err(error) => crate::set_wall_status(state, error.as_bytes()),
            }
        }
        Action::ToggleDarkTheme => state.dark_theme = !state.dark_theme,
        Action::ToggleReduceMotion => state.reduce_motion = !state.reduce_motion,
        Action::ToggleDisplayFill => state.display_fill = !state.display_fill,
        Action::Navigate(view) => wm::activate(state, view),
        Action::LauncherItem(_) => {
            state.launcher_open = true;
            state.launcher_selected = 0;
        }
        Action::LauncherSearch => {
            launcher_clear_query(state);
            state.launcher_open = true;
        }
        _ => {}
    }
}

/// 菜单 + 右键菜单的绘制。
fn draw_menu_layer(canvas: &mut Canvas<'_>, state: &DesktopState) {
    let theme = tokens::of(state);
    if state.menu_open != 255 {
        let index = state.menu_open as usize;
        if let Some(menu) = MENUS.get(index) {
            let panel = menu_panel(index);
            canvas.design_rect(
                panel.x + 2,
                panel.y + 8,
                panel.width,
                panel.height,
                tokens::radius::MD,
                theme.shadow,
                46,
            );
            canvas.design_rect(
                panel.x,
                panel.y,
                panel.width,
                panel.height,
                tokens::radius::MD,
                theme.chrome,
                250,
            );
            canvas.design_rect(
                panel.x + 1,
                panel.y + 1,
                panel.width.saturating_sub(2),
                1,
                0,
                theme.border,
                120,
            );
            for (item, (label, _)) in menu.items.iter().enumerate() {
                let rect = menu_item_rect(index, item);
                let hovered = pointer().is_some_and(|(x, y)| rect.contains(x, y));
                if hovered {
                    canvas.design_rect(
                        rect.x,
                        rect.y,
                        rect.width,
                        rect.height,
                        tokens::radius::SM,
                        theme.accent_soft,
                        255,
                    );
                }
                canvas.design_text(rect.x + 10, rect.y + 6, label, theme.text);
            }
        }
    }
    if state.ctx_open {
        let panel = context_panel(state);
        canvas.design_rect(
            panel.x + 2,
            panel.y + 8,
            panel.width,
            panel.height,
            tokens::radius::MD,
            theme.shadow,
            46,
        );
        canvas.design_rect(
            panel.x,
            panel.y,
            panel.width,
            panel.height,
            tokens::radius::MD,
            theme.chrome,
            250,
        );
        for (index, (label, _)) in CONTEXT_ITEMS.iter().enumerate() {
            let rect = Rect::new(panel.x + 8, panel.y + 8 + index * 34, panel.width - 16, 30);
            let hovered = pointer().is_some_and(|(x, y)| rect.contains(x, y));
            if hovered {
                canvas.design_rect(
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    tokens::radius::SM,
                    theme.accent_soft,
                    255,
                );
            }
            canvas.design_text(rect.x + 12, rect.y + 6, label, theme.text);
        }
    }
}

/// 应用内容绘制（窗口层调用，坐标为应用自身设计坐标）。
pub fn draw_app_content(canvas: &mut Canvas<'_>, state: &DesktopState, view: DesktopView) {
    match view {
        DesktopView::Settings => draw_settings_page(canvas, state),
        DesktopView::Files => draw_files_page(canvas, state),
        DesktopView::Notes => draw_notes(canvas, state),
        DesktopView::Browser => draw_browser_page(canvas, state),
        DesktopView::Writer => draw_writer(canvas, state),
        DesktopView::Calculator => draw_calculator(canvas, state),
        DesktopView::Calendar => draw_calendar(canvas, state),
        DesktopView::Terminal => draw_terminal(canvas, state),
        DesktopView::Tasks => draw_tasks(canvas, state),
        DesktopView::QuickSettings => draw_quick_settings(canvas, state),
        _ => {}
    }
}

/// 应用内部控件的悬停/标签层（坐标同上）。
pub fn draw_app_overlay(
    canvas: &mut Canvas<'_>,
    state: &DesktopState,
    view: DesktopView,
    focused: bool,
) {
    if !focused {
        return;
    }
    let mut ui = Ui::new();
    build_app(state, view, &mut ui);
    ui.paint(canvas, pointer());
}

pub fn handle_login_key(state: &mut DesktopState, _byte: u8) {
    state.view = DesktopView::Home;
    state.login_length = 0;
}

// ---------------------------------------------------------------------------
// 应用图标：圆角方形底色 + 单色矢量字形。
//
// 统一用同一套几何：底色块边长 size、圆角 26%、字形占 48%。
// 因为设计空间是等比映射，16:9 或 4:3 屏幕上图标都是正方形、不会拉扁。
// ---------------------------------------------------------------------------

/// 每个应用的个性底色。
pub fn app_tint(view: DesktopView) -> [u8; 3] {
    match view {
        DesktopView::Home => [92, 150, 240],
        DesktopView::Terminal => [46, 52, 66],
        DesktopView::Files => [58, 132, 245],
        DesktopView::Notes => [246, 200, 84],
        DesktopView::Browser => [58, 186, 196],
        DesktopView::Writer => [128, 112, 236],
        DesktopView::Calculator => [244, 152, 76],
        DesktopView::Calendar => [238, 96, 96],
        DesktopView::Settings => [132, 142, 158],
        DesktopView::Utilities => [104, 116, 140],
        DesktopView::QuickSettings | DesktopView::Login | DesktopView::Tasks => [110, 122, 140],
    }
}

fn glyph_ink(view: DesktopView) -> [u8; 3] {
    match view {
        DesktopView::Notes => [96, 68, 10],
        _ => [255, 255, 255],
    }
}

fn glyph_line(
    canvas: &mut Canvas<'_>,
    x0: isize,
    y0: isize,
    x1: isize,
    y1: isize,
    thickness: usize,
    color: [u8; 3],
) {
    canvas.design_line(
        x0.max(0) as usize,
        y0.max(0) as usize,
        x1.max(0) as usize,
        y1.max(0) as usize,
        color,
        thickness,
    );
}

fn glyph_rect(
    canvas: &mut Canvas<'_>,
    cx: isize,
    cy: isize,
    width: isize,
    height: isize,
    radius: isize,
    color: [u8; 3],
    alpha: u8,
) {
    canvas.design_rect(
        (cx - width / 2).max(0) as usize,
        (cy - height / 2).max(0) as usize,
        width.max(1) as usize,
        height.max(1) as usize,
        radius.max(0) as usize,
        color,
        alpha,
    );
}

/// 圆环：外圆填色，内圆用底色挖空。
fn glyph_ring(
    canvas: &mut Canvas<'_>,
    cx: isize,
    cy: isize,
    radius: isize,
    thickness: isize,
    color: [u8; 3],
    hole: [u8; 3],
) {
    canvas.design_circle(cx.max(0) as usize, cy.max(0) as usize, radius.max(1) as usize, color, 255);
    if radius - thickness > 0 {
        canvas.design_circle(
            cx.max(0) as usize,
            cy.max(0) as usize,
            (radius - thickness) as usize,
            hole,
            255,
        );
    }
}

/// 图标底色块。
pub fn draw_app_tile(
    canvas: &mut Canvas<'_>,
    cx: usize,
    cy: usize,
    size: usize,
    view: DesktopView,
    dim: bool,
) {
    // M3E 大圆角：底块圆角取边长的 30%，方中带圆更耐看。
    let radius = size * 30 / 100;
    let left = cx.saturating_sub(size / 2);
    let top = cy.saturating_sub(size / 2);
    canvas.design_rect(left, top + 2, size, size, radius, [6, 12, 30], 54);
    canvas.design_rect(left, top, size, size, radius, app_tint(view), if dim { 205 } else { 255 });
    // 顶部高光压淡，避免小尺寸下把字形糊掉。
    canvas.design_rect(
        left + size / 10,
        top + size / 10,
        size - size / 5,
        size / 4,
        radius / 2,
        [255, 255, 255],
        22,
    );
    draw_app_glyph(canvas, cx, cy, size, view);
}

/// 图标字形（白色，个别浅色底用深色）。
pub fn draw_app_glyph(canvas: &mut Canvas<'_>, cx: usize, cy: usize, size: usize, view: DesktopView) {
    let ink = glyph_ink(view);
    let tint = app_tint(view);
    let cxi = cx as isize;
    let cyi = cy as isize;
    // 字形占底块 66%，笔画随尺寸缩放但不少于 2 px：Dock 那种 44 px 的尺寸下也认得出。
    let u = (size as isize * 36) / 100;
    let t = (size as isize / 7).max(2) as usize;
    let thin = (t * 3 / 4).max(2);
    match view {
        DesktopView::Home => {
            // 实心房子：两条斜屋顶 + 屋身，屋顶要压在屋身上。
            glyph_line(canvas, cxi - u, cyi - u / 6, cxi, cyi - u, t, ink);
            glyph_line(canvas, cxi, cyi - u, cxi + u, cyi - u / 6, t, ink);
            glyph_rect(canvas, cxi, cyi + u / 3, u * 8 / 5, u * 4 / 3, 4, ink, 250);
            // 门
            glyph_rect(canvas, cxi, cyi + u * 5 / 8, u / 2, u * 2 / 3, 2, tint, 255);
        }
        DesktopView::Tasks => {},
        DesktopView::Files => {
            // 文件夹：后片标签 + 前片主体，中间留一道底色缝，小尺寸下不糊成方块。
            glyph_rect(canvas, cxi - u / 3, cyi - u * 3 / 4, u, u / 2, 3, ink, 250);
            glyph_rect(canvas, cxi, cyi + u / 4, u * 2, u * 3 / 2, 5, ink, 250);
            glyph_line(
                canvas,
                cxi - u * 7 / 8,
                cyi - u / 8,
                cxi + u * 7 / 8,
                cyi - u / 8,
                2,
                tint,
            );
        }
        DesktopView::Notes => {
            // 便笺：白纸 + 三条墨线。
            glyph_rect(canvas, cxi, cyi, u * 8 / 5, u * 2, 5, [255, 255, 255], 252);
            for step in 0..3 {
                let y = cyi - u / 3 + step as isize * (u * 3 / 5);
                glyph_line(canvas, cxi - u * 2 / 5, y, cxi + u * 2 / 5, y, thin, tint);
            }
        }
        DesktopView::Browser => {
            // 地球：圆环 + 赤道 + 一条经线。
            glyph_ring(canvas, cxi, cyi, u, (size as isize / 7).max(2), ink, tint);
            glyph_line(canvas, cxi - u + 2, cyi, cxi + u - 2, cyi, thin, ink);
            glyph_line(canvas, cxi, cyi - u + 2, cxi, cyi + u - 2, thin, ink);
        }
        DesktopView::Writer => {
            // 文稿：一页纸 + 三条线 + 斜插的笔。
            glyph_rect(canvas, cxi - u / 4, cyi, u * 3 / 2, u * 2, 5, ink, 250);
            for step in 0..3 {
                let y = cyi - u / 3 + step as isize * (u / 2);
                glyph_line(canvas, cxi - u * 3 / 5, y, cxi + u / 4, y, 2, tint);
            }
            glyph_line(canvas, cxi + u / 4, cyi + u * 3 / 4, cxi + u, cyi - u * 2 / 5, t, ink);
        }
        DesktopView::Calculator => {
            // 计算器：机身 + 显示屏 + 六个按键。
            glyph_rect(canvas, cxi, cyi, u * 8 / 5, u * 2, 6, ink, 250);
            glyph_rect(canvas, cxi, cyi - u * 3 / 5, u * 6 / 5, u * 2 / 5, 3, tint, 255);
            let key = (size / 10).max(2) as isize;
            for row in 0..2 {
                for column in 0..3 {
                    glyph_rect(
                        canvas,
                        cxi - u / 2 + column as isize * (u / 2),
                        cyi + u / 5 + row as isize * (u * 2 / 5),
                        key,
                        key,
                        1,
                        tint,
                        255,
                    );
                }
            }
        }
        DesktopView::Calendar => {
            // 日历：机身 + 彩色顶栏 + 两个挂环 + 三个日期点。
            glyph_rect(canvas, cxi, cyi + u / 6, u * 8 / 5, u * 3 / 2, 6, ink, 250);
            glyph_rect(canvas, cxi, cyi - u * 9 / 16, u * 8 / 5, u / 3, 5, tint, 255);
            for step in 0..2 {
                let x = cxi - u / 2 + step as isize * u;
                glyph_line(canvas, x, cyi - u * 7 / 8, x, cyi - u * 5 / 8, thin, ink);
            }
            for step in 0..3 {
                glyph_rect(
                    canvas,
                    cxi - u / 2 + step as isize * (u / 2),
                    cyi + u / 4,
                    (size / 14).max(2) as isize,
                    (size / 14).max(2) as isize,
                    1,
                    tint,
                    255,
                );
            }
        }
        DesktopView::Terminal => {
            // 终端：> 提示符 + 光标短横。
            glyph_line(canvas, cxi - u * 3 / 4, cyi - u / 2, cxi + u / 8, cyi, t, ink);
            glyph_line(canvas, cxi + u / 8, cyi, cxi - u * 3 / 4, cyi + u / 2, t, ink);
            glyph_line(canvas, cxi + u / 4, cyi + u / 2, cxi + u * 3 / 4, cyi + u / 2, t, ink);
        }
        DesktopView::Settings => {
            // 齿轮：圆环 + 八个等距齿，齿根压进环里。
            glyph_ring(canvas, cxi, cyi, u, (size as isize / 7).max(2), ink, tint);
            let dirs: [(isize, isize); 8] = [
                (0, -1),
                (1, -1),
                (1, 0),
                (1, 1),
                (0, 1),
                (-1, 1),
                (-1, 0),
                (-1, -1),
            ];
            for (dx, dy) in dirs {
                let reach = if dx != 0 && dy != 0 { u * 7 / 10 } else { u };
                let outer = reach * 5 / 4;
                glyph_line(
                    canvas,
                    cxi + dx * reach,
                    cyi + dy * reach,
                    cxi + dx * outer,
                    cyi + dy * outer,
                    t,
                    ink,
                );
            }
        }
        DesktopView::Utilities => {
            // 工具：四宫格，格子更大、间隙更清楚。
            for row in 0..2 {
                for column in 0..2 {
                    glyph_rect(
                        canvas,
                        cxi - u / 2 + column as isize * u,
                        cyi - u / 2 + row as isize * u,
                        (u * 4 / 5) as isize,
                        (u * 4 / 5) as isize,
                        3,
                        ink,
                        250,
                    );
                }
            }
        }
        DesktopView::QuickSettings | DesktopView::Login => {}
    }
}

// ── 任务管理器 ──────────────────────────────────────────────────────────────
const TASK_ROW_TOP: usize = 160;
const TASK_ROW_PITCH: usize = 28;
const TASK_ROWS_MAX: usize = 16;

/// 内核任务表 + 最近一次用户态会话的行，供任务管理器绘制与结束进程使用。
fn task_rows() -> alloc::vec::Vec<(u64, alloc::string::String, alloc::string::String)> {
    let mut rows = alloc::vec::Vec::new();
    for (id, name, state, nice, runtime_ns) in crate::threads::snapshot() {
        rows.push((
            id,
            alloc::format!("{}  {}", name, state),
            alloc::format!("nice {}  {} ms", nice, runtime_ns / 1_000_000),
        ));
    }
    if let Some((procs, _ticks, _switches, _wall)) = crate::proc::last_report() {
        for row in procs {
            let state = match row.exit_code {
                Some(code) => alloc::format!("exit {}", code),
                None => alloc::string::String::from("running"),
            };
            rows.push((
                row.pid,
                alloc::format!("{}（用户态） {}", row.name, state),
                alloc::format!("ticks {}", row.ticks),
            ));
        }
    }
    rows
}

fn draw_tasks(canvas: &mut Canvas<'_>, state: &DesktopState) {
    canvas.design_rect(180, 72, 1080, 620, 24, [10, 16, 30], 255);
    traffic_lights(canvas, 200, 92);
    canvas.design_text(260, 88, "任务管理器", WHITE);
    canvas.design_text(210, 132, "PID", DIM);
    canvas.design_text(300, 132, "名称 / 状态", DIM);
    canvas.design_text(780, 132, "调度信息", DIM);
    canvas.design_rect(200, 148, 1040, 1, 0, [70, 86, 112], 160);
    let rows = task_rows();
    if rows.is_empty() {
        canvas.design_text(210, TASK_ROW_TOP, "内核还没有登记任何任务", DIM);
    }
    for (index, (id, label, detail)) in rows.iter().take(TASK_ROWS_MAX).enumerate() {
        let top = TASK_ROW_TOP + index * TASK_ROW_PITCH;
        if state.task_selected == index {
            canvas.design_rect(196, top.saturating_sub(4), 1048, 26, 8, [255, 255, 255], 26);
        }
        canvas.design_text(210, top, &alloc::format!("{}", id), [150, 208, 255]);
        canvas.design_text(300, top, label, [226, 230, 238]);
        canvas.design_text(780, top, detail, DIM);
    }
    canvas.design_rect(200, 632, 180, 40, 12, [255, 255, 255], 30);
    canvas.design_text(232, 644, "结束选中进程", WHITE);
    canvas.design_text(404, 646, "先点一行选中，再点按钮结束", DIM);
}

pub fn tasks_click(state: &mut DesktopState, x: usize, y: usize) {
    if x >= 200 && x < 380 && y >= 632 && y < 672 {
        tasks_kill(state);
        return;
    }
    if y < TASK_ROW_TOP {
        return;
    }
    let index = (y - TASK_ROW_TOP) / TASK_ROW_PITCH;
    if index < task_rows().len() {
        state.task_selected = index;
    }
}

/// 只结束内核任务；用户态会话行只展示，不参与结束。
fn tasks_kill(state: &mut DesktopState) {
    let kernel = crate::threads::snapshot();
    if state.task_selected < kernel.len() {
        let id = kernel[state.task_selected].0;
        let _ = crate::threads::terminate(id);
    }
    state.task_selected = usize::MAX;
}
