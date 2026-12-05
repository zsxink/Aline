//! 应用级所有者：跨窗口共享的设置发布、恢复认领与窗口身份分配。
//!
//! 应用宿主在启动时装入设置发布与恢复扫描所有者；窗口只提交候选、采纳
//! 扫描结果并展示结算。多窗之间的设置传播与恢复认领路由随 3.x 接线。

pub(crate) mod open_route;
/// 应用宿主转交请求的窄接口：平台线程入队，窗口消费并回执。
pub(crate) mod open_service;
pub(crate) mod recovery_owner;
/// 设置存储当前位于 macOS 专属的 `native_window` 下；存储迁移为平台中立
/// 模块后，本所有者随之解除门控。
#[cfg(target_os = "macos")]
pub(crate) mod settings_owner;
/// 平台回收站服务注入点；未注入时失败关闭。
pub(crate) mod trash_service;
/// 窗口身份分配器；原生多窗（3.1）前只由首个窗口使用。
pub(crate) mod window_identity;
/// 工作区偏好单一写入口；跨窗口合并最后工作区根与侧栏三项。
pub(crate) mod workspace_preferences_owner;
