//! 应用宿主的平台适配层。
//!
//! 窗口与文档状态由 `aline-ui` 持有；这里只放启动期、系统集成与进程级服务，
//! 由 `main` 在原生窗口初始化之前调用。

#[cfg(target_os = "macos")]
pub mod platform;
