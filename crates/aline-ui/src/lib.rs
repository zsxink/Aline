//! 文档状态、只读生命周期与原生单窗口装配边界。

pub mod body_image;
mod document;
pub mod image_actions;
pub mod image_preview;
pub mod media;
mod plugins;
pub mod render_worker;
pub mod theme_import;

pub use plugins::{
    BUILT_IN_CAPABILITIES, BUILT_IN_SETTINGS, PluginGate, PluginGateError, PluginTaskKey,
    capability_for_setting, enabled_capabilities, setting_for_capability,
};

pub use document::{
    CloseDisposition, CommitOutcome, CompositionView, CurrentSnapshot, DerivedRequestId, DocCore,
    DocError, DocLimits, DocumentId, DraftGeneration, EditorMode, IdentityError, InputIdentity,
    ModeSwitchOutcome, OpenDisposition, OpenError, OpenRequestId, ParseConfigGeneration,
    ParseRefreshCompletion, ParseRefreshDisposition, ParseRefreshJob, PublicationKind,
    PublicationOutcome, PublicationResult, ReadonlyDocument, ReadonlyFileAccess, ReadonlyFileInput,
    ReadonlyOpenCompletion, ReadonlyOpenJob, ReadonlyOpenLimits, ReadonlyOpenPhase,
    ReadonlySession, ResourceReference, WaitHandle, WaitStatus, WaitView, WeakResourceReference,
    WorkingVersion,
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
    #[cfg(target_os = "macos")]
    {
        native::run(locale, fallback_used, settings_path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (fallback_used, settings_path);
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
