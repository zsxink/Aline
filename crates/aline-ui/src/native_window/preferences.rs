//! 窗口持有的全局设置覆盖，以及磁盘受检写入后的发布边界。

use std::collections::VecDeque;

use aline_app_core::{
    HighlightModeChoice, HighlightThemeChoice, LanguagePreference, Locale, Section, Settings,
    SettingsField, SettingsIssue, ThemeFamily, Translator,
};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, FocusHandle, Pixels, Role, ScrollHandle,
    SharedString, Stateful, Subscription, Window, auto, div, prelude::*, px, rgb, rgba,
};

use super::focus_geometry::{focused_geometry, report_focus_geometry};
use super::geometry::TOOLBAR_HEIGHT;
use super::settings_store::SettingsStoreError;
use super::text_field::{ChromeColors, TextField, TextFieldEvent};
use super::theme_host::{ImportThemePackage, OpenThemeDirectory, RefreshThemes};
use super::theme_style::NativeTheme;
use super::{FocusNext, FocusPrevious, NativeDocumentWindow, NativeWindowCopy, shell, tokens};
use crate::application::settings_owner::{
    SettingsBegin, SettingsBeginError, SettingsGlobal, SettingsSettle,
};

mod appearance;
mod information;

pub(super) use information::{ShowAbout, ShowShortcuts, help_menu};

gpui::actions!(m4_settings, [OpenPreferences, ClosePreferences]);

pub(crate) struct Preferences {
    settings: Settings,
    system_locale: Locale,
    startup_issues: Vec<SettingsIssue>,
    language_fallback: bool,
    /// 本窗已采纳的发布代次；提交候选时交回应用级所有者校验。
    generation: u64,
    awaiting_save: bool,
    page: Option<SettingsPage>,
    appearance_controls: appearance::AppearanceControls,
    /// 写入在途期间每个主题维度的最后一次选择。
    deferred: DeferredChoices,
}

/// 写入在途期间被推迟的单项选择。
///
/// 推迟的是“选哪一项”这一意图，不是整份设置快照；结算后按最新设置重放，
/// 因此不会覆盖在途写入已经落地的其它改动。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum DeferredChoice {
    /// 外观模式。
    AppearanceMode(aline_app_core::AppearanceMode),
    /// 内置主题家族。
    ThemeFamily(ThemeFamily),
    /// 已导入内容主题的标识。
    InstalledTheme(String),
    /// 已导入代码主题的标识。
    InstalledCodeTheme(String),
    /// 内置代码主题或随应用主题。
    CodeTheme(HighlightThemeChoice),
    /// 固定代码外观或随应用外观。
    CodeMode(HighlightModeChoice),
}

impl DeferredChoice {
    fn same_field(&self, other: &Self) -> bool {
        use DeferredChoice::*;
        matches!(
            (self, other),
            (AppearanceMode(_), AppearanceMode(_))
                | (
                    ThemeFamily(_) | InstalledTheme(_),
                    ThemeFamily(_) | InstalledTheme(_)
                )
                | (
                    CodeTheme(_) | InstalledCodeTheme(_),
                    CodeTheme(_) | InstalledCodeTheme(_)
                )
                | (CodeMode(_), CodeMode(_))
        )
    }
}

#[derive(Default)]
struct DeferredChoices(VecDeque<DeferredChoice>);

impl DeferredChoices {
    fn push(&mut self, choice: DeferredChoice) {
        self.0.retain(|pending| !pending.same_field(&choice));
        self.0.push_back(choice);
    }

    fn next(&mut self) -> Option<DeferredChoice> {
        self.0.pop_front()
    }
}

impl Preferences {
    pub(crate) fn new(
        settings: Settings,
        startup_issues: Vec<SettingsIssue>,
        generation: u64,
        system_locale: Locale,
        language_fallback: bool,
    ) -> Self {
        Self {
            settings,
            system_locale,
            startup_issues,
            language_fallback,
            generation,
            awaiting_save: false,
            page: None,
            appearance_controls: appearance::AppearanceControls::new(),
            deferred: DeferredChoices::default(),
        }
    }

    pub(super) fn settings(&self) -> &Settings {
        &self.settings
    }

    /// 为应用宿主新建窗口复制设置视图；采用应用级已发布设置与代次，
    /// 不改写本窗的待提交选择。
    pub(super) fn for_new_window(
        &self,
        settings: Settings,
        issues: Vec<SettingsIssue>,
        generation: u64,
    ) -> Self {
        Self::new(
            settings,
            issues,
            generation,
            self.system_locale,
            self.language_fallback,
        )
    }

    pub(super) fn startup_notices<'a>(
        &'a self,
        translator: &'a Translator,
    ) -> impl Iterator<Item = SharedString> + 'a {
        let fallback = self.language_fallback
            && self.settings.effective().general.language == LanguagePreference::FollowSystem;
        let fallback = fallback.then(|| label(translator, "startup.language_fallback"));
        let notices = self.startup_issues.iter().filter_map(move |&issue| {
            crate::native::setting_notice(translator, issue)
                .ok()
                .map(SharedString::from)
        });
        fallback.into_iter().chain(notices)
    }

    /// 采纳另一窗口已发布的新代次；相等或更旧的代次不覆盖本窗。
    ///
    /// 只推进代次与启动诊断，设置本体仍由 `publish_preferences` 写入，
    /// 使其它窗口的发布与本窗发布走同一条差异应用路径。不触碰文档会话。
    pub(super) fn adopt_published(
        &mut self,
        generation: u64,
        startup_issues: Vec<SettingsIssue>,
    ) -> bool {
        if generation <= self.generation {
            return false;
        }
        self.generation = generation;
        self.startup_issues = startup_issues;
        true
    }

    pub(super) fn writing(&self) -> bool {
        self.awaiting_save
    }

    /// 记下写入在途期间的单项选择，结算后重放。
    pub(super) fn defer(&mut self, choice: DeferredChoice) {
        self.deferred.push(choice);
    }

    pub(super) fn is_open(&self) -> bool {
        self.page.is_some()
    }
}

pub(super) fn label(translator: &Translator, key: &str) -> SharedString {
    translator
        .t(key)
        .map(SharedString::from)
        .unwrap_or_default()
}

struct SettingsPage {
    focus: FocusHandle,
    navigation: ScrollHandle,
    sections: ScrollHandle,
    active_section: PreferenceSection,
    image_directory: Entity<TextField>,
    image_directory_invalid: bool,
    _image_directory_events: Subscription,
    threshold: Entity<TextField>,
    threshold_invalid: bool,
    _threshold_events: Subscription,
    body_size: Entity<TextField>,
    body_size_invalid: bool,
    _body_size_events: Subscription,
    line_height: Entity<TextField>,
    line_height_invalid: bool,
    _line_height_events: Subscription,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreferenceSection {
    General,
    Appearance,
    Editor,
    Images,
    Advanced,
    Plugins,
    Mermaid,
    Export,
    Math,
    Highlight,
}

impl PreferenceSection {
    fn visible(settings: &Settings) -> Vec<Self> {
        let plugins = settings.effective().plugins;
        [
            Some(Self::General),
            Some(Self::Appearance),
            Some(Self::Editor),
            Some(Self::Images),
            Some(Self::Advanced),
            Some(Self::Plugins),
            plugins.mermaid.then_some(Self::Mermaid),
            plugins.export.then_some(Self::Export),
            plugins.math.then_some(Self::Math),
            plugins.highlight.then_some(Self::Highlight),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    const fn title(self) -> &'static str {
        match self {
            Self::General => "settings.general",
            Self::Appearance => "settings.appearance",
            Self::Editor => "settings.editor",
            Self::Images => "settings.images",
            Self::Advanced => "settings.advanced",
            Self::Plugins => "settings.plugins",
            Self::Mermaid => "diagram.menu",
            Self::Export => "export.menu",
            Self::Math => "formula.menu",
            Self::Highlight => "settings.highlight",
        }
    }
}

/// 高级分区在 macOS 上显示 Markdown 候选关联与系统选择指引。
///
/// 指引只说明 Finder「显示简介 → 打开方式 → 全部更改」这条系统路径，
/// 不提供应用内设默认按钮；其它平台没有对应系统入口，保留占位说明。
pub(super) fn advanced_guidance_keys() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    {
        &[
            "settings.markdown_association",
            "settings.markdown_association_hint",
        ]
    }
    #[cfg(not(target_os = "macos"))]
    {
        &[]
    }
}

impl NativeDocumentWindow {
    pub(super) fn open_preferences(
        &mut self,
        _: &OpenPreferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.is_open() {
            return;
        }
        self.dismiss_quick_appearance(window, cx);
        if self.has_unsettled_input()
            || self
                .state
                .session()
                .and_then(|session| session.document())
                .is_some_and(|document| document.core().composition().is_some())
            || self
                .find_panel
                .as_ref()
                .is_some_and(|(panel, _)| panel.read(cx).is_composing(cx))
        {
            self.state.feedback = Some("document.composition_pending");
            cx.notify();
            return;
        }
        let focus = cx.focus_handle().tab_stop(true);
        focus.focus(window, cx);
        let initial = self
            .preferences
            .settings
            .effective()
            .editor
            .large_document_source_threshold_bytes;
        let colors = self.appearance.field_colors();
        let placeholder = label(&self.copy.translator, "settings.source_threshold");
        let threshold = cx.new(|cx| {
            let mut field = TextField::new(
                "source-threshold-input",
                placeholder,
                px(192.),
                initial.to_string().into(),
                cx,
            );
            field.set_colors(colors, cx);
            field
        });
        let threshold_events =
            cx.subscribe_in(
                &threshold,
                window,
                |this, _, event, window, cx| match event {
                    TextFieldEvent::Submit { .. } => this.submit_source_threshold(window, cx),
                    TextFieldEvent::Changed => {
                        if let Some(page) = &mut this.preferences.page {
                            page.threshold_invalid = false;
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            );
        let directory = self.preferences.settings.effective().images.directory;
        let image_directory = cx.new(|cx| {
            let mut field = TextField::new(
                "image-directory-input",
                label(&self.copy.translator, "settings.image_directory"),
                px(250.),
                directory.into(),
                cx,
            );
            field.set_colors(colors, cx);
            field
        });
        let (body_size_value, line_height_value) = self.appearance.body_typography();
        let body_size = cx.new(|cx| {
            let mut field = TextField::new(
                "body-size-input",
                label(&self.copy.translator, "settings.body_size"),
                px(120.),
                appearance::format_body_size(body_size_value).into(),
                cx,
            );
            field.set_colors(colors, cx);
            field
        });
        let body_size_events =
            cx.subscribe_in(
                &body_size,
                window,
                |this, _, event, window, cx| match event {
                    TextFieldEvent::Submit { .. } => this.submit_body_size(window, cx),
                    TextFieldEvent::Changed => {
                        if let Some(page) = &mut this.preferences.page {
                            page.body_size_invalid = false;
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            );
        let line_height = cx.new(|cx| {
            let mut field = TextField::new(
                "line-height-input",
                label(&self.copy.translator, "settings.line_height"),
                px(120.),
                appearance::format_line_height(line_height_value).into(),
                cx,
            );
            field.set_colors(colors, cx);
            field
        });
        let line_height_events = cx.subscribe_in(
            &line_height,
            window,
            |this, _, event, window, cx| match event {
                TextFieldEvent::Submit { .. } => this.submit_line_height(window, cx),
                TextFieldEvent::Changed => {
                    if let Some(page) = &mut this.preferences.page {
                        page.line_height_invalid = false;
                    }
                    cx.notify();
                }
                _ => {}
            },
        );
        let image_directory_events = cx.subscribe_in(
            &image_directory,
            window,
            |this, _, event, window, cx| match event {
                TextFieldEvent::Submit { .. } => this.submit_image_directory(window, cx),
                TextFieldEvent::Changed => {
                    if let Some(page) = &mut this.preferences.page {
                        page.image_directory_invalid = false;
                    }
                    cx.notify();
                }
                _ => {}
            },
        );
        self.preferences.page = Some(SettingsPage {
            focus,
            navigation: ScrollHandle::new(),
            sections: ScrollHandle::new(),
            active_section: PreferenceSection::General,
            image_directory,
            image_directory_invalid: false,
            _image_directory_events: image_directory_events,
            threshold,
            threshold_invalid: false,
            _threshold_events: threshold_events,
            body_size,
            body_size_invalid: false,
            _body_size_events: body_size_events,
            line_height,
            line_height_invalid: false,
            _line_height_events: line_height_events,
        });
        cx.notify();
    }

    pub(super) fn close_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_pdf_margins(window, cx);
        self.dismiss_formula_color(window, cx);
        if self.preferences.page.take().is_some() {
            self.themes.clear_theme_cards(cx);
            // 设置页渲染期间编辑器整棵树不参与布局，随元素状态创建的自建
            // 焦点句柄会在首帧释放；把它当作返回目标，恢复后引用归零会被
            // 窗口立刻清除，菜单与键盘都失去分派路径。返回原编辑上下文以
            // 窗口自有的根句柄为准：本实体常驻持有，编辑器根每次渲染重新
            // 登记，承载文档命令。
            let focus = self.focus.clone();
            window.defer(cx, move |window, cx| focus.focus(window, cx));
            cx.notify();
        }
    }

    pub(super) fn preferences_button(&self, cx: &mut Context<Self>) -> AnyElement {
        settings_button(
            &self.appearance,
            "open-preferences",
            label(&self.copy.translator, "settings.menu"),
            None,
            cx.listener(|this, _, window, cx| {
                this.open_preferences(&OpenPreferences, window, cx);
            }),
        )
        .track_focus(&self.settings_button_focus)
        .capture_any_mouse_down(cx.listener(|_, _, window, _| window.prevent_default()))
        .into_any_element()
    }

    fn sync_preferences_scroll_section(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let sections = PreferenceSection::visible(&self.preferences.settings);
        let last = sections.len() - 1;
        let offset = page.sections.offset().y;
        let max = page.sections.max_offset().y;
        // 键盘只滚到获焦控件可见。最后一个分区露全后，滚动区仍可能留有底部留白。
        let at_end = max > px(0.)
            && (-offset >= max
                || (offset < px(0.)
                    && page.sections.bounds_for_item(last).is_some_and(|bounds| {
                        bounds.bottom() + offset <= page.sections.bounds().bottom()
                    })));
        let index = if at_end {
            last
        } else {
            page.sections.top_item().min(last)
        };
        if sections[index] != page.active_section {
            page.active_section = sections[index];
            cx.notify();
        }
    }

    fn reveal_preferences_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let Some(geometry) = focused_geometry(window, cx) else {
            return;
        };
        let mut body_scrolled = false;
        for (scroll, is_body) in [(&page.navigation, false), (&page.sections, true)] {
            let viewport = scroll.bounds();
            // 纵向滚动只裁剪纵轴；控件横向落点区分拥有同一纵向裁剪区的两列。
            let clip = geometry.clip.intersect(&viewport);
            if clip.top() != geometry.clip.top()
                || clip.bottom() != geometry.clip.bottom()
                || clip.size.height <= px(0.)
                || geometry.control.left() >= viewport.right()
                || geometry.control.right() <= viewport.left()
            {
                continue;
            }
            // 探测框位于控件内部，留出焦点描边避免刚好被视口边缘裁掉。
            let margin = px(2.).min(clip.size.height / 4.);
            let inset = Bounds::from_corners(
                gpui::point(clip.left(), clip.top() + margin),
                gpui::point(clip.right(), clip.bottom() - margin),
            );
            let mut offset = scroll.offset();
            let next =
                reveal_focus_offset(offset.y, scroll.max_offset().y, geometry.control, inset);
            if next != offset.y {
                offset.y = next;
                scroll.set_offset(offset);
                body_scrolled = is_body;
                cx.notify();
            }
            break;
        }
        if body_scrolled {
            self.sync_preferences_scroll_section(cx);
        }
    }

    pub(super) fn render_preferences(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.prepare_theme_cards(cx);
        if let Some(preview) = self.render_theme_preview(cx) {
            return preview;
        }
        self.prepare_theme_preview_focus(cx);
        let Some(page) = &self.preferences.page else {
            return div().into_any_element();
        };
        let text = |key| label(&self.copy.translator, key);
        let general = self.preferences.settings.effective().general;
        let busy = self.preferences.writing();
        let rows = [
            ("settings.language_system", LanguagePreference::FollowSystem),
            ("settings.language_chinese", LanguagePreference::ZhCn),
            ("settings.language_english", LanguagePreference::En),
        ];
        let sections = PreferenceSection::visible(&self.preferences.settings);
        let current_section = page.active_section.title();
        div()
            .key_context("M4Preferences")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(self.appearance.chrome("surface", tokens::SURFACE)))
            .text_color(rgb(self.appearance.chrome("text", tokens::TEXT)))
            .on_action(cx.listener(Self::show_about))
            .on_action(cx.listener(Self::show_shortcuts))
            .on_action(cx.listener(Self::follow_formula_surface))
            .on_action(cx.listener(Self::transparent_formula))
            .on_action(cx.listener(Self::edit_formula_color))
            .on_action(cx.listener(Self::select_diagram_theme))
            .on_action(cx.listener(Self::import_diagram_theme))
            .on_action(cx.listener(Self::delete_diagram_theme))
            .on_action(cx.listener(Self::change_pdf_setting))
            .on_action(cx.listener(Self::edit_pdf_margins))
            .on_action(cx.listener(Self::select_docx_typography))
            .on_action(cx.listener(Self::select_docx_code_style))
            .on_action(cx.listener(|this, _: &ClosePreferences, window, cx| {
                if !this.dismiss_pdf_margins(window, cx) && !this.dismiss_formula_color(window, cx)
                {
                    this.close_preferences(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusNext, window, cx| {
                window.focus_next(cx);
                this.reveal_preferences_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusPrevious, window, cx| {
                window.focus_prev(cx);
                this.reveal_preferences_focus(window, cx);
            }))
            .child(
                shell::toolbar_row(&self.appearance)
                    .h(auto())
                    .min_h(px(TOOLBAR_HEIGHT))
                    .flex_shrink_0()
                    .flex_wrap()
                    .py_1()
                    .child(
                        settings_button(
                            &self.appearance,
                            "close-preferences",
                            text("settings.back"),
                            None,
                            cx.listener(|this, _, window, cx| this.close_preferences(window, cx)),
                        )
                        .track_focus(&page.focus)
                        .flex_shrink_0(),
                    )
                    .child(div().text_sm().child(text(current_section)))
                    .child(div().flex_1())
                    .child(settings_button(
                        &self.appearance,
                        "settings-shortcuts",
                        text("settings.shortcuts"),
                        None,
                        cx.listener(|this, _, window, cx| {
                            this.show_shortcuts(&ShowShortcuts, window, cx)
                        }),
                    ))
                    .child(settings_button(
                        &self.appearance,
                        "settings-about",
                        text("settings.about"),
                        None,
                        cx.listener(|this, _, window, cx| this.show_about(&ShowAbout, window, cx)),
                    ))
                    .when(busy, |row| row.child(text("settings.saving"))),
            )
            .when_some(
                self.state.feedback.filter(|key| {
                    key.starts_with("settings.save_")
                        || key.starts_with("diagram.")
                        || *key == "theme.requested_unavailable"
                }),
                |page, key| page.child(div().px_3().py_1().text_sm().child(text(key))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_initial()
                            .w(px(160.0))
                            .border_r_1()
                            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
                            .p_4()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .id("settings-navigation")
                            .overflow_y_scroll()
                            .track_scroll(&page.navigation)
                            .children(sections.iter().copied().enumerate().flat_map(
                                |(index, section)| {
                                    let group = match index {
                                        0 => Some("settings.application_group"),
                                        6 => Some("settings.plugin_group"),
                                        _ => None,
                                    };
                                    let key = section.title();
                                    let heading = group.map(|key| {
                                        div().text_sm().child(text(key)).into_any_element()
                                    });
                                    let button = settings_button(
                                        &self.appearance,
                                        key,
                                        text(key),
                                        Some(page.active_section == section),
                                        cx.listener(move |this, _, _, cx| {
                                            if let Some(page) = &mut this.preferences.page {
                                                page.active_section = section;
                                                page.sections.scroll_to_top_of_item(index);
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .into_any_element();
                                    heading.into_iter().chain([button])
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("settings-sections")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .track_scroll(&page.sections)
                            .on_scroll_wheel(cx.listener(move |_, _, window, cx| {
                                let entity = cx.entity();
                                window.defer(cx, move |_, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.sync_preferences_scroll_section(cx);
                                    });
                                });
                            }))
                            .p_6()
                            .children(sections.into_iter().map(|section| {
                                match section {
                                    PreferenceSection::General => div()
                                        .child(div().text_xl().child(text("settings.general")))
                                        .child(
                                            div().mt_5().text_sm().child(text("settings.language")),
                                        )
                                        .child(div().mt_2().flex().flex_wrap().gap_2().children(
                                            rows.into_iter().map(|(key, choice)| {
                                                settings_button(
                                                    &self.appearance,
                                                    key,
                                                    text(key),
                                                    Some(choice == general.language),
                                                    cx.listener(move |this, _, window, cx| {
                                                        let mut candidate =
                                                            this.preferences.settings.clone();
                                                        candidate.general.language = Some(choice);
                                                        this.save_preferences(
                                                            candidate, window, cx,
                                                        );
                                                    }),
                                                )
                                            }),
                                        ))
                                        .child(
                                            div()
                                                .mt_5()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .child(text("settings.autosave")),
                                                )
                                                .child(settings_button(
                                                    &self.appearance,
                                                    "settings-autosave",
                                                    text(if general.autosave {
                                                        "settings.enabled"
                                                    } else {
                                                        "settings.disabled"
                                                    }),
                                                    Some(general.autosave),
                                                    cx.listener(|this, _, window, cx| {
                                                        let mut candidate =
                                                            this.preferences.settings.clone();
                                                        candidate.general.autosave = Some(
                                                            !candidate.effective().general.autosave,
                                                        );
                                                        this.save_preferences(
                                                            candidate, window, cx,
                                                        );
                                                    }),
                                                )),
                                        )
                                        .child(div().mt_5().child(settings_button(
                                            &self.appearance,
                                            "settings-reset-general",
                                            text("settings.reset_general"),
                                            None,
                                            cx.listener(|this, _, window, cx| {
                                                let mut candidate =
                                                    this.preferences.settings.clone();
                                                candidate.general = Default::default();
                                                this.save_preferences(candidate, window, cx);
                                            }),
                                        )))
                                        .into_any_element(),
                                    PreferenceSection::Appearance => {
                                        self.render_appearance_settings(cx)
                                    }
                                    PreferenceSection::Editor => {
                                        self.render_source_threshold(page, cx)
                                    }
                                    PreferenceSection::Images => {
                                        self.render_image_directory(page, cx)
                                    }
                                    PreferenceSection::Advanced => {
                                        let panel = section_panel(
                                            self.appearance.chrome("border", tokens::BORDER),
                                            "settings-advanced",
                                            text("settings.advanced"),
                                        );
                                        let keys = advanced_guidance_keys();
                                        if keys.is_empty() {
                                            panel
                                                .child(text("settings.no_advanced_options"))
                                                .into_any_element()
                                        } else {
                                            keys.iter()
                                                .enumerate()
                                                .fold(panel, |panel, (index, key)| {
                                                    panel.child(
                                                        div()
                                                            .when(index == 0, |row| row.mt_3())
                                                            .when(index > 0, |row| row.mt_2())
                                                            .text_sm()
                                                            .child(text(key)),
                                                    )
                                                })
                                                .into_any_element()
                                        }
                                    }
                                    PreferenceSection::Plugins => {
                                        self.render_plugin_preferences(cx)
                                    }
                                    PreferenceSection::Mermaid => {
                                        self.render_diagram_preferences(cx)
                                    }
                                    PreferenceSection::Export => div()
                                        .child(self.render_export_preferences(cx))
                                        .children(self.render_pdf_margins(cx))
                                        .into_any_element(),
                                    PreferenceSection::Math => self.render_formula_preferences(cx),
                                    PreferenceSection::Highlight => {
                                        self.render_highlight_settings(cx)
                                    }
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_highlight_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let text = |key| label(&self.copy.translator, key);
        let settings = self.preferences.settings.effective();
        let fixed_package = self
            .preferences
            .settings
            .highlight
            .installed_theme
            .as_ref()
            .and_then(|_| self.active_code_package(settings.highlight))
            .map(|package| package.manifest().id());
        use HighlightThemeChoice::{Fixed, FollowApp};
        let themes = [
            ("settings.follow_app", FollowApp),
            ("settings.github", Fixed(ThemeFamily::GitHub)),
            ("settings.notion", Fixed(ThemeFamily::Notion)),
            ("settings.vue", Fixed(ThemeFamily::Vue)),
            ("settings.feishu", Fixed(ThemeFamily::Feishu)),
        ];
        let modes = [
            ("settings.follow_app", HighlightModeChoice::FollowApp),
            ("settings.light", HighlightModeChoice::Light),
            ("settings.dark", HighlightModeChoice::Dark),
            ("settings.sepia", HighlightModeChoice::Sepia),
        ];
        div()
            .id("highlight-settings")
            .mt_6()
            .pt_5()
            .border_t_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .child(div().text_xl().child(text("settings.highlight")))
            .child(
                div()
                    .child(
                        div()
                            .mt_3()
                            .text_sm()
                            .child(text("settings.highlight_theme")),
                    )
                    .child(
                        div()
                            .id("highlight-themes")
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(themes.into_iter().map(|(key, choice)| {
                                settings_button(
                                    &self.appearance,
                                    key,
                                    text(key),
                                    Some(
                                        fixed_package.is_none()
                                            && choice == settings.highlight.code_theme,
                                    ),
                                    cx.listener(move |this, _, window, cx| {
                                        this.select_code_theme(choice, window, cx);
                                    }),
                                )
                            }))
                            .children(self.themes.installed_packages().map(|package| {
                                let manifest = package.manifest();
                                let id = manifest.id().to_owned();
                                let selected = fixed_package == Some(id.as_str());
                                settings_button(
                                    &self.appearance,
                                    "fixed-installed-code",
                                    SharedString::from(manifest.name().to_owned()),
                                    Some(selected),
                                    cx.listener(move |this, _, window, cx| {
                                        this.select_installed_code_theme(&id, window, cx);
                                    }),
                                )
                                .id(SharedString::from(manifest.id().to_owned()))
                            })),
                    )
                    .child(
                        div()
                            .mt_3()
                            .text_sm()
                            .child(text("settings.highlight_mode")),
                    )
                    .child(
                        div()
                            .id("highlight-modes")
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(modes.into_iter().map(|(key, choice)| {
                                settings_button(
                                    &self.appearance,
                                    key,
                                    text(key),
                                    Some(choice == settings.highlight.code_mode),
                                    cx.listener(move |this, _, window, cx| {
                                        this.select_code_mode(choice, window, cx);
                                    }),
                                )
                            })),
                    ),
            )
            .child(self.reset_button(Section::Highlight, cx))
            .into_any_element()
    }

    fn render_theme_tools(&self, cx: &mut Context<Self>) -> AnyElement {
        let text = |key| label(&self.copy.translator, key);
        div()
            .mt_6()
            .pt_5()
            .border_t_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .child(div().text_xl().child(text("theme.menu")))
            .child(
                div()
                    .mt_2()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(settings_button(
                        &self.appearance,
                        "settings-import-theme",
                        text("theme.import_package"),
                        None,
                        cx.listener(|this, _, window, cx| {
                            this.import_theme_package(&ImportThemePackage, window, cx);
                        }),
                    ))
                    .child(settings_button(
                        &self.appearance,
                        "settings-open-theme-folder",
                        text("theme.open_directory"),
                        None,
                        cx.listener(|this, _, window, cx| {
                            this.open_theme_directory(&OpenThemeDirectory, window, cx);
                        }),
                    ))
                    .child(settings_button(
                        &self.appearance,
                        "settings-refresh-themes",
                        text("theme.refresh"),
                        None,
                        cx.listener(|this, _, window, cx| {
                            this.refresh_themes(&RefreshThemes, window, cx);
                        }),
                    )),
            )
            .into_any_element()
    }

    fn theme_notice(&self) -> Option<AnyElement> {
        // 导入进行中先报处理中，避免上一条反馈被误读成本次结果。
        if self.themes.importing() {
            let message = label(&self.copy.translator, "theme.importing");
            return Some(div().mt_3().text_sm().child(message).into_any_element());
        }
        let key = self
            .state
            .feedback
            .filter(|key| key.starts_with("theme.") && *key != "theme.requested_unavailable")?;
        let message = label(&self.copy.translator, key);
        Some(div().mt_3().text_sm().child(message).into_any_element())
    }

    fn render_source_threshold(&self, page: &SettingsPage, cx: &mut Context<Self>) -> AnyElement {
        let text = |key| label(&self.copy.translator, key);
        let editor = self.preferences.settings.effective().editor;
        div()
            .mt_6()
            .pt_5()
            .border_t_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .child(div().text_xl().child(text("settings.editor")))
            .child(self.setting_switch(
                "settings.body_wrap",
                editor.body_wrap,
                SettingsField::BodyWrap,
                cx,
            ))
            .child(self.setting_switch(
                "settings.source_wrap",
                editor.source_wrap,
                SettingsField::SourceWrap,
                cx,
            ))
            .child(self.setting_switch(
                "settings.code_wrap",
                editor.code_wrap,
                SettingsField::CodeWrap,
                cx,
            ))
            .child(
                div()
                    .mt_3()
                    .text_sm()
                    .child(text("settings.source_threshold")),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(page.threshold.clone())
                    .child(settings_button(
                        &self.appearance,
                        "settings-apply-source-threshold",
                        text("settings.apply_threshold"),
                        None,
                        cx.listener(|this, _, window, cx| this.submit_source_threshold(window, cx)),
                    )),
            )
            .child(self.reset_button(Section::Editor, cx))
            .when(page.threshold_invalid, |row| {
                row.child(
                    div()
                        .mt_2()
                        .text_sm()
                        .text_color(rgb(self.appearance.field_colors().danger))
                        .child(text("settings.invalid_threshold")),
                )
            })
            .into_any_element()
    }

    /// 只在探针已核对隔离设置路径后使用真实字段及提交链。
    pub(super) fn probe_submit_threshold(
        &mut self,
        bytes: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_preferences(&OpenPreferences, window, cx);
        let Some(page) = &self.preferences.page else {
            return false;
        };
        page.threshold.update(cx, |field, cx| {
            field.set_value(bytes.to_string().into(), cx)
        });
        self.submit_source_threshold(window, cx);
        self.preferences.writing()
    }

    fn submit_source_threshold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let field = page.threshold.read(cx);
        if field.is_composing() {
            return;
        }
        let Ok(bytes) = field.committed().trim().parse::<u64>() else {
            page.threshold_invalid = true;
            cx.notify();
            return;
        };
        if i64::try_from(bytes).is_err() {
            page.threshold_invalid = true;
            cx.notify();
            return;
        }
        let mut candidate = self.preferences.settings.clone();
        candidate.editor.large_document_source_threshold_bytes = Some(bytes);
        self.save_preferences(candidate, window, cx);
    }

    fn refresh_source_threshold_field(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let bytes = self
            .preferences
            .settings
            .effective()
            .editor
            .large_document_source_threshold_bytes;
        page.threshold_invalid = false;
        page.threshold.update(cx, |field, cx| {
            field.set_value(bytes.to_string().into(), cx)
        });
        cx.notify();
    }

    fn render_plugin_preferences(&self, cx: &mut Context<Self>) -> AnyElement {
        let overrides = self.preferences.settings.effective().plugins;
        section_panel(
            self.appearance.chrome("border", tokens::BORDER),
            "settings-plugins",
            label(&self.copy.translator, "settings.plugins"),
        )
        .children(
            [
                (
                    "settings.plugin_mermaid",
                    overrides.mermaid,
                    SettingsField::MermaidEnabled,
                ),
                (
                    "settings.plugin_table",
                    overrides.table,
                    SettingsField::TableEnabled,
                ),
                (
                    "settings.plugin_export",
                    overrides.export,
                    SettingsField::ExportEnabled,
                ),
                (
                    "settings.plugin_math",
                    overrides.math,
                    SettingsField::MathEnabled,
                ),
                (
                    "settings.plugin_highlight",
                    overrides.highlight,
                    SettingsField::HighlightEnabled,
                ),
                (
                    "settings.plugin_image_preview",
                    overrides.image_preview,
                    SettingsField::ImagePreviewEnabled,
                ),
            ]
            .map(|(key, enabled, field)| self.setting_switch(key, enabled, field, cx)),
        )
        .child(self.reset_button(Section::Plugins, cx))
        .into_any_element()
    }

    fn render_formula_preferences(&self, cx: &mut Context<Self>) -> AnyElement {
        let translator = &self.copy.translator;
        section_panel(
            self.appearance.chrome("border", tokens::BORDER),
            "settings-formula",
            label(translator, "formula.menu"),
        )
        .child(action_choices(
            &self.appearance,
            self.formula_settings.options(translator),
        ))
        .children(self.render_formula_color(cx))
        .child(self.reset_button(Section::Formula, cx))
        .into_any_element()
    }

    fn render_diagram_preferences(&self, cx: &mut Context<Self>) -> AnyElement {
        let translator = &self.copy.translator;
        section_panel(
            self.appearance.chrome("border", tokens::BORDER),
            "settings-diagram",
            label(translator, "diagram.menu"),
        )
        .child(action_choices(
            &self.appearance,
            self.diagram_settings.options(translator),
        ))
        .child(self.reset_button(Section::Diagram, cx))
        .into_any_element()
    }

    pub(super) fn reset_button(&self, section: Section, cx: &mut Context<Self>) -> AnyElement {
        settings_button(
            &self.appearance,
            "reset-settings-section",
            label(&self.copy.translator, "settings.reset_section"),
            None,
            cx.listener(move |this, _, window, cx| {
                let mut candidate = this.preferences.settings.clone();
                candidate.reset_section(section);
                if candidate == this.preferences.settings {
                    match section {
                        Section::Editor => this.refresh_source_threshold_field(cx),
                        Section::Images => this.refresh_image_directory_field(cx),
                        _ => {}
                    }
                }
                this.save_preferences(candidate, window, cx);
            }),
        )
        .mt_4()
        .into_any_element()
    }

    fn setting_switch(
        &self,
        key: &'static str,
        enabled: bool,
        field: SettingsField,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let translator = &self.copy.translator;
        div()
            .flex()
            .items_center()
            .gap_2()
            .mt_2()
            .child(label(translator, key))
            .child(
                settings_button(
                    &self.appearance,
                    key,
                    label(
                        translator,
                        if enabled {
                            "settings.enabled"
                        } else {
                            "settings.disabled"
                        },
                    ),
                    Some(enabled),
                    cx.listener(move |this, _, window, cx| {
                        let mut candidate = this.preferences.settings.clone();
                        let value = Some(!enabled);
                        match field {
                            SettingsField::BodyWrap => candidate.editor.body_wrap = value,
                            SettingsField::SourceWrap => candidate.editor.source_wrap = value,
                            SettingsField::CodeWrap => candidate.editor.code_wrap = value,
                            SettingsField::MermaidEnabled => candidate.plugins.mermaid = value,
                            SettingsField::TableEnabled => candidate.plugins.table = value,
                            SettingsField::ExportEnabled => candidate.plugins.export = value,
                            SettingsField::MathEnabled => candidate.plugins.math = value,
                            SettingsField::HighlightEnabled => candidate.plugins.highlight = value,
                            SettingsField::ImagePreviewEnabled => {
                                candidate.plugins.image_preview = value
                            }
                            _ => return,
                        }
                        this.save_preferences(candidate, window, cx);
                    }),
                )
                .aria_label(label(translator, key)),
            )
            .into_any_element()
    }

    fn render_image_directory(&self, page: &SettingsPage, cx: &mut Context<Self>) -> AnyElement {
        let text = |key| label(&self.copy.translator, key);
        section_panel(
            self.appearance.chrome("border", tokens::BORDER),
            "settings-images",
            text("settings.images"),
        )
        .child(div().text_sm().child(text("settings.image_directory")))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(page.image_directory.clone())
                .child(settings_button(
                    &self.appearance,
                    "apply-image-directory",
                    text("settings.apply"),
                    None,
                    cx.listener(|this, _, window, cx| this.submit_image_directory(window, cx)),
                )),
        )
        .when(page.image_directory_invalid, |row| {
            row.child(
                div()
                    .text_sm()
                    .text_color(rgb(self.appearance.field_colors().danger))
                    .child(text("settings.invalid_image_directory")),
            )
        })
        .child(self.reset_button(Section::Images, cx))
        .into_any_element()
    }

    fn submit_image_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let field = page.image_directory.read(cx);
        if field.is_composing() {
            return;
        }
        let directory = field.committed().to_string();
        if image_settings(&directory).is_none() {
            page.image_directory_invalid = true;
            cx.notify();
            return;
        }
        let mut candidate = self.preferences.settings.clone();
        candidate.images.directory = Some(directory);
        self.save_preferences(candidate, window, cx);
    }

    fn refresh_image_directory_field(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences.page else {
            return;
        };
        let directory = self.preferences.settings.effective().images.directory;
        page.image_directory_invalid = false;
        page.image_directory
            .update(cx, |field, cx| field.set_value(directory.into(), cx));
    }

    /// 采纳应用级所有者已由其它窗口发布的设置；本窗没有更新时不动。
    ///
    /// 设置本体经 `publish_preferences`，与本窗保存成功后的应用路径一致。
    /// 不触碰任何文档会话，因此输入、选区与撤销历史保持不变。
    pub(super) fn adopt_published_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.preferences.writing() {
            return false;
        }
        let (candidate, issues, generation) = cx.global::<SettingsGlobal>().with(|owner| {
            (
                owner.settings().clone(),
                owner.issues().to_vec(),
                owner.generation(),
            )
        });
        if generation <= self.preferences.generation {
            return false;
        }
        let Some(copy) = self.settings_copy_for(&candidate) else {
            return false;
        };
        if !self.preferences.adopt_published(generation, issues) {
            return false;
        }
        self.publish_preferences(candidate, copy, window, cx);
        self.update_menu(cx);
        true
    }

    pub(super) fn save_preferences(
        &mut self,
        candidate: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.writing() {
            // 写入在途时不能并发写盘；主题与外观类选择已由延迟重放覆盖，
            // 其余字段本次不写入，并明确告知用户稍后重试，不静默丢弃。
            self.state.feedback = Some("settings.save_busy");
            cx.notify();
            return;
        }
        // 文案必须在取得写入资格前准备好：失败时不能把所有者留在写入中。
        let Some(copy) = self.settings_copy_for(&candidate) else {
            self.setting_write_failed("settings.save_failed", cx);
            return;
        };
        let begin = cx
            .global_mut::<SettingsGlobal>()
            .with_mut(|owner| owner.begin(self.preferences.generation, candidate.clone()));
        match begin {
            Err(SettingsBeginError::Busy) => {
                self.state.feedback = Some("settings.save_busy");
                cx.notify();
            }
            Err(SettingsBeginError::NoStore) => {
                self.setting_write_failed("settings.save_failed", cx);
            }
            Ok(SettingsBegin::Unchanged) => {}
            Ok(SettingsBegin::Stale {
                current,
                generation,
            }) => {
                // 另一窗口已发布更新的代次：先采纳其设置，再提示本窗修改未写入。
                // 按字段重放本窗意图属于双窗接通（3.3）的职责。
                let Some(copy) = self.settings_copy_for(&current) else {
                    self.setting_write_failed("settings.save_failed", cx);
                    return;
                };
                self.preferences.generation = generation;
                self.publish_preferences(*current, copy, window, cx);
                self.setting_write_failed("settings.save_conflict", cx);
            }
            Ok(SettingsBegin::Prepared(change)) => {
                let worker = cx.background_executor().spawn(async move { change.save() });
                self.preferences.awaiting_save = true;
                cx.spawn_in(window, async move |weak, cx| {
                    let save = worker.await;
                    // 发起窗口可先关闭，磁盘回执仍须归还应用级写入资格。
                    let settled = gpui::AsyncApp::update(cx, |app| {
                        let settled = app
                            .global::<SettingsGlobal>()
                            .with_mut(|owner| owner.settle(save));
                        if matches!(settled, SettingsSettle::Published { .. }) {
                            app.refresh_windows();
                        }
                        settled
                    });
                    let _ = weak.update_in(cx, |this, window, cx| {
                        this.preferences.awaiting_save = false;
                        match settled {
                            SettingsSettle::Published { generation } => {
                                this.preferences.generation = generation;
                                this.preferences.startup_issues.clear();
                                this.publish_preferences(candidate, copy, window, cx);
                                if is_settings_write_feedback(this.state.feedback) {
                                    this.state.feedback = None;
                                }
                            }
                            other => {
                                let key = settings_failure_key(&other);
                                this.setting_write_failed(key, cx);
                            }
                        }
                        this.update_menu(cx);
                        this.persist_theme_reselections(window, cx);
                        this.apply_deferred_choices(window, cx);
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            }
        }
    }

    /// 目标语言与当前文案不同时准备新文案；翻译失败返回 `None`。
    fn settings_copy_for(&self, settings: &Settings) -> Option<Option<NativeWindowCopy>> {
        let locale = crate::native::startup_locale(
            settings.effective().general.language,
            self.preferences.system_locale,
            false,
        )
        .0;
        if locale == self.copy.translator.locale() {
            return Some(None);
        }
        Translator::embedded(locale)
            .map_err(|error| error.to_string())
            .and_then(NativeWindowCopy::new)
            .ok()
            .map(Some)
    }

    /// 按结算后的设置逐项重放。没有发起写入的选择不会阻塞剩余队列。
    fn apply_deferred_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while !self.preferences.writing()
            && let Some(choice) = self.preferences.deferred.next()
        {
            match choice {
                DeferredChoice::AppearanceMode(mode) => {
                    self.select_appearance_mode(mode, window, cx);
                }
                DeferredChoice::ThemeFamily(family) => {
                    self.select_bundled_theme(family, window, cx)
                }
                DeferredChoice::InstalledTheme(id) => self.select_installed_theme(&id, window, cx),
                DeferredChoice::InstalledCodeTheme(id) => {
                    self.select_installed_code_theme(&id, window, cx);
                }
                DeferredChoice::CodeTheme(choice) => self.select_code_theme(choice, window, cx),
                DeferredChoice::CodeMode(choice) => self.select_code_mode(choice, window, cx),
            }
        }
    }

    fn select_code_theme(
        &mut self,
        choice: HighlightThemeChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.writing() {
            self.preferences.defer(DeferredChoice::CodeTheme(choice));
            self.state.feedback = Some("settings.saving");
            cx.notify();
            return;
        }
        let mut candidate = self.preferences.settings.clone();
        candidate.highlight.code_theme = Some(choice);
        candidate.highlight.installed_theme = None;
        self.save_preferences(candidate, window, cx);
    }

    fn select_code_mode(
        &mut self,
        choice: HighlightModeChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.writing() {
            self.preferences.defer(DeferredChoice::CodeMode(choice));
            self.state.feedback = Some("settings.saving");
            cx.notify();
            return;
        }
        let mut candidate = self.preferences.settings.clone();
        candidate.highlight.code_mode = Some(choice);
        self.save_preferences(candidate, window, cx);
    }

    fn publish_preferences(
        &mut self,
        candidate: Settings,
        copy: Option<NativeWindowCopy>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let threshold_changed = self
            .preferences
            .settings
            .editor
            .large_document_source_threshold_bytes
            != candidate.editor.large_document_source_threshold_bytes;
        let theme_identity_changed = self.preferences.settings.appearance.installed_theme
            != candidate.appearance.installed_theme
            || self.preferences.settings.highlight.installed_theme
                != candidate.highlight.installed_theme;
        let previous_settings = std::mem::replace(&mut self.preferences.settings, candidate);
        let previous = previous_settings.effective();
        self.publish_theme_preferences(&previous_settings);
        if threshold_changed {
            self.state.set_large_document_source_threshold(
                self.preferences
                    .settings
                    .effective()
                    .editor
                    .large_document_source_threshold_bytes,
            );
            self.refresh_source_threshold_field(cx);
        }
        let effective = self.preferences.settings.effective();
        if effective.appearance.mode != previous.appearance.mode {
            // 原生外观是应用级的：任一窗口发布即影响本进程所有原生窗口。
            cx.set_window_appearance(super::platform_appearance(effective.appearance.mode));
        }
        if effective.images != previous.images {
            if let Some(settings) = image_settings(&effective.images.directory) {
                self.state.publish_image_settings(settings);
            }
            self.refresh_image_directory_field(cx);
        }
        if theme_identity_changed
            || effective.highlight != previous.highlight
            || effective.appearance != previous.appearance
        {
            self.content_plugins.highlight = effective.highlight;
            self.content_plugins.app_theme = effective.appearance.theme;
            self.content_plugins.app_mode =
                super::effective_content_mode(effective.appearance.mode, window.appearance());
            self.plugins.advance_theme_generation();
        }
        if effective.appearance.body_size != previous.appearance.body_size
            || effective.appearance.line_height != previous.appearance.line_height
        {
            // 先让外观跟上新覆盖，再把生效值写回输入框：
            // 清除覆盖后输入框要立刻显示主题值而不是旧的覆盖值。
            self.synchronize_appearance(window, cx);
            self.refresh_typography_fields(cx);
        }
        self.document_export
            .apply_preferences(self.preferences.settings.export);
        self.formula_settings
            .apply_preferences(self.preferences.settings.formula);
        self.diagram_settings
            .apply_preferences(&self.preferences.settings.diagram);
        if effective.plugins != previous.plugins {
            self.content_plugins.plugins = effective.plugins;
            let generation = self
                .plugins
                .publish_enabled(crate::enabled_capabilities(effective.plugins));
            if effective.plugins.image_preview != previous.plugins.image_preview {
                self.apply_preview_enabled(effective.plugins.image_preview, generation, window, cx);
            }
            if previous.plugins.export && !effective.plugins.export {
                self.cancel_export_wait(&super::document_export::CancelExportWait, window, cx);
                self.invalidate_document_export();
                self.dismiss_pdf_margins(window, cx);
            }
            if previous.plugins.math && !effective.plugins.math {
                self.dismiss_formula_color(window, cx);
            }
            if let Some(page) = &mut self.preferences.page
                && !PreferenceSection::visible(&self.preferences.settings)
                    .contains(&page.active_section)
            {
                page.active_section = PreferenceSection::Plugins;
                page.sections.scroll_to_top_of_item(5);
                page.focus.focus(window, cx);
            }
        }
        let autosave = effective.general.autosave;
        if self.autosave_enabled != autosave {
            self.autosave_enabled = autosave;
            if autosave {
                self.note_document_activity(window, cx);
            } else {
                self.autosave_task = None;
                if let Some(document) = self
                    .state
                    .session_mut()
                    .and_then(|session| session.document_mut())
                {
                    document.cancel_autosave();
                }
            }
        }
        if let Some(copy) = copy {
            if let Some((panel, _)) = &self.find_panel {
                panel.update(cx, |panel, cx| {
                    panel.set_translator(copy.translator.clone(), cx)
                });
            }
            if let Some(page) = &self.preferences.page {
                let placeholder = label(&copy.translator, "settings.source_threshold");
                page.threshold
                    .update(cx, |field, cx| field.set_placeholder(placeholder, cx));
                let placeholder = label(&copy.translator, "settings.image_directory");
                page.image_directory
                    .update(cx, |field, cx| field.set_placeholder(placeholder, cx));
                let placeholder = label(&copy.translator, "settings.body_size");
                page.body_size
                    .update(cx, |field, cx| field.set_placeholder(placeholder, cx));
                let placeholder = label(&copy.translator, "settings.line_height");
                page.line_height
                    .update(cx, |field, cx| field.set_placeholder(placeholder, cx));
            }
            self.copy = copy;
            self.invalidate_statistics();
            self.refresh_statistics(window, cx);
        }
    }

    fn setting_write_failed(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.state.feedback = Some(key);
        cx.notify();
    }
}

/// 设置写入失败的反馈键。
///
/// 不同原因给出不同说明：未确认写入、目标被改动、目标不可写、超限、
/// 内容未通过校验都各有处置方式，不能共用一句“保存失败”。
fn settings_failure_key(settle: &SettingsSettle) -> &'static str {
    match settle {
        SettingsSettle::Published { .. } => "settings.save_failed",
        SettingsSettle::Failed(error) => settings_store_failure_key(error),
        // 没有可写入的基线说明磁盘上的设置已被改动，本次没有写入。
        SettingsSettle::Skipped => "settings.save_conflict",
        SettingsSettle::Uncertain => "settings.save_uncertain",
    }
}

fn settings_store_failure_key(error: &SettingsStoreError) -> &'static str {
    match error {
        SettingsStoreError::InvalidPath => "settings.save_path",
        SettingsStoreError::InvalidValues => "settings.save_invalid",
        SettingsStoreError::TooLarge => "settings.save_too_large",
        SettingsStoreError::TargetChanged => "settings.save_conflict",
        SettingsStoreError::TargetRefused => "settings.save_refused",
        SettingsStoreError::CleanupFailed(_) => "settings.save_failed",
        SettingsStoreError::Io(_) => "settings.save_failed",
    }
}

/// 反馈键是否属于设置写入结果；成功写入后这类提示应一并清除。
fn is_settings_write_feedback(key: Option<&'static str>) -> bool {
    key.is_some_and(|key| key.starts_with("settings.save_") || key == "settings.saving")
}

pub(super) fn image_settings(directory: &str) -> Option<crate::document::ImageSettings> {
    use crate::document::{ImageDirectory, ImageSettings};
    let path = std::path::Path::new(directory);
    let directory = if path.is_absolute() {
        ImageDirectory::Absolute(path.to_path_buf())
    } else {
        ImageDirectory::Relative(directory.to_owned())
    };
    let settings = ImageSettings { directory };
    settings.validate().ok()?;
    Some(settings)
}

fn section_panel(border: u32, id: &'static str, title: SharedString) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .mt_6()
        .pt_5()
        .border_t_1()
        .border_color(rgb(border))
        .child(div().text_xl().child(title))
}

pub(super) fn action_choices(theme: &NativeTheme, items: Vec<gpui::MenuItem>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .children(items.into_iter().enumerate().filter_map(|(index, item)| {
            let gpui::MenuItem::Action {
                name,
                action,
                checked,
                disabled,
                ..
            } = item
            else {
                return None;
            };
            Some(
                settings_button(
                    theme,
                    "setting-action",
                    name,
                    Some(checked),
                    move |_, window, cx| {
                        if !disabled {
                            window.dispatch_action(action.boxed_clone(), cx);
                        }
                    },
                )
                .id(index),
            )
        }))
        .into_any_element()
}

/// 外框与裁剪区同为窗口绘制坐标。只补足被裁掉的垂直距离。
fn reveal_focus_offset(
    offset: Pixels,
    max: Pixels,
    control: Bounds<Pixels>,
    clip: Bounds<Pixels>,
) -> Pixels {
    let delta = if control.size.height > clip.size.height || control.top() < clip.top() {
        clip.top() - control.top()
    } else if control.bottom() > clip.bottom() {
        clip.bottom() - control.bottom()
    } else {
        return offset;
    };
    (offset + delta).clamp(-max, px(0.))
}

pub(super) fn settings_button(
    theme: &NativeTheme,
    id: &'static str,
    label: SharedString,
    selected: Option<bool>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    // 颜色跟随有效主题的 application.colors；缺失时回退到 M1 白天值。
    // 激活底色与悬停底色的 alpha 与白天 ACCENT_SOFT / HOVER 一致。
    let text = theme.chrome("text", tokens::TEXT);
    let accent = theme.chrome("accent", tokens::ACCENT);
    let accent_soft = (accent << 8) | 0x1A;
    let hover = (text << 8) | 0x0D;
    report_focus_geometry(div())
        .id(id)
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .aria_label(label.clone())
        .when_some(selected, |button, selected| button.aria_selected(selected))
        .flex()
        .items_center()
        .h(px(30.0))
        .px_3()
        .text_sm()
        .border_1()
        .border_color(rgba(tokens::TRANSPARENT_BORDER))
        .rounded_md()
        .cursor_pointer()
        .hover(move |style| style.bg(rgba(hover)))
        .focus(move |style| style.border_color(rgb(accent)))
        .when(selected == Some(true), |button| {
            button.bg(rgba(accent_soft)).text_color(rgb(accent))
        })
        .on_click(on_click)
        .child(label)
}

impl NativeDocumentWindow {
    /// 把当前主题配色推送给偏好设置页的输入框。
    pub(super) fn push_preference_colors(&self, colors: ChromeColors, cx: &mut Context<Self>) {
        let Some(page) = &self.preferences.page else {
            return;
        };
        for field in [
            &page.image_directory,
            &page.threshold,
            &page.body_size,
            &page.line_height,
        ] {
            field.update(cx, |field, cx| field.set_colors(colors, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use aline_app_core::{
        HighlightModeChoice, HighlightThemeChoice, Locale, Settings, SettingsIssue,
    };

    use super::{
        DeferredChoice, DeferredChoices, Preferences, SettingsSettle, SettingsStoreError,
        settings_failure_key,
    };

    #[test]
    fn tab_focus_scrolls_only_enough_to_reveal_the_control() {
        use gpui::{Bounds, point, px, size};

        let bounds = |top, height| Bounds::new(point(px(0.), px(top)), size(px(100.), px(height)));
        let clip = bounds(100., 300.);
        let offset = |control| super::reveal_focus_offset(px(-200.), px(500.), control, clip);
        assert_eq!(offset(bounds(250., 30.)), px(-200.));
        assert_eq!(offset(bounds(85., 30.)), px(-185.));
        assert_eq!(offset(bounds(395., 30.)), px(-225.));
        assert_eq!(offset(bounds(-200., 30.)), px(0.));
        assert_eq!(offset(bounds(800., 30.)), px(-500.));
        assert_eq!(offset(bounds(100., 500.)), px(-200.));
    }

    fn preferences(generation: u64, startup_issues: Vec<SettingsIssue>) -> Preferences {
        Preferences::new(
            Settings::default(),
            startup_issues,
            generation,
            Locale::ZhCn,
            false,
        )
    }

    #[test]
    fn a_newer_published_generation_is_adopted_with_its_issues() {
        let loaded = Settings::load("[general]\nautosave = \"private\"\n");
        assert_eq!(loaded.issues.len(), 1);
        let mut preferences = preferences(0, loaded.issues);
        assert!(preferences.adopt_published(2, Vec::new()));
        assert_eq!(preferences.generation, 2);
        assert!(preferences.startup_issues.is_empty());
    }

    #[test]
    fn equal_or_older_published_generations_leave_the_window_copy_alone() {
        let loaded = Settings::load("[general]\nautosave = \"private\"\n");
        assert_eq!(loaded.issues.len(), 1);
        let mut preferences = preferences(2, loaded.issues);
        assert!(!preferences.adopt_published(2, Vec::new()));
        assert!(!preferences.adopt_published(1, Vec::new()));
        assert_eq!(preferences.generation, 2);
        assert_eq!(preferences.startup_issues.len(), 1);
    }

    #[test]
    fn deferred_choices_keep_latest_intent_for_each_field() {
        use DeferredChoice::*;
        let mut pending = DeferredChoices::default();
        pending.push(AppearanceMode(aline_app_core::AppearanceMode::Dark));
        pending.push(InstalledTheme("custom".into()));
        pending.push(InstalledCodeTheme("custom-code".into()));
        pending.push(CodeMode(HighlightModeChoice::Sepia));
        pending.push(ThemeFamily(aline_app_core::ThemeFamily::Notion));
        pending.push(CodeTheme(HighlightThemeChoice::FollowApp));
        pending.push(AppearanceMode(aline_app_core::AppearanceMode::Light));

        assert_eq!(pending.next(), Some(CodeMode(HighlightModeChoice::Sepia)));
        assert_eq!(
            pending.next(),
            Some(ThemeFamily(aline_app_core::ThemeFamily::Notion))
        );
        assert_eq!(
            pending.next(),
            Some(CodeTheme(HighlightThemeChoice::FollowApp))
        );
        assert_eq!(
            pending.next(),
            Some(AppearanceMode(aline_app_core::AppearanceMode::Light))
        );
        assert_eq!(pending.next(), None);
    }

    #[test]
    fn settings_write_failures_map_to_distinct_keys() {
        assert_eq!(
            settings_failure_key(&SettingsSettle::Uncertain),
            "settings.save_uncertain"
        );
        for (error, key) in [
            (SettingsStoreError::TargetChanged, "settings.save_conflict"),
            (SettingsStoreError::TargetRefused, "settings.save_refused"),
            (SettingsStoreError::TooLarge, "settings.save_too_large"),
            (SettingsStoreError::InvalidValues, "settings.save_invalid"),
            (SettingsStoreError::InvalidPath, "settings.save_path"),
            (
                SettingsStoreError::Io(std::io::ErrorKind::PermissionDenied),
                "settings.save_failed",
            ),
            (
                SettingsStoreError::CleanupFailed(std::io::ErrorKind::PermissionDenied),
                "settings.save_failed",
            ),
        ] {
            assert_eq!(settings_failure_key(&SettingsSettle::Failed(error)), key);
        }
        // 没有基线说明磁盘上的设置已被改动，本次没有写入。
        assert_eq!(
            settings_failure_key(&SettingsSettle::Skipped),
            "settings.save_conflict"
        );
    }
}
