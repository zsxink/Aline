//! 只读命中只接受已布局的局部 UTF-8 候选；不建立编辑能力或字素移动协议。
//!
//! TextLayout 的候选属于实际绘制的局部文本。Projection 校验 UTF-8/身份并转换为
//! 源坐标；不把 index 当全文偏移，不搜索显示文字，也不对块首/行首做手算。

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use aline_buffer::{Affinity, SrcRange, SrcSelection};
use aline_markdown::{DrawnRange, MappingPrecision, Projection, ProjectionId};
use gpui::{Bounds, Pixels, Point, TextLayout};

mod caret;
use super::readonly_layout::LayoutToken;
use crate::{InputIdentity, ReadonlyDocument};
#[cfg(test)]
use caret::CaretLine;
pub(super) use caret::{CaretHit, WrapPreference};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HitError {
    Unmeasured,
    InvalidPosition,
    InvalidOffset,
    StaleLayout,
    StaleInput,
    Navigation,
}
impl fmt::Display for HitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, formatter)
    }
}
impl std::error::Error for HitError {}

#[derive(Clone)]
pub(super) struct PreparedLayout {
    layout: TextLayout,
    rows: Option<Rc<Vec<(DrawnRange, PreparedLayout)>>>,
    prepainted: Rc<Cell<bool>>,
    frame: Rc<Cell<Option<caret::LayoutFrame>>>,
    downstream: Rc<Cell<Option<usize>>>,
    inline_math_alignment: Option<Rc<RefCell<Vec<InlineMathAlignment>>>>,
}
impl PreparedLayout {
    pub(super) fn new(layout: TextLayout) -> Self {
        Self {
            layout,
            rows: None,
            prepainted: Rc::new(Cell::new(false)),
            frame: Rc::default(),
            downstream: Rc::default(),
            inline_math_alignment: None,
        }
    }
    /// 子行只持测量结果，共用父输入投影。空行保留自己的零宽绘制锚点。
    pub(super) fn stack(rows: Vec<(DrawnRange, Self)>) -> Option<Self> {
        let mut outer = rows.first()?.1.clone();
        if rows.len() > 1 {
            outer.rows = Some(Rc::new(rows));
        }
        Some(outer)
    }

    fn row_at(&self, byte: usize) -> Option<(&Self, usize)> {
        let rows = self.rows.as_ref()?;
        let next = rows.partition_point(|(range, _)| range.byte_range().end < byte);
        let (range, row) = rows.get(next)?;
        Some((row, range.local_byte(byte)?))
    }

    pub(super) fn height_at(&self, byte: usize) -> Option<Pixels> {
        let row = self.row_at(byte).map_or(self, |(row, _)| row);
        row.ensure_prepainted().ok()?;
        Some(row.layout.line_height())
    }

    pub(super) fn with_inline_math_alignment(mut self) -> Self {
        self.inline_math_alignment = Some(Rc::new(RefCell::new(Vec::new())));
        self
    }

    pub(super) fn set_inline_math_alignment(&self, alignment: Vec<InlineMathAlignment>) {
        if let Some(slots) = &self.inline_math_alignment {
            slots.replace(alignment);
        }
    }

    /// 只能在同一 StyledText 子节点完成 prepaint 后调用；不能由测量阶段置位。
    pub(super) fn mark_prepainted(&self) {
        self.prepainted.set(true);
    }
    /// point 与 TextLayout::prepaint 的 bounds 同属窗口坐标；锁定 API 在内部减行原点。
    /// 调用方不能先减 bounds.origin，否则会重复局部化。
    pub(super) fn index_for_position(
        &self,
        point: Point<Pixels>,
    ) -> Result<Result<usize, usize>, HitError> {
        if let Some(rows) = &self.rows {
            for (span, row) in rows.iter() {
                if row.ensure_prepainted().is_ok() && row.line_at(point.y).is_some() {
                    let hit = row.index_for_position(point)?;
                    let global = span
                        .parent_byte(hit.unwrap_or_else(|byte| byte))
                        .ok_or(HitError::InvalidOffset)?;
                    return Ok(if hit.is_ok() { Ok(global) } else { Err(global) });
                }
            }
            return Err(HitError::InvalidPosition);
        }
        self.ensure_prepainted()?;
        if !f32::from(point.x).is_finite() || !f32::from(point.y).is_finite() {
            return Err(HitError::InvalidPosition);
        }
        let mut point = point;
        if let Some(slots) = &self.inline_math_alignment
            && let Some(slot) = slots
                .borrow()
                .iter()
                .find(|slot| slot.bounds.contains(&point))
        {
            // GPUI 的像素命中读取未对齐的形状；预绘制已给出该槽的实际横移。
            point.x -= slot.horizontal;
        }
        Ok(self.layout.index_for_position(point))
    }
    pub(super) fn position_for_index(
        &self,
        index: usize,
    ) -> Result<Option<Point<Pixels>>, HitError> {
        self.ensure_prepainted()?;
        if self.rows.is_some() {
            let (row, local) = self.row_at(index).ok_or(HitError::InvalidOffset)?;
            return row.position_for_index(local);
        }
        let position = self.caret_position(index).map(|mut position| {
            if let Some(slots) = &self.inline_math_alignment
                && let Some(slot) = slots.borrow().iter().find(|slot| {
                    let drawn = slot.range.byte_range();
                    drawn.start <= index && index <= drawn.end
                })
            {
                position.x += slot.horizontal;
            }
            position
        });
        Ok(position)
    }
    #[cfg(debug_assertions)]
    pub(super) fn bounds(&self) -> Result<gpui::Bounds<Pixels>, HitError> {
        self.ensure_prepainted()?;
        Ok(self.layout.bounds())
    }
    #[cfg(debug_assertions)]
    fn text_matches(&self, expected: &str) -> Result<bool, HitError> {
        self.ensure_prepainted()?;
        Ok(self.layout.text() == expected)
    }
    fn ensure_prepainted(&self) -> Result<(), HitError> {
        if self.prepainted.get() {
            Ok(())
        } else {
            Err(HitError::Unmeasured)
        }
    }
}

pub(super) struct InlineMathAlignment {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) range: DrawnRange,
    pub(super) horizontal: Pixels,
}

#[derive(Clone)]
pub(super) struct HitTarget {
    identity: InputIdentity,
    layout: LayoutToken,
    parsed_projection: ProjectionId,
    preceding: bool,
    projection: Projection,
    cell: Option<aline_edit::TableTarget>,
    table_menu: Option<(aline_edit::TableTarget, Point<Pixels>)>,
}
impl HitTarget {
    pub(super) fn new(
        document: &mut ReadonlyDocument,
        layout: LayoutToken,
        projection: Projection,
    ) -> Result<Self, HitError> {
        if !document.is_parse_current()
            || projection.snapshot_id() != document.parsed().snapshot().id()
        {
            return Err(HitError::StaleInput);
        }
        let identity = document
            .input_identity()
            .map_err(|_| HitError::StaleInput)?;
        if identity.snapshot_id() != projection.snapshot_id() {
            return Err(HitError::StaleInput);
        }
        Ok(Self {
            identity,
            layout,
            preceding: false,
            parsed_projection: document.parsed().projection().id().clone(),
            projection,
            cell: None,
            table_menu: None,
        })
    }

    /// 普通可视正文允许保留已采用阅读面的投影，但身份必须来自当前工作版本。
    /// 两种快照不同的目标只可申请离块，常规 validate 仍会拒绝它。
    pub(super) fn for_visual_text(
        document: &mut ReadonlyDocument,
        layout: LayoutToken,
        projection: Projection,
    ) -> Result<Self, HitError> {
        if document.is_parse_current() {
            return Self::new(document, layout, projection);
        }
        if document.draft_retarget_budget().is_none()
            || projection.snapshot_id() != document.parsed().snapshot().id()
        {
            return Err(HitError::StaleInput);
        }
        let identity = document
            .input_identity()
            .map_err(|_| HitError::StaleInput)?;
        Ok(Self {
            identity,
            layout,
            preceding: false,
            parsed_projection: document.parsed().projection().id().clone(),
            projection,
            cell: None,
            table_menu: None,
        })
    }

    pub(super) fn with_hit_side(&self, hit: CaretHit) -> Self {
        let mut target = self.clone();
        let byte = hit.candidate.unwrap_or_else(|byte| byte);
        target.preceding = hit.glyph.is_ok_and(|glyph| glyph < byte)
            || (hit.candidate.is_err() && !hit.downstream && byte > 0);
        target
    }

    pub(super) fn is_draft_hit(&self) -> bool {
        self.identity.snapshot_id() != self.projection.snapshot_id()
    }

    pub(super) fn draft_selection(
        &self,
        document: &mut ReadonlyDocument,
        current_layout: Option<LayoutToken>,
        candidate: Result<usize, usize>,
    ) -> Result<SrcSelection, HitError> {
        self.ensure_layout(current_layout)?;
        if !self.is_draft_hit()
            || self.cell.is_some()
            || self.table_menu.is_some()
            || document.draft_retarget_budget().is_none()
            || &self.parsed_projection != document.parsed().projection().id()
            || self.identity
                != document
                    .input_identity()
                    .map_err(|_| HitError::StaleInput)?
        {
            return Err(HitError::StaleInput);
        }
        let (selection, hit) = self.resolve(candidate, self.candidate_affinity(candidate))?;
        if !matches!(
            hit.precision,
            MappingPrecision::Exact | MappingPrecision::Aligned
        ) || super::readonly_content::navigation_intent(
            document.parsed(),
            hit.source.byte_range().start,
        )
        .is_some()
        {
            return Err(HitError::Navigation);
        }
        Ok(selection)
    }

    pub(super) fn for_table_cell(mut self, target: aline_edit::TableTarget) -> Self {
        self.cell = Some(target);
        self
    }

    pub(super) fn table_cell(&self) -> Option<&aline_edit::TableTarget> {
        self.cell.as_ref()
    }
    pub(super) fn for_table_menu(
        mut self,
        target: aline_edit::TableTarget,
        point: Point<Pixels>,
    ) -> Self {
        self.table_menu = Some((target, point));
        self
    }

    pub(super) fn table_menu(&self) -> Option<&(aline_edit::TableTarget, Point<Pixels>)> {
        self.table_menu.as_ref()
    }

    pub(super) fn validate(
        &self,
        document: &mut ReadonlyDocument,
        current_layout: Option<LayoutToken>,
    ) -> Result<(), HitError> {
        self.ensure_layout(current_layout)?;
        if !document.is_parse_current()
            || &self.parsed_projection != document.parsed().projection().id()
        {
            return Err(HitError::StaleInput);
        }
        let current = document
            .input_identity()
            .map_err(|_| HitError::StaleInput)?;
        self.identity
            .validate(&current)
            .map_err(|_| HitError::StaleInput)
    }

    pub(super) fn ensure_layout(&self, current: Option<LayoutToken>) -> Result<(), HitError> {
        if current == Some(self.layout) {
            Ok(())
        } else {
            Err(HitError::StaleLayout)
        }
    }
    #[cfg(debug_assertions)]
    pub(super) fn layout_text_matches(&self, layout: &PreparedLayout) -> Result<bool, HitError> {
        layout.text_matches(self.projection.drawn_text())
    }
    /// 专用交互看实际字形，不使用左右半字换算后的插入点。
    pub(super) fn glyph_navigation(
        &self,
        document: &ReadonlyDocument,
        glyph: Result<usize, usize>,
    ) -> Option<super::readonly_content::NavigationIntent> {
        if document.core().mode() != crate::EditorMode::Visual {
            return None;
        }
        let (_, hit) = self.resolve(Ok(glyph.ok()?), Affinity::Before).ok()?;
        super::readonly_content::navigation_intent(document.parsed(), hit.source.byte_range().start)
    }

    pub(super) fn navigate_candidate(
        &self,
        document: &mut ReadonlyDocument,
        current_layout: Option<LayoutToken>,
        candidate: Result<usize, usize>,
    ) -> Result<HitOutcome, HitError> {
        let affinity = self.candidate_affinity(candidate);
        if !document.is_editable() || document.core().mode() != crate::EditorMode::Visual {
            return self.navigate(document, current_layout, candidate, affinity);
        }
        // 开块自行验证并提交选区。不能先移动旧选区，再发现此处受保护。
        self.validate(document, current_layout)?;
        let (selection, outcome) = self.resolve(candidate, affinity)?;
        if !document
            .open_visual_at(&self.identity, &selection)
            .map_err(|_| HitError::Navigation)?
        {
            return Err(HitError::Navigation);
        }
        Ok(outcome)
    }

    fn candidate_affinity(&self, candidate: Result<usize, usize>) -> Affinity {
        // TextLayout 给出的 glyph 起点偏向来源之前；绘制末端必须偏向之后，
        // 否则仅含一个 Aligned 实体的行在末端会回到实体源码起点。
        let local_drawn = match candidate {
            Ok(local_drawn) | Err(local_drawn) => local_drawn,
        };
        if self.preceding || local_drawn == self.projection.drawn_text().len() {
            Affinity::After
        } else {
            Affinity::Before
        }
    }
    pub(super) fn navigate(
        &self,
        document: &mut ReadonlyDocument,
        current_layout: Option<LayoutToken>,
        candidate: Result<usize, usize>,
        affinity: Affinity,
    ) -> Result<HitOutcome, HitError> {
        self.validate(document, current_layout)?;
        let (selection, outcome) = self.resolve(candidate, affinity)?;
        document
            .navigate(&self.identity, &selection)
            .map_err(|_| HitError::Navigation)?;
        Ok(outcome)
    }

    pub(super) fn resolve(
        &self,
        candidate: Result<usize, usize>,
        affinity: Affinity,
    ) -> Result<(SrcSelection, HitOutcome), HitError> {
        let (local_drawn, edge) = match candidate {
            Ok(local_drawn) => (local_drawn, false),
            Err(local_drawn) => (local_drawn, true),
        };
        let drawn = self
            .projection
            .drawn_offset(local_drawn)
            .map_err(|_| HitError::InvalidOffset)?;
        let mapped = if self.preceding && affinity == Affinity::After {
            self.projection.caret_at(&drawn, affinity)
        } else {
            self.projection.source_at(&drawn, affinity)
        }
        .map_err(|_| HitError::InvalidOffset)?;
        let selection = SrcSelection::new(mapped.value().clone(), mapped.value().clone())
            .map_err(|_| HitError::InvalidOffset)?;
        Ok((
            selection,
            HitOutcome {
                source: mapped.source_range().clone(),
                precision: mapped.precision(),
                edge,
            },
        ))
    }
}

pub(super) struct HitOutcome {
    source: SrcRange,
    precision: MappingPrecision,
    edge: bool,
}
impl HitOutcome {
    pub(super) fn source_range(&self) -> &SrcRange {
        &self.source
    }
    pub(super) fn precision(&self) -> MappingPrecision {
        self.precision
    }
    pub(super) fn is_edge_candidate(&self) -> bool {
        self.edge
    }
}

#[cfg(test)]
mod tests {
    use super::{HitError, HitTarget, PreparedLayout};
    use crate::native_window::readonly_layout::{
        LayoutCache, LayoutEnvironment, LayoutKey, LayoutToken, ReaderIndex,
    };
    use crate::{
        DocLimits, EditorMode, ReadonlyDocument, ReadonlyFileAccess, ReadonlyFileInput,
        ReadonlyOpenLimits, ReadonlySession, WorkingVersion,
    };
    use std::error::Error;
    use std::io::{self, Cursor};
    use std::path::{Path, PathBuf};

    use aline_buffer::{Affinity, HistoryBudget, LineIndexBudget, TextBudget};
    use aline_markdown::{MappingPrecision, ParseBudget, ParseConfig};
    use aline_source::StorageBudget;

    struct Files(&'static [u8]);
    impl ReadonlyFileAccess for Files {
        type Reader = Cursor<&'static [u8]>;
        fn open(&self, _: &Path) -> io::Result<ReadonlyFileInput<Self::Reader>> {
            Ok(ReadonlyFileInput::new(
                Cursor::new(self.0),
                self.0.len() as u64,
                true,
            ))
        }
    }
    fn session(bytes: &'static [u8]) -> Result<ReadonlySession, Box<dyn Error>> {
        let max = 1024 * 1024;
        let mut session = ReadonlySession::new(ReadonlyOpenLimits::new(
            StorageBudget::new(max),
            DocLimits::new(
                TextBudget::new(max),
                LineIndexBudget::new(4096),
                HistoryBudget::new(0, 0),
            ),
            ParseConfig::m0(),
            ParseBudget::m0(),
        ));
        let request = session.request_open()?;
        let job = session
            .accept_selection(&request, Some(vec![PathBuf::from("fixture.md")]))?
            .ok_or("job")?;
        session.accept_open(job.read_with(&Files(bytes)));
        Ok(session)
    }
    fn editable_session(bytes: &'static [u8]) -> Result<ReadonlySession, Box<dyn Error>> {
        let max = 1024 * 1024;
        let limits = ReadonlyOpenLimits::new(
            StorageBudget::new(max),
            DocLimits::new(
                TextBudget::new(max),
                LineIndexBudget::new(4096),
                HistoryBudget::new(16, max),
            ),
            ParseConfig::m0(),
            ParseBudget::m0(),
        )
        .with_editing();
        let mut session = ReadonlySession::new(limits);
        let request = session.request_open()?;
        let job = session
            .accept_selection(&request, Some(vec![PathBuf::from("fixture.md")]))?
            .ok_or("job")?;
        session.accept_open(job.read_with(&Files(bytes)));
        Ok(session)
    }
    fn layout(
        document: &ReadonlyDocument,
        mode: EditorMode,
        width: f32,
    ) -> Result<LayoutCache, Box<dyn Error>> {
        let mut cache = LayoutCache::new(8);
        cache.prepare(LayoutKey::new(
            document,
            mode,
            LayoutEnvironment::new(width, 2.0, 1, true, 16.0, 24.0)?,
        ))?;
        Ok(cache)
    }
    fn make_target(
        document: &mut ReadonlyDocument,
        mode: EditorMode,
        row: usize,
        token: LayoutToken,
    ) -> Result<HitTarget, Box<dyn Error>> {
        let index = ReaderIndex::new(document, 4096)?;
        let projection = index.projection(document.parsed(), mode, row, 4096)?;
        Ok(HitTarget::new(document, token, projection)?)
    }
    fn assert_readonly(
        document: &ReadonlyDocument,
        text: &str,
        version: WorkingVersion,
    ) -> Result<(), Box<dyn Error>> {
        assert_eq!(document.core().buffer_text()?, text);
        assert_eq!(document.core().version(), version);
        assert_eq!(document.core().history_node_count(), 0);
        assert_eq!(document.core().undo_depth(), 0);
        assert_eq!(document.core().redo_depth(), 0);
        assert!(!document.core().has_open_block());
        assert!(document.core().open_block_draft().is_none());
        Ok(())
    }

    #[test]
    fn repeated_text_and_entity_sides_map_to_the_window_source_without_search()
    -> Result<(), Box<dyn Error>> {
        let text = "prefix\n\nrepeat &amp; repeat";
        let mut session = session(text.as_bytes())?;
        let document = session.document_mut().ok_or("document")?;
        let version = document.core().version();
        let cache = layout(document, EditorMode::Visual, 600.0)?;
        let token = cache.token().ok_or("token")?;
        let target = make_target(document, EditorMode::Visual, 2, token)?;
        let before = target.navigate(document, Some(token), Ok(7), Affinity::Before)?;
        assert_eq!(before.precision(), MappingPrecision::Aligned);
        assert_eq!(before.source_range().byte_range(), 15..20);
        assert_eq!(document.core().buffer_selection().head(), 15);
        let after = target.navigate(document, Some(token), Ok(7), Affinity::After)?;
        assert_eq!(after.precision(), MappingPrecision::Aligned);
        assert_eq!(document.core().buffer_selection().head(), 20);
        let repeated = target.navigate(document, Some(token), Ok(9), Affinity::After)?;
        assert_eq!(repeated.precision(), MappingPrecision::Exact);
        assert_eq!(document.core().buffer_selection().head(), 21);
        assert_readonly(document, text, version)
    }

    #[test]
    fn first_click_keeps_the_glyph_side_across_hidden_delimiters() -> Result<(), Box<dyn Error>> {
        for (glyph, source) in [(6, 11), (9, 13)] {
            let mut state = editable_session("甲**乙丙**丁".as_bytes())?;
            let doc = state.document_mut().ok_or("文档")?;
            let cache = layout(doc, EditorMode::Visual, 600.)?;
            let token = cache.token().ok_or("布局")?;
            let target =
                make_target(doc, EditorMode::Visual, 0, token)?.with_hit_side(super::CaretHit {
                    candidate: Ok(9),
                    glyph: Ok(glyph),
                    downstream: false,
                });
            target.navigate_candidate(doc, Some(token), Ok(9))?;
            assert_eq!(doc.core().current_selection().head(), source);
        }
        Ok(())
    }

    #[test]
    fn mapped_visual_hit_opens_the_current_top_level_block_for_editing()
    -> Result<(), Box<dyn Error>> {
        let mut session = editable_session(b"before **target** after\n\nsecond")?;
        let document = session.document_mut().ok_or("document")?;
        let expected = document
            .parsed()
            .blocks()
            .first()
            .ok_or("parsed block")?
            .range()
            .byte_range();
        let cache = layout(document, EditorMode::Visual, 600.0)?;
        let token = cache.token().ok_or("layout token")?;
        let target = make_target(document, EditorMode::Visual, 0, token)?;
        let _outcome = target.navigate(document, Some(token), Ok(8), Affinity::After)?;
        let logical = document.core().current_selection();
        let selection = aline_buffer::SrcSelection::new(
            document.parsed().snapshot().src_offset(logical.anchor())?,
            document.parsed().snapshot().src_offset(logical.head())?,
        )?;
        let identity = document.input_identity()?;
        assert!(document.open_visual_at(&identity, &selection)?);
        let current = document.current_snapshot()?;
        let opened = document
            .core()
            .visual_block_range(&current)?
            .ok_or("visual block")?
            .byte_range();
        assert_eq!(opened, expected);
        let head = document.core().current_selection().head();
        assert!(expected.start <= head && head <= expected.end);
        assert!(document.core().has_open_block());
        assert_eq!(document.core().history_node_count(), 0);
        Ok(())
    }

    #[test]
    fn footnote_glyph_and_protected_edges_do_not_steal_body_selection() -> Result<(), Box<dyn Error>>
    {
        let raw = "起始段\n\n> 正文[^1]\n\n[^1]: 脚注";
        let mut session = editable_session(raw.as_bytes())?;
        let document = session.document_mut().ok_or("document")?;
        let token = layout(document, EditorMode::Visual, 600.0)?
            .token()
            .ok_or("token")?;
        let target = make_target(document, EditorMode::Visual, 2, token)?;
        let hit = target.navigate_candidate(document, Some(token), Ok(3))?;
        assert_eq!(hit.source_range().byte_range(), 16..16);
        assert!(document.core().has_open_block());
        // “文”右半的最近边界是脚注起点，但字形本身没有跳转。拒绝时保留原选区。
        assert!(target.glyph_navigation(document, Ok(3)).is_none());
        assert!(
            target
                .navigate_candidate(document, Some(token), Ok(6))
                .is_err()
        );
        assert_eq!(document.core().current_selection().head(), 16);
        let end = target.projection.drawn_text().len();
        assert_eq!(target.projection.drawn_text(), "正文[^1]");
        // 末括号右半仍属于脚注，同一字节的行尾留白不属于脚注。
        assert!(target.glyph_navigation(document, Ok(9)).is_some());
        assert!(target.glyph_navigation(document, Err(end)).is_none());
        assert!(
            target
                .navigate_candidate(document, Some(token), Err(end))
                .is_err()
        );
        assert_eq!(document.core().current_selection().head(), 16);
        assert_eq!(document.core().history_node_count(), 0);
        Ok(())
    }

    #[test]
    fn hidden_relations_do_not_turn_visible_text_into_hidden_pixel_targets()
    -> Result<(), Box<dyn Error>> {
        let mut session = session(b"**word**")?;
        let document = session.document_mut().ok_or("document")?;
        let index = ReaderIndex::new(document, 4096)?;
        let projection = index.projection(document.parsed(), EditorMode::Visual, 0, 4096)?;
        assert!(
            projection
                .segments()
                .iter()
                .any(|segment| segment.precision() == MappingPrecision::Hidden)
        );
        let token = layout(document, EditorMode::Visual, 600.0)?
            .token()
            .ok_or("token")?;
        let target = HitTarget::new(document, token, projection)?;
        let result = target.navigate(document, Some(token), Ok(0), Affinity::After)?;
        assert_eq!(result.precision(), MappingPrecision::Exact);
        assert_eq!(document.core().buffer_selection().head(), 2);
        Ok(())
    }

    #[test]
    fn synthetic_break_and_multi_scalar_entity_preserve_source_precision()
    -> Result<(), Box<dyn Error>> {
        let mut break_session = session(b"a<br>b")?;
        let document = break_session.document_mut().ok_or("document")?;
        let token = layout(document, EditorMode::Visual, 600.0)?
            .token()
            .ok_or("token")?;
        let target = make_target(document, EditorMode::Visual, 0, token)?;
        let result = target.navigate(document, Some(token), Ok(1), Affinity::After)?;
        assert_eq!(result.precision(), MappingPrecision::Synthetic);
        assert_eq!(result.source_range().byte_range(), 1..1);
        assert_eq!(document.core().buffer_selection().head(), 1);
        let mut entity = session(b"&NotEqualTilde;")?;
        let document = entity.document_mut().ok_or("entity")?;
        let token = layout(document, EditorMode::Visual, 600.0)?
            .token()
            .ok_or("token")?;
        let target = make_target(document, EditorMode::Visual, 0, token)?;
        for candidate in [0, 3] {
            let result = target.navigate(document, Some(token), Ok(candidate), Affinity::After)?;
            assert_eq!(result.precision(), MappingPrecision::Aligned);
            assert_eq!(result.source_range().byte_range(), 0..15);
            assert_eq!(document.core().buffer_selection().head(), 15);
        }
        Ok(())
    }

    #[test]
    fn source_unicode_endpoints_and_edge_candidates_remain_checked() -> Result<(), Box<dyn Error>> {
        let text = "first\r\n\t中文e\u{301} 👨‍👩‍👧‍👦 end\r";
        let mut session = session(text.as_bytes())?;
        let document = session.document_mut().ok_or("document")?;
        document.switch_mode(EditorMode::Source)?;
        let version = document.core().version();
        let token = layout(document, EditorMode::Source, 600.0)?
            .token()
            .ok_or("token")?;
        let target = make_target(document, EditorMode::Source, 1, token)?;
        let result = target.navigate(document, Some(token), Err(7), Affinity::After)?;
        assert!(result.is_edge_candidate());
        assert_eq!(document.core().buffer_selection().head(), 14);
        for candidate in ["\t中文e\u{301}".len(), "\t中文e\u{301} 👨‍👩‍👧‍👦".len()]
        {
            target.navigate(document, Some(token), Ok(candidate), Affinity::After)?;
            assert_eq!(document.core().buffer_selection().head(), 7 + candidate);
        }
        let before = document.core().buffer_selection();
        assert!(matches!(
            target.navigate(document, Some(token), Ok(2), Affinity::After),
            Err(HitError::InvalidOffset)
        ));
        assert!(matches!(
            target.navigate(document, Some(token), Err(usize::MAX), Affinity::After),
            Err(HitError::InvalidOffset)
        ));
        assert_eq!(document.core().buffer_selection(), before);
        assert_readonly(document, text, version)
    }

    #[test]
    fn empty_html_and_gap_source_entries_do_not_guess_visible_offsets() -> Result<(), Box<dyn Error>>
    {
        let mut session = session(b"<!-- hidden -->\n\nword")?;
        let document = session.document_mut().ok_or("document")?;
        let token = layout(document, EditorMode::Visual, 600.0)?
            .token()
            .ok_or("token")?;
        let index = ReaderIndex::new(document, 4096)?;
        let mut has_entry = false;
        for row in 0..index.row_count(EditorMode::Visual) {
            let projection = index.projection(document.parsed(), EditorMode::Visual, row, 4096)?;
            let source = index.source_range(document.parsed(), EditorMode::Visual, row)?;
            if projection.drawn_text().contains("<!--") || projection.drawn_text().trim().is_empty()
            {
                has_entry = true;
                let target = HitTarget::new(document, token, projection)?;
                let result = target.navigate(document, Some(token), Ok(0), Affinity::After)?;
                assert_eq!(result.precision(), MappingPrecision::Exact);
                assert_eq!(
                    document.core().buffer_selection().head(),
                    source.byte_range().start
                );
            }
        }
        assert!(has_entry);
        Ok(())
    }

    #[test]
    fn unprepared_text_layout_is_rejected_before_calling_gpui_panicking_query() {
        let layout = PreparedLayout::new(gpui::TextLayout::default());
        assert!(matches!(
            layout.index_for_position(gpui::point(gpui::px(0.0), gpui::px(0.0))),
            Err(HitError::Unmeasured)
        ));
    }

    #[test]
    fn old_layout_mode_and_replaced_document_hits_are_atomic_rejections()
    -> Result<(), Box<dyn Error>> {
        let text = "word";
        let mut a = session(text.as_bytes())?;
        let document = a.document_mut().ok_or("a")?;
        let mut cache = layout(document, EditorMode::Visual, 600.0)?;
        let token = cache.token().ok_or("token")?;
        let target = make_target(document, EditorMode::Visual, 0, token)?;
        let before = document.core().buffer_selection();
        cache.prepare(LayoutKey::new(
            document,
            EditorMode::Visual,
            LayoutEnvironment::new(300.0, 2.0, 1, true, 16.0, 24.0)?,
        ))?;
        assert!(matches!(
            target.navigate(document, cache.token(), Ok(2), Affinity::After),
            Err(HitError::StaleLayout)
        ));
        assert_eq!(document.core().buffer_selection(), before);
        document.switch_mode(EditorMode::Source)?;
        assert!(matches!(
            target.navigate(document, Some(token), Ok(2), Affinity::After),
            Err(HitError::StaleInput)
        ));
        assert_eq!(document.core().buffer_selection(), before);
        let mut b = session(text.as_bytes())?;
        let b = b.document_mut().ok_or("b")?;
        assert!(matches!(
            target.navigate(b, Some(token), Ok(2), Affinity::After),
            Err(HitError::StaleInput)
        ));
        assert_readonly(b, text, b.core().version())?;
        Ok(())
    }

    #[test]
    fn same_snapshot_reparse_rejects_hits_bound_to_the_previous_projection()
    -> Result<(), Box<dyn Error>> {
        let mut session = editable_session(b"same text")?;
        let document = session.document_mut().ok_or("document")?;
        let cache = layout(document, EditorMode::Visual, 600.0)?;
        let token = cache.token().ok_or("token")?;
        let old_target = make_target(document, EditorMode::Visual, 0, token)?;
        let old_projection = old_target.projection.clone();
        let old_parsed_projection = old_target.parsed_projection.clone();

        let job = session.begin_parse_refresh()?;
        let identity = job.identity().clone();
        let completion = job.run();
        assert!(matches!(
            session.accept_parse_refresh(completion),
            crate::ParseRefreshDisposition::Applied
        ));

        let document = session.document_mut().ok_or("document")?;
        let before = document.core().buffer_selection();
        let delayed = HitTarget {
            preceding: false,
            identity,
            layout: token,
            parsed_projection: old_parsed_projection,
            projection: old_projection,
            cell: None,
            table_menu: None,
        };
        assert!(matches!(
            delayed.navigate(document, Some(token), Ok(2), Affinity::After),
            Err(HitError::StaleInput)
        ));
        assert_eq!(document.core().buffer_selection(), before);
        Ok(())
    }

    #[test]
    fn source_whitespace_projection_is_byte_exact_before_native_wrapping()
    -> Result<(), Box<dyn Error>> {
        for text in ["<foo>a   b</foo>", "a\t b"] {
            let bytes: &'static [u8] = match text {
                "<foo>a   b</foo>" => b"<foo>a   b</foo>",
                _ => b"a\t b",
            };
            let session = session(bytes)?;
            let document = session.document().ok_or("document")?;
            let index = ReaderIndex::new(document, 4096)?;
            let projection = index.projection(document.parsed(), EditorMode::Source, 0, 4096)?;
            assert_eq!(projection.drawn_text().as_bytes(), text.as_bytes());
        }
        Ok(())
    }

    #[test]
    fn native_glyph_candidate_start_and_end_use_opposite_entity_affinities()
    -> Result<(), Box<dyn Error>> {
        for bytes in [b"&amp;".as_slice(), b"&NotEqualTilde;".as_slice()] {
            let mut session = session(bytes)?;
            let document = session.document_mut().ok_or("document")?;
            let token = layout(document, EditorMode::Visual, 600.0)?
                .token()
                .ok_or("token")?;
            let index = ReaderIndex::new(document, 4096)?;
            let projection = index.projection(document.parsed(), EditorMode::Visual, 0, 4096)?;
            let end = projection.drawn_text().len();
            let target = HitTarget::new(document, token, projection)?;
            let start = target.navigate_candidate(document, Some(token), Ok(0))?;
            assert_eq!(start.precision(), MappingPrecision::Aligned);
            assert_eq!(document.core().buffer_selection().head(), 0);
            let end_hit = target.navigate_candidate(document, Some(token), Ok(end))?;
            assert_eq!(end_hit.precision(), MappingPrecision::Aligned);
            assert_eq!(document.core().buffer_selection().head(), bytes.len());
        }
        let mut session = session(b"prefix\n\nrepeat &amp; repeat")?;
        let document = session.document_mut().ok_or("document")?;
        let token = layout(document, EditorMode::Visual, 600.0)?
            .token()
            .ok_or("token")?;
        let target = make_target(document, EditorMode::Visual, 2, token)?;
        target.navigate_candidate(document, Some(token), Ok(7))?;
        assert_eq!(document.core().buffer_selection().head(), 15);
        target.navigate_candidate(document, Some(token), Ok(8))?;
        assert_eq!(document.core().buffer_selection().head(), 20);
        Ok(())
    }

    #[test]
    fn caret_click_matches_handwritten_reading_anchors() -> Result<(), Box<dyn Error>> {
        for (raw, drawn, start, end) in [
            ("中", "中", 0, 3),
            ("&amp;", "&", 0, 5),
            // 反斜杠是隐藏片段，可见星号从源码字节 1 开始。
            ("\\*", "*", 1, 2),
            ("e\u{301}", "e\u{301}", 0, 3),
            ("👩‍💻", "👩‍💻", 0, 11),
        ] {
            let mut state = editable_session(raw.as_bytes())?;
            let document = state.document_mut().ok_or("文档")?;
            let token = layout(document, EditorMode::Visual, 600.0)?
                .token()
                .ok_or("布局")?;
            let target = make_target(document, EditorMode::Visual, 0, token)?;
            assert_eq!(target.projection.drawn_text(), drawn);
            for (candidate, anchor) in [(Ok(0), start), (Err(drawn.len()), end)] {
                target.navigate_candidate(document, Some(token), candidate)?;
                assert_eq!(document.core().current_selection().head(), anchor, "{raw}");
            }
            assert_eq!(document.core().history_node_count(), 0);
        }
        Ok(())
    }

    #[test]
    fn caret_click_stays_on_the_clipped_row_and_preserves_wrap_side() -> Result<(), Box<dyn Error>>
    {
        use gpui::{Bounds, point, px, size};
        let mut state = editable_session("中中".as_bytes())?;
        let document = state.document_mut().ok_or("文档")?;
        let token = layout(document, EditorMode::Visual, 600.0)?
            .token()
            .ok_or("布局")?;
        let target = make_target(document, EditorMode::Visual, 0, token)?;
        let clip = Bounds::new(point(px(23.), px(14.)), size(px(77.), px(34.)));
        for (top, start) in [(10., 0), (30., 3)] {
            let line = super::CaretLine {
                origin: point(px(20.), px(top)),
                height: px(20.),
                clip,
                start,
                end: start + 3,
                wrapped: start == 3,
            };
            let hit = |x, y, raw| {
                line.pick(&target.projection, point(px(x), px(y)), raw, |byte| {
                    Some(if byte == start { px(20.) } else { px(38.) })
                })
            };
            let left = hit(24., top + 8., Ok(start)).ok_or("字左")?;
            assert_eq!(left.candidate, Ok(start));
            assert_eq!(left.downstream, start == 3);
            assert_eq!(
                hit(35., top + 8., Ok(start)).ok_or("字右")?.candidate,
                Ok(start + 3)
            );
            let right = hit(95., top + 8., Err(start + 3)).ok_or("行尾")?;
            assert_eq!(right.candidate, Err(start + 3));
            assert!(!right.downstream);
            for (x, y) in [
                (22., top + 8.),
                (100., top + 8.),
                (25., top - 1.),
                (25., top + 20.),
                (25., 13.),
                (25., 48.),
            ] {
                assert!(hit(x, y, Err(start + 3)).is_none());
            }
            assert!(hit(95., top + 8., Err(start)).is_none());
        }
        // 居中空单元格在字形原点的两侧都只有一个合法落点，裁剪外仍不接收。
        let mut empty = editable_session(b"")?;
        let doc = empty.document_mut().ok_or("文档")?;
        let snapshot = doc.parsed().snapshot();
        let projection = aline_markdown::Projection::identity(
            snapshot.clone(),
            snapshot.src_range(0..0)?,
            aline_markdown::MappingBudget::new(0, 1),
        )?;
        let line = super::CaretLine {
            origin: point(px(60.), px(10.)),
            height: px(20.),
            clip,
            start: 0,
            end: 0,
            wrapped: false,
        };
        for x in [26., 60., 95.] {
            let click = point(px(x), px(18.));
            assert_eq!(
                line.pick(&projection, click, Err(0), |_| Some(px(60.)))
                    .ok_or("空行")?
                    .candidate,
                Err(0)
            );
        }
        // 软折行器即使在簇内或双字符实体中间返回行末，也不能接受该边缘。
        for raw in ["e\u{301}", "&fjlig;"] {
            let mut state = editable_session(raw.as_bytes())?;
            let doc = state.document_mut().ok_or("文档")?;
            let target = make_target(doc, EditorMode::Visual, 0, token)?;
            let line = super::CaretLine {
                origin: point(px(20.), px(10.)),
                height: px(20.),
                clip,
                start: 0,
                end: 1,
                wrapped: false,
            };
            assert!(
                line.pick(&target.projection, point(px(95.), px(18.)), Err(1), |_| {
                    Some(px(38.))
                })
                .is_none()
            );
        }
        Ok(())
    }
}
