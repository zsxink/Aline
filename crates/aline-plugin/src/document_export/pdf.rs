//! 将冻结的展示树排入独立的 PDF 页面。

use std::collections::HashMap;
use std::sync::Arc;

use aline_markdown::{Parsed, PresentationKind as Kind, PresentationNode, is_allowed_link};
use krilla::Document;
use krilla::action::{Action, LinkAction};
use krilla::annotation::{LinkAnnotation, Target};
use krilla::color::rgb::Color;
use krilla::geom::{PathBuilder, Point, Rect, Size, Transform};
use krilla::image::Image;
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule};
use krilla::surface::Surface;
use krilla::text::{Font, TextDirection};

use super::PdfPage;

const BASE_SIZE: f32 = 11.;
const PAD: f32 = 4.;
const MAX_PAGES: usize = 1024;
const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_FONTS_BYTES: usize = 64 * 1024 * 1024;
const LINE_COLOR: [u8; 3] = [190, 199, 210];
const CODE_COLOR: [u8; 3] = [245, 247, 250];
const INK: [u8; 3] = [35, 43, 53];
const LINK_INK: [u8; 3] = [21, 87, 169];

/// PDF 导出失败的宿主可区分原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PdfExportError {
    /// 字节、页数或绘制上限耗尽。
    Budget,
    /// 排版期间收到取消通知。
    Cancelled,
    /// 字体无法加载。
    Font,
    /// 展示范围无法从冻结的绘制投影读取。
    InvalidProjection,
    /// 离线图像缺失、不支持或超过安全尺寸。
    Image,
    /// 页面的可排版区域过小。
    Page,
    /// PDF 编码失败。
    Encode,
}

/// 从已解析快照生成 PDF。宿主提供字体及已验证离线来源的 PNG/JPEG 图像。
pub fn render_pdf(
    parsed: &Parsed,
    page: PdfPage,
    font_bytes: Vec<u8>,
    budget: usize,
    image: impl FnMut(&str) -> Result<Vec<u8>>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>> {
    if cancelled() {
        return Err(PdfExportError::Cancelled);
    }
    let drawn = parsed.projection().drawn_text();
    if drawn.len() > budget || font_bytes.len() > MAX_FONTS_BYTES {
        return Err(PdfExportError::Budget);
    }
    let font = Font::new(Arc::new(font_bytes).into(), 0).ok_or(PdfExportError::Font)?;
    let mut layout = Layout::new(page, drawn, budget, image, cancelled)?;
    for node in parsed.presentation() {
        layout.block(node, 0., false)?;
    }
    layout.render(font)
}

type Result<T> = std::result::Result<T, PdfExportError>;

#[derive(Clone, Copy)]
struct Bounds {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Bounds {
    fn rect(self) -> Result<Rect> {
        Rect::from_xywh(self.x, self.y, self.width, self.height).ok_or(PdfExportError::Page)
    }

    fn path(self) -> Result<krilla::geom::Path> {
        let mut path = PathBuilder::new();
        path.move_to(self.x, self.y);
        path.line_to(self.x + self.width, self.y);
        path.line_to(self.x + self.width, self.y + self.height);
        path.line_to(self.x, self.y + self.height);
        path.close();
        path.finish().ok_or(PdfExportError::Page)
    }
}

#[derive(Clone, Copy)]
struct Run<'a> {
    text: &'a str,
    link: Option<&'a str>,
}

enum InlinePart<'a> {
    Text(Run<'a>),
    Image {
        destination: &'a str,
        link: Option<&'a str>,
    },
    List(&'a PresentationNode),
}

enum CellLine<'a> {
    Text(Line<'a>),
    Image {
        image: Image,
        width: f32,
        height: f32,
        link: Option<&'a str>,
    },
}

impl CellLine<'_> {
    fn height(&self) -> f32 {
        match self {
            Self::Text(_) => line_height(10.),
            Self::Image { height, .. } => *height,
        }
    }
}

struct Line<'a> {
    runs: Vec<(Run<'a>, f32)>,
    width: f32,
}

impl Line<'_> {
    const fn new() -> Self {
        Self {
            runs: Vec::new(),
            width: 0.,
        }
    }
}

enum Draw<'a> {
    Text {
        run: Run<'a>,
        bounds: Bounds,
        font_size: f32,
    },
    Box(Bounds, [u8; 3]),
    Image(Bounds, Image, Option<&'a str>),
}

struct Layout<'a, I, C> {
    page: PdfPage,
    drawn: &'a str,
    pages: Vec<Vec<Draw<'a>>>,
    content: Bounds,
    y: f32,
    budget: usize,
    spent: usize,
    images: HashMap<&'a str, Image>,
    image: I,
    cancelled: C,
}

impl<'a, I, C> Layout<'a, I, C>
where
    I: FnMut(&str) -> Result<Vec<u8>>,
    C: Fn() -> bool,
{
    fn new(page: PdfPage, drawn: &'a str, budget: usize, image: I, cancelled: C) -> Result<Self> {
        let [x, y] = page.content_origin();
        let [width, height] = page.content_size();
        if width < 2. * BASE_SIZE || height < 2. * BASE_SIZE {
            return Err(PdfExportError::Page);
        }
        Ok(Self {
            page,
            drawn,
            pages: vec![Vec::new()],
            content: Bounds {
                x,
                y,
                width,
                height,
            },
            y,
            budget,
            spent: 0,
            images: HashMap::new(),
            image,
            cancelled,
        })
    }

    fn check_cancel(&self) -> Result<()> {
        if (self.cancelled)() {
            return Err(PdfExportError::Cancelled);
        }
        Ok(())
    }

    fn charge(&mut self, amount: usize) -> Result<()> {
        self.spent = self
            .spent
            .checked_add(amount)
            .filter(|spent| *spent <= self.budget)
            .ok_or(PdfExportError::Budget)?;
        Ok(())
    }

    fn push(&mut self, draw: Draw<'a>) -> Result<()> {
        self.charge(32)?;
        self.pages
            .last_mut()
            .ok_or(PdfExportError::Page)?
            .push(draw);
        Ok(())
    }

    fn reserve(&mut self, height: f32) -> Result<f32> {
        self.check_cancel()?;
        if height > self.content.height {
            return Err(PdfExportError::Page);
        }
        if self.y + height > self.content.y + self.content.height {
            if self.pages.len() >= MAX_PAGES {
                return Err(PdfExportError::Budget);
            }
            self.charge(128)?;
            self.pages.push(Vec::new());
            self.y = self.content.y;
        }
        let top = self.y;
        self.y += height;
        Ok(top)
    }

    fn text(&self, node: &'a PresentationNode) -> Result<&'a str> {
        self.drawn
            .get(node.drawn_range().byte_range())
            .ok_or(PdfExportError::InvalidProjection)
    }

    fn block(&mut self, node: &'a PresentationNode, indent: f32, quote: bool) -> Result<()> {
        self.check_cancel()?;
        match node.kind() {
            Kind::FrontMatter | Kind::Toc | Kind::FootnoteDefinition => Ok(()),
            Kind::BlockQuote { .. } => {
                for child in node.children() {
                    self.block(child, indent + 12., true)?;
                }
                Ok(())
            }
            Kind::List { start } => {
                for (offset, item) in node.children().iter().enumerate() {
                    let label = match start {
                        Some(start) => format!("{}.", start.saturating_add(offset as u64)),
                        None => "•".to_owned(),
                    };
                    self.item(item, indent, quote, label)?;
                }
                Ok(())
            }
            Kind::Table { .. } => self.table(node, indent),
            Kind::CodeBlock { .. } | Kind::DisplayMath | Kind::Raw => {
                self.inline_block(node, indent, quote, 10., true)
            }
            Kind::Heading { level } => {
                let size = (24. - 2. * f32::from(*level)).max(12.);
                self.inline_block(node, indent, quote, size, false)
            }
            Kind::Rule => {
                let y = self.reserve(12.)?;
                self.push(Draw::Box(
                    Bounds {
                        x: self.content.x + indent,
                        y: y + 5.,
                        width: self.available(indent)?,
                        height: 0.7,
                    },
                    LINE_COLOR,
                ))
            }
            Kind::Image { destination } => self.raster(destination, None, indent, quote),
            _ => self.inline_block(node, indent, quote, BASE_SIZE, false),
        }
    }

    fn available(&self, indent: f32) -> Result<f32> {
        let width = self.content.width - indent;
        if width < BASE_SIZE {
            return Err(PdfExportError::Page);
        }
        Ok(width)
    }

    fn item(
        &mut self,
        item: &'a PresentationNode,
        indent: f32,
        quote: bool,
        label: String,
    ) -> Result<()> {
        let label_width = estimated_width(&label, BASE_SIZE).max(16.);
        let body_indent = indent + label_width + PAD;
        let children = item.children();
        let inline_count = children
            .iter()
            .take_while(|child| !is_block(child.kind()))
            .count();
        let mut parts = Vec::new();
        for child in &children[..inline_count] {
            self.collect(child, None, &mut parts)?;
        }
        // 标记储存为该页的图形文字，紧邻第一行内容。
        let top = self.reserve(line_height(BASE_SIZE))?;
        let bounds = Bounds {
            x: self.content.x + indent,
            y: top,
            width: label_width,
            height: line_height(BASE_SIZE),
        };
        self.push(Draw::Text {
            run: Run {
                text: match label.as_str() {
                    "•" => "•",
                    _ => {
                        // 有序标记保留编号，避免将临时字符串借给跨页指令。
                        self.y = top;
                        return self.numbered_item(item, body_indent, indent, quote, label);
                    }
                },
                link: None,
            },
            bounds,
            font_size: BASE_SIZE,
        })?;
        self.y = top;
        self.inline_parts(parts, body_indent, quote, BASE_SIZE, false)?;
        for child in &children[inline_count..] {
            self.block(child, body_indent, quote)?;
        }
        if children.is_empty() {
            self.y = top + line_height(BASE_SIZE);
        }
        Ok(())
    }

    fn numbered_item(
        &mut self,
        item: &'a PresentationNode,
        body_indent: f32,
        indent: f32,
        quote: bool,
        label: String,
    ) -> Result<()> {
        let top = self.y;
        let mut x = self.content.x + indent;
        for character in label.bytes() {
            let text = match character {
                b'0' => "0",
                b'1' => "1",
                b'2' => "2",
                b'3' => "3",
                b'4' => "4",
                b'5' => "5",
                b'6' => "6",
                b'7' => "7",
                b'8' => "8",
                b'9' => "9",
                _ => ".",
            };
            let width = estimated_width(text, BASE_SIZE);
            self.push(Draw::Text {
                run: Run { text, link: None },
                bounds: Bounds {
                    x,
                    y: top,
                    width,
                    height: line_height(BASE_SIZE),
                },
                font_size: BASE_SIZE,
            })?;
            x += width;
        }
        self.inline_block(item, body_indent, quote, BASE_SIZE, false)
    }

    fn inline_block(
        &mut self,
        node: &'a PresentationNode,
        indent: f32,
        quote: bool,
        size: f32,
        shaded: bool,
    ) -> Result<()> {
        let mut parts = Vec::new();
        self.collect(node, None, &mut parts)?;
        self.inline_parts(parts, indent, quote, size, shaded)?;
        self.y += PAD;
        Ok(())
    }

    fn inline_parts(
        &mut self,
        parts: Vec<InlinePart<'a>>,
        indent: f32,
        quote: bool,
        size: f32,
        shaded: bool,
    ) -> Result<()> {
        let mut runs = Vec::new();
        for part in parts {
            if let InlinePart::Text(run) = part {
                runs.push(run);
                continue;
            }
            if !runs.is_empty() {
                self.lines(&runs, indent, quote, size, shaded)?;
                runs.clear();
            }
            match part {
                InlinePart::Image { destination, link } => {
                    self.raster(destination, link, indent, quote)?;
                }
                InlinePart::List(list) => self.block(list, indent, quote)?,
                InlinePart::Text(_) => {}
            }
        }
        if !runs.is_empty() {
            self.lines(&runs, indent, quote, size, shaded)?;
        }
        Ok(())
    }

    fn collect(
        &self,
        node: &'a PresentationNode,
        link: Option<&'a str>,
        parts: &mut Vec<InlinePart<'a>>,
    ) -> Result<()> {
        self.check_cancel()?;
        let linked = match node.kind() {
            Kind::Link { destination } if is_allowed_link(destination) => {
                Some(destination.as_str())
            }
            _ => link,
        };
        let text = match node.kind() {
            Kind::FrontMatter | Kind::Toc | Kind::FootnoteDefinition => return Ok(()),
            Kind::Image { destination } => {
                parts.push(InlinePart::Image {
                    destination,
                    link: linked,
                });
                return Ok(());
            }
            Kind::List { .. } => {
                parts.push(InlinePart::List(node));
                return Ok(());
            }
            Kind::HardBreak => "\n",
            Kind::SoftBreak => " ",
            Kind::TaskMarker { checked: true } => "[x] ",
            Kind::TaskMarker { checked: false } => "[ ] ",
            Kind::CodeBlock { .. } | Kind::DisplayMath | Kind::Raw => self.text(node)?,
            _ if node.children().is_empty() => self.text(node)?,
            _ => {
                for child in node.children() {
                    self.collect(child, linked, parts)?;
                }
                return Ok(());
            }
        };
        parts.push(InlinePart::Text(Run { text, link: linked }));
        Ok(())
    }

    fn lines(
        &mut self,
        runs: &[Run<'a>],
        indent: f32,
        quote: bool,
        size: f32,
        shaded: bool,
    ) -> Result<()> {
        let left = self.content.x + indent;
        let width = self.available(indent)?;
        let padding = if shaded { PAD } else { 0. };
        let lines = wrap(runs, size, width - 2. * padding, &self.cancelled)?;
        let height = line_height(size);
        for line in lines {
            let y = self.reserve(height)?;
            if quote {
                self.quote(left, y, height)?;
            }
            if shaded {
                self.push(Draw::Box(
                    Bounds {
                        x: left,
                        y,
                        width,
                        height,
                    },
                    CODE_COLOR,
                ))?;
            }
            self.draw_line(line, left + padding, y, size)?;
        }
        Ok(())
    }

    fn draw_line(&mut self, line: Line<'a>, mut x: f32, y: f32, font_size: f32) -> Result<()> {
        for (run, width) in line.runs {
            if !run.text.trim().is_empty() {
                self.charge(run.text.len())?;
                self.push(Draw::Text {
                    run,
                    bounds: Bounds {
                        x,
                        y,
                        width,
                        height: line_height(font_size),
                    },
                    font_size,
                })?;
            }
            x += width;
        }
        Ok(())
    }

    fn quote(&mut self, left: f32, y: f32, height: f32) -> Result<()> {
        self.push(Draw::Box(
            Bounds {
                x: left - 8.,
                y,
                width: 2.,
                height,
            },
            LINE_COLOR,
        ))
    }

    fn table(&mut self, node: &'a PresentationNode, indent: f32) -> Result<()> {
        let Some(columns) = node.children().iter().map(|row| row.children().len()).max() else {
            return Ok(());
        };
        if columns == 0 {
            return Ok(());
        }
        let columns = u16::try_from(columns).map_err(|_| PdfExportError::Page)?;
        let column = self.available(indent)? / f32::from(columns);
        let inner_width = column - 2. * PAD;
        if inner_width < 10. {
            return Err(PdfExportError::Page);
        }
        for row in node.children() {
            let mut cells = Vec::new();
            for cell in row.children() {
                cells.push(self.cell_lines(cell, inner_width)?.into_iter());
            }
            let line_count = cells.iter().map(ExactSizeIterator::len).max().unwrap_or(0);
            for _ in 0..line_count {
                self.table_line(
                    &mut cells,
                    indent,
                    columns,
                    column,
                    matches!(row.kind(), Kind::TableHead),
                )?;
            }
        }
        self.y += PAD;
        Ok(())
    }

    fn cell_lines(
        &mut self,
        cell: &'a PresentationNode,
        inner_width: f32,
    ) -> Result<Vec<CellLine<'a>>> {
        let mut parts = Vec::new();
        self.collect(cell, None, &mut parts)?;
        let mut out = Vec::new();
        let mut runs = Vec::new();
        for part in parts {
            match part {
                InlinePart::Text(run) => runs.push(run),
                InlinePart::Image { destination, link } => {
                    if !runs.is_empty() {
                        out.extend(
                            wrap(&runs, 10., inner_width, &self.cancelled)?
                                .into_iter()
                                .map(CellLine::Text),
                        );
                        runs.clear();
                    }
                    let image = self.load_image(destination)?;
                    let (width, height) =
                        fitted_size(&image, inner_width, self.content.height - 2.);
                    out.push(CellLine::Image {
                        image,
                        width,
                        height,
                        link,
                    });
                }
                InlinePart::List(_) => return Err(PdfExportError::InvalidProjection),
            }
        }
        if !runs.is_empty() || out.is_empty() {
            out.extend(
                wrap(&runs, 10., inner_width, &self.cancelled)?
                    .into_iter()
                    .map(CellLine::Text),
            );
        }
        Ok(out)
    }

    fn table_line(
        &mut self,
        cells: &mut [std::vec::IntoIter<CellLine<'a>>],
        indent: f32,
        columns: u16,
        column: f32,
        heading: bool,
    ) -> Result<()> {
        let height = cells
            .iter()
            .filter_map(|cell| cell.as_slice().first())
            .map(CellLine::height)
            .fold(line_height(10.), f32::max)
            + 2.;
        let y = self.reserve(height)?;
        let mut x = self.content.x + indent;
        for column_number in 0..columns {
            let bounds = Bounds {
                x,
                y,
                width: column,
                height,
            };
            self.push(Draw::Box(bounds, LINE_COLOR))?;
            self.push(Draw::Box(
                Bounds {
                    x: x + 0.5,
                    y: y + 0.5,
                    width: column - 1.,
                    height: height - 1.,
                },
                if heading { CODE_COLOR } else { [255, 255, 255] },
            ))?;
            if let Some(line) = cells
                .get_mut(usize::from(column_number))
                .and_then(Iterator::next)
            {
                match line {
                    CellLine::Text(line) => self.draw_line(line, x + PAD, y + 1., 10.)?,
                    CellLine::Image {
                        image,
                        width,
                        height,
                        link,
                    } => self.push(Draw::Image(
                        Bounds {
                            x: x + PAD,
                            y: y + 1.,
                            width,
                            height,
                        },
                        image,
                        link,
                    ))?,
                }
            }
            x += column;
        }
        Ok(())
    }

    fn load_image(&mut self, destination: &'a str) -> Result<Image> {
        if let Some(image) = self.images.get(destination) {
            return Ok(image.clone());
        }
        let bytes = (self.image)(destination)?;
        self.charge(bytes.len())?;
        let image = decode_image(bytes)?;
        self.images.insert(destination, image.clone());
        Ok(image)
    }

    fn raster(
        &mut self,
        destination: &'a str,
        link: Option<&'a str>,
        indent: f32,
        quote: bool,
    ) -> Result<()> {
        let image = self.load_image(destination)?;
        let (width, height) = fitted_size(&image, self.available(indent)?, self.content.height);
        let y = self.reserve(height)?;
        let x = self.content.x + indent;
        if quote {
            self.quote(x, y, height)?;
        }
        self.push(Draw::Image(
            Bounds {
                x,
                y,
                width,
                height,
            },
            image,
            link,
        ))?;
        self.y += PAD;
        Ok(())
    }

    fn render(self, font: Font) -> Result<Vec<u8>> {
        let [width, height] = self.page.size();
        let settings = PageSettings::from_wh(width, height).ok_or(PdfExportError::Page)?;
        let clip = self.content.path()?;
        let mut document = Document::new();
        for drawings in &self.pages {
            self.check_cancel()?;
            let mut page = document.start_page_with(settings.clone());
            let mut surface = page.surface();
            surface.push_clip_path(&clip, &FillRule::NonZero);
            let mut annotations = Vec::new();
            for drawing in drawings {
                paint(drawing, &mut surface, &font, &mut annotations)?;
            }
            surface.pop();
            surface.finish();
            for annotation in annotations {
                page.add_annotation(annotation.into());
            }
            page.finish();
        }
        self.check_cancel()?;
        let bytes = document.finish().map_err(|_| PdfExportError::Encode)?;
        self.check_cancel()?;
        if bytes.len() > self.budget {
            return Err(PdfExportError::Budget);
        }
        Ok(bytes)
    }
}

fn fitted_size(image: &Image, max_width: f32, max_height: f32) -> (f32, f32) {
    let (width, height) = image.size();
    // 宿主解码上限保证整数像素尺寸可以精确表示为 f32。
    let width = pixel_dimension(width);
    let height = pixel_dimension(height);
    let scale = (max_width / width).min(max_height / height).min(1.);
    (width * scale, height * scale)
}

fn is_block(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Paragraph
            | Kind::List { .. }
            | Kind::BlockQuote { .. }
            | Kind::Heading { .. }
            | Kind::CodeBlock { .. }
            | Kind::Table { .. }
            | Kind::DisplayMath
            | Kind::Rule
    )
}

fn line_height(font_size: f32) -> f32 {
    font_size * 1.38
}

fn estimated_width(text: &str, size: f32) -> f32 {
    text.chars().map(|letter| advance(letter, size)).sum()
}

fn advance(letter: char, size: f32) -> f32 {
    match letter {
        '\t' => size * 2.4,
        ' ' => size * 0.35,
        '\u{0300}'..='\u{036f}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' => 0.,
        c if c.is_ascii() => size * 0.7,
        _ => size,
    }
}

fn wrap<'a>(
    runs: &[Run<'a>],
    size: f32,
    width: f32,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<Line<'a>>> {
    if width < size {
        return Err(PdfExportError::Page);
    }
    let mut lines = Vec::new();
    let mut line = Line::new();
    for run in runs {
        let mut start = 0;
        let mut used = 0.;
        for (offset, letter) in run.text.char_indices() {
            if offset % 1024 == 0 && cancelled() {
                return Err(PdfExportError::Cancelled);
            }
            let next = advance(letter, size);
            if letter == '\n' || (used != 0. && line.width + used + next > width) {
                append_run(&mut line, *run, start..offset, used)?;
                lines.push(line);
                if lines.len() >= MAX_PAGES * 100 {
                    return Err(PdfExportError::Budget);
                }
                line = Line::new();
                start = if letter == '\n' {
                    offset + letter.len_utf8()
                } else {
                    offset
                };
                used = if letter == '\n' { 0. } else { next };
            } else if used == 0. && line.width + next > width && line.width > 0. {
                lines.push(line);
                line = Line::new();
                start = offset;
                used = next;
            } else {
                used += next;
            }
        }
        append_run(&mut line, *run, start..run.text.len(), used)?;
    }
    lines.push(line);
    Ok(lines)
}

fn append_run<'a>(
    line: &mut Line<'a>,
    run: Run<'a>,
    range: std::ops::Range<usize>,
    width: f32,
) -> Result<()> {
    if !range.is_empty() {
        let text = run
            .text
            .get(range)
            .ok_or(PdfExportError::InvalidProjection)?;
        line.runs.push((Run { text, ..run }, width));
        line.width += width;
    }
    Ok(())
}

fn decode_image(bytes: Vec<u8>) -> Result<Image> {
    let image = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Image::from_png(Arc::new(bytes).into(), true)
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Image::from_jpeg(Arc::new(bytes).into(), true)
    } else {
        return Err(PdfExportError::Image);
    }
    .map_err(|_| PdfExportError::Image)?;
    let (width, height) = image.size();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return Err(PdfExportError::Image);
    }
    Ok(image)
}

fn paint(
    drawing: &Draw<'_>,
    surface: &mut Surface<'_>,
    font: &Font,
    annotations: &mut Vec<LinkAnnotation>,
) -> Result<()> {
    match drawing {
        Draw::Text {
            run,
            bounds,
            font_size,
        } => {
            fill(surface, if run.link.is_some() { LINK_INK } else { INK });
            surface.draw_text(
                Point::from_xy(bounds.x, bounds.y + font_size),
                font.clone(),
                *font_size,
                run.text,
                false,
                TextDirection::Auto,
            );
            if let Some(link) = run.link.filter(|_| bounds.width > 0.) {
                // 注释与绘制共用左上原点，krilla 序列化时执行 PDF 坐标转换。
                annotations.push(LinkAnnotation::new(
                    bounds.rect()?,
                    Target::Action(Action::Link(LinkAction::new(link.to_owned()))),
                ));
            }
        }
        Draw::Box(bounds, color) => {
            fill(surface, *color);
            surface.draw_path(&bounds.path()?);
        }
        Draw::Image(bounds, image, link) => {
            let size = Size::from_wh(bounds.width, bounds.height).ok_or(PdfExportError::Image)?;
            surface.push_transform(&Transform::from_translate(bounds.x, bounds.y));
            surface.draw_image(image.clone(), size);
            surface.pop();
            if let Some(link) = link {
                annotations.push(LinkAnnotation::new(
                    bounds.rect()?,
                    Target::Action(Action::Link(LinkAction::new((*link).to_owned()))),
                ));
            }
        }
    }
    Ok(())
}

fn fill(surface: &mut Surface<'_>, [r, g, b]: [u8; 3]) {
    surface.set_fill(Some(Fill {
        paint: Color::new(r, g, b).into(),
        ..Fill::default()
    }));
}

fn pixel_dimension(value: u32) -> f32 {
    let [a, b, c, d] = value.to_be_bytes();
    f32::from(u16::from_be_bytes([a, b])) * 65_536. + f32::from(u16::from_be_bytes([c, d]))
}
