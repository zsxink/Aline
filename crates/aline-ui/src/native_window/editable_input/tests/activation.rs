//! 窗口通知只管理输入权。用真实文档检查封口、组合和方向选区。

use super::super::activation::{BodyAccess, EditorFocus};
use super::*;

#[test]
fn window_activation_seals_once_and_retains_reverse_selection() -> TestResult {
    for mode in [EditorMode::Visual, EditorMode::Source] {
        let mut state = session("甲乙", HistoryBudget::new(8, 4096), mode)?;
        let doc = state.document_mut().ok_or("文档")?;
        let current = doc.current_snapshot()?;
        let reverse =
            SrcSelection::new(current.text().src_offset(6)?, current.text().src_offset(3)?)?;
        let identity = doc.input_identity()?;
        doc.edit_core()?.select(&identity, &reverse)?;
        let mut focus = EditorFocus::default();
        assert!(!focus.transition(false, true, Some(doc), false));
        assert_eq!(focus.access(false, true, doc), BodyAccess::Static);
        assert_eq!(focus.access(false, false, doc), BodyAccess::Hidden);
        assert!(!focus.transition(true, true, Some(doc), false));
        assert_eq!(focus.access(true, true, doc), BodyAccess::Live);
        assert_eq!(doc.core().current_selection(), SelectionSpec::new(6, 3));
        assert_eq!(doc.core().history_node_count(), 0);
        let initial = view(doc)?;
        apply(doc, &initial, InputIntent::Replace(None, "丙".into()))?;
        assert!(focus.transition(false, true, Some(doc), false));
        assert!(!focus.transition(false, true, Some(doc), true));
        let job = super::super::activation::focus_seal(doc, 5)?.ok_or("失活未封口")?;
        doc.edit_core()?.publish_native_input(job.run()?)?;
        assert_eq!(doc.core().buffer_text()?, "甲丙");
        assert_eq!(doc.core().undo_depth(), 1);
        assert!(!focus.transition(true, true, Some(doc), false));
        assert!(!focus.transition(true, true, Some(doc), false));
        let live = view(doc)?;
        apply(doc, &live, InputIntent::Replace(None, "丁".into()))?;
        doc.edit_core()?.commit_open_block(6)?;
        assert_eq!(doc.core().buffer_text()?, "甲丙丁");
        doc.edit_core()?.undo()?;
        assert_eq!(doc.core().buffer_text()?, "甲丙");
        doc.edit_core()?.undo()?;
        assert_eq!(doc.core().current_selection(), SelectionSpec::new(6, 3));
    }
    Ok(())
}

#[test]
fn borrowed_focus_and_replaced_targets_cannot_inherit_body_access() -> TestResult {
    let mut first = session("甲", HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let doc = first.document_mut().ok_or("文档")?;
    let mut second = session("甲", HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let other = second.document_mut().ok_or("另一文档")?;
    let mut focus = EditorFocus::default();
    let old = InputFrame::new(view(doc)?);
    assert!(!focus.transition(false, false, Some(doc), false));
    assert_eq!(focus.access(false, true, doc), BodyAccess::Hidden);
    assert!(!focus.transition(true, false, Some(doc), false));
    assert_eq!(focus.access(true, false, doc), BodyAccess::Hidden);
    assert!(!focus.transition(false, true, Some(doc), false));
    assert_eq!(focus.access(false, true, other), BodyAccess::Hidden);
    assert!(!focus.transition(true, false, None, false));
    drop(first);
    assert_eq!(focus.access(false, true, other), BodyAccess::Hidden);
    assert_eq!(
        old.recovery_for(other, &InputIntent::Replace(None, "错".into())),
        InputRecovery::Reject
    );
    assert_eq!(other.core().buffer_text()?, "甲");
    assert_eq!(other.core().history_node_count(), 0);
    Ok(())
}

#[test]
fn inactive_composition_only_allows_its_natural_end() -> TestResult {
    for cancel in [false, true] {
        let mut state = session("甲", HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let doc = state.document_mut().ok_or("文档")?;
        let initial = view(doc)?;
        apply(
            doc,
            &initial,
            InputIntent::Mark(None, "ni".into(), Some(2..2)),
        )?;
        let mut focus = EditorFocus::default();
        assert!(!focus.transition(false, true, Some(doc), false));
        let access = focus.access(false, true, doc);
        assert_eq!(access, BodyAccess::Settling);
        assert!(!access.allows(&InputIntent::Mark(None, "hao".into(), None)));
        assert!(!access.allows(&InputIntent::Paste("错".into())));
        assert!(!access.allows(&InputIntent::Select(0..0)));
        let intent = if cancel {
            InputIntent::Mark(None, String::new(), None)
        } else {
            InputIntent::Replace(None, "你".into())
        };
        assert!(access.allows(&intent));
        let marked = view(doc)?;
        let callback = ScheduledInput::capture(intent.clone(), 3, &marked, doc);
        apply(doc, &marked, intent.clone())?;
        assert_eq!(focus.access(false, true, doc), BodyAccess::Static);
        assert!(!focus.access(false, true, doc).allows(&intent));
        assert!(!callback.platform_is_current(doc));
        assert_eq!(
            doc.core().buffer_text()?,
            if cancel { "甲" } else { "你甲" }
        );
        assert_eq!(doc.core().history_node_count(), usize::from(!cancel));
    }
    Ok(())
}
