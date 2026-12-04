//! 应用级恢复所有者：持有启动扫描结果，并按文档发放独占认领。
//!
//! 恢复面板可能同时出现在多个窗口；同一恢复记录只允许一个窗口执行恢复
//! 或退役。认领只在应用进程内有效，磁盘上的一次性保护仍由恢复存储的
//! 所有权锁负责。

use std::cell::RefCell;
use std::collections::BTreeMap;

use gpui::Global;

use crate::document::{RecoveryDocumentId, RecoveryScan, RecoveryStoreError};

/// 一次认领的编号；宿主用它把认领映射到窗口或面板。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct RecoveryClaimId(u64);

/// 一次启动扫描的结算结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RecoveryScanSettle {
    /// 扫描结果已安装；用 `scan()` 读取。
    Installed { generation: u64 },
    /// 代次不符的迟到结果；不得覆盖已安装扫描。
    Ignored,
    /// 扫描失败；代次已复位，允许再次申请。
    Failed,
}

/// 独占认领结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RecoveryClaimOutcome {
    /// 认领成功；同一文档在释放前不能再被认领。
    Claimed(RecoveryClaimId),
    /// 已被其他认领持有。
    AlreadyClaimed(RecoveryClaimId),
    /// 当前扫描结果中没有可恢复的该文档。
    Unavailable,
}

/// 应用级恢复所有者：启动扫描结果与按文档的独占认领。
#[derive(Debug, Default)]
pub(crate) struct RecoveryOwner {
    scan: Option<RecoveryScan>,
    /// 最近一次发放的扫描代次；只增，迟到结果按代次丢弃。
    scan_generation: u64,
    /// 是否已有扫描在途或已安装；两种情况都不再开始新扫描。
    scan_started: bool,
    scan_installed: bool,
    claims: BTreeMap<RecoveryDocumentId, RecoveryClaimId>,
    next_claim: u64,
}

impl RecoveryOwner {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 申请开始一次启动扫描；已开始或已安装时返回 `None`。
    ///
    /// 多窗各自在启动时调用，但只有第一个窗口取得代次并实际扫描；其余窗口
    /// 只读取 [`Self::scan`] 的安装结果，不重复扫描。
    pub(crate) fn begin_scan(&mut self) -> Option<u64> {
        if self.scan_started || self.scan_installed {
            return None;
        }
        self.scan_generation += 1;
        self.scan_started = true;
        Some(self.scan_generation)
    }

    /// 结算一次扫描。失败后代次复位以允许再次申请；迟到代次一律忽略。
    pub(crate) fn finish_scan(
        &mut self,
        generation: u64,
        result: Result<RecoveryScan, RecoveryStoreError>,
    ) -> RecoveryScanSettle {
        if !self.scan_started || generation != self.scan_generation {
            return RecoveryScanSettle::Ignored;
        }
        self.scan_started = false;
        match result {
            Ok(scan) => {
                self.install_scan(scan);
                self.scan_installed = true;
                RecoveryScanSettle::Installed { generation }
            }
            Err(_) => RecoveryScanSettle::Failed,
        }
    }

    /// 已安装扫描的代次；扫描尚未完成或已失败时为 `None`。
    pub(crate) fn scan_generation(&self) -> Option<u64> {
        self.scan_installed.then_some(self.scan_generation)
    }

    /// 安装启动扫描结果；重复安装以最新结果为准，已有认领保持不变。
    pub(crate) fn install_scan(&mut self, scan: RecoveryScan) {
        self.scan = Some(scan);
    }

    /// 最近一次安装的扫描结果。
    pub(crate) fn scan(&self) -> Option<&RecoveryScan> {
        self.scan.as_ref()
    }

    /// 当前扫描结果中可恢复的谱系数。
    pub(crate) fn recoverable_count(&self) -> usize {
        self.scan
            .as_ref()
            .map_or(0, |scan| scan.recoverable_lineages().len())
    }

    /// 为一条可恢复记录申请独占认领。
    pub(crate) fn claim(&mut self, document: RecoveryDocumentId) -> RecoveryClaimOutcome {
        if let Some(holder) = self.claims.get(&document) {
            return RecoveryClaimOutcome::AlreadyClaimed(*holder);
        }
        if !self.recoverable(document) {
            return RecoveryClaimOutcome::Unavailable;
        }
        self.next_claim += 1;
        let claim = RecoveryClaimId(self.next_claim);
        self.claims.insert(document, claim);
        RecoveryClaimOutcome::Claimed(claim)
    }

    /// 释放认领；只有仍持有该认领时返回 `true`。
    pub(crate) fn release(&mut self, claim: RecoveryClaimId) -> bool {
        let document = self
            .claims
            .iter()
            .find_map(|(&document, &held)| (held == claim).then_some(document));
        document.is_some_and(|document| self.claims.remove(&document).is_some())
    }

    /// 当前持有该文档认领的编号。
    pub(crate) fn holder(&self, document: RecoveryDocumentId) -> Option<RecoveryClaimId> {
        self.claims.get(&document).copied()
    }

    fn recoverable(&self, document: RecoveryDocumentId) -> bool {
        self.scan.as_ref().is_some_and(|scan| {
            scan.recoverable_lineages()
                .iter()
                .any(|lineage| lineage.document == document)
        })
    }
}

/// 应用宿主持有的恢复所有者。
///
/// 所有窗口共享同一实例：启动扫描只由第一个窗口发起，后续窗口读取安装
/// 结果；恢复/退役的认领也在应用范围内互斥。
#[derive(Debug)]
pub(crate) struct RecoveryGlobal {
    owner: RefCell<RecoveryOwner>,
}

impl Global for RecoveryGlobal {}

impl RecoveryGlobal {
    pub(crate) fn new(owner: RecoveryOwner) -> Self {
        Self {
            owner: RefCell::new(owner),
        }
    }

    pub(crate) fn with<R>(&self, read: impl FnOnce(&RecoveryOwner) -> R) -> R {
        read(&self.owner.borrow())
    }

    pub(crate) fn with_mut<R>(&self, update: impl FnOnce(&mut RecoveryOwner) -> R) -> R {
        update(&mut self.owner.borrow_mut())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::num::NonZeroU64;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use aline_source::Cancellation;

    use super::{
        RecoveryClaimId, RecoveryClaimOutcome, RecoveryGlobal, RecoveryOwner, RecoveryScanSettle,
    };
    use crate::document::{
        RecoveryDocumentId, RecoveryGenerationInput, RecoveryPath, RecoveryPublishOutcome,
        RecoveryRoot, RecoveryStore, RecoveryStoreError,
    };

    type TestResult = Result<(), Box<dyn Error>>;

    struct TempRecovery(PathBuf);

    impl TempRecovery {
        fn new() -> Result<Self, Box<dyn Error>> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            let path = std::env::temp_dir().join(format!(
                "aline-recovery-owner-{}-{nanos:x}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }

        fn create_store(&self) -> Result<RecoveryStore, Box<dyn Error>> {
            let root = self.0.join("recovery");
            fs::create_dir(&root)?;
            let root = RecoveryRoot::open(&root).map_err(|error| format!("{error:?}"))?;
            RecoveryStore::open(root).map_err(|error| format!("{error:?}").into())
        }
    }

    impl Drop for TempRecovery {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn publish(store: &RecoveryStore, document: RecoveryDocumentId) -> TestResult {
        let input = RecoveryGenerationInput {
            path_generation: 1,
            captured_composition: false,
            path: RecoveryPath::Unlinked,
            anchor_byte: 0,
            head_byte: 0,
            source: "# 草稿\n".to_owned(),
            logical_saved: None,
            baseline: None,
            resources: Vec::new(),
        };
        match store
            .publish(document, input, &Cancellation::new())
            .map_err(|error| format!("{error:?}"))?
        {
            RecoveryPublishOutcome::Published { .. } => Ok(()),
            other => Err(format!("期望 Published，实际 {other:?}").into()),
        }
    }

    #[test]
    fn existing_recovery_records_are_scanned_and_claimed_once() -> TestResult {
        let temporary = TempRecovery::new()?;
        let store = temporary.create_store()?;
        let document = store
            .open_lineage(100)
            .map_err(|error| format!("{error:?}"))?;
        let unpublished = store
            .open_lineage(100)
            .map_err(|error| format!("{error:?}"))?;
        publish(&store, document)?;
        let scan = store.scan().map_err(|error| format!("{error:?}"))?;
        assert_eq!(scan.recoverable_lineages().len(), 1);

        let mut owner = RecoveryOwner::new();
        assert_eq!(owner.recoverable_count(), 0);
        assert_eq!(owner.claim(document), RecoveryClaimOutcome::Unavailable);
        owner.install_scan(scan);
        assert_eq!(owner.recoverable_count(), 1);

        let first = match owner.claim(document) {
            RecoveryClaimOutcome::Claimed(claim) => claim,
            other => return Err(format!("期望 Claimed，实际 {other:?}").into()),
        };
        assert_eq!(owner.holder(document), Some(first));
        assert_eq!(
            owner.claim(document),
            RecoveryClaimOutcome::AlreadyClaimed(first)
        );
        assert_eq!(owner.claim(unpublished), RecoveryClaimOutcome::Unavailable);

        assert!(owner.release(first));
        assert!(!owner.release(first));
        let second = match owner.claim(document) {
            RecoveryClaimOutcome::Claimed(claim) => claim,
            other => return Err(format!("期望再次 Claimed，实际 {other:?}").into()),
        };
        assert_ne!(second, first);
        assert_eq!(owner.holder(document), Some(second));

        // 重新扫描保留已有认领，重复认领结果仍可查。
        let rescan = store.scan().map_err(|error| format!("{error:?}"))?;
        owner.install_scan(rescan);
        assert_eq!(owner.holder(document), Some(second));
        assert_eq!(
            owner.claim(document),
            RecoveryClaimOutcome::AlreadyClaimed(second)
        );
        Ok(())
    }

    #[test]
    fn owner_without_scan_reports_unavailable() -> TestResult {
        let mut owner = RecoveryOwner::new();
        let document =
            RecoveryDocumentId::from_raw_for_test(NonZeroU64::new(1).ok_or("测试身份必须非零")?);
        assert_eq!(owner.claim(document), RecoveryClaimOutcome::Unavailable);
        assert!(owner.scan().is_none());
        assert_eq!(owner.recoverable_count(), 0);
        Ok(())
    }

    #[test]
    fn scan_starts_once_across_windows_and_failures_allow_retry() -> TestResult {
        let temporary = TempRecovery::new()?;
        let store = temporary.create_store()?;
        let document = store
            .open_lineage(100)
            .map_err(|error| format!("{error:?}"))?;
        publish(&store, document)?;

        // 两个窗口先后启动：第一个取得代次，第二个不得重复扫描。
        let mut owner = RecoveryOwner::new();
        assert_eq!(owner.begin_scan(), Some(1));
        assert_eq!(owner.begin_scan(), None);
        assert_eq!(owner.scan_generation(), None);

        let scan = store.scan().map_err(|error| format!("{error:?}"))?;
        assert_eq!(
            owner.finish_scan(1, Ok(scan)),
            RecoveryScanSettle::Installed { generation: 1 }
        );
        assert_eq!(owner.scan_generation(), Some(1));
        assert_eq!(owner.recoverable_count(), 1);
        // 安装完成后仍不再扫描；后开窗口只读取安装结果。
        assert_eq!(owner.begin_scan(), None);
        // 迟到或未知代次不得覆盖已安装扫描。
        let rescan = store.scan().map_err(|error| format!("{error:?}"))?;
        assert_eq!(
            owner.finish_scan(9, Ok(rescan)),
            RecoveryScanSettle::Ignored
        );
        assert_eq!(owner.scan_generation(), Some(1));

        // 失败后代次复位，下一次申请使用新代次；失败不留下扫描结果。
        let mut failing = RecoveryOwner::new();
        assert_eq!(failing.begin_scan(), Some(1));
        assert_eq!(
            failing.finish_scan(1, Err(RecoveryStoreError::InvalidInput)),
            RecoveryScanSettle::Failed
        );
        assert_eq!(failing.scan_generation(), None);
        assert!(failing.scan().is_none());
        assert_eq!(failing.begin_scan(), Some(2));
        Ok(())
    }

    #[test]
    fn windows_share_one_scan_and_claims_through_the_global() -> TestResult {
        let temporary = TempRecovery::new()?;
        let store = temporary.create_store()?;
        let document = store
            .open_lineage(100)
            .map_err(|error| format!("{error:?}"))?;
        publish(&store, document)?;
        let scan = store.scan().map_err(|error| format!("{error:?}"))?;

        let global = RecoveryGlobal::new(RecoveryOwner::new());
        assert_eq!(global.with_mut(RecoveryOwner::begin_scan), Some(1));
        assert_eq!(global.with_mut(RecoveryOwner::begin_scan), None);
        assert_eq!(
            global.with_mut(|owner| owner.finish_scan(1, Ok(scan))),
            RecoveryScanSettle::Installed { generation: 1 }
        );
        assert_eq!(global.with(|owner| owner.recoverable_count()), 1);
        let first = match global.with_mut(|owner| owner.claim(document)) {
            RecoveryClaimOutcome::Claimed(claim) => claim,
            other => return Err(format!("期望 Claimed，实际 {other:?}").into()),
        };
        assert_eq!(
            global.with_mut(|owner| owner.claim(document)),
            RecoveryClaimOutcome::AlreadyClaimed(first)
        );
        assert!(global.with_mut(|owner| owner.release(first)));
        assert_eq!(global.with(|owner| owner.holder(document)), None);
        let _: RecoveryClaimId = first;
        Ok(())
    }
}
