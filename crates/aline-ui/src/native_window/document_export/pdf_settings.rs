//! PDF 选项由正文导出宿主持有，选择输出文件前转换为受检页盒。

use aline_app_core::{ExportMargins, ExportOrientation, ExportOverrides, ExportPaper, Translator};
use aline_plugin::document_export::{PdfMargins, PdfOrientation, PdfPage, PdfPaper};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, MenuItem, MouseButton, Role, SharedString, Window,
    div, prelude::*, px, rgb,
};

use crate::native_window::{
    NativeDocumentWindow,
    focus_geometry::report_focus_geometry,
    text_field::{ChromeColors, TextField},
    tokens,
};

#[derive(Clone, Copy, PartialEq)]
enum PdfSetting {
    Paper(PdfPaper),
    Orientation(PdfOrientation),
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = m4_export, no_json)]
pub(in crate::native_window) struct ChangePdfSetting(PdfSetting);

gpui::actions!(m4_export, [EditPdfMargins]);

pub(super) struct PdfSettings {
    paper: PdfPaper,
    orientation: PdfOrientation,
    margins: PdfMargins,
    editor: Option<MarginsEditor>,
}

struct MarginsEditor {
    fields: [Entity<TextField>; 4],
    return_focus: FocusHandle,
    invalid: bool,
}

impl Default for PdfSettings {
    fn default() -> Self {
        Self {
            paper: PdfPaper::A4,
            orientation: PdfOrientation::Portrait,
            margins: PdfMargins {
                top_mm: 25.4,
                right_mm: 25.4,
                bottom_mm: 25.4,
                left_mm: 25.4,
            },
            editor: None,
        }
    }
}

impl PdfSettings {
    pub(super) fn apply_preferences(&mut self, options: ExportOverrides) {
        self.paper = match options.paper.unwrap_or_default() {
            ExportPaper::A4 => PdfPaper::A4,
            ExportPaper::A3 => PdfPaper::A3,
            ExportPaper::Letter => PdfPaper::Letter,
            ExportPaper::Legal => PdfPaper::Legal,
        };
        self.orientation = match options.orientation.unwrap_or_default() {
            ExportOrientation::Portrait => PdfOrientation::Portrait,
            ExportOrientation::Landscape => PdfOrientation::Landscape,
        };
        let [top_mm, right_mm, bottom_mm, left_mm] = options.margins.unwrap_or_default().mm();
        let margins = PdfMargins {
            top_mm,
            right_mm,
            bottom_mm,
            left_mm,
        };
        if PdfPage::new(self.paper, self.orientation, margins).is_some() {
            self.margins = margins;
        } else {
            self.margins = Self::default().margins;
        }
    }

    pub(super) fn page(&self) -> Option<PdfPage> {
        PdfPage::new(self.paper, self.orientation, self.margins)
    }

    pub(super) fn menu_items(&self, translator: &Translator, enabled: bool) -> Vec<MenuItem> {
        let text = |key| {
            translator
                .t(key)
                .map(SharedString::from)
                .unwrap_or_default()
        };
        let mut items = [
            ("export.paper_a4", PdfPaper::A4),
            ("export.paper_a3", PdfPaper::A3),
            ("export.paper_letter", PdfPaper::Letter),
            ("export.paper_legal", PdfPaper::Legal),
        ]
        .map(|(key, paper)| {
            MenuItem::action(text(key), ChangePdfSetting(PdfSetting::Paper(paper)))
                .checked(self.paper == paper)
                .disabled(!enabled)
        })
        .into_iter()
        .collect::<Vec<_>>();
        items.extend(
            [
                ("export.portrait", PdfOrientation::Portrait),
                ("export.landscape", PdfOrientation::Landscape),
            ]
            .map(|(key, orientation)| {
                MenuItem::action(
                    text(key),
                    ChangePdfSetting(PdfSetting::Orientation(orientation)),
                )
                .checked(self.orientation == orientation)
                .disabled(!enabled)
            }),
        );
        items.push(MenuItem::action(text("export.pdf_margins"), EditPdfMargins).disabled(!enabled));
        items
    }
}

impl NativeDocumentWindow {
    pub(in crate::native_window) fn change_pdf_setting(
        &mut self,
        action: &ChangePdfSetting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document_export.busy()
            || self
                .plugins
                .check_capability(aline_plugin::CapabilityId::EXPORT)
                .is_err()
        {
            return;
        }
        let settings = &self.document_export.pdf;
        let (paper, orientation) = match action.0 {
            PdfSetting::Paper(paper) => (paper, settings.orientation),
            PdfSetting::Orientation(orientation) => (settings.paper, orientation),
        };
        if PdfPage::new(paper, orientation, settings.margins).is_some() {
            let mut candidate = self.preferences.settings().clone();
            match action.0 {
                PdfSetting::Paper(paper) => {
                    candidate.export.paper = Some(match paper {
                        PdfPaper::A4 => ExportPaper::A4,
                        PdfPaper::A3 => ExportPaper::A3,
                        PdfPaper::Letter => ExportPaper::Letter,
                        PdfPaper::Legal => ExportPaper::Legal,
                    })
                }
                PdfSetting::Orientation(orientation) => {
                    candidate.export.orientation = Some(match orientation {
                        PdfOrientation::Portrait => ExportOrientation::Portrait,
                        PdfOrientation::Landscape => ExportOrientation::Landscape,
                    })
                }
            }
            self.save_preferences(candidate, window, cx);
            return;
        } else {
            self.state.feedback = Some("export.pdf_invalid_margins");
        }
        self.update_menu(cx);
        cx.notify();
    }

    pub(in crate::native_window) fn edit_pdf_margins(
        &mut self,
        _: &EditPdfMargins,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document_export.busy()
            || self
                .plugins
                .check_capability(aline_plugin::CapabilityId::EXPORT)
                .is_err()
            || self.state.open_blocked_by_composition()
        {
            return;
        }
        let settings = &mut self.document_export.pdf;
        let margins = settings.margins;
        let fields = [
            ("pdf-top", "export.margin_top", margins.top_mm),
            ("pdf-right", "export.margin_right", margins.right_mm),
            ("pdf-bottom", "export.margin_bottom", margins.bottom_mm),
            ("pdf-left", "export.margin_left", margins.left_mm),
        ]
        .map(|(id, label, value)| {
            let placeholder = self
                .copy
                .translator
                .t(label)
                .map(SharedString::from)
                .unwrap_or_default();
            cx.new(|cx| TextField::new(id, placeholder, px(90.), value.to_string().into(), cx))
        });
        let return_focus = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let focus = fields[0].read(cx).focus.clone();
        focus.focus(window, cx);
        settings.editor = Some(MarginsEditor {
            fields,
            return_focus,
            invalid: false,
        });
        cx.notify();
    }

    pub(in crate::native_window) fn dismiss_pdf_margins(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = self.document_export.pdf.editor.take() else {
            return false;
        };
        editor.return_focus.focus(window, cx);
        cx.notify();
        true
    }

    fn apply_pdf_margins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = &mut self.document_export.pdf;
        let Some(editor) = settings.editor.as_mut() else {
            return;
        };
        if editor
            .fields
            .iter()
            .any(|field| field.read(cx).is_composing())
        {
            return;
        }
        let [top, right, bottom, left] = editor
            .fields
            .each_ref()
            .map(|field| field.read(cx).committed().trim().parse::<f32>().ok());
        if let (Some(top_mm), Some(right_mm), Some(bottom_mm), Some(left_mm)) =
            (top, right, bottom, left)
        {
            let margins = PdfMargins {
                top_mm,
                right_mm,
                bottom_mm,
                left_mm,
            };
            if PdfPage::new(settings.paper, settings.orientation, margins).is_some() {
                let mut candidate = self.preferences.settings().clone();
                candidate.export.margins =
                    ExportMargins::new([top_mm, right_mm, bottom_mm, left_mm]);
                self.save_preferences(candidate, window, cx);
                self.dismiss_pdf_margins(window, cx);
                return;
            }
        }
        editor.invalid = true;
        cx.notify();
    }

    pub(in crate::native_window) fn render_pdf_margins(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let editor = self.document_export.pdf.editor.as_ref()?;
        let text = |key| {
            self.copy
                .translator
                .t(key)
                .map(SharedString::from)
                .unwrap_or_default()
        };
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let button = |id: &'static str,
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
                    cx.listener(move |this, _, window, cx| action(this, window, cx)),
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
                .flex_wrap()
                .items_center()
                .gap_3()
                .p_3()
                .bg(rgb(self.appearance.chrome("surface", tokens::SURFACE)))
                .children(
                    [
                        "export.margin_top",
                        "export.margin_right",
                        "export.margin_bottom",
                        "export.margin_left",
                    ]
                    .into_iter()
                    .zip(editor.fields.iter())
                    .map(|(key, field)| div().child(text(key)).child(field.clone())),
                )
                .child(button(
                    "pdf-apply",
                    self.copy.insert.confirm.clone(),
                    Self::apply_pdf_margins,
                    cx,
                ))
                .child(button(
                    "pdf-cancel",
                    self.copy.insert.cancel.clone(),
                    |this, window, cx| {
                        this.dismiss_pdf_margins(window, cx);
                    },
                    cx,
                ))
                .when(editor.invalid, |panel| {
                    panel.child(text("export.pdf_invalid_margins"))
                })
                .into_any_element(),
        )
    }
}

impl NativeDocumentWindow {
    /// 把当前主题配色推送给 PDF 页边距输入框。
    pub(in crate::native_window) fn push_pdf_margin_colors(
        &self,
        colors: ChromeColors,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = &self.document_export.pdf.editor {
            for field in &editor.fields {
                field.update(cx, |field, cx| field.set_colors(colors, cx));
            }
        }
    }
}
