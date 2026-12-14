//! 应用级设置发布所有者：唯一写入资格、代次校验与成功后才发布。
//!
//! 所有窗口共享同一份有效设置：窗口基于自己看到的代次提交整份候选，
//! 所有者串行化写入，只有磁盘确认成功才发布并推进代次。旧代次候选返回
//! `Stale` 与当前设置，由窗口重放自己的字段修改；磁盘写入失败或无法确认
//! 时保持已发布设置不变，绝不用旧快照覆盖外部改动。

use std::cell::RefCell;

use aline_app_core::{Settings, SettingsIssue};
use gpui::Global;

use crate::native_window::settings_store::{
    SettingsRead, SettingsStore, SettingsStoreError, SettingsWrite, StartupSettings,
};

/// 已取得写入资格的一次变更；持有存储与基线，写入期间所有者不接受新变更。
#[derive(Debug)]
pub(crate) struct SettingsChange {
    candidate: Settings,
    current: Settings,
    store: SettingsStore,
    baseline: Option<SettingsRead>,
}

/// 变更申请结果。
#[derive(Debug)]
pub(crate) enum SettingsBegin {
    /// 取得写入资格；调用方须在后台执行 [`SettingsChange::save`] 并交回结算。
    Prepared(Box<SettingsChange>),
    /// 候选与已发布设置相同且没有待修复的磁盘诊断。
    Unchanged,
    /// 候选基于旧代次；携带当前设置供窗口重放自己的字段修改。
    Stale {
        current: Box<Settings>,
        generation: u64,
    },
}

/// 变更申请被拒绝的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingsBeginError {
    /// 已有写入在途；稍后重试即可。
    Busy,
    /// 宿主未配置设置文件路径。
    NoStore,
}

/// 后台写入尝试；只能由 [`SettingsChange::save`] 产生并交回所有者结算。
#[derive(Debug)]
pub(crate) struct SettingsSave {
    candidate: Settings,
    store: SettingsStore,
    baseline: Option<SettingsRead>,
    result: Option<Result<SettingsWrite, SettingsStoreError>>,
}

/// 一次写入的结算结果。
#[derive(Debug)]
pub(crate) enum SettingsSettle {
    /// 写入成功并已发布；代次递增。
    Published { generation: u64 },
    /// 写入失败；已发布设置保持不变。
    Failed(SettingsStoreError),
    /// 基线缺失且磁盘观察不匹配，本次未发起写入。
    Skipped,
    /// 已发生但无法确认的发布；基线作废，须重新读取后才能重试。
    Uncertain,
}

/// 应用级设置发布所有者：唯一写入者与发布者。
#[derive(Debug)]
pub(crate) struct SettingsOwner {
    settings: Settings,
    issues: Vec<SettingsIssue>,
    store: Option<SettingsStore>,
    baseline: Option<SettingsRead>,
    generation: u64,
    writing: bool,
}

impl SettingsOwner {
    /// 从启动读取结果建立所有者；旧配置的覆盖、诊断与基线原样保留。
    pub(crate) fn startup(startup: StartupSettings) -> Self {
        Self {
            settings: startup.load.settings,
            issues: startup.load.issues,
            store: startup.store,
            baseline: startup.baseline,
            generation: 0,
            writing: false,
        }
    }

    /// 当前已发布的有效设置。
    pub(crate) fn settings(&self) -> &Settings {
        &self.settings
    }

    /// 当前仍需呈现的磁盘诊断；成功写入后清空。
    pub(crate) fn issues(&self) -> &[SettingsIssue] {
        &self.issues
    }

    /// 已发布设置的代次；每次成功写入递增。
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// 原生采集前核对应用实际使用的设置存储，不能只信任窗口环境变量。
    pub(crate) fn targets_path(&self, expected: &std::path::Path) -> bool {
        self.store
            .as_ref()
            .is_some_and(|store| store.targets_path(expected))
    }

    /// 是否有写入在途。
    pub(crate) fn writing(&self) -> bool {
        self.writing
    }

    /// 申请写入资格。`base_generation` 是窗口发布候选时所见的代次。
    pub(crate) fn begin(
        &mut self,
        base_generation: u64,
        candidate: Settings,
    ) -> Result<SettingsBegin, SettingsBeginError> {
        if self.writing {
            return Err(SettingsBeginError::Busy);
        }
        if base_generation != self.generation {
            return Ok(SettingsBegin::Stale {
                current: Box::new(self.settings.clone()),
                generation: self.generation,
            });
        }
        let repair = !self.issues.is_empty() && self.baseline.is_some();
        if !repair && candidate == self.settings {
            return Ok(SettingsBegin::Unchanged);
        }
        let Some(store) = self.store.take() else {
            return Err(SettingsBeginError::NoStore);
        };
        let baseline = self.baseline.take();
        self.writing = true;
        Ok(SettingsBegin::Prepared(Box::new(SettingsChange {
            candidate,
            current: self.settings.clone(),
            store,
            baseline,
        })))
    }

    /// 结算一次写入。只有磁盘确认成功才发布候选并推进代次。
    pub(crate) fn settle(&mut self, save: SettingsSave) -> SettingsSettle {
        self.writing = false;
        self.store = Some(save.store);
        match save.result {
            Some(Ok(SettingsWrite::Saved(saved))) => {
                self.settings = save.candidate;
                self.baseline = Some(*saved);
                self.issues.clear();
                self.generation += 1;
                SettingsSettle::Published {
                    generation: self.generation,
                }
            }
            Some(Ok(SettingsWrite::PublishedUncertain)) => {
                self.baseline = None;
                SettingsSettle::Uncertain
            }
            Some(Err(error @ SettingsStoreError::TargetChanged)) => {
                self.baseline = None;
                SettingsSettle::Failed(error)
            }
            Some(Err(error)) => {
                self.baseline = save.baseline;
                SettingsSettle::Failed(error)
            }
            None => {
                self.baseline = None;
                SettingsSettle::Skipped
            }
        }
    }
}

impl SettingsChange {
    /// 在后台执行磁盘写入；基线缺失时先重新观察磁盘，观察不匹配则不写。
    pub(crate) fn save(self) -> SettingsSave {
        let baseline = self
            .baseline
            .or_else(|| matching_baseline(&self.store, &self.current, &self.candidate));
        let result = baseline
            .as_ref()
            .map(|baseline| self.store.save(baseline, &self.candidate));
        let baseline = match &result {
            Some(
                Ok(SettingsWrite::PublishedUncertain) | Err(SettingsStoreError::TargetChanged),
            ) => None,
            _ => baseline,
        };
        SettingsSave {
            candidate: self.candidate,
            store: self.store,
            baseline,
            result,
        }
    }
}

/// 应用宿主持有的设置发布所有者。
///
/// 所有窗口共享同一实例：窗口只提交候选、读取已发布设置，并在结算后
/// 取回结果；写入资格、代次与失败保持都由所有者统一裁决。
#[derive(Debug)]
pub(crate) struct SettingsGlobal {
    owner: RefCell<SettingsOwner>,
}

impl Global for SettingsGlobal {}

impl SettingsGlobal {
    pub(crate) fn new(owner: SettingsOwner) -> Self {
        Self {
            owner: RefCell::new(owner),
        }
    }

    /// 只读访问已发布设置、代次与诊断。
    pub(crate) fn with<R>(&self, read: impl FnOnce(&SettingsOwner) -> R) -> R {
        read(&self.owner.borrow())
    }

    /// 可变访问；窗口的 `begin`/`settle` 必须经此串行化。
    pub(crate) fn with_mut<R>(&self, update: impl FnOnce(&mut SettingsOwner) -> R) -> R {
        update(&mut self.owner.borrow_mut())
    }
}

/// 基线缺失时重新观察磁盘；只有磁盘仍等于窗口所见或候选本身才允许写入，
/// 外部写入的其它覆盖绝不被旧快照覆盖。
fn matching_baseline(
    store: &SettingsStore,
    current: &Settings,
    candidate: &Settings,
) -> Option<SettingsRead> {
    let observed = store.load().ok()?;
    let matches = observed.settings().map_or_else(
        || *current == Settings::default(),
        |load| load.issues.is_empty() && (&load.settings == current || &load.settings == candidate),
    );
    matches.then_some(observed)
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use aline_app_core::{AppearanceMode, LanguagePreference, Settings};

    use super::{
        SettingsBegin, SettingsBeginError, SettingsChange, SettingsGlobal, SettingsOwner,
        SettingsSettle,
    };
    use crate::native_window::settings_store::{SettingsStoreError, load_startup};

    type TestResult = Result<(), Box<dyn Error>>;

    struct TempSettings(PathBuf);

    impl TempSettings {
        fn new() -> Result<Self, Box<dyn Error>> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            let path = std::env::temp_dir().join(format!(
                "aline-settings-owner-{}-{nanos:x}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }

        fn file(&self) -> PathBuf {
            self.0.join("settings.toml")
        }
    }

    impl Drop for TempSettings {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn owner(temporary: &TempSettings) -> SettingsOwner {
        SettingsOwner::startup(load_startup(Some(&temporary.file())))
    }

    fn prepare(
        owner: &mut SettingsOwner,
        generation: u64,
        candidate: Settings,
    ) -> Result<SettingsChange, Box<dyn Error>> {
        match owner
            .begin(generation, candidate)
            .map_err(|error| format!("{error:?}"))?
        {
            SettingsBegin::Prepared(change) => Ok(*change),
            other => Err(format!("期望 Prepared，实际 {other:?}").into()),
        }
    }

    fn publish(
        owner: &mut SettingsOwner,
        generation: u64,
        candidate: Settings,
    ) -> Result<u64, Box<dyn Error>> {
        let change = prepare(owner, generation, candidate)?;
        match owner.settle(change.save()) {
            SettingsSettle::Published { generation } => Ok(generation),
            other => Err(format!("期望 Published，实际 {other:?}").into()),
        }
    }

    #[test]
    fn startup_preserves_existing_overrides_and_diagnostics() -> TestResult {
        let temporary = TempSettings::new()?;
        fs::write(
            temporary.file(),
            "[general]\nlanguage = \"zh-CN\"\nautosave = false\n\
             [plugins]\nhighlight = \"invalid\"\n",
        )?;
        let owner = owner(&temporary);
        let effective = owner.settings().effective();
        assert_eq!(effective.general.language, LanguagePreference::ZhCn);
        assert!(!effective.general.autosave);
        assert_eq!(owner.issues().len(), 1);
        assert_eq!(owner.generation(), 0);
        assert!(!owner.writing());
        Ok(())
    }

    #[test]
    fn two_windows_edit_different_settings_without_lost_updates() -> TestResult {
        let temporary = TempSettings::new()?;
        let mut owner = owner(&temporary);

        let mut autosave = Settings::default();
        autosave.general.autosave = Some(false);
        assert_eq!(publish(&mut owner, 0, autosave)?, 1);

        // 第二个窗口仍基于代次 0 提交整份候选：已被第一次发布取代。
        let mut stale = Settings::default();
        stale.appearance.mode = Some(AppearanceMode::Dark);
        let (current, generation) = match owner
            .begin(0, stale)
            .map_err(|error| format!("{error:?}"))?
        {
            SettingsBegin::Stale {
                current,
                generation,
            } => (*current, generation),
            other => return Err(format!("期望 Stale，实际 {other:?}").into()),
        };
        assert_eq!(generation, 1);
        assert_eq!(current.general.autosave, Some(false));

        // 窗口在最新发布之上重放自己的字段修改，两个字段都保留。
        let mut reapplied = current;
        reapplied.appearance.mode = Some(AppearanceMode::Dark);
        assert_eq!(publish(&mut owner, generation, reapplied)?, 2);

        let effective = owner.settings().effective();
        assert!(!effective.general.autosave);
        assert_eq!(effective.appearance.mode, AppearanceMode::Dark);
        let disk = Settings::load(&fs::read_to_string(temporary.file())?).settings;
        assert_eq!(disk.general.autosave, Some(false));
        assert_eq!(disk.appearance.mode, Some(AppearanceMode::Dark));
        Ok(())
    }

    #[test]
    fn second_window_is_busy_while_write_is_in_flight_then_succeeds() -> TestResult {
        let temporary = TempSettings::new()?;
        let mut owner = owner(&temporary);
        let mut first = Settings::default();
        first.general.autosave = Some(false);
        let change = prepare(&mut owner, 0, first)?;
        assert!(owner.writing());

        let mut second = owner.settings().clone();
        second.appearance.mode = Some(AppearanceMode::Dark);
        assert!(matches!(
            owner.begin(1, second.clone()),
            Err(SettingsBeginError::Busy)
        ));

        match owner.settle(change.save()) {
            SettingsSettle::Published { generation } => assert_eq!(generation, 1),
            other => return Err(format!("期望 Published，实际 {other:?}").into()),
        }
        assert!(!owner.writing());
        assert_eq!(publish(&mut owner, 1, second)?, 2);
        Ok(())
    }

    #[test]
    fn invalid_candidate_fails_without_publishing_and_allows_retry() -> TestResult {
        let temporary = TempSettings::new()?;
        let mut owner = owner(&temporary);
        let mut invalid = Settings::default();
        invalid.images.directory = Some(String::new());
        let change = prepare(&mut owner, 0, invalid)?;
        match owner.settle(change.save()) {
            SettingsSettle::Failed(error) => {
                assert_eq!(error, SettingsStoreError::InvalidValues);
            }
            other => return Err(format!("期望 Failed，实际 {other:?}").into()),
        }
        assert_eq!(owner.settings(), &Settings::default());
        assert_eq!(owner.generation(), 0);
        assert!(!owner.writing());

        let mut valid = Settings::default();
        valid.general.autosave = Some(false);
        assert_eq!(publish(&mut owner, 0, valid)?, 1);
        Ok(())
    }

    #[test]
    fn external_disk_change_fails_write_and_is_never_overwritten() -> TestResult {
        let temporary = TempSettings::new()?;
        fs::write(temporary.file(), "[general]\nautosave = false\n")?;
        let mut owner = owner(&temporary);
        let mut candidate = owner.settings().clone();
        candidate.appearance.mode = Some(AppearanceMode::Dark);
        let change = prepare(&mut owner, 0, candidate)?;

        // 写入在途时外部把磁盘改成另一种有效配置。
        fs::write(
            temporary.file(),
            "[general]\nautosave = true\n[appearance]\nmode = \"light\"\n",
        )?;
        match owner.settle(change.save()) {
            SettingsSettle::Failed(SettingsStoreError::TargetChanged) => {}
            other => return Err(format!("期望 TargetChanged，实际 {other:?}").into()),
        }
        assert_eq!(owner.generation(), 0);
        assert_eq!(owner.settings().appearance.mode, None);

        // 基线作废后重试：重新观察发现磁盘与本地快照不一致，不发起写入。
        let mut retry = owner.settings().clone();
        retry.appearance.mode = Some(AppearanceMode::Dark);
        let change = prepare(&mut owner, 0, retry)?;
        match owner.settle(change.save()) {
            SettingsSettle::Skipped => {}
            other => return Err(format!("期望 Skipped，实际 {other:?}").into()),
        }
        let disk = Settings::load(&fs::read_to_string(temporary.file())?).settings;
        assert_eq!(disk.general.autosave, Some(true));
        assert_eq!(disk.appearance.mode, Some(AppearanceMode::Light));
        Ok(())
    }

    #[test]
    fn unchanged_candidate_is_not_written() -> TestResult {
        let temporary = TempSettings::new()?;
        let mut owner = owner(&temporary);
        assert!(matches!(
            owner.begin(0, Settings::default()),
            Ok(SettingsBegin::Unchanged)
        ));
        assert!(!temporary.file().exists());
        Ok(())
    }

    #[test]
    fn owner_without_store_rejects_begin() -> TestResult {
        let mut owner = SettingsOwner::startup(load_startup(None));
        let mut candidate = Settings::default();
        candidate.general.autosave = Some(false);
        assert!(matches!(
            owner.begin(0, candidate),
            Err(SettingsBeginError::NoStore)
        ));
        Ok(())
    }

    #[test]
    fn windows_share_one_publication_owner_through_the_global() -> TestResult {
        let temporary = TempSettings::new()?;
        let global = SettingsGlobal::new(owner(&temporary));

        let mut first = Settings::default();
        first.general.autosave = Some(false);
        let change = match global.with_mut(|owner| owner.begin(0, first)) {
            Ok(SettingsBegin::Prepared(change)) => *change,
            other => return Err(format!("期望 Prepared，实际 {other:?}").into()),
        };
        // 第二个窗口在写入在途时被明确拒绝，不并发写盘。
        let mut second = Settings::default();
        second.appearance.mode = Some(AppearanceMode::Dark);
        assert!(matches!(
            global.with_mut(|owner| owner.begin(0, second.clone())),
            Err(SettingsBeginError::Busy)
        ));
        assert!(matches!(
            global.with_mut(|owner| owner.settle(change.save())),
            SettingsSettle::Published { generation: 1 }
        ));
        assert_eq!(global.with(|owner| owner.generation()), 1);

        // 第二个窗口仍基于旧代次：取得当前设置后重放自己的字段，两者都保留。
        let (current, generation) = match global.with_mut(|owner| owner.begin(0, second)) {
            Ok(SettingsBegin::Stale {
                current,
                generation,
            }) => (*current, generation),
            other => return Err(format!("期望 Stale，实际 {other:?}").into()),
        };
        assert_eq!(generation, 1);
        assert_eq!(current.general.autosave, Some(false));
        let mut reapplied = current;
        reapplied.appearance.mode = Some(AppearanceMode::Dark);
        assert!(matches!(
            global.with_mut(|owner| owner.begin(generation, reapplied)),
            Ok(SettingsBegin::Prepared(_))
        ));
        Ok(())
    }
}
