//! 原生变高列表装配；只有当前模式的一个列表活动。
//!
//! 可视化行按内容计划装配：文本/代码行使用单一 `StyledText`，保持字形级命中与
//! 锚点恢复；表格按单元格各自布局并各自命中；目录、Front matter、分隔线只提供
//! 生成导航或原文占位。这里不重新解析 Markdown、不执行 HTML、不加载图片或网络
//! 资源；行内文字始终来自同一 `Parsed` 的绘制投影窗口。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use aline_buffer::{Affinity, SrcOffset, SrcRange};
use aline_markdown::{
    AlertKind, CodeLine, MappingBudget, Parsed, Projection, ProjectionId, TableAlignment,
};
use aline_plugin::CodeSpan;
use gpui::{
    AnyElement, App, Bounds, Div, Font, FontFallbacks, FontStyle, FontWeight, ListAlignment,
    ListOffset, ListSizingBehavior, ListState, MouseButton, ObjectFit, Pixels, Point, Role,
    SharedString, StrikethroughStyle, StyledText, TextAlign, TextRun, UnderlineStyle, Window,
    canvas, div, fill, img, list, point, prelude::*, px, rgb, rgba, size,
};

use super::asset_preview::{AssetPreview, InlineMathId, PreviewKey};
use super::code_highlight::{HighlightCache, HighlightRequest, HighlightResult, HighlightSpans};
use super::editable_input::{BodyAccess, ContainerInput, InputRowLayout, SourceInputSite};
use super::geometry::{ContentMetrics, SCROLLBAR_WIDTH, content_metrics};
use super::readonly_content::{
    Block, ContentLabel, ContentRow, GrayKind, Leaf, LeafKind, ListMarker, TableCell, TableRow,
    footnote_definition_target, footnote_reference_target,
};
use super::readonly_hit::{CaretHit, HitError, HitTarget, PreparedLayout};
use super::readonly_layout::{
    LayoutCache, LayoutEnvironment, LayoutError, LayoutKey, LayoutToken, ReaderIndex, RestoreState,
    SourceAnchor,
};
use super::theme_style::{NativeTheme, TextAppearance, TextRole, heading_key};
use super::tokens::{self, CodePalette};

use crate::{DocumentId, EditorMode, InputIdentity, ReadonlyDocument};

mod inline_math;

const MAX_ROWS: usize = 1_000_000;
const MAX_ITEM_BYTES: usize = 64 * 1024;
const HEIGHT_CACHE_CAPACITY: usize = 256;

/// 代码字体；与源码视图使用同一族名。
#[cfg(test)]
const CODE_FONT: &str = "Menlo";

/// 代码块内边距（原型 `pre` 18px 20px）。
const CODE_PADDING_X: f32 = 20.0;
const CODE_PADDING_Y: f32 = 18.0;

/// 表格单元格内边距（原型 `th, td` 9px 13px）。
const CELL_PADDING_X: f32 = 13.0;
const CELL_PADDING_Y: f32 = 9.0;

/// 目录字号与行高（原型 `.editor .toc` 14px）。
const TOC_FONT_SIZE: f32 = 14.0;
const TOC_LINE_HEIGHT: f32 = 22.0;

/// 引用块左边框（原型 `blockquote` 4px）与内边距。
const QUOTE_PADDING: f32 = 16.0;

/// 列表层级缩进（原型 `ul, ol` 的 `padding-left: 2em`）。
const LIST_INDENT: f32 = 32.0;

/// 列表标记槽位宽度。
const MARKER_WIDTH: f32 = 24.0;

/// 目录每级缩进。
const TOC_INDENT: f32 = 14.0;

/// 内容区生成标签；不是源码文字，不参与映射。
#[derive(Clone)]
pub(super) struct ContentCopy {
    pub(super) front_matter: SharedString,
    pub(super) footnote: SharedString,
    pub(super) toc_empty: SharedString,
    code_language: SharedString,
    plain_code: SharedString,
    copy_code: [SharedString; 3],
    alerts: [SharedString; 5],
}

impl ContentCopy {
    /// 构造内容标签；顺序与 `AlertKind` 的固定顺序一致。
    pub(super) fn new(
        front_matter: SharedString,
        footnote: SharedString,
        toc_empty: SharedString,
        code_language: SharedString,
        plain_code: SharedString,
        copy_code: [SharedString; 3],
        alerts: [SharedString; 5],
    ) -> Self {
        Self {
            front_matter,
            footnote,
            toc_empty,
            code_language,
            plain_code,
            copy_code,
            alerts,
        }
    }

    fn alert(&self, kind: AlertKind) -> SharedString {
        let index = match kind {
            AlertKind::Note => 0,
            AlertKind::Tip => 1,
            AlertKind::Important => 2,
            AlertKind::Warning => 3,
            AlertKind::Caution => 4,
        };
        self.alerts.get(index).cloned().unwrap_or_default()
    }
}

/// 整行继承的绘制样式；行内样式在此基础上叠加。
#[derive(Clone)]
struct RunBase {
    weight: FontWeight,
    color: u32,
    family: SharedString,
    fallbacks: Option<FontFallbacks>,
    /// 行内代码片段的背景；`None` 时沿用内容主题代码表面。
    code_surface: Option<u32>,
    theme: NativeTheme,
}

/// 行内样式叠加后的文本 run；`text` 是该行的完整绘制文字。
fn build_runs(text: &str, base_offset: usize, leaves: &[Leaf], base: &RunBase) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let mut cursor = 0usize;
    for leaf in leaves {
        let start = leaf.drawn.start.saturating_sub(base_offset).min(text.len());
        let end = leaf.drawn.end.saturating_sub(base_offset).min(text.len());
        if start < cursor {
            continue;
        }
        if start > cursor && !push_plain(&mut runs, text, cursor..start, base) {
            return Vec::new();
        }
        if !push_leaf(&mut runs, text, start..end, leaf, base) {
            return Vec::new();
        }
        cursor = cursor.max(end);
    }
    if cursor < text.len() && !push_plain(&mut runs, text, cursor..text.len(), base) {
        return Vec::new();
    }
    runs
}

fn push_plain(runs: &mut Vec<TextRun>, text: &str, range: Range<usize>, base: &RunBase) -> bool {
    let Some(slice) = text.get(range) else {
        return false;
    };
    if slice.is_empty() {
        return true;
    }
    runs.push(TextRun {
        len: slice.len(),
        font: Font {
            family: base.family.clone(),
            fallbacks: base.fallbacks.clone(),
            weight: base.weight,
            ..Font::default()
        },
        color: rgb(base.color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    });
    true
}

fn push_leaf(
    runs: &mut Vec<TextRun>,
    text: &str,
    range: Range<usize>,
    leaf: &Leaf,
    base: &RunBase,
) -> bool {
    let Some(slice) = text.get(range) else {
        return false;
    };
    if slice.is_empty() {
        return true;
    }
    let style = leaf.style;
    let weight = if style.bold {
        {
            let configured = base
                .theme
                .content_weight(&["inline", "strong", "weight"], FontWeight::BOLD);
            FontWeight(configured.0.max(base.weight.0))
        }
    } else {
        base.weight
    };
    let italic = style.italic;
    let code = (style.code || style.math).then(|| base.theme.text(TextRole::Code).font);
    let (family, fallbacks) = code.map_or_else(
        || (base.family.clone(), base.fallbacks.clone()),
        |font| (font.family, font.fallbacks),
    );
    let color = if style.link || matches!(leaf.kind, LeafKind::FootnoteReference) {
        base.theme
            .content(&["inline", "link", "color"], tokens::ACCENT)
    } else if matches!(leaf.kind, LeafKind::TaskMarker { .. }) {
        base.theme.content(&["task", "accent"], tokens::ACCENT)
    } else if style.math
        || style.image
        || matches!(
            leaf.kind,
            LeafKind::InlineMath | LeafKind::DisplayMath | LeafKind::Image | LeafKind::Unsupported
        )
    {
        base.theme.content(&["colors", "muted"], tokens::SECONDARY)
    } else if style.code {
        base.theme
            .content(&["inline", "codeSpan", "color"], base.color)
    } else if style.bold {
        base.theme
            .content(&["inline", "strong", "color"], base.color)
    } else if style.italic {
        base.theme
            .content(&["inline", "emphasis", "color"], base.color)
    } else if style.strike {
        base.theme
            .content(&["inline", "strike", "color"], base.color)
    } else {
        base.color
    };
    let background = if style.mark {
        Some(rgb(tokens::MARK_SURFACE).into())
    } else if style.code {
        Some(
            rgb(base.code_surface.unwrap_or_else(|| {
                base.theme
                    .content(&["inline", "codeSpan", "background"], tokens::CODE_SURFACE)
            }))
            .into(),
        )
    } else {
        None
    };
    let underline = (style.underline
        || style.link
            && base
                .theme
                .content_flag(&["inline", "link", "underline"], true))
    .then_some(UnderlineStyle {
        thickness: px(1.0),
        color: None,
        wavy: false,
    });
    let strikethrough = style.strike.then_some(StrikethroughStyle {
        thickness: px(1.0),
        color: None,
    });
    runs.push(TextRun {
        len: slice.len(),
        font: Font {
            family,
            fallbacks,
            weight,
            style: if italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..Font::default()
        },
        color: rgb(color).into(),
        background_color: background,
        underline,
        strikethrough,
    });
    true
}

fn styled_text(text: SharedString, runs: Vec<TextRun>) -> StyledText {
    let styled = StyledText::new(text);
    if runs.is_empty() {
        styled
    } else {
        styled.with_runs(runs)
    }
}

/// 把语法跨度叠加到行 run 上：按跨度边界切分 run 并只替换前景色。
///
/// 跨度来自 `aline_plugin::highlight`，按字节升序、互不重叠且保证落在字符
/// 边界；换行与跨度外文字保持 `RunBase` 的默认色。任何不一致（越界、非
/// 字符边界、run 总长与文字不符）都回退整行，绝不切出非法 run。
fn apply_syntax_colors(
    runs: &[TextRun],
    text: &str,
    spans: &[CodeSpan],
    palette: &CodePalette,
) -> Vec<TextRun> {
    if spans.is_empty() {
        return runs.to_vec();
    }
    let total: usize = runs.iter().map(|run| run.len).sum();
    if total != text.len() {
        return runs.to_vec();
    }
    let mut previous_end = 0usize;
    for span in spans {
        let valid = span.range.start >= previous_end
            && span.range.start < span.range.end
            && span.range.end <= text.len()
            && text.is_char_boundary(span.range.start)
            && text.is_char_boundary(span.range.end);
        if !valid {
            return runs.to_vec();
        }
        previous_end = span.range.end;
    }
    let mut out: Vec<TextRun> = Vec::with_capacity(runs.len() + spans.len());
    let mut cursor = 0usize;
    let mut span_index = 0usize;
    for run in runs {
        let run_end = cursor + run.len;
        let mut position = cursor;
        while position < run_end {
            while spans
                .get(span_index)
                .is_some_and(|span| span.range.end <= position)
            {
                span_index += 1;
            }
            let (end, color) = match spans.get(span_index) {
                Some(span) if span.range.start <= position => (
                    span.range.end.min(run_end),
                    rgb(palette.syntax(span.category)).into(),
                ),
                Some(span) => (span.range.start.min(run_end), run.color),
                None => (run_end, run.color),
            };
            let mut piece = run.clone();
            piece.len = end - position;
            piece.color = color;
            push_run(&mut out, piece);
            position = end;
        }
        cursor = run_end;
    }
    out
}

/// 追加 run 并合并相邻同绘制属性的片段，避免高亮把整行拆得过碎。
fn push_run(runs: &mut Vec<TextRun>, piece: TextRun) {
    if piece.len == 0 {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.font == piece.font
        && last.color == piece.color
        && last.background_color == piece.background_color
        && last.underline == piece.underline
        && last.strikethrough == piece.strikethrough
    {
        last.len += piece.len;
        return;
    }
    runs.push(piece);
}

/// 阅读面每帧的内容插件状态；由宿主按当前配置构造。
#[derive(Clone, Copy, Default)]
pub(super) struct ReaderPluginState {
    /// 高亮调色板；`None` 表示高亮关闭，代码块回退内容主题。
    pub(super) code_palette: Option<CodePalette>,
    pub(super) highlight_generation: u64,
    /// 表格增强开关；关闭只移除悬停插入按钮。
    pub(super) table_enhancements: bool,
}

/// 已采纳的源码语法色；普通阅读行和同快照的活动输入行都可消费。
pub(super) struct SourceHighlight<'a> {
    spans: &'a HighlightSpans,
    palette: CodePalette,
}

impl SourceHighlight<'_> {
    pub(super) fn styled(
        &self,
        parsed: &Parsed,
        projection: &Projection,
        appearance: &TextAppearance,
    ) -> Option<StyledText> {
        let spans = self.spans.source_row(parsed, projection);
        if spans.is_empty() {
            return None;
        }
        let text = projection.drawn_text();
        let runs = [TextRun {
            len: text.len(),
            font: appearance.font.clone(),
            color: rgb(appearance.color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
        Some(styled_text(
            SharedString::from(text.to_owned()),
            apply_syntax_colors(&runs, text, &spans, &self.palette),
        ))
    }
}

/// 标题字号与行高（原型 `.editor h1..h6`，行高 1.35）。
pub(super) fn heading_metrics(level: u8) -> (f32, f32) {
    match level {
        1 => (32.0, 43.2),
        2 => (24.0, 32.4),
        3 => (20.0, 27.0),
        4 => (17.0, 22.95),
        5 => (15.0, 20.25),
        _ => (14.0, 18.9),
    }
}

/// 仅紧凑显示块间普通换行。引用定义、额外空行、文档首尾和输入占位仍保留完整行高。
fn is_block_separator(parsed: &Parsed, row: &ContentRow) -> bool {
    let snapshot = parsed.snapshot();
    if row.drawn.is_some()
        || !matches!(&row.block, Block::Text { leaves } if leaves.is_empty())
        || row.source.start == 0
        || row.source.end == snapshot.len_bytes()
        || row.source.len() != 1
    {
        return false;
    }
    snapshot
        .src_range(row.source.clone())
        .and_then(|range| snapshot.slice(&range, aline_buffer::TextBudget::new(1)))
        .is_ok_and(|text| text == "\n")
}

/// 行块上下留白：由原型块级 margin 折算到行内 padding（相邻行各取一半）。
fn block_spacing(row: &ContentRow) -> (f32, f32) {
    if let Some(level) = row.heading {
        return match level {
            1 => (0.0, 20.0),
            2 => (16.0, 17.0),
            _ => (14.0, 8.0),
        };
    }
    match &row.block {
        Block::Code { .. } => (9.0, 12.0),
        Block::Table { .. } => (10.0, 12.0),
        Block::Rule => (14.0, 14.0),
        Block::Toc { .. } => (8.0, 8.0),
        Block::FrontMatter => (4.0, 4.0),
        Block::Text { leaves } => {
            if row.quote_depth > 0 {
                (10.0, 10.0)
            } else if row.list_depth > 0 {
                (2.0, 2.0)
            } else if leaves.is_empty() && row.drawn.is_none() {
                (0.0, 0.0)
            } else {
                (8.0, 8.0)
            }
        }
    }
}

fn marker_text(marker: ListMarker) -> String {
    match marker {
        ListMarker::Bullet => "•".to_owned(),
        ListMarker::Ordered(number) => format!("{number}."),
    }
}

/// 代码行号栏文字：每个逻辑行一行，行号从解析器给出的编号开始。
fn gutter_text(lines: &[CodeLine]) -> String {
    let mut text = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(&line.number().to_string());
    }
    text
}

/// 行号只在代码投影成功时生成；投影失败时该行显示受限提示，不构造整块行号文本。
fn visible_gutter(projected: bool, lines: &[CodeLine]) -> Option<String> {
    projected.then(|| gutter_text(lines))
}

/// 锚点恢复的项内偏移：有字形时按字形定位，无字形（非文本行或投影失败）回退行首。
fn restore_offset(glyph: Option<Point<Pixels>>, item_top: Pixels, viewport_delta: f32) -> Pixels {
    let base = glyph.map_or(px(0.0), |glyph| glyph.y - item_top);
    base - px(viewport_delta)
}

/// 超限表格/目录的受限提示：不渲染部分结构，完整源码保留在源码视图。
fn bounded_notice(theme: &NativeTheme, text: SharedString) -> AnyElement {
    div()
        .w_full()
        .bg(rgb(theme.content(
            &["readOnlyBlock", "background"],
            tokens::CODE_SURFACE,
        )))
        .border_1()
        .border_color(rgb(
            theme.content(&["readOnlyBlock", "border"], tokens::BORDER)
        ))
        .rounded_md()
        .px(px(16.0))
        .py(px(12.0))
        .text_size(px(13.0))
        .text_color(rgb(
            theme.content(&["readOnlyBlock", "color"], tokens::SECONDARY)
        ))
        .child(text)
        .into_any_element()
}

/// 行号栏右侧留白；宽度计算必须把这部分计入，否则数字区会被挤窄。
const GUTTER_GAP: f32 = 12.0;
/// 等宽字体单个数字的估算宽度。
const GUTTER_DIGIT_WIDTH: f32 = 8.0;

/// 行号栏宽度：按末行行号位数估算等宽数字宽度，并含右侧留白与少量余量。
fn gutter_width(text: &str) -> f32 {
    let digits = text
        .rsplit('\n')
        .next()
        .map_or(1, |last| last.chars().count().max(1));
    GUTTER_DIGIT_WIDTH * digits as f32 + GUTTER_GAP + 4.0
}

/// 子文本保持实际布局宽度，横滚不修改逻辑行或绘制映射。
pub(super) fn wrapping_text(
    id: &'static str,
    text: AnyElement,
    wrap: bool,
    layout: PreparedLayout,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
) -> gpui::Stateful<gpui::Div> {
    let observed = layout.clone();
    let text = div()
        .child(text)
        .on_children_prepainted(move |actual, _, _| {
            layout.mark_prepainted();
            bounds.set(actual.first().copied());
        });
    let container = div().id(id).flex_1().min_w_0().relative().child(
        canvas(
            move |bounds, window, _| observed.record_frame(bounds, window),
            |_, _, _, _| (),
        )
        .absolute()
        .inset_0(),
    );
    if wrap {
        container.whitespace_normal().child(text)
    } else {
        container
            .flex()
            .items_start()
            .whitespace_nowrap()
            .child(text.flex_none())
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
    }
}

/// 每个逻辑行号锚定实际代码布局中的首个字形，软换行不重复编号。
fn wrapped_numbers(
    starts: Vec<(usize, usize)>,
    layout: PreparedLayout,
    appearance: TextAppearance,
    color: u32,
) -> impl IntoElement {
    canvas(
        move |_, _, _| (),
        move |bounds, (), window, cx| {
            for (drawn_byte, number) in &starts {
                let Ok(Some(position)) = layout.position_for_index(*drawn_byte) else {
                    continue;
                };
                let text = SharedString::from(number.to_string());
                let shaped = window.text_system().shape_line(
                    text.clone(),
                    px(appearance.size),
                    &[TextRun {
                        len: text.len(),
                        font: appearance.font.clone(),
                        color: rgb(color).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                let origin = point(bounds.right() - px(GUTTER_GAP) - shaped.width, position.y);
                let _ = shaped.paint(
                    origin,
                    px(appearance.height),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn table_align(align: TableAlignment) -> TextAlign {
    match align {
        TableAlignment::None | TableAlignment::Left => TextAlign::Left,
        TableAlignment::Center => TextAlign::Center,
        TableAlignment::Right => TextAlign::Right,
    }
}

fn alert_key(kind: AlertKind) -> &'static str {
    match kind {
        AlertKind::Note => "note",
        AlertKind::Tip => "tip",
        AlertKind::Important => "important",
        AlertKind::Warning => "warning",
        AlertKind::Caution => "caution",
    }
}

fn alert_color(kind: AlertKind) -> u32 {
    match kind {
        AlertKind::Note => tokens::ALERT_NOTE,
        AlertKind::Tip => tokens::ALERT_TIP,
        AlertKind::Important => tokens::ALERT_IMPORTANT,
        AlertKind::Warning => tokens::ALERT_WARNING,
        AlertKind::Caution => tokens::ALERT_CAUTION,
    }
}

/// 尚未取得窗口尺寸时的安全默认：宽窗档位的列宽与正文宽度。
fn default_metrics() -> ContentMetrics {
    content_metrics(1200.0, 1200.0)
}

/// 只在 M6 帧中记录实际完成预绘制的行，与列表的滚动条估算分离。
#[derive(Default, Clone)]
struct ProbeRows(Rc<RefCell<Vec<PaintedBounds>>>);

type PaintedBounds = (usize, Bounds<Pixels>);

struct MeasuredRow {
    row: usize,
    token: LayoutToken,
    geometry: RowGeometry,
    bounds: Bounds<Pixels>,
}

#[derive(Clone)]
enum RowGeometry {
    Reading(Projection, PreparedLayout),
    Input(Rc<InputRowLayout>),
}

impl RowGeometry {
    fn projection(&self) -> &Projection {
        match self {
            Self::Reading(projection, _) => projection,
            Self::Input(input) => &input.projection,
        }
    }

    fn prepared(&self) -> &PreparedLayout {
        match self {
            Self::Reading(_, prepared) => prepared,
            Self::Input(input) => &input.prepared,
        }
    }

    fn matches_viewport_anchor(&self, document: &ReadonlyDocument) -> bool {
        match self {
            Self::Reading(_, _) => true,
            Self::Input(input) => input.matches_viewport_anchor(document),
        }
    }

    fn is_current(&self, cx: &App) -> bool {
        match self {
            Self::Reading(_, _) => true,
            Self::Input(input) => input.is_current(cx),
        }
    }
}

pub(super) struct TableCellInput {
    pub(super) row: usize,
    pub(super) column: usize,
    pub(super) element: AnyElement,
}

/// 行级命中回调；参数与 `ReaderSurface::render_row` 的调用方约定一致。
/// 第四个参数是平台修饰键（Cmd/Ctrl）是否按下，只有链接打开使用它。
type HitCallback =
    dyn Fn(&HitTarget, Result<CaretHit, HitError>, &PreparedLayout, bool, &mut Window, &mut App);

/// 生成导航回调；参数是目标源码字节偏移。
type NavigateCallback = dyn Fn(SourceNavigationTarget, &mut Window, &mut App);

/// 右键命中的正文目标。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ContextTarget {
    /// 正文文字；菜单提供新增链接与插入图片。
    Text,
    Diagram(PreviewKey),
    /// 正文图片；携带引用目标原文。
    Image(SharedString),
}

/// 右键回调；参数是目标、按下位置与窗口上下文。
pub(super) type ContextCallback = dyn Fn(ContextTarget, Point<Pixels>, &mut Window, &mut App);

/// 表格悬停插入回调；参数是悬停位置的表格目标与操作。
pub(super) type TableInsertCallback =
    dyn Fn(aline_edit::TableTarget, aline_edit::TableOperation, &mut Window, &mut App);

/// 悬停插入按钮的种类：行下边界或表头列右边界。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TableInsertEdge {
    /// 行下边界：在该行之后插入行。
    RowAfter,
    /// 表头列右边界：在该列之后插入列。
    ColumnAfter,
}

/// 悬停插入按钮始终在边界之后插入；前置插入留给右键菜单。
fn table_insert_operation(edge: TableInsertEdge) -> aline_edit::TableOperation {
    match edge {
        TableInsertEdge::RowAfter => aline_edit::TableOperation::InsertRow { after: true },
        TableInsertEdge::ColumnAfter => aline_edit::TableOperation::InsertColumn { after: true },
    }
}

/// 插入按钮激活；按钮自身只负责把点击、回车与空格转成一次激活。
type TableInsertActivate = dyn Fn(&mut Window, &mut App);

/// 悬停插入按钮的配色（背景、边框、文字），随主题的表格与次要色。
fn insert_button_colors(theme: &NativeTheme) -> (u32, u32, u32) {
    (
        theme.content(&["table", "headerBackground"], tokens::CODE_SURFACE),
        theme.content(&["table", "border"], tokens::BORDER),
        theme.content(&["colors", "muted"], tokens::SECONDARY),
    )
}

/// 表格悬停插入按钮：默认透明，悬停所在表格时显示；可聚焦并用回车/空格触发。
fn table_insert_button(
    colors: (u32, u32, u32),
    id: SharedString,
    group: SharedString,
    activate: Rc<TableInsertActivate>,
) -> gpui::Stateful<Div> {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(18.0))
        .h(px(18.0))
        .rounded_sm()
        .bg(rgb(colors.0))
        .border_1()
        .border_color(rgb(colors.1))
        .text_size(px(12.0))
        .line_height(px(14.0))
        .text_color(rgb(colors.2))
        .opacity(0.0)
        .group_hover(group, |style| style.opacity(1.0))
        .hover(|style| style.opacity(1.0))
        .focus(|style| style.opacity(1.0))
        .id(id)
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .child(SharedString::from("+"))
        .on_click({
            let activate = activate.clone();
            move |_, window, cx| activate(window, cx)
        })
        .on_key_down(move |event, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                activate(window, cx);
                cx.stop_propagation();
            }
        })
}

/// 绑定到创建导航控件时的文档、解析投影、布局和源码快照。
#[derive(Clone)]
pub(super) struct SourceNavigationTarget {
    pub(super) identity: InputIdentity,
    pub(super) projection: ProjectionId,
    pub(super) layout: LayoutToken,
    pub(super) source: SrcOffset,
}

/// 两个入口共用一次提示。GPUI 按列表实际宽度作废提示；重复应用会重建整棵行树。
#[derive(Clone, Default)]
struct HeightHints(Rc<Cell<Option<Pixels>>>);

impl HeightHints {
    fn invalidate(&self) {
        self.0.set(None);
    }

    fn claim(&self, width: Pixels) -> bool {
        let valid = (width > px(0.0)).then_some(width);
        let previous = self.0.replace(valid);
        valid.is_some() && previous != valid
    }

    /// GPUI 的统一提示会把已测量行也还原成未测量，导致本帧的行边界丢失。
    /// 短列表只有在全部行都有实际边界时才跳过；不缓存高度，后续可见行仍会重新布局。
    /// 大列表继续走原路径，避免逐行查找；首项不在视口起点时也保守地沿用原提示。
    fn needs_uniform_hint(count: usize, measured: impl FnMut(usize) -> bool) -> bool {
        count > HEIGHT_CACHE_CAPACITY || !(0..count).all(measured)
    }

    fn apply(&self, list: &ListState, height: f32) {
        if self.claim(list.viewport_bounds().size.width)
            && Self::needs_uniform_hint(list.item_count(), |i| list.bounds_for_item(i).is_some())
        {
            list.clone().with_uniform_item_height(px(height));
        }
    }
}

pub(super) struct ReaderSurface {
    generation: u64,
    index: Arc<ReaderIndex>,
    list: ListState,
    /// 需要用同一个输入区显示的阅读行；列表只保留这组的首行。
    folded_rows: Option<Range<usize>>,
    mode: EditorMode,
    heights: Rc<RefCell<LayoutCache>>,
    rendered: Rc<Cell<usize>>,
    // 编辑行提前返回，不走只读 render_row。分开记录，保留原 M1 只读计数含义。
    rendered_input: Cell<usize>,
    probe_rows: Option<ProbeRows>,
    layout_notice: Cell<Option<(&'static str, usize, usize)>>,
    rail_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    measured: Rc<RefCell<VecDeque<MeasuredRow>>>,
    restores: Rc<RefCell<RestoreState>>,
    metrics: Cell<ContentMetrics>,
    theme: NativeTheme,
    /// 正文图片入口缓存；未注入预算时恒为空，只显示替代文字。
    images: Rc<RefCell<super::body_image_cache::BodyImageCache>>,
    /// 只采纳同一解析快照的语法跨度，两种阅读模式共用。
    highlights: HighlightCache,
    alive: Rc<Cell<bool>>,
    hints: HeightHints,
}
impl ReaderSurface {
    pub(super) fn resource_frame(&self, frame: super::resource_evidence::Frame) {
        self.images.borrow_mut().trace = Some(frame);
    }

    pub(super) fn new(
        document: &ReadonlyDocument,
        generation: u64,
        evidence: Option<super::readonly_evidence::SharedEvidence>,
        media_budget: Option<crate::media::MediaBudget>,
    ) -> Result<Self, LayoutError> {
        let index = Self::prepare_index(document)?;
        Self::from_open_index(index, document, generation, evidence, media_budget)
    }

    pub(super) fn prepare_index(document: &ReadonlyDocument) -> Result<ReaderIndex, LayoutError> {
        ReaderIndex::new(document, MAX_ROWS)
    }

    /// 不把模式冻结到后台：使用打开协调器完成阈值和降级决策后的当前模式。
    pub(super) fn from_open_index(
        index: ReaderIndex,
        document: &ReadonlyDocument,
        generation: u64,
        evidence: Option<super::readonly_evidence::SharedEvidence>,
        media_budget: Option<crate::media::MediaBudget>,
    ) -> Result<Self, LayoutError> {
        index.check(document.parsed())?;
        Ok(Self::from_index(
            index,
            document.core().document_id().clone(),
            document.core().mode(),
            generation,
            evidence,
            media_budget,
        ))
    }

    /// 先就地销毁 GPUI 状态并取消恢复，只把不可变行数据送往回收槽。
    pub(super) fn into_retired_index(self) -> Arc<ReaderIndex> {
        Arc::clone(&self.index)
    }

    /// 组装已预检的索引，让宿主可在采用候选解析前完成阅读面准备。
    pub(super) fn from_index(
        index: ReaderIndex,
        document: DocumentId,
        mode: EditorMode,
        generation: u64,
        evidence: Option<super::readonly_evidence::SharedEvidence>,
        media_budget: Option<crate::media::MediaBudget>,
    ) -> Self {
        let list = ListState::new(index.row_count(mode), ListAlignment::Top, px(120.0));
        let restores = Rc::new(RefCell::new(RestoreState::new(
            document,
            index.snapshot_id().clone(),
        )));
        let scroll_restores = restores.clone();
        list.set_scroll_handler(move |_, _, _| {
            if let Some(evidence) = &evidence {
                evidence.borrow_mut().event("scroll-wheel");
            }
            scroll_restores.borrow_mut().cancel_current();
        });
        Self {
            generation,
            index: Arc::new(index),
            list,
            folded_rows: None,
            mode,
            heights: Rc::new(RefCell::new(LayoutCache::new(HEIGHT_CACHE_CAPACITY))),
            rendered: Rc::new(Cell::new(0)),
            rendered_input: Cell::new(0),
            probe_rows: None,
            layout_notice: Cell::new(None),
            rail_bounds: Rc::new(Cell::new(None)),
            measured: Rc::new(RefCell::new(VecDeque::new())),
            restores,
            metrics: Cell::new(default_metrics()),
            theme: NativeTheme::default(),
            images: Rc::new(RefCell::new(super::body_image_cache::BodyImageCache::new(
                media_budget,
            ))),
            highlights: HighlightCache::default(),
            alive: Rc::new(Cell::new(true)),
            hints: HeightHints::default(),
        }
    }
    /// 准备当前布局键；返回是否重建了列表（调用方需在帧末补未测量行高度提示）。
    pub(super) fn prepare(
        &mut self,
        document: &ReadonlyDocument,
        window: &Window,
        metrics: ContentMetrics,
        theme: &NativeTheme,
    ) -> Result<bool, LayoutError> {
        self.index.check(document.parsed())?;
        self.metrics.set(metrics);
        self.theme = theme.clone();
        let mode = document.core().mode();
        let appearance = self.theme.text(if mode == EditorMode::Source {
            TextRole::Source
        } else {
            TextRole::Body
        });
        let environment = LayoutEnvironment::new(
            metrics.text_width,
            window.scale_factor(),
            theme.generation,
            appearance.wrap,
            appearance.size,
            appearance.height,
        )?;
        let key = LayoutKey::new(document, mode, environment);
        let mut reset = false;
        if !self.heights.borrow().matches_key(&key) {
            reset = true;
            let has_layout = self.heights.borrow().token().is_some();
            let anchor = self.reset_anchor(document)?;
            self.heights.borrow_mut().prepare(key)?;
            self.measured.borrow_mut().clear();
            // 列表按像素滚动时，未测量行若按零高度计入总高，End 后 PageUp
            // 或滚动条拖动会跨过整段未测量区跳到首个已测量块。这里先重置，
            // 由调用方在帧末调用 `schedule_height_hint` 给未测量行补正文行高
            // 提示；该提示会被实际测量高度替换，且只影响像素跳转与滚动条比例。
            // 新阅读面已按初始模式构建列表，第一次校验布局键时无需重建。
            if has_layout || self.mode != mode {
                if self.mode != mode {
                    self.folded_rows = None;
                }
                let count = self.index.row_count(mode);
                self.list.reset(list_row(self.folded_rows.as_ref(), count));
                self.hints.invalidate();
            }
            if let Some(anchor) = anchor {
                let target = self
                    .index
                    .row_for_anchor(document.parsed(), mode, &anchor)?;
                let token = self
                    .heights
                    .borrow()
                    .token()
                    .ok_or(LayoutError::StaleInput)?;
                let target = list_row(self.folded_rows.as_ref(), target);
                let content = content_row(self.folded_rows.as_ref(), target);
                self.restores.borrow_mut().begin(anchor, content, token)?;
                self.list.scroll_to(ListOffset {
                    item_ix: target,
                    offset_in_item: px(0.0),
                });
            }
            self.mode = mode;
        }
        self.rendered.set(0);
        self.rendered_input.set(0);
        self.layout_notice.set(None);
        Ok(reset)
    }

    /// 布局重建时选择统一源码锚点；普通重排沿用当前视口位置。
    fn reset_anchor(
        &self,
        document: &ReadonlyDocument,
    ) -> Result<Option<SourceAnchor>, LayoutError> {
        if self.mode != document.core().mode()
            && document.is_editable()
            && document.is_parse_current()
        {
            // 真正切模式恢复当前源选区；旧视口锚点可能是多行块首，不能覆盖光标。
            // 未就绪解析仍交既有刷新链，禁止在旧快照上解释新的源码端点。
            let source = document
                .parsed()
                .snapshot()
                .src_offset(document.core().current_selection().head())
                .map_err(|_| LayoutError::InvalidRange)?;
            return SourceAnchor::new(document.parsed(), source, Affinity::After, 0.0).map(Some);
        }
        if self.heights.borrow().token().is_none() {
            return Ok(None);
        }
        Ok(self
            .restores
            .borrow()
            .pending()
            .map(|target| target.anchor)
            .or_else(|| self.capture_viewport_anchor(document).ok()))
    }
    /// 在帧末给未测量行补统一高度提示。
    ///
    /// GPUI `list` 在首次布局或宽度变化时会重建未测量行并清空高度提示，
    /// 因此在渲染阶段设置提示会被随后的 prepaint 抹掉；必须延后到帧末执行。
    pub(super) fn schedule_height_hint(&self, window: &mut Window, cx: &mut App) {
        let list = self.list.clone();
        let alive = self.alive.clone();
        let row_height = self.estimated_row_height();
        let hints = self.hints.clone();
        let heights = self.heights.clone();
        let token = heights.borrow().token();
        window.defer(cx, move |window, _| {
            if alive.get() && heights.borrow().token() == token {
                hints.apply(&list, row_height);
                window.refresh();
            }
        });
    }
    fn estimated_row_height(&self) -> f32 {
        self.theme.text(self.normal_text_role()).height
    }

    fn normal_text_role(&self) -> TextRole {
        if self.mode == EditorMode::Source {
            TextRole::Source
        } else {
            TextRole::Body
        }
    }

    pub(super) fn input_appearance(&self, row: usize, table_cell: bool) -> TextAppearance {
        let role = if table_cell {
            TextRole::Table
        } else if self.mode == EditorMode::Visual {
            self.index
                .content_row(row)
                .map_or(TextRole::Body, |content| {
                    if matches!(content.block, Block::Code { .. }) {
                        TextRole::Code
                    } else {
                        content.heading.map_or(TextRole::Body, TextRole::Heading)
                    }
                })
        } else {
            TextRole::Source
        };
        self.theme.text(role)
    }
    fn capture_viewport_anchor(
        &self,
        document: &ReadonlyDocument,
    ) -> Result<SourceAnchor, LayoutError> {
        let top = self.list.logical_scroll_top();
        let row = content_row(self.folded_rows.as_ref(), top.item_ix)
            .min(self.index.row_count(self.mode).saturating_sub(1));
        let token = self.heights.borrow().token();
        if let Some(measured) = self.measured.borrow().iter().rev().find(|measured| {
            measured.row == row
                && Some(measured.token) == token
                && measured.geometry.matches_viewport_anchor(document)
        }) {
            let viewport_top = self
                .rail_bounds
                .get()
                .map_or(measured.bounds.top(), |bounds| bounds.top());
            let point = point(
                measured.bounds.left(),
                viewport_top.max(measured.bounds.top()),
            );
            if let Ok(candidate) = measured.geometry.prepared().index_for_position(point) {
                let local_drawn = match candidate {
                    Ok(local_drawn) | Err(local_drawn) => local_drawn,
                };
                if let Ok(Some(glyph)) =
                    measured.geometry.prepared().position_for_index(local_drawn)
                {
                    return self.index.anchor_from_local(
                        document.parsed(),
                        measured.geometry.projection(),
                        local_drawn,
                        Affinity::Before,
                        f32::from(glyph.y - viewport_top),
                    );
                }
            }
        }
        self.index.anchor(
            document.parsed(),
            self.mode,
            row,
            -f32::from(top.offset_in_item),
        )
    }
    pub(super) fn has_pending_restore(&self) -> bool {
        self.restores.borrow().pending().is_some()
    }
    pub(super) fn cancel_restore(&self) -> bool {
        let request = self
            .restores
            .borrow()
            .pending()
            .map(|pending| pending.request);
        request.is_some_and(|request| self.restores.borrow_mut().cancel(&request))
    }
    pub(super) fn navigation_target(
        &self,
        document: &mut ReadonlyDocument,
        offset: usize,
    ) -> Option<SourceNavigationTarget> {
        if !document.is_parse_current() {
            return None;
        }
        let identity = document.input_identity().ok()?;
        let layout = self.layout_token()?;
        let parsed = document.parsed();
        if self.index.check(parsed).is_err() || identity.snapshot_id() != parsed.snapshot().id() {
            return None;
        }
        let source = parsed.snapshot().src_offset(offset).ok()?;
        Some(SourceNavigationTarget {
            identity,
            projection: parsed.projection().id().clone(),
            layout,
            source,
        })
    }
    /// 只在新解析已采纳时读取旧列表，等待期间的滚动优先于发起时的位置。
    pub(super) fn position_after_refresh(
        &self,
        document: &ReadonlyDocument,
        old: Option<&Self>,
        previous: &Parsed,
        committed_head: Option<&SrcOffset>,
    ) -> Result<(), LayoutError> {
        if let Some(committed_head) = committed_head
            && let Some(old) = old
            && old.mode == self.mode
            && self.mode == document.core().mode()
            && old
                .restores
                .borrow()
                .belongs_to(document.core().document_id())
            && self
                .restores
                .borrow()
                .belongs_to(document.core().document_id())
            && let Some(top) = self.input_viewport(old, previous, document.parsed(), committed_head)
        {
            self.list.scroll_to(top);
            return Ok(());
        }
        self.scroll_to_source(document, document.core().current_selection().head())
    }

    fn input_viewport(
        &self,
        old: &Self,
        previous: &Parsed,
        parsed: &Parsed,
        committed_head: &SrcOffset,
    ) -> Option<ListOffset> {
        let top = old.list.logical_scroll_top();
        let row = content_row(old.folded_rows.as_ref(), top.item_ix);
        let before = old.index.source_range(previous, self.mode, row).ok()?;
        let head = parsed.snapshot().validate_offset(committed_head).ok()?;
        // 局部提交前方的行首仍在同一源码位置。主动滚过编辑区时，按未变后缀
        // 在新索引复核行首，不能把旧行号或旧投影直接交给新阅读面。
        let suffix = old.index.row_count(self.mode).checked_sub(row)?;
        let after = self
            .index
            .row_count(self.mode)
            .checked_sub(suffix)
            .and_then(|row| {
                let range = self.index.source_range(parsed, self.mode, row).ok()?;
                let start = range.byte_range().start;
                (start > head
                    && parsed.snapshot().len_bytes().checked_sub(start)?
                        == previous
                            .snapshot()
                            .len_bytes()
                            .checked_sub(before.byte_range().start)?)
                .then_some(start)
            });
        let start = after
            .or_else(|| (before.byte_range().start <= head).then_some(before.byte_range().start))?;
        let source = parsed.snapshot().src_offset(start).ok()?;
        let anchor = SourceAnchor::new(
            parsed,
            source,
            Affinity::After,
            -f32::from(top.offset_in_item),
        )
        .ok()?;
        let target = self.index.row_for_anchor(parsed, self.mode, &anchor).ok()?;
        let mapped = self.index.source_range(parsed, self.mode, target).ok()?;
        if mapped.byte_range().start != start {
            return None;
        }
        Some(ListOffset {
            item_ix: list_row(self.folded_rows.as_ref(), target),
            offset_in_item: px(-anchor.viewport_delta()),
        })
    }

    /// 把包含目标源码偏移的行滚动到顶部；用于目录与脚注跳转。
    pub(super) fn scroll_to_source(
        &self,
        document: &ReadonlyDocument,
        offset: usize,
    ) -> Result<(), LayoutError> {
        let source = document
            .parsed()
            .snapshot()
            .src_offset(offset)
            .map_err(|_| LayoutError::InvalidRange)?;
        let anchor = SourceAnchor::new(document.parsed(), source, Affinity::After, 0.0)?;
        let row = self
            .index
            .row_for_anchor(document.parsed(), self.mode, &anchor)?;
        self.cancel_restore();
        self.list.scroll_to(ListOffset {
            item_ix: list_row(self.folded_rows.as_ref(), row),
            offset_in_item: px(0.0),
        });
        #[cfg(debug_assertions)]
        eprintln!("m1-navigate source={offset} row={row} mode={:?}", self.mode);
        Ok(())
    }

    pub(super) fn input_row(
        &self,
        document: &ReadonlyDocument,
        row: usize,
    ) -> Option<aline_buffer::SrcRange> {
        self.index
            .source_range(document.parsed(), self.mode, row)
            .ok()
    }

    /// 在同一旧快照的列表中揭示暂存的源码输入行，拒绝重排后不再匹配的行。
    pub(super) fn reveal_source_input_row(
        &self,
        document: &ReadonlyDocument,
        expected: &SrcRange,
    ) -> Result<(), LayoutError> {
        let parsed = document.parsed();
        parsed
            .snapshot()
            .validate_range(expected)
            .map_err(|_| LayoutError::StaleInput)?;
        let source = parsed
            .snapshot()
            .src_offset(expected.byte_range().start)
            .map_err(|_| LayoutError::InvalidRange)?;
        let anchor = SourceAnchor::new(parsed, source, Affinity::After, 0.0)?;
        let row = self.index.row_for_anchor(parsed, self.mode, &anchor)?;
        if self.index.source_range(parsed, self.mode, row)? != *expected {
            return Err(LayoutError::StaleInput);
        }
        self.cancel_restore();
        self.list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.0),
        });
        Ok(())
    }

    /// 只在当前输入投影就绪后，用输入区替换容器的所有阅读行。
    pub(super) fn prepare_container_input(
        &mut self,
        document: &mut ReadonlyDocument,
        active: Option<&SourceInputSite>,
    ) -> Option<ContainerInput> {
        let input = ContainerInput::new(document, &self.index, active);
        let next = input.as_ref().map(|input| input.rows.clone());
        if self.folded_rows == next {
            return input;
        }
        // 保留待恢复的源码位置。若视口顶部落在将被替换的容器内，改用输入区的
        // 字形几何恢复原位置，避免点击较长列表的后部时跳回标记行。
        let top = content_row(
            self.folded_rows.as_ref(),
            self.list.logical_scroll_top().item_ix,
        );
        let mut anchor = self.restores.borrow().pending().map(|target| target.anchor);
        if anchor.is_none()
            && document.is_parse_current()
            && (next.as_ref().is_some_and(|rows| rows.contains(&top))
                || self
                    .folded_rows
                    .as_ref()
                    .is_some_and(|rows| rows.contains(&top)))
        {
            anchor = self.capture_viewport_anchor(document).ok();
        }
        self.cancel_restore();
        let restore = anchor.zip(self.layout_token()).and_then(|(anchor, token)| {
            let target = self
                .index
                .row_for_anchor(document.parsed(), self.mode, &anchor)
                .ok()?;
            let row = list_row(next.as_ref(), target);
            self.restores
                .borrow_mut()
                .begin(anchor, content_row(next.as_ref(), row), token)
                .ok()?;
            Some(row)
        });
        if let Some(old) = self.folded_rows.take() {
            self.list.splice(old.start..old.start + 1, old.len());
        }
        if let Some(rows) = &next {
            self.list.splice(rows.clone(), 1);
        }
        self.folded_rows = next;
        self.hints.invalidate();
        // 同一次开块或关块可能保持 Parsed 身份。清除旧行的几何，等待当前帧测量。
        self.measured.borrow_mut().clear();
        if let Some(row) = restore {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.0),
            });
        }
        input
    }

    pub(super) fn wrap_input_row(
        &self,
        document: &ReadonlyDocument,
        row: usize,
        input: AnyElement,
        geometry: InputRowLayout,
        on_context: Rc<ContextCallback>,
        code: Option<(SharedString, AnyElement)>,
    ) -> AnyElement {
        self.rendered_input
            .set(self.rendered_input.get().saturating_add(1));
        let metrics = self.metrics.get();
        let last_row = self.index.row_count(self.mode).saturating_sub(1);
        let outer = div().w_full().flex().justify_center().child(
            div()
                .relative()
                .w_full()
                .max_w(px(metrics.column_width))
                .px(px(metrics.padding_x))
                .pt(px(if row == 0 { metrics.padding_top } else { 0.0 }))
                .pb(px(
                    if list_row(self.folded_rows.as_ref(), row)
                        == list_row(self.folded_rows.as_ref(), last_row)
                    {
                        metrics.padding_bottom
                    } else {
                        0.0
                    },
                ))
                .child(input)
                .when_some(code, |row, (group, controls)| {
                    row.group(group).child(controls)
                }),
        );
        // 输入行使用自身的受检投影、实际文本布局及 bounds，不能把块内第 N 行
        // 的源码锚点按整个块首结算。旧输入身份或旧布局 token 不参与恢复。
        let text_bounds = geometry.text_bounds.clone();
        self.measured_row(
            outer,
            row,
            self.heights.borrow().token(),
            Some(RowGeometry::Input(Rc::new(geometry))),
            text_bounds,
            document.core().document_id().clone(),
        )
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            on_context(ContextTarget::Text, event.position, window, cx);
            cx.stop_propagation();
        })
        .into_any_element()
    }

    fn top_source(&self, parsed: &Parsed) -> Option<SrcOffset> {
        self.top_source_from(parsed, self.top_content_row())
    }

    /// 按已取得的阅读行定位顶部源码。列表项渲染期间 gpui 已持有 `ListState`
    /// 的内部可变借用，此时不能再经 `top_content_row` 读滚动位置，必须把
    /// 渲染前算好的行传进来。
    fn top_source_from(&self, parsed: &Parsed, row: usize) -> Option<SrcOffset> {
        let start = self
            .index
            .source_range(parsed, self.mode, row)
            .ok()?
            .byte_range()
            .start;
        parsed.snapshot().src_offset(start).ok()
    }

    pub(super) fn request_highlight(
        &self,
        document: &ReadonlyDocument,
        row: usize,
        top_row: usize,
        generation: u64,
    ) -> Option<HighlightRequest> {
        if !document.is_parse_current() {
            return None;
        }
        let block_row = match self.mode {
            EditorMode::Visual => row,
            EditorMode::Source => self.index.code_covering_source_row(row)?,
        };
        let content = self.index.content_row(block_row)?;
        let Block::Code { info, .. } = &content.block else {
            return None;
        };
        let parsed = document.parsed();
        let block_start = parsed.snapshot().src_offset(content.source.start).ok()?;
        let top = self
            .top_source_from(parsed, top_row)
            .unwrap_or_else(|| block_start.clone());
        if !self.highlights.wants(generation, &block_start, &top) {
            return None;
        }
        let drawn = self.index.code_drawn(parsed, block_row)?;
        HighlightRequest::new(
            document,
            generation,
            block_start,
            drawn,
            info,
            MAX_ITEM_BYTES,
        )
    }

    pub(super) fn accept_highlight(
        &mut self,
        parsed: &Parsed,
        generation: u64,
        block_start: &SrcOffset,
        result: HighlightResult,
    ) {
        if self.index.check(parsed).is_ok() {
            let top = self
                .top_source(parsed)
                .unwrap_or_else(|| block_start.clone());
            self.highlights
                .insert(generation, block_start, &top, result);
        }
    }

    pub(super) fn source_highlight(
        &self,
        parsed: &Parsed,
        row: usize,
        plugins: ReaderPluginState,
    ) -> Option<SourceHighlight<'_>> {
        if self.mode != EditorMode::Source {
            return None;
        }
        self.index.check(parsed).ok()?;
        let palette = plugins.code_palette?;
        let block = self
            .index
            .content_row(self.index.code_covering_source_row(row)?)?;
        let start = parsed.snapshot().src_offset(block.source.start).ok()?;
        let spans = self
            .highlights
            .spans(plugins.highlight_generation, &start)?;
        Some(SourceHighlight { spans, palette })
    }

    pub(super) fn top_content_row(&self) -> usize {
        content_row(
            self.folded_rows.as_ref(),
            self.list.logical_scroll_top().item_ix,
        )
    }

    pub(super) fn diagram_at(
        &self,
        document: &ReadonlyDocument,
        src_off: usize,
    ) -> Option<PreviewKey> {
        let parsed = document.parsed();
        let offset = parsed.snapshot().src_offset(src_off).ok()?;
        let anchor = SourceAnchor::new(parsed, offset, Affinity::After, 0.).ok()?;
        let row = self
            .index
            .row_for_anchor(parsed, EditorMode::Visual, &anchor)
            .ok()?;
        let content = self.index.content_row(row)?;
        if matches!(&content.block, Block::Code { info, .. } if info.split_whitespace().next() == Some("mermaid"))
        {
            Some(PreviewKey::block(row))
        } else {
            None
        }
    }

    pub(super) fn asset_renderer(
        &self,
        row: usize,
        context: &super::asset_preview::PreviewContext,
    ) -> Option<crate::render_worker::AssetRenderer> {
        use crate::render_worker::AssetRenderer;
        let content = self.index.content_row(row)?;
        match &content.block {
            Block::Code { info, .. } if info.split_whitespace().next() == Some("mermaid") => {
                Some(context.mermaid())
            }
            Block::Text { leaves } if matches!(leaves.as_slice(), [leaf] if leaf.kind == LeafKind::DisplayMath) => {
                Some(AssetRenderer::Formula)
            }
            _ => None,
        }
    }

    pub(super) fn asset_source(
        &self,
        document: &ReadonlyDocument,
        row: usize,
        context: &super::asset_preview::PreviewContext,
        maximum: u64,
    ) -> Option<(crate::render_worker::AssetRenderer, Option<String>)> {
        use crate::render_worker::AssetRenderer;
        let renderer = self.asset_renderer(row, context)?;
        let projection = self
            .index
            .projection(document.parsed(), EditorMode::Visual, row, MAX_ITEM_BYTES)
            .ok()?;
        let text = projection.drawn_text().trim();
        let source = match renderer {
            AssetRenderer::Formula | AssetRenderer::FormulaLightInk => {
                text.strip_prefix("$$")?.strip_suffix("$$")?.trim()
            }
            AssetRenderer::Mermaid(_) => text,
        };
        let within_limit = u64::try_from(source.len()).is_ok_and(|length| length <= maximum);
        Some((
            renderer,
            (within_limit && !source.is_empty()).then(|| source.to_owned()),
        ))
    }

    pub(super) fn inline_formulas<'a>(
        &'a self,
        document: &'a ReadonlyDocument,
        row: usize,
    ) -> impl Iterator<Item = (PreviewKey, Option<&'a str>)> {
        let (leaves, table_rows): (&[Leaf], &[TableRow]) =
            match self.index.content_row(row).map(|content| &content.block) {
                Some(Block::Text { leaves }) => (leaves, &[]),
                Some(Block::Table {
                    rows,
                    truncated: false,
                    ..
                }) => (&[], rows),
                _ => (&[], &[]),
            };
        let projection = document.parsed().projection();
        leaves
            .iter()
            .chain(
                table_rows
                    .iter()
                    .flat_map(|row| row.cells.iter())
                    .flat_map(|cell| &cell.leaves),
            )
            .filter_map(move |leaf| {
                let key = inline_math_key(projection, row, leaf)?;
                let body = projection
                    .drawn_text()
                    .get(leaf.drawn.clone())?
                    .strip_prefix('$')
                    .and_then(|literal| literal.strip_suffix('$'))
                    .map(str::trim);
                Some((key, body.filter(|body| !body.is_empty())))
            })
    }

    #[expect(clippy::too_many_arguments, reason = "行渲染共享文档、文案和窗口回调")]
    pub(super) fn render_row(
        &self,
        document: &mut ReadonlyDocument,
        access: BodyAccess,
        row: usize,
        failure: SharedString,
        copy: &ContentCopy,
        table_input: Option<TableCellInput>,
        plugins: ReaderPluginState,
        on_table_insert: impl Fn(
            aline_edit::TableTarget,
            aline_edit::TableOperation,
            &mut Window,
            &mut App,
        ) + 'static,
        on_hit: impl Fn(
            &HitTarget,
            Result<CaretHit, HitError>,
            &PreparedLayout,
            bool,
            &mut Window,
            &mut App,
        ) + 'static,
        on_navigate: impl Fn(SourceNavigationTarget, &mut Window, &mut App) + 'static,
        on_context: Rc<ContextCallback>,
        on_code: super::code_controls::CodeControls,
        preview: Option<AnyElement>,
        assets: &AssetPreview,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        self.rendered.set(self.rendered.get().saturating_add(1));
        if self.mode == EditorMode::Source {
            return self.render_source_row(
                document, access, row, failure, copy, plugins, on_hit, on_context, on_code,
            );
        }
        self.render_visual_row(
            document,
            access,
            row,
            failure,
            copy,
            table_input,
            plugins,
            Rc::new(on_table_insert),
            Rc::new(on_hit),
            Rc::new(on_navigate),
            on_context,
            on_code,
            preview,
            assets,
            window,
            cx,
        )
    }

    #[expect(clippy::too_many_arguments, reason = "源码行共用命中与代码块操作回调")]
    fn render_source_row(
        &self,
        document: &mut ReadonlyDocument,
        access: BodyAccess,
        row: usize,
        failure: SharedString,
        copy: &ContentCopy,
        plugins: ReaderPluginState,
        on_hit: impl Fn(
            &HitTarget,
            Result<CaretHit, HitError>,
            &PreparedLayout,
            bool,
            &mut Window,
            &mut App,
        ) + 'static,
        on_context: Rc<ContextCallback>,
        on_code: super::code_controls::CodeControls,
    ) -> AnyElement {
        let metrics = self.metrics.get();
        let appearance = self.theme.text(TextRole::Source);
        let caret_color = self.theme.content(&["colors", "caret"], tokens::LINK);
        let projection = self
            .index
            .projection(document.parsed(), self.mode, row, MAX_ITEM_BYTES);
        let projection = projection.ok();
        let styled = projection
            .as_ref()
            .map(|projection| {
                let parsed = document.parsed();
                self.source_highlight(parsed, row, plugins)
                    .and_then(|syntax| syntax.styled(parsed, projection, &appearance))
                    .unwrap_or_else(|| {
                        StyledText::new(SharedString::from(projection.drawn_text().to_owned()))
                    })
            })
            .unwrap_or_else(|| StyledText::new(failure));
        let prepared = PreparedLayout::new(styled.layout().clone());
        let click_prepared = prepared.clone();
        let caret_prepared = prepared.clone();
        let mark_prepared = prepared.clone();
        let cache = self.heights.clone();
        let token = cache.borrow().token();
        let caret = if document.is_parse_current()
            && (!document.is_editable() || access != BodyAccess::Hidden)
        {
            document
                .parsed()
                .snapshot()
                .src_offset(document.core().current_selection().head())
                .ok()
                .and_then(|source| projection.as_ref()?.drawn_at(&source, Affinity::After).ok())
                .map(|mapped| mapped.value().byte_offset())
        } else {
            None
        };
        let geometry_projection = projection.clone();
        let hit = token
            .and_then(|token| {
                projection
                    .clone()
                    .map(|projection| HitTarget::new(document, token, projection))
            })
            .transpose()
            .ok()
            .flatten();
        let click_cache = cache.clone();
        let restore_document = document.core().document_id().clone();
        let text_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let bounds_cell = text_bounds.clone();
        let source_start = self
            .index
            .source_range(document.parsed(), self.mode, row)
            .map(|range| range.byte_range().start)
            .unwrap_or_default();
        let last_row = self.index.row_count(self.mode).saturating_sub(1);
        let element_id =
            SharedString::from(format!("reader-row-{}-{source_start}", self.generation));
        let code_controls = self.source_code_controls(document, row, copy, on_code);
        let content = div()
            .relative()
            .w_full()
            .max_w(px(metrics.column_width))
            .px(px(metrics.padding_x))
            .pt(px(if row == 0 { metrics.padding_top } else { 0.0 }))
            .pb(px(if row == last_row {
                metrics.padding_bottom
            } else {
                0.0
            }))
            .min_h(px(appearance.height))
            .text_size(px(appearance.size))
            .line_height(px(appearance.height))
            .font(appearance.font.clone())
            .text_color(rgb(appearance.color))
            .child(wrapping_text(
                "source-text-scroll",
                styled.into_any_element(),
                appearance.wrap,
                mark_prepared,
                bounds_cell,
            ))
            .children(caret.map(|caret| {
                canvas(
                    move |_, _, _| (),
                    move |_, (), window, _| {
                        caret_prepared.paint_caret(
                            caret,
                            caret_color,
                            access == BodyAccess::Static,
                            window,
                        );
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full()
            }))
            .when_some(code_controls, |row, (group, controls)| {
                row.group(group).child(controls)
            });
        let outer = div().w_full().flex().justify_center().child(content);
        let outer = self.measured_row(
            outer,
            row,
            token,
            geometry_projection
                .map(|projection| RowGeometry::Reading(projection, prepared.clone())),
            text_bounds,
            restore_document,
        );
        outer
            .id(element_id)
            .when_some(hit, |outer, target| {
                outer.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    #[cfg(debug_assertions)]
                    if let Ok(bounds) = click_prepared.bounds() {
                        eprintln!("m1-hit-layout point_x={} point_y={} bounds_x={} bounds_y={} bounds_w={} bounds_h={}", f32::from(event.position.x), f32::from(event.position.y), f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height));
                    }
                    let candidate = target
                        .ensure_layout(click_cache.borrow().token())
                        .and_then(|()| target.click(&click_prepared, event.position, window));
                    on_hit(
                        &target,
                        candidate,
                        &click_prepared,
                        event.modifiers.platform,
                        window,
                        cx,
                    );
                })
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                on_context(ContextTarget::Text, event.position, window, cx);
                cx.stop_propagation();
            })
            .into_any_element()
    }

    /// 源码保持逐行原文，块首行复用可视化代码控件和正文投影。
    pub(super) fn source_code_controls(
        &self,
        document: &mut ReadonlyDocument,
        row: usize,
        copy: &ContentCopy,
        controls: super::code_controls::CodeControls,
    ) -> Option<(SharedString, AnyElement)> {
        if self.mode != EditorMode::Source {
            return None;
        }
        let block_row = self.index.code_starting_on_source_row(row)?;
        let content = self.index.content_row(block_row)?;
        let Block::Code { info, .. } = &content.block else {
            return None;
        };
        let projection = self
            .index
            .projection(
                document.parsed(),
                EditorMode::Visual,
                block_row,
                MAX_ITEM_BYTES,
            )
            .ok()?;
        let target =
            super::code_controls::LanguageTarget::new(document, content.source.clone(), info)?;
        let editable = document.is_editable();
        let group = SharedString::from(format!("source-code-{}-{row}", self.generation));
        Some((
            group.clone(),
            div()
                .absolute()
                .right(px(6.))
                .top(px(if row == 0 {
                    self.metrics.get().padding_top
                } else {
                    1.
                }))
                .w(px(260.))
                .h(px(self.theme.text(TextRole::Source).height))
                .when(editable, |row| {
                    row.child(super::code_controls::language_button(
                        target.clone(),
                        group.clone(),
                        info,
                        copy.code_language.clone(),
                        copy.plain_code.clone(),
                        controls.dispatch.clone(),
                    ))
                })
                .child(super::code_controls::copy_button(
                    target,
                    group,
                    SharedString::from(projection.drawn_text().to_owned()),
                    &copy.copy_code,
                    controls,
                ))
                .into_any_element(),
        ))
    }

    /// 解析本行图片叶子；未注入预算时返回空，行内只保留替代文字。
    ///
    /// 返回引用目标原文与已通过入口校验的图片；右键菜单需要目标本身。
    fn row_images(
        &self,
        document: &ReadonlyDocument,
        leaves: &[Leaf],
        window: &Window,
        cx: &App,
    ) -> Vec<(SharedString, Rc<super::body_image_cache::RenderableImage>)> {
        let directory = document.path().parent().unwrap_or(Path::new(""));
        let mut images = Vec::new();
        for leaf in leaves {
            if leaf.kind != LeafKind::Image {
                continue;
            }
            let Some(destination) = leaf.destination.as_deref() else {
                continue;
            };
            let temporary = destination
                .starts_with("aline-temp:")
                .then(|| document.temporary_image_path(destination))
                .flatten();
            if let Some(image) = super::body_image_cache::BodyImageCache::request(
                &self.images,
                destination,
                directory,
                temporary,
                window,
                cx,
            ) {
                images.push((SharedString::from(destination), image));
            }
        }
        images
    }

    #[expect(clippy::too_many_arguments, reason = "表格输入和命中由窗口持有")]
    fn render_visual_row(
        &self,
        document: &mut ReadonlyDocument,
        access: BodyAccess,
        row: usize,
        failure: SharedString,
        copy: &ContentCopy,
        mut table_input: Option<TableCellInput>,
        plugins: ReaderPluginState,
        on_table_insert: Rc<TableInsertCallback>,
        on_hit: Rc<HitCallback>,
        on_navigate: Rc<NavigateCallback>,
        on_context: Rc<ContextCallback>,
        on_code: super::code_controls::CodeControls,
        preview: Option<AnyElement>,
        assets: &AssetPreview,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let metrics = self.metrics.get();
        let Some(content) = self.index.content_row(row) else {
            return div().into_any_element();
        };
        let source_start = content.source.start;
        let token = self.heights.borrow().token();
        let document_id = document.core().document_id().clone();
        let projected =
            self.index
                .projection(document.parsed(), EditorMode::Visual, row, MAX_ITEM_BYTES);
        let layout_error = projected.as_ref().err().copied();
        let projection = projected.ok();
        let (old_top, old_bottom) = block_spacing(content);
        let (top, bottom) = if let Some(level) = content.heading {
            let key = heading_key(level);
            (
                self.theme
                    .content_number(&["headings", key, "marginBefore"], old_top),
                self.theme
                    .content_number(&["headings", key, "marginAfter"], old_bottom),
            )
        } else if content.drawn.is_none()
            && matches!(&content.block, Block::Text { leaves } if leaves.is_empty())
        {
            (0.0, 0.0)
        } else {
            let after = match &content.block {
                Block::Text { .. } if content.list_depth > 0 => "listItemGap",
                Block::Text { .. } if content.quote_depth == 0 && content.gray.is_none() => {
                    "paragraphAfter"
                }
                _ => "blockAfter",
            };
            (
                self.theme
                    .content_number(&["spacing", "blockBefore"], old_top),
                self.theme.content_number(&["spacing", after], old_bottom),
            )
        };
        let quote = content.quote_depth > 0;
        let alert = content.alert;
        let heading = content.heading;
        let gray = content.gray.is_some();
        let list_depth = content.list_depth;
        let marker = content.marker;
        let label = content.label;
        let alert_badge = content.alert_badge.then_some(alert).flatten();
        let fallback = match content.block {
            Block::Rule | Block::FrontMatter => Some(content.source.start),
            _ => None,
        };
        let footnote_target = match &content.block {
            Block::Text { leaves }
                if leaves
                    .iter()
                    .any(|leaf| leaf.kind == LeafKind::FootnoteReference) =>
            {
                footnote_reference_target(document.parsed(), &content.source)
            }
            Block::Text { .. } if content.gray == Some(GrayKind::Footnote) => {
                footnote_definition_target(document.parsed(), &content.source)
            }
            _ => None,
        };
        let base_offset = content.drawn.as_ref().map_or(0, |drawn| drawn.start);
        let text_appearance = self
            .theme
            .text(heading.map_or(TextRole::Body, TextRole::Heading));
        let font_size = text_appearance.size;
        // 空投影只保留半个字身供点击，两侧仍按主题计距。打开编辑走独立输入行。
        let line_height = if is_block_separator(document.parsed(), content) {
            text_appearance.height.min(font_size * 0.5)
        } else {
            text_appearance.height
        };
        let base_color = if gray {
            self.theme
                .content(&["readOnlyBlock", "color"], tokens::SECONDARY)
        } else if quote && alert.is_none() {
            self.theme
                .content(&["blockquote", "color"], tokens::SECONDARY)
        } else {
            text_appearance.color
        };
        let base = RunBase {
            weight: text_appearance.font.weight,
            color: base_color,
            family: text_appearance.font.family.clone(),
            fallbacks: text_appearance.font.fallbacks.clone(),
            code_surface: None,
            theme: self.theme.clone(),
        };
        let text_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let mut geometry: Option<(Projection, PreparedLayout)> = None;
        let mut hit: Option<HitTarget> = None;
        let block: AnyElement = match &content.block {
            Block::Text { leaves } => {
                // 缺口行没有绘制范围，显示为空行；只有存在绘制范围却取窗口失败时才提示。
                let text = match &projection {
                    Some(projection) => SharedString::from(projection.drawn_text().to_owned()),
                    None if content.drawn.is_none() => SharedString::from(""),
                    None => {
                        self.record_layout_notice(row, &failure, layout_error, false);
                        failure.clone()
                    }
                };
                let runs = if projection.is_some() {
                    build_runs(&text, base_offset, leaves, &base)
                } else {
                    Vec::new()
                };
                let styled = styled_text(text, runs);
                let prepared = PreparedLayout::new(styled.layout().clone());
                let mark_prepared = prepared.clone();
                let bounds_cell = text_bounds.clone();
                let text_element = match &projection {
                    Some(projection) => inline_math::with_inline_math(
                        styled,
                        inline_math_images(
                            assets,
                            row,
                            leaves,
                            document.parsed().projection(),
                            projection,
                            base_offset,
                        ),
                        None,
                    ),
                    None => styled.into_any_element(),
                };
                let text_wrap = wrapping_text(
                    "body-text-scroll",
                    text_element,
                    text_appearance.wrap,
                    mark_prepared,
                    bounds_cell,
                );
                if let Some(projection) = projection.clone() {
                    geometry = Some((projection, prepared));
                }
                hit = token
                    .zip(projection.clone())
                    .and_then(|(token, projection)| {
                        HitTarget::for_visual_text(document, token, projection).ok()
                    });
                let line = div()
                    .flex()
                    .items_start()
                    .when_some(label, |line, label| {
                        line.child(footnote_label(
                            label,
                            copy,
                            self.theme.content(&["colors", "muted"], tokens::SECONDARY),
                        ))
                    })
                    .when_some(marker, |line, marker| {
                        line.child(marker_chip(
                            marker,
                            self.theme
                                .content(&["list", "markerColor"], tokens::SECONDARY),
                        ))
                    })
                    .child(text_wrap);
                let images = self.row_images(document, leaves, window, cx);
                if images.is_empty() {
                    // 单图行的最后一个子元素是保留下来的替代文字。
                    let witness = if self.probe_rows.is_some()
                        && let [leaf] = leaves.as_slice()
                        && leaf.kind == LeafKind::Image
                    {
                        leaf.destination
                            .as_deref()
                            .and_then(|target| self.images.borrow().witness(target))
                    } else {
                        None
                    };
                    line.when_some(witness, |line, witness| witness.observe(line))
                        .into_any_element()
                } else {
                    // 行内混排图片无法嵌进单一 `StyledText`：图片显示在文字上方，
                    // 替代文字仍在同一行保留，命中与锚点映射不受影响。
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .children(
                            images
                                .iter()
                                .enumerate()
                                .map(|(index, (destination, image))| {
                                    body_image_element(
                                        image,
                                        metrics.text_width,
                                        body_image_element_id(source_start, index),
                                        destination.clone(),
                                        on_context.clone(),
                                        self.probe_rows.as_ref().and_then(|_| {
                                            self.images.borrow().witness(destination)
                                        }),
                                    )
                                }),
                        )
                        .child(line)
                        .into_any_element()
                }
            }
            Block::Code { info, lines, .. } => {
                let control_target = projection.as_ref().and_then(|_| {
                    super::code_controls::LanguageTarget::new(
                        document,
                        content.source.clone(),
                        info,
                    )
                });
                let language = control_target.clone().filter(|_| document.is_editable());
                let palette = plugins.code_palette;
                // 调色板统一接管代码表面、默认文字与逐 run 背景；关闭时
                // 完全沿用内容主题，行号与编辑能力不受影响。
                let code_text = self.theme.text(TextRole::Code);
                let code_color =
                    |field, fallback| self.theme.content(&["codeBlock", field], fallback);
                let code_base = RunBase {
                    color: palette.map_or(code_text.color, |palette| palette.color),
                    weight: code_text.font.weight,
                    family: code_text.font.family.clone(),
                    fallbacks: code_text.font.fallbacks.clone(),
                    ..base.clone()
                };
                let text = projection
                    .as_ref()
                    .map(|projection| SharedString::from(projection.drawn_text().to_owned()))
                    .unwrap_or_else(|| failure.clone());
                let spans = document
                    .parsed()
                    .snapshot()
                    .src_offset(source_start)
                    .ok()
                    .and_then(|start| self.highlights.spans(plugins.highlight_generation, &start));
                let runs = if projection.is_some() {
                    // 围栏内文字只有提供者语义色，行内代码色不能覆盖独立配色。
                    let runs = build_runs(&text, base_offset, &[], &code_base);
                    match (spans, palette) {
                        (Some(spans), Some(palette)) => {
                            apply_syntax_colors(&runs, &text, &spans.visual, &palette)
                        }
                        _ => runs,
                    }
                } else {
                    Vec::new()
                };
                let styled = styled_text(text.clone(), runs);
                let prepared = PreparedLayout::new(styled.layout().clone());
                let mark_prepared = prepared.clone();
                let bounds_cell = text_bounds.clone();
                let gutter = visible_gutter(projection.is_some(), lines).map(|numbers| {
                    let width = gutter_width(&numbers);
                    let color = palette.map_or(
                        code_color("lineNumberColor", tokens::SECONDARY),
                        |palette| palette.line_number_color,
                    );
                    let background = palette.map_or(
                        code_color("lineNumberBackground", tokens::CODE_SURFACE),
                        |palette| palette.line_number_background,
                    );
                    let column = div()
                        .flex_none()
                        .w(px(width))
                        .font(code_text.font.clone())
                        .bg(rgb(background));
                    if code_text.wrap {
                        let starts = std::iter::once(0)
                            .chain(text.match_indices('\n').map(|(index, _)| index + 1))
                            .zip(lines.iter().map(CodeLine::number))
                            .collect::<Vec<_>>();
                        column.relative().self_stretch().child(wrapped_numbers(
                            starts,
                            prepared.clone(),
                            code_text.clone(),
                            color,
                        ))
                    } else {
                        column
                            .pr(px(GUTTER_GAP))
                            .text_align(TextAlign::Right)
                            .text_color(rgb(color))
                            .child(StyledText::new(SharedString::from(numbers)))
                    }
                });
                let scroller = wrapping_text(
                    "code-text-scroll",
                    styled.into_any_element(),
                    code_text.wrap,
                    mark_prepared,
                    bounds_cell,
                );
                if let Some(projection) = projection.clone() {
                    geometry = Some((projection, prepared));
                }
                hit = token
                    .zip(projection.clone())
                    .and_then(|(token, projection)| {
                        HitTarget::new(document, token, projection).ok()
                    });
                let group =
                    SharedString::from(format!("code-controls-{}-{source_start}", self.generation));
                div()
                    .relative()
                    .group(group.clone())
                    .w_full()
                    .bg(rgb(palette.map_or(
                        code_color("background", tokens::CODE_SURFACE),
                        |palette| palette.background,
                    )))
                    .border_1()
                    .border_color(rgb(palette
                        .map_or(code_color("border", tokens::BORDER), |palette| {
                            palette.border
                        })))
                    .rounded(px(self.theme.content_number(&["codeBlock", "radius"], 6.0)))
                    .px(px(self
                        .theme
                        .content_number(&["codeBlock", "paddingX"], CODE_PADDING_X)))
                    .py(px(self
                        .theme
                        .content_number(&["codeBlock", "paddingY"], CODE_PADDING_Y)))
                    .font(code_text.font)
                    .text_size(px(code_text.size))
                    .line_height(px(code_text.height))
                    .when_some(language, |code, target| {
                        code.child(super::code_controls::language_button(
                            target,
                            group.clone(),
                            info,
                            copy.code_language.clone(),
                            copy.plain_code.clone(),
                            on_code.dispatch.clone(),
                        ))
                    })
                    .when_some(control_target, |code, target| {
                        code.child(super::code_controls::copy_button(
                            target,
                            group,
                            text,
                            &copy.copy_code,
                            on_code,
                        ))
                    })
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .w_full()
                            .when_some(gutter, |row, gutter| row.child(gutter))
                            .child(scroller),
                    )
                    .into_any_element()
            }
            Block::Table {
                rows, truncated, ..
            } => {
                // 超过结构上限或投影失败的表格不逐行渲染：显示受限提示，
                // 完整源码保留在源码视图中。
                if *truncated || projection.is_none() {
                    if *truncated && rows.is_empty() {
                        self.record_layout_notice(row, &failure, layout_error, true);
                    }
                    bounded_notice(&self.theme, failure.clone())
                } else {
                    let last_row = rows.len().saturating_sub(1);
                    let source = document
                        .parsed()
                        .snapshot()
                        .src_range(content.source.clone())
                        .ok();
                    let table_source = source.as_ref().and_then(|source| {
                        if !document.is_editable() || !document.is_parse_current() {
                            return None;
                        }
                        aline_markdown::table_source(
                            document.parsed(),
                            source,
                            document.text_budget(),
                        )
                        .ok()
                    });
                    // 悬停插入按钮用负偏移压住表格边界，容器不能再裁剪
                    // 溢出；分组名带上代次，重建后悬停状态不串台。
                    let hover_group =
                        SharedString::from(format!("table-{}-{source_start}", self.generation));
                    let mut table = div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(self
                            .theme
                            .content(&["table", "border"], tokens::BORDER)))
                        .group(hover_group.clone());
                    for (index, table_row) in rows.iter().enumerate() {
                        let last_cell = table_row.cells.len().saturating_sub(1);
                        let mut line = div().flex().w_full().relative();
                        for (cell_index, cell) in table_row.cells.iter().enumerate() {
                            if table_input.as_ref().is_some_and(|input| {
                                input.row == index && input.column == cell_index
                            }) && let Some(input) = table_input.take()
                            {
                                line = line.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px(px(self.theme.content_number(
                                            &["table", "cellPaddingX"],
                                            CELL_PADDING_X,
                                        )))
                                        .py(px(self.theme.content_number(
                                            &["table", "cellPaddingY"],
                                            CELL_PADDING_Y,
                                        )))
                                        .bg(rgb(self.theme.content(
                                            &["table", "headerBackground"],
                                            tokens::CODE_SURFACE,
                                        )))
                                        .child(input.element),
                                );
                                continue;
                            }
                            let insert_column = if plugins.table_enhancements && table_row.head {
                                table_source.as_ref().map(|table| {
                                    let target = aline_edit::TableTarget::new(
                                        table.source_range().clone(),
                                        0,
                                        cell_index,
                                    );
                                    let activate = on_table_insert.clone();
                                    table_insert_button(
                                        insert_button_colors(&self.theme),
                                        SharedString::from(format!(
                                            "table-insert-column-{}-{source_start}-{cell_index}",
                                            self.generation
                                        )),
                                        hover_group.clone(),
                                        Rc::new(move |window, cx| {
                                            activate(
                                                target.clone(),
                                                table_insert_operation(
                                                    TableInsertEdge::ColumnAfter,
                                                ),
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                    .absolute()
                                    .top(px(-9.0))
                                    .right(px(-9.0))
                                    .into_any_element()
                                })
                            } else {
                                None
                            };
                            line = line.child(self.table_cell(
                                document,
                                token,
                                cell,
                                table_row.head,
                                index > 0 && index % 2 == 0,
                                cell_index == last_cell,
                                index == last_row,
                                &failure,
                                on_hit.clone(),
                                table_source.as_ref().and_then(|table| {
                                    let source_cell =
                                        table.rows().get(index)?.cells().get(cell_index)?;
                                    Some((
                                        aline_edit::TableTarget::new(
                                            table.source_range().clone(),
                                            index,
                                            cell_index,
                                        ),
                                        source_cell.source_range(),
                                    ))
                                }),
                                insert_column,
                                (row, assets),
                            ));
                        }
                        if plugins.table_enhancements
                            && let Some(table_source) = table_source.as_ref()
                        {
                            let target = aline_edit::TableTarget::new(
                                table_source.source_range().clone(),
                                index,
                                0,
                            );
                            let activate = on_table_insert.clone();
                            line = line.child(
                                table_insert_button(
                                    insert_button_colors(&self.theme),
                                    SharedString::from(format!(
                                        "table-insert-row-{}-{source_start}-{index}",
                                        self.generation
                                    )),
                                    hover_group.clone(),
                                    Rc::new(move |window, cx| {
                                        activate(
                                            target.clone(),
                                            table_insert_operation(TableInsertEdge::RowAfter),
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .absolute()
                                .left(px(-18.0))
                                .bottom(px(-9.0)),
                            );
                        }
                        table = table.child(line);
                    }
                    table.into_any_element()
                }
            }
            Block::Toc { entries, truncated } => {
                if *truncated || projection.is_none() {
                    bounded_notice(&self.theme, failure.clone())
                } else {
                    let mut list = div().w_full().flex().flex_col();
                    let link = self
                        .theme
                        .content(&["inline", "link", "color"], tokens::ACCENT);
                    let link_soft = self.theme.link_focus();
                    if entries.is_empty() {
                        list = list.child(
                            div()
                                .text_color(rgb(self
                                    .theme
                                    .content(&["readOnlyBlock", "color"], tokens::SECONDARY)))
                                .child(copy.toc_empty.clone()),
                        );
                    }
                    for entry in entries.iter() {
                        let offset = entry.source.start;
                        let target = self.navigation_target(document, offset);
                        let target_click = target.clone();
                        let target_key = target;
                        let navigate_click = on_navigate.clone();
                        let navigate_key = on_navigate.clone();
                        let id = SharedString::from(format!("toc-{}-{offset}", self.generation));
                        list = list.child(
                            div()
                                .id(id)
                                .focusable()
                                .tab_stop(true)
                                .role(Role::Link)
                                .cursor_pointer()
                                .pl(px(TOC_INDENT * f32::from(entry.level.saturating_sub(1))))
                                .py(px(2.0))
                                .hover(move |style| style.text_color(rgb(link)))
                                .focus(move |style| style.bg(rgba(link_soft)))
                                .on_click(move |_, window, cx| {
                                    if let Some(target) = target_click.clone() {
                                        navigate_click(target, window, cx);
                                    }
                                })
                                .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                                    if event.keystroke.key == "enter"
                                        || event.keystroke.key == "space"
                                    {
                                        if let Some(target) = target_key.clone() {
                                            navigate_key(target, window, cx);
                                        }
                                        cx.stop_propagation();
                                    }
                                })
                                .child(SharedString::from(entry.title.clone())),
                        );
                    }
                    div()
                        .w_full()
                        .bg(rgb(self.theme.content(
                            &["readOnlyBlock", "background"],
                            tokens::CODE_SURFACE,
                        )))
                        .border_1()
                        .border_color(rgb(self
                            .theme
                            .content(&["readOnlyBlock", "border"], tokens::BORDER)))
                        .rounded_md()
                        .px(px(20.0))
                        .py(px(16.0))
                        .text_size(px(TOC_FONT_SIZE))
                        .line_height(px(TOC_LINE_HEIGHT))
                        .child(list)
                        .into_any_element()
                }
            }
            Block::Rule => div()
                .w_full()
                .child(
                    div()
                        .h(px(3.0))
                        .w_full()
                        .bg(rgb(self.theme.content(&["rule", "color"], tokens::BORDER))),
                )
                .into_any_element(),
            Block::FrontMatter => div()
                .w_full()
                .bg(rgb(self.theme.content(
                    &["readOnlyBlock", "background"],
                    tokens::CODE_SURFACE,
                )))
                .border_1()
                .border_color(rgb(self
                    .theme
                    .content(&["readOnlyBlock", "border"], tokens::BORDER)))
                .rounded_md()
                .px(px(16.0))
                .py(px(12.0))
                .text_size(px(13.0))
                .text_color(rgb(self
                    .theme
                    .content(&["readOnlyBlock", "color"], tokens::SECONDARY)))
                .child(copy.front_matter.clone())
                .into_any_element(),
        };
        let last_row = row + 1 == self.index.row_count(EditorMode::Visual);
        // 外层留白不参与引用背景和竖线绘制，引用与正文共用同一列边界。
        let left_padding = if quote {
            self.theme
                .content_number(&["spacing", "quotePadding"], QUOTE_PADDING)
        } else {
            0.
        } + LIST_INDENT * f32::from(list_depth);
        let content = div()
            .relative()
            .w_full()
            .max_w(px(metrics.text_width))
            .pl(px(left_padding))
            .min_h(px(line_height))
            .font(text_appearance.font)
            .text_align(text_appearance.alignment)
            .text_color(rgb(base_color))
            .text_size(px(font_size))
            .line_height(px(line_height))
            .whitespace_normal()
            .when(quote, |content| {
                content
                    .border_l_4()
                    .bg(rgb(alert.map_or_else(
                        || {
                            self.theme
                                .content(&["blockquote", "background"], tokens::SURFACE)
                        },
                        |kind| {
                            self.theme.content(
                                &["callout", alert_key(kind), "background"],
                                tokens::SURFACE,
                            )
                        },
                    )))
                    .border_color(rgb(alert.map_or_else(
                        || {
                            self.theme
                                .content(&["blockquote", "lineColor"], tokens::BORDER)
                        },
                        |kind| {
                            self.theme
                                .content(&["callout", alert_key(kind), "border"], alert_color(kind))
                        },
                    )))
            })
            .when_some(alert_badge, |content, kind| {
                content.child(
                    div()
                        .mb(px(8.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(self
                            .theme
                            .content(&["callout", alert_key(kind), "color"], alert_color(kind))))
                        .child(copy.alert(kind)),
                )
            })
            .child(block)
            .when_some(
                preview.as_ref().and_then(|_| assets.witness(row)),
                |content, witness| witness.observe(content),
            )
            .children(preview);
        let element_id =
            SharedString::from(format!("reader-row-{}-{source_start}", self.generation));
        // 关块后仅从已采用的阅读投影派生静态位置，不保留旧输入帧。
        let static_hint = geometry.as_ref().and_then(|(projection, prepared)| {
            if access != BodyAccess::Static
                || document.core().has_open_block()
                || !document.is_parse_current()
            {
                return None;
            }
            let source = document.core().current_selection();
            let snapshot = document.parsed().snapshot();
            let head = projection
                .drawn_at(&snapshot.src_offset(source.head()).ok()?, Affinity::After)
                .ok()?
                .value()
                .byte_offset();
            let anchor = projection
                .drawn_at(
                    &snapshot.src_offset(source.anchor()).ok()?,
                    Affinity::Before,
                )
                .ok()?
                .value()
                .byte_offset();
            let layout = prepared.clone();
            let color = self.theme.content(&["colors", "caret"], tokens::ACCENT);
            Some(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        if head == anchor {
                            layout.paint_caret(head, color, true, window);
                        } else {
                            layout.paint_range(head.min(anchor)..head.max(anchor), color, window);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
        });
        let content = content.children(static_hint);
        let click_prepared = geometry.as_ref().map(|(_, prepared)| prepared.clone());
        let outer = div()
            .w_full()
            .flex()
            .justify_center()
            .pt(px(if row == 0 { metrics.padding_top } else { top }))
            .pb(px(if last_row {
                metrics.padding_bottom
            } else {
                bottom
            }))
            .child(content);
        let geometry =
            geometry.map(|(projection, prepared)| RowGeometry::Reading(projection, prepared));
        let outer = self.measured_row(outer, row, token, geometry, text_bounds, document_id);
        let outer = outer.id(element_id);
        // 行级右键统一进入文字菜单；表格单元格与图片的右键处理器更靠内，
        // 由它们停止冒泡后不会到达这里。
        let outer = outer.on_mouse_down(MouseButton::Right, move |event, window, cx| {
            on_context(ContextTarget::Text, event.position, window, cx);
            cx.stop_propagation();
        });
        let footnote_soft = self.theme.link_focus();
        let outer = if let Some(target) =
            footnote_target.and_then(|target| self.navigation_target(document, target))
        {
            let navigate = on_navigate.clone();
            let target = target.clone();
            outer
                .focusable()
                .tab_stop(true)
                .role(Role::Link)
                .focus(move |style| style.bg(rgba(footnote_soft)))
                .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                        navigate(target.clone(), window, cx);
                        cx.stop_propagation();
                    }
                })
        } else {
            outer
        };
        let outer = if let (Some(target), Some(prepared)) = (hit, click_prepared) {
            let cache = self.heights.clone();
            let callback = on_hit.clone();
            outer.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                #[cfg(debug_assertions)]
                if let Ok(bounds) = prepared.bounds() {
                    eprintln!("m1-hit-layout point_x={} point_y={} bounds_x={} bounds_y={} bounds_w={} bounds_h={}", f32::from(event.position.x), f32::from(event.position.y), f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height));
                }
                let candidate = target
                    .ensure_layout(cache.borrow().token())
                    .and_then(|()| target.click(&prepared, event.position, window));
                callback(
                    &target,
                    candidate,
                    &prepared,
                    event.modifiers.platform,
                    window,
                    cx,
                );
            })
        } else {
            outer
        };
        if let Some(target) = fallback {
            let target = self.navigation_target(document, target);
            let navigate = on_navigate.clone();
            outer
                .on_click(move |_, window, cx| {
                    if let Some(target) = target.clone() {
                        navigate(target, window, cx);
                    }
                })
                .into_any_element()
        } else {
            outer.into_any_element()
        }
    }

    /// 表格单元格：独立绘制、独立命中；投影窗口只覆盖该单元格的绘制范围。
    #[allow(clippy::too_many_arguments)]
    fn table_cell(
        &self,
        document: &mut ReadonlyDocument,
        token: Option<LayoutToken>,
        cell: &TableCell,
        head: bool,
        shaded: bool,
        last_cell: bool,
        last_row: bool,
        failure: &SharedString,
        on_hit: Rc<HitCallback>,
        table_target: Option<(aline_edit::TableTarget, &SrcRange)>,
        insert_button: Option<AnyElement>,
        (row, assets): (usize, &AssetPreview),
    ) -> AnyElement {
        let projection = cell_projection(document.parsed(), cell);
        let text = table_cell_text(projection.as_ref(), &cell.drawn, failure);
        let text_appearance = self.theme.text(TextRole::Table);
        let base = RunBase {
            weight: if head {
                self.theme
                    .content_weight(&["table", "headerWeight"], FontWeight::SEMIBOLD)
            } else {
                text_appearance.font.weight
            },
            color: if head {
                self.theme
                    .content(&["table", "headerColor"], text_appearance.color)
            } else {
                text_appearance.color
            },
            family: text_appearance.font.family.clone(),
            fallbacks: text_appearance.font.fallbacks.clone(),
            code_surface: None,
            theme: self.theme.clone(),
        };
        let runs = build_runs(&text, cell.drawn.start, &cell.leaves, &base);
        let styled = styled_text(text, runs);
        let images = projection.as_ref().map_or_else(Vec::new, |projection| {
            inline_math_images(
                assets,
                row,
                &cell.leaves,
                document.parsed().projection(),
                projection,
                cell.drawn.start,
            )
        });
        let prepared = PreparedLayout::new(styled.layout().clone());
        let (prepared, alignment) =
            if images.is_empty() || table_align(cell.align) == TextAlign::Left {
                (prepared, None)
            } else {
                let prepared = prepared.with_inline_math_alignment();
                (prepared.clone(), Some(prepared))
            };
        let mark_prepared = prepared.clone();
        let click_prepared = prepared.clone();
        let text_element = inline_math::with_inline_math(styled, images, alignment);
        let cache = self.heights.clone();
        let hit = token.and_then(|token| {
            let projection = projection.or_else(|| {
                if !cell.drawn.is_empty() {
                    return None;
                }
                let (_, source) = table_target.as_ref()?;
                let snapshot = document.parsed().snapshot();
                let start = source.byte_range().start;
                Projection::identity(
                    snapshot.clone(),
                    snapshot.src_range(start..start).ok()?,
                    MappingBudget::new(0, 1),
                )
                .ok()
            })?;
            let hit = HitTarget::new(document, token, projection).ok()?;
            Some(match &table_target {
                Some((target, _)) => hit.for_table_cell(target.clone()),
                None => hit,
            })
        });
        let mut element = div()
            .flex_1()
            .min_w_0()
            .px(px(self
                .theme
                .content_number(&["table", "cellPaddingX"], CELL_PADDING_X)))
            .py(px(self
                .theme
                .content_number(&["table", "cellPaddingY"], CELL_PADDING_Y)))
            .text_align(table_align(cell.align))
            .text_size(px(text_appearance.size))
            .line_height(px(text_appearance.height))
            .border_color(rgb(self
                .theme
                .content(&["table", "border"], tokens::BORDER)))
            .when(!last_cell, |cell| cell.border_r_1())
            .when(!last_row, |cell| cell.border_b_1())
            .bg(rgb(if head {
                self.theme
                    .content(&["table", "headerBackground"], tokens::CODE_SURFACE)
            } else if shaded && self.theme.content_flag(&["table", "zebra"], true) {
                self.theme
                    .content(&["table", "alternateBackground"], tokens::CODE_SURFACE)
            } else {
                self.theme
                    .content(&["table", "cellBackground"], tokens::SURFACE)
            }))
            .child(text_element)
            .on_children_prepainted(move |children, window, _| {
                mark_prepared.mark_prepainted();
                if let Some(bounds) = children.first() {
                    mark_prepared.record_frame(*bounds, window);
                }
            });
        if let Some(target) = hit {
            if let Some((cell, _)) = table_target {
                let target = target.clone();
                let menu_callback = on_hit.clone();
                let prepared = click_prepared.clone();
                element = element.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    let target = target.clone().for_table_menu(cell.clone(), event.position);
                    menu_callback(
                        &target,
                        Err(HitError::InvalidPosition),
                        &prepared,
                        false,
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                });
            }
            element = element.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let candidate = target
                    .ensure_layout(cache.borrow().token())
                    .and_then(|()| target.click(&click_prepared, event.position, window));
                on_hit(
                    &target,
                    candidate,
                    &click_prepared,
                    event.modifiers.platform,
                    window,
                    cx,
                );
            });
        }
        element = element.when_some(insert_button, |cell, button| cell.relative().child(button));
        element.into_any_element()
    }

    /// 行级测量与延后锚点恢复；只有存在主文本布局的行参与字形级恢复。
    fn measured_row(
        &self,
        outer: Div,
        row: usize,
        token: Option<LayoutToken>,
        geometry: Option<RowGeometry>,
        text_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        document_id: DocumentId,
    ) -> Div {
        let cache = self.heights.clone();
        let measured = self.measured.clone();
        let restore_state = self.restores.clone();
        let restore_list = self.list.clone();
        let restore_alive = self.alive.clone();
        let restore_cache = self.heights.clone();
        let restore_list_row = list_row(self.folded_rows.as_ref(), row);
        let viewport_bounds = self.rail_bounds.clone();
        let probe_rows = self.probe_rows.clone();
        outer.on_children_prepainted(move |bounds, window, cx| {
            let Some(item_bounds) = bounds.first().copied() else {
                return;
            };
            let Some(token) = token else {
                return;
            };
            if let Some(probe_rows)=&probe_rows {
                let clipped=item_bounds.intersect(&window.content_mask().bounds);
                if clipped.size.width>px(0.) && clipped.size.height>px(0.) {
                    probe_rows.0.borrow_mut().push((row,clipped));
                }
            }
            cache
                .borrow_mut()
                .record(token, row, f32::from(item_bounds.size.height));
            if let (Some(geometry), Some(text_bounds)) =
                (geometry.as_ref(), text_bounds.get())
            {
                if !geometry.is_current(cx) {
                    return;
                }
                let mut rows = measured.borrow_mut();
                if let Some(old) = rows.iter().position(|measured| measured.row == row) {
                    rows.remove(old);
                }
                if rows.len() == HEIGHT_CACHE_CAPACITY {
                    rows.pop_front();
                }
                rows.push_back(MeasuredRow {
                    row,
                    token,
                    geometry: geometry.clone(),
                    bounds: text_bounds,
                });
            }
            let pending = restore_state
                .borrow()
                .pending()
                .filter(|pending| pending.row == row && pending.layout == token);
            let Some(pending) = pending else {
                return;
            };
            // 非文本行没有字形布局，按行首恢复；文本行仍优先字形级定位。
            let glyph = geometry
                .as_ref()
                .zip(text_bounds.get())
                .and_then(|(geometry, _)| {
                    geometry.projection()
                        .drawn_at(pending.anchor.source(), pending.anchor.affinity())
                        .ok()
                        .and_then(|local| {
                            geometry.prepared()
                                .position_for_index(local.value().byte_offset())
                                .ok()
                                .flatten()
                        })
                });
            // 有输入布局却无法证明锚点属于该投影时拒绝恢复，不回退到块首。
            if matches!(geometry.as_ref(), Some(RowGeometry::Input(_))) && glyph.is_none() {
                return;
            }
            let offset = restore_offset(
                glyph,
                item_bounds.top(),
                pending.anchor.viewport_delta(),
            );
            if f32::from(offset).is_finite()
                && restore_state.borrow_mut().schedule_for_row(
                    &pending.request,
                    &document_id,
                    token,
                    row,
                )
            {
                let restore_state = restore_state.clone();
                let restore_list = restore_list.clone();
                let restore_document = document_id.clone();
                let restore_alive = restore_alive.clone();
                let restore_cache = restore_cache.clone();
                let viewport_bounds = viewport_bounds.clone();
                let restore_geometry = geometry.clone();
                window.defer(cx, move |window, cx| {
                    if !restore_alive.get() || restore_cache.borrow().token() != Some(token)
                        || restore_geometry.as_ref().is_some_and(|geometry| !geometry.is_current(cx)) {
                        return;
                    }
                    if restore_state
                        .borrow_mut()
                        .take_for_row(&pending.request, &restore_document, token, row)
                        .is_some()
                    {
                        restore_list.scroll_to(ListOffset {
                            item_ix: restore_list_row,
                            offset_in_item: offset.max(px(0.0)),
                        });
                        #[cfg(debug_assertions)]
                        eprintln!("m1-anchor restored source={} row={} viewport_delta={} glyph_y={} viewport_y={}", pending.anchor.source().byte_offset(), row, pending.anchor.viewport_delta(), glyph.map_or(0.0, |glyph| f32::from(glyph.y)), viewport_bounds.get().map_or(0.0, |bounds| f32::from(bounds.top())));
                        #[cfg(not(debug_assertions))]
                        let _ = viewport_bounds;
                        window.refresh();
                    }
                });
            }
        })
    }

    pub(super) fn render(
        &self,
        mut render_row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> AnyElement {
        let bounds = self.rail_bounds.clone();
        let rail_list = self.list.clone();
        let hints = self.hints.clone();
        let click_list = self.list.clone();
        let click_bounds = self.rail_bounds.clone();
        let move_list = self.list.clone();
        let move_bounds = self.rail_bounds.clone();
        let folded_rows = self.folded_rows.clone();
        let height_hint = self.estimated_row_height();
        let rail_color = self.theme.chrome("surface", tokens::SCROLLBAR_RAIL);
        let thumb_color = self.theme.chrome("muted", tokens::SCROLLBAR_THUMB);
        div()
            .flex()
            .size_full()
            .min_h_0()
            .child(
                list(self.list.clone(), move |row, window, cx| {
                    render_row(content_row(folded_rows.as_ref(), row), window, cx)
                })
                .with_sizing_behavior(ListSizingBehavior::Auto)
                .flex_1()
                .h_full(),
            )
            .child(
                div()
                    .id("reader-scrollbar")
                    .w(px(SCROLLBAR_WIDTH))
                    .h_full()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |event, window, _| {
                        if scroll_from_rail(&click_list, click_bounds.get(), event.position) {
                            window.refresh();
                        }
                    })
                    .on_mouse_move(move |event, window, _| {
                        if event.pressed_button == Some(MouseButton::Left)
                            && scroll_from_rail(&move_list, move_bounds.get(), event.position)
                        {
                            window.refresh();
                        }
                    })
                    .child(
                        canvas(
                            move |rail, _, _| {
                                bounds.set(Some(rail));
                            },
                            move |rail, (), window, _| {
                                // 列表宽度变化时 gpui list 会把所有行重建为无高度提示的
                                // 未测量行，而布局键可能不变（例如内容列已达宽度上限）。
                                // 这里按实际视口宽度补一次统一高度；绘制阶段排在同帧列表
                                // 之后，本轮滚动条与后续翻页直接使用恢复后的总高度。
                                hints.apply(&rail_list, height_hint);
                                window.paint_quad(fill(rail, rgb(rail_color)));
                                let height = f32::from(rail.size.height);
                                let maximum =
                                    f32::from(rail_list.max_offset_for_scrollbar().y).max(0.0);
                                if height <= 0.0 || maximum <= 0.0 {
                                    return;
                                }
                                let thumb_height = (height * height / (height + maximum))
                                    .clamp(20.0_f32.min(height), height);
                                let fraction =
                                    (-f32::from(rail_list.scroll_px_offset_for_scrollbar().y)
                                        / maximum)
                                        .clamp(0.0, 1.0);
                                let top = (height - thumb_height) * fraction;
                                let thumb = Bounds::new(
                                    point(rail.left() + px(4.0), rail.top() + px(top)),
                                    size(px(4.0), px(thumb_height)),
                                );
                                window.paint_quad(
                                    fill(thumb, rgba((thumb_color << 8) | 0x68))
                                        .corner_radii(px(2.)),
                                );
                            },
                        )
                        .size_full(),
                    ),
            )
            .into_any_element()
    }
    pub(super) fn layout_token(&self) -> Option<LayoutToken> {
        self.heights.borrow().token()
    }
    pub(super) fn check_index(&self, parsed: &Parsed) -> Result<(), LayoutError> {
        self.index.check(parsed)
    }
    /// 返回本帧已渲染的虚拟项数量；验证探针用它记录虚拟化规模。
    pub(super) fn rendered_item_count(&self) -> usize {
        self.rendered.get()
    }
    /// 只记实际选中非空预算文案的分支，不由夹具体量或零位移猜测。
    fn record_layout_notice(
        &self,
        row: usize,
        message: &str,
        error: Option<LayoutError>,
        truncated_table: bool,
    ) {
        if row != 0 || self.index.row_count(EditorMode::Visual) != 1 || message.is_empty() {
            return;
        }
        let notice = match (truncated_table, error) {
            (false, Some(LayoutError::ItemBytes { needed, limit })) => {
                ("item-bytes", needed, limit)
            }
            (false, Some(LayoutError::ItemNodes { needed, limit })) => {
                ("item-nodes", needed, limit)
            }
            (true, Some(LayoutError::ItemBytes { needed, limit })) => {
                ("truncated-table-bytes", needed, limit)
            }
            _ => return,
        };
        self.layout_notice.set(Some(notice));
    }

    pub(super) fn begin_probe_rows(&mut self) {
        self.probe_rows = Some(ProbeRows::default());
    }

    pub(super) fn probe_visible_row(&self) -> Option<String> {
        let viewport = self.list.viewport_bounds();
        self.probe_rows
            .as_ref()?
            .0
            .borrow()
            .iter()
            .find_map(|(row, bounds)| {
                let intersection = bounds.intersect(&viewport);
                let w = f32::from(intersection.size.width);
                let h = f32::from(intersection.size.height);
                (w > 0. && h > 0.).then(|| format!("{row}:{w}:{h}"))
            })
    }

    /// 输入行是当前工作快照的恒等投影，不能拿上次解析的只读行证明草稿可见。
    pub(super) fn probe_edited_glyphs(
        &self,
        document: &ReadonlyDocument,
        start: usize,
        len: usize,
    ) -> Option<String> {
        let end = start.checked_add(len)?;
        let selection = document.core().current_selection();
        if len == 0 || len > 64 || selection.anchor() != end || selection.head() != end {
            return None;
        }
        let token = self.layout_token()?;
        let viewport = self.list.viewport_bounds();
        let painted = self.probe_rows.as_ref()?.0.borrow();
        self.measured.borrow().iter().rev().find_map(|row| {
            let RowGeometry::Input(input) = &row.geometry else {
                return None;
            };
            if !painted.iter().any(|(index, _)| *index == row.row)
                || row.token != token
                || !input.matches_current_input(document)
                || !row.bounds.intersects(&viewport)
            {
                return None;
            }
            let projection = &input.projection;
            let source = projection.source_range().byte_range();
            if start < source.start || end > source.end {
                return None;
            }
            let a = start - source.start;
            let b = end - source.start;
            for (local, global) in [(a, start), (b, end)] {
                let offset = projection.drawn_offset(local).ok()?;
                if projection
                    .source_at(&offset, Affinity::After)
                    .ok()?
                    .value()
                    .byte_offset()
                    != global
                {
                    return None;
                }
            }
            let text = projection.drawn_text().get(a..b)?;
            let first = input.prepared.position_for_index(a).ok()??;
            let caret = input.prepared.position_for_index(b).ok()??;
            if !viewport.contains(&first) || !viewport.contains(&caret) {
                return None;
            }
            let hex = text
                .as_bytes()
                .iter()
                .map(|n| format!("{n:02x}"))
                .collect::<String>();
            Some(format!(
                "{start}:{end}:{hex}:{}:{}:{}:{}",
                f32::from(first.x),
                f32::from(first.y),
                f32::from(caret.x),
                f32::from(caret.y)
            ))
        })
    }

    /// 用预绘制后与活动版本匹配的正文/源码投影回读命中字形；不凭滚动指令猜测。
    pub(super) fn probe_find_glyphs(&self, document: &ReadonlyDocument) -> Option<String> {
        let selection = document.core().current_selection();
        let (start, end) = (selection.anchor(), selection.head());
        let snapshot = document.parsed().snapshot();
        let left = snapshot.src_offset(start).ok()?;
        let right = snapshot.src_offset(end.checked_sub(1)?).ok()?;
        let token = self.layout_token()?;
        let viewport = self.list.viewport_bounds();
        let painted = self.probe_rows.as_ref()?.0.borrow();
        self.measured.borrow().iter().rev().find_map(|row| {
            if !painted.iter().any(|(index, _)| *index == row.row)
                || row.token != token
                || !row.geometry.matches_viewport_anchor(document)
                || !row.bounds.intersects(&viewport)
            {
                return None;
            }
            let projection = row.geometry.projection();
            let a = projection
                .drawn_at(&left, Affinity::After)
                .ok()?
                .value()
                .byte_offset();
            let b = projection
                .drawn_at(&right, Affinity::After)
                .ok()?
                .value()
                .byte_offset();
            // 固定夹具的查找词为 ASCII。明确拒绝把字节中间当作 Unicode 字形。
            let text = projection.drawn_text().get(a..=b)?;
            if !text.is_ascii() || text.len() != end.checked_sub(start)? || text.len() > 64 {
                return None;
            }
            let first = row.geometry.prepared().position_for_index(a).ok()??;
            let last = row.geometry.prepared().position_for_index(b).ok()??;
            if !viewport.contains(&first) || !viewport.contains(&last) {
                return None;
            }
            let hex = text
                .as_bytes()
                .iter()
                .map(|n| format!("{n:02x}"))
                .collect::<String>();
            Some(format!(
                "{start}:{end}:{hex}:{}:{}:{}:{}",
                f32::from(first.x),
                f32::from(first.y),
                f32::from(last.x),
                f32::from(last.y)
            ))
        })
    }

    /// 仅操作探针在真实滚动提交回调取样；估算的滚动条长度不代表源码偏移。
    pub(super) fn probe_scroll_position(&self) -> String {
        let top = self.list.logical_scroll_top().item_ix;
        let viewport = self.list.viewport_bounds();
        let visible = self.list.bounds_for_item(top).map_or(0.0, |row| {
            let left = f32::from(row.left().max(viewport.left()));
            let right = f32::from(row.right().min(viewport.right()));
            if left >= right {
                return 0.0;
            }
            let y = row.top().max(viewport.top());
            f32::from(row.bottom().min(viewport.bottom()) - y).max(0.0)
        });
        let status = self.layout_notice.get().map_or_else(
            || "content".to_owned(),
            |(kind, needed, limit)| format!("{kind}-{needed}-{limit}"),
        );
        format!(
            "{top}:{}:{}:{}:{}:{}:{visible}:{status}",
            self.list.item_count(),
            -f32::from(self.list.scroll_px_offset_for_scrollbar().y),
            f32::from(self.list.max_offset_for_scrollbar().y),
            self.rendered_item_count(),
            self.rendered_input.get()
        )
    }
    pub(super) fn page(&self, direction: f32, viewport_height: Pixels) {
        self.cancel_restore();
        self.list.scroll_by(viewport_height * (direction * 0.8));
    }
    pub(super) fn start(&self) {
        self.cancel_restore();
        self.list.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.0),
        });
    }
    pub(super) fn end(&self) {
        self.cancel_restore();
        self.list.scroll_to_end();
    }
    #[cfg(debug_assertions)]
    pub(super) fn report(&self) {
        let heights = self.heights.borrow();
        let top = self.list.logical_scroll_top();
        let top_row = content_row(self.folded_rows.as_ref(), top.item_ix);
        eprintln!(
            "m1-layout mode={:?} rows={} rendered={} height_cache={}/{} top_row={} top_height_cached={} measured_rows={}",
            self.mode,
            self.list.item_count(),
            self.rendered.get(),
            heights.len(),
            HEIGHT_CACHE_CAPACITY,
            top_row,
            heights.height(top_row).is_some(),
            self.measured.borrow().len()
        );
        eprintln!(
            "m1-scrollbar max_offset={} px_offset={} item_count={}",
            self.list.max_offset_for_scrollbar().y,
            self.list.scroll_px_offset_for_scrollbar().y,
            self.list.item_count()
        );
    }
}

/// 阅读索引中的从属行共用输入区的列表位置。
fn list_row(fold: Option<&Range<usize>>, content_row: usize) -> usize {
    match fold {
        Some(rows) if rows.contains(&content_row) => rows.start,
        Some(rows) if content_row >= rows.end => content_row - (rows.len() - 1),
        _ => content_row,
    }
}

/// 列表位置恢复为真正渲染的阅读行索引；合并位置对应容器首行。
fn content_row(fold: Option<&Range<usize>>, list_row: usize) -> usize {
    match fold {
        Some(rows) if list_row > rows.start => list_row + (rows.len() - 1),
        _ => list_row,
    }
}

fn inline_math_key(projection: &Projection, row: usize, leaf: &Leaf) -> Option<PreviewKey> {
    if leaf.kind != LeafKind::InlineMath {
        return None;
    }
    let range = projection.drawn_range(leaf.drawn.clone()).ok()?;
    Some(PreviewKey::inline(row, InlineMathId::new(&range)))
}

fn inline_math_images(
    assets: &AssetPreview,
    row: usize,
    leaves: &[Leaf],
    document: &Projection,
    local: &Projection,
    base_drawn_off: usize,
) -> Vec<inline_math::InlineMathImage> {
    leaves
        .iter()
        .filter_map(|leaf| {
            let key = inline_math_key(document, row, leaf)?;
            let asset = assets.inline_image(key)?;
            let start = leaf.drawn.start.checked_sub(base_drawn_off)?;
            let end = leaf.drawn.end.checked_sub(base_drawn_off)?;
            let range = local.drawn_range(start..end).ok()?;
            Some(inline_math::InlineMathImage {
                range,
                image: Arc::clone(&asset.image),
                dimensions: asset.size,
                background: asset.background,
            })
        })
        .collect()
}

/// 表格单元格投影：只覆盖该单元格的绘制范围，映射仍回到同一源码快照。
fn cell_projection(parsed: &Parsed, cell: &TableCell) -> Option<Projection> {
    if cell.drawn.is_empty() {
        return None;
    }
    let budget = MappingBudget::new(MAX_ITEM_BYTES, MAX_ITEM_BYTES.saturating_add(1));
    let drawn = parsed.projection().drawn_range(cell.drawn.clone()).ok()?;
    parsed.projection().window(&drawn, budget).ok()
}

/// 单元格文字：空单元格保持空白，有绘制范围却取窗口失败时显示预算反馈。
fn table_cell_text(
    projection: Option<&Projection>,
    drawn: &std::ops::Range<usize>,
    failure: &SharedString,
) -> SharedString {
    match projection {
        Some(projection) => SharedString::from(projection.drawn_text().to_owned()),
        None if drawn.is_empty() => SharedString::default(),
        None => failure.clone(),
    }
}

fn footnote_label(label: ContentLabel, copy: &ContentCopy, color: u32) -> AnyElement {
    let text = match label {
        ContentLabel::Footnote => copy.footnote.clone(),
    };
    div()
        .flex_none()
        .pr(px(8.0))
        .text_color(rgb(color))
        .child(text)
        .into_any_element()
}

/// 正文图片元素；按列宽等比缩放，替代文字仍由同一行文本绘制。
/// 正文图片的元素 id：按行首源偏移与行内序号稳定生成。
///
/// GPUI 只对带元素 id 的多帧图片调用 `request_animation_frame`；id 跨帧
/// 不变才能保留帧序号，行内多张图片之间不同才不会互相覆盖动画状态。
fn body_image_element_id(source_start: usize, index: usize) -> gpui::ElementId {
    gpui::ElementId::Name(SharedString::from(format!(
        "body-image-{source_start}-{index}"
    )))
}

fn body_image_element(
    image: &super::body_image_cache::RenderableImage,
    max_width: f32,
    element_id: gpui::ElementId,
    destination: SharedString,
    on_context: Rc<ContextCallback>,
    witness: Option<super::resource_evidence::Witness>,
) -> AnyElement {
    use super::body_image_cache::fitted_size;

    let (width, height) = fitted_size(image.dimensions(), max_width);
    let source = image.source();
    div()
        .w_full()
        .flex()
        .justify_center()
        .pb(px(8.0))
        .when_some(witness, |parent, witness| witness.observe(parent))
        .child(
            img(source)
                .id(element_id)
                .w(px(width))
                .h(px(height))
                .object_fit(ObjectFit::Contain)
                .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    on_context(
                        ContextTarget::Image(destination.clone()),
                        event.position,
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                }),
        )
        .into_any_element()
}

fn marker_chip(marker: ListMarker, color: u32) -> AnyElement {
    div()
        .flex_none()
        .w(px(MARKER_WIDTH))
        .pr(px(8.0))
        .text_align(TextAlign::Right)
        .text_color(rgb(color))
        .child(SharedString::from(marker_text(marker)))
        .into_any_element()
}

fn scroll_from_rail(
    list: &ListState,
    bounds: Option<Bounds<Pixels>>,
    point: Point<Pixels>,
) -> bool {
    let Some(bounds) = bounds else {
        return false;
    };
    let height = f32::from(bounds.size.height);
    if height <= 0.0 {
        return false;
    }
    let fraction = (f32::from(point.y - bounds.top()) / height).clamp(0.0, 1.0);
    let maximum = list.max_offset_for_scrollbar().y;
    list.set_offset_from_scrollbar(gpui::point(px(0.0), -maximum * fraction));
    true
}

impl Drop for ReaderSurface {
    fn drop(&mut self) {
        self.alive.set(false);
        self.restores.borrow_mut().cancel_current();
        self.measured.borrow_mut().clear();
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use aline_markdown::AlertKind;
    use aline_plugin::{CodeSpan, SyntaxCategory};
    use gpui::{FontWeight, SharedString};

    use super::super::readonly_content::InlineStyle;
    use super::*;

    #[test]
    fn retired_reader_drops_window_state_before_worker_releases_immutable_data()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::super::editable_input::tests::session;
        use aline_buffer::HistoryBudget;
        let mut loaded = session(
            "# 标题\r\n正文",
            HistoryBudget::new(8, 4096),
            EditorMode::Source,
        )?;
        let document = loaded.document_mut().ok_or("没有文档")?;
        let reader = ReaderSurface::new(document, 1, None, None)?;
        let alive = reader.alive.clone();
        let previous = document.retained_parse();
        let index = reader.into_retired_index();
        assert!(!alive.get());
        let weak_index = Arc::downgrade(&index);
        let weak_parsed = Arc::downgrade(&previous);
        drop(loaded);
        assert_eq!(weak_parsed.strong_count(), 1);
        assert_eq!(weak_index.strong_count(), 1);
        std::thread::spawn(move || drop((index, previous)))
            .join()
            .map_err(|_| "回收失败")?;
        assert!(weak_index.upgrade().is_none() && weak_parsed.upgrade().is_none());
        Ok(())
    }

    #[test]
    fn asset_source_preserves_formula_body_and_mermaid_code()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::super::asset_preview::PreviewContext;
        use super::super::editable_input::tests::session;
        use crate::render_worker::{AssetRenderer, BuiltinDiagramTheme};
        use aline_app_core::AppearanceMode;
        use aline_buffer::HistoryBudget;

        let source = "$x$\n\n$$\\frac{x}{y}$$\n\n```mermaid\nflowchart TD\n  A --> B\n```\n";
        let mut loaded = session(source, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = loaded.document_mut().ok_or("没有文档")?;
        let reader = ReaderSurface::new(document, 1, None, None)?;
        let context =
            PreviewContext::current(document, 1, 1, AppearanceMode::Dark).ok_or("预览上下文")?;
        let actual = (0..reader.index.row_count(EditorMode::Visual))
            .filter_map(|row| reader.asset_source(document, row, &context, 1024))
            .collect::<Vec<_>>();
        assert_eq!(
            actual,
            vec![
                (AssetRenderer::Formula, Some(r"\frac{x}{y}".to_owned())),
                (
                    AssetRenderer::Mermaid(BuiltinDiagramTheme::Dark),
                    Some("flowchart TD\n  A --> B".into())
                ),
            ]
        );
        let rejected = (0..reader.index.row_count(EditorMode::Visual))
            .filter_map(|row| reader.asset_source(document, row, &context, 1))
            .collect::<Vec<_>>();
        assert_eq!(rejected.len(), 2);
        assert!(rejected.iter().all(|(_, source)| source.is_none()));
        Ok(())
    }

    #[test]
    fn highlight_request_takes_the_top_row_from_the_render_pass()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::super::editable_input::tests::session;
        use aline_buffer::HistoryBudget;

        let source = "前言\n\n```rust\nfn main() {}\n```\n";
        let mut loaded = session(source, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = loaded.document_mut().ok_or("没有文档")?;
        let reader = ReaderSurface::new(document, 1, None, None)?;
        let count = reader.index.row_count(EditorMode::Visual);
        let block_row = |wanted: fn(&Block) -> bool| {
            (0..count).find(|row| {
                reader
                    .index
                    .content_row(*row)
                    .as_ref()
                    .is_some_and(|content| wanted(&content.block))
            })
        };
        let code_row =
            block_row(|block| matches!(block, Block::Code { .. })).ok_or("找不到代码行")?;
        let text_row =
            block_row(|block| matches!(block, Block::Text { .. })).ok_or("找不到文字行")?;

        // 顶部行由渲染前算好并显式传入；实现不得在行渲染期间再读列表滚动状态
        // （gpui 已持有 ListState 内部 RefCell 的可变借用，读取会 panic）。
        assert!(reader.request_highlight(document, code_row, 0, 1).is_some());
        assert!(
            reader
                .request_highlight(document, text_row, text_row, 1)
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn dense_paragraphs_and_tables_exceed_the_same_inline_preview_budget()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::super::asset_preview::INLINE_PER_ROW;
        use super::super::editable_input::tests::session;
        use aline_buffer::HistoryBudget;

        for markdown in [
            "$x$ $x$ $x$ $x$ $x$ $x$ $x$ $x$ $x$",
            "| 公式 |\n| --- |\n| $x$ $x$ $x$ $x$ $x$ $x$ $x$ $x$ $x$ |",
        ] {
            let mut loaded = session(markdown, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
            let document = loaded.document_mut().ok_or("没有文档")?;
            let reader = ReaderSurface::new(document, 1, None, None)?;
            assert!((0..reader.index.row_count(EditorMode::Visual)).any(|row| {
                reader
                    .inline_formulas(document, row)
                    .nth(INLINE_PER_ROW)
                    .is_some()
            }));
        }
        Ok(())
    }

    #[test]
    fn inline_source_plan_keeps_distinct_math_targets_and_ignores_literal_code()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::super::editable_input::tests::session;
        use aline_buffer::HistoryBudget;

        let source = "前 $x$ **$\\frac{1}{2}$** 后 `$code$`\n\n| 值 |\n| --- |\n| $z$ |\n";
        let mut loaded = session(source, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = loaded.document_mut().ok_or("没有文档")?;
        let reader = ReaderSurface::new(document, 1, None, None)?;
        let formulas: Vec<_> = (0..reader.index.row_count(EditorMode::Visual))
            .flat_map(|row| reader.inline_formulas(document, row))
            .collect();
        assert_eq!(
            formulas.iter().map(|(_, body)| *body).collect::<Vec<_>>(),
            [Some("x"), Some(r"\frac{1}{2}"), Some("z")]
        );
        for (offset, (key, _)) in formulas.iter().enumerate() {
            assert!(formulas[offset + 1..].iter().all(|(other, _)| key != other));
        }
        let snapshot = document.parsed().snapshot();
        let full = snapshot.src_range(0..source.len())?;
        assert_eq!(
            snapshot.slice(&full, aline_buffer::TextBudget::new(4096))?,
            source
        );
        Ok(())
    }

    #[test]
    fn m6_large_visual_items_keep_their_native_limit_and_source_rows()
    -> Result<(), Box<dyn std::error::Error>> {
        use aline_buffer::{TextBudget, TextSnapshot};
        use aline_markdown::{ParseBudget, ParseConfig};

        let examples = [
            ("paragraph", "single paragraph word ".repeat(6400)),
            ("line", "0123456789abcdef".repeat(8192)),
            (
                "table",
                format!(
                    "| left | right |\n| --- | --- |\n{}",
                    "| repeated cell value | another repeated value |\n".repeat(2800)
                ),
            ),
            (
                "entities",
                "&amp;&lt;&gt;&quot;&#39; &#x1F642; ".repeat(4000),
            ),
        ];
        for (name, mut text) in examples {
            text.truncate(128 * 1024);
            let budget = TextBudget::new(text.len());
            let snapshot = TextSnapshot::new(text, budget)?;
            let parsed = aline_markdown::parse(&snapshot, ParseConfig::m0(), ParseBudget::m0())?;
            let index = ReaderIndex::from_parsed(&parsed, MAX_ROWS, budget)?;
            let visual = index.projection(&parsed, EditorMode::Visual, 0, MAX_ITEM_BYTES);
            let expected = match name {
                "table" => {
                    assert!(matches!(&index.content_row(0).ok_or("table row")?.block,
                        Block::Table { rows, truncated: true, .. } if rows.is_empty()));
                    LayoutError::ItemBytes {
                        needed: 115_007,
                        limit: 65_536,
                    }
                }
                "entities" => LayoutError::ItemNodes {
                    needed: 29_958,
                    limit: 4_096,
                },
                _ => LayoutError::ItemBytes {
                    needed: 131_072,
                    limit: 65_536,
                },
            };
            assert_eq!(index.row_count(EditorMode::Visual), 1);
            assert_eq!(visual.err(), Some(expected));
            let source_rows = index.row_count(EditorMode::Source);
            assert_eq!(source_rows, if name == "table" { 2677 } else { 32 });
            for row in [0, source_rows - 1] {
                let projection =
                    index.projection(&parsed, EditorMode::Source, row, MAX_ITEM_BYTES)?;
                assert!(!projection.drawn_text().is_empty());
            }
        }
        Ok(())
    }

    #[test]
    fn height_hint_preserves_complete_short_lists_but_not_missing_rows() {
        assert!(!HeightHints::needs_uniform_hint(0, |_| false));
        assert!(!HeightHints::needs_uniform_hint(1, |_| true));
        assert!(!HeightHints::needs_uniform_hint(4, |_| true));
        assert!(HeightHints::needs_uniform_hint(4, |_| false));
        for missing in 0..4 {
            assert!(HeightHints::needs_uniform_hint(4, |row| row != missing));
        }
        // 已完整测量后再插入一条新行，不可复用旧的判断。
        assert!(HeightHints::needs_uniform_hint(5, |row| row < 4));
        assert!(!HeightHints::needs_uniform_hint(5, |_| true));
    }

    #[test]
    fn height_hint_does_not_scan_long_lists_or_continue_after_first_unknown() {
        let mut visits = 0;
        let mut measured = |_| {
            visits += 1;
            false
        };
        assert!(HeightHints::needs_uniform_hint(
            super::HEIGHT_CACHE_CAPACITY + 1,
            &mut measured
        ));
        assert!(HeightHints::needs_uniform_hint(
            super::HEIGHT_CACHE_CAPACITY,
            &mut measured
        ));
        assert_eq!(visits, 1);
    }

    #[test]
    fn height_hint_is_shared_by_paint_and_deferred_update_until_width_or_rows_change() {
        let hints = HeightHints::default();
        let deferred = hints.clone();
        // 首次 prepaint 前没有真实宽度，不能提前消耗提示。
        assert!(!deferred.claim(px(0.0)));
        assert!(hints.claim(px(800.0)));
        assert!(!deferred.claim(px(800.0)));
        // 列表压到零宽后恢复到同一宽度也需要重新补提示。
        assert!(!hints.claim(px(0.0)));
        assert!(deferred.claim(px(800.0)));
        // 主窗尺寸未变，侧栏也能改变列表宽度。
        assert!(deferred.claim(px(740.0)));
        assert!(!hints.claim(px(740.0)));
        hints.invalidate();
        assert!(deferred.claim(px(740.0)));
        assert!(!hints.claim(px(740.0)));
    }

    #[test]
    fn opening_a_loose_quoted_list_replaces_its_rows_and_leaves_neighbors_visible()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::super::editable_input::tests::session;
        use aline_buffer::{HistoryBudget, SrcSelection};

        const SOURCE: &str = "> 1. 第一个\n>\n> 2. 第二个\n\n相邻正文";
        let mut state = session(SOURCE, HistoryBudget::new(8, 4096), EditorMode::Visual)?;
        let document = state.document_mut().ok_or("没有文档")?;
        let mut reader = ReaderSurface::new(document, 1, None, None)?;
        let initial_count = reader.list.item_count();
        assert!(reader.hints.claim(px(600.0)));
        let input = reader
            .prepare_container_input(document, None)
            .ok_or("没有引用列表输入区")?;
        assert_eq!(input.rows, 0..2);
        assert_eq!(reader.list.item_count(), initial_count - 1);
        assert!(reader.hints.claim(px(600.0)));
        assert_eq!(content_row(reader.folded_rows.as_ref(), 0), 0);
        assert_eq!(content_row(reader.folded_rows.as_ref(), 1), 2);
        assert_eq!(list_row(reader.folded_rows.as_ref(), 1), 0);
        assert_eq!(list_row(reader.folded_rows.as_ref(), 2), 1);

        let identity = document.input_identity()?;
        let current = document.current_snapshot()?;
        let neighbor = current
            .text()
            .src_offset(SOURCE.find("相邻正文").ok_or("没有相邻正文")?)?;
        let selection = SrcSelection::new(neighbor.clone(), neighbor)?;
        assert!(document.open_visual_at(&identity, &selection)?);
        assert!(reader.prepare_container_input(document, None).is_none());
        assert_eq!(reader.list.item_count(), initial_count);
        assert!(reader.hints.claim(px(600.0)));
        assert_eq!(content_row(reader.folded_rows.as_ref(), 1), 1);
        assert_eq!(document.core().buffer_text()?, SOURCE);
        assert_eq!(document.core().history_node_count(), 0);
        Ok(())
    }

    #[test]
    fn body_image_element_ids_are_stable_and_unique_per_image() {
        // GPUI 只给带元素 id 的多帧图片请求动画帧；id 每帧必须相同（否则
        // 动画状态每帧重建、永远停在首帧），同一行多张图片之间必须不同。
        let first = body_image_element_id(120, 0);
        assert_eq!(
            first,
            body_image_element_id(120, 0),
            "同一图片跨帧的 id 必须稳定"
        );
        assert_ne!(
            first,
            body_image_element_id(120, 1),
            "同一行多张图片不得共用 id"
        );
        assert_ne!(
            first,
            body_image_element_id(240, 0),
            "不同行的图片不得共用 id"
        );
    }

    #[test]
    fn background_refresh_keeps_latest_viewport_and_explicit_navigation_reveals_caret()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::super::editable_input::tests::session;
        use aline_buffer::{HistoryBudget, SrcSelection};

        for mode in [EditorMode::Visual, EditorMode::Source] {
            let mut state = session(
                "aa\n\nbb\n\ncc\n\ndd\n\nee",
                HistoryBudget::new(8, 4096),
                mode,
            )?;
            let doc = state.document_mut().ok_or("文档")?;
            let old = ReaderSurface::new(doc, 1, None, None)?;
            let previous = doc.retained_parse();
            let at = previous.snapshot().src_offset(12)?;
            let selection = SrcSelection::new(at.clone(), at)?;
            let identity = doc.input_identity()?;
            if mode == EditorMode::Visual {
                assert!(doc.open_visual_at(&identity, &selection)?);
            } else {
                doc.navigate(&identity, &selection)?;
            }
            let identity = doc.input_identity()?;
            doc.edit_core()?.type_selection(&identity, "中文", 1)?;
            doc.edit_core()?.commit_open_block(2)?;
            let job = state.begin_parse_refresh()?;
            // 模拟在途滚动，视口首行只露出下半行。不能把第 6 行的编辑目标置顶。
            old.list.scroll_to(ListOffset {
                item_ix: 2,
                offset_in_item: px(11.5),
            });
            assert!(matches!(
                state.accept_parse_refresh(job.run()),
                crate::ParseRefreshDisposition::Applied
            ));
            let doc = state.document().ok_or("刷新后文档")?;
            let reader = ReaderSurface::new(doc, 2, None, None)?;
            let head = doc.core().current_selection().head();
            let depth = doc.core().history_node_count();
            let committed_head = doc.parsed().snapshot().src_offset(head)?;
            for top in [2, 6, 8] {
                old.list.scroll_to(ListOffset {
                    item_ix: top,
                    offset_in_item: px(11.5),
                });
                reader.position_after_refresh(doc, Some(&old), &previous, Some(&committed_head))?;
                let actual = reader.list.logical_scroll_top();
                assert_eq!(
                    (actual.item_ix, actual.offset_in_item),
                    (top, px(11.5)),
                    "{mode:?}"
                );
            }
            reader.position_after_refresh(doc, Some(&old), &previous, None)?;
            let actual = reader.list.logical_scroll_top();
            assert_eq!((actual.item_ix, actual.offset_in_item), (6, px(0.)));
            reader.position_after_refresh(doc, Some(&old), doc.parsed(), Some(&committed_head))?;
            assert_eq!(
                reader.list.logical_scroll_top().item_ix,
                6,
                "旧阅读面必须与被替换解析匹配"
            );
            assert_eq!(doc.core().current_selection().head(), head);
            assert_eq!(doc.core().history_node_count(), depth);
        }
        Ok(())
    }

    #[test]
    fn background_refresh_keeps_scrolled_suffix_after_clicking_a_later_block()
    -> Result<(), Box<dyn std::error::Error>> {
        use super::super::editable_input::tests::session;
        use aline_buffer::{HistoryBudget, SrcSelection};
        let mut state = session(
            "aa\n\nbb\n\ncc\n\ndd",
            HistoryBudget::new(8, 4096),
            EditorMode::Visual,
        )?;
        let doc = state.document_mut().ok_or("文档")?;
        let previous = doc.retained_parse();
        let old = ReaderSurface::new(doc, 1, None, None)?;
        doc.edit_core()?.type_text(0, "x", 1)?;
        doc.edit_core()?.commit_open_block(2)?;
        let job = state.begin_parse_refresh()?;
        old.list.scroll_to(ListOffset {
            item_ix: 2,
            offset_in_item: px(6.),
        });
        assert!(matches!(
            state.accept_parse_refresh(job.run()),
            crate::ParseRefreshDisposition::Applied
        ));
        let doc = state.document_mut().ok_or("文档")?;
        let at = doc.parsed().snapshot().src_offset(13)?;
        let identity = doc.input_identity()?;
        assert!(doc.open_visual_at(&identity, &SrcSelection::new(at.clone(), at)?)?);
        let reader = ReaderSurface::new(doc, 2, None, None)?;
        let edit = doc.parsed().snapshot().src_offset(1)?;
        reader.position_after_refresh(doc, Some(&old), &previous, Some(&edit))?;
        let top = reader.list.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (2, px(6.)));
        assert_eq!(doc.core().current_selection().head(), 13);
        Ok(())
    }

    #[test]
    fn mode_roundtrip_anchor_keeps_the_nonfirst_source_line()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::{
            DocLimits, ReadonlyFileAccess, ReadonlyFileInput, ReadonlyOpenLimits, ReadonlySession,
        };
        use aline_buffer::{HistoryBudget, LineIndexBudget, SrcSelection, TextBudget};
        use aline_markdown::{ParseBudget, ParseConfig};
        use aline_source::StorageBudget;
        use std::{io::Cursor, path::Path};

        struct File(Vec<u8>);
        impl ReadonlyFileAccess for File {
            type Reader = Cursor<Vec<u8>>;
            fn open(&self, _: &Path) -> std::io::Result<ReadonlyFileInput<Self::Reader>> {
                Ok(ReadonlyFileInput::new(
                    Cursor::new(self.0.clone()),
                    self.0.len() as u64,
                    true,
                ))
            }
        }
        let text = (1..=40)
            .map(|line| format!("line{line:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut session = ReadonlySession::new(
            ReadonlyOpenLimits::new(
                StorageBudget::new(4096),
                DocLimits::new(
                    TextBudget::new(4096),
                    LineIndexBudget::new(128),
                    HistoryBudget::new(8, 4096),
                ),
                ParseConfig::m0(),
                ParseBudget::m0(),
            )
            .with_editing(),
        );
        let request = session.request_open()?;
        let job = session
            .accept_selection(&request, Some(vec!["fixture.md".into()]))?
            .ok_or("没有打开任务")?;
        session.accept_open(job.read_with(&File(text.as_bytes().to_vec())));
        let document = session.document_mut().ok_or("没有文档")?;
        document.switch_mode(EditorMode::Source)?;
        let identity = document.input_identity()?;
        let current = document.current_snapshot()?;
        let selection = SrcSelection::new(
            current.text().src_offset(206)?,
            current.text().src_offset(206)?,
        )?;
        document.edit_core()?.select(&identity, &selection)?;
        let mut reader = ReaderSurface::new(document, 1, None, None)?;
        let environment = LayoutEnvironment::new(600.0, 2.0, 0, true, 16.0, 25.0)?;
        reader.heights.borrow_mut().prepare(LayoutKey::new(
            document,
            EditorMode::Source,
            environment,
        ))?;

        document.switch_mode(EditorMode::Visual)?;
        let identity = document.input_identity()?;
        let current = document.current_snapshot()?;
        assert!(document.open_visual_at(&identity, current.selection())?);
        let visual = reader.reset_anchor(document)?.ok_or("没有可视化恢复锚点")?;
        assert_eq!(visual.source().byte_offset(), 206);
        assert_eq!(
            reader
                .index
                .row_for_anchor(document.parsed(), EditorMode::Visual, &visual)?,
            0
        );
        reader.mode = EditorMode::Visual;
        reader.heights.borrow_mut().prepare(LayoutKey::new(
            document,
            EditorMode::Visual,
            environment,
        ))?;

        document.switch_mode(EditorMode::Source)?;
        let source = reader.reset_anchor(document)?.ok_or("没有源码恢复锚点")?;
        assert_eq!(source.source().byte_offset(), 206);
        assert_eq!(
            reader
                .index
                .row_for_anchor(document.parsed(), EditorMode::Source, &source)?,
            29
        );
        assert_eq!(
            document.core().current_selection(),
            aline_buffer::SelectionSpec::new(206, 206)
        );
        assert_eq!(document.core().buffer_text()?, text);
        assert_eq!(document.core().history_node_count(), 0);
        Ok(())
    }

    fn leaf(drawn: Range<usize>, style: InlineStyle, kind: LeafKind) -> Leaf {
        Leaf {
            drawn,
            style,
            kind,
            destination: None,
        }
    }

    fn base() -> RunBase {
        RunBase {
            weight: FontWeight::NORMAL,
            color: tokens::TEXT,
            family: SharedString::from("TestFamily"),
            fallbacks: None,
            code_surface: None,
            theme: NativeTheme::default(),
        }
    }

    fn row(
        block: Block,
        heading: Option<u8>,
        quote: u16,
        list: u16,
        drawn: Option<Range<usize>>,
    ) -> ContentRow {
        ContentRow {
            source: 0..0,
            drawn,
            block,
            heading,
            quote_depth: quote,
            list_depth: list,
            marker: None,
            alert: None,
            alert_badge: false,
            gray: None,
            label: None,
            nodes: 1,
            columns: 0,
        }
    }

    #[test]
    fn runs_cover_every_byte_and_apply_leaf_styles() {
        let text = "ab code";
        let leaves = [
            leaf(
                0..2,
                InlineStyle {
                    bold: true,
                    ..InlineStyle::default()
                },
                LeafKind::Text,
            ),
            leaf(
                3..7,
                InlineStyle {
                    code: true,
                    ..InlineStyle::default()
                },
                LeafKind::Code,
            ),
        ];
        let runs = build_runs(text, 0, &leaves, &base());
        assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), text.len());
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].font.weight, FontWeight::BOLD);
        assert_eq!(runs[1].font.weight, FontWeight::NORMAL);
        assert_eq!(runs[2].font.family, SharedString::from(CODE_FONT));
        assert!(runs[2].background_color.is_some());
        assert_eq!(runs[2].color, rgb(tokens::TEXT).into());
    }

    #[test]
    fn table_insert_buttons_only_insert_after_the_hovered_edge() {
        assert_eq!(
            table_insert_operation(TableInsertEdge::RowAfter),
            aline_edit::TableOperation::InsertRow { after: true }
        );
        assert_eq!(
            table_insert_operation(TableInsertEdge::ColumnAfter),
            aline_edit::TableOperation::InsertColumn { after: true }
        );
    }

    #[test]
    fn table_cell_without_projection_keeps_empty_cells_empty_and_reports_budget_failure() {
        let failure = SharedString::from("layout budget");
        assert_eq!(table_cell_text(None, &(0..65_537), &failure), failure);
        assert_eq!(
            table_cell_text(None, &(5..5), &failure),
            SharedString::default()
        );
    }

    #[test]
    fn runs_always_cover_text_even_with_malformed_leaves() {
        let leaves = [
            leaf(4..99, InlineStyle::default(), LeafKind::Text),
            leaf(1..2, InlineStyle::default(), LeafKind::Text),
        ];
        let runs = build_runs("abc", 0, &leaves, &base());
        assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), 3);
        let empty = build_runs("", 0, &leaves, &base());
        assert!(empty.is_empty());
    }

    #[test]
    fn link_and_mark_use_accent_and_mark_surface() {
        let leaves = [leaf(
            0..4,
            InlineStyle {
                link: true,
                mark: true,
                ..InlineStyle::default()
            },
            LeafKind::Text,
        )];
        let runs = build_runs("link", 0, &leaves, &base());
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].color, rgb(tokens::ACCENT).into());
        assert_eq!(
            runs[0].background_color,
            Some(rgb(tokens::MARK_SURFACE).into())
        );
        assert!(runs[0].underline.is_some());
    }

    #[test]
    fn heading_metrics_follow_prototype_scale() {
        assert_eq!(heading_metrics(1), (32.0, 43.2));
        assert_eq!(heading_metrics(2), (24.0, 32.4));
        assert_eq!(heading_metrics(6), (14.0, 18.9));
        assert!(heading_metrics(2).0 > heading_metrics(3).0);
    }

    #[test]
    fn only_interior_markdown_separators_use_compact_reading_rows()
    -> Result<(), Box<dyn std::error::Error>> {
        use aline_buffer::{TextBudget, TextSnapshot};
        use aline_markdown::{ParseBudget, ParseConfig};

        for (text, expected) in [
            ("# 标题\n正文", false),
            ("# 标题\n\n正文", true),
            ("正文\n\n## 标题", true),
            ("正文\n\n\n下一段", false),
            ("正文\n\n[ref]: target\n\n下一段", false),
            ("\n正文\n", false),
            ("", false),
        ] {
            let snapshot = TextSnapshot::new(text.to_owned(), TextBudget::new(4096))?;
            let parsed = aline_markdown::parse(&snapshot, ParseConfig::m0(), ParseBudget::m0())?;
            let rows = super::super::readonly_content::ContentIndex::new(&parsed, 32)?;
            let compact = rows
                .rows()
                .iter()
                .filter(|row| is_block_separator(&parsed, row))
                .count();
            assert_eq!(compact, usize::from(expected), "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn block_spacing_separates_gap_list_quote_and_heading_rows() {
        let gap = row(Block::Text { leaves: Vec::new() }, None, 0, 0, None);
        assert_eq!(block_spacing(&gap), (0.0, 0.0));
        let item = row(Block::Text { leaves: Vec::new() }, None, 0, 1, Some(0..3));
        assert_eq!(block_spacing(&item), (2.0, 2.0));
        let quote = row(Block::Text { leaves: Vec::new() }, None, 1, 0, Some(0..3));
        assert_eq!(block_spacing(&quote), (10.0, 10.0));
        let heading = row(
            Block::Text { leaves: Vec::new() },
            Some(2),
            0,
            0,
            Some(0..3),
        );
        assert_eq!(block_spacing(&heading), (16.0, 17.0));
        assert_eq!(
            block_spacing(&row(Block::Rule, None, 0, 0, None)),
            (14.0, 14.0)
        );
    }

    #[test]
    fn gutter_is_only_built_for_projected_code_rows() {
        let lines = Vec::new();
        assert_eq!(visible_gutter(false, &lines), None);
        assert_eq!(visible_gutter(true, &lines), Some(String::new()));
    }

    #[test]
    fn restore_offset_falls_back_to_row_start_without_glyph() {
        // 非文本行没有字形：偏移取行首减视口差值，滚动时再夹到 0。
        assert_eq!(restore_offset(None, px(100.0), 30.0), px(-30.0));
        assert_eq!(
            restore_offset(Some(point(px(0.0), px(140.0))), px(100.0), 30.0),
            px(10.0)
        );
    }

    #[test]
    fn gutter_width_keeps_digits_outside_the_gap() {
        // 行号栏宽度含 12 px 右留白；数字区必须容得下最宽行号，
        // 否则两位数（如 10）会逐字折行成两行。
        assert_eq!(gutter_width("1"), 12.0 + 8.0 + 4.0);
        assert_eq!(gutter_width("9\n10"), 12.0 + 16.0 + 4.0);
        assert_eq!(gutter_width(""), 12.0 + 8.0 + 4.0);
        for text in ["1", "9\n10", "", "1\n123"] {
            let digits = text
                .rsplit('\n')
                .next()
                .map_or(1, |last| last.chars().count().max(1));
            assert!(
                gutter_width(text) - 12.0 >= 8.0 * digits as f32,
                "digits must fit after the 12 px gap: {text:?}"
            );
        }
    }

    #[test]
    fn marker_text_preserves_ordered_numbers() {
        assert_eq!(marker_text(ListMarker::Bullet), "•");
        assert_eq!(marker_text(ListMarker::Ordered(12)), "12.");
    }

    #[test]
    fn alert_colors_are_distinct() {
        let colors = [
            alert_color(AlertKind::Note),
            alert_color(AlertKind::Tip),
            alert_color(AlertKind::Important),
            alert_color(AlertKind::Warning),
            alert_color(AlertKind::Caution),
        ];
        for (index, color) in colors.iter().enumerate() {
            for other in colors.iter().skip(index + 1) {
                assert_ne!(color, other);
            }
        }
    }

    fn plain_run(len: usize, color: u32) -> TextRun {
        TextRun {
            len,
            font: Font::default(),
            color: rgb(color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    fn syntax_span(range: Range<usize>, category: SyntaxCategory) -> CodeSpan {
        CodeSpan { range, category }
    }

    #[test]
    fn syntax_colors_split_runs_and_preserve_total_length() {
        use aline_app_core::{AppearanceMode, ThemeFamily};

        use super::super::code_palette;

        let palette = code_palette::palette(ThemeFamily::GitHub, AppearanceMode::Light);
        let text = "let x = 1;";
        let runs = vec![plain_run(text.len(), tokens::TEXT)];
        let spans = [
            syntax_span(0..3, SyntaxCategory::Keyword),
            syntax_span(4..5, SyntaxCategory::Variable),
            syntax_span(8..9, SyntaxCategory::Number),
        ];
        let out = apply_syntax_colors(&runs, text, &spans, palette);
        assert_eq!(
            out.iter().map(|run| run.len).collect::<Vec<_>>(),
            vec![3, 5, 1, 1],
            "let / 空格 x 空格=空格（变量色与默认色相同而合并）/ 1 / ;"
        );
        assert_eq!(out.iter().map(|run| run.len).sum::<usize>(), text.len());
        assert_eq!(
            out[0].color,
            rgb(palette.syntax(SyntaxCategory::Keyword)).into()
        );
        assert_eq!(out[1].color, rgb(tokens::TEXT).into());
        assert_eq!(
            out[2].color,
            rgb(palette.syntax(SyntaxCategory::Number)).into()
        );
        assert_eq!(out[3].color, rgb(tokens::TEXT).into());
    }

    #[test]
    fn syntax_colors_never_paint_line_breaks_or_trailing_text() {
        use aline_app_core::{AppearanceMode, ThemeFamily};

        use super::super::code_palette;

        let palette = code_palette::palette(ThemeFamily::Vue, AppearanceMode::Dark);
        let text = "a\nb";
        let runs = vec![plain_run(text.len(), tokens::TEXT)];
        let spans = [syntax_span(0..1, SyntaxCategory::Keyword)];
        let out = apply_syntax_colors(&runs, text, &spans, palette);
        assert_eq!(
            out.iter().map(|run| run.len).collect::<Vec<_>>(),
            vec![1, 2],
            "关键字 run 之后是未着色的换行与尾文字"
        );
        assert_eq!(
            out[0].color,
            rgb(palette.syntax(SyntaxCategory::Keyword)).into()
        );
        assert_eq!(out[1].color, rgb(tokens::TEXT).into(), "换行不得着色");
    }

    #[test]
    fn syntax_colors_keep_runs_when_spans_are_absent_or_invalid() {
        use aline_app_core::{AppearanceMode, ThemeFamily};

        use super::super::code_palette;

        let palette = code_palette::palette(ThemeFamily::Feishu, AppearanceMode::Sepia);
        let runs = vec![plain_run(6, tokens::TEXT)];
        let unchanged = apply_syntax_colors(&runs, "中a", &[], palette);
        assert_eq!(unchanged, runs, "空跨度必须原样返回");

        let out_of_range = [syntax_span(5..6, SyntaxCategory::Keyword)];
        assert_eq!(
            apply_syntax_colors(&runs, "中a", &out_of_range, palette),
            runs,
            "越界跨度必须回退整行，不得切出非法 run"
        );
        let inside_char = [syntax_span(0..2, SyntaxCategory::Keyword)];
        assert_eq!(
            apply_syntax_colors(&runs, "中a", &inside_char, palette),
            runs,
            "非字符边界的跨度必须回退整行"
        );
    }

    #[test]
    fn palette_code_surface_replaces_the_content_theme_background() {
        use aline_app_core::{AppearanceMode, ThemeFamily};

        use super::super::code_palette;

        let palette = code_palette::palette(ThemeFamily::Vue, AppearanceMode::Dark);
        assert_ne!(
            palette.background,
            tokens::CODE_SURFACE,
            "测试调色板的背景必须能与内容主题代码表面区分"
        );
        let leaf = Leaf {
            drawn: 0..1,
            style: InlineStyle {
                code: true,
                ..InlineStyle::default()
            },
            kind: LeafKind::Code,
            destination: None,
        };
        let plain = RunBase {
            weight: FontWeight::NORMAL,
            color: tokens::TEXT,
            family: SharedString::from(CODE_FONT),
            fallbacks: None,
            code_surface: None,
            theme: NativeTheme::default(),
        };
        let mut runs = Vec::new();
        assert!(push_leaf(&mut runs, "x", 0..1, &leaf, &plain));
        assert_eq!(
            runs[0].background_color,
            Some(rgb(tokens::CODE_SURFACE).into()),
            "未启用调色板时沿用内容主题代码表面"
        );
        let themed = RunBase {
            code_surface: Some(palette.background),
            ..plain
        };
        let mut runs = Vec::new();
        assert!(push_leaf(&mut runs, "x", 0..1, &leaf, &themed));
        assert_eq!(
            runs[0].background_color,
            Some(rgb(palette.background).into()),
            "启用调色板后逐 run 背景必须随块背景"
        );
    }

    #[test]
    fn reader_plugin_state_defaults_to_disabled() {
        let state = ReaderPluginState::default();
        assert!(state.code_palette.is_none());
        assert!(!state.table_enhancements);
    }
}
