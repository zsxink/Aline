//! 工作区文件动作：新建文件/目录、复制副本、复制路径与定位请求。
//!
//! 动作只做受检的文件系统变更或返回平台层所需的请求，不向树模型插入条目；
//! 树刷新必须重新扫描磁盘，失败时不得出现虚假条目。

use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// 复制副本时最多尝试的名称数量。
const MAX_DUPLICATE_ATTEMPTS: usize = 1000;

/// 文件动作失败分类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileActionError {
    /// 没有可用于动作的路径（例如未选中条目）。
    NoPath,
    /// 名称不是单个普通路径分量。
    InvalidName,
    /// 目标目录不在工作区内，或路径不是绝对路径。
    OutsideWorkspace,
    /// 目标目录不存在或不是目录。
    MissingDirectory,
    /// 同名条目已存在；不会覆盖。
    AlreadyExists,
    /// 源不存在。
    SourceMissing,
    /// 源不是可复制的普通文件。
    UnsupportedEntry,
    /// 没有读取或写入权限。
    PermissionDenied,
    /// 尝试用尽仍没有可用副本名称。
    NoAvailableName,
    /// 其它 I/O 失败。
    Io(io::ErrorKind),
}

impl fmt::Display for FileActionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPath => formatter.write_str("没有选中的路径"),
            Self::InvalidName => formatter.write_str("名称无效"),
            Self::OutsideWorkspace => formatter.write_str("路径位于工作区之外"),
            Self::MissingDirectory => formatter.write_str("目录不存在"),
            Self::AlreadyExists => formatter.write_str("同名条目已存在"),
            Self::SourceMissing => formatter.write_str("源文件不存在"),
            Self::UnsupportedEntry => formatter.write_str("该条目不支持复制副本"),
            Self::PermissionDenied => formatter.write_str("没有权限"),
            Self::NoAvailableName => formatter.write_str("没有可用的副本名称"),
            Self::Io(kind) => write!(formatter, "文件操作失败: {kind:?}"),
        }
    }
}

impl Error for FileActionError {}

/// 在工作区目录中新建文件；同名文件已存在时失败，不覆盖。
///
/// `directory` 必须已存在且解析后位于 `workspace_root` 内；名称必须是单个
/// 普通路径分量。写入失败会尽力删除刚创建的文件。
pub fn create_file(
    workspace_root: &Path,
    directory: &Path,
    name: &str,
    contents: &[u8],
) -> Result<PathBuf, FileActionError> {
    validate_name(name)?;
    resolve_directory(workspace_root, directory)?;
    let target = directory.join(name);
    let mut file = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
    {
        Ok(file) => file,
        Err(error) => return Err(map_create_error(error)),
    };
    if let Err(error) = file.write_all(contents) {
        drop(file);
        let _ = fs::remove_file(&target);
        return Err(map_io(error));
    }
    Ok(target)
}

/// 在工作区目录中新建目录；同名条目已存在时失败，不覆盖。
pub fn create_directory(
    workspace_root: &Path,
    directory: &Path,
    name: &str,
) -> Result<PathBuf, FileActionError> {
    validate_name(name)?;
    resolve_directory(workspace_root, directory)?;
    let target = directory.join(name);
    match fs::create_dir(&target) {
        Ok(()) => Ok(target),
        Err(error) => Err(map_create_error(error)),
    }
}

/// 在同一目录内复制副本；`suffix` 由调用方按界面语言提供。
///
/// 依次尝试 `<stem><suffix><ext>`、`<stem><suffix> 2<ext>`…，只创建尚不存在的
/// 名称。复制失败会尽力删除不完整的副本，源文件不变。
pub fn duplicate_file(
    workspace_root: &Path,
    source: &Path,
    suffix: &str,
) -> Result<PathBuf, FileActionError> {
    if !workspace_root.is_absolute() || !source.is_absolute() {
        return Err(FileActionError::OutsideWorkspace);
    }
    match fs::metadata(source) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(FileActionError::UnsupportedEntry),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(FileActionError::SourceMissing);
        }
        Err(error) => return Err(map_io(error)),
    }
    let parent = source.parent().ok_or(FileActionError::OutsideWorkspace)?;
    resolve_directory(workspace_root, parent)?;

    let mut reader = match fs::File::open(source) {
        Ok(reader) => reader,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(FileActionError::SourceMissing);
        }
        Err(error) => return Err(map_io(error)),
    };

    for attempt in 0..MAX_DUPLICATE_ATTEMPTS {
        let name = duplicate_name(source, suffix, attempt).ok_or(FileActionError::InvalidName)?;
        let target = parent.join(name);
        let mut writer = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(writer) => writer,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(map_create_error(error)),
        };
        if let Err(error) = io::copy(&mut reader, &mut writer) {
            drop(writer);
            let _ = fs::remove_file(&target);
            return Err(map_io(error));
        }
        return Ok(target);
    }
    Err(FileActionError::NoAvailableName)
}

/// 返回可写入剪贴板的路径文本；没有选中路径时失败。
pub fn copy_path_text(path: Option<&Path>) -> Result<String, FileActionError> {
    let path = path.ok_or(FileActionError::NoPath)?;
    Ok(path.to_string_lossy().into_owned())
}

/// 校验并返回文件管理器定位所需的路径；平台调用与失败由调用方处理。
pub fn reveal_request(path: Option<&Path>) -> Result<PathBuf, FileActionError> {
    let path = path.ok_or(FileActionError::NoPath)?;
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(path.to_path_buf()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(FileActionError::SourceMissing)
        }
        Err(error) => Err(map_io(error)),
    }
}

pub(crate) fn validate_name(name: &str) -> Result<(), FileActionError> {
    if name.contains('\0') {
        return Err(FileActionError::InvalidName);
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(value)), None) if !value.is_empty() => Ok(()),
        _ => Err(FileActionError::InvalidName),
    }
}

fn resolve_directory(workspace_root: &Path, directory: &Path) -> Result<(), FileActionError> {
    if !workspace_root.is_absolute() || !directory.is_absolute() {
        return Err(FileActionError::OutsideWorkspace);
    }
    let canonical_root = fs::canonicalize(workspace_root).map_err(map_resolve_error)?;
    let canonical_directory = fs::canonicalize(directory).map_err(map_resolve_error)?;
    match fs::metadata(&canonical_directory) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(FileActionError::MissingDirectory),
        Err(error) => return Err(map_resolve_error(error)),
    }
    if !canonical_directory.starts_with(&canonical_root) {
        return Err(FileActionError::OutsideWorkspace);
    }
    Ok(())
}

fn duplicate_name(source: &Path, suffix: &str, attempt: usize) -> Option<OsString> {
    let stem = source.file_stem()?;
    let extension = source.extension().filter(|extension| !extension.is_empty());
    let label = if attempt == 0 {
        suffix.to_owned()
    } else {
        format!("{suffix} {}", attempt + 1)
    };
    let mut name = OsString::from(stem);
    name.push(label);
    if let Some(extension) = extension {
        name.push(".");
        name.push(extension);
    }
    Some(name)
}

fn map_resolve_error(error: io::Error) -> FileActionError {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => FileActionError::MissingDirectory,
        io::ErrorKind::PermissionDenied => FileActionError::PermissionDenied,
        kind => FileActionError::Io(kind),
    }
}

fn map_create_error(error: io::Error) -> FileActionError {
    match error.kind() {
        io::ErrorKind::AlreadyExists => FileActionError::AlreadyExists,
        io::ErrorKind::NotFound => FileActionError::MissingDirectory,
        io::ErrorKind::PermissionDenied => FileActionError::PermissionDenied,
        kind => FileActionError::Io(kind),
    }
}

fn map_io(error: io::Error) -> FileActionError {
    match error.kind() {
        io::ErrorKind::PermissionDenied => FileActionError::PermissionDenied,
        io::ErrorKind::NotFound => FileActionError::SourceMissing,
        kind => FileActionError::Io(kind),
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::path::PathBuf;

    use crate::workspace::test_support::TempWorkspace;

    use super::{
        FileActionError, copy_path_text, create_directory, create_file, duplicate_file,
        reveal_request,
    };

    fn duplicate_suffix() -> &'static str {
        " 副本"
    }

    #[test]
    fn creates_file_once_without_overwriting() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("create-file")?;
        let created = create_file(workspace.path(), workspace.path(), "note.md", b"one")?;
        assert_eq!(created, workspace.join("note.md"));
        assert_eq!(fs::read(&created)?, b"one");

        let error = create_file(workspace.path(), workspace.path(), "note.md", b"two");
        assert!(matches!(error, Err(FileActionError::AlreadyExists)));
        assert_eq!(fs::read(&created)?, b"one");
        assert_eq!(fs::read_dir(workspace.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn rejects_invalid_names() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("invalid-name")?;
        for name in ["", ".", "..", "a/b", "/absolute", "a\0b"] {
            assert!(
                matches!(
                    create_file(workspace.path(), workspace.path(), name, b"x"),
                    Err(FileActionError::InvalidName)
                ),
                "名称 {name:?} 应被拒绝"
            );
            assert!(matches!(
                create_directory(workspace.path(), workspace.path(), name),
                Err(FileActionError::InvalidName)
            ));
        }
        assert_eq!(fs::read_dir(workspace.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn rejects_directories_outside_the_workspace() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("outside")?;
        let other = TempWorkspace::create("other")?;
        assert!(matches!(
            create_file(workspace.path(), other.path(), "x.md", b"x"),
            Err(FileActionError::OutsideWorkspace)
        ));
        assert_eq!(fs::read_dir(other.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn reports_a_missing_directory() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("missing-dir")?;
        assert!(matches!(
            create_file(workspace.path(), &workspace.join("absent"), "x.md", b"x"),
            Err(FileActionError::MissingDirectory)
        ));
        Ok(())
    }

    #[test]
    fn creates_directory_once_without_overwriting() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("create-dir")?;
        let created = create_directory(workspace.path(), workspace.path(), "sub")?;
        assert!(created.is_dir());
        assert!(matches!(
            create_directory(workspace.path(), workspace.path(), "sub"),
            Err(FileActionError::AlreadyExists)
        ));
        Ok(())
    }

    #[test]
    fn duplicate_picks_free_names_and_preserves_the_source() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("duplicate")?;
        let source = workspace.join("note.md");
        fs::write(&source, b"content")?;

        let first = duplicate_file(workspace.path(), &source, duplicate_suffix())?;
        assert_eq!(first, workspace.join("note 副本.md"));
        assert_eq!(fs::read(&first)?, b"content");
        assert_eq!(fs::read(&source)?, b"content");

        let second = duplicate_file(workspace.path(), &source, duplicate_suffix())?;
        assert_eq!(second, workspace.join("note 副本 2.md"));
        assert_eq!(fs::read(&second)?, b"content");
        Ok(())
    }

    #[test]
    fn duplicate_rejects_missing_sources_and_directories() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("duplicate-missing")?;
        assert!(matches!(
            duplicate_file(
                workspace.path(),
                &workspace.join("absent.md"),
                duplicate_suffix()
            ),
            Err(FileActionError::SourceMissing)
        ));

        let directory = workspace.join("dir");
        fs::create_dir(&directory)?;
        assert!(matches!(
            duplicate_file(workspace.path(), &directory, duplicate_suffix()),
            Err(FileActionError::UnsupportedEntry)
        ));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn duplicate_reports_permission_denied_without_creating_a_target() -> Result<(), Box<dyn Error>>
    {
        use std::os::unix::fs::PermissionsExt;

        let workspace = TempWorkspace::create("duplicate-permission")?;
        let source = workspace.join("secret.md");
        fs::write(&source, b"secret")?;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o000))?;
        let error = duplicate_file(workspace.path(), &source, duplicate_suffix());
        fs::set_permissions(&source, fs::Permissions::from_mode(0o644))?;
        assert!(matches!(error, Err(FileActionError::PermissionDenied)));
        assert!(!workspace.join("secret 副本.md").exists());
        assert_eq!(fs::read_dir(workspace.path())?.count(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_directory_that_escapes_through_a_symlink() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("create-escape")?;
        let outside = TempWorkspace::create("create-outside")?;
        std::os::unix::fs::symlink(outside.path(), workspace.join("escape"))?;
        assert!(matches!(
            create_file(workspace.path(), &workspace.join("escape"), "x.md", b"x"),
            Err(FileActionError::OutsideWorkspace)
        ));
        assert_eq!(fs::read_dir(outside.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn copy_path_and_reveal_require_a_path() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("copy-path")?;
        assert!(matches!(copy_path_text(None), Err(FileActionError::NoPath)));
        assert!(matches!(reveal_request(None), Err(FileActionError::NoPath)));

        let file = workspace.join("note.md");
        fs::write(&file, b"x")?;
        assert_eq!(
            copy_path_text(Some(&file))?,
            file.to_string_lossy().into_owned()
        );
        assert_eq!(reveal_request(Some(&file))?, file);

        let missing: PathBuf = workspace.join("absent.md");
        assert!(matches!(
            reveal_request(Some(&missing)),
            Err(FileActionError::SourceMissing)
        ));
        Ok(())
    }
}
