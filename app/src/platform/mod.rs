//! macOS 平台服务。
//!
//! 平台适配向 UI 注入受限服务，不反向依赖 UI 的内部状态。

pub mod dialogs;
pub mod instance_host;
pub mod single_instance;
