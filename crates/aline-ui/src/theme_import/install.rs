//! 在私有准备目录中写完主题，再用目录句柄原子发布。

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::fd::OwnedFd;
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, Stat, flock, fstat,
    fsync, mkdirat, openat, renameat_with, statat, unlinkat,
};
use rustix::io::Errno;

use aline_app_core::theme::ThemePackage;

use super::ThemeImportCandidate;

pub(super) const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const PRIVATE_DIR: Mode = Mode::RUSR.union(Mode::WUSR).union(Mode::XUSR);
const PRIVATE_FILE: Mode = Mode::RUSR.union(Mode::WUSR);
const PENDING_MARKER: &str = ".aline-install-pending";
const STAGE_PREFIX: &str = ".aline-theme-";
const CLEANUP_ENTRY_LIMIT: usize = 512;
const CLEANUP_TIME_LIMIT: Duration = Duration::from_secs(2);
static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

/// 主题目录发布的结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeInstallOutcome<T> {
    /// 新目录已经发布并同步，携带可一次采纳的注册表候选。
    Published(T),
    /// 提交系统调用成功，但同步或目录身份复核失败。须刷新观察后结算。
    PublishedUncertain,
    /// 注册表候选被拒绝，新目录已隔离。
    RegistryRejected,
}

/// 主题目录未发布的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeInstallError {
    /// 目标目录已经存在。
    Conflict,
    /// 操作已取消。
    Cancelled,
    /// 携带字体的包尚需完整性和激活准备。
    FontPreparationRequired,
    /// 主题根或暂存目录在提交前被替换。
    TargetChanged,
    /// 根目录、准备或发布失败。
    Io(io::ErrorKind),
    /// 发布前失败，并且私有准备目录未能回收。
    Cleanup,
}

impl ThemeImportCandidate {
    /// 在已创建的应用主题根目录中发布无字体候选。
    ///
    /// 注册表准备只生成候选，不改变可见状态。只有收到 `Published`
    /// 后才采纳候选。崩溃中断留下待结算标记，发现入口须在扫描前排除它。
    pub fn publish_without_fonts<T>(
        self,
        root: &Path,
        cancelled: impl Fn() -> bool,
        prepare_registry: impl FnOnce(&ThemePackage) -> Option<T>,
    ) -> Result<ThemeInstallOutcome<T>, ThemeInstallError> {
        let (package, archive) = self.into_parts();
        if !package.manifest().fonts().is_empty() {
            return Err(ThemeInstallError::FontPreparationRequired);
        }
        publish_files(
            root,
            &package,
            archive.into_files(),
            cancelled,
            |package, _, _| prepare_registry(package),
        )
    }
}

pub(super) fn publish_files<T>(
    root: &Path,
    package: &ThemePackage,
    files: impl IntoIterator<Item = (String, Vec<u8>)>,
    cancelled: impl Fn() -> bool,
    prepare_registry: impl FnOnce(&ThemePackage, &OwnedFd, &OwnedFd) -> Option<T>,
) -> Result<ThemeInstallOutcome<T>, ThemeInstallError> {
    check_cancelled(&cancelled)?;
    let root_path = root;
    let root = open_root(root_path)?;
    lock_root(&root)?;
    let mut stage = Staging::create(&root)?;
    let prepared = (|| {
        for (relative, bytes) in files {
            check_cancelled(&cancelled)?;
            stage.write(&relative, &bytes)?;
        }
        stage.write(PENDING_MARKER, package.manifest().id().as_bytes())?;
        for directory in stage.directories.iter().rev() {
            fsync(&directory.fd).map_err(io_error)?;
        }
        check_cancelled(&cancelled)?;
        if !same_root(root_path, &root) || !stage.matches_tree(&stage.directories[0].name) {
            return Err(ThemeInstallError::TargetChanged);
        }
        renameat_with(
            &root,
            &stage.directories[0].name,
            &root,
            package.manifest().id(),
            RenameFlags::NOREPLACE,
        )
        .map_err(|error| match error {
            Errno::EXIST | Errno::NOTEMPTY => ThemeInstallError::Conflict,
            _ => io_error(error),
        })
    })();
    if let Err(error) = prepared {
        return if stage.discard() {
            Err(error)
        } else {
            Err(ThemeInstallError::Cleanup)
        };
    }
    let id = package.manifest().id();
    let matches = || same_root(root_path, &root) && stage.matches_tree(id);
    if fsync(&root).is_err() || !matches() {
        return Ok(ThemeInstallOutcome::PublishedUncertain);
    }
    let Some(registry) = prepare_registry(package, &root, &stage.directories[0].fd) else {
        let quarantined = matches()
            && renameat_with(
                &root,
                id,
                &root,
                &stage.directories[0].name,
                RenameFlags::NOREPLACE,
            )
            .is_ok()
            && fsync(&root).is_ok()
            && same_root(root_path, &root)
            && stage.matches_tree(&stage.directories[0].name);
        return Ok(if quarantined {
            ThemeInstallOutcome::RegistryRejected
        } else {
            ThemeInstallOutcome::PublishedUncertain
        });
    };
    let new_directory = &stage.directories[0].fd;
    if !matches()
        || unlinkat(new_directory, PENDING_MARKER, AtFlags::empty()).is_err()
        || fsync(new_directory).is_err()
    {
        return Ok(ThemeInstallOutcome::PublishedUncertain);
    }
    stage.directories[0]
        .files
        .retain(|(name, _)| name != PENDING_MARKER);
    if !same_root(root_path, &root)
        || !stage.matches_tree(id)
        || has_pending_marker(&stage.directories[0].fd) != Ok(false)
    {
        return Ok(ThemeInstallOutcome::PublishedUncertain);
    }
    Ok(ThemeInstallOutcome::Published(registry))
}

/// 检查发现候选是否带有未结算标记。调用方遇到 true 或错误时须将它排除。
pub fn theme_install_pending(root: &Path, name: &str) -> Result<bool, ThemeInstallError> {
    let root = open_root(root)?;
    let directory = open_candidate(&root, name)?;
    has_pending_marker(&directory)
}

pub(super) fn open_candidate(root: &OwnedFd, name: &str) -> Result<OwnedFd, ThemeInstallError> {
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
        return Err(ThemeInstallError::Io(io::ErrorKind::InvalidInput));
    }
    openat(root, name, DIRECTORY, Mode::empty()).map_err(io_error)
}

pub(super) fn has_pending_marker(directory: &OwnedFd) -> Result<bool, ThemeInstallError> {
    match statat(directory, PENDING_MARKER, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(io_error(error)),
    }
}

/// 启动恢复处理未结算主题后的结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeRecoveryOutcome {
    /// 此目录未携带标记。
    NotPending,
    /// 中断的目录已移到隐藏位置，内容仍保留。
    Quarantined,
    /// 移动完成，但同步或目录身份无法确认。扫描前须重新观察。
    QuarantinedUncertain,
}

/// 保留并隔离一个带未结算标记的主题目录。与安装共用根目录排他锁。
pub fn quarantine_pending_theme(
    root: &Path,
    name: &str,
) -> Result<ThemeRecoveryOutcome, ThemeInstallError> {
    let parent = open_root(root)?;
    lock_root(&parent)?;
    let directory = open_candidate(&parent, name)?;
    if !has_pending_marker(&directory)? {
        return Ok(ThemeRecoveryOutcome::NotPending);
    }
    let quarantine = stage_name()?;
    if !same_root(root, &parent) || !same_child(&parent, name, &directory) {
        return Err(ThemeInstallError::TargetChanged);
    }
    renameat_with(&parent, name, &parent, &quarantine, RenameFlags::NOREPLACE).map_err(io_error)?;
    Ok(
        if fsync(&parent).is_ok()
            && same_root(root, &parent)
            && same_child(&parent, &quarantine, &directory)
        {
            ThemeRecoveryOutcome::Quarantined
        } else {
            ThemeRecoveryOutcome::QuarantinedUncertain
        },
    )
}

fn lock_root(root: &OwnedFd) -> Result<(), ThemeInstallError> {
    flock(root, FlockOperation::NonBlockingLockExclusive).map_err(io_error)
}

fn check_cancelled(cancelled: &impl Fn() -> bool) -> Result<(), ThemeInstallError> {
    if cancelled() {
        Err(ThemeInstallError::Cancelled)
    } else {
        Ok(())
    }
}

pub(super) fn io_error(error: Errno) -> ThemeInstallError {
    ThemeInstallError::Io(io::Error::from(error).kind())
}

fn open_directory_chain(path: &Path) -> Result<OwnedFd, ThemeInstallError> {
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) || components.as_path().as_os_str().is_empty()
    {
        return Err(ThemeInstallError::Io(io::ErrorKind::InvalidInput));
    }
    let mut directory = openat(CWD, "/", DIRECTORY, Mode::empty()).map_err(io_error)?;
    for part in components {
        let Component::Normal(name) = part else {
            return Err(ThemeInstallError::Io(io::ErrorKind::InvalidInput));
        };
        directory = openat(&directory, name, DIRECTORY, Mode::empty()).map_err(io_error)?;
    }
    Ok(directory)
}

pub(super) fn open_root(path: &Path) -> Result<OwnedFd, ThemeInstallError> {
    let directory = open_directory_chain(path)?;
    let metadata = fstat(&directory).map_err(io_error)?;
    if Mode::from_raw_mode(metadata.st_mode).intersects(Mode::RWXG | Mode::RWXO) {
        return Err(ThemeInstallError::Io(io::ErrorKind::PermissionDenied));
    }
    Ok(directory)
}

/// 在系统配置目录中按句柄建立应用目录及主题根，拒绝遇到的符号链接。
pub(crate) fn prepare_install_root(path: &Path) -> Result<(), ThemeInstallError> {
    let invalid_path = ThemeInstallError::Io(io::ErrorKind::InvalidInput);
    let parent = path.parent().ok_or(invalid_path)?;
    let system_directory = parent.parent().ok_or(invalid_path)?;
    let app_name = parent.file_name().ok_or(invalid_path)?;
    let root_name = path.file_name().ok_or(invalid_path)?;
    let dir = open_directory_chain(system_directory)?;
    let app = ensure_child_directory(&dir, app_name)?;
    ensure_child_directory(&app, root_name)?;
    open_root(path).map(|_| ())
}

fn ensure_child_directory(
    parent: &OwnedFd,
    name: &std::ffi::OsStr,
) -> Result<OwnedFd, ThemeInstallError> {
    match mkdirat(parent, name, PRIVATE_DIR) {
        Ok(()) => fsync(parent).map_err(io_error)?,
        Err(Errno::EXIST) => {}
        Err(error) => return Err(io_error(error)),
    }
    openat(parent, name, DIRECTORY, Mode::empty()).map_err(io_error)
}

pub(super) fn same_root(path: &Path, original: &OwnedFd) -> bool {
    open_root(path).is_ok_and(|current| {
        fstat(&current)
            .is_ok_and(|stat| fstat(original).is_ok_and(|expected| same_identity(&stat, &expected)))
    })
}

pub(super) fn same_child(parent: &OwnedFd, name: &str, original: &OwnedFd) -> bool {
    statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|stat| fstat(original).is_ok_and(|expected| same_identity(&stat, &expected)))
}

pub(super) fn same_identity(actual: &Stat, expected: &Stat) -> bool {
    actual.st_dev == expected.st_dev && actual.st_ino == expected.st_ino
}

struct Directory {
    name: String,
    parent: Option<usize>,
    fd: OwnedFd,
    files: Vec<(String, Stat)>,
}

impl Directory {
    fn create(
        parent: &OwnedFd,
        name: String,
        index: Option<usize>,
    ) -> Result<Self, ThemeInstallError> {
        mkdirat(parent, &name, PRIVATE_DIR).map_err(io_error)?;
        // 打不开已创建目录时不能安全确认路径仍属于本次准备，留给隔离清理。
        let fd = openat(parent, &name, DIRECTORY, Mode::empty())
            .map_err(|_| ThemeInstallError::Cleanup)?;
        Ok(Self {
            name,
            parent: index,
            fd,
            files: Vec::new(),
        })
    }
}

pub(super) fn stage_name() -> Result<String, ThemeInstallError> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ThemeInstallError::Io(io::ErrorKind::Other))?
        .as_nanos();
    let sequence = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
    Ok(format!(
        "{STAGE_PREFIX}{}-{time:x}-{sequence}",
        std::process::id()
    ))
}

pub(super) fn is_retained_stage(parent: &OwnedFd, parent_info: &Stat, name: &str) -> bool {
    let Some(suffix) = name.strip_prefix(STAGE_PREFIX) else {
        return false;
    };
    let mut fields = suffix.split('-');
    let (Some(pid), Some(time), Some(sequence), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    if pid.parse::<u32>().is_err()
        || !pid.bytes().all(|byte| byte.is_ascii_digit())
        || u128::from_str_radix(time, 16).is_err()
        || !time.bytes().all(|byte| byte.is_ascii_hexdigit())
        || sequence.parse::<u64>().is_err()
        || !sequence.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    // 历史目录没有可用于安全删除的所有权记录，只识别保留命名空间内的私有条目。
    statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|metadata| {
        metadata.st_uid == parent_info.st_uid
            && !Mode::from_raw_mode(metadata.st_mode).intersects(Mode::RWXG | Mode::RWXO)
            && match FileType::from_raw_mode(metadata.st_mode) {
                FileType::Directory => true,
                FileType::RegularFile => metadata.st_nlink == 1,
                _ => false,
            }
    })
}

/// 清理保留条目的失败原因。
#[derive(Clone, Copy, Debug)]
pub(super) enum CleanupError {
    /// 磁盘操作失败。
    Disk,
    /// 超过本次清理的条目或耗时预算。
    Budget,
}

/// 单次清理的条目数与耗时预算。
///
/// 预算用尽即停止清理；已删除的部分保留，下次扫描继续处理剩余条目。
pub(super) struct CleanupBudget {
    entries: usize,
    deadline: Instant,
}

impl CleanupBudget {
    /// 开始一次受限清理。
    pub(super) fn new() -> Self {
        Self {
            entries: 0,
            deadline: Instant::now() + CLEANUP_TIME_LIMIT,
        }
    }

    /// 记一次访问；超限时给出预算不足。
    fn take(&mut self) -> Result<(), CleanupError> {
        self.entries += 1;
        if self.entries > CLEANUP_ENTRY_LIMIT || Instant::now() >= self.deadline {
            Err(CleanupError::Budget)
        } else {
            Ok(())
        }
    }
}

/// 递归删除保留的暂存或隔离条目。
///
/// 只按目录句柄相对删除，不跟随符号链接：链接只解除自身，不触碰目标。
pub(super) fn remove_retained_stage(
    parent: &OwnedFd,
    name: &str,
    budget: &mut CleanupBudget,
) -> Result<(), CleanupError> {
    let name = CString::new(name).map_err(|_| CleanupError::Budget)?;
    remove_entry(parent, &name, budget)
}

fn remove_entry(
    parent: &OwnedFd,
    name: &CStr,
    budget: &mut CleanupBudget,
) -> Result<(), CleanupError> {
    budget.take()?;
    let observed =
        statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| CleanupError::Disk)?;
    if FileType::from_raw_mode(observed.st_mode) == FileType::Directory {
        // 重新打开并复核身份，避免删掉被替换后的同名路径。
        let directory =
            openat(parent, name, DIRECTORY, Mode::empty()).map_err(|_| CleanupError::Disk)?;
        let current = fstat(&directory).map_err(|_| CleanupError::Disk)?;
        if !same_identity(&observed, &current) {
            return Err(CleanupError::Disk);
        }
        remove_children(&directory, budget)?;
        unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(|_| CleanupError::Disk)
    } else {
        unlinkat(parent, name, AtFlags::empty()).map_err(|_| CleanupError::Disk)
    }
}

fn remove_children(directory: &OwnedFd, budget: &mut CleanupBudget) -> Result<(), CleanupError> {
    for entry in Dir::read_from(directory).map_err(|_| CleanupError::Disk)? {
        let entry = entry.map_err(|_| CleanupError::Disk)?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        remove_entry(directory, name, budget)?;
    }
    Ok(())
}

struct Staging<'a> {
    root: &'a OwnedFd,
    directories: Vec<Directory>,
}

impl<'a> Staging<'a> {
    fn create(root: &'a OwnedFd) -> Result<Self, ThemeInstallError> {
        let name = stage_name()?;
        Ok(Self {
            root,
            directories: vec![Directory::create(root, name, None)?],
        })
    }

    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), ThemeInstallError> {
        let mut parts = path.split('/').peekable();
        let mut parent = 0;
        while let Some(name) = parts.next() {
            if parts.peek().is_none() {
                let directory = &mut self.directories[parent];
                let fd = openat(
                    &directory.fd,
                    name,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    PRIVATE_FILE,
                )
                .map_err(io_error)?;
                let identity = fstat(&fd).map_err(io_error)?;
                directory.files.push((name.to_owned(), identity));
                let mut file = File::from(fd);
                file.write_all(bytes)
                    .and_then(|()| file.sync_all())
                    .map_err(|error| ThemeInstallError::Io(error.kind()))?;
                let written = fstat(&file).map_err(io_error)?;
                if let Some((_, expected)) = directory.files.last_mut() {
                    *expected = written;
                }
                return Ok(());
            }
            if let Some(index) = self
                .directories
                .iter()
                .position(|entry| entry.parent == Some(parent) && entry.name == name)
            {
                parent = index;
            } else {
                let directory =
                    Directory::create(&self.directories[parent].fd, name.to_owned(), Some(parent))?;
                parent = self.directories.len();
                self.directories.push(directory);
            }
        }
        Err(ThemeInstallError::Io(io::ErrorKind::InvalidInput))
    }

    fn matches_tree(&self, root_name: &str) -> bool {
        self.directories
            .iter()
            .enumerate()
            .all(|(index, directory)| {
                let (parent, name) = directory.parent.map_or((self.root, root_name), |index| {
                    (&self.directories[index].fd, directory.name.as_str())
                });
                let expected_entries = directory.files.len()
                    + self
                        .directories
                        .iter()
                        .filter(|child| child.parent == Some(index))
                        .count();
                same_child(parent, name, &directory.fd)
                    && matching_entry_count(&directory.fd, expected_entries)
                    && directory.files.iter().all(|(file, expected)| {
                        statat(&directory.fd, file, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(
                            |current| {
                                same_identity(&current, expected)
                                    && current.st_nlink == 1
                                    && current.st_size == expected.st_size
                                    && current.st_mtime == expected.st_mtime
                                    && current.st_mtime_nsec == expected.st_mtime_nsec
                                    && current.st_ctime == expected.st_ctime
                                    && current.st_ctime_nsec == expected.st_ctime_nsec
                            },
                        )
                    })
            })
    }

    fn discard(&self) -> bool {
        let mut complete = true;
        for directory in self.directories.iter().rev() {
            for (file, expected) in &directory.files {
                complete &= statat(&directory.fd, file, AtFlags::SYMLINK_NOFOLLOW)
                    .is_ok_and(|current| same_identity(&current, expected))
                    && unlinkat(&directory.fd, file, AtFlags::empty()).is_ok();
            }
            let parent = directory
                .parent
                .map_or(self.root, |index| &self.directories[index].fd);
            complete &= same_child(parent, &directory.name, &directory.fd)
                && unlinkat(parent, &directory.name, AtFlags::REMOVEDIR).is_ok();
        }
        complete
    }
}

fn matching_entry_count(directory: &OwnedFd, expected: usize) -> bool {
    let Ok(entries) = Dir::read_from(directory) else {
        return false;
    };
    let mut count = 0;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        if !matches!(entry.file_name().to_bytes(), b"." | b"..") {
            count += 1;
            if count > expected {
                return false;
            }
        }
    }
    count == expected
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
        path::PathBuf,
        sync::{Arc, atomic::AtomicUsize},
    };

    use gpui::SvgRenderer;

    use super::*;

    struct TestRoot(PathBuf);

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_unsettled_install_stays_out_of_discovery() -> Result<(), Box<dyn std::error::Error>> {
        let parent = fs::canonicalize(std::env::temp_dir())?;
        let root = TestRoot(parent.join(format!(
            "aline-theme-recovery-{}-{}",
            std::process::id(),
            NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
        )));
        fs::DirBuilder::new().mode(0o700).create(&root.0)?;
        let renderer = SvgRenderer::new(Arc::new(()));
        let bytes = include_bytes!("../../../../scripts/fixtures/m4-v04-v06/minimal-theme.zip");
        let candidate = || {
            ThemeImportCandidate::validate(bytes, &renderer, || false)
                .map_err(|error| format!("{error:?}"))
        };
        let id = "simple-note";
        let read = || {
            super::super::read_theme_directory(
                &root.0,
                id,
                aline_app_core::theme::ThemeOrigin::Installed,
                &renderer,
                || false,
            )
        };

        let scan = |limit| {
            super::super::scan_theme_directory(
                &root.0,
                limit,
                &renderer,
                |_| aline_app_core::theme::ThemeOrigin::Installed,
                || false,
            )
            .map_err(|error| format!("{error:?}"))
        };

        let attempted_recovery = std::cell::Cell::new(None);
        assert_eq!(
            candidate()?.publish_without_fonts::<()>(
                &root.0,
                || false,
                |_| {
                    attempted_recovery.set(Some(quarantine_pending_theme(&root.0, id)));
                    None
                }
            ),
            Ok(ThemeInstallOutcome::RegistryRejected)
        );
        assert!(!root.0.join(id).exists());
        assert_eq!(
            attempted_recovery.get(),
            Some(Err(ThemeInstallError::Io(io::ErrorKind::WouldBlock)))
        );

        let pending = candidate()?;
        let concurrent_scan_ok = std::sync::atomic::AtomicBool::new(false);
        let unwound = std::panic::catch_unwind(|| {
            let _ = pending.publish_without_fonts::<()>(
                &root.0,
                || false,
                |_| {
                    let renderer = SvgRenderer::new(Arc::new(()));
                    let during_install = super::super::scan_theme_directory(
                        &root.0,
                        1,
                        &renderer,
                        |_| aline_app_core::theme::ThemeOrigin::Installed,
                        || false,
                    );
                    let valid = during_install.is_ok_and(|entries| {
                        entries.len() == 1
                            && matches!(
                                entries.get(id),
                                Some(super::super::ThemeDirectoryStatus::Rejected(
                                    super::super::ThemeDiscoveryError::Disk(ThemeInstallError::Io(
                                        io::ErrorKind::WouldBlock
                                    ))
                                ))
                            )
                    });
                    concurrent_scan_ok.store(valid, Ordering::Relaxed);
                    std::panic::resume_unwind(Box::new("注册表准备中断"));
                },
            );
        });
        assert!(unwound.is_err());
        assert!(concurrent_scan_ok.load(Ordering::Relaxed));
        assert_eq!(theme_install_pending(&root.0, id), Ok(true));
        assert!(matches!(
            read(),
            Err(super::super::ThemeDiscoveryError::Pending)
        ));
        assert!(matches!(
            scan(16)?.get(id),
            Some(super::super::ThemeDirectoryStatus::Quarantined)
        ));
        assert!(!root.0.join(id).exists());
        // 上次失败发布遗留的隐藏条目已在扫描前清理，只剩本次隔离产生的条目。
        assert_eq!(fs::read_dir(&root.0)?.count(), 1);

        assert_eq!(
            candidate()?.publish_without_fonts(
                &root.0,
                || false,
                |package| Some(package.manifest().id().to_owned())
            ),
            Ok(ThemeInstallOutcome::Published(id.to_owned()))
        );
        assert_eq!(theme_install_pending(&root.0, id), Ok(false));
        assert_eq!(
            quarantine_pending_theme(&root.0, id),
            Ok(ThemeRecoveryOutcome::NotPending)
        );
        let (loaded, files) = read().map_err(|error| format!("{error:?}"))?;
        assert_eq!(loaded.manifest().id(), id);
        assert_eq!(files.len(), 7);

        let entries = scan(1)?;
        // 隐藏条目已被清理，不再作为隔离条目出现在结果里。
        assert_eq!(entries.len(), 1);
        assert!(matches!(
            entries.get(id),
            Some(super::super::ThemeDirectoryStatus::Available(_))
        ));
        assert_eq!(
            entries
                .iter()
                .filter(|(name, status)| {
                    name.starts_with(STAGE_PREFIX)
                        && matches!(status, super::super::ThemeDirectoryStatus::Quarantined)
                })
                .count(),
            0
        );
        // 精确命名但不是私有普通条目的对象不能藏过扫描计数，也不能被清理。
        let alias = root
            .0
            .join(stage_name().map_err(|error| format!("{error:?}"))?);
        symlink(id, &alias)?;
        assert!(scan(1).is_err());
        assert!(fs::symlink_metadata(&alias)?.is_symlink());
        fs::remove_file(alias)?;
        assert_eq!(fs::read_dir(&root.0)?.count(), 1);

        fs::create_dir(root.0.join("damaged-theme"))?;
        assert!(scan(0).is_err());
        let entries = scan(2)?;
        assert_eq!(entries.len(), 2);
        assert!(matches!(
            entries.get(id),
            Some(super::super::ThemeDirectoryStatus::Available(_))
        ));
        assert!(matches!(
            entries.get("damaged-theme"),
            Some(super::super::ThemeDirectoryStatus::Rejected(_))
        ));

        let installed = root.0.join(id);
        let preview = installed.join("previews/dark.png");
        fs::remove_file(&preview)?;
        symlink("light.png", &preview)?;
        assert!(matches!(
            read(),
            Err(super::super::ThemeDiscoveryError::Invalid(_))
        ));
        fs::remove_file(&preview)?;
        assert!(matches!(
            read(),
            Err(super::super::ThemeDiscoveryError::Invalid(_))
        ));
        fs::hard_link(installed.join("previews/light.png"), &preview)?;
        assert!(matches!(
            read(),
            Err(super::super::ThemeDiscoveryError::Invalid(_))
        ));
        fs::remove_file(&preview)?;
        fs::copy(installed.join("previews/light.png"), preview)?;
        assert!(read().is_ok());

        let manifest_path = installed.join("theme.json");
        let manifest = fs::read_to_string(&manifest_path)?;
        let renamed = manifest.replace("previews/light.png", "previews/浅色.png");
        assert_ne!(renamed, manifest);
        fs::rename(
            installed.join("previews/light.png"),
            installed.join("previews/浅色.png"),
        )?;
        fs::write(manifest_path, renamed)?;
        assert!(read().is_ok());

        fs::write(installed.join("额外.txt"), b"unlisted")?;
        assert!(matches!(
            read(),
            Err(super::super::ThemeDiscoveryError::Invalid(
                super::super::ThemeImportError::Resources { .. }
            ))
        ));
        Ok(())
    }

    #[test]
    fn install_preserves_existing_directory_and_discards_cancelled_stage()
    -> Result<(), Box<dyn std::error::Error>> {
        let parent = fs::canonicalize(std::env::temp_dir())?;
        let root = TestRoot(parent.join(format!(
            "aline-theme-install-{}-{}",
            std::process::id(),
            NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
        )));
        fs::DirBuilder::new().mode(0o700).create(&root.0)?;
        let renderer = SvgRenderer::new(Arc::new(()));
        let bytes = include_bytes!("../../../../scripts/fixtures/m4-v04-v06/minimal-theme.zip");
        let candidate = || {
            ThemeImportCandidate::validate(bytes, &renderer, || false)
                .map_err(|error| format!("{error:?}"))
        };
        let target = root.0.join("simple-note");

        let calls = AtomicUsize::new(0);
        assert_eq!(
            candidate()?.publish_without_fonts(
                &root.0,
                || calls.fetch_add(1, Ordering::Relaxed) >= 3,
                |_| Some(())
            ),
            Err(ThemeInstallError::Cancelled)
        );
        assert_eq!(fs::read_dir(&root.0)?.count(), 0);
        fs::create_dir(&target)?;
        assert_eq!(
            candidate()?.publish_without_fonts(&root.0, || false, |_| Some(())),
            Err(ThemeInstallError::Conflict)
        );
        assert_eq!(fs::read_dir(&target)?.count(), 0);
        assert_eq!(fs::read_dir(&root.0)?.count(), 1);
        fs::write(target.join("theme.json"), b"original")?;
        assert_eq!(
            candidate()?.publish_without_fonts(&root.0, || false, |_| Some(())),
            Err(ThemeInstallError::Conflict)
        );
        assert_eq!(fs::read(target.join("theme.json"))?, b"original");

        let alias = root.0.join("alias");
        symlink(&root.0, &alias)?;
        assert!(matches!(
            candidate()?.publish_without_fonts(&alias, || false, |_| Some(())),
            Err(ThemeInstallError::Io(_))
        ));
        fs::remove_file(alias)?;
        fs::remove_dir_all(&target)?;

        let moved = root.0.join(".moved-by-test");
        let calls = AtomicUsize::new(0);
        let replacement = std::cell::RefCell::new(None);
        let result = candidate()?.publish_without_fonts(
            &root.0,
            || {
                // 第九次检查在七个资源都写完之后、发布之前。
                if calls.fetch_add(1, Ordering::Relaxed) == 8 {
                    let swap = (|| -> io::Result<PathBuf> {
                        let stage = fs::read_dir(&root.0)?
                            .next()
                            .ok_or_else(|| io::Error::other("缺少准备目录"))??
                            .path();
                        fs::rename(&stage, &moved)?;
                        fs::create_dir(&stage)?;
                        Ok(stage)
                    })();
                    replacement.replace(Some(swap));
                }
                false
            },
            |_| Some(()),
        );
        let replacement = replacement.into_inner().ok_or("未运行替换夹具")??;
        assert_eq!(result, Err(ThemeInstallError::Cleanup));
        assert!(replacement.is_dir());
        assert!(!target.exists());
        fs::remove_dir(replacement)?;
        fs::remove_dir_all(moved)?;

        assert_eq!(
            candidate()?.publish_without_fonts(&root.0, || false, |_| Some(())),
            Ok(ThemeInstallOutcome::Published(()))
        );
        assert!(target.join("previews/dark.png").is_file());
        assert_eq!(fs::read_dir(&root.0)?.count(), 1);
        Ok(())
    }

    #[test]
    fn retained_stage_is_cleaned_before_discovery() -> Result<(), Box<dyn std::error::Error>> {
        let parent = fs::canonicalize(std::env::temp_dir())?;
        let root = TestRoot(parent.join(format!(
            "aline-theme-cleanup-{}-{}",
            std::process::id(),
            NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
        )));
        fs::DirBuilder::new().mode(0o700).create(&root.0)?;
        let renderer = SvgRenderer::new(Arc::new(()));

        // 保留命名空间里的隐藏条目：内含子目录、文件与指向目录外的符号链接。
        let stage = root
            .0
            .join(stage_name().map_err(|error| format!("{error:?}"))?);
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        fs::create_dir(stage.join("previews"))?;
        fs::write(stage.join("previews/dark.png"), b"png")?;
        let outside = parent.join(format!(
            "aline-theme-outside-{}-{}",
            std::process::id(),
            NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&outside, b"keep")?;
        symlink(&outside, stage.join("link"))?;

        let entries = super::super::scan_theme_directory(
            &root.0,
            16,
            &renderer,
            |_| aline_app_core::theme::ThemeOrigin::Installed,
            || false,
        )
        .map_err(|error| format!("{error:?}"))?;

        assert!(!stage.exists(), "保留条目应在扫描可见主题前清理");
        assert_eq!(fs::read(&outside)?, b"keep", "符号链接目标不受清理影响");
        fs::remove_file(&outside)?;
        assert!(entries.is_empty(), "隐藏条目不算主题，也不产生诊断");
        Ok(())
    }

    #[test]
    fn cleanup_failure_is_reported_on_its_own() -> Result<(), Box<dyn std::error::Error>> {
        let parent = fs::canonicalize(std::env::temp_dir())?;
        let root = TestRoot(parent.join(format!(
            "aline-theme-cleanup-fail-{}-{}",
            std::process::id(),
            NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
        )));
        fs::DirBuilder::new().mode(0o700).create(&root.0)?;
        let renderer = SvgRenderer::new(Arc::new(()));

        let name = stage_name().map_err(|error| format!("{error:?}"))?;
        let stage = root.0.join(&name);
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        fs::write(stage.join("theme.json"), b"{}")?;

        // 目录不可写时删除失败，清理结果按实际状态断言。
        let original = fs::metadata(&root.0)?.permissions();
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o500))?;
        let entries = super::super::scan_theme_directory(
            &root.0,
            16,
            &renderer,
            |_| aline_app_core::theme::ThemeOrigin::Installed,
            || false,
        )
        .map_err(|error| format!("{error:?}"))?;
        fs::set_permissions(&root.0, original)?;

        if stage.exists() {
            assert!(matches!(
                entries.get(&name),
                Some(super::super::ThemeDirectoryStatus::CleanupFailed)
            ));
        } else {
            // 以特权运行时清理仍然成功，此时不留下诊断。
            assert!(!entries.contains_key(&name));
        }
        Ok(())
    }
}
