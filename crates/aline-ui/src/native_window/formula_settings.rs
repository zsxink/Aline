//! 数学公式背景的宿主配置，独立于源文档和 Mermaid 主题。

use aline_app_core::{FormulaBackground as Background, FormulaOverrides, Translator};
use aline_plugin::CapabilityId;
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Menu, MenuItem, MouseButton, Role, SharedString,
    Window, div, prelude::*, px, rgb,
};

use super::{
    NativeDocumentWindow,
    focus_geometry::report_focus_geometry,
    text_field::{ChromeColors, TextField},
    tokens,
};

gpui::actions!(
    m4_formula,
    [FollowFormulaSurface, TransparentFormula, EditFormulaColor]
);

pub(super) struct FormulaColorEditor {
    field: Entity<TextField>,
    return_focus: Option<FocusHandle>,
    invalid: bool,
}

#[derive(Default)]
pub(super) struct FormulaSettings {
    background: Background,
    editor: Option<FormulaColorEditor>,
}

impl FormulaSettings {
    pub(super) fn follows_content(&self) -> bool {
        self.background == Background::Content
    }

    pub(super) fn background(&self, content_background: u32) -> Option<u32> {
        match self.background {
            Background::Content => Some(content_background),
            Background::Transparent => None,
            Background::Custom([red, green, blue]) => {
                Some(u32::from_be_bytes([0, red, green, blue]))
            }
        }
    }

    pub(super) fn apply_preferences(&mut self, settings: FormulaOverrides) {
        self.background = settings.background.unwrap_or_default();
    }

    pub(super) fn menu(&self, translator: &Translator) -> Menu {
        let title = super::preferences::label(translator, "formula.menu");
        Menu::new(title).items(self.options(translator))
    }

    pub(super) fn options(&self, translator: &Translator) -> Vec<MenuItem> {
        let text = |key| {
            translator
                .t(key)
                .map(SharedString::from)
                .unwrap_or_default()
        };
        vec![
            MenuItem::action(text("formula.follow"), FollowFormulaSurface)
                .checked(self.background == Background::Content),
            MenuItem::action(text("formula.transparent"), TransparentFormula)
                .checked(self.background == Background::Transparent),
            MenuItem::action(text("formula.custom"), EditFormulaColor)
                .checked(matches!(self.background, Background::Custom(_))),
        ]
    }
}

pub(super) fn prefers_light_ink(background: u32) -> bool {
    let linear = |shift| {
        let value = f64::from((background >> shift) & 0xff_u32) / 255.;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0);
    luminance < 0.179
}

fn parse_color(text: &str) -> Option<u32> {
    let digits = text.trim().strip_prefix('#')?;
    (digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

impl NativeDocumentWindow {
    pub(super) fn formula_surface(&self) -> u32 {
        self.appearance
            .content(&["formula", "background"], tokens::SURFACE)
    }

    pub(super) fn formula_color(&self) -> Option<[u8; 3]> {
        if !self.formula_settings.follows_content() {
            return None;
        }
        let fallback = if prefers_light_ink(self.formula_surface()) {
            tokens::INK_ON_DARK
        } else {
            tokens::INK_ON_LIGHT
        };
        let color = self.appearance.content(&["formula", "color"], fallback);
        let [_, red, green, blue] = color.to_be_bytes();
        Some([red, green, blue])
    }

    pub(super) fn follow_formula_surface(
        &mut self,
        _: &FollowFormulaSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_formula_background(Background::Content, window, cx);
    }

    pub(super) fn transparent_formula(
        &mut self,
        _: &TransparentFormula,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_formula_background(Background::Transparent, window, cx);
    }

    pub(super) fn edit_formula_color(
        &mut self,
        _: &EditFormulaColor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.check_capability(CapabilityId::MATH).is_err()
            || self.state.open_blocked_by_composition()
        {
            return;
        }
        if let Some(editor) = self.formula_settings.editor.as_ref() {
            let focus = editor.field.read(cx).focus.clone();
            focus.focus(window, cx);
            return;
        }
        let prompt = self
            .copy
            .translator
            .t("formula.color_example")
            .map(SharedString::from)
            .unwrap_or_default();
        let initial: SharedString = format!(
            "#{:06X}",
            self.formula_settings
                .background(self.formula_surface())
                .unwrap_or_else(|| self.formula_surface())
        )
        .into();
        let field =
            cx.new(|cx| TextField::new("formula-color-input", prompt, px(140.), initial, cx));
        let return_focus = window.focused(cx);
        let focus = field.read(cx).focus.clone();
        focus.focus(window, cx);
        self.formula_settings.editor = Some(FormulaColorEditor {
            field,
            return_focus,
            invalid: false,
        });
        cx.notify();
    }

    fn apply_formula_background(
        &mut self,
        background: Background,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.check_capability(CapabilityId::MATH).is_ok() {
            let mut candidate = self.preferences.settings().clone();
            candidate.formula.background = Some(background);
            self.save_preferences(candidate, window, cx);
            self.dismiss_formula_color(window, cx);
        }
    }

    fn accept_formula_color(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.formula_settings.editor.as_mut() else {
            return;
        };
        let field = editor.field.read(cx);
        if field.is_composing() {
            return;
        }
        if let Some(color) = parse_color(&field.committed()) {
            let [_, red, green, blue] = color.to_be_bytes();
            self.apply_formula_background(Background::Custom([red, green, blue]), window, cx);
        } else {
            editor.invalid = true;
            cx.notify();
        }
    }

    pub(super) fn dismiss_formula_color(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = self.formula_settings.editor.take() else {
            return false;
        };
        editor
            .return_focus
            .unwrap_or_else(|| self.focus.clone())
            .focus(window, cx);
        cx.notify();
        true
    }

    pub(super) fn render_formula_color(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.formula_settings.editor.as_ref()?;
        let text = |key| {
            self.copy
                .translator
                .t(key)
                .map(SharedString::from)
                .unwrap_or_default()
        };
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let button = |id,
                      label: SharedString,
                      action: fn(&mut Self, &mut Window, &mut Context<Self>),
                      cx: &mut Context<Self>| {
            report_focus_geometry(div())
                .id(id)
                .role(Role::Button)
                .aria_label(label.clone())
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .border_1()
                .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
                .focus(move |style| style.border_color(rgb(accent)))
                .rounded_md()
                .px_3()
                .py_1()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        action(this, window, cx);
                    }),
                )
                .on_key_down(
                    cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            action(this, window, cx);
                            cx.stop_propagation();
                        }
                    }),
                )
                .child(label)
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_3()
                .p_3()
                .bg(rgb(self.appearance.chrome("surface", tokens::SURFACE)))
                .child(text("formula.color_label"))
                .child(editor.field.clone())
                .child(button(
                    "formula-color-accept",
                    self.copy.insert.confirm.clone(),
                    Self::accept_formula_color,
                    cx,
                ))
                .child(button(
                    "formula-color-cancel",
                    self.copy.insert.cancel.clone(),
                    |this, window, cx| {
                        this.dismiss_formula_color(window, cx);
                    },
                    cx,
                ))
                .when(editor.invalid, |panel| {
                    panel.child(text("formula.color_invalid"))
                })
                .into_any_element(),
        )
    }
}

impl NativeDocumentWindow {
    /// 把当前主题配色推送给公式背景色输入框。
    pub(super) fn push_formula_colors(&self, colors: ChromeColors, cx: &mut Context<Self>) {
        if let Some(editor) = &self.formula_settings.editor {
            editor
                .field
                .update(cx, |field, cx| field.set_colors(colors, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_color_only_accepts_a_complete_rgb_hex_value() {
        assert!(prefers_light_ink(0x121212));
        assert!(!prefers_light_ink(0xFFC555));
        assert_eq!(parse_color(" #a0f0C1 "), Some(0xA0F0C1));
        for bad in ["#fff", "ffffff", "#gg0000", "#ffffff80", "#x00000"] {
            assert_eq!(parse_color(bad), None);
        }
    }

    #[test]
    fn content_background_follows_theme_and_user_choices_take_precedence() {
        let mut settings = FormulaSettings::default();
        let dark_background = 0x121212;
        assert_eq!(settings.background(dark_background), Some(dark_background));
        settings.background = Background::Transparent;
        assert_eq!(settings.background(dark_background), None);
        settings.background = Background::Custom([0xFE, 0xD0, 0x80]);
        assert_eq!(settings.background(dark_background), Some(0xFED080));
    }
}
