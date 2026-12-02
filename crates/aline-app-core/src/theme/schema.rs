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
    Opacity,
    Weight,
    Align,
    Icon,
    Boolean,
}

#[derive(Clone, Copy)]
struct Fields(&'static [&'static str], Rule);

use Rule::{Align, Boolean, Color, Families, Icon, NonNegative, Object, Opacity, Positive, Weight};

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
    Fields(&["size", "lineHeight"], Positive),
    Fields(&["weight"], Weight),
    Fields(&["color"], Color),
    Fields(&["align"], Align),
    Fields(&["marginBefore", "marginAfter"], NonNegative),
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
            Fields(
                &["bodySize", "sourceSize", "lineHeight", "sourceLineHeight"],
                Positive,
            ),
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
            NonNegative,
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
            Fields(&["radius", "paddingX", "paddingY"], NonNegative),
            Fields(&["fontSize", "lineHeight"], Positive),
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
            Fields(&["cellPaddingX", "cellPaddingY"], NonNegative),
            Fields(&["rowLineHeight"], Positive),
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
            Fields(&["uiSize"], Positive),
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
        Positive | NonNegative | Opacity => {
            let number = value.as_f64().ok_or(Kind::InvalidType)?;
            number.is_finite()
                && match rule {
                    Positive => number > 0.0,
                    NonNegative => number >= 0.0,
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
