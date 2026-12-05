//! 文档状态、只读生命周期与原生单窗口装配边界。

/// 应用级所有者（设置发布、恢复扫描）；由应用宿主装入，跨窗口共享。
#[cfg_attr(not(test), allow(dead_code))]
mod application;
pub mod body_image;
mod close_flow;
mod document;
pub mod image_actions;
pub mod image_preview;
mod image_tabs;
pub mod media;
mod plugins;
mod quit_flow;
pub mod render_worker;
/// 标签栏展示模型：同名消歧与完整路径；不依赖 GPUI。
mod tab_strip;
pub mod theme_import;
/// 窗口标签与会话绑定；原生多窗接线（2.2/3.1）前只由 crate 内测试驱动。
#[cfg_attr(not(test), allow(dead_code))]
mod window_sessions;
/// 窗口内标签顺序与活动项；原生多窗接线（3.1）前只由 crate 内测试驱动。
#[cfg_attr(not(test), allow(dead_code))]
mod window_tabs;
mod workspace;

pub use application::open_service::{
    HostOpenAck, HostOpenError, HostOpenOutcome, HostOpenRequest, HostOpenRequests,
};
pub use application::trash_service::{PlatformServices, TrashOutcome, TrashService};
pub use plugins::{
    BUILT_IN_CAPABILITIES, BUILT_IN_SETTINGS, PluginGate, PluginGateError, PluginTaskKey,
    capability_for_setting, enabled_capabilities, setting_for_capability,
};

pub use close_flow::{
    CloseChoice, CloseFinished, CloseFlow, CloseScope, CloseStep, CloseStopped, CloseTab,
    CloseTabKind, SaveOutcome, StopReason, TabCondition,
};

pub use quit_flow::{ClosedTab, QuitFinished, QuitFlow, QuitStopped, QuitWindow};

pub use document::{
    BindError, CaseSensitivity, CloseDisposition, CommitOutcome, CompositionView, ConfirmError,
    CurrentSnapshot, DerivedRequestId, DocCore, DocError, DocLimits, DocumentId, DraftGeneration,
    EditorMode, IdentityError, InputIdentity, ModeSwitchOutcome, OpenDisposition, OpenError,
    OpenRegistry, OpenRequestId, OpenTarget, ParseConfigGeneration, ParseRefreshCompletion,
    ParseRefreshDisposition, ParseRefreshJob, PublicationKind, PublicationOutcome,
    PublicationResult, ReadonlyDocument, ReadonlyFileAccess, ReadonlyFileInput,
    ReadonlyOpenCompletion, ReadonlyOpenJob, ReadonlyOpenLimits, ReadonlyOpenPhase,
    ReadonlySession, RekeyError, ReservationId, ReserveError, ResourceReference, SessionOwner,
    TabId, TargetError, TargetKey, TargetState, WaitHandle, WaitStatus, WaitView,
    WeakResourceReference, WindowId, WorkingVersion, resolve_target,
};

pub use workspace::{
    BulkAction, DirectoryState, FileActionError, ImpactKind, MoveError, MovePlan, MoveRequest,
    OpenInputError, OpenInputs, PathImpact, RejectedOpenInput, ScanGeneration, ScanRequest,
    SidebarPreferences, SidebarView, TrackedPath, TreeEntry, TreeEntryKind, TreeScanError,
    WORKSPACE_PREFERENCES_MAX_BYTES, WORKSPACE_PREFERENCES_VERSION, WorkspacePreferenceError,
    WorkspacePreferenceField, WorkspacePreferenceIssue, WorkspacePreferenceIssueReason,
    WorkspacePreferenceOwner, WorkspacePreferenceStore, WorkspacePreferences, WorkspaceStartup,
    WorkspaceTree, WorkspaceUseOrder, copy_path_text, create_directory, create_file,
    duplicate_file, plan_move, resolve_open_inputs, reveal_request, scan_directory,
};

use aline_app_core::{CatalogError, Locale, Translator};

#[cfg(target_os = "macos")]
mod fonts;
#[cfg(target_os = "macos")]
mod native;
#[cfg(target_os = "macos")]
mod native_window;

/// 取得当前应用名称并转换为 GPUI 可消费的共享字符串。
pub fn application_name(locale: Locale) -> Result<gpui::SharedString, CatalogError> {
    let translator = Translator::embedded(locale)?;
    translator.t("app.name").map(gpui::SharedString::from)
}

/// 在已接入的平台上运行单窗口应用；其它平台返回当前 catalog 的未启用说明。
///
/// macOS 调用方必须从进程的 OS 主线程调用；应用入口 `main` 满足该约束。
/// 初始窗口构造失败或启动期无可用显示器时，只输出本地化文案并以非零状态立即退出。
pub fn run_application(locale: Locale, fallback_used: bool) -> Result<(), String> {
    run_application_with_settings(locale, fallback_used, None)
}

/// 与 `run_application` 相同，由应用宿主额外注入绝对设置文件路径。
///
/// 启动在建窗前读取设置，缺失时使用默认值，读失败时仍继续启动。
pub fn run_application_with_settings(
    locale: Locale,
    fallback_used: bool,
    settings_path: Option<&std::path::Path>,
) -> Result<(), String> {
    run_application_with_open_inputs(locale, fallback_used, settings_path, &[])
}

/// 与 `run_application_with_settings` 相同，并接收平台原始编码的命令行打开输入。
///
/// 输入在创建首个窗口前按调用方工作目录归一化；被拒绝的参数由窗口显示原因，
/// 合法文件按全应用身份路由定位或打开。
pub fn run_application_with_open_inputs(
    locale: Locale,
    fallback_used: bool,
    settings_path: Option<&std::path::Path>,
    inputs: &[std::ffi::OsString],
) -> Result<(), String> {
    run_application_internal(
        locale,
        fallback_used,
        settings_path,
        inputs,
        None,
        PlatformServices::unavailable(),
    )
}

/// 与 `run_application_with_open_inputs` 相同，并由应用宿主注入实例转交端口。
///
/// 平台服务线程持有同一 [`HostOpenRequests`]，窗口轮询队列并回执；没有窗口
/// 消费时提交会按超时返回未确认。
pub fn run_application_with_host(
    locale: Locale,
    fallback_used: bool,
    settings_path: Option<&std::path::Path>,
    inputs: &[std::ffi::OsString],
    host: &HostOpenRequests,
) -> Result<(), String> {
    run_application_internal(
        locale,
        fallback_used,
        settings_path,
        inputs,
        Some(host),
        PlatformServices::unavailable(),
    )
}

/// 与 `run_application_with_host` 相同，并由宿主注入平台服务。
///
/// 服务在建立首个窗口前装入应用全局；未提供的服务回退为失败关闭实现。
pub fn run_application_with_host_and_services(
    locale: Locale,
    fallback_used: bool,
    settings_path: Option<&std::path::Path>,
    inputs: &[std::ffi::OsString],
    host: &HostOpenRequests,
    services: PlatformServices,
) -> Result<(), String> {
    run_application_internal(
        locale,
        fallback_used,
        settings_path,
        inputs,
        Some(host),
        services,
    )
}

fn run_application_internal(
    locale: Locale,
    fallback_used: bool,
    settings_path: Option<&std::path::Path>,
    inputs: &[std::ffi::OsString],
    host: Option<&HostOpenRequests>,
    services: PlatformServices,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        native::run(locale, fallback_used, settings_path, inputs, host, services)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (fallback_used, settings_path, inputs, host, services);
        let translator = Translator::embedded(locale).map_err(|error| error.to_string())?;
        Err(translator
            .t("app.platform_unavailable")
            .map_err(|error| error.to_string())?)
    }
}

#[cfg(test)]
mod catalog_tests {
    use aline_app_core::Locale;

    #[test]
    fn application_name_consumes_embedded_catalog() {
        let name = super::application_name(Locale::En);
        assert!(matches!(name, Ok(value) if value.as_ref() == "Aline"));
    }
}
