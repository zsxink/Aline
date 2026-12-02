//! PDF 页盒和四个独立边距使用点表示，纸型保留规范原单位。

const POINTS_PER_MM: f32 = 72. / 25.4;

/// 支持的 PDF 纸型。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PdfPaper {
    /// 210 × 297 毫米。
    A4,
    /// 297 × 420 毫米。
    A3,
    /// 8.5 × 11 英寸。
    Letter,
    /// 8.5 × 14 英寸。
    Legal,
}

/// PDF 纸张方向。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PdfOrientation {
    /// 短边为宽。
    Portrait,
    /// 长边为宽。
    Landscape,
}

/// 独立输入的四边边距，单位为毫米。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfMargins {
    /// 上边距。
    pub top_mm: f32,
    /// 右边距。
    pub right_mm: f32,
    /// 下边距。
    pub bottom_mm: f32,
    /// 左边距。
    pub left_mm: f32,
}

/// 已验证的 PDF 页盒及其内容可用矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfPage {
    size: [f32; 2],
    content_origin: [f32; 2],
    content_size: [f32; 2],
}

impl PdfPage {
    /// 在排版前拒绝非有限、负数或占满页面的边距。
    pub fn new(paper: PdfPaper, orientation: PdfOrientation, margins: PdfMargins) -> Option<Self> {
        let [short, long] = match paper {
            PdfPaper::A4 => [210. * POINTS_PER_MM, 297. * POINTS_PER_MM],
            PdfPaper::A3 => [297. * POINTS_PER_MM, 420. * POINTS_PER_MM],
            PdfPaper::Letter => [612., 792.],
            PdfPaper::Legal => [612., 1008.],
        };
        let size = match orientation {
            PdfOrientation::Portrait => [short, long],
            PdfOrientation::Landscape => [long, short],
        };
        let [top, right, bottom, left] = [
            margins.top_mm,
            margins.right_mm,
            margins.bottom_mm,
            margins.left_mm,
        ]
        .map(|mm| mm * POINTS_PER_MM);
        if [top, right, bottom, left]
            .into_iter()
            .any(|edge| !edge.is_finite() || edge < 0.)
        {
            return None;
        }
        let content_size = [size[0] - left - right, size[1] - top - bottom];
        if content_size.into_iter().any(|edge| edge <= 0.) {
            return None;
        }
        Some(Self {
            size,
            content_origin: [left, top],
            content_size,
        })
    }

    /// 页面宽高，以 PDF 点为单位。
    pub const fn size(self) -> [f32; 2] {
        self.size
    }

    /// 从页面左上起算的内容起点，以 PDF 点为单位。
    pub const fn content_origin(self) -> [f32; 2] {
        self.content_origin
    }

    /// 在四边边距内的内容宽高，以 PDF 点为单位。
    pub const fn content_size(self) -> [f32; 2] {
        self.content_size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_orientation_keeps_physical_top_right_bottom_left_margins() -> Result<(), &'static str>
    {
        let margins = PdfMargins {
            top_mm: 11.,
            right_mm: 22.,
            bottom_mm: 33.,
            left_mm: 44.,
        };
        for paper in [
            PdfPaper::A4,
            PdfPaper::A3,
            PdfPaper::Letter,
            PdfPaper::Legal,
        ] {
            let paint = |orientation| PdfPage::new(paper, orientation, margins).ok_or("纸张参数");
            let portrait = paint(PdfOrientation::Portrait)?;
            let landscape = paint(PdfOrientation::Landscape)?;
            assert_eq!(portrait.size(), [landscape.size()[1], landscape.size()[0]]);
            for page in [portrait, landscape] {
                assert_eq!(
                    page.content_origin(),
                    [44. * POINTS_PER_MM, 11. * POINTS_PER_MM]
                );
                assert_eq!(
                    page.content_size(),
                    [
                        page.size()[0] - 44. * POINTS_PER_MM - 22. * POINTS_PER_MM,
                        page.size()[1] - 11. * POINTS_PER_MM - 33. * POINTS_PER_MM,
                    ]
                );
            }
        }
        Ok(())
    }
}
