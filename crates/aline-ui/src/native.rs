//! M1 首个 macOS 原生窗口；内容保持最小只读空状态。

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use aline_app_core::{LanguagePreference, Locale, SettingsIssue, Translator};
use gpui::{App, Application, Platform, QuitMode};

use crate::PlatformServices;
use crate::application::open_route::{OpenRequestQueue, OpenRequestSource};
use crate::application::open_service::HostOpenRequests;
use crate::application::recovery_owner::{RecoveryGlobal, RecoveryOwner};
use crate::application::settings_owner::{SettingsGlobal, SettingsOwner};
use crate::application::trash_service::TrashGlobal;
use crate::application::window_identity::WindowIdentity;
use crate::application::workspace_preferences_owner::WorkspacePreferencesGlobal;
use crate::native_window::{
    InitialOpen, NativeWindowCopy, media_assets::MediaAssets, open_initial_window, preferences,
    settings_store,
};
use crate::workspace::{WorkspacePreferenceStore, WorkspacePreferences};

/// 显示复检延迟。本轮选定值，不是平台常量：显示器睡眠、Spaces 切换或远程会话
/// 建立初期，显示枚举可能瞬时为空，立即判定会把「暂时看不到」误判成「服务不可用」。
const DISPLAY_RECHECK_DELAY: Duration = Duration::from_secs(2);

pub(super) fn run(
    locale: Locale,
    fallback_used: bool,
    settings_path: Option<&Path>,
    inputs: &[std::ffi::OsString],
    host: Option<&HostOpenRequests>,
    services: PlatformServices,
) -> Result<(), String> {
    let theme_root = settings_path
        .and_then(Path::parent)
        .map(|dir| dir.join("themes"));
    let system_locale = locale;
    let loaded = settings_store::load_startup(settings_path);
    let settings_owner = SettingsOwner::startup(loaded);
    let settings = settings_owner.settings().effective();
    let window_settings = settings_owner.settings().clone();
    let startup_issues = settings_owner.issues().to_vec();
    let settings_generation = settings_owner.generation();
    // 工作区偏好与设置文件相邻但独立版本化；缺失时使用默认值并允许后续写入。
    let workspace_store = settings_path
        .map(|path| path.with_file_name("workspace-preferences.toml"))
        .and_then(|path| {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            WorkspacePreferenceStore::new(path).ok()
        });
    let mut workspace_preferences =
        workspace_store
            .as_ref()
            .map_or_else(WorkspacePreferences::default, |store| {
                store
                    .load()
                    .unwrap_or_else(|_| WorkspacePreferences::default())
            });
    let workspace_startup = workspace_preferences.startup();
    if workspace_startup.root().is_none() {
        // 失效根不进入启动计划，也不在后续侧栏写盘时被重新写回。
        workspace_preferences.set_last_root(None);
    }
    let workspace_global = WorkspacePreferencesGlobal::new(workspace_preferences, workspace_store);
    let (locale, _) = startup_locale(settings.general.language, locale, fallback_used);
    let translator = Translator::embedded(locale).map_err(|error| error.to_string())?;
    let window_failed = translator
        .t("startup.window_failed")
        .map_err(|error| error.to_string())?;
    let no_display = translator
        .t("startup.no_display")
        .map_err(|error| error.to_string())?;
    let copy = NativeWindowCopy::new(translator)?;
    let platform: Rc<dyn Platform> = Rc::new(gpui_macos::MacPlatform::new(false));
    // 检测必须在 `Application::run` 之前：窗口服务不可达时的可观察事实是
    // 「无窗口、无 stderr、进程不退」，无法区分启动回调是否执行过，因此按可观察
    // 行为选择更早的检测点，而不假设回调不会被调用。
    let first = platform.displays().len();
    if StartupDisplay::of(first) == StartupDisplay::Recheck {
        std::thread::sleep(DISPLAY_RECHECK_DELAY);
        if startup_failure(first, platform.displays().len()) {
            report_startup_failure(&no_display);
        }
    }
    // 命令行参数按启动进程的当前目录解析；目录不可读时相对参数各得 `InvalidCwd`。
    let cwd = std::env::current_dir().unwrap_or_default();
    let initial_open = InitialOpen::from_inputs(inputs, &cwd);
    let media_assets = MediaAssets::default();
    // 有宿主时复用其队列：实例服务线程提交的请求与系统 URL 走同一消费点。
    let open_queue = host.map_or_else(OpenRequestQueue::new, HostOpenRequests::queue);
    let application = Application::with_platform(platform)
        .with_assets(media_assets.clone())
        .with_quit_mode(QuitMode::LastWindowClosed);
    // 平台回调只入队：不建窗、不读状态，避免在平台线程上触碰窗口树。
    let callback_queue = open_queue.clone();
    application.on_open_urls(move |urls| {
        callback_queue.push(
            OpenRequestSource::SystemUrl,
            urls.into_iter().map(std::ffi::OsString::from).collect(),
        );
    });
    application.run(move |cx: &mut App| {
        cx.set_global(media_assets);
        // 系统本地文件 URL 的排队入口；窗口轮询消费。
        cx.set_global(open_queue);
        // 原生外观与内容模式同源：启动时按已发布设置，之后每次发布重设。
        cx.set_window_appearance(crate::native_window::platform_appearance(
            settings.appearance.mode,
        ));
        // 设置发布由应用级所有者统一裁决；窗口只提交候选并展示结算结果。
        cx.set_global(SettingsGlobal::new(settings_owner));
        // 最后工作区与侧栏偏好由应用级单一写入口合并。
        cx.set_global(workspace_global);
        // 恢复扫描与认领同样跨窗口共享；首个窗口发起扫描，其余窗口采纳结果。
        cx.set_global(RecoveryGlobal::new(RecoveryOwner::new()));
        // 平台回收站由宿主注入；未注入时全局回退为不可用，绝不永久删除。
        cx.set_global(TrashGlobal::new(services.trash_service()));
        // 后端诊断只用于判断成败，不拼进用户可见文案（铁律 7）。
        let preferences = preferences::Preferences::new(
            window_settings,
            startup_issues,
            settings_generation,
            system_locale,
            fallback_used,
        );
        // 窗口编号由应用宿主统一分配且只增，窗口关闭后的迟到回执按身份丢弃。
        let window_id = cx.default_global::<WindowIdentity>().allocate();
        if open_initial_window(
            cx,
            copy,
            preferences,
            theme_root,
            workspace_startup,
            window_id,
            initial_open,
        )
        .is_err()
        {
            report_startup_failure(&window_failed);
        }
        cx.activate(true);
    });
    Ok(())
}

pub(crate) fn startup_locale(
    preference: LanguagePreference,
    system: Locale,
    fallback_used: bool,
) -> (Locale, bool) {
    match preference {
        LanguagePreference::FollowSystem => (system, fallback_used),
        LanguagePreference::ZhCn => (Locale::ZhCn, false),
        LanguagePreference::En => (Locale::En, false),
    }
}

pub(crate) fn setting_notice(
    translator: &Translator,
    issue: SettingsIssue,
) -> Result<String, String> {
    let key = issue.reason.message_key();
    let notice = match issue.field {
        Some(field) => translator.t_with(key, &[("field", field.key())]),
        None => translator.t(key),
    };
    notice.map_err(|error| error.to_string())
}

/// 启动期显示判定结果。纯规则，便于不启动窗口地验证两条分支。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StartupDisplay {
    /// 至少有一个活跃显示，正常进入建窗路径。
    Ready,
    /// 没有活跃显示，需要延迟复检。
    Recheck,
}

impl StartupDisplay {
    fn of(active_display_count: usize) -> Self {
        if active_display_count == 0 {
            Self::Recheck
        } else {
            Self::Ready
        }
    }
}

/// 首查与复检两次计数 → 是否判定启动失败。只有「首查为空且复检仍为空」才是失败。
fn startup_failure(first_count: usize, recheck_count: usize) -> bool {
    first_count == 0 && recheck_count == 0
}

/// 失败出口只输出本地化文案：AGENTS 铁律 7 要求用户可见字符串走 `t("key")`，
/// 因此不再拼接英文技术诊断（2026-11-12 裁决）。
fn report_startup_failure(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use aline_app_core::{LanguagePreference, Locale, Settings, Translator};

    use super::{StartupDisplay, setting_notice, startup_failure, startup_locale};

    #[test]
    fn startup_explicit_language_suppresses_failed_system_detection() {
        assert_eq!(
            startup_locale(LanguagePreference::FollowSystem, Locale::En, true),
            (Locale::En, true)
        );
        assert_eq!(
            startup_locale(LanguagePreference::ZhCn, Locale::En, true),
            (Locale::ZhCn, false)
        );
        assert_eq!(
            startup_locale(LanguagePreference::En, Locale::ZhCn, false),
            (Locale::En, false)
        );
    }

    #[test]
    fn startup_setting_notice_does_not_include_the_value() -> Result<(), String> {
        let loaded = Settings::load("[general]\nautosave = \"private-value\"\n");
        assert!(loaded.settings.effective().general.autosave);
        let issue = loaded.issues.first().copied().ok_or("缺少诊断")?;
        for locale in [Locale::ZhCn, Locale::En] {
            let translator = Translator::embedded(locale).map_err(|error| error.to_string())?;
            let notice = setting_notice(&translator, issue)?;
            assert!(notice.contains("autosave"));
            assert!(!notice.contains("private-value"));
        }
        Ok(())
    }

    #[test]
    fn startup_display_with_active_display_skips_recheck() {
        assert_eq!(StartupDisplay::of(1), StartupDisplay::Ready);
        assert_eq!(StartupDisplay::of(3), StartupDisplay::Ready);
    }

    #[test]
    fn startup_display_without_active_display_requests_recheck() {
        assert_eq!(StartupDisplay::of(0), StartupDisplay::Recheck);
    }

    #[test]
    fn recheck_without_active_display_is_failure() {
        assert!(startup_failure(0, 0));
    }

    #[test]
    fn recheck_with_active_display_is_not_failure() {
        assert!(!startup_failure(0, 1));
        assert!(!startup_failure(0, 2));
    }

    /// 编排断言：首查非空时不会进入延迟分支，也就不可能判失败。
    #[test]
    fn active_first_check_never_fails_even_if_recheck_is_empty() {
        assert!(!startup_failure(1, 0));
        assert!(!startup_failure(2, 0));
    }
}
