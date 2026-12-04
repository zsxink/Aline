//! 正文导出宿主：在 ED-01 边界冻结快照，并在后台处理文件输出。

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use aline_app_core::Translator;
use aline_markdown::{CancelCheck, ParseBudget, ParseConfig, ParseError, parse_with_cancel};
use aline_plugin::{
    CapabilityId,
    document_export::{DocxCodeColors, DocxCodeStyle, DocxOptions, DocxTypography},
};
use aline_source::Cancellation;
use gpui::{
    AnyElement, BackgroundExecutor, Context, Menu, MenuItem, Role, SharedString, SvgRenderer, Task,
    Window, div, prelude::*, rgb, rgba,
};

use super::{NativeDocumentWindow, tokens};
use crate::{
    CurrentSnapshot, DocumentId, PublicationKind, PublicationOutcome, WaitHandle, WorkingVersion,
    document::{RecoveryCloseJob, ResourceCleanupJob},
};

mod binary;
pub(super) mod html_publish;
pub(super) mod output_target;
use html_publish::HtmlPublishError;
use output_target::{OutputTarget, confirm_replace};
pub(super) mod pdf_settings;
mod retirement;
use retirement::{ExportPreparationLease, RetiredDocuments};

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
    detached_publication: Option<(&'static str, WorkingVersion)>,
    pdf: pdf_settings::PdfSettings,
    preferred_html: HtmlOptions,
    docx_typography: DocxTypography,
    docx_code: DocxCodeStyle,
    cancellation: Option<Cancellation>,
    preparing: bool,
    task: Option<Task<()>>,
    preparation_lease: Option<ExportPreparationLease>,
}

impl Default for DocumentExport {
    fn default() -> Self {
        Self {
            toolbar_open: false,
            waiting: None,
            deferred: None,
            completed_version: None,
            detached_publication: None,
            cancellation: None,
            preparing: false,
            task: None,
            preparation_lease: None,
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

    fn preparation_cancellation(&self) -> Option<&Cancellation> {
        self.cancellation
            .as_ref()
            .filter(|token| self.preparing && !token.is_cancelled())
    }

    fn can_cancel_wait(&self) -> bool {
        self.waiting.is_some() || self.preparation_cancellation().is_some()
    }

    fn begin_preparation(&mut self, cancellation: Cancellation) {
        self.cancellation = Some(cancellation);
        self.preparing = true;
    }

    pub(super) fn retire_documents(
        &self,
        recoveries: Vec<RecoveryCloseJob>,
        cleanups: Vec<ResourceCleanupJob>,
        executor: &BackgroundExecutor,
    ) {
        let jobs = RetiredDocuments {
            recoveries,
            cleanups,
        };
        let Some(lease) = &self.preparation_lease else {
            jobs.schedule(executor);
            return;
        };
        if let Some(jobs) = lease.defer(jobs) {
            jobs.schedule(executor);
        }
    }

    fn settle(
        &mut self,
        result: Result<(), HtmlPublishError>,
        exported: WorkingVersion,
        current: Option<WorkingVersion>,
    ) -> Option<&'static str> {
        self.task = None;
        self.cancellation = None;
        self.preparing = false;
        self.preparation_lease = None;
        let status = match result {
            Ok(()) => "export.done",
            Err(error) => error.message_key(),
        };
        let Some(current) = current else {
            if matches!(result, Ok(()) | Err(HtmlPublishError::PublicationUncertain)) {
                // 文件已经或可能已落盘；原文档已经关闭，回执独立展示。
                self.detached_publication = Some((status, exported));
            }
            return None;
        };
        self.completed_version = result.is_ok().then_some(exported);
        if result.is_ok() && current != exported {
            Some("export.done_earlier")
        } else {
            Some(status)
        }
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
                        .disabled(!self.can_cancel_wait()),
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

enum PreparedExport {
    Html(html_publish::PreparedHtml),
    Binary(Vec<u8>),
}

impl PreparedExport {
    fn publish(
        self,
        target: &OutputTarget,
        cancellation: &Cancellation,
    ) -> Result<(), HtmlPublishError> {
        match self {
            Self::Html(html) => html.publish(target, cancellation),
            Self::Binary(bytes) => target.publish(&bytes, cancellation),
        }
    }
}

fn prepare_export(
    snapshot: &CurrentSnapshot,
    config: ParseConfig,
    options: ExportFormat,
    origin: &Path,
    temporary: &BTreeMap<String, PathBuf>,
    renderer: SvgRenderer,
    cancellation: &Cancellation,
) -> Result<PreparedExport, HtmlPublishError> {
    let parsed = parse_with_cancel(
        snapshot.text(),
        config,
        ParseBudget::m0(),
        &ExportParseCancel(cancellation),
    )
    .map_err(|error| match error {
        ParseError::Cancelled => HtmlPublishError::Cancelled,
        ParseError::BudgetExceeded => HtmlPublishError::Budget,
        _ => HtmlPublishError::ParseFailed,
    })?;
    match options {
        ExportFormat::Html(options) => html_publish::prepare_html(
            &parsed,
            origin,
            options.styled,
            options.copy_images,
            cancellation,
            temporary,
        )
        .map(PreparedExport::Html),
        ExportFormat::Binary(format) => format
            .prepare(&parsed, origin, temporary, renderer, cancellation)
            .map(PreparedExport::Binary),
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
        self.versioned_export_message(version, message)
    }

    pub(super) fn detached_export_feedback(&self) -> Option<SharedString> {
        let (key, version) = self.document_export.detached_publication?;
        let message = self.copy.errors.get(key)?;
        let message = self
            .versioned_export_message(version, message)
            .unwrap_or_else(|| message.clone());
        self.copy
            .translator
            .t_with(
                "export.earlier_document_feedback",
                &[("message", message.as_ref())],
            )
            .ok()
            .map(SharedString::from)
    }

    fn versioned_export_message(
        &self,
        version: WorkingVersion,
        message: &SharedString,
    ) -> Option<SharedString> {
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
        if self.document_export.can_cancel_wait() {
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
        let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            // 图片标签与空窗没有可导出的正文。菜单项照 UI §10.5 保留，
            // 但必须给出明确说明，不能静默无反应。
            self.state.feedback = Some("export.no_document");
            cx.notify();
            return;
        };
        self.document_export.toolbar_open = false;
        self.document_export.detached_publication = None;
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
            if let Some(token) = self.document_export.preparation_cancellation() {
                token.cancel();
                self.update_menu(cx);
                cx.notify();
            }
            return;
        };
        // 取消结果决定文案：等待已被平台结束或文档已不可写时不能谎称已取消。
        let cancelled = if let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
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
            .session_mut()
            .and_then(|session| session.document_mut())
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
        self.document_export.deferred = Some((id.clone(), handle));
        let weak = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let _ = weak.update(cx, |this, cx| {
                if this.document_export.deferred.as_ref() != Some(&(id, handle)) {
                    return;
                }
                this.document_export.deferred = None;
                if this.plugins.check_capability(CapabilityId::EXPORT).is_ok() {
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
            && let Some(document) = self
                .state
                .session_mut()
                .and_then(|session| session.document_mut())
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
        let Some(document) = self.state.session().and_then(|session| session.document()) else {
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
        let exported_version = snapshot.version();
        let suggested = document
            .path()
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .map(|stem| format!("{stem}.{}", options.extension()));
        let focus = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let executor = cx.background_executor().clone();
        let svg_renderer = cx.svg_renderer();
        self.state.feedback = Some("export.preparing");
        let cancellation = Cancellation::new();
        let preparatory_cancel = cancellation.clone();
        let preparation_origin = origin.clone();
        // 准备期间快照可能仍需读取临时文件。关闭文档产生的清理要等工作实际退出。
        let preparation_lease = (!temporary.is_empty()).then(|| {
            let (lease, worker) = ExportPreparationLease::new(executor.clone());
            self.document_export.preparation_lease = Some(lease);
            worker
        });
        let preparation = executor.spawn(async move {
            let prepared = prepare_export(
                &snapshot,
                config,
                options,
                &preparation_origin,
                &temporary,
                svg_renderer,
                &preparatory_cancel,
            );
            drop(snapshot);
            drop(preparation_lease);
            prepared
        });
        self.document_export.begin_preparation(cancellation.clone());
        self.document_export.task = Some(cx.spawn_in(window, async move |weak, cx| {
            // 在途槽只在结算时释放，取消或其他插件变化不会让新请求替换本任务。
            let result = async {
                let prepared = preparation.await?;
                let chooser = weak
                    .update_in(cx, |this, _, cx| {
                        this.document_export.preparation_lease = None;
                        this.document_export.preparing = false;
                        if this.state.feedback == Some("export.preparing") {
                            this.state.feedback = None;
                        }
                        this.update_menu(cx);
                        cx.notify();
                        this.can_open_export_prompt(&id, &cancellation)
                            .then(|| cx.prompt_for_new_path(&origin, suggested.as_deref()))
                    })
                    .ok()
                    .flatten()
                    .ok_or(HtmlPublishError::Cancelled)?;
                let target = match chooser.await {
                    Ok(Ok(Some(path))) => path,
                    Ok(Ok(None)) | Err(_) => return Err(HtmlPublishError::Cancelled),
                    Ok(Err(_)) => return Err(HtmlPublishError::Io),
                };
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
                        this.can_open_export_prompt(&id, &cancellation)
                            .then(|| confirm_replace(window, cx, &this.copy.translator, &target))
                    })
                    .ok()
                    .flatten()
                    .ok_or(HtmlPublishError::Cancelled)?;
                if !confirmation.await {
                    return Err(HtmlPublishError::OverwriteDeclined);
                }
                // 作废在途任务会取消令牌。实际发布在同一令牌上受检，即使授权后关停也能结算。
                let publish_cancel = cancellation.clone();
                executor
                    .spawn(async move { prepared.publish(&target, &publish_cancel) })
                    .await
            }
            .await;
            let _ = weak.update_in(cx, |this, window, cx| {
                let current = this
                    .state
                    .session()
                    .and_then(|session| session.document())
                    .map(|document| document.core())
                    .filter(|core| core.document_id() == &id)
                    .map(|core| core.version());
                if let Some(status) = this
                    .document_export
                    .settle(result, exported_version, current)
                {
                    if !cancellation.is_cancelled() && window.focused(cx).is_none() {
                        focus.focus(window, cx);
                    }
                    this.state.feedback = Some(status);
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
        self.update_menu(cx);
        cx.notify();
    }

    fn can_open_export_prompt(&self, id: &DocumentId, cancellation: &Cancellation) -> bool {
        !cancellation.is_cancelled()
            && self.plugins.check_capability(CapabilityId::EXPORT).is_ok()
            && self.dialog_task.is_none()
            && !self.diagram_settings.importing()
            && !self.themes.importing()
            && !self.has_unsettled_input()
            && self
                .state
                .session()
                .and_then(|session| session.document())
                .is_some_and(|doc| {
                    doc.core().document_id() == id && doc.core().composition().is_none()
                })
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
    // 与模式按钮同一焦点约定：可经 Tab 到达，聚焦时以强调色描边，
    // Enter/Space 由 GPUI 对聚焦 Div 的键盘点击映射触发 on_click。
    div()
        .id(id)
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .aria_label(label.clone())
        .focus(|style| style.border_color(rgb(tokens::ACCENT)))
        .cursor_pointer()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgba(tokens::TRANSPARENT_BORDER))
        .hover(|style| style.bg(rgb(tokens::NOTICE_SURFACE)))
        .child(label)
}

#[cfg(test)]
mod tests {
    use aline_buffer::DocumentRevision;

    use crate::DraftGeneration;

    use super::{Cancellation, DocumentExport, HtmlPublishError, WorkingVersion};

    #[test]
    fn export_preparation_accepts_cancel_only_while_preparing() {
        let token = Cancellation::new();
        let mut export = DocumentExport::default();
        export.begin_preparation(token.clone());
        assert!(export.can_cancel_wait());
        token.cancel();
        assert!(!export.can_cancel_wait());
        export.preparing = false;
        export.cancellation = Some(Cancellation::new());
        assert!(!export.can_cancel_wait());
    }

    #[test]
    fn export_settlement_keeps_real_publication_after_document_closes() {
        let version = WorkingVersion::new(DocumentRevision::initial(), DraftGeneration::initial());
        let mut export = DocumentExport::default();
        let cancellation = Cancellation::new();
        cancellation.cancel();
        export.cancellation = Some(cancellation);

        assert_eq!(export.settle(Ok(()), version, None), None);
        assert_eq!(export.detached_publication, Some(("export.done", version)));
        assert_eq!(export.completed_version, None);
        assert!(export.cancellation.is_none());

        assert_eq!(
            export.settle(Err(HtmlPublishError::PublicationUncertain), version, None),
            None
        );
        assert_eq!(
            export.detached_publication,
            Some(("export.publication_uncertain", version))
        );
    }
}
