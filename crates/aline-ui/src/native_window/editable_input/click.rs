//! 打开态点击从当前输入投影取落点。DocCore 独占选区与草稿，窗口执行导航和命令。
//! 阅读索引仍属于已采用的解析，只有控件命中范围随草稿移动，滚动目标不随之改写。

use aline_buffer::Affinity;
use aline_markdown::{PresentationKind, PresentationNode};
use gpui::{Pixels, Point};

use super::{CurrentSnapshot, EditorMode, InputView, PreparedLayout, ReadonlyDocument, SrcOffset};
use crate::native_window::readonly_content::{NavigationIntent, navigation_intent};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum InputClick {
    Selected,
    Jump(SrcOffset),
    Task(SrcOffset),
}

/// GPUI 对行尾右侧、行左侧、布局上下方都返回 Err。只保留由同一帧
/// 回查确认在该行右侧的候选，后续仍须按当前输入投影校验逻辑行尾。
pub(super) fn click_candidate(
    layout: &PreparedLayout,
    point: Point<Pixels>,
    line_height: Pixels,
) -> Option<Result<usize, usize>> {
    let candidate = layout.index_for_position(point).ok()?;
    if let Err(drawn) = candidate {
        let end = layout.position_for_index(drawn).ok()??;
        if !on_line_tail(point, end, line_height) {
            return None;
        }
    }
    Some(candidate)
}

fn on_line_tail(point: Point<Pixels>, end: Point<Pixels>, line_height: Pixels) -> bool {
    point.x >= end.x && point.y >= end.y && point.y < end.y + line_height
}

impl InputView {
    /// 先按旧帧身份复验，再按当前输入坐标分派。专用操作不先移动选区，
    /// 因此旧回调、组合中点击或后续命令被拒都不会留下半次选区变更。
    pub(super) fn dispatch_click(
        &self,
        document: &mut ReadonlyDocument,
        candidate: Result<usize, usize>,
    ) -> Option<InputClick> {
        if document.core().composition().is_some() {
            return None;
        }
        let (now, current) = Self::current(document)?;
        let bound = self.active(&now, &current, document.core().mode())?;
        let byte = match candidate {
            Ok(drawn) => drawn,
            Err(drawn) => {
                let suffix = bound.projection().drawn_text().get(drawn..)?;
                if self.site.mode != EditorMode::Visual
                    || self.site.cell.is_some()
                    || !(suffix.is_empty() || suffix.starts_with('\n'))
                {
                    return None;
                }
                drawn
            }
        };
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
            if candidate.is_err() {
                // 行尾空白仅用于容器内定位，不触发相邻控件。
                container?;
            } else if let Some(root) = container
                && let Some(action) = input_control(document, &current, root, selection.head())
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

#[cfg(test)]
mod tests {
    use super::on_line_tail;
    use gpui::{point, px};

    #[test]
    fn line_tail_rejects_left_and_adjacent_lines() {
        let end = point(px(28.0), px(24.0));
        let hit = |x, y| on_line_tail(point(px(x), px(y)), end, px(24.0));
        assert!(hit(28.0, 24.0));
        assert!(hit(320.0, 47.5));
        assert!(!hit(27.5, 35.0));
        assert!(!hit(320.0, 23.5));
        assert!(!hit(320.0, 48.0));
    }
}
