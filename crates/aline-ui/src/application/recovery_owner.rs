//! 应用级恢复所有者：持有启动扫描结果，并按文档发放独占认领。
//!
//! 恢复面板可能同时出现在多个窗口；同一恢复记录只允许一个窗口执行恢复
//! 或退役。认领只在应用进程内有效，磁盘上的一次性保护仍由恢复存储的
//! 所有权锁负责。

use std::collections::BTreeMap;

use crate::document::{RecoveryDocumentId, RecoveryScan};

/// 一次认领的编号；宿主用它把认领映射到窗口或面板。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct RecoveryClaimId(u64);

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
    claims: BTreeMap<RecoveryDocumentId, RecoveryClaimId>,
    next_claim: u64,
}

impl RecoveryOwner {
    pub(crate) fn new() -> Self {
        Self::default()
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::num::NonZeroU64;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use aline_source::Cancellation;

    use super::{RecoveryClaimOutcome, RecoveryOwner};
    use crate::document::{
        RecoveryDocumentId, RecoveryGenerationInput, RecoveryPath, RecoveryPublishOutcome,
        RecoveryRoot, RecoveryStore,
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
}
