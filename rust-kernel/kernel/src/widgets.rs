//! Declarative widget layer for the CreamOS desktop.
//!
//! Every interactive surface used to spell its geometry twice: once inside the
//! `draw_*` function and again inside `handle_click`. Those copies drifted
//! (a header tab opened Notes instead of its label, the calculator's +/- key did
//! nothing). This module is the single source of truth: a view builds a list of
//! widgets in design coordinates, the renderer paints that list, and the click
//! handler dispatches against the exact same list.
//!
//! Design space is a fixed 1440x900 canvas. `Canvas` already converts design
//! units to physical pixels, so widgets never touch pixel coordinates.

use super::*;

/// Axis-aligned rectangle in design coordinates (1440x900 space).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Rect {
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

    pub fn contains(&self, x: usize, y: usize) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// Shrink the rectangle on every side, saturating at an empty rectangle.
    pub fn deflated(&self, amount: usize) -> Self {
        Self {
            x: self.x.saturating_add(amount),
            y: self.y.saturating_add(amount),
            width: self.width.saturating_sub(amount * 2),
            height: self.height.saturating_sub(amount * 2),
        }
    }
}

/// Semantic identity of a widget. Drawing never needs this; it exists so the
/// click handler can decide what a hit *means* without re-deriving geometry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Navigate(DesktopView),
    ToggleWifi,
    ToggleBluetooth,
    ToggleFocusMode,
    ToggleDarkTheme,
    ToggleReduceMotion,
    /// 切换显示模式：等比留边 / 铺满裁切。
    ToggleDisplayFill,
    SetWallpaper(Wallpaper),
    SetBrightness,
    SetVolume,
    SetSettingsPage(u8),
    /// 调整全局视觉参数（圆角/不透明度/模糊/阴影/液态玻璃/字号/Dock/图标）。
    SetVisual(style::Param),
    /// 调整某一类控件自己的参数。
    SetSkin(style::WidgetKind, style::Param),
    /// 直接指定主题色。
    SetAccent([u8; 3]),
    /// 主题色跟随当前壁纸。
    AccentAuto,
    /// 切换系统字体：255 表示内置图集，其余是 TTF 槽位。
    UseFont(u8),
    /// 打开第 N 个顶栏菜单的下拉面板。
    MenuOpen(u8),
    CalculatorKey(u8),
    CalculatorBackspace,
    CalculatorClear,
    CalculatorSign,
    CalculatorPercent,
    LauncherItem(usize),
    /// 打开启动台并把焦点放到搜索框（任务栏「搜索」）。
    LauncherSearch,
    CloseLauncher,
    NewFile,
    OpenFile,
    DeleteFile,
    RefreshFiles,
    SelectFile(usize),
    /// 点开一个子目录（Files 应用）。
    EnterDir(usize),
    /// 返回上一级目录。
    GoUp,
    StartNoteEditing,
    SaveDocument,
    StartDocumentEditing,
    StartBrowserEditing,
    BrowserGo,
    DismissQuickSettings,
    SelectCalendarDay(usize),
    PowerOff,
    /// 关闭窗口（文件管理器左上角 ×）。
    FileClose,
    /// 侧栏导航项。
    FileNav(u8),
    /// 侧栏「位置」项。
    FilePlace(u8),
    FileBack,
    FileForward,
    /// 面包屑第 N 段。
    FileCrumb(u8),
    FileSearch,
    FileNewFolder,
    FileViewMode(u8),
    FileMore,
    FileCard(usize),
    FileRow(usize),
    Noop,
}

/// What a widget looks like. Purely presentational: the renderer only reads
/// this, so adding a visual style never changes hit testing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Rounded filled rectangle, optionally translucent over the wallpaper.
    Panel { radius: usize, alpha: u8 },
    /// Rounded filled rectangle whose label is painted by `Ui::paint`.
    Button {
        radius: usize,
        fill: [u8; 3],
        alpha: u8,
        text: [u8; 3],
    },
    /// Bare hit area: no pixels are drawn, only hover state is tracked.
    Transparent,
}

/// One interactive element: geometry, meaning, and appearance together.
#[derive(Clone, Copy)]
pub struct Widget {
    pub rect: Rect,
    pub action: Action,
    pub look: Look,
    /// Draw a subtle highlight while the pointer is over the widget.
    pub hoverable: bool,
    /// Draw an accent ring while the widget represents the active selection.
    pub active: bool,
}

impl Widget {
    pub const fn new(rect: Rect, action: Action, look: Look) -> Self {
        Self {
            rect,
            action,
            look,
            hoverable: true,
            active: false,
        }
    }

    pub const fn transparent(rect: Rect, action: Action) -> Self {
        Self {
            rect,
            action,
            look: Look::Transparent,
            hoverable: true,
            active: false,
        }
    }

    pub const fn with_active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub const fn without_hover(mut self) -> Self {
        self.hoverable = false;
        self
    }

}

/// A resolved widget list for the current view plus the labels painted on top.
///
/// Buttons carry their own label so the visual and the hit target can never
/// disagree about what a region means.
pub struct Ui {
    pub widgets: Vec<Widget>,
    /// (widget index, rect, label, colour) drawn after the widget surfaces.
    pub labels: Vec<(usize, Rect, alloc::borrow::Cow<'static, str>, [u8; 3])>,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Ui {
    pub fn new() -> Self {
        Self {
            widgets: Vec::new(),
            labels: Vec::new(),
        }
    }

    pub fn push(&mut self, widget: Widget) -> usize {
        self.widgets.push(widget);
        self.widgets.len() - 1
    }

    /// Add a labeled button and return its index.
    pub fn button(
        &mut self,
        rect: Rect,
        action: Action,
        radius: usize,
        fill: [u8; 3],
        alpha: u8,
        label: impl Into<alloc::borrow::Cow<'static, str>>,
        text_color: [u8; 3],
    ) -> usize {
        let index = self.push(Widget::new(
            rect,
            action,
            Look::Button {
                radius,
                fill,
                alpha,
                text: text_color,
            },
        ));
        self.labels.push((index, rect, label.into(), text_color));
        index
    }

    /// The topmost widget under a design-space point.
    pub fn hit(&self, x: usize, y: usize) -> Option<&Widget> {
        // Later widgets are drawn on top, so they win the hit test.
        self.widgets
            .iter()
            .rev()
            .find(|widget| widget.rect.contains(x, y))
    }

    pub fn action_at(&self, x: usize, y: usize) -> Action {
        self.hit(x, y)
            .map_or(Action::Noop, |widget| widget.action)
    }

    pub fn is_hovering(&self, widget_index: usize, pointer: Option<(usize, usize)>) -> bool {
        let Some((x, y)) = pointer else {
            return false;
        };
        self.widgets
            .get(widget_index)
            .is_some_and(|widget| widget.hoverable && widget.rect.contains(x, y))
    }

    pub fn clear(&mut self) {
        self.widgets.clear();
        self.labels.clear();
    }

    /// Paint every widget surface, its label, and the active-selection ring.
    ///
    /// Hover is fed from `pointer` (design-space), leaving hit testing and
    /// rendering independent of each other.
    pub fn paint(&self, canvas: &mut Canvas<'_>, pointer: Option<(usize, usize)>) {
        for (index, widget) in self.widgets.iter().enumerate() {
            let hovered = self.is_hovering(index, pointer);
            match widget.look {
                Look::Transparent => {}
                Look::Panel { radius, alpha } => {
                    // 面板皮肤：圆角、不透明度、悬停提亮都在运行期可改。
                    let kind = style::WidgetKind::Panel;
                    let skin = style::skin(kind);
                    let boost = if hovered { skin.hover } else { 0 };
                    let fill = lighten_by([44, 56, 74], boost);
                    canvas.design_rect(
                        widget.rect.x,
                        widget.rect.y,
                        widget.rect.width,
                        widget.rect.height,
                        style::effective_radius(radius, kind),
                        fill,
                        style::modulate_alpha(alpha, kind),
                    );
                }
                Look::Button {
                    radius,
                    fill,
                    alpha,
                    text,
                } => {
                    let kind = style::WidgetKind::Button;
                    let skin = style::skin(kind);
                    let boost = if hovered { skin.hover } else { 0 };
                    canvas.design_rect(
                        widget.rect.x,
                        widget.rect.y,
                        widget.rect.width,
                        widget.rect.height,
                        style::effective_radius(radius, kind),
                        lighten_by(fill, boost),
                        style::modulate_alpha(alpha, kind),
                    );
                    let _ = text;
                }
            }
            // Selection is painted by the view's icon or card, not with a
            // translucent rectangle that would obscure its contents.
        }
        for (_, rect, label, color) in &self.labels {
            let width = canvas.text_width(label, 1);
            canvas.design_text(
                rect.x + rect.width.saturating_sub(width) / 2,
                rect.y + rect.height.saturating_sub(20) / 2,
                label,
                *color,
            );
        }
    }
}

/// Nudge a colour toward white, used for hover feedback.
fn lighten(color: [u8; 3]) -> [u8; 3] {
    lighten_by(color, 26)
}

fn lighten_by(color: [u8; 3], amount: u8) -> [u8; 3] {
    [
        color[0].saturating_add(amount),
        color[1].saturating_add(amount),
        color[2].saturating_add(amount),
    ]
}

/// 标签皮肤的文字缩放（百分比）。
pub fn label_scale() -> usize {
    let scale = style::text_scale(style::WidgetKind::Label) as usize;
    if scale >= 70 {
        (100 * 100 / scale).max(1)
    } else {
        1
    }
}
