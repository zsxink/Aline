//! 正文导出宿主：在 ED-01 边界冻结快照，并在后台处理文件输出。

use std::path::PathBuf;

use aline_app_core::Translator;
use aline_markdown::{CancelCheck, ParseBudget, ParseError, parse_with_cancel};
use aline_plugin::{
    CapabilityId,
    document_export::{DocxCodeColors, DocxCodeStyle, DocxOptions, DocxTypography},
};
use aline_source::Cancellation;
use gpui::{
    AnyElement, Context, Menu, MenuItem, Role, SharedString, Task, Window, div, prelude::*, rgb,
};

use super::{NativeDocumentWindow, tokens};
use crate::{
    CurrentSnapshot, DocumentId, PublicationKind, PublicationOutcome, WaitHandle, WorkingVersion,
};

mod binary;
pub(super) mod html_publish;
pub(super) mod output_target;
use output_target::{OutputTarget, confirm_replace};
pub(super) mod pdf_settings;

#[derive(Clone, Copy, Debug, PartialEq)]
struct HtmlOptions {
    styled: bool,
    copy_images: bool,
}

const HTML_CHOICES: [(&str, bool, bool); 4] = [
    ("export.html_styled_copy", true, true),
    ("export.html_styled_keep", true, false),
    ("export.html_plain_copy", false, true),
    ("export.html_plain_keep", false, false),
];

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = m4_export, no_json)]
pub(super) struct ExportHtml(HtmlOptions);

#[derive(Clone, Copy)]
enum ExportFormat {
    Html(HtmlOptions),
    Binary(binary::Format),
}

impl ExportFormat {
    const fn extension(self) -> &'static str {
        match self {
            Self::Html(_) => "html",
            Self::Binary(format) => format.extension(),
        }
    }
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = m4_export, no_json)]
pub(super) struct SelectDocxTypography(DocxTypography);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = m4_export, no_json)]
pub(super) struct SelectDocxCodeStyle(DocxCodeStyle);

gpui::actions!(m4_export, [CancelExportWait, ExportPdf, ExportDocx]);

pub(super) struct DocumentExport {
    toolbar_open: bool,
    waiting: Option<(DocumentId, WaitHandle, ExportFormat)>,
    deferred: Option<(DocumentId, WaitHandle)>,
    completed_version: Option<WorkingVersion>,
    pdf: pdf_settings::PdfSettings,
    preferred_html: HtmlOptions,
    docx_typography: DocxTypography,
    docx_code: DocxCodeStyle,
    cancellation: Option<Cancellation>,
    task: Option<Task<()>>,
}

impl Default for DocumentExport {
    fn default() -> Self {
        Self {
            toolbar_open: false,
            waiting: None,
            deferred: None,
            completed_version: None,
            cancellation: None,
            task: None,
            pdf: pdf_settings::PdfSettings::default(),
            preferred_html: HtmlOptions {
                styled: true,
                copy_images: true,
            },
            docx_typography: DocxTypography::Document,
            docx_code: DocxCodeStyle::Theme,
        }
    }
}

impl DocumentExport {
    pub(super) fn apply_preferences(&mut self, options: aline_app_core::ExportOverrides) {
        use aline_app_core::{WordCode, WordTypography};
        self.pdf.apply_preferences(options);
        self.preferred_html = HtmlOptions {
            styled: options.html_styled.unwrap_or(true),
            copy_images: options.html_copy_images.unwrap_or(true),
        };
        self.docx_typography = match options.word_typography.unwrap_or_default() {
            WordTypography::Document => DocxTypography::Document,
            WordTypography::Compact => DocxTypography::Compact,
            WordTypography::Standard => DocxTypography::Standard,
        };
        self.docx_code = match options.word_code.unwrap_or_default() {
            WordCode::Theme => DocxCodeStyle::Theme,
            WordCode::Light => DocxCodeStyle::Light,
            WordCode::Dark => DocxCodeStyle::Dark,
            WordCode::Plain => DocxCodeStyle::Plain,
        };
    }

    pub(super) fn busy(&self) -> bool {
        self.waiting.is_some() || self.deferred.is_some() || self.task.is_some()
    }

    fn docx_menu_items(&self, translator: &Translator, enabled: bool) -> Vec<MenuItem> {
        let text = |key| super::preferences::label(translator, key);
        let mut items = [
            ("export.docx_document", DocxTypography::Document),
            ("export.docx_compact", DocxTypography::Compact),
            ("export.docx_standard", DocxTypography::Standard),
        ]
        .map(|(key, kind)| {
            MenuItem::action(text(key), SelectDocxTypography(kind))
                .checked(self.docx_typography == kind)
                .disabled(!enabled)
        })
        .into_iter()
        .collect::<Vec<_>>();
        items.extend(
            [
                ("export.docx_code_theme", DocxCodeStyle::Theme),
                ("export.docx_code_light", DocxCodeStyle::Light),
                ("export.docx_code_dark", DocxCodeStyle::Dark),
                ("export.docx_code_plain", DocxCodeStyle::Plain),
            ]
            .map(|(key, kind)| {
                MenuItem::action(text(key), SelectDocxCodeStyle(kind))
                    .checked(self.docx_code == kind)
                    .disabled(!enabled)
            }),
        );
        items
    }

    pub(super) fn menu(&self, translator: &Translator, available: bool) -> Menu {
        let text = |key| {
            translator
                .t(key)
                .map(SharedString::from)
                .unwrap_or_default()
        };
        let busy = self.busy();
        let formats = HTML_CHOICES;
        let enabled = available && !busy;
        let mut pdf = self.pdf.menu_items(translator, enabled);
        pdf.push(MenuItem::separator());
        pdf.push(MenuItem::action(text("export.save_pdf"), ExportPdf).disabled(!enabled));
        let mut docx = self.docx_menu_items(translator, enabled);
        docx.push(MenuItem::separator());
        docx.push(MenuItem::action(text("export.save_docx"), ExportDocx).disabled(!enabled));
        Menu::new(text("export.menu")).items(
            formats
                .map(|(label, styled, copy_images)| {
                    MenuItem::action(
                        text(label),
                        ExportHtml(HtmlOptions {
                            styled,
                            copy_images,
                        }),
                    )
                    .disabled(!available || busy)
                })
                .into_iter()
                .chain([
                    MenuItem::submenu(Menu::new(text("export.pdf_menu")).items(pdf)),
                    MenuItem::submenu(Menu::new(text("export.docx_menu")).items(docx)),
                    MenuItem::separator(),
                    MenuItem::action(text("export.cancel_wait"), CancelExportWait)
                        .disabled(self.waiting.is_none()),
                ]),
        )
    }
}

impl Drop for DocumentExport {
    fn drop(&mut self) {
        if let Some(cancellation) = &self.cancellation {
            cancellation.cancel();
        }
    }
}

struct ExportParseCancel<'a>(&'a Cancellation);

impl CancelCheck for ExportParseCancel<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

impl NativeDocumentWindow {
    pub(super) fn export_feedback(
        &self,
        key: &str,
        message: &SharedString,
    ) -> Option<SharedString> {
        let version = self.document_export.completed_version?;
        if !matches!(key, "export.done" | "export.done_earlier") {
            return None;
        }
        let revision = version.revision().value().to_string();
        let draft = version.draft_generation().value().to_string();
        self.copy
            .translator
            .t_with(
                "export.versioned_feedback",
                &[
                    ("message", message.as_ref()),
                    ("revision", &revision),
                    ("draft", &draft),
                ],
            )
            .ok()
            .map(SharedString::from)
    }

    pub(super) fn render_export_preferences(&self, cx: &mut Context<Self>) -> AnyElement {
        use super::preferences::{label, settings_button};
        let translator = &self.copy.translator;
        let export = &self.document_export;
        let section = div()
            .id("export-preferences")
            .mt_6()
            .pt_5()
            .border_t_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .child(div().text_xl().child(label(translator, "export.menu")));
        section
            .child(export_option_group(
                &self.appearance,
                "pdf-options",
                label(translator, "export.pdf_menu"),
                export.pdf.menu_items(translator, !export.busy()),
            ))
            .child(export_option_group(
                &self.appearance,
                "docx-options",
                label(translator, "export.docx_menu"),
                export.docx_menu_items(translator, !export.busy()),
            ))
            .child(
                div()
                    .id("html-options")
                    .mt_3()
                    .child(label(translator, "export.html_settings"))
                    .child(div().flex().flex_wrap().gap_2().children(HTML_CHOICES.map(
                        |(key, styled, copy_images)| {
                            let options = HtmlOptions {
                                styled,
                                copy_images,
                            };
                            settings_button(
                                &self.appearance,
                                key,
                                label(translator, key),
                                Some(export.preferred_html == options),
                                cx.listener(move |this, _, window, cx| {
                                    if !this.document_export.busy() {
                                        let mut candidate = this.preferences.settings().clone();
                                        candidate.export.html_styled = Some(options.styled);
                                        candidate.export.html_copy_images =
                                            Some(options.copy_images);
                                        this.save_preferences(candidate, window, cx);
                                    }
                                }),
                            )
                        },
                    ))),
            )
            .child(self.reset_button(aline_app_core::Section::Export, cx))
            .into_any_element()
    }

    // 窗口内的点击不切换编辑焦点，组合输入可继续在原输入客户端结算。
    pub(super) fn render_export_controls(
        &self,
        document_open: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !document_open || self.plugins.check_capability(CapabilityId::EXPORT).is_err() {
            return None;
        }
        let text = |key| {
            self.copy
                .translator
                .t(key)
                .map(SharedString::from)
                .unwrap_or_default()
        };
        let row = div().flex().flex_wrap().items_center().gap_1();
        if self.document_export.waiting.is_some() {
            return Some(
                row.child(
                    export_button("cancel-export-wait", text("export.cancel_wait")).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.cancel_export_wait(&CancelExportWait, window, cx);
                        }),
                    ),
                )
                .into_any_element(),
            );
        }
        if self.document_export.busy() {
            return None;
        }
        let mut row = row.child(
            export_button("open-export-options", text("export.menu")).on_click(cx.listener(
                |this, _, _, cx| {
                    this.document_export.toolbar_open = !this.document_export.toolbar_open;
                    cx.notify();
                },
            )),
        );
        if self.document_export.toolbar_open {
            row = row.child(
                export_button("toolbar-export-html-preferred", text("export.save_html")).on_click(
                    cx.listener(|this, _, window, cx| {
                        let options = this.document_export.preferred_html;
                        this.export_html(&ExportHtml(options), window, cx);
                    }),
                ),
            );
            for (key, styled, copy_images) in HTML_CHOICES {
                row = row.child(export_button(key, text(key)).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.export_html(
                            &ExportHtml(HtmlOptions {
                                styled,
                                copy_images,
                            }),
                            window,
                            cx,
                        );
                    },
                )));
            }
            row = row
                .child(
                    export_button("toolbar-export-pdf", text("export.save_pdf")).on_click(
                        cx.listener(|this, _, window, cx| this.export_pdf(&ExportPdf, window, cx)),
                    ),
                )
                .child(
                    export_button("toolbar-export-docx", text("export.save_docx")).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.export_docx(&ExportDocx, window, cx)
                        }),
                    ),
                );
        }
        Some(row.into_any_element())
    }

    pub(super) fn export_html(
        &mut self,
        action: &ExportHtml,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_document_export(ExportFormat::Html(action.0), window, cx);
    }

    pub(super) fn export_pdf(
        &mut self,
        _: &ExportPdf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = self.document_export.pdf.page() {
            self.request_document_export(
                ExportFormat::Binary(binary::Format::Pdf(page)),
                window,
                cx,
            );
        }
    }

    pub(super) fn export_docx(
        &mut self,
        _: &ExportDocx,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = DocxOptions {
            typography: self.document_export.docx_typography,
            code_style: self.document_export.docx_code,
            dark_appearance: self.content_plugins.app_mode == aline_app_core::AppearanceMode::Dark,
        };
        let colors = self.appearance.code_palette().map_or_else(
            || DocxCodeColors {
                foreground: self
                    .appearance
                    .content(&["codeBlock", "color"], tokens::TEXT),
                background: self
                    .appearance
                    .content(&["codeBlock", "background"], tokens::CODE_SURFACE),
            },
            |palette| DocxCodeColors {
                foreground: palette.color,
                background: palette.background,
            },
        );
        self.request_document_export(
            ExportFormat::Binary(binary::Format::Docx(options, Some(colors))),
            window,
            cx,
        );
    }

    pub(super) fn select_docx_typography(
        &mut self,
        action: &SelectDocxTypography,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.document_export.busy()
            && self.plugins.check_capability(CapabilityId::EXPORT).is_ok()
        {
            let mut candidate = self.preferences.settings().clone();
            candidate.export.word_typography = Some(match action.0 {
                DocxTypography::Document => aline_app_core::WordTypography::Document,
                DocxTypography::Compact => aline_app_core::WordTypography::Compact,
                DocxTypography::Standard => aline_app_core::WordTypography::Standard,
            });
            self.save_preferences(candidate, window, cx);
        }
    }

    pub(super) fn select_docx_code_style(
        &mut self,
        action: &SelectDocxCodeStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.document_export.busy()
            && self.plugins.check_capability(CapabilityId::EXPORT).is_ok()
        {
            let mut candidate = self.preferences.settings().clone();
            candidate.export.word_code = Some(match action.0 {
                DocxCodeStyle::Theme => aline_app_core::WordCode::Theme,
                DocxCodeStyle::Light => aline_app_core::WordCode::Light,
                DocxCodeStyle::Dark => aline_app_core::WordCode::Dark,
                DocxCodeStyle::Plain => aline_app_core::WordCode::Plain,
            });
            self.save_preferences(candidate, window, cx);
        }
    }

    fn request_document_export(
        &mut self,
        options: ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.check_capability(CapabilityId::EXPORT).is_err()
            || self.document_export.busy()
            || self.dialog_task.is_some()
        {
            return;
        }
        let Some(document) = self.state.session.document_mut() else {
            return;
        };
        self.document_export.toolbar_open = false;
        if document.core().composition().is_some() {
            let id = document.core().document_id().clone();
            match document
                .edit_core()
                .and_then(|core| core.begin_publication_wait(PublicationKind::Export))
            {
                Ok(handle) => {
                    self.document_export.waiting = Some((id, handle, options));
                    self.state.feedback = Some("export.waiting");
                }
                Err(_) => self.state.feedback = Some("export.failed"),
            }
            self.update_menu(cx);
            cx.notify();
        } else if let Ok(snapshot) = document.current_snapshot() {
            self.choose_document_output(snapshot, options, window, cx);
        } else {
            self.state.feedback = Some("export.failed");
            cx.notify();
        }
    }

    pub(super) fn cancel_export_wait(
        &mut self,
        _: &CancelExportWait,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, handle, _)) = self.document_export.waiting.take() else {
            return;
        };
        // 取消结果决定文案：等待已被平台结束或文档已不可写时不能谎称已取消。
        let cancelled = if let Some(document) = self.state.session.document_mut()
            && document.core().document_id() == &id
        {
            document
                .edit_core()
                .and_then(|core| core.request_cancel_wait(handle))
                .is_ok()
        } else {
            false
        };
        self.state.feedback = Some(if cancelled {
            "export.cancelled"
        } else {
            "export.cancel_failed"
        });
        self.update_menu(cx);
        cx.notify();
    }

    pub(super) fn finish_export_wait(
        &mut self,
        outcome: PublicationOutcome,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, handle, options)) = self.document_export.waiting.take() else {
            return;
        };
        let now = self.input_millis();
        let result = self
            .state
            .session
            .document_mut()
            .filter(|document| document.core().document_id() == &id)
            .and_then(|document| {
                document
                    .edit_core()
                    .ok()?
                    .finish_publication(handle, outcome, now)
                    .ok()
            });
        let Some(result) = result else {
            self.state.feedback = Some("export.failed");
            return;
        };
        let snapshot = result.snapshot().clone();
        let generation = self.plugins.plugin_generation();
        self.document_export.deferred = Some((id.clone(), handle));
        let weak = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let _ = weak.update(cx, |this, cx| {
                if this.document_export.deferred.as_ref() != Some(&(id, handle)) {
                    return;
                }
                this.document_export.deferred = None;
                if this.plugins.plugin_generation() == generation {
                    this.choose_document_output(snapshot, options, window, cx);
                } else {
                    this.state.feedback = Some("export.cancelled");
                    this.update_menu(cx);
                    cx.notify();
                }
            });
        });
    }

    pub(super) fn invalidate_document_export(&mut self) {
        self.document_export.toolbar_open = false;
        self.document_export.completed_version = None;
        if let Some((id, handle, _)) = self.document_export.waiting.take()
            && let Some(document) = self.state.session.document_mut()
            && document.core().document_id() == &id
        {
            let _ = document
                .edit_core()
                .and_then(|core| core.request_cancel_wait(handle));
        }
        self.document_export.deferred = None;
        if let Some(cancellation) = &self.document_export.cancellation {
            cancellation.cancel();
        }
    }

    fn choose_document_output(
        &mut self,
        snapshot: CurrentSnapshot,
        options: ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.state.session.document() else {
            return;
        };
        if document.core().document_id() != snapshot.document_id()
            || self.plugins.check_capability(CapabilityId::EXPORT).is_err()
            || self.document_export.task.is_some()
        {
            return;
        }
        let Some(origin) = document
            .path()
            .parent()
            .filter(|path| path.is_absolute())
            .map(PathBuf::from)
        else {
            self.state.feedback = Some("export.failed");
            cx.notify();
            return;
        };
        let source = document.path().to_path_buf();
        let temporary = document.export_temporary_images(&snapshot);
        let config = document.parsed().config();
        let id = snapshot.document_id().clone();
        let generation = self.plugins.plugin_generation();
        let exported_version = snapshot.version();
        let suggested = document
            .path()
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .map(|stem| format!("{stem}.{}", options.extension()));
        let chooser = cx.prompt_for_new_path(&origin, suggested.as_deref());
        let focus = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let executor = cx.background_executor().clone();
        let svg_renderer = cx.svg_renderer();
        self.state.feedback = None;
        let cancellation = Cancellation::new();
        self.document_export.cancellation = Some(cancellation.clone());
        self.document_export.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let target = match chooser.await {
                Ok(Ok(value)) => value,
                _ => None,
            };
            let status = async {
                use html_publish::HtmlPublishError;

                let target = target.ok_or(HtmlPublishError::Cancelled)?;
                let inspection_cancel = cancellation.clone();
                let target = executor
                    .spawn(async move {
                        OutputTarget::observe(
                            target,
                            &source,
                            options.extension(),
                            &inspection_cancel,
                        )
                    })
                    .await?;
                let confirmation = weak
                    .update_in(cx, |this, window, cx| {
                        let live = this.plugins.plugin_generation() == generation
                            && this.plugins.check_capability(CapabilityId::EXPORT).is_ok()
                            && this
                                .state
                                .session
                                .document()
                                .is_some_and(|doc| doc.core().document_id() == &id);
                        live.then(|| confirm_replace(window, cx, &this.copy.translator, &target))
                    })
                    .ok()
                    .flatten()
                    .ok_or(HtmlPublishError::Cancelled)?;
                if !confirmation.await {
                    return Err(HtmlPublishError::OverwriteDeclined);
                }
                let live = weak
                    .update_in(cx, |this, _, _| {
                        this.plugins.plugin_generation() == generation
                    })
                    .unwrap_or(false);
                if !live {
                    return Err(HtmlPublishError::Cancelled);
                }
                executor
                    .spawn(async move {
                        let parsed = parse_with_cancel(
                            snapshot.text(),
                            config,
                            ParseBudget::m0(),
                            &ExportParseCancel(&cancellation),
                        )
                        .map_err(|error| match error {
                            ParseError::Cancelled => HtmlPublishError::Cancelled,
                            ParseError::BudgetExceeded => HtmlPublishError::Budget,
                            _ => HtmlPublishError::ParseFailed,
                        })?;
                        match options {
                            ExportFormat::Html(options) => html_publish::publish_html(
                                &parsed,
                                &origin,
                                &target,
                                options.styled,
                                options.copy_images,
                                &cancellation,
                                &temporary,
                            ),
                            ExportFormat::Binary(format) => format.publish(
                                &parsed,
                                &origin,
                                &target,
                                &temporary,
                                svg_renderer,
                                &cancellation,
                            ),
                        }
                    })
                    .await
            }
            .await;
            let status = match status {
                Ok(()) => "export.done",
                Err(error) => error.message_key(),
            };
            let _ = weak.update_in(cx, |this, window, cx| {
                this.document_export.task = None;
                this.document_export.cancellation = None;
                if this.plugins.plugin_generation() == generation
                    && this.plugins.check_capability(CapabilityId::EXPORT).is_ok()
                    && let Some(document) = this.state.session.document()
                    && document.core().document_id() == &id
                {
                    focus.focus(window, cx);
                    this.document_export.completed_version =
                        (status == "export.done").then_some(exported_version);
                    let earlier = document.core().version() != exported_version;
                    this.state.feedback = Some(if status == "export.done" && earlier {
                        "export.done_earlier"
                    } else {
                        status
                    });
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
        self.update_menu(cx);
        cx.notify();
    }
}

fn export_option_group(
    theme: &super::theme_style::NativeTheme,
    id: &'static str,
    heading: SharedString,
    items: Vec<MenuItem>,
) -> AnyElement {
    let controls = items.into_iter().enumerate().filter_map(|(index, item)| {
        if let MenuItem::Action {
            name,
            action,
            checked,
            disabled,
            ..
        } = item
        {
            Some(
                super::preferences::settings_button(
                    theme,
                    "export-option",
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
        } else {
            None
        }
    });
    div()
        .id(id)
        .mt_3()
        .child(heading)
        .child(div().flex().flex_wrap().gap_2().children(controls))
        .into_any_element()
}

fn export_button(id: &'static str, label: SharedString) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .cursor_pointer()
        .px_2()
        .py_1()
        .rounded_md()
        .hover(|style| style.bg(rgb(tokens::NOTICE_SURFACE)))
        .child(label)
}
