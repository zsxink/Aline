//! HTML 输出事务。先由冻结的展示树生成计划并捕获资源，再按用户授权发布。

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use aline_markdown::Parsed;
use aline_plugin::document_export::{HtmlExportError, HtmlImageResolver, render_html};
use aline_source::{
    AtomicFailureKind, Cancellation, DiskVersion, ExistingTarget, IoBudget, StorageSnapshot,
    fs::{
        FileIdentity, FsError, create_directory_exclusive, create_staging, discard_staging,
        file_identity, publish_staged_new, sync_directory, verify_ordinary_directory,
    },
};

use crate::{
    body_image::local_destination_path,
    document::MAX_RESOURCE_BYTES,
    media::{
        MediaBudget, MediaError, MediaFormat, SourceKind, classify_source, decode_data_url,
        probe_image, sanitize_svg, sniff_format,
    },
    native_window::context_menu::image_action_budget,
};

use super::output_target::OutputTarget;

const ASSETS: &str = "assets";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::native_window) enum HtmlPublishError {
    Cancelled,
    OverwriteDeclined,
    TargetConflict,
    Image,
    Budget,
    PermissionDenied,
    DiskFull,
    ParseFailed,
    Io,
    PublicationUncertain,
}

impl HtmlPublishError {
    pub(in crate::native_window) const fn message_key(self) -> &'static str {
        match self {
            Self::Cancelled => "export.cancelled",
            Self::OverwriteDeclined => "export.overwrite_declined",
            Self::TargetConflict => "export.target_conflict",
            Self::Image => "export.image_unavailable",
            Self::Budget => "export.budget",
            Self::PermissionDenied => "export.permission_denied",
            Self::DiskFull => "export.disk_full",
            Self::ParseFailed => "export.parse_failed",
            Self::Io => "export.failed",
            Self::PublicationUncertain => "export.publication_uncertain",
        }
    }

    pub(super) fn from_io(kind: std::io::ErrorKind) -> Self {
        match kind {
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => {
                Self::PermissionDenied
            }
            std::io::ErrorKind::StorageFull => Self::DiskFull,
            _ => Self::Io,
        }
    }
}

pub(super) struct PreparedHtml {
    html: String,
    resources: PlannedResources,
}

impl PreparedHtml {
    /// 完成资源写入或复验后，按目标授权发布入口文件。
    pub(super) fn publish(
        self,
        target: &OutputTarget,
        cancellation: &Cancellation,
    ) -> Result<(), HtmlPublishError> {
        check_cancel(cancellation)?;
        let output = target.check_directory()?;
        let mut assets = PublishedAssets::default();
        match self.resources {
            PlannedResources::Copies(copies) if !copies.files.is_empty() => {
                assets.write(output, copies, cancellation)?;
            }
            PlannedResources::References(references) => {
                references.verify(output, cancellation)?;
            }
            PlannedResources::Copies(_) => {}
        }
        let result = target.publish(self.html.as_bytes(), cancellation);
        // 入口已可见但耐久性未知时，保留其引用的全部资源。
        assets.keep = result.is_ok() || result == Err(HtmlPublishError::PublicationUncertain);
        result
    }
}

/// 在显示目标选择器前冻结 HTML 内容及图片读取结果。
pub(super) fn prepare_html(
    parsed: &Parsed,
    origin: &Path,
    styled: bool,
    copy_images: bool,
    cancellation: &Cancellation,
    temporary: &BTreeMap<String, PathBuf>,
) -> Result<PreparedHtml, HtmlPublishError> {
    check_cancel(cancellation)?;
    if !origin.is_absolute() {
        return Err(HtmlPublishError::Io);
    }
    let resources = if copy_images {
        PlannedResources::Copies(CopyPlan::new()?)
    } else {
        PlannedResources::References(ReferencePlan {
            images: Vec::new(),
            remaining: MAX_RESOURCE_BYTES,
        })
    };
    let mut images = ImagePlan {
        origin,
        resources,
        resolved: BTreeMap::new(),
        failure: None,
        cancellation,
        temporary,
    };
    let rendered = render_html(parsed, styled, MAX_RESOURCE_BYTES, &mut images);
    let html = rendered.map_err(|error| {
        images.failure.unwrap_or(match error {
            HtmlExportError::Budget => HtmlPublishError::Budget,
            HtmlExportError::Image => HtmlPublishError::Image,
            HtmlExportError::InvalidProjection => HtmlPublishError::Io,
        })
    })?;
    check_cancel(cancellation)?;
    Ok(PreparedHtml {
        html,
        resources: images.resources,
    })
}

enum PlannedResources {
    Copies(CopyPlan),
    References(ReferencePlan),
}

struct ImagePlan<'a> {
    origin: &'a Path,
    resources: PlannedResources,
    resolved: BTreeMap<String, String>,
    failure: Option<HtmlPublishError>,
    cancellation: &'a Cancellation,
    temporary: &'a BTreeMap<String, PathBuf>,
}

impl HtmlImageResolver for ImagePlan<'_> {
    fn relative_path(&mut self, destination: &str) -> Result<String, HtmlExportError> {
        let resolved = self.resolve(destination);
        resolved.map_err(|error| {
            self.failure = Some(error);
            HtmlExportError::Image
        })
    }
}

impl ImagePlan<'_> {
    fn resolve(&mut self, destination: &str) -> Result<String, HtmlPublishError> {
        check_cancel(self.cancellation)?;
        if let Some(reference) = self.resolved.get(destination) {
            return Ok(reference.clone());
        }
        let reference = match &mut self.resources {
            PlannedResources::Copies(copies) => {
                let remaining = MAX_RESOURCE_BYTES.saturating_sub(copies.total);
                let (format, bytes) = copy_image(
                    destination,
                    self.origin,
                    remaining,
                    self.cancellation,
                    self.temporary.get(destination).map(PathBuf::as_path),
                )?;
                copies.add(format, bytes)?
            }
            PlannedResources::References(references) => {
                references.capture(destination, self.origin, self.cancellation)?;
                destination.to_owned()
            }
        };
        self.resolved
            .insert(destination.to_owned(), reference.clone());
        Ok(reference)
    }
}

struct FrozenReference {
    destination: String,
    canonical: PathBuf,
    storage: StorageSnapshot,
}

struct ReferencePlan {
    images: Vec<FrozenReference>,
    remaining: usize,
}

impl ReferencePlan {
    fn capture(
        &mut self,
        destination: &str,
        origin: &Path,
        cancellation: &Cancellation,
    ) -> Result<(), HtmlPublishError> {
        if Path::new(destination).is_absolute() {
            return Err(HtmlPublishError::Image);
        }
        let canonical = canonical_local_image(destination, origin)?;
        let observed = observe_image(&canonical, self.remaining, cancellation)?;
        let bytes = observed.storage().bytes();
        let budget = image_action_budget();
        if sniff_format(bytes) == Some(MediaFormat::Svg) {
            let safe = sanitize_svg(bytes, budget).map_err(image_error)?;
            if safe.bytes() != bytes {
                return Err(HtmlPublishError::Image);
            }
        } else {
            probe_image(bytes, budget).map_err(image_error)?;
        }
        self.remaining -= bytes.len();
        self.images.push(FrozenReference {
            destination: destination.to_owned(),
            canonical,
            storage: observed.storage().clone(),
        });
        Ok(())
    }

    fn verify(&self, output: &Path, cancellation: &Cancellation) -> Result<(), HtmlPublishError> {
        for reference in &self.images {
            check_cancel(cancellation)?;
            let path = canonical_local_image(&reference.destination, output)?;
            if path != reference.canonical {
                return Err(HtmlPublishError::Image);
            }
            let expected = reference.storage.bytes();
            let observed = observe_image(&path, expected.len(), cancellation).map_err(|error| {
                if error == HtmlPublishError::Budget {
                    HtmlPublishError::Image
                } else {
                    error
                }
            })?;
            if observed.storage().bytes() != expected {
                return Err(HtmlPublishError::Image);
            }
        }
        Ok(())
    }
}

fn canonical_local_image(destination: &str, directory: &Path) -> Result<PathBuf, HtmlPublishError> {
    let path =
        local_destination_path(destination, directory).map_err(|_| HtmlPublishError::Image)?;
    path.canonicalize().map_err(|_| HtmlPublishError::Image)
}

pub(super) fn copy_image(
    destination: &str,
    origin: &Path,
    remaining: usize,
    cancellation: &Cancellation,
    temporary: Option<&Path>,
) -> Result<(MediaFormat, Vec<u8>), HtmlPublishError> {
    let limits = image_action_budget();
    let budget = MediaBudget::new(
        u64::try_from(remaining).map_err(|_| HtmlPublishError::Budget)?,
        limits.max_pixels(),
        limits.max_decoded_bytes(),
        limits.max_frames(),
    );
    let stored = match (temporary, classify_source(destination)) {
        (Some(path), _) => observe_image(path, remaining, cancellation)?
            .storage()
            .bytes()
            .to_vec(),
        (None, SourceKind::Local) => {
            let path = canonical_local_image(destination, origin)?;
            let observed = observe_image(&path, remaining, cancellation)?;
            observed.storage().bytes().to_vec()
        }
        (None, SourceKind::DataUrl) => decode_data_url(destination, budget).map_err(image_error)?,
        (None, SourceKind::Unsupported | SourceKind::Remote) => {
            return Err(HtmlPublishError::Image);
        }
    };
    check_cancel(cancellation)?;
    if sniff_format(&stored) == Some(MediaFormat::Svg) {
        let safe = sanitize_svg(&stored, budget).map_err(image_error)?;
        Ok((MediaFormat::Svg, safe.bytes().to_vec()))
    } else {
        let info = probe_image(&stored, budget).map_err(image_error)?;
        Ok((info.format, stored))
    }
}

fn observe_image(
    path: &Path,
    limit: usize,
    cancellation: &Cancellation,
) -> Result<ExistingTarget, HtmlPublishError> {
    ExistingTarget::observe(
        path,
        DiskVersion::initial(),
        IoBudget::new(limit),
        cancellation,
    )
    .map_err(|error| match error.kind() {
        AtomicFailureKind::Cancelled { .. } => HtmlPublishError::Cancelled,
        AtomicFailureKind::Budget { .. } => HtmlPublishError::Budget,
        _ => HtmlPublishError::Image,
    })
}

fn image_error(error: MediaError) -> HtmlPublishError {
    if matches!(error, MediaError::SourceTooLarge { .. }) {
        HtmlPublishError::Budget
    } else {
        HtmlPublishError::Image
    }
}

struct CopyPlan {
    folder: String,
    files: Vec<(String, Vec<u8>)>,
    total: usize,
}

impl CopyPlan {
    fn new() -> Result<Self, HtmlPublishError> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| HtmlPublishError::Io)?
            .as_nanos();
        Ok(Self {
            folder: format!("aline-{:x}-{nonce:x}", std::process::id()),
            files: Vec::new(),
            total: 0,
        })
    }

    fn add(&mut self, format: MediaFormat, bytes: Vec<u8>) -> Result<String, HtmlPublishError> {
        // 按本地资源已有总量上限约束这份内存计划，避免随图片引用数量增长。
        self.total = self
            .total
            .checked_add(bytes.len())
            .filter(|total| *total <= MAX_RESOURCE_BYTES)
            .ok_or(HtmlPublishError::Budget)?;
        let name = format!("{}.{}", self.files.len() + 1, format.extension());
        let reference = format!("{ASSETS}/{}/{name}", self.folder);
        self.files.push((name, bytes));
        Ok(reference)
    }
}

#[derive(Default)]
struct PublishedAssets {
    base: Option<(PathBuf, FileIdentity)>,
    directory: Option<(PathBuf, FileIdentity)>,
    files: Vec<(PathBuf, FileIdentity)>,
    keep: bool,
}

impl PublishedAssets {
    fn write(
        &mut self,
        output: &Path,
        copies: CopyPlan,
        cancellation: &Cancellation,
    ) -> Result<(), HtmlPublishError> {
        let base = output.join(ASSETS);
        match create_directory_exclusive(&base) {
            Ok(identity) => self.base = Some((base.clone(), identity)),
            Err(FsError::AlreadyExists) => {
                verify_ordinary_directory(&base).map_err(|_| HtmlPublishError::TargetConflict)?;
            }
            Err(_) => return Err(HtmlPublishError::Io),
        }
        check_cancel(cancellation)?;
        let directory = base.join(copies.folder);
        let identity = create_directory_exclusive(&directory).map_err(file_error)?;
        self.directory = Some((directory.clone(), identity));
        for (name, bytes) in copies.files {
            let path = directory.join(name);
            match publish_file(&path, &bytes, cancellation) {
                Ok(FilePublication::Durable(identity)) => self.files.push((path, identity)),
                Ok(FilePublication::Uncertain(identity)) => {
                    self.files.push((path, identity));
                    return Err(HtmlPublishError::Io);
                }
                Err(HtmlPublishError::PublicationUncertain) => return Err(HtmlPublishError::Io),
                Err(error) => return Err(error),
            }
        }
        sync_directory(&base).map_err(|_| HtmlPublishError::Io)
    }
}

impl Drop for PublishedAssets {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        if let Some((directory, identity)) = &self.directory
            && file_identity(directory).is_ok_and(|known| known == *identity)
        {
            for (path, identity) in &self.files {
                if file_identity(path).is_ok_and(|known| known == *identity) {
                    let _ = fs::remove_file(path);
                }
            }
            let _ = fs::remove_dir(directory);
        }
        if let Some((base, identity)) = &self.base
            && file_identity(base).is_ok_and(|known| known == *identity)
        {
            let _ = fs::remove_dir(base);
        }
    }
}

fn check_cancel(cancellation: &Cancellation) -> Result<(), HtmlPublishError> {
    if cancellation.is_cancelled() {
        Err(HtmlPublishError::Cancelled)
    } else {
        Ok(())
    }
}

pub(super) fn file_error(error: FsError) -> HtmlPublishError {
    match error {
        FsError::AlreadyExists => HtmlPublishError::TargetConflict,
        FsError::Io { kind, .. } => HtmlPublishError::from_io(kind),
        _ => HtmlPublishError::Io,
    }
}

enum FilePublication {
    Durable(FileIdentity),
    Uncertain(FileIdentity),
}

pub(super) fn publish_new(
    target: &Path,
    bytes: &[u8],
    cancellation: &Cancellation,
) -> Result<(), HtmlPublishError> {
    match publish_file(target, bytes, cancellation)? {
        FilePublication::Durable(_) => Ok(()),
        FilePublication::Uncertain(_) => Err(HtmlPublishError::PublicationUncertain),
    }
}

fn publish_file(
    target: &Path,
    bytes: &[u8],
    cancellation: &Cancellation,
) -> Result<FilePublication, HtmlPublishError> {
    check_cancel(cancellation)?;
    let parent = target.parent().ok_or(HtmlPublishError::Io)?;
    let staged = create_staging(parent, ".aline-html", bytes).map_err(file_error)?;
    let result =
        check_cancel(cancellation).and_then(|()| match publish_staged_new(&staged, target) {
            Ok(identity) => Ok(FilePublication::Durable(identity)),
            Err(FsError::AlreadyExists) => Err(HtmlPublishError::TargetConflict),
            Err(error) => match file_identity(target) {
                Ok(identity) if identity == staged.identity() => {
                    Ok(FilePublication::Uncertain(identity))
                }
                Ok(_) | Err(FsError::NotFound) => Err(file_error(error)),
                Err(_) => Err(HtmlPublishError::PublicationUncertain),
            },
        });
    if file_identity(staged.path()).is_ok_and(|identity| identity == staged.identity()) {
        let _ = discard_staging(staged);
    }
    result
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, error::Error};

    use aline_buffer::{TextBudget, TextSnapshot};
    use aline_markdown::{ParseBudget, ParseConfig, parse};

    use super::{
        Cancellation, CopyPlan, HtmlPublishError, MediaFormat, OutputTarget, Path, PathBuf,
        PublishedAssets, fs, prepare_html, publish_file,
    };

    const PNG: &[u8] = include_bytes!("../../../../../scripts/fixtures/m4-export/sample.png");

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Result<Self, Box<dyn Error>> {
            let name = CopyPlan::new()
                .map_err(|error| format!("{error:?}"))?
                .folder;
            static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("{name}-{sequence}-html-test"));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn new_output(target: &Path) -> Result<OutputTarget, Box<dyn Error>> {
        let parent = target.parent().ok_or("测试目标没有父目录")?;
        let identity = aline_source::fs::verify_ordinary_directory(parent)
            .map_err(|error| format!("{error:?}"))?;
        Ok(OutputTarget::New(target.to_path_buf(), identity))
    }

    fn parse_fixture(markdown: &str) -> Result<aline_markdown::Parsed, Box<dyn Error>> {
        let text = TextSnapshot::new(markdown.to_owned(), TextBudget::new(4096))?;
        Ok(parse(&text, ParseConfig::m0(), ParseBudget::m0())?)
    }

    fn publish_html(
        parsed: &aline_markdown::Parsed,
        origin: &Path,
        target: &OutputTarget,
        styled: bool,
        copy_images: bool,
        cancellation: &Cancellation,
        temporary: &BTreeMap<String, PathBuf>,
    ) -> Result<(), HtmlPublishError> {
        prepare_html(parsed, origin, styled, copy_images, cancellation, temporary)?
            .publish(target, cancellation)
    }

    #[test]
    fn docx_publishes_nested_content_on_a_small_caller_stack() -> Result<(), Box<dyn Error>> {
        use aline_plugin::document_export::{DocxCodeStyle, DocxOptions, DocxTypography};
        use gpui::SvgRenderer;

        let work = TestDir::new()?;
        let sample = include_str!("../../../../../scripts/fixtures/m4-export/sample.md");
        fs::write(work.0.join("sample.png"), PNG)?;
        let parsed = parse_fixture(sample)?;
        let target = work.0.join("sample.docx");
        let output = new_output(&target)?;
        let format = super::super::binary::Format::Docx(
            DocxOptions {
                typography: DocxTypography::Document,
                code_style: DocxCodeStyle::Plain,
                dark_appearance: false,
            },
            None,
        );
        let result = std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn_scoped(scope, || {
                    format.prepare(
                        &parsed,
                        &work.0,
                        &BTreeMap::new(),
                        SvgRenderer::new(std::sync::Arc::new(())),
                        &Cancellation::new(),
                    )
                })?
                .join()
                .map_err(|_| std::io::Error::other("导出测试线程提前退出"))
        })?;
        let bytes = result.map_err(|error| format!("{error:?}"))?;
        fs::remove_file(work.0.join("sample.png"))?;
        output
            .publish(&bytes, &Cancellation::new())
            .map_err(|error| format!("{error:?}"))?;
        assert!(fs::read(target)?.starts_with(b"PK\x03\x04"));
        Ok(())
    }

    #[test]
    fn prepared_html_copies_frozen_bytes_or_rejects_changed_reference() -> Result<(), Box<dyn Error>>
    {
        let work = TestDir::new()?;
        let image = work.0.join("sample.png");
        fs::write(&image, PNG)?;
        let parsed = parse_fixture("![图像](sample.png)")?;
        let token = Cancellation::new();
        let copy_plan = prepare_html(&parsed, &work.0, false, true, &token, &BTreeMap::new())
            .map_err(|error| format!("{error:?}"))?;
        let keep_plan = prepare_html(&parsed, &work.0, false, false, &token, &BTreeMap::new())
            .map_err(|error| format!("{error:?}"))?;

        fs::write(image, b"changed after preparation")?;
        let kept = work.0.join("kept.html");
        assert_eq!(
            keep_plan.publish(&new_output(&kept)?, &token),
            Err(HtmlPublishError::Image)
        );
        assert!(!kept.exists());

        let copied = work.0.join("copied.html");
        copy_plan
            .publish(&new_output(&copied)?, &token)
            .map_err(|error| format!("{error:?}"))?;
        let html = fs::read_to_string(copied)?;
        let reference = html
            .split("src=\"")
            .nth(1)
            .and_then(|tail| tail.split('"').next())
            .ok_or("缺少图片引用")?;
        assert_eq!(fs::read(work.0.join(reference))?, PNG);
        Ok(())
    }

    #[test]
    fn temporary_images_require_a_registered_path_and_copy_strategy() -> Result<(), Box<dyn Error>>
    {
        let work = TestDir::new()?;
        let locator = "aline-temp:0000000000000001/0000000000000002.png";
        let parsed = parse_fixture(&format!("![图像]({locator})"))?;
        let source = work.0.join("registered.png");
        fs::write(&source, PNG)?;
        let target = work.0.join("report.html");
        let token = Cancellation::new();
        let registry = BTreeMap::from([(locator.to_owned(), source)]);
        assert_eq!(
            publish_html(
                &parsed,
                &work.0,
                &new_output(&target)?,
                false,
                true,
                &token,
                &BTreeMap::new()
            ),
            Err(HtmlPublishError::Image)
        );
        assert_eq!(
            publish_html(
                &parsed,
                &work.0,
                &new_output(&target)?,
                false,
                false,
                &token,
                &registry
            ),
            Err(HtmlPublishError::Image)
        );
        assert!(!target.exists());
        publish_html(
            &parsed,
            &work.0,
            &new_output(&target)?,
            false,
            true,
            &token,
            &registry,
        )
        .map_err(|error| format!("{error:?}"))?;
        let html = fs::read_to_string(target)?;
        assert!(html.contains("src=\"assets/") && !html.contains(locator));
        Ok(())
    }

    #[test]
    fn copy_images_writes_verified_relative_assets_and_preserves_existing_files()
    -> Result<(), Box<dyn Error>> {
        let work = TestDir::new()?;
        let origin = work.0.join("source");
        fs::create_dir(&origin)?;
        fs::write(origin.join("chart.png"), PNG)?;
        let output = work.0.join("assets");
        fs::create_dir(&output)?;
        fs::write(output.join("user.txt"), "既有".as_bytes())?;

        let target = work.0.join("report.html");
        let parsed = parse_fixture("![一](chart.png) ![二](chart.png)")?;
        let token = Cancellation::new();
        publish_html(
            &parsed,
            &origin,
            &new_output(&target)?,
            true,
            true,
            &token,
            &BTreeMap::new(),
        )
        .map_err(|error| format!("{error:?}"))?;
        let html = fs::read_to_string(&target)?;
        let reference = html
            .split("src=\"")
            .nth(1)
            .and_then(|tail| tail.split('"').next())
            .ok_or("未写图片引用")?;
        assert!(reference.starts_with("assets/"));
        assert_eq!(html.matches(reference).count(), 2);
        assert!(html.contains("<style>"));
        assert_eq!(fs::read(work.0.join(reference))?, PNG);
        assert_eq!(fs::read(output.join("user.txt"))?, "既有".as_bytes());
        assert_eq!(
            publish_html(
                &parsed,
                &origin,
                &new_output(&target)?,
                true,
                true,
                &token,
                &BTreeMap::new()
            ),
            Err(HtmlPublishError::TargetConflict)
        );
        assert_eq!(fs::read_to_string(&target)?, html);
        Ok(())
    }

    #[test]
    fn confirmed_html_replace_keeps_old_output_on_conflict_and_cancel() -> Result<(), Box<dyn Error>>
    {
        let work = TestDir::new()?;
        let target = work.0.join("report.html");
        let source = work.0.join("notes.md");
        fs::write(&target, b"before")?;
        fs::write(&source, b"unchanged")?;
        fs::write(work.0.join("chart.png"), PNG)?;
        let parsed = parse_fixture("![图像](chart.png)")?;
        let cancellation = Cancellation::new();
        let observed = OutputTarget::observe(target.clone(), &source, "html", &cancellation)
            .map_err(|error| format!("{error:?}"))?;
        fs::write(&target, b"change")?;
        assert_eq!(
            publish_html(
                &parsed,
                &work.0,
                &observed,
                true,
                true,
                &cancellation,
                &BTreeMap::new()
            ),
            Err(HtmlPublishError::TargetConflict)
        );
        assert_eq!(fs::read(&target)?, b"change");
        assert!(!work.0.join("assets").exists());

        let observed = OutputTarget::observe(target.clone(), &source, "html", &cancellation)
            .map_err(|error| format!("{error:?}"))?;
        cancellation.cancel();
        assert_eq!(
            publish_html(
                &parsed,
                &work.0,
                &observed,
                true,
                true,
                &cancellation,
                &BTreeMap::new()
            ),
            Err(HtmlPublishError::Cancelled)
        );
        assert_eq!(fs::read(&target)?, b"change");
        assert!(!work.0.join("assets").exists());

        publish_html(
            &parsed,
            &work.0,
            &observed,
            true,
            true,
            &Cancellation::new(),
            &BTreeMap::new(),
        )
        .map_err(|error| format!("{error:?}"))?;
        let html = fs::read_to_string(&target)?;
        let reference = html
            .split("src=\"")
            .nth(1)
            .and_then(|value| value.split('"').next())
            .ok_or("缺少图片引用")?;
        assert_eq!(fs::read(work.0.join(reference))?, PNG);
        assert_eq!(fs::read(&source)?, b"unchanged");
        Ok(())
    }

    #[test]
    fn keep_references_remain_relative_and_fail_when_relocated_or_missing()
    -> Result<(), Box<dyn Error>> {
        let work = TestDir::new()?;
        let origin = &work.0;
        fs::write(origin.join("chart.png"), PNG)?;
        let token = Cancellation::new();
        let parsed = parse_fixture("![甲](./chart.png)")?;
        let target = origin.join("report.html");
        publish_html(
            &parsed,
            origin,
            &new_output(&target)?,
            false,
            false,
            &token,
            &BTreeMap::new(),
        )
        .map_err(|error| format!("{error:?}"))?;
        let html = fs::read_to_string(&target)?;
        assert!(html.contains("src=\"./chart.png\""));
        assert!(!html.contains("<style>"));
        assert!(!origin.join("assets").exists());

        let moved = origin.join("moved");
        fs::create_dir(&moved)?;
        fs::write(moved.join("chart.png"), "另一张".as_bytes())?;
        let target = moved.join("report.html");
        assert_eq!(
            publish_html(
                &parsed,
                origin,
                &new_output(&target)?,
                false,
                false,
                &token,
                &BTreeMap::new()
            ),
            Err(HtmlPublishError::Image)
        );
        assert!(!target.exists());

        let broken = parse_fixture("![找到](chart.png) ![缺失](missing.png)")?;
        assert_eq!(
            publish_html(
                &broken,
                origin,
                &new_output(&target)?,
                false,
                true,
                &token,
                &BTreeMap::new()
            ),
            Err(HtmlPublishError::Image)
        );
        assert!(!target.exists());
        assert!(!moved.join("assets").exists());
        Ok(())
    }

    #[test]
    fn new_export_rejects_replaced_destination_directory() -> Result<(), Box<dyn Error>> {
        let work = TestDir::new()?;
        let output = work.0.join("out");
        fs::create_dir(&output)?;
        let target = output.join("report.html");
        let observed = new_output(&target)?;
        fs::rename(&output, work.0.join("old"))?;
        fs::create_dir(&output)?;
        let parsed = parse_fixture("正文")?;
        assert_eq!(
            publish_html(
                &parsed,
                &work.0,
                &observed,
                true,
                true,
                &Cancellation::new(),
                &BTreeMap::new(),
            ),
            Err(HtmlPublishError::TargetConflict)
        );
        assert_eq!(fs::read_dir(&output)?.count(), 0);
        Ok(())
    }

    #[test]
    fn late_conflict_and_cancellation_roll_back_only_the_owned_asset_package()
    -> Result<(), Box<dyn Error>> {
        let work = TestDir::new()?;
        let base = work.0.join("assets");
        fs::create_dir(&base)?;
        fs::write(base.join("foreign"), b"existing")?;

        for cancelled in [false, true] {
            let token = Cancellation::new();
            let mut copies = CopyPlan::new().map_err(|error| format!("{error:?}"))?;
            let reference = copies
                .add(MediaFormat::Png, PNG.to_vec())
                .map_err(|error| format!("{error:?}"))?;
            let target = work.0.join("conflict.html");
            let mut assets = PublishedAssets::default();
            assets
                .write(Path::new(&work.0), copies, &token)
                .map_err(|error| format!("{error:?}"))?;
            fs::write(&target, b"foreign report")?;
            if cancelled {
                token.cancel();
            }
            assert_eq!(
                publish_file(&target, b"new report", &token).err(),
                Some(if cancelled {
                    HtmlPublishError::Cancelled
                } else {
                    HtmlPublishError::TargetConflict
                })
            );
            drop(assets);
            assert!(!work.0.join(reference).exists());
            assert_eq!(fs::read(&target)?, b"foreign report");
            assert_eq!(fs::read(base.join("foreign"))?, b"existing");
        }
        Ok(())
    }
}
