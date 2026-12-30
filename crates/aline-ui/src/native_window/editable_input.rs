//! 正文输入适配持有局部只读投影和布局；输入文本、组合、选区和历史仍归 DocCore。
//!
//! 所有者：DocCore 拥有文本、组合候选、选区与历史；窗口协调器
//! `NativeDocumentWindow` 拥有 `InputScheduler` 的在途/等待队列、后台任务与
//! `composing_input_frame`；`InputView` 只持有可重建的局部投影和布局。切换标签
//! 时仅暂存仍依赖旧阅读行的源码输入站点，每个标签最多一个，不保留帧或处理器。
//!
//! 生命周期：按键先在主线程经 `InputView::step` 做同步决策——组内输入与选区移动
//! 直接应用，独立删除、组合确认、900ms 边界封口与 Escape 只冻结 `NativeInputJob`；
//! job 在后台 `run`，结果回主线程由 `finish_input_job` 复验发布；封口成功后触发键
//! 放回队首，再由 `drain_inputs` 依次消费。
//!
//! 副作用与反馈：准备段只读，后台只读，同步应用与发布只改 DocCore 的既定状态。
//! 发布失败先在同一最新状态重试一次；封口再失败时按 D2b.5 允许一次同步退化，成功
//! 反馈 `document.input_applied_after_failure`，失败反馈 `document.input_dropped`；
//! 独立 job 再失败清空队列并反馈 `document.input_dropped`。文档已关闭或替换时按
//! D3.6 只丢弃在途与等待输入、不设 feedback（文档已不存在，反馈无处呈现）。
//!
//! 菜单/快捷键显式命令（撤销、重做、剪切、粘贴、全选、模式切换）不经过
//! `InputScheduler`；若在途 job 因此过期，只携带语义的输入可在最新状态重绑。
//! 平台坐标与组合目标保留接收时的不可变投影，入口、排水、重试与同步退化共用
//! `carries_platform_coordinates` 判定并复验来源；失效时静默拒收
//! （`InputStep::StalePlatformOrigin`），不按新投影解释旧范围，也不丢弃其后的
//! 语义输入；核心受检入口自身的拒绝（含 StaleResult）仍显示编辑拒绝反馈。
//! 帧无法重建且文档仍可编辑时反馈 `document.input_dropped`；关闭或只读时不反馈。
//! Escape 成功后清空排队输入并反馈 `document.input_dropped`。
//!
//! `prepare_seal` 返回 Err 时直接拒绝（`InputStep::Rejected`）：该错误来自主线程
//! 冻结的前置条件（身份/可写/组合/范围），在同步调用内是确定性的；重试或 D2b.5
//! 同步退化会在同一状态上得到同一错误，不会多保下一个按键。代价是该按键被拒绝并
//! 显示编辑拒绝反馈（组合类错误显示组合待定），不会静默丢失。D2b.5 的「重试一次→
//! 同步退化」只适用于后台 job 结果失败与准备段 `Ok(None)` 的内部不一致（`recover`），
//! 不覆盖这一分支。

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ops::Range,
    rc::Rc,
};

use aline_buffer::{BufferError, SelectionSpec, SrcOffset, SrcRange, SrcSelection, TextBudget};
use aline_markdown::{MappingBudget, Projection, ProjectionId};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, FocusHandle, InputHandler, MouseButton,
    Pixels, Point, StyledText, UTF16Selection, WeakEntity, Window, canvas, div, point, prelude::*,
    px, rgb, size,
};

use crate::document::native_input_coordinates::{BoundInputCoordinates, NativeInputCoordinates};
use crate::document::{NativeInputJob, PreparedNativeInput};
use crate::{
    CurrentSnapshot, DocError, DocumentId, EditorMode, InputIdentity, PublicationOutcome,
    ReadonlyDocument,
};

use super::edit_actions::RefreshScroll;
#[cfg(test)]
use super::edit_error_key;
use super::readonly_layout::ReaderIndex;
use super::readonly_reader::InputStyle;
use super::theme_style::TextAppearance;
use super::{NativeDocumentWindow, PreparedLayout, SaveIntent, tokens};

mod activation;
pub(super) use activation::{BodyAccess, EditorFocus};
mod click;
mod heading;
mod retarget;
use click::InputClick;

const MAX_INPUT_BYTES: usize = 64 * 1024;
const MAPPING: MappingBudget = MappingBudget::new(MAX_INPUT_BYTES, MAX_INPUT_BYTES + 1);

/// Source 的虚拟行以该帧的绝对源码范围为入口，只接受范围内的同一局部输入。
#[derive(Clone)]
pub(super) struct InputSite {
    mode: EditorMode,
    source: Range<usize>,
    document_len: usize,
    reader_row: SrcRange,
    cell: Option<TableInputSite>,
    blank: bool,
}

#[derive(Clone)]
struct TableInputSite {
    target: aline_edit::TableTarget,
    missing: bool,
}

impl InputSite {
    pub(super) fn for_row(
        document: &mut ReadonlyDocument,
        row: SrcRange,
        active: Option<&SourceInputSite>,
    ) -> Option<Self> {
        if !document.is_editable() {
            return None;
        }
        let mode = document.core().mode();
        let current = document.current_snapshot().ok()?;
        let bytes = row.byte_range();
        let mut blank = false;
        let source = if mode == EditorMode::Visual {
            let range = document
                .core()
                .visual_block_range(&current)
                .ok()??
                .byte_range();
            if let Some(active) = active.filter(|active| active.site.cell.is_some())
                && let Ok(identity) = document.input_identity()
                && active.active_table_target(&identity, &current).is_some()
            {
                let start = active.site.reader_row.byte_range().start;
                return (start == bytes.start).then(|| {
                    let mut site = active.site.clone();
                    site.reader_row = row;
                    site
                });
            }
            if !document.is_parse_current()
                && let Some(active) = active.filter(|active| active.site.blank)
                && active.site.source == range
                && active
                    .identity
                    .validate(&document.input_identity().ok()?)
                    .is_ok()
            {
                return (active.site.reader_row == row).then(|| active.site.clone());
            }
            let parsed = document.parsed();
            if document.is_parse_current()
                && let Some(target) = super::table_commands::table_target_at(
                    parsed,
                    current.selection().head(),
                    document.text_budget(),
                )
            {
                return Self::for_table(parsed, &current, &target, row, document.text_budget());
            }
            blank = bytes.start <= range.start
                && range.start <= bytes.end
                && (range.start == bytes.start
                    || parsed.gaps().iter().any(|gap| {
                        let gap = gap.range().byte_range();
                        gap.start <= bytes.start && bytes.end <= gap.end
                    }))
                && parsed
                    .snapshot()
                    .src_range(range.start..range.start)
                    .is_ok_and(|anchor| {
                        aline_edit::is_blank_input_anchor(parsed, &anchor, document.text_budget())
                    });
            // 全文只有隐藏标记时，阅读索引仍保留 0..0 供布局恢复。零宽阅读行
            // 只能绑定真实空行，空引用和列表由容器自身的非空范围接管。
            if !blank && (bytes.is_empty() || range.start != bytes.start) {
                return None;
            }
            range
        } else if row.snapshot_id() == current.snapshot_id() {
            let head = document.core().current_selection().head();
            let snapshot = current.text();
            let ends_at_separator = || {
                snapshot
                    .src_range(head..head.checked_add(1)?)
                    .ok()
                    .and_then(|range| snapshot.slice(&range, document.text_budget()).ok())
                    .is_some_and(|separator| separator == "\n" || separator == "\r")
                    .then_some(())
            };
            if !bytes.contains(&head)
                && (head != bytes.end
                    || (head != current.len_bytes() && ends_at_separator().is_none()))
            {
                return None;
            }
            bytes
        } else {
            // 渲染旧列表时只沿用经同一输入回调更新的局部绑定。
            let active = active?;
            let identity = document.input_identity().ok()?;
            active.identity.validate(&identity).ok()?;
            return (active.site.reader_row == row).then(|| active.site.clone());
        };
        Some(Self {
            mode,
            source,
            document_len: current.len_bytes(),
            reader_row: row,
            cell: None,
            blank,
        })
    }

    fn for_table(
        parsed: &aline_markdown::Parsed,
        current: &CurrentSnapshot,
        target: &aline_edit::TableTarget,
        reader_row: SrcRange,
        budget: TextBudget,
    ) -> Option<Self> {
        if reader_row.byte_range().start != target.table_range().byte_range().start {
            return None;
        }
        let table = aline_markdown::table_source(parsed, target.table_range(), budget).ok()?;
        let cell = table
            .rows()
            .get(target.row())?
            .cells()
            .get(target.column())?;
        Some(Self {
            mode: EditorMode::Visual,
            source: cell.source_range().byte_range(),
            document_len: current.len_bytes(),
            reader_row,
            cell: Some(TableInputSite {
                target: target.clone(),
                missing: !cell.is_present(),
            }),
            blank: false,
        })
    }

    pub(super) fn cell(&self) -> Option<(usize, usize)> {
        let target = &self.cell.as_ref()?.target;
        Some((target.row(), target.column()))
    }

    fn missing_cell(&self) -> Option<&aline_edit::TableTarget> {
        self.cell
            .as_ref()
            .filter(|cell| cell.missing)
            .map(|cell| &cell.target)
    }

    /// 按最新快照重建输入站点；无法证明同一逻辑行时返回 None 并由调用方清空帧。
    ///
    /// Source 分支不再只按长度差平移：普通按键先按长度差沿用原行（只做 O(1) 字节
    /// 校验），候选不成立（显式命令改动当前行之前的文本、换行、行被合并等）时，
    /// 才扫描选区所在逻辑行。该扫描不建全文行索引，最坏只遍历快照一遍，仍在命令
    /// 之后的重建路径内，不进入普通按键路径。
    fn rebound(&self, document: &mut ReadonlyDocument) -> Option<Self> {
        if !document.is_editable() || document.core().mode() != self.mode {
            return None;
        }
        let current = document.current_snapshot().ok()?;
        if let Some(cell) = self.cell.as_ref().filter(|cell| cell.missing)
            && current.len_bytes() != self.document_len
            && document.core().open_block_draft().is_none()
        {
            let budget = document.text_budget();
            return document
                .with_working_parse(|parsed, current, _| {
                    let target =
                        super::table_commands::rebind_table_target(parsed, &cell.target, budget)
                            .ok_or(DocError::StaleResult)?;
                    Ok(Self::for_table(
                        parsed,
                        current,
                        &target,
                        self.reader_row.clone(),
                        budget,
                    ))
                })
                .ok()
                .flatten();
        }
        let source = match self.mode {
            EditorMode::Visual if self.cell.is_some() => {
                let block = document
                    .core()
                    .visual_block_range(&current)
                    .ok()??
                    .byte_range();
                let cell = resized(self.source.clone(), self.document_len, current.len_bytes())?;
                (block.start <= cell.start && cell.end <= block.end).then_some(cell)?
            }
            EditorMode::Visual => {
                let source = document
                    .core()
                    .visual_block_range(&current)
                    .ok()??
                    .byte_range();
                let separator_inserted = self.blank
                    && source.start > self.source.start
                    && source.start - self.source.start <= 2
                    && current
                        .text()
                        .src_range(self.source.start..source.start)
                        .ok()
                        .and_then(|separator| {
                            current
                                .text()
                                .slice(&separator, document.text_budget())
                                .ok()
                        })
                        .is_some_and(|separator| matches!(separator.as_ref(), "\n" | "\r\n"));
                (self.source.start == source.start || separator_inserted).then_some(source)?
            }
            EditorMode::Source => {
                let candidate =
                    resized(self.source.clone(), self.document_len, current.len_bytes())?;
                if valid_source_line(document, &current, &candidate) {
                    candidate
                } else {
                    let line = source_line(&current)?;
                    // 选区所在行起点前移说明原输入行已被并入更早的行；
                    // 无法证明仍是同一逻辑行时不得把排队输入写到新偏移。
                    if line.start < self.source.start
                        || !valid_source_line(document, &current, &line)
                    {
                        return None;
                    }
                    line
                }
            }
        };
        let selection = current.selection().range().byte_range();
        if selection.start < source.start || selection.end > source.end {
            return None;
        }
        Some(Self {
            mode: self.mode,
            source,
            document_len: current.len_bytes(),
            reader_row: self.reader_row.clone(),
            cell: self.cell.clone(),
            blank: self.blank,
        })
    }
}

/// 校验区间是否为当前快照中的完整逻辑行：起点在文件开头或紧邻 `\n`，
/// 终点在文件末尾或紧邻 `\n`/`\r`，且区间在快照内、UTF-8 边界合法。
///
/// 额外拒绝在 CRLF 的 `\r` 与 `\n` 之间截断，避免把行尾符算作行内容。
fn valid_source_line(
    document: &ReadonlyDocument,
    current: &CurrentSnapshot,
    range: &Range<usize>,
) -> bool {
    let len = current.len_bytes();
    if range.start > range.end || range.end > len {
        return false;
    }
    let text = current.text();
    // 受检范围同时覆盖越界与半字符端点。
    if text.src_range(range.clone()).is_err() {
        return false;
    }
    let budget = document.text_budget();
    if range.start > 0 && text_byte(text, range.start - 1, budget) != Some(b'\n') {
        return false;
    }
    if range.end < len {
        match text_byte(text, range.end, budget) {
            Some(b'\n') => {
                // 行内容不得包含 CRLF 的 `\r`。
                if range.end > range.start && text_byte(text, range.end - 1, budget) == Some(b'\r')
                {
                    return false;
                }
            }
            // 单独的回车不是行分隔符，只有 CRLF 的 `\r` 才能作为行内容终点。
            Some(b'\r') => {
                if text_byte(text, range.end + 1, budget) != Some(b'\n') {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// 读取快照中的一个字节；越界、半字符或预算不足时返回 None。
fn text_byte(text: &aline_buffer::TextSnapshot, index: usize, budget: TextBudget) -> Option<u8> {
    let range = text.src_range(index..index.checked_add(1)?).ok()?;
    text.slice(&range, budget).ok()?.as_bytes().first().copied()
}

/// 扫描选区所在逻辑行；行起止只在本行内判定，不依赖全文行索引。
///
/// 换行字节归属其所在行（与 `LineIndex` 语义一致）：起点取选区前最后一个 `\n`
/// 之后，终点取选区处或之后的第一个 `\n` 之前，并排除 CRLF 的 `\r`。
fn source_line(current: &CurrentSnapshot) -> Option<Range<usize>> {
    let len = current.len_bytes();
    let head = current.selection().head().byte_offset();
    if head > len {
        return None;
    }
    let text = current.text();
    let mut start = 0usize;
    let mut end = len;
    let mut seen = 0usize;
    let mut previous: Option<u8> = None;
    let mut found = false;
    for chunk in text.iter_chunks().ok()? {
        for (index, byte) in chunk.bytes().enumerate() {
            let at = seen.checked_add(index)?;
            if byte == b'\n' {
                if at < head {
                    start = at.checked_add(1)?;
                } else if !found {
                    end = at;
                    found = true;
                    if previous == Some(b'\r') {
                        end = end.checked_sub(1)?;
                    }
                }
            }
            previous = Some(byte);
        }
        seen = seen.checked_add(chunk.len())?;
    }
    (start <= end).then_some(start..end)
}

pub(super) struct SourceInputSite {
    identity: InputIdentity,
    site: InputSite,
}

/// 暂存旧阅读行上的源码输入位置。DocCore 继续独占草稿、选区和历史。
pub(super) struct SuspendedSourceInput {
    binding: SourceInputSite,
    selection: SelectionSpec,
}

impl SuspendedSourceInput {
    /// 只在旧解析确实仍承载同一源码输入时暂存派生绑定。
    pub(super) fn suspend(binding: SourceInputSite, document: &ReadonlyDocument) -> Option<Self> {
        binding.matches_stale_source(document).then(|| Self {
            binding,
            selection: document.core().current_selection(),
        })
    }

    /// 重新校验文档、旧阅读行、当前草稿和方向选区；只允许派生请求编号前进。
    pub(super) fn resume(self, document: &mut ReadonlyDocument) -> Option<SourceInputSite> {
        if !self.binding.matches_stale_source(document)
            || self.selection != document.core().current_selection()
        {
            return None;
        }
        let (identity, current) = InputView::current(document)?;
        let prior = self.binding.identity;
        if prior.snapshot_id() != current.snapshot_id()
            || prior.request_id().value() > identity.request_id().value()
        {
            return None;
        }
        let site = self.binding.site;
        // 原绑定没有保存平台回调；对最新身份重新走同一局部投影校验。
        let view = InputView::from_snapshot(document, site, identity, &current)?;
        Some(SourceInputSite {
            identity: view.identity,
            site: view.site,
        })
    }
}

impl SourceInputSite {
    pub(super) fn document_id(&self) -> &DocumentId {
        self.identity.document_id()
    }

    fn matches_stale_source(&self, document: &ReadonlyDocument) -> bool {
        let core = document.core();
        document.is_editable()
            && !document.is_parse_current()
            && self.site.mode == EditorMode::Source
            && core.mode() == EditorMode::Source
            && core.composition().is_none()
            && input_geometry_owner_matches(&self.identity, document)
            && self.site.reader_row.snapshot_id() == document.parsed().snapshot().id()
    }

    pub(super) fn for_table(
        parsed: &aline_markdown::Parsed,
        current: &CurrentSnapshot,
        identity: &InputIdentity,
        target: &aline_edit::TableTarget,
        reader_row: SrcRange,
        budget: TextBudget,
    ) -> Option<Self> {
        let site = InputSite::for_table(parsed, current, target, reader_row, budget)?;
        Some(Self {
            identity: identity.clone(),
            site,
        })
    }

    pub(super) fn for_table_navigation(
        document: &ReadonlyDocument,
        current: &CurrentSnapshot,
        identity: &InputIdentity,
        target: &aline_edit::TableTarget,
        reader_row: SrcRange,
    ) -> Result<(SrcSelection, Self), DocError> {
        let parsed = document.parsed();
        let budget = document.text_budget();
        let mut site = InputSite::for_table(parsed, current, target, reader_row, budget)
            .ok_or(DocError::StaleResult)?;
        let affinity = if site.missing_cell().is_some() {
            aline_buffer::Affinity::After
        } else {
            aline_buffer::Affinity::Before
        };
        let range = parsed.snapshot().src_range(site.source)?;
        let range = document
            .core()
            .project_visual_source_range(current, &range, affinity)?;
        let text = current.text().slice(&range, budget)?;
        site.source = range.byte_range();
        let offset = site.source.end - text.trim_start_matches([' ', '\t']).len();
        let caret = current.text().src_offset(offset)?;
        let selection = SrcSelection::new(caret.clone(), caret)?;
        Ok((
            selection,
            Self {
                identity: identity.clone(),
                site,
            },
        ))
    }

    pub(super) fn active_table_target(
        &self,
        identity: &InputIdentity,
        current: &CurrentSnapshot,
    ) -> Option<&aline_edit::TableTarget> {
        let cell = self.site.cell.as_ref()?;
        self.identity.validate(identity).ok()?;
        let selected = current.selection().range().byte_range();
        (self.site.source.start <= selected.start && selected.end <= self.site.source.end)
            .then_some(&cell.target)
    }

    pub(super) fn reader_row(&self) -> &SrcRange {
        &self.site.reader_row
    }

    pub(super) fn is_table(&self) -> bool {
        self.site.cell.is_some()
    }
}

fn resized(range: Range<usize>, before: usize, after: usize) -> Option<Range<usize>> {
    let end = if after >= before {
        range.end.checked_add(after.checked_sub(before)?)?
    } else {
        range.end.checked_sub(before.checked_sub(after)?)?
    };
    (range.start <= end).then_some(range.start..end)
}

/// 冻结「封口旧输入组」，并携带按键时刻的选区作为下一目标。
pub(super) fn prepare_input_seal(
    identity: &InputIdentity,
    current: &CurrentSnapshot,
    document: &mut ReadonlyDocument,
    now_millis: u64,
) -> Result<Option<NativeInputJob>, DocError> {
    let target = current.selection().range();
    document.prepare_typing_seal(identity, now_millis, &target)
}

#[derive(Clone)]
struct InputView {
    site: InputSite,
    identity: InputIdentity,
    coordinates: NativeInputCoordinates,
}

impl InputView {
    fn new(document: &mut ReadonlyDocument, site: InputSite) -> Option<Self> {
        let (identity, current) = Self::current(document)?;
        Self::from_snapshot(document, site, identity, &current)
    }

    fn from_snapshot(
        document: &ReadonlyDocument,
        site: InputSite,
        identity: InputIdentity,
        current: &CurrentSnapshot,
    ) -> Option<Self> {
        let marked = Self::marked(document, current).map(|selection| selection.range());
        Self::from_selection(
            site,
            identity,
            current.text(),
            current.selection(),
            document.parsed(),
            marked.as_ref(),
        )
    }

    fn from_selection(
        site: InputSite,
        identity: InputIdentity,
        snapshot: &aline_buffer::TextSnapshot,
        selection: &SrcSelection,
        parsed: &aline_markdown::Parsed,
        marked: Option<&SrcRange>,
    ) -> Option<Self> {
        use aline_markdown::BlockKind;
        let range = snapshot.src_range(site.source.clone()).ok()?;
        let blocks = parsed.blocks();
        let first =
            blocks.partition_point(|block| block.range().byte_range().start < site.source.start);
        let rendered = site.mode == EditorMode::Visual
            && site.cell.is_none()
            && (site.blank
                || blocks.is_empty()
                || blocks.get(first).is_some_and(|block| {
                    block.range().byte_range().start == site.source.start
                        && matches!(
                            block.kind(),
                            BlockKind::Heading
                                | BlockKind::Paragraph
                                | BlockKind::BlockQuote
                                | BlockKind::List
                        )
                }));
        let coordinates = if rendered {
            NativeInputCoordinates::visual(
                identity.clone(),
                snapshot,
                &range,
                parsed,
                marked,
                MAPPING,
            )
        } else {
            NativeInputCoordinates::new(identity.clone(), snapshot, &range, MAPPING)
        }
        .ok()?;
        let view = Self {
            site,
            identity,
            coordinates,
        };
        view.bound(&view.identity)?
            .utf16_from_source_selection(selection)
            .ok()?;
        Some(view)
    }

    fn current(document: &mut ReadonlyDocument) -> Option<(InputIdentity, CurrentSnapshot)> {
        if !document.is_editable() {
            return None;
        }
        let identity = document.input_identity().ok()?;
        let current = document.current_snapshot().ok()?;
        Some((identity, current))
    }

    fn bound(&self, identity: &InputIdentity) -> Option<BoundInputCoordinates<'_>> {
        self.coordinates
            .bind(identity, self.coordinates.projection_id())
            .ok()
    }

    fn active(
        &self,
        identity: &InputIdentity,
        current: &CurrentSnapshot,
        mode: EditorMode,
    ) -> Option<BoundInputCoordinates<'_>> {
        if current.snapshot_id() != identity.snapshot_id() || mode != self.site.mode {
            return None;
        }
        let bound = self.bound(identity)?;
        // 选区移动不推进工作版本。跨行或跨块后，旧投影仍须停止消费回调。
        bound
            .utf16_from_source_selection(current.selection())
            .ok()?;
        Some(bound)
    }

    fn marked(document: &ReadonlyDocument, current: &CurrentSnapshot) -> Option<SrcSelection> {
        let mark = document.core().composition()?;
        let range = mark.marked_range()?;
        SrcSelection::new(
            current.text().src_offset(range.start).ok()?,
            current.text().src_offset(range.end).ok()?,
        )
        .ok()
    }

    fn replacement(
        &self,
        current: &CurrentSnapshot,
        document: &ReadonlyDocument,
        range: Option<Range<usize>>,
        replacement: &str,
    ) -> Result<(), DocError> {
        let bound = self.bound(&self.identity).ok_or(DocError::StaleResult)?;
        let marked = Self::marked(document, current);
        let target = marked.as_ref().unwrap_or(current.selection());
        let target_units = bound
            .utf16_from_source_selection(target)
            .map_err(|_| DocError::OutsideOpenBlock)?;
        if let Some(range) = range
            && bound
                .utf16_range(range)
                .map_err(|_| DocError::OutsideOpenBlock)?
                != target_units
        {
            return Err(DocError::OutsideOpenBlock);
        }
        if marked.is_none() {
            let checked = bound
                .editable_selection(&target_units)
                .ok()
                .flatten()
                .ok_or(DocError::OutsideOpenBlock)?;
            // 非空替换由源选区真正发布，必须与可见覆盖一致。单点保留点击的一侧。
            if !bound.accepts_write(target, &checked) {
                return Err(DocError::OutsideOpenBlock);
            }
        }
        if self.site.cell.is_some() {
            let drawn = bound
                .drawn_from_utf16(&target_units)
                .map_err(|_| DocError::OutsideOpenBlock)?;
            self.check_cell_replacement(
                current,
                document.text_budget(),
                &bound,
                drawn.byte_range(),
                replacement,
            )?;
        }
        let candidate_bytes = self
            .site
            .source
            .len()
            .checked_sub(target.range().byte_range().len())
            .and_then(|remaining| remaining.checked_add(replacement.len()))
            .ok_or(DocError::Buffer(BufferError::LengthOverflow))?;
        if candidate_bytes > MAX_INPUT_BYTES {
            return Err(DocError::Buffer(BufferError::BudgetExceeded {
                needed: candidate_bytes,
                limit: MAX_INPUT_BYTES,
            }));
        }
        Ok(())
    }

    fn check_cell_replacement(
        &self,
        current: &CurrentSnapshot,
        budget: TextBudget,
        bound: &BoundInputCoordinates<'_>,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<(), DocError> {
        let original = bound.drawn_text();
        let before = original
            .get(..range.start)
            .ok_or(DocError::OutsideOpenBlock)?;
        let after = original
            .get(range.end..)
            .ok_or(DocError::OutsideOpenBlock)?;
        let mut previous = before.as_bytes().last().copied();
        // 锁定的 pulldown-cmark 在表格行内允许紧邻反斜线的竖线。
        // 这里只筛掉会改变分隔符的局部输入，发布时仍使用完整语义复读。
        for byte in replacement.bytes() {
            if matches!(byte, b'\n' | b'\r') || byte == b'|' && previous != Some(b'\\') {
                return Err(DocError::OutsideOpenBlock);
            }
            previous = Some(byte);
        }
        if after.starts_with('|') && previous != Some(b'\\') {
            return Err(DocError::OutsideOpenBlock);
        }
        if after.is_empty()
            && previous == Some(b'\\')
            && text_byte(current.text(), self.site.source.end, budget) == Some(b'|')
        {
            return Err(DocError::OutsideOpenBlock);
        }
        Ok(())
    }

    fn materialize_cell(
        &self,
        document: &mut ReadonlyDocument,
        text: &str,
        now_millis: u64,
    ) -> Result<(), DocError> {
        let cell = self.site.cell.as_ref().ok_or(DocError::StaleResult)?;
        let core = document.edit_core()?;
        let prepared = core.prepare_command(|parsed, selection, context, budget| {
            let target =
                super::table_commands::rebind_table_target(parsed, &cell.target, budget.text())
                    .ok_or(aline_edit::EditRefusal::InvalidPlan)?;
            aline_edit::plan_table_missing_input(parsed, selection, context, &target, text, budget)
        })?;
        if let Some(prepared) = prepared {
            core.publish_command(&prepared, now_millis)?;
        }
        Ok(())
    }

    /// 主线程的一次输入决策：只做 prepare 或既有同步路径，不解析。
    fn step(
        &self,
        intent: &InputIntent,
        identity: &InputIdentity,
        current: &CurrentSnapshot,
        document: &mut ReadonlyDocument,
        now_millis: u64,
    ) -> InputStep {
        if self
            .active(identity, current, document.core().mode())
            .is_none()
        {
            return InputStep::Inactive;
        }
        match intent {
            // 封口和关块仅依赖文档，不经过视图投影。
            InputIntent::Escape | InputIntent::Seal => InputStep::Rejected(DocError::NoOpenBlock),
            InputIntent::LineBreak => {
                if self.site.cell.is_some() {
                    return InputStep::Rejected(DocError::OutsideOpenBlock);
                }
                if document.core().composition().is_some() {
                    return InputStep::Rejected(DocError::CompositionActive);
                }
                if let Err(error) = self.replacement(current, document, None, "\n") {
                    return InputStep::Rejected(error);
                }
                self.step_text(identity, current, document, "\n", now_millis)
            }
            InputIntent::Delete { forward, count } => {
                if document.core().composition().is_some() {
                    return InputStep::Rejected(DocError::CompositionActive);
                }
                let range = match self.delete_range(
                    identity,
                    current,
                    *forward,
                    *count,
                    document.text_budget(),
                ) {
                    Ok(Some(range)) => range,
                    // 组合活动时删除已拒绝；到达边界不会改变组合状态。
                    Ok(None) => {
                        return InputStep::Applied {
                            changed: false,
                            composition: None,
                        };
                    }
                    Err(error) => return InputStep::Rejected(error),
                };
                let before = document.core().version();
                let prepared = document
                    .edit_core()
                    .and_then(|core| core.prepare_native_delete(identity, &range, now_millis));
                match prepared {
                    Ok(Some(job)) => InputStep::Prepared(job),
                    // 局部草稿内删除已同步完成；组合活动时删除已在上面拒绝，不会结束组合。
                    Ok(None) => InputStep::Applied {
                        changed: document.core().version() != before,
                        composition: None,
                    },
                    Err(error) => InputStep::Rejected(error),
                }
            }
            InputIntent::Move { .. } | InputIntent::Select(_) => {
                self.apply_checked(intent, current, document, now_millis)
            }
            InputIntent::Paste(text) => {
                if let Err(error) = self.replacement(current, document, None, text) {
                    return InputStep::Rejected(error);
                }
                self.apply_checked(intent, current, document, now_millis)
            }
            InputIntent::Replace(range, text) => {
                if let Err(error) = self.replacement(current, document, range.clone(), text) {
                    return InputStep::Rejected(error);
                }
                if document.core().composition().is_some() {
                    // 组合确认统一走后台冻结；发布段不重做候选拼接。
                    let prepared = document.edit_core().and_then(|core| {
                        core.prepare_native_confirmation_at(
                            identity,
                            Some(text),
                            now_millis,
                            self.site.missing_cell(),
                        )
                    });
                    return match prepared {
                        Ok(job) => InputStep::Prepared(job),
                        Err(error) => InputStep::Rejected(error),
                    };
                }
                if text.is_empty() || self.site.cell.as_ref().is_some_and(|cell| cell.missing) {
                    self.apply_checked(intent, current, document, now_millis)
                } else {
                    self.step_text(identity, current, document, text, now_millis)
                }
            }
            InputIntent::Mark(range, text, _) => {
                if let Err(error) = self.replacement(current, document, range.clone(), text) {
                    return InputStep::Rejected(error);
                }
                if starts_composition(document, text) {
                    match prepare_input_seal(identity, current, document, now_millis) {
                        Ok(Some(job)) => InputStep::Sealed(job),
                        Ok(None) => self.recover(intent, current, document, now_millis),
                        // 冻结前置条件失败即拒绝：同步重试或退化会得到同一错误。
                        Err(error) => InputStep::Rejected(error),
                    }
                } else {
                    self.apply_checked(intent, current, document, now_millis)
                }
            }
        }
    }

    /// 普通文本输入：900ms 边界由核心判定，只有需要封口时才冻结后台 job。
    fn step_text(
        &self,
        identity: &InputIdentity,
        current: &CurrentSnapshot,
        document: &mut ReadonlyDocument,
        text: &str,
        now_millis: u64,
    ) -> InputStep {
        let required = match document
            .edit_core()
            .and_then(|core| core.native_typing_commit_required(identity, text, now_millis))
        {
            Ok(required) => required,
            Err(error) => return InputStep::Rejected(error),
        };
        if !required {
            let intent = InputIntent::Replace(None, text.to_owned());
            return self.apply_checked(&intent, current, document, now_millis);
        }
        match prepare_input_seal(identity, current, document, now_millis) {
            Ok(Some(job)) => InputStep::Sealed(job),
            // 准备段判定需封口却拿不到 job：内部不一致，按 D2b.4 同步应用并反馈。
            Ok(None) => self.recover(
                &InputIntent::Replace(None, text.to_owned()),
                current,
                document,
                now_millis,
            ),
            // 冻结前置条件失败即拒绝：同步重试或退化会得到同一错误。
            Err(error) => InputStep::Rejected(error),
        }
    }

    /// 计算一次删除覆盖的连续源码范围；到达边界时返回 `None`。
    fn delete_range(
        &self,
        identity: &InputIdentity,
        current: &CurrentSnapshot,
        forward: bool,
        count: usize,
        budget: TextBudget,
    ) -> Result<Option<SrcRange>, DocError> {
        let bound = self.bound(identity).ok_or(DocError::StaleResult)?;
        let units = bound
            .utf16_from_source_selection(current.selection())
            .map_err(|_| DocError::OutsideOpenBlock)?;
        let checked = bound
            .editable_selection(&units)
            .ok()
            .flatten()
            .ok_or(DocError::OutsideOpenBlock)?;
        if !bound.accepts_write(current.selection(), &checked) {
            return Err(DocError::OutsideOpenBlock);
        }
        let (anchor, head) = (checked.anchor().clone(), checked.head().clone());
        let (start, end) = if anchor.byte_offset() <= head.byte_offset() {
            (anchor, head)
        } else {
            (head, anchor)
        };
        let has_selection = start.byte_offset() != end.byte_offset();
        // 有选区时首步删除选区本身，其余步按方向外扩；无选区时全部外扩。
        let steps = count.max(1).saturating_sub(usize::from(has_selection));
        let (from, edge_forward) = if forward {
            (end.clone(), true)
        } else {
            (start.clone(), false)
        };
        let (edge, moved) = step_graphemes(&bound, from, edge_forward, steps)?;
        if !has_selection && moved == 0 {
            return Ok(None);
        }
        let selected = if forward {
            SrcSelection::new(start, edge)
        } else {
            SrcSelection::new(edge, end)
        }?;
        let selected = bound
            .coverage(&selected)
            .map_err(|_| DocError::OutsideOpenBlock)?;
        if self.site.cell.is_some() {
            let units = bound
                .utf16_from_source_selection(&selected)
                .map_err(|_| DocError::OutsideOpenBlock)?;
            let drawn = bound
                .drawn_from_utf16(&units)
                .map_err(|_| DocError::OutsideOpenBlock)?;
            self.check_cell_replacement(current, budget, &bound, drawn.byte_range(), "")?;
        }
        Ok(Some(selected.range()))
    }

    fn apply_checked(
        &self,
        intent: &InputIntent,
        current: &CurrentSnapshot,
        document: &mut ReadonlyDocument,
        now_millis: u64,
    ) -> InputStep {
        let was_composing = document.core().composition().is_some();
        let before = document.core().version();
        match intent.apply(self, current, document, now_millis) {
            Ok(()) => InputStep::Applied {
                changed: document.core().version() != before,
                composition: composition_end(
                    intent,
                    was_composing,
                    document.core().composition().is_some(),
                ),
            },
            Err(error) => InputStep::Rejected(error),
        }
    }

    /// 准备结果与判定不一致时的同步退化路径；调用方须报告反馈。
    fn recover(
        &self,
        intent: &InputIntent,
        current: &CurrentSnapshot,
        document: &mut ReadonlyDocument,
        now_millis: u64,
    ) -> InputStep {
        let was_composing = document.core().composition().is_some();
        let before = document.core().version();
        match intent.apply(self, current, document, now_millis) {
            Ok(()) => InputStep::Recovered {
                changed: document.core().version() != before,
                composition: composition_end(
                    intent,
                    was_composing,
                    document.core().composition().is_some(),
                ),
            },
            Err(error) => InputStep::Rejected(error),
        }
    }
}

/// 从 `edge` 沿方向前进最多 `steps` 个字素；返回终点与实际步数。
fn step_graphemes(
    bound: &BoundInputCoordinates<'_>,
    mut edge: SrcOffset,
    forward: bool,
    steps: usize,
) -> Result<(SrcOffset, usize), DocError> {
    let mut moved = 0usize;
    while moved < steps {
        let Some(next) = bound
            .adjacent_grapheme(&edge, forward)
            .map_err(|_| DocError::OutsideOpenBlock)?
        else {
            break;
        };
        edge = next;
        moved += 1;
    }
    Ok((edge, moved))
}

/// 非空 Mark 在无组合且有普通输入组时会开启组合；窗口先封口旧组。
fn starts_composition(document: &ReadonlyDocument, text: &str) -> bool {
    !text.is_empty()
        && document.core().composition().is_none()
        && document.core().open_block_draft().is_some()
}

/// 组合由本次输入结算结束时给出平台结束结果；未结束或结算前无组合返回 `None`。
///
/// 判定依据：空候选 `Mark` 在 `InputView::step` 中走 `composition_cancel`，属于
/// 平台取消；其余结束（确认提交、IME 替换确认等）都按平台确认继续原保存意图。
/// 只有「结算前组合活动且结算后结束」才产生结果，组合仍活动时窗口不得结算等待。
fn composition_end(
    intent: &InputIntent,
    was_composing: bool,
    is_composing: bool,
) -> Option<PublicationOutcome> {
    if !was_composing || is_composing {
        return None;
    }
    Some(
        if matches!(intent, InputIntent::Mark(_, text, _) if text.is_empty()) {
            PublicationOutcome::PlatformCancelled
        } else {
            PublicationOutcome::PlatformConfirmed
        },
    )
}

/// 自持输入意图：跨越在途 job 排队时不得借用平台回调文本。
#[derive(Clone)]
enum InputIntent {
    Seal,
    LineBreak,
    Delete { forward: bool, count: usize },
    Move { forward: bool, extend: bool },
    Replace(Option<Range<usize>>, String),
    Mark(Option<Range<usize>>, String, Option<Range<usize>>),
    Select(Range<usize>),
    Paste(String),
    Escape,
}

impl InputIntent {
    /// 是否携带只在接收帧上有意义的平台 UTF-16 坐标。
    ///
    /// 组合期的无范围 Replace 目标是当前组合范围，同样按平台坐标对待；
    /// 非组合的无范围 Replace 只表达「在当前选区键入」，可按最新状态重绑。
    /// 入口三分类、捕获与排水复验共用本判定，避免手写清单漂移。
    fn carries_platform_coordinates(&self, composing: bool) -> bool {
        match self {
            Self::Select(_) | Self::Mark(..) | Self::Replace(Some(_), _) => true,
            Self::Replace(None, _) => composing,
            Self::LineBreak
            | Self::Delete { .. }
            | Self::Move { .. }
            | Self::Paste(_)
            | Self::Seal
            | Self::Escape => false,
        }
    }
}

/// 帧不可消费时对一次输入的处置。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InputRecovery {
    /// 帧仍可消费，直接提交。
    Proceed,
    /// 显式命令类意图：按最新状态重建帧后继续按序应用。
    Rebind,
    /// 旧文档的回调或不能用于当前投影的平台坐标，静默拒收并保留上下文。
    Reject,
}

/// 输入结算是否清除现有反馈：只清输入类提示。
///
/// 保存失败、外部冲突、不确定发布与关闭/替换拒绝必须保留到用户处理，
/// 否则紧随输入回调的结算会把刚出现的保存提示抹掉。
fn input_feedback_cleared(key: &str) -> bool {
    !matches!(
        key,
        "document.save_failed" | "document.save_conflict" | "document.save_uncertain"
    ) && !key.starts_with("document.external_")
        && !key.starts_with("document.close_")
}

/// 判定一次输入在当前帧是否可继续，供窗口入口与三分类矩阵测试共用。
///
/// 平台 UTF-16 范围只对其注册的帧有效；命令推进工作版本后，同一数值在新投影上
/// 指向不同文本，重建后解释旧坐标会写到错误位置，因此必须拒收而不是重绑。
/// 只携带语义（按键、删除、移动、粘贴）的意图与平台坐标无关，可在重建后按序应用。
fn input_recovery(accepted: bool, composing: bool, intent: &InputIntent) -> InputRecovery {
    if accepted {
        return InputRecovery::Proceed;
    }
    if intent.carries_platform_coordinates(composing) {
        InputRecovery::Reject
    } else {
        InputRecovery::Rebind
    }
}

/// 一次输入决策的结果；只有 Prepared/Sealed 需要后台 job。
enum InputStep {
    Applied {
        changed: bool,
        /// 本次同步结算是否结束了组合；窗口据此继续组合期保存等待。
        composition: Option<PublicationOutcome>,
    },
    /// 准备结果与判定不一致时同步应用；窗口须报告内部错误反馈。
    Recovered {
        changed: bool,
        /// 同步退化同样可能结束组合；窗口据此继续组合期保存等待。
        composition: Option<PublicationOutcome>,
    },
    Prepared(NativeInputJob),
    Sealed(NativeInputJob),
    Rejected(DocError),
    /// 接收时来源已失效的拒收：只可能来自 `ScheduledInput::checked_view`，
    /// 静默丢弃该条并保留后续语义输入；核心受检入口的拒绝仍走 `Rejected` 反馈。
    StalePlatformOrigin,
    Inactive,
}

/// 一次调度的执行状态；Started 表示输入已交给后台 job。
#[derive(Clone, Copy, PartialEq, Eq)]
enum InputExecution {
    Applied,
    Started,
    Rejected,
    Inactive,
}

impl InputIntent {
    fn apply(
        &self,
        view: &InputView,
        current: &CurrentSnapshot,
        document: &mut ReadonlyDocument,
        now_millis: u64,
    ) -> Result<(), DocError> {
        let identity = &view.identity;
        let mode = document.core().mode();
        if view
            .active(&document.input_identity()?, current, mode)
            .is_none()
        {
            return Err(DocError::StaleResult);
        }
        let composing = document.core().composition().is_some();
        if view.site.mode == EditorMode::Source
            && let Some(draft) = document.core().open_block_draft()
        {
            let source_start = document
                .core()
                .open_block_range()
                .ok_or(DocError::NoOpenBlock)?
                .start;
            let source_end = source_start
                .checked_add(draft.len())
                .ok_or(DocError::OutsideOpenBlock)?;
            if source_start < view.site.source.start || source_end > view.site.source.end {
                return Err(DocError::OutsideOpenBlock);
            }
        }
        match self {
            Self::LineBreak => {
                if view.site.cell.is_some() {
                    return Err(DocError::OutsideOpenBlock);
                }
                if composing {
                    return Err(DocError::CompositionActive);
                }
                view.replacement(current, document, None, "\n")?;
                document
                    .edit_core()?
                    .type_selection(identity, "\n", now_millis)
            }
            Self::Delete { forward, count } => {
                if composing {
                    return Err(DocError::CompositionActive);
                }
                let Some(range) =
                    view.delete_range(identity, current, *forward, *count, document.text_budget())?
                else {
                    return Ok(());
                };
                document
                    .edit_core()?
                    .delete_native_range(identity, &range, now_millis)
                    .map(|_| ())
            }
            Self::Move { forward, extend } => {
                if composing {
                    return Err(DocError::CompositionActive);
                }
                let selection = current.selection();
                let bound = view.bound(identity).ok_or(DocError::StaleResult)?;
                let head = if !*extend && !selection.range().is_empty() {
                    if *forward == selection.is_reversed() {
                        selection.anchor().clone()
                    } else {
                        selection.head().clone()
                    }
                } else {
                    let Some(head) = bound
                        .adjacent_grapheme(selection.head(), *forward)
                        .map_err(|_| DocError::OutsideOpenBlock)?
                    else {
                        return Ok(());
                    };
                    head
                };
                let anchor = if *extend { selection.anchor() } else { &head };
                let selected = SrcSelection::new(anchor.clone(), head)?;
                let selected = bound
                    .coverage(&selected)
                    .map_err(|_| DocError::OutsideOpenBlock)?;
                document.edit_core()?.select(identity, &selected)
            }
            Self::Select(range) => {
                let bound = view.bound(identity).ok_or(DocError::StaleResult)?;
                let range = bound
                    .utf16_range(range.clone())
                    .map_err(|_| DocError::OutsideOpenBlock)?;
                let selection = bound
                    .editable_selection(&range)
                    .ok()
                    .flatten()
                    .ok_or(DocError::OutsideOpenBlock)?;
                document.edit_core()?.select(identity, &selection)
            }
            Self::Paste(text) => {
                view.replacement(current, document, None, text)?;
                if !text.is_empty() && view.site.cell.as_ref().is_some_and(|cell| cell.missing) {
                    return view.materialize_cell(document, text, now_millis);
                }
                document
                    .edit_core()?
                    .replace_selection(identity, text, now_millis)
                    .map(|_| ())
            }
            Self::Replace(range, text) => {
                view.replacement(current, document, range.clone(), text)?;
                if !composing
                    && !text.is_empty()
                    && view.site.cell.as_ref().is_some_and(|cell| cell.missing)
                {
                    return view.materialize_cell(document, text, now_millis);
                }
                let core = document.edit_core()?;
                if composing {
                    if let Some(cell) = view.site.missing_cell() {
                        let job = core.prepare_native_confirmation_at(
                            identity,
                            Some(text),
                            now_millis,
                            Some(cell),
                        )?;
                        core.publish_native_input(job.run()?).map(|_| ())
                    } else {
                        core.commit_native_candidate(identity, text, now_millis)
                            .map(|_| ())
                    }
                } else if text.is_empty() {
                    core.replace_selection(identity, text, now_millis)
                        .map(|_| ())
                } else {
                    core.type_selection(identity, text, now_millis)
                }
            }
            Self::Mark(range, text, selection) => {
                view.replacement(current, document, range.clone(), text)?;
                if text.is_empty() {
                    if selection.clone().is_some_and(|range| range != (0..0)) {
                        return Err(DocError::OutsideOpenBlock);
                    }
                    if composing {
                        return document.edit_core()?.composition_cancel(now_millis);
                    }
                    return Ok(());
                }
                if text.len() > MAX_INPUT_BYTES {
                    return Err(DocError::Buffer(BufferError::BudgetExceeded {
                        needed: text.len(),
                        limit: MAX_INPUT_BYTES,
                    }));
                }
                let selected = selection
                    .clone()
                    .map(|range| {
                        BoundInputCoordinates::candidate_selection(text, range, MAX_INPUT_BYTES)
                            .ok_or(DocError::OutsideOpenBlock)
                    })
                    .transpose()?;
                document
                    .edit_core()?
                    .update_native_candidate(identity, text, selected, now_millis)
            }
            // Escape 由窗口关闭路径处理，不经过视图投影。
            Self::Escape => Err(DocError::NoOpenBlock),
            Self::Seal => document
                .edit_core()?
                .commit_open_block(now_millis)
                .map(|_| ()),
        }
    }
}

/// 平台坐标回调保留接收时的投影；共享映射与源码快照，不复制局部文本。
#[derive(Clone)]
struct PlatformInputOrigin {
    view: InputView,
    /// 绝对 Select 不依赖原选区；替换与组合回调必须保全其原目标。
    selection: Option<SelectionSpec>,
}

/// 单条自持输入意图、按键时刻与平台坐标来源。
#[derive(Clone)]
pub(super) struct ScheduledInput {
    intent: InputIntent,
    now_millis: u64,
    retried: bool,
    platform: Option<Box<PlatformInputOrigin>>,
}

impl ScheduledInput {
    fn new(intent: InputIntent, now_millis: u64) -> Self {
        Self {
            intent,
            now_millis,
            retried: false,
            platform: None,
        }
    }

    fn capture(
        intent: InputIntent,
        now_millis: u64,
        view: &InputView,
        document: &ReadonlyDocument,
    ) -> Self {
        let needs_platform =
            intent.carries_platform_coordinates(document.core().composition().is_some());
        let selection = (!matches!(intent, InputIntent::Select(_)))
            .then(|| document.core().current_selection());
        let mut input = Self::new(intent, now_millis);
        if needs_platform {
            input.platform = Some(Box::new(PlatformInputOrigin {
                view: view.clone(),
                selection,
            }));
        }
        input
    }

    /// 平台坐标始终在接收时的映射中消费；普通无范围键入只接受非组合逻辑选区。
    fn checked_view<'a>(
        &'a self,
        current_view: &'a InputView,
        identity: &InputIdentity,
        current: &CurrentSnapshot,
        document: &ReadonlyDocument,
    ) -> Option<&'a InputView> {
        let view = match &self.platform {
            Some(origin) => {
                if origin
                    .selection
                    .is_some_and(|selection| selection != document.core().current_selection())
                {
                    return None;
                }
                &origin.view
            }
            None => {
                // 缺来源的显式平台坐标不能因调用者漏捕获而获得重绑资格。
                if self
                    .intent
                    .carries_platform_coordinates(document.core().composition().is_some())
                {
                    return None;
                }
                current_view
            }
        };
        view.active(identity, current, document.core().mode())?;
        Some(view)
    }

    fn step(
        &self,
        view: &InputView,
        identity: &InputIdentity,
        current: &CurrentSnapshot,
        document: &mut ReadonlyDocument,
    ) -> InputStep {
        let Some(view) = self.checked_view(view, identity, current, document) else {
            return InputStep::StalePlatformOrigin;
        };
        view.step(&self.intent, identity, current, document, self.now_millis)
    }

    fn platform_is_current(&self, document: &mut ReadonlyDocument) -> bool {
        let Some(origin) = &self.platform else {
            return true;
        };
        let Some((identity, current)) = InputView::current(document) else {
            return false;
        };
        self.checked_view(&origin.view, &identity, &current, document)
            .is_some()
    }

    /// 仅成功的自身封口可续用触发回调；发布已复验冻结身份，内容并未再次变化。
    /// 此处再核对源码站点、模式和方向选区，不给其它排队回调更新来源。
    /// 携带来源的封口触发只可能是 Mark/组合 Replace（Select 走同步应用，
    /// 不产生封口 job），因此 `origin.selection` 必为 Some。
    fn after_own_seal(
        &mut self,
        frame: Option<&InputFrame>,
        document: &mut ReadonlyDocument,
    ) -> bool {
        let Some(origin) = &mut self.platform else {
            return true;
        };
        let Some(view) = frame
            .and_then(|frame| frame.active.try_borrow().ok())
            .and_then(|active| active.as_ref().cloned())
        else {
            return false;
        };
        if view.site.mode != origin.view.site.mode
            || origin.selection != Some(document.core().current_selection())
        {
            return false;
        }
        let Some((identity, current)) = InputView::current(document) else {
            return false;
        };
        if view
            .active(&identity, &current, document.core().mode())
            .is_none()
        {
            return false;
        }
        if view.site.source != origin.view.site.source {
            if frame.and_then(|frame| frame.heading_origin.as_ref()) != Some(&origin.view.identity)
            {
                return false;
            }
            // step 在封口前已经校验替换范围等于当前选区。只给这一个触发键按新投影
            // 重新映射同一源选区，排队的旧平台范围仍由 checked_view 拒绝。
            let (InputIntent::Mark(range, ..) | InputIntent::Replace(range, _)) = &mut self.intent
            else {
                return false;
            };
            if range.is_some() {
                let Some(units) = view
                    .bound(&identity)
                    .and_then(|bound| bound.utf16_from_source_selection(current.selection()).ok())
                else {
                    return false;
                };
                *range = Some(units.code_unit_range());
            }
        }
        origin.view = view;
        true
    }
}

/// 立即执行，或已在等待队列中（含合并）。
pub(super) enum InputSubmission {
    Now(ScheduledInput),
    Queued,
}

/// 同一个在途输入 job 的类别。
enum ActiveInput {
    /// job 自身提交该意图；发布后不重放。
    Direct(ScheduledInput),
    /// 封口 job；发布成功后把触发意图放回队首重放。
    Seal(ScheduledInput),
}

impl ActiveInput {
    fn input(&self) -> &ScheduledInput {
        match self {
            Self::Direct(input) | Self::Seal(input) => input,
        }
    }

    fn into_input(self) -> ScheduledInput {
        match self {
            Self::Direct(input) | Self::Seal(input) => input,
        }
    }

    fn is_seal(&self) -> bool {
        matches!(self, Self::Seal(_))
    }

    /// 标记该输入已重试过；后续失败不得再次重试。
    fn mark_retried(&mut self) {
        match self {
            Self::Direct(input) | Self::Seal(input) => input.retried = true,
        }
    }
}

/// 后台失败后的恢复动作；由纯判定给出，窗口薄壳只负责执行。
enum Recovery {
    /// 在同一最新状态上重试一次；判定时已标记为已重试。
    Retry,
    /// 同步退化：先应用触发意图，再按序应用等待队列。
    SyncFallback,
    /// 平台来源已失效：只丢弃该条触发输入，排水继续消费语义队列。
    DropStaleOrigin,
    /// 放弃活动输入并清空等待队列。
    Clear,
}

/// 单条失败输入的处置；失效的平台输入只丢弃自身，等待队列继续正常排水。
enum FailureAction {
    Retry(ActiveInput),
    SyncApply(ActiveInput),
    DropStaleOrigin,
    Clear { document_gone: bool },
}

/// 薄壳观察到的失败场景；把窗口状态映射为纯输入，判定本身不依赖 GPUI。
#[derive(Clone, Copy)]
enum InputFailure {
    /// 文档仍在，后台 job 或重试失败。
    OpenDocument,
    /// 文档已关闭或替换；结果只丢弃。
    DocumentGone,
}

/// 不依赖 GPUI 的输入调度：至多一个在途 job，其余有序等待。
///
/// 顺序、连续同向删除合并与封口重放都在这里完成；窗口层只做 spawn/update_in 薄壳。
/// 无头测试可直接驱动本类型，不需要窗口或平台输入栈。
pub(super) struct InputScheduler {
    document: Option<DocumentId>,
    active: Option<ActiveInput>,
    retarget: Option<retarget::PendingRetarget>,
    pending: VecDeque<ScheduledInput>,
}

impl InputScheduler {
    pub(super) fn new() -> Self {
        Self {
            document: None,
            active: None,
            retarget: None,
            pending: VecDeque::new(),
        }
    }

    /// 先登记文档身份；关闭或替换后到达的输入不得进入新文档队列。
    pub(super) fn submit(
        &mut self,
        document: &DocumentId,
        input: ScheduledInput,
    ) -> InputSubmission {
        if self.document.as_ref() != Some(document) {
            self.document = Some(document.clone());
            self.clear();
        }
        if !self.is_active() && self.pending.is_empty() {
            return InputSubmission::Now(input);
        }
        self.enqueue(input);
        InputSubmission::Queued
    }

    fn enqueue(&mut self, input: ScheduledInput) {
        let merged = match self.pending.back_mut() {
            Some(back) => match (&mut back.intent, &input.intent) {
                (
                    InputIntent::Delete {
                        forward: back_forward,
                        count: back_count,
                    },
                    InputIntent::Delete { forward, count },
                ) if *back_forward == *forward => {
                    *back_count = back_count.saturating_add(*count);
                    back.now_millis = input.now_millis;
                    true
                }
                _ => false,
            },
            None => false,
        };
        if !merged {
            self.pending.push_back(input);
        }
    }

    /// 关闭推进与延迟唤醒共用屏障，包含切块、排队按键和尚未交还的组合。
    pub(super) fn close_flow_input_busy(&self, state: &super::NativeOpenCoordinator) -> bool {
        self.is_active()
            || self.has_pending()
            || state
                .session()
                .and_then(|session| session.document())
                .is_some_and(|document| document.core().composition().is_some())
    }

    fn close_wakeup_ready(&self, state: &super::NativeOpenCoordinator, owner: &DocumentId) -> bool {
        state.close_flow_active()
            && state.close_flow_prompt().is_none()
            && state
                .session()
                .and_then(|session| session.document())
                .is_some_and(|document| document.core().document_id() == owner)
            && !self.close_flow_input_busy(state)
    }

    fn discard_retarget_queue(&mut self) -> bool {
        let dropped = self.has_pending();
        self.pending.clear();
        dropped
    }

    pub(super) fn start_direct(&mut self, input: ScheduledInput) {
        self.active = Some(ActiveInput::Direct(input));
    }

    pub(super) fn start_seal(&mut self, input: ScheduledInput) {
        self.active = Some(ActiveInput::Seal(input));
    }

    fn take_active(&mut self) -> Option<ActiveInput> {
        self.active.take()
    }

    /// 失败后的纯恢复判定：先重试一次；再失败时封口退化、其余清空。
    ///
    /// `Retry` 会先把活动输入标记为已重试，薄壳按意图重新执行即可；
    /// `Clear` 会清空等待队列，薄壳只负责反馈；`SyncFallback` 保留队列供同步应用。
    fn on_failure(
        &mut self,
        active: &mut ActiveInput,
        scene: InputFailure,
        platform_current: bool,
    ) -> Recovery {
        if matches!(scene, InputFailure::DocumentGone) {
            self.pending.clear();
            return Recovery::Clear;
        }
        // 平台来源失效不给重试放宽身份：丢弃该条，语义队列保留待排水。
        if !platform_current {
            return Recovery::DropStaleOrigin;
        }
        if !active.input().retried {
            active.mark_retried();
            return Recovery::Retry;
        }
        match active {
            ActiveInput::Seal(_) => Recovery::SyncFallback,
            ActiveInput::Direct(_) => {
                self.pending.clear();
                Recovery::Clear
            }
        }
    }

    pub(super) fn take_pending(&mut self) -> Option<ScheduledInput> {
        self.pending.pop_front()
    }

    pub(super) fn requeue_front(&mut self, input: ScheduledInput) {
        self.pending.push_front(input);
    }

    pub(super) fn clear(&mut self) {
        self.active = None;
        self.retarget = None;
        self.pending.clear();
    }

    pub(super) fn is_active(&self) -> bool {
        self.retarget.is_some() || self.active.is_some()
    }

    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn document(&self) -> Option<&DocumentId> {
        self.document.as_ref()
    }

    #[cfg(test)]
    pub(super) fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// 判定失败输入的处置。来源失效时保留队列，由窗口用最新输入帧逐条排水。
    fn plan_failure_recovery(
        &mut self,
        mut active: ActiveInput,
        scene: InputFailure,
        platform_current: bool,
    ) -> FailureAction {
        match self.on_failure(&mut active, scene, platform_current) {
            Recovery::Retry => FailureAction::Retry(active),
            Recovery::SyncFallback => FailureAction::SyncApply(active),
            Recovery::DropStaleOrigin => FailureAction::DropStaleOrigin,
            Recovery::Clear => FailureAction::Clear {
                document_gone: matches!(scene, InputFailure::DocumentGone),
            },
        }
    }
}

/// 平台可在 setMarkedText 返回时立即查询，还没有新字形。只交接未变前缀的
/// 插入点，按新组合范围复验，不借用旧字形做命中、选区或写入。
struct MarkAnchor {
    marked: aline_markdown::Utf16Range,
    bounds: Bounds<Pixels>,
}

impl MarkAnchor {
    fn bounds_for(&self, query: &aline_markdown::Utf16Range) -> Option<Bounds<Pixels>> {
        let range = query.code_unit_range();
        let marked = self.marked.code_unit_range();
        (self.marked.projection_id() == query.projection_id()
            && range.start == marked.start
            && range.end <= marked.end)
            .then_some(self.bounds)
    }
}

struct InputGeometry {
    mark_anchor: Option<MarkAnchor>,
    projection: ProjectionId,
    bounds: Bounds<Pixels>,
    layout: PreparedLayout,
    line_height: f32,
    viewport: gpui::Size<Pixels>,
    scale: u32,
}

#[derive(Clone)]
pub(super) struct InputFrame {
    // 即使派生投影失效或已清除，迟到的平台回调仍属于注册它的文档。
    owner: DocumentId,
    // 仅封口发布到下一次重绘期间存在，证明旧处理器与新正文输入帧的关系。
    heading_origin: Option<InputIdentity>,
    active: Rc<RefCell<Option<InputView>>>,
}

/// 输入行与阅读行共享的实际文本几何；只读投影和布局来自同一次 render。
/// 窗口弱引用只用于复验身份，不保活文档，也不拥有第二个滚动状态。
pub(super) struct InputRowLayout {
    pub(super) spacing: (f32, f32),
    pub(super) projection: Projection,
    pub(super) prepared: PreparedLayout,
    pub(super) text_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    identity: InputIdentity,
    host: WeakEntity<NativeDocumentWindow>,
}

fn input_geometry_owner_matches(identity: &InputIdentity, document: &ReadonlyDocument) -> bool {
    let core = document.core();
    core.is_document_alive()
        && identity.document_id() == core.document_id()
        && identity.working_version() == core.version()
        && identity.parse_config_generation() == core.parse_config_generation()
}

fn input_geometry_matches(identity: &InputIdentity, document: &ReadonlyDocument) -> bool {
    input_geometry_owner_matches(identity, document)
        && identity.request_id() == document.core().derived_request_id()
}

fn input_viewport_anchor_matches(identity: &InputIdentity, document: &ReadonlyDocument) -> bool {
    input_geometry_owner_matches(identity, document)
        && identity.snapshot_id() == document.parsed().snapshot().id()
}

impl InputRowLayout {
    /// 探针核对实际输入行的文档、工作版本及派生请求，不重新申请输入身份。
    pub(super) fn matches_current_input(&self, document: &ReadonlyDocument) -> bool {
        input_geometry_matches(&self.identity, document)
    }

    /// 关块会使输入回调失效；字节和快照仍相同时，旧几何可以换算只读滚动锚点。
    pub(super) fn matches_viewport_anchor(&self, document: &ReadonlyDocument) -> bool {
        input_viewport_anchor_matches(&self.identity, document)
    }

    pub(super) fn is_current(&self, cx: &App) -> bool {
        self.host
            .read_with(cx, |host, _| {
                host.state
                    .session()
                    .and_then(|session| session.document())
                    .is_some_and(|document| input_geometry_matches(&self.identity, document))
            })
            .unwrap_or(false)
    }
}

impl InputFrame {
    fn new(view: InputView) -> Self {
        Self {
            owner: view.identity.document_id().clone(),
            heading_origin: None,
            active: Rc::new(RefCell::new(Some(view))),
        }
    }

    fn recovery_for(&self, document: &mut ReadonlyDocument, intent: &InputIntent) -> InputRecovery {
        if &self.owner != document.core().document_id() {
            return InputRecovery::Reject;
        }
        let composing = document.core().composition().is_some();
        input_recovery(self.accepts(document), composing, intent)
    }

    /// 旧平台帧不得发布或清除另一文档的正文输入站点。
    fn rebind_source_site(
        &self,
        document: &mut ReadonlyDocument,
        source_input_site: &mut Option<SourceInputSite>,
    ) -> bool {
        if &self.owner != document.core().document_id() {
            return false;
        }
        let rebound = self.rebind(document);
        *source_input_site = self.source_site();
        rebound
    }

    /// 在最新快照上重建帧内局部投影；没有可重建站点或站点失效时清空该帧。
    ///
    /// 显式命令不经过调度：在途 job 因命令过期后，重试与同步退化取帧前都依赖
    /// 本方法把旧投影换到当前身份与选区，而不是直接判为不可消费。
    fn rebind(&self, document: &mut ReadonlyDocument) -> bool {
        let Ok(mut active) = self.active.try_borrow_mut() else {
            return false;
        };
        let view = active.take().and_then(|previous| {
            if previous.identity.document_id() != document.core().document_id() {
                return None;
            }
            let site = previous.site.rebound(document)?;
            InputView::new(document, site)
        });
        *active = view;
        active.is_some()
    }

    /// 清空帧内视图；之后只能由重新渲染或显式重建恢复。
    pub(super) fn clear(&self) {
        if let Ok(mut active) = self.active.try_borrow_mut() {
            *active = None;
        }
    }

    pub(super) fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.active, &other.active)
    }

    /// 当前 Source 绑定；供列表延迟重建与输入行命中复用。
    pub(super) fn source_site(&self) -> Option<SourceInputSite> {
        let active = self.active.try_borrow().ok()?;
        let view = active.as_ref()?;
        (view.site.mode == EditorMode::Source || view.site.cell.is_some() || view.site.blank).then(
            || SourceInputSite {
                identity: view.identity.clone(),
                site: view.site.clone(),
            },
        )
    }

    /// 帧内视图是否仍能消费当前文档状态；显式命令推进版本或移动选区后为 false。
    fn accepts(&self, document: &mut ReadonlyDocument) -> bool {
        let Ok(active) = self.active.try_borrow() else {
            return false;
        };
        let Some(view) = active.as_ref() else {
            return false;
        };
        let Some((identity, current)) = InputView::current(document) else {
            return false;
        };
        view.active(&identity, &current, document.core().mode())
            .is_some()
    }
}

struct DocumentInput {
    host: WeakEntity<NativeDocumentWindow>,
    focus: FocusHandle,
    view: InputFrame,
    geometry: Option<InputGeometry>,
    settlement_only: bool,
}

/// 组合活动时保留离屏输入帧；否则释放，避免组合预览与输入绑定滞留。
fn composing_frame(frame: Option<&InputFrame>, composing: bool) -> Option<InputFrame> {
    match frame {
        Some(frame) => composing.then(|| frame.clone()),
        None => None,
    }
}

impl DocumentInput {
    fn with_current<T>(
        &self,
        window: &Window,
        cx: &mut App,
        query: impl FnOnce(
            &InputView,
            &BoundInputCoordinates<'_>,
            &CurrentSnapshot,
            &ReadonlyDocument,
        ) -> Option<T>,
    ) -> Option<T> {
        if !self.focus.is_focused(window) {
            return None;
        }
        let active = self.view.active.try_borrow().ok()?;
        let view = active.as_ref()?;
        self.host
            .update(cx, |host, _| {
                let access = host.frame_access(&self.view, window);
                if !access.registers() || (self.settlement_only && access != BodyAccess::Settling) {
                    return None;
                }
                let document = host
                    .state
                    .session_mut()
                    .and_then(|session| session.document_mut())?;
                let (identity, current) = InputView::current(document)?;
                let bound = view.active(&identity, &current, document.core().mode())?;
                query(view, &bound, &current, document)
            })
            .ok()
            .flatten()
    }

    fn apply(&mut self, intent: InputIntent, window: &Window, cx: &mut App) {
        if self.focus.is_focused(window) {
            let _ = self.host.update(cx, |host, cx| {
                let access = host.frame_access(&self.view, window);
                let heading = !self.settlement_only
                    && host.body_access(window) == BodyAccess::Live
                    && host
                        .input_frame
                        .as_ref()
                        .is_some_and(|next| next.continues_heading(&self.view))
                    && !intent.carries_platform_coordinates(false);
                if (access.allows(&intent)
                    && (!self.settlement_only || access == BodyAccess::Settling))
                    || heading
                {
                    host.apply_native_input(&self.view, intent, window, cx);
                }
            });
        }
    }
}

impl NativeDocumentWindow {
    /// 已接收但尚未结算的正文输入须先发布，再允许关闭或替换。
    pub(super) fn has_unsettled_input(&self) -> bool {
        self.input_scheduler.is_active() || self.input_scheduler.has_pending()
    }

    pub(super) fn document_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.alt
            || modifiers.platform
            || modifiers.control
            || modifiers.function
            || self.body_access(window) != BodyAccess::Live
        {
            return;
        }
        if self.markdown_key(&event.keystroke.key, modifiers.shift, window, cx) {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        let intent = match event.keystroke.key.as_str() {
            "enter" => InputIntent::LineBreak,
            "backspace" => InputIntent::Delete {
                forward: false,
                count: 1,
            },
            "delete" => InputIntent::Delete {
                forward: true,
                count: 1,
            },
            "left" => InputIntent::Move {
                forward: false,
                extend: modifiers.shift,
            },
            "right" => InputIntent::Move {
                forward: true,
                extend: modifiers.shift,
            },
            _ => return,
        };
        if let Some(frame) = self.input_frame.clone()
            && self.apply_native_input(&frame, intent, window, cx)
        {
            cx.stop_propagation();
        }
    }

    /// 提交一次输入意图：空闲时立即执行，在途时入队（连续同向删除合并）。
    ///
    /// 显式命令可能先推进版本或移动选区而使帧失效；只携带语义的意图先按最新
    /// 状态重建再提交，携带平台坐标的意图（Select/Mark/带范围 Replace，及组合期
    /// 无范围 Replace）按过期回调静默拒收：不重建、不提交、不设反馈，保留现有
    /// 上下文，避免旧坐标按新投影解释。非组合的无范围 Replace 只表达当前选区
    /// 键入，与排水路径同口径按语义重绑。语义意图无法重建时不再静默忽略：
    /// 文档仍在且可编辑时反馈 `document.input_dropped`，关闭或只读时按 D3.6 不反馈。
    fn apply_native_input(
        &mut self,
        frame: &InputFrame,
        intent: InputIntent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            return false;
        };
        // 旧处理器可能在下一帧绘制前收到后续语义键。显式平台坐标始终留在原帧。
        let continued = self
            .input_frame
            .as_ref()
            .filter(|next| {
                !intent.carries_platform_coordinates(document.core().composition().is_some())
                    && next.continues_heading(frame)
                    && next.accepts(document)
            })
            .cloned();
        let frame = continued.as_ref().unwrap_or(frame);
        match frame.recovery_for(document, &intent) {
            InputRecovery::Proceed => {}
            // 平台坐标只对其注册帧有效；命令推进版本后必须拒收。
            InputRecovery::Reject => return false,
            InputRecovery::Rebind => {
                if !self.rebind_frame(frame) {
                    if self
                        .state
                        .session()
                        .and_then(|session| session.document())
                        .is_some_and(ReadonlyDocument::is_editable)
                    {
                        self.publish_feedback("document.input_dropped", cx);
                        cx.notify();
                    }
                    return false;
                }
            }
        }
        let now_millis = self.input_millis();
        let (document, input) = {
            let Ok(active) = frame.active.try_borrow() else {
                return false;
            };
            let Some(view) = active.as_ref() else {
                return false;
            };
            let Some(document) = self.state.session().and_then(|session| session.document()) else {
                return false;
            };
            (
                document.core().document_id().clone(),
                ScheduledInput::capture(intent, now_millis, view, document),
            )
        };
        match self.input_scheduler.submit(&document, input) {
            InputSubmission::Queued => true,
            InputSubmission::Now(input) => !matches!(
                self.execute_step(frame, input, window, cx),
                InputExecution::Inactive
            ),
        }
    }

    /// 主线程执行一次已登记输入；准备、同步应用或启动后台 job。
    fn execute_step(
        &mut self,
        frame: &InputFrame,
        input: ScheduledInput,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> InputExecution {
        if matches!(&input.intent, InputIntent::Escape) {
            return self.execute_escape(input, window, cx);
        }
        let step = {
            let Ok(active) = frame.active.try_borrow() else {
                return InputExecution::Inactive;
            };
            let Some(view) = active.as_ref() else {
                return InputExecution::Inactive;
            };
            let Some(document) = self
                .state
                .session_mut()
                .and_then(|session| session.document_mut())
            else {
                return InputExecution::Inactive;
            };
            let Some((identity, current)) = InputView::current(document) else {
                return InputExecution::Inactive;
            };
            let mode = document.core().mode();
            if view.active(&identity, &current, mode).is_none() {
                return InputExecution::Inactive;
            }
            input.step(view, &identity, &current, document)
        };
        match step {
            InputStep::Applied {
                changed,
                composition,
            } => {
                self.settle_after_input(
                    Some(frame),
                    changed,
                    composition,
                    RefreshScroll::RevealSelection,
                    window,
                    cx,
                );
                if self.input_scheduler.has_pending()
                    && let Some(document) =
                        self.state.session().and_then(|session| session.document())
                {
                    self.input_scheduler
                        .advance_heading_mark(&input, frame, document);
                }
                InputExecution::Applied
            }
            InputStep::Recovered {
                changed,
                composition,
            } => {
                self.settle_after_input(
                    Some(frame),
                    changed,
                    composition,
                    RefreshScroll::RevealSelection,
                    window,
                    cx,
                );
                self.publish_feedback("document.input_applied_after_failure", cx);
                cx.notify();
                InputExecution::Applied
            }
            InputStep::Prepared(job) => {
                self.input_scheduler.start_direct(input);
                self.start_input_job(job, window, cx);
                InputExecution::Started
            }
            InputStep::Sealed(job) => {
                self.input_scheduler.start_seal(input);
                self.start_input_job(job, window, cx);
                InputExecution::Started
            }
            // 接收时来源已失效：只拒收该条，保留上下文与后面的语义按键。
            // 核心受检入口的 StaleResult 不在此列，仍按编辑拒绝反馈。
            InputStep::StalePlatformOrigin => InputExecution::Rejected,
            InputStep::Rejected(error) => {
                self.show_edit_refusal(error, cx);
                cx.notify();
                InputExecution::Rejected
            }
            InputStep::Inactive => InputExecution::Inactive,
        }
    }

    /// Escape 冻结「提交待定组 → 关闭块」后转后台；发布段不再解析。
    fn execute_escape(
        &mut self,
        input: ScheduledInput,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> InputExecution {
        let prepared = {
            let Some(document) = self
                .state
                .session_mut()
                .and_then(|session| session.document_mut())
            else {
                self.input_scheduler.clear();
                return InputExecution::Inactive;
            };
            match document.input_identity() {
                Ok(identity) => document
                    .edit_core()
                    .and_then(|core| core.prepare_native_close(&identity, input.now_millis)),
                Err(error) => Err(error),
            }
        };
        match prepared {
            Ok(job) => {
                self.input_scheduler.start_direct(input);
                self.start_input_job(job, window, cx);
                InputExecution::Started
            }
            Err(error) => {
                self.show_edit_refusal(error, cx);
                cx.notify();
                InputExecution::Rejected
            }
        }
    }

    /// 把冻结好的输入 job 交给后台执行器；结果回到主线程发布。
    fn start_input_job(&mut self, job: NativeInputJob, window: &Window, cx: &mut Context<Self>) {
        let limits = self
            .state
            .session()
            .and_then(|session| session.document())
            .map(ReadonlyDocument::reader_limits);
        self.dispatch_native_input(
            window,
            cx,
            async move {
                let prepared = job.run()?;
                let reader = heading::HeadingReader::prepare(
                    &prepared,
                    limits.ok_or(DocError::ClosedTarget)?,
                );
                Ok((prepared, reader.transpose()))
            },
            Self::finish_input_job,
        );
    }

    /// 原生输入与串行验证共用同一后台执行、弱窗口回送和任务槽。
    /// 探针只能在调度器无真实输入时进入，不制造键盘意图或改变生产重试行为。
    pub(super) fn dispatch_native_input<T: Send + 'static>(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        work: impl Future<Output = T> + Send + 'static,
        finish: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let ticket = self.input_scheduler.retarget_ticket();
        let task = cx.background_executor().spawn(work);
        self.input_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                if ticket.is_some_and(|ticket| ticket.upgrade().is_none()) {
                    return;
                }
                this.input_task = None;
                finish(this, result, window, cx);
            });
        }));
    }

    /// 只接受当前可见且仍能处理输入的源码行，不能用窗口之外创建的绑定代替。
    pub(super) fn probe_source_ready(&mut self) -> bool {
        self.input_frame
            .clone()
            .is_some_and(|frame| frame.source_site().is_some() && self.frame_accepts(&frame))
    }

    pub(super) fn settle_probe_source_draft(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(frame) = self.input_frame.clone() else {
            return false;
        };
        self.settle_after_input(
            Some(&frame),
            true,
            None,
            RefreshScroll::KeepViewport,
            window,
            cx,
        );
        self.frame_accepts(&frame) && self.source_input_site.is_some()
    }

    /// 已观测到准备和采纳边界后，执行与普通输入相同的刷新、重绑和通知。
    pub(super) fn settle_probe_seal(&mut self, window: &Window, cx: &mut Context<Self>) {
        let frame = self.active_input_frame();
        self.settle_after_input(
            frame.as_ref(),
            true,
            None,
            RefreshScroll::KeepViewport,
            window,
            cx,
        );
    }

    /// 后台结果发布：独立输入就地结束，封口则重放触发意图并继续排水。
    fn finish_input_job(
        &mut self,
        result: Result<(PreparedNativeInput, heading::ReaderResult), DocError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.input_scheduler.take_active() else {
            return;
        };
        let document = self
            .state
            .session()
            .and_then(|session| session.document())
            .map(|document| document.core().document_id().clone());
        if document.as_ref() != self.input_scheduler.document() {
            // 文档已关闭或替换；旧结果不得进入新文档。
            self.input_scheduler.clear();
            return;
        }
        if matches!(active.input().intent, InputIntent::Escape) {
            match result {
                Ok((prepared, _)) => match self.publish_native(prepared) {
                    Ok(_) => self.finish_escape(window, cx),
                    Err(error) => self.retry_or_fallback(active, error, window, cx),
                },
                Err(error) => self.retry_or_fallback(active, error, window, cx),
            }
            self.defer_close_after_input(window, cx);
            return;
        }
        let settled = match result {
            Ok((prepared, None)) => self.publish_native(prepared),
            Ok((prepared, Some(reader))) => {
                // 旧标题已撤销、选区变动或新行无法布局时，不把等待键退化重放到标题上。
                match reader
                    .and_then(|reader| self.publish_heading_reader(reader, prepared, window, cx))
                {
                    Ok(outcome) => Ok(outcome),
                    Err(error) => {
                        self.input_scheduler.clear();
                        self.show_edit_refusal(error, cx);
                        self.defer_close_after_input(window, cx);
                        return;
                    }
                }
            }
            Err(error) => Err(error),
        };
        match settled {
            Ok((changed, was_composing, is_composing)) => {
                let composition =
                    composition_end(&active.input().intent, was_composing, is_composing);
                let frame = self.active_input_frame();
                let scroll =
                    if active.is_seal() || matches!(active.input().intent, InputIntent::Seal) {
                        RefreshScroll::KeepViewport
                    } else {
                        RefreshScroll::RevealSelection
                    };
                let mut dropped_trigger = false;
                if active.is_seal() {
                    let mut input = active.into_input();
                    let continued = self
                        .state
                        .session_mut()
                        .and_then(|session| session.document_mut())
                        .is_some_and(|document| input.after_own_seal(frame.as_ref(), document));
                    if continued {
                        self.input_scheduler.requeue_front(input);
                    } else {
                        dropped_trigger = true;
                    }
                }
                self.settle_after_input(frame.as_ref(), changed, composition, scroll, window, cx);
                self.drain_inputs(window, cx);
                if dropped_trigger {
                    self.publish_feedback("document.input_dropped", cx);
                    cx.notify();
                }
            }
            Err(error) => {
                self.retry_or_fallback(active, error, window, cx);
                self.defer_close_after_input(window, cx);
            }
        }
    }

    /// 在最新文档状态上发布后台结果；返回版本是否变化及发布前后的组合状态。
    pub(super) fn publish_native(
        &mut self,
        prepared: PreparedNativeInput,
    ) -> Result<(bool, bool, bool), DocError> {
        let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            return Err(DocError::ClosedTarget);
        };
        let before = document.core().version();
        let was_composing = document.core().composition().is_some();
        document.edit_core()?.publish_native_input(prepared)?;
        Ok((
            document.core().version() != before,
            was_composing,
            document.core().composition().is_some(),
        ))
    }

    /// 发布或同步应用后的统一收尾：刷新、重绑、组合帧、保存等待与通知。
    fn settle_after_input(
        &mut self,
        frame: Option<&InputFrame>,
        changed: bool,
        composition: Option<PublicationOutcome>,
        scroll: RefreshScroll,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // 输入结算只清输入类反馈；保存/冲突/关闭提示保留到用户处理。
        if self.state.feedback.is_some_and(input_feedback_cleared) {
            self.publish_feedback_opt(None, cx);
        }
        if changed {
            self.refresh_find(cx);
            // 待定组可跨原行展开。输入仍用原虚拟行的绑定，封口再采纳新列表。
            let has_draft = self
                .state
                .session()
                .and_then(|session| session.document())
                .is_some_and(|document| document.core().open_block_draft().is_some());
            if !has_draft {
                if frame
                    .and_then(InputFrame::source_site)
                    .is_some_and(|site| site.site.missing_cell().is_some())
                {
                    self.visual_input_restore = self
                        .state
                        .session()
                        .and_then(|session| session.document())
                        .filter(|document| {
                            document.core().mode() == EditorMode::Visual
                                && !document.core().has_open_block()
                        })
                        .map(super::edit_actions::VisualInputRestore::new);
                }
                if !self
                    .state
                    .session()
                    .and_then(|session| session.document())
                    .is_some_and(ReadonlyDocument::is_parse_current)
                {
                    // 平台可在失活通知之前就确认组合，不能只看回执到达时的激活状态。
                    let scroll = if composition.is_some() || !window.is_window_active() {
                        RefreshScroll::KeepViewport
                    } else {
                        scroll
                    };
                    self.refresh_document(window, cx, None, scroll);
                }
            }
            if let Some(frame) = frame {
                self.rebind_frame(frame);
            }
        }
        // 每次输入结算都重新布防自动保存；组合结束/取消可能 changed == false，
        // 也必须靠本次结算恢复 1 秒计时。
        self.note_document_activity(window, cx);
        self.refresh_composing_input_frame(frame);
        if let Some(outcome) = composition {
            self.finish_export_wait(outcome, window, cx);
        }
        // 组合自然结束后立即以该结束结果结算组合期保存等待并继续原保存意图。
        // 组合仍活动时 `composition` 必为 None，这里不会误结算。
        if let Some(outcome) = composition
            && self.state.save_waiting()
        {
            match self
                .state
                .finish_save_wait_intent(outcome, self.input_millis())
            {
                Some(intent @ (SaveIntent::Save(_) | SaveIntent::Migrate(_))) => {
                    // 结算入口只持有 `&Window`；保存分派在事件结束后取可变窗口执行。
                    let weak = cx.entity().downgrade();
                    window.defer(cx, move |window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.run_save_intent(intent, window, cx);
                        });
                    });
                }
                Some(SaveIntent::ChooseTarget(kind)) => {
                    if let Some(request) = self.state.ready_target() {
                        let weak = cx.entity().downgrade();
                        window.defer(cx, move |window, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                if this.state.ready_target_matches(&request) {
                                    this.begin_target_dialog(kind, window, cx);
                                }
                            });
                        });
                    }
                }
                // 等待已由协调器按拒绝/取消路径结算，保留其反馈。
                None => {}
            }
        }
        // 关闭保存进行期间的新编辑必须让序列在写盘结算后重新询问，不能直接丢弃。
        if changed
            && let Some((tab, owner, true)) = self.state.close_flow_pending_save()
            && owner == self.state.owner()
        {
            self.state.close_flow_edited(tab);
        }
        self.defer_close_after_input(window, cx);
        cx.notify();
    }

    /// 排水可能启动后续任务，回调真正执行时再核对文档归属与输入屏障。
    fn defer_close_after_input(&self, window: &Window, cx: &mut Context<Self>) {
        if !self.state.close_flow_active() {
            return;
        }
        let Some(owner) = self
            .state
            .session()
            .and_then(|session| session.document())
            .map(|document| document.core().document_id().clone())
        else {
            return;
        };
        let weak = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let _ = weak.update(cx, |this, cx| {
                if this.input_scheduler.close_wakeup_ready(&this.state, &owner) {
                    this.pump_close_flow(window, cx);
                }
            });
        });
    }

    /// 按当前组合状态同步离屏输入帧；组合结束即释放，避免预览滞留。
    fn refresh_composing_input_frame(&mut self, frame: Option<&InputFrame>) {
        let composing = self
            .state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| document.core().composition().is_some());
        self.composing_input_frame = composing_frame(frame, composing);
    }

    /// 在最新快照上重建局部投影；失败时清空该帧（视图已失效）。
    fn rebind_frame(&mut self, frame: &InputFrame) -> bool {
        self.state
            .session_mut()
            .and_then(|session| session.document_mut())
            .is_some_and(|document| frame.rebind_source_site(document, &mut self.source_input_site))
    }

    /// 帧内视图是否仍能消费当前文档状态；显式命令推进版本或移动选区后为 false。
    fn frame_accepts(&mut self, frame: &InputFrame) -> bool {
        self.state
            .session_mut()
            .and_then(|session| session.document_mut())
            .is_some_and(|document| frame.accepts(document))
    }

    /// 当前可消费输入的帧；已有帧失效时先按最新状态重建，Source 列表延迟重建时从最近绑定恢复。
    fn active_input_frame(&mut self) -> Option<InputFrame> {
        if let Some(frame) = self.input_frame.clone() {
            // 显式命令可能已推进版本或移动选区；恢复前先重建，避免旧帧被判 Inactive。
            if self.frame_accepts(&frame) || self.rebind_frame(&frame) {
                return Some(frame);
            }
            return None;
        }
        let site = self.source_input_site.as_ref()?.site.clone();
        let document = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())?;
        let view = InputView::new(document, site)?;
        let frame = InputFrame::new(view);
        self.input_frame = Some(frame.clone());
        Some(frame)
    }

    /// 依次消费等待队列；遇到新的后台 job 即停，由发布收尾继续。
    fn drain_inputs(&mut self, window: &Window, cx: &mut Context<Self>) {
        loop {
            if self.input_scheduler.is_active() {
                return;
            }
            let Some(input) = self.input_scheduler.take_pending() else {
                return;
            };
            if matches!(input.intent, InputIntent::Seal) {
                if self.execute_focus_seal(input, window, cx) {
                    return;
                }
                continue;
            }
            let Some(frame) = self.active_input_frame() else {
                self.input_scheduler.clear();
                self.publish_feedback("document.input_dropped", cx);
                cx.notify();
                return;
            };
            match self.execute_step(&frame, input, window, cx) {
                InputExecution::Applied | InputExecution::Rejected => {}
                InputExecution::Started => return,
                InputExecution::Inactive => {
                    self.input_scheduler.clear();
                    self.publish_feedback("document.input_dropped", cx);
                    cx.notify();
                    return;
                }
            }
        }
    }

    /// 后台失败后的窗口薄壳：执行纯判定动作；重试未启动时按已重试状态继续判定。
    fn retry_or_fallback(
        &mut self,
        active: ActiveInput,
        error: DocError,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let scene = if self
            .state
            .session()
            .and_then(|session| session.document())
            .is_none()
        {
            InputFailure::DocumentGone
        } else {
            InputFailure::OpenDocument
        };
        let mut next = Some(active);
        while let Some(item) = next.take() {
            let had_pending = self.input_scheduler.has_pending();
            let platform_current = self
                .state
                .session_mut()
                .and_then(|session| session.document_mut())
                .is_some_and(|document| item.input().platform_is_current(document));
            let action = self
                .input_scheduler
                .plan_failure_recovery(item, scene, platform_current);
            match action {
                FailureAction::Retry(retry) => {
                    let escape = matches!(retry.input().intent, InputIntent::Escape);
                    let retried = retry.input().clone();
                    let started = if matches!(retried.intent, InputIntent::Seal) {
                        if !self.execute_focus_seal(retried, window, cx) {
                            self.drain_inputs(window, cx);
                        }
                        return;
                    } else if escape {
                        matches!(
                            self.execute_escape(retried, window, cx),
                            InputExecution::Started
                        )
                    } else {
                        match self.active_input_frame() {
                            Some(frame) => match self.execute_step(&frame, retried, window, cx) {
                                InputExecution::Started => true,
                                InputExecution::Applied => {
                                    self.drain_inputs(window, cx);
                                    true
                                }
                                InputExecution::Rejected | InputExecution::Inactive => false,
                            },
                            None => false,
                        }
                    };
                    if started {
                        return;
                    }
                    // 重试未启动：同一输入已标记重试，继续判定（不会再 Retry）。
                    next = Some(retry);
                }
                FailureAction::SyncApply(sync) => {
                    // D2b.5：仅此拒绝路径允许一次同步应用，保证触发键不丢。
                    let applied = self.replay_pending_sync(sync.into_input(), window, cx);
                    if !applied {
                        self.input_scheduler.clear();
                    }
                    self.publish_feedback(
                        if applied {
                            "document.input_applied_after_failure"
                        } else {
                            "document.input_dropped"
                        },
                        cx,
                    );
                    cx.notify();
                    return;
                }
                FailureAction::DropStaleOrigin => {
                    // 与排水路径同口径：静默丢弃该条，不设反馈。
                    self.drain_inputs(window, cx);
                    return;
                }
                FailureAction::Clear { document_gone } => {
                    if !document_gone {
                        if had_pending {
                            self.publish_feedback("document.input_dropped", cx);
                        } else {
                            self.show_edit_refusal(error, cx);
                        }
                        cx.notify();
                    }
                    return;
                }
            }
        }
    }

    /// 同步退化：先应用封口触发键，再按序应用队列；任一失败即停止并报告。
    ///
    /// 取帧同样经过 `active_input_frame` 的重建，避免显式命令作废投影后整队被判失效。
    fn replay_pending_sync(
        &mut self,
        first: ScheduledInput,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(frame) = self.active_input_frame() else {
            self.composing_input_frame = None;
            return false;
        };
        let mut next = Some(first);
        let applied = 'replay: loop {
            let input = match next.take() {
                Some(input) => input,
                None => match self.input_scheduler.take_pending() {
                    Some(input) => input,
                    None => break 'replay true,
                },
            };
            let changed = {
                let Ok(active) = frame.active.try_borrow() else {
                    break 'replay false;
                };
                let Some(view) = active.as_ref() else {
                    break 'replay false;
                };
                let Some(document) = self
                    .state
                    .session_mut()
                    .and_then(|session| session.document_mut())
                else {
                    break 'replay false;
                };
                let Some((identity, current)) = InputView::current(document) else {
                    break 'replay false;
                };
                if view
                    .active(&identity, &current, document.core().mode())
                    .is_none()
                {
                    break 'replay false;
                }
                let Some(view) = input.checked_view(view, &identity, &current, document) else {
                    // 旧平台坐标不执行同步退化；后续语义输入仍按序消费。
                    continue 'replay;
                };
                let before = document.core().version();
                if input
                    .intent
                    .apply(view, &current, document, input.now_millis)
                    .is_err()
                {
                    break 'replay false;
                }
                document.core().version() != before
            };
            if changed {
                self.refresh_find(cx);
                let has_draft = self
                    .state
                    .session()
                    .and_then(|session| session.document())
                    .is_some_and(|document| document.core().open_block_draft().is_some());
                if !has_draft {
                    self.refresh_after_edit(window, cx);
                }
                if !self.rebind_frame(&frame) {
                    break 'replay !self.input_scheduler.has_pending();
                }
            }
        };
        // 同步退化可能开始或结束组合；刷新离屏帧，避免组合预览滞留或缺失。
        self.refresh_composing_input_frame(Some(&frame));
        applied
    }

    /// Escape 发布后的收尾：关闭块会移除正文帧，必要时刷新列表。
    fn finish_escape(&mut self, window: &Window, cx: &mut Context<Self>) {
        let refresh = self
            .state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| !document.is_parse_current());
        self.input_frame = None;
        self.source_input_site = None;
        self.visual_input_restore = None;
        self.composing_input_frame = None;
        self.publish_feedback_opt(None, cx);
        if refresh {
            self.refresh_find(cx);
            self.refresh_after_edit(window, cx);
        }
        if self.input_scheduler.has_pending() {
            self.input_scheduler.clear();
            self.publish_feedback("document.input_dropped", cx);
        }
        cx.notify();
    }

    /// 正文换页时清除未完成输入；仍在后台的原文档只能保留受检的派生站点。
    pub(super) fn clear_input_state(&mut self) {
        self.wrap_preference = None;
        self.editor_focus = EditorFocus::default();
        self.suspend_source_input();
        self.input_scheduler.clear();
        self.input_task = None;
        self.input_frame = None;
        self.visual_input_restore = None;
        self.composing_input_frame = None;
    }

    pub(super) fn input_millis(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    pub(super) fn escape_document_input(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.body_access(window) != BodyAccess::Live {
            return false;
        }
        let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
            .filter(|document| document.is_editable() && document.core().has_open_block())
        else {
            return false;
        };
        let document = document.core().document_id().clone();
        let input = ScheduledInput::new(InputIntent::Escape, self.input_millis());
        match self.input_scheduler.submit(&document, input) {
            InputSubmission::Queued => {
                cx.notify();
                true
            }
            InputSubmission::Now(input) => {
                let _ = self.execute_escape(input, window, cx);
                true
            }
        }
    }

    pub(super) fn move_window_focus(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focus.is_focused(window)
            && self
                .state
                .session()
                .and_then(|session| session.document())
                .is_some_and(|doc| doc.core().composition().is_some())
        {
            self.publish_feedback("document.composition_pending", cx);
            cx.notify();
            return;
        }
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
    }

    pub(super) fn offscreen_input(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let frame = self.composing_input_frame.clone()?;
        let focus = self.focus.clone();
        let host = cx.entity().downgrade();
        Some(
            canvas(
                |_, _, _| (),
                move |_, (), window, cx| {
                    let access = host
                        .read_with(cx, |host, _| {
                            // 可见行负责候选窗几何，离屏兜底不能覆盖它的注册。
                            if host.input_frame.is_some() {
                                BodyAccess::Hidden
                            } else {
                                host.frame_access(&frame, window)
                            }
                        })
                        .unwrap_or(BodyAccess::Hidden);
                    if access.registers() {
                        window.handle_input(
                            &focus,
                            DocumentInput {
                                host,
                                focus: focus.clone(),
                                view: frame,
                                geometry: None,
                                settlement_only: access == BodyAccess::Settling,
                            },
                            cx,
                        );
                    }
                },
            )
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }
}

impl InputHandler for DocumentInput {
    fn selected_text_range(
        &mut self,
        _: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.with_current(window, cx, |_, bound, current, _| {
            Some(UTF16Selection {
                range: bound
                    .utf16_from_source_selection(current.selection())
                    .ok()?
                    .code_unit_range(),
                reversed: current.selection().is_reversed(),
            })
        })
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.with_current(window, cx, |_, bound, current, doc| {
            let selected = InputView::marked(doc, current)?;
            Some(
                bound
                    .utf16_from_source_selection(&selected)
                    .ok()?
                    .code_unit_range(),
            )
        })
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.with_current(window, cx, |_, bound, _, _| {
            let checked = bound.utf16_range(range.clone()).ok()?;
            let text = bound.text_for_range(&checked).ok()?.to_owned();
            // vendored GPUI 把该回填写入 `NSTextInputClient` 的
            // `attributedSubstring(forProposedRange:actualRange:)` 的 `actualRange`
            // （`vendor/gpui-pre-0.3.9/src/platform.rs:2255-2268` 的注释）；返回
            // 实际范围即请求范围是契约允许的实现。真实 IME 对「请求与返回不一致」
            // 的行为未取证，故不回填其他范围，也不据此声称已覆盖平台契约。
            *adjusted = Some(range);
            Some(text)
        })
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.apply(InputIntent::Replace(range, text.to_owned()), window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let before = self.with_current(window, cx, |_, bound, current, doc| {
            let prior = InputView::marked(doc, current);
            let selection = prior.as_ref().unwrap_or(current.selection());
            let units = bound
                .utf16_from_source_selection(selection)
                .ok()?
                .code_unit_range();
            Some((bound.projection().clone(), units.start))
        });
        let anchor = before.and_then(|(projection, start)| {
            let bounds = self.bounds_for_range(start..start, window, cx)?;
            Some((projection, start, bounds))
        });
        self.apply(
            InputIntent::Mark(range, text.to_owned(), selection),
            window,
            cx,
        );
        let next = anchor.and_then(|(previous, start, bounds)| {
            self.with_current(window, cx, |_, bound, current, doc| {
                let marked = bound
                    .utf16_from_source_selection(&InputView::marked(doc, current)?)
                    .ok()?;
                if marked.code_unit_range().start != start {
                    return None;
                }
                let old_end = previous
                    .drawn_from_utf16(&previous.utf16_offset(start).ok()?)
                    .ok()?;
                let prefix = bound
                    .text_for_range(&bound.utf16_range(0..start).ok()?)
                    .ok()?;
                (previous.drawn_text().get(..old_end.byte_offset()) == Some(prefix))
                    .then_some(MarkAnchor { marked, bounds })
            })
        });
        if let Some(geometry) = self.geometry.as_mut() {
            geometry.mark_anchor = next;
        }
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {
        // 当前 macOS 探针未观察到独立 unmark 的自然结果。保持组合等待平台明确替换。
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut App) {
        if let Some(text) = item.text() {
            self.apply(InputIntent::Paste(text), window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.with_current(window, cx, |view, bound, _, _| {
            let geometry = self.geometry.as_ref()?;
            if window.viewport_size() != geometry.viewport
                || window.scale_factor().to_bits() != geometry.scale
            {
                return None;
            }
            let checked = bound.utf16_range(range).ok()?;
            if view.coordinates.projection_id() != &geometry.projection {
                return geometry.mark_anchor.as_ref()?.bounds_for(&checked);
            }
            let drawn = bound.drawn_from_utf16(&checked).ok()?;
            let bytes = drawn.byte_range();
            let start = geometry.layout.position_for_index(bytes.start).ok()??;
            let end = geometry.layout.position_for_index(bytes.end).ok()??;
            let width = if start.y == end.y {
                (end.x - start.x).abs().max(px(1.0))
            } else {
                px(1.0)
            };
            let x = if start.y == end.y {
                start.x.min(end.x)
            } else {
                start.x
            };
            Some(Bounds::new(
                point(x, start.y),
                size(
                    width,
                    geometry
                        .layout
                        .height_at(bytes.start)
                        .unwrap_or(px(geometry.line_height)),
                ),
            ))
        })
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.with_current(window, cx, |view, bound, _, _| {
            let geometry = self.geometry.as_ref()?;
            if view.coordinates.projection_id() != &geometry.projection
                || window.viewport_size() != geometry.viewport
                || window.scale_factor().to_bits() != geometry.scale
            {
                return None;
            }
            geometry.bounds.localize(&point)?;
            let hit = geometry.layout.hit(bound.projection(), point, window)?;
            let byte = hit.candidate.unwrap_or_else(|drawn| drawn);
            Some(
                bound
                    .utf16_from_drawn(&bound.drawn_offset(byte).ok()?)
                    .ok()?
                    .code_units(),
            )
        })
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) {
        self.apply(InputIntent::Select(range), window, cx);
    }

    fn text_length_utf16(&mut self, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.with_current(window, cx, |_, bound, _, _| {
            Some(
                bound
                    .utf16_from_drawn(&bound.drawn_offset(bound.drawn_text().len()).ok()?)
                    .ok()?
                    .code_units(),
            )
        })
    }

    fn accepts_text_input(&mut self, window: &mut Window, cx: &mut App) -> bool {
        window.is_window_active()
            && !self.settlement_only
            && self
                .with_current(window, cx, |_, _, _, _| Some(()))
                .is_some()
    }
}

pub(super) fn render(
    document: &mut ReadonlyDocument,
    site: InputSite,
    appearance: TextAppearance,
    style: InputStyle<'_>,
    focus: FocusHandle,
    cx: &Context<NativeDocumentWindow>,
    syntax: Option<super::readonly_reader::SourceHighlight<'_>>,
) -> Option<(AnyElement, InputFrame, InputRowLayout)> {
    let (identity, current) = InputView::current(document)?;
    let view = InputView::from_snapshot(document, site, identity, &current)?;
    let presentation = InputPresentation::new(document, &current, view)?;
    let styled = syntax
        .and_then(|syntax| syntax.styled(document.parsed(), &presentation.projection, &appearance));
    Some(render_presentation(
        presentation,
        appearance,
        (document, style),
        focus,
        cx,
        styled,
    ))
}

/// 一个顶层容器（List / BlockQuote）的从属阅读行共享一个输入区。先完成输入投影，
/// 成功后阅读面才把这些行合并为输入行。
pub(super) struct ContainerInput {
    pub(super) rows: Range<usize>,
    presentation: InputPresentation,
}

impl ContainerInput {
    /// 容器是否接管由 `ReaderIndex::visual_container_rows` 按阅读行对块的归属决定，
    /// 行数不是判据：单行引用、提示块正文和没有文字子行的空容器同样经此绑定。
    /// 普通路径 `InputSite::for_row` 的起点校验保持不变，未被容器覆盖的阅读行
    /// （如相邻段落）仍由它拒绝，不会被误认成打开块的一部分。
    pub(super) fn new(
        document: &mut ReadonlyDocument,
        index: &ReaderIndex,
        active: Option<&SourceInputSite>,
    ) -> Option<Self> {
        if !document.core().has_open_block() || document.core().mode() != EditorMode::Visual {
            return None;
        }
        let (identity, current) = InputView::current(document)?;
        let opened = document.core().visual_block_range(&current).ok()??;
        let parsed = document.parsed();
        let (container, rows) = index
            .visual_container_rows(parsed, opened.byte_range().start)
            .or_else(|| {
                // 只在同一基线上换算未封口草稿的旧长度，不能拿新长度吞掉相邻行。
                if document.core().open_block_draft().is_none()
                    || document.core().open_block_baseline() != Some(parsed.snapshot().revision())
                {
                    return None;
                }
                let prior = resized(
                    opened.byte_range(),
                    current.len_bytes(),
                    parsed.snapshot().len_bytes(),
                )?;
                index.heading_draft_rows(parsed, &parsed.snapshot().src_range(prior).ok()?)
            })?;
        // 使用容器范围绑定输入区：从属行可能在引用前缀或松散列表标记之后开始，
        // 空容器则根本没有文字行；正文起点由该范围的映射给出，不手算前缀长度。
        let site = InputSite::for_row(document, container.clone(), active)?;
        if site.cell.is_some() {
            return None;
        }
        let view = InputView::from_snapshot(document, site, identity, &current)?;
        let presentation = InputPresentation::new(document, &current, view)?;
        Some(Self { rows, presentation })
    }

    pub(super) fn render(
        &self,
        appearance: TextAppearance,
        style: (&ReadonlyDocument, InputStyle<'_>),
        focus: FocusHandle,
        cx: &Context<NativeDocumentWindow>,
    ) -> (AnyElement, InputFrame, InputRowLayout) {
        render_presentation(
            self.presentation.clone(),
            appearance,
            style,
            focus,
            cx,
            None,
        )
    }
}

#[derive(Clone)]
struct InputPresentation {
    view: InputView,
    projection: Projection,
    selected: Range<usize>,
    marked: Option<Range<usize>>,
    caret: usize,
}

impl InputPresentation {
    fn new(
        document: &ReadonlyDocument,
        current: &CurrentSnapshot,
        view: InputView,
    ) -> Option<Self> {
        let bound = view.bound(&view.identity)?;
        let selected = bound
            .utf16_from_source_selection(current.selection())
            .ok()?;
        let selected = bound.drawn_from_utf16(&selected).ok()?.byte_range();
        let marked = InputView::marked(document, current).and_then(|selected| {
            let selected = bound.utf16_from_source_selection(&selected).ok()?;
            Some(bound.drawn_from_utf16(&selected).ok()?.byte_range())
        });
        let caret = if current.selection().is_reversed() {
            selected.start
        } else {
            selected.end
        };
        Some(Self {
            projection: bound.projection().clone(),
            view,
            selected,
            marked,
            caret,
        })
    }
}

fn render_presentation(
    presentation: InputPresentation,
    appearance: TextAppearance,
    style: (&ReadonlyDocument, InputStyle<'_>),
    focus: FocusHandle,
    cx: &Context<NativeDocumentWindow>,
    styled: Option<StyledText>,
) -> (AnyElement, InputFrame, InputRowLayout) {
    let (document, style) = style;
    let theme = style.theme();
    let InputPresentation {
        view,
        projection: input_projection,
        selected,
        marked,
        caret,
    } = presentation;
    let text_bounds = Rc::new(Cell::new(None));
    let visual = view.bound(&view.identity).and_then(|bound| {
        style.editing_text(
            document,
            bound.editing()?,
            &selected,
            text_bounds.clone(),
            cx,
        )
    });
    let (text_element, layout, spacing) = if let Some(visual) = visual {
        (visual.element, visual.layout, visual.spacing)
    } else {
        let styled = styled.unwrap_or_else(|| {
            StyledText::new(gpui::SharedString::from(
                input_projection.drawn_text().to_owned(),
            ))
        });
        let layout = PreparedLayout::new(styled.layout().clone());
        let element = super::readonly_reader::wrapping_text(
            "editable-text-scroll",
            styled.into_any_element(),
            appearance.wrap,
            layout.clone(),
            text_bounds.clone(),
        )
        .into_any_element();
        (element, layout, (0., 0.))
    };
    let row_layout = InputRowLayout {
        spacing,
        projection: input_projection,
        prepared: layout.clone(),
        text_bounds,
        identity: view.identity.clone(),
        host: cx.entity().downgrade(),
    };
    let host = cx.entity().downgrade();
    let click_host = host.clone();
    let click_layout = layout.clone();
    let click_focus = focus.clone();
    let click_view = view.clone();
    let projection = view.coordinates.projection_id().clone();
    let table_cell = view.site.cell.is_some();
    let frame = InputFrame::new(view);
    let click_frame = frame.clone();
    let handler_frame = frame.clone();
    let menu_frame = frame.clone();
    let menu_host = host.clone();
    let line_height = appearance.height;
    let caret_color = theme.content(&["colors", "caret"], tokens::ACCENT);
    let mark_color = theme.content(&["colors", "marker"], tokens::ACCENT);
    let selected_color = theme.content(&["colors", "selection"], tokens::BORDER);
    (
        div()
            .relative()
            .w_full()
            .min_h(px(line_height))
            .line_height(px(line_height))
            .font(appearance.font)
            .text_align(appearance.alignment)
            .text_size(px(appearance.size))
            .text_color(rgb(appearance.color))
            .child(text_element)
            .when(table_cell, |editor| {
                editor.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    let _ = menu_host.update(cx, |host, cx| {
                        host.open_active_table_menu(&menu_frame, event.position, window, cx);
                    });
                    cx.stop_propagation();
                })
            })
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let applied = click_host.update(cx, |host, cx| {
                    if !host.input_frame.as_ref()?.is_same(&click_frame) {
                        return None;
                    }
                    let bound = click_view.bound(&click_view.identity)?;
                    let hit = click_layout.hit(bound.projection(), event.position, window)?;
                    let document = host
                        .state
                        .session_mut()
                        .and_then(|session| session.document_mut())?;
                    if event.modifiers.platform
                        && document.core().composition().is_none()
                        && let Ok(glyph) = hit.glyph
                        && let Some(editing) = bound.editing()
                        && let Some(destination) =
                            editing.link_at(&bound.drawn_offset(glyph).ok()?).ok()?
                    {
                        let (now, current) = InputView::current(document)?;
                        click_view.active(&now, &current, document.core().mode())?;
                        host.open_body_link(destination, cx);
                        return Some(());
                    }
                    match click_view.dispatch_hit(document, hit)? {
                        InputClick::Selected => {
                            let current = document.current_snapshot().ok()?;
                            host.wrap_preference = super::readonly_hit::WrapPreference::new(
                                hit,
                                current.selection().head().clone(),
                                host.reader.as_ref()?.layout_token(),
                            );
                        }
                        InputClick::Jump(target) => {
                            document.parsed().snapshot().validate_offset(&target).ok()?;
                            host.reader
                                .as_ref()?
                                .scroll_to_source(document, target.byte_offset())
                                .ok()?;
                        }
                        InputClick::Task(target) => {
                            host.execute_markdown_command(
                                super::markdown_commands::MarkdownCommand::TaskMarker(
                                    target.byte_offset(),
                                ),
                                window,
                                cx,
                            );
                        }
                    }
                    cx.notify();
                    Some(())
                });
                if let Ok(Some(())) = applied {
                    click_focus.focus(window, cx);
                    cx.stop_propagation();
                }
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        let access = host
                            .read_with(cx, |host, _| host.frame_access(&handler_frame, window))
                            .unwrap_or(BodyAccess::Hidden);
                        if access == BodyAccess::Hidden {
                            return;
                        }
                        let inactive = access != BodyAccess::Live;
                        let collapsed = selected.is_empty();
                        let composing = marked.is_some();
                        if let Some(range) = marked {
                            layout.paint_range(range, mark_color, window);
                        }
                        layout.paint_range(
                            selected,
                            if inactive {
                                caret_color
                            } else {
                                selected_color
                            },
                            window,
                        );
                        if !inactive || collapsed {
                            layout.paint_caret(caret, caret_color, inactive, window);
                        }
                        if !access.registers() {
                            return;
                        }
                        let handler = DocumentInput {
                            settlement_only: access == BodyAccess::Settling,
                            host,
                            focus: focus.clone(),
                            view: handler_frame,
                            geometry: Some(InputGeometry {
                                mark_anchor: None,
                                projection,
                                bounds,
                                layout,
                                line_height,
                                viewport: window.viewport_size(),
                                scale: window.scale_factor().to_bits(),
                            }),
                        };
                        window.handle_input(&focus, handler, cx);
                        // 更新组合的同步回调可能早于重排。待当前帧接管输入后再请求平台查询新几何。
                        if composing {
                            window.invalidate_character_coordinates();
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .into_any_element(),
        frame,
        row_layout,
    )
}

#[cfg(test)]
pub(super) mod tests;
