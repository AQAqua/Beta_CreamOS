
//! style.rs — 运行期视觉参数。
//!
//! 桌面外壳的「外观」「桌面」「控件」三个设置页都写这里，绘制时每个图层/控件
//! 都从这里取参数，所以改动会立刻反映到下一帧，而不是只改一个展示数字。

use core::sync::atomic::{AtomicUsize, Ordering};
use super::*;
use crate::sync::Mutex;

/// 五类基础控件。参数可以在运行期逐个类型调整。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WidgetKind {
    Panel = 0,
    Button = 1,
    Label = 2,
    List = 3,
    Slider = 4,
}

pub const WIDGET_KIND_COUNT: usize = 5;

impl WidgetKind {
    pub const ALL: [WidgetKind; WIDGET_KIND_COUNT] = [
        WidgetKind::Panel,
        WidgetKind::Button,
        WidgetKind::Label,
        WidgetKind::List,
        WidgetKind::Slider,
    ];

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            WidgetKind::Panel => "面板",
            WidgetKind::Button => "按钮",
            WidgetKind::Label => "标签",
            WidgetKind::List => "列表",
            WidgetKind::Slider => "滑块",
        }
    }
}

/// 单个控件类型的视觉参数。
#[derive(Clone, Copy)]
pub struct WidgetSkin {
    /// 控件自身圆角偏移（设计像素），叠加在调用方传入的基础圆角与全局偏移上。
    pub radius: u16,
    /// 填充不透明度 0..=255。
    pub alpha: u8,
    /// 内边距（设计像素）。
    pub padding: u16,
    /// 文字缩放百分比 70..=180。
    pub text_scale: u8,
    /// 悬停提亮幅度 0..=64。
    pub hover: u8,
    /// 描边强度 0..=255。
    pub border: u8,
}

impl WidgetSkin {
    pub const fn new(radius: u16, alpha: u8, padding: u16, text_scale: u8, hover: u8, border: u8) -> Self {
        Self {
            radius,
            alpha,
            padding,
            text_scale,
            hover,
            border,
        }
    }
}

const PANEL_SKIN: usize = 0;
const BUTTON_SKIN: usize = 1;
const LABEL_SKIN: usize = 2;
const LIST_SKIN: usize = 3;
const SLIDER_SKIN: usize = 4;

/// 全局视觉参数。
#[derive(Clone, Copy)]
pub struct Visuals {
    /// 面板不透明度百分比 20..=100。
    pub opacity: u8,
    /// 背景高斯模糊半径 0..=32。
    pub blur: u8,
    /// 投影强度 0..=100。
    pub shadow: u8,
    /// 全局圆角偏移 -12..=+24（叠加到每个控件自身圆角上）。
    pub radius_offset: i16,
    /// 液态玻璃高光强度 0..=100。
    pub glass: u8,
    /// 系统字号百分比 80..=160。
    pub font_scale: u8,
    /// Dock 不透明度 30..=100。
    pub dock_alpha: u8,
    /// 桌面图标缩放百分比 80..=140。
    pub icon_scale: u8,
    /// 每类控件的参数。
    pub skins: [WidgetSkin; WIDGET_KIND_COUNT],
}

impl Visuals {
    /// 出厂外观：控件一律是大圆角（Material 3 Expressive）。
    ///
    /// skins 里的 radius 是「相对 12 的偏移」，12 = 中性、24 = +12；
    /// 这里给面板 +10、按钮 +6、标签 0、列表 +4、滑块 0，再叠加
    /// radius_offset = 16 的全局偏移，普通卡片最终落在 34..42 设计像素。
    /// 用户仍然可以在「外观 → 控件」里逐类调大到 48，或调回直角。
    pub const fn defaults() -> Self {
        Self {
            opacity: 100,
            blur: 8,
            shadow: 45,
            radius_offset: 24,
            glass: 45,
            font_scale: 100,
            dock_alpha: 100,
            icon_scale: 100,
            skins: [
                WidgetSkin::new(22, 220, 14, 100, 18, 14),
                WidgetSkin::new(18, 255, 12, 100, 26, 0),
                WidgetSkin::new(12, 255, 0, 100, 0, 0),
                WidgetSkin::new(16, 160, 12, 100, 20, 0),
                WidgetSkin::new(12, 255, 6, 100, 20, 0),
            ],
        }
    }
}

/// 渲染缩放（千分比）：800≈720p、1000≈900p、1200≈1080p。舞台等比缩放，不拉伸控件。
static UI_SCALE_PERMILLE: AtomicUsize = AtomicUsize::new(1000);

pub fn ui_scale() -> usize {
    UI_SCALE_PERMILLE.load(Ordering::Relaxed).clamp(500, 2000)
}

pub fn set_ui_scale(permille: usize) {
    UI_SCALE_PERMILLE.store(permille.clamp(500, 2000), Ordering::Relaxed);
}

pub fn ui_scale_label() -> &'static str {
    match ui_scale() {
        0..=899 => "720p",
        900..=1099 => "900p",
        1100..=1299 => "1080p",
        _ => "1440p",
    }
}
static STATE: Mutex<Visuals> = Mutex::new(Visuals::defaults());

/// 取一份参数快照（Copy，绘制期间不会与写入竞争）。
pub fn visuals() -> Visuals {
    *STATE.lock()
}

pub fn update<F: FnOnce(&mut Visuals)>(edit: F) {
    let mut guard = STATE.lock();
    edit(&mut guard);
}

/// 读取全局参数当前值。
pub fn value(param: Param) -> i32 {
    let visuals = visuals();
    param.get(&visuals, WidgetKind::Panel)
}

/// 读取某一类控件的参数当前值。
pub fn skin_value(kind: WidgetKind, param: Param) -> i32 {
    let visuals = visuals();
    param.get(&visuals, kind)
}

pub fn skin(kind: WidgetKind) -> WidgetSkin {
    STATE.lock().skins[kind.index()]
}

/// 全局不透明度 + 控件自身不透明度共同作用后的最终 alpha。
pub fn modulate_alpha(alpha: u8, kind: WidgetKind) -> u8 {
    let visuals = visuals();
    let skin = visuals.skins[kind.index()];
    let scaled = alpha as u32 * visuals.opacity as u32 / 100;
    let scaled = scaled * skin.alpha as u32 / 255;
    scaled.min(255) as u8
}

/// 控件最终圆角：自身圆角叠加全局偏移，并夹在合理范围内。
pub fn effective_radius(base: usize, kind: WidgetKind) -> usize {
    // 基础圆角 0 表示「这是一条直线或整屏底色」（1 像素分隔线、遮罩、
    // 壁纸底色、文字光标）。这类图元不参与圆角体系，否则大圆角会把整屏
    // 遮罩削出四个未变暗的角，或者把分隔线画成虚线。
    if base == 0 {
        return 0;
    }
    let visuals = visuals();
    let own = visuals.skins[kind.index()].radius as i32 - 12;
    let value = base as i32 + own + visuals.radius_offset as i32;
    value.clamp(0, 64) as usize
}

/// 控件文字缩放百分比。
pub fn text_scale(kind: WidgetKind) -> u8 {
    let visuals = visuals();
    let base = visuals.skins[kind.index()].text_scale as u32;
    (base * visuals.font_scale as u32 / 100).clamp(60, 200) as u8
}

/// 悬停提亮幅度。
pub fn hover_gain(kind: WidgetKind) -> u8 {
    visuals().skins[kind.index()].hover
}

/// 描边强度。
pub fn border_strength(kind: WidgetKind) -> u8 {
    let visuals = visuals();
    let own = visuals.skins[kind.index()].border as u32;
    let glass = visuals.glass as u32;
    (own * 2 / 3 + glass / 2).min(255) as u8
}

/// 滑块轨道的厚度（设计像素）：滑块类的 `padding` 就是轨道粗细。
pub fn slider_track(kind: WidgetKind) -> usize {
    let padding = visuals().skins[kind.index()].padding as usize;
    padding.clamp(4, 24)
}

/// 控件内边距（设计像素）。
pub fn padding(kind: WidgetKind) -> usize {
    visuals().skins[kind.index()].padding as usize
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Param {
    Opacity,
    Blur,
    Shadow,
    Radius,
    Glass,
    FontScale,
    DockAlpha,
    IconScale,
    SkinRadius,
    SkinAlpha,
    SkinPadding,
    SkinText,
    SkinHover,
    SkinBorder,
}

impl Param {
    pub const GLOBAL: [Param; 8] = [
        Param::Opacity,
        Param::Blur,
        Param::Shadow,
        Param::Radius,
        Param::Glass,
        Param::FontScale,
        Param::DockAlpha,
        Param::IconScale,
    ];

    pub const SKIN: [Param; 6] = [
        Param::SkinRadius,
        Param::SkinAlpha,
        Param::SkinPadding,
        Param::SkinText,
        Param::SkinHover,
        Param::SkinBorder,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Param::Opacity => "不透明度",
            Param::Blur => "模糊",
            Param::Shadow => "阴影",
            Param::Radius => "圆角",
            Param::Glass => "液态玻璃",
            Param::FontScale => "字号",
            Param::DockAlpha => "Dock 不透明度",
            Param::IconScale => "图标大小",
            Param::SkinRadius => "圆角",
            Param::SkinAlpha => "不透明度",
            Param::SkinPadding => "内边距",
            Param::SkinText => "文字缩放",
            Param::SkinHover => "悬停提亮",
            Param::SkinBorder => "描边",
        }
    }

    /// 参数取值区间（含端点）与当前值。
    pub fn range(self) -> (i32, i32) {
        match self {
            Param::Opacity => (20, 100),
            Param::Blur => (0, 32),
            Param::Shadow => (0, 100),
            Param::Radius => (0, 36),
            Param::Glass => (0, 100),
            Param::FontScale => (80, 160),
            Param::DockAlpha => (30, 100),
            Param::IconScale => (80, 140),
            Param::SkinRadius => (-12, 24),
            Param::SkinAlpha => (40, 255),
            Param::SkinPadding => (0, 32),
            Param::SkinText => (70, 180),
            Param::SkinHover => (0, 64),
            Param::SkinBorder => (0, 255),
        }
    }

    pub fn get(self, visuals: &Visuals, kind: WidgetKind) -> i32 {
        let skin = visuals.skins[kind.index()];
        match self {
            Param::Opacity => visuals.opacity as i32,
            Param::Blur => visuals.blur as i32,
            Param::Shadow => visuals.shadow as i32,
            Param::Radius => visuals.radius_offset as i32 + 12,
            Param::Glass => visuals.glass as i32,
            Param::FontScale => visuals.font_scale as i32,
            Param::DockAlpha => visuals.dock_alpha as i32,
            Param::IconScale => visuals.icon_scale as i32,
            Param::SkinRadius => skin.radius as i32 - 12,
            Param::SkinAlpha => skin.alpha as i32,
            Param::SkinPadding => skin.padding as i32,
            Param::SkinText => skin.text_scale as i32,
            Param::SkinHover => skin.hover as i32,
            Param::SkinBorder => skin.border as i32,
        }
    }

    pub fn set(self, visuals: &mut Visuals, kind: WidgetKind, value: i32) {
        let (low, high) = self.range();
        let value = value.clamp(low, high);
        let skin = &mut visuals.skins[kind.index()];
        match self {
            Param::Opacity => visuals.opacity = value as u8,
            Param::Blur => visuals.blur = value as u8,
            Param::Shadow => visuals.shadow = value as u8,
            Param::Radius => visuals.radius_offset = (value - 12) as i16,
            Param::Glass => visuals.glass = value as u8,
            Param::FontScale => visuals.font_scale = value as u8,
            Param::DockAlpha => visuals.dock_alpha = value as u8,
            Param::IconScale => visuals.icon_scale = value as u8,
            Param::SkinRadius => skin.radius = (value + 12) as u16,
            Param::SkinAlpha => skin.alpha = value as u8,
            Param::SkinPadding => skin.padding = value as u16,
            Param::SkinText => skin.text_scale = value as u8,
            Param::SkinHover => skin.hover = value as u8,
            Param::SkinBorder => skin.border = value as u8,
        }
    }
}

/// 把参数设成 0..=100 的百分比位置（滑块拖动时用）。
pub fn set_percent(param: Param, kind: WidgetKind, percent: u8) {
    let (low, high) = param.range();
    let span = (high - low) as i32;
    let percent = percent.min(100) as i32;
    let value = low + span * percent / 100;
    update(|visuals| param.set(visuals, kind, value));
}

pub fn reset() {
    update(|visuals| *visuals = Visuals::defaults());
}

/// 串口/设置页共用的文字摘要。
pub fn describe() -> alloc::string::String {
    let visuals = visuals();
    alloc::format!(
        "opacity {}% blur {} shadow {} radius {} glass {} font {}% dock {}% icons {}%",
        visuals.opacity,
        visuals.blur,
        visuals.shadow,
        visuals.radius_offset,
        visuals.glass,
        visuals.font_scale,
        visuals.dock_alpha,
        visuals.icon_scale
    )
}
