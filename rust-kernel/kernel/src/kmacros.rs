//! 内核宏层（第二阶段第 2 块的 Rust 侧）。
//!
//! 把「控制台一行 + 串口一行」这种到处复制的样板收成三个宏：
//! 新子系统（簇分配、ext4 写入、fork 演示、汇编探针、资源预算）全部走这一层，
//! 屏幕输出和串口日志因此永远一致，也留出了统一出口给以后的日志分级。
//!
//! 与 shell 宏（`macro define/run`，见 console.rs）分工不同：
//! 这里是编译期展开的 Rust 宏，那边是运行期的命令回放。

/// 输出一行到控制台，并同步写串口。
macro_rules! kline {
    ($con:expr, $($arg:tt)*) => {{
        let text = alloc::format!($($arg)*);
        $con.write_line(text.as_str());
        crate::serial::write_str(text.as_str());
        crate::serial::write_str("\n");
    }};
}

/// 输出一行警告：控制台用警告配色，串口前缀 `warn:` 便于日志过滤。
macro_rules! kwarn {
    ($con:expr, $($arg:tt)*) => {{
        let text = alloc::format!($($arg)*);
        $con.warn_line(text.as_str());
        crate::serial::write_str("warn: ");
        crate::serial::write_str(text.as_str());
        crate::serial::write_str("\n");
    }};
}

/// 只写串口，不打扰屏幕（自检/追踪用）。
#[allow(unused_macros)]
macro_rules! kserial {
    ($($arg:tt)*) => {{
        let text = alloc::format!($($arg)*);
        crate::serial::write_str(text.as_str());
        crate::serial::write_str("\n");
    }};
}

pub(crate) use {kline, kserial, kwarn};
