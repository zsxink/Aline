//! 外部打开输入的归一化：命令行参数、系统本地文件 URL 与拖放路径。
//!
//! 只做路径解析与校验，不打开文档、不占用身份；去重后的绝对路径交给打开
//! 路由，再由身份注册表按文件身份合并别名。

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// 归一化后的外部打开输入。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OpenInputs {
    accepted: Vec<PathBuf>,
    rejected: Vec<RejectedOpenInput>,
}

impl OpenInputs {
    /// 校验通过且去重后的绝对路径，保持首次出现顺序。
    pub fn accepted(&self) -> &[PathBuf] {
        &self.accepted
    }

    /// 被拒绝的输入及原因。
    pub fn rejected(&self) -> &[RejectedOpenInput] {
        &self.rejected
    }
}

/// 一条被拒绝的外部打开输入。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RejectedOpenInput {
    input: OsString,
    error: OpenInputError,
}

impl RejectedOpenInput {
    /// 原始输入。
    pub fn input(&self) -> &OsStr {
        &self.input
    }

    /// 拒绝原因。
    pub const fn error(&self) -> OpenInputError {
        self.error
    }
}

/// 外部打开输入的失败分类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenInputError {
    /// 输入为空。
    EmptyPath,
    /// 路径含 NUL 等不可用内容。
    InvalidPath,
    /// 相对路径没有可用的绝对调用方目录。
    InvalidCwd,
    /// 非 file 方案的 URL。
    UnsupportedUrl,
    /// file URL 指向非本机主机。
    RemoteHost,
    /// file URL 形式非法。
    InvalidUrl,
    /// 百分号解码后不是 UTF-8。
    InvalidUtf8Url,
    /// 路径不存在。
    Missing,
    /// 路径存在但不是普通文件。
    NotAFile,
    /// 没有读取元数据的权限。
    PermissionDenied,
    /// 其它 I/O 失败。
    Io(io::ErrorKind),
}

impl fmt::Display for OpenInputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPath => formatter.write_str("打开路径为空"),
            Self::InvalidPath => formatter.write_str("打开路径无效"),
            Self::InvalidCwd => formatter.write_str("调用方目录不是绝对路径"),
            Self::UnsupportedUrl => formatter.write_str("不支持的 URL 方案"),
            Self::RemoteHost => formatter.write_str("file URL 指向非本机主机"),
            Self::InvalidUrl => formatter.write_str("file URL 形式非法"),
            Self::InvalidUtf8Url => formatter.write_str("file URL 不是有效 UTF-8"),
            Self::Missing => formatter.write_str("文件不存在"),
            Self::NotAFile => formatter.write_str("路径不是普通文件"),
            Self::PermissionDenied => formatter.write_str("没有读取权限"),
            Self::Io(kind) => write!(formatter, "打开输入解析失败: {kind:?}"),
        }
    }
}

impl std::error::Error for OpenInputError {}

/// 解析并校验外部打开输入；相对路径按 `cwd` 解析，结果去重且保持顺序。
pub fn resolve_open_inputs(inputs: &[OsString], cwd: &Path) -> OpenInputs {
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    for input in inputs {
        match resolve_one(input, cwd) {
            Ok(path) => {
                if !accepted.contains(&path) {
                    accepted.push(path);
                }
            }
            Err(error) => rejected.push(RejectedOpenInput {
                input: input.clone(),
                error,
            }),
        }
    }
    OpenInputs { accepted, rejected }
}

fn resolve_one(input: &OsStr, cwd: &Path) -> Result<PathBuf, OpenInputError> {
    let path = match input.to_str() {
        Some(text) if is_file_url(text) => file_url_to_path(text)?,
        Some(text) if scheme_of(text).is_some() => return Err(OpenInputError::UnsupportedUrl),
        _ => PathBuf::from(input),
    };
    if path.as_os_str().is_empty() {
        return Err(OpenInputError::EmptyPath);
    }
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(OpenInputError::InvalidPath);
    }
    let absolute = if path.is_absolute() {
        path
    } else {
        if !cwd.is_absolute() {
            return Err(OpenInputError::InvalidCwd);
        }
        cwd.join(path)
    };
    let normalized = normalize_lexically(&absolute);
    match fs::metadata(&normalized) {
        Ok(metadata) if metadata.is_file() => Ok(normalized),
        Ok(_) => Err(OpenInputError::NotAFile),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(OpenInputError::Missing),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            Err(OpenInputError::PermissionDenied)
        }
        Err(error) => Err(OpenInputError::Io(error.kind())),
    }
}

fn is_file_url(text: &str) -> bool {
    text.get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
}

fn scheme_of(text: &str) -> Option<&str> {
    let (scheme, _) = text.split_once(':')?;
    let mut characters = scheme.chars();
    if !characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
    {
        return None;
    }
    characters
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.'))
        .then_some(scheme)
}

fn file_url_to_path(text: &str) -> Result<PathBuf, OpenInputError> {
    let rest = &text[5..];
    let path_text = if let Some(after) = rest.strip_prefix("//") {
        if after.starts_with('/') {
            after
        } else {
            let (host, _) = after.split_once('/').ok_or(OpenInputError::InvalidUrl)?;
            if !host.eq_ignore_ascii_case("localhost") {
                return Err(OpenInputError::RemoteHost);
            }
            &after[host.len()..]
        }
    } else if rest.starts_with('/') {
        rest
    } else {
        return Err(OpenInputError::InvalidUrl);
    };
    if path_text.contains('?') || path_text.contains('#') || !path_text.starts_with('/') {
        return Err(OpenInputError::InvalidUrl);
    }
    let decoded = percent_decode(path_text)?;
    let decoded = String::from_utf8(decoded).map_err(|_| OpenInputError::InvalidUtf8Url)?;
    Ok(PathBuf::from(decoded))
}

fn percent_decode(input: &str) -> Result<Vec<u8>, OpenInputError> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = bytes.get(index + 1).copied().and_then(hex_value);
            let low = bytes.get(index + 2).copied().and_then(hex_value);
            let value = high
                .zip(low)
                .map(|(high, low)| high * 16 + low)
                .ok_or(OpenInputError::InvalidUrl)?;
            decoded.push(value);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Ok(decoded)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::ffi::{OsStr, OsString};
    use std::fs;

    use crate::workspace::test_support::TempWorkspace;

    use super::{OpenInputError, RejectedOpenInput, resolve_open_inputs};

    fn strings(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn errors(rejected: &[RejectedOpenInput]) -> Vec<OpenInputError> {
        rejected.iter().map(|rejected| rejected.error()).collect()
    }

    #[test]
    fn resolves_relative_paths_against_the_caller_directory() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("open-relative")?;
        fs::write(workspace.join("note.md"), b"x")?;
        let inputs = strings(&["note.md", "./note.md"]);
        let resolved = resolve_open_inputs(&inputs, workspace.path());
        assert_eq!(resolved.accepted(), [workspace.join("note.md")].as_slice());
        assert!(resolved.rejected().is_empty());
        Ok(())
    }

    #[test]
    fn accepts_spaces_and_chinese_paths_in_urls_and_plain_arguments() -> Result<(), Box<dyn Error>>
    {
        let workspace = TempWorkspace::create("open-cjk")?;
        let name = "我的 笔记.md";
        let file = workspace.join(name);
        fs::write(&file, b"x")?;
        let url = format!(
            "file://{}/%E6%88%91%E7%9A%84%20%E7%AC%94%E8%AE%B0.md",
            workspace.path().display()
        );
        let inputs = vec![OsString::from(name), OsString::from(url)];
        let resolved = resolve_open_inputs(&inputs, workspace.path());
        assert_eq!(resolved.accepted(), [file.clone()].as_slice());
        assert!(resolved.rejected().is_empty());
        Ok(())
    }

    #[test]
    fn decodes_file_url_forms() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("open-url")?;
        let file = workspace.join("note.md");
        fs::write(&file, b"x")?;
        let absolute = file.display().to_string();
        let urls = [
            format!("file://{absolute}"),
            format!("file://localhost{absolute}"),
            format!("file:{absolute}"),
        ];
        for url in urls {
            let resolved = resolve_open_inputs(&[OsString::from(url.clone())], workspace.path());
            assert_eq!(resolved.accepted(), [file.clone()].as_slice(), "URL {url}");
            assert!(resolved.rejected().is_empty(), "URL {url}");
        }
        Ok(())
    }

    #[test]
    fn rejects_non_file_urls_remote_hosts_and_malformed_escapes() {
        let inputs = strings(&[
            "https://example.com/a.md",
            "file://server/share/a.md",
            "file:relative.md",
            "file:///tmp/bad%2.md",
            "file:///tmp/bad%FF.md",
        ]);
        let resolved = resolve_open_inputs(&inputs, std::path::Path::new("/tmp"));
        assert!(resolved.accepted().is_empty());
        assert_eq!(
            errors(resolved.rejected()),
            [
                OpenInputError::UnsupportedUrl,
                OpenInputError::RemoteHost,
                OpenInputError::InvalidUrl,
                OpenInputError::InvalidUrl,
                OpenInputError::InvalidUtf8Url,
            ]
        );
    }

    #[test]
    fn rejects_empty_missing_directory_and_nul_inputs() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("open-invalid")?;
        fs::create_dir(workspace.join("dir"))?;
        let nested_nul = OsString::from("bad\0name.md");
        let inputs = vec![
            OsString::new(),
            OsString::from("absent.md"),
            OsString::from("dir"),
            nested_nul,
        ];
        let resolved = resolve_open_inputs(&inputs, workspace.path());
        assert!(resolved.accepted().is_empty());
        assert_eq!(
            errors(resolved.rejected()),
            [
                OpenInputError::EmptyPath,
                OpenInputError::Missing,
                OpenInputError::NotAFile,
                OpenInputError::InvalidPath,
            ]
        );
        assert_eq!(resolved.rejected()[0].input(), OsStr::new(""));
        Ok(())
    }

    #[test]
    fn multiple_inputs_keep_order_and_drop_repeated_paths() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("open-multi")?;
        fs::write(workspace.join("a.md"), b"a")?;
        fs::write(workspace.join("b.md"), b"b")?;
        let absolute = workspace.join("a.md").display().to_string();
        let inputs = vec![
            OsString::from("b.md"),
            OsString::from(absolute),
            OsString::from("a.md"),
            OsString::from("missing.md"),
            OsString::from("b.md"),
        ];
        let resolved = resolve_open_inputs(&inputs, workspace.path());
        assert_eq!(
            resolved.accepted(),
            [workspace.join("b.md"), workspace.join("a.md")].as_slice()
        );
        assert_eq!(errors(resolved.rejected()), [OpenInputError::Missing]);
        Ok(())
    }
}
