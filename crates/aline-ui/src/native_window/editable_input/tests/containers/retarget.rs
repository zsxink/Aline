//! 真实阅读行投影命中、普通输入组离块和紧随其后的下一次输入。

use super::*;
use crate::native_window::readonly_hit::HitTarget;
use crate::native_window::readonly_layout::{LayoutCache, LayoutEnvironment, LayoutKey, LayoutToken};

fn reading_hit(document: &mut ReadonlyDocument, last: bool) -> Result<(HitTarget, LayoutToken), Box<dyn Error>> {
    let mut cache = LayoutCache::new(8);
    cache.prepare(LayoutKey::new(
        document, EditorMode::Visual, LayoutEnvironment::new(600., 2., 1, true, 16., 24.)?,
    ))?;
    let token = cache.token().ok_or("未布局")?;
    let index = ReaderIndex::new(document, 32)?;
    let row = if last { index.row_count(EditorMode::Visual) - 1 } else { 0 };
    let projection = index.projection(document.parsed(), EditorMode::Visual, row, 4096)?;
    let target = HitTarget::for_visual_text(document, token, projection)?;
    assert!(target.validate(document, Some(token)).is_err(), "草稿点击无权执行常规导航");
    Ok((target, token))
}

#[test]
fn draft_hit_switches_blocks_and_queued_typing_uses_new_site_with_two_undo_steps() -> TestResult {
    for (raw, first, last, sealed, typed) in [
        ("> 甲乙\n\n尾段", 5, true, "> 甲新乙\n\n尾段", "> 甲新乙\n\n尾末段"),
        ("- 甲乙\n\n尾段", 5, true, "- 甲新乙\n\n尾段", "- 甲新乙\n\n尾末段"),
        ("尾段\n\n> 甲乙", 13, false, "尾段\n\n> 甲新乙", "尾末段\n\n> 甲新乙"),
        ("尾段\n\n- 甲乙", 3, true, "尾新段\n\n- 甲乙", "尾新段\n\n- 甲末乙"),
        ("> 甲乙\n\n尾段", 13, false, "> 甲乙\n\n尾新段", "> 甲末乙\n\n尾新段"),
    ] {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let doc = state.document_mut().ok_or("文档")?;
        let opened = click_open(doc, first)?;
        let row = doc.current_snapshot()?.text().src_range(opened)?;
        let site = InputSite::for_row(doc, row, None).ok_or("首个站点")?;
        let old = InputView::new(doc, site).ok_or("首个输入投影")?;
        apply(doc, &old, InputIntent::Replace(None, "新".into()))?;
        let site = old.site.rebound(doc).ok_or("草稿站点")?;
        let current = InputView::new(doc, site).ok_or("草稿投影")?;
        let (target, token) = reading_hit(doc, last)?;
        let job = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
        let mut scheduler = InputScheduler::new();
        let owner = doc.core().document_id().clone();
        scheduler.start_retarget(&owner);
        let next = ScheduledInput::capture(InputIntent::Replace(None, "末".into()), 3, &current, doc);
        assert!(matches!(scheduler.submit(&owner, next), InputSubmission::Queued));
        let prepared = job.run()?;
        let (_, frame) = prepared.publish(&mut state, Some(token))?;
        let doc = state.document_mut().ok_or("文档")?;
        assert!(doc.is_parse_current());
        assert_eq!(doc.core().buffer_text()?, sealed);
        assert_eq!(doc.core().history_node_count(), 1);
        assert_eq!(mounted_sites(doc)?.0.len(), 1);
        assert!(!InputFrame::new(current).accepts(doc), "旧回调必须失效");
        let view = frame.active.borrow().clone().ok_or("续输投影")?;
        let snapshot = doc.current_snapshot()?;
        let next = scheduler.take_pending().ok_or("未排队")?;
        assert!(matches!(next.step(&view, &view.identity, &snapshot, doc), InputStep::Applied { changed: true, .. }));
        assert_eq!(doc.current_snapshot()?.full_text(TEXT)?, typed);
        doc.edit_core()?.commit_open_block(4)?;
        assert_eq!(doc.core().history_node_count(), 2);
        doc.checked_undo()?;
        assert_eq!(doc.core().buffer_text()?, sealed);
        doc.checked_undo()?;
        assert_eq!(doc.core().buffer_text()?, raw);
    }
    Ok(())
}

#[test]
fn draft_hit_rejects_stale_layout_version_and_changed_structure_without_sealing() -> TestResult {
    let mut state = session("> 甲乙\n\n尾段", HistoryBudget::new(8,4096), EditorMode::Visual)?;
    let doc = state.document_mut().ok_or("文档")?;
    click_open(doc, 5)?;
    type_in_container(doc, "新")?;
    let (target, token) = reading_hit(doc, true)?;
    let before = input_state(doc)?;
    assert!(target.prepare_retarget(doc, None, Ok(3), 2).is_err());
    let job = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    assert!(job.run()?.publish(&mut state, None).is_err());
    let doc = state.document_mut().ok_or("文档")?;
    assert_eq!(before, input_state(doc)?);
    let job = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    type_in_container(doc, "增")?;
    let before = input_state(doc)?;
    assert!(target.prepare_retarget(doc, Some(token), Ok(3), 2).is_err());
    assert!(job.run()?.publish(&mut state, Some(token)).is_err());
    assert_eq!(before, input_state(state.document().ok_or("文档")?)?);

    // 围栏吞并尾段，即使先前映射的字节仍合法，也不能把文字写入原先的段落。
    let mut state = session("> 甲乙\n\n尾段", HistoryBudget::new(8,4096), EditorMode::Visual)?;
    let doc = state.document_mut().ok_or("文档")?;
    click_open(doc, 0)?;
    type_in_container(doc, "```\n")?;
    let (target, token) = reading_hit(doc, true)?;
    let before = input_state(doc)?;
    let job = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    assert!(job.run().is_err());
    assert_eq!(before, input_state(doc)?);
    Ok(())
}
