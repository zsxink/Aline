//! 从已安装目录取得有界、重新校验的主题候选。

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use aline_app_core::theme::{ThemeOrigin, ThemePackage};
use aline_plugin::theme_archive::ThemePaths;
use gpui::SvgRenderer;
use rustix::fd::OwnedFd;
use rustix::fs::{
    AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, Stat, flock, fstat, fsync, openat, statat,
};

use super::install::{
    CleanupBudget, DIRECTORY, ThemeInstallError, ThemeRecoveryOutcome, has_pending_marker,
    io_error, is_retained_stage, open_candidate, open_root, quarantine_pending_theme,
    remove_retained_stage, same_child, same_identity, same_root,
};
use super::{MIB, TIME_LIMIT, ThemeImportError, theme_path_key, validate_files};

/// 发现目录未能产生已校验候选的原因。
#[derive(Debug)]
pub enum ThemeDiscoveryError {
    /// 目录仍有未结算的安装标记。
    Pending,
    /// 主题文件或目录在读取期间变化。
    Changed,
    /// 普通目录、文件或 I/O 校验失败。
    Disk(ThemeInstallError),
    /// 文件集合、配置或资源不符合主题规范。
    Invalid(ThemeImportError),
}

/// 读取并校验一个磁盘主题候选。调用方传入可信的来源分类。
///
/// 调用方应在启动时先处理待结算目录。候选拥有本次验证的资源快照；
/// 含字体的包仍须经过字体完整性及激活准备，再进入可选注册表。
pub fn read_theme_directory(
    root: &Path,
    name: &str,
    origin: ThemeOrigin,
    renderer: &SvgRenderer,
    cancelled: impl Fn() -> bool,
) -> Result<(ThemePackage, BTreeMap<String, Vec<u8>>), ThemeDiscoveryError> {
    let started = Instant::now();
    let check = || {
        if cancelled() {
            Err(ThemeImportError::Cancelled)
        } else if started.elapsed() >= TIME_LIMIT {
            Err(ThemeImportError::Budget)
        } else {
            Ok(())
        }
    };
    check().map_err(ThemeDiscoveryError::Invalid)?;
    let parent = open_root(root).map_err(ThemeDiscoveryError::Disk)?;
    let directory = open_candidate(&parent, name).map_err(ThemeDiscoveryError::Disk)?;
    if has_pending_marker(&directory).map_err(ThemeDiscoveryError::Disk)? {
        return Err(ThemeDiscoveryError::Pending);
    }
    let mut reader = ReadDirectory {
        files: BTreeMap::new(),
        paths: ThemePaths::default(),
        bytes: 0,
        entries: 0,
        check,
    };
    reader.read(&directory, "")?;
    let origin = if origin == ThemeOrigin::Installed {
        super::builtin_copy::observed_origin(&parent, name, &directory)
    } else {
        origin
    };
    let package = validate_files(
        &reader.files,
        Some(name),
        |documents| ThemePackage::parse_existing(documents, origin),
        renderer,
        &reader.check,
    )
    .map_err(ThemeDiscoveryError::Invalid)?;
    if !same_root(root, &parent)
        || !same_child(&parent, name, &directory)
        || has_pending_marker(&directory).map_err(ThemeDiscoveryError::Disk)?
    {
        return Err(ThemeDiscoveryError::Changed);
    }
    Ok((package, reader.files))
}

/// 根目录扫描对单个主题的判定。
#[derive(Debug)]
pub enum ThemeDirectoryStatus {
    /// 主题配置及资源通过校验，且不携带需另行准备的字体。
    Available(Box<ThemePackage>),
    /// 主题通过资源校验，尚需准备随包字体。
    FontPreparationRequired(Box<ThemePackage>),
    /// 未结算的安装已隔离，或发现已保留的隔离条目。
    Quarantined,
    /// 保留的隐藏条目无法清理。其他主题仍可独立通过。
    CleanupFailed,
    /// 此条目无法使用。其他主题仍可独立通过。
    Rejected(ThemeDiscoveryError),
}

/// 枚举磁盘主题并整体返回候选表。根不可读、扫描取消或超过根扫描容量时返回错误，
/// 调用方应保留上一代注册表。私有准备和隔离条目受扫描时间及取消约束，
/// 不占用可用主题扫描容量。扫描可见主题前先清理上次遗留的隐藏条目；
/// 清理失败只登记独立诊断，不影响其他主题。关闭文件后仅保留配置，
/// 应用主题时须重新读取资源。
pub fn scan_theme_directory(
    root: &Path,
    max_entries: usize,
    renderer: &SvgRenderer,
    classify: impl Fn(&str) -> ThemeOrigin,
    cancelled: impl Fn() -> bool,
) -> Result<BTreeMap<String, ThemeDirectoryStatus>, ThemeDiscoveryError> {
    let parent = open_root(root).map_err(ThemeDiscoveryError::Disk)?;
    let parent_info = fstat(&parent).map_err(disk_error)?;
    let started = Instant::now();
    let check = || {
        if cancelled() {
            Err(ThemeDiscoveryError::Invalid(ThemeImportError::Cancelled))
        } else if started.elapsed() >= TIME_LIMIT {
            Err(budget())
        } else {
            Ok(())
        }
    };
    let mut names = Vec::new();
    let mut visited = 0;
    let mut retained_stages: Vec<String> = Vec::new();
    for entry in Dir::read_from(&parent).map_err(disk_error)? {
        check()?;
        let entry = entry.map_err(disk_error)?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        if let Ok(name) = name.to_str()
            && is_retained_stage(&parent, &parent_info, name)
        {
            retained_stages.push(name.to_owned());
            continue;
        }
        if visited >= max_entries {
            return Err(budget());
        }
        visited += 1;
        if let Ok(name) = name.to_str()
            && !name.starts_with('.')
        {
            names.push(name.to_owned());
        }
    }
    let mut statuses = BTreeMap::new();
    if !retained_stages.is_empty() {
        // 排他锁证明没有安装事务在途，此时才允许清理上次遗留的隐藏条目。
        if flock(&parent, FlockOperation::NonBlockingLockExclusive).is_ok() {
            let mut budget = CleanupBudget::new();
            for name in &retained_stages {
                // 枚举与删除之间须重新确认条目仍是可清理的私有条目。
                if !is_retained_stage(&parent, &parent_info, name) {
                    continue;
                }
                if remove_retained_stage(&parent, name, &mut budget).is_err() {
                    statuses.insert(name.clone(), ThemeDirectoryStatus::CleanupFailed);
                }
            }
            let _ = fsync(&parent);
            let _ = flock(&parent, FlockOperation::Unlock);
        } else if flock(&parent, FlockOperation::NonBlockingLockShared).is_ok() {
            // 仍有安装事务在途，本轮不清理，只报告保留条目。
            let names = retained_stages
                .iter()
                .filter(|name| is_retained_stage(&parent, &parent_info, name))
                .cloned()
                .collect::<Vec<_>>();
            let _ = flock(&parent, FlockOperation::Unlock);
            for name in names {
                statuses.insert(name, ThemeDirectoryStatus::Quarantined);
            }
        }
    }
    for name in names {
        check()?;
        let result =
            read_theme_directory(root, &name, classify(&name), renderer, || check().is_err());
        check()?;
        match result {
            Ok((package, _)) => {
                let status = if package.manifest().fonts().is_empty() {
                    ThemeDirectoryStatus::Available(Box::new(package))
                } else {
                    ThemeDirectoryStatus::FontPreparationRequired(Box::new(package))
                };
                statuses.insert(name, status);
            }
            Err(ThemeDiscoveryError::Pending) => {
                let status = match quarantine_pending_theme(root, &name) {
                    Ok(ThemeRecoveryOutcome::Quarantined) => ThemeDirectoryStatus::Quarantined,
                    Ok(_) => ThemeDirectoryStatus::Rejected(ThemeDiscoveryError::Changed),
                    Err(error) => ThemeDirectoryStatus::Rejected(ThemeDiscoveryError::Disk(error)),
                };
                statuses.insert(name, status);
            }
            Err(error) => {
                statuses.insert(name, ThemeDirectoryStatus::Rejected(error));
            }
        }
    }
    check()?;
    if !same_root(root, &parent) {
        return Err(ThemeDiscoveryError::Changed);
    }
    Ok(statuses)
}

struct ReadDirectory<C> {
    files: BTreeMap<String, Vec<u8>>,
    paths: ThemePaths,
    bytes: usize,
    entries: usize,
    check: C,
}

impl<C> ReadDirectory<C>
where
    C: Fn() -> Result<(), ThemeImportError>,
{
    fn read(&mut self, directory: &OwnedFd, prefix: &str) -> Result<(), ThemeDiscoveryError> {
        let before = fstat(directory).map_err(disk_error)?;
        for entry in Dir::read_from(directory).map_err(disk_error)? {
            (self.check)().map_err(ThemeDiscoveryError::Invalid)?;
            let entry = entry.map_err(disk_error)?;
            let name = entry
                .file_name()
                .to_str()
                .map_err(|_| invalid_resources(""))?;
            if matches!(name, "." | "..") {
                continue;
            }
            self.entries += 1;
            if self.entries > 512 {
                return Err(budget());
            }
            let path = format!("{prefix}{name}");
            let observed =
                statat(directory, name, AtFlags::SYMLINK_NOFOLLOW).map_err(disk_error)?;
            let kind = FileType::from_raw_mode(observed.st_mode);
            if kind == FileType::Directory {
                let path = format!("{path}/");
                self.record(&path, true)?;
                let child =
                    openat(directory, name, DIRECTORY, Mode::empty()).map_err(disk_error)?;
                if !same_identity(&fstat(&child).map_err(disk_error)?, &observed) {
                    return Err(ThemeDiscoveryError::Changed);
                }
                self.read(&child, &path)?;
            } else if kind == FileType::RegularFile && observed.st_nlink == 1 {
                self.record(&path, false)?;
                self.read_file(directory, name, path, &observed)?;
            } else {
                return Err(invalid_resources(&path));
            }
            if !unchanged(
                &observed,
                &statat(directory, name, AtFlags::SYMLINK_NOFOLLOW).map_err(disk_error)?,
            ) {
                return Err(ThemeDiscoveryError::Changed);
            }
        }
        if !unchanged(&before, &fstat(directory).map_err(disk_error)?) {
            return Err(ThemeDiscoveryError::Changed);
        }
        Ok(())
    }

    fn record(&mut self, path: &str, is_directory: bool) -> Result<(), ThemeDiscoveryError> {
        self.paths
            .record(path, is_directory, &theme_path_key)
            .map_err(|error| ThemeDiscoveryError::Invalid(ThemeImportError::Archive(error)))
    }

    fn read_file(
        &mut self,
        directory: &OwnedFd,
        name: &str,
        path: String,
        observed: &Stat,
    ) -> Result<(), ThemeDiscoveryError> {
        let fd = openat(
            directory,
            name,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(disk_error)?;
        if !unchanged(observed, &fstat(&fd).map_err(disk_error)?) {
            return Err(ThemeDiscoveryError::Changed);
        }
        let declared = usize::try_from(observed.st_size).map_err(|_| budget())?;
        let limit = (64 * MIB).min(128 * MIB - self.bytes);
        if declared > limit {
            return Err(budget());
        }
        let mut file = File::from(fd);
        let mut bytes = Vec::new();
        let mut buffer = [0; 32 * 1024];
        loop {
            (self.check)().map_err(ThemeDiscoveryError::Invalid)?;
            let n = file
                .read(&mut buffer)
                .map_err(|err| ThemeDiscoveryError::Disk(ThemeInstallError::Io(err.kind())))?;
            if n == 0 {
                break;
            }
            if n > declared - bytes.len() {
                return Err(ThemeDiscoveryError::Changed);
            }
            bytes.extend_from_slice(&buffer[..n]);
        }
        if bytes.len() != declared || !unchanged(observed, &fstat(&file).map_err(disk_error)?) {
            return Err(ThemeDiscoveryError::Changed);
        }
        self.bytes += bytes.len();
        self.files.insert(path, bytes);
        Ok(())
    }
}

fn unchanged(before: &Stat, after: &Stat) -> bool {
    same_identity(before, after)
        && before.st_mode == after.st_mode
        && before.st_nlink == after.st_nlink
        && before.st_size == after.st_size
        && before.st_mtime == after.st_mtime
        && before.st_mtime_nsec == after.st_mtime_nsec
        && before.st_ctime == after.st_ctime
        && before.st_ctime_nsec == after.st_ctime_nsec
}

fn disk_error(error: rustix::io::Errno) -> ThemeDiscoveryError {
    ThemeDiscoveryError::Disk(io_error(error))
}

/// 资源集合不合约定；`path` 是包内相对路径，空路径表示位置不可用。
fn invalid_resources(path: &str) -> ThemeDiscoveryError {
    ThemeDiscoveryError::Invalid(ThemeImportError::Resources {
        path: path.to_owned(),
    })
}

fn budget() -> ThemeDiscoveryError {
    ThemeDiscoveryError::Invalid(ThemeImportError::Budget)
}
