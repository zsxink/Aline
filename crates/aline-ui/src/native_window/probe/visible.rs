//! 只在已绑定操作的候选帧观察：读取实际通知子项的布局、列表交集和查找命中字形。
//! 每次重绘独立记录，不修改 GPUI 绘制树、滚动位置或应用状态。外部复算按真实
//! Metal 显示帧取值，不能用之后的重绘补前一帧缺少的文案。
use super::{Context, M6Op, NativeDocumentWindow, ProbeState, SharedString, Window};
use gpui::{Bounds, Pixels};
use std::cell::RefCell;
use std::rc::Rc;

type NoticeWatch = Box<dyn Fn(&[Bounds<Pixels>], &Window)>;

impl ProbeState {
    pub(in super::super) fn observe_visible_frame(
        &self,
        frame: Option<u64>,
        feedback: Option<(usize, SharedString)>,
        window: &mut Window,
        cx: &mut Context<NativeDocumentWindow>,
    ) -> Option<NoticeWatch> {
        let frame = frame?;
        let active = self.m6.as_ref()?.active.as_ref()?;
        if active.candidates.last() != Some(&frame)
            || !matches!(
                active.op,
                M6Op::Open
                    | M6Op::Reopen
                    | M6Op::SetThreshold
                    | M6Op::Find { .. }
                    | M6Op::PositionSource { .. }
                    | M6Op::Input { .. }
                    | M6Op::Replace { .. }
                    | M6Op::Stale { .. }
                    | M6Op::Switch(_)
                    | M6Op::CrossBlock { .. }
            )
        {
            return None;
        }
        let find = matches!(active.op, M6Op::Find { .. });
        let edit = match &active.op {
            M6Op::Input { at, text } | M6Op::Replace { at, text, .. } => Some((*at, text.len())),
            M6Op::Stale { at, text } => Some((*at, text.len().saturating_mul(2))),
            _ => None,
        };
        let receipt = Rc::new(RefCell::new(
            if feedback.is_some() {
                "missing"
            } else {
                "none"
            }
            .to_owned(),
        ));
        let observed = receipt.clone();
        let entity = cx.entity().downgrade();
        window.defer(cx, move |_, cx| {
            let _ = entity.update(cx, |this, _| {
                let Some(reader) = this.reader.as_ref() else {
                    return;
                };
                let Some(active) = this
                    .probe
                    .as_mut()
                    .and_then(|p| p.m6.as_mut())
                    .and_then(|r| r.active.as_mut())
                else {
                    return;
                };
                if active.candidates.last() != Some(&frame) {
                    return;
                }
                let hit = if let Some((start, len)) = edit {
                    this.state
                        .session()
                        .and_then(|s| s.document())
                        .and_then(|d| reader.probe_edited_glyphs(d, start, len))
                        .unwrap_or_else(|| "missing".into())
                } else if find {
                    this.state
                        .session()
                        .and_then(|s| s.document())
                        .and_then(|d| reader.probe_find_glyphs(d))
                        .unwrap_or_else(|| "missing".into())
                } else {
                    "none".into()
                };
                active.visible.push(format!(
                    "{frame}/{}:{}/{}/{hit}",
                    reader.probe_scroll_position(),
                    reader
                        .probe_visible_row()
                        .unwrap_or_else(|| "missing".into()),
                    observed.borrow()
                ));
            });
        });
        let (index, message) = feedback?;
        Some(Box::new(move |children, window| {
            let Some(bounds) = children.get(index) else {
                return;
            };
            let clipped = bounds.intersect(&window.content_mask().bounds);
            if clipped != *bounds || message.is_empty() || message.len() > 1024 {
                return;
            }
            let hex = message
                .as_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            *receipt.borrow_mut() = format!(
                "{hex}:{}:{}:{}:{}",
                f32::from(bounds.left()),
                f32::from(bounds.top()),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height)
            );
        }))
    }
}
