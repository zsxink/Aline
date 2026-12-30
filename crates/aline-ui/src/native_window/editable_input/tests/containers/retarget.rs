//! 真实阅读行投影命中、普通输入组离块和紧随其后的下一次输入。

use super::*;
use crate::native_window::readonly_hit::HitTarget;
use crate::native_window::readonly_layout::{
    LayoutCache, LayoutEnvironment, LayoutKey, LayoutToken,
};

fn reading_hit(
    document: &mut ReadonlyDocument,
    last: bool,
) -> Result<(HitTarget, LayoutToken), Box<dyn Error>> {
    let mut cache = LayoutCache::new(8);
    cache.prepare(LayoutKey::new(
        document,
        EditorMode::Visual,
        LayoutEnvironment::new(600., 2., 1, true, 16., 24.)?,
    ))?;
    let token = cache.token().ok_or("未布局")?;
    let index = ReaderIndex::new(document, 32)?;
    let row = if last {
        index.row_count(EditorMode::Visual) - 1
    } else {
        0
    };
    let projection = index.projection(document.parsed(), EditorMode::Visual, row, 4096)?;
    let target = HitTarget::for_visual_text(document, token, projection)?;
    assert!(
        target.validate(document, Some(token)).is_err(),
        "草稿点击无权执行常规导航"
    );
    Ok((target, token))
}

#[test]
fn draft_hit_switches_blocks_and_queued_typing_uses_new_site_with_two_undo_steps() -> TestResult {
    for (raw, first, last, sealed, typed) in [
        (
            "> 甲乙\n\n尾段",
            5,
            true,
            "> 甲新乙\n\n尾段",
            "> 甲新乙\n\n尾末段",
        ),
        (
            "- 甲乙\n\n尾段",
            5,
            true,
            "- 甲新乙\n\n尾段",
            "- 甲新乙\n\n尾末段",
        ),
        (
            "尾段\n\n> 甲乙",
            13,
            false,
            "尾段\n\n> 甲新乙",
            "尾末段\n\n> 甲新乙",
        ),
        (
            "尾段\n\n- 甲乙",
            3,
            true,
            "尾新段\n\n- 甲乙",
            "尾新段\n\n- 甲末乙",
        ),
        (
            "> 甲乙\n\n尾段",
            13,
            false,
            "> 甲乙\n\n尾新段",
            "> 甲末乙\n\n尾新段",
        ),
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
        let job = scheduler.submit_retarget(job)?.ok_or("缺少离块任务")?;
        // 即使旧范围在新块中仍合法，也不得按新投影重解释；其后的语义键入仍要排水。
        let explicit = ScheduledInput::capture(
            InputIntent::Replace(Some(1..1), "错".into()),
            3,
            &current,
            doc,
        );
        assert!(matches!(
            scheduler.submit(&owner, explicit),
            InputSubmission::Queued
        ));
        let next =
            ScheduledInput::capture(InputIntent::Replace(None, "末".into()), 3, &current, doc);
        assert!(matches!(
            scheduler.submit(&owner, next),
            InputSubmission::Queued
        ));
        let prepared = job.run()?;
        let dest = scheduler.take_retarget(Some(&owner)).ok_or("目标")?;
        let (_, frame) = prepared.publish(&mut state, Some(token), dest)?;
        let doc = state.document_mut().ok_or("文档")?;
        assert!(doc.is_parse_current());
        assert_eq!(doc.core().buffer_text()?, sealed);
        assert_eq!(doc.core().history_node_count(), 1);
        assert_eq!(mounted_sites(doc)?.0.len(), 1);
        assert!(!InputFrame::new(current).accepts(doc), "旧回调必须失效");
        let view = frame.active.borrow().clone().ok_or("续输投影")?;
        let snapshot = doc.current_snapshot()?;
        let before = input_state(doc)?;
        let explicit = scheduler.take_pending().ok_or("旧范围未排队")?;
        assert!(matches!(
            explicit.step(&view, &view.identity, &snapshot, doc),
            InputStep::StalePlatformOrigin
        ));
        assert_eq!(input_state(doc)?, before);
        let next = scheduler.take_pending().ok_or("未排队")?;
        assert!(matches!(
            next.step(&view, &view.identity, &snapshot, doc),
            InputStep::Applied { changed: true, .. }
        ));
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
    let mut state = session(
        "> 甲乙\n\n尾段",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let doc = state.document_mut().ok_or("文档")?;
    click_open(doc, 5)?;
    type_in_container(doc, "新")?;
    let (target, token) = reading_hit(doc, true)?;
    let before = input_state(doc)?;
    assert!(target.prepare_retarget(doc, None, Ok(3), 2).is_err());
    let mut scheduler = InputScheduler::new();
    let owner = doc.core().document_id().clone();
    let request = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    let job = scheduler.submit_retarget(request)?.ok_or("准备任务")?;
    let dest = scheduler.take_retarget(Some(&owner)).ok_or("目标")?;
    assert!(job.run()?.publish(&mut state, None, dest).is_err());
    let doc = state.document_mut().ok_or("文档")?;
    assert_eq!(before, input_state(doc)?);
    let request = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    let job = scheduler.submit_retarget(request)?.ok_or("准备任务")?;
    type_in_container(doc, "增")?;
    let (updated, token) = reading_hit(doc, true)?;
    let next = updated.prepare_retarget(doc, Some(token), Ok(3), 3)?;
    assert!(matches!(
        scheduler.submit_retarget(next),
        Err("document.edit_refused")
    ));
    let dest = scheduler.take_retarget(Some(&owner)).ok_or("目标")?;
    let before = input_state(doc)?;
    assert!(target.prepare_retarget(doc, Some(token), Ok(3), 2).is_err());
    assert!(job.run()?.publish(&mut state, Some(token), dest).is_err());
    assert_eq!(before, input_state(state.document().ok_or("文档")?)?);

    // 围栏吞并尾段，即使先前映射的字节仍合法，也不能把文字写入原先的段落。
    let mut state = session(
        "> 甲乙\n\n尾段",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let doc = state.document_mut().ok_or("文档")?;
    click_open(doc, 0)?;
    type_in_container(doc, "```\n")?;
    let (target, token) = reading_hit(doc, true)?;
    let before = input_state(doc)?;
    let job = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    let owner = doc.core().document_id().clone();
    let mut scheduler = InputScheduler::new();
    let job = scheduler.submit_retarget(job)?.ok_or("缺少离块任务")?;
    scheduler.submit(
        &owner,
        ScheduledInput::new(InputIntent::Replace(None, "末".into()), 3),
    );
    let dest = scheduler.take_retarget(Some(&owner)).ok_or("目标")?;
    assert!(matches!(
        job.run()?.publish(&mut state, Some(token), dest),
        Err(DocError::InvalidVisualBlock)
    ));
    assert!(
        scheduler.discard_retarget_queue(),
        "异步失败后须提示续输已取消"
    );
    assert!(!scheduler.is_active());
    assert!(scheduler.take_pending().is_none(), "续输不得回放到旧块");
    assert_eq!(before, input_state(state.document().ok_or("文档")?)?);
    Ok(())
}

#[test]
fn draft_hit_document_replacement_does_not_clear_new_input_on_late_completion() -> TestResult {
    let mut state = session(
        "> 甲乙\n\n尾段",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let doc = state.document_mut().ok_or("文档")?;
    click_open(doc, 5)?;
    type_in_container(doc, "新")?;
    let (target, token) = reading_hit(doc, true)?;
    let old = doc.core().document_id().clone();
    let new = DocumentId::new();
    let mut scheduler = InputScheduler::new();
    let entered = |text: &str| ScheduledInput::new(InputIntent::Replace(None, text.into()), 3);
    let request = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    assert!(scheduler.submit_retarget(request)?.is_some());
    scheduler.submit(&old, entered("旧"));
    assert!(scheduler.take_retarget(Some(&new)).is_none());
    assert!(!scheduler.is_active() && !scheduler.has_pending());

    let request = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    assert!(scheduler.submit_retarget(request)?.is_some());
    let ticket = scheduler.retarget_ticket().ok_or("缺少任务身份")?;
    scheduler.submit(&old, entered("旧"));
    let InputSubmission::Now(input) = scheduler.submit(&new, entered("新")) else {
        return Err("新文档不应等待旧离块任务".into());
    };
    scheduler.start_direct(input);
    scheduler.submit(&new, entered("续"));
    assert!(ticket.upgrade().is_none(), "晚到的旧任务不能清理新任务句柄");
    assert!(scheduler.take_retarget(Some(&new)).is_none());
    assert_eq!(scheduler.document(), Some(&new));
    assert!(scheduler.is_active());
    assert_eq!(scheduler.pending_len(), 1);
    assert!(matches!(scheduler.take_pending().map(|item| item.intent),
        Some(InputIntent::Replace(None, text)) if text == "续"));
    Ok(())
}

#[test]
fn draft_hit_composition_and_protected_body_preserve_draft_selection_and_history() -> TestResult {
    let mut state = session(
        "> 甲乙\n\n尾段",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let doc = state.document_mut().ok_or("文档")?;
    click_open(doc, 5)?;
    type_in_container(doc, "新")?;
    let (target, token) = reading_hit(doc, true)?;
    let owner = doc.core().document_id().clone();
    let mut scheduler = InputScheduler::new();
    let request = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    let prepared = scheduler
        .submit_retarget(request)?
        .ok_or("缺少任务")?
        .run()?;
    let dest = scheduler.take_retarget(Some(&owner)).ok_or("目标")?;
    start_composition(doc, "ni")?;
    let before = input_state(doc)?;
    assert!(before.2.is_some());
    assert!(reading_hit(doc, true).is_err());
    assert!(target.prepare_retarget(doc, Some(token), Ok(3), 3).is_err());
    assert!(prepared.publish(&mut state, Some(token), dest).is_err());
    assert_eq!(input_state(state.document().ok_or("文档")?)?, before);

    // 脚注引用后的正文起点与保护区相接，当前候选不能把它升级为可编辑落点。
    let mut state = session(
        "> 甲乙\n\n尾[^1]段\n\n[^1]: 注",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let doc = state.document_mut().ok_or("文档")?;
    click_open(doc, 5)?;
    type_in_container(doc, "新")?;
    let before = input_state(doc)?;
    let (_, token) = reading_hit(doc, true)?;
    let index = ReaderIndex::new(doc, 32)?;
    let projection = index.projection(doc.parsed(), EditorMode::Visual, 2, 4096)?;
    let drawn = projection.drawn_text().find('段').ok_or("尾段")?;
    let target = HitTarget::for_visual_text(doc, token, projection)?;
    let request = target.prepare_retarget(doc, Some(token), Ok(drawn), 2)?;
    let owner = doc.core().document_id().clone();
    let work = scheduler.submit_retarget(request)?.ok_or("任务")?;
    let dest = scheduler.take_retarget(Some(&owner)).ok_or("目标")?;
    let result = work.run()?.publish(&mut state, Some(token), dest);
    assert!(matches!(
        result,
        Err(DocError::Edit(
            aline_edit::EditRefusal::ProtectedRange { .. }
        ))
    ));
    assert_eq!(input_state(state.document().ok_or("文档")?)?, before);
    Ok(())
}

#[test]
fn draft_hit_wakes_waiting_close_after_publish_or_failure_without_autosave() -> TestResult {
    use crate::native_window::{CloseFlowAction, CloseScope, NativeOpenCoordinator, open_limits};

    for (scope, success) in [(CloseScope::Current, true), (CloseScope::Window, false)] {
        let mut state = NativeOpenCoordinator::for_test(open_limits());
        let active = state.session_mut().ok_or("缺少标签")?;
        *active = session(
            "> 甲乙\n\n尾段",
            HistoryBudget::new(8, 4096),
            EditorMode::Visual,
        )?;
        let doc = active.document_mut().ok_or("缺少文档")?;
        click_open(doc, 5)?;
        type_in_container(doc, "新")?;
        let (target, token) = reading_hit(doc, true)?;
        let job = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
        let owner = doc.core().document_id().clone();
        let mut scheduler = InputScheduler::new();
        let job = scheduler.submit_retarget(job)?.ok_or("缺少离块任务")?;
        assert!(state.begin_close_flow(scope, None));
        assert!(matches!(
            state
                .advance_close_flow(scheduler.close_flow_input_busy(&state), |_, _| {})
                .action(),
            CloseFlowAction::Wait
        ));
        assert!(!scheduler.close_wakeup_ready(&state, &owner));
        let dest = scheduler.take_retarget(Some(&owner)).ok_or("目标")?;
        let active = state.session_mut().ok_or("缺少标签")?;
        let result = job.run()?.publish(active, success.then_some(token), dest);
        assert_eq!(result.is_ok(), success);
        if !success {
            assert!(!scheduler.discard_retarget_queue());
        }
        let doc = active.document_mut().ok_or("缺少文档")?;
        assert_eq!(doc.current_snapshot()?.full_text(TEXT)?, "> 甲新乙\n\n尾段");
        assert!(scheduler.close_wakeup_ready(&state, &owner));
        assert!(!scheduler.close_wakeup_ready(&state, &DocumentId::new()));
        let progress = state.advance_close_flow(scheduler.close_flow_input_busy(&state), |_, _| {});
        assert!(matches!(progress.action(), CloseFlowAction::Prompt));
        assert!(progress.closed().is_empty());
        assert!(
            !scheduler.close_wakeup_ready(&state, &owner),
            "已有询问不重复唤醒"
        );
    }
    Ok(())
}

#[test]
fn draft_hit_close_wakeup_rechecks_queue_next_job_and_composition() -> TestResult {
    use crate::native_window::{CloseFlowAction, CloseScope, NativeOpenCoordinator, open_limits};

    let mut state = NativeOpenCoordinator::for_test(open_limits());
    let active = state.session_mut().ok_or("缺少标签")?;
    *active = session(
        "> 甲乙\n\n尾段",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let doc = active.document_mut().ok_or("缺少文档")?;
    click_open(doc, 5)?;
    type_in_container(doc, "新")?;
    let owner = doc.core().document_id().clone();
    let mut scheduler = InputScheduler::new();
    let (target, token) = reading_hit(doc, true)?;
    let request = target.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    assert!(scheduler.submit_retarget(request)?.is_some());
    scheduler.submit(&owner, ScheduledInput::new(InputIntent::Escape, 3));
    assert!(state.begin_close_flow(CloseScope::Window, None));
    assert!(scheduler.take_retarget(Some(&owner)).is_some());
    assert!(
        !scheduler.close_wakeup_ready(&state, &owner),
        "排队输入尚未处理"
    );
    let next = scheduler.take_pending().ok_or("没有后续输入")?;
    scheduler.start_direct(next);
    assert!(
        !scheduler.close_wakeup_ready(&state, &owner),
        "后续任务正在准备"
    );
    assert!(scheduler.take_active().is_some());
    let doc = state
        .session_mut()
        .and_then(ReadonlySession::document_mut)
        .ok_or("缺少文档")?;
    start_composition(doc, "ni")?;
    assert!(!scheduler.close_wakeup_ready(&state, &owner), "组合未结束");
    let doc = state
        .session_mut()
        .and_then(ReadonlySession::document_mut)
        .ok_or("缺少文档")?;
    cancel_composition(doc)?;
    assert!(scheduler.close_wakeup_ready(&state, &owner));
    let progress = state.advance_close_flow(scheduler.close_flow_input_busy(&state), |_, _| {});
    assert!(matches!(progress.action(), CloseFlowAction::Prompt));
    Ok(())
}

fn row_hit(
    doc: &mut ReadonlyDocument,
    token: LayoutToken,
    row: usize,
) -> Result<HitTarget, Box<dyn Error>> {
    let projection =
        ReaderIndex::new(doc, 32)?.projection(doc.parsed(), EditorMode::Visual, row, 4096)?;
    Ok(HitTarget::for_visual_text(doc, token, projection)?)
}

#[test]
fn draft_hit_reuses_one_candidate_and_applies_only_latest_unqueued_click() -> TestResult {
    for queued_first in [false, true] {
        let mut state = session(
            "> 甲乙\n\n中段\n\n尾段",
            HistoryBudget::new(8, 4096),
            EditorMode::Visual,
        )?;
        let doc = state.document_mut().ok_or("文档")?;
        click_open(doc, 5)?;
        type_in_container(doc, "新")?;
        let owner = doc.core().document_id().clone();
        let mut scheduler = InputScheduler::new();
        let (tail, token) = reading_hit(doc, true)?;
        let middle = row_hit(doc, token, 2)?;
        let first = middle.prepare_retarget(doc, Some(token), Ok(3), 2)?;
        let work = scheduler
            .submit_retarget(first)?
            .ok_or("必须启动一次离块")?;
        let ticket = scheduler.retarget_ticket().ok_or("任务身份")?;
        let entered = || ScheduledInput::new(InputIntent::Replace(None, "末".into()), 5);
        if queued_first {
            scheduler.submit(&owner, entered());
        }
        let latest = tail
            .prepare_retarget(doc, Some(token), Ok(3), 3)?
            .with_downstream(true);
        let next = scheduler.submit_retarget(latest);
        if queued_first {
            assert!(matches!(next, Err("document.edit_refused")));
        } else {
            assert!(next?.is_none(), "第二次点击不再启动解析");
            scheduler.submit(&owner, entered());
        }
        assert!(ticket.upgrade().is_some(), "同一份候选只计算一次");
        let prepared = work.run()?;
        let target = scheduler.take_retarget(Some(&owner)).ok_or("新目标")?;
        assert_eq!(
            target.downstream, !queued_first,
            "方向必须属于最后一次接受的点击"
        );
        assert!(ticket.upgrade().is_none(), "结算后旧回调无权再操作输入队列");
        let (_, frame) = prepared.publish(&mut state, Some(token), target)?;
        let doc = state.document_mut().ok_or("文档")?;
        let snapshot = doc.current_snapshot()?;
        let view = frame.active.borrow().clone().ok_or("输入站点")?;
        let input = scheduler.take_pending().ok_or("排队输入")?;
        assert!(matches!(
            input.step(&view, &view.identity, &snapshot, doc),
            InputStep::Applied { changed: true, .. }
        ));
        assert_eq!(
            doc.current_snapshot()?.full_text(TEXT)?,
            if queued_first {
                "> 甲新乙\n\n中末段\n\n尾段"
            } else {
                "> 甲新乙\n\n中段\n\n尾末段"
            }
        );
        assert_eq!(doc.core().history_node_count(), 1);
        assert!(!scheduler.has_pending());
    }
    Ok(())
}

#[test]
fn draft_hit_replacement_protection_rejects_without_falling_back_to_first_destination() -> TestResult
{
    let mut state = session(
        "> 甲乙\n\n中段\n\n尾[^1]段\n\n[^1]: 注",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let doc = state.document_mut().ok_or("文档")?;
    click_open(doc, 5)?;
    type_in_container(doc, "新")?;
    let owner = doc.core().document_id().clone();
    let before = input_state(doc)?;
    let mut scheduler = InputScheduler::new();
    let (_, token) = reading_hit(doc, true)?;
    let middle = row_hit(doc, token, 2)?;
    let first = middle.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    let work = scheduler.submit_retarget(first)?.ok_or("准备离块")?;
    let projection =
        ReaderIndex::new(doc, 32)?.projection(doc.parsed(), EditorMode::Visual, 4, 4096)?;
    let drawn = projection.drawn_text().find('段').ok_or("尾段")?;
    let tail = HitTarget::for_visual_text(doc, token, projection)?;
    let next = tail.prepare_retarget(doc, Some(token), Ok(drawn), 3)?;
    assert!(scheduler.submit_retarget(next)?.is_none());
    scheduler.submit(
        &owner,
        ScheduledInput::new(InputIntent::Replace(None, "末".into()), 4),
    );
    let target = scheduler.take_retarget(Some(&owner)).ok_or("目标")?;
    assert!(matches!(
        work.run()?.publish(&mut state, Some(token), target),
        Err(DocError::Edit(
            aline_edit::EditRefusal::ProtectedRange { .. }
        ))
    ));
    assert!(scheduler.discard_retarget_queue());
    assert_eq!(input_state(state.document().ok_or("文档")?)?, before);
    Ok(())
}

#[test]
fn draft_hit_redirect_rejects_different_layout_or_selection_and_late_task() -> TestResult {
    let mut state = session(
        "> 甲乙\n\n中段\n\n尾段",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let doc = state.document_mut().ok_or("文档")?;
    click_open(doc, 5)?;
    type_in_container(doc, "新")?;
    let owner = doc.core().document_id().clone();
    let (tail, token) = reading_hit(doc, true)?;
    let middle = row_hit(doc, token, 2)?;
    let mut scheduler = InputScheduler::new();
    let first = middle.prepare_retarget(doc, Some(token), Ok(3), 2)?;
    let old = scheduler.submit_retarget(first)?.ok_or("准备离块")?;
    let old_ticket = scheduler.retarget_ticket().ok_or("旧任务")?;
    let mut cache = LayoutCache::new(8);
    for width in [600., 620.] {
        cache.prepare(LayoutKey::new(
            doc,
            EditorMode::Visual,
            LayoutEnvironment::new(width, 2., 1, true, 16., 24.)?,
        ))?;
    }
    let changed = cache.token().ok_or("新布局")?;
    assert_ne!(changed, token);
    let resized = row_hit(doc, changed, 4)?.prepare_retarget(doc, Some(changed), Ok(3), 3)?;
    assert!(matches!(
        scheduler.submit_retarget(resized),
        Err("document.edit_refused")
    ));

    let identity = doc.input_identity()?;
    let caret = doc.current_snapshot()?.text().src_offset(5)?;
    doc.edit_core()?
        .select(&identity, &SrcSelection::new(caret.clone(), caret)?)?;
    assert_eq!(doc.input_identity()?, identity, "只变更选区");
    let moved = tail.prepare_retarget(doc, Some(token), Ok(3), 4)?;
    assert!(matches!(
        scheduler.submit_retarget(moved),
        Err("document.edit_refused")
    ));

    scheduler.clear();
    let new = tail.prepare_retarget(doc, Some(token), Ok(3), 5)?;
    let current = scheduler.submit_retarget(new)?.ok_or("新任务")?;
    scheduler.submit(
        &owner,
        ScheduledInput::new(InputIntent::Replace(None, "末".into()), 6),
    );
    let _late = old.run()?;
    assert!(
        old_ticket.upgrade().is_none(),
        "同一文档的旧任务也不能进入新发布回调"
    );
    assert_eq!(scheduler.pending_len(), 1);
    let dest = scheduler.take_retarget(Some(&owner)).ok_or("新目标")?;
    current.run()?.publish(&mut state, Some(token), dest)?;
    let doc = state.document().ok_or("文档")?;
    assert_eq!(
        doc.core().current_selection().head(),
        "> 甲新乙\n\n中段\n\n尾".len()
    );
    assert_eq!(scheduler.pending_len(), 1);
    Ok(())
}
