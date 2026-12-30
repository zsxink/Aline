//! 可视化输入的一次不可变块投影。只解析宿主给出的受限草稿范围，映回原快照。
//! UI 使用同一投影定位、排版和查询，写入权限及历史仍由 edit 和 DocCore 负责。

use super::{
    DrawnOffset, GraphemeError, MappingBudget, MappingError, MappingPrecision as Precision,
    MappingSegment, Projection,
};
use crate::{ParseBudget, Parsed};
use aline_buffer::{Affinity, SrcOffset, SrcRange, SrcSelection, TextBudget, TextSnapshot};
use std::sync::Arc;

/// 当前输入块独立的可见坐标域，克隆共享同一身份。阅读坐标不可直接作为输入。
#[derive(Clone, Debug)]
pub struct EditingProjection {
    view: Projection,
    local: Arc<Parsed>,
    rows: Arc<Vec<super::DrawnRange>>,
}

impl From<MappingError> for GraphemeError {
    fn from(value: MappingError) -> Self {
        Self::Mapping(value)
    }
}

impl EditingProjection {
    /// 从同版源码范围构造独立投影。组合文字按原样绘制，不参与语法识别。
    /// 拒绝旧范围、字素切口、来源不完整和预算不足，不产生截断投影。
    pub fn new(
        snapshot: &TextSnapshot,
        range: &SrcRange,
        parsed: &Parsed,
        marked: Option<&SrcRange>,
        budget: MappingBudget,
    ) -> Result<Self, GraphemeError> {
        let bytes = snapshot
            .validate_range(range)
            .map_err(MappingError::Source)?;
        if bytes.len() > budget.max_drawn_bytes {
            return Err(MappingError::BudgetExceeded.into());
        }
        Projection::check_cut(snapshot, bytes.start)?;
        Projection::check_cut(snapshot, bytes.end)?;
        let limit = TextBudget::new(budget.max_drawn_bytes);
        let source = snapshot.slice(range, limit).map_err(MappingError::Source)?;
        let mut masked = source.to_string();
        if let Some(marked) = marked {
            let span = snapshot
                .validate_range(marked)
                .map_err(MappingError::Source)?;
            if span.start < bytes.start || span.end > bytes.end {
                return Err(MappingError::SourceOutsideProjection.into());
            }
            masked.replace_range(
                span.start - bytes.start..span.end - bytes.start,
                &"x".repeat(span.len()),
            );
        }
        let local_source = TextSnapshot::new(masked, limit).map_err(MappingError::Source)?;
        let local = crate::parse::parse_context(
            &local_source,
            parsed.config(),
            ParseBudget::m0().with_max_source_bytes(budget.max_drawn_bytes),
            &crate::budget::NeverCancel,
            Some(crate::parse::BlockContext {
                parsed,
                current: snapshot,
                block: range,
            }),
        )
        .map_err(|_| MappingError::InvalidMapping)?;
        if local
            .blocks()
            .iter()
            .any(|block| block.kind() == crate::BlockKind::Raw)
        {
            return Err(MappingError::InvalidMapping.into());
        }
        let input = local.projection();
        let mut folded = Vec::new();
        folded_breaks(local.presentation(), &source, &mut folded);
        folded.sort_unstable();
        let tail =
            std::iter::successors(local.presentation().last(), |node| node.children().last())
                .last();
        let mut builder = InputBuilder {
            empty_item_tail: tail.is_some_and(|node| {
                matches!(node.kind(), crate::PresentationKind::Item)
                    && node.source_range().byte_range().end == source.len()
            }),
            folded,
            snapshot,
            base: bytes.start,
            source: &source,
            drawn: String::new(),
            segments: Vec::new(),
            breaks: Vec::new(),
            budget,
        };
        // 任务框事件先于正文到达，前导隐藏段却可能含上一项的换行。
        // 先处理这一段，避免把下一项任务框追加到上一行。
        let mut parts = input.segments().iter().peekable();
        while let Some(part) = parts.next() {
            if part.precision() == Precision::Synthetic
                && let Some(next) = parts.peek()
                && next.precision() == Precision::Hidden
                && next
                    .source_range()
                    .byte_range()
                    .contains(&part.source_range().byte_range().start)
            {
                builder.append(input, next)?;
                parts.next();
            }
            builder.append(input, part)?;
        }
        let view = Projection::from_segments(
            snapshot.clone(),
            range.clone(),
            builder.drawn,
            builder.segments,
            budget,
        )?;
        let mut rows = Vec::new();
        let mut start = 0;
        for separator in builder.breaks {
            rows.push(view.drawn_range(start..separator.start)?);
            start = separator.end;
        }
        rows.push(view.drawn_range(start..view.drawn_text().len())?);
        Ok(Self {
            view,
            rows: Arc::new(rows),
            local: Arc::new(local),
        })
    }

    /// 仅按解析事件间的结构换行分行。段内软换行与自动折行仍由同一文本布局处理。
    pub fn rows(&self) -> &[super::DrawnRange] {
        &self.rows
    }

    /// 供同一输入目标的布局与平台单位转换借用，不授权写入。
    pub fn projection(&self) -> &Projection {
        &self.view
    }

    /// 局部语义只供样式与结构选择，其坐标属于块内解析，不能用于文档写入。
    pub fn semantics(&self) -> &Parsed {
        &self.local
    }

    /// 读取当前编辑行在块内语义快照的来源，避免空行或隐藏标记引起样式串行。
    pub fn row_anchor(&self, row: &super::DrawnRange) -> Result<SrcOffset, MappingError> {
        if row.projection_id() != self.view.id() {
            return Err(MappingError::ProjectionMismatch);
        }
        let at = self.view.drawn_offset(row.byte_range().start)?;
        if row.byte_range().is_empty() {
            let caret = self
                .caret(&at, Affinity::Before)
                .map_err(|_| MappingError::InvalidMapping)?;
            return self.local_offset(&caret);
        }
        let hit = self.view.source_at(&at, Affinity::Before)?;
        self.local_offset(hit.value())
    }

    fn local_offset(&self, source: &SrcOffset) -> Result<SrcOffset, MappingError> {
        let local = source
            .byte_offset()
            .checked_sub(self.view.source_range().byte_range().start)
            .ok_or(MappingError::SourceOutsideProjection)?;
        self.local
            .snapshot()
            .src_offset(local)
            .map_err(MappingError::Source)
    }

    /// 修饰键点击只查询当前字形的链接，不让局部语义坐标流入文档选区。
    pub fn link_at(&self, glyph: &DrawnOffset) -> Result<Option<&str>, MappingError> {
        let source = self.view.source_at(glyph, Affinity::Before)?;
        let local = self.local_offset(source.value())?;
        Ok(crate::link_destination_at(&self.local, local.byte_offset()))
    }

    /// Before 取右字开头，After 取左字末尾。拒绝跨身份、簇内和解码来源内部。
    pub fn caret(&self, at: &DrawnOffset, side: Affinity) -> Result<SrcOffset, GraphemeError> {
        self.endpoint(at, side, false)
    }

    fn endpoint(
        &self,
        at: &DrawnOffset,
        side: Affinity,
        covering: bool,
    ) -> Result<SrcOffset, GraphemeError> {
        self.view.edit_boundary(at, None)?;
        let byte = at.byte_offset();
        let len = self.view.drawn_text().len();
        let left = byte > 0 && (side == Affinity::After || byte == len);
        let source = self.view.source_snapshot();
        if len == 0 || (byte == len && self.view.drawn_text().ends_with('\n')) {
            return source
                .src_offset(self.view.source_range().byte_range().end)
                .map_err(|err| MappingError::Source(err).into());
        }
        let probe = if left { byte - 1 } else { byte };
        let segment = self
            .view
            .segments()
            .iter()
            .find(|part| part.drawn_range().contains(&probe))
            .ok_or(MappingError::InvalidMapping)?;
        let drawn = segment.drawn_range();
        let origin = segment.source_range().byte_range();
        let target = match segment.precision() {
            Precision::Exact => origin.start + (byte - drawn.start),
            Precision::Aligned if byte == drawn.start => {
                // 点击转义字符延续阅读锚点，整体覆盖必须连同反斜杠一起删除。
                let escaped = !covering
                    && origin.len() == 2
                    && drawn.len() == 1
                    && source
                        .slice(segment.source_range(), TextBudget::new(2))
                        .map_err(MappingError::Source)?
                        .starts_with('\\');
                if escaped {
                    origin.start + 1
                } else {
                    origin.start
                }
            }
            Precision::Aligned if byte == drawn.end => origin.end,
            Precision::Synthetic => origin.start,
            _ => return Err(MappingError::InvalidMapping.into()),
        };
        Projection::check_cut(source, target)?;
        source
            .src_offset(target)
            .map_err(|err| MappingError::Source(err).into())
    }

    /// 由当前源锚点恢复可见位置。实体末端取右端，隐藏语法内部只用于定位。
    pub fn drawn(&self, at: &SrcOffset) -> Result<DrawnOffset, MappingError> {
        let mapped = self.view.drawn_at(at, Affinity::Before)?;
        if mapped.precision() == Precision::Aligned
            && mapped.source_range().byte_range().end == at.byte_offset()
        {
            return Ok(self.view.drawn_at(at, Affinity::After)?.into_value());
        }
        Ok(mapped.into_value())
    }

    /// 可见字素移动，跨过隐藏标记。返回 None 表示当前块边缘，超预算不会截断。
    pub fn adjacent(
        &self,
        at: &SrcOffset,
        forward: bool,
    ) -> Result<Option<SrcOffset>, GraphemeError> {
        let drawn = self.drawn(at)?;
        let Some(next) = self.view.edit_boundary(&drawn, Some(forward))? else {
            return Ok(None);
        };
        self.caret(
            &next,
            if forward {
                Affinity::After
            } else {
                Affinity::Before
            },
        )
        .map(Some)
    }

    /// 方向选区取首尾可见文字的完整来源。合成内容及内部隐藏间隙不能授权连续覆盖。
    pub fn selection(
        &self,
        anchor: &DrawnOffset,
        head: &DrawnOffset,
    ) -> Result<SrcSelection, GraphemeError> {
        let reversed = anchor.byte_offset() > head.byte_offset();
        let (first, last) = if reversed {
            (head, anchor)
        } else {
            (anchor, head)
        };
        let start = self.endpoint(first, Affinity::Before, first != last)?;
        let end = if first == last {
            start.clone()
        } else {
            self.caret(last, Affinity::After)?
        };
        for part in self.view.segments() {
            let span = part.drawn_range();
            if span.start < last.byte_offset()
                && span.end > first.byte_offset()
                && matches!(part.precision(), Precision::Synthetic | Precision::Hidden)
            {
                // 跨行删除包含所选换行及下一项的结构前缀，不越过行内定界符或地址。
                if part.precision() == Precision::Hidden
                    && self
                        .view
                        .drawn_text()
                        .get(..span.start)
                        .is_some_and(|text| text.ends_with('\n'))
                    && self
                        .view
                        .source_snapshot()
                        .slice(part.source_range(), TextBudget::new(4096))
                        .map_err(MappingError::Source)?
                        .chars()
                        .all(|ch| {
                            matches!(ch, ' ' | '\t' | '>' | '-' | '+' | '.' | ')' | '0'..='9')
                        })
                {
                    continue;
                }
                return Err(MappingError::InvalidMapping.into());
            }
        }
        let (anchor, head) = if reversed { (end, start) } else { (start, end) };
        SrcSelection::new(anchor, head).map_err(|err| MappingError::Source(err).into())
    }
}

/// 提示头自身不占正文行，松散列表项之间的空白由阅读行间距承担。
fn folded_breaks(nodes: &[crate::PresentationNode], source: &str, folded: &mut Vec<usize>) {
    use crate::PresentationKind;
    for node in nodes {
        let bytes = node.source_range().byte_range();
        if matches!(node.kind(), PresentationKind::BlockQuote { alert: Some(_) })
            && let Some(line) = source.get(bytes.clone()).and_then(|text| text.find('\n'))
        {
            folded.push(bytes.start + line);
        }
        if matches!(node.kind(), PresentationKind::List { .. }) {
            for pair in node.children().windows(2) {
                let first = pair[0].source_range().byte_range().start;
                let last = pair[1].source_range().byte_range().start;
                if let Some(text) = source.get(first..last) {
                    let tail = text.trim_end_matches([' ', '\t', '\n', '\r']).len();
                    folded.extend(
                        text[tail..]
                            .match_indices('\n')
                            .skip(1)
                            .map(|(at, _)| first + tail + at),
                    );
                }
            }
        }
        if !node.children().is_empty() {
            folded_breaks(node.children(), source, folded);
        }
    }
}

/// 仅在块构造期间存在。所有来源在此从局部解析坐标绑定到文档快照。
struct InputBuilder<'a> {
    empty_item_tail: bool,
    folded: Vec<usize>,
    snapshot: &'a TextSnapshot,
    base: usize,
    source: &'a str,
    drawn: String,
    segments: Vec<MappingSegment>,
    breaks: Vec<std::ops::Range<usize>>,
    budget: MappingBudget,
}

impl InputBuilder<'_> {
    fn push(
        &mut self,
        range: std::ops::Range<usize>,
        text: &str,
        kind: Precision,
    ) -> Result<(), MappingError> {
        let start = self.drawn.len();
        if self.segments.len() >= self.budget.max_points
            || text.len() > self.budget.max_drawn_bytes - start
        {
            return Err(MappingError::BudgetExceeded);
        }
        let first = self
            .base
            .checked_add(range.start)
            .ok_or(MappingError::LengthOverflow)?;
        let last = self
            .base
            .checked_add(range.end)
            .ok_or(MappingError::LengthOverflow)?;
        let source = self
            .snapshot
            .src_range(first..last)
            .map_err(MappingError::Source)?;
        self.drawn
            .try_reserve(text.len())
            .map_err(MappingError::Allocation)?;
        self.segments
            .try_reserve(1)
            .map_err(MappingError::Allocation)?;
        self.drawn.push_str(text);
        self.segments
            .push(MappingSegment::new(start..self.drawn.len(), source, kind)?);
        Ok(())
    }

    fn append(&mut self, input: &Projection, part: &MappingSegment) -> Result<(), MappingError> {
        let origin = part.source_range().byte_range();
        let raw = self
            .source
            .get(origin.clone())
            .ok_or(MappingError::InvalidMapping)?;
        match part.precision() {
            Precision::Hidden => self.hidden(origin, raw),
            Precision::Exact => {
                // pulldown 把转义反斜杠留在前一隐藏段，只把紧邻的标点并为整体来源。
                if raw.as_bytes().first().is_some_and(u8::is_ascii_punctuation)
                    && let Some(prev) = self.segments.last()
                    && prev.precision() == Precision::Hidden
                    && prev.source_range().byte_range().end == self.base + origin.start
                    && self
                        .source
                        .get(..origin.start)
                        .is_some_and(|prefix| prefix.ends_with('\\'))
                {
                    let before = prev.source_range().byte_range().start - self.base;
                    self.segments.pop();
                    let slash = origin.start - 1;
                    if before < slash {
                        self.push(before..slash, "", Precision::Hidden)?;
                    }
                    self.push(slash..origin.start + 1, &raw[..1], Precision::Aligned)?;
                    if raw.len() > 1 {
                        self.push(origin.start + 1..origin.end, &raw[1..], Precision::Exact)?;
                    }
                    return Ok(());
                }
                self.push(origin, raw, Precision::Exact)
            }
            kind => {
                let text = input
                    .drawn_text()
                    .get(part.drawn_range())
                    .ok_or(MappingError::InvalidMapping)?;
                if kind == Precision::Aligned && raw.starts_with('`') {
                    let ticks = raw.bytes().take_while(|&byte| byte == b'`').count();
                    if raw.get(ticks..raw.len().saturating_sub(ticks)) == Some(text) {
                        self.push(origin.start..origin.start + ticks, "", Precision::Hidden)?;
                        self.push(
                            origin.start + ticks..origin.end - ticks,
                            text,
                            Precision::Exact,
                        )?;
                        return self.push(origin.end - ticks..origin.end, "", Precision::Hidden);
                    }
                }
                self.push(origin, text, kind)
            }
        }
    }

    fn hidden(&mut self, origin: std::ops::Range<usize>, raw: &str) -> Result<(), MappingError> {
        // 结构换行和续写空格占宽，前缀与闭合标记不占宽。CRLF 保持完整。
        let suffix = if !self.empty_item_tail
            && origin.end == self.source.len()
            && !raw.trim_end().ends_with('>')
        {
            raw.trim_end_matches([' ', '\t', '\n', '\r']).len()
        } else {
            raw.len()
        };
        let mut run = 0;
        let mut show = false;
        for (byte, ch) in raw.char_indices().chain([(raw.len(), '\0')]) {
            let newline = matches!(ch, '\n' | '\r');
            let folded = newline
                && self
                    .folded
                    .binary_search(&(origin.start + byte + usize::from(ch == '\r')))
                    .is_ok();
            let next = byte < raw.len() && !folded && (newline || byte >= suffix);
            if next == show && byte < raw.len() {
                continue;
            }
            if run < byte {
                let range = origin.start + run..origin.start + byte;
                if show {
                    let shown = &raw[run..byte];
                    for (offset, _) in shown.match_indices('\n') {
                        let at = self.drawn.len() + offset;
                        let cr = usize::from(shown[..offset].ends_with('\r'));
                        self.breaks.push(at - cr..at + 1);
                    }
                    self.push(range, shown, Precision::Exact)?;
                } else {
                    self.push(range, "", Precision::Hidden)?;
                }
            }
            run = byte;
            show = next;
        }
        Ok(())
    }
}
