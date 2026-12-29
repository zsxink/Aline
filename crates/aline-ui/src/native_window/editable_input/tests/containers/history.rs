//! 同名子行的定点输入、组合确认与取消、离块和过期回调的历史约束。

use super::*;

/// 平台确认组合：以 `confirmed` 替换候选，走窗口的确认冻结 → 发布路径。
fn confirm_composition(
    document: &mut ReadonlyDocument,
    confirmed: &str,
) -> Result<(), Box<dyn Error>> {
    let view = container_view(document)?;
    let current = document.current_snapshot()?;
    let intent = InputIntent::Replace(None, confirmed.to_owned());
    let InputStep::Prepared(job) = view.step(&intent, &view.identity, &current, document, 2) else {
        return Err("组合确认未冻结".into());
    };
    document.edit_core()?.publish_native_input(job.run()?)?;
    Ok(())
}

/// spec「多行容器有重复文字」：`- 相同\n- 相同\n  - 相同` 打开后只有一个容器
/// 站点。在第二项「相同」末尾键入只改第二项，在嵌套子项末尾键入只改子项；
/// 每次编辑前后挂载的站点都恒为这一个容器。
#[test]
fn same_name_child_rows_accept_insert_only_at_the_clicked_item() -> TestResult {
    const RAW: &str = "- 相同\n- 相同\n  - 相同";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let second = RAW.find("\n  - ").ok_or("没有嵌套子项")?;
    let opened = click_open(document, second)?;
    assert_eq!(opened, 0..RAW.len());
    // 三个列表项各占一个阅读行；键入后容器范围随草稿延长，站点仍只有它。
    let mounted = |document: &mut ReadonlyDocument| -> Result<MountedSites, Box<dyn Error>> {
        let (sites, rows) = mounted_sites(document)?;
        assert_eq!(rows, Some(0..3));
        assert_eq!(sites.len(), 1, "只有容器站点");
        assert_eq!(sites[0].0, "容器");
        assert_eq!(sites[0].1.start, 0);
        Ok((sites, rows))
    };
    mounted(document)?;
    type_in_container(document, "新")?;
    let typed = "- 相同\n- 相同新\n  - 相同";
    assert_eq!(document.current_snapshot()?.full_text(TEXT)?, typed);
    mounted(document)?;
    assert_eq!(document.core().history_node_count(), 0);

    // 把插入点移到嵌套子项末尾：窗口里这是容器输入区内的光标移动，只改打开块
    // 选区，范围不变。
    let current = document.current_snapshot()?;
    let caret = current.text().src_offset(current.len_bytes())?;
    let selection = SrcSelection::new(caret.clone(), caret)?;
    let identity = document.input_identity()?;
    document.edit_core()?.select(&identity, &selection)?;
    assert_eq!(document.core().history_node_count(), 0);
    assert_eq!(
        document
            .core()
            .visual_block_range(&current)?
            .map(|range| range.byte_range()),
        Some(0..current.len_bytes()),
        "打开块仍是整个列表（范围随草稿延长）"
    );
    assert_eq!(
        document.core().current_selection().head(),
        current.len_bytes()
    );
    type_in_container(document, "新")?;
    let typed = "- 相同\n- 相同新\n  - 相同新";
    assert_eq!(document.current_snapshot()?.full_text(TEXT)?, typed);
    mounted(document)?;
    assert_eq!(
        document.core().history_node_count(),
        1,
        "在新位置键入封口前一组输入，第二组提交前不记历史"
    );
    document.edit_core()?.commit_open_block(2)?;
    assert_eq!(document.core().buffer_text()?, typed);
    assert_eq!(
        document.core().history_node_count(),
        2,
        "两组输入各一步历史"
    );
    Ok(())
}

/// spec「多行容器有重复文字」的中文组合：在单行引用「甲」「乙」之间以及嵌套引用
/// 内层「相同」末尾开启组合。取消后草稿、选区、历史与组合状态全部回到组合前；
/// 确认后恰一步历史，一步撤销恢复原文与组合前选区，重做恢复确认结果。
#[test]
fn ime_cancel_restores_state_and_confirm_adds_one_undoable_step_on_container_rows() -> TestResult {
    // (源码, 组合位置)
    const CASES: [(&str, usize); 2] = [("> 甲乙\n\n尾段", 5), ("> 相同\n>\n> > 相同", 21)];
    for (raw, caret) in CASES {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        let block_end = raw.find("\n\n").unwrap_or(raw.len());
        let opened = click_open(document, caret)?;
        assert_eq!(opened, 0..block_end, "{raw:?}");
        let before = input_state(document)?;
        assert_eq!(before.0, raw);
        assert_eq!(before.4, SelectionSpec::new(caret, caret), "{raw:?}");

        start_composition(document, "ni")?;
        let composing = input_state(document)?;
        assert_eq!(composing.0, raw, "{raw:?} 组合期间正文不变");
        assert_eq!(composing.1.as_deref(), Some("ni"), "{raw:?} 草稿是候选");
        assert_eq!(
            composing.2,
            Some((caret..caret, "ni".to_owned())),
            "{raw:?}"
        );
        assert_eq!(composing.5, 0, "{raw:?} 组合不产生历史");
        // 组合期间候选计入草稿，容器范围随草稿延长，站点仍只有容器。
        let (sites, _) = mounted_sites(document)?;
        assert_eq!(
            sites,
            vec![("容器", 0..block_end + "ni".len())],
            "{raw:?} 组合期间站点唯一"
        );

        cancel_composition(document)?;
        assert_eq!(input_state(document)?, before, "{raw:?} 取消后回到组合前");

        start_composition(document, "ni")?;
        confirm_composition(document, "你")?;
        let expected = format!("{}你{}", &raw[..caret], &raw[caret..]);
        let confirmed = input_state(document)?;
        assert_eq!(confirmed.0, expected, "{raw:?} 确认结果");
        assert_eq!(confirmed.1, None, "{raw:?} 确认后没有草稿");
        assert_eq!(confirmed.2, None, "{raw:?} 确认后组合结束");
        let head = caret + "你".len();
        assert_eq!(
            confirmed.4,
            SelectionSpec::new(head, head),
            "{raw:?} 插入点在「你」之后"
        );
        assert_eq!(confirmed.5, 1, "{raw:?} 确认恰一步历史");
        document.checked_undo()?;
        assert_eq!(
            document.core().buffer_text()?,
            raw,
            "{raw:?} 一步撤销恢复原文"
        );
        assert_eq!(
            document.core().current_selection(),
            SelectionSpec::new(caret, caret),
            "{raw:?} 撤销恢复组合前选区"
        );
        assert_eq!(
            document.core().history_node_count(),
            1,
            "{raw:?} 没有空历史步"
        );
        document.checked_redo()?;
        assert_eq!(
            document.core().buffer_text()?,
            expected,
            "{raw:?} 重做恢复确认结果"
        );
    }
    Ok(())
}

/// 已有普通输入组时开启组合：窗口先封口输入组（一步历史）再进入组合。取消组合
/// 只丢弃候选，封口后的文字与那一步历史保持，不新增空历史；确认后再加一步。
#[test]
fn ime_cancel_after_typing_seal_keeps_typed_text_without_extra_history() -> TestResult {
    const RAW: &str = "> 甲乙\n\n尾段";
    const TYPED: &str = "> 甲新乙\n\n尾段";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let opened = click_open(document, 5)?;
    assert_eq!(opened, 0..8);
    type_in_container(document, "新")?;
    let view = container_view(document)?;
    let current = document.current_snapshot()?;
    let trigger = InputIntent::Mark(None, "ni".to_owned(), Some(2..2));
    let InputStep::Sealed(job) = view.step(&trigger, &view.identity, &current, document, 2) else {
        return Err("已有输入组时组合起始必须先封口".into());
    };
    document.edit_core()?.publish_native_input(job.run()?)?;
    assert_eq!(document.core().buffer_text()?, TYPED);
    assert_eq!(document.core().history_node_count(), 1);

    let view = container_view(document)?;
    let current = document.current_snapshot()?;
    let identity = document.input_identity()?;
    assert!(matches!(
        view.step(&trigger, &identity, &current, document, 3),
        InputStep::Applied { changed: true, .. }
    ));
    let composing = input_state(document)?;
    assert_eq!(composing.2, Some((8..8, "ni".to_owned())));
    // 组合期间候选计入草稿，容器范围随草稿延长，站点仍只有容器。
    let quote_end = TYPED.find("\n\n").ok_or("没有块尾")?;
    assert_eq!(
        mounted_sites(document)?,
        (vec![("容器", 0..quote_end + "ni".len())], Some(0..1))
    );
    cancel_composition(document)?;
    let cancelled = input_state(document)?;
    assert_eq!(cancelled.0, TYPED);
    assert_eq!(cancelled.1, None, "取消后没有候选草稿");
    assert_eq!(cancelled.2, None);
    assert_eq!(cancelled.4, SelectionSpec::new(8, 8), "选区回到组合前");
    assert_eq!(cancelled.5, 1, "取消不增加历史");

    start_composition(document, "hao")?;
    confirm_composition(document, "好")?;
    let confirmed = input_state(document)?;
    assert_eq!(confirmed.0, "> 甲新好乙\n\n尾段");
    assert_eq!(confirmed.5, 2, "确认恰加一步历史");
    document.checked_undo()?;
    assert_eq!(document.core().buffer_text()?, TYPED);
    assert_eq!(
        document.core().current_selection(),
        SelectionSpec::new(8, 8)
    );
    Ok(())
}

/// spec「单行引用中间插入」：单行引用（容器路径）插入「新」后，一步撤销恢复内容与
/// 插入前选区，重做恢复插入。离块无论是提交还是点击相邻段触发 retarget，都只为
/// 那一次编辑记一步历史；离块后相邻段「尾段」成为唯一普通站点，引用行因起点与
/// 打开块不一致不再有输入站点。
#[test]
fn quote_insert_undo_redo_and_leaving_block_add_only_the_edit_history() -> TestResult {
    const RAW: &str = "> 甲乙\n\n尾段";
    const TYPED: &str = "> 甲新乙\n\n尾段";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    click_open(document, 5)?;
    type_in_container(document, "新")?;
    document.edit_core()?.commit_open_block(2)?;
    assert_eq!(document.core().buffer_text()?, TYPED);
    assert_eq!(document.core().history_node_count(), 1, "提交只记一步历史");
    assert!(
        document.core().has_open_block(),
        "提交封口输入组但保持块打开"
    );
    assert_eq!(document.core().open_block_draft(), None);
    refresh_parse(&mut state)?;
    let document = state.document_mut().ok_or("没有文档")?;
    document.checked_undo()?;
    assert_eq!(document.core().buffer_text()?, RAW);
    assert_eq!(document.core().buffer_selection().head(), 5);
    document.checked_redo()?;
    assert_eq!(document.core().buffer_text()?, TYPED);

    // 点击相邻段离块：输入组已封口，retarget 自身不记历史，历史仍只有那次编辑。
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    click_open(document, 5)?;
    type_in_container(document, "新")?;
    document.edit_core()?.commit_open_block(3)?;
    assert_eq!(document.core().history_node_count(), 1);
    refresh_parse(&mut state)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let tail = TYPED.find("尾段").ok_or("没有尾段")?;
    assert_eq!(click_open(document, tail)?, tail..TYPED.len());
    assert_eq!(document.core().buffer_text()?, TYPED);
    assert_eq!(document.core().history_node_count(), 1, "离块不增加历史步");
    assert_eq!(
        document.core().current_selection(),
        SelectionSpec::new(tail, tail)
    );
    assert_eq!(
        mounted_sites(document)?,
        (vec![("普通", tail..TYPED.len())], None),
        "离块后只有尾段的普通站点"
    );
    let index = ReaderIndex::new(document, 32)?;
    let quote_row = index.source_range(document.parsed(), EditorMode::Visual, 0)?;
    assert_eq!(quote_row.byte_range().start, 2, "引用文字行从前缀之后开始");
    assert!(
        InputSite::for_row(document, quote_row, None).is_none(),
        "引用行回到普通路径且起点与打开块不一致，不挂输入"
    );
    Ok(())
}

/// spec「同一容器内有保护内容或已失效的目标」的失效回调：打开单行引用（容器路径）
/// 取得的输入视图，在 (a) 点击相邻段触发 retarget、(b) 普通输入组封口并重解析之后
/// 重放 `Replace`，一律返回 `StaleResult`，拒绝前后的正文、草稿、组合、选区与历史
/// 逐项相同。
#[test]
fn stale_container_callback_is_rejected_without_changing_state() -> TestResult {
    const RAW: &str = "> 甲乙\n\n尾段";
    const TYPED: &str = "> 甲新乙\n\n尾段";

    // (a) 点击相邻段触发 retarget：旧容器的回调随旧打开块失效。
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    click_open(document, 5)?;
    let old = container_view(document)?;
    let tail = RAW.find("尾段").ok_or("没有尾段")?;
    assert_eq!(click_open(document, tail)?, tail..RAW.len());
    let before = input_state(document)?;
    assert_eq!(before.0, RAW);
    assert!(matches!(
        apply(document, &old, InputIntent::Replace(None, "旧".to_owned())),
        Err(DocError::StaleResult)
    ));
    assert_eq!(input_state(document)?, before);

    // (b) 封口普通输入组后重解析：旧视图的身份与行覆盖都不再对应当前帧。
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    click_open(document, 5)?;
    let old = container_view(document)?;
    type_in_container(document, "新")?;
    let current = document.current_snapshot()?;
    let identity = document.input_identity()?;
    let job = prepare_input_seal(&identity, &current, document, 3)?.ok_or("缺少封口")?;
    document.edit_core()?.publish_native_input(job.run()?)?;
    assert_eq!(document.core().buffer_text()?, TYPED);
    refresh_parse(&mut state)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let before = input_state(document)?;
    assert_eq!(before.0, TYPED);
    assert_eq!(before.5, 1);
    assert!(matches!(
        apply(document, &old, InputIntent::Replace(None, "旧".to_owned())),
        Err(DocError::StaleResult)
    ));
    assert_eq!(input_state(document)?, before);
    // 重解析后的新帧仍接通：容器是唯一站点，键入落在同一引用里。
    let block_end = TYPED.find("\n\n").ok_or("没有块尾")?;
    assert_eq!(
        mounted_sites(document)?,
        (vec![("容器", 0..block_end)], Some(0..1))
    );
    assert_eq!(type_through_site(document, "文")?, "> 甲新文乙\n\n尾段");
    Ok(())
}
