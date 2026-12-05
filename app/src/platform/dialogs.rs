//! macOS 平台对话框与系统回收站服务。
//!
//! 回收站只经 `NSFileManager` 的安全封装调用系统能力；拒绝或失败时报告失败，
//! 绝不以永久删除代偿。非绝对路径与非 UTF-8 路径在进入平台 API 前拒绝。

use std::path::{Path, PathBuf};

use aline_ui::{TrashOutcome, TrashService};
use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFileManager, NSString, NSURL};

/// macOS 系统回收站实现。
#[derive(Clone, Copy, Debug, Default)]
pub struct MacTrashService;

impl TrashService for MacTrashService {
    fn trash(&self, path: &Path) -> TrashOutcome {
        if !path.is_absolute() {
            return TrashOutcome::Failed;
        }
        let Some(path) = path.to_str() else {
            return TrashOutcome::Failed;
        };
        autoreleasepool(|_| {
            let manager = NSFileManager::defaultManager();
            let url = NSURL::fileURLWithPath(&NSString::from_str(path));
            let mut resulting = None;
            let moved = manager
                .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
                .is_ok();
            if !moved {
                return TrashOutcome::Failed;
            }
            TrashOutcome::Trashed {
                resulting_path: resulting
                    .as_deref()
                    .and_then(NSURL::path)
                    .map(|value| PathBuf::from(value.to_string())),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::MacTrashService;
    use aline_ui::{TrashOutcome, TrashService};

    #[test]
    fn relative_and_non_utf8_paths_are_rejected_without_touching_the_filesystem() {
        let service = MacTrashService;
        assert_eq!(
            service.trash(Path::new("relative.md")),
            TrashOutcome::Failed
        );
        #[cfg(unix)]
        {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;
            let non_utf8 = Path::new(OsStr::from_bytes(b"/tmp/aline-\xff.md"));
            assert_eq!(service.trash(non_utf8), TrashOutcome::Failed);
        }
    }
}
