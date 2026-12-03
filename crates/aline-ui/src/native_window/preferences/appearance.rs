//! 设置页和状态栏的主题选择共用全局设置，预览只改变局部界面状态。

use std::{collections::BTreeMap, sync::Arc};

use aline_app_core::{
    AppearanceMode, Section, ThemeFamily,
    theme::{ThemeMode, ThemeOrigin},
};
use gpui::{
    AnyElement, Context, FocusHandle, Image, ImageFormat, ImageSource, KeyDownEvent, MouseButton,
    ObjectFit, SharedString, Window, div, img, prelude::*, px, rgb,
};

use super::{NativeDocumentWindow, label, settings_button};
use crate::native_window::{geometry::STATUSBAR_HEIGHT, theme_assets, tokens};

/// 外观模式选择的文案键。状态栏标签与设置页选中项共用同一映射，
/// 两处不可能显示不同的选择。
const fn appearance_mode_key(mode: AppearanceMode) -> &'static str {
    match mode {
        AppearanceMode::FollowSystem => "settings.follow_system",
        AppearanceMode::Light => "settings.light",
        AppearanceMode::Dark => "settings.dark",
        AppearanceMode::Sepia => "settings.sepia",
    }
}

const MODES: [(AppearanceMode, &str); 4] = [
    (
        AppearanceMode::FollowSystem,
        appearance_mode_key(AppearanceMode::FollowSystem),
    ),
    (
        AppearanceMode::Light,
        appearance_mode_key(AppearanceMode::Light),
    ),
    (
        AppearanceMode::Dark,
        appearance_mode_key(AppearanceMode::Dark),
    ),
    (
        AppearanceMode::Sepia,
        appearance_mode_key(AppearanceMode::Sepia),
    ),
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

struct QuickAppearance {
    focus: FocusHandle,
    return_focus: FocusHandle,
}

#[derive(Default)]
pub(super) struct AppearanceControls {
    quick: Option<QuickAppearance>,
    preview: Option<ThemePreview>,
    bundled_preview_focus: BTreeMap<&'static str, FocusHandle>,
    installed_preview_focus: BTreeMap<String, FocusHandle>,
    preview_focus_generation: Option<u64>,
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
                        if this.preferences.writing() {
                            return;
                        }
                        this.dismiss_quick_appearance(window, cx);
                        let mut candidate = this.preferences.settings().clone();
                        candidate.select_appearance_mode(mode);
                        this.save_preferences(candidate, window, cx);
                    }),
                )
            }))
    }

    pub(super) fn prepare_theme_preview_focus(&mut self, cx: &mut Context<Self>) {
        let controls = &mut self.preferences.appearance_controls;
        for (family, _, _) in FAMILIES {
            controls
                .bundled_preview_focus
                .entry(family.token())
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        let generation = self.themes.generation();
        if controls.preview_focus_generation == Some(generation) {
            return;
        }
        controls.preview_focus_generation = Some(generation);
        let mut previous = std::mem::take(&mut controls.installed_preview_focus);
        controls.installed_preview_focus = self
            .themes
            .installed_packages()
            .map(|package| {
                let id = package.manifest().id();
                let focus = previous
                    .remove(id)
                    .unwrap_or_else(|| cx.focus_handle().tab_stop(true));
                (id.to_owned(), focus)
            })
            .collect();
    }

    pub(super) fn render_appearance_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let translator = &self.copy.translator;
        let mode = self.resolved_theme_mode();
        let theme = self.preferences.settings().effective().appearance.theme;
        let installed = self
            .active_content_package()
            .map(|package| package.manifest().id());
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
                                Some(installed.is_none() && theme == family),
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
                                .when_some(
                                    self.preferences
                                        .appearance_controls
                                        .bundled_preview_focus
                                        .get(family.token()),
                                    |button, focus| button.track_focus(focus),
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
                        let select_id = id.clone();
                        let title = SharedString::from(manifest.name().to_owned());
                        let preview_title = title.clone();
                        let selected = installed == Some(id.as_str());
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
                                    this.select_installed_theme(&select_id, window, cx)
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
                                .when_some(
                                    self.preferences
                                        .appearance_controls
                                        .installed_preview_focus
                                        .get(&id),
                                    |button, focus| button.track_focus(focus),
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
                            .child(div().text_sm().child(label(
                                translator,
                                installed_theme_status(manifest.origin()),
                            )))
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
        if self.preferences.writing() {
            return;
        }
        let mut candidate = self.preferences.settings().clone();
        candidate.select_theme_family(family);
        self.dismiss_quick_appearance(window, cx);
        self.save_preferences(candidate, window, cx);
    }

    pub(in crate::native_window) fn render_quick_appearance(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let translator = &self.copy.translator;
        let selected = status_appearance_key(self.preferences.settings());
        let open = self.preferences.appearance_controls.quick.is_some();
        div()
            .id("appearance-status-controls")
            .flex()
            .items_center()
            .gap_2()
            .child(div().child(label(translator, selected)))
            .child(
                settings_button(
                    &self.appearance,
                    "quick-theme",
                    label(translator, "theme.menu"),
                    Some(open),
                    cx.listener(|this, _, window, cx| {
                        if !this.dismiss_quick_appearance(window, cx) {
                            let return_focus =
                                window.focused(cx).unwrap_or_else(|| this.focus.clone());
                            let focus = cx.focus_handle();
                            focus.focus(window, cx);
                            this.preferences.appearance_controls.quick = Some(QuickAppearance {
                                focus,
                                return_focus,
                            });
                            cx.notify();
                        }
                    }),
                )
                .h(px(24.)),
            )
            .into_any_element()
    }

    pub(in crate::native_window) fn dismiss_quick_appearance(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(quick) = self.preferences.appearance_controls.quick.take() else {
            return false;
        };
        quick.return_focus.focus(window, cx);
        cx.notify();
        true
    }

    pub(in crate::native_window) fn move_quick_appearance_focus(
        &mut self,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(quick) = &self.preferences.appearance_controls.quick else {
            return false;
        };
        if backward {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        if !quick.focus.contains_focused(window, cx) {
            self.preferences.appearance_controls.quick = None;
            cx.notify();
        }
        true
    }

    pub(in crate::native_window) fn render_quick_appearance_options(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let quick = self.preferences.appearance_controls.quick.as_ref()?;
        let translator = &self.copy.translator;
        let theme = self.preferences.settings().effective().appearance.theme;
        let installed = self
            .active_content_package()
            .map(|package| package.manifest().id());
        let viewport = window.viewport_size();
        let panel = div()
            .id("quick-theme-options")
            .track_focus(&quick.focus)
            .tab_group()
            .tab_stop(false)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let backward = match event.keystroke.key.as_str() {
                    "up" | "left" => true,
                    "down" | "right" => false,
                    _ => return,
                };
                this.move_quick_appearance_focus(backward, window, cx);
                cx.stop_propagation();
            }))
            .absolute()
            .right_2()
            .bottom(px(STATUSBAR_HEIGHT))
            .w(px(340.).min((viewport.width - px(16.)).max(px(1.))))
            .max_h(px(260.).min((viewport.height - px(STATUSBAR_HEIGHT)).max(px(1.))))
            .overflow_y_scroll()
            .occlude()
            .rounded_md()
            .bg(rgb(self.appearance.chrome("surface", tokens::SURFACE)))
            .text_color(rgb(self.appearance.chrome("text", tokens::TEXT)))
            .px_3()
            .py_2()
            .border_1()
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
                    Some(installed.is_none() && family == theme),
                    cx.listener(move |this, _, window, cx| {
                        this.select_bundled_theme(family, window, cx)
                    }),
                )
            }))
            .children(self.themes.installed_packages().map(|package| {
                let manifest = package.manifest();
                let id = manifest.id().to_owned();
                let selected = installed == Some(id.as_str());
                let name = match manifest.origin() {
                    ThemeOrigin::BuiltinCopy(_) => SharedString::from(format!(
                        "{} · {}",
                        manifest.name(),
                        label(translator, "theme.builtin_copy"),
                    )),
                    _ => SharedString::from(manifest.name().to_owned()),
                };
                settings_button(
                    &self.appearance,
                    "quick-installed-theme",
                    name,
                    Some(selected),
                    cx.listener(move |this, _, window, cx| {
                        if this.preferences.writing() {
                            return;
                        }
                        this.dismiss_quick_appearance(window, cx);
                        this.select_installed_theme(&id, window, cx);
                    }),
                )
                .id(SharedString::from(manifest.id().to_owned()))
            }));
        Some(
            div()
                .absolute()
                .inset_0()
                .child(div().absolute().inset_0().occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.dismiss_quick_appearance(window, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(panel)
                .into_any_element(),
        )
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
        let controls = &self.preferences.appearance_controls;
        let return_focus = match &theme {
            PreviewTheme::Bundled(family) => controls.bundled_preview_focus.get(family.token()),
            PreviewTheme::Installed(id) => controls.installed_preview_focus.get(id),
        }
        .cloned()
        .unwrap_or_else(|| page.focus.clone());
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

    pub(in crate::native_window) fn refresh_open_theme_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ThemePreview {
            theme: PreviewTheme::Installed(id),
            mode,
            ..
        }) = &self.preferences.appearance_controls.preview
        else {
            return;
        };
        if self
            .themes
            .installed_packages()
            .any(|package| package.manifest().id() == id)
        {
            let (id, mode) = (id.clone(), *mode);
            self.load_installed_theme_preview(&id, mode, window, cx);
        } else {
            self.preferences.appearance_controls.preview = None;
            if let Some(page) = &self.preferences.page {
                page.focus.focus(window, cx);
            }
            cx.notify();
        }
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

fn installed_theme_status(origin: ThemeOrigin) -> &'static str {
    match origin {
        ThemeOrigin::Bundled(_) => "theme.bundled",
        ThemeOrigin::BuiltinCopy(_) => "theme.builtin_copy",
        ThemeOrigin::Installed => "theme.installed",
    }
}

/// 状态栏外观标签的文案键：与设置页标记为选中的是同一选择。
///
/// 跟随系统时显示“随系统”，不显示已解析的白天/夜间/护眼，避免两处状态不一致。
fn status_appearance_key(settings: &aline_app_core::Settings) -> &'static str {
    appearance_mode_key(settings.effective().appearance.mode)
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

#[cfg(test)]
mod tests {
    use super::*;
    use aline_app_core::Settings;

    #[test]
    fn status_bar_label_shows_the_same_selection_as_the_settings_page() {
        // 首次启动为跟随系统：状态栏显示“随系统”，不得显示已解析的白天。
        let mut settings = Settings::default();
        assert_eq!(
            settings.effective().appearance.mode,
            AppearanceMode::FollowSystem
        );
        assert_eq!(status_appearance_key(&settings), "settings.follow_system");
        for (mode, key) in MODES {
            settings.select_appearance_mode(mode);
            assert_eq!(
                status_appearance_key(&settings),
                key,
                "{mode:?} 的状态栏标签须与设置页一致",
            );
        }
    }

    #[test]
    fn every_mode_has_a_distinct_label_key() {
        let keys = MODES.iter().map(|(_, key)| *key).collect::<Vec<_>>();
        let mut unique = keys.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), keys.len());
    }
}
