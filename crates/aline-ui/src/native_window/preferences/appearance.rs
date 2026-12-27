//! 设置页和状态栏的主题选择共用全局设置，预览只改变局部界面状态。

use std::{collections::BTreeMap, sync::Arc};

use aline_app_core::{
    AppearanceMode, ThemeFamily, Translator,
    theme::{ThemeMode, ThemeOrigin},
};
use gpui::{
    AnyElement, Context, FocusHandle, Image, ImageFormat, ImageSource, KeyDownEvent, MouseButton,
    ObjectFit, SharedString, Window, div, img, prelude::*, px, rgb,
};

use super::{DeferredChoice, NativeDocumentWindow, label, settings_button};
use crate::native_window::{
    focus_geometry::report_focus_geometry, geometry::STATUSBAR_HEIGHT, theme_assets,
    theme_host::ThemeDiagnosticEntry, tokens,
};
use crate::theme_import::diagnostic::ThemeDiagnostic;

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

const FAMILIES: [(ThemeFamily, &str, &str); 5] = [
    (
        ThemeFamily::Aline,
        "settings.aline",
        "theme.description_aline",
    ),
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

/// 卡片只携带本次绘制需要的展示值；实际选择继续由全局设置管理。
struct ThemeCard {
    theme: PreviewTheme,
    title: SharedString,
    description: SharedString,
    status_key: &'static str,
    selected: bool,
    preview: Option<ImageSource>,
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
    images: [[Option<Arc<Image>>; 3]; FAMILIES.len()],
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
        let family_index = FAMILIES
            .iter()
            .position(|(candidate, _, _)| *candidate == family)?;
        let mode_index = ThemeMode::ALL
            .iter()
            .position(|candidate| *candidate == mode)?;
        self.images[family_index][mode_index]
            .clone()
            .map(Into::into)
    }
}

impl NativeDocumentWindow {
    pub(in crate::native_window) fn resolved_theme_mode(&self) -> ThemeMode {
        match self.content_plugins.app_mode {
            AppearanceMode::FollowSystem | AppearanceMode::Light => ThemeMode::Light,
            AppearanceMode::Dark => ThemeMode::Dark,
            AppearanceMode::Sepia => ThemeMode::Sepia,
        }
    }

    fn render_mode_options(&self, show_samples: bool, cx: &mut Context<Self>) -> gpui::Div {
        let effective = self.preferences.settings().effective().appearance;
        let translator = &self.copy.translator;
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(MODES.map(|(mode, key)| {
                super::settings_control(
                    &self.appearance,
                    key,
                    label(translator, key),
                    Some(effective.mode == mode),
                    cx.listener(move |this, _, window, cx| {
                        this.select_appearance_mode(mode, window, cx);
                    }),
                )
                .when(show_samples, |b| {
                    b.flex_1()
                        .min_w(px(84.))
                        .h(px(86.))
                        .p(px(5.))
                        .gap(px(5.))
                        .flex_col()
                        .when(effective.mode == mode, |b| {
                            b.border_color(rgb(self.appearance.chrome("accent", tokens::ACCENT)))
                        })
                        .child(self.mode_sample(mode))
                })
                .child(label(translator, key))
            }))
    }

    /// 模式缩略示意取内置家族自身的画布与文字色。导入包的真实预览在下方主题卡展示。
    fn mode_sample(&self, mode: AppearanceMode) -> gpui::Div {
        let family = self.preferences.settings().effective().appearance.theme;
        let sample =
            |key: ThemeMode| {
                let styles = self
                    .bundled_themes
                    .as_ref()
                    .map(|library| library.styles(family, key, None));
                let color = |name, fallback| {
                    styles
                        .as_ref()
                        .and_then(|s| s.markdown().color(&["colors", name]))
                        .unwrap_or(fallback)
                };
                let ink = color("body", tokens::TEXT);
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .bg(rgb(color("background", tokens::SURFACE)))
                    .child(
                        div()
                            .w(gpui::relative(0.23))
                            .h_full()
                            .bg(gpui::rgba((ink << 8) | 0x18)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .px(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .children([0.48, 0.96, 0.74].into_iter().enumerate().map(
                                |(i, width)| {
                                    div()
                                        .w(gpui::relative(width))
                                        .h(px(if i == 0 { 4. } else { 2. }))
                                        .rounded_full()
                                        .bg(gpui::rgba(
                                            (ink << 8) | if i == 0 { 0xaa } else { 0x44 },
                                        ))
                                },
                            )),
                    )
            };
        let preview = div()
            .flex()
            .w_full()
            .h(px(52.))
            .rounded(px(5.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)));
        match mode {
            AppearanceMode::FollowSystem => preview
                .child(sample(ThemeMode::Light))
                .child(sample(ThemeMode::Dark)),
            AppearanceMode::Light => preview.child(sample(ThemeMode::Light)),
            AppearanceMode::Dark => preview.child(sample(ThemeMode::Dark)),
            AppearanceMode::Sepia => preview.child(sample(ThemeMode::Sepia)),
        }
    }

    /// 应用用户选择的外观模式。
    ///
    /// 写入在途时先记下这次选择，结算后重放，不静默丢弃用户的选择。
    pub(in crate::native_window) fn select_appearance_mode(
        &mut self,
        mode: AppearanceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.writing() {
            self.preferences.defer(DeferredChoice::AppearanceMode(mode));
            self.state.feedback = Some("settings.saving");
            cx.notify();
            return;
        }
        self.dismiss_quick_appearance(window, cx);
        let mut candidate = self.preferences.settings().clone();
        candidate.select_appearance_mode(mode);
        self.save_preferences(candidate, window, cx);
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
            .child(self.render_mode_options(true, cx))
            .child(self.render_typography_overrides(cx))
            .child(
                div()
                    .mt_3()
                    .mb_2()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .child(label(translator, "theme.menu"))
                    .child(self.render_theme_tools(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(FAMILIES.map(|(family, key, description)| {
                        self.theme_card(
                            ThemeCard {
                                theme: PreviewTheme::Bundled(family),
                                title: label(translator, key),
                                description: label(translator, description),
                                status_key: "theme.bundled",
                                selected: installed.is_none() && theme == family,
                                preview: self.preferences.appearance_controls.image(family, mode),
                            },
                            cx,
                        )
                    }))
                    .children(self.themes.installed_packages().map(|package| {
                        let manifest = package.manifest();
                        self.theme_card(
                            ThemeCard {
                                theme: PreviewTheme::Installed(manifest.id().to_owned()),
                                title: SharedString::from(manifest.name().to_owned()),
                                description: SharedString::from(manifest.description().to_owned()),
                                status_key: installed_theme_status(manifest.origin()),
                                selected: installed == Some(manifest.id()),
                                preview: self
                                    .themes
                                    .installed_card(manifest.id(), mode)
                                    .cloned()
                                    .map(ImageSource::Render),
                            },
                            cx,
                        )
                    })),
            )
            .children(self.render_installed_status())
            .children(self.theme_notice())
            .children(self.render_theme_diagnostics())
            .into_any_element()
    }

    fn theme_card(&self, card: ThemeCard, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let translator = &self.copy.translator;
        let controls = &self.preferences.appearance_controls;
        let (id, focus) = match &card.theme {
            PreviewTheme::Bundled(family) => (
                SharedString::from(family.token()),
                controls.bundled_preview_focus.get(family.token()),
            ),
            PreviewTheme::Installed(id) => (
                SharedString::from(format!("installed-theme-{id}")),
                controls.installed_preview_focus.get(id),
            ),
        };
        let preview_title = card.title.clone();
        let preview_theme = card.theme.clone();
        let preview = super::settings_control(
            &self.appearance,
            "preview-theme",
            theme_preview_label(translator, &card.title),
            None,
            cx.listener(move |this, _, window, cx| {
                this.open_theme_preview(preview_theme.clone(), preview_title.clone(), window, cx)
            }),
        )
        .when_some(focus, |button, focus| button.track_focus(focus))
        .h(px(81.))
        .p_0()
        .justify_center();
        let select = settings_button(
            &self.appearance,
            "select-theme",
            card.title,
            Some(card.selected),
            cx.listener(move |this, _, window, cx| match &card.theme {
                PreviewTheme::Bundled(family) => this.select_bundled_theme(*family, window, cx),
                PreviewTheme::Installed(id) => this.select_installed_theme(id, window, cx),
            }),
        )
        .px(px(4.))
        .max_w_full()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis();
        div()
            .id(id)
            .flex()
            .flex_col()
            .w(gpui::relative(0.188))
            .min_w(px(118.))
            .p(px(5.))
            .gap_1()
            .border_1()
            .border_color(rgb(self.appearance.chrome(
                if card.selected { "accent" } else { "border" },
                tokens::BORDER,
            )))
            .rounded(px(8.))
            .child(match card.preview {
                Some(image) => preview.child(img(image).size_full().object_fit(ObjectFit::Contain)),
                None => preview.child(label(translator, "theme.preview")),
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(select)
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
                            .child(label(translator, card.status_key)),
                    ),
            )
            .child(theme_description(card.description))
    }

    /// 已导入主题列表的状态行。
    ///
    /// 列表为空与列表里有无法载入的主题是两回事：前者提示还没有导入，
    /// 后者说明有多少条目被隔离，并给出可展开的诊断。
    fn render_installed_status(&self) -> Option<AnyElement> {
        let translator = &self.copy.translator;
        if self.themes.installed_packages().count() > 0 {
            return None;
        }
        let failed = self.themes.package_diagnostics().len();
        let message = if failed > 0 {
            let count = failed.to_string();
            translator
                .t_with("theme.installed_failed", &[("count", count.as_str())])
                .unwrap_or_default()
        } else {
            label(translator, "theme.installed_empty").to_string()
        };
        Some(div().mt_2().text_sm().child(message).into_any_element())
    }

    /// 主题诊断区：逐条列出导入或刷新发现的失败。
    ///
    /// 诊断常驻设置页，不随一次性的反馈提示消失，用户可随时再次查看。
    fn render_theme_diagnostics(&self) -> Option<AnyElement> {
        let translator = &self.copy.translator;
        let import = self.themes.import_diagnostic();
        let packages = self.themes.package_diagnostics();
        if import.is_none() && packages.is_empty() {
            return None;
        }
        let mut entries: Vec<&ThemeDiagnosticEntry> = Vec::new();
        if let Some(import) = import {
            entries.push(import);
        }
        entries.extend(packages.iter());
        Some(
            div()
                .mt_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_lg()
                        .child(label(translator, "theme.diagnostic.title")),
                )
                .children(
                    entries
                        .into_iter()
                        .map(|entry| self.render_diagnostic_entry(entry, translator)),
                )
                .into_any_element(),
        )
    }

    /// 一条诊断：主题、状态、类别、位置、预期与实际、修复动作。
    fn render_diagnostic_entry(
        &self,
        entry: &ThemeDiagnosticEntry,
        translator: &Translator,
    ) -> AnyElement {
        let diagnostic = &entry.diagnostic;
        let subject = if entry.subject.is_empty() {
            label(translator, "theme.diagnostic.subject_import")
        } else {
            SharedString::from(entry.subject.clone())
        };
        let status = label(translator, diagnostic.category.status_key());
        let heading = translator
            .t_with(
                "theme.diagnostic.entry",
                &[("subject", subject.as_ref()), ("status", status.as_ref())],
            )
            .unwrap_or_default();
        let mut lines = vec![
            div().text_sm().child(heading),
            div()
                .text_sm()
                .child(label(translator, diagnostic.category.key())),
        ];
        if let Some(location) = diagnostic_location(translator, diagnostic) {
            lines.push(div().text_sm().child(location));
        }
        lines.push(
            div()
                .text_sm()
                .child(label(translator, diagnostic.fact_key)),
        );
        if let Some((line, column)) = diagnostic.syntax {
            let position = translator
                .t_with(
                    "theme.diagnostic.syntax",
                    &[("line", &line.to_string()), ("column", &column.to_string())],
                )
                .unwrap_or_default();
            lines.push(div().text_sm().child(position));
        }
        let action = label(translator, diagnostic.fix_key);
        let fix = translator
            .t_with("theme.diagnostic.fix", &[("action", action.as_ref())])
            .unwrap_or_default();
        lines.push(div().text_sm().child(fix));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(lines)
            .into_any_element()
    }

    /// 字号与行高的显式覆盖；覆盖优先于主题，清除后回到主题值。
    fn render_typography_overrides(&self, cx: &mut Context<Self>) -> AnyElement {
        let translator = &self.copy.translator;
        let Some(page) = self.preferences.page.as_ref() else {
            return div().into_any_element();
        };
        let body_size_invalid = page.body_size_invalid;
        let line_height_invalid = page.line_height_invalid;
        let body_size = page.body_size.clone();
        let line_height = page.line_height.clone();
        div()
            .mt(px(18.))
            .border_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .rounded(px(10.))
            .px(px(15.))
            .py_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(label(translator, "settings.typography"))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
                            .child(label(translator, "settings.typography_hint")),
                    ),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(label(translator, "settings.body_size"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(body_size)
                            .child(settings_button(
                                &self.appearance,
                                "settings-apply-body-size",
                                label(translator, "settings.apply"),
                                None,
                                cx.listener(|this, _, window, cx| {
                                    this.submit_body_size(window, cx)
                                }),
                            ))
                            .child(settings_button(
                                &self.appearance,
                                "settings-clear-body-size",
                                label(translator, "settings.use_theme_value"),
                                None,
                                cx.listener(|this, _, window, cx| this.clear_body_size(window, cx)),
                            )),
                    ),
            )
            .when(body_size_invalid, |row| {
                row.child(
                    div()
                        .mt_2()
                        .text_sm()
                        .text_color(rgb(self.appearance.field_colors().danger))
                        .child(label(translator, "settings.invalid_body_size")),
                )
            })
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(label(translator, "settings.line_height"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(line_height)
                            .child(settings_button(
                                &self.appearance,
                                "settings-apply-line-height",
                                label(translator, "settings.apply"),
                                None,
                                cx.listener(|this, _, window, cx| {
                                    this.submit_line_height(window, cx)
                                }),
                            ))
                            .child(settings_button(
                                &self.appearance,
                                "settings-clear-line-height",
                                label(translator, "settings.use_theme_value"),
                                None,
                                cx.listener(|this, _, window, cx| {
                                    this.clear_line_height(window, cx)
                                }),
                            )),
                    ),
            )
            .when(line_height_invalid, |row| {
                row.child(
                    div()
                        .mt_2()
                        .text_sm()
                        .text_color(rgb(self.appearance.field_colors().danger))
                        .child(label(translator, "settings.invalid_line_height")),
                )
            })
            .into_any_element()
    }

    /// 提交用户显式正文字号；越界值不保存并就地报错。
    pub(super) fn submit_body_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let field = page.body_size.read(cx);
        if field.is_composing() {
            return;
        }
        let Ok(size) = field.committed().trim().parse::<f64>() else {
            page.body_size_invalid = true;
            cx.notify();
            return;
        };
        if !aline_app_core::theme::is_font_size(size) {
            page.body_size_invalid = true;
            cx.notify();
            return;
        }
        page.body_size_invalid = false;
        let mut candidate = self.preferences.settings().clone();
        candidate.appearance.body_size = Some(size);
        self.save_preferences(candidate, window, cx);
    }

    /// 提交用户显式正文行高；越界值不保存并就地报错。
    pub(super) fn submit_line_height(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let field = page.line_height.read(cx);
        if field.is_composing() {
            return;
        };
        let Ok(line_height) = field.committed().trim().parse::<f64>() else {
            page.line_height_invalid = true;
            cx.notify();
            return;
        };
        if !aline_app_core::theme::is_line_height(line_height) {
            page.line_height_invalid = true;
            cx.notify();
            return;
        }
        page.line_height_invalid = false;
        let mut candidate = self.preferences.settings().clone();
        candidate.appearance.line_height = Some(line_height);
        self.save_preferences(candidate, window, cx);
    }

    /// 清除正文字号覆盖；只移除该项显式值，其余设置不动。
    pub(super) fn clear_body_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut candidate = self.preferences.settings().clone();
        candidate.appearance.body_size = None;
        self.save_preferences(candidate, window, cx);
    }

    /// 清除正文行高覆盖；只移除该项显式值，其余设置不动。
    pub(super) fn clear_line_height(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut candidate = self.preferences.settings().clone();
        candidate.appearance.line_height = None;
        self.save_preferences(candidate, window, cx);
    }

    /// 切换家族或模式后只更新仍显示上次主题值的字段，保留编辑中和未提交的输入。
    pub(super) fn sync_theme_typography(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let next = self.appearance.body_typography();
        let previous = std::mem::replace(&mut page.displayed_typography, next);
        for (field, before, after) in [
            (&page.body_size, previous.0, next.0),
            (&page.line_height, previous.1, next.1),
        ] {
            if before != after {
                let input = field.read(cx);
                if follows_theme_value(&input.committed(), input.is_composing(), before) {
                    field.update(cx, |input, cx| {
                        input.set_value(format_typography_number(f64::from(after)).into(), cx)
                    });
                }
            }
        }
    }

    /// 把当前生效的字号与行高写回输入框。
    pub(super) fn refresh_typography_fields(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let (body_size, line_height) = self.appearance.body_typography();
        page.displayed_typography = (body_size, line_height);
        page.body_size_invalid = false;
        page.line_height_invalid = false;
        page.body_size.update(cx, |field, cx| {
            field.set_value(format_body_size(body_size).into(), cx)
        });
        page.line_height.update(cx, |field, cx| {
            field.set_value(format_line_height(line_height).into(), cx)
        });
        cx.notify();
    }

    /// 应用用户选择的内置主题家族。
    ///
    /// 写入在途时先记下这次选择，结算后重放，不静默丢弃用户的选择。
    pub(super) fn select_bundled_theme(
        &mut self,
        family: ThemeFamily,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.writing() {
            self.preferences.defer(DeferredChoice::ThemeFamily(family));
            self.state.feedback = Some("settings.saving");
            cx.notify();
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
        let name = label(translator, "theme.menu");
        let open = self.preferences.appearance_controls.quick.is_some();
        div()
            .id("appearance-status-controls")
            .flex()
            .items_center()
            .gap_2()
            .child(div().child(label(translator, selected)))
            .child(
                super::settings_control(
                    &self.appearance,
                    "quick-theme",
                    name.clone(),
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
                .h(px(24.))
                .px(px(5.))
                .tooltip(move |_,cx| super::super::toolbar_icons::tooltip(name.clone(),cx))
                .child(super::super::toolbar_icons::icon("M12 3a9 9 0 1 0 0 18c2 0 2-2 1-3-1-2 0-3 2-3h2c6 0 5-12-5-12ZM7 11h.5M10 7h.5M15 7h.5M18 11h.5")
                    .size(px(16.))
                    .text_color(rgb(self.appearance.chrome(if open {"accent"} else {"muted"},tokens::SECONDARY)))),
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
            .child(self.render_mode_options(false, cx))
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

/// 把字号格式化为可回填输入框的文本。
///
/// 最多两位小数并去掉末尾多余的零：`16` 而不是 `16.00`，用户改写后仍能原样解析。
pub(super) fn format_body_size(size: f32) -> String {
    format_typography_number(f64::from(size))
}

/// 把行高倍数格式化为可回填输入框的文本。
pub(super) fn format_line_height(line_height: f32) -> String {
    format_typography_number(f64::from(line_height))
}

fn follows_theme_value(text: &str, composing: bool, previous: f32) -> bool {
    !composing && text == format_typography_number(f64::from(previous))
}

/// 排版数值的统一文本格式：有限值保留两位小数，无小数点时补齐可解析的小数形式。
fn format_typography_number(number: f64) -> String {
    if !number.is_finite() {
        return String::new();
    }
    let text = format!("{number:.2}");
    let text = text.trim_end_matches('0');
    let text = text.strip_suffix('.').unwrap_or(text);
    if text.is_empty() || text == "-" {
        "0".to_owned()
    } else {
        text.to_owned()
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

/// 诊断的定位行：字段错误给文件名与 JSON Pointer，资源错误给包内相对路径。
///
/// 只使用包内相对位置，不显示宿主绝对路径或资源内容。
fn diagnostic_location(translator: &Translator, diagnostic: &ThemeDiagnostic) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(file) = diagnostic.file {
        parts.push(
            translator
                .t_with("theme.diagnostic.field", &[("file", file)])
                .unwrap_or_default(),
        );
        if let Some(pointer) = diagnostic.location.as_deref() {
            parts.push(
                translator
                    .t_with("theme.diagnostic.pointer", &[("value", pointer)])
                    .unwrap_or_default(),
            );
        }
    } else if let Some(path) = diagnostic.location.as_deref() {
        parts.push(
            translator
                .t_with("theme.diagnostic.resource", &[("value", path)])
                .unwrap_or_default(),
        );
    }
    (!parts.is_empty()).then(|| parts.join("；"))
}

fn theme_description(description: SharedString) -> gpui::Stateful<gpui::Div> {
    report_focus_geometry(div())
        .id("theme-description")
        .focusable()
        .tab_stop(true)
        .text_size(px(11.))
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
    fn switching_theme_preserves_unsent_typography_drafts() {
        assert!(follows_theme_value("15.5", false, 15.5));
        assert!(follows_theme_value("1.85", false, 1.85));
        assert!(!follows_theme_value("15.5", true, 15.5));
        assert!(!follows_theme_value("17.", false, 15.5));
        assert!(!follows_theme_value("", false, 1.85));
    }

    #[test]
    fn settings_gallery_and_quick_theme_have_every_bundled_preview() {
        assert_eq!(
            FAMILIES.map(|(family, _, _)| family),
            theme_assets::FAMILIES
        );
        let controls = AppearanceControls::new();
        for (family, _, _) in FAMILIES {
            for mode in ThemeMode::ALL {
                assert!(controls.image(family, mode).is_some());
            }
        }
    }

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

    #[test]
    fn typography_text_round_trips_through_the_number_parser() {
        for (size, text) in [(16.0_f32, "16"), (19.5, "19.5"), (8.0, "8")] {
            assert_eq!(format_body_size(size), text);
            assert_eq!(text.parse::<f64>().ok(), Some(f64::from(size)));
        }
        for (line_height, text) in [(1.75_f32, "1.75"), (1.0, "1"), (3.0, "3")] {
            assert_eq!(format_line_height(line_height), text);
            assert_eq!(text.parse::<f64>().ok(), Some(f64::from(line_height)));
        }
    }
}
