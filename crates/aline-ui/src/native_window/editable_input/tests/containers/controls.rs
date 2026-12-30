//! 任务框、表格与脚注的专用命中分派，以及保护区、组合和过期目标的拒绝行为。

use super::*;

use crate::native_window::{markdown_commands, readonly_content, table_commands};

/// 窗口点击任务框时的命中：阅读行投影里精度为 Synthetic、且与解析器任务标记同一
/// 起点的零宽范围（`accept_reading_hit` 对该命中分流到任务切换，不开块）。
fn task_marker_hit(
    document: &ReadonlyDocument,
    index: &ReaderIndex,
    row: usize,
) -> Result<Range<usize>, Box<dyn Error>> {
    let projection = index.projection(document.parsed(), EditorMode::Visual, row, 64 * 1024)?;
    projection
        .segments()
        .iter()
        .find(|segment| {
            segment.precision() == aline_markdown::MappingPrecision::Synthetic
                && markdown_commands::is_task_marker(
                    document.parsed().presentation(),
                    segment.source_range(),
                )
        })
        .map(|segment| segment.source_range().byte_range())
        .ok_or_else(|| "阅读行里没有任务框的合成命中".into())
}

/// `execute_markdown_command(TaskMarker(start))` 的无头等价：以同一计划函数
/// （`aline_edit::plan_task_toggle`）准备并发布命令。
fn toggle_task_marker(
    document: &mut ReadonlyDocument,
    marker_start: usize,
) -> Result<(), DocError> {
    let prepared = document
        .edit_core()?
        .prepare_command(|parsed, selection, context, budget| {
            let target = parsed
                .snapshot()
                .src_offset(marker_start)
                .map_err(|_| aline_edit::EditRefusal::InvalidPlan)?;
            aline_edit::plan_task_toggle(parsed, selection, context, &target, budget)
        })?
        .ok_or(DocError::StaleResult)?;
    document.edit_core()?.publish_command(&prepared, 1)?;
    Ok(())
}

/// spec「提示块与任务项的正文及控件」的任务框：`- [ ] 甲\n- [ ] 乙` 打开为列表
/// 容器后，对第一项任务框执行窗口的切换入口。只切换第一项、第二项不变、历史恰
/// 一步、一步撤销；容器打开期间挂载的始终只有容器一个站点，没有为任务框行另挂
/// 输入站点。再点一次切回，同样不开块。
#[test]
fn task_marker_toggles_once_and_open_list_keeps_a_single_container_site() -> TestResult {
    const RAW: &str = "- [ ] 甲\n- [ ] 乙";
    const TOGGLED: &str = "- [x] 甲\n- [ ] 乙";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let index = ReaderIndex::new(document, 32)?;
    // 两项各占一个阅读行：0..9、10..19；任务框的合成命中分别是 2..2、12..12。
    assert_eq!(reading_rows(document, &index)?, vec![0..9, 10..19]);
    assert_eq!(task_marker_hit(document, &index, 0)?, 2..2);
    assert_eq!(task_marker_hit(document, &index, 1)?, 12..12);
    // 点击「甲」文字打开列表：容器覆盖两行，是唯一站点。
    let opened = click_open(document, 6)?;
    assert_eq!(opened, 0..19);
    assert_eq!(
        mounted_sites(document)?,
        (vec![("容器", opened.clone())], Some(0..2)),
        "容器打开时只有容器一个站点"
    );
    // 窗口对任务框命中执行切换后直接返回，不经开块；命令发布使打开块封口。
    toggle_task_marker(document, 2)?;
    assert_eq!(document.core().buffer_text()?, TOGGLED, "只切换第一项");
    assert_eq!(
        document.core().history_node_count(),
        1,
        "一次点击恰一步历史"
    );
    assert!(!document.core().has_open_block(), "任务框切换不开块");
    assert_eq!(mounted_sites(document)?, (Vec::new(), None));
    document.checked_undo()?;
    assert_eq!(document.core().buffer_text()?, RAW, "一步撤销恢复");
    document.checked_redo()?;
    assert_eq!(document.core().buffer_text()?, TOGGLED);

    // 任务框的实际入口不依赖先打开列表：阅读面上直接对第一项任务框执行切换入口，
    // 同样只切换一次、切换后不留下打开块或输入站点；再点一次切回，第二步历史。
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let index = ReaderIndex::new(document, 32)?;
    let first = task_marker_hit(document, &index, 0)?.start;
    toggle_task_marker(document, first)?;
    assert_eq!(
        document.core().buffer_text()?,
        TOGGLED,
        "只切换被点的第一项"
    );
    assert_eq!(
        document.core().history_node_count(),
        1,
        "一次点击恰一步历史"
    );
    assert!(!document.core().has_open_block(), "任务框切换不开块");
    assert_eq!(mounted_sites(document)?, (Vec::new(), None));
    refresh_parse(&mut state)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let index = ReaderIndex::new(document, 32)?;
    toggle_task_marker(document, task_marker_hit(document, &index, 0)?.start)?;
    assert_eq!(document.core().buffer_text()?, RAW, "第二次点击切回");
    assert_eq!(document.core().history_node_count(), 2);
    document.checked_undo()?;
    assert_eq!(document.core().buffer_text()?, TOGGLED);
    Ok(())
}

/// spec「提示块与任务项的正文及控件」的引用内表格：`> | 甲 | 乙 |\n> | --- | --- |\n> | 丙 | 丁 |`
/// 整个表格是一个阅读行（源 2..47，从前缀之后开始），顶层块是引用 0..47。
/// 容器归属按行判定为容器，但容器范围交给输入站点时让位给表格：点击「丙」后
/// 挂载的是表格单元格站点 (1, 0)，不是容器；键入只改该格。
#[test]
fn table_cell_inside_quote_edits_only_the_clicked_cell() -> TestResult {
    const RAW: &str = "> | 甲 | 乙 |\n> | --- | --- |\n> | 丙 | 丁 |";
    // (行内绘制位置, 源码落点, 单元格, 键入「新」后的全文)
    for (drawn, hit, cell, typed) in [
        (
            8,
            36,
            (1, 0),
            "> | 甲 | 乙 |\n> | --- | --- |\n> | 新丙 | 丁 |",
        ),
        (
            12,
            42,
            (1, 1),
            "> | 甲 | 乙 |\n> | --- | --- |\n> | 丙 | 新丁 |",
        ),
    ] {
        let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        let index = ReaderIndex::new(document, 32)?;
        assert_eq!(reading_rows(document, &index)?, vec![2..47]);
        // 行内绘制「甲\t乙\t丙\t丁」：「丙」占 8..11（源 36..39），「丁」占 12..15（源 42..45）。
        assert_eq!(
            row_text_hit(document, &index, 0, drawn)?,
            hit,
            "点击落点在该格文字起点"
        );
        assert_eq!(
            click_open(document, hit)?,
            0..47,
            "打开的是整个引用（顶层范围）"
        );
        assert_eq!(
            index
                .visual_container_rows(document.parsed(), 0)
                .map(|(block, rows)| (block.byte_range(), rows)),
            Some((0..47, 0..1)),
            "按行归属是单行容器"
        );
        assert!(
            ContainerInput::new(document, &index, None).is_none(),
            "容器范围遇到表格让位，不另挂容器输入区"
        );
        let (sites, rows) = mounted_sites(document)?;
        assert_eq!(rows, None);
        assert_eq!(sites.len(), 1, "只有被点单元格一个站点");
        let row = index.source_range(document.parsed(), EditorMode::Visual, 0)?;
        let site = InputSite::for_row(document, row.clone(), None).ok_or("单元格没有站点")?;
        assert_eq!(site.cell(), Some(cell), "站点是被点单元格");
        assert_eq!(site.source, sites[0].1);
        assert_eq!(site.reader_row.byte_range(), 2..47);
        let cell_view = InputView::new(document, site.clone()).ok_or("没有单元格输入投影")?;
        assert_eq!(
            cell_view.dispatch_click(document, Err(site.source.len())),
            Some(InputClick::Selected)
        );
        assert_eq!(
            cell_view.dispatch_click(document, Ok(1)),
            Some(InputClick::Selected)
        );
        assert_eq!(
            document.core().current_selection(),
            SelectionSpec::new(hit, hit)
        );
        // 窗口在开块成功后经 `SourceInputSite::for_table` 重建的站点与之相同。
        let current = document.current_snapshot()?;
        let identity = document.input_identity()?;
        let target = table_commands::table_target_at(
            document.parsed(),
            current.selection().head(),
            document.text_budget(),
        )
        .ok_or("选区头不在表格内")?;
        let active = SourceInputSite::for_table(
            document.parsed(),
            &current,
            &identity,
            &target,
            target.table_range().clone(),
            document.text_budget(),
        )
        .ok_or("没有表格输入站点")?;
        assert_eq!(active.site.cell(), Some(cell));
        assert_eq!(active.site.source, site.source);
        assert_eq!(type_through_site(document, "新")?, typed, "只改被点格");
        assert_eq!(document.core().history_node_count(), 1);
        document.checked_undo()?;
        assert_eq!(document.core().buffer_text()?, RAW);
    }
    Ok(())
}

/// spec「同一容器内有保护内容或已失效的目标」：`> 正文[^1]\n\n[^1]: 脚注`。
/// (a) 点击引用内的 `[^1]` 得到 Jump 意图（窗口只滚动，不进入开块分支），点击
/// 「正文」则没有导航意图；(b) 打开引用正文后先在普通正文键入（保留），再尝试
/// 覆盖 `正文[^1]`、只覆盖 `[^1]` 以及选区末端贴着引用的三种替换，均以
/// ProtectedRange 拒绝，拒绝前后的文本、草稿、组合、选区与历史逐项相同；不贴着
/// 引用的普通正文替换被接受。
#[test]
fn footnote_reference_navigates_and_crossing_replace_is_rejected_without_changes() -> TestResult {
    const RAW: &str = "> 正文[^1]\n\n[^1]: 脚注";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let index = ReaderIndex::new(document, 32)?;
    // 引用文字行 2..13、空行 13..14、脚注定义行 20..26；引用 `[^1]` 占源 8..12。
    assert_eq!(reading_rows(document, &index)?, vec![2..13, 13..14, 20..26]);
    let intent = |byte: usize| readonly_content::navigation_intent(document.parsed(), byte);
    assert_eq!(intent(2), None, "点击「正文」不导航");
    assert_eq!(
        intent(8),
        Some(readonly_content::NavigationIntent::Jump { target: 14..26 })
    );
    assert_eq!(
        intent(11),
        Some(readonly_content::NavigationIntent::Jump { target: 14..26 })
    );
    assert_eq!(intent(12), None, "标记之后的换行不导航");
    // 行内绘制「正文[^1]」：`[^1]` 占 6..10，其内点击落点 8 或 11 都落在引用内。
    assert_eq!(row_text_hit(document, &index, 0, 6)?, 8);
    assert_eq!(row_text_hit(document, &index, 0, 9)?, 11);
    // 脚注定义行回跳到引用。窗口的 Jump 分支只滚动并返回，不进入其后的开块分支。
    assert_eq!(
        intent(20),
        Some(readonly_content::NavigationIntent::Jump { target: 8..12 })
    );
    assert_eq!(
        document.core().history_node_count(),
        0,
        "导航意图不产生历史"
    );

    // (b) 打开引用正文：单行容器 0..12，唯一站点。
    let opened = click_open(document, 5)?;
    assert_eq!(opened, 0..12);
    assert_eq!(
        mounted_sites(document)?,
        (vec![("容器", opened)], Some(0..1))
    );
    // 先编辑脚注引用前的普通正文：有效修改进入草稿。
    type_in_container(document, "新")?;
    const DRAFT: &str = "> 正新文[^1]\n\n[^1]: 脚注";
    assert_eq!(document.current_snapshot()?.full_text(TEXT)?, DRAFT);
    let view = container_view(document)?;
    // 输入区以打开块的源码原文为坐标（恒等投影）：草稿 `> 正新文[^1]` 共 9 个
    // UTF-16 单元，普通正文「正新文」占 2..5，`[^1]` 占 5..9，二者合计 2..9。
    let whole = 2..9;
    let marker = 5..9;
    let abutting = 2..5;
    for (target, label) in [
        (whole, "覆盖正文与引用"),
        (marker, "只覆盖引用"),
        (abutting, "末端贴着引用的正文"),
        // 保护区按闭区间判定端点：紧贴引用前后的零宽插入点同样视为触及。
        (5..5, "紧贴引用之前的插入点"),
        (9..9, "紧贴引用之后的插入点"),
    ] {
        apply(document, &view, InputIntent::Select(target.clone()))?;
        let before = input_state(document)?;
        assert_eq!(before.0, RAW, "拒绝前正文未提交");
        assert_eq!(before.1.as_deref(), Some("新"), "拒绝前草稿保留");
        let refusal = apply(
            document,
            &view,
            InputIntent::Replace(Some(target), "替代".to_owned()),
        );
        assert!(
            matches!(
                refusal,
                Err(DocError::Edit(aline_edit::EditRefusal::ProtectedRange {
                    kind: aline_markdown::ProtectionKind::FootnoteReference,
                    ref range,
                })) if *range == (11..15)
            ),
            "{label}的替换应以 ProtectedRange 拒绝，实际 {refusal:?}"
        );
        assert_eq!(input_state(document)?, before, "拒绝不改变任何状态");
    }
    // 现有保护区语义：范围端点贴着脚注引用（含紧邻引用前后的插入点）即视为触及。
    // 不贴着引用的普通正文替换被接受，脚注引用原样保留。
    let inner = 2..3;
    apply(document, &view, InputIntent::Select(inner.clone()))?;
    apply(
        document,
        &view,
        InputIntent::Replace(Some(inner), "替代".to_owned()),
    )?;
    assert_eq!(
        document.current_snapshot()?.full_text(TEXT)?,
        "> 替代新文[^1]\n\n[^1]: 脚注"
    );
    assert_eq!(
        document.core().history_node_count(),
        1,
        "替换先封口之前的键入组，记一步历史"
    );
    Ok(())
}

/// spec「提示块与任务项的正文及控件」的保留项：提示块正文键入后 `> [!NOTE]`
/// 标记行字节不变；任务项文字（非任务框）键入后 `[ ]`/`[x]` 不变。
#[test]
fn alert_marker_and_task_state_survive_typing_in_their_body() -> TestResult {
    const ALERT: &str = "> [!NOTE]\n> 正文";
    let mut state = session(ALERT, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let opened = click_open(document, 12)?;
    assert_eq!(opened, 0..18);
    assert_eq!(type_through_site(document, "新")?, "> [!NOTE]\n> 新正文");
    let text = document.core().buffer_text()?;
    assert_eq!(
        text.as_bytes()[..12],
        ALERT.as_bytes()[..12],
        "提示标记行（含换行与前缀）逐字节不变"
    );
    assert_eq!(text.find("[!NOTE]"), ALERT.find("[!NOTE]"));

    // 单项任务列表首行含标记，走普通路径；两项列表走容器路径。两种路径下键入
    // 都只落在任务项文字上。
    for (raw, typed, site) in [
        ("- [ ] 项", "- [ ] 新项", "普通"),
        ("- [x] 项\n- 乙", "- [x] 新项\n- 乙", "容器"),
    ] {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        let text_start = raw.find("项").ok_or("没有任务项文字")?;
        click_open(document, text_start)?;
        let (sites, _) = mounted_sites(document)?;
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].0, site);
        let typed_text = type_through_site(document, "新")?;
        assert_eq!(typed_text, typed);
        assert_eq!(
            typed_text.as_bytes()[..6],
            raw.as_bytes()[..6],
            "任务框 `[ ]`/`[x]` 不变"
        );
    }
    Ok(())
}

/// 打开态使用输入投影的绘制字节。命中脚注后跳转沿用阅读索引的快照，
/// 不能把草稿移动后的字节直接拿去查旧索引，或在跳转之前先改选区。
#[test]
fn opened_input_click_routes_footnote_before_selection_even_after_typing() -> TestResult {
    const RAW: &str = "> 正文[^1]\n\n[^1]: 脚注";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let old = container_view(document)?;
    assert_eq!(
        old.dispatch_click(document, Ok(5)),
        Some(InputClick::Selected)
    );
    assert_eq!(
        document.core().current_selection(),
        SelectionSpec::new(5, 5)
    );
    type_in_container(document, "新")?;
    let draft = container_view(document)?;
    let before = input_state(document)?;
    let parses = parse_call_count();
    assert_eq!(old.dispatch_click(document, Ok(8)), None);
    assert_eq!(draft.dispatch_click(document, Err(11)), None);
    for drawn in [11, 12, 13, 14] {
        assert_eq!(
            draft.dispatch_click(document, Ok(drawn)),
            Some(InputClick::Jump(
                document.parsed().snapshot().src_offset(14)?
            ))
        );
    }
    assert_eq!(parse_call_count(), parses);
    assert_eq!(input_state(document)?, before);
    document.edit_core()?.commit_open_block(2)?;
    refresh_parse(&mut state)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let current = container_view(document)?;
    let before = input_state(document)?;
    assert_eq!(draft.dispatch_click(document, Ok(11)), None);
    assert_eq!(
        current.dispatch_click(document, Ok(11)),
        Some(InputClick::Jump(
            document.parsed().snapshot().src_offset(17)?
        ))
    );
    assert_eq!(input_state(document)?, before);
    Ok(())
}

#[test]
fn opened_input_click_routes_only_current_visual_task_markers() -> TestResult {
    const RAW: &str = "> - [ ] 甲\n> - [x] 乙";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    click_open(document, 8)?;
    type_in_container(document, "新")?;
    let draft = container_view(document)?;
    let before = input_state(document)?;
    let parses = parse_call_count();
    let marker = document.current_snapshot()?.text().src_offset(19)?;
    assert_eq!(draft.dispatch_click(document, Err(19)), None);
    for drawn in [19, 20, 21] {
        assert_eq!(
            draft.dispatch_click(document, Ok(drawn)),
            Some(InputClick::Task(marker.clone()))
        );
    }
    assert_eq!(parse_call_count(), parses);
    assert_eq!(input_state(document)?, before);
    let Some(InputClick::Task(target)) = draft.dispatch_click(document, Ok(20)) else {
        return Err("任务框没有分派".into());
    };
    toggle_task_marker(document, target.byte_offset())?;
    assert_eq!(document.core().buffer_text()?, "> - [ ] 新甲\n> - [ ] 乙");
    assert_eq!(document.core().history_node_count(), 2);
    let after = input_state(document)?;
    assert_eq!(draft.dispatch_click(document, Ok(20)), None);
    assert_eq!(input_state(document)?, after);
    document.checked_undo()?;
    assert_eq!(document.core().buffer_text()?, "> - [ ] 新甲\n> - [x] 乙");

    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Source)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let source = view(document)?;
    assert_eq!(
        source.dispatch_click(document, Err(RAW.len())),
        Some(InputClick::Selected)
    );
    assert_eq!(
        source.dispatch_click(document, Ok(5)),
        Some(InputClick::Selected)
    );
    assert_eq!(
        document.core().current_selection(),
        SelectionSpec::new(5, 5)
    );
    Ok(())
}

#[test]
fn opened_input_click_rejects_composition_and_stale_block() -> TestResult {
    let mut state = session(
        "> - [ ] 甲\n\n尾段",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let document = state.document_mut().ok_or("没有文档")?;
    click_open(document, 8)?;
    start_composition(document, "ni")?;
    let composing = container_view(document)?;
    let before = input_state(document)?;
    assert_eq!(
        composing.dispatch_click(document, Err(composing.site.source.len())),
        None
    );
    assert_eq!(composing.dispatch_click(document, Ok(4)), None);
    assert_eq!(composing.dispatch_click(document, Ok(2)), None);
    assert_eq!(input_state(document)?, before);
    cancel_composition(document)?;
    refresh_parse(&mut state)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let old = container_view(document)?;
    click_open(document, 13)?;
    let before = input_state(document)?;
    assert_eq!(
        old.dispatch_click(document, Err(old.site.source.len())),
        None
    );
    assert_eq!(old.dispatch_click(document, Ok(4)), None);
    assert_eq!(input_state(document)?, before);
    Ok(())
}

/// 单项列表仍经普通输入站点进入同一个分派。代码中的方括号没有任务语义。
#[test]
fn opened_input_click_distinguishes_real_task_from_literal_brackets() -> TestResult {
    let mut state = session(
        "- [ ] 甲 `[x]`",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let document = state.document_mut().ok_or("没有文档")?;
    let index = ReaderIndex::new(document, 32)?;
    let row = index.source_range(document.parsed(), EditorMode::Visual, 0)?;
    let site = InputSite::for_row(document, row, None).ok_or("没有列表输入站点")?;
    let input = InputView::new(document, site).ok_or("没有列表输入投影")?;
    assert_eq!(
        input.dispatch_click(document, Ok(12)),
        Some(InputClick::Selected)
    );
    assert_eq!(
        document.core().current_selection(),
        SelectionSpec::new(12, 12)
    );
    assert_eq!(
        input.dispatch_click(document, Ok(3)),
        Some(InputClick::Task(
            document.current_snapshot()?.text().src_offset(2)?
        ))
    );
    assert_eq!(
        document.core().current_selection(),
        SelectionSpec::new(12, 12)
    );
    Ok(())
}
