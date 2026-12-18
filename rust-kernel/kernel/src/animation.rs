//! 时间轴动画引擎。
//!
//! 缓动曲线来自 `keyframe` crate（`keyframe::ease` 加 `functions::*`），本模块负责
//! 轨道与多关键帧：一个 Tween 里可以串起多个关键帧，窗口开启动画因此能先轻微
//! 过冲再回落，而不是从 0 直线拉到 1000。进度全部按毫秒推进，由帧调度器传入
//! 实测 delta，掉帧时自动追平。

use keyframe::functions::{EaseInCubic, EaseInOutCubic, EaseOutCubic, EaseOutQuint, Linear};

/// 关键帧数量上限：够表达「起始 → 过冲 → 稳定」这类三段动画。
pub const MAX_KEYFRAMES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    Linear,
    EaseInCubic,
    EaseOutCubic,
    EaseOutQuint,
    EaseInOutCubic,
}

impl Easing {
    /// 把 0..1 的线性进度映射成曲线进度（越界自动收敛到端点）。
    pub fn sample(self, progress: f32) -> f32 {
        let time = if progress.is_nan() {
            0.0
        } else {
            progress.clamp(0.0, 1.0)
        };
        match self {
            Self::Linear => keyframe::ease(Linear, 0.0f32, 1.0f32, time),
            Self::EaseInCubic => keyframe::ease(EaseInCubic, 0.0f32, 1.0f32, time),
            Self::EaseOutCubic => keyframe::ease(EaseOutCubic, 0.0f32, 1.0f32, time),
            Self::EaseOutQuint => keyframe::ease(EaseOutQuint, 0.0f32, 1.0f32, time),
            Self::EaseInOutCubic => keyframe::ease(EaseInOutCubic, 0.0f32, 1.0f32, time),
        }
    }

    /// 千分比采样，供只吃整数的绘制路径使用。
    pub fn permille(self, progress: u32) -> u32 {
        // no_std 下 f32::round 不在 core 里，正数直接加 0.5 再转整数。
        let scaled = self.sample(progress.min(1000) as f32 / 1000.0) * 1000.0;
        (scaled + 0.5) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Keyframe {
    at_ms: u32,
    value: i32,
    easing: Easing,
}

const EMPTY_FRAME: Keyframe = Keyframe {
    at_ms: 0,
    value: 0,
    easing: Easing::Linear,
};

/// 一条动画轨道：按顺序走完自己的关键帧。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tween {
    start: i32,
    frames: [Keyframe; MAX_KEYFRAMES],
    count: usize,
    elapsed_ms: u32,
}

impl Tween {
    /// 单段补间（保留原有语义：from → to，一条曲线）。
    pub const fn new(from: i32, to: i32, duration_ms: u32, easing: Easing) -> Self {
        let mut frames = [EMPTY_FRAME; MAX_KEYFRAMES];
        frames[0] = Keyframe {
            at_ms: duration_ms,
            value: to,
            easing,
        };
        Self {
            start: from,
            frames,
            count: 1,
            elapsed_ms: 0,
        }
    }

    /// 两段关键帧：先过冲约 2.5%，再用更平的曲线回落到目标值。
    pub const fn overshoot(from: i32, to: i32, duration_ms: u32) -> Self {
        let mut frames = [EMPTY_FRAME; MAX_KEYFRAMES];
        let peak = to + (to - from) / 40;
        let rise_ms = duration_ms.saturating_mul(62) / 100;
        frames[0] = Keyframe {
            at_ms: rise_ms,
            value: peak,
            easing: Easing::EaseOutCubic,
        };
        frames[1] = Keyframe {
            at_ms: duration_ms,
            value: to,
            easing: Easing::EaseInOutCubic,
        };
        Self {
            start: from,
            frames,
            count: 2,
            elapsed_ms: 0,
        }
    }

    /// 已停在给定值上的轨道。
    pub const fn completed(value: i32) -> Self {
        Self {
            start: value,
            frames: [EMPTY_FRAME; MAX_KEYFRAMES],
            count: 0,
            elapsed_ms: 0,
        }
    }

    pub fn total_ms(&self) -> u32 {
        if self.count == 0 {
            0
        } else {
            self.frames[self.count - 1].at_ms
        }
    }

    /// 当前插值结果。
    pub fn value(&self) -> i32 {
        let mut previous_at = 0u32;
        let mut previous_value = self.start;
        for index in 0..self.count {
            let frame = self.frames[index];
            if self.elapsed_ms < frame.at_ms {
                let span = frame.at_ms.saturating_sub(previous_at).max(1);
                let elapsed = self.elapsed_ms.saturating_sub(previous_at);
                let progress = (elapsed as f32 / span as f32).min(1.0);
                let eased = frame.easing.sample(progress);
                let delta = (frame.value - previous_value) as f32;
                let scaled = delta * eased;
                let rounded = if scaled >= 0.0 { scaled + 0.5 } else { scaled - 0.5 };
                return previous_value + rounded as i32;
            }
            previous_at = frame.at_ms;
            previous_value = frame.value;
        }
        previous_value
    }

    pub fn is_running(&self) -> bool {
        self.elapsed_ms < self.total_ms()
    }

    /// 推进一段实测时间；返回本帧进度是否真的动了。
    pub fn advance(&mut self, elapsed_ms: u32) -> bool {
        let total = self.total_ms();
        if self.elapsed_ms >= total {
            return false;
        }
        self.elapsed_ms = self.elapsed_ms.saturating_add(elapsed_ms).min(total);
        true
    }

    /// 直接推到终点；返回数值是否发生变化。
    pub fn finish(&mut self) -> bool {
        if self.count == 0 || self.elapsed_ms >= self.total_ms() {
            return false;
        }
        let before = self.value();
        self.elapsed_ms = self.total_ms();
        self.value() != before
    }
}

const CURVES: [Easing; 5] = [
    Easing::Linear,
    Easing::EaseInCubic,
    Easing::EaseOutCubic,
    Easing::EaseOutQuint,
    Easing::EaseInOutCubic,
];

/// 串口自检：每条曲线在 0/25/50/75/100% 处的千分比采样。
pub fn curve_samples() -> [(Easing, [u32; 5]); 5] {
    let mut table = [(Easing::Linear, [0u32; 5]); 5];
    let mut index = 0;
    while index < CURVES.len() {
        let easing = CURVES[index];
        let mut samples = [0u32; 5];
        let mut step = 0;
        while step < 5 {
            samples[step] = easing.permille((step as u32) * 250);
            step += 1;
        }
        table[index] = (easing, samples);
        index += 1;
    }
    table
}

impl Easing {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::EaseInCubic => "cubic_in",
            Self::EaseOutCubic => "cubic_out",
            Self::EaseOutQuint => "quint_out",
            Self::EaseInOutCubic => "cubic_in_out",
        }
    }
}
