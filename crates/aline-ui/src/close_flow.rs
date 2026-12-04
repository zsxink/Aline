//! 当前/其他/全部/整窗/退出共用的无头关闭序列。
//!
//! 序列只决定“下一个处理哪个标签、何时需要用户选择、何时停止”，真实保存、
//! 恢复材料退役和窗口销毁由宿主执行；每个目标在一次序列中最多产生一次关闭
//! 动作。

use crate::document::TabId;

/// 触发关闭序列的范围。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseScope {
    /// 只处理触发关闭的标签（未指定时为活动标签）。
    Current,
    /// 处理当前标签之外的全部标签。
    Others,
    /// 处理全部标签。
    All,
    /// 处理整窗标签；全部关闭后窗口才可销毁。
    Window,
    /// 处理整窗标签；所有窗口处理完毕后应用才可退出。
    Quit,
}

/// 关闭序列中的一个标签及其类型。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CloseTab {
    id: TabId,
    kind: CloseTabKind,
}

impl CloseTab {
    /// 用稳定标签 ID 与类型构造目标。
    pub const fn new(id: TabId, kind: CloseTabKind) -> Self {
        Self { id, kind }
    }

    /// 稳定标签 ID。
    pub const fn id(&self) -> TabId {
        self.id
    }

    /// 标签类型。
    pub const fn kind(&self) -> CloseTabKind {
        self.kind
    }
}

/// 标签内容类别；图片标签没有草稿，跳过询问直接关闭。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseTabKind {
    /// 需要按会话状态决定是否询问的文档标签。
    Document,
    /// 无需保存与恢复材料的图片标签。
    Image,
}

/// 宿主每一步重新读取到的标签状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TabCondition {
    /// 没有草稿、活跃组合、未结算写入或新编辑。
    Clean,
    /// 需要用户选择保存、放弃或取消。
    NeedsDecision,
    /// 仍有未结算写入；等待结算后重新读取。
    Unsettled,
    /// 平台组合输入尚未结束；按 ED-01 等待结束或由用户取消请求。
    Composing,
}

/// 用户在关闭询问中的选择。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseChoice {
    /// 保存后关闭。
    Save,
    /// 放弃草稿并关闭。
    Discard,
    /// 取消本次关闭序列。
    Cancel,
}

/// 真实保存写入的结算结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveOutcome {
    /// 已写入磁盘。
    Saved,
    /// 写入失败。
    Failed,
    /// 目标已被外部改动，需要用户处理冲突。
    Conflict,
    /// 没有写入权限。
    PermissionDenied,
    /// 另存为路径选择器被取消；未产生写入。
    SelectorCancelled,
}

/// 关闭序列停止的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopReason {
    /// 用户取消。
    Cancelled,
    /// 保存写入失败。
    SaveFailed,
    /// 保存遇到外部改动冲突。
    SaveConflict,
    /// 保存没有权限。
    PermissionDenied,
    /// 另存为路径选择器被取消。
    SelectorCancelled,
}

/// 序列要求宿主执行的下一步。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CloseStep {
    /// 关闭该标签；同一目标不会再次返回本动作。
    Close(TabId),
    /// 询问用户保存、放弃或取消。
    Decide(TabId),
    /// 开始真实保存；结算后调用 [`CloseFlow::saved`]。
    Save(TabId),
    /// 等待未结算写入完成，然后重新读取状态并再次调用 [`CloseFlow::step`]。
    Wait(TabId),
    /// 序列已停止。
    Stopped(CloseStopped),
    /// 迟到、重复或不属于当前目标的回调，未改变任何状态。
    Ignored,
}

/// 序列正常处理完目标后的结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CloseFinished {
    scope: CloseScope,
    closed: Vec<TabId>,
    focus: Option<TabId>,
    all_tabs_closed: bool,
}

impl CloseFinished {
    /// 触发本次序列的范围。
    pub const fn scope(&self) -> CloseScope {
        self.scope
    }

    /// 已关闭的标签，按处理顺序排列。
    pub fn closed(&self) -> &[TabId] {
        &self.closed
    }

    /// 处理结束后应聚焦的标签；没有剩余标签时为 `None`。
    pub const fn focus(&self) -> Option<TabId> {
        self.focus
    }

    /// 窗口内是否已无标签；窗口销毁与实际退出由宿主按范围决定。
    pub const fn all_tabs_closed(&self) -> bool {
        self.all_tabs_closed
    }
}

/// 序列停止后的结果；停止目标及其后的标签均未处理。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CloseStopped {
    scope: CloseScope,
    tab: TabId,
    reason: StopReason,
    closed: Vec<TabId>,
    pending: Vec<TabId>,
    focus: Option<TabId>,
}

impl CloseStopped {
    /// 触发本次序列的范围。
    pub const fn scope(&self) -> CloseScope {
        self.scope
    }

    /// 导致停止的标签。
    pub const fn tab(&self) -> TabId {
        self.tab
    }

    /// 停止原因。
    pub const fn reason(&self) -> StopReason {
        self.reason
    }

    /// 停止前已关闭的标签。
    pub fn closed(&self) -> &[TabId] {
        &self.closed
    }

    /// 停止标签及其后尚未处理的标签。
    pub fn pending(&self) -> &[TabId] {
        &self.pending
    }

    /// 停止后应聚焦的标签；优先保留仍打开的活动标签，否则取相邻可用标签。
    ///
    /// 停止标签自身只在没有活动标签可保留时才可能成为焦点；关闭未激活标签
    /// 不会因停止而把焦点切到该标签。
    pub const fn focus(&self) -> Option<TabId> {
        self.focus
    }
}

/// 按固定目标序列逐标签推进的关闭状态机。
///
/// 目标顺序在 [`CloseFlow::start`] 时按窗口标签顺序固定；调用方为当前目标
/// 重新读取状态后调用 [`CloseFlow::step`]，每次最多推进一个目标。
#[derive(Debug)]
pub struct CloseFlow {
    scope: CloseScope,
    tabs: Vec<CloseTab>,
    targets: Vec<TabId>,
    index: usize,
    active: Option<TabId>,
    closed: Vec<TabId>,
    waiting: Option<TabId>,
    deferred: Option<TabId>,
    saving: Option<TabId>,
    edited_while_saving: bool,
    stopped: Option<CloseStopped>,
    finished: Option<CloseFinished>,
}

impl CloseFlow {
    /// 按范围固定目标 ID 序列；标签顺序即窗口标签顺序。
    pub fn start(scope: CloseScope, tabs: &[CloseTab], active: Option<TabId>) -> Self {
        Self::start_on(scope, tabs, active, None)
    }

    /// 同 [`Self::start`]，但由调用方指出触发关闭的标签。
    ///
    /// 标签的关闭按钮可能属于非活动标签；`Current` 只处理该标签，`Others`
    /// 保留该标签，缺省或未知时回退到活动标签。整窗与退出忽略该参数。
    pub fn start_on(
        scope: CloseScope,
        tabs: &[CloseTab],
        active: Option<TabId>,
        requested: Option<TabId>,
    ) -> Self {
        let known = |id: TabId| tabs.iter().any(|tab| tab.id == id);
        let keep = requested.filter(|id| known(*id)).or(active);
        let targets: Vec<TabId> = match scope {
            CloseScope::Current => keep.filter(|id| known(*id)).into_iter().collect(),
            CloseScope::Others => tabs
                .iter()
                .map(CloseTab::id)
                .filter(|id| Some(*id) != keep)
                .collect(),
            CloseScope::All | CloseScope::Window | CloseScope::Quit => {
                tabs.iter().map(CloseTab::id).collect()
            }
        };
        let mut flow = Self {
            scope,
            tabs: tabs.to_vec(),
            targets,
            index: 0,
            active,
            closed: Vec::new(),
            waiting: None,
            deferred: None,
            saving: None,
            edited_while_saving: false,
            stopped: None,
            finished: None,
        };
        if flow.targets.is_empty() {
            flow.finish();
        }
        flow
    }

    /// 触发本次序列的范围。
    pub const fn scope(&self) -> CloseScope {
        self.scope
    }

    /// 已关闭的标签，按处理顺序排列。
    pub fn closed(&self) -> &[TabId] {
        &self.closed
    }

    /// 当前等待宿主处理的标签。
    pub fn current(&self) -> Option<TabId> {
        self.targets.get(self.index).copied()
    }

    /// 正常处理完目标后的结果。
    pub const fn finished(&self) -> Option<&CloseFinished> {
        self.finished.as_ref()
    }

    /// 序列停止后的结果。
    pub const fn stopped(&self) -> Option<&CloseStopped> {
        self.stopped.as_ref()
    }

    /// 序列是否已经结束（完成或停止）。
    pub const fn is_terminal(&self) -> bool {
        self.finished.is_some() || self.stopped.is_some()
    }

    /// 为当前目标提交宿主重新读取的状态；每次最多推进一个目标。
    pub fn step(&mut self, id: TabId, condition: TabCondition) -> CloseStep {
        if self.is_terminal() || self.saving.is_some() {
            return CloseStep::Ignored;
        }
        if self.current() != Some(id) {
            return CloseStep::Ignored;
        }
        if self.waiting == Some(id) {
            return CloseStep::Decide(id);
        }
        if self.kind_of(id) == Some(CloseTabKind::Image) {
            return self.close_target(id);
        }
        match condition {
            TabCondition::Clean => {
                self.deferred = None;
                self.close_target(id)
            }
            TabCondition::NeedsDecision => {
                self.deferred = None;
                self.waiting = Some(id);
                CloseStep::Decide(id)
            }
            TabCondition::Unsettled | TabCondition::Composing => {
                self.deferred = Some(id);
                CloseStep::Wait(id)
            }
        }
    }

    /// 记录保存进行期间发生的新编辑；保存结算后需重新询问，不能直接关闭。
    pub fn edited(&mut self, id: TabId) {
        if !self.is_terminal() && self.saving == Some(id) {
            self.edited_while_saving = true;
        }
    }

    /// 提交用户在关闭询问中的选择；只有等待中的目标会被推进。
    pub fn resolve(&mut self, id: TabId, choice: CloseChoice) -> CloseStep {
        if self.is_terminal() || self.saving.is_some() {
            return CloseStep::Ignored;
        }
        if self.deferred == Some(id) {
            return match choice {
                CloseChoice::Cancel => self.stop(StopReason::Cancelled),
                CloseChoice::Save | CloseChoice::Discard => CloseStep::Wait(id),
            };
        }
        if self.waiting != Some(id) {
            return CloseStep::Ignored;
        }
        match choice {
            CloseChoice::Cancel => self.stop(StopReason::Cancelled),
            CloseChoice::Discard => {
                self.waiting = None;
                self.close_target(id)
            }
            CloseChoice::Save => {
                self.saving = Some(id);
                self.edited_while_saving = false;
                CloseStep::Save(id)
            }
        }
    }

    /// 提交真实保存的结算结果；一次保存只能结算一次。
    pub fn saved(&mut self, id: TabId, outcome: SaveOutcome) -> CloseStep {
        if self.is_terminal() || self.saving != Some(id) {
            return CloseStep::Ignored;
        }
        self.saving = None;
        match outcome {
            SaveOutcome::Saved if self.edited_while_saving => {
                self.edited_while_saving = false;
                self.waiting = Some(id);
                CloseStep::Decide(id)
            }
            SaveOutcome::Saved => {
                self.waiting = None;
                self.close_target(id)
            }
            SaveOutcome::Failed => self.stop(StopReason::SaveFailed),
            SaveOutcome::Conflict => self.stop(StopReason::SaveConflict),
            SaveOutcome::PermissionDenied => self.stop(StopReason::PermissionDenied),
            SaveOutcome::SelectorCancelled => self.stop(StopReason::SelectorCancelled),
        }
    }

    fn kind_of(&self, id: TabId) -> Option<CloseTabKind> {
        self.tabs
            .iter()
            .find(|tab| tab.id == id)
            .map(CloseTab::kind)
    }

    fn close_target(&mut self, id: TabId) -> CloseStep {
        self.closed.push(id);
        self.waiting = None;
        self.deferred = None;
        self.saving = None;
        self.edited_while_saving = false;
        self.index += 1;
        if self.index >= self.targets.len() {
            self.finish();
        }
        CloseStep::Close(id)
    }

    fn finish(&mut self) {
        self.finished = Some(CloseFinished {
            scope: self.scope,
            closed: self.closed.clone(),
            focus: focus_after(&self.tabs, &self.closed, self.active),
            all_tabs_closed: self.closed.len() == self.tabs.len(),
        });
    }

    fn stop(&mut self, reason: StopReason) -> CloseStep {
        let Some(tab) = self.current() else {
            return CloseStep::Ignored;
        };
        let stopped = CloseStopped {
            scope: self.scope,
            tab,
            reason,
            closed: self.closed.clone(),
            pending: self.targets[self.index..].to_vec(),
            focus: focus_after(&self.tabs, &self.closed, self.active),
        };
        self.waiting = None;
        self.deferred = None;
        self.saving = None;
        self.edited_while_saving = false;
        self.stopped = Some(stopped.clone());
        CloseStep::Stopped(stopped)
    }
}

fn focus_after(tabs: &[CloseTab], closed: &[TabId], active: Option<TabId>) -> Option<TabId> {
    let open = |id: TabId| tabs.iter().any(|tab| tab.id == id) && !closed.contains(&id);
    if active.is_some_and(open) {
        return active;
    }
    if let Some(position) = active.and_then(|id| tabs.iter().position(|tab| tab.id == id)) {
        if let Some(tab) = tabs[position + 1..].iter().find(|tab| open(tab.id)) {
            return Some(tab.id);
        }
        if let Some(tab) = tabs[..position].iter().rev().find(|tab| open(tab.id)) {
            return Some(tab.id);
        }
    }
    tabs.iter().find(|tab| open(tab.id)).map(CloseTab::id)
}

#[cfg(test)]
mod tests {
    use super::{
        CloseChoice, CloseFlow, CloseScope, CloseStep, CloseTab, CloseTabKind, SaveOutcome,
        StopReason, TabCondition,
    };
    use crate::document::TabId;

    fn id(value: u64) -> TabId {
        TabId::from_value(value)
    }

    fn document(value: u64) -> CloseTab {
        CloseTab::new(id(value), CloseTabKind::Document)
    }

    fn image(value: u64) -> CloseTab {
        CloseTab::new(id(value), CloseTabKind::Image)
    }

    #[test]
    fn current_scope_closes_only_the_active_tab_and_moves_focus() {
        let tabs = [document(1), document(2), document(3)];
        let mut flow = CloseFlow::start(CloseScope::Current, &tabs, Some(id(2)));
        assert_eq!(flow.current(), Some(id(2)));
        assert_eq!(
            flow.step(id(2), TabCondition::Clean),
            CloseStep::Close(id(2))
        );
        assert_eq!(flow.closed(), [id(2)]);
        assert!(flow.finished().is_some(), "应已结束");
        if let Some(finished) = flow.finished() {
            assert_eq!(finished.closed(), [id(2)]);
            assert_eq!(finished.focus(), Some(id(3)));
            assert!(!finished.all_tabs_closed());
        }
    }

    #[test]
    fn current_scope_closes_the_requested_inactive_tab_without_activating_it() {
        let tabs = [document(1), document(2), document(3)];
        let mut flow = CloseFlow::start_on(CloseScope::Current, &tabs, Some(id(1)), Some(id(2)));
        assert_eq!(flow.current(), Some(id(2)));
        assert_eq!(
            flow.step(id(2), TabCondition::Clean),
            CloseStep::Close(id(2))
        );
        assert!(flow.finished().is_some(), "应已结束");
        if let Some(finished) = flow.finished() {
            assert_eq!(finished.closed(), [id(2)]);
            assert_eq!(finished.focus(), Some(id(1)), "活动标签不应被切换");
        }
    }

    #[test]
    fn others_scope_keeps_the_requested_tab_when_it_is_not_active() {
        let tabs = [document(1), document(2), document(3)];
        let flow = CloseFlow::start_on(CloseScope::Others, &tabs, Some(id(1)), Some(id(2)));
        assert_eq!(flow.current(), Some(id(1)));
        let mut flow = flow;
        assert_eq!(
            flow.step(id(1), TabCondition::Clean),
            CloseStep::Close(id(1))
        );
        assert_eq!(flow.current(), Some(id(3)));
    }

    #[test]
    fn resolving_a_close_of_an_inactive_tab_keeps_focus_on_the_active_tab() {
        let tabs = [document(1), document(2), document(3)];
        let mut flow = CloseFlow::start(CloseScope::Others, &tabs, Some(id(1)));
        assert_eq!(
            flow.step(id(2), TabCondition::NeedsDecision),
            CloseStep::Decide(id(2))
        );
        assert!(matches!(
            flow.resolve(id(2), CloseChoice::Cancel),
            CloseStep::Stopped(_)
        ));
        assert!(flow.stopped().is_some(), "应已停止");
        if let Some(stopped) = flow.stopped() {
            assert_eq!(stopped.tab(), id(2));
            assert_eq!(stopped.focus(), Some(id(1)));
        }
    }

    #[test]
    fn closing_the_last_tab_moves_focus_to_the_previous_tab() {
        let tabs = [document(1), document(2)];
        let mut flow = CloseFlow::start(CloseScope::Current, &tabs, Some(id(2)));
        assert_eq!(
            flow.step(id(2), TabCondition::Clean),
            CloseStep::Close(id(2))
        );
        assert_eq!(
            flow.finished().and_then(|finished| finished.focus()),
            Some(id(1))
        );
    }

    #[test]
    fn save_then_image_skip_then_cancel_leaves_later_tabs_unhandled() {
        let tabs = [document(1), image(2), document(3), document(4)];
        let mut flow = CloseFlow::start(CloseScope::All, &tabs, Some(id(1)));

        assert_eq!(
            flow.step(id(1), TabCondition::NeedsDecision),
            CloseStep::Decide(id(1))
        );
        assert_eq!(
            flow.resolve(id(1), CloseChoice::Save),
            CloseStep::Save(id(1))
        );
        assert_eq!(
            flow.saved(id(1), SaveOutcome::Saved),
            CloseStep::Close(id(1))
        );

        assert_eq!(flow.current(), Some(id(2)));
        assert_eq!(
            flow.step(id(2), TabCondition::Clean),
            CloseStep::Close(id(2))
        );

        assert_eq!(flow.current(), Some(id(3)));
        assert_eq!(
            flow.step(id(3), TabCondition::NeedsDecision),
            CloseStep::Decide(id(3))
        );
        assert!(matches!(
            flow.resolve(id(3), CloseChoice::Cancel),
            CloseStep::Stopped(_)
        ));

        assert!(flow.stopped().is_some(), "应已停止");
        if let Some(stopped) = flow.stopped() {
            assert_eq!(stopped.reason(), StopReason::Cancelled);
            assert_eq!(stopped.tab(), id(3));
            assert_eq!(stopped.closed(), [id(1), id(2)]);
            assert_eq!(stopped.pending(), [id(3), id(4)]);
            assert_eq!(stopped.focus(), Some(id(3)));
        }
        assert!(!flow.closed().contains(&id(4)));
    }

    #[test]
    fn discard_closes_only_the_answered_document_and_continues() {
        let tabs = [document(1), document(2), document(3)];
        let mut flow = CloseFlow::start(CloseScope::All, &tabs, Some(id(1)));
        assert_eq!(
            flow.step(id(1), TabCondition::NeedsDecision),
            CloseStep::Decide(id(1))
        );
        assert_eq!(
            flow.resolve(id(1), CloseChoice::Discard),
            CloseStep::Close(id(1))
        );
        assert_eq!(flow.current(), Some(id(2)));
        assert_eq!(
            flow.step(id(2), TabCondition::Clean),
            CloseStep::Close(id(2))
        );
        assert_eq!(
            flow.step(id(3), TabCondition::Clean),
            CloseStep::Close(id(3))
        );
        assert!(flow.finished().is_some(), "应已结束");
        if let Some(finished) = flow.finished() {
            assert_eq!(finished.closed(), [id(1), id(2), id(3)]);
            assert!(finished.all_tabs_closed());
            assert_eq!(finished.focus(), None);
        }
    }

    #[test]
    fn unsettled_condition_waits_without_closing_or_advancing() {
        let tabs = [document(1), document(2)];
        let mut flow = CloseFlow::start(CloseScope::Window, &tabs, Some(id(1)));
        assert_eq!(
            flow.step(id(1), TabCondition::Unsettled),
            CloseStep::Wait(id(1))
        );
        assert_eq!(flow.current(), Some(id(1)));
        assert!(flow.closed().is_empty());
        assert_eq!(
            flow.step(id(1), TabCondition::Clean),
            CloseStep::Close(id(1))
        );
    }

    #[test]
    fn late_callbacks_advance_at_most_once_per_target() {
        let tabs = [document(1), document(2)];
        let mut flow = CloseFlow::start(CloseScope::All, &tabs, Some(id(1)));

        assert_eq!(
            flow.step(id(1), TabCondition::NeedsDecision),
            CloseStep::Decide(id(1))
        );
        assert_eq!(
            flow.resolve(id(1), CloseChoice::Save),
            CloseStep::Save(id(1))
        );
        assert_eq!(
            flow.resolve(id(1), CloseChoice::Discard),
            CloseStep::Ignored
        );
        assert_eq!(flow.step(id(1), TabCondition::Clean), CloseStep::Ignored);
        assert_eq!(
            flow.saved(id(1), SaveOutcome::Saved),
            CloseStep::Close(id(1))
        );

        assert_eq!(flow.step(id(1), TabCondition::Clean), CloseStep::Ignored);
        assert_eq!(flow.resolve(id(1), CloseChoice::Cancel), CloseStep::Ignored);
        assert_eq!(flow.saved(id(1), SaveOutcome::Saved), CloseStep::Ignored);
        assert_eq!(flow.closed(), [id(1)]);
        assert_eq!(flow.current(), Some(id(2)));
    }

    #[test]
    fn save_failures_stop_the_sequence_with_a_reason() {
        for (outcome, reason) in [
            (SaveOutcome::Failed, StopReason::SaveFailed),
            (SaveOutcome::Conflict, StopReason::SaveConflict),
            (SaveOutcome::PermissionDenied, StopReason::PermissionDenied),
        ] {
            let tabs = [document(1), document(2)];
            let mut flow = CloseFlow::start(CloseScope::All, &tabs, Some(id(1)));
            assert_eq!(
                flow.step(id(1), TabCondition::NeedsDecision),
                CloseStep::Decide(id(1))
            );
            assert_eq!(
                flow.resolve(id(1), CloseChoice::Save),
                CloseStep::Save(id(1))
            );
            assert!(matches!(flow.saved(id(1), outcome), CloseStep::Stopped(_)));
            assert!(flow.stopped().is_some(), "应已停止");
            if let Some(stopped) = flow.stopped() {
                assert_eq!(stopped.reason(), reason);
                assert!(stopped.closed().is_empty());
                assert_eq!(stopped.pending(), [id(1), id(2)]);
                assert_eq!(stopped.focus(), Some(id(1)));
            }
        }
    }

    #[test]
    fn others_scope_keeps_the_active_tab_and_its_focus() {
        let tabs = [document(1), document(2), document(3)];
        let mut flow = CloseFlow::start(CloseScope::Others, &tabs, Some(id(2)));
        assert_eq!(flow.current(), Some(id(1)));
        assert_eq!(
            flow.step(id(1), TabCondition::Clean),
            CloseStep::Close(id(1))
        );
        assert_eq!(flow.current(), Some(id(3)));
        assert_eq!(
            flow.step(id(3), TabCondition::NeedsDecision),
            CloseStep::Decide(id(3))
        );
        assert_eq!(
            flow.resolve(id(3), CloseChoice::Discard),
            CloseStep::Close(id(3))
        );
        assert!(flow.finished().is_some(), "应已结束");
        if let Some(finished) = flow.finished() {
            assert_eq!(finished.closed(), [id(1), id(3)]);
            assert_eq!(finished.focus(), Some(id(2)));
            assert!(!finished.all_tabs_closed());
        }
    }

    #[test]
    fn closed_documents_retire_once_and_late_recovery_callbacks_do_not_revive() {
        let tabs = [document(1), image(2)];
        let mut flow = CloseFlow::start(CloseScope::Window, &tabs, Some(id(1)));
        assert_eq!(
            flow.step(id(1), TabCondition::Clean),
            CloseStep::Close(id(1))
        );
        assert_eq!(flow.step(id(1), TabCondition::Clean), CloseStep::Ignored);
        assert_eq!(flow.saved(id(1), SaveOutcome::Saved), CloseStep::Ignored);
        assert_eq!(
            flow.resolve(id(1), CloseChoice::Discard),
            CloseStep::Ignored
        );
        assert_eq!(
            flow.closed()
                .iter()
                .filter(|closed| **closed == id(1))
                .count(),
            1
        );

        assert_eq!(
            flow.step(id(2), TabCondition::Clean),
            CloseStep::Close(id(2))
        );
        assert!(flow.finished().is_some(), "应已结束");
        if let Some(finished) = flow.finished() {
            assert_eq!(finished.closed(), [id(1), id(2)]);
            assert!(finished.all_tabs_closed());
        }
    }

    #[test]
    fn selector_cancellation_stops_without_closing() {
        let tabs = [document(1), document(2)];
        let mut flow = CloseFlow::start(CloseScope::All, &tabs, Some(id(1)));
        assert_eq!(
            flow.step(id(1), TabCondition::NeedsDecision),
            CloseStep::Decide(id(1))
        );
        assert_eq!(
            flow.resolve(id(1), CloseChoice::Save),
            CloseStep::Save(id(1))
        );
        assert!(matches!(
            flow.saved(id(1), SaveOutcome::SelectorCancelled),
            CloseStep::Stopped(_)
        ));
        assert!(flow.stopped().is_some(), "应已停止");
        if let Some(stopped) = flow.stopped() {
            assert_eq!(stopped.reason(), StopReason::SelectorCancelled);
            assert_eq!(stopped.tab(), id(1));
            assert!(stopped.closed().is_empty());
        }
    }

    #[test]
    fn composition_wait_can_be_cancelled() {
        let tabs = [document(1), document(2)];
        let mut flow = CloseFlow::start(CloseScope::All, &tabs, Some(id(1)));
        assert_eq!(
            flow.step(id(1), TabCondition::Composing),
            CloseStep::Wait(id(1))
        );
        assert_eq!(flow.current(), Some(id(1)));
        assert!(matches!(
            flow.resolve(id(1), CloseChoice::Cancel),
            CloseStep::Stopped(_)
        ));
        assert!(flow.stopped().is_some(), "应已停止");
        if let Some(stopped) = flow.stopped() {
            assert_eq!(stopped.reason(), StopReason::Cancelled);
            assert!(stopped.closed().is_empty());
            assert_eq!(stopped.pending(), [id(1), id(2)]);
        }
    }

    #[test]
    fn composition_wait_continues_after_the_platform_settles() {
        let tabs = [document(1), document(2)];
        let mut flow = CloseFlow::start(CloseScope::All, &tabs, Some(id(1)));
        assert_eq!(
            flow.step(id(1), TabCondition::Composing),
            CloseStep::Wait(id(1))
        );
        assert_eq!(
            flow.resolve(id(1), CloseChoice::Save),
            CloseStep::Wait(id(1))
        );
        assert_eq!(
            flow.step(id(1), TabCondition::Clean),
            CloseStep::Close(id(1))
        );
    }

    #[test]
    fn edits_during_save_reopen_the_decision_and_close_only_once() {
        let tabs = [document(1), document(2)];
        let mut flow = CloseFlow::start(CloseScope::All, &tabs, Some(id(1)));
        assert_eq!(
            flow.step(id(1), TabCondition::NeedsDecision),
            CloseStep::Decide(id(1))
        );
        assert_eq!(
            flow.resolve(id(1), CloseChoice::Save),
            CloseStep::Save(id(1))
        );
        flow.edited(id(1));
        assert_eq!(
            flow.saved(id(1), SaveOutcome::Saved),
            CloseStep::Decide(id(1))
        );
        assert!(flow.closed().is_empty());

        assert_eq!(
            flow.resolve(id(1), CloseChoice::Save),
            CloseStep::Save(id(1))
        );
        assert_eq!(
            flow.saved(id(1), SaveOutcome::Saved),
            CloseStep::Close(id(1))
        );
        assert_eq!(flow.closed(), [id(1)]);
    }

    #[test]
    fn closing_an_empty_current_scope_finishes_without_actions() {
        let tabs = [document(1)];
        let flow = CloseFlow::start(CloseScope::Current, &tabs, None);
        assert!(flow.finished().is_some());
        assert!(flow.closed().is_empty());
        assert_eq!(
            flow.finished().and_then(|finished| finished.focus()),
            Some(id(1))
        );
    }
}
