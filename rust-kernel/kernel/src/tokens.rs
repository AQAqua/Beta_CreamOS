//! tokens.rs — CreamOS 设计令牌（Design Tokens）
//!
//! 全系统视觉语言的唯一来源：间距阶梯、字号阶梯、圆角阶梯、层级（阴影/模糊）、
//! 以及明暗两套语义色板。所有界面（顶栏、Dock、窗口、设置、文件管理器…）都从
//! 这里取色与尺寸，不再各写一套配色。

use super::*;

/// 间距阶梯（设计像素，1440x900 设计空间）。
pub mod space {
    pub const XXS: usize = 2;
    pub const XS: usize = 4;
    pub const SM: usize = 8;
    pub const MD: usize = 12;
    pub const LG: usize = 16;
    pub const XL: usize = 24;
    pub const XXL: usize = 32;
    pub const XXXL: usize = 48;
}

/// 胶囊（stadium）组件：圆角恒为高度的一半，内边距与间距由高度按比例推导。
///
/// 全部数值都是设计空间（1440×900）单位，最终由 Canvas 的统一缩放换算成
/// 屏幕像素——所以 16:9 与高分辨率下圆角、内边距和图标一起等比缩放，
/// 不需要、也不允许写死屏幕像素。
pub mod capsule {
    use super::space;

    /// 圆角：胶囊两端是完整半圆。
    pub fn radius(height: usize) -> usize {
        height / 2
    }

    /// 内边距：高度的四分之一，接近设计稿邮箱规则的 0.22~0.25 倍。
    pub fn pad(height: usize) -> usize {
        (height / 4).max(space::SM)
    }

    /// 元素间距：高度的六分之一。
    pub fn gap(height: usize) -> usize {
        (height / 6).max(space::XS)
    }

    /// 胶囊内可安全放内容的横向起点（两端半圆的内收量已计入）。
    pub fn inset(height: usize) -> usize {
        radius(height) / 2
    }
}

/// 圆角阶梯：小组件 / 卡片 / 面板 / 大窗 / 胶囊。
pub mod radius {
    // Material 3 Expressive：圆角整体放大一档，卡片 22、面板 30、大窗 46。
    pub const SM: usize = 20;
    pub const MD: usize = 34;
    pub const LG: usize = 48;
    pub const XL: usize = 64;
    pub const PILL: usize = 999;
}

/// 字号阶梯。三档映射到内置的三套字形图集；Caption 复用正文字形。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TypeRole {
    Caption,
    Body,
    Title,
    Display,
}

impl TypeRole {
    /// 设计像素基准字号（TTF 路径下使用）。
    pub fn pixels(self) -> usize {
        match self {
            TypeRole::Caption => 13,
            TypeRole::Body => 17,
            TypeRole::Title => 24,
            TypeRole::Display => 40,
        }
    }

    /// 行高（设计像素）。
    pub fn line_height(self) -> usize {
        match self {
            TypeRole::Caption => 18,
            TypeRole::Body => 24,
            TypeRole::Title => 32,
            TypeRole::Display => 52,
        }
    }
}

/// 层级阶梯：阴影强度、模糊半径、投影偏移。
#[derive(Clone, Copy)]
pub struct Elevation {
    pub shadow: u8,
    pub blur: usize,
    pub offset: isize,
}

pub const ELEV_1: Elevation = Elevation { shadow: 22, blur: 4, offset: 4 };
pub const ELEV_2: Elevation = Elevation { shadow: 38, blur: 10, offset: 8 };
pub const ELEV_3: Elevation = Elevation { shadow: 52, blur: 18, offset: 12 };
pub const ELEV_4: Elevation = Elevation { shadow: 64, blur: 26, offset: 16 };

/// 一套语义色板。明暗主题只是两组取值，组件只认角色名。
#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub accent: [u8; 3],
    /// 主色的悬停/柔和/加深变体，以及主色上的文字色。
    pub accent_hover: [u8; 3],
    pub accent_soft: [u8; 3],
    pub accent_strong: [u8; 3],
    pub on_accent: [u8; 3],
    /// 窗口底色、面板、卡片、凹陷区。
    pub surface: [u8; 3],
    pub raised: [u8; 3],
    pub sunken: [u8; 3],
    /// 顶栏 / Dock / 标题栏等系统外壳。
    pub chrome: [u8; 3],
    /// 文字三档。
    pub text: [u8; 3],
    pub text_muted: [u8; 3],
    pub text_faint: [u8; 3],
    /// 壁纸上的文字（桌面图标、锁屏）。
    pub on_wallpaper: [u8; 3],
    pub on_wallpaper_muted: [u8; 3],
    /// 描边与焦点。
    pub border: [u8; 3],
    pub focus_ring: [u8; 3],
    pub shadow: [u8; 3],
    pub scrim: [u8; 3],
    /// 状态色。
    pub ok: [u8; 3],
    pub warn: [u8; 3],
    pub danger: [u8; 3],
}

impl Theme {
    pub fn resolve(dark: bool, accent: [u8; 3]) -> Self {
        if dark {
            let surface = [24, 30, 50];
            Self {
                dark,
                accent,
                accent_hover: monet_shift(accent, 0.42, 0.64, 0.0),
                accent_soft: monet_shift(accent, 0.34, 0.40, 0.0),
                accent_strong: monet_shift(accent, 0.50, 0.40, 0.0),
                on_accent: contrast_ink(accent),
                surface,
                raised: [35, 43, 66],
                sunken: [17, 22, 38],
                chrome: [17, 23, 40],
                text: [240, 244, 251],
                text_muted: [176, 186, 208],
                text_faint: [130, 141, 165],
                on_wallpaper: [248, 250, 255],
                on_wallpaper_muted: [206, 215, 235],
                border: [255, 255, 255],
                focus_ring: monet_shift(accent, 0.48, 0.58, 0.03),
                shadow: [2, 4, 12],
                scrim: [6, 10, 22],
                ok: [110, 200, 150],
                warn: [232, 190, 110],
                danger: [232, 120, 112],
            }
        } else {
            let surface = [250, 248, 241];
            Self {
                dark,
                accent,
                accent_hover: monet_shift(accent, 0.44, 0.46, 0.0),
                accent_soft: monet_shift(accent, 0.30, 0.86, 0.0),
                accent_strong: monet_shift(accent, 0.50, 0.36, 0.0),
                on_accent: contrast_ink(accent),
                surface,
                raised: [255, 253, 248],
                sunken: [233, 232, 222],
                chrome: [252, 250, 243],
                text: [45, 52, 44],
                text_muted: [110, 118, 106],
                text_faint: [112, 118, 106],
                on_wallpaper: [246, 247, 251],
                on_wallpaper_muted: [214, 221, 236],
                // 浅色外壳是近白色（surface/chrome ≈ 250），白色描边会完全消失：
                // 窗口轮廓、胶囊顶沿、Dock 分隔线、菜单顶边都靠它。改用与浅色
                // 语义色板协调的中灰，低 alpha 下是柔和细线，高 alpha 下清晰可辨。
                border: [120, 126, 116],
                focus_ring: monet_shift(accent, 0.48, 0.58, 0.03),
                shadow: [26, 30, 40],
                scrim: [10, 14, 24],
                ok: [92, 158, 112],
                warn: [196, 152, 62],
                danger: [190, 96, 88],
            }
        }
    }
}

/// 莫奈风格取色：从壁纸主色提取色相，派生一组柔和、协调的强调色阶。
/// 同一色相家族 + 明度/饱和度分层 + 邻近色点缀，得到印象派式的柔和配色，
/// 换壁纸时整组色板随主色相一起变化。
fn monet_shift(seed: [u8; 3], sat: f32, light: f32, hue_offset: f32) -> [u8; 3] {
    let (h, _, _) = rgb_to_hsl(
        seed[0] as f32 / 255.0,
        seed[1] as f32 / 255.0,
        seed[2] as f32 / 255.0,
    );
    let hue = (h + hue_offset + 1.0) % 1.0;
    hsl_to_rgb(hue, sat, light)
}

/// 按主色亮度选一个可读的前景色。
fn contrast_ink(color: [u8; 3]) -> [u8; 3] {
    let luma = (color[0] as u32 * 299 + color[1] as u32 * 587 + color[2] as u32 * 114) / 1000;
    if luma > 150 {
        [30, 34, 30]
    } else {
        [255, 255, 255]
    }
}

/// 取当前桌面主题的语义色板。
pub fn of(state: &DesktopState) -> Theme {
    Theme::resolve(state.dark_theme, state.accent)
}
