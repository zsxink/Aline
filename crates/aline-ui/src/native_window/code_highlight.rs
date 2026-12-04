//! 窗口调度有界的代码语义计算，阅读面持有按解析身份采纳的跨度。
//!
//! 输入来自同一代码正文投影，两种阅读模式分别消费绘制与源码跨度。
//! 这里不发布主题、修改 Markdown 或重新解析文档。

use std::collections::BTreeMap;
use std::ops::Range;

use aline_buffer::{Affinity, SrcOffset, SrcRange};
use aline_markdown::{DrawnRange, MappingBudget, MappingPrecision, Parsed, Projection};
use aline_plugin::{CapabilityId, CodeSpan, HighlightOutcome, SyntaxCategory};
use gpui::{Context, Task};

use super::NativeDocumentWindow;
use crate::{DocumentId, ReadonlyDocument};

const CACHE_BLOCKS: usize = 16;

pub(super) struct HighlightRequest {
    document: DocumentId,
    generation: u64,
    block_start: SrcOffset,
    input: HighlightInput,
}

impl HighlightRequest {
    pub(super) fn new(
        document: &ReadonlyDocument,
        generation: u64,
        block_start: SrcOffset,
        drawn: DrawnRange,
        info: &str,
        max_bytes: usize,
    ) -> Option<Self> {
        if drawn.byte_range().len() > max_bytes || info.len() > max_bytes || info.is_empty() {
            return None;
        }
        Some(Self {
            document: document.core().document_id().clone(),
            generation,
            block_start,
            input: HighlightInput {
                projection: document.parsed().projection().clone(),
                drawn,
                info: info.to_owned(),
                max_bytes,
            },
        })
    }
}

struct HighlightInput {
    projection: Projection,
    drawn: DrawnRange,
    info: String,
    max_bytes: usize,
}

pub(super) enum HighlightResult {
    Ready(HighlightSpans),
    Unsupported,
    Failed,
}

struct SourceSpan {
    range: SrcRange,
    category: SyntaxCategory,
}

pub(super) struct HighlightSpans {
    pub(super) visual: Vec<CodeSpan>,
    source: Vec<SourceSpan>,
}

impl HighlightSpans {
    pub(super) fn source_row(&self, parsed: &Parsed, row: &Projection) -> Vec<CodeSpan> {
        let source = row.source_range();
        if source.snapshot_id() != parsed.snapshot().id() {
            return Vec::new();
        }
        let bytes = source.byte_range();
        let first = self
            .source
            .partition_point(|span| span.range.byte_range().end <= bytes.start);
        self.source[first..]
            .iter()
            .take_while(|span| span.range.byte_range().start < bytes.end)
            .filter_map(|span| {
                if span.range.snapshot_id() != source.snapshot_id() {
                    return None;
                }
                let clipped = intersect(span.range.byte_range(), bytes.clone())?;
                let from_source = |offset, affinity| {
                    let bound = parsed.snapshot().src_offset(offset).ok()?;
                    Some(row.drawn_at(&bound, affinity).ok()?.value().byte_offset())
                };
                Some(CodeSpan {
                    range: from_source(clipped.start, Affinity::After)?
                        ..from_source(clipped.end, Affinity::Before)?,
                    category: span.category,
                })
            })
            .collect()
    }
}

fn intersect(left: Range<usize>, right: Range<usize>) -> Option<Range<usize>> {
    let start = left.start.max(right.start);
    let end = left.end.min(right.end);
    (start < end).then_some(start..end)
}

impl HighlightInput {
    fn compute(self) -> HighlightResult {
        let budget = MappingBudget::new(self.max_bytes, self.max_bytes.saturating_add(1));
        let Ok(code) = self.projection.window(&self.drawn, budget) else {
            return HighlightResult::Failed;
        };
        let visual = match aline_plugin::highlight_code(&self.info, code.drawn_text()) {
            HighlightOutcome::Highlighted(highlighted) => highlighted.spans,
            HighlightOutcome::Unsupported => return HighlightResult::Unsupported,
            HighlightOutcome::Failed => return HighlightResult::Failed,
        };
        let mut source = Vec::new();
        for span in &visual {
            let Ok(drawn) = code.drawn_range(span.range.clone()) else {
                return HighlightResult::Failed;
            };
            let Ok(window) = code.window(&drawn, budget) else {
                return HighlightResult::Failed;
            };
            // 非精确片段可能覆盖源码标记或合成字符，不应把语言样式扩张到标记上。
            source.extend(
                window
                    .segments()
                    .iter()
                    .filter(|segment| segment.precision() == MappingPrecision::Exact)
                    .map(|segment| SourceSpan {
                        range: segment.source_range().clone(),
                        category: span.category,
                    }),
            );
        }
        source.sort_by_key(|span| span.range.byte_range().start);
        // 源码着色要求不重叠；若投影重复使用源码，保留独立的可视化着色。
        if source
            .windows(2)
            .any(|pair| pair[0].range.byte_range().end > pair[1].range.byte_range().start)
        {
            source.clear();
        }
        HighlightResult::Ready(HighlightSpans { visual, source })
    }
}

/// 阅读面只保留当前启用代次下最靠近视口的少量代码块。
#[derive(Default)]
pub(super) struct HighlightCache {
    generation: u64,
    entries: BTreeMap<usize, HighlightResult>,
}

impl HighlightCache {
    pub(super) fn spans(
        &self,
        generation: u64,
        block_start: &SrcOffset,
    ) -> Option<&HighlightSpans> {
        if generation != self.generation {
            return None;
        }
        match self.entries.get(&block_start.byte_offset())? {
            HighlightResult::Ready(spans) => Some(spans),
            HighlightResult::Unsupported | HighlightResult::Failed => None,
        }
    }

    pub(super) fn wants(&self, generation: u64, block_start: &SrcOffset, top: &SrcOffset) -> bool {
        let block_start = block_start.byte_offset();
        let top = top.byte_offset();
        self.generation != generation
            || (!self.entries.contains_key(&block_start)
                && (self.entries.len() < CACHE_BLOCKS || self.victim(block_start, top).is_some()))
    }

    pub(super) fn insert(
        &mut self,
        generation: u64,
        block_start: &SrcOffset,
        top: &SrcOffset,
        result: HighlightResult,
    ) {
        if !self.wants(generation, block_start, top) {
            return;
        }
        if self.generation != generation {
            self.entries.clear();
            self.generation = generation;
        }
        let block_start = block_start.byte_offset();
        if self.entries.len() >= CACHE_BLOCKS
            && let Some(victim) = self.victim(block_start, top.byte_offset())
        {
            self.entries.remove(&victim);
        }
        self.entries.insert(block_start, result);
    }

    fn victim(&self, block_start: usize, top: usize) -> Option<usize> {
        let priority = |start: usize| (start.abs_diff(top), start);
        let furthest = self
            .entries
            .keys()
            .copied()
            .max_by_key(|start| priority(*start))?;
        (priority(block_start) < priority(furthest)).then_some(furthest)
    }
}

/// 窗口只调度一个在途计算。文档或解析替换后仍等其结算，避免堆叠已过期的计算。
#[derive(Default)]
pub(super) enum HighlightWork {
    #[default]
    Idle,
    Queued,
    Running {
        _task: Task<()>,
    },
}

impl HighlightWork {
    pub(super) fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub(super) fn defer(
        &mut self,
        request: HighlightRequest,
        cx: &mut Context<NativeDocumentWindow>,
    ) {
        *self = Self::Queued;
        let entity = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = entity.update(cx, |this, cx| this.start_code_highlight(request, cx));
        });
    }
}

impl NativeDocumentWindow {
    fn highlight_document(
        &self,
        document: &DocumentId,
        projection: &aline_markdown::ProjectionId,
        generation: u64,
    ) -> bool {
        self.plugins.highlight_generation() == generation
            && self
                .plugins
                .check_capability(CapabilityId::HIGHLIGHT)
                .is_ok()
            && self
                .state
                .session()
                .and_then(|session| session.document())
                .is_some_and(|current| {
                    current.core().document_id() == document
                        && current.is_parse_current()
                        && current.parsed().projection().id() == projection
                })
    }

    fn start_code_highlight(&mut self, request: HighlightRequest, cx: &mut Context<Self>) {
        let HighlightRequest {
            document,
            generation,
            block_start,
            input,
        } = request;
        let projection = input.projection.id().clone();
        if !self.highlight_document(&document, &projection, generation) {
            self.highlight_work = HighlightWork::Idle;
            cx.notify();
            return;
        }
        let job = cx
            .background_executor()
            .spawn(async move { input.compute() });
        let task = cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |this, cx| {
                this.highlight_work = HighlightWork::Idle;
                if this.highlight_document(&document, &projection, generation)
                    && let (Some(reader), Some(document)) = (
                        &mut this.reader,
                        this.state.session().and_then(|session| session.document()),
                    )
                {
                    reader.accept_highlight(document.parsed(), generation, &block_start, result);
                }
                cx.notify();
            });
        });
        self.highlight_work = HighlightWork::Running { _task: task };
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use aline_buffer::{TextBudget, TextSnapshot};
    use aline_markdown::{ParseBudget, ParseConfig, parse};

    use super::super::readonly_layout::ReaderIndex;
    use super::*;
    use crate::EditorMode;

    #[test]
    fn fenced_highlighting_maps_multiline_unicode_to_source_fragments() -> Result<(), Box<dyn Error>>
    {
        let long = "中".repeat(1500);
        let text = format!("> ```rust\n> /* 开始\n> {long}继续 */\n> fn f() {{}}\n> ```\n");
        let budget = TextBudget::new(64 * 1024);
        let snapshot = TextSnapshot::new(text, budget)?;
        let parsed = parse(&snapshot, ParseConfig::m0(), ParseBudget::m0())?;
        let reader = ReaderIndex::from_parsed(&parsed, 32, budget)?;
        let code = reader.code_starting_on_source_row(0).ok_or("代码围栏")?;
        let draw = reader.code_drawn(&parsed, code).ok_or("代码正文投影")?;
        let input = HighlightInput {
            projection: parsed.projection().clone(),
            drawn: draw,
            info: "rust".to_owned(),
            max_bytes: 64 * 1024,
        };
        let HighlightResult::Ready(spans) = input.compute() else {
            return Err("高亮失败".into());
        };
        assert!(
            spans
                .visual
                .iter()
                .any(|span| span.category == SyntaxCategory::Comment)
        );
        let mut source_comments = String::new();
        for row in 0..reader.row_count(EditorMode::Source) {
            let projection = reader.projection(&parsed, EditorMode::Source, row, 64 * 1024)?;
            let row_text = projection.drawn_text();
            let ranges = spans.source_row(&parsed, &projection);
            if !ranges.is_empty() {
                assert_eq!(reader.code_covering_source_row(row), Some(code));
            }
            for span in ranges {
                let colored = row_text.get(span.range).ok_or("源码跨度切开了字符")?;
                assert!(
                    !colored.contains(['>', '`']),
                    "围栏和引用标记不能被语法色覆盖"
                );
                if span.category == SyntaxCategory::Comment {
                    source_comments.push_str(colored);
                }
            }
        }
        assert_eq!(source_comments, format!("/* 开始{long}继续 */"));
        Ok(())
    }

    #[test]
    fn highlight_cache_bounds_entries_and_rejects_old_enable_generation()
    -> Result<(), Box<dyn Error>> {
        let snapshot = TextSnapshot::new("a".repeat(CACHE_BLOCKS + 2), TextBudget::new(128))?;
        let top = snapshot.src_offset(0)?;
        let distant = snapshot.src_offset(CACHE_BLOCKS + 1)?;
        let mut cache = HighlightCache::default();
        for start in 0..CACHE_BLOCKS {
            cache.insert(
                1,
                &snapshot.src_offset(start)?,
                &top,
                HighlightResult::Ready(HighlightSpans {
                    visual: Vec::new(),
                    source: Vec::new(),
                }),
            );
        }
        assert!(cache.spans(1, &top).is_some());
        assert!(!cache.wants(1, &distant, &top));
        assert!(cache.wants(1, &distant, &distant));
        cache.insert(1, &distant, &distant, HighlightResult::Unsupported);
        assert_eq!(cache.entries.len(), CACHE_BLOCKS);
        assert!(!cache.wants(1, &distant, &distant), "未知语言也记住结果");
        let near = snapshot.src_offset(1)?;
        assert!(cache.spans(1, &near).is_some());
        assert!(cache.spans(3, &near).is_none(), "再启用后不能显示旧结果");
        assert!(cache.wants(3, &near, &top));
        Ok(())
    }

    #[test]
    fn highlight_generation_changes_only_on_own_enable_transitions() -> Result<(), Box<dyn Error>> {
        use aline_plugin::EnabledCapabilities;

        let mut gate = crate::PluginGate::with_builtin_providers()?;
        gate.publish_enabled(EnabledCapabilities::from_ids([CapabilityId::HIGHLIGHT]));
        let enabled = gate.highlight_generation();
        gate.publish_enabled(EnabledCapabilities::from_ids([
            CapabilityId::HIGHLIGHT,
            CapabilityId::IMAGE_PREVIEW,
        ]));
        assert_eq!(gate.highlight_generation(), enabled);
        gate.publish_enabled(EnabledCapabilities::from_ids([CapabilityId::IMAGE_PREVIEW]));
        gate.publish_enabled(EnabledCapabilities::from_ids([CapabilityId::HIGHLIGHT]));
        assert_ne!(gate.highlight_generation(), enabled);
        Ok(())
    }
}
