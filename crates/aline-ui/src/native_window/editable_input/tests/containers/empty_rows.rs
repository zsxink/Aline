//! 引用和列表中的空正文行。只有经来源校验的空行能接受首字，隐藏内容不产生额外入口。

use super::*;

/// 窗口点击某一阅读行时的源码落点：行内绘制位置 0 经该行投影映射
/// （`navigate_candidate` 对空投影取 After）。
fn row_click_hit(
    document: &ReadonlyDocument,
    index: &ReaderIndex,
    row: usize,
) -> Result<usize, Box<dyn Error>> {
    row_text_hit(document, index, row, 0)
}

/// spec「空引用开始输入」：`> ` 行没有文字阅读行，点击该行可书写区域（源 2）
/// 后应能输入首字，结果恰为 `> 甲`，不新增前缀或空行。
#[test]
fn empty_quote_click_mounts_input_and_first_character_lands_after_prefix() -> TestResult {
    const RAW: &str = "> \n\n尾段";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let opened = click_open(document, RAW.find('\n').ok_or("没有换行")?)?;
    assert_eq!(opened, 0..2);
    assert_eq!(
        document.core().history_node_count(),
        0,
        "点击本身不产生历史"
    );
    let (sites, _) = mounted_sites(document)?;
    assert_eq!(
        sites,
        vec![("容器", opened.clone())],
        "空引用应挂载唯一输入站点"
    );
    let text = type_through_site(document, "甲")?;
    assert_eq!(text, "> 甲\n\n尾段");
    let head = document.core().buffer_selection().head();
    assert_eq!(head, 5, "插入点在「甲」之后");
    assert_eq!(document.core().history_node_count(), 1, "没有额外空历史步");
    Ok(())
}

/// 空容器（单独的 `> `、标记后带空格的空列表项）没有文字子行，阅读索引在正文
/// 起点保留零宽行。点击该行的落点由这一行的空投影给出，必须恰是正文起点而不是
/// 容器起点，否则首字会落到 `> ` 或列表标记之前；以该落点打开容器后，容器输入区
/// 覆盖这一行，键入只在标记之后新增文字，不替用户补空格。
#[test]
fn empty_container_rows_anchor_clicks_at_body_start_and_mount_the_container() -> TestResult {
    // (源码, 全部阅读行的源范围, 零宽行行号, 打开块范围, 容器覆盖行, 键入「新」后的全文)
    type Case = (
        &'static str,
        &'static [Range<usize>],
        usize,
        Range<usize>,
        Range<usize>,
        &'static str,
    );
    const CASES: [Case; 5] = [
        (
            "> \n\n尾段",
            &[2..2, 3..4, 4..10],
            0,
            0..2,
            0..1,
            "> 新\n\n尾段",
        ),
        ("- \n\n尾段", &[2..2, 4..10], 0, 0..2, 0..1, "- 新\n\n尾段"),
        (
            "1. \n\n尾段",
            &[3..3, 5..11],
            0,
            0..3,
            0..1,
            "1. 新\n\n尾段",
        ),
        (
            "- 甲\n- \n- 乙",
            &[0..5, 8..8, 9..14],
            1,
            0..14,
            0..3,
            "- 甲\n- 新\n- 乙",
        ),
        // 带空正文行的提示块：正文起点在标记行的下一行 `> ` 之后，是合法写入位置，
        // 键入不改动提示标记。
        (
            "> [!NOTE]\n> \n\n尾段",
            &[12..12, 13..14, 14..20],
            0,
            0..12,
            0..1,
            "> [!NOTE]\n> 新\n\n尾段",
        ),
    ];
    for (raw, rows, anchor_row, opened, container_rows, expected) in CASES {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        let index = ReaderIndex::new(document, 32)?;
        assert_eq!(reading_rows(document, &index)?, rows, "{raw:?} 的阅读行");
        let hit = row_click_hit(document, &index, anchor_row)?;
        assert_eq!(hit, rows[anchor_row].start, "{raw:?} 的点击落点是正文起点");
        assert_eq!(click_open(document, hit)?, opened, "{raw:?}");
        assert_eq!(
            mounted_sites(document)?,
            (vec![("容器", opened.clone())], Some(container_rows)),
            "{raw:?} 只挂载容器输入区"
        );
        assert_eq!(type_through_site(document, "新")?, expected, "{raw:?}");
    }
    Ok(())
}

/// 没有合法正文起点的空容器不保留零宽行，本变更不插入任何字符来制造落点：
/// - 只有提示行的引用 `> [!NOTE]`：可写正文在下一行 `> ` 之后（引用续行语义，
///   属后续变更）；若落在标记行末尾，键入会破坏提示标记。
/// - 标记后没有空白的列表项 `-`：键入会得到 `-新`，该项退化为段落。
///
/// 阅读面没有任何落点能以这些位置打开容器；即使核心按块范围端点接受 `9..9`
/// 选区打开了引用，也不挂载输入站点，文本保持不变。
#[test]
fn marker_only_alert_and_bare_list_marker_keep_no_body_start_row() -> TestResult {
    let mut state = session(
        "> [!NOTE]\n\n尾段",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let document = state.document_mut().ok_or("没有文档")?;
    let index = ReaderIndex::new(document, 32)?;
    let rows = reading_rows(document, &index)?;
    assert!(
        !rows.contains(&(9..9)),
        "只有提示行的引用不保留标记行末尾的行"
    );
    for row in 0..rows.len() {
        let hit = row_click_hit(document, &index, row)?;
        assert!(
            !(0..9).contains(&hit),
            "没有阅读行的点击落点 {hit} 落在提示块 0..9 内"
        );
    }
    let current = document.current_snapshot()?;
    let caret = current.text().src_offset(9)?;
    let selection = SrcSelection::new(caret.clone(), caret)?;
    let identity = document.input_identity()?;
    let _ = document.open_visual_at(&identity, &selection)?;
    assert_eq!(
        mounted_sites(document)?,
        (Vec::new(), None),
        "标记行末尾打开引用后也没有输入站点"
    );
    assert!(type_through_site(document, "新").is_err());
    assert_eq!(document.core().buffer_text()?, "> [!NOTE]\n\n尾段");
    assert_eq!(
        document.core().history_node_count(),
        0,
        "失败的键入不产生历史"
    );

    let mut state = session("-\n\n尾段", HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let index = ReaderIndex::new(document, 32)?;
    let rows = reading_rows(document, &index)?;
    assert!(
        !rows.contains(&(1..1)),
        "标记后没有空白的列表项不保留标记末尾的行"
    );

    let mut state = session(
        "- 甲\n-\n- 乙",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let document = state.document_mut().ok_or("没有文档")?;
    let index = ReaderIndex::new(document, 32)?;
    assert_eq!(reading_rows(document, &index)?, vec![0..5, 8..13]);
    Ok(())
}

/// 只有结构标记或隐藏定义的引用没有可写正文，外层不能替拒绝的子块制造落点。
#[test]
fn hidden_definitions_and_rejected_markers_never_gain_a_body_row() -> TestResult {
    for (raw, hidden) in [
        ("头\n\n> [link]: https://x.com\n\n[访问][link]", 5..28),
        ("头\n\n> -\n\n尾段", 5..8),
        ("头\n\n> > [!NOTE]\n\n尾段", 5..16),
        ("头\n\n> [!TIP]\n> [l]: https://x.com\n\n尾段", 5..34),
    ] {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        let index = ReaderIndex::new(document, 32)?;
        let rows = reading_rows(document, &index)?;
        for row in 0..rows.len() {
            let hit = row_click_hit(document, &index, row)?;
            assert!(
                hit < hidden.start || hit > hidden.end,
                "{raw:?} 错误落点 {hit}，行 {rows:?}"
            );
        }
        // 即使程序恢复选区到容器内，也不能在隐藏定义末尾挂载输入区。
        assert_eq!(click_open(document, hidden.end)?, hidden);
        assert_eq!(mounted_sites(document)?, (Vec::new(), None));
        assert_eq!(document.core().buffer_text()?, raw);
        assert_eq!(document.core().history_node_count(), 0);
    }
    Ok(())
}

/// 全文无可见行时的布局占位不能使非空标记行变为可写空文档。
#[test]
fn marker_only_document_has_no_input_site_but_empty_document_is_writable() -> TestResult {
    for raw in [
        "> [!NOTE]",
        "> [!NOTE]\n",
        "-",
        "-\n",
        "1.",
        "> -",
        "> > [!NOTE]",
    ] {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        assert_eq!(mounted_sites(document)?, (Vec::new(), None), "{raw:?}");
        assert!(type_through_site(document, "新").is_err());
        assert_eq!(document.core().buffer_text()?, raw);
        assert_eq!(document.core().history_node_count(), 0);
    }
    for (raw, expected) in [
        ("", "新"),
        (">", ">新"),
        ("> ", "> 新"),
        ("> > ", "> > 新"),
        ("> - ", "> - 新"),
        ("- ", "- 新"),
        ("1. ", "1. 新"),
    ] {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        let index = ReaderIndex::new(document, 32)?;
        let hit = row_click_hit(document, &index, 0)?;
        assert_eq!(hit, raw.len());
        click_open(document, hit)?;
        assert_eq!(type_through_site(document, "新")?, expected);
    }
    Ok(())
}

/// 只点击实际存在的引用空行。手写落点同时约束重复行、容器归属和撤销选区。
#[test]
fn empty_quote_rows_accept_input_on_each_existing_line() -> TestResult {
    for (raw, row, source, depth, expected) in [
        ("> \n> 甲", 0, 2, 1, "> 新\n> 甲"),
        (
            "> 甲\n> \n> 乙\n\n尾段",
            1,
            8,
            1,
            "> 甲\n> 新\n> 乙\n\n尾段",
        ),
        ("> 甲\n>", 1, 7, 1, "> 甲\n>新"),
        ("> \n> ", 0, 2, 1, "> 新\n> "),
        ("> \n> ", 1, 5, 1, "> \n> 新"),
        ("> > 甲\n> > \n> > 乙", 1, 12, 2, "> > 甲\n> > 新\n> > 乙"),
        ("> [!NOTE]\n> \n> 乙", 0, 12, 1, "> [!NOTE]\n> 新\n> 乙"),
        ("> 甲\n> \n> > 乙", 1, 8, 1, "> 甲\n> 新\n> > 乙"),
    ] {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        let index = ReaderIndex::new(document, 32)?;
        let rows = reading_rows(document, &index)?;
        assert_eq!(rows.get(row), Some(&(source..source)), "{raw:?} {rows:?}");
        assert_eq!(
            index.content_row(row).ok_or("缺少引用行")?.quote_depth,
            depth
        );
        assert!(rows.windows(2).all(|pair| pair[0].start < pair[1].start));
        let hit = row_click_hit(document, &index, row)?;
        assert_eq!(hit, source);
        let block = click_open(document, hit)?;
        assert_eq!(block, 0..raw.find("\n\n").unwrap_or(raw.len()));
        let count = raw.split("\n\n").next().ok_or("没有引用")?.lines().count()
            - usize::from(raw.starts_with("> [!NOTE]"));
        assert_eq!(
            mounted_sites(document)?,
            (vec![("容器", block)], Some(0..count))
        );
        assert_eq!(type_through_site(document, "新")?, expected);
        assert_eq!(document.core().history_node_count(), 1);
        document.checked_undo()?;
        assert_eq!(document.core().buffer_text()?, raw);
        assert_eq!(document.core().buffer_selection().head(), source);
    }
    Ok(())
}
