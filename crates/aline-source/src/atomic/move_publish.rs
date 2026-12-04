//! 用户文件的同卷排他移动发布。
//!
//! 平台能力来自任务 1.3 的探针：`renamex_np(RENAME_EXCL)` 在目标存在时返回
//! `EEXIST` 且双方字节与身份不变，检查后抢占的目标同样被拒绝；Darwin 的
//! `renamex_np` 以 `AT_FDCWD` 调用同一 `renameatx_np`。本模块经已准入的
//! `renameatx_np` 传入 `RENAME_EXCL`（`docs/decisions.md` §44 的 extern 函数
//! 清单未变），不新增 extern 函数、文件或平台。
//!
//! 只发布同卷移动；`EXDEV` 明确失败关闭，跨卷移动须由应用层复制、校验、删除，
//! 不在本模块实现。发布结果区分未发布、已发布并确认、已发布但无法确认三种：
//! 未确认时调用方必须暂停相关写入并重新观察磁盘身份，禁止盲目重试、删除源或
//! 伪造回滚（M5 design「路径变更与故障边界」第 3 条）。
//!
//! 边界：父目录解析符号链接后以打开句柄固定，`renameatx_np` 经该句柄执行，
//! 不受发布瞬间的中间组件重定向影响；发布前后的身份读取仍按路径观察，若路径链
//! 在打开后变化，只会得到失败关闭或未确认结果。发布前源身份复核与 `renameatx_np`
//! 之间仍有一个不可消除的窗口。本模块不声称跨进程 CAS，也不把父目录身份与预检时
//! 比较（预检未记录父目录身份，见 6.1 边界）。

use std::io;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
use std::ffi::CString;
#[cfg(target_os = "macos")]
use std::fs::File;

use crate::fs::FileIdentity;
#[cfg(target_os = "macos")]
use crate::fs::{FsError, file_identity};

#[cfg(target_os = "macos")]
use super::platform;

/// `sys/errno.h`：源路径不存在。
#[cfg(target_os = "macos")]
const ENOENT: i32 = 2;
/// `sys/errno.h`：操作不被允许。
#[cfg(target_os = "macos")]
const EPERM: i32 = 1;
/// `sys/errno.h`：权限不足。
#[cfg(target_os = "macos")]
const EACCES: i32 = 13;
/// `sys/errno.h`：目标已存在。
#[cfg(target_os = "macos")]
const EEXIST: i32 = 17;
/// `sys/errno.h`：源与目标跨卷。
#[cfg(target_os = "macos")]
const EXDEV: i32 = 18;
/// `sys/errno.h`：只读文件系统。
#[cfg(target_os = "macos")]
const EROFS: i32 = 30;

/// 一次排他移动的发布结果。
#[must_use]
#[derive(Debug)]
pub enum ExclusiveMoveOutcome {
    /// 未发布：源与既有目标都未被本操作修改。
    Unpublished(ExclusiveMoveError),
    /// 已发布并确认：目标持有预检观察到的源身份，父目录已同步。
    Published(PublishedMove),
    /// 已发布但无法确认：`rename` 已返回成功，但事后观察不能证明目标身份或
    /// 父目录耐久性。调用方必须暂停相关写入并重新观察磁盘身份，禁止盲目重试、
    /// 删除源或伪造回滚。
    PublishedUnverified(UnverifiedMove),
}

/// 已发布并确认的移动事实。
#[derive(Debug)]
pub struct PublishedMove {
    source: PathBuf,
    destination: PathBuf,
    identity: FileIdentity,
}

impl PublishedMove {
    #[cfg(target_os = "macos")]
    fn new(source: &Path, destination: &Path, identity: FileIdentity) -> Self {
        Self {
            source: source.to_path_buf(),
            destination: destination.to_path_buf(),
            identity,
        }
    }

    /// 移动前的源路径。
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// 移动后的目标路径。
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// 目标当前持有的身份；等于预检观察到的源身份。
    pub const fn identity(&self) -> FileIdentity {
        self.identity
    }
}

/// 已发布但无法确认的移动事实；调用方据此重新观察，不重试、不删源。
#[derive(Debug)]
pub struct UnverifiedMove {
    source: PathBuf,
    destination: PathBuf,
    expected: FileIdentity,
    observation: MoveObservation,
}

impl UnverifiedMove {
    #[cfg(target_os = "macos")]
    fn new(
        source: &Path,
        destination: &Path,
        expected: FileIdentity,
        observation: MoveObservation,
    ) -> Self {
        Self {
            source: source.to_path_buf(),
            destination: destination.to_path_buf(),
            expected,
            observation,
        }
    }

    /// 移动前的源路径。
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// 移动后的目标路径。
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// 预检观察到的源身份；确认以它为准。
    pub const fn expected(&self) -> FileIdentity {
        self.expected
    }

    /// 发布后观察到的磁盘事实。
    pub const fn observation(&self) -> MoveObservation {
        self.observation
    }
}

/// 发布后确认失败时观察到的磁盘事实。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MoveObservation {
    /// 目标路径不存在。
    TargetMissing,
    /// 目标身份与预期不符。
    TargetIdentityChanged {
        /// 目标当前持有的身份。
        observed: FileIdentity,
    },
    /// 目标身份无法读取。
    TargetUnreadable(io::ErrorKind),
    /// 目标身份已确认，但父目录同步失败，耐久性未确认。
    ParentSyncFailed(io::ErrorKind),
}

/// 未发布失败分类；出现时源与既有目标都未被本操作修改。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExclusiveMoveError {
    /// 路径不是绝对路径、缺少父目录或父目录不是目录。
    InvalidPath,
    /// 源路径在发布前已不存在。
    SourceMissing,
    /// 源身份与预检观察不一致（发布前被替换）。
    SourceChanged,
    /// 目标已存在且不是同一个文件身份；既有目标未被覆盖。
    TargetOccupied,
    /// 目标已存在且与源是同一个文件身份（硬链接别名），无法排他移动。
    TargetAliasesSource,
    /// 源或目标父目录不允许本次移动。
    PermissionDenied,
    /// 源与目标不在同一卷；跨卷移动未实现，明确拒绝。
    CrossVolume,
    /// 当前平台未实现。
    UnsupportedPlatform,
    /// 其它 I/O 失败。
    Io(io::ErrorKind),
}

/// 用平台排他移动发布 `source` 到尚不存在的 `destination`。
///
/// `expected` 是预检观察到的源身份；发布前重新读取并比较，源被替换时不进入
/// `rename`。目标存在时内核拒绝且双方不变；目标与源同一身份时按别名拒绝。
/// 发布后重新读取目标身份，不一致或无法读取时返回
/// [`ExclusiveMoveOutcome::PublishedUnverified`]。
pub fn publish_exclusive_move(
    source: &Path,
    destination: &Path,
    expected: FileIdentity,
) -> ExclusiveMoveOutcome {
    publish_exclusive_move_with_hook(source, destination, expected, || {})
}

fn publish_exclusive_move_with_hook<F: FnOnce()>(
    source: &Path,
    destination: &Path,
    expected: FileIdentity,
    after_rename: F,
) -> ExclusiveMoveOutcome {
    #[cfg(target_os = "macos")]
    {
        publish_macos(source, destination, expected, after_rename)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (source, destination, expected, after_rename);
        ExclusiveMoveOutcome::Unpublished(ExclusiveMoveError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "macos")]
fn publish_macos<F: FnOnce()>(
    source: &Path,
    destination: &Path,
    expected: FileIdentity,
    after_rename: F,
) -> ExclusiveMoveOutcome {
    let (source_parent, source_name) = match open_parent(source, true) {
        Ok(parts) => parts,
        Err(error) => return ExclusiveMoveOutcome::Unpublished(error),
    };
    let (destination_parent, destination_name) = match open_parent(destination, false) {
        Ok(parts) => parts,
        Err(error) => return ExclusiveMoveOutcome::Unpublished(error),
    };
    if let Err(error) = revalidate_source(source, expected) {
        return ExclusiveMoveOutcome::Unpublished(error);
    }
    if let Err(error) = platform::rename_exclusive(
        &source_parent,
        &source_name,
        &destination_parent,
        &destination_name,
    ) {
        return ExclusiveMoveOutcome::Unpublished(classify_rename_error(
            &error,
            destination,
            expected,
        ));
    }
    after_rename();
    if let Err(observation) = confirm_destination(destination, expected) {
        return ExclusiveMoveOutcome::PublishedUnverified(UnverifiedMove::new(
            source,
            destination,
            expected,
            observation,
        ));
    }
    match sync_parents(&source_parent, &destination_parent) {
        Ok(()) => {
            ExclusiveMoveOutcome::Published(PublishedMove::new(source, destination, expected))
        }
        Err(kind) => ExclusiveMoveOutcome::PublishedUnverified(UnverifiedMove::new(
            source,
            destination,
            expected,
            MoveObservation::ParentSyncFailed(kind),
        )),
    }
}

/// 打开路径的父目录并取出末端组件；符号链接父目录先解析成真实目录，
/// 句柄把发布固定在已核验的目录上。
#[cfg(target_os = "macos")]
fn open_parent(path: &Path, is_source: bool) -> Result<(File, CString), ExclusiveMoveError> {
    use std::os::unix::ffi::OsStrExt;

    if !path.is_absolute() {
        return Err(ExclusiveMoveError::InvalidPath);
    }
    let parent = path.parent().ok_or(ExclusiveMoveError::InvalidPath)?;
    let name = path
        .file_name()
        .ok_or(ExclusiveMoveError::InvalidPath)
        .and_then(|name| {
            CString::new(name.as_bytes()).map_err(|_| ExclusiveMoveError::InvalidPath)
        })?;
    // 与预检的 `metadata`/`canonicalize` 跟随语义一致：父目录链上的符号链接先
    // 解析成真实目录，否则预检接受的路径在发布时会被误判为无效。
    let resolved = match std::fs::canonicalize(parent) {
        Ok(resolved) => resolved,
        Err(error) if error.kind() == io::ErrorKind::NotFound && is_source => {
            return Err(ExclusiveMoveError::SourceMissing);
        }
        Err(error) => return Err(classify_io(&error)),
    };
    let before = match std::fs::symlink_metadata(&resolved) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound && is_source => {
            return Err(ExclusiveMoveError::SourceMissing);
        }
        Err(error) => return Err(classify_io(&error)),
    };
    if !before.is_dir() {
        return Err(ExclusiveMoveError::InvalidPath);
    }
    let file = File::open(&resolved).map_err(|error| classify_io(&error))?;
    let after = file.metadata().map_err(|error| classify_io(&error))?;
    if !after.is_dir() || identity_of(&before) != identity_of(&after) {
        return Err(ExclusiveMoveError::InvalidPath);
    }
    Ok((file, name))
}

/// 发布前复核源身份；源被替换或消失时不进入 `rename`。
#[cfg(target_os = "macos")]
fn revalidate_source(source: &Path, expected: FileIdentity) -> Result<(), ExclusiveMoveError> {
    match file_identity(source) {
        Ok(identity) if identity == expected => Ok(()),
        Ok(_) => Err(ExclusiveMoveError::SourceChanged),
        Err(FsError::NotFound) => Err(ExclusiveMoveError::SourceMissing),
        Err(error) => Err(map_fs_error(error)),
    }
}

#[cfg(target_os = "macos")]
fn map_fs_error(error: FsError) -> ExclusiveMoveError {
    match error {
        FsError::UnsupportedPlatform => ExclusiveMoveError::UnsupportedPlatform,
        FsError::InvalidPath => ExclusiveMoveError::InvalidPath,
        FsError::NotFound => ExclusiveMoveError::SourceMissing,
        FsError::Io { kind, .. } => classify_kind(kind),
        _ => ExclusiveMoveError::Io(io::ErrorKind::InvalidData),
    }
}

/// 把 `rename` 错误按平台事实分类；`EEXIST` 先比较身份再判冲突。
#[cfg(target_os = "macos")]
fn classify_rename_error(
    error: &io::Error,
    destination: &Path,
    expected: FileIdentity,
) -> ExclusiveMoveError {
    match error.raw_os_error() {
        Some(EEXIST) => match file_identity(destination) {
            Ok(identity) if identity == expected => ExclusiveMoveError::TargetAliasesSource,
            _ => ExclusiveMoveError::TargetOccupied,
        },
        Some(EACCES) | Some(EPERM) | Some(EROFS) => ExclusiveMoveError::PermissionDenied,
        Some(EXDEV) => ExclusiveMoveError::CrossVolume,
        Some(ENOENT) => ExclusiveMoveError::SourceMissing,
        _ => classify_io(error),
    }
}

#[cfg(target_os = "macos")]
fn classify_io(error: &io::Error) -> ExclusiveMoveError {
    classify_kind(error.kind())
}

#[cfg(target_os = "macos")]
fn classify_kind(kind: io::ErrorKind) -> ExclusiveMoveError {
    if kind == io::ErrorKind::PermissionDenied {
        ExclusiveMoveError::PermissionDenied
    } else {
        ExclusiveMoveError::Io(kind)
    }
}

/// 发布后确认目标持有预检观察到的源身份。
#[cfg(target_os = "macos")]
fn confirm_destination(destination: &Path, expected: FileIdentity) -> Result<(), MoveObservation> {
    match std::fs::symlink_metadata(destination) {
        Ok(metadata) => {
            let observed = identity_of(&metadata);
            if observed == expected {
                Ok(())
            } else {
                Err(MoveObservation::TargetIdentityChanged { observed })
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(MoveObservation::TargetMissing)
        }
        Err(error) => Err(MoveObservation::TargetUnreadable(error.kind())),
    }
}

/// 同步源与目标父目录；同一目录只同步一次。
#[cfg(target_os = "macos")]
fn sync_parents(source_parent: &File, destination_parent: &File) -> Result<(), io::ErrorKind> {
    let same = match (source_parent.metadata(), destination_parent.metadata()) {
        (Ok(left), Ok(right)) => identity_of(&left) == identity_of(&right),
        (Err(error), _) | (_, Err(error)) => return Err(error.kind()),
    };
    source_parent.sync_all().map_err(|error| error.kind())?;
    if !same {
        destination_parent
            .sync_all()
            .map_err(|error| error.kind())?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn identity_of(metadata: &std::fs::Metadata) -> FileIdentity {
    use std::os::unix::fs::MetadataExt;

    FileIdentity {
        dev: metadata.dev(),
        ino: metadata.ino(),
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::io;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::fs::FileIdentity;

    use super::{
        ExclusiveMoveError, ExclusiveMoveOutcome, MoveObservation, UnverifiedMove,
        classify_rename_error, publish_exclusive_move, publish_exclusive_move_with_hook,
    };

    struct TempDir(PathBuf);

    impl TempDir {
        fn create(label: &str) -> Result<Self, Box<dyn Error>> {
            for _ in 0..64 {
                let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
                let path = std::env::temp_dir().join(format!(
                    "aline-move-{label}-{}-{nanos:x}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(Box::new(error)),
                }
            }
            Err("临时目录名连续冲突".into())
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn join(&self, relative: &str) -> PathBuf {
            self.0.join(relative)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            unlock(&self.0);
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn unlock(path: &Path) {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
        let Ok(entries) = fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                unlock(&entry.path());
            }
        }
    }

    /// 权限恢复守卫：断言失败提前返回时也把目录恢复为可写，避免临时目录残留。
    struct ModeGuard {
        path: PathBuf,
        previous: u32,
    }

    impl ModeGuard {
        fn set(path: &Path, mode: u32) -> Result<Self, Box<dyn Error>> {
            let previous = fs::symlink_metadata(path)?.permissions().mode() & 0o7777;
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
            Ok(Self {
                path: path.to_path_buf(),
                previous,
            })
        }
    }

    impl Drop for ModeGuard {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.previous));
        }
    }

    fn identity(path: &Path) -> Result<FileIdentity, Box<dyn Error>> {
        let metadata = fs::symlink_metadata(path)?;
        Ok(FileIdentity {
            dev: metadata.dev(),
            ino: metadata.ino(),
        })
    }

    fn write(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
        fs::write(path, bytes)?;
        Ok(())
    }

    fn published_identity(outcome: ExclusiveMoveOutcome) -> Result<FileIdentity, Box<dyn Error>> {
        match outcome {
            ExclusiveMoveOutcome::Published(published) => Ok(published.identity()),
            other => Err(format!("预期已发布，实际 {other:?}").into()),
        }
    }

    fn unpublished(outcome: ExclusiveMoveOutcome) -> Result<ExclusiveMoveError, Box<dyn Error>> {
        match outcome {
            ExclusiveMoveOutcome::Unpublished(error) => Ok(error),
            other => Err(format!("预期未发布，实际 {other:?}").into()),
        }
    }

    fn unverified(outcome: ExclusiveMoveOutcome) -> Result<UnverifiedMove, Box<dyn Error>> {
        match outcome {
            ExclusiveMoveOutcome::PublishedUnverified(unverified) => Ok(unverified),
            other => Err(format!("预期已发布但无法确认，实际 {other:?}").into()),
        }
    }

    fn volume_is_case_insensitive(directory: &Path) -> Result<bool, Box<dyn Error>> {
        let probe = directory.join("case-probe");
        write(&probe, b"x")?;
        let insensitive = fs::symlink_metadata(directory.join("CASE-PROBE")).is_ok();
        fs::remove_file(&probe)?;
        Ok(insensitive)
    }

    #[test]
    fn publishes_a_file_move_preserving_bytes_and_identity() -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("file")?;
        let source = root.join("a.md");
        let destination = root.join("b.md");
        write(&source, b"# note\n")?;
        let before = identity(&source)?;

        let after = published_identity(publish_exclusive_move(&source, &destination, before))?;

        assert_eq!(after, before);
        assert_eq!(fs::read(&destination)?, b"# note\n");
        assert_eq!(identity(&destination)?, before);
        assert!(matches!(
            fs::symlink_metadata(&source),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
        Ok(())
    }

    #[test]
    fn publishes_through_symlinked_parent_directories() -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("symlink-parent")?;
        let real = root.join("real");
        fs::create_dir(&real)?;
        let link = root.join("link");
        std::os::unix::fs::symlink(&real, &link)?;
        let first = real.join("a.md");
        write(&first, b"note")?;
        let before = identity(&first)?;

        // 目标父目录是符号链接：与预检的跟随语义一致，发布进入真实目录。
        let after = published_identity(publish_exclusive_move(&first, &link.join("b.md"), before))?;
        assert_eq!(after, before);
        assert_eq!(fs::read(real.join("b.md"))?, b"note");

        // 源父目录是符号链接：同样解析后移动同一目录项。
        let after = published_identity(publish_exclusive_move(
            &link.join("b.md"),
            &real.join("c.md"),
            before,
        ))?;
        assert_eq!(after, before);
        assert_eq!(fs::read(real.join("c.md"))?, b"note");
        assert_eq!(identity(&real.join("c.md"))?, before);
        Ok(())
    }

    #[test]
    fn refuses_an_existing_target_without_touching_either_file() -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("occupied")?;
        let source = root.join("a.md");
        let destination = root.join("b.md");
        write(&source, b"source")?;
        write(&destination, b"target")?;
        let source_before = identity(&source)?;
        let target_before = identity(&destination)?;

        let error = unpublished(publish_exclusive_move(&source, &destination, source_before))?;

        assert_eq!(error, ExclusiveMoveError::TargetOccupied);
        assert_eq!(fs::read(&source)?, b"source");
        assert_eq!(fs::read(&destination)?, b"target");
        assert_eq!(identity(&source)?, source_before);
        assert_eq!(identity(&destination)?, target_before);
        Ok(())
    }

    #[test]
    fn refuses_a_target_created_after_the_source_identity_was_observed()
    -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("race")?;
        let source = root.join("a.md");
        let destination = root.join("b.md");
        write(&source, b"source")?;
        let source_before = identity(&source)?;
        assert!(matches!(
            fs::symlink_metadata(&destination),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));

        write(&destination, b"victim")?;
        let victim_before = identity(&destination)?;
        let error = unpublished(publish_exclusive_move(&source, &destination, source_before))?;

        assert_eq!(error, ExclusiveMoveError::TargetOccupied);
        assert_eq!(fs::read(&source)?, b"source");
        assert_eq!(fs::read(&destination)?, b"victim");
        assert_eq!(identity(&source)?, source_before);
        assert_eq!(identity(&destination)?, victim_before);
        Ok(())
    }

    #[test]
    fn refuses_a_read_only_destination_parent() -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("readonly-target")?;
        let source = root.join("a.md");
        let directory = root.join("readonly");
        fs::create_dir(&directory)?;
        write(&source, b"source")?;
        let before = identity(&source)?;
        let _guard = ModeGuard::set(&directory, 0o555)?;

        let error = unpublished(publish_exclusive_move(
            &source,
            &directory.join("b.md"),
            before,
        ))?;

        assert_eq!(error, ExclusiveMoveError::PermissionDenied);
        assert_eq!(fs::read(&source)?, b"source");
        assert_eq!(identity(&source)?, before);
        assert!(matches!(
            fs::symlink_metadata(directory.join("b.md")),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
        Ok(())
    }

    #[test]
    fn refuses_a_read_only_source_parent() -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("readonly-source")?;
        let directory = root.join("readonly");
        fs::create_dir(&directory)?;
        let source = directory.join("a.md");
        write(&source, b"source")?;
        let before = identity(&source)?;
        let _guard = ModeGuard::set(&directory, 0o555)?;

        let error = unpublished(publish_exclusive_move(&source, &root.join("b.md"), before))?;

        assert_eq!(error, ExclusiveMoveError::PermissionDenied);
        assert_eq!(fs::read(&source)?, b"source");
        assert_eq!(identity(&source)?, before);
        assert!(matches!(
            fs::symlink_metadata(root.join("b.md")),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
        Ok(())
    }

    #[test]
    fn refuses_a_replaced_source_before_renaming() -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("replaced-source")?;
        let source = root.join("a.md");
        let destination = root.join("b.md");
        write(&source, b"before")?;
        let before = identity(&source)?;

        fs::remove_file(&source)?;
        write(&source, b"replacement")?;
        let replaced = identity(&source)?;
        assert_ne!(replaced, before);

        let error = unpublished(publish_exclusive_move(&source, &destination, before))?;

        assert_eq!(error, ExclusiveMoveError::SourceChanged);
        assert_eq!(fs::read(&source)?, b"replacement");
        assert_eq!(identity(&source)?, replaced);
        assert!(matches!(
            fs::symlink_metadata(&destination),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
        Ok(())
    }

    #[test]
    fn reports_unverified_publication_when_the_target_is_replaced_after_rename()
    -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("unverified")?;
        let source = root.join("a.md");
        let destination = root.join("b.md");
        write(&source, b"original")?;
        let before = identity(&source)?;
        let target = destination.clone();
        let mut injection: Option<io::Result<()>> = None;

        let outcome = publish_exclusive_move_with_hook(&source, &destination, before, || {
            injection =
                Some(fs::remove_file(&target).and_then(|()| fs::write(&target, b"intruder")));
        });
        match injection {
            Some(Ok(())) => {}
            Some(Err(error)) => return Err(Box::new(error)),
            None => return Err("注入钩子未执行".into()),
        }

        let unverified = unverified(outcome)?;
        let intruder = identity(&destination)?;
        assert_eq!(
            unverified.observation(),
            MoveObservation::TargetIdentityChanged { observed: intruder }
        );
        assert_eq!(unverified.expected(), before);
        assert_eq!(unverified.destination(), destination);
        assert_eq!(fs::read(&destination)?, b"intruder");
        assert!(matches!(
            fs::symlink_metadata(&source),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
        Ok(())
    }

    #[test]
    fn moves_a_directory_preserving_identity_and_children() -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("directory")?;
        let source = root.join("dir");
        fs::create_dir(&source)?;
        let child = source.join("note.md");
        write(&child, b"note")?;
        let before = identity(&source)?;
        let child_before = identity(&child)?;

        let after =
            published_identity(publish_exclusive_move(&source, &root.join("moved"), before))?;

        assert_eq!(after, before);
        assert_eq!(identity(&root.join("moved"))?, before);
        assert_eq!(identity(&root.join("moved/note.md"))?, child_before);
        assert_eq!(fs::read(root.join("moved/note.md"))?, b"note");
        assert!(matches!(
            fs::symlink_metadata(&source),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
        Ok(())
    }

    #[test]
    fn refuses_a_hard_link_alias_of_the_source() -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("hard-link")?;
        let source = root.join("a.md");
        let destination = root.join("b.md");
        write(&source, b"shared")?;
        fs::hard_link(&source, &destination)?;
        let before = identity(&source)?;
        assert_eq!(identity(&destination)?, before);

        let error = unpublished(publish_exclusive_move(&source, &destination, before))?;

        assert_eq!(error, ExclusiveMoveError::TargetAliasesSource);
        assert_eq!(fs::read(&source)?, b"shared");
        assert_eq!(fs::read(&destination)?, b"shared");
        assert_eq!(identity(&source)?, before);
        assert_eq!(identity(&destination)?, before);
        Ok(())
    }

    #[test]
    fn case_only_rename_is_published_on_a_case_insensitive_volume() -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("case-only")?;
        let source = root.join("Note.md");
        write(&source, b"note")?;
        if !volume_is_case_insensitive(root.path())? {
            return Ok(());
        }
        let destination = root.join("note.md");
        let before = identity(&source)?;

        let after = published_identity(publish_exclusive_move(&source, &destination, before))?;

        assert_eq!(after, before);
        assert_eq!(fs::read(&destination)?, b"note");
        assert_eq!(
            identity(&source)?,
            before,
            "大小写不敏感卷上源路径仍是同一目录项"
        );
        Ok(())
    }

    #[test]
    fn classifies_cross_volume_and_permission_errors_without_touching_files()
    -> Result<(), Box<dyn Error>> {
        let root = TempDir::create("classify")?;
        let missing = root.join("missing.md");
        let expected = FileIdentity { dev: 1, ino: 1 };

        assert_eq!(
            classify_rename_error(&io::Error::from_raw_os_error(18), &missing, expected),
            ExclusiveMoveError::CrossVolume
        );
        assert_eq!(
            classify_rename_error(&io::Error::from_raw_os_error(13), &missing, expected),
            ExclusiveMoveError::PermissionDenied
        );
        assert_eq!(
            classify_rename_error(&io::Error::from_raw_os_error(1), &missing, expected),
            ExclusiveMoveError::PermissionDenied
        );
        assert_eq!(
            classify_rename_error(&io::Error::from_raw_os_error(30), &missing, expected),
            ExclusiveMoveError::PermissionDenied
        );
        assert_eq!(
            classify_rename_error(&io::Error::from_raw_os_error(17), &missing, expected),
            ExclusiveMoveError::TargetOccupied
        );
        assert_eq!(
            classify_rename_error(&io::Error::from_raw_os_error(2), &missing, expected),
            ExclusiveMoveError::SourceMissing
        );
        Ok(())
    }

    #[test]
    fn rejects_relative_paths() -> Result<(), Box<dyn Error>> {
        let expected = FileIdentity { dev: 1, ino: 1 };
        let error = unpublished(publish_exclusive_move(
            Path::new("a.md"),
            Path::new("/tmp/b.md"),
            expected,
        ))?;
        assert_eq!(error, ExclusiveMoveError::InvalidPath);
        let error = unpublished(publish_exclusive_move(
            Path::new("/tmp/a.md"),
            Path::new("b.md"),
            expected,
        ))?;
        assert_eq!(error, ExclusiveMoveError::InvalidPath);
        Ok(())
    }
}
