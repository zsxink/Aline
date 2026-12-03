//! 锁定后端的单次 SVG 计算。由宿主提供隔离执行与资源限制，不读取文件或发布资产。

use latex_rust::{Color, MathFont, SvgOptions, latex_to_svg};
use mermaid_rs_renderer::{RenderOptions, Theme, render_strict};

/// 子进程可执行的派生计算。主题配置只允许调用方选择已知内置主题。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetRenderer {
    /// TeX 公式。
    Formula,
    /// 深色背景上的 TeX 公式，使用亮色默认字形。
    FormulaLightInk,
    /// Mermaid 图表。
    Mermaid(BuiltinDiagramTheme),
}

/// Mermaid 后端内置主题。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BuiltinDiagramTheme {
    /// 默认浅色。
    Light,
    /// 默认深色。
    Dark,
}

/// 计算失败类别，不携带源码或第三方诊断。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenderError {
    /// 内嵌公式字体无法初始化。
    Font,
    /// 后端拒绝输入。
    Input,
}

/// 计算一份 SVG。耗时限制与 SVG 净化归宿主，返回值尚不可直接显示。
pub fn render_svg(renderer: AssetRenderer, source: &str) -> Result<String, RenderError> {
    match renderer {
        AssetRenderer::Formula => render_formula_svg(source, [0, 0, 0]),
        AssetRenderer::FormulaLightInk => render_formula_svg(source, [255, 255, 255]),
        AssetRenderer::Mermaid(theme) => {
            let theme = match theme {
                BuiltinDiagramTheme::Light => Theme::mermaid_default(),
                BuiltinDiagramTheme::Dark => Theme::dark(),
            };
            render_mermaid(source, theme)
        }
    }
}

/// 用已解析的 RGB 默认墨色计算公式 SVG，保留公式内显式颜色。
/// 耗时限制与 SVG 净化归宿主。
pub fn render_formula_svg(
    source: &str,
    [red, green, blue]: [u8; 3],
) -> Result<String, RenderError> {
    let font = MathFont::stix_two_math().map_err(|_| RenderError::Font)?;
    let mut options = SvgOptions::new();
    options.color = Color::rgb(red, green, blue);
    latex_to_svg(source, &font, &options).map_err(|_| RenderError::Input)
}

pub(crate) fn render_mermaid(source: &str, theme: Theme) -> Result<String, RenderError> {
    render_strict(
        source,
        RenderOptions {
            theme,
            ..RenderOptions::default()
        },
    )
    .map_err(|_| RenderError::Input)
}
