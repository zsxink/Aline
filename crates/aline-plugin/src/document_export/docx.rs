//! 由 Markdown 展示树生成可编辑的 Word 段落、表格及图像。

use std::{collections::BTreeMap, io::Cursor};

use aline_markdown::{
    NavigationKind, Parsed, PresentationKind as Kind, PresentationNode, is_allowed_link,
};
use docx_rs::{
    AbstractNumbering, Docx, Footnote, Hyperlink, HyperlinkType, IndentLevel, Level, LevelJc,
    LevelText, NumberFormat, Numbering, NumberingId, Paragraph, ParagraphBorder,
    ParagraphBorderPosition, ParagraphBorders, Pic, Run, RunFonts, Shading, ShdType,
    SpecialIndentType, Start, Style, StyleType, Table, TableCell, TableRow,
};

/// 标题和正文的字号组。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DocxTypography {
    /// 文档的常规字号。
    Document,
    /// 更紧凑的字号。
    Compact,
    /// 标准打印字号。
    Standard,
}

/// 代码段落的样式。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DocxCodeStyle {
    /// 跟随应用外观。
    Theme,
    /// 浅色。
    Light,
    /// 深色。
    Dark,
    /// 无着色。
    Plain,
}

/// 导出动作冻结的 Word 配置。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DocxOptions {
    /// 正文与标题样式。
    pub typography: DocxTypography,
    /// 代码样式。
    pub code_style: DocxCodeStyle,
    /// 解析随主题模式时使用。
    pub dark_appearance: bool,
}

/// 宿主冻结的当前代码前景和背景，字段为 24 位 RGB。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DocxCodeColors {
    /// 代码文字颜色。
    pub foreground: u32,
    /// 代码段落背景。
    pub background: u32,
}

/// 已由宿主解码和限额校验的 PNG。
pub struct DocxImage {
    png: Vec<u8>,
    width: u32,
    height: u32,
}

impl DocxImage {
    /// 提供 PNG 及像素尺寸。
    pub fn new(png: Vec<u8>, width: u32, height: u32) -> Self {
        Self { png, width, height }
    }
}

/// 由宿主解析本地图像资源。
pub trait DocxImageResolver {
    /// 返回可内嵌的 PNG。
    fn raster_image(&mut self, destination: &str) -> Result<DocxImage, DocxExportError>;
}

/// Word 后端的失败分类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DocxExportError {
    /// 图像不能解码或访问。
    Image,
    /// 投影范围无效。
    Projection,
    /// 输出超出限额。
    Budget,
    /// OOXML 打包失败。
    Package,
}

/// 生成完整 OOXML 文件，将文件发布交给调用方。
pub fn render_docx(
    parsed: &Parsed,
    options: DocxOptions,
    budget: usize,
    images: &mut impl DocxImageResolver,
) -> Result<Vec<u8>, DocxExportError> {
    render_docx_with_theme(parsed, options, None, budget, images)
}

/// 生成完整 OOXML，随主题的代码样式使用宿主在发起导出时冻结的配色。
pub fn render_docx_with_theme(
    parsed: &Parsed,
    options: DocxOptions,
    colors: Option<DocxCodeColors>,
    budget: usize,
    images: &mut impl DocxImageResolver,
) -> Result<Vec<u8>, DocxExportError> {
    let sizes = match options.typography {
        DocxTypography::Document => [22, 32, 28, 24],
        DocxTypography::Compact => [20, 28, 24, 20],
        DocxTypography::Standard => [24, 36, 32, 28],
    };
    let mut doc = Docx::new()
        .default_size(sizes[0])
        .default_fonts(body_fonts());
    if let Some(normal) = doc
        .styles
        .styles
        .iter_mut()
        .find(|style| style.style_id == "Normal")
    {
        *normal = std::mem::take(normal).size(sizes[0]).fonts(body_fonts());
    }
    for level in 1..=6 {
        let style = format!("Heading{level}");
        doc = doc.add_style(
            Style::new(style.clone(), StyleType::Paragraph)
                .name(style)
                .outline_lvl(level - 1)
                .size(sizes[level.min(3)]),
        );
    }
    for (name, border) in [
        ("Quote", ParagraphBorderPosition::Left),
        ("Rule", ParagraphBorderPosition::Bottom),
    ] {
        let mut style = Style::new(name, StyleType::Paragraph).name(name);
        style.paragraph_property = style.paragraph_property.set_borders(
            ParagraphBorders::with_empty().set(
                ParagraphBorder::new(border)
                    .size(8)
                    .space(6)
                    .color("888888"),
            ),
        );
        doc = doc.add_style(style);
    }
    let mut code = Style::new("Code", StyleType::Paragraph)
        .name("Code")
        .fonts(
            RunFonts::new()
                .ascii("Courier New")
                .east_asia("PingFang SC"),
        )
        .size(20);
    if options.code_style != DocxCodeStyle::Plain {
        let colors = match (options.code_style, colors) {
            (DocxCodeStyle::Theme, Some(colors)) => colors,
            (DocxCodeStyle::Dark, _) => dark_code_colors(),
            (DocxCodeStyle::Theme, None) if options.dark_appearance => dark_code_colors(),
            _ => DocxCodeColors {
                foreground: 0x1F2328,
                background: 0xF3F4F6,
            },
        };
        let ink = format!("{:06X}", colors.foreground & 0xFF_FFFF);
        let fill = format!("{:06X}", colors.background & 0xFF_FFFF);
        code = code.color(ink);
        code.paragraph_property = code
            .paragraph_property
            .shading(Shading::new().shd_type(ShdType::Clear).fill(fill));
    }
    doc = doc.add_style(code);
    let drawn = parsed.projection().drawn_text();
    if drawn.len() > budget {
        return Err(DocxExportError::Budget);
    }
    check_depth(parsed.presentation())?;
    let content = Content::new(parsed)?;
    let mut numbering = 2;
    for node in parsed.presentation() {
        doc = block(doc, node, &content, images, &mut numbering, None)?;
    }
    let mut package = doc.build();
    // 0.4.22 为每个段落写出空的 rPr，位置在 pStyle 等元素之前。此处生成的
    // 段落没有直接运行属性，删除这个确定为空的节点即可保留样式和合法顺序。
    remove_empty_paragraph_run_property(&mut package.document)?;
    remove_empty_paragraph_run_property(&mut package.styles)?;
    let mut output = Cursor::new(Vec::new());
    package
        .pack(&mut output)
        .map_err(|_| DocxExportError::Package)?;
    let bytes = output.into_inner();
    if bytes.len() > budget {
        return Err(DocxExportError::Budget);
    }
    Ok(bytes)
}

fn check_depth(nodes: &[PresentationNode]) -> Result<(), DocxExportError> {
    // 遍历深度在进入 OOXML 构建前检查，避免用户输入耗尽导出线程栈。
    let mut levels = vec![nodes.iter()];
    while let Some(level) = levels.last_mut() {
        match level.next() {
            Some(node) if !node.children().is_empty() => {
                if levels.len() == 48 {
                    return Err(DocxExportError::Budget);
                }
                levels.push(node.children().iter());
            }
            Some(_) => {}
            None => {
                levels.pop();
            }
        }
    }
    Ok(())
}

fn remove_empty_paragraph_run_property(bytes: &mut Vec<u8>) -> Result<(), DocxExportError> {
    let xml = std::str::from_utf8(bytes).map_err(|_| DocxExportError::Package)?;
    *bytes = xml.replace("<w:pPr><w:rPr />", "<w:pPr>").into_bytes();
    Ok(())
}

fn text<'a>(node: &PresentationNode, drawn: &'a str) -> Result<&'a str, DocxExportError> {
    drawn
        .get(node.drawn_range().byte_range())
        .ok_or(DocxExportError::Projection)
}

struct Content<'a> {
    drawn: &'a str,
    footnotes: BTreeMap<usize, &'a str>,
}

impl<'a> Content<'a> {
    fn new(parsed: &'a Parsed) -> Result<Self, DocxExportError> {
        let drawn = parsed.projection().drawn_text();
        let mut definitions = BTreeMap::new();
        for definition in parsed
            .presentation()
            .iter()
            .filter(|node| matches!(node.kind(), Kind::FootnoteDefinition))
        {
            definitions.insert(
                definition.source_range().byte_range().start,
                text(definition, drawn)?,
            );
        }
        let footnotes = parsed
            .navigation()
            .entries()
            .iter()
            .filter_map(|entry| {
                if entry.kind() != NavigationKind::FootnoteReference {
                    return None;
                }
                let target = entry.targets().first()?.byte_range().start;
                let text = definitions.get(&target)?;
                Some((entry.source().byte_range().start, *text))
            })
            .collect();
        Ok(Self { drawn, footnotes })
    }
}

fn block(
    mut doc: Docx,
    node: &PresentationNode,
    content: &Content<'_>,
    images: &mut impl DocxImageResolver,
    numbering: &mut usize,
    item_numbering: Option<usize>,
) -> Result<Docx, DocxExportError> {
    match node.kind() {
        Kind::FootnoteDefinition | Kind::FrontMatter | Kind::Toc => Ok(doc),
        Kind::List { start } => {
            let id = *numbering;
            *numbering = numbering.checked_add(1).ok_or(DocxExportError::Budget)?;
            let start_number =
                usize::try_from(start.unwrap_or(1)).map_err(|_| DocxExportError::Projection)?;
            let (format, label) = if start.is_some() {
                ("decimal", "%1.")
            } else {
                ("bullet", "•")
            };
            let level = Level::new(
                0,
                Start::new(start_number),
                NumberFormat::new(format),
                LevelText::new(label),
                LevelJc::new("left"),
            )
            .indent(Some(420), Some(SpecialIndentType::Hanging(300)), None, None);
            doc = doc
                .add_abstract_numbering(AbstractNumbering::new(id).add_level(level))
                .add_numbering(Numbering::new(id, id));
            for child in node.children() {
                doc = block(doc, child, content, images, numbering, Some(id))?;
            }
            Ok(doc)
        }
        Kind::Rule => Ok(doc.add_paragraph(Paragraph::new().style("Rule"))),
        Kind::BlockQuote { .. } => {
            for child in node.children() {
                if matches!(child.kind(), Kind::Paragraph) {
                    doc = doc.add_paragraph(inline(
                        Paragraph::new().style("Quote"),
                        child,
                        content,
                        images,
                        InlineStyle::default(),
                    )?);
                } else {
                    doc = block(doc, child, content, images, numbering, None)?;
                }
            }
            Ok(doc)
        }
        Kind::Item if !node.children().is_empty() => {
            for (index, child) in node.children().iter().enumerate() {
                let item_numbering = item_numbering.filter(|_| index == 0);
                doc = block(doc, child, content, images, numbering, item_numbering)?;
            }
            Ok(doc)
        }
        Kind::Table { .. } => {
            let rows = node
                .children()
                .iter()
                .map(|row| {
                    let cells = row
                        .children()
                        .iter()
                        .map(|cell| {
                            Ok(TableCell::new().add_paragraph(inline(
                                Paragraph::new().style("Normal"),
                                cell,
                                content,
                                images,
                                InlineStyle::default(),
                            )?))
                        })
                        .collect::<Result<Vec<_>, DocxExportError>>()?;
                    Ok(TableRow::new(cells))
                })
                .collect::<Result<Vec<_>, DocxExportError>>()?;
            let columns = node
                .children()
                .iter()
                .map(|row| row.children().len())
                .max()
                .unwrap_or(0);
            let width = 9_360 / columns.max(1);
            Ok(doc.add_table(Table::new(rows).set_grid(vec![width; columns])))
        }
        kind => {
            let mut paragraph = Paragraph::new().style("Normal");
            if let Some(id) = item_numbering {
                paragraph = paragraph.numbering(NumberingId::new(id), IndentLevel::new(0));
            }
            match kind {
                Kind::Heading { level } => paragraph = paragraph.style(&format!("Heading{level}")),
                Kind::CodeBlock { .. } => paragraph = paragraph.style("Code"),
                _ => {}
            }
            Ok(doc.add_paragraph(inline(
                paragraph,
                node,
                content,
                images,
                InlineStyle::default(),
            )?))
        }
    }
}

#[derive(Clone, Copy, Default)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    strike: bool,
    linked: bool,
}

fn inline(
    mut paragraph: Paragraph,
    node: &PresentationNode,
    content: &Content<'_>,
    images: &mut impl DocxImageResolver,
    mut style: InlineStyle,
) -> Result<Paragraph, DocxExportError> {
    match node.kind() {
        Kind::Strong => style.bold = true,
        Kind::Emphasis => style.italic = true,
        Kind::Strikethrough => style.strike = true,
        Kind::Link { destination } if is_allowed_link(destination) => {
            let mut linked = Paragraph::new();
            style.linked = true;
            if node.children().is_empty() {
                linked = linked.add_run(styled_run(style).add_text(text(node, content.drawn)?));
            } else {
                for child in node.children() {
                    linked = inline(linked, child, content, images, style)?;
                }
            }
            let mut hyperlink = Hyperlink::new(destination, HyperlinkType::External);
            hyperlink.children = linked.children;
            return Ok(paragraph.add_hyperlink(hyperlink));
        }
        Kind::FootnoteReference => {
            let source = node.source_range().byte_range().start;
            if let Some(body) = content.footnotes.get(&source) {
                let footnote = Footnote::new()
                    .add_content(Paragraph::new().add_run(Run::new().add_text(body.trim())));
                return Ok(paragraph.add_run(styled_run(style).add_footnote_reference(footnote)));
            }
        }
        Kind::Image { destination } => {
            let image = images.raster_image(destination)?;
            if image.width == 0 || image.height == 0 {
                return Err(DocxExportError::Image);
            }
            let width = image.width.min(520);
            let height =
                (u64::from(image.height) * u64::from(width) / u64::from(image.width)).max(1);
            let height = u32::try_from(height).map_err(|_| DocxExportError::Image)?;
            let cx = width.checked_mul(9525).ok_or(DocxExportError::Image)?;
            let cy = height.checked_mul(9525).ok_or(DocxExportError::Image)?;
            return Ok(paragraph.add_run(Run::new().add_image(
                Pic::new_with_dimensions(image.png, image.width, image.height).size(cx, cy),
            )));
        }
        _ => {}
    }
    if node.children().is_empty() {
        let mut run = styled_run(style);
        for (index, line) in text(node, content.drawn)?.split('\n').enumerate() {
            if index != 0 {
                run = run.add_break(docx_rs::BreakType::TextWrapping);
            }
            run = run.add_text(line);
        }
        Ok(paragraph.add_run(run))
    } else {
        for child in node.children() {
            paragraph = inline(paragraph, child, content, images, style)?;
        }
        Ok(paragraph)
    }
}

fn styled_run(style: InlineStyle) -> Run {
    let mut run = Run::new();
    if style.linked {
        run = run.fonts(body_fonts()).color("0563C1").underline("single");
    }
    if style.bold {
        run = run.bold();
    }
    if style.italic {
        run = run.italic();
    }
    if style.strike {
        run = run.strike();
    }
    run
}

fn dark_code_colors() -> DocxCodeColors {
    DocxCodeColors {
        foreground: 0xE6EDF3,
        background: 0x1F2328,
    }
}

fn body_fonts() -> RunFonts {
    RunFonts::new().ascii("Helvetica").east_asia("PingFang SC")
}
