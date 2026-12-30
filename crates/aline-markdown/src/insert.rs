//! 弹窗插入的 Markdown 构件：转义、空文字回退与目标校验。
//!
//! 构件只生成源码文本，不判断文档状态；链接插入只拒绝空目标与未许可
//! scheme，相对路径和裸路径照常写入。链接**打开**的协议判定见
//! [`link_verdict`](crate::link_verdict)，两者语义不同。

use crate::{LinkVerdict, link_verdict};

/// 插入构件的种类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InlineMarkupKind {
    /// 链接 `[文字](目标)`。
    Link,
    /// 图片 `![替代文字](目标)`。
    Image,
}

/// 插入目标被拒绝的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InsertRejection {
    /// 目标为空或纯空白。
    EmptyDestination,
    /// 链接目标带未许可 scheme。
    UnsupportedScheme,
    /// 目标包含换行或 NUL。
    LineBreak,
}

impl InsertRejection {
    /// 冻结的界面反馈文案键。
    pub const fn message_key(self) -> &'static str {
        match self {
            Self::EmptyDestination => "insert.rejected.empty",
            Self::UnsupportedScheme => "insert.rejected.scheme",
            Self::LineBreak => "insert.rejected.line_break",
        }
    }
}

/// 生成插入用的 Markdown 源码。
///
/// 目标先做首尾裁剪；空文字回退为目标本身。文字中的 `\`、`[`、`]` 转义，
/// 换行折叠为单个空格。目标含空格、括号、尖括号或反斜杠时改用尖括号形式，
/// 并转义其中的 `\`、`<`、`>`。图片目标不做协议判定，由正文图片入口和
/// 右键能力矩阵表达可用性。
pub fn inline_markup(
    kind: InlineMarkupKind,
    text: &str,
    destination: &str,
) -> Result<String, InsertRejection> {
    let destination = destination.trim();
    validate_destination(kind, destination)?;
    let label = flatten(text);
    let label = if label.is_empty() {
        destination.to_owned()
    } else {
        label
    };
    let mut markup = String::new();
    markup.push_str(if kind == InlineMarkupKind::Link {
        "["
    } else {
        "!["
    });
    escape_label(&label, &mut markup);
    markup.push_str("](");
    format_destination(destination, &mut markup);
    markup.push(')');
    Ok(markup)
}

/// 折叠换行并裁剪；空结果表示回退目标。
fn flatten(text: &str) -> String {
    let mut output = String::new();
    for character in text.trim().chars() {
        if matches!(character, '\r' | '\n') {
            if !output.ends_with(' ') {
                output.push(' ');
            }
        } else {
            output.push(character);
        }
    }
    output.trim().to_owned()
}

fn escape_label(label: &str, output: &mut String) {
    for character in label.chars() {
        if matches!(character, '\\' | '[' | ']') {
            output.push('\\');
        }
        output.push(character);
    }
}

fn format_destination(destination: &str, output: &mut String) {
    if !destination
        .chars()
        .any(|character| matches!(character, ' ' | '\t' | '(' | ')' | '<' | '>' | '\\'))
    {
        output.push_str(destination);
        return;
    }
    output.push('<');
    for character in destination.chars() {
        if matches!(character, '\\' | '<' | '>') {
            output.push('\\');
        }
        output.push(character);
    }
    output.push('>');
}

/// 解析器已确认的行内链接或图片。仅替换用户修改的字段，保留原标签语法、空白和标题。
#[derive(Clone, Debug)]
pub struct InlineTarget {
    kind: InlineMarkupKind,
    source: aline_buffer::SrcRange,
    raw: String,
    label: String,
    destination: String,
    label_bytes: std::ops::Range<usize>,
    target_bytes: std::ops::Range<usize>,
}

impl InlineTarget {
    /// 只接受同一快照中完整落在对象内的选区。引用式链接的定义不在对象内，不能在此改写。
    pub fn at(
        parsed: &crate::Parsed,
        selection: &aline_buffer::SrcRange,
        kind: InlineMarkupKind,
    ) -> Option<Self> {
        use crate::PresentationKind::{Image, Link};
        let selected = parsed.snapshot().validate_range(selection).ok()?;
        let mut nodes = parsed.presentation();
        let mut found = None;
        while let Some(node) = nodes.iter().find(|node| {
            let bytes = node.source_range().byte_range();
            bytes.start < selected.start && selected.end < bytes.end
        }) {
            nodes = node.children();
            match (node.kind(), kind) {
                (Link { destination }, InlineMarkupKind::Link)
                | (Image { destination }, InlineMarkupKind::Image) => {
                    found = Some((node, destination))
                }
                _ => {}
            }
        }
        let (node, destination) = found?;
        let source = node.source_range().clone();
        let raw = parsed
            .snapshot()
            .slice(&source, aline_buffer::TextBudget::new(source.len_bytes()))
            .ok()?
            .into_owned();
        let prefix = if kind == InlineMarkupKind::Link {
            "["
        } else {
            "!["
        };
        let body = raw.strip_prefix(prefix)?.strip_suffix(')')?;
        let label = parsed
            .projection()
            .drawn_text()
            .get(node.drawn_range().byte_range())?;
        // 只接受可与解析目标逐字核对的唯一切分。标签内的嵌套图片不能充当外层地址。
        let mut candidates = body.match_indices("](").filter_map(|(end, _)| {
            let tail = body.get(end + 2..)?.trim_start();
            let target = if tail.starts_with('<') {
                tail.strip_prefix('<')?
                    .strip_prefix(destination.as_str())?
                    .strip_prefix('>')?
            } else {
                tail.strip_prefix(destination.as_str())?
            };
            if !target.is_empty() && !target.starts_with(char::is_whitespace) {
                return None;
            }
            let start = raw.len() - 1 - tail.len();
            Some((
                prefix.len()..prefix.len() + end,
                start..raw.len() - 1 - target.len(),
            ))
        });
        let (label_bytes, target_bytes) = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        Some(Self {
            kind,
            source,
            raw,
            label: label.to_owned(),
            destination: destination.clone(),
            label_bytes,
            target_bytes,
        })
    }

    /// 目标原文所在的文档范围。
    pub fn source(&self) -> &aline_buffer::SrcRange {
        &self.source
    }

    /// 弹窗显示的可见文字与解析后地址。
    pub fn fields(&self) -> (&str, &str) {
        (&self.label, &self.destination)
    }

    /// 沿用插入时的协议限制和转义规则，未修改字段直接保留原字节。
    pub fn updated(&self, label: &str, destination: &str) -> Result<String, InsertRejection> {
        validate_destination(self.kind, destination.trim())?;
        let mut raw = self.raw.clone();
        if destination != self.destination {
            let mut target = String::new();
            format_destination(destination.trim(), &mut target);
            raw.replace_range(self.target_bytes.clone(), &target);
        }
        if label != self.label {
            let mut text = String::new();
            escape_label(&flatten(label), &mut text);
            raw.replace_range(self.label_bytes.clone(), &text);
        }
        Ok(raw)
    }
}

fn validate_destination(kind: InlineMarkupKind, destination: &str) -> Result<(), InsertRejection> {
    if destination.is_empty() {
        return Err(InsertRejection::EmptyDestination);
    }
    if destination.contains(['\r', '\n', '\0']) {
        return Err(InsertRejection::LineBreak);
    }
    if kind == InlineMarkupKind::Link && link_verdict(destination) == LinkVerdict::UnsupportedScheme
    {
        return Err(InsertRejection::UnsupportedScheme);
    }
    Ok(())
}
