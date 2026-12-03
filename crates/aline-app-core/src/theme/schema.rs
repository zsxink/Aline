//! 三份样式的精确字段集。每份只继承同职责文件。

use serde_json::{Map, Value};

use super::{ThemeError, ThemeErrorKind as Kind, ThemeFile, child_pointer};

#[derive(Clone, Copy)]
enum Rule {
    Object(&'static [Fields]),
    Color,
    Families,
    Positive,
    NonNegative,
    /// 字号（px），冻结值 8~96；未经金样。
    FontSize,
    /// 行高倍数，冻结值 1.0~3.0；未经金样。
    LineHeight,
    /// 间距、外距、内距（px），冻结值 0~512；未经金样。
    Spacing,
    Opacity,
    Weight,
    Align,
    Icon,
    Boolean,
}

// 对应当前渲染器的数值保护边界；未被下列冻结范围覆盖的字段（圆角、描边宽度）沿用。
const MAX_LAYOUT_NUMBER: f64 = 1024.0;

// 视觉范围冻结值（M4）。**冻结值，未经金样**：端点与越界样本只证明校验行为，
// 不证明端点处的视觉可用，仍由 V-04/V-09 验证。
const FONT_SIZE_RANGE: (f64, f64) = (8.0, 96.0);
const LINE_HEIGHT_RANGE: (f64, f64) = (1.0, 3.0);
const SPACING_RANGE: (f64, f64) = (0.0, 512.0);

pub(super) fn is_positive_layout_number(number: f64) -> bool {
    (f64::from(f32::MIN_POSITIVE)..=MAX_LAYOUT_NUMBER).contains(&number)
}

/// 字号（px）是否在冻结范围内；NaN 与无穷一律拒绝。
pub(super) fn is_font_size(number: f64) -> bool {
    (FONT_SIZE_RANGE.0..=FONT_SIZE_RANGE.1).contains(&number)
}

/// 行高倍数是否在冻结范围内。
pub(super) fn is_line_height(number: f64) -> bool {
    (LINE_HEIGHT_RANGE.0..=LINE_HEIGHT_RANGE.1).contains(&number)
}

/// 间距、外距、内距（px）是否在冻结范围内。
pub(super) fn is_spacing(number: f64) -> bool {
    (SPACING_RANGE.0..=SPACING_RANGE.1).contains(&number)
}

#[derive(Clone, Copy)]
struct Fields(&'static [&'static str], Rule);

use Rule::{
    Align, Boolean, Color, Families, FontSize, Icon, LineHeight, NonNegative, Object, Opacity,
    Positive, Spacing, Weight,
};

const COLOR: &[Fields] = &[Fields(&["color"], Color)];
const BLOCK: &[Fields] = &[Fields(&["color", "background", "border"], Color)];
const CODE_COLORS: Fields = Fields(
    &[
        "background",
        "color",
        "border",
        "lineNumberColor",
        "lineNumberBackground",
    ],
    Color,
);
const HEADING: &[Fields] = &[
    Fields(&["families"], Families),
    Fields(&["size"], FontSize),
    Fields(&["lineHeight"], LineHeight),
    Fields(&["weight"], Weight),
    Fields(&["color"], Color),
    Fields(&["align"], Align),
    Fields(&["marginBefore", "marginAfter"], Spacing),
];
const MARKDOWN: &[Fields] = &[
    Fields(
        &["colors"],
        Object(&[Fields(
            &[
                "background",
                "body",
                "muted",
                "marker",
                "selection",
                "caret",
                "error",
                "errorBackground",
            ],
            Color,
        )]),
    ),
    Fields(
        &["typography"],
        Object(&[
            Fields(&["bodyFamilies", "codeFamilies"], Families),
            Fields(&["bodySize", "sourceSize"], FontSize),
            Fields(&["lineHeight", "sourceLineHeight"], LineHeight),
            Fields(&["bodyWeight"], Weight),
            Fields(&["bodyAlign"], Align),
        ]),
    ),
    Fields(
        &["headings"],
        Object(&[Fields(
            &["h1", "h2", "h3", "h4", "h5", "h6"],
            Object(HEADING),
        )]),
    ),
    Fields(
        &["spacing"],
        Object(&[Fields(
            &[
                "paragraphAfter",
                "listItemGap",
                "blockBefore",
                "blockAfter",
                "quotePadding",
            ],
            Spacing,
        )]),
    ),
    Fields(
        &["inline"],
        Object(&[
            Fields(
                &["strong"],
                Object(&[Fields(&["weight"], Weight), Fields(&["color"], Color)]),
            ),
            Fields(&["emphasis", "strike"], Object(COLOR)),
            Fields(
                &["link"],
                Object(&[Fields(&["color"], Color), Fields(&["underline"], Boolean)]),
            ),
            Fields(
                &["codeSpan"],
                Object(&[
                    Fields(&["background", "color"], Color),
                    Fields(&["radius"], NonNegative),
                ]),
            ),
        ]),
    ),
    Fields(&["list"], Object(&[Fields(&["markerColor"], Color)])),
    Fields(
        &["blockquote"],
        Object(&[Fields(
            &["color", "background", "border", "lineColor"],
            Color,
        )]),
    ),
    Fields(
        &["task"],
        Object(&[Fields(&["color", "background", "border", "accent"], Color)]),
    ),
    Fields(&["rule"], Object(COLOR)),
    Fields(&["image"], Object(&[Fields(&["border"], Color)])),
    Fields(
        &["callout"],
        Object(&[Fields(
            &["note", "tip", "important", "warning", "caution"],
            Object(BLOCK),
        )]),
    ),
    Fields(&["readOnlyBlock", "formula"], Object(BLOCK)),
    Fields(
        &["codeBlock"],
        Object(&[
            CODE_COLORS,
            Fields(&["radius"], NonNegative),
            Fields(&["paddingX", "paddingY"], Spacing),
            Fields(&["fontSize"], FontSize),
            Fields(&["lineHeight"], LineHeight),
        ]),
    ),
    Fields(
        &["table"],
        Object(&[
            Fields(
                &[
                    "headerBackground",
                    "headerColor",
                    "cellBackground",
                    "alternateBackground",
                    "border",
                ],
                Color,
            ),
            Fields(&["headerWeight"], Weight),
            Fields(&["zebra"], Boolean),
            Fields(&["cellPaddingX", "cellPaddingY"], Spacing),
            Fields(&["rowLineHeight"], LineHeight),
        ]),
    ),
];
const HIGHLIGHT: &[Fields] = &[
    Fields(&["codeBlock"], Object(&[CODE_COLORS])),
    Fields(
        &["syntax"],
        Object(&[Fields(
            &[
                "comment",
                "keyword",
                "string",
                "number",
                "function",
                "type",
                "operator",
                "punctuation",
                "tag",
                "attribute",
                "variable",
                "macro",
                "inserted",
                "deleted",
            ],
            Color,
        )]),
    ),
];
const APPLICATION: &[Fields] = &[
    Fields(
        &["typography"],
        Object(&[
            Fields(&["uiFamilies"], Families),
            Fields(&["uiSize"], FontSize),
            Fields(&["uiWeight"], Weight),
        ]),
    ),
    Fields(
        &["colors"],
        Object(&[Fields(
            &[
                "window",
                "surface",
                "sidebar",
                "toolbar",
                "tabBar",
                "statusBar",
                "menu",
                "input",
                "text",
                "muted",
                "accent",
                "border",
                "selection",
                "hover",
                "focus",
                "danger",
            ],
            Color,
        )]),
    ),
    Fields(
        &["window"],
        Object(&[Fields(&["backgroundOpacity"], Opacity)]),
    ),
    Fields(
        &["icons"],
        Object(&[
            Fields(&["style"], Icon),
            Fields(&["strokeWidth"], Positive),
            Fields(
                &["default", "muted", "accent", "active", "disabled", "danger"],
                Color,
            ),
        ]),
    ),
    Fields(
        &["fileTree"],
        Object(&[Fields(
            &[
                "folderClosed",
                "folderOpen",
                "markdownFile",
                "imageFile",
                "otherFile",
            ],
            Object(&[Fields(&["style"], Icon), Fields(&["color"], Color)]),
        )]),
    ),
];

pub(super) fn validate(
    object: &Map<String, Value>,
    file: ThemeFile,
    pointer: &str,
    required: bool,
) -> Result<(), ThemeError> {
    let schema = match file {
        ThemeFile::Markdown => MARKDOWN,
        ThemeFile::Application => APPLICATION,
        ThemeFile::Highlight => HIGHLIGHT,
        ThemeFile::Manifest => return Err(ThemeError::new(file, pointer, Kind::InvalidType)),
    };
    walk(object, schema, file, pointer, required)
}

fn walk(
    object: &Map<String, Value>,
    schema: &[Fields],
    file: ThemeFile,
    pointer: &str,
    required: bool,
) -> Result<(), ThemeError> {
    for (key, value) in object {
        let field = child_pointer(pointer, key);
        let rule = schema
            .iter()
            .find(|group| group.0.contains(&key.as_str()))
            .ok_or_else(|| ThemeError::new(file, &field, Kind::UnsupportedField))?
            .1;
        if let Object(child) = rule {
            let child_object = value
                .as_object()
                .ok_or_else(|| ThemeError::new(file, &field, Kind::InvalidType))?;
            walk(child_object, child, file, &field, required)?;
        } else {
            validate_value(value, rule).map_err(|kind| ThemeError::new(file, field, kind))?;
        }
    }
    if required {
        for field in schema.iter().flat_map(|group| group.0) {
            if !object.contains_key(*field) {
                return Err(ThemeError::new(
                    file,
                    child_pointer(pointer, field),
                    Kind::MissingField,
                ));
            }
        }
    }
    Ok(())
}

fn validate_value(value: &Value, rule: Rule) -> Result<(), Kind> {
    let valid = match rule {
        Color => value
            .as_str()
            .ok_or(Kind::InvalidType)
            .map(|text| rgb(text).is_some())?,
        Families => {
            let families = value.as_array().ok_or(Kind::InvalidType)?;
            !families.is_empty()
                && families
                    .iter()
                    .all(|family| family.as_str().is_some_and(valid_family))
        }
        Positive | NonNegative | FontSize | LineHeight | Spacing | Opacity => {
            let number = value.as_f64().ok_or(Kind::InvalidType)?;
            match rule {
                Positive => is_positive_layout_number(number),
                NonNegative => number == 0.0 || is_positive_layout_number(number),
                FontSize => is_font_size(number),
                LineHeight => is_line_height(number),
                Spacing => is_spacing(number),
                _ => (0.0..=1.0).contains(&number),
            }
        }
        Weight => matches!(
            value.as_u64(),
            Some(100 | 200 | 300 | 400 | 500 | 600 | 700 | 800 | 900)
        ),
        Align => matches!(
            value.as_str().ok_or(Kind::InvalidType)?,
            "left" | "center" | "right" | "justify"
        ),
        Icon => matches!(
            value.as_str().ok_or(Kind::InvalidType)?,
            "outline" | "filled"
        ),
        Boolean => return value.as_bool().map(|_| ()).ok_or(Kind::InvalidType),
        Object(_) => return Err(Kind::InvalidType),
    };
    if valid {
        Ok(())
    } else {
        Err(Kind::UnsupportedValue)
    }
}

pub(super) fn rgb(text: &str) -> Option<u32> {
    let rgb = text.strip_prefix('#')?;
    if rgb.len() != 6 || !rgb.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(rgb, 16).ok()
}

pub(super) fn valid_family(text: &str) -> bool {
    !text.trim().is_empty()
        && !text.chars().any(|character| {
            character.is_control()
                || matches!(
                    character,
                    ',' | '(' | ')' | '"' | '\'' | '{' | '}' | ';' | ':' | '/' | '\\'
                )
        })
}
