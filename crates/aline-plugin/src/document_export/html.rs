//! 由展示树生成独立 HTML，源码中的标签与外部资源不直接进入输出。

use aline_markdown::{Parsed, PresentationKind, PresentationNode, is_allowed_link};

const STYLE: &str = "body{max-width:54rem;margin:2rem auto;padding:0 1rem;font:16px/1.6 system-ui}pre{white-space:pre-wrap;background:#f6f8fa;padding:1rem}table{border-collapse:collapse}td,th{border:1px solid #d1d9e0;padding:.25rem .6rem}blockquote{margin-left:0;border-left:.2rem solid #d1d9e0;padding-left:1rem}img{max-width:100%;height:auto}";

/// 受控 HTML 生成失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HtmlExportError {
    /// 输出超过调用方给定的 UTF-8 字节上限。
    Budget,
    /// 展示范围无法从同一快照读取。
    InvalidProjection,
    /// 图像缺失，或解析结果不是允许的离线引用。
    Image,
}

/// 由宿主提供已经确认会随产物本地解析的静态图像路径。
pub trait HtmlImageResolver {
    /// 返回相对于 HTML 文件的离线引用。
    fn relative_path(&mut self, destination: &str) -> Result<String, HtmlExportError>;
}

/// 从已解析的同一版本生成完整 HTML。路径复制/核验由宿主的输出事务负责。
pub fn render_html(
    parsed: &Parsed,
    styled: bool,
    budget: usize,
    resolver: &mut impl HtmlImageResolver,
) -> Result<String, HtmlExportError> {
    let mut output = HtmlWriter {
        text: String::new(),
        budget,
    };
    output.write("<!DOCTYPE html><html><head><meta charset=\"utf-8\">")?;
    if styled {
        output.write("<style>")?;
        output.write(STYLE)?;
        output.write("</style>")?;
    }
    output.write("</head><body>")?;
    for node in parsed.presentation() {
        render_node(
            node,
            parsed.projection().drawn_text(),
            &mut output,
            resolver,
            false,
        )?;
    }
    output.write("</body></html>")?;
    Ok(output.text)
}

struct HtmlWriter {
    text: String,
    budget: usize,
}

impl HtmlWriter {
    fn write(&mut self, text: &str) -> Result<(), HtmlExportError> {
        if text.len() > self.budget.saturating_sub(self.text.len()) {
            return Err(HtmlExportError::Budget);
        }
        self.text.push_str(text);
        Ok(())
    }

    fn escaped(&mut self, value: &str) -> Result<(), HtmlExportError> {
        let mut start = 0;
        for (offset, character) in value.char_indices() {
            let replacement = match character {
                '&' => "&amp;",
                '<' => "&lt;",
                '>' => "&gt;",
                '"' => "&quot;",
                '\'' => "&#39;",
                _ => continue,
            };
            self.write(&value[start..offset])?;
            self.write(replacement)?;
            start = offset + character.len_utf8();
        }
        self.write(&value[start..])
    }
}

fn render_node(
    node: &PresentationNode,
    drawn: &str,
    output: &mut HtmlWriter,
    resolver: &mut impl HtmlImageResolver,
    table_heading: bool,
) -> Result<(), HtmlExportError> {
    use PresentationKind as Kind;

    let text = || {
        drawn
            .get(node.drawn_range().byte_range())
            .ok_or(HtmlExportError::InvalidProjection)
    };
    let (open, close) = match node.kind() {
        Kind::Paragraph => ("<p>", "</p>"),
        Kind::Heading { level } => match level {
            1 => ("<h1>", "</h1>"),
            2 => ("<h2>", "</h2>"),
            3 => ("<h3>", "</h3>"),
            4 => ("<h4>", "</h4>"),
            5 => ("<h5>", "</h5>"),
            _ => ("<h6>", "</h6>"),
        },
        Kind::BlockQuote { .. } => ("<blockquote>", "</blockquote>"),
        Kind::List { start: None } => ("<ul>", "</ul>"),
        Kind::List { start: Some(start) } => {
            output.write(&format!("<ol start=\"{start}\">"))?;
            ("", "</ol>")
        }
        Kind::Item => ("<li>", "</li>"),
        Kind::Emphasis => ("<em>", "</em>"),
        Kind::Strong => ("<strong>", "</strong>"),
        Kind::Strikethrough => ("<del>", "</del>"),
        Kind::CodeBlock { .. } => ("<pre><code>", "</code></pre>"),
        Kind::Code => ("<code>", "</code>"),
        Kind::Table { .. } => ("<table>", "</table>"),
        Kind::TableHead => ("<thead><tr>", "</tr></thead>"),
        Kind::TableRow => ("<tr>", "</tr>"),
        Kind::TableCell if table_heading => ("<th>", "</th>"),
        Kind::TableCell => ("<td>", "</td>"),
        Kind::Link { destination } if is_allowed_link(destination) => {
            output.write("<a href=\"")?;
            output.escaped(destination)?;
            ("\">", "</a>")
        }
        Kind::Link { .. } => ("", ""),
        Kind::Image { destination } => {
            let path = resolver.relative_path(destination)?;
            if !offline_path(&path) {
                return Err(HtmlExportError::Image);
            }
            output.write("<img src=\"")?;
            output.escaped(&path)?;
            output.write("\" alt=\"")?;
            output.escaped(text()?)?;
            return output.write("\">");
        }
        Kind::SoftBreak => return output.write("\n"),
        Kind::HardBreak => return output.write("<br>"),
        Kind::Rule => return output.write("<hr>"),
        Kind::TaskMarker { checked } => {
            return output.write(if *checked { "☑ " } else { "☐ " });
        }
        Kind::FootnoteDefinition | Kind::FrontMatter | Kind::Toc => return Ok(()),
        Kind::DisplayMath | Kind::Raw => ("<pre>", "</pre>"),
        Kind::Text
        | Kind::Html
        | Kind::HtmlBlock
        | Kind::InlineMath
        | Kind::FootnoteReference
        | Kind::Unsupported => return output.escaped(text()?),
    };
    output.write(open)?;
    if node.children().is_empty() {
        output.escaped(text()?)?;
    } else {
        for child in node.children() {
            render_node(
                child,
                drawn,
                output,
                resolver,
                table_heading || matches!(node.kind(), Kind::TableHead),
            )?;
        }
    }
    output.write(close)
}

fn offline_path(path: &str) -> bool {
    !path.is_empty()
        && path.trim() == path
        && !path.starts_with('/')
        && !path.contains([':', '\\', '?', '#', '%'])
        && !path.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_user_text_and_counts_expansion_against_html_budget() -> Result<(), HtmlExportError> {
        let mut output = HtmlWriter {
            text: String::new(),
            budget: 32,
        };
        output.escaped("中<&\"")?;
        assert_eq!(output.text, "中&lt;&amp;&quot;");
        assert_eq!(
            output.write("以后一段很长的文字"),
            Err(HtmlExportError::Budget)
        );
        Ok(())
    }

    #[test]
    fn only_local_relative_image_references_are_publishable() {
        assert!(offline_path("assets/图 1.png"));
        for invalid in [
            "https://a.example/x",
            "/absolute",
            "//host/file",
            " //host/file",
            "data:image/png",
            "%2f%2fhost/file",
            "a\\b.png",
            "a.png\n",
            "",
        ] {
            assert!(!offline_path(invalid), "{invalid}");
        }
    }
}
