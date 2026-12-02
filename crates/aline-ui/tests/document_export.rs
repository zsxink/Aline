//! 校验正文导出后端消费已解析的展示树及离线资源约束。

use aline_buffer::{TextBudget, TextSnapshot};
use aline_markdown::{ParseBudget, ParseConfig, parse};
use aline_plugin::document_export::{HtmlExportError, HtmlImageResolver, render_html};

struct LocalImages;

impl HtmlImageResolver for LocalImages {
    fn relative_path(&mut self, _: &str) -> Result<String, HtmlExportError> {
        Ok("assets/chart.png".into())
    }
}

#[test]
fn html_uses_document_semantics_and_keeps_user_markup_inert() -> Result<(), &'static str> {
    let source = "# 标题\n\n**粗体**与[外链](https://example.com)。\n\n| 左 | 右 |\n| --- | --- |\n| 甲 | 乙 |\n\n![图像](chart.png)\n\n<script>bad()</script>\n";
    let text = TextSnapshot::new(source.to_owned(), TextBudget::new(4096)).map_err(|_| "快照")?;
    let parsed = parse(&text, ParseConfig::m0(), ParseBudget::m0()).map_err(|_| "解析")?;
    let plain = render_html(&parsed, false, 4096, &mut LocalImages).map_err(|_| "HTML")?;
    assert!(plain.contains("<h1>标题</h1>"));
    assert!(plain.contains("<strong>粗体</strong>"));
    assert!(plain.contains("href=\"https://example.com\""));
    assert!(plain.contains("<table>"));
    assert!(plain.contains("<th>左</th>"));
    assert!(plain.contains("<td>甲</td>"));
    assert!(plain.contains("src=\"assets/chart.png\""));
    assert!(!plain.contains("<script"));
    assert!(!plain.contains("<style>"));
    let styled = render_html(&parsed, true, 4096, &mut LocalImages).map_err(|_| "带样式 HTML")?;
    assert!(styled.contains("<style>"));
    assert_eq!(
        render_html(&parsed, true, 64, &mut LocalImages),
        Err(HtmlExportError::Budget)
    );
    Ok(())
}
