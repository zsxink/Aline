//! 原生窗口的主题扫描任务和唯一注册表。

mod cards;

use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

use aline_app_core::{
    EffectiveHighlight, HighlightThemeChoice, InstalledThemeSelection, Settings, Translator,
    theme::{ThemeMode, ThemeOrigin, ThemePackage},
};
use aline_plugin::theme_archive::MAX_THEME_ZIP_BYTES;
use aline_source::{
    Cancellation, DiskVersion, ExistingTarget, IoBudget, fs::verify_ordinary_directory,
};
use gpui::{
    Context, Menu, MenuItem, PathPromptOptions, RenderImage, SharedString, SvgRenderer, Task,
    Window,
};

use crate::theme_import::{
    ThemeDirectoryStatus, ThemeDiscoveryError, ThemeImportCandidate, ThemeInstallError,
    ThemeInstallOutcome, ThemeRegistry, decode_theme_preview,
    diagnostic::{ThemeDiagnostic, ThemeDiagnosticCategory},
    ensure_builtin_copy, prepare_install_root, read_theme_directory, scan_theme_directory,
};

use super::preferences::DeferredChoice;
use super::{NativeDocumentWindow, theme_assets};

gpui::actions!(
    m4_theme,
    [RefreshThemes, OpenThemeDirectory, ImportThemePackage]
);

// 单窗口刷新在安装根枚举至多此数量的直接条目；单包另有其导入预算。
const MAX_SCAN_ENTRIES: usize = 512;
// 诊断汇总的条数上限；超出部分不展开，避免为收集错误耗尽资源。
const MAX_DIAGNOSTICS: usize = 20;

pub(super) struct ThemeHost {
    root: Option<PathBuf>,
    registry: ThemeRegistry,
    task: Option<Task<()>>,
    pending_scan: Option<CompletedScan>,
    cancellation: Option<Cancellation>,
    importing: bool,
    // 持久化失败时仍保留本次会话已经观察到的失效。
    lost_content: Option<String>,
    lost_code: Option<String>,
    persist_reselections: bool,
    cards: cards::CardPreviews,
    preview_task: Option<Task<()>>,
    preview_cancel: Option<Cancellation>,
    preview_request: Option<PreviewRequest>,
    preview: Option<Arc<RenderImage>>,
    /// 最近一次导入失败的诊断；设置页可再次展开。
    import_diagnostic: Option<ThemeDiagnosticEntry>,
    /// 最近一次扫描发现的诊断；损坏包以错误条目隔离。
    package_diagnostics: Vec<ThemeDiagnosticEntry>,
}

/// 一条可再次查看的主题诊断。
#[derive(Clone, Debug)]
pub(super) struct ThemeDiagnosticEntry {
    /// 主题包标识或目录名；导入失败时为空。
    pub(super) subject: String,
    /// 失败详情。
    pub(super) diagnostic: ThemeDiagnostic,
}

/// 导入失败：界面反馈的目录键与可展开的诊断。
struct ThemeImportFailure {
    /// 界面反馈使用的目录键。
    key: &'static str,
    /// 失败详情。
    diagnostic: ThemeDiagnostic,
}

struct CompletedScan {
    request: u64,
    explicit: bool,
    result: Result<ThemeScan, ThemeDiscoveryError>,
}

#[derive(Default)]
struct ThemeScan {
    entries: BTreeMap<String, ThemeDirectoryStatus>,
    seeded: BTreeSet<String>,
    seed_failed: bool,
}

#[derive(Clone, Copy)]
enum ScanIntent {
    Startup,
    Manual,
    InstallSettlement,
}

enum ScanOutcome {
    Adopted(Option<&'static str>),
    Failed,
    Stale,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PreviewRequest {
    id: String,
    mode: ThemeMode,
    generation: u64,
}

impl ThemeHost {
    pub(super) fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            registry: ThemeRegistry::default(),
            task: None,
            pending_scan: None,
            cancellation: None,
            importing: false,
            lost_content: None,
            lost_code: None,
            persist_reselections: false,
            cards: cards::CardPreviews::default(),
            preview_task: None,
            preview_cancel: None,
            preview_request: None,
            preview: None,
            import_diagnostic: None,
            package_diagnostics: Vec::new(),
        }
    }

    pub(super) fn importing(&self) -> bool {
        self.importing
    }

    fn busy(&self) -> bool {
        self.task.is_some() || self.pending_scan.is_some()
    }

    fn settle_scan(&mut self, settings_writing: bool, settings: &Settings) -> Option<ScanOutcome> {
        if settings_writing {
            return None;
        }
        let scan = self.pending_scan.take()?;
        let Ok(result) = scan.result else {
            return Some(ScanOutcome::Failed);
        };
        let previous = [
            settings.appearance.installed_theme.clone(),
            settings.highlight.installed_theme.clone(),
        ];
        let mut selections = previous.clone();
        for selection in selections.iter_mut().flatten() {
            // 启动补副本前目录已经缺失。新副本可选，但旧选择仍要显式重选。
            if result.seeded.contains(selection.id()) {
                selection.require_reselection();
            }
        }
        if !self
            .registry
            .apply_refresh(scan.request, result.entries, &mut selections)
        {
            return Some(ScanOutcome::Stale);
        }
        self.refresh_package_diagnostics();
        self.invalidate_preview();
        let [previous_content, previous_code] = &previous;
        let [content, code] = &selections;
        if let Some(content) = lost_selection(previous_content.as_ref(), content.as_ref()) {
            self.lost_content = Some(content);
            self.persist_reselections = true;
        }
        if let Some(code) = lost_selection(previous_code.as_ref(), code.as_ref()) {
            self.lost_code = Some(code);
            self.persist_reselections = true;
        }
        let notice = if selections
            .iter()
            .flatten()
            .any(InstalledThemeSelection::needs_reselection)
        {
            Some("theme.selection_unavailable")
        } else if self.registry.diagnostics().is_empty() && !result.seed_failed {
            scan.explicit.then_some("theme.refreshed")
        } else {
            Some("theme.refresh_partial")
        };
        Some(ScanOutcome::Adopted(notice))
    }

    pub(super) const fn generation(&self) -> u64 {
        self.registry.generation()
    }

    pub(super) fn installed_packages(&self) -> impl Iterator<Item = &ThemePackage> {
        self.registry.available()
    }

    /// 最近一次导入失败的诊断。
    pub(super) const fn import_diagnostic(&self) -> Option<&ThemeDiagnosticEntry> {
        self.import_diagnostic.as_ref()
    }

    /// 扫描发现的诊断条目；损坏包以只读错误条目隔离，不进入可选集合。
    pub(super) fn package_diagnostics(&self) -> &[ThemeDiagnosticEntry] {
        &self.package_diagnostics
    }

    /// 按注册表的诊断表重建只读错误条目。
    fn refresh_package_diagnostics(&mut self) {
        self.package_diagnostics = self
            .registry
            .diagnostics()
            .iter()
            .filter_map(|(id, status)| {
                ThemeDiagnostic::from_directory_status(status).map(|diagnostic| {
                    ThemeDiagnosticEntry {
                        subject: id.clone(),
                        diagnostic,
                    }
                })
            })
            .take(MAX_DIAGNOSTICS)
            .collect();
    }

    pub(super) fn installed_preview(&self, id: &str, mode: ThemeMode) -> Option<&Arc<RenderImage>> {
        let request = self.preview_request.as_ref()?;
        if request.id != id || request.mode != mode || request.generation != self.generation() {
            return None;
        }
        self.preview.as_ref()
    }

    fn invalidate_preview(&mut self) {
        if let Some(cancellation) = self.preview_cancel.take() {
            cancellation.cancel();
        }
        self.preview_task = None;
        self.preview_request = None;
        self.preview = None;
    }

    pub(super) fn menu(&self, translator: &Translator) -> Option<Menu> {
        self.root.as_ref()?;
        let text = |key| {
            translator
                .t(key)
                .map(SharedString::from)
                .unwrap_or_default()
        };
        Some(Menu::new(text("theme.menu")).items(vec![
                MenuItem::action(text("theme.import_package"), ImportThemePackage)
                    .disabled(self.busy()),
                MenuItem::action(text("theme.open_directory"), OpenThemeDirectory),
                MenuItem::action(text("theme.refresh"), RefreshThemes)
                    .disabled(self.busy()),
            ]))
    }
}

impl Drop for ThemeHost {
    fn drop(&mut self) {
        if let Some(cancellation) = &self.cancellation {
            cancellation.cancel();
        }
        self.invalidate_preview();
    }
}

impl NativeDocumentWindow {
    pub(super) fn active_content_package(&self) -> Option<&ThemePackage> {
        active_package(
            &self.themes.registry,
            self.preferences
                .settings()
                .appearance
                .installed_theme
                .as_ref(),
            self.themes.lost_content.as_deref(),
        )
    }

    pub(super) fn active_code_package(
        &self,
        highlight: EffectiveHighlight,
    ) -> Option<&ThemePackage> {
        let settings = self.preferences.settings();
        if let Some(selection) = settings.highlight.installed_theme.as_ref() {
            return active_package(
                &self.themes.registry,
                Some(selection),
                self.themes.lost_code.as_deref(),
            );
        }
        if highlight.code_theme == HighlightThemeChoice::FollowApp {
            self.active_content_package()
        } else {
            None
        }
    }

    pub(super) fn select_installed_theme(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selection) = self.themes.registry.select(id) else {
            self.publish_feedback("theme.requested_unavailable", cx);
            cx.notify();
            return;
        };
        if self.preferences.writing() {
            // 写入在途时先记下这次选择，结算后重放，不静默丢弃用户的选择。
            self.preferences
                .defer(DeferredChoice::InstalledTheme(id.to_owned()));
            self.publish_feedback("settings.saving", cx);
            cx.notify();
            return;
        }
        let mut candidate = self.preferences.settings().clone();
        if candidate.appearance.installed_theme.as_ref() == Some(&selection) {
            self.themes.lost_content = None;
            cx.notify();
            return;
        }
        candidate.select_installed_theme(selection);
        self.save_preferences(candidate, window, cx);
    }

    pub(super) fn select_installed_code_theme(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selection) = self.themes.registry.select(id) else {
            self.publish_feedback("theme.requested_unavailable", cx);
            cx.notify();
            return;
        };
        if self.preferences.writing() {
            // 写入在途时先记下这次选择，结算后重放，不静默丢弃用户的选择。
            self.preferences
                .defer(DeferredChoice::InstalledCodeTheme(id.to_owned()));
            self.publish_feedback("settings.saving", cx);
            cx.notify();
            return;
        }
        let mut candidate = self.preferences.settings().clone();
        if candidate.highlight.installed_theme.as_ref() == Some(&selection) {
            self.themes.lost_code = None;
            cx.notify();
            return;
        }
        candidate.highlight.installed_theme = Some(selection);
        candidate.highlight.code_theme = None;
        self.save_preferences(candidate, window, cx);
    }

    pub(super) fn publish_theme_preferences(&mut self, previous: &Settings) {
        let settings = self.preferences.settings();
        if previous.appearance.installed_theme != settings.appearance.installed_theme {
            self.themes.lost_content = None;
            self.appearance_key = None;
        }
        if previous.highlight.installed_theme != settings.highlight.installed_theme {
            self.themes.lost_code = None;
            self.appearance_key = None;
        }
    }

    pub(super) fn persist_theme_reselections(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let writing = self.preferences.writing();
        if let Some(outcome) = self
            .themes
            .settle_scan(writing, self.preferences.settings())
        {
            let notice = match outcome {
                ScanOutcome::Adopted(notice) => {
                    self.synchronize_appearance(window, cx);
                    self.refresh_open_theme_preview(window, cx);
                    notice
                }
                ScanOutcome::Failed => Some("theme.refresh_failed"),
                ScanOutcome::Stale => None,
            };
            if notice.is_some() {
                self.publish_feedback_opt(notice, cx);
            }
            self.update_menu(cx);
        }
        if writing || !std::mem::take(&mut self.themes.persist_reselections) {
            return;
        }
        let mut settings = self.preferences.settings().clone();
        require_reselection(
            settings.appearance.installed_theme.as_mut(),
            self.themes.lost_content.as_deref(),
        );
        require_reselection(
            settings.highlight.installed_theme.as_mut(),
            self.themes.lost_code.as_deref(),
        );
        self.save_preferences(settings, window, cx);
    }

    pub(super) fn load_installed_theme_preview(
        &mut self,
        id: &str,
        mode: ThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = PreviewRequest {
            id: id.to_owned(),
            mode,
            generation: self.themes.generation(),
        };
        if self.themes.preview_request.as_ref() == Some(&request)
            || self.themes.registry.select(id).is_none()
        {
            return;
        }
        let Some(root) = self.themes.root.clone() else {
            return;
        };
        self.themes.invalidate_preview();
        let cancellation = Cancellation::new();
        let worker_cancel = cancellation.clone();
        let renderer = cx.svg_renderer();
        let worker_id = request.id.clone();
        let worker = cx.background_executor().spawn(async move {
            let (package, mut files) =
                read_theme_directory(&root, &worker_id, ThemeOrigin::Installed, &renderer, || {
                    worker_cancel.is_cancelled()
                })
                .ok()?;
            let path = package.manifest().preview(mode);
            let bytes = files.remove(path)?;
            decode_theme_preview(&bytes, path, &renderer).ok()
        });
        self.themes.preview_request = Some(request.clone());
        self.themes.preview_cancel = Some(cancellation.clone());
        self.themes.preview_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let image = worker.await;
            let _ = weak.update_in(cx, |this, _, cx| {
                if cancellation.is_cancelled()
                    || this.themes.preview_request.as_ref() != Some(&request)
                {
                    return;
                }
                this.themes.preview_task = None;
                this.themes.preview_cancel = None;
                this.themes.preview = image;
                cx.notify();
            });
        }));
    }

    pub(super) fn import_theme_package(
        &mut self,
        _: &ImportThemePackage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.themes.busy()
            || self.dialog_task.is_some()
            || self.diagram_settings.importing()
            || self.has_unsettled_input()
            || self.state.open_blocked_by_composition()
        {
            return;
        }
        let Some(root) = self.themes.root.clone() else {
            return;
        };
        let Some(request) = self.themes.registry.begin_refresh() else {
            return;
        };
        // 导入与刷新串行；后台同时核对注册表快照与实际磁盘。
        let occupied_ids = self.themes.registry.occupied_ids();
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: self
                .copy
                .translator
                .t("theme.import_package")
                .ok()
                .map(SharedString::from),
        });
        let cancellation = Cancellation::new();
        self.themes.cancellation = Some(cancellation.clone());
        self.themes.importing = true;
        let renderer = cx.svg_renderer();
        let executor = cx.background_executor().clone();
        self.themes.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = match selection.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    let path = paths.into_iter().next();
                    Some(
                        executor
                            .spawn(async move {
                                let path = path.ok_or_else(source_unavailable)?;
                                install_theme_package(
                                    &path,
                                    &root,
                                    &occupied_ids,
                                    &renderer,
                                    &cancellation,
                                )
                            })
                            .await,
                    )
                }
                Ok(Ok(None)) => None,
                _ => Some(Err(source_unavailable())),
            };
            let _ = weak.update_in(cx, |this, window, cx| {
                this.themes.task = None;
                this.themes.cancellation = None;
                this.themes.importing = false;
                if let Some(result) = result {
                    let (notice, refresh) = match result {
                        Ok(ThemeInstallOutcome::Published(package)) => {
                            this.themes.import_diagnostic = None;
                            if this.themes.registry.apply_install(request, package) {
                                this.themes.invalidate_preview();
                                this.synchronize_appearance(window, cx);
                                this.refresh_open_theme_preview(window, cx);
                                ("theme.imported", false)
                            } else {
                                ("theme.import_uncertain", true)
                            }
                        }
                        Ok(ThemeInstallOutcome::PublishedUncertain) => {
                            ("theme.import_uncertain", true)
                        }
                        Ok(ThemeInstallOutcome::RegistryRejected) => ("theme.import_failed", false),
                        Err(failure) => {
                            // 失败详情另行保留，供设置页再次展开，不被后续反馈覆盖。
                            this.themes.import_diagnostic = Some(ThemeDiagnosticEntry {
                                subject: String::new(),
                                diagnostic: failure.diagnostic,
                            });
                            (failure.key, false)
                        }
                    };
                    this.publish_feedback(notice, cx);
                    if refresh {
                        this.start_theme_scan(ScanIntent::InstallSettlement, window, cx);
                    }
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
        self.update_menu(cx);
    }

    pub(super) fn open_theme_directory(
        &mut self,
        _: &OpenThemeDirectory,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(root) = self.themes.root.as_deref()
            && verify_ordinary_directory(root).is_ok()
        {
            cx.open_with_system(root);
        } else {
            self.publish_feedback("theme.directory_unavailable", cx);
            cx.notify();
        }
    }

    pub(super) fn refresh_themes(
        &mut self,
        _: &RefreshThemes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_theme_scan(ScanIntent::Manual, window, cx);
    }

    pub(super) fn initialize_themes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_theme_scan(ScanIntent::Startup, window, cx);
    }

    fn start_theme_scan(
        &mut self,
        intent: ScanIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.themes.busy() {
            return;
        }
        let Some(root) = self.themes.root.clone() else {
            return;
        };
        let Some(request) = self.themes.registry.begin_refresh() else {
            return;
        };
        let cancellation = Cancellation::new();
        self.themes.cancellation = Some(cancellation.clone());
        let renderer = cx.svg_renderer();
        let worker = cx
            .background_executor()
            .spawn(async move { scan_themes(&root, intent, &renderer, &cancellation) });
        self.themes.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = worker.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.themes.task = None;
                this.themes.cancellation = None;
                // 等配置写入结算，再按实际提交的选择采纳磁盘扫描。
                this.themes.pending_scan = Some(CompletedScan {
                    request,
                    explicit: matches!(intent, ScanIntent::Manual),
                    result,
                });
                this.persist_theme_reselections(window, cx);
                this.update_menu(cx);
                cx.notify();
            });
        }));
        self.update_menu(cx);
    }
}

fn scan_themes(
    root: &Path,
    intent: ScanIntent,
    renderer: &SvgRenderer,
    cancellation: &Cancellation,
) -> Result<ThemeScan, ThemeDiscoveryError> {
    let cancelled = || cancellation.is_cancelled();
    let mut result = ThemeScan::default();
    if matches!(intent, ScanIntent::Startup) {
        if cancelled() {
            return Err(ThemeDiscoveryError::Disk(ThemeInstallError::Cancelled));
        }
        prepare_install_root(root).map_err(ThemeDiscoveryError::Disk)?;
        for family in theme_assets::FAMILIES {
            let Some(files) = theme_assets::copy_files(family) else {
                result.seed_failed = true;
                continue;
            };
            match ensure_builtin_copy(root, family, files, renderer, &cancelled) {
                Ok(true) => {
                    result.seeded.insert(family.token().to_owned());
                }
                Ok(false) => {}
                Err(_) => result.seed_failed = true,
            }
        }
    }
    match scan_theme_directory(
        root,
        MAX_SCAN_ENTRIES,
        renderer,
        |_| ThemeOrigin::Installed,
        cancelled,
    ) {
        Ok(entries) => result.entries = entries,
        Err(ThemeDiscoveryError::Disk(ThemeInstallError::Io(ErrorKind::NotFound))) => {}
        Err(error) => return Err(error),
    }
    Ok(result)
}

fn active_package<'a>(
    registry: &'a ThemeRegistry,
    selection: Option<&InstalledThemeSelection>,
    lost: Option<&str>,
) -> Option<&'a ThemePackage> {
    let selection = selection?;
    if Some(selection.id()) == lost {
        return None;
    }
    registry.active(selection)
}

fn lost_selection(
    previous: Option<&InstalledThemeSelection>,
    current: Option<&InstalledThemeSelection>,
) -> Option<String> {
    if previous == current {
        return None;
    }
    current.map(|selection| selection.id().to_owned())
}

fn require_reselection(selection: Option<&mut InstalledThemeSelection>, lost: Option<&str>) {
    if let Some(selection) = selection
        && Some(selection.id()) == lost
    {
        selection.require_reselection();
    }
}

fn install_theme_package(
    path: &Path,
    root: &Path,
    occupied_ids: &BTreeSet<String>,
    renderer: &SvgRenderer,
    cancellation: &Cancellation,
) -> Result<ThemeInstallOutcome<ThemePackage>, ThemeImportFailure> {
    let source = ExistingTarget::observe(
        path,
        DiskVersion::initial(),
        IoBudget::new(MAX_THEME_ZIP_BYTES),
        cancellation,
    )
    .map_err(|_| source_unavailable())?;
    let candidate = ThemeImportCandidate::validate(source.storage().bytes(), renderer, || {
        cancellation.is_cancelled()
    })
    .map_err(|error| ThemeImportFailure {
        key: "theme.import_invalid",
        diagnostic: ThemeDiagnostic::from_import_error(&error),
    })?;
    if !candidate.package().manifest().fonts().is_empty() {
        return Err(ThemeImportFailure {
            key: "theme.import_font_unavailable",
            diagnostic: ThemeDiagnostic::plain(
                ThemeDiagnosticCategory::Font,
                "theme.diagnostic.fact_font_pending",
                "theme.diagnostic.fix_font",
            ),
        });
    }
    if cancellation.is_cancelled() {
        return Err(ThemeImportFailure {
            key: "theme.import_failed",
            diagnostic: ThemeDiagnostic::plain(
                ThemeDiagnosticCategory::Cancelled,
                "theme.diagnostic.fact_cancelled",
                "theme.diagnostic.fix_none",
            ),
        });
    }
    if occupied_ids.contains(candidate.package().manifest().id()) {
        return Err(import_conflict());
    }
    prepare_install_root(root).map_err(|_| ThemeImportFailure {
        key: "theme.directory_unavailable",
        diagnostic: ThemeDiagnostic::plain(
            ThemeDiagnosticCategory::Disk,
            "theme.diagnostic.fact_disk",
            "theme.diagnostic.fix_retry",
        ),
    })?;
    candidate
        .publish_without_fonts(
            root,
            || cancellation.is_cancelled(),
            |package| Some(package.clone()),
        )
        .map_err(|error| match error {
            ThemeInstallError::Conflict => import_conflict(),
            _ => ThemeImportFailure {
                key: "theme.import_failed",
                diagnostic: ThemeDiagnostic::plain(
                    ThemeDiagnosticCategory::Disk,
                    "theme.diagnostic.fact_disk",
                    "theme.diagnostic.fix_retry",
                ),
            },
        })
}

fn import_conflict() -> ThemeImportFailure {
    ThemeImportFailure {
        key: "theme.import_conflict",
        diagnostic: ThemeDiagnostic::plain(
            ThemeDiagnosticCategory::Configuration,
            "theme.diagnostic.fact_id_conflict",
            "theme.diagnostic.fix_remove",
        ),
    }
}

/// 所选来源不可读或不是普通文件。
fn source_unavailable() -> ThemeImportFailure {
    ThemeImportFailure {
        key: "theme.import_failed",
        diagnostic: ThemeDiagnostic::plain(
            ThemeDiagnosticCategory::Disk,
            "theme.diagnostic.fact_source",
            "theme.diagnostic.fix_reimport",
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::fs::symlink,
        sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        },
        time::SystemTime,
    };

    use super::*;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn create() -> Result<Self, Box<dyn std::error::Error>> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = fs::canonicalize(std::env::temp_dir())?.join(format!(
                "aline-theme-host-{}-{}-{serial}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)?
                    .as_nanos(),
            ));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn removal_scan_waits_for_theme_selections_to_commit() -> Result<(), Box<dyn std::error::Error>>
    {
        let renderer = SvgRenderer::new(Arc::new(()));
        let fixture = include_bytes!("../../../../scripts/fixtures/m4-v04-v06/minimal-theme.zip");
        let fixture = ThemeImportCandidate::validate(fixture, &renderer, || false)
            .map_err(|error| format!("{error:?}"))?;
        let mut host = ThemeHost::new(None);
        let installed = host.registry.begin_refresh().ok_or("未签发安装代次")?;
        assert!(
            host.registry
                .apply_install(installed, fixture.package().clone())
        );
        let id = fixture.package().manifest().id();
        let selection = host.registry.select(id).ok_or("测试主题未安装")?;
        let mut settings = Settings::default();
        let request = host.registry.begin_refresh().ok_or("未签发扫描代次")?;
        host.pending_scan = Some(CompletedScan {
            request,
            explicit: true,
            result: Ok(ThemeScan::default()),
        });

        assert!(host.settle_scan(true, &settings).is_none());
        assert_eq!(host.generation(), installed);
        assert!(host.busy());

        settings.appearance.installed_theme = Some(selection.clone());
        settings.highlight.installed_theme = Some(selection);
        assert!(matches!(
            host.settle_scan(false, &settings),
            Some(ScanOutcome::Adopted(Some("theme.selection_unavailable")))
        ));
        assert_eq!(host.lost_content.as_deref(), Some(id));
        assert_eq!(host.lost_code.as_deref(), Some(id));
        assert!(host.persist_reselections);
        assert!(!host.busy());

        let restored = host.registry.begin_refresh().ok_or("未签发恢复扫描代次")?;
        host.pending_scan = Some(CompletedScan {
            request: restored,
            explicit: true,
            result: Ok(ThemeScan {
                entries: BTreeMap::from([(
                    id.to_owned(),
                    ThemeDirectoryStatus::Available(Box::new(fixture.package().clone())),
                )]),
                ..ThemeScan::default()
            }),
        });
        let _ = host.settle_scan(false, &settings);
        assert!(host.registry.select(id).is_some());
        assert!(
            active_package(
                &host.registry,
                settings.appearance.installed_theme.as_ref(),
                host.lost_content.as_deref(),
            )
            .is_none()
        );
        assert!(
            active_package(
                &host.registry,
                settings.highlight.installed_theme.as_ref(),
                host.lost_code.as_deref(),
            )
            .is_none()
        );
        Ok(())
    }

    #[test]
    fn theme_import_validates_before_creating_and_never_replaces_an_install()
    -> Result<(), Box<dyn std::error::Error>> {
        let system_dir = TestDirectory::create()?;
        let root = system_dir.0.join("Aline/themes");
        let input = system_dir.0.join("theme.zip");
        let renderer = SvgRenderer::new(Arc::new(()));
        let cancellation = Cancellation::new();
        let install =
            || install_theme_package(&input, &root, &BTreeSet::new(), &renderer, &cancellation);

        fs::write(&input, b"invalid")?;
        assert!(matches!(install(), Err(failure) if failure.key == "theme.import_invalid"));
        assert!(!root.exists());

        let valid = include_bytes!("../../../../scripts/fixtures/m4-v04-v06/minimal-theme.zip");
        fs::write(&input, valid)?;
        let alias_target = system_dir.0.join("other");
        fs::create_dir(&alias_target)?;
        symlink(&alias_target, system_dir.0.join("Aline"))?;
        assert!(matches!(install(), Err(failure) if failure.key == "theme.directory_unavailable"));
        assert!(!alias_target.join("themes").exists());
        fs::remove_file(system_dir.0.join("Aline"))?;

        assert!(matches!(install(), Ok(ThemeInstallOutcome::Published(_))));
        let manifest = root.join("simple-note/theme.json");
        let original = fs::read(&manifest)?;
        assert!(matches!(install(), Err(failure) if failure.key == "theme.import_conflict"));
        assert_eq!(fs::read(manifest)?, original);
        assert_eq!(fs::read_dir(root)?.count(), 1);
        Ok(())
    }

    #[test]
    fn theme_import_refuses_registered_id_after_external_removal()
    -> Result<(), Box<dyn std::error::Error>> {
        let system_dir = TestDirectory::create()?;
        let root = system_dir.0.join("Aline/themes");
        let input = system_dir.0.join("theme.zip");
        let renderer = SvgRenderer::new(Arc::new(()));
        let cancellation = Cancellation::new();
        let install = |registry: &ThemeRegistry| {
            install_theme_package(
                &input,
                &root,
                &registry.occupied_ids(),
                &renderer,
                &cancellation,
            )
        };
        let valid = include_bytes!("../../../../scripts/fixtures/m4-v04-v06/minimal-theme.zip");
        fs::write(&input, valid)?;

        let mut host = ThemeHost::new(Some(root.clone()));
        let request = host.registry.begin_refresh().ok_or("未签发安装代次")?;
        let Ok(ThemeInstallOutcome::Published(package)) = install(&host.registry) else {
            return Err("测试主题未安装".into());
        };
        let id = package.manifest().id().to_owned();
        assert!(host.registry.apply_install(request, package.clone()));
        let selection = host.registry.select(&id).ok_or("测试主题不能选择")?;
        let mut settings = Settings::default();
        settings.appearance.installed_theme = Some(selection.clone());
        settings.highlight.installed_theme = Some(selection.clone());

        fs::remove_dir_all(root.join(&id))?;
        let duplicate = host.registry.begin_refresh().ok_or("未签发重装代次")?;
        assert!(matches!(
            install(&host.registry),
            Err(failure) if failure.key == "theme.import_conflict"
        ));
        assert_eq!(fs::read_dir(&root)?.count(), 0);
        assert!(!host.registry.apply_install(duplicate, package));
        assert_eq!(host.generation(), request);
        assert!(host.registry.active(&selection).is_some());

        let scan = host.registry.begin_refresh().ok_or("未签发刷新代次")?;
        host.pending_scan = Some(CompletedScan {
            request: scan,
            explicit: true,
            result: scan_themes(&root, ScanIntent::Manual, &renderer, &cancellation),
        });
        assert!(matches!(
            host.settle_scan(false, &settings),
            Some(ScanOutcome::Adopted(Some("theme.selection_unavailable")))
        ));
        let restored = host.registry.begin_refresh().ok_or("未签发恢复代次")?;
        let Ok(ThemeInstallOutcome::Published(package)) = install(&host.registry) else {
            return Err("刷新后不能重新安装".into());
        };
        assert!(host.registry.apply_install(restored, package));
        assert!(host.registry.select(&id).is_some());
        assert!(
            active_package(
                &host.registry,
                Some(&selection),
                host.lost_content.as_deref()
            )
            .is_none()
        );
        assert!(
            active_package(&host.registry, Some(&selection), host.lost_code.as_deref()).is_none()
        );
        Ok(())
    }

    /// 设备号只在单次挂载内有效。模拟跨重启后，内置副本仍须识别为可信来源。
    #[test]
    fn builtin_copies_survive_device_number_change_across_restarts()
    -> Result<(), Box<dyn std::error::Error>> {
        let system_dir = TestDirectory::create()?;
        let root = system_dir.0.join("Aline/themes");
        prepare_install_root(&root).map_err(|error| format!("{error:?}"))?;
        let renderer = SvgRenderer::new(Arc::new(()));
        let cancellation = Cancellation::new();
        let scan = |intent| {
            scan_themes(&root, intent, &renderer, &cancellation)
                .map_err(|error| format!("{error:?}"))
        };

        let first = scan(ScanIntent::Startup)?;
        assert_eq!(first.seeded.len(), theme_assets::FAMILIES.len());
        for family in theme_assets::FAMILIES {
            let ledger = root.join(format!(".aline-builtin-{}", family.token()));
            let recorded = fs::read_to_string(&ledger)?;
            // 统一改写成修复前的四段记录：首位是另一个挂载期设备号。
            let stable = if recorded.split(':').count() == 3 {
                recorded
            } else {
                recorded
                    .split_once(':')
                    .map(|(_, stable)| stable.to_owned())
                    .ok_or("内置副本记录格式无效")?
            };
            fs::write(&ledger, format!("0:{stable}"))?;
        }

        let restarted = scan(ScanIntent::Manual)?;
        for family in theme_assets::FAMILIES {
            assert!(
                matches!(
                    restarted.entries.get(family.token()),
                    Some(ThemeDirectoryStatus::Available(package))
                        if package.manifest().origin() == ThemeOrigin::BuiltinCopy(family)
                ),
                "{} 在设备号变化后应仍为内置副本",
                family.token()
            );
        }
        Ok(())
    }

    #[test]
    fn startup_preserves_existing_aline_as_installed() -> Result<(), Box<dyn std::error::Error>> {
        let system_dir = TestDirectory::create()?;
        let root = system_dir.0.join("Aline/themes");
        prepare_install_root(&root).map_err(|error| format!("{error:?}"))?;
        let existing = root.join("aline");
        fs::create_dir_all(existing.join("previews"))?;
        for (path, bytes) in
            theme_assets::copy_files(aline_app_core::ThemeFamily::Aline).ok_or("缺失资源")?
        {
            fs::write(existing.join(path), bytes)?;
        }
        let renderer = SvgRenderer::new(Arc::new(()));
        for intent in [ScanIntent::Startup, ScanIntent::Manual] {
            let scan = scan_themes(&root, intent, &renderer, &Cancellation::new())
                .map_err(|error| format!("{error:?}"))?;
            assert!(!scan.seeded.contains("aline"));
            assert!(
                matches!(scan.entries.get("aline"), Some(ThemeDirectoryStatus::Available(package)) if package.manifest().origin() == ThemeOrigin::Installed)
            );
        }
        Ok(())
    }

    #[test]
    fn startup_seeds_only_missing_builtin_copies_and_requires_reselection()
    -> Result<(), Box<dyn std::error::Error>> {
        let system_dir = TestDirectory::create()?;
        let root = system_dir.0.join("Aline/themes");
        prepare_install_root(&root).map_err(|error| format!("{error:?}"))?;
        let damaged = root.join("vue");
        fs::create_dir(&damaged)?;
        fs::write(damaged.join("theme.json"), b"broken")?;
        let renderer = SvgRenderer::new(Arc::new(()));
        let cancellation = Cancellation::new();
        let scan = |intent| {
            scan_themes(&root, intent, &renderer, &cancellation)
                .map_err(|error| format!("{error:?}"))
        };

        let first = scan(ScanIntent::Startup)?;
        assert_eq!(
            first.seeded,
            ["aline", "github", "notion", "feishu"]
                .map(str::to_owned)
                .into()
        );
        assert!(matches!(
            first.entries.get("vue"),
            Some(ThemeDirectoryStatus::Rejected(_))
        ));
        for family in theme_assets::FAMILIES {
            if first.seeded.contains(family.token()) {
                assert!(matches!(
                    first.entries.get(family.token()),
                    Some(ThemeDirectoryStatus::Available(package))
                        if package.manifest().origin() == ThemeOrigin::BuiltinCopy(family)
                ));
            }
        }
        assert_eq!(fs::read(damaged.join("theme.json"))?, b"broken");
        let mut settings = Settings::default();
        settings.appearance.installed_theme =
            InstalledThemeSelection::restore("github".to_owned(), false);

        fs::remove_dir_all(root.join("github"))?;
        let refreshed = scan(ScanIntent::Manual)?;
        assert!(!refreshed.entries.contains_key("github"));
        assert!(!root.join("github").exists());

        let restarted = scan(ScanIntent::Startup)?;
        assert_eq!(restarted.seeded, BTreeSet::from(["github".to_owned()]));
        let mut host = ThemeHost::new(Some(root));
        host.pending_scan = Some(CompletedScan {
            request: host.registry.begin_refresh().ok_or("未签发启动扫描代次")?,
            explicit: false,
            result: Ok(restarted),
        });
        assert!(matches!(
            host.settle_scan(false, &settings),
            Some(ScanOutcome::Adopted(Some("theme.selection_unavailable")))
        ));
        assert_eq!(host.lost_content.as_deref(), Some("github"));
        assert!(host.registry.select("github").is_some());
        Ok(())
    }
}
