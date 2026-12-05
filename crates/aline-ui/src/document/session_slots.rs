//! 可寻址的 Markdown 会话槽：每个窗口/标签身份独占一个文档会话。
//!
//! 单窗宿主把写盘、外改与恢复回执一律结算给当前文档；多标签后，后台标签
//! 的计时与回执必须按 [`SessionOwner`] 路由回原文档，不能落到前台文档或
//! 被丢弃。本模块只做无头寻址与路由；原生 GPUI 接线归 3.x。

use super::{
    AutosaveAction, ExternalApplyResult, ExternalCheckCompletion, PreparedRecovery,
    ReadonlySession, RecoveryAction, RecoverySettlement, RecoveryStart, SaveResult, SessionOwner,
    WriteCompletion,
};

/// 一个身份下的文档会话。
struct MarkdownSlot {
    owner: SessionOwner,
    session: ReadonlySession,
}

/// 会话槽插入被拒绝的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SessionInsertError {
    /// 同一窗口/标签身份已有会话；宿主必须先移除旧会话。
    OwnerInUse,
}

/// 按 [`SessionOwner`] 寻址的文档会话集合；保持插入顺序。
#[derive(Default)]
pub(crate) struct MarkdownSessions {
    slots: Vec<MarkdownSlot>,
}

impl MarkdownSessions {
    /// 创建空集合。
    pub(crate) const fn new() -> Self {
        Self { slots: Vec::new() }
    }

    /// 用一个已建立的会话构造集合；身份唯一，不可能失败。
    pub(crate) fn from_single(owner: SessionOwner, session: ReadonlySession) -> Self {
        Self {
            slots: vec![MarkdownSlot { owner, session }],
        }
    }

    /// 插入一个会话；同一身份已存在时拒绝且不改动现有会话。
    pub(crate) fn insert(
        &mut self,
        owner: SessionOwner,
        session: ReadonlySession,
    ) -> Result<(), SessionInsertError> {
        if self.slots.iter().any(|slot| slot.owner == owner) {
            return Err(SessionInsertError::OwnerInUse);
        }
        self.slots.push(MarkdownSlot { owner, session });
        Ok(())
    }

    /// 移除并交还会话；本方法不取消在途任务，宿主必须先完成关闭流程
    /// （在途写盘、草稿与冲突）再移除，迟到回执此后由 `settle_*` 丢弃。
    pub(crate) fn remove(&mut self, owner: SessionOwner) -> Option<ReadonlySession> {
        let index = self.slots.iter().position(|slot| slot.owner == owner)?;
        Some(self.slots.remove(index).session)
    }

    /// 按身份借用会话。
    pub(crate) fn session(&self, owner: SessionOwner) -> Option<&ReadonlySession> {
        self.slots
            .iter()
            .find(|slot| slot.owner == owner)
            .map(|slot| &slot.session)
    }

    /// 按身份可变借用会话。
    pub(crate) fn session_mut(&mut self, owner: SessionOwner) -> Option<&mut ReadonlySession> {
        self.slots
            .iter_mut()
            .find(|slot| slot.owner == owner)
            .map(|slot| &mut slot.session)
    }

    /// 按插入顺序列出全部会话所有者；用于移动发布后的跨窗口路径更新。
    pub(crate) fn owners(&self) -> impl Iterator<Item = SessionOwner> + '_ {
        self.slots.iter().map(|slot| slot.owner)
    }

    /// 同步窗口内现有会话的图片设置，包含后台标签和等待打开的空会话。
    #[cfg(target_os = "macos")]
    pub(crate) fn configure_image_settings(
        &mut self,
        settings: &super::ImageSettings,
    ) -> Result<(), super::ImageSettingsError> {
        for slot in &mut self.slots {
            slot.session.configure_image_settings(settings.clone())?;
        }
        Ok(())
    }

    /// 会话数量。
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    /// 是否没有会话。
    pub(crate) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// 结算所有会话的自动保存计时；无文档的槽不产生条目。
    ///
    /// 返回 `Fire` 的每个身份都必须被宿主处理，否则该文档的到期时刻丢失。
    pub(crate) fn autosave_poll(&mut self, now_millis: u64) -> Vec<(SessionOwner, AutosaveAction)> {
        self.slots
            .iter_mut()
            .filter_map(|slot| {
                let action = slot.session.document_mut()?.autosave_poll(now_millis);
                Some((slot.owner, action))
            })
            .collect()
    }

    /// 结算所有会话的恢复计时；无文档或未挂接恢复的槽不产生条目。
    ///
    /// 返回 `Fire` 的每个身份都必须被宿主处理，否则该文档的到期时刻丢失。
    pub(crate) fn recovery_poll(&mut self, now: u64) -> Vec<(SessionOwner, RecoveryAction)> {
        self.slots
            .iter_mut()
            .filter_map(|slot| {
                let action = slot.session.document_mut()?.recovery_poll(now)?;
                Some((slot.owner, action))
            })
            .collect()
    }

    /// 布防一个会话的恢复计时并返回下一次到期时刻。
    pub(crate) fn recovery_arm(&mut self, owner: SessionOwner, now: u64) -> Option<u64> {
        let document = self.session_mut(owner)?.document_mut()?;
        document.recovery_arm(now);
        document.recovery_deadline()
    }

    /// 结算一次写盘完成项；身份已关闭时丢弃迟到回执。
    pub(crate) fn settle_save(
        &mut self,
        owner: SessionOwner,
        completion: WriteCompletion,
    ) -> Option<SaveResult> {
        Some(
            self.session_mut(owner)?
                .document_mut()?
                .settle_save_command(completion),
        )
    }

    /// 结算一次外改检查；身份已关闭时丢弃迟到回执。
    pub(crate) fn apply_external_check(
        &mut self,
        owner: SessionOwner,
        completion: ExternalCheckCompletion,
        now_millis: u64,
    ) -> Option<ExternalApplyResult> {
        Some(
            self.session_mut(owner)?
                .document_mut()?
                .apply_external_check(completion, now_millis),
        )
    }

    /// 开始一次恢复准备；身份不存在时返回 None。
    pub(crate) fn recovery_start(
        &mut self,
        owner: SessionOwner,
        now: u64,
    ) -> Option<RecoveryStart> {
        self.session_mut(owner)?.document_mut()?.recovery_start(now)
    }

    /// 复验后台恢复准备结果；身份不存在时返回 None。
    pub(crate) fn recovery_prepared(
        &mut self,
        owner: SessionOwner,
        prepared: PreparedRecovery,
        now: u64,
    ) -> Option<RecoveryStart> {
        self.session_mut(owner)?
            .document_mut()?
            .recovery_prepared(prepared, now)
    }

    /// 结算一次恢复发布；身份已关闭时丢弃迟到回执。
    pub(crate) fn recovery_settled(
        &mut self,
        owner: SessionOwner,
        settlement: RecoverySettlement,
        now: u64,
    ) -> Option<Option<&'static str>> {
        Some(
            self.session_mut(owner)?
                .document_mut()?
                .recovery_settled(settlement, now),
        )
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use aline_buffer::{HistoryBudget, LineIndexBudget, SelectionSpec, TextBudget};
    use aline_markdown::{ParseBudget, ParseConfig};
    use aline_source::StorageBudget;

    use crate::document::persistence::SaveStatus;
    use crate::document::{
        AutosaveAction, DocLimits, ExternalApplyResult, ExternalCheckCommand, ExternalCheckIntent,
        ExternalDiskState, OpenDisposition, ReadonlyOpenLimits, ReadonlySession, RecoveryAction,
        RecoveryConfig, RecoveryRoot, RecoveryStart, RecoveryStore, SaveCommand, SaveJob,
        SaveResult, SessionOwner, TabId, UnavailableResources, WindowId, WriteCompletion,
    };

    use super::{MarkdownSessions, SessionInsertError};

    /// 独占的临时目录；Drop 时递归清理。
    struct TempDir(PathBuf);

    impl TempDir {
        fn create(prefix: &str) -> Result<Self, Box<dyn Error>> {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            for attempt in 0..100u32 {
                let candidate = std::env::temp_dir().join(format!(
                    "{prefix}-{}-{nanos:x}-{unique}-{attempt}",
                    std::process::id()
                ));
                match fs::create_dir(&candidate) {
                    Ok(()) => return Ok(Self(candidate)),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error.into()),
                }
            }
            Err("无法创建会话槽测试目录".into())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn owner(window: u64, tab: u64) -> SessionOwner {
        SessionOwner::new(WindowId::from_value(window), TabId::from_value(tab))
    }

    fn editable_limits() -> ReadonlyOpenLimits {
        ReadonlyOpenLimits::new(
            StorageBudget::new(4096),
            DocLimits::new(
                TextBudget::new(4096),
                LineIndexBudget::new(128),
                HistoryBudget::new(16, 4096),
            ),
            ParseConfig::m0(),
            ParseBudget::m0(),
        )
        .with_editing()
    }

    fn open_editable(path: &Path) -> Result<ReadonlySession, Box<dyn Error>> {
        let mut session = ReadonlySession::new(editable_limits());
        let request = session.request_open()?;
        let job = session
            .accept_selection(&request, Some(vec![path.to_path_buf()]))?
            .ok_or("应生成打开工作")?;
        if !matches!(session.accept_open(job.run()), OpenDisposition::Applied) {
            return Err("打开应成功发布可编辑文档".into());
        }
        Ok(session)
    }

    fn open_with_recovery(
        path: &Path,
        store: &RecoveryStore,
    ) -> Result<ReadonlySession, Box<dyn Error>> {
        let mut session = ReadonlySession::new(editable_limits());
        session
            .configure_recovery(Some(RecoveryConfig {
                store: store.clone(),
                resources: Arc::new(UnavailableResources),
            }))
            .map_err(|error| format!("{error:?}"))?;
        let request = session.request_open()?;
        let job = session
            .accept_selection(&request, Some(vec![path.to_path_buf()]))?
            .ok_or("应生成打开工作")?;
        if !matches!(session.accept_open(job.run()), OpenDisposition::Applied) {
            return Err("打开应成功发布可编辑文档".into());
        }
        Ok(session)
    }

    fn open_block(session: &mut ReadonlySession) -> Result<(), Box<dyn Error>> {
        let document = session.document_mut().ok_or("应存在可编辑文档")?;
        let len = document.baseline().source().len();
        document
            .edit_core()?
            .open_block(0..len, SelectionSpec::new(0, 0))?;
        Ok(())
    }

    fn type_text(
        session: &mut ReadonlySession,
        at: usize,
        text: &str,
    ) -> Result<(), Box<dyn Error>> {
        session
            .document_mut()
            .ok_or("应存在可编辑文档")?
            .edit_core()?
            .type_text(at, text, 0)?;
        Ok(())
    }

    fn note_activity(session: &mut ReadonlySession, now: u64) -> Result<(), Box<dyn Error>> {
        session
            .document_mut()
            .ok_or("应存在可编辑文档")?
            .note_document_activity(now);
        Ok(())
    }

    fn request_save(session: &mut ReadonlySession) -> Result<SaveJob, Box<dyn Error>> {
        match session
            .document_mut()
            .ok_or("应存在可编辑文档")?
            .request_save_command()
        {
            SaveCommand::Run(job) => Ok(job),
            SaveCommand::Wait(_) => Err("无组合输入时应直接生成保存工作".into()),
            SaveCommand::Rejected(rejection) => Err(format!("保存被拒绝: {rejection:?}").into()),
        }
    }

    fn run_save(session: &mut ReadonlySession) -> Result<WriteCompletion, Box<dyn Error>> {
        Ok(request_save(session)?.run())
    }

    fn status(session: &ReadonlySession) -> Result<Option<SaveStatus>, Box<dyn Error>> {
        Ok(session
            .document()
            .ok_or("应存在可编辑文档")?
            .persistence_status())
    }

    fn is_dirty(session: &mut ReadonlySession) -> Result<bool, Box<dyn Error>> {
        let document = session.document_mut().ok_or("应存在可编辑文档")?;
        let snapshot = document.current_snapshot()?;
        document
            .persistence_is_dirty(&snapshot)
            .ok_or_else(|| "应存在保存协调器".into())
    }

    #[derive(Debug, Eq, PartialEq)]
    struct DocumentState {
        buffer: String,
        draft: Option<String>,
        selection: SelectionSpec,
        undo_depth: usize,
        history_nodes: usize,
    }

    fn document_state(session: &ReadonlySession) -> Result<DocumentState, Box<dyn Error>> {
        let document = session.document().ok_or("应存在可编辑文档")?;
        Ok(DocumentState {
            buffer: document.core().buffer_text()?,
            draft: document.core().open_block_draft().map(str::to_owned),
            selection: document.core().current_selection(),
            undo_depth: document.core().undo_depth(),
            history_nodes: document.core().history_node_count(),
        })
    }

    /// 以不同内容替换目标，同时保持字节长度和 mtime 不变。
    fn rewrite_same_size_and_mtime(target: &Path) -> Result<(), Box<dyn Error>> {
        use std::fs::{FileTimes, OpenOptions};

        let before = fs::metadata(target)?.modified()?;
        fs::write(target, b"y\n")?;
        OpenOptions::new()
            .write(true)
            .open(target)?
            .set_times(FileTimes::new().set_modified(before))?;
        if fs::metadata(target)?.modified()? != before {
            return Err("修改时间未保持不变".into());
        }
        Ok(())
    }

    fn run_external_check(
        sessions: &mut MarkdownSessions,
        owner: SessionOwner,
        intent: ExternalCheckIntent,
    ) -> Result<ExternalCheckCommand, Box<dyn Error>> {
        let document = sessions
            .session_mut(owner)
            .ok_or("缺少会话")?
            .document_mut()
            .ok_or("应存在可编辑文档")?;
        Ok(document.request_external_check(intent))
    }

    fn run_recovery(
        sessions: &mut MarkdownSessions,
        owner: SessionOwner,
        now: u64,
    ) -> Result<Option<Option<&'static str>>, Box<dyn Error>> {
        let start = sessions
            .recovery_start(owner, now)
            .ok_or("恢复会话应可开始")?;
        let job = match start {
            RecoveryStart::Prepare(job) => job,
            other => return Err(format!("期望准备阶段，实际 {other:?}").into()),
        };
        let prepared = job.run();
        match sessions.recovery_prepared(owner, prepared, now) {
            Some(RecoveryStart::Publish(job)) => {
                let settlement = job.run();
                Ok(sessions.recovery_settled(owner, settlement, now))
            }
            Some(RecoveryStart::Settled { feedback }) => Ok(Some(feedback)),
            Some(RecoveryStart::Prepare(_)) => Err("准备结果不应再次准备".into()),
            Some(RecoveryStart::Retire(_)) => Err("准备结果不应直接退役".into()),
            None => Err("准备结果应被当前会话采纳".into()),
        }
    }

    #[test]
    fn tab_modified_tracks_only_this_sessions_unsaved_edits() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::create("aline-sessions-tab-modified")?;
        let a_path = directory.0.join("a.md");
        fs::write(&a_path, b"x\n")?;

        let mut session = open_editable(&a_path)?;
        let modified = |session: &mut ReadonlySession| -> Result<bool, Box<dyn Error>> {
            Ok(session
                .document_mut()
                .ok_or("应存在可编辑文档")?
                .tab_modified())
        };
        assert!(!modified(&mut session)?, "刚打开的文档不应显示修改标识");

        open_block(&mut session)?;
        type_text(&mut session, 1, "a")?;
        assert!(modified(&mut session)?, "未保存编辑应显示修改标识");

        let completion = run_save(&mut session)?;
        assert_eq!(
            session
                .document_mut()
                .ok_or("应存在可编辑文档")?
                .settle_save_command(completion),
            SaveResult::Saved
        );
        assert!(!modified(&mut session)?, "保存结算后应清除修改标识");
        Ok(())
    }

    #[test]
    fn single_session_construction_keeps_the_owner_addressable() -> Result<(), Box<dyn Error>> {
        let address = owner(3, 7);
        let sessions =
            MarkdownSessions::from_single(address, ReadonlySession::new(editable_limits()));
        assert_eq!(sessions.len(), 1);
        assert!(sessions.session(address).is_some());
        assert!(
            sessions.session(owner(3, 8)).is_none(),
            "其它身份不得借到该会话"
        );
        Ok(())
    }

    #[test]
    fn duplicate_owner_is_rejected_without_replacing_the_live_session() -> Result<(), Box<dyn Error>>
    {
        let directory = TempDir::create("aline-sessions-duplicate")?;
        let a_path = directory.0.join("a.md");
        fs::write(&a_path, b"x\n")?;

        let owner_a = owner(1, 1);
        let mut sessions = MarkdownSessions::new();
        assert!(sessions.is_empty());
        sessions
            .insert(owner_a, open_editable(&a_path)?)
            .map_err(|error| format!("{error:?}"))?;
        let duplicate = open_editable(&a_path)?;
        assert_eq!(
            sessions.insert(owner_a, duplicate),
            Err(SessionInsertError::OwnerInUse),
            "同一身份不得静默替换"
        );
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            document_state(sessions.session(owner_a).ok_or("缺少会话")?)?.buffer,
            "x\n",
            "原会话必须保持不变"
        );
        Ok(())
    }

    #[test]
    fn background_autosave_settles_only_to_its_own_document() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::create("aline-sessions-autosave")?;
        let a_path = directory.0.join("a.md");
        let b_path = directory.0.join("b.md");
        fs::write(&a_path, b"x\n")?;
        fs::write(&b_path, b"x\n")?;

        let owner_a = owner(1, 1);
        let owner_b = owner(1, 2);
        let mut sessions = MarkdownSessions::new();
        sessions
            .insert(owner_a, open_editable(&a_path)?)
            .map_err(|error| format!("{error:?}"))?;
        sessions
            .insert(owner_b, open_editable(&b_path)?)
            .map_err(|error| format!("{error:?}"))?;
        open_block(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        open_block(sessions.session_mut(owner_b).ok_or("缺少会话 B")?)?;
        type_text(sessions.session_mut(owner_a).ok_or("缺少会话 A")?, 1, "a")?;
        type_text(sessions.session_mut(owner_b).ok_or("缺少会话 B")?, 1, "b")?;
        note_activity(sessions.session_mut(owner_a).ok_or("缺少会话 A")?, 0)?;
        note_activity(sessions.session_mut(owner_b).ok_or("缺少会话 B")?, 0)?;
        let b_before = document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?;

        assert_eq!(
            sessions.autosave_poll(999),
            vec![
                (
                    owner_a,
                    AutosaveAction::NotDue {
                        remaining_millis: 1
                    }
                ),
                (
                    owner_b,
                    AutosaveAction::NotDue {
                        remaining_millis: 1
                    }
                ),
            ],
            "两个文档各自按 1 秒防抖计时"
        );
        assert_eq!(
            sessions.autosave_poll(1_000),
            vec![
                (owner_a, AutosaveAction::Fire),
                (owner_b, AutosaveAction::Fire)
            ],
            "后台标签的计时也必须到期"
        );

        let completion = run_save(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        assert_eq!(
            sessions.settle_save(owner_a, completion),
            Some(SaveResult::Saved)
        );
        assert_eq!(fs::read(&a_path)?, b"xa\n", "A 的自动保存应写盘");
        assert_eq!(fs::read(&b_path)?, b"x\n", "A 的保存不得写 B 的文件");
        assert_eq!(
            document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?,
            b_before,
            "A 的保存不得改变 B 的输入、选区或历史"
        );
        assert_eq!(
            status(sessions.session(owner_b).ok_or("缺少会话 B")?)?,
            Some(SaveStatus::Idle)
        );
        assert!(!is_dirty(
            sessions.session_mut(owner_a).ok_or("缺少会话 A")?
        )?);

        let completion = run_save(sessions.session_mut(owner_b).ok_or("缺少会话 B")?)?;
        assert_eq!(
            sessions.settle_save(owner_b, completion),
            Some(SaveResult::Saved)
        );
        assert_eq!(fs::read(&b_path)?, b"xb\n", "B 自己的保存应写盘");
        assert_eq!(fs::read(&a_path)?, b"xa\n", "B 的保存不得回写 A 的文件");
        Ok(())
    }

    #[test]
    fn late_save_receipt_after_slot_removal_is_dropped() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::create("aline-sessions-late")?;
        let a_path = directory.0.join("a.md");
        let b_path = directory.0.join("b.md");
        fs::write(&a_path, b"x\n")?;
        fs::write(&b_path, b"x\n")?;

        let owner_a = owner(2, 1);
        let owner_b = owner(2, 2);
        let mut sessions = MarkdownSessions::new();
        sessions
            .insert(owner_a, open_editable(&a_path)?)
            .map_err(|error| format!("{error:?}"))?;
        sessions
            .insert(owner_b, open_editable(&b_path)?)
            .map_err(|error| format!("{error:?}"))?;
        open_block(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        type_text(sessions.session_mut(owner_a).ok_or("缺少会话 A")?, 1, "a")?;
        note_activity(sessions.session_mut(owner_a).ok_or("缺少会话 A")?, 0)?;
        let b_before = document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?;

        let job = request_save(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        let removed = sessions.remove(owner_a).ok_or("应移除会话 A")?;
        drop(removed);
        assert!(sessions.session(owner_a).is_none());
        assert_eq!(sessions.len(), 1);

        let completion = job.run();
        assert_eq!(
            sessions.settle_save(owner_a, completion),
            None,
            "身份已关闭的迟到回执必须丢弃"
        );
        assert_eq!(fs::read(&a_path)?, b"xa\n", "已在途的写盘仍应完成");
        assert_eq!(fs::read(&b_path)?, b"x\n");
        assert_eq!(
            document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?,
            b_before,
            "迟到回执不得落到剩余会话"
        );
        Ok(())
    }

    #[test]
    fn foreign_save_receipt_does_not_touch_other_document() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::create("aline-sessions-foreign")?;
        let a_path = directory.0.join("a.md");
        let b_path = directory.0.join("b.md");
        fs::write(&a_path, b"x\n")?;
        fs::write(&b_path, b"x\n")?;

        let owner_a = owner(3, 1);
        let owner_b = owner(3, 2);
        let mut sessions = MarkdownSessions::new();
        sessions
            .insert(owner_a, open_editable(&a_path)?)
            .map_err(|error| format!("{error:?}"))?;
        sessions
            .insert(owner_b, open_editable(&b_path)?)
            .map_err(|error| format!("{error:?}"))?;
        open_block(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        open_block(sessions.session_mut(owner_b).ok_or("缺少会话 B")?)?;
        type_text(sessions.session_mut(owner_a).ok_or("缺少会话 A")?, 1, "a")?;
        type_text(sessions.session_mut(owner_b).ok_or("缺少会话 B")?, 1, "b")?;
        let b_before = document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?;

        let job = request_save(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        let completion = job.run();
        assert_eq!(
            sessions.settle_save(owner_b, completion),
            Some(SaveResult::Stale),
            "外来完成项必须被协调器拒绝"
        );
        assert_eq!(
            document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?,
            b_before,
            "外来回执不得改变 B 的输入、选区或历史"
        );
        assert_eq!(
            status(sessions.session(owner_b).ok_or("缺少会话 B")?)?,
            Some(SaveStatus::Idle)
        );
        // 错误路由会吞掉 A 的回执；本用例固定该代价，正确路由由 owner 参数保证。
        assert_eq!(
            status(sessions.session(owner_a).ok_or("缺少会话 A")?)?,
            Some(SaveStatus::Saving),
            "外来结算不得清除 A 的在途状态"
        );
        assert_eq!(fs::read(&a_path)?, b"xa\n", "写盘在结算前已发生");
        Ok(())
    }

    #[test]
    fn external_change_and_undoable_reload_route_to_originating_document()
    -> Result<(), Box<dyn Error>> {
        let directory = TempDir::create("aline-sessions-external")?;
        let a_path = directory.0.join("a.md");
        let b_path = directory.0.join("b.md");
        fs::write(&a_path, b"x\n")?;
        fs::write(&b_path, b"x\n")?;

        let owner_a = owner(4, 1);
        let owner_b = owner(4, 2);
        let mut sessions = MarkdownSessions::new();
        sessions
            .insert(owner_a, open_editable(&a_path)?)
            .map_err(|error| format!("{error:?}"))?;
        sessions
            .insert(owner_b, open_editable(&b_path)?)
            .map_err(|error| format!("{error:?}"))?;
        open_block(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        open_block(sessions.session_mut(owner_b).ok_or("缺少会话 B")?)?;
        type_text(sessions.session_mut(owner_a).ok_or("缺少会话 A")?, 1, "a")?;
        type_text(sessions.session_mut(owner_b).ok_or("缺少会话 B")?, 1, "b")?;
        let b_before = document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?;

        rewrite_same_size_and_mtime(&a_path)?;
        let ExternalCheckCommand::Run(job) =
            run_external_check(&mut sessions, owner_a, ExternalCheckIntent::Focus)?
        else {
            return Err("外改检查应生成后台工作".into());
        };
        let completion = job.run();
        assert_eq!(
            sessions.apply_external_check(owner_a, completion, 10),
            Some(ExternalApplyResult::Presented(ExternalDiskState::Changed)),
            "同 size/mtime 外改应在 A 上呈现冲突"
        );
        {
            let document = sessions
                .session(owner_a)
                .ok_or("缺少会话 A")?
                .document()
                .ok_or("应存在可编辑文档")?;
            assert_eq!(
                document.external_view().ok_or("应呈现冲突视图")?.state,
                ExternalDiskState::Changed
            );
            assert!(document.autosave_paused());
            assert_eq!(document.persistence_status(), Some(SaveStatus::Conflict));
            assert_eq!(document.core().buffer_text()?, "x\n");
            assert_eq!(document.core().open_block_draft(), Some("a"));
        }
        assert_eq!(
            document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?,
            b_before,
            "A 的冲突呈现不得改变 B 的输入、选区或历史"
        );
        assert_eq!(
            status(sessions.session(owner_b).ok_or("缺少会话 B")?)?,
            Some(SaveStatus::Idle)
        );

        // 先提交草稿，再显式载入磁盘；这样载入前的本地内容进入撤销历史。
        sessions
            .session_mut(owner_a)
            .ok_or("缺少会话 A")?
            .document_mut()
            .ok_or("应存在可编辑文档")?
            .edit_core()?
            .commit_open_block(15)?;
        let ExternalCheckCommand::Run(job) =
            run_external_check(&mut sessions, owner_a, ExternalCheckIntent::Reload)?
        else {
            return Err("外改检查应生成后台工作".into());
        };
        let completion = job.run();
        assert_eq!(
            sessions.apply_external_check(owner_a, completion, 20),
            Some(ExternalApplyResult::Reloaded),
            "显式载入应实际加载磁盘内容"
        );
        {
            let document = sessions
                .session(owner_a)
                .ok_or("缺少会话 A")?
                .document()
                .ok_or("应存在可编辑文档")?;
            assert_eq!(document.core().buffer_text()?, "y\n");
            assert_eq!(document.baseline().source(), "y\n");
            assert!(document.external_view().is_none());
            assert!(!document.autosave_paused());
            assert_eq!(document.persistence_status(), Some(SaveStatus::Idle));
        }
        {
            let document = sessions
                .session_mut(owner_a)
                .ok_or("缺少会话 A")?
                .document_mut()
                .ok_or("应存在可编辑文档")?;
            document.edit_core()?.undo()?;
            assert!(document.note_history_move(), "撤销越过载入边界应新进入暂停");
            assert_eq!(
                document.core().buffer_text()?,
                "xa\n",
                "撤销应取回载入前的本地内容"
            );
            assert!(document.autosave_paused());
        }
        assert_eq!(
            document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?,
            b_before,
            "A 的载入与撤销不得改变 B 的输入、选区或历史"
        );
        assert_eq!(fs::read(&a_path)?, b"y\n", "载入磁盘不得改写磁盘");
        assert_eq!(fs::read(&b_path)?, b"x\n");
        Ok(())
    }

    #[test]
    fn recovery_timers_and_settlements_are_per_document() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::create("aline-sessions-recovery")?;
        let a_path = directory.0.join("a.md");
        let b_path = directory.0.join("b.md");
        fs::write(&a_path, b"x\n")?;
        fs::write(&b_path, b"x\n")?;
        let root_path = directory.0.join("recovery");
        fs::create_dir(&root_path)?;
        let root = RecoveryRoot::open(&root_path).map_err(|error| format!("{error:?}"))?;
        let store = RecoveryStore::open(root).map_err(|error| format!("{error:?}"))?;

        let owner_a = owner(5, 1);
        let owner_b = owner(5, 2);
        let mut sessions = MarkdownSessions::new();
        sessions
            .insert(owner_a, open_with_recovery(&a_path, &store)?)
            .map_err(|error| format!("{error:?}"))?;
        sessions
            .insert(owner_b, open_with_recovery(&b_path, &store)?)
            .map_err(|error| format!("{error:?}"))?;
        open_block(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        open_block(sessions.session_mut(owner_b).ok_or("缺少会话 B")?)?;
        type_text(sessions.session_mut(owner_a).ok_or("缺少会话 A")?, 1, "a")?;
        type_text(sessions.session_mut(owner_b).ok_or("缺少会话 B")?, 1, "b")?;
        let b_before = document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?;

        assert_eq!(sessions.recovery_arm(owner_a, 0), Some(10_000));
        assert_eq!(sessions.recovery_arm(owner_b, 0), Some(10_000));
        assert_eq!(
            sessions.recovery_poll(9_999),
            vec![
                (
                    owner_a,
                    RecoveryAction::NotDue {
                        remaining_millis: 1
                    }
                ),
                (
                    owner_b,
                    RecoveryAction::NotDue {
                        remaining_millis: 1
                    }
                ),
            ],
            "两个文档各自按 10 秒计时"
        );
        assert_eq!(
            sessions.recovery_poll(10_000),
            vec![
                (owner_a, RecoveryAction::Fire),
                (owner_b, RecoveryAction::Fire)
            ],
            "后台标签的恢复计时也必须到期"
        );

        assert_eq!(run_recovery(&mut sessions, owner_a, 10_000)?, Some(None));
        let scan = store.scan().map_err(|error| format!("{error:?}"))?;
        assert_eq!(scan.lineages.len(), 1, "只有 A 应产生恢复记录");
        assert_eq!(scan.recoverable_lineages().len(), 1);
        assert_eq!(
            document_state(sessions.session(owner_b).ok_or("缺少会话 B")?)?,
            b_before,
            "A 的恢复不得改变 B 的输入、选区或历史"
        );
        assert_eq!(fs::read(&a_path)?, b"x\n", "恢复不得改写文档文件");

        assert_eq!(run_recovery(&mut sessions, owner_b, 10_000)?, Some(None));
        let scan = store.scan().map_err(|error| format!("{error:?}"))?;
        assert_eq!(scan.lineages.len(), 2, "B 的恢复应写入自己的谱系");
        assert_eq!(
            sessions.recovery_poll(20_000),
            vec![
                (owner_a, RecoveryAction::Fire),
                (owner_b, RecoveryAction::Fire)
            ],
            "结算后两个文档应各自重新布防"
        );
        Ok(())
    }
}
