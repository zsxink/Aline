//! 标题封口时预建阅读面。后台只读发布候选，主线程复验帧、会话及提交身份。
//! 正文目标来自 DocCore，窗口不放宽通用输入站点的起点限制，也不保存第二份草稿。

use super::*;
use crate::ReadonlySession;
use crate::native_window::{
    ReaderSurface,
    edit_actions::{MAX_READER_ROWS, prepare_index},
    readonly_layout::SourceAnchor,
};
use aline_markdown::{ParseBudget, ParseConfig, Parsed};

pub(super) struct HeadingReader {
    parsed: Parsed,
    index: ReaderIndex,
    site: InputSite,
}

impl HeadingReader {
    pub(super) fn prepare(
        prepared: &PreparedNativeInput,
        (config, parse, text): (ParseConfig, ParseBudget, TextBudget),
    ) -> Result<Option<Self>, DocError> {
        let Some((buffer, _, extent)) = prepared.heading_result() else {
            return Ok(None);
        };
        let snapshot = buffer.result_snapshot();
        let parsed = aline_markdown::parse(snapshot, config, parse)
            .map_err(|_| DocError::InvalidVisualBlock)?;
        let range = snapshot.src_range(extent.clone())?;
        let blank = range.is_empty();
        if blank {
            if !aline_edit::is_blank_input_anchor(&parsed, &range, text) {
                return Err(DocError::InvalidVisualBlock);
            }
        } else if !parsed.blocks().iter().any(|block| {
            block.range() == &range && block.kind() == aline_markdown::BlockKind::Paragraph
        }) {
            return Err(DocError::InvalidVisualBlock);
        }
        let mut index = prepare_index(&parsed, text).map_err(|_| DocError::InvalidVisualBlock)?;
        if blank {
            index
                .ensure_blank_input_row(&parsed, &range, text, MAX_READER_ROWS)
                .map_err(|_| DocError::InvalidVisualBlock)?;
        }
        let anchor = SourceAnchor::new(
            &parsed,
            snapshot.src_offset(extent.start)?,
            aline_buffer::Affinity::After,
            0.0,
        )
        .map_err(|_| DocError::InvalidVisualBlock)?;
        let row = index
            .row_for_anchor(&parsed, EditorMode::Visual, &anchor)
            .map_err(|_| DocError::InvalidVisualBlock)?;
        let reader_row = index
            .source_range(&parsed, EditorMode::Visual, row)
            .map_err(|_| DocError::InvalidVisualBlock)?;
        let site = InputSite {
            mode: EditorMode::Visual,
            source: extent.clone(),
            document_len: snapshot.len_bytes(),
            reader_row,
            cell: None,
            blank,
        };
        Ok(Some(Self {
            parsed,
            index,
            site,
        }))
    }

    pub(super) fn publish(
        self,
        session: &mut ReadonlySession,
        prepared: PreparedNativeInput,
    ) -> Result<(ReaderIndex, InputFrame), DocError> {
        let (buffer, origin, extent) = prepared.heading_result().ok_or(DocError::StaleResult)?;
        let snapshot = buffer.result_snapshot();
        if self.site.source != *extent || self.site.reader_row.snapshot_id() != snapshot.id() {
            return Err(DocError::StaleResult);
        }
        let identity = prepared.heading_identity()?;
        let view = InputView::from_selection(
            self.site,
            identity,
            snapshot,
            buffer.result_selection(),
            &self.parsed,
            None,
        )
        .ok_or(DocError::InvalidVisualBlock)?;
        let mut frame = InputFrame::new(view);
        frame.heading_origin = Some(origin.clone());
        session.publish_heading_input(prepared, self.parsed)?;
        Ok((self.index, frame))
    }
}

impl NativeDocumentWindow {
    pub(super) fn publish_heading_reader(
        &mut self,
        reader: HeadingReader,
        prepared: PreparedNativeInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(bool, bool, bool), DocError> {
        let generation = self
            .next_reader_generation
            .checked_add(1)
            .ok_or(DocError::StaleResult)?;
        let session = self.state.session_mut().ok_or(DocError::ClosedTarget)?;
        let document = session.document().ok_or(DocError::ClosedTarget)?;
        let previous = document.retained_parse();
        let composing = document.core().composition().is_some();
        let (index, frame) = reader.publish(session, prepared)?;
        let surface = ReaderSurface::from_index(
            index,
            frame.owner.clone(),
            EditorMode::Visual,
            generation,
            self.evidence.clone(),
            self.media_budget,
        );
        self.source_input_site = frame.source_site();
        self.input_frame = Some(frame);
        self.visual_input_restore = None;
        self.invalidate_statistics();
        self.install_refreshed_reader(surface, generation, previous, None, window, cx);
        Ok((true, composing, false))
    }
}

pub(super) type ReaderResult = Option<Result<HeadingReader, DocError>>;

impl InputFrame {
    pub(super) fn continues_heading(&self, prior: &Self) -> bool {
        self.heading_origin.as_ref().is_some_and(|origin| {
            prior
                .active
                .try_borrow()
                .is_ok_and(|active| active.as_ref().is_some_and(|view| view.identity == *origin))
        })
    }
}

impl InputScheduler {
    /// 封口完成前，平台可能已发出下一次候选更新或确认。只有上一条 Mark 已在
    /// 新正文成功生效，才让紧随的无替换范围事件指向这次组合。显式范围始终拒绝重绑。
    pub(super) fn advance_heading_mark(
        &mut self,
        applied: &ScheduledInput,
        frame: &InputFrame,
        document: &ReadonlyDocument,
    ) {
        let (Some(origin), InputIntent::Mark(_, text, _), Some(next), Some(mark)) = (
            frame.heading_origin.as_ref(),
            &applied.intent,
            self.pending.front_mut(),
            document.core().composition(),
        ) else {
            return;
        };
        if text.is_empty() || mark.candidate() != text {
            return;
        }
        match (&next.intent, &next.platform) {
            (InputIntent::Mark(None, ..), Some(previous))
                if previous.view.identity == *origin
                    && previous
                        .selection
                        .is_some_and(|selection| selection.range() == mark.range()) => {}
            // 接收确认时上一条 Mark 尚在排队，普通无范围 Replace 没有平台坐标。
            (InputIntent::Replace(None, _), None) => {}
            _ => return,
        }
        let Some(view) = frame
            .active
            .try_borrow()
            .ok()
            .and_then(|active| active.clone())
        else {
            return;
        };
        if input_geometry_owner_matches(&view.identity, document) {
            next.platform = Some(Box::new(PlatformInputOrigin {
                view,
                selection: Some(document.core().current_selection()),
            }));
        }
    }
}
