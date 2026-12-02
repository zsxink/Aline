//! 设置页和状态栏的主题选择共用全局设置，预览只改变局部界面状态。

use std::sync::Arc;

use aline_app_core::{AppearanceMode, Section, ThemeFamily, theme::ThemeMode};
use gpui::{
    AnyElement, Context, FocusHandle, Image, ImageFormat, ImageSource, KeyDownEvent, ObjectFit,
    SharedString, Window, div, img, prelude::*, px, rgb,
};

use super::{NativeDocumentWindow, label, settings_button};
use crate::native_window::{theme_assets, tokens};

const MODES: [(AppearanceMode, &str); 4] = [
    (AppearanceMode::FollowSystem, "settings.follow_system"),
    (AppearanceMode::Light, "settings.light"),
    (AppearanceMode::Dark, "settings.dark"),
    (AppearanceMode::Sepia, "settings.sepia"),
];

const FAMILIES: [(ThemeFamily, &str, &str); 4] = [
    (
        ThemeFamily::GitHub,
        "settings.github",
        "theme.description_github",
    ),
    (
        ThemeFamily::Notion,
        "settings.notion",
        "theme.description_notion",
    ),
    (ThemeFamily::Vue, "settings.vue", "theme.description_vue"),
    (
        ThemeFamily::Feishu,
        "settings.feishu",
        "theme.description_feishu",
    ),
];

#[derive(Clone, Debug)]
enum PreviewTheme {
    Bundled(ThemeFamily),
    Installed(String),
}

pub(super) struct ThemePreview {
    theme: PreviewTheme,
    name: SharedString,
    mode: ThemeMode,
    focus: FocusHandle,
    return_focus: FocusHandle,
}

#[derive(Default)]
pub(super) struct AppearanceControls {
    pub(super) quick_open: bool,
    preview: Option<ThemePreview>,
    images: [[Option<Arc<Image>>; 3]; 4],
}

impl AppearanceControls {
    pub(super) fn new() -> Self {
        Self {
            images: FAMILIES.map(|(family, _, _)| {
                ThemeMode::ALL.map(|mode| {
                    theme_assets::preview(family, mode)
                        .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec())))
                })
            }),
            ..Self::default()
        }
    }

    fn image(&self, family: ThemeFamily, mode: ThemeMode) -> Option<ImageSource> {
        let family_index = match family {
            ThemeFamily::GitHub => 0,
            ThemeFamily::Notion => 1,
            ThemeFamily::Vue => 2,
            ThemeFamily::Feishu => 3,
        };
        let mode_index = match mode {
            ThemeMode::Light => 0,
            ThemeMode::Dark => 1,
            ThemeMode::Sepia => 2,
        };
        self.images[family_index][mode_index]
            .clone()
            .map(Into::into)
    }
}

impl NativeDocumentWindow {
    pub(super) fn resolved_theme_mode(&self) -> ThemeMode {
        match self.content_plugins.app_mode {
            AppearanceMode::FollowSystem | AppearanceMode::Light => ThemeMode::Light,
            AppearanceMode::Dark => ThemeMode::Dark,
            AppearanceMode::Sepia => ThemeMode::Sepia,
        }
    }

    fn render_mode_options(&self, cx: &mut Context<Self>) -> gpui::Div {
        let effective = self.preferences.settings().effective().appearance;
        let translator = &self.copy.translator;
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(MODES.map(|(mode, key)| {
                settings_button(
                    &self.appearance,
                    key,
                    label(translator, key),
                    Some(effective.mode == mode),
                    cx.listener(move |this, _, window, cx| {
                        let mut candidate = this.preferences.settings().clone();
                        candidate.appearance.mode = Some(mode);
                        this.save_preferences(candidate, window, cx);
                    }),
                )
            }))
    }

    pub(super) fn render_appearance_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let translator = &self.copy.translator;
        let mode = self.resolved_theme_mode();
        let theme = self.preferences.settings().effective().appearance.theme;
        let installed = self
            .preferences
            .settings()
            .appearance
            .installed_theme
            .is_some();
        div()
            .id("appearance-settings")
            .mt_6()
            .pt_5()
            .border_t_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .child(
                div()
                    .text_xl()
                    .child(label(translator, "settings.appearance")),
            )
            .child(div().mt_2().child(self.render_mode_options(cx)))
            .child(div().mt_3().child(label(translator, "theme.menu")))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .children(FAMILIES.map(|(family, key, description)| {
                        let title = label(translator, key);
                        let description = label(translator, description);
                        let preview = self.preferences.appearance_controls.image(family, mode);
                        let open_name = title.clone();
                        let preview_label = theme_preview_label(translator, &title);
                        div()
                            .id(key)
                            .flex()
                            .flex_col()
                            .w(px(194.))
                            .p_2()
                            .gap_1()
                            .border_1()
                            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
                            .rounded_md()
                            .child(settings_button(
                                &self.appearance,
                                "select-theme",
                                title,
                                Some(!installed && theme == family),
                                cx.listener(move |this, _, window, cx| {
                                    this.select_bundled_theme(family, window, cx)
                                }),
                            ))
                            .child(
                                settings_button(
                                    &self.appearance,
                                    "preview-theme",
                                    if preview.is_some() {
                                        SharedString::default()
                                    } else {
                                        label(translator, "theme.preview")
                                    },
                                    None,
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_theme_preview(
                                            PreviewTheme::Bundled(family),
                                            open_name.clone(),
                                            window,
                                            cx,
                                        )
                                    }),
                                )
                                .aria_label(preview_label)
                                .when_some(
                                    preview,
                                    |button, image| {
                                        button.h(px(98.)).p_0().child(
                                            img(image).size_full().object_fit(ObjectFit::Contain),
                                        )
                                    },
                                ),
                            )
                            .child(div().text_sm().child(label(translator, "theme.bundled")))
                            .child(theme_description(description))
                    }))
                    .children(self.themes.installed_packages().map(|package| {
                        let manifest = package.manifest();
                        let id = manifest.id().to_owned();
                        let preview_id = id.clone();
                        let title = SharedString::from(manifest.name().to_owned());
                        let preview_title = title.clone();
                        let selected = self
                            .preferences
                            .settings()
                            .appearance
                            .installed_theme
                            .as_ref()
                            .is_some_and(|selection| selection.id() == id);
                        let image = self
                            .themes
                            .installed_preview(&id, mode)
                            .cloned()
                            .map(ImageSource::Render);
                        div()
                            .id(SharedString::from(id.clone()))
                            .flex()
                            .flex_col()
                            .w(px(194.))
                            .p_2()
                            .gap_1()
                            .border_1()
                            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
                            .rounded_md()
                            .child(settings_button(
                                &self.appearance,
                                "select-installed-theme",
                                title.clone(),
                                Some(selected),
                                cx.listener(move |this, _, window, cx| {
                                    this.select_installed_theme(&id, window, cx)
                                }),
                            ))
                            .child(
                                settings_button(
                                    &self.appearance,
                                    "preview-installed-theme",
                                    if image.is_some() {
                                        SharedString::default()
                                    } else {
                                        label(translator, "theme.preview")
                                    },
                                    None,
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_theme_preview(
                                            PreviewTheme::Installed(preview_id.clone()),
                                            preview_title.clone(),
                                            window,
                                            cx,
                                        )
                                    }),
                                )
                                .aria_label(theme_preview_label(translator, &title))
                                .when_some(
                                    image,
                                    |button, image| {
                                        button.h(px(98.)).p_0().child(
                                            img(image).size_full().object_fit(ObjectFit::Contain),
                                        )
                                    },
                                ),
                            )
                            .child(div().text_sm().child(label(translator, "theme.installed")))
                            .child(theme_description(SharedString::from(
                                manifest.description().to_owned(),
                            )))
                    })),
            )
            .child(self.render_theme_tools(cx))
            .children(self.theme_notice())
            .child(self.reset_button(Section::Appearance, cx))
            .into_any_element()
    }

    fn select_bundled_theme(
        &mut self,
        family: ThemeFamily,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut candidate = self.preferences.settings().clone();
        candidate.appearance.theme = Some(family);
        candidate.appearance.installed_theme = None;
        self.preferences.appearance_controls.quick_open = false;
        self.save_preferences(candidate, window, cx);
    }

    // 快捷外观切换待工具栏接入（任务 5.5）。
    #[expect(dead_code, reason = "快捷外观切换待任务 5.5 的工具栏接入调用")]
    pub(in crate::native_window) fn render_quick_appearance(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let translator = &self.copy.translator;
        let resolved = match self.resolved_theme_mode() {
            ThemeMode::Light => "settings.light",
            ThemeMode::Dark => "settings.dark",
            ThemeMode::Sepia => "settings.sepia",
        };
        let open = self.preferences.appearance_controls.quick_open;
        Some(
            div()
                .id("appearance-status-controls")
                .flex()
                .items_center()
                .gap_2()
                .child(div().child(label(translator, resolved)))
                .child(settings_button(
                    &self.appearance,
                    "quick-theme",
                    label(translator, "theme.menu"),
                    Some(open),
                    cx.listener(|this, _, _, cx| {
                        this.preferences.appearance_controls.quick_open =
                            !this.preferences.appearance_controls.quick_open;
                        cx.notify();
                    }),
                ))
                .into_any_element(),
        )
    }

    #[expect(dead_code, reason = "快捷外观切换待任务 5.5 的工具栏接入调用")]
    pub(in crate::native_window) fn render_quick_appearance_options(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.preferences.appearance_controls.quick_open.then(|| {
            let translator = &self.copy.translator;
            let settings = self.preferences.settings();
            let theme = settings.effective().appearance.theme;
            let installed = settings.appearance.installed_theme.is_some();
            div()
                .id("quick-theme-options")
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
                .flex()
                .flex_wrap()
                .gap_2()
                .child(self.render_mode_options(cx))
                .children(FAMILIES.map(|(family, key, _)| {
                    settings_button(
                        &self.appearance,
                        key,
                        label(translator, key),
                        Some(!installed && family == theme),
                        cx.listener(move |this, _, window, cx| {
                            this.select_bundled_theme(family, window, cx)
                        }),
                    )
                }))
                .children(self.themes.installed_packages().map(|package| {
                    let manifest = package.manifest();
                    let id = manifest.id().to_owned();
                    let selected = settings
                        .appearance
                        .installed_theme
                        .as_ref()
                        .is_some_and(|selection| selection.id() == id);
                    settings_button(
                        &self.appearance,
                        "quick-installed-theme",
                        SharedString::from(manifest.name().to_owned()),
                        Some(selected),
                        cx.listener(move |this, _, window, cx| {
                            this.preferences.appearance_controls.quick_open = false;
                            this.select_installed_theme(&id, window, cx);
                        }),
                    )
                    .id(SharedString::from(manifest.id().to_owned()))
                }))
                .into_any_element()
        })
    }

    fn open_theme_preview(
        &mut self,
        theme: PreviewTheme,
        name: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = &self.preferences.page else {
            return;
        };
        let return_focus = window.focused(cx).unwrap_or_else(|| page.focus.clone());
        let focus = cx.focus_handle().tab_stop(true);
        focus.focus(window, cx);
        let mode = self.resolved_theme_mode();
        if let PreviewTheme::Installed(id) = &theme {
            self.load_installed_theme_preview(id, mode, window, cx);
        }
        self.preferences.appearance_controls.preview = Some(ThemePreview {
            theme,
            name,
            mode,
            focus,
            return_focus,
        });
        cx.notify();
    }

    pub(super) fn close_theme_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(preview) = self.preferences.appearance_controls.preview.take() else {
            return false;
        };
        preview.return_focus.focus(window, cx);
        cx.notify();
        true
    }

    fn step_theme_preview(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = &mut self.preferences.appearance_controls.preview else {
            return;
        };
        preview.mode = match (preview.mode, forward) {
            (ThemeMode::Light, true) | (ThemeMode::Sepia, false) => ThemeMode::Dark,
            (ThemeMode::Dark, true) | (ThemeMode::Light, false) => ThemeMode::Sepia,
            (ThemeMode::Sepia, true) | (ThemeMode::Dark, false) => ThemeMode::Light,
        };
        if let PreviewTheme::Installed(id) = &preview.theme {
            let id = id.clone();
            let mode = preview.mode;
            self.load_installed_theme_preview(&id, mode, window, cx);
        }
        cx.notify();
    }

    pub(super) fn render_theme_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let preview = self.preferences.appearance_controls.preview.as_ref()?;
        let translator = &self.copy.translator;
        let image = match &preview.theme {
            PreviewTheme::Bundled(family) => self
                .preferences
                .appearance_controls
                .image(*family, preview.mode),
            PreviewTheme::Installed(id) => self
                .themes
                .installed_preview(id, preview.mode)
                .cloned()
                .map(ImageSource::Render),
        };
        let mode = match preview.mode {
            ThemeMode::Light => "settings.light",
            ThemeMode::Dark => "settings.dark",
            ThemeMode::Sepia => "settings.sepia",
        };
        Some(
            div()
                .id("theme-preview-dialog")
                .key_context("M4Preferences")
                .track_focus(&preview.focus)
                .size_full()
                .p_6()
                .flex()
                .flex_col()
                .gap_3()
                .bg(rgb(self.appearance.chrome("surface", tokens::SURFACE)))
                .text_color(rgb(self.appearance.chrome("text", tokens::TEXT)))
                .on_action(
                    cx.listener(|this, _: &super::ClosePreferences, window, cx| {
                        this.close_theme_preview(window, cx);
                    }),
                )
                .on_action(cx.listener(|_, _: &super::FocusNext, window, cx| window.focus_next(cx)))
                .on_action(
                    cx.listener(|_, _: &super::FocusPrevious, window, cx| window.focus_prev(cx)),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let forward = match event.keystroke.key.as_str() {
                        "left" => false,
                        "right" => true,
                        _ => return,
                    };
                    this.step_theme_preview(forward, window, cx);
                    cx.stop_propagation();
                }))
                .child(div().text_xl().child(preview.name.clone()))
                .child(label(translator, mode))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(settings_button(
                            &self.appearance,
                            "previous-preview",
                            label(translator, "theme.preview_previous"),
                            None,
                            cx.listener(|this, _, window, cx| {
                                this.step_theme_preview(false, window, cx)
                            }),
                        ))
                        .child(settings_button(
                            &self.appearance,
                            "next-preview",
                            label(translator, "theme.preview_next"),
                            None,
                            cx.listener(|this, _, window, cx| {
                                this.step_theme_preview(true, window, cx)
                            }),
                        ))
                        .child(settings_button(
                            &self.appearance,
                            "close-preview",
                            label(translator, "theme.preview_back"),
                            None,
                            cx.listener(|this, _, window, cx| {
                                this.close_theme_preview(window, cx);
                            }),
                        )),
                )
                .when_some(image, |panel, image| {
                    panel.child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(img(image).size_full().object_fit(ObjectFit::Contain)),
                    )
                })
                .into_any_element(),
        )
    }
}

fn theme_preview_label(translator: &aline_app_core::Translator, title: &str) -> SharedString {
    translator
        .t_with("theme.preview_named", &[("theme", title)])
        .map(Into::into)
        .unwrap_or_default()
}

fn theme_description(description: SharedString) -> gpui::Stateful<gpui::Div> {
    div()
        .id("theme-description")
        .focusable()
        .tab_stop(true)
        .text_sm()
        .line_clamp(5)
        .hover(|style| style.line_clamp(usize::MAX))
        .focus(|style| style.line_clamp(usize::MAX))
        .aria_label(description.clone())
        .child(description)
}
