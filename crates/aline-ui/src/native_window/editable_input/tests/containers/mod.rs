//! 可视化容器输入回归。各场景复用父模块文件会话，用同一份阅读索引检查输入归属、源码落点和拒绝后的状态。

use super::*;

mod controls;
mod empty_rows;
mod history;
mod mount;
mod retarget;

/// 模拟在源码字节偏移处单击：以空选区打开所在顶层块，返回打开块范围。
fn click_open(
    document: &mut ReadonlyDocument,
    byte: usize,
) -> Result<Range<usize>, Box<dyn Error>> {
    let current = document.current_snapshot()?;
    let caret = current.text().src_offset(byte)?;
    let identity = document.input_identity()?;
    let selection = SrcSelection::new(caret.clone(), caret)?;
    assert!(document.open_visual_at(&identity, &selection)?);
    let current = document.current_snapshot()?;
    Ok(document
        .core()
        .visual_block_range(&current)?
        .ok_or("点击后没有打开块")?
        .byte_range())
}

/// 挂载站点列表：(路径「容器」/「普通」, 站点源范围)，以及容器覆盖的阅读行。
type MountedSites = (Vec<(&'static str, Range<usize>)>, Option<Range<usize>>);

/// 按窗口每帧的取用顺序列出当前会挂载输入帧的站点：容器输入区优先
/// （`prepare_container_input` 覆盖的首行直接渲染并返回），否则逐阅读行走
/// 普通路径 `input_row` → `InputSite::for_row`。同时返回容器覆盖的阅读行。
fn mounted_sites(document: &mut ReadonlyDocument) -> Result<MountedSites, Box<dyn Error>> {
    let index = ReaderIndex::new(document, 32)?;
    if let Some(input) = ContainerInput::new(document, &index, None) {
        return Ok((
            vec![("容器", input.presentation.view.site.source.clone())],
            Some(input.rows),
        ));
    }
    let mut sites = Vec::new();
    for row in 0..index.row_count(EditorMode::Visual) {
        let range = index.source_range(document.parsed(), EditorMode::Visual, row)?;
        if let Some(site) = InputSite::for_row(document, range, None) {
            sites.push(("普通", site.source));
        }
    }
    Ok((sites, None))
}

/// 经当前挂载的站点（容器优先，否则点击行）键入文本，随后离块提交并返回全文。
fn type_through_site(
    document: &mut ReadonlyDocument,
    text: &str,
) -> Result<String, Box<dyn Error>> {
    let index = ReaderIndex::new(document, 32)?;
    let view = match ContainerInput::new(document, &index, None) {
        Some(input) => input.presentation.view,
        None => {
            let row = selected_row(document, &index)?;
            let range = index.source_range(document.parsed(), EditorMode::Visual, row)?;
            let site = InputSite::for_row(document, range, None).ok_or("点击行没有输入帧")?;
            InputView::new(document, site).ok_or("没有正文输入投影")?
        }
    };
    apply(document, &view, InputIntent::Replace(None, text.to_owned()))?;
    let draft = document.current_snapshot()?.full_text(TEXT)?;
    document.edit_core()?.commit_open_block(2)?;
    let committed = document.core().buffer_text()?;
    assert_eq!(draft, committed, "草稿与离块提交后的文本应一致");
    Ok(committed)
}

/// 全部阅读行的源码范围（Visual 模式）。
fn reading_rows(
    document: &ReadonlyDocument,
    index: &ReaderIndex,
) -> Result<Vec<Range<usize>>, Box<dyn Error>> {
    (0..index.row_count(EditorMode::Visual))
        .map(|row| {
            Ok(index
                .source_range(document.parsed(), EditorMode::Visual, row)?
                .byte_range())
        })
        .collect()
}

/// 窗口点击某一阅读行内 `local_drawn` 处时的源码落点，与 `HitTarget::navigate_candidate`
/// 相同：绘制末端取 After，其余取 Before。
fn row_text_hit(
    document: &ReadonlyDocument,
    index: &ReaderIndex,
    row: usize,
    local_drawn: usize,
) -> Result<usize, Box<dyn Error>> {
    let projection = index.projection(document.parsed(), EditorMode::Visual, row, 64 * 1024)?;
    let drawn = projection
        .drawn_offset(local_drawn)
        .map_err(|error| format!("{error:?}"))?;
    let affinity = if local_drawn == projection.drawn_text().len() {
        aline_buffer::Affinity::After
    } else {
        aline_buffer::Affinity::Before
    };
    Ok(projection
        .source_at(&drawn, affinity)
        .map_err(|error| format!("{error:?}"))?
        .into_value()
        .byte_offset())
}

/// 当前挂载的容器输入视图：窗口每帧经 `prepare_container_input` 取得的那个。
fn container_view(document: &mut ReadonlyDocument) -> Result<InputView, Box<dyn Error>> {
    let index = ReaderIndex::new(document, 32)?;
    ContainerInput::new(document, &index, None)
        .map(|input| input.presentation.view)
        .ok_or_else(|| "没有容器输入区".into())
}

/// 经当前容器输入视图键入文本，只写草稿，不提交。
fn type_in_container(document: &mut ReadonlyDocument, text: &str) -> Result<(), Box<dyn Error>> {
    let view = container_view(document)?;
    apply(document, &view, InputIntent::Replace(None, text.to_owned()))?;
    Ok(())
}

/// 拒绝路径逐项比较的会话状态：正文、打开块草稿、组合候选及范围、Buffer 选区、
/// 当前逻辑选区、历史节点数。
type InputState = (
    String,
    Option<String>,
    Option<(Range<usize>, String)>,
    SelectionSpec,
    SelectionSpec,
    usize,
);

fn input_state(document: &ReadonlyDocument) -> Result<InputState, Box<dyn Error>> {
    let core = document.core();
    Ok((
        core.buffer_text()?,
        core.open_block_draft().map(str::to_owned),
        core.composition()
            .map(|view| (view.range(), view.candidate().to_owned())),
        core.buffer_selection(),
        core.current_selection(),
        core.history_node_count(),
    ))
}

/// 当前逻辑选区头所在阅读行。
fn selected_row(
    document: &mut ReadonlyDocument,
    index: &ReaderIndex,
) -> Result<usize, Box<dyn Error>> {
    let current = document.current_snapshot()?;
    let anchor = crate::native_window::readonly_layout::SourceAnchor::new(
        document.parsed(),
        current
            .text()
            .src_offset(document.core().current_selection().head())?,
        aline_buffer::Affinity::Before,
        0.0,
    )?;
    Ok(index.row_for_anchor(document.parsed(), EditorMode::Visual, &anchor)?)
}

/// 采用当前草稿的解析。窗口里封口 job 自带解析结果并随发布采用；无头的
/// `commit_open_block` 只提交文本，之后用同一刷新入口让解析身份跟上。
fn refresh_parse(state: &mut ReadonlySession) -> Result<(), Box<dyn Error>> {
    let completion = state.begin_parse_refresh()?.run();
    assert!(matches!(
        state.accept_parse_refresh(completion),
        crate::ParseRefreshDisposition::Applied
    ));
    assert!(
        state
            .document()
            .is_some_and(ReadonlyDocument::is_parse_current)
    );
    Ok(())
}

/// 以 `candidate` 开启组合。
fn start_composition(
    document: &mut ReadonlyDocument,
    candidate: &str,
) -> Result<(), Box<dyn Error>> {
    let view = container_view(document)?;
    apply(
        document,
        &view,
        InputIntent::Mark(
            None,
            candidate.to_owned(),
            Some(candidate.len()..candidate.len()),
        ),
    )?;
    Ok(())
}

/// 取消活动组合（平台发来空候选）。
fn cancel_composition(document: &mut ReadonlyDocument) -> Result<(), Box<dyn Error>> {
    let view = container_view(document)?;
    apply(
        document,
        &view,
        InputIntent::Mark(None, String::new(), Some(0..0)),
    )?;
    Ok(())
}
