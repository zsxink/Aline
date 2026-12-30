//! 打开态点击从当前输入投影取落点。DocCore 独占选区与草稿，窗口执行导航和命令。
//! 阅读索引仍属于已采用的解析，只有控件命中范围随草稿移动，滚动目标不随之改写。

use super::super::readonly_hit::CaretHit;
use aline_buffer::Affinity;
use aline_markdown::{PresentationKind, PresentationNode};

use super::{CurrentSnapshot, EditorMode, InputView, ReadonlyDocument, SrcOffset};
use crate::native_window::readonly_content::{NavigationIntent, navigation_intent};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum InputClick {
    Selected,
    Jump(SrcOffset),
    Task(SrcOffset),
}

impl InputView {
    /// 先按旧帧身份复验，再按当前输入坐标分派。专用操作不先移动选区，
    /// 因此旧回调、组合中点击或后续命令被拒都不会留下半次选区变更。
    pub(super) fn dispatch_hit(
        &self,
        document: &mut ReadonlyDocument,
        hit: CaretHit,
    ) -> Option<InputClick> {
        if document.core().composition().is_some() {
            return None;
        }
        let (now, current) = Self::current(document)?;
        let bound = self.active(&now, &current, document.core().mode())?;
        let byte = hit.candidate.unwrap_or_else(|drawn| drawn);
        let utf16 = bound
            .utf16_from_drawn(&bound.drawn_offset(byte).ok()?)
            .ok()?
            .code_units();
        let range = bound.utf16_range(utf16..utf16).ok()?;
        let selection = bound.editable_selection(&range).ok()??;
        if self.site.mode == EditorMode::Visual && self.site.cell.is_none() {
            let opened = document.core().visual_block_range(&current).ok()??;
            if opened.byte_range() != self.site.source {
                return None;
            }
            let roots = document.parsed().presentation();
            let start = self.site.source.start;
            let first =
                roots.partition_point(|node| node.source_range().byte_range().start < start);
            let container = roots.get(first).filter(|root| {
                root.source_range().byte_range().start == start
                    && matches!(
                        root.kind(),
                        PresentationKind::List { .. } | PresentationKind::BlockQuote { .. }
                    )
            });
            if let (Ok(glyph), Some(root)) = (hit.glyph, container)
                && let Ok(control) = bound
                    .projection()
                    .source_at(&bound.drawn_offset(glyph).ok()?, Affinity::Before)
                && let Some(action) = input_control(document, &current, root, control.value())
            {
                return Some(action);
            }
        }
        document.edit_core().ok()?.select(&now, &selection).ok()?;
        Some(InputClick::Selected)
    }
}

/// 仅检查已打开的容器，禁止按裸文本识别代码、转义或普通方括号中的任务框。
/// 解析未刷新时只复用能绑定到当前已提交基线且仍保持原文的控件。
fn input_control(
    document: &ReadonlyDocument,
    current: &CurrentSnapshot,
    node: &PresentationNode,
    hit: &SrcOffset,
) -> Option<InputClick> {
    let task = match node.kind() {
        PresentationKind::TaskMarker { .. } => true,
        PresentationKind::FootnoteReference => false,
        _ => {
            return node
                .children()
                .iter()
                .find_map(|child| input_control(document, current, child, hit));
        }
    };
    let parsed = document.parsed();
    let source = node.source_range();
    let projected = if source.snapshot_id() == current.snapshot_id() {
        source.clone()
    } else {
        document
            .core()
            .project_visual_source_range(current, source, Affinity::After)
            .ok()?
    };
    let range = projected.byte_range();
    if !range.contains(&hit.byte_offset()) {
        return None;
    }
    if source.snapshot_id() != current.snapshot_id()
        && (source.len_bytes() != projected.len_bytes()
            || parsed
                .snapshot()
                .slice(source, document.text_budget())
                .ok()?
                != current
                    .text()
                    .slice(&projected, document.text_budget())
                    .ok()?)
    {
        return None;
    }
    if task {
        Some(InputClick::Task(
            current.text().src_offset(range.start).ok()?,
        ))
    } else {
        let NavigationIntent::Jump { target } =
            navigation_intent(parsed, source.byte_range().start)?;
        Some(InputClick::Jump(
            parsed.snapshot().src_offset(target.start).ok()?,
        ))
    }
}
