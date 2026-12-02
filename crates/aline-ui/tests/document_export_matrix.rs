//! 以生产后端生成 V-02 文件，供 PDFKit、Quick Look 与浏览器回读。

use std::{fs, io, path::PathBuf};

use aline_buffer::{TextBudget, TextSnapshot};
use aline_markdown::{ParseBudget, ParseConfig, parse};
use aline_plugin::document_export::{
    DocxCodeStyle, DocxExportError, DocxImage, DocxImageResolver, DocxOptions, DocxTypography,
    HtmlExportError, HtmlImageResolver, PdfMargins, PdfOrientation, PdfPage, PdfPaper, render_docx,
    render_html, render_pdf,
};

const SAMPLE: &str = include_str!("../../../scripts/fixtures/m4-export/sample.md");
const PNG: &[u8] = include_bytes!("../../../scripts/fixtures/m4-export/sample.png");

struct Images;
impl DocxImageResolver for Images {
    fn raster_image(&mut self, _: &str) -> Result<DocxImage, DocxExportError> {
        let dimensions = PNG.get(16..24).ok_or(DocxExportError::Image)?;
        let [a, b, c, d, e, f, g, h] =
            <[u8; 8]>::try_from(dimensions).map_err(|_| DocxExportError::Image)?;
        Ok(DocxImage::new(
            PNG.to_vec(),
            u32::from_be_bytes([a, b, c, d]),
            u32::from_be_bytes([e, f, g, h]),
        ))
    }
}

impl HtmlImageResolver for Images {
    fn relative_path(&mut self, _: &str) -> Result<String, HtmlExportError> {
        Ok("sample.png".to_owned())
    }
}

#[test]
#[ignore = "需要 macOS 系统字体和 ALINE_MATRIX_OUTPUT 输出目录"]
fn render_production_matrix() -> Result<(), Box<dyn std::error::Error>> {
    let directory = PathBuf::from(std::env::var("ALINE_MATRIX_OUTPUT")?);
    let parsed = parse(
        &TextSnapshot::new(SAMPLE.to_owned(), TextBudget::new(4096))?,
        ParseConfig::m0(),
        ParseBudget::m0(),
    )?;
    let result = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || -> Result<(), String> {
            let run = || -> Result<(), Box<dyn std::error::Error>> {
                let path = "/System/Library/Fonts/Supplemental/Arial Unicode.ttf";
                let font = fs::read(path)?;
                let budget = 64 * 1024 * 1024;
                for paper in [
                    PdfPaper::A4,
                    PdfPaper::A3,
                    PdfPaper::Letter,
                    PdfPaper::Legal,
                ] {
                    for orientation in [PdfOrientation::Portrait, PdfOrientation::Landscape] {
                        let page = PdfPage::new(
                            paper,
                            orientation,
                            PdfMargins {
                                top_mm: 16.,
                                right_mm: 23.,
                                bottom_mm: 30.,
                                left_mm: 39.,
                            },
                        )
                        .ok_or_else(|| io::Error::other("page"))?;
                        let bytes = render_pdf(
                            &parsed,
                            page,
                            font.clone(),
                            budget,
                            |_| Ok(PNG.to_vec()),
                            || false,
                        )
                        .map_err(|e| format!("{e:?}"))?;
                        fs::write(
                            directory.join(format!("{paper:?}-{orientation:?}.pdf")),
                            bytes,
                        )?;
                    }
                }
                for typography in [
                    DocxTypography::Document,
                    DocxTypography::Compact,
                    DocxTypography::Standard,
                ] {
                    for code_style in [
                        DocxCodeStyle::Theme,
                        DocxCodeStyle::Light,
                        DocxCodeStyle::Dark,
                        DocxCodeStyle::Plain,
                    ] {
                        for dark_appearance in [false, true] {
                            if dark_appearance && code_style != DocxCodeStyle::Theme {
                                continue;
                            }
                            let bytes = render_docx(
                                &parsed,
                                DocxOptions {
                                    typography,
                                    code_style,
                                    dark_appearance,
                                },
                                budget,
                                &mut Images,
                            )
                            .map_err(|e| format!("{e:?}"))?;
                            fs::write(
                                directory.join(format!(
                                    "{typography:?}-{code_style:?}-{dark_appearance}.docx"
                                )),
                                bytes,
                            )?;
                        }
                    }
                }
                for styled in [false, true] {
                    let html = render_html(&parsed, styled, budget, &mut Images)
                        .map_err(|e| format!("{e:?}"))?;
                    fs::write(directory.join(format!("styled-{styled}.html")), html)?;
                }
                fs::write(directory.join("sample.png"), PNG)?;
                Ok(())
            };
            run().map_err(|e| e.to_string())
        })?
        .join()
        .map_err(|_| io::Error::other("thread"))?;
    result?;
    Ok(())
}

const NESTED_IMAGES: &str = concat!(
    "*[![链接图](linked.png)](https://example.com)*\n\n",
    "- 文字 ![列表图](list.png) 文字\n\n",
    "| 内容 |\n| --- |\n| **![单元格图](cell.png)** |\n",
);

#[test]
fn docx_keeps_linked_and_nested_images() -> Result<(), Box<dyn std::error::Error>> {
    struct TrackingImages(Vec<String>);

    impl DocxImageResolver for TrackingImages {
        fn raster_image(&mut self, destination: &str) -> Result<DocxImage, DocxExportError> {
            self.0.push(destination.to_owned());
            Images.raster_image(destination)
        }
    }

    let result = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| -> Result<(), String> {
            let text = TextSnapshot::new(NESTED_IMAGES.to_owned(), TextBudget::new(4096))
                .map_err(|error| format!("{error:?}"))?;
            let parsed = parse(&text, ParseConfig::m0(), ParseBudget::m0())
                .map_err(|error| format!("{error:?}"))?;
            let mut images = TrackingImages(Vec::new());
            let bytes = render_docx(
                &parsed,
                DocxOptions {
                    typography: DocxTypography::Document,
                    code_style: DocxCodeStyle::Theme,
                    dark_appearance: false,
                },
                4 * 1024 * 1024,
                &mut images,
            )
            .map_err(|error| format!("{error:?}"))?;
            assert_eq!(images.0, ["linked.png", "list.png", "cell.png"]);
            assert!(
                bytes
                    .windows(b"word/media/".len())
                    .any(|entry| entry == b"word/media/")
            );
            Ok(())
        })?
        .join()
        .map_err(|_| io::Error::other("Word 导出线程提前退出"))?;
    result?;
    Ok(())
}

#[test]
#[cfg(target_os = "macos")]
fn pdf_keeps_linked_and_nested_images() -> Result<(), Box<dyn std::error::Error>> {
    let text = TextSnapshot::new(NESTED_IMAGES.to_owned(), TextBudget::new(4096))?;
    let parsed = parse(&text, ParseConfig::m0(), ParseBudget::m0())?;
    let font = fs::read("/System/Library/Fonts/Supplemental/Arial Unicode.ttf")?;
    let mut resolved = Vec::new();
    let page = PdfPage::new(
        PdfPaper::A4,
        PdfOrientation::Portrait,
        PdfMargins {
            top_mm: 18.,
            right_mm: 18.,
            bottom_mm: 18.,
            left_mm: 18.,
        },
    )
    .ok_or("无效页边距")?;
    let bytes = render_pdf(
        &parsed,
        page,
        font,
        4 * 1024 * 1024,
        |destination| {
            resolved.push(destination.to_owned());
            Ok(PNG.to_vec())
        },
        || false,
    )
    .map_err(|error| format!("{error:?}"))?;
    assert_eq!(resolved, ["linked.png", "list.png", "cell.png"]);
    assert!(bytes.starts_with(b"%PDF-"));
    Ok(())
}
