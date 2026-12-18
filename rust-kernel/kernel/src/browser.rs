//! browser.rs — 浏览器引擎接口占位。
//!
//! 这一里程碑只定义契约，不做渲染实现：`BrowserEngine` 描述内核桌面外壳需要的
//! 能力（导航、状态、视口尺寸），`NullEngine` 是唯一实现，所有调用都返回
//! `EngineError::NotImplemented`，界面据此显示「接口已就绪、引擎未接入」。
//! 后续接 Chromium/Servo 或自研解析器时，只需要新增一个实现并替换 `engine()`。

use super::*;
use alloc::string::String;
use crate::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EngineState {
    /// 有接口、无实现。
    NotImplemented,
    /// 已加载页面。
    Ready,
    /// 导航失败。
    Failed,
}

impl EngineState {
    pub fn label(self) -> &'static str {
        match self {
            EngineState::NotImplemented => "接口占位",
            EngineState::Ready => "已渲染",
            EngineState::Failed => "加载失败",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EngineError {
    NotImplemented,
    InvalidUrl,
    NetworkUnavailable,
}

impl EngineError {
    pub fn label(self) -> &'static str {
        match self {
            EngineError::NotImplemented => "渲染引擎尚未接入",
            EngineError::InvalidUrl => "地址无效",
            EngineError::NetworkUnavailable => "网络栈未启用",
        }
    }
}

/// 一次导航的结果。
pub struct PageInfo {
    pub title: String,
    pub url: String,
    pub state: EngineState,
}

/// 内核桌面外壳使用的浏览器契约。
pub trait BrowserEngine: Send + Sync {
    fn name(&self) -> &'static str;
    fn version(&self) -> &'static str;
    fn state(&self) -> EngineState;
    /// 导航到某个地址；占位实现一律返回 `NotImplemented`。
    fn navigate(&mut self, url: &str) -> Result<PageInfo, EngineError>;
    /// 当前页面的纯文本摘要，供界面显示。
    fn summary(&self) -> String;
    /// 视口尺寸变化通知（px）。
    fn set_viewport(&mut self, width: usize, height: usize);
}

/// 占位实现：接口齐全，渲染为空。
pub struct NullEngine {
    viewport: (usize, usize),
    state: EngineState,
    last_url: String,
}

impl NullEngine {
    pub const fn new() -> Self {
        Self {
            viewport: (0, 0),
            state: EngineState::NotImplemented,
            last_url: String::new(),
        }
    }
}

impl BrowserEngine for NullEngine {
    fn name(&self) -> &'static str {
        "CreamBrowser (接口占位)"
    }

    fn version(&self) -> &'static str {
        "0.1.11"
    }

    fn state(&self) -> EngineState {
        self.state
    }

    fn navigate(&mut self, url: &str) -> Result<PageInfo, EngineError> {
        if !url.starts_with("http://") && !url.starts_with("https://") {
            self.state = EngineState::Failed;
            return Err(EngineError::InvalidUrl);
        }
        self.last_url = String::from(url);
        self.state = EngineState::NotImplemented;
        Err(EngineError::NotImplemented)
    }

    fn summary(&self) -> String {
        if self.last_url.is_empty() {
            String::from("尚未导航：引擎接口已注册，渲染后端未接入。")
        } else {
            alloc::format!("{}：{}", self.last_url, EngineError::NotImplemented.label())
        }
    }

    fn set_viewport(&mut self, width: usize, height: usize) {
        self.viewport = (width, height);
    }
}

static ENGINE: Mutex<NullEngine> = Mutex::new(NullEngine::new());

/// 取得引擎描述（名称/版本/状态），供设置页与浏览器页显示。
pub fn describe() -> (String, String, EngineState) {
    let engine = ENGINE.lock();
    (
        String::from(engine.name()),
        String::from(engine.version()),
        engine.state(),
    )
}

/// 导航请求：占位实现只更新状态并返回错误信息。
pub fn navigate(url: &str) -> Result<String, EngineError> {
    let mut engine = ENGINE.lock();
    engine.navigate(url).map(|page| page.title)
}

pub fn summary() -> String {
    ENGINE.lock().summary()
}

pub fn set_viewport(width: usize, height: usize) {
    ENGINE.lock().set_viewport(width, height);
}
