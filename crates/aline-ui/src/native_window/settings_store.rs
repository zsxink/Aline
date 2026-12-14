//! 应用设置唯一持久化入口的磁盘适配。宿主注入应用管理的路径，在后台
//! 串行写入并结算；这里不发布窗口有效配置或翻译诊断。

use std::fmt;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::{fs, io};

use aline_app_core::{Settings, SettingsIssue, SettingsIssueReason, SettingsLoad};
use aline_source::fs::{
    FileIdentity, FsError, FsOperation, create_staging, discard_staging, file_identity,
    publish_staged_new, sync_directory, verify_ordinary_directory,
};
use aline_source::{
    AtomicFailure, AtomicFailureKind, AtomicStage, Cancellation, DiskVersion, ExistingTarget,
    IoBudget, ReplacementCleanup, ReplacementDurability, StorageBudget, StorageSnapshot, decode,
    encode, prepare_checked_replace,
};

/// 已有设置涵盖的字段很少，按固定预算读取并拒绝超量输入。
const STARTUP_SETTINGS_MAX_BYTES: usize = 64 * 1024;

/// 启动采用的有效覆盖以及首次写入所需的同一次磁盘观察。
#[derive(Debug)]
pub(crate) struct StartupSettings {
    /// 校验和回退后的初始设置。
    pub(crate) load: SettingsLoad,
    /// 未配置路径时无磁盘存储。
    pub(crate) store: Option<SettingsStore>,
    /// 读取失败时不允许凭回退值覆盖磁盘。
    pub(crate) baseline: Option<SettingsRead>,
}

/// 建窗前读取有效覆盖。首次启动只读取，缺路径或文件都不创建配置目录。
pub(crate) fn load_startup(path: Option<&Path>) -> StartupSettings {
    let store = path.map(|path| SettingsStore::new(path.to_owned(), STARTUP_SETTINGS_MAX_BYTES));
    let (load, baseline) = match store.as_ref().map(SettingsStore::load) {
        Some(Ok(read)) => (
            read.settings().cloned().unwrap_or_else(default_load),
            Some(read),
        ),
        Some(Err(_)) => (unreadable_load(), None),
        None => (default_load(), None),
    };
    StartupSettings {
        load,
        store,
        baseline,
    }
}

fn default_load() -> SettingsLoad {
    SettingsLoad {
        settings: Settings::default(),
        issues: Vec::new(),
    }
}

fn unreadable_load() -> SettingsLoad {
    SettingsLoad {
        settings: Settings::default(),
        issues: vec![SettingsIssue {
            field: None,
            reason: SettingsIssueReason::Unreadable,
        }],
    }
}

/// 宿主提供应用管理的设置文件绝对路径及读写共用的 UTF-8 字节上限。
#[derive(Debug)]
pub(crate) struct SettingsStore {
    path: PathBuf,
    max_bytes: usize,
}

/// 已读取的设置及其覆盖前提。即使 TOML 无法解析，也保留原磁盘观察。
#[derive(Debug)]
pub(crate) struct SettingsRead {
    path: PathBuf,
    parent: Option<FileIdentity>,
    present: Option<(ExistingTarget, SettingsLoad)>,
}

impl SettingsRead {
    /// 文件缺失返回 `None`；存在时返回已回退的配置和可本地化的诊断。
    pub(crate) fn settings(&self) -> Option<&SettingsLoad> {
        self.present.as_ref().map(|(_, load)| load)
    }
}

/// 读写失败类别，不在诊断中保留设置内容或私有路径。
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SettingsStoreError {
    InvalidPath,
    InvalidValues,
    TooLarge,
    TargetChanged,
    TargetRefused,
    CleanupFailed(io::ErrorKind),
    Io(io::ErrorKind),
}

impl fmt::Display for SettingsStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for SettingsStoreError {}

/// 只有同步、清理及再次观察均成功才能推进到可继续写入的基线。
#[derive(Debug)]
pub(crate) enum SettingsWrite {
    Saved(Box<SettingsRead>),
    PublishedUncertain,
}

impl SettingsStore {
    /// 只验证待写目标与采集器声明的测试路径相同，不将设置地址交给窗口。
    pub(crate) fn targets_path(&self, expected: &Path) -> bool {
        self.path == expected
    }

    fn new(path: PathBuf, max_bytes: usize) -> Self {
        Self { path, max_bytes }
    }

    /// 读入受限字节并调用 app-core 校验，缺失与读失败分别返回。
    pub(crate) fn load(&self) -> Result<SettingsRead, SettingsStoreError> {
        let (parent, _) = self.target_parts()?;
        let parent_identity = match verify_ordinary_directory(parent) {
            Ok(identity) => identity,
            Err(FsError::NotFound) => {
                return Ok(SettingsRead {
                    path: self.path.clone(),
                    parent: None,
                    present: None,
                });
            }
            Err(error) => return Err(fs_error(error)),
        };
        let present = match ExistingTarget::observe(
            &self.path,
            DiskVersion::initial(),
            IoBudget::new(self.max_bytes),
            &Cancellation::new(),
        ) {
            Ok(target) => {
                let load = match std::str::from_utf8(target.storage().bytes()) {
                    Ok(text) => Settings::load(text),
                    Err(_) => unreadable_load(),
                };
                Some((target, load))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    AtomicFailureKind::Conflict {
                        target_exists: false
                    }
                ) =>
            {
                None
            }
            Err(error) => return Err(atomic_error(error.kind())),
        };
        if verify_ordinary_directory(parent).map_err(fs_error)? != parent_identity {
            return Err(SettingsStoreError::TargetChanged);
        }
        Ok(SettingsRead {
            path: self.path.clone(),
            parent: Some(parent_identity),
            present,
        })
    }

    /// 写有效的显式覆盖。既有文件须仍匹配 `expected` 的观察，首次写入不覆盖。
    /// 已发生但无法确认的发布返回 `PublishedUncertain`，须重新读取才能重试。
    pub(crate) fn save(
        &self,
        expected: &SettingsRead,
        settings: &Settings,
    ) -> Result<SettingsWrite, SettingsStoreError> {
        let (parent, name) = self.target_parts()?;
        if expected.path != self.path {
            return Err(SettingsStoreError::TargetChanged);
        }
        if settings
            .images
            .directory
            .as_ref()
            .is_some_and(|directory| directory.len() > self.max_bytes)
        {
            return Err(SettingsStoreError::TooLarge);
        }
        let text = settings.to_toml_string();
        if text.len() > self.max_bytes {
            return Err(SettingsStoreError::TooLarge);
        }
        let validated = Settings::load(&text);
        if !validated.issues.is_empty() || validated.settings != *settings {
            return Err(SettingsStoreError::InvalidValues);
        }
        let parent_identity = prepare_parent(parent, expected.parent)?;
        let prefix = format!(".{name}.settings");
        let settled = match &expected.present {
            Some((observed, _)) => {
                if observed.storage().bytes().len() > self.max_bytes {
                    return Err(SettingsStoreError::TooLarge);
                }
                self.replace(observed, parent, &prefix, &text)?
            }
            None => self.create(parent, parent_identity, &prefix, text.as_bytes())?,
        };
        if settled
            && let Ok(read) = self.load()
            && read.parent == Some(parent_identity)
            && read
                .present
                .as_ref()
                .is_some_and(|(target, _)| target.storage().bytes() == text.as_bytes())
        {
            return Ok(SettingsWrite::Saved(Box::new(read)));
        }
        Ok(SettingsWrite::PublishedUncertain)
    }

    fn target_parts(&self) -> Result<(&Path, &str), SettingsStoreError> {
        if !self.path.is_absolute() {
            return Err(SettingsStoreError::InvalidPath);
        }
        let parent = self.path.parent().ok_or(SettingsStoreError::InvalidPath)?;
        let name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(SettingsStoreError::InvalidPath)?;
        Ok((parent, name))
    }

    /// 返回首次发布后的同步及清理状态；目录同步失败时目标可能已存在。
    fn create(
        &self,
        parent: &Path,
        parent_identity: FileIdentity,
        prefix: &str,
        bytes: &[u8],
    ) -> Result<bool, SettingsStoreError> {
        let staging = create_staging(parent, prefix, bytes).map_err(fs_error)?;
        let stage_matches =
            || file_identity(staging.path()).is_ok_and(|identity| identity == staging.identity());
        let result = (verify_ordinary_directory(parent)
            .is_ok_and(|identity| identity == parent_identity)
            && stage_matches())
        .then(|| publish_staged_new(&staging, &self.path));
        let published =
            file_identity(&self.path).is_ok_and(|current| current == staging.identity());
        let removed = stage_matches() && discard_staging(staging).is_ok();
        let Some(result) = result else {
            return Err(SettingsStoreError::TargetChanged);
        };
        match result {
            Ok(_) => Ok(removed && sync_directory(parent).is_ok()),
            Err(
                FsError::Io {
                    operation: FsOperation::SyncDirectory,
                    ..
                }
                | FsError::IdentityChanged,
            ) => Ok(false),
            Err(_) if published => Ok(false),
            Err(error) => Err(fs_error(error)),
        }
    }

    /// 既有目标沿用受检替换，设置本身始终编码为 UTF-8，不继承旧文件的 BOM 或行尾。
    fn replace(
        &self,
        observed: &ExistingTarget,
        parent: &Path,
        prefix: &str,
        text: &str,
    ) -> Result<bool, SettingsStoreError> {
        let budget = StorageBudget::new(self.max_bytes);
        let empty = StorageSnapshot::new(Vec::new(), DiskVersion::initial(), budget)
            .map_err(|_| SettingsStoreError::TooLarge)?;
        let baseline = decode(&empty, budget)
            .map_err(|_| SettingsStoreError::InvalidValues)?
            .into_baseline();
        let encoded = encode(text, &baseline, budget).map_err(|_| SettingsStoreError::TooLarge)?;
        let cancellation = Cancellation::new();
        for attempt in 0..64 {
            let staging = parent.join(format!("{prefix}.{attempt:02}.staging"));
            let result = prepare_checked_replace(
                &encoded,
                observed,
                &staging,
                IoBudget::new(self.max_bytes),
                &cancellation,
            );
            let prepared = match result {
                Ok(prepared) => prepared,
                Err(error)
                    if error.staging_path().is_none()
                        && matches!(
                            error.kind(),
                            AtomicFailureKind::Io {
                                stage: AtomicStage::Create,
                                source,
                            } if source.kind() == io::ErrorKind::AlreadyExists
                        ) =>
                {
                    continue;
                }
                Err(error) => return Err(failed_replace(&error)),
            };
            return match prepared.publish(&cancellation) {
                Ok(receipt) => Ok(matches!(
                    receipt.durability(),
                    ReplacementDurability::Synchronized
                ) && matches!(receipt.cleanup(), ReplacementCleanup::Removed)),
                Err(error)
                    if matches!(
                        error.kind(),
                        AtomicFailureKind::PublishedTargetUnverified { .. }
                    ) =>
                {
                    Ok(false)
                }
                Err(error) => Err(failed_replace(&error)),
            };
        }
        Err(SettingsStoreError::Io(io::ErrorKind::AlreadyExists))
    }
}

fn failed_replace(error: &AtomicFailure) -> SettingsStoreError {
    match error.discard_unpublished_replacement_staging() {
        Ok(()) => atomic_error(error.kind()),
        Err(cleanup) => SettingsStoreError::CleanupFailed(cleanup.kind()),
    }
}

/// 仅在首次写入时建立直属应用目录，系统配置目录须已存在。
fn prepare_parent(
    parent: &Path,
    expected: Option<FileIdentity>,
) -> Result<FileIdentity, SettingsStoreError> {
    if let Some(expected) = expected {
        let current = verify_ordinary_directory(parent).map_err(fs_error)?;
        return if current == expected {
            Ok(current)
        } else {
            Err(SettingsStoreError::TargetChanged)
        };
    }
    let base = parent.parent().ok_or(SettingsStoreError::InvalidPath)?;
    verify_ordinary_directory(base).map_err(fs_error)?;
    match fs::DirBuilder::new().mode(0o700).create(parent) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(SettingsStoreError::Io(error.kind())),
    }
    let current = verify_ordinary_directory(parent).map_err(fs_error)?;
    sync_directory(base).map_err(fs_error)?;
    Ok(current)
}

fn atomic_error(error: &AtomicFailureKind) -> SettingsStoreError {
    match error {
        AtomicFailureKind::Budget { .. } => SettingsStoreError::TooLarge,
        AtomicFailureKind::InvalidInput { .. } => SettingsStoreError::InvalidPath,
        AtomicFailureKind::Conflict { .. } | AtomicFailureKind::TargetDirectoryChanged => {
            SettingsStoreError::TargetChanged
        }
        AtomicFailureKind::ExistingTarget { .. } => SettingsStoreError::TargetRefused,
        AtomicFailureKind::Io { source, .. } => SettingsStoreError::Io(source.kind()),
        _ => SettingsStoreError::Io(io::ErrorKind::Other),
    }
}

fn fs_error(error: FsError) -> SettingsStoreError {
    match error {
        FsError::InvalidPath => SettingsStoreError::InvalidPath,
        FsError::AlreadyExists | FsError::IdentityChanged => SettingsStoreError::TargetChanged,
        FsError::Symlink | FsError::NotOrdinary => SettingsStoreError::TargetRefused,
        FsError::Io { kind, .. } => SettingsStoreError::Io(kind),
        FsError::NotFound => SettingsStoreError::Io(io::ErrorKind::NotFound),
        FsError::WouldBlock => SettingsStoreError::Io(io::ErrorKind::WouldBlock),
        FsError::UnsupportedPlatform => SettingsStoreError::Io(io::ErrorKind::Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    use aline_app_core::{Settings, SettingsField, SettingsIssue, SettingsIssueReason};

    use super::{SettingsStore, SettingsStoreError, SettingsWrite, load_startup};

    type TestResult = Result<(), Box<dyn Error>>;

    struct TempSettings(PathBuf);

    impl TempSettings {
        fn new() -> Result<Self, Box<dyn Error>> {
            let nanos = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)?
                .as_nanos();
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "aline-settings-{}-{nanos:x}-{sequence}",
                std::process::id()
            ));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }

        fn file(&self) -> PathBuf {
            self.0.join("settings.toml")
        }

        fn parent(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempSettings {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn startup_load_uses_valid_overrides_without_creating_or_rewriting_files() -> TestResult {
        use aline_app_core::{AppearanceMode, LanguagePreference};

        let temporary = TempSettings::new()?;
        let missing_parent = temporary.parent().join("absent");
        let missing = load_startup(Some(&missing_parent.join("settings.toml"))).load;
        assert_eq!(missing.settings, Settings::default());
        assert!(missing.issues.is_empty());
        assert!(!missing_parent.exists());

        let source = b"[general]\nlanguage = \"zh-CN\"\nautosave = false\n\
            [appearance]\nmode = \"dark\"\n[plugins]\nexport = false\nhighlight = \"invalid\"\n";
        fs::write(temporary.file(), source)?;
        let loaded = load_startup(Some(&temporary.file())).load;
        let effective = loaded.settings.effective();
        assert_eq!(effective.general.language, LanguagePreference::ZhCn);
        assert_eq!(effective.appearance.mode, AppearanceMode::Dark);
        assert!(!effective.general.autosave);
        assert!(!effective.plugins.export);
        assert!(effective.plugins.highlight);
        assert_eq!(loaded.issues.len(), 1);
        assert_eq!(fs::read(temporary.file())?, source);
        Ok(())
    }

    #[test]
    fn settings_store_creates_the_app_directory_only_on_first_valid_save() -> TestResult {
        use std::os::unix::fs::PermissionsExt;

        let temporary = TempSettings::new()?;
        let parent = temporary.parent().join("Aline");
        let path = parent.join("settings.toml");
        let startup = load_startup(Some(&path));
        let store = startup.store.ok_or("配置路径应提供存储")?;
        let baseline = startup.baseline.ok_or("缺失文件应允许首次写入")?;
        assert!(!parent.exists());

        let mut settings = Settings::default();
        settings.images.directory = Some(String::new());
        assert!(matches!(
            store.save(&baseline, &settings),
            Err(SettingsStoreError::InvalidValues)
        ));
        assert!(!parent.exists());

        settings.images.directory = None;
        settings.general.autosave = Some(false);
        let SettingsWrite::Saved(read) = store.save(&baseline, &settings)? else {
            return Err("首次写入应完成目录和文件提交".into());
        };
        assert_eq!(read.settings().ok_or("缺少已写入设置")?.settings, settings);
        assert_eq!(fs::metadata(parent)?.permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::read(path)?, b"[general]\nautosave = false\n");
        Ok(())
    }

    #[test]
    fn settings_store_creates_then_replaces_without_losing_the_new_baseline() -> TestResult {
        let temporary = TempSettings::new()?;
        let store = SettingsStore::new(temporary.file(), 128);
        let missing = store.load()?;
        assert!(missing.settings().is_none());

        let mut explicit = Settings::default();
        explicit.general.autosave = Some(false);
        let SettingsWrite::Saved(created) = store.save(&missing, &explicit)? else {
            return Err("首次发布应完整提交".into());
        };
        assert_eq!(
            fs::read(temporary.file())?,
            b"[general]\nautosave = false\n"
        );
        assert_eq!(created.settings().ok_or("缺少首次读取")?.settings, explicit);

        explicit.general.autosave = Some(true);
        let SettingsWrite::Saved(replaced) = store.save(&created, &explicit)? else {
            return Err("替换应完整提交".into());
        };
        assert_eq!(fs::read(temporary.file())?, b"[general]\nautosave = true\n");
        assert_eq!(
            replaced.settings().ok_or("缺少替换后读取")?.settings,
            explicit
        );
        assert_eq!(fs::read_dir(temporary.parent())?.count(), 1);
        Ok(())
    }

    #[test]
    fn settings_store_reports_missing_invalid_utf8_invalid_toml_and_invalid_field() -> TestResult {
        let temporary = TempSettings::new()?;
        let path = temporary.file();
        let store = SettingsStore::new(path.clone(), 128);
        assert!(store.load()?.settings().is_none());
        for bytes in [&[0xff][..], b"[general"] {
            fs::write(&path, bytes)?;
            let read = store.load()?;
            let loaded = read.settings().ok_or("损坏文件仍存在")?;
            assert_eq!(loaded.settings, Settings::default());
            assert_eq!(
                loaded.issues,
                [SettingsIssue {
                    field: None,
                    reason: SettingsIssueReason::Unreadable,
                }]
            );
        }

        fs::write(&path, b"[general]\nautosave = \"invalid\"\n")?;
        let read = store.load()?;
        let loaded = read.settings().ok_or("字段失败的文件仍存在")?;
        assert_eq!(
            loaded.issues,
            [SettingsIssue {
                field: Some(SettingsField::Autosave),
                reason: SettingsIssueReason::InvalidValue,
            }]
        );
        assert!(matches!(
            store.save(&read, &Settings::default())?,
            SettingsWrite::Saved(_)
        ));
        assert!(fs::read(path)?.is_empty());
        Ok(())
    }

    #[test]
    fn settings_store_refuses_oversize_invalid_and_nonordinary_targets() -> TestResult {
        let temporary = TempSettings::new()?;
        let path = temporary.file();
        let store = SettingsStore::new(path.clone(), 32);
        let missing = store.load()?;
        let mut invalid = Settings::default();
        invalid.images.directory = Some(String::new());
        assert!(matches!(
            store.save(&missing, &invalid),
            Err(SettingsStoreError::InvalidValues)
        ));
        invalid.images.directory = Some("x".repeat(33));
        assert!(matches!(
            store.save(&missing, &invalid),
            Err(SettingsStoreError::TooLarge)
        ));
        assert!(!path.exists());

        fs::write(&path, [b'x'; 33])?;
        assert!(matches!(store.load(), Err(SettingsStoreError::TooLarge)));
        fs::remove_file(&path)?;
        fs::create_dir(&path)?;
        assert!(matches!(
            store.load(),
            Err(SettingsStoreError::TargetRefused)
        ));
        fs::remove_dir(&path)?;
        std::os::unix::fs::symlink("elsewhere.toml", &path)?;
        assert!(matches!(
            store.load(),
            Err(SettingsStoreError::TargetRefused)
        ));
        let missing_parent = SettingsStore::new(path.join("settings.toml"), 32);
        assert!(matches!(
            missing_parent.load(),
            Err(SettingsStoreError::TargetRefused)
        ));
        let missing_parent =
            SettingsStore::new(temporary.parent().join("missing/settings.toml"), 32);
        assert!(missing_parent.load()?.settings().is_none());
        Ok(())
    }

    #[test]
    fn settings_store_refuses_replaced_directory_even_when_settings_were_absent() -> TestResult {
        let temporary = TempSettings::new()?;
        let parent = temporary.parent().join("Aline");
        fs::create_dir(&parent)?;
        let store = SettingsStore::new(parent.join("settings.toml"), 128);
        let missing = store.load()?;
        fs::rename(&parent, temporary.parent().join("displaced"))?;
        fs::create_dir(&parent)?;

        assert!(matches!(
            store.save(&missing, &Settings::default()),
            Err(SettingsStoreError::TargetChanged)
        ));
        assert_eq!(fs::read_dir(parent)?.count(), 0);
        Ok(())
    }

    #[test]
    fn settings_store_preserves_the_winner_of_create_and_replace_conflicts() -> TestResult {
        let temporary = TempSettings::new()?;
        let path = temporary.file();
        let store = SettingsStore::new(path.clone(), 128);
        let missing = store.load()?;
        let older = b"[general]\nautosave = true\n";
        fs::write(&path, older)?;
        assert!(matches!(
            store.save(&missing, &Settings::default()),
            Err(SettingsStoreError::TargetChanged)
        ));
        assert_eq!(fs::read(&path)?, older);

        let read = store.load()?;
        let newer = b"[general]\nautosave = false\n";
        fs::write(&path, newer)?;
        assert!(matches!(
            store.save(&read, &Settings::default()),
            Err(SettingsStoreError::TargetChanged)
        ));
        assert_eq!(fs::read(&path)?, newer);
        assert_eq!(fs::read_dir(temporary.parent())?.count(), 1);
        Ok(())
    }

    #[test]
    fn settings_store_removes_its_staging_when_target_flags_refuse_replacement() -> TestResult {
        use std::process::Command;

        let temporary = TempSettings::new()?;
        let path = temporary.file();
        let original = b"[general]\nautosave = false\n";
        fs::write(&path, original)?;
        let mark_hidden = Command::new("/usr/bin/chflags")
            .arg("hidden")
            .arg(&path)
            .status()?;
        assert!(mark_hidden.success(), "无法准备非零 flags 的设置文件");

        let store = SettingsStore::new(path.clone(), 128);
        let before = store.load()?;
        for _ in 0..2 {
            assert!(store.save(&before, &Settings::default()).is_err());
            assert_eq!(fs::read(&path)?, original);
            assert_eq!(fs::read_dir(temporary.parent())?.count(), 1);
        }
        Ok(())
    }
}
