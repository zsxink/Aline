//! 根据原生窗口的逻辑宽度排布设置页。导航与内容复用窗口持有的分区顺序和滚动句柄。

use aline_app_core::Section;
use gpui::{AnyElement, Context, FontWeight, ObjectFit, div, img, prelude::*, px, rgb};

use super::{
    ClosePreferences, NativeDocumentWindow, PreferenceSection, SettingsPage, ShowAbout,
    ShowShortcuts, label, settings_control,
};
use crate::native_window::{
    tokens,
    toolbar_icons::{icon, tooltip},
};

#[derive(Clone, Copy)]
pub(super) struct SettingsLayout {
    compact: bool,
    navigation: f32,
    pub(super) gutter: f32,
    pub(super) top: f32,
}

impl SettingsLayout {
    /// 原型的窄窗断点、两档导航宽度和正文限宽，均按逻辑像素测量。
    pub(super) fn for_window(width: f32) -> Self {
        if width <= 760.0 {
            return Self {
                compact: true,
                navigation: 56.,
                gutter: 16.,
                top: 18.,
            };
        }
        let navigation = (width * 0.18).clamp(210., 254.);
        let gutter = ((width - navigation) * 0.05)
            .clamp(24., 82.)
            .max((width - navigation - 716.) / 2.);
        Self {
            compact: false,
            navigation,
            gutter,
            top: 24.,
        }
    }
}

impl PreferenceSection {
    const fn icon_path(self) -> &'static str {
        match self {
            Self::General => "M3 7H7M11 7H21M3 17H13M17 17H21M7 5H11V9H7ZM13 15H17V19H13Z",
            Self::Appearance => "M14 3A9 9 0 1 0 21 13A8 8 0 0 1 14 3Z",
            Self::Editor => "M4 16L17 3L21 7L8 20L3 21ZM14 6L18 10",
            Self::Images => "M3 4H21V20H3ZM3 16L8 11L13 16L17 12L21 16M15 8H16",
            Self::Advanced => "M4 5H20M4 12H20M4 19H20M8 3V7M15 10V14M11 17V21",
            Self::Plugins => "M8 3V8M16 3V8M5 8H19V12A7 7 0 0 1 5 12ZM12 19V22",
            Self::Mermaid => "M8 3H16V8H8ZM4 16H10V21H4ZM14 16H20V21H14ZM12 8V12M7 16V12H17V16",
            Self::Export => "M12 15V3M7 8L12 3L17 8M4 13V21H20V13",
            Self::Math => "M19 6V4H5L13 12L5 20H19V18",
            Self::Highlight => "M7 7L2 12L7 17M17 7L22 12L17 17M14 3L10 21",
        }
    }
}

impl NativeDocumentWindow {
    /// 每个分区对应滚动容器的一个直接子元素，导航序号不受子控件数量影响。
    pub(super) fn settings_section(
        &self,
        section: PreferenceSection,
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let reset = match section {
            PreferenceSection::General => Some(Section::General),
            PreferenceSection::Appearance => Some(Section::Appearance),
            PreferenceSection::Editor => Some(Section::Editor),
            PreferenceSection::Images => Some(Section::Images),
            PreferenceSection::Advanced => None,
            PreferenceSection::Plugins => Some(Section::Plugins),
            PreferenceSection::Mermaid => Some(Section::Diagram),
            PreferenceSection::Export => Some(Section::Export),
            PreferenceSection::Math => Some(Section::Formula),
            PreferenceSection::Highlight => Some(Section::Highlight),
        };
        div()
            .id(section.title())
            .pb(px(26.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(px(12.))
                    .child(
                        div()
                            .text_size(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label(&self.copy.translator, section.title())),
                    )
                    .when_some(reset, |heading, key| {
                        heading.child(self.reset_button(key, cx))
                    }),
            )
            .child(
                div()
                    .when(section != PreferenceSection::Appearance, |group| {
                        group
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
                            .px(px(15.))
                            .py(px(6.))
                    })
                    .child(content),
            )
            .into_any_element()
    }

    pub(super) fn settings_navigation(
        &self,
        layout: SettingsLayout,
        page: &SettingsPage,
        sections: &[PreferenceSection],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = |key| label(&self.copy.translator, key);
        let muted = rgb(self.appearance.chrome("muted", tokens::SECONDARY));
        let accent = rgb(self.appearance.chrome("accent", tokens::ACCENT));
        let compact = layout.compact;
        let button = |id, key, path, action: &'static dyn gpui::Action| {
            let name = text(key);
            settings_control(
                &self.appearance,
                id,
                name.clone(),
                None,
                move |_, window, cx| {
                    window.dispatch_action(action.boxed_clone(), cx);
                },
            )
            .h(px(30.))
            .gap(px(10.))
            .text_color(muted)
            .when(compact, |b| b.px_0().justify_center())
            .flex_none()
            .when(compact, |b| {
                let name = name.clone();
                b.tooltip(move |_, cx| tooltip(name.clone(), cx))
            })
            .child(icon(path).size(px(15.)).text_color(muted))
            .when(!compact, |b| b.child(name))
        };
        let shortcuts = button(
            "settings-shortcuts",
            "settings.shortcuts",
            "M2 5H22V19H2ZM6 9H7M10 9H11M14 9H15M18 9H19M6 12H7M10 12H11M14 12H15M18 12H19M8 15H16",
            &ShowShortcuts,
        );
        let about = button(
            "settings-about",
            "settings.about",
            "M21 12A9 9 0 1 1 3 12A9 9 0 1 1 21 12ZM12 11V16M12 8V8.3",
            &ShowAbout,
        );

        div()
            .id("settings-navigation")
            .w(px(layout.navigation))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(self.appearance.chrome("sidebar", tokens::SURFACE)))
            .px(px(if compact { 8. } else { 10. }))
            .pb(px(8.))
            .gap(px(2.))
            .child(
                div()
                    .id("settings-navigation-items")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .overflow_y_scroll()
                    .track_scroll(&page.navigation)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .h(px(36.))
                            .items_center()
                            .gap(px(10.))
                            .when(compact, |brand| brand.justify_center())
                            .when(!compact, |brand| brand.px(px(8.)))
                            .child(
                                img(self.brand.clone())
                                    .size(px(23.))
                                    .object_fit(ObjectFit::Contain),
                            )
                            .when(!compact, |brand| {
                                brand
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(15.))
                                    .child(self.copy.title.clone())
                                    .child(text("settings.menu"))
                            }),
                    )
                    .children(
                        sections
                            .iter()
                            .copied()
                            .enumerate()
                            .map(|(index, section)| {
                                let group = match index {
                                    0 => Some("settings.application_group"),
                                    6 => Some("settings.plugin_group"),
                                    _ => None,
                                };
                                let key = section.title();
                                let name = text(key);
                                let selected = page.active_section == section;
                                let color = if selected {
                                    accent
                                } else {
                                    rgb(self.appearance.chrome("text", tokens::TEXT))
                                };
                                let button = settings_control(
                                    &self.appearance,
                                    key,
                                    name.clone(),
                                    Some(selected),
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(page) = &mut this.preferences.page {
                                            page.active_section = section;
                                            page.sections.scroll_to_top_of_item(index);
                                            cx.notify();
                                        }
                                    }),
                                )
                                .w_full()
                                .h(px(32.))
                                .gap(px(10.))
                                .text_size(px(12.5))
                                .text_color(color)
                                .when(compact, |button| {
                                    button
                                        .px_0()
                                        .justify_center()
                                        .tooltip(move |_, cx| tooltip(name.clone(), cx))
                                })
                                .child(
                                    icon(section.icon_path())
                                        .size(px(15.))
                                        .text_color(if selected { accent } else { muted }),
                                )
                                .when(!compact, |button| button.child(text(key)))
                                .when(selected, |button| button.font_weight(FontWeight::SEMIBOLD));
                                div()
                                    .flex_none()
                                    .when(index == 6, |row| {
                                        row.mt(px(if compact { 10. } else { 14. }))
                                    })
                                    .when_some(group.filter(|_| !compact), |row, key| {
                                        row.child(
                                            div()
                                                .px_3()
                                                .pt(px(10.))
                                                .pb(px(5.))
                                                .text_size(px(11.))
                                                .text_color(muted)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(text(key)),
                                        )
                                    })
                                    .child(button)
                            }),
                    ),
            )
            .child(shortcuts)
            .child(about)
            .into_any_element()
    }

    pub(super) fn settings_header(
        &self,
        page: &SettingsPage,
        layout: SettingsLayout,
    ) -> AnyElement {
        let text = |key| label(&self.copy.translator, key);
        let muted = rgb(self.appearance.chrome("muted", tokens::SECONDARY));
        let section = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(self.appearance.chrome("text", tokens::TEXT)))
            .child(text(page.active_section.title()));
        let close = settings_control(
            &self.appearance,
            "close-preferences",
            text("settings.back"),
            None,
            |_, window, cx| window.dispatch_action(Box::new(ClosePreferences), cx),
        )
        .gap(px(5.))
        .text_color(muted)
        .child(icon("M15 6L9 12L15 18").size(px(13.)).text_color(muted))
        .child(text("settings.back"))
        .track_focus(&page.focus);
        div()
            .flex()
            .items_center()
            .flex_none()
            .h(px(36.))
            .gap_2()
            .px(px(if layout.compact { 16. } else { 20. }))
            .border_b_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .text_color(muted)
            .text_size(px(12.))
            .child(text(match page.active_section {
                PreferenceSection::Mermaid
                | PreferenceSection::Math
                | PreferenceSection::Export
                | PreferenceSection::Highlight => "settings.plugin_group",
                _ => "settings.application_group",
            }))
            .child(icon("M9 6L15 12L9 18").size(px(13.)).text_color(muted))
            .child(section)
            .when(self.preferences.writing(), |row| {
                row.child(text("settings.saving"))
            })
            .child(close)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{PreferenceSection, SettingsLayout};
    use aline_app_core::Settings;

    #[test]
    fn settings_navigation_and_reading_width_follow_prototype_breakpoints() {
        let narrow = SettingsLayout::for_window(760.);
        assert!(narrow.compact);
        assert_eq!(
            (narrow.navigation, narrow.gutter, narrow.top),
            (56., 16., 18.)
        );
        let regular = SettingsLayout::for_window(761.);
        assert!(!regular.compact);
        assert_eq!((regular.navigation, regular.top), (210., 24.));
        let wide = SettingsLayout::for_window(1600.);
        assert_eq!(1600. - wide.navigation - 2. * wide.gutter, 716.);
    }

    #[test]
    fn plugin_navigation_follows_visible_sections_when_the_first_plugin_is_hidden() {
        let mut settings = Settings::default();
        settings.plugins.mermaid = Some(false);
        use PreferenceSection::*;
        assert!(
            PreferenceSection::visible(&settings)
                == [
                    General, Appearance, Editor, Images, Advanced, Plugins, Export, Math, Highlight
                ]
        );
        settings.plugins.export = Some(false);
        settings.plugins.math = Some(false);
        settings.plugins.highlight = Some(false);
        assert!(
            PreferenceSection::visible(&settings)
                == [General, Appearance, Editor, Images, Advanced, Plugins]
        );
    }
}
