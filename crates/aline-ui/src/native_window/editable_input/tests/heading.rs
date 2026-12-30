//! 按真实空白会话和已有文件两条路径检查标题输入组与解析后的正文目标。

mod ime;

use super::*;
use crate::native_window::editable_input::heading::HeadingReader;
use aline_markdown::BlockKind;

const TITLE: &str = "# 一号标题";
const LINE: &str = "# 一号标题\n";
const BODY: &str = "# 一号标题\nabc";

fn at_title_end(new: bool) -> Result<ReadonlySession, Box<dyn Error>> {
    let mut state = if new {
        let mut state = ReadonlySession::new(crate::native_window::open_limits());
        let request = state.request_open()?;
        let job = state.accept_untitled(&request)?;
        state.accept_open(job.read_with(&File("")));
        state
    } else {
        reading_session(TITLE, HistoryBudget::new(8, 4096))?
    };
    let doc = state.document_mut().ok_or("没有文档")?;
    let snapshot = doc.current_snapshot()?;
    let end = snapshot.text().src_offset(snapshot.len_bytes())?;
    let selection = SrcSelection::new(end.clone(), end)?;
    let identity = doc.input_identity()?;
    assert!(doc.open_visual_at(&identity, &selection)?);
    if new {
        assert_eq!(doc.path(), Path::new(""));
        for ch in TITLE.chars() {
            let identity = doc.input_identity()?;
            doc.edit_core()?
                .type_selection(&identity, &ch.to_string(), 0)?;
        }
    }
    assert_eq!(doc.current_snapshot()?.full_text(TEXT)?, TITLE);
    assert_eq!(
        doc.core().current_selection(),
        SelectionSpec::new(TITLE.len(), TITLE.len())
    );
    assert_eq!(doc.core().history_node_count(), 0);
    Ok(state)
}

enum Timing {
    Immediate,
    Rollover,
    Refreshed,
}

fn continue_heading(new: bool, timing: Timing) -> TestResult {
    let mut state = at_title_end(new)?;
    let doc = state.document_mut().ok_or("没有文档")?;
    let initial = view(doc)?;
    apply(doc, &initial, InputIntent::LineBreak)?;
    let current = doc.current_snapshot()?;
    assert_eq!(current.full_text(TEXT)?, LINE);
    assert_eq!(doc.core().buffer_text()?, if new { "" } else { TITLE });
    assert_eq!(
        doc.core().open_block_draft(),
        Some(if new { LINE } else { "\n" })
    );
    assert_eq!(
        doc.core().current_selection(),
        SelectionSpec::new(LINE.len(), LINE.len())
    );
    assert_eq!(
        doc.core()
            .visual_block_range(&current)?
            .map(|r| r.byte_range()),
        Some(0..LINE.len())
    );
    assert_eq!(doc.core().history_node_count(), 0);
    if matches!(timing, Timing::Refreshed) {
        doc.edit_core()?.commit_open_block(902)?;
        let completion = state.begin_parse_refresh()?.run();
        assert!(matches!(
            state.accept_parse_refresh(completion),
            crate::ParseRefreshDisposition::Applied
        ));
        let doc = state.document_mut().ok_or("没有文档")?;
        assert_eq!(doc.core().buffer_text()?, LINE);
        assert_eq!(doc.core().open_block_draft(), None);
        assert_eq!(doc.core().undo_depth(), 1);
        let [heading] = doc.parsed().blocks() else {
            return Err("应只有一个标题".into());
        };
        assert_eq!(heading.kind(), BlockKind::Heading);
        assert_eq!(heading.range().byte_range(), 0..TITLE.len());
        assert!(
            doc.parsed()
                .gaps()
                .iter()
                .any(|gap| gap.range().byte_range() == (TITLE.len()..LINE.len()))
        );
        let current = doc.current_snapshot()?;
        assert_eq!(
            doc.core()
                .visual_block_range(&current)?
                .map(|r| r.byte_range()),
            Some(LINE.len()..LINE.len())
        );
    }
    let doc = state.document_mut().ok_or("没有文档")?;
    let now = if matches!(timing, Timing::Immediate) {
        2
    } else {
        902
    };
    for ch in ["a", "b", "c"] {
        let identity = doc.input_identity()?;
        doc.edit_core()?.type_selection(&identity, ch, now)?;
    }
    assert_eq!(doc.current_snapshot()?.full_text(TEXT)?, BODY);
    doc.edit_core()?.commit_open_block(903)?;
    let current = doc.current_snapshot()?;
    assert_eq!(doc.core().buffer_text()?, BODY);
    assert_eq!(
        doc.core().current_selection(),
        SelectionSpec::new(BODY.len(), BODY.len())
    );
    assert_eq!(
        doc.core()
            .visual_block_range(&current)?
            .map(|r| r.byte_range()),
        Some(LINE.len()..BODY.len())
    );
    assert_eq!(doc.core().undo_depth(), if now == 2 { 1 } else { 2 });
    Ok(())
}

#[test]
fn heading_enter_immediate() -> TestResult {
    for new in [false, true] {
        continue_heading(new, Timing::Immediate)?;
    }
    Ok(())
}

#[test]
fn heading_enter_rollover_from_untitled() -> TestResult {
    continue_heading(true, Timing::Rollover)
}
#[test]
fn heading_enter_rollover_from_file() -> TestResult {
    continue_heading(false, Timing::Rollover)
}
#[test]
fn heading_enter_refresh_from_untitled() -> TestResult {
    continue_heading(true, Timing::Refreshed)
}
#[test]
fn heading_enter_refresh_from_file() -> TestResult {
    continue_heading(false, Timing::Refreshed)
}

#[test]
fn heading_enter_keeps_suffix_and_rebinds_merged_paragraph() -> TestResult {
    for title in [
        "#",
        "# ",
        "# 一",
        "## 二",
        "### 三",
        "#### 四",
        "##### 五",
        "###### 六",
    ] {
        for suffix in ["", "\n", "\n\n", "\n下一段", "\r\n下一段", "\r\n\r\n尾"] {
            for immediate in [false, true] {
                let raw = format!("{title}{suffix}");
                let mut doc = crate::DocCore::new_editable(
                    &raw,
                    SelectionSpec::new(title.len(), title.len()),
                    DocLimits::new(TEXT, LineIndexBudget::new(128), HistoryBudget::new(8, 4096)),
                )?;
                let current = doc.current_snapshot(TEXT)?;
                let parsed =
                    aline_markdown::parse(current.text(), ParseConfig::m0(), ParseBudget::m0())?;
                let block = parsed.blocks().first().ok_or("缺少标题")?;
                let identity = doc.current_input_identity()?;
                doc.open_visual_block(&identity, &parsed, block.range(), current.selection())?;
                doc.type_selection(&identity, "\n", 0)?;
                let identity = doc.current_input_identity()?;
                doc.type_selection(&identity, "新", if immediate { 1 } else { 901 })?;
                doc.commit_open_block(902)?;
                let expected = format!("{title}\n新{suffix}");
                assert_eq!(doc.buffer_text()?, expected);
                assert!(doc.has_open_block(), "{expected:?}");
                assert_eq!(doc.undo_depth(), if immediate { 1 } else { 2 });
                let identity = doc.current_input_identity()?;
                doc.type_selection(&identity, "字", 903)?;
                doc.commit_open_block(904)?;
                assert_eq!(doc.buffer_text()?, format!("{title}\n新字{suffix}"));
                doc.undo()?;
                assert_eq!(doc.buffer_text()?, expected);
                doc.redo()?;
                assert_eq!(doc.buffer_text()?, format!("{title}\n新字{suffix}"));
                doc.undo()?;
                doc.undo()?;
                if !immediate {
                    doc.undo()?;
                }
                assert_eq!(doc.buffer_text()?, raw);
                assert_eq!(
                    doc.current_selection(),
                    SelectionSpec::new(title.len(), title.len())
                );
            }
        }
    }
    Ok(())
}

#[test]
fn heading_enter_new_branch_drops_redo_only_on_actual_input() -> TestResult {
    let mut state = at_title_end(false)?;
    let doc = state.document_mut().ok_or("没有文档")?;
    let initial = view(doc)?;
    apply(doc, &initial, InputIntent::LineBreak)?;
    doc.edit_core()?.commit_open_block(902)?;
    let identity = doc.input_identity()?;
    doc.edit_core()?.type_selection(&identity, "旧", 903)?;
    doc.edit_core()?.commit_open_block(1804)?;
    doc.edit_core()?.undo()?;
    assert_eq!(doc.core().buffer_text()?, LINE);
    let refresh = state.begin_parse_refresh()?.run();
    assert!(matches!(
        state.accept_parse_refresh(refresh),
        crate::ParseRefreshDisposition::Applied
    ));
    let doc = state.document_mut().ok_or("没有文档")?;
    let current = doc.current_snapshot()?;
    let identity = doc.input_identity()?;
    assert!(doc.open_visual_at(&identity, current.selection())?);
    assert_eq!(doc.core().redo_depth(), 1);
    let identity = doc.input_identity()?;
    doc.edit_core()?.type_selection(&identity, "新", 1805)?;
    assert_eq!(doc.core().redo_depth(), 0);
    doc.edit_core()?.commit_open_block(2706)?;
    assert_eq!(doc.core().buffer_text()?, "# 一号标题\n新");
    assert_eq!(doc.core().undo_depth(), 2);
    Ok(())
}

fn delayed_seal(
    state: &mut ReadonlySession,
    suffix: &str,
) -> Result<(NativeInputJob, ScheduledInput, InputView), Box<dyn Error>> {
    let doc = state.document_mut().ok_or("缺少文档")?;
    let before = parse_call_count();
    let initial = view(doc)?;
    apply(doc, &initial, InputIntent::LineBreak)?;
    if !suffix.is_empty() {
        let draft = view(doc)?;
        apply(doc, &draft, InputIntent::Replace(None, suffix.to_owned()))?;
    }
    let draft = view(doc)?;
    let current = doc.current_snapshot()?;
    let units = format!("{LINE}{suffix}").encode_utf16().count();
    let range = (!suffix.is_empty()).then_some(units..units);
    let trigger =
        ScheduledInput::capture(InputIntent::Replace(range, "a".into()), 902, &draft, doc);
    let InputStep::Sealed(job) = trigger.step(&draft, &draft.identity, &current, doc) else {
        return Err("跨组首字应先封口".into());
    };
    assert_eq!(parse_call_count(), before);
    Ok((job, trigger, draft))
}

#[test]
fn heading_seal_mounts_one_row_and_drains_once_before_late_refresh() -> TestResult {
    for new in [false, true] {
        for suffix in ["", "前"] {
            let mut state = at_title_end(new)?;
            let late = state.begin_parse_refresh()?.run();
            let (job, trigger, draft) = delayed_seal(&mut state, suffix)?;
            let doc = state.document_mut().ok_or("没有文档")?;
            let owner = draft.identity.document_id();
            let mut queue = InputScheduler::new();
            let InputSubmission::Now(input) = queue.submit(owner, trigger) else {
                return Err("没有触发键".into());
            };
            queue.start_seal(input);
            for intent in [
                InputIntent::Select(0..1),
                InputIntent::Replace(None, "b".into()),
                InputIntent::Replace(None, "c".into()),
            ] {
                assert!(matches!(
                    queue.submit(owner, ScheduledInput::capture(intent, 903, &draft, doc)),
                    InputSubmission::Queued
                ));
            }
            let prepared = job.run()?;
            let reader =
                HeadingReader::prepare(&prepared, doc.reader_limits())?.ok_or("没有候选阅读面")?;
            let before = parse_call_count();
            let (index, frame) = reader.publish(&mut state, prepared)?;
            let doc = state.document_mut().ok_or("没有文档")?;
            assert!(doc.is_parse_current());
            assert!(frame.accepts(doc));
            let mut mounted = Vec::new();
            for row in 0..index.row_count(EditorMode::Visual) {
                let range = index.source_range(doc.parsed(), EditorMode::Visual, row)?;
                if let Some(site) = InputSite::for_row(doc, range, frame.source_site().as_ref()) {
                    mounted.push(site.source);
                }
            }
            assert_eq!(mounted.len(), 1);
            assert_eq!(mounted[0], LINE.len()..format!("{LINE}{suffix}").len());
            let active = queue.take_active().ok_or("没有在途输入")?;
            let mut trigger = active.into_input();
            assert!(frame.continues_heading(&InputFrame::new(draft.clone())));
            assert!(trigger.after_own_seal(Some(&frame), doc));
            queue.requeue_front(trigger);
            let mut stale = 0;
            while let Some(input) = queue.take_pending() {
                let site = frame.active.borrow().clone().ok_or("没有输入帧")?;
                let current = doc.current_snapshot()?;
                match input.step(&site, &site.identity, &current, doc) {
                    InputStep::Applied { .. } => assert!(frame.rebind(doc)),
                    InputStep::StalePlatformOrigin => stale += 1,
                    _ => return Err("首字和队列应按序消费".into()),
                }
            }
            assert_eq!(stale, 1);
            assert_eq!(parse_call_count(), before);
            assert!(matches!(
                state.accept_parse_refresh(late),
                crate::ParseRefreshDisposition::Stale
            ));
            let doc = state.document_mut().ok_or("没有文档")?;
            assert_eq!(
                doc.current_snapshot()?.full_text(TEXT)?,
                format!("{LINE}{suffix}abc")
            );
            assert_eq!(doc.core().open_block_draft(), Some("abc"));
            assert_eq!(doc.core().undo_depth(), 1);
        }
    }
    Ok(())
}

#[test]
fn heading_seal_cannot_publish_after_undo_or_into_another_tab() -> TestResult {
    for undo in [true, false] {
        let mut state = at_title_end(false)?;
        let (job, _, _) = delayed_seal(&mut state, "")?;
        let prepared = job.run()?;
        let reader = HeadingReader::prepare(
            &prepared,
            state.document().ok_or("没有文档")?.reader_limits(),
        )?
        .ok_or("没有候选阅读面")?;
        if undo {
            state
                .document_mut()
                .ok_or("没有文档")?
                .edit_core()?
                .undo()?;
        } else {
            state = at_title_end(false)?;
        }
        let doc = state.document_mut().ok_or("没有文档")?;
        let before = doc.input_identity()?;
        let selection = doc.core().current_selection();
        let redo = doc.core().redo_depth();
        assert!(matches!(
            reader.publish(&mut state, prepared),
            Err(DocError::StaleResult | DocError::WrongDocument)
        ));
        let doc = state.document_mut().ok_or("没有文档")?;
        assert_eq!(doc.input_identity()?, before);
        assert_eq!(doc.core().current_selection(), selection);
        assert_eq!(doc.core().redo_depth(), redo);
        assert_eq!(doc.core().open_block_draft(), None);
        assert_eq!(doc.current_snapshot()?.full_text(TEXT)?, TITLE);
    }
    Ok(())
}

#[test]
fn heading_redo_draft_covers_its_parsed_body_once_and_keeps_the_next_block() -> TestResult {
    for (raw, remaining) in [
        (TITLE, 0),
        ("# 一号标题\n\n尾段", 2),
        ("# 一号标题\n尾段", 1),
        ("# 一号标题\n**尾段**", 1),
    ] {
        let mut state = reading_session(raw, HistoryBudget::new(8, 4096))?;
        let doc = state.document_mut().ok_or("没有文档")?;
        let snapshot = doc.current_snapshot()?;
        let end = snapshot.text().src_offset(TITLE.len())?;
        let identity = doc.input_identity()?;
        assert!(doc.open_visual_at(&identity, &SrcSelection::new(end.clone(), end)?)?);
        doc.edit_core()?.type_selection(&identity, "\nabc", 0)?;
        doc.checked_undo()?;
        doc.checked_redo()?;
        let refresh = state.begin_parse_refresh()?.run();
        assert!(matches!(
            state.accept_parse_refresh(refresh),
            crate::ParseRefreshDisposition::Applied
        ));
        let doc = state.document_mut().ok_or("没有文档")?;
        let index = ReaderIndex::new(doc, 32)?;
        let input = ContainerInput::new(doc, &index, None).ok_or("重做草稿应覆盖已解析的正文行")?;
        assert_eq!(input.presentation.projection.drawn_text(), BODY);
        assert_eq!(input.rows, 0..2);
        assert_eq!(
            index.row_count(EditorMode::Visual) - input.rows.len(),
            remaining
        );
        if remaining == 1 {
            let tail = index.content_row(2).ok_or("缺少后文")?;
            let drawn = tail.drawn.clone().ok_or("后文没有绘制范围")?;
            assert_eq!(
                doc.parsed().projection().drawn_text().get(drawn),
                Some("尾段")
            );
            assert_eq!(tail.source.start, BODY.len() + 1);
        }
        apply(
            doc,
            &input.presentation.view,
            InputIntent::Replace(None, "d".into()),
        )?;
        let input = ContainerInput::new(doc, &index, None).ok_or("输入后仍应覆盖旧阅读行")?;
        assert_eq!(input.rows, 0..2);
        assert_eq!(
            input.presentation.projection.drawn_text(),
            "# 一号标题\nabcd"
        );
    }
    Ok(())
}

#[test]
fn heading_enter_after_replacing_title_suffix_preserves_group_history() -> TestResult {
    for native in [false, true] {
        let mut state = reading_session("# abc", HistoryBudget::new(8, 4096))?;
        let doc = state.document_mut().ok_or("没有文档")?;
        let current = doc.current_snapshot()?;
        let selection =
            SrcSelection::new(current.text().src_offset(5)?, current.text().src_offset(2)?)?;
        let identity = doc.input_identity()?;
        assert!(doc.open_visual_at(&identity, &selection)?);
        doc.edit_core()?.type_selection(&identity, "x", 0)?;
        let title = view(doc)?;
        apply(doc, &title, InputIntent::LineBreak)?;
        assert_eq!(doc.current_snapshot()?.full_text(TEXT)?, "# x\n");
        let draft = view(doc)?;
        if native {
            let mut trigger =
                ScheduledInput::capture(InputIntent::Replace(None, "y".into()), 902, &draft, doc);
            let current = doc.current_snapshot()?;
            let InputStep::Sealed(job) = trigger.step(&draft, &draft.identity, &current, doc)
            else {
                return Err("没有封口任务".into());
            };
            let prepared = job.run()?;
            let reader =
                HeadingReader::prepare(&prepared, doc.reader_limits())?.ok_or("没有正文行")?;
            let (_, frame) = reader.publish(&mut state, prepared)?;
            let doc = state.document_mut().ok_or("没有文档")?;
            assert!(trigger.after_own_seal(Some(&frame), doc));
            let body = frame.active.borrow().clone().ok_or("没有输入帧")?;
            let current = doc.current_snapshot()?;
            assert!(matches!(
                trigger.step(&body, &body.identity, &current, doc),
                InputStep::Applied { changed: true, .. }
            ));
        } else {
            doc.edit_core()?.type_selection(&draft.identity, "y", 902)?;
        }
        let doc = state.document_mut().ok_or("没有文档")?;
        doc.edit_core()?.commit_open_block(903)?;
        assert_eq!(doc.core().buffer_text()?, "# x\ny");
        doc.edit_core()?.undo()?;
        assert_eq!(doc.core().buffer_text()?, "# x\n");
        doc.edit_core()?.undo()?;
        assert_eq!(doc.core().buffer_text()?, "# abc");
        assert_eq!(doc.core().current_selection(), SelectionSpec::new(5, 2));
        doc.edit_core()?.redo()?;
        doc.edit_core()?.redo()?;
        assert_eq!(doc.core().buffer_text()?, "# x\ny");
    }
    Ok(())
}
