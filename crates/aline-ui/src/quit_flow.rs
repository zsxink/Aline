//! 跨窗口退出序列：按窗口顺序复用单窗关闭流程，汇总已关闭标签。
//!
//! 每个窗口内部仍由 [`crate::CloseFlow`] 按标签顺序一次推进一个目标；
//! 一个窗口处理完毕才开始下一个窗口，已结算窗口的迟到回执一律丢弃。

use crate::close_flow::{
    CloseChoice, CloseFlow, CloseScope, CloseStep, CloseStopped, CloseTab, SaveOutcome, StopReason,
    TabCondition,
};
use crate::document::{TabId, WindowId};

/// 参与退出序列的一个窗口。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuitWindow {
    id: WindowId,
    tabs: Vec<CloseTab>,
    active: Option<TabId>,
}

impl QuitWindow {
    /// 用窗口身份、窗口标签顺序与活动标签构造目标窗口。
    pub fn new(id: WindowId, tabs: Vec<CloseTab>, active: Option<TabId>) -> Self {
        Self { id, tabs, active }
    }

    /// 窗口身份。
    pub const fn id(&self) -> WindowId {
        self.id
    }

    /// 窗口内标签，按界面顺序排列。
    pub fn tabs(&self) -> &[CloseTab] {
        &self.tabs
    }

    /// 窗口的活动标签。
    pub const fn active(&self) -> Option<TabId> {
        self.active
    }
}

/// 退出序列中已关闭的一个标签。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClosedTab {
    window: WindowId,
    tab: TabId,
}

impl ClosedTab {
    /// 标签所属窗口。
    pub const fn window(self) -> WindowId {
        self.window
    }

    /// 已关闭的标签。
    pub const fn tab(self) -> TabId {
        self.tab
    }
}

/// 退出序列正常结束后的结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuitFinished {
    closed: Vec<ClosedTab>,
    all_tabs_closed: bool,
}

impl QuitFinished {
    /// 已关闭的标签，按窗口顺序与标签顺序排列。
    pub fn closed(&self) -> &[ClosedTab] {
        &self.closed
    }

    /// 是否全部窗口内的标签都已关闭。
    pub const fn all_tabs_closed(&self) -> bool {
        self.all_tabs_closed
    }
}

/// 退出序列停止后的结果；当前窗口停止标签及其后窗口均未处理。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuitStopped {
    window: WindowId,
    stopped: CloseStopped,
    closed: Vec<ClosedTab>,
}

impl QuitStopped {
    /// 发生停止的窗口。
    pub const fn window(&self) -> WindowId {
        self.window
    }

    /// 导致停止的标签。
    pub const fn tab(&self) -> TabId {
        self.stopped.tab()
    }

    /// 停止原因。
    pub const fn reason(&self) -> StopReason {
        self.stopped.reason()
    }

    /// 停止前已关闭的标签，跨窗口汇总。
    pub fn closed(&self) -> &[ClosedTab] {
        &self.closed
    }

    /// 停止窗口内尚未处理的标签（含停止标签自身）。
    pub fn pending(&self) -> &[TabId] {
        self.stopped.pending()
    }

    /// 停止后应聚焦的标签。
    pub const fn focus(&self) -> Option<TabId> {
        self.stopped.focus()
    }
}

/// 按窗口顺序执行退出关闭的状态机。
///
/// 同一时刻只有当前窗口在推进；已结束窗口的迟到回调返回
/// [`CloseStep::Ignored`]，不会重复关闭或汇总。
#[derive(Debug)]
pub struct QuitFlow {
    windows: Vec<QuitWindow>,
    flows: Vec<CloseFlow>,
    index: usize,
    closed: Vec<ClosedTab>,
    stopped: Option<QuitStopped>,
    finished: Option<QuitFinished>,
}

impl QuitFlow {
    /// 按给定窗口顺序建立退出序列；空窗口直接跳过。
    pub fn start(windows: &[QuitWindow]) -> Self {
        let flows = windows
            .iter()
            .map(|window| CloseFlow::start(CloseScope::Quit, &window.tabs, window.active))
            .collect();
        let mut flow = Self {
            windows: windows.to_vec(),
            flows,
            index: 0,
            closed: Vec::new(),
            stopped: None,
            finished: None,
        };
        flow.advance();
        flow
    }

    /// 当前正在处理的窗口。
    pub fn current_window(&self) -> Option<WindowId> {
        if self.is_terminal() {
            return None;
        }
        self.windows.get(self.index).map(QuitWindow::id)
    }

    /// 已关闭的标签，按窗口顺序与标签顺序排列。
    pub fn closed(&self) -> &[ClosedTab] {
        &self.closed
    }

    /// 正常结束后的结果。
    pub const fn finished(&self) -> Option<&QuitFinished> {
        self.finished.as_ref()
    }

    /// 停止后的结果。
    pub const fn stopped(&self) -> Option<&QuitStopped> {
        self.stopped.as_ref()
    }

    /// 序列是否已经结束（完成或停止）。
    pub const fn is_terminal(&self) -> bool {
        self.finished.is_some() || self.stopped.is_some()
    }

    /// 为当前窗口的当前标签提交重新读取的状态。
    pub fn step(&mut self, window: WindowId, id: TabId, condition: TabCondition) -> CloseStep {
        if self.is_terminal() || self.current_window() != Some(window) {
            return CloseStep::Ignored;
        }
        let result = match self.flows.get_mut(self.index) {
            Some(flow) => flow.step(id, condition),
            None => CloseStep::Ignored,
        };
        self.settle(result)
    }

    /// 提交当前窗口中用户在关闭询问里的选择。
    pub fn resolve(&mut self, window: WindowId, id: TabId, choice: CloseChoice) -> CloseStep {
        if self.is_terminal() || self.current_window() != Some(window) {
            return CloseStep::Ignored;
        }
        let result = match self.flows.get_mut(self.index) {
            Some(flow) => flow.resolve(id, choice),
            None => CloseStep::Ignored,
        };
        self.settle(result)
    }

    /// 提交当前窗口中真实保存的结算结果。
    pub fn saved(&mut self, window: WindowId, id: TabId, outcome: SaveOutcome) -> CloseStep {
        if self.is_terminal() || self.current_window() != Some(window) {
            return CloseStep::Ignored;
        }
        let result = match self.flows.get_mut(self.index) {
            Some(flow) => flow.saved(id, outcome),
            None => CloseStep::Ignored,
        };
        self.settle(result)
    }

    /// 记录当前窗口保存进行期间的新编辑。
    pub fn edited(&mut self, window: WindowId, id: TabId) {
        if self.is_terminal() || self.current_window() != Some(window) {
            return;
        }
        if let Some(flow) = self.flows.get_mut(self.index) {
            flow.edited(id);
        }
    }

    fn settle(&mut self, step: CloseStep) -> CloseStep {
        let stopped = self
            .flows
            .get(self.index)
            .and_then(|flow| flow.stopped().cloned());
        if let Some(stopped) = stopped {
            let window = match self.windows.get(self.index) {
                Some(window) => window.id,
                None => return step,
            };
            self.absorb_closed(self.index);
            self.stopped = Some(QuitStopped {
                window,
                stopped,
                closed: self.closed.clone(),
            });
            return step;
        }
        if self
            .flows
            .get(self.index)
            .is_some_and(|flow| flow.finished().is_some())
        {
            self.absorb_closed(self.index);
            self.index += 1;
            self.advance();
        }
        step
    }

    fn advance(&mut self) {
        loop {
            if self.index >= self.flows.len() {
                break;
            }
            if self
                .flows
                .get(self.index)
                .is_some_and(|flow| flow.finished().is_some())
            {
                self.absorb_closed(self.index);
                self.index += 1;
            } else {
                break;
            }
        }
        if self.index >= self.flows.len() {
            let total: usize = self.windows.iter().map(|window| window.tabs.len()).sum();
            self.finished = Some(QuitFinished {
                closed: self.closed.clone(),
                all_tabs_closed: self.closed.len() == total,
            });
        }
    }

    fn absorb_closed(&mut self, index: usize) {
        let Some(window) = self.windows.get(index).map(|window| window.id) else {
            return;
        };
        let Some(flow) = self.flows.get(index) else {
            return;
        };
        for tab in flow.closed() {
            self.closed.push(ClosedTab { window, tab: *tab });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ClosedTab, QuitFlow, QuitWindow};
    use crate::close_flow::{
        CloseChoice, CloseStep, CloseTab, CloseTabKind, SaveOutcome, StopReason, TabCondition,
    };
    use crate::document::{TabId, WindowId};

    fn tab(value: u64) -> TabId {
        TabId::from_value(value)
    }

    fn window(value: u64) -> WindowId {
        WindowId::from_value(value)
    }

    fn document(tab_value: u64) -> CloseTab {
        CloseTab::new(tab(tab_value), CloseTabKind::Document)
    }

    fn window_with(id: u64, tabs: Vec<CloseTab>, active: u64) -> QuitWindow {
        QuitWindow::new(window(id), tabs, Some(tab(active)))
    }

    fn closed(pairs: &[ClosedTab]) -> Vec<(u64, u64)> {
        pairs
            .iter()
            .map(|closed| (closed.window().value(), closed.tab().value()))
            .collect()
    }

    #[test]
    fn quit_processes_windows_in_order_and_aggregates_closed_tabs() {
        let windows = [
            window_with(1, vec![document(1), document(2)], 1),
            window_with(2, vec![document(3)], 3),
        ];
        let mut flow = QuitFlow::start(&windows);
        assert_eq!(flow.current_window(), Some(window(1)));
        assert_eq!(
            flow.step(window(1), tab(1), TabCondition::Clean),
            CloseStep::Close(tab(1))
        );
        assert_eq!(
            flow.step(window(1), tab(2), TabCondition::NeedsDecision),
            CloseStep::Decide(tab(2))
        );
        assert_eq!(
            flow.resolve(window(1), tab(2), CloseChoice::Save),
            CloseStep::Save(tab(2))
        );
        assert_eq!(
            flow.saved(window(1), tab(2), SaveOutcome::Saved),
            CloseStep::Close(tab(2))
        );
        assert_eq!(flow.current_window(), Some(window(2)));
        assert_eq!(closed(flow.closed()), [(1, 1), (1, 2)]);
        assert_eq!(
            flow.step(window(2), tab(3), TabCondition::Clean),
            CloseStep::Close(tab(3))
        );
        assert!(flow.finished().is_some(), "应已结束");
        if let Some(finished) = flow.finished() {
            assert_eq!(closed(finished.closed()), [(1, 1), (1, 2), (2, 3)]);
            assert!(finished.all_tabs_closed());
        }
    }

    #[test]
    fn cancel_in_a_later_window_stops_without_touching_later_tabs() {
        let windows = [
            window_with(1, vec![document(1)], 1),
            window_with(2, vec![document(2), document(3)], 2),
        ];
        let mut flow = QuitFlow::start(&windows);
        assert_eq!(
            flow.step(window(1), tab(1), TabCondition::Clean),
            CloseStep::Close(tab(1))
        );
        assert_eq!(flow.current_window(), Some(window(2)));
        assert_eq!(
            flow.step(window(2), tab(2), TabCondition::NeedsDecision),
            CloseStep::Decide(tab(2))
        );
        assert!(matches!(
            flow.resolve(window(2), tab(2), CloseChoice::Cancel),
            CloseStep::Stopped(_)
        ));
        assert!(flow.stopped().is_some(), "应已停止");
        if let Some(stopped) = flow.stopped() {
            assert_eq!(stopped.window(), window(2));
            assert_eq!(stopped.tab(), tab(2));
            assert_eq!(stopped.reason(), StopReason::Cancelled);
            assert_eq!(closed(stopped.closed()), [(1, 1)]);
            assert_eq!(stopped.pending(), [tab(2), tab(3)]);
            assert_eq!(stopped.focus(), Some(tab(2)));
        }
        assert_eq!(
            flow.step(window(2), tab(3), TabCondition::Clean),
            CloseStep::Ignored
        );
        assert_eq!(closed(flow.closed()), [(1, 1)]);
    }

    #[test]
    fn empty_windows_are_skipped() {
        let windows = [
            QuitWindow::new(window(1), Vec::new(), None),
            window_with(2, vec![document(1)], 1),
            QuitWindow::new(window(3), Vec::new(), None),
        ];
        let mut flow = QuitFlow::start(&windows);
        assert_eq!(flow.current_window(), Some(window(2)));
        assert_eq!(
            flow.step(window(2), tab(1), TabCondition::Clean),
            CloseStep::Close(tab(1))
        );
        assert!(flow.finished().is_some());
        if let Some(finished) = flow.finished() {
            assert_eq!(closed(finished.closed()), [(2, 1)]);
            assert!(finished.all_tabs_closed());
        }
    }

    #[test]
    fn late_receipts_from_a_finished_window_are_ignored() {
        let windows = [
            window_with(1, vec![document(1)], 1),
            window_with(2, vec![document(2)], 2),
        ];
        let mut flow = QuitFlow::start(&windows);
        assert_eq!(
            flow.step(window(1), tab(1), TabCondition::Clean),
            CloseStep::Close(tab(1))
        );
        assert_eq!(
            flow.step(window(1), tab(1), TabCondition::Clean),
            CloseStep::Ignored
        );
        assert_eq!(
            flow.resolve(window(1), tab(1), CloseChoice::Cancel),
            CloseStep::Ignored
        );
        assert_eq!(
            flow.saved(window(1), tab(1), SaveOutcome::Saved),
            CloseStep::Ignored
        );
        assert_eq!(closed(flow.closed()), [(1, 1)]);
        assert_eq!(flow.current_window(), Some(window(2)));
    }

    #[test]
    fn edits_during_save_inside_a_window_reopen_the_decision() {
        let windows = [window_with(1, vec![document(1)], 1)];
        let mut flow = QuitFlow::start(&windows);
        assert_eq!(
            flow.step(window(1), tab(1), TabCondition::NeedsDecision),
            CloseStep::Decide(tab(1))
        );
        assert_eq!(
            flow.resolve(window(1), tab(1), CloseChoice::Save),
            CloseStep::Save(tab(1))
        );
        flow.edited(window(1), tab(1));
        assert_eq!(
            flow.saved(window(1), tab(1), SaveOutcome::Saved),
            CloseStep::Decide(tab(1))
        );
        assert!(flow.closed().is_empty());
        assert_eq!(
            flow.resolve(window(1), tab(1), CloseChoice::Save),
            CloseStep::Save(tab(1))
        );
        assert_eq!(
            flow.saved(window(1), tab(1), SaveOutcome::Saved),
            CloseStep::Close(tab(1))
        );
        assert!(flow.finished().is_some());
        assert_eq!(closed(flow.closed()), [(1, 1)]);
    }
}
