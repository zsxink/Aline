//! Mermaid 的生效主题和导入入口。源文档及应用主题由各自的宿主所有者保管。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use aline_app_core::{AppearanceMode, DiagramColor as Choice, DiagramOverrides, Translator};
use aline_plugin::{CapabilityId, diagram_theme::DiagramTheme};
use aline_source::{AtomicFailureKind, Cancellation, DiskVersion, ExistingTarget, IoBudget};
use gpui::{Context, Menu, MenuItem, PathPromptOptions, SharedString, Task, Window};

use super::{
    NativeDocumentWindow,
    diagram_output::{DIAGRAM_COMMANDS, DiagramOutputAction},
};
use crate::render_worker::BuiltinDiagramTheme;

gpui::actions!(m4_diagram, [ImportDiagramTheme, DeleteDiagramTheme]);

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = m4_diagram, no_json)]
pub(super) struct SelectDiagramTheme(Choice);

struct ImportedTheme {
    name: String,
    json: Arc<[u8]>,
}

#[derive(Default)]
pub(super) struct DiagramSettings {
    imported: BTreeMap<String, ImportedTheme>,
    choice: Choice,
    task: Option<Task<()>>,
}

impl DiagramSettings {
    pub(super) fn importing(&self) -> bool {
        self.task.is_some()
    }

    pub(super) fn effective(
        &self,
        appearance: AppearanceMode,
    ) -> (BuiltinDiagramTheme, Option<Arc<[u8]>>) {
        match &self.choice {
            Choice::Light => (BuiltinDiagramTheme::Light, None),
            Choice::Dark => (BuiltinDiagramTheme::Dark, None),
            Choice::Custom(key) => match self.imported.get(key) {
                Some(theme) => (BuiltinDiagramTheme::Light, Some(theme.json.clone())),
                None => (following_theme(appearance), None),
            },
            Choice::FollowApp => (following_theme(appearance), None),
        }
    }

    pub(super) fn apply_preferences(&mut self, settings: &DiagramOverrides) {
        self.choice = settings.color.clone().unwrap_or_default();
    }

    pub(super) fn menu(&self, translator: &Translator) -> Menu {
        let mut items = self.options(translator);
        items.push(MenuItem::separator());
        items.extend(DIAGRAM_COMMANDS.map(|command| {
            MenuItem::action(
                super::preferences::label(translator, command.label_key()),
                DiagramOutputAction(command),
            )
        }));
        Menu::new(super::preferences::label(translator, "diagram.menu")).items(items)
    }

    pub(super) fn options(&self, translator: &Translator) -> Vec<MenuItem> {
        let text = |key| {
            translator
                .t(key)
                .map(SharedString::from)
                .unwrap_or_default()
        };
        let choice = |label, choice| {
            let checked = self.choice == choice;
            MenuItem::action(label, SelectDiagramTheme(choice)).checked(checked)
        };
        let mut items = vec![
            choice(text("diagram.follow"), Choice::FollowApp),
            choice(text("diagram.light"), Choice::Light),
            choice(text("diagram.dark"), Choice::Dark),
        ];
        items.extend(self.imported.iter().map(|(key, theme)| {
            choice(
                SharedString::from(theme.name.clone()),
                Choice::Custom(key.clone()),
            )
        }));
        items.extend([
            MenuItem::separator(),
            MenuItem::action(text("diagram.import"), ImportDiagramTheme)
                .disabled(self.task.is_some()),
            MenuItem::action(text("diagram.delete"), DeleteDiagramTheme)
                .disabled(!matches!(&self.choice, Choice::Custom(_))),
        ]);
        items
    }

    fn insert(&mut self, theme: ImportedTheme) -> Result<(), ImportError> {
        use std::collections::btree_map::Entry;
        match self.imported.entry(theme.name.to_lowercase()) {
            Entry::Occupied(_) => Err(ImportError::Duplicate),
            Entry::Vacant(entry) => {
                entry.insert(theme);
                Ok(())
            }
        }
    }

    #[cfg(test)]
    fn select(&mut self, choice: Choice) -> bool {
        if let Choice::Custom(key) = &choice
            && !self.imported.contains_key(key)
        {
            return false;
        }
        self.choice = choice;
        true
    }

    fn delete_selected(&mut self) -> bool {
        let Choice::Custom(key) = &self.choice else {
            return false;
        };
        let removed = self.imported.remove(key).is_some();
        self.choice = Choice::FollowApp;
        removed
    }
}

fn following_theme(appearance: AppearanceMode) -> BuiltinDiagramTheme {
    if appearance == AppearanceMode::Dark {
        BuiltinDiagramTheme::Dark
    } else {
        BuiltinDiagramTheme::Light
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ImportError {
    Read,
    Invalid,
    TooLarge,
    Duplicate,
}

impl ImportError {
    const fn key(self) -> &'static str {
        match self {
            Self::Read => "diagram.read_failed",
            Self::Invalid => "diagram.invalid",
            Self::TooLarge => "diagram.too_large",
            Self::Duplicate => "diagram.duplicate",
        }
    }
}

fn read_theme(path: &Path) -> Result<ImportedTheme, ImportError> {
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return Err(ImportError::Invalid);
    }
    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
        .ok_or(ImportError::Invalid)?;
    let target = ExistingTarget::observe(
        path,
        DiskVersion::initial(),
        IoBudget::new(DiagramTheme::MAX_BYTES),
        &Cancellation::new(),
    )
    .map_err(|error| match error.kind() {
        AtomicFailureKind::Budget { .. } => ImportError::TooLarge,
        _ => ImportError::Read,
    })?;
    let json = target.storage().bytes();
    DiagramTheme::parse(json).map_err(|_| ImportError::Invalid)?;
    Ok(ImportedTheme {
        name: name.to_owned(),
        json: Arc::from(json),
    })
}

impl NativeDocumentWindow {
    pub(super) fn select_diagram_theme(
        &mut self,
        action: &SelectDiagramTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .plugins
            .check_capability(CapabilityId::MERMAID)
            .is_err()
            || matches!(&action.0, Choice::Custom(key) if !self.diagram_settings.imported.contains_key(key))
        {
            return;
        }
        let mut candidate = self.preferences.settings().clone();
        candidate.diagram.color = Some(action.0.clone());
        self.save_preferences(candidate, window, cx);
    }

    pub(super) fn delete_diagram_theme(
        &mut self,
        _: &DeleteDiagramTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.check_capability(CapabilityId::MERMAID).is_ok()
            && self.diagram_settings.delete_selected()
        {
            let mut candidate = self.preferences.settings().clone();
            candidate.diagram.color = None;
            self.save_preferences(candidate, window, cx);
            self.state.feedback = Some("diagram.deleted");
            self.update_menu(cx);
            cx.notify();
        }
    }

    pub(super) fn import_diagram_theme(
        &mut self,
        _: &ImportDiagramTheme,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.diagram_settings.task.is_some()
            || self.dialog_task.is_some()
            || self.themes.importing()
            || self
                .plugins
                .check_capability(CapabilityId::MERMAID)
                .is_err()
            || self.state.open_blocked_by_composition()
        {
            return;
        }
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: self
                .copy
                .translator
                .t("diagram.import")
                .ok()
                .map(SharedString::from),
        });
        let generation = self.plugins.mermaid_generation();
        let executor = cx.background_executor().clone();
        self.diagram_settings.task = Some(cx.spawn(async move |weak, cx| {
            let result = match selection.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => Some(executor.spawn(async move { read_theme(&path) }).await),
                    None => None,
                },
                Ok(Ok(None)) => None,
                _ => Some(Err(ImportError::Read)),
            };
            let _ = weak.update(cx, |this, cx| {
                this.diagram_settings.task = None;
                if let Some(result) = result
                    && this.plugins.mermaid_generation() == generation
                    && this.plugins.check_capability(CapabilityId::MERMAID).is_ok()
                {
                    this.state.feedback = Some(
                        match result.and_then(|theme| this.diagram_settings.insert(theme)) {
                            Ok(()) => "diagram.imported",
                            Err(error) => error.key(),
                        },
                    );
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
        self.update_menu(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_leaves_choice_unchanged_and_deleting_active_theme_only_resets_diagrams()
    -> Result<(), ImportError> {
        let theme = |name: &str| ImportedTheme {
            name: name.to_owned(),
            json: Arc::from(b"{}".as_slice()),
        };
        let mut settings = DiagramSettings::default();
        assert_eq!(
            settings.effective(AppearanceMode::Sepia).0,
            BuiltinDiagramTheme::Light
        );
        assert!(settings.select(Choice::Dark));
        settings.insert(theme("测试主题"))?;
        settings.insert(theme("Example"))?;
        assert_eq!(
            settings.insert(theme("EXAMPLE")),
            Err(ImportError::Duplicate)
        );
        assert_eq!(
            settings.effective(AppearanceMode::Light),
            (BuiltinDiagramTheme::Dark, None)
        );
        assert!(settings.select(Choice::Custom("example".to_owned())));
        let light = settings.effective(AppearanceMode::Light);
        let dark = settings.effective(AppearanceMode::Dark);
        assert_eq!(light, dark);
        assert!(light.1.is_some());
        assert!(settings.delete_selected());
        assert!(!settings.select(Choice::Custom("example".to_owned())));
        assert_eq!(
            settings.effective(AppearanceMode::Dark),
            (BuiltinDiagramTheme::Dark, None)
        );
        assert!(settings.imported.contains_key("测试主题"));
        Ok(())
    }
}
