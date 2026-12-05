//! 平台回收站服务注入点。
//!
//! 窗口层只提交已确认存在的绝对路径，平台实现负责调用系统回收站。服务不得
//! 以永久删除代替失败；未注入时所有调用报告不可用。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Global};

/// 一次“移入回收站”的结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrashOutcome {
    /// 已移入平台回收站；平台返回回收后的位置时附带该路径。
    Trashed {
        /// 回收站中的实际位置；平台未提供时为 `None`。
        resulting_path: Option<PathBuf>,
    },
    /// 当前平台没有可用的回收站能力。
    Unavailable,
    /// 平台回收站拒绝或失败；条目必须留在原位置。
    Failed,
}

/// 回收站结果与磁盘事实的最终裁决。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrashSettlement {
    /// 原路径确认不存在，可以更新文档与树。
    Applied,
    /// 平台没有回收站能力；未发生任何变更。
    Unavailable,
    /// 平台拒绝，或报告成功但原件仍在/无法确认；未发生任何变更。
    Failed,
}

impl TrashOutcome {
    /// 用原件是否仍在磁盘裁定最终状态。
    ///
    /// 平台报告成功不足以作为已删除证据：只有原路径确认不存在才允许更新
    /// 界面；仍存在或无法确认时按失败关闭，文档与树保持原状。
    #[must_use]
    pub fn settle(&self, source: &Path) -> TrashSettlement {
        match self {
            Self::Trashed { .. } => match std::fs::symlink_metadata(source) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    TrashSettlement::Applied
                }
                _ => TrashSettlement::Failed,
            },
            Self::Unavailable => TrashSettlement::Unavailable,
            Self::Failed => TrashSettlement::Failed,
        }
    }
}

/// 平台回收站能力。
///
/// 调用方只传已确认存在的绝对路径；实现不得以永久删除代替失败。
pub trait TrashService: Send + Sync {
    /// 把 `path` 移入平台回收站。
    fn trash(&self, path: &Path) -> TrashOutcome;
}

/// 未接入平台服务时的默认实现：一律报告不可用。
#[derive(Clone, Copy, Debug, Default)]
pub struct UnavailableTrashService;

impl TrashService for UnavailableTrashService {
    fn trash(&self, _path: &Path) -> TrashOutcome {
        TrashOutcome::Unavailable
    }
}

/// 平台服务集合；未显式注入时全部失败关闭。
pub struct PlatformServices {
    trash: Arc<dyn TrashService>,
}

impl PlatformServices {
    /// 由应用宿主用真实平台实现构造。
    #[must_use]
    pub fn new(trash: Arc<dyn TrashService>) -> Self {
        Self { trash }
    }

    /// 无平台能力：回收站报告不可用。
    #[must_use]
    pub fn unavailable() -> Self {
        Self {
            trash: Arc::new(UnavailableTrashService),
        }
    }

    pub(crate) fn trash_service(&self) -> Arc<dyn TrashService> {
        self.trash.clone()
    }
}

impl Default for PlatformServices {
    fn default() -> Self {
        Self::unavailable()
    }
}

/// 应用级注入点；窗口只读取，不持有平台服务实例。
pub(crate) struct TrashGlobal(Arc<dyn TrashService>);

impl Global for TrashGlobal {}

impl TrashGlobal {
    pub(crate) fn new(service: Arc<dyn TrashService>) -> Self {
        Self(service)
    }

    pub(crate) fn service(&self) -> Arc<dyn TrashService> {
        self.0.clone()
    }
}

/// 读取注入的服务；未注入（测试或非原生宿主）时回退到失败关闭的默认实现。
pub(crate) fn trash_service(cx: &App) -> Arc<dyn TrashService> {
    cx.try_global::<TrashGlobal>()
        .map_or_else(|| Arc::new(UnavailableTrashService), TrashGlobal::service)
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        std::env::temp_dir().join(format!("aline-trash-{name}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn unavailable_service_never_reports_success() {
        let service = UnavailableTrashService;
        assert_eq!(
            service.trash(Path::new("/workspace/notes.md")),
            TrashOutcome::Unavailable
        );
        assert_eq!(
            PlatformServices::default()
                .trash_service()
                .trash(Path::new("/x")),
            TrashOutcome::Unavailable
        );
    }

    #[test]
    fn reported_success_requires_the_source_to_be_gone() -> Result<(), Box<dyn std::error::Error>> {
        let source = scratch("settle");
        std::fs::create_dir_all(&source)?;
        let trashed = TrashOutcome::Trashed {
            resulting_path: None,
        };
        assert_eq!(
            trashed.settle(&source),
            TrashSettlement::Failed,
            "平台报告成功但原件仍在时必须按失败关闭"
        );
        std::fs::remove_dir(&source)?;
        assert_eq!(
            trashed.settle(&source),
            TrashSettlement::Applied,
            "原件确认不存在才允许更新界面"
        );
        assert_eq!(
            TrashOutcome::Failed.settle(&source),
            TrashSettlement::Failed
        );
        assert_eq!(
            TrashOutcome::Unavailable.settle(&source),
            TrashSettlement::Unavailable
        );
        Ok(())
    }
}
