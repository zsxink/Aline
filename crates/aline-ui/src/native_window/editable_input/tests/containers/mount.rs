//! 阅读命中、输入区挂载和已打开块内的重新定位。

use super::*;

/// 复用阅读窗口的布局令牌、投影、导航与开块入口，不预置源文本选区。
fn click_reading_body(
    document: &mut ReadonlyDocument,
    row: usize,
    candidate: Result<usize, usize>,
) -> TestResult {
    use crate::native_window::{
        open_reading_body,
        readonly_hit::HitTarget,
        readonly_layout::{LayoutCache, LayoutEnvironment, LayoutKey},
    };
    let mut cache = LayoutCache::new(8);
    cache.prepare(LayoutKey::new(
        document,
        EditorMode::Visual,
        LayoutEnvironment::new(600.0, 2.0, 1, true, 16.0, 24.0)?,
    ))?;
    let token = cache.token().ok_or("没有布局令牌")?;
    let index = ReaderIndex::new(document, 32)?;
    let projection = index.projection(document.parsed(), EditorMode::Visual, row, 4096)?;
    let target = HitTarget::new(document, token, projection)?;
    target.navigate_candidate(document, cache.token(), candidate)?;
    let mut focused = false;
    assert!(open_reading_body(document, || focused = true).is_some());
    assert!(focused);
    Ok(())
}

/// 空项保留和有正文项相同的阅读标记及缩进，点击行内空投影仍只写在标记之后。
#[test]
fn empty_list_rows_keep_markers_and_quote_bars_when_clicked_for_first_input() -> TestResult {
    use crate::native_window::readonly_content::ListMarker::{Bullet, Ordered};

    for (raw, row, anchor, marker, list, quote, expected) in [
        ("- 甲\n- \n- 乙", 1, 8, Bullet, 1, 0, "- 甲\n- 新\n- 乙"),
        (
            "3. 甲\n4. \n5. 乙",
            1,
            10,
            Ordered(4),
            1,
            0,
            "3. 甲\n4. 新\n5. 乙",
        ),
        ("> - \n\n尾段", 0, 4, Bullet, 1, 1, "> - 新\n\n尾段"),
        ("> > 7. ", 0, 7, Ordered(7), 1, 2, "> > 7. 新"),
        (
            "- 甲\n  - 乙\n  - ",
            2,
            18,
            Bullet,
            2,
            0,
            "- 甲\n  - 乙\n  - 新",
        ),
    ] {
        let mut state = reading_session(raw, HistoryBudget::new(8, 4096))?;
        let document = state.document_mut().ok_or("没有文档")?;
        let index = ReaderIndex::new(document, 32)?;
        let content = index
            .content_row(row)
            .ok_or_else(|| format!("{raw:?} 没有空列表项"))?;
        assert_eq!(content.source, anchor..anchor, "{raw:?}");
        assert_eq!(content.marker, Some(marker), "{raw:?}");
        assert_eq!(
            (content.list_depth, content.quote_depth),
            (list, quote),
            "{raw:?}"
        );
        click_reading_body(document, row, Ok(0))?;
        assert_eq!(
            document.core().current_selection(),
            SelectionSpec::new(anchor, anchor),
            "{raw:?}"
        );
        assert_eq!(type_through_site(document, "新")?, expected, "{raw:?}");
        document.checked_undo()?;
        assert_eq!(document.core().buffer_text()?, raw);
    }
    Ok(())
}

#[test]
fn opened_quote_click_between_characters_uses_input_projection_with_prefix() -> TestResult {
    const RAW: &str = "> 甲乙\n\n尾段";
    let mut state = reading_session(RAW, HistoryBudget::new(8, 4096))?;
    let document = state.document_mut().ok_or("没有文档")?;
    click_reading_body(document, 0, Ok(0))?;
    assert_eq!(
        document.core().current_selection(),
        SelectionSpec::new(2, 2)
    );
    let view = container_view(document)?;
    assert_eq!(
        view.dispatch_click(document, Ok("> 甲".len())),
        Some(InputClick::Selected)
    );
    assert_eq!(
        document.core().current_selection(),
        SelectionSpec::new(5, 5)
    );
    assert_eq!(document.core().history_node_count(), 0);
    assert_eq!(type_through_site(document, "新")?, "> 甲新乙\n\n尾段");
    document.checked_undo()?;
    assert_eq!(document.core().buffer_text()?, RAW);
    assert_eq!(document.core().buffer_selection(), SelectionSpec::new(5, 5));
    Ok(())
}

/// spec「单行引用中间插入」：点击 `> 甲乙` 的「甲」「乙」之间后应有唯一输入站点。
///
/// 单行引用只有一个阅读行（源 2..9，起点在 `> ` 之后），不满足
/// `visual_container_rows` 的「多行」条件；普通路径 `InputSite::for_row` 因阅读行
/// 起点 2 ≠ 打开块起点 0 而返回 None。设计决定 1 要求起点错位的单行改走容器
/// 绑定、同时保留普通路径的起点校验（否则相邻块会被误认成目标），因此这里断言
/// 容器输入区存在并覆盖 0..1 行，且普通路径不再为该行另给站点。
#[test]
fn single_line_quote_click_between_characters_mounts_one_container_input() -> TestResult {
    const RAW: &str = "> 甲乙\n\n尾段";
    let mut state = reading_session(RAW, HistoryBudget::new(8, 4096))?;
    let document = state.document_mut().ok_or("没有文档")?;
    click_reading_body(document, 0, Ok("甲".len()))?;
    assert_eq!(
        document.core().current_selection(),
        SelectionSpec::new(5, 5)
    );
    let current = document.current_snapshot()?;
    let opened = document
        .core()
        .visual_block_range(&current)?
        .ok_or("没有打开引用")?
        .byte_range();
    assert_eq!(opened, 0..8);
    assert_eq!(
        document.core().history_node_count(),
        0,
        "点击本身不产生历史"
    );
    let index = ReaderIndex::new(document, 32)?;
    let input = ContainerInput::new(document, &index, None).ok_or("单行引用没有容器输入区")?;
    assert_eq!(input.rows, 0..1);
    let site = input.presentation.view.site.clone();
    assert_eq!(site.source, opened);
    assert!(site.cell.is_none(), "引用正文不是单元格输入");
    let row = index.source_range(document.parsed(), EditorMode::Visual, 0)?;
    assert_eq!(row.byte_range(), 2..9, "阅读行从引用前缀之后开始");
    assert!(
        InputSite::for_row(document, row, None).is_none(),
        "起点与打开块不一致的阅读行不应再走普通路径形成第二个接收者"
    );
    // 相邻段落「尾段」（源 10..16）不在容器行区间 0..1 内，普通路径因起点与打开块
    // 不一致而拒绝：容器只接管自己的从属行，不会把相邻块误认成目标。
    let tail = index.source_range(document.parsed(), EditorMode::Visual, 2)?;
    assert_eq!(tail.byte_range(), 10..16);
    assert!(InputSite::for_row(document, tail, None).is_none());
    assert_eq!(
        mounted_sites(document)?,
        (vec![("容器", opened)], Some(0..1))
    );
    assert_eq!(document.core().buffer_selection().head(), 5);
    assert_eq!(type_through_site(document, "新")?, "> 甲新乙\n\n尾段");
    document.checked_undo()?;
    assert_eq!(
        document.core().buffer_text()?,
        RAW,
        "一次撤销恢复插入前内容"
    );
    assert_eq!(
        document.core().buffer_selection().head(),
        5,
        "撤销恢复插入前选区"
    );
    Ok(())
}

#[test]
fn opened_quote_click_repositions_to_second_empty_line_after_first_character() -> TestResult {
    const RAW: &str = "起始段\n\n> \n> \n\n尾段\n";
    let mut state = reading_session(RAW, HistoryBudget::new(8, 4096))?;
    let document = state.document_mut().ok_or("没有文档")?;
    click_reading_body(document, 2, Err(0))?;
    let old = container_view(document)?;
    type_in_container(document, "甲")?;
    let draft = container_view(document)?;
    let before = input_state(document)?;
    assert_eq!(old.dispatch_click(document, Err("> \n> ".len())), None);
    assert_eq!(draft.dispatch_click(document, Err("> ".len())), None);
    assert_eq!(input_state(document)?, before);
    assert_eq!(
        draft.dispatch_click(document, Err("> 甲\n> ".len())),
        Some(InputClick::Selected)
    );
    assert_eq!(
        type_through_site(document, "乙")?,
        "起始段\n\n> 甲\n> 乙\n\n尾段\n"
    );
    document.checked_undo()?;
    assert_eq!(
        document.core().buffer_text()?,
        "起始段\n\n> 甲\n> \n\n尾段\n"
    );
    document.checked_undo()?;
    assert_eq!(document.core().buffer_text()?, RAW);
    Ok(())
}

/// spec「多行容器有重复文字」：`> 相同\n>\n> > 相同` 打开后是覆盖 0..3 行的
/// 容器输入区，只有这一个站点；在内层「相同」末尾键入只改那一处。
#[test]
fn nested_quote_with_repeated_text_mounts_one_container_input() -> TestResult {
    const RAW: &str = "> 相同\n>\n> > 相同";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let opened = click_open(document, RAW.len())?;
    assert_eq!(opened, 0..21);
    let (sites, rows) = mounted_sites(document)?;
    assert_eq!(rows, Some(0..3));
    assert_eq!(sites, vec![("容器", 0..21)]);
    assert_eq!(type_through_site(document, "新")?, "> 相同\n>\n> > 相同新");
    Ok(())
}

/// spec「提示块与任务项的正文及控件」：五类提示块的正文行是一次点击即可输入的
/// 正文。提示行本身不生成阅读行，只剩一个文字行（起点 2 ≠ 块起点 0）。
#[test]
fn alert_body_click_mounts_one_input_site_for_every_alert_kind() -> TestResult {
    // 夹具要求 `&'static str`，五类样例写成常量。
    const KINDS: [(&str, &str); 5] = [
        ("NOTE", "> [!NOTE]\n> 正文"),
        ("TIP", "> [!TIP]\n> 正文"),
        ("IMPORTANT", "> [!IMPORTANT]\n> 正文"),
        ("WARNING", "> [!WARNING]\n> 正文"),
        ("CAUTION", "> [!CAUTION]\n> 正文"),
    ];
    let mut mounted = Vec::new();
    for (kind, raw) in KINDS {
        let mut state = session(raw, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        let opened = click_open(document, raw.len())?;
        assert_eq!(opened, 0..raw.len(), "{kind}");
        let (sites, _) = mounted_sites(document)?;
        // 先记录五类的站点数，再一次比较，报告里能同时看到每类的实测值。
        mounted.push((kind, sites.len()));
        if sites.len() == 1 {
            assert_eq!(sites[0], ("容器", opened.clone()), "{kind}");
            let expected = format!("{raw}新");
            assert_eq!(type_through_site(document, "新")?, expected, "{kind}");
        }
    }
    assert_eq!(
        mounted,
        KINDS.map(|(kind, _)| (kind, 1)),
        "每类提示块正文都应恰好挂载一个输入站点"
    );
    Ok(())
}

/// 不回归对照：单项列表首行含标记，阅读行起点等于块起点，走普通路径；
/// 嵌套列表展开为两个阅读行，走容器输入区。两者都只有一个输入站点。
#[test]
fn list_items_keep_one_input_site_through_plain_and_container_paths() -> TestResult {
    let mut state = session("- 项", HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let opened = click_open(document, 5)?;
    assert_eq!(opened, 0..5);
    let (sites, rows) = mounted_sites(document)?;
    assert_eq!(rows, None);
    assert_eq!(sites, vec![("普通", 0..5)]);
    assert_eq!(type_through_site(document, "新")?, "- 项新");

    let mut state = session(
        "- 外\n  - 内",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let document = state.document_mut().ok_or("没有文档")?;
    let opened = click_open(document, 13)?;
    assert_eq!(opened, 0..13);
    let (sites, rows) = mounted_sites(document)?;
    assert_eq!(rows, Some(0..2));
    assert_eq!(sites, vec![("容器", 0..13)]);
    assert_eq!(type_through_site(document, "新")?, "- 外\n  - 内新");
    Ok(())
}

/// 多行引用 `> 甲\n>\n> 乙` 打开后点击第二行文字：`open_visual_at` 返回 true，
/// 打开块范围不变，容器仍是唯一站点，选区落到被点行。
#[test]
fn multi_line_quote_click_on_another_row_keeps_the_block_and_selects_that_row() -> TestResult {
    const RAW: &str = "> 甲\n>\n> 乙";
    let mut state = session(RAW, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let opened = click_open(document, RAW.len())?;
    assert_eq!(opened, 0..RAW.len());
    let index = ReaderIndex::new(document, 32)?;
    // 空的 `>` 续行占阅读行 1；第二行文字「乙」（源 10..13）是阅读行 2。
    assert_eq!(reading_rows(document, &index)?, vec![2..6, 7..7, 10..13]);
    // 「乙」占行内绘制 0..3：点击行首取 Before 落在 10，点击行末取 After 落在 13。
    for (local_drawn, hit) in [(0, 10), ("乙".len(), RAW.len())] {
        assert_eq!(row_text_hit(document, &index, 2, local_drawn)?, hit);
        assert_eq!(click_open(document, hit)?, opened, "打开块范围不变");
        assert_eq!(document.core().history_node_count(), 0, "点击不产生历史");
        assert_eq!(
            mounted_sites(document)?,
            (vec![("容器", opened.clone())], Some(0..3))
        );
        assert_eq!(
            document.core().current_selection(),
            SelectionSpec::new(hit, hit)
        );
        assert_eq!(selected_row(document, &index)?, 2, "选区落在被点行");
    }
    assert_eq!(type_through_site(document, "新")?, "> 甲\n>\n> 乙新");
    Ok(())
}

#[test]
fn opened_input_line_end_is_limited_to_visual_containers() -> TestResult {
    let mut state = session("普通段落", HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = state.document_mut().ok_or("没有文档")?;
    let paragraph = view(document)?;
    let before = input_state(document)?;
    assert_eq!(
        paragraph.dispatch_click(document, Err("普通段落".len())),
        None
    );
    assert_eq!(input_state(document)?, before);

    let mut state = session(
        "> 甲\n> 乙",
        HistoryBudget::new(8, 4096),
        EditorMode::Visual,
    )?;
    let document = state.document_mut().ok_or("没有文档")?;
    let input = container_view(document)?;
    assert_eq!(input.dispatch_click(document, Err(3)), None);
    assert_eq!(input.dispatch_click(document, Err(usize::MAX)), None);
    assert_eq!(
        input.dispatch_click(document, Err("> 甲".len())),
        Some(InputClick::Selected)
    );
    assert_eq!(type_through_site(document, "新")?, "> 甲新\n> 乙");
    Ok(())
}
