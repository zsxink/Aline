//! 清单的身份、固定文件名称及资源引用检查。

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::ThemeFamily;

use super::{
    ThemeError, ThemeErrorKind as Kind, ThemeFile, ThemeMode, ThemeOrigin, child_pointer, json,
    schema,
};

const FILE: ThemeFile = ThemeFile::Manifest;
const MAX_FONTS: usize = 16;
const MAX_PATH_BYTES: usize = 255;
const MAX_PATH_SEGMENTS: usize = 16;

/// 包声明的静态字体及随附授权位置。格式和 face 验证由宿主完成。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThemeFont {
    path: String,
    family: String,
    license: String,
    license_file: String,
}

impl ThemeFont {
    /// 相对包根的字体路径。
    pub fn path(&self) -> &str {
        &self.path
    }

    /// 声明的字体规范家族名。
    pub fn family(&self) -> &str {
        &self.family
    }

    /// 声明的授权标识。
    pub fn license(&self) -> &str {
        &self.license
    }

    /// 相对包根的授权文本路径。
    pub fn license_file(&self) -> &str {
        &self.license_file
    }
}

/// 封闭校验过的包身份与资源引用。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThemeManifest {
    id: String,
    name: String,
    description: String,
    author: String,
    version: String,
    origin: ThemeOrigin,
    previews: [String; 3],
    fonts: Vec<ThemeFont>,
}

impl ThemeManifest {
    /// 稳定机器标识，不取决于作者声明的版本或显示名称。
    pub fn id(&self) -> &str {
        &self.id
    }

    /// 可重复的展示名称。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 介绍纯文本，空字符串表示缺省。
    pub fn description(&self) -> &str {
        &self.description
    }

    /// 作者自述，空字符串表示缺省。
    pub fn author(&self) -> &str {
        &self.author
    }

    /// 作者声明的资源版本。
    pub fn version(&self) -> &str {
        &self.version
    }

    /// 调用方提供并按保留标识核验的来源。
    pub const fn origin(&self) -> ThemeOrigin {
        self.origin
    }

    /// 指定模式的预览路径。
    pub fn preview(&self, mode: ThemeMode) -> &str {
        &self.previews[mode.index()]
    }

    /// 声明的独立静态字体资源。
    pub fn fonts(&self) -> &[ThemeFont] {
        &self.fonts
    }
}

pub(super) fn parse(
    bytes: &[u8],
    origin: ThemeOrigin,
    existing: bool,
) -> Result<ThemeManifest, ThemeError> {
    let manifest = json::parse(bytes, FILE)?;
    if required(&manifest, "schemaVersion", "")?.as_u64() != Some(1) {
        return Err(error("/schemaVersion", Kind::UnsupportedSchema));
    }
    close(
        &manifest,
        &[
            "schemaVersion",
            "id",
            "name",
            "description",
            "author",
            "version",
            "inherits",
            "files",
            "previews",
            "fonts",
        ],
        "",
    )?;
    let id = required_text(&manifest, "id", "")?;
    if id.len() > MAX_PATH_BYTES {
        return Err(error("/id", Kind::ResourceLimit));
    }
    if !valid_id(id) {
        return Err(error("/id", Kind::UnsupportedValue));
    }
    let matching_origin = match origin {
        ThemeOrigin::Installed => {
            ThemeFamily::parse(id).is_none() || (existing && id == ThemeFamily::Aline.token())
        }
        ThemeOrigin::Bundled(family) | ThemeOrigin::BuiltinCopy(family) => family.token() == id,
    };
    if !matching_origin {
        return Err(error("/id", Kind::IdConflict));
    }
    let name = required_text(&manifest, "name", "")?;
    let version = required_text(&manifest, "version", "")?;
    if !valid_version(version) {
        return Err(error("/version", Kind::UnsupportedValue));
    }
    if let Some(inherits) = manifest.get("inherits")
        && inherits
            .as_str()
            .ok_or_else(|| error("/inherits", Kind::InvalidType))?
            != "github"
    {
        return Err(error("/inherits", Kind::UnsupportedValue));
    }
    let files = object(required(&manifest, "files", "")?, "/files")?;
    close(files, &["markdown", "application", "highlight"], "/files")?;
    for (key, file) in [
        ("markdown", ThemeFile::Markdown),
        ("application", ThemeFile::Application),
        ("highlight", ThemeFile::Highlight),
    ] {
        if required_text(files, key, "/files")? != file.filename() {
            return Err(error(child_pointer("/files", key), Kind::InvalidResource));
        }
    }
    let previews = preview_paths(object(required(&manifest, "previews", "")?, "/previews")?)?;
    let fonts = manifest
        .get("fonts")
        .map_or_else(|| Ok(Vec::new()), fonts)?;
    Ok(ThemeManifest {
        id: id.to_owned(),
        name: name.to_owned(),
        description: optional_text(&manifest, "description", true)?.to_owned(),
        author: optional_text(&manifest, "author", false)?.to_owned(),
        version: version.to_owned(),
        origin,
        previews,
        fonts,
    })
}

fn preview_paths(previews: &Map<String, Value>) -> Result<[String; 3], ThemeError> {
    close(previews, &["light", "dark", "sepia"], "/previews")?;
    let mut paths = [String::new(), String::new(), String::new()];
    let mut seen = BTreeSet::new();
    for mode in ThemeMode::ALL {
        let pointer = child_pointer("/previews", mode.token());
        let path = required_text(previews, mode.token(), "/previews")?;
        validate_path(path, "previews/", &["png"], &pointer)?;
        if !path.ends_with(".png") {
            return Err(error(pointer, Kind::InvalidResource));
        }
        if !seen.insert(path.to_lowercase()) {
            return Err(error(pointer, Kind::DuplicateResource));
        }
        paths[mode.index()] = path.to_owned();
    }
    Ok(paths)
}

fn fonts(value: &Value) -> Result<Vec<ThemeFont>, ThemeError> {
    let fonts = value
        .as_array()
        .ok_or_else(|| error("/fonts", Kind::InvalidType))?;
    if fonts.len() > MAX_FONTS {
        return Err(error("/fonts", Kind::ResourceLimit));
    }
    let mut seen = BTreeSet::new();
    fonts
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let pointer = child_pointer("/fonts", &index.to_string());
            let font = object(entry, &pointer)?;
            close(
                font,
                &["path", "family", "license", "licenseFile"],
                &pointer,
            )?;
            let path = required_text(font, "path", &pointer)?;
            let family = required_text(font, "family", &pointer)?;
            let license = required_text(font, "license", &pointer)?;
            let license_file = required_text(font, "licenseFile", &pointer)?;
            let path_field = child_pointer(&pointer, "path");
            validate_path(path, "fonts/", &["ttf", "otf"], &path_field)?;
            validate_path(
                license_file,
                "licenses/",
                &["txt"],
                &child_pointer(&pointer, "licenseFile"),
            )?;
            if !schema::valid_family(family)
                || ["system-ui", "sans-serif", "monospace"]
                    .iter()
                    .any(|role| family.eq_ignore_ascii_case(role))
            {
                return Err(error(
                    child_pointer(&pointer, "family"),
                    Kind::UnsupportedValue,
                ));
            }
            if !seen.insert(path.to_lowercase()) {
                return Err(error(path_field, Kind::DuplicateResource));
            }
            Ok(ThemeFont {
                path: path.to_owned(),
                family: family.to_owned(),
                license: license.to_owned(),
                license_file: license_file.to_owned(),
            })
        })
        .collect()
}

fn validate_path(
    path: &str,
    prefix: &str,
    extensions: &[&str],
    pointer: &str,
) -> Result<(), ThemeError> {
    if path.len() > MAX_PATH_BYTES || path.split('/').count() > MAX_PATH_SEGMENTS {
        return Err(error(pointer, Kind::ResourceLimit));
    }
    if path.split('/').any(|segment| {
        segment.is_empty()
            || segment.ends_with([' ', '.'])
            || segment
                .chars()
                .any(|character| character.is_control() || matches!(character, ':' | '\\'))
            || reserved_device(segment)
    }) {
        return Err(error(pointer, Kind::UnsafePath));
    }
    let extension = path.rsplit_once('.').map(|(_, suffix)| suffix);
    if !path.starts_with(prefix)
        || !extension.is_some_and(|suffix| {
            extensions
                .iter()
                .any(|expected| expected.eq_ignore_ascii_case(suffix))
        })
    {
        return Err(error(pointer, Kind::InvalidResource));
    }
    Ok(())
}

fn reserved_device(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

fn valid_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        && !reserved_device(id)
}

pub(crate) fn valid_theme_id(id: &str) -> bool {
    id.len() <= MAX_PATH_BYTES && valid_id(id)
}

fn valid_version(version: &str) -> bool {
    let mut parts = version.split('.');
    parts
        .by_ref()
        .take(3)
        .filter(|part| {
            !part.is_empty()
                && (part.len() == 1 || !part.starts_with('0'))
                && part.bytes().all(|byte| byte.is_ascii_digit())
        })
        .count()
        == 3
        && parts.next().is_none()
}

fn object<'a>(value: &'a Value, pointer: &str) -> Result<&'a Map<String, Value>, ThemeError> {
    value
        .as_object()
        .ok_or_else(|| error(pointer, Kind::InvalidType))
}

fn close(object: &Map<String, Value>, allowed: &[&str], pointer: &str) -> Result<(), ThemeError> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(error(child_pointer(pointer, key), Kind::UnsupportedField));
    }
    Ok(())
}

fn required<'a>(
    object: &'a Map<String, Value>,
    field: &str,
    pointer: &str,
) -> Result<&'a Value, ThemeError> {
    object
        .get(field)
        .ok_or_else(|| error(child_pointer(pointer, field), Kind::MissingField))
}

fn required_text<'a>(
    object: &'a Map<String, Value>,
    field: &str,
    pointer: &str,
) -> Result<&'a str, ThemeError> {
    let value = required(object, field, pointer)?;
    let pointer = child_pointer(pointer, field);
    let text = value
        .as_str()
        .ok_or_else(|| error(&pointer, Kind::InvalidType))?;
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return Err(error(pointer, Kind::UnsupportedValue));
    }
    Ok(text)
}

fn optional_text<'a>(
    object: &'a Map<String, Value>,
    field: &str,
    allow_lines: bool,
) -> Result<&'a str, ThemeError> {
    let Some(value) = object.get(field) else {
        return Ok("");
    };
    let pointer = child_pointer("", field);
    let text = value
        .as_str()
        .ok_or_else(|| error(&pointer, Kind::InvalidType))?;
    if text.chars().any(|character| {
        character.is_control() && !(allow_lines && matches!(character, '\n' | '\r' | '\t'))
    }) {
        return Err(error(pointer, Kind::UnsupportedValue));
    }
    Ok(text)
}

fn error(pointer: impl Into<String>, kind: Kind) -> ThemeError {
    ThemeError::new(FILE, pointer, kind)
}
