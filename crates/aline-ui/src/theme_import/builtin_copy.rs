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
    fs::{AtFlags, Mode, OFlags, Stat, fstat, fsync, openat, renameat, statat, unlinkat},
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
        |documents| {
            aline_app_core::theme::ThemePackage::parse(documents, ThemeOrigin::BuiltinCopy(family))
        },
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
    let identity = identity_text(&fstat(directory).map_err(io_error)?);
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
    let identity = fstat(directory).map_err(io_error)?;
    let parent_identity = fstat(parent).map_err(io_error)?;
    // 设备号只在单次挂载内有效，用于确认候选仍是根目录同一卷的直接子项，不写入记录。
    if identity.st_dev != parent_identity.st_dev {
        return Ok(false);
    }
    let expected = identity_text(&identity);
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
    Ok(identity_record_matches(&observed, &expected))
}

/// 目录身份只保留跨重启稳定的 inode 与创建时间。
///
/// `st_dev` 是挂载期分配的易变值，写入持久记录后会让整个主题目录在重启后失去来源身份。
fn identity_text(identity: &Stat) -> String {
    format!(
        "{}:{}:{}",
        identity.st_ino, identity.st_birthtime, identity.st_birthtime_nsec
    )
}

/// 比较记录与当前身份；兼容修复前写入的四段 `设备号:inode:创建秒:创建纳秒`。
fn identity_record_matches(recorded: &[u8], expected: &str) -> bool {
    let Ok(recorded) = std::str::from_utf8(recorded) else {
        return false;
    };
    match (
        stable_identity_fields(recorded),
        stable_identity_fields(expected),
    ) {
        (Some(recorded), Some(expected)) => recorded == expected,
        _ => false,
    }
}

/// 取记录中跨重启稳定的三个字段；旧版记录首位设备号忽略。
fn stable_identity_fields(text: &str) -> Option<(&str, &str, &str)> {
    let mut parts = text.split(':');
    let first = parts.next()?;
    let second = parts.next()?;
    let third = parts.next()?;
    let fourth = parts.next();
    if parts.next().is_some() {
        return None;
    }
    match fourth {
        Some(birthtime_nsec) if first.parse::<i64>().is_ok() => {
            Some((second, third, birthtime_nsec))
        }
        Some(_) => None,
        None => Some((first, second, third)),
    }
}

fn ledger_name(family: ThemeFamily) -> String {
    format!(".aline-builtin-{}", family.token())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_record_ignores_legacy_device_number() {
        let current = "127550262:1796283713:510639697";
        assert!(identity_record_matches(
            b"16777234:127550262:1796283713:510639697",
            current
        ));
        assert!(identity_record_matches(current.as_bytes(), current));
        assert!(!identity_record_matches(
            b"16777234:127550262:1796283714:510639697",
            current
        ));
        assert!(!identity_record_matches(
            b"16777234:127550263:1796283713:510639697",
            current
        ));
        assert!(!identity_record_matches(
            b"16777234:127550262:1796283713:510639697:extra",
            current
        ));
        assert!(!identity_record_matches(b"not-an-identity", current));
    }
}
