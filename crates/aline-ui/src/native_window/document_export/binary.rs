//! PDF、DOCX 导出的原生字体和图像读入边界。后端仅消费指定的字节。

use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};

use aline_markdown::Parsed;
use aline_plugin::document_export::{
    DocxCodeColors, DocxExportError, DocxImage, DocxImageResolver, DocxOptions, PdfExportError,
    PdfPage, render_docx_with_theme, render_pdf,
};
use aline_source::Cancellation;
use gpui::{Image, SvgRenderer};

use super::html_publish::{HtmlPublishError, copy_image};
use crate::{
    document::MAX_RESOURCE_BYTES,
    media::{MediaBudget, probe_image},
    native_window::{body_image_cache::image_format, diagram_output::encode_raster_png},
};

struct Images<'a> {
    directory: &'a Path,
    temporary: &'a BTreeMap<String, PathBuf>,
    renderer: SvgRenderer,
    cancellation: &'a Cancellation,
    remaining: usize,
    frozen: BTreeMap<String, (Vec<u8>, u32, u32)>,
}

impl Images<'_> {
    fn png(&mut self, destination: &str) -> Result<(Vec<u8>, u32, u32), HtmlPublishError> {
        if self.cancellation.is_cancelled() {
            return Err(HtmlPublishError::Cancelled);
        }
        if !self.frozen.contains_key(destination) {
            let image = self.freeze_image(destination)?;
            self.frozen.insert(destination.to_owned(), image);
        }
        let image = self
            .frozen
            .get(destination)
            .ok_or(HtmlPublishError::Image)?;
        self.remaining = self
            .remaining
            .checked_sub(image.0.len())
            .ok_or(HtmlPublishError::Budget)?;
        Ok(image.clone())
    }

    fn freeze_image(&self, destination: &str) -> Result<(Vec<u8>, u32, u32), HtmlPublishError> {
        let registered = self.temporary.get(destination).map(PathBuf::as_path);
        let (format, bytes) = copy_image(
            destination,
            self.directory,
            self.remaining,
            self.cancellation,
            registered,
        )?;
        let byte_limit = u64::try_from(self.remaining).map_err(|_| HtmlPublishError::Budget)?;
        probe_image(
            &bytes,
            MediaBudget::new(byte_limit, 8_000_000, 32_000_000, 8),
        )
        .map_err(|_| HtmlPublishError::Budget)?;
        let raster = Image::from_bytes(image_format(format), bytes)
            .to_image_data(self.renderer.clone())
            .map_err(|_| HtmlPublishError::Image)?;
        encode_raster_png(&raster).ok_or(HtmlPublishError::Image)
    }
}

impl DocxImageResolver for Images<'_> {
    fn raster_image(&mut self, destination: &str) -> Result<DocxImage, DocxExportError> {
        let (png, width, height) = self.png(destination).map_err(|_| DocxExportError::Image)?;
        Ok(DocxImage::new(png, width, height))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Format {
    Pdf(PdfPage),
    Docx(DocxOptions, Option<DocxCodeColors>),
}

impl Format {
    pub(super) const fn extension(self) -> &'static str {
        match self {
            Self::Pdf(_) => "pdf",
            Self::Docx(..) => "docx",
        }
    }

    pub(super) fn prepare(
        self,
        document: &Parsed,
        directory: &Path,
        temporary: &BTreeMap<String, PathBuf>,
        renderer: SvgRenderer,
        cancellation: &Cancellation,
    ) -> Result<Vec<u8>, HtmlPublishError> {
        if cancellation.is_cancelled() {
            return Err(HtmlPublishError::Cancelled);
        }
        let mut images = Images {
            directory,
            temporary,
            renderer,
            cancellation,
            remaining: MAX_RESOURCE_BYTES,
            frozen: BTreeMap::new(),
        };
        let result = match self {
            Self::Pdf(page) => {
                let font = read_pdf_font().ok_or(HtmlPublishError::Io)?;
                render_pdf(
                    document,
                    page,
                    font,
                    MAX_RESOURCE_BYTES,
                    |destination| {
                        images
                            .png(destination)
                            .map(|(png, _, _)| png)
                            .map_err(|_| PdfExportError::Image)
                    },
                    || cancellation.is_cancelled(),
                )
                .map_err(|error| match error {
                    PdfExportError::Cancelled => HtmlPublishError::Cancelled,
                    PdfExportError::Budget => HtmlPublishError::Budget,
                    PdfExportError::Image => HtmlPublishError::Image,
                    _ => HtmlPublishError::Io,
                })
            }
            Self::Docx(options, colors) => std::thread::scope(|scope| {
                // docx-rs 的 OOXML 值在调试构建中占用较大的栈帧。不要在
                // macOS 的 GCD 工作线程栈上递归构建 Word 文档。
                std::thread::Builder::new()
                    .name("aline-docx-export".into())
                    .stack_size(32 * 1024 * 1024)
                    .spawn_scoped(scope, || {
                        render_docx_with_theme(
                            document,
                            options,
                            colors,
                            MAX_RESOURCE_BYTES,
                            &mut images,
                        )
                    })
                    .map_err(|_| HtmlPublishError::Io)?
                    .join()
                    .map_err(|_| HtmlPublishError::Io)?
                    .map_err(|error| match error {
                        DocxExportError::Budget => HtmlPublishError::Budget,
                        DocxExportError::Image if cancellation.is_cancelled() => {
                            HtmlPublishError::Cancelled
                        }
                        DocxExportError::Image => HtmlPublishError::Image,
                        _ => HtmlPublishError::Io,
                    })
            }),
        };
        if cancellation.is_cancelled() {
            return Err(HtmlPublishError::Cancelled);
        }
        result
    }
}

fn read_pdf_font() -> Option<Vec<u8>> {
    // V-02 取证使用的 macOS 系统字体，作为中英文导出的同一字形来源。
    const FONT: &str = "/System/Library/Fonts/Supplemental/Arial Unicode.ttf";
    const FONT_BUDGET: u64 = 32 * 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(FONT)
        .ok()?
        .take(FONT_BUDGET + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (u64::try_from(bytes.len()).ok()? <= FONT_BUDGET).then_some(bytes)
}
