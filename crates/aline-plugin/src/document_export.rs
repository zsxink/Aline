//! 文档导出的独立格式参数，不持有窗口、源码或磁盘目标。

mod docx;
mod html;
mod pdf;
mod pdf_page;

pub use html::{HtmlExportError, HtmlImageResolver, render_html};
pub use pdf_page::{PdfMargins, PdfOrientation, PdfPage, PdfPaper};

pub use docx::{
    DocxCodeColors, DocxCodeStyle, DocxExportError, DocxImage, DocxImageResolver, DocxOptions,
    DocxTypography, render_docx, render_docx_with_theme,
};
pub use pdf::{PdfExportError, render_pdf};
