//! 应用级所有者：跨窗口共享的设置发布、恢复认领与窗口身份分配。
//!
//! 原生多窗接线（3.x）之前，这些所有者只由 crate 内测试驱动；接线后由
//! 应用宿主持有，窗口只提交候选并展示结算结果。

pub(crate) mod recovery_owner;
/// 设置存储当前位于 macOS 专属的 `native_window` 下；存储迁移为平台中立
/// 模块后，本所有者随之解除门控。
#[cfg(target_os = "macos")]
pub(crate) mod settings_owner;
/// 窗口身份分配器；原生多窗（3.1）前只由首个窗口使用。
pub(crate) mod window_identity;
