//! M2 宿主消费的可编辑文档入口。DocCore 统一拥有选区、块、草稿与历史。
//! 接收已绑定当前快照的源码端点，返回纯内存结果；剪贴板和布局由调用方管理。

use std::{borrow::Cow, ops::Range};

#[cfg(target_os = "macos")]
use aline_buffer::Affinity;
use aline_buffer::{
    BufferError, CheckedBatch, OperationSource, SelectionSpec, SrcRange, SrcSelection, TextBudget,
    TextSnapshot,
};
use aline_edit::{EditRefusal, is_blank_input_anchor};
use aline_markdown::{
    Block, BlockKind, ParseConfig, Parsed, ProtectedRange, ProtectionKind, StyledRange,
};

use super::checked_commit::transform_extent;
use super::{
    CommitOutcome, DocCore, DocError, bind_selection, copy_bounded, overflow, selection_of,
};
use crate::document::open_block::{
    DraftSlot, InputTarget, OpenBlock, VisualInput, VisualProtection,
};
use crate::document::{CurrentSnapshot, EditorMode, InputIdentity};

impl DocCore {
    /// 从当前解析打开可视化块。调用方传入布局命中已转换得到的源码选区。
    /// 区间须对应真实顶层块或合法空行锚点；MD-11 和行内 HTML 仍受保护。
    pub fn open_visual_block(
        &mut self,
        identity: &InputIdentity,
        parsed: &Parsed,
        block: &SrcRange,
        selection: &SrcSelection,
    ) -> Result<(), DocError> {
        self.ensure_writable()?;
        if self.mode != EditorMode::Visual {
            return Err(DocError::RequiresVisual);
        }
        if self.open.is_some() {
            return Err(DocError::BlockAlreadyOpen);
        }
        let snapshot = self.checked_visual_snapshot(identity, parsed)?;
        snapshot.validate_selection(selection)?;
        let selection = selection_of(selection);
        let target = checked_visual_target(snapshot, parsed, block, selection, self.limits.text)?;
        // 草稿范围从选区起步，边界单独记录以防写入分隔换行。
        self.open_input_target(InputTarget::Visual(target), selection.range(), selection)
    }

    /// 离开旧块前按当前草稿快照准备完整目标。没有目标块时只移动选区。
    pub(in crate::document) fn retarget_visual(
        &mut self,
        identity: &InputIdentity,
        parsed: &Parsed,
        target_block: Option<&SrcRange>,
        selection: &SrcSelection,
    ) -> Result<(), DocError> {
        self.ensure_ready()?;
        if self.mode != EditorMode::Visual {
            return Err(DocError::RequiresVisual);
        }
        if self.is_composition_active() {
            return Err(DocError::CompositionActive);
        }
        let snapshot = self.checked_visual_snapshot(identity, parsed)?;
        snapshot.validate_selection(selection)?;
        let selection = selection_of(selection);
        let target = target_block
            .map(|block| {
                let target =
                    checked_visual_target(snapshot, parsed, block, selection, self.limits.text)?;
                let range = snapshot.src_range(selection.range())?;
                let fragment = match snapshot.slice(&range, self.limits.text)? {
                    Cow::Borrowed(text) => copy_bounded(text, self.limits.text)?,
                    Cow::Owned(text) => text,
                };
                Ok::<_, DocError>((target, fragment))
            })
            .transpose()?;

        // 历史仍记录旧组结束时的选区。关闭仅提交冻结快照上的同一单区间补丁，
        // 新 Buffer 与预检时的当前草稿字节相同，因此这两个端点在新身份下仍合法。
        self.close_block(0)?;
        self.finish_visual_retarget(selection, target)
    }

    /// 跨块点击与普通离块共用提交协议。先按真实 Buffer 候选校验目标和权限，
    /// 发布失败保留原组，发布成功后只需重绑已校验的折叠选区。
    #[cfg(target_os = "macos")]
    pub(in crate::document) fn publish_visual_retarget(
        &mut self,
        prepared: super::PreparedNativeInput,
        parsed: &Parsed,
        block: &SrcRange,
        selection: &SrcSelection,
    ) -> Result<InputIdentity, DocError> {
        let (snapshot, identity) = prepared.visual_close_result(self.buffer.snapshot())?;
        if parsed.snapshot().id() != snapshot.id() || !selection.range().is_empty() {
            return Err(DocError::StaleResult);
        }
        snapshot.validate_selection(selection)?;
        let selection = selection_of(selection);
        let target = checked_visual_target(snapshot, parsed, block, selection, self.limits.text)?;
        self.publish_native_input(prepared)?;
        self.finish_visual_retarget(selection, Some((target, String::new())))?;
        Ok(identity)
    }

    fn finish_visual_retarget(
        &mut self,
        selection: SelectionSpec,
        target: Option<(VisualInput, String)>,
    ) -> Result<(), DocError> {
        let rebound = bind_selection(self.buffer.snapshot(), selection);
        debug_assert!(rebound.is_ok(), "封口后的 Buffer 必须与预检快照字节一致");
        self.buffer.set_selection(&rebound?)?;
        self.open = target.map(|(target, baseline_fragment)| OpenBlock {
            baseline_revision: self.buffer.revision(),
            target: InputTarget::Visual(target),
            range: selection.range(),
            baseline_fragment,
            selection,
            draft: DraftSlot::Empty,
        });
        Ok(())
    }

    fn checked_visual_snapshot(
        &self,
        identity: &InputIdentity,
        parsed: &Parsed,
    ) -> Result<&TextSnapshot, DocError> {
        self.validate_result_identity(identity)?;
        if parsed.snapshot().id() != identity.snapshot_id() || parsed.config() != ParseConfig::m0()
        {
            return Err(DocError::StaleResult);
        }
        self.cached_current_text()
    }

    /// 更新文档源码选区。可跨块，且对两种模式和同一 Buffer 生效。
    pub fn select(
        &mut self,
        identity: &InputIdentity,
        selection: &SrcSelection,
    ) -> Result<(), DocError> {
        self.ensure_writable()?;
        self.accept_document_result(identity)?;
        let current = self.current_snapshot(self.limits.text)?;
        current
            .text()
            .validate_selection(selection)
            .map_err(DocError::Buffer)?;
        if self.open.is_some() {
            return self.set_selection(selection_of(selection));
        }
        self.buffer
            .set_selection(selection)
            .map_err(DocError::Buffer)
    }

    /// 选择当前源码全文；读取包含待定草稿的快照并保留历史。
    pub fn select_all(&mut self, identity: &InputIdentity) -> Result<(), DocError> {
        self.ensure_writable()?;
        self.accept_document_result(identity)?;
        let current = self.current_snapshot(self.limits.text)?;
        let selection = bind_selection(current.text(), SelectionSpec::new(0, current.len_bytes()))?;
        self.select(identity, &selection)
    }

    /// 从当前快照提取选中的原文，宿主负责写入系统剪贴板。
    pub fn copy_selection(&mut self, budget: TextBudget) -> Result<String, DocError> {
        let current = self.current_snapshot(self.limits.text)?;
        Ok(current
            .text()
            .slice(&current.selection().range(), budget)
            .map_err(DocError::Buffer)?
            .into_owned())
    }

    /// 删除并返回选区原文。仅成功后宿主才应改写剪贴板。
    /// 空选区或未提交文本返回空字符串，宿主应保留剪贴板。
    pub fn cut_selection(
        &mut self,
        identity: &InputIdentity,
        budget: TextBudget,
        now_millis: u64,
    ) -> Result<String, DocError> {
        self.ensure_writable()?;
        self.accept_document_result(identity)?;
        let text = self.copy_selection(budget)?;
        if text.is_empty() {
            return Ok(text);
        }
        match self.replace_selection(identity, "", now_millis)? {
            CommitOutcome::Committed { .. } => Ok(text),
            CommitOutcome::Unchanged => Ok(String::new()),
        }
    }

    /// 使用纯文本独立替换当前选区；删除、粘贴和纯文本粘贴共用此入口。
    /// 未封口的普通输入与独立命令一并预检后原子发布；活动组合拒绝。
    pub fn replace_selection(
        &mut self,
        identity: &InputIdentity,
        text: &str,
        now_millis: u64,
    ) -> Result<CommitOutcome, DocError> {
        self.ensure_writable()?;
        if self.is_composition_active() {
            return Err(DocError::CompositionActive);
        }
        self.accept_document_result(identity)?;
        let before = self.current_selection();
        let range = before.range();
        if range.is_empty() && text.is_empty() {
            return Ok(CommitOutcome::Unchanged);
        }
        self.version.next_draft().map_err(DocError::Identity)?;
        let outcome = if self
            .open
            .as_ref()
            .and_then(|block| block.typing())
            .is_some()
        {
            self.publish_staged_replacement(text, now_millis)?
        } else {
            let separator = self.open.as_ref().map_or("", OpenBlock::leading_separator);
            let replacement = self.copy_input_with_separator(separator, text)?;
            let after_src_off = range
                .start
                .checked_add(replacement.len())
                .ok_or_else(overflow)?;
            let after = SelectionSpec::new(after_src_off, after_src_off);
            self.publish_input(
                range,
                replacement,
                (before, after),
                OperationSource::Replace,
                now_millis,
                None,
            )?
        };
        self.settle_command_outcome(outcome)
    }

    /// 按当前源码选区接收普通文本。源码模式复用普通输入草稿和 900ms 协议。
    pub fn type_selection(
        &mut self,
        identity: &InputIdentity,
        text: &str,
        now_millis: u64,
    ) -> Result<(), DocError> {
        self.ensure_writable()?;
        self.accept_document_result(identity)?;
        if self.is_composition_active() {
            return Err(DocError::CompositionActive);
        }
        if text.is_empty() {
            return Ok(());
        }
        let selection = self.current_selection();
        let range = selection.range();
        if self.mode == EditorMode::Visual {
            let extent = self.logical_visual_extent()?.ok_or(DocError::NoOpenBlock)?;
            if !contains(&extent, &range) {
                return Err(DocError::OutsideOpenBlock);
            }
        }
        let replacing = !range.is_empty();
        if replacing {
            self.check_open_edit_range(&range)?;
            let current = self.cached_current_text()?;
            let selected = current.src_range(range.clone())?;
            if current.slice(&selected, self.limits.text)? == text {
                let caret = bind_selection(current, SelectionSpec::new(range.end, range.end))?;
                return self.select(identity, &caret);
            }
        }
        let locally_opened = self.open.is_none() && self.mode == EditorMode::Source;
        if locally_opened {
            self.open_input_target(InputTarget::Source, selection.range(), selection)?;
        }
        let result = if replacing {
            self.start_group(selection, text, now_millis)
        } else {
            self.type_text(selection.head(), text, now_millis)
        };
        if locally_opened && result.is_err() {
            self.open = None;
        }
        result
    }

    /// 返回当前打开的整个可视化块，含其草稿，不含块尾分隔换行。
    /// 调用方须传本会话的当前快照。旧工作版本或快照拒绝；只读及源码模式无可视化块。
    pub fn visual_block_range(
        &self,
        snapshot: &CurrentSnapshot,
    ) -> Result<Option<SrcRange>, DocError> {
        self.ensure_document_alive()?;
        if snapshot.document_id() != &self.document {
            return Err(DocError::WrongDocument);
        }
        if snapshot.version() != self.version
            || snapshot.snapshot_id() != self.cached_current_text()?.id()
        {
            return Err(DocError::StaleResult);
        }
        self.logical_visual_extent()?
            .map(|extent| snapshot.text().src_range(extent).map_err(DocError::Buffer))
            .transpose()
    }

    /// 将已提交快照中的局部源码范围绑定到当前普通输入草稿。
    /// 部分相交的范围没有可证明的边界；缺失单元格等空锚点可跟随插入末端。
    #[cfg(target_os = "macos")]
    pub(crate) fn project_visual_source_range(
        &self,
        current: &CurrentSnapshot,
        base: &SrcRange,
        empty_affinity: Affinity,
    ) -> Result<SrcRange, DocError> {
        if current.document_id() != &self.document
            || current.version() != self.version
            || current.snapshot_id() != self.cached_current_text()?.id()
        {
            return Err(DocError::StaleResult);
        }
        let mut range = self.buffer.snapshot().validate_range(base)?;
        if self.is_composition_active() {
            return Err(DocError::CompositionActive);
        }
        if let Some(group) = self.open.as_ref().and_then(OpenBlock::typing) {
            let shift = |src_off: usize| {
                src_off
                    .checked_sub(group.range.len())
                    .and_then(|src_off| src_off.checked_add(group.draft.len()))
                    .ok_or_else(overflow)
            };
            let after_empty_insertion = range.is_empty()
                && group.range.is_empty()
                && range.start == group.range.start
                && empty_affinity == Affinity::After;
            if after_empty_insertion
                || range.start >= group.range.end && range.start > group.range.start
            {
                range = shift(range.start)?..shift(range.end)?;
            } else if range.start <= group.range.start && group.range.end <= range.end {
                range.end = shift(range.end)?;
            } else if group.range.start < range.end {
                return Err(DocError::OutsideOpenBlock);
            }
        }
        current.text().src_range(range).map_err(DocError::Buffer)
    }

    /// 已复验的阅读面按同一逻辑快照定位输入区，禁止用旧解析裁剪新草稿。
    #[cfg(target_os = "macos")]
    pub(crate) fn parsed_visual_range(&self, parsed: &aline_markdown::Parsed) -> Option<SrcRange> {
        let snapshot = self.cached_current_text().ok()?;
        if snapshot.id() != parsed.snapshot().id() {
            return None;
        }
        snapshot.src_range(self.logical_visual_extent().ok()??).ok()
    }

    fn logical_visual_extent(&self) -> Result<Option<Range<usize>>, DocError> {
        let Some(block) = &self.open else {
            return Ok(None);
        };
        let Some(extent) = block.visual_extent() else {
            return Ok(None);
        };
        let mut logical = extent.clone();
        if let Some(draft) = block.current_draft() {
            // 这里仅在原有源码单位上计算块的新长度；投影转换由调用方完成。
            logical.end = logical
                .end
                .checked_sub(block.range.len())
                .and_then(|value| value.checked_add(draft.len()))
                .ok_or_else(overflow)?;
        }
        Ok(Some(logical))
    }

    /// 核对普通输入请求没有越过当前逻辑块边界。
    pub(super) fn check_open_edit_range(&self, range: &Range<usize>) -> Result<(), DocError> {
        if self
            .logical_visual_extent()?
            .is_some_and(|extent| !contains(&extent, range))
        {
            return Err(DocError::OutsideOpenBlock);
        }
        if let Some(block) = self.open.as_ref()
            && let Some(target) = block.visual_input()
            && !target.protections.is_empty()
        {
            if let Some(draft) = block.current_draft() {
                // 只在该块含保护区时变换它们。当前草稿只可能是一条受检源码补丁。
                let snapshot = self.buffer.snapshot();
                let draft = copy_bounded(draft, self.limits.text)?;
                let batch = CheckedBatch::new(
                    snapshot,
                    vec![(block.range.clone(), draft)],
                    self.patch_budget(),
                )
                .map_err(DocError::Buffer)?;
                target.check_permissions(range, |protected| {
                    transform_extent(snapshot, &batch, protected)
                })?;
            } else {
                target.check_permissions(range, |protected| Ok(protected.clone()))?;
            }
        }
        Ok(())
    }
}

impl VisualInput {
    pub(super) fn from_parse(
        extent: Range<usize>,
        blocks: &[Block],
        protected: &[ProtectedRange],
        styled: &[StyledRange],
    ) -> Result<Self, DocError> {
        let raw_html = blocks.iter().any(|block| {
            block.kind() == BlockKind::HtmlBlock && block.range().byte_range() == extent
        });
        let mut protections = Vec::new();
        let ranges = protected
            .iter()
            .map(|item| (item.range(), item.kind()))
            .chain(
                styled
                    .iter()
                    .map(|item| (item.range(), ProtectionKind::Html)),
            );
        for (range, kind) in ranges {
            let range = range.byte_range();
            if raw_html && kind == ProtectionKind::Html && contains(&extent, &range) {
                continue;
            }
            if touches(&extent, &range) {
                protections
                    .try_reserve(1)
                    .map_err(|error| DocError::Buffer(BufferError::Allocation(error)))?;
                protections.push(VisualProtection { range, kind });
            }
        }
        Ok(Self {
            extent,
            protections,
            leading_separator: "",
        })
    }

    pub(super) fn check_permissions(
        &self,
        target: &Range<usize>,
        mut project: impl FnMut(&Range<usize>) -> Result<Range<usize>, DocError>,
    ) -> Result<(), DocError> {
        for protection in &self.protections {
            let range = project(&protection.range)?;
            if touches(target, &range) {
                return Err(DocError::Edit(match protection.kind {
                    ProtectionKind::Html => EditRefusal::HtmlBoundary { range },
                    kind => EditRefusal::ProtectedRange { kind, range },
                }));
            }
        }
        Ok(())
    }
}

fn checked_visual_target(
    snapshot: &TextSnapshot,
    parsed: &Parsed,
    block: &SrcRange,
    selection: SelectionSpec,
    budget: TextBudget,
) -> Result<VisualInput, DocError> {
    let extent = snapshot.validate_range(block)?;
    if !parsed
        .blocks()
        .iter()
        .any(|candidate| candidate.range() == block)
        && !is_blank_input_anchor(parsed, block, budget)
    {
        return Err(DocError::InvalidVisualBlock);
    }
    let selected = selection.range();
    if !contains(&extent, &selected) {
        return Err(DocError::OutsideOpenBlock);
    }
    let mut target = VisualInput::from_parse(
        extent,
        parsed.blocks(),
        parsed.protected_ranges(),
        parsed.styled_ranges(),
    )?;
    target.check_permissions(&selected, |range| Ok(range.clone()))?;
    if block.is_empty()
        && let Some(previous) = parsed
            .blocks()
            .iter()
            .rev()
            .find(|block| block.range().byte_range().end <= selected.start)
        && previous.kind() == BlockKind::List
    {
        let between = snapshot.src_range(previous.range().byte_range().end..selected.start)?;
        target.leading_separator = match snapshot.slice(&between, budget)?.as_ref() {
            "\r\n" => "\r\n",
            "\n" => "\n",
            _ => "",
        };
    }
    Ok(target)
}

fn contains(block: &Range<usize>, range: &Range<usize>) -> bool {
    block.start <= range.start && range.end <= block.end
}

fn touches(left: &Range<usize>, right: &Range<usize>) -> bool {
    left.start <= right.end && right.start <= left.end
}
