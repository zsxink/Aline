//! 读取暂存图片的导出准备任务持有文件清理的时序。释放后由原后台执行器执行退役。

use std::sync::{Arc, Mutex, PoisonError};

use gpui::BackgroundExecutor;

use crate::document::{RecoveryCloseJob, ResourceCleanupJob};

#[derive(Default)]
pub(super) struct RetiredDocuments {
    pub(super) recoveries: Vec<RecoveryCloseJob>,
    pub(super) cleanups: Vec<ResourceCleanupJob>,
}

impl RetiredDocuments {
    pub(super) fn schedule(self, executor: &BackgroundExecutor) {
        if self.recoveries.is_empty() && self.cleanups.is_empty() {
            return;
        }
        executor
            .spawn(async move {
                for job in self.recoveries {
                    job.run();
                }
                for job in self.cleanups {
                    job.run();
                }
            })
            .detach();
    }
}

pub(super) struct ExportPreparationLease(Arc<Mutex<Option<RetiredDocuments>>>);

impl ExportPreparationLease {
    pub(super) fn new(executor: BackgroundExecutor) -> (Self, ExportPreparation) {
        let state = Arc::new(Mutex::new(Some(RetiredDocuments::default())));
        let worker = ExportPreparation {
            state: state.clone(),
            executor,
        };
        (Self(state), worker)
    }

    pub(super) fn defer(&self, mut jobs: RetiredDocuments) -> Option<RetiredDocuments> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(queued) = state.as_mut() {
            queued.recoveries.append(&mut jobs.recoveries);
            queued.cleanups.append(&mut jobs.cleanups);
            None
        } else {
            Some(jobs)
        }
    }
}

pub(super) struct ExportPreparation {
    state: Arc<Mutex<Option<RetiredDocuments>>>,
    executor: BackgroundExecutor,
}

impl Drop for ExportPreparation {
    fn drop(&mut self) {
        let jobs = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(jobs) = jobs {
            jobs.schedule(&self.executor);
        }
    }
}
