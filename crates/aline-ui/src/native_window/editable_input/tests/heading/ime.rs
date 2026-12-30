//! 标题换行前后的输入法组合、撤销和排队回调。

use super::*;

#[test]
fn heading_ime_confirmation_and_plain_enter_are_separate_steps() -> TestResult {
    let mut state = at_title_end(false)?;
    let doc = state.document_mut().ok_or("没有文档")?;
    let initial = view(doc)?;
    apply(
        doc,
        &initial,
        InputIntent::Mark(None, "yi".into(), Some(2..2)),
    )?;
    let marked = view(doc)?;
    let current = doc.current_snapshot()?;
    assert!(matches!(
        marked.step(&InputIntent::LineBreak, &marked.identity, &current, doc, 2),
        InputStep::Rejected(DocError::CompositionActive)
    ));
    assert_eq!(doc.core().buffer_text()?, TITLE);
    assert_eq!(doc.core().history_node_count(), 0);
    let InputStep::Prepared(job) = marked.step(
        &InputIntent::Replace(None, "一".into()),
        &marked.identity,
        &current,
        doc,
        3,
    ) else {
        return Err("候选确认没有独立提交".into());
    };
    doc.edit_core()?.publish_native_input(job.run()?)?;
    assert_eq!(doc.core().buffer_text()?, "# 一号标题一");
    assert_eq!(doc.core().undo_depth(), 1);
    let confirmed = view(doc)?;
    apply(doc, &confirmed, InputIntent::LineBreak)?;
    doc.edit_core()?.commit_open_block(905)?;
    assert_eq!(doc.core().buffer_text()?, "# 一号标题一\n");
    assert_eq!(doc.core().undo_depth(), 2);
    doc.edit_core()?.undo()?;
    assert_eq!(doc.core().buffer_text()?, "# 一号标题一");
    doc.edit_core()?.undo()?;
    assert_eq!(doc.core().buffer_text()?, TITLE);
    Ok(())
}

#[test]
fn heading_body_ime_reprojects_own_mark_and_cancel_retains_caret() -> TestResult {
    for cancel in [false, true] {
        for explicit in [false, true] {
            let mut state = at_title_end(true)?;
            let doc = state.document_mut().ok_or("没有文档")?;
            let initial = view(doc)?;
            apply(doc, &initial, InputIntent::LineBreak)?;
            let draft = view(doc)?;
            let units = "一号标题\n".encode_utf16().count();
            let mut trigger = ScheduledInput::capture(
                InputIntent::Mark(explicit.then_some(units..units), "zheng".into(), Some(5..5)),
                2,
                &draft,
                doc,
            );
            let current = doc.current_snapshot()?;
            let InputStep::Sealed(job) = trigger.step(&draft, &draft.identity, &current, doc)
            else {
                return Err("组合前应封口".into());
            };
            let prepared = job.run()?;
            let reader =
                HeadingReader::prepare(&prepared, doc.reader_limits())?.ok_or("没有空行阅读面")?;
            let (_, frame) = reader.publish(&mut state, prepared)?;
            let doc = state.document_mut().ok_or("没有文档")?;
            assert!(trigger.after_own_seal(Some(&frame), doc));
            let body = frame.active.borrow().clone().ok_or("没有正文投影")?;
            let current = doc.current_snapshot()?;
            assert!(matches!(
                trigger.step(&body, &body.identity, &current, doc),
                InputStep::Applied { changed: true, .. }
            ));
            assert!(frame.rebind(doc));
            assert_eq!(
                doc.core().composition().ok_or("没有组合")?.candidate(),
                "zheng"
            );
            assert_eq!(doc.core().undo_depth(), 1);
            let marked = frame.active.borrow().clone().ok_or("没有组合投影")?;
            if cancel {
                apply(
                    doc,
                    &marked,
                    InputIntent::Mark(None, String::new(), Some(0..0)),
                )?;
                assert!(frame.rebind(doc));
                assert_eq!(
                    doc.core().current_selection(),
                    SelectionSpec::new(LINE.len(), LINE.len())
                );
                assert_eq!(doc.core().undo_depth(), 1);
                // 取消也会使组合预览过期，刷新后的阅读面必须还能挂载空行。
                let refresh = state.begin_parse_refresh()?.run();
                assert!(matches!(
                    state.accept_parse_refresh(refresh),
                    crate::ParseRefreshDisposition::Applied
                ));
                let doc = state.document_mut().ok_or("没有文档")?;
                let index = ReaderIndex::new(doc, 32)?;
                let row = index.source_range(doc.parsed(), EditorMode::Visual, 1)?;
                let site = InputSite::for_row(doc, row, None).ok_or("取消后空行无法挂载")?;
                assert!(site.blank);
                let after = view(doc)?;
                apply(doc, &after, InputIntent::Replace(None, "正文".into()))?;
                doc.edit_core()?.commit_open_block(904)?;
            } else {
                let current = doc.current_snapshot()?;
                let InputStep::Prepared(job) = marked.step(
                    &InputIntent::Replace(Some(0..5), "正文".into()),
                    &marked.identity,
                    &current,
                    doc,
                    3,
                ) else {
                    return Err("没有确认任务".into());
                };
                let prepared = job.run()?;
                let reader = HeadingReader::prepare(&prepared, doc.reader_limits())?
                    .ok_or("没有正文阅读面")?;
                let (_, frame) = reader.publish(&mut state, prepared)?;
                let doc = state.document_mut().ok_or("没有文档")?;
                assert!(frame.accepts(doc));
                let [heading] = doc.parsed().navigation().entries() else {
                    return Err("大纲应只有一条".into());
                };
                assert_eq!(heading.source().byte_range(), 0..TITLE.len());
                assert_eq!(heading.heading_level(), Some(1));
            }
            let doc = state.document_mut().ok_or("没有文档")?;
            assert_eq!(doc.core().buffer_text()?, "# 一号标题\n正文");
            assert_eq!(doc.core().undo_depth(), 2);
            assert!(doc.core().composition().is_none());
            doc.edit_core()?.undo()?;
            assert_eq!(doc.core().buffer_text()?, LINE);
            doc.edit_core()?.redo()?;
            assert_eq!(doc.core().buffer_text()?, "# 一号标题\n正文");
        }
    }
    Ok(())
}

#[test]
fn heading_queued_ime_updates_finish_in_order_during_seal() -> TestResult {
    for cancel in [false, true] {
        let mut state = at_title_end(false)?;
        let doc = state.document_mut().ok_or("没有文档")?;
        let title = view(doc)?;
        apply(doc, &title, InputIntent::LineBreak)?;
        let draft = view(doc)?;
        let mut queue = InputScheduler::new();
        let owner = draft.identity.document_id();
        let mark = InputIntent::Mark(None, "z".into(), Some(1..1));
        let InputSubmission::Now(trigger) =
            queue.submit(owner, ScheduledInput::capture(mark, 2, &draft, doc))
        else {
            return Err("没有组合触发键".into());
        };
        let current = doc.current_snapshot()?;
        let InputStep::Sealed(job) = trigger.step(&draft, &draft.identity, &current, doc) else {
            return Err("组合必须先封口".into());
        };
        let stale = [
            ScheduledInput::capture(
                InputIntent::Mark(Some(0..0), "旧".into(), None),
                3,
                &draft,
                doc,
            ),
            ScheduledInput::capture(InputIntent::Mark(None, "旧".into(), None), 3, &title, doc),
        ];
        queue.start_seal(trigger);
        let finish = if cancel {
            InputIntent::Mark(None, String::new(), Some(0..0))
        } else {
            InputIntent::Replace(None, "正文".into())
        };
        for intent in [InputIntent::Mark(None, "zh".into(), Some(2..2)), finish] {
            assert!(matches!(
                queue.submit(owner, ScheduledInput::capture(intent, 3, &draft, doc)),
                InputSubmission::Queued
            ));
        }
        let prepared = job.run()?;
        let reader = HeadingReader::prepare(&prepared, doc.reader_limits())?.ok_or("没有正文行")?;
        let (_, frame) = reader.publish(&mut state, prepared)?;
        let doc = state.document_mut().ok_or("没有文档")?;
        let mut trigger = queue.take_active().ok_or("缺少在途输入")?.into_input();
        assert!(trigger.after_own_seal(Some(&frame), doc));
        queue.requeue_front(trigger);
        for expected in ["z", "zh"] {
            let input = queue.take_pending().ok_or("没有排队组合")?;
            let site = frame.active.borrow().clone().ok_or("没有输入帧")?;
            let current = doc.current_snapshot()?;
            assert!(
                matches!(
                    input.step(&site, &site.identity, &current, doc),
                    InputStep::Applied { changed: true, .. }
                ),
                "{expected}"
            );
            assert!(frame.rebind(doc));
            for callback in &stale {
                let mut rejected = InputScheduler::new();
                rejected.requeue_front(callback.clone());
                rejected.advance_heading_mark(&input, &frame, doc);
                assert!(
                    !rejected
                        .take_pending()
                        .ok_or("过期事件丢失")?
                        .platform_is_current(doc)
                );
            }
            queue.advance_heading_mark(&input, &frame, doc);
            assert_eq!(
                doc.core().composition().ok_or("组合丢失")?.candidate(),
                expected
            );
        }
        let input = queue.take_pending().ok_or("组合结束丢失")?;
        let site = frame.active.borrow().clone().ok_or("没有输入帧")?;
        let current = doc.current_snapshot()?;
        match input.step(&site, &site.identity, &current, doc) {
            InputStep::Applied { .. } if cancel => {}
            InputStep::Prepared(job) if !cancel => {
                doc.edit_core()?.publish_native_input(job.run()?)?;
            }
            _ => return Err("组合没有结束".into()),
        }
        assert!(!queue.has_pending());
        assert!(doc.core().composition().is_none());
        assert_eq!(
            doc.core().buffer_text()?,
            if cancel {
                LINE
            } else {
                "# 一号标题\n正文"
            }
        );
        assert_eq!(doc.core().undo_depth(), if cancel { 1 } else { 2 });
    }
    Ok(())
}
