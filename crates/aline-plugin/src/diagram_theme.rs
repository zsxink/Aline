//! Mermaid 静态图表主题的封闭输入边界。

use mermaid_rs_renderer::Theme;
use serde_json::Value;

const MAX_STRING_BYTES: usize = 16 * 1024;

const NUMBERS: &[&str] = &[
    "font_size",
    "pie_title_text_size",
    "pie_section_text_size",
    "pie_legend_text_size",
    "pie_stroke_width",
    "pie_outer_stroke_width",
    "pie_opacity",
];

const COLORS: &[&str] = &[
    "primary_color",
    "primary_text_color",
    "primary_border_color",
    "line_color",
    "secondary_color",
    "tertiary_color",
    "edge_label_background",
    "cluster_background",
    "cluster_border",
    "background",
    "sequence_actor_fill",
    "sequence_actor_border",
    "sequence_actor_line",
    "sequence_note_fill",
    "sequence_note_border",
    "sequence_activation_fill",
    "sequence_activation_border",
    "text_color",
    "git_commit_label_color",
    "git_commit_label_background",
    "git_tag_label_color",
    "git_tag_label_background",
    "git_tag_label_border",
    "pie_title_text_color",
    "pie_section_text_color",
    "pie_legend_text_color",
    "pie_stroke_color",
    "pie_outer_stroke_color",
];

const PALETTES: &[(&str, usize)] = &[
    ("git_colors", 8),
    ("git_inv_colors", 8),
    ("git_branch_label_colors", 8),
    ("pie_colors", 12),
];

/// 主题文件拒绝原因，不保存用户字段值。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagramThemeError {
    /// 文件超出 V-06 的 JSON 字节上限。
    Size,
    /// JSON 结构、字段集合或字段值与静态主题契约不符。
    Invalid,
}

/// 已检查过所有字段的 Mermaid 主题。
pub struct DiagramTheme(Theme);

impl DiagramTheme {
    /// V-06 静态 JSON 文件的字节上限。
    pub const MAX_BYTES: usize = 1024 * 1024;

    /// 验证单份静态 JSON，成功后才可交给渲染器。
    pub fn parse(bytes: &[u8]) -> Result<Self, DiagramThemeError> {
        if bytes.len() > Self::MAX_BYTES {
            return Err(DiagramThemeError::Size);
        }
        let value: Value = serde_json::from_slice(bytes).map_err(|_| DiagramThemeError::Invalid)?;
        let entries = value.as_object().ok_or(DiagramThemeError::Invalid)?;
        if entries.len() != NUMBERS.len() + COLORS.len() + PALETTES.len() + 1
            || !entries.iter().all(|(name, value)| valid_field(name, value))
        {
            return Err(DiagramThemeError::Invalid);
        }
        // 从原始字节按后端的固定结构解码，保留重复字段的拒绝行为。
        let mut theme: Theme =
            serde_json::from_slice(bytes).map_err(|_| DiagramThemeError::Invalid)?;
        // 字体名可带配对引号；交给 SVG 后端前移除语法引号。
        theme.font_family = theme
            .font_family
            .split(',')
            .filter_map(font_name)
            .collect::<Vec<_>>()
            .join(", ");
        Ok(Self(theme))
    }

    /// 按已校验主题生成尚待宿主净化的 SVG。
    pub fn render_svg(&self, source: &str) -> Result<String, crate::render_asset::RenderError> {
        crate::render_asset::render_mermaid(source, self.0.clone())
    }
}

fn valid_field(name: &str, value: &Value) -> bool {
    if name == "font_family" {
        return value.as_str().is_some_and(valid_font);
    }
    if NUMBERS.contains(&name) {
        let bounds = match name {
            "pie_opacity" => 0.0..=1.0,
            "pie_stroke_width" | "pie_outer_stroke_width" => 0.0..=64.0,
            _ => 1.0..=256.0,
        };
        return value
            .as_f64()
            .is_some_and(|number| bounds.contains(&number));
    }
    if COLORS.contains(&name) {
        return value.as_str().is_some_and(valid_color);
    }
    PALETTES
        .iter()
        .find(|(field, _)| *field == name)
        .is_some_and(|(_, length)| {
            value.as_array().is_some_and(|entries| {
                entries.len() == *length
                    && entries
                        .iter()
                        .all(|entry| entry.as_str().is_some_and(valid_color))
            })
        })
}

fn valid_font(font: &str) -> bool {
    font.len() <= MAX_STRING_BYTES && font.split(',').all(|name| font_name(name).is_some())
}

fn font_name(value: &str) -> Option<&str> {
    let value = value.trim();
    let name = match value.as_bytes().first()? {
        b'\'' => value.strip_prefix('\'')?.strip_suffix('\'')?,
        b'"' => value.strip_prefix('"')?.strip_suffix('"')?,
        _ => value,
    };
    (!name.is_empty()
        && name
            .chars()
            .all(|letter| letter.is_alphanumeric() || matches!(letter, ' ' | '-' | '_' | '.')))
    .then_some(name)
}

fn valid_color(value: &str) -> bool {
    if value.len() > MAX_STRING_BYTES {
        return false;
    }
    let value = value.trim();
    if let Some(hex) = value.strip_prefix('#') {
        return (3..=8).contains(&hex.len()) && hex.bytes().all(|byte| byte.is_ascii_hexdigit());
    }
    if let Some((function, body)) = value.split_once('(') {
        return matches!(function, "rgb" | "rgba" | "hsl" | "hsla")
            && body.strip_suffix(')').is_some_and(|body| {
                body.bytes().any(|byte| byte.is_ascii_digit())
                    && body.bytes().all(|byte| {
                        byte.is_ascii_digit()
                            || matches!(byte, b' ' | b'.' | b',' | b'%' | b'-' | b'+' | b'/')
                    })
            });
    }
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_shape_accepts_builtin_and_refuses_unknown_missing_or_duplicate_fields()
    -> Result<(), serde_json::Error> {
        let theme = Theme::mermaid_default();
        let bytes = serde_json::to_vec(&theme)?;
        let validated = DiagramTheme::parse(&bytes);
        assert!(validated.is_ok());
        assert!(validated.is_ok_and(|theme| theme.0.primary_color == "#ECECFF"));
        let unknown = [b"{\"unknown\":true,".as_slice(), &bytes[1..]].concat();
        assert!(matches!(
            DiagramTheme::parse(&unknown),
            Err(DiagramThemeError::Invalid)
        ));
        let duplicate = [b"{\"font_size\":12,".as_slice(), &bytes[1..]].concat();
        assert!(matches!(
            DiagramTheme::parse(&duplicate),
            Err(DiagramThemeError::Invalid)
        ));
        assert!(matches!(
            DiagramTheme::parse(b"{}"),
            Err(DiagramThemeError::Invalid)
        ));
        Ok(())
    }

    #[test]
    fn invalid_numeric_values_fail_before_layout() -> Result<(), serde_json::Error> {
        let mut theme = serde_json::to_value(Theme::mermaid_default())?;
        for (field, number) in [
            ("font_size", -1000.0),
            ("font_size", 3.0e38),
            ("pie_legend_text_size", 0.0),
            ("pie_title_text_size", 257.0),
            ("pie_stroke_width", -1.0),
            ("pie_outer_stroke_width", 65.0),
            ("pie_opacity", 2.0),
        ] {
            let original = std::mem::replace(&mut theme[field], Value::from(number));
            let bytes = serde_json::to_vec(&theme)?;
            assert!(
                matches!(DiagramTheme::parse(&bytes), Err(DiagramThemeError::Invalid)),
                "{field}"
            );
            theme[field] = original;
        }
        Ok(())
    }

    #[test]
    fn values_that_can_escape_svg_attributes_are_refused() {
        for color in [
            "rgb(0,0,0)\" onload=\"x",
            "rgb(url(1))",
            "javascript:1",
            "<script>",
        ] {
            assert!(!valid_color(color));
        }
        for color in [
            "#abd",
            "transparent",
            "rgba(1, 2, 3, .5)",
            "hsl(180 50% 50%)",
        ] {
            assert!(valid_color(color));
        }
        assert!(valid_font("苹方, Arial, sans-serif"));
        assert!(valid_font(r#""STIX Two Math", sans-serif"#));
        assert!(!valid_font("Arial\" onload=\"x"));
        assert!(matches!(
            DiagramTheme::parse(&vec![b' '; DiagramTheme::MAX_BYTES + 1]),
            Err(DiagramThemeError::Size)
        ));
    }
}
