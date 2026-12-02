//! 原生窗口的主题扫描任务和唯一注册表。

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

use aline_app_core::{
    InstalledThemeSelection, Settings, Translator,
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
    ThemeDiscoveryError, ThemeImportCandidate, ThemeInstallError, ThemeInstallOutcome,
    ThemeRegistry, decode_theme_preview, prepare_install_root, read_theme_directory,
    scan_theme_directory,
};

use super::NativeDocumentWindow;

gpui::actions!(
    m4_theme,
    [RefreshThemes, OpenThemeDirectory, ImportThemePackage]
);

// 单窗口刷新在安装根枚举至多此数量的直接条目；单包另有其导入预算。
const MAX_SCAN_ENTRIES: usize = 512;

pub(super) struct ThemeHost {
    root: Option<PathBuf>,
    registry: ThemeRegistry,
    task: Option<Task<()>>,
    cancellation: Option<Cancellation>,
    importing: bool,
    // 持久化失败时仍保留本次会话已经观察到的失效。
    lost_content: Option<String>,
    lost_code: Option<String>,
    persist_reselections: bool,
    preview_task: Option<Task<()>>,
    preview_cancel: Option<Cancellation>,
    preview_request: Option<PreviewRequest>,
    preview: Option<Arc<RenderImage>>,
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
            cancellation: None,
            importing: false,
            lost_content: None,
            lost_code: None,
            persist_reselections: false,
            preview_task: None,
            preview_cancel: None,
            preview_request: None,
            preview: None,
        }
    }

    pub(super) fn importing(&self) -> bool {
        self.importing
    }

    pub(super) const fn generation(&self) -> u64 {
        self.registry.generation()
    }

    pub(super) fn installed_packages(&self) -> impl Iterator<Item = &ThemePackage> {
        self.registry.available()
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
                    .disabled(self.task.is_some()),
                MenuItem::action(text("theme.open_directory"), OpenThemeDirectory),
                MenuItem::action(text("theme.refresh"), RefreshThemes)
                    .disabled(self.task.is_some()),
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
    // 活跃主题包查询待阅读面按内容/代码主题分别取色接入（任务 4.5）。
    #[expect(dead_code, reason = "活跃主题包查询待任务 4.5 的阅读面取色接入")]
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

    #[expect(dead_code, reason = "活跃主题包查询待任务 4.5 的阅读面取色接入")]
    pub(super) fn active_code_package(&self) -> Option<&ThemePackage> {
        let settings = self.preferences.settings();
        if let Some(selection) = settings.highlight.installed_theme.as_ref() {
            return active_package(
                &self.themes.registry,
                Some(selection),
                self.themes.lost_code.as_deref(),
            );
        }
        if matches!(
            settings.highlight.code_theme,
            None | Some(aline_app_core::HighlightThemeChoice::FollowApp)
        ) {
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
            return;
        };
        if self.preferences.writing() {
            return;
        }
        let mut candidate = self.preferences.settings().clone();
        if candidate.appearance.installed_theme.as_ref() == Some(&selection) {
            self.themes.lost_content = None;
            cx.notify();
            return;
        }
        candidate.appearance.installed_theme = Some(selection);
        candidate.appearance.theme = None;
        self.save_preferences(candidate, window, cx);
    }

    pub(super) fn select_installed_code_theme(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selection) = self.themes.registry.select(id) else {
            return;
        };
        if self.preferences.writing() {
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
        }
        if previous.highlight.installed_theme != settings.highlight.installed_theme {
            self.themes.lost_code = None;
        }
    }

    pub(super) fn persist_theme_reselections(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.writing() || !std::mem::take(&mut self.themes.persist_reselections) {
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
            let bytes = files.remove(package.manifest().preview(mode))?;
            decode_theme_preview(&bytes, &renderer).ok()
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
        if self.themes.task.is_some()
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
                                let path = path.ok_or("theme.import_failed")?;
                                install_theme_package(&path, &root, &renderer, &cancellation)
                            })
                            .await,
                    )
                }
                Ok(Ok(None)) => None,
                _ => Some(Err("theme.import_failed")),
            };
            let _ = weak.update_in(cx, |this, window, cx| {
                this.themes.task = None;
                this.themes.cancellation = None;
                this.themes.importing = false;
                if let Some(result) = result {
                    let (notice, refresh) = match result {
                        Ok(ThemeInstallOutcome::Published(package)) => {
                            if this.themes.registry.apply_install(request, package) {
                                this.themes.invalidate_preview();
                                ("theme.imported", false)
                            } else {
                                ("theme.import_uncertain", true)
                            }
                        }
                        Ok(ThemeInstallOutcome::PublishedUncertain) => {
                            ("theme.import_uncertain", true)
                        }
                        Ok(ThemeInstallOutcome::RegistryRejected) => ("theme.import_failed", false),
                        Err(key) => (key, false),
                    };
                    this.state.feedback = Some(notice);
                    if refresh {
                        this.start_theme_scan(false, window, cx);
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
            self.state.feedback = Some("theme.directory_unavailable");
            cx.notify();
        }
    }

    pub(super) fn refresh_themes(
        &mut self,
        _: &RefreshThemes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_theme_scan(true, window, cx);
    }

    pub(super) fn start_theme_scan(
        &mut self,
        explicit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.themes.task.is_some() {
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
        let worker = cx.background_executor().spawn(async move {
            let result = scan_theme_directory(
                &root,
                MAX_SCAN_ENTRIES,
                &renderer,
                |_| ThemeOrigin::Installed,
                || cancellation.is_cancelled(),
            );
            match result {
                Err(ThemeDiscoveryError::Disk(ThemeInstallError::Io(ErrorKind::NotFound))) => {
                    Ok(Default::default())
                }
                other => other,
            }
        });
        self.themes.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = worker.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.themes.task = None;
                this.themes.cancellation = None;
                let notice = match result {
                    Ok(entries) => {
                        let settings = this.preferences.settings();
                        let mut selections = [
                            settings.appearance.installed_theme.clone(),
                            settings.highlight.installed_theme.clone(),
                        ];
                        let previous = selections.clone();
                        if this
                            .themes
                            .registry
                            .apply_refresh(request, entries, &mut selections)
                        {
                            this.themes.invalidate_preview();
                        }
                        let lost = selections != previous;
                        if lost {
                            if let Some(content) =
                                lost_selection(previous[0].as_ref(), selections[0].as_ref())
                            {
                                this.themes.lost_content = Some(content);
                            }
                            if let Some(code) =
                                lost_selection(previous[1].as_ref(), selections[1].as_ref())
                            {
                                this.themes.lost_code = Some(code);
                            }
                            this.themes.persist_reselections = true;
                            this.persist_theme_reselections(window, cx);
                        }
                        if selections
                            .iter()
                            .flatten()
                            .any(InstalledThemeSelection::needs_reselection)
                        {
                            Some("theme.selection_unavailable")
                        } else if this.themes.registry.diagnostics().is_empty() {
                            explicit.then_some("theme.refreshed")
                        } else {
                            Some("theme.refresh_partial")
                        }
                    }
                    Err(_) => Some("theme.refresh_failed"),
                };
                if notice.is_some() {
                    this.state.feedback = notice;
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
        self.update_menu(cx);
    }
}

#[expect(dead_code, reason = "活跃主题包查询待任务 4.5 的阅读面取色接入")]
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
    renderer: &SvgRenderer,
    cancellation: &Cancellation,
) -> Result<ThemeInstallOutcome<ThemePackage>, &'static str> {
    let source = ExistingTarget::observe(
        path,
        DiskVersion::initial(),
        IoBudget::new(MAX_THEME_ZIP_BYTES),
        cancellation,
    )
    .map_err(|_| "theme.import_failed")?;
    let candidate = ThemeImportCandidate::validate(source.storage().bytes(), renderer, || {
        cancellation.is_cancelled()
    })
    .map_err(|_| "theme.import_invalid")?;
    if !candidate.package().manifest().fonts().is_empty() {
        return Err("theme.import_font_unavailable");
    }
    if cancellation.is_cancelled() {
        return Err("theme.import_failed");
    }
    prepare_install_root(root).map_err(|_| "theme.directory_unavailable")?;
    candidate
        .publish_without_fonts(
            root,
            || cancellation.is_cancelled(),
            |package| Some(package.clone()),
        )
        .map_err(|error| match error {
            ThemeInstallError::Conflict => "theme.import_conflict",
            _ => "theme.import_failed",
        })
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink, sync::Arc, time::SystemTime};

    use super::*;

    #[test]
    fn theme_import_validates_before_creating_and_never_replaces_an_install()
    -> Result<(), Box<dyn std::error::Error>> {
        struct TestDirectory(PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let system_dir = TestDirectory(fs::canonicalize(std::env::temp_dir())?.join(format!(
            "aline-theme-host-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_nanos(),
        )));
        fs::create_dir(&system_dir.0)?;
        let root = system_dir.0.join("Aline/themes");
        let input = system_dir.0.join("theme.zip");
        let renderer = SvgRenderer::new(Arc::new(()));
        let cancellation = Cancellation::new();
        let install = || install_theme_package(&input, &root, &renderer, &cancellation);

        fs::write(&input, b"invalid")?;
        assert!(matches!(install(), Err("theme.import_invalid")));
        assert!(!root.exists());

        let valid = include_bytes!("../../../../scripts/fixtures/m4-v04-v06/minimal-theme.zip");
        fs::write(&input, valid)?;
        let alias_target = system_dir.0.join("other");
        fs::create_dir(&alias_target)?;
        symlink(&alias_target, system_dir.0.join("Aline"))?;
        assert!(matches!(install(), Err("theme.directory_unavailable")));
        assert!(!alias_target.join("themes").exists());
        fs::remove_file(system_dir.0.join("Aline"))?;

        assert!(matches!(install(), Ok(ThemeInstallOutcome::Published(_))));
        let manifest = root.join("simple-note/theme.json");
        let original = fs::read(&manifest)?;
        assert!(matches!(install(), Err("theme.import_conflict")));
        assert_eq!(fs::read(manifest)?, original);
        assert_eq!(fs::read_dir(root)?.count(), 1);
        Ok(())
    }
}
