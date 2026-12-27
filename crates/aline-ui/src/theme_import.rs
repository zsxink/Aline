//! 已解压主题包的封闭资源验证。验证结果仍需经过字体准备及磁盘发布。

#[cfg(target_os = "macos")]
mod builtin_copy;
#[cfg(target_os = "macos")]
pub(crate) use builtin_copy::ensure_builtin_copy;
pub mod diagnostic;
#[cfg(target_os = "macos")]
mod discovery;
mod font;
#[cfg(target_os = "macos")]
mod install;
#[cfg(target_os = "macos")]
pub use discovery::{
    ThemeDirectoryStatus, ThemeDiscoveryError, read_theme_directory, scan_theme_directory,
};
#[cfg(target_os = "macos")]
pub(crate) use install::prepare_install_root;
#[cfg(target_os = "macos")]
pub use install::{
    ThemeInstallError, ThemeInstallOutcome, ThemeRecoveryOutcome, quarantine_pending_theme,
    theme_install_pending,
};

#[cfg(target_os = "macos")]
mod registry;
#[cfg(target_os = "macos")]
pub use registry::ThemeRegistry;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aline_app_core::theme::{ThemeDocuments, ThemeError, ThemeMode, ThemeOrigin, ThemePackage};
use aline_plugin::theme_archive::{ThemeArchive, ThemeArchiveError};
use gpui::{Image, ImageFormat, RenderImage, SvgRenderer};
use icu_normalizer::{ComposingNormalizer, DecomposingNormalizer};
use unicase::UniCase;

use crate::media::{MediaBudget, MediaFormat, probe_image};

const MIB: usize = 1024 * 1024;
const PREVIEW_LIMIT: MediaBudget =
    MediaBudget::new(8 * 1024 * 1024, 2048 * 2048, 48 * 1024 * 1024, 1);
const TIME_LIMIT: Duration = Duration::from_secs(5);
const DECODE_LIMIT: Duration = Duration::from_secs(1);

/// 只生成跨平台碰撞比较键，原始名称仍用于清单和磁盘验证。
fn theme_path_key(path: &str) -> Option<String> {
    let nfc = ComposingNormalizer::new_nfc();
    // 分解后再折叠，防止组合符号被折叠成字母后固定在错误的位置。
    let nfd = DecomposingNormalizer::new_nfd();
    let folded = UniCase::unicode(nfd.normalize(path)).to_folded_case();
    // 完整折叠会展开部分字符，重新组合可统一等价的折叠结果。
    Some(nfc.normalize(&folded).into_owned())
}

/// 主题候选的失败类别。
#[derive(Debug)]
pub enum ThemeImportError {
    /// ZIP 结构、路径或压缩不符合契约。
    Archive(ThemeArchiveError),
    /// 主题配置字段或包身份不合法。
    Configuration(ThemeError),
    /// 包根、文件集合或资源引用不相符。
    Resources {
        /// 包内相对路径。
        path: String,
    },
    /// 预览不是可完整解码的静态 PNG。
    Preview {
        /// 包内相对路径。
        path: String,
    },
    /// 字体格式或授权文件无效。
    Font {
        /// 包内相对路径。
        path: String,
    },
    /// 主题候选超过容量或耗时上限。
    Budget,
    /// 调用方取消校验。
    Cancelled,
}

impl ThemeImportError {
    /// 为尚无位置的失败补上包内相对路径。
    ///
    /// 路径只来自包内结构，不含宿主绝对路径。
    pub fn with_path(self, path: impl Into<String>) -> Self {
        let path = path.into();
        match self {
            Self::Resources { .. } => Self::Resources { path },
            Self::Preview { .. } => Self::Preview { path },
            Self::Font { .. } => Self::Font { path },
            other => other,
        }
    }
}

/// 已核对的主题归档，尚未激活字体或发布到磁盘。
#[derive(Debug)]
pub struct ThemeImportCandidate {
    package: ThemePackage,
    archive: ThemeArchive,
}

impl ThemeImportCandidate {
    /// 有界读取归档，校验配置、资源、静态预览、字体与授权。
    ///
    /// 接受的字体仍须经过宿主隔离激活，才可发布候选。
    pub fn validate(
        bytes: &[u8],
        renderer: &SvgRenderer,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, ThemeImportError> {
        let start = Instant::now();
        let check = || {
            if cancelled() {
                Err(ThemeImportError::Cancelled)
            } else if start.elapsed() >= TIME_LIMIT {
                Err(ThemeImportError::Budget)
            } else {
                Ok(())
            }
        };
        check()?;
        let archive = ThemeArchive::read(bytes, theme_path_key, || check().is_err())
            .map_err(|error| check().err().unwrap_or(ThemeImportError::Archive(error)))?;
        let package = validate_files(
            archive.files(),
            archive.root_name(),
            |documents| ThemePackage::parse(documents, ThemeOrigin::Installed),
            renderer,
            &check,
        )?;
        Ok(Self { package, archive })
    }

    /// 已通过配置校验的包。
    pub const fn package(&self) -> &ThemePackage {
        &self.package
    }

    /// 将候选交给宿主进行字体准备和提交。
    pub fn into_parts(self) -> (ThemePackage, ThemeArchive) {
        (self.package, self.archive)
    }
}

fn validate_files(
    files: &BTreeMap<String, Vec<u8>>,
    root_name: Option<&str>,
    parse: impl FnOnce(ThemeDocuments<'_>) -> Result<ThemePackage, ThemeError>,
    renderer: &SvgRenderer,
    check: &impl Fn() -> Result<(), ThemeImportError>,
) -> Result<ThemePackage, ThemeImportError> {
    let resource = |path: &str| {
        files
            .get(path)
            .map(Vec::as_slice)
            .ok_or_else(|| ThemeImportError::Resources {
                path: path.to_owned(),
            })
    };
    let package = parse(ThemeDocuments {
        manifest: resource("theme.json")?,
        markdown: resource("markdown.json")?,
        application: resource("application.json")?,
        highlight: resource("highlight.json")?,
    })
    .map_err(ThemeImportError::Configuration)?;
    let manifest = package.manifest();
    if let Some(root) = root_name
        && root != manifest.id()
    {
        return Err(ThemeImportError::Resources {
            path: root.to_owned(),
        });
    }
    let mut declared = BTreeSet::from([
        "theme.json",
        "markdown.json",
        "application.json",
        "highlight.json",
    ]);
    for mode in ThemeMode::ALL {
        declared.insert(manifest.preview(mode));
    }
    for font in manifest.fonts() {
        declared.insert(font.path());
        declared.insert(font.license_file());
    }
    if !files
        .keys()
        .map(String::as_str)
        .eq(declared.iter().copied())
    {
        return Err(ThemeImportError::Resources {
            path: unmatched_path(files, &declared),
        });
    }
    font::validate_fonts(manifest.fonts(), resource, check)?;
    let mut preview_total = 0;
    for mode in ThemeMode::ALL {
        check()?;
        let path = manifest.preview(mode);
        let preview = resource(path)?;
        preview_total += preview.len();
        if preview_total > 24 * MIB {
            return Err(ThemeImportError::Budget);
        }
        decode_theme_preview(preview, path, renderer).map_err(|error| error.with_path(path))?;
    }
    check()?;
    Ok(package)
}

/// 找出文件集合与清单声明的第一处差异，供诊断定位到包内相对路径。
fn unmatched_path(files: &BTreeMap<String, Vec<u8>>, declared: &BTreeSet<&str>) -> String {
    for path in declared {
        if !files.contains_key(*path) {
            return (*path).to_owned();
        }
    }
    files
        .keys()
        .find(|path| !declared.contains(path.as_str()))
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn decode_theme_preview(
    bytes: &[u8],
    path: &str,
    renderer: &SvgRenderer,
) -> Result<Arc<RenderImage>, ThemeImportError> {
    let preview = || ThemeImportError::Preview {
        path: path.to_owned(),
    };
    let info = probe_image(bytes, PREVIEW_LIMIT).map_err(|_| preview())?;
    if info.format != MediaFormat::Png || !static_png(bytes) {
        return Err(preview());
    }
    let start = Instant::now();
    let image = Image::from_bytes(ImageFormat::Png, bytes.to_vec())
        .to_image_data(renderer.clone())
        .map_err(|_| preview())?;
    if start.elapsed() >= DECODE_LIMIT {
        return Err(ThemeImportError::Budget);
    }
    if image.frame_count() != 1 {
        return Err(preview());
    }
    Ok(image)
}

fn static_png(bytes: &[u8]) -> bool {
    let Some(mut rest) = bytes.get(8..) else {
        return false;
    };
    while let [a, b, c, d, tag_a, tag_b, tag_c, tag_d, ..] = rest {
        let tag = [*tag_a, *tag_b, *tag_c, *tag_d];
        let Some(end) = usize::try_from(u32::from_be_bytes([*a, *b, *c, *d]))
            .ok()
            .and_then(|length| length.checked_add(12))
        else {
            return false;
        };
        let Some(after) = rest.get(end..) else {
            return false;
        };
        match &tag {
            b"acTL" | b"fcTL" | b"fdAT" => return false,
            b"IEND" => return end == 12 && after.is_empty(),
            _ => rest = after,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{SvgRenderer, ThemeImportError, decode_theme_preview};

    #[test]
    fn path_key_uses_canonical_caseless_matching() {
        for (left, right, equal) in [
            ("fonts/café.ttf", "fonts/cafe\u{0301}.ttf", true),
            ("fonts/Straße.ttf", "fonts/STRASSE.ttf", true),
            ("fonts/Σ.ttf", "fonts/ς.ttf", true),
            ("fonts/ΐ.ttf", "fonts/Ϊ\u{0301}.ttf", true),
            ("fonts/ᾀ\u{0302}.ttf", "fonts/ἀ\u{0302}ι.ttf", true),
            ("fonts/ﬀ.ttf", "fonts/FF.ttf", true),
            ("fonts/İ.ttf", "fonts/i\u{0307}.ttf", true),
            ("fonts/İ.ttf", "fonts/i.ttf", false),
            ("fonts/甲.ttf", "fonts/乙.ttf", false),
            ("fonts/Ａ.ttf", "fonts/A.ttf", false),
            ("licenses/Café.txt", "fonts/Café.txt", false),
        ] {
            let left_key = super::theme_path_key(left);
            let right_key = super::theme_path_key(right);
            assert!(left_key.is_some() && right_key.is_some());
            assert_eq!(left_key == right_key, equal, "{left} / {right}");
        }
    }

    #[test]
    fn archive_refuses_unicode_equivalent_original_names() {
        let renderer = SvgRenderer::new(Arc::new(()));
        for bytes in [
            include_bytes!("../../../scripts/fixtures/m4-v04-v06/unicode-collision.zip").as_slice(),
            include_bytes!("../../../scripts/fixtures/m4-v04-v06/unicode-fold-collision.zip")
                .as_slice(),
            include_bytes!("../../../scripts/fixtures/m4-v04-v06/unicode-reordered-collision.zip")
                .as_slice(),
        ] {
            assert!(matches!(
                super::ThemeImportCandidate::validate(bytes, &renderer, || false),
                Err(ThemeImportError::Archive(
                    aline_plugin::theme_archive::ThemeArchiveError::PathCollision
                ))
            ));
        }
    }

    #[test]
    fn archive_must_match_all_declared_resources() -> Result<(), &'static str> {
        let bytes = include_bytes!("../../../scripts/fixtures/m4-v04-v06/minimal-theme.zip");
        let renderer = SvgRenderer::new(Arc::new(()));
        let candidate = super::ThemeImportCandidate::validate(bytes, &renderer, || false)
            .map_err(|_| "合法主题未通过")?;
        assert_eq!(candidate.package().manifest().id(), "simple-note");

        let mut missing = bytes.to_vec();
        let path = b"previews/dark.png";
        let directory_names = bytes
            .windows(path.len())
            .enumerate()
            .filter_map(|(start, bytes)| (bytes == path).then_some(start))
            .collect::<Vec<_>>();
        assert_eq!(directory_names.len(), 3); // 清单正文和两个 ZIP 文件名。
        for start in directory_names {
            // 只改 ZIP 头名称，清单正文保持原样。
            if bytes.get(start.saturating_sub(1)) != Some(&b'"') {
                missing[start..start + path.len()].copy_from_slice(b"previews/none.png");
            }
        }
        assert!(matches!(
            super::ThemeImportCandidate::validate(&missing, &renderer, || false),
            Err(ThemeImportError::Resources { .. })
        ));
        Ok(())
    }

    #[test]
    fn preview_requires_a_complete_static_png() -> Result<(), &'static str> {
        let png = include_bytes!("../../../scripts/fixtures/m4-export/sample.png");
        let renderer = SvgRenderer::new(Arc::new(()));
        decode_theme_preview(png, "previews/light.png", &renderer)
            .map_err(|_| "静态样本解码失败")?;

        let (signature, chunks) = png.split_at(8);
        let animated = [
            signature,
            b"\0\0\0\x08acTL\0\0\0\x01\0\0\0\0\0\0\0\0",
            chunks,
        ]
        .concat();
        let trailing = [&png[..], b"trailing"].concat();
        for malformed in [&png[..png.len() - 1], &animated, &trailing, b"GIF89a"] {
            assert!(matches!(
                decode_theme_preview(malformed, "previews/light.png", &renderer),
                Err(ThemeImportError::Preview { .. })
            ));
        }
        Ok(())
    }
}
