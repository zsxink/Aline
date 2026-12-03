//! 模式继承与用户显式排版覆盖。

use serde_json::{Map, Value};

use super::{
    ThemeError, ThemeErrorKind as Kind, ThemeFile, ThemeMode, child_pointer, json, schema,
};

/// 同一职责和具体模式的有效样式。
#[derive(Clone, Debug)]
pub struct ThemeStyle(Map<String, Value>);

impl ThemeStyle {
    fn empty() -> Self {
        Self(Map::new())
    }

    /// 颜色转换为 0xRRGGBB，不含透明度。
    pub fn color(&self, path: &[&str]) -> Option<u32> {
        schema::rgb(self.text(path)?)
    }

    /// 有限数值，单位取决于字段约定。
    pub fn number(&self, path: &[&str]) -> Option<f64> {
        self.value(path)?.as_f64()
    }

    /// 返回整数值，供字重等固定枚举读取。
    pub fn integer(&self, path: &[&str]) -> Option<u64> {
        self.value(path)?.as_u64()
    }

    /// 布尔样式值。
    pub fn boolean(&self, path: &[&str]) -> Option<bool> {
        self.value(path)?.as_bool()
    }

    /// 字符串样式值，供对齐/图标枚举读取。
    pub fn text(&self, path: &[&str]) -> Option<&str> {
        self.value(path)?.as_str()
    }

    /// 按声明顺序读取字体回退列表。
    pub fn families(&self, path: &[&str]) -> impl Iterator<Item = &str> {
        self.value(path)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    }

    fn value(&self, path: &[&str]) -> Option<&Value> {
        let (first, remaining) = path.split_first()?;
        remaining
            .iter()
            .try_fold(self.0.get(*first)?, |value, key| {
                value.as_object()?.get(*key)
            })
    }
}

/// 同一包与模式解析出的三份独立样式。
#[derive(Clone, Debug)]
pub struct ThemeStyles {
    pub(super) markdown: ThemeStyle,
    pub(super) application: ThemeStyle,
    pub(super) highlight: ThemeStyle,
}

/// 正文排版字段：JSON 键名、调用方传入的覆盖值、取值范围校验函数。
type TypographyCheck<'a> = (&'a str, Option<f64>, fn(f64) -> bool);

impl ThemeStyles {
    /// 编辑器、正文和普通代码。
    pub const fn markdown(&self) -> &ThemeStyle {
        &self.markdown
    }

    /// 应用界面。
    pub const fn application(&self) -> &ThemeStyle {
        &self.application
    }

    /// 独立代码主题的表面颜色与语法颜色。
    pub const fn highlight(&self) -> &ThemeStyle {
        &self.highlight
    }

    /// 高亮启用时取独立样式的代码颜色。无高亮样式时取内容主题的普通代码颜色。
    pub fn code_color(&self, field: &str, independent: Option<&ThemeStyle>) -> Option<u32> {
        independent
            .unwrap_or(self.markdown())
            .color(&["codeBlock", field])
    }

    /// 语法类别无匹配时回退到同一份高亮样式的默认代码颜色。
    pub fn syntax_color(&self, category: &str) -> Option<u32> {
        self.highlight
            .color(&["syntax", category])
            .or_else(|| self.highlight.color(&["codeBlock", "color"]))
    }

    /// 写入当前有效样式的正文用户覆盖。传入缺省值时保留调用前的主题值。
    pub fn with_body_typography(
        mut self,
        size: Option<f64>,
        line_height: Option<f64>,
    ) -> Result<Self, ThemeError> {
        let typography = self
            .markdown
            .0
            .get_mut("typography")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| {
                ThemeError::new(ThemeFile::Markdown, "/typography", Kind::MissingField)
            })?;
        let checks: [TypographyCheck<'_>; 2] = [
            ("bodySize", size, schema::is_font_size),
            ("lineHeight", line_height, schema::is_line_height),
        ];
        for (name, number, valid) in checks {
            if let Some(number) = number {
                if !valid(number) {
                    return Err(ThemeError::new(
                        ThemeFile::Markdown,
                        child_pointer("/typography", name),
                        Kind::UnsupportedValue,
                    ));
                }
                typography.insert(name.to_owned(), Value::from(number));
            }
        }
        Ok(self)
    }

    pub(super) fn check_complete(&self, mode: ThemeMode) -> Result<(), ThemeError> {
        let pointer = child_pointer("/modes", mode.token());
        for (style, file) in [
            (&self.markdown, ThemeFile::Markdown),
            (&self.application, ThemeFile::Application),
            (&self.highlight, ThemeFile::Highlight),
        ] {
            schema::validate(&style.0, file, &pointer, true)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(super) struct Layers {
    common: ThemeStyle,
    modes: [ThemeStyle; 3],
}

impl Layers {
    pub(super) fn parse(bytes: &[u8], file: ThemeFile) -> Result<Self, ThemeError> {
        let mut root = json::parse(bytes, file)?;
        let common = match root.remove("common") {
            Some(common) => validate_layer(common, file, "/common")?,
            None => ThemeStyle::empty(),
        };
        let mut modes = ThemeMode::ALL.map(|_| ThemeStyle::empty());
        if let Some(value) = root.remove("modes") {
            let Value::Object(mut entries) = value else {
                return Err(ThemeError::new(file, "/modes", Kind::InvalidType));
            };
            for mode in ThemeMode::ALL {
                if let Some(layer) = entries.remove(mode.token()) {
                    let pointer = child_pointer("/modes", mode.token());
                    modes[mode.index()] = validate_layer(layer, file, &pointer)?;
                }
            }
            reject_unknown(&entries, file, "/modes")?;
        }
        reject_unknown(&root, file, "")?;
        Ok(Self { common, modes })
    }

    pub(super) fn resolve(&self, base: Option<&ThemeStyle>, mode: ThemeMode) -> ThemeStyle {
        let mut result = base.cloned().unwrap_or_else(ThemeStyle::empty);
        merge(&mut result.0, &self.common.0);
        merge(&mut result.0, &self.modes[mode.index()].0);
        result
    }
}

fn reject_unknown(
    entries: &Map<String, Value>,
    file: ThemeFile,
    pointer: &str,
) -> Result<(), ThemeError> {
    if let Some(key) = entries.keys().next() {
        return Err(ThemeError::new(
            file,
            child_pointer(pointer, key),
            Kind::UnsupportedField,
        ));
    }
    Ok(())
}

fn validate_layer(value: Value, file: ThemeFile, pointer: &str) -> Result<ThemeStyle, ThemeError> {
    let Value::Object(object) = value else {
        return Err(ThemeError::new(file, pointer, Kind::InvalidType));
    };
    schema::validate(&object, file, pointer, false)?;
    Ok(ThemeStyle(object))
}

fn merge(base: &mut Map<String, Value>, overlay: &Map<String, Value>) {
    for (key, value) in overlay {
        if let (Some(Value::Object(base)), Value::Object(overlay)) = (base.get_mut(key), value) {
            merge(base, overlay);
        } else {
            base.insert(key.clone(), value.clone());
        }
    }
}
