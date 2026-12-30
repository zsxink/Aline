//! 普通草稿跨块点击。原阅读面只提供受检的落点，后台按实际提交候选预建新阅读面。
//! 文档核心仍是选区、输入组和撤销的唯一所有者。窗口复验通过后才替换输入帧并排水。

use std::sync::Arc;

use aline_buffer::Affinity;
use aline_markdown::{BlockKind, CancelToken, ParseBudget, Parsed, parse_with_cancel};

use super::*;
use crate::ReadonlySession;
use crate::native_window::readonly_content::navigation_intent_in_block;
use crate::native_window::readonly_hit::HitTarget;
use crate::native_window::readonly_layout::LayoutToken;
use crate::native_window::{ReaderSurface, edit_actions::prepare_index};

/// 相同工作版本仍可移动选区或更换布局，不能只比对快照。
#[derive(PartialEq, Eq)]
struct RetargetOrigin {
    identity: InputIdentity,
    selection: SelectionSpec,
    projection: ProjectionId,
    layout: LayoutToken,
}

pub(super) struct RetargetDestination {
    origin: RetargetOrigin,
    extent: SrcRange,
    kind: BlockKind,
    caret: SrcRange,
    pub(super) downstream: bool,
}

pub(in crate::native_window) struct RetargetRequest {
    work: RetargetJob,
    destination: RetargetDestination,
}

impl RetargetRequest {
    pub(in crate::native_window) fn with_downstream(mut self, downstream: bool) -> Self {
        self.destination.downstream = downstream;
        self
    }
}

pub(super) struct PendingRetarget {
    ticket: Rc<()>,
    destination: RetargetDestination,
}

/// 后台只准备离开原块所需的数据，不持有可以发布的目标。
pub(super) struct RetargetJob {
    close: NativeInputJob,
    base: Arc<Parsed>,
    parse_budget: ParseBudget,
    text_budget: TextBudget,
}

pub(super) struct PreparedRetarget {
    close: PreparedNativeInput,
    parsed: Parsed,
    index: ReaderIndex,
    identity: InputIdentity,
}

impl InputScheduler {
    /// 唯一任务和队列均留在原槽。排队按键到达后，目标不能再变。
    pub(super) fn submit_retarget(
        &mut self,
        request: RetargetRequest,
    ) -> Result<Option<RetargetJob>, &'static str> {
        if self.active.is_some() || self.has_pending() {
            return Err("document.edit_refused");
        }
        if let Some(pending) = &mut self.retarget {
            if pending.destination.origin != request.destination.origin {
                return Err("document.edit_refused");
            }
            pending.destination = request.destination;
            return Ok(None);
        }
        self.document = Some(request.destination.origin.identity.document_id().clone());
        self.retarget = Some(PendingRetarget {
            ticket: Rc::new(()),
            destination: request.destination,
        });
        Ok(Some(request.work))
    }

    pub(super) fn retarget_ticket(&self) -> Option<std::rc::Weak<()>> {
        self.retarget
            .as_ref()
            .map(|pending| Rc::downgrade(&pending.ticket))
    }

    pub(super) fn take_retarget(
        &mut self,
        current: Option<&DocumentId>,
    ) -> Option<RetargetDestination> {
        let pending = self.retarget.take()?;
        if current != self.document() {
            self.pending.clear();
            return None;
        }
        Some(pending.destination)
    }
}

impl HitTarget {
    pub(in crate::native_window) fn prepare_retarget(
        &self,
        document: &mut ReadonlyDocument,
        layout: Option<LayoutToken>,
        candidate: Result<usize, usize>,
        now: u64,
    ) -> Result<RetargetRequest, DocError> {
        let selection = self
            .draft_selection(document, layout, candidate)
            .map_err(|_| DocError::StaleResult)?;
        let current = document.current_snapshot()?;
        let core = document.core();
        let opened = core
            .visual_block_range(&current)?
            .ok_or(DocError::NoOpenBlock)?
            .byte_range();
        let src_off = selection.head().byte_offset();
        let blocks = document.parsed().blocks();
        let block = blocks
            .get(blocks.partition_point(|block| block.range().byte_range().end < src_off))
            .filter(|block| block.range().byte_range().start <= src_off)
            .ok_or(DocError::InvalidVisualBlock)?;
        let kind = block.kind();
        if !matches!(
            kind,
            BlockKind::BlockQuote | BlockKind::List | BlockKind::Paragraph | BlockKind::Heading
        ) {
            return Err(DocError::InvalidVisualBlock);
        }
        let extent = core.project_visual_source_range(&current, block.range(), Affinity::Before)?;
        if extent.byte_range().start <= opened.end && opened.start <= extent.byte_range().end {
            return Err(DocError::InvalidVisualBlock);
        }
        let caret =
            core.project_visual_source_range(&current, &selection.range(), Affinity::Before)?;
        let core_selection = core.current_selection();
        let identity = document.input_identity()?;
        Ok(RetargetRequest {
            work: RetargetJob {
                close: document.edit_core()?.prepare_native_close(&identity, now)?,
                base: document.retained_parse(),
                parse_budget: document
                    .draft_retarget_budget()
                    .ok_or(DocError::StaleResult)?,
                text_budget: document.text_budget(),
            },
            destination: RetargetDestination {
                origin: RetargetOrigin {
                    identity,
                    selection: core_selection,
                    projection: document.parsed().projection().id().clone(),
                    layout: layout.ok_or(DocError::StaleResult)?,
                },
                extent,
                kind,
                caret,
                downstream: false,
            },
        })
    }
}

impl RetargetJob {
    pub(super) fn run(self) -> Result<PreparedRetarget, DocError> {
        let close = self.close.run()?;
        let (snapshot, identity) = close.visual_close_result(self.base.snapshot())?;
        let parsed = parse_with_cancel(
            snapshot,
            self.base.config(),
            self.parse_budget,
            &CancelToken::new(),
        )
        .map_err(|_| DocError::StaleResult)?;
        let index = prepare_index(&parsed, self.text_budget).map_err(|_| DocError::StaleResult)?;
        Ok(PreparedRetarget {
            close,
            parsed,
            index,
            identity,
        })
    }
}

impl PreparedRetarget {
    pub(super) fn publish(
        self,
        session: &mut ReadonlySession,
        layout: Option<LayoutToken>,
        destination: RetargetDestination,
    ) -> Result<(ReaderIndex, InputFrame), DocError> {
        let document = session.document_mut().ok_or(DocError::ClosedTarget)?;
        let origin = destination.origin;
        if layout != Some(origin.layout)
            || document.parsed().projection().id() != &origin.projection
            || document.input_identity()? != origin.identity
            || document.core().current_selection() != origin.selection
        {
            return Err(DocError::StaleResult);
        }
        // 旧块的语法可能吞并邻段。只查找最后一次点击对应的顶层块及块内导航。
        let snapshot = self.parsed.snapshot();
        let extent = snapshot.src_range(destination.extent.byte_range())?;
        let blocks = self.parsed.blocks();
        let start = extent.byte_range().start;
        let root = blocks
            .binary_search_by_key(&start, |block| block.range().byte_range().start)
            .map_err(|_| DocError::InvalidVisualBlock)?;
        if blocks[root].kind() != destination.kind || blocks[root].range() != &extent {
            return Err(DocError::InvalidVisualBlock);
        }
        let caret = snapshot.src_offset(destination.caret.byte_range().start)?;
        if navigation_intent_in_block(&self.parsed, start, caret.byte_offset()).is_some() {
            return Err(DocError::InvalidVisualBlock);
        }
        let selection = SrcSelection::new(caret.clone(), caret)?;
        let site = InputSite {
            mode: EditorMode::Visual,
            source: extent.byte_range(),
            document_len: snapshot.len_bytes(),
            reader_row: extent,
            cell: None,
            blank: false,
        };
        let view = InputView::from_selection(
            site,
            self.identity,
            snapshot,
            &selection,
            &self.parsed,
            None,
        )
        .ok_or(DocError::InvalidVisualBlock)?;
        session.publish_visual_retarget(
            self.close,
            self.parsed,
            &view.site.reader_row,
            &selection,
        )?;
        Ok((self.index, InputFrame::new(view)))
    }
}

impl NativeDocumentWindow {
    pub(in crate::native_window) fn start_visual_retarget(
        &mut self,
        request: RetargetRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let job = match self.input_scheduler.submit_retarget(request) {
            Ok(job) => job,
            Err(key) => {
                self.publish_feedback(key, cx);
                return;
            }
        };
        // 点击时取得正文焦点。异步回执不得夺回已交给查找框、菜单等控件的焦点。
        self.focus.focus(window, cx);
        let Some(job) = job else { return };
        self.dispatch_native_input(
            window,
            cx,
            async move { job.run() },
            Self::finish_visual_retarget,
        );
    }

    fn finish_visual_retarget(
        &mut self,
        result: Result<PreparedRetarget, DocError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.state.session_mut();
        let current = session
            .as_ref()
            .and_then(|session| session.document())
            .map(|doc| doc.core().document_id());
        let Some(destination) = self.input_scheduler.take_retarget(current) else {
            return;
        };
        let Some(session) = session else { return };
        let Some(document) = session.document() else {
            return;
        };
        let owner = document.core().document_id().clone();
        let previous = document.retained_parse();
        let layout = self.reader.as_ref().and_then(ReaderSurface::layout_token);
        let downstream = destination.downstream;
        let publication = result.and_then(|prepared| {
            let generation = self
                .next_reader_generation
                .checked_add(1)
                .ok_or(DocError::StaleResult)?;
            // 落点已属于另一块，视口换算必须用提交草稿时的位置。
            let committed_head = prepared
                .parsed
                .snapshot()
                .src_offset(destination.origin.selection.head())?;
            let (index, frame) = prepared.publish(session, layout, destination)?;
            Ok((generation, index, frame, committed_head))
        });
        match publication {
            Ok((generation, index, frame, committed_head)) => {
                let reader = ReaderSurface::from_index(
                    index,
                    owner,
                    EditorMode::Visual,
                    generation,
                    self.evidence.clone(),
                    self.media_budget,
                );
                self.input_frame = Some(frame);
                self.source_input_site = None;
                self.visual_input_restore = None;
                self.wrap_preference = downstream.then_some(()).and_then(|()| {
                    let current = session.document_mut()?.current_snapshot().ok()?;
                    Some(
                        crate::native_window::readonly_hit::WrapPreference::after_retarget(
                            current.selection().head().clone(),
                        ),
                    )
                });
                self.refresh_find(cx);
                self.invalidate_statistics();
                self.install_refreshed_reader(
                    reader,
                    generation,
                    previous,
                    Some(&committed_head),
                    window,
                    cx,
                );
                self.note_document_activity(window, cx);
                if let Some(evidence) = &self.evidence {
                    evidence.borrow_mut().event("hit");
                }
                self.drain_inputs(window, cx);
            }
            Err(error) => {
                if self.input_scheduler.discard_retarget_queue() {
                    self.publish_feedback("document.input_dropped", cx);
                } else if !matches!(error, DocError::StaleResult) {
                    self.show_edit_refusal(error, cx);
                }
            }
        }
        // 没有后续键入时也要唤醒已等待的关闭序列；失败分支到这里时已清理等待队列。
        self.defer_close_after_input(window, cx);
        cx.notify();
    }
}
