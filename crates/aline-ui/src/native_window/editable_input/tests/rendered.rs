//! 通过窗口实际消费的输入意图验证可见 UTF-16 与源码范围。

use super::*;

#[test]
fn visual_ime_confirms_once_and_cancels_reversed_selection_without_exposing_markers() -> TestResult
{
    for (raw, edited, start, end) in [
        ("**甲乙**", "**甲新乙**", 2, 5),
        ("[甲乙](url)", "[甲新乙](url)", 1, 4),
    ] {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let doc = state.document_mut().ok_or("文档")?;
        let first = view(doc)?;
        apply(doc, &first, InputIntent::Select(1..1))?;
        apply(
            doc,
            &first,
            InputIntent::Move {
                forward: false,
                extend: true,
            },
        )?;
        assert_eq!(
            doc.core().current_selection(),
            SelectionSpec::new(end, start)
        );
        apply(
            doc,
            &first,
            InputIntent::Mark(None, "**".into(), Some(2..2)),
        )?;
        let marked = view(doc)?;
        assert_eq!(
            marked.bound(&marked.identity).ok_or("组合")?.drawn_text(),
            "**乙"
        );
        apply(
            doc,
            &marked,
            InputIntent::Mark(Some(0..2), String::new(), Some(0..0)),
        )?;
        assert_eq!(
            doc.core().current_selection(),
            SelectionSpec::new(end, start)
        );
        assert_eq!(doc.core().history_node_count(), 0);
        let initial = view(doc)?;
        apply(doc, &initial, InputIntent::Select(1..1))?;
        apply(
            doc,
            &initial,
            InputIntent::Mark(None, "n".into(), Some(1..1)),
        )?;
        let next = view(doc)?;
        apply(
            doc,
            &next,
            InputIntent::Mark(Some(1..2), "ni".into(), Some(2..2)),
        )?;
        assert!(apply(doc, &next, InputIntent::Replace(Some(1..2), "旧".into())).is_err());
        let current = view(doc)?;
        assert_eq!(
            current.bound(&current.identity).ok_or("候选")?.drawn_text(),
            "甲ni乙"
        );
        apply(doc, &current, InputIntent::Replace(Some(1..3), "新".into()))?;
        assert_eq!(doc.core().buffer_text()?, edited);
        assert_eq!(doc.core().undo_depth(), 1);
        doc.checked_undo()?;
        assert_eq!(doc.core().buffer_text()?, raw);
    }
    Ok(())
}

#[test]
fn visible_delete_and_shift_do_not_capture_adjacent_hidden_syntax() -> TestResult {
    for (raw, point, forward, expected) in [
        ("[甲乙](url)乙", 2, false, "[甲](url)乙"),
        ("[甲乙](url)乙", 2, true, "[甲乙](url)"),
        ("甲**乙丙**丁", 3, false, "甲**乙**丁"),
        ("甲**乙丙**丁", 3, true, "甲**乙丙**"),
        ("甲&amp;乙", 2, false, "甲乙"),
        (r"甲\*乙", 1, true, "甲乙"),
    ] {
        for extend in [false, true] {
            let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
            let doc = state.document_mut().ok_or("文档")?;
            let input = view(doc)?;
            apply(doc, &input, InputIntent::Select(point..point))?;
            if extend {
                apply(doc, &input, InputIntent::Move { forward, extend })?;
            }
            apply(doc, &input, InputIntent::Delete { forward, count: 1 })?;
            assert_eq!(
                doc.current_snapshot()?.full_text(TEXT)?,
                expected,
                "{raw} {extend}"
            );
            doc.checked_undo()?;
            assert_eq!(doc.core().buffer_text()?, raw);
        }
    }
    Ok(())
}

#[test]
fn rendered_fixtures_keep_visible_draft_commit_and_reopened_text() -> TestResult {
    for line in include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rendered-editing.tsv"
    ))
    .lines()
    .skip(1)
    {
        let fields: Vec<_> = line.split('\t').collect();
        let [name, raw, byte, before, typed, source, after, _] = fields.as_slice() else {
            return Err("错误夹具".into());
        };
        let mut state = reading_session(raw, HistoryBudget::new(8, 4096))?;
        let doc = state.document_mut().ok_or("文档")?;
        assert_eq!(doc.parsed().projection().drawn_text(), *before, "{name}");
        let current = doc.current_snapshot()?;
        let point = current.text().src_offset(byte.parse()?)?;
        let id = doc.input_identity()?;
        doc.open_visual_at(&id, &SrcSelection::new(point.clone(), point)?)?;
        let initial = view(doc)?;
        assert_eq!(
            initial.bound(&initial.identity).ok_or("开块")?.drawn_text(),
            *before,
            "{name}"
        );
        apply(doc, &initial, InputIntent::Replace(None, typed.to_string()))?;
        let draft = view(doc)?;
        assert_eq!(
            draft.bound(&draft.identity).ok_or("草稿")?.drawn_text(),
            *after,
            "{name}"
        );
        assert_eq!(doc.current_snapshot()?.full_text(TEXT)?, *source);
        doc.edit_core()?.commit_open_block(902)?;
        let sealed = view(doc)?;
        assert_eq!(
            sealed.bound(&sealed.identity).ok_or("封口")?.drawn_text(),
            *after
        );
        doc.edit_core()?.escape(903)?;
        let refreshed = state.begin_parse_refresh()?.run();
        assert!(matches!(
            state.accept_parse_refresh(refreshed),
            crate::ParseRefreshDisposition::Applied
        ));
        let doc = state.document_mut().ok_or("离块")?;
        assert_eq!(doc.parsed().projection().drawn_text(), *after);
        assert_eq!(doc.core().buffer_text()?, *source);
        assert_eq!(doc.core().undo_depth(), 1);
    }
    Ok(())
}

#[test]
fn dialog_edits_only_the_current_object_after_typing_beside_it() -> TestResult {
    use crate::native_window::insert_dialog::{InsertAnchor, InsertKind, insert_edit};
    for (kind, raw, expected) in [
        (
            InsertKind::Link,
            "**甲乙** [图](url \"注\") $x$",
            "**甲新乙** [图](new \"注\") $x$",
        ),
        (
            InsertKind::Image,
            "**甲乙** ![图](url) $x$",
            "**甲新乙** ![图](new) $x$",
        ),
    ] {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let doc = state.document_mut().ok_or("文档")?;
        let initial = view(doc)?;
        apply(doc, &initial, InputIntent::Select(1..1))?;
        apply(doc, &initial, InputIntent::Replace(None, "新".into()))?;
        let draft = view(doc)?;
        assert_eq!(
            draft.bound(&draft.identity).ok_or("草稿")?.drawn_text(),
            "甲新乙 图 $x$"
        );
        apply(doc, &draft, InputIntent::Select(4..4))?;
        let current = doc.current_snapshot()?;
        let object = aline_markdown::InlineTarget::at(
            doc.insertion_parse(current.text())?.as_ref(),
            &current.selection().range(),
            kind.markup_kind(),
        )
        .ok_or("目标")?;
        let anchor = InsertAnchor::for_object(object, current.text(), doc.text_budget())?;
        let edit = insert_edit(kind, "图", "new", &anchor).map_err(|_| "构件")?;
        let identity = doc.input_identity()?;
        doc.commit_source_edit(&identity, edit, 100)?;
        assert_eq!(doc.core().buffer_text()?, expected);
        doc.checked_undo()?;
        assert_eq!(doc.core().buffer_text()?, raw.replace("甲乙", "甲新乙"));
        doc.checked_undo()?;
        assert_eq!(doc.core().buffer_text()?, raw);
    }
    Ok(())
}

#[test]
fn late_refresh_theme_scroll_and_close_do_not_reuse_rendered_input() -> TestResult {
    use crate::ParseRefreshDisposition;
    use crate::native_window::readonly_layout::{
        LayoutCache, LayoutEnvironment, LayoutKey, RestoreState,
    };
    let mut state = session(
        "> - **甲乙**\n\n尾段",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let doc = state.document_mut().ok_or("文档")?;
    let index = ReaderIndex::new(doc, 32)?;
    let mut cache = LayoutCache::new(8);
    let mode = EditorMode::Visual;
    cache.prepare(LayoutKey::new(
        doc,
        mode,
        LayoutEnvironment::new(600., 2., 1, true, 16., 24.)?,
    ))?;
    let old = cache.token().ok_or("布局")?;
    let owner = doc.core().document_id().clone();
    let mut restores = RestoreState::new(owner.clone(), doc.parsed().snapshot().id().clone());
    let anchor = index.anchor(doc.parsed(), mode, 1, 2.)?;
    let pending = restores.begin(anchor.clone(), 1, old)?;
    let initial = ContainerInput::new(doc, &index, None).ok_or("容器")?;
    let input = &initial.presentation.view;
    apply(doc, input, InputIntent::Select(1..1))?;
    apply(doc, input, InputIntent::Replace(None, "新".into()))?;
    let refresh = state.begin_parse_refresh()?;
    let doc = state.document_mut().ok_or("文档")?;
    let first = ContainerInput::new(doc, &index, None).ok_or("草稿")?;
    let input = &first.presentation.view;
    apply(doc, input, InputIntent::Replace(None, "增".into()))?;
    cache.prepare(LayoutKey::new(
        doc,
        mode,
        LayoutEnvironment::new(360., 2., 2, true, 20., 32.)?,
    ))?;
    let new = cache.token().ok_or("新布局")?;
    assert_ne!(old, new);
    assert!(!cache.record(old, 0, 24.));
    assert!(cache.record(new, 0, 64.));
    let scrolled = restores.begin(anchor, 1, new)?;
    assert!(restores.take_for_row(&pending, &owner, new, 1).is_none());
    restores.cancel_current();
    assert!(restores.take_for_row(&scrolled, &owner, new, 1).is_none());
    assert!(matches!(
        state.accept_parse_refresh(refresh.run()),
        ParseRefreshDisposition::Stale
    ));
    let doc = state.document_mut().ok_or("文档")?;
    assert!(apply(doc, input, InputIntent::Replace(Some(1..2), "旧".into())).is_err());
    let current = ContainerInput::new(doc, &index, None).ok_or("最新草稿")?;
    assert_eq!(current.presentation.projection.drawn_text(), "甲新增乙");
    assert_eq!(
        doc.current_snapshot()?.full_text(TEXT)?,
        "> - **甲新增乙**\n\n尾段"
    );
    assert_eq!(doc.core().history_node_count(), 0);
    doc.edit_core()?.escape(4)?;
    doc.checked_undo()?;
    let last = state.begin_parse_refresh()?;
    assert!(matches!(
        state.close_document(),
        crate::CloseDisposition::Closed
    ));
    assert!(matches!(
        state.accept_parse_refresh(last.run()),
        ParseRefreshDisposition::Stale
    ));
    assert!(state.document().is_none());
    Ok(())
}

#[test]
#[ignore = "V-05 本机 release 诊断，计时不作为单元测试断言"]
fn rendered_edit_long_document_cost() -> TestResult {
    use crate::native_window::readonly_content::ContentIndex;
    use std::time::Instant;
    for bytes in [32 * 1024, 128 * 1024, 1024 * 1024] {
        let mut raw = String::from("> - **甲乙** [链接](url)\n\n");
        let paragraph = format!("{}\n\n", "中文长文".repeat(40));
        while raw.len() + paragraph.len() <= bytes {
            raw.push_str(&paragraph);
        }
        raw.extend(std::iter::repeat_n('a', bytes - raw.len()));
        let raw = Box::leak(raw.into_boxed_str());
        let mut state = ReadonlySession::new(crate::native_window::open_limits());
        let request = state.request_open()?;
        let job = state
            .accept_selection(&request, Some(vec!["long.md".into()]))?
            .ok_or("打开")?;
        state.accept_open(job.read_with(&File(raw)));
        let doc = state.document_mut().ok_or("长文")?;
        let index = ReaderIndex::new(doc, 1_000_000)?;
        let parsed = parse_call_count();
        let id = doc.input_identity()?;
        let point = doc.current_snapshot()?.text().src_offset(9)?;
        let open = Instant::now();
        assert!(doc.open_visual_at(&id, &SrcSelection::new(point.clone(), point)?)?);
        let mut input = ContainerInput::new(doc, &index, None).ok_or("开块")?;
        let open_ns = open.elapsed().as_nanos();
        let mut data = [Vec::new(), Vec::new(), Vec::new()];
        for step in 0..25 {
            let start = Instant::now();
            apply(
                doc,
                &input.presentation.view,
                InputIntent::Replace(None, "新".into()),
            )?;
            let key = start.elapsed().as_nanos();
            let start = Instant::now();
            input = ContainerInput::new(doc, &index, None).ok_or("重排")?;
            let view = &input.presentation.view;
            let bound = view.bound(&view.identity).ok_or("绑定")?;
            let local = bound.editing().ok_or("编辑")?.semantics();
            std::hint::black_box(ContentIndex::new(local, 32)?);
            let reflow = start.elapsed().as_nanos();
            assert_eq!(
                bound.drawn_text(),
                format!("甲{}乙 链接", "新".repeat(step + 1))
            );
            let start = Instant::now();
            for row in step + 1..step + 11 {
                std::hint::black_box(index.projection(
                    doc.parsed(),
                    EditorMode::Visual,
                    row,
                    64 * 1024,
                )?);
            }
            let scroll = start.elapsed().as_nanos();
            if step >= 5 {
                for (bucket, value) in data.iter_mut().zip([key, reflow, scroll]) {
                    bucket.push(value);
                }
            }
        }
        assert_eq!(parse_call_count(), parsed, "逐键不得触发文档解析");
        eprintln!("bytes={bytes} open_ns={open_ns}");
        for (name, mut samples) in ["key", "rebind", "scroll10"].into_iter().zip(data) {
            samples.sort_unstable();
            eprintln!(
                "{name} ns p50={} p95={} max={} samples={samples:?}",
                samples[9], samples[18], samples[19]
            );
        }
    }
    Ok(())
}

#[test]
fn synchronous_mark_anchor_only_answers_the_current_mark_start() -> TestResult {
    let mut state = session("**甲乙**", HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let doc = state.document_mut().ok_or("文档")?;
    let first = view(doc)?;
    apply(doc, &first, InputIntent::Select(1..1))?;
    apply(
        doc,
        &first,
        InputIntent::Mark(None, "ni".into(), Some(2..2)),
    )?;
    let marked = view(doc)?;
    let bound = marked.bound(&marked.identity).ok_or("组合绑定")?;
    let bounds = Bounds::new(point(px(380.), px(206.)), size(px(1.), px(28.5)));
    let anchor = MarkAnchor {
        marked: bound.utf16_range(1..3)?,
        bounds,
    };
    assert_eq!(anchor.bounds_for(&bound.utf16_range(1..3)?), Some(bounds));
    assert_eq!(anchor.bounds_for(&bound.utf16_range(1..1)?), Some(bounds));
    assert_eq!(anchor.bounds_for(&bound.utf16_range(2..3)?), None);
    assert_eq!(anchor.bounds_for(&bound.utf16_range(1..4)?), None);
    assert_eq!(
        anchor.bounds_for(
            &first
                .bound(&first.identity)
                .ok_or("原始绑定")?
                .utf16_range(1..1)?
        ),
        None
    );
    Ok(())
}

#[test]
fn restored_hidden_source_caret_never_authorizes_visual_writes() -> TestResult {
    for (raw, byte) in [("[甲](url)乙", 7), ("甲&amp;乙", 5), ("甲**乙**丙", 4)] {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let doc = state.document_mut().ok_or("文档")?;
        let id = doc.input_identity()?;
        let point = doc.current_snapshot()?.text().src_offset(byte)?;
        doc.edit_core()?
            .select(&id, &SrcSelection::new(point.clone(), point)?)?;
        let input = view(doc)?;
        for intent in [
            InputIntent::Replace(None, "X".into()),
            InputIntent::Mark(None, "x".into(), None),
            InputIntent::Delete {
                forward: true,
                count: 1,
            },
            InputIntent::Paste("x".into()),
        ] {
            assert!(apply(doc, &input, intent).is_err(), "{raw}");
            assert_eq!(doc.current_snapshot()?.full_text(TEXT)?, raw);
            assert_eq!(
                doc.core().current_selection(),
                SelectionSpec::new(byte, byte)
            );
            assert_eq!(doc.core().history_node_count(), 0);
        }
    }
    Ok(())
}

#[test]
fn reference_link_keeps_external_definition_while_its_label_changes() -> TestResult {
    for raw in [
        "[甲乙][id]\n\n[id]: https://example.org",
        "[甲乙][MASSE]\n\n[Maße]: https://example.org",
        "[id]: https://example.org\n\n[甲乙][ID]",
    ] {
        let mut state = reading_session(raw, HistoryBudget::new(8, 4096))?;
        let doc = state.document_mut().ok_or("文档")?;
        let current = doc.current_snapshot()?;
        let at = current.text().src_offset(raw.find('乙').ok_or("标签")?)?;
        let id = doc.input_identity()?;
        doc.open_visual_at(&id, &SrcSelection::new(at.clone(), at)?)?;
        let row = doc.parsed().blocks().first().ok_or("段落")?.range().clone();
        for expected in ["甲乙", "甲新乙"] {
            let site = InputSite::for_row(doc, row.clone(), None).ok_or("站点")?;
            let input = InputView::new(doc, site).ok_or("绑定")?;
            let bound = input.bound(&input.identity).ok_or("投影")?;
            assert_eq!(bound.drawn_text(), expected);
            assert_eq!(
                bound
                    .editing()
                    .ok_or("正文")?
                    .link_at(&bound.drawn_offset(0)?)?,
                Some("https://example.org")
            );
            if expected == "甲乙" {
                apply(doc, &input, InputIntent::Replace(None, "新".into()))?;
            }
        }
        assert_eq!(
            doc.current_snapshot()?.full_text(TEXT)?,
            raw.replace("甲乙", "甲新乙")
        );
    }
    Ok(())
}
