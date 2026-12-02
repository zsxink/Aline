//! 快捷键一览与关于使用独立的原生提示面板。

use gpui::{Context, Menu, MenuItem, PromptButton, PromptLevel, Window};

use super::{NativeDocumentWindow, label};

gpui::actions!(m4_settings, [ShowShortcuts, ShowAbout]);

pub(in crate::native_window) fn help_menu(translator: &aline_app_core::Translator) -> Menu {
    let mut items = vec![MenuItem::action(
        label(translator, "settings.shortcuts"),
        ShowShortcuts,
    )];
    if !cfg!(target_os = "macos") {
        items.push(MenuItem::action(
            label(translator, "settings.about"),
            ShowAbout,
        ));
    }
    Menu::new(label(translator, "settings.help")).items(items)
}

impl NativeDocumentWindow {
    pub(in crate::native_window) fn show_shortcuts(
        &mut self,
        _: &ShowShortcuts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let translator = &self.copy.translator;
        let key_suffix = if cfg!(target_os = "macos") {
            "mac"
        } else {
            "other"
        };
        let details = [
            "open", "save", "save_as", "close", "find", "undo", "redo", "cancel",
        ]
        .into_iter()
        .map(|action| {
            let keys = if action == "cancel" {
                label(translator, "settings.shortcut_keys_escape")
            } else {
                label(
                    translator,
                    &format!("settings.shortcut_keys_{key_suffix}_{action}"),
                )
            };
            format!(
                "{}    {keys}",
                label(translator, &format!("settings.shortcut_{action}"))
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
        self.show_information("settings.shortcuts", &details, window, cx);
    }

    pub(in crate::native_window) fn show_about(
        &mut self,
        _: &ShowAbout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let description = label(&self.copy.translator, "settings.about_description");
        self.show_information("settings.about", &description, window, cx);
    }

    fn show_information(
        &mut self,
        title_key: &str,
        details: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_unsettled_input()
            || self.state.open_blocked_by_composition()
            || window.has_active_prompt()
        {
            return;
        }
        let title = label(&self.copy.translator, title_key);
        let close = label(&self.copy.translator, "settings.close_dialog");
        let return_focus = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let response = window.prompt(
            PromptLevel::Info,
            &title,
            Some(details),
            &[PromptButton::new(close)],
            cx,
        );
        cx.spawn_in(window, async move |weak, cx| {
            let _ = response.await;
            let _ = weak.update_in(cx, |_, window, cx| return_focus.focus(window, cx));
        })
        .detach();
    }
}
