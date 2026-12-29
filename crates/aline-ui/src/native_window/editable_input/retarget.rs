//! 普通草稿跨块点击。原阅读面只提供受检的落点，后台按实际提交候选预建新阅读面。
//! 文档核心仍是选区、输入组和撤销的唯一所有者。窗口复验通过后才替换输入帧并排水。

use std::sync::Arc;

use aline_buffer::Affinity;
use aline_markdown::{BlockKind, CancelToken, ParseBudget, Parsed, parse_with_cancel};

use super::*;
use crate::ReadonlySession;
use crate::native_window::readonly_content::navigation_intent;
use crate::native_window::readonly_hit::HitTarget;
use crate::native_window::readonly_layout::LayoutToken;
use crate::native_window::{ReaderSurface, edit_actions::prepare_index};

pub(in crate::native_window) struct RetargetJob {
    close: NativeInputJob,
    base: Arc<Parsed>,
    layout: LayoutToken,
    extent: SrcRange,
    kind: BlockKind,
    caret: SrcRange,
    parse_budget: ParseBudget,
    text_budget: TextBudget,
}

pub(super) struct PreparedRetarget {
    layout: LayoutToken,
    projection: ProjectionId,
    close: PreparedNativeInput,
    parsed: Parsed,
    index: ReaderIndex,
    view: InputView,
    selection: SrcSelection,
}

impl HitTarget {
    pub(in crate::native_window) fn prepare_retarget(
        &self,
        document: &mut ReadonlyDocument,
        layout: Option<LayoutToken>,
        candidate: Result<usize, usize>,
        now: u64,
    ) -> Result<RetargetJob, DocError> {
        let selection = self.draft_selection(document, layout, candidate)
            .map_err(|_| DocError::StaleResult)?;
        let current = document.current_snapshot()?;
        let core = document.core();
        let opened = core.visual_block_range(&current)?.ok_or(DocError::NoOpenBlock)?.byte_range();
        let src_off = selection.head().byte_offset();
        let blocks = document.parsed().blocks();
        let block = blocks.get(blocks.partition_point(|block| block.range().byte_range().end < src_off))
            .filter(|block| block.range().byte_range().start <= src_off)
            .ok_or(DocError::InvalidVisualBlock)?;
        let kind = block.kind();
        if !matches!(kind, BlockKind::BlockQuote | BlockKind::List | BlockKind::Paragraph | BlockKind::Heading) {
            return Err(DocError::InvalidVisualBlock);
        }
        let extent = core.project_visual_source_range(&current, block.range(), Affinity::Before)?;
        if extent.byte_range().start <= opened.end && opened.start <= extent.byte_range().end {
            return Err(DocError::InvalidVisualBlock);
        }
        let caret = core.project_visual_source_range(&current, &selection.range(), Affinity::Before)?;
        let identity = document.input_identity()?;
        Ok(RetargetJob {
            close: document.edit_core()?.prepare_native_close(&identity, now)?,
            base: document.retained_parse(),
            layout: layout.ok_or(DocError::StaleResult)?,
            extent, kind, caret,
            parse_budget: document.draft_retarget_budget().ok_or(DocError::StaleResult)?,
            text_budget: document.text_budget(),
        })
    }
}

impl RetargetJob {
    pub(super) fn run(self) -> Result<PreparedRetarget, DocError> {
        let close = self.close.run()?;
        let (snapshot, identity) = close.visual_close_result(self.base.snapshot())?;
        let parsed = parse_with_cancel(snapshot, self.base.config(), self.parse_budget, &CancelToken::new())
            .map_err(|_| DocError::StaleResult)?;
        // 旧块的语法可能吞并邻段。必须在实际候选中再次找到同类型、同范围的顶层块。
        let extent = snapshot.src_range(self.extent.byte_range())?;
        if !parsed.blocks().iter().any(|block| block.kind() == self.kind && block.range() == &extent) {
            return Err(DocError::InvalidVisualBlock);
        }
        let caret = snapshot.src_offset(self.caret.byte_range().start)?;
        if navigation_intent(&parsed, caret.byte_offset()).is_some() {
            return Err(DocError::InvalidVisualBlock);
        }
        let selection = SrcSelection::new(caret.clone(), caret)?;
        let index = prepare_index(&parsed, self.text_budget).map_err(|_| DocError::StaleResult)?;
        let site = InputSite {
            mode: EditorMode::Visual,
            source: extent.byte_range(),
            document_len: snapshot.len_bytes(),
            reader_row: extent,
            cell: None,
            blank: false,
        };
        let view = InputView::from_selection(site, identity, snapshot, &selection)
            .ok_or(DocError::InvalidVisualBlock)?;
        Ok(PreparedRetarget {
            layout: self.layout,
            projection: self.base.projection().id().clone(),
            close, parsed, index, view, selection,
        })
    }
}

impl PreparedRetarget {
    pub(super) fn publish(
        self,
        session: &mut ReadonlySession,
        layout: Option<LayoutToken>,
    ) -> Result<(ReaderIndex, InputFrame), DocError> {
        let document = session.document().ok_or(DocError::ClosedTarget)?;
        if layout != Some(self.layout) || document.parsed().projection().id() != &self.projection {
            return Err(DocError::StaleResult);
        }
        session.publish_visual_retarget(self.close, self.parsed, &self.view.site.reader_row, &self.selection)?;
        Ok((self.index, InputFrame::new(self.view)))
    }
}

impl NativeDocumentWindow {
    pub(in crate::native_window) fn start_visual_retarget(
        &mut self,
        job: RetargetJob,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_unsettled_input() {
            return;
        }
        let Some(document) = self.state.session().and_then(|session| session.document()) else {return};
        self.input_scheduler.start_retarget(document.core().document_id());
        self.dispatch_native_input(window, cx, async move { job.run() }, Self::finish_visual_retarget);
    }

    fn finish_visual_retarget(
        &mut self,
        result: Result<PreparedRetarget, DocError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input_scheduler.retargeting = false;
        let Some(session) = self.state.session_mut() else {
            self.input_scheduler.clear();
            return;
        };
        let Some(document) = session.document().filter(|doc| Some(doc.core().document_id()) == self.input_scheduler.document()) else {
            self.input_scheduler.clear();
            return;
        };
        let owner = document.core().document_id().clone();
        let previous = document.retained_parse();
        let layout = self.reader.as_ref().and_then(ReaderSurface::layout_token);
        let publication = result.and_then(|prepared| {
            let generation = self.next_reader_generation.checked_add(1).ok_or(DocError::StaleResult)?;
            let (index, frame) = prepared.publish(session, layout)?;
            Ok((generation, index, frame))
        });
        match publication {
            Ok((generation, index, frame)) => {
                let reader = ReaderSurface::from_index(index, owner, EditorMode::Visual, generation, self.evidence.clone(), self.media_budget);
                self.input_frame = Some(frame);
                self.source_input_site = None;
                self.visual_input_restore = None;
                self.focus.focus(window, cx);
                self.refresh_find(cx);
                self.invalidate_statistics();
                self.install_refreshed_reader(reader, generation, previous, window, cx);
                self.note_document_activity(window, cx);
                if let Some(evidence) = &self.evidence {
                    evidence.borrow_mut().event("hit");
                }
                self.drain_inputs(window, cx);
            }
            Err(error) => {
                if self.input_scheduler.has_pending() {
                    self.input_scheduler.clear();
                    self.publish_feedback("document.input_dropped", cx);
                } else if !matches!(error, DocError::StaleResult) {
                    self.show_edit_refusal(error, cx);
                }
            }
        }
        cx.notify();
    }
}
