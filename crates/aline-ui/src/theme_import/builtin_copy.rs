//! 内置包的磁盘副本来源。应用在目录事务内登记副本身份，扫描沿此记录核验。

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use aline_app_core::{ThemeFamily, theme::ThemeOrigin};
use gpui::SvgRenderer;
use rustix::{
    fd::OwnedFd,
    fs::{AtFlags, Mode, OFlags, fstat, fsync, openat, renameat, statat, unlinkat},
    io::Errno,
};

use super::{
    ThemeInstallError, ThemeInstallOutcome,
    install::{io_error, open_root, publish_files, stage_name},
    validate_files,
};

pub(crate) fn ensure_builtin_copy(
    root: &Path,
    family: ThemeFamily,
    files: [(&str, &[u8]); 7],
    renderer: &SvgRenderer,
    cancelled: &impl Fn() -> bool,
) -> Result<bool, ThemeInstallError> {
    let parent = open_root(root)?;
    match statat(&parent, family.token(), AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => return Ok(false), // 已有内容由扫描独立校验，启动不覆盖磁盘副本。
        Err(Errno::NOENT) => {}
        Err(error) => return Err(io_error(error)),
    }
    let files: BTreeMap<_, _> = files
        .into_iter()
        .map(|(name, bytes)| (name.to_owned(), bytes.to_vec()))
        .collect();
    let package = validate_files(
        &files,
        Some(family.token()),
        ThemeOrigin::BuiltinCopy(family),
        renderer,
        &|| {
            if cancelled() {
                Err(super::ThemeImportError::Cancelled)
            } else {
                Ok(())
            }
        },
    )
    .map_err(|_| ThemeInstallError::Io(io::ErrorKind::InvalidData))?;
    match publish_files(root, &package, files, cancelled, |_, parent, directory| {
        record_identity(parent, directory, family).ok()
    }) {
        Ok(ThemeInstallOutcome::Published(())) => Ok(true),
        Err(ThemeInstallError::Conflict) => Ok(false),
        Ok(ThemeInstallOutcome::PublishedUncertain | ThemeInstallOutcome::RegistryRejected) => {
            Err(ThemeInstallError::Io(io::ErrorKind::Other))
        }
        Err(error) => Err(error),
    }
}

pub(super) fn observed_origin(parent: &OwnedFd, name: &str, directory: &OwnedFd) -> ThemeOrigin {
    let Some(family) = ThemeFamily::parse(name) else {
        return ThemeOrigin::Installed;
    };
    if identity_matches(parent, directory, family).unwrap_or(false) {
        ThemeOrigin::BuiltinCopy(family)
    } else {
        ThemeOrigin::Installed
    }
}

fn record_identity(
    parent: &OwnedFd,
    directory: &OwnedFd,
    family: ThemeFamily,
) -> Result<(), ThemeInstallError> {
    let identity = identity_text(directory)?;
    let temporary = stage_name()?;
    let fd = openat(
        parent,
        temporary.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(io_error)?;
    let result = (|| {
        let mut file = File::from(fd);
        file.write_all(identity.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| ThemeInstallError::Io(error.kind()))?;
        renameat(
            parent,
            temporary.as_str(),
            parent,
            ledger_name(family).as_str(),
        )
        .map_err(io_error)?;
        fsync(parent).map_err(io_error)
    })();
    if result.is_err() {
        let _ = unlinkat(parent, temporary.as_str(), AtFlags::empty());
    }
    result
}

fn identity_matches(
    parent: &OwnedFd,
    directory: &OwnedFd,
    family: ThemeFamily,
) -> Result<bool, ThemeInstallError> {
    let identity = identity_text(directory)?;
    let fd = openat(
        parent,
        ledger_name(family).as_str(),
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(io_error)?;
    let metadata = fstat(&fd).map_err(io_error)?;
    if rustix::fs::FileType::from_raw_mode(metadata.st_mode) != rustix::fs::FileType::RegularFile
        || metadata.st_nlink != 1
    {
        return Ok(false);
    }
    let mut observed = Vec::new();
    File::from(fd)
        .take(128)
        .read_to_end(&mut observed)
        .map_err(|error| ThemeInstallError::Io(error.kind()))?;
    Ok(observed == identity.as_bytes())
}

fn identity_text(directory: &OwnedFd) -> Result<String, ThemeInstallError> {
    let identity = fstat(directory).map_err(io_error)?;
    Ok(format!(
        "{}:{}:{}:{}",
        identity.st_dev, identity.st_ino, identity.st_birthtime, identity.st_birthtime_nsec
    ))
}

fn ledger_name(family: ThemeFamily) -> String {
    format!(".aline-builtin-{}", family.token())
}
