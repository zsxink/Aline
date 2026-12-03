//! 快捷键一览与关于使用独立的原生提示面板。

use gpui::{Action, Context, KeyContext, Menu, MenuItem, PromptButton, PromptLevel, Window};

use super::{ClosePreferences, NativeDocumentWindow, OpenPreferences, label};
use crate::native_window::{
    CancelNavigation, CancelSaveWait, CloseDocument, Copy, Cut, FocusNext, FocusPrevious,
    OpenDocument, OpenFind, Paste, PastePlain, Redo, SaveAs, SaveDocument, SelectAll, Undo,
    markdown_commands,
};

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
        let window_actions: &[(&str, &dyn Action)] = &[
            ("action.open", &OpenDocument),
            ("action.save", &SaveDocument),
            ("action.save_as", &SaveAs),
            ("action.close_document", &CloseDocument),
            ("settings.menu", &OpenPreferences),
            ("action.find", &OpenFind),
            ("action.cancel_save_wait", &CancelSaveWait),
            ("settings.shortcut_cancel", &CancelNavigation),
        ];
        let editor_actions: &[(&str, &dyn Action)] = &[
            ("action.undo", &Undo),
            ("action.redo", &Redo),
            ("action.cut", &Cut),
            ("action.copy", &Copy),
            ("action.paste", &Paste),
            ("action.paste_plain", &PastePlain),
            ("action.select_all", &SelectAll),
            ("action.bold", &markdown_commands::Bold),
            ("action.italic", &markdown_commands::Italic),
            ("action.link", &markdown_commands::Link),
        ];
        let preferences_actions: &[(&str, &dyn Action)] = &[
            ("settings.close_preferences", &ClosePreferences),
            ("settings.focus_next", &FocusNext),
            ("settings.focus_previous", &FocusPrevious),
        ];
        let window_ref = &*window;
        let details = [
            ("M1Window", window_actions),
            ("M2Editor", editor_actions),
            ("M4Preferences", preferences_actions),
        ]
        .into_iter()
        .filter_map(|(context, actions)| Some((KeyContext::parse(context).ok()?, actions)))
        .flat_map(|(context, actions)| {
            actions.iter().filter_map(move |(key, action)| {
                let binding = window_ref
                    .highest_precedence_binding_for_action_in_context(*action, context.clone())?;
                let keys = binding
                    .keystrokes()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
                Some(format!("{}    {keys}", label(translator, key)))
            })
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
        let translator = &self.copy.translator;
        let description = label(translator, "settings.about_description");
        let version = translator
            .t_with(
                "settings.about_version",
                &[("version", env!("CARGO_PKG_VERSION"))],
            )
            .unwrap_or_default();
        self.show_information(
            "settings.about",
            &format!("{description}\n{version}"),
            window,
            cx,
        );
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
            &[PromptButton::cancel(close)],
            cx,
        );
        cx.spawn_in(window, async move |weak, cx| {
            let _ = response.await;
            let _ = weak.update_in(cx, |_, window, cx| return_focus.focus(window, cx));
        })
        .detach();
    }
}
