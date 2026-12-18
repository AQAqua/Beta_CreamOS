//! 帧调度器：固定节拍出帧、帧号、损伤合并与掉帧统计。
//!
//! 参考 Cutefish 合成器的帧时钟做法：由固定刷新节拍推进帧号，动画按真实经过的
//! 毫秒数推进，同一帧内登记的多处损伤合并成一次提交。CreamOS 没有 vblank 通路，
//! 节拍取自 100 Hz PIT，所以目标是每 2 tick 一帧（20 ms / 50 fps）；实测间隔由
//! tick 差值给出，掉帧可被检测并累计上报。

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::sync::Mutex;
use crate::widgets::Rect;

/// 100 Hz PIT 下每帧 2 tick。
pub const FRAME_INTERVAL_TICKS: u64 = 2;

/// 运行时可调的帧节拍（100 Hz PIT 下的 tick 数）。
static INTERVAL_TICKS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(2);
static PERIOD_NS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(20_000_000);
static LAST_NS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static CAL_TICKS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static CAL_TSC: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static TSC_PER_MS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn tsc() -> u64 { unsafe { core::arch::x86_64::_rdtsc() } }

fn calibrate(ticks_now: u64) {
    let base = CAL_TICKS.load(core::sync::atomic::Ordering::Relaxed);
    let now_tsc = tsc();
    if base == 0 {
        CAL_TICKS.store(ticks_now, core::sync::atomic::Ordering::Relaxed);
        CAL_TSC.store(now_tsc, core::sync::atomic::Ordering::Relaxed);
        LAST_NS.store(ticks_now.saturating_mul(10_000_000), core::sync::atomic::Ordering::Relaxed);
        return;
    }
    let dt = ticks_now.saturating_sub(base);
    if dt < 3 { return; }
    let dtsc = now_tsc.saturating_sub(CAL_TSC.load(core::sync::atomic::Ordering::Relaxed));
    let per_ms = dtsc / (dt * 10);
    if per_ms > 0 { TSC_PER_MS.store(per_ms, core::sync::atomic::Ordering::Relaxed); }
}

fn ns_now(ticks_now: u64) -> u64 {
    let per_ms = TSC_PER_MS.load(core::sync::atomic::Ordering::Relaxed);
    if per_ms == 0 { return ticks_now.saturating_mul(10_000_000); }
    let base_ticks = CAL_TICKS.load(core::sync::atomic::Ordering::Relaxed);
    let base_ns = base_ticks.saturating_mul(10_000_000);
    let dtsc = tsc().saturating_sub(CAL_TSC.load(core::sync::atomic::Ordering::Relaxed));
    base_ns.saturating_add(dtsc.saturating_mul(1_000_000) / per_ms)
}

pub fn period_ns() -> u64 { PERIOD_NS.load(core::sync::atomic::Ordering::Relaxed) }

/// TSC 标定结果（每毫秒 tick 数），0 表示未标定、退回 PIT tick 时基。
pub fn tsc_per_ms() -> u64 {
    TSC_PER_MS.load(core::sync::atomic::Ordering::Relaxed)
}

pub fn interval_ticks() -> u64 {
    (period_ns() / 10_000_000).max(1)
}

pub fn refresh_hz() -> u32 {
    (1_000_000_000 / period_ns().max(1_000_000)) as u32
}

pub fn target_interval_ms() -> u32 {
    (period_ns() / 1_000_000) as u32
}

/// 设定刷新率（Hz），返回实际生效的帧间隔毫秒。
pub fn set_refresh_hz(hz: u64) -> u32 {
    let hz = hz.clamp(10, 1000);
    let period = (1_000_000_000 / hz).max(1_000_000);
    PERIOD_NS.store(period, core::sync::atomic::Ordering::Relaxed);
    INTERVAL_TICKS.store((period / 10_000_000).max(1), core::sync::atomic::Ordering::Relaxed);
    (period / 1_000_000) as u32
}
/// 目标提交间隔（毫秒）。
pub const TARGET_INTERVAL_MS: u32 = 20;
/// 目标帧率。
pub const TARGET_HZ: u64 = 50;
const TICK_MS: u64 = 10;
/// 允许 1 tick 的调度抖动，超过才计为掉帧。
const SLACK_TICKS: u64 = 1;

static STARTED: AtomicBool = AtomicBool::new(false);
static FRAME_NUMBER: AtomicU64 = AtomicU64::new(0);
static LAST_FRAME_TICK: AtomicU64 = AtomicU64::new(0);
static LAST_DELTA_MS: AtomicU32 = AtomicU32::new(TARGET_INTERVAL_MS);
static MAX_DELTA_MS: AtomicU32 = AtomicU32::new(0);
static MISSED_FRAMES: AtomicU64 = AtomicU64::new(0);
static DAMAGE_REQUESTS: AtomicU64 = AtomicU64::new(0);
static PENDING_REQUESTS: AtomicU64 = AtomicU64::new(0);
static COALESCED_FRAMES: AtomicU64 = AtomicU64::new(0);
static COMMITS: AtomicU64 = AtomicU64::new(0);
static FULL_COMMITS: AtomicU64 = AtomicU64::new(0);
static LAST_COMMIT_MS: AtomicU32 = AtomicU32::new(0);
static MAX_COMMIT_MS: AtomicU32 = AtomicU32::new(0);
static LAST_VIEW_MS: AtomicU32 = AtomicU32::new(0);
static LAST_PRESENT_MS: AtomicU32 = AtomicU32::new(0);
static LAST_SHADOW_MS: AtomicU32 = AtomicU32::new(0);
static LAST_PIXEL_MS: AtomicU32 = AtomicU32::new(0);
static PENDING_FULL: AtomicBool = AtomicBool::new(false);
static PENDING: Mutex<Option<Rect>> = Mutex::new(None);

/// 一帧的时钟信息。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameTick {
    pub number: u64,
    pub delta_ms: u32,
    pub missed: u32,
}

/// 调度器累计统计。
#[derive(Clone, Copy, Debug)]
pub struct Stats {
    pub frame: u64,
    pub target_ms: u32,
    pub target_hz: u64,
    pub last_delta_ms: u32,
    pub max_delta_ms: u32,
    pub missed: u64,
    pub requests: u64,
    pub coalesced_frames: u64,
    pub commits: u64,
    pub full_commits: u64,
    pub last_commit_ms: u32,
    pub max_commit_ms: u32,
    pub view_ms: u32,
    pub present_ms: u32,
    pub shadow_ms: u32,
    pub glass_ms: u32,
}

/// 合并两个设计坐标矩形。
pub fn union_rect(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    Rect::new(x, y, right.saturating_sub(x), bottom.saturating_sub(y))
}

/// 登记一处设计坐标损伤；同一帧内的多处损伤取并集，只提交一次。
pub fn request(rect: Rect) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    DAMAGE_REQUESTS.fetch_add(1, Ordering::Relaxed);
    PENDING_REQUESTS.fetch_add(1, Ordering::Relaxed);
    let mut pending = PENDING.lock();
    *pending = Some(match *pending {
        Some(previous) => union_rect(previous, rect),
        None => rect,
    });
}

/// 登记一次需要整帧重绘的变化（主题、壁纸、视图切换等全局布局变化）。
pub fn request_full() {
    DAMAGE_REQUESTS.fetch_add(1, Ordering::Relaxed);
    PENDING_REQUESTS.fetch_add(1, Ordering::Relaxed);
    PENDING_FULL.store(true, Ordering::Relaxed);
}

/// 取出本帧累积的损伤：(是否需要整帧, 合并后的矩形, 本帧请求数)。
pub fn take() -> (bool, Option<Rect>, u64) {
    let full = PENDING_FULL.swap(false, Ordering::Relaxed);
    let rect = PENDING.lock().take();
    let requests = PENDING_REQUESTS.swap(0, Ordering::Relaxed);
    (full, rect, requests)
}

/// 记录一次提交的渲染耗时（毫秒），用于核对是否超出帧预算。
pub fn note_commit_time(ms: u32) {
    LAST_COMMIT_MS.store(ms, Ordering::Relaxed);
    if ms > MAX_COMMIT_MS.load(Ordering::Relaxed) {
        MAX_COMMIT_MS.store(ms, Ordering::Relaxed);
    }
}

/// 记录最近一次提交里玻璃图层开销：投影与逐像素合成各多少毫秒。
pub fn note_layer_ms(shadow_ms: u32, glass_ms: u32) {
    LAST_SHADOW_MS.store(shadow_ms, Ordering::Relaxed);
    LAST_PIXEL_MS.store(glass_ms, Ordering::Relaxed);
}

/// 记录最近一次提交里「绘制」与「上屏」两段各占多少毫秒。
pub fn note_commit_segments(view_ms: u32, present_ms: u32) {
    LAST_VIEW_MS.store(view_ms, Ordering::Relaxed);
    LAST_PRESENT_MS.store(present_ms, Ordering::Relaxed);
}

/// 记录一次已完成的提交，merged 为本帧合并的损伤请求数。
pub fn note_commit(full: bool, merged: u64) {
    COMMITS.fetch_add(1, Ordering::Relaxed);
    if full {
        FULL_COMMITS.fetch_add(1, Ordering::Relaxed);
    }
    if merged > 1 {
        COALESCED_FRAMES.fetch_add(1, Ordering::Relaxed);
    }
}

/// 上一帧的实测间隔（毫秒），供动画时间轴推进。
pub fn frame_delta_ms() -> u32 {
    LAST_DELTA_MS.load(Ordering::Relaxed)
}

/// 按固定节拍到点则返回本帧时钟信息，否则返回 None。
pub fn poll(ticks_now: u64) -> Option<FrameTick> {
    calibrate(ticks_now);
    let now_ns = ns_now(ticks_now);
    if !STARTED.swap(true, Ordering::Relaxed) {
        LAST_FRAME_TICK.store(ticks_now, Ordering::Relaxed);
        LAST_NS.store(now_ns, Ordering::Relaxed);
        return None;
    }
    LAST_FRAME_TICK.store(ticks_now, Ordering::Relaxed);
    let period = period_ns().max(1_000_000);
    let elapsed_ns = now_ns.saturating_sub(LAST_NS.load(Ordering::Relaxed));
    if elapsed_ns < period {
        return None;
    }
    LAST_NS.store(now_ns, Ordering::Relaxed);
    let elapsed = elapsed_ns / 10_000_000;
    let delta_ms = (elapsed_ns / 1_000_000).min(u64::from(u32::MAX)) as u32;
    let missed = (elapsed_ns / period).saturating_sub(1).min(u64::from(u32::MAX)) as u32;
    if missed > 0 {
        MISSED_FRAMES.fetch_add(u64::from(missed), Ordering::Relaxed);
    }
    if delta_ms > MAX_DELTA_MS.load(Ordering::Relaxed) {
        MAX_DELTA_MS.store(delta_ms, Ordering::Relaxed);
    }
    LAST_DELTA_MS.store(delta_ms, Ordering::Relaxed);
    let number = FRAME_NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    Some(FrameTick {
        number,
        delta_ms,
        missed,
    })
}

/// 读取累计统计。
pub fn stats() -> Stats {
    Stats {
        frame: FRAME_NUMBER.load(Ordering::Relaxed),
        target_ms: target_interval_ms(),
        target_hz: refresh_hz() as u64,
        last_delta_ms: LAST_DELTA_MS.load(Ordering::Relaxed),
        max_delta_ms: MAX_DELTA_MS.load(Ordering::Relaxed),
        missed: MISSED_FRAMES.load(Ordering::Relaxed),
        requests: DAMAGE_REQUESTS.load(Ordering::Relaxed),
        coalesced_frames: COALESCED_FRAMES.load(Ordering::Relaxed),
        commits: COMMITS.load(Ordering::Relaxed),
        full_commits: FULL_COMMITS.load(Ordering::Relaxed),
        last_commit_ms: LAST_COMMIT_MS.load(Ordering::Relaxed),
        max_commit_ms: MAX_COMMIT_MS.load(Ordering::Relaxed),
        view_ms: LAST_VIEW_MS.load(Ordering::Relaxed),
        present_ms: LAST_PRESENT_MS.load(Ordering::Relaxed),
        shadow_ms: LAST_SHADOW_MS.load(Ordering::Relaxed),
        glass_ms: LAST_PIXEL_MS.load(Ordering::Relaxed),
    }
}
