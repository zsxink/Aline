//! 正文图片入口：把 Markdown 目标转换为可渲染来源，并在解码前执行预算。
//!
//! 本模块只读候选本地文件与 `data:` 字节，不发网络请求、不创建 GPUI 对象。
//! 本地栅格保留路径身份及已检查的字节快照；SVG 返回安全解析后的字节。

use std::fmt;
#[cfg(not(target_os = "macos"))]
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::media::{
    ImageDimensions, MediaBudget, MediaError, MediaFormat, SourceKind, classify_source,
    decode_data_url, probe_image, sanitize_svg, sniff_format,
};

/// 通过入口校验的图片可渲染来源。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BodyImageSource {
    /// 本地栅格文件的来源路径。
    Local(PathBuf),
    /// 已验证并解码/净化的字节；SVG 与 `data:` 目标走这里。
    Bytes(Vec<u8>),
}

/// 通过入口校验的正文图片。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BodyImage {
    source: BodyImageSource,
    local_bytes: Vec<u8>,
    format: MediaFormat,
    dimensions: ImageDimensions,
    frames: u32,
}

impl BodyImage {
    /// 返回可渲染来源。
    pub fn source(&self) -> &BodyImageSource {
        &self.source
    }

    /// 消费图片描述，沿用预检的字节快照。
    #[cfg(target_os = "macos")]
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        match self.source {
            BodyImageSource::Bytes(bytes) => bytes,
            BodyImageSource::Local(_) => self.local_bytes,
        }
    }

    /// 返回按签名判定的格式。
    pub const fn format(&self) -> MediaFormat {
        self.format
    }

    /// 返回入口读出的固有尺寸。
    pub const fn dimensions(&self) -> ImageDimensions {
        self.dimensions
    }

    /// 返回解码帧数；动画 GIF/WebP 大于 1。
    pub const fn frames(&self) -> u32 {
        self.frames
    }
}

/// 正文图片被拒绝的原因；全部在解码或光栅化之前产生。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyImageError {
    /// 未注入预算，禁止解码。
    NoBudget,
    /// 远程目标；正文不发起网络请求。
    Remote,
    /// 非本地、非 `data:` 的目标。
    UnsupportedScheme,
    /// 本地文件读取失败。
    Io,
    /// 入口判定失败（格式、体积、像素、帧或解码上限）。
    Media(MediaError),
}

impl fmt::Display for BodyImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, formatter)
    }
}

impl std::error::Error for BodyImageError {}

/// 解析正文图片目标。
///
/// 未注入预算时立即拒绝，不读磁盘也不解码。相对路径以 `document_dir` 为基准；
/// `file:` URL 只接受空 authority 或 `localhost`。
pub fn resolve_body_image(
    destination: &str,
    document_dir: &Path,
    budget: Option<MediaBudget>,
) -> Result<BodyImage, BodyImageError> {
    let Some(budget) = budget else {
        return Err(BodyImageError::NoBudget);
    };
    match classify_source(destination) {
        SourceKind::Remote => Err(BodyImageError::Remote),
        SourceKind::Unsupported => Err(BodyImageError::UnsupportedScheme),
        SourceKind::DataUrl => {
            let bytes = decode_data_url(destination, budget).map_err(BodyImageError::Media)?;
            from_bytes(bytes, budget)
        }
        SourceKind::Local => {
            let path = local_path(destination, document_dir)?;
            from_local(path, budget)
        }
    }
}

/// 解析图片预览入口的本地路径。
///
/// 与 [`resolve_body_image`] 不同，这里的路径来自文件选择而不是 Markdown
/// 目标：不做百分号解码、不拼接文档目录，避免把文件名里的 `%` 当成转义。
/// 仍然先判预算，再读取受限字节；SVG 进一步净化。
pub fn resolve_local_image(
    path: &Path,
    budget: Option<MediaBudget>,
) -> Result<BodyImage, BodyImageError> {
    let Some(budget) = budget else {
        return Err(BodyImageError::NoBudget);
    };
    from_local(path.to_path_buf(), budget)
}

fn from_bytes(bytes: Vec<u8>, budget: MediaBudget) -> Result<BodyImage, BodyImageError> {
    let Some(format) = sniff_format(&bytes) else {
        return Err(BodyImageError::Media(MediaError::UnsupportedFormat));
    };
    if format == MediaFormat::Svg {
        let safe = sanitize_svg(&bytes, budget).map_err(BodyImageError::Media)?;
        return Ok(BodyImage {
            source: BodyImageSource::Bytes(safe.bytes().to_vec()),
            local_bytes: Vec::new(),
            format,
            dimensions: safe.dimensions(),
            frames: safe.frames(),
        });
    }
    let info = probe_image(&bytes, budget).map_err(BodyImageError::Media)?;
    Ok(BodyImage {
        source: BodyImageSource::Bytes(bytes),
        local_bytes: Vec::new(),
        format: info.format,
        dimensions: info.dimensions,
        frames: info.frames,
    })
}

fn from_local(path: PathBuf, budget: MediaBudget) -> Result<BodyImage, BodyImageError> {
    let bytes = read_image_bytes(&path, budget.max_source_bytes())?;
    let mut image = from_bytes(bytes, budget)?;
    if image.format != MediaFormat::Svg {
        let BodyImageSource::Bytes(bytes) = image.source else {
            return Err(BodyImageError::Io);
        };
        image.source = BodyImageSource::Local(path);
        image.local_bytes = bytes;
    }
    Ok(image)
}

/// 单次受限读取。校验和后续操作使用同一份字节。
pub(crate) fn read_image_bytes(path: &Path, limit: u64) -> Result<Vec<u8>, BodyImageError> {
    #[cfg(target_os = "macos")]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let fd = open(path, flags, Mode::empty()).map_err(|_| BodyImageError::Io)?;
        std::fs::File::from(fd)
    };
    #[cfg(not(target_os = "macos"))]
    let file = {
        if !std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
            return Err(BodyImageError::Io);
        }
        File::open(path).map_err(|_| BodyImageError::Io)?
    };
    let metadata = file.metadata().map_err(|_| BodyImageError::Io)?;
    if !metadata.is_file() {
        return Err(BodyImageError::Io);
    }
    let too_large = |actual| BodyImageError::Media(MediaError::SourceTooLarge { limit, actual });
    if metadata.len() > limit {
        return Err(too_large(metadata.len()));
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| BodyImageError::Io)?;
    let actual = u64::try_from(bytes.len()).map_err(|_| too_large(u64::MAX))?;
    if actual > limit {
        return Err(too_large(actual));
    }
    Ok(bytes)
}

/// 解析本地图片目标的绝对路径，不读磁盘。
///
/// 右键菜单需要在不解码、不发起请求的前提下确定文件位置；远程目标返回
/// [`BodyImageError::Remote`]，`data:` 与非本地协议返回
/// [`BodyImageError::UnsupportedScheme`]。路径规则与 [`resolve_body_image`]
/// 共用同一实现。
pub fn local_destination_path(
    destination: &str,
    document_dir: &Path,
) -> Result<PathBuf, BodyImageError> {
    match classify_source(destination) {
        SourceKind::Local => local_path(destination, document_dir),
        SourceKind::Remote => Err(BodyImageError::Remote),
        SourceKind::DataUrl | SourceKind::Unsupported => Err(BodyImageError::UnsupportedScheme),
    }
}

fn local_path(destination: &str, document_dir: &Path) -> Result<PathBuf, BodyImageError> {
    let trimmed = destination.trim();
    let lower = trimmed.to_ascii_lowercase();
    let raw = if lower.starts_with("file:") {
        file_url_path(&trimmed["file:".len()..])?
    } else {
        trimmed.to_owned()
    };
    let decoded = percent_decode(&raw).ok_or(BodyImageError::UnsupportedScheme)?;
    let path = Path::new(&decoded);
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        document_dir.join(path)
    })
}

/// `file:` 之后的路径：只接受空 authority 或 `localhost`，不接受远程主机。
fn file_url_path(rest: &str) -> Result<String, BodyImageError> {
    let Some(after) = rest.strip_prefix("//") else {
        return Ok(rest.to_owned());
    };
    let (authority, path) = match after.find('/') {
        Some(slash) => (&after[..slash], &after[slash..]),
        None => (after, ""),
    };
    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        return Err(BodyImageError::UnsupportedScheme);
    }
    Ok(path.to_owned())
}

/// 解码 Markdown 目标里的百分号转义；非法转义或非 UTF-8 返回 `None`。
fn percent_decode(input: &str) -> Option<String> {
    if !input.contains('%') {
        return Some(input.to_owned());
    }
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(*bytes.get(index + 1)?)?;
            let low = hex(*bytes.get(index + 2)?)?;
            output.push((high << 4) | low);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).ok()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_destination_resolves_against_the_document_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let path = local_destination_path("images/a.png", Path::new("/docs"))?;
        assert_eq!(path, PathBuf::from("/docs/images/a.png"));
        Ok(())
    }

    #[test]
    fn absolute_and_file_url_destinations_resolve_to_the_same_style_of_path()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            local_destination_path("/pictures/a.png", Path::new("/docs"))?,
            PathBuf::from("/pictures/a.png")
        );
        assert_eq!(
            local_destination_path("file://localhost/pictures/a%20b.png", Path::new("/docs"))?,
            PathBuf::from("/pictures/a b.png")
        );
        assert_eq!(
            local_destination_path("file:/pictures/a.png", Path::new("/docs"))?,
            PathBuf::from("/pictures/a.png")
        );
        Ok(())
    }

    #[test]
    fn non_local_destinations_are_rejected() {
        assert_eq!(
            local_destination_path("https://example.test/a.png", Path::new("/docs")),
            Err(BodyImageError::Remote)
        );
        assert_eq!(
            local_destination_path("file://other.test/a.png", Path::new("/docs")),
            Err(BodyImageError::UnsupportedScheme)
        );
        assert_eq!(
            local_destination_path("data:image/png;base64,AAAA", Path::new("/docs")),
            Err(BodyImageError::UnsupportedScheme)
        );
    }
}
