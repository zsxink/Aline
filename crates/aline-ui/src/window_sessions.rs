//! 窗口标签与会话的绑定；不依赖 GPUI。
//!
//! [`WindowTabs`] 只记录标签顺序与内容身份，[`MarkdownSessions`] 只按身份寻址
//! 会话。本层把两者固定在一起：每个打开的 Markdown 标签恰有一个会话，关闭标签
//! 时一并移除该会话。图片标签不持有会话。

use std::error::Error;
use std::fmt;
use std::path::PathBuf;

use crate::document::{
    MarkdownSessions, ReadonlyOpenLimits, ReadonlySession, SessionInsertError, SessionOwner, TabId,
    WindowId,
};
use crate::window_tabs::{TabCloseOutcome, TabOpenError, WindowTabs};

/// 建立标签或会话失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WindowOpenError {
    /// 标签编号分配失败；窗口状态不变。
    Tabs(TabOpenError),
    /// 新标签身份已有会话；刚建立的标签已回滚。
    Session(SessionInsertError),
}

impl From<TabOpenError> for WindowOpenError {
    fn from(error: TabOpenError) -> Self {
        Self::Tabs(error)
    }
}

impl fmt::Display for WindowOpenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tabs(error) => error.fmt(formatter),
            Self::Session(SessionInsertError::OwnerInUse) => {
                formatter.write_str("标签身份已有会话")
            }
        }
    }
}

impl Error for WindowOpenError {}

/// 关闭标签的结果：焦点结算与交还给宿主的会话。
pub(crate) struct ClosedTab {
    outcome: TabCloseOutcome,
    session: Option<ReadonlySession>,
}

impl ClosedTab {
    /// 标签顺序与焦点结果。
    pub(crate) const fn outcome(&self) -> TabCloseOutcome {
        self.outcome
    }

    /// Markdown 标签的会话；图片标签为 `None`。
    ///
    /// 调用方在关闭流程完成后取走会话，再退役恢复谱系与临时资源。
    pub(crate) fn session(&self) -> Option<&ReadonlySession> {
        self.session.as_ref()
    }
}

/// 一个窗口的标签与会话绑定；Markdown 标签与会话一一对应。
///
/// 标签顺序、活动项和内容身份由 [`WindowTabs`] 持有；文档会话按
/// [`SessionOwner`] 存入 [`MarkdownSessions`]。打开 Markdown 标签时插入空会话，
/// 关闭标签时同步移除，避免标签已关闭而会话仍响应迟到回执。图片标签没有会话。
pub(crate) struct WindowSessions {
    tabs: WindowTabs,
    sessions: MarkdownSessions,
    limits: ReadonlyOpenLimits,
}

impl WindowSessions {
    /// 建立空窗口；`limits` 用于每个新建标签的空会话。
    pub(crate) const fn new(window: WindowId, limits: ReadonlyOpenLimits) -> Self {
        Self {
            tabs: WindowTabs::new(window),
            sessions: MarkdownSessions::new(),
            limits,
        }
    }

    /// 所属窗口。
    pub(crate) const fn window(&self) -> WindowId {
        self.tabs.window()
    }

    /// 标签顺序与活动项。
    pub(crate) fn tabs(&self) -> &WindowTabs {
        &self.tabs
    }

    /// 本窗口的全部会话。
    pub(crate) fn sessions(&self) -> &MarkdownSessions {
        &self.sessions
    }

    /// 新建 Markdown 标签并插入同一身份的空会话。
    ///
    /// 标签编号分配失败时不改状态；会话插入失败时回滚刚建立的标签。
    pub(crate) fn open_markdown(&mut self) -> Result<(TabId, SessionOwner), WindowOpenError> {
        let (tab, owner) = self.tabs.open_markdown()?;
        if let Err(error) = self
            .sessions
            .insert(owner, ReadonlySession::new(self.limits))
        {
            // 标签编号由本宿主单调分配且关闭时同步移除会话，正常路径不会走到这里；
            // 仍回滚标签以保持“Markdown 标签必有会话”。
            let _ = self.tabs.close(tab);
            return Err(WindowOpenError::Session(error));
        }
        Ok((tab, owner))
    }

    /// 打开图片标签；同一路径已打开时只激活原标签。
    pub(crate) fn open_image(&mut self, path: PathBuf) -> Result<TabId, WindowOpenError> {
        Ok(self.tabs.open_image(path)?)
    }

    /// 激活现存标签；未知 ID 返回 `false` 且不改动活动项。
    pub(crate) fn activate(&mut self, id: TabId) -> bool {
        self.tabs.activate(id)
    }

    /// 按身份借用会话。
    pub(crate) fn session(&self, owner: SessionOwner) -> Option<&ReadonlySession> {
        self.sessions.session(owner)
    }

    /// 按身份可变借用会话。
    pub(crate) fn session_mut(&mut self, owner: SessionOwner) -> Option<&mut ReadonlySession> {
        self.sessions.session_mut(owner)
    }

    /// 活动标签的会话；空窗口或活动图片标签为 `None`。
    pub(crate) fn active_session(&self) -> Option<&ReadonlySession> {
        let owner = self.tabs.entry(self.tabs.active()?)?.owner()?;
        self.sessions.session(owner)
    }

    /// 关闭标签并移除对应会话；未知 ID 返回 `None` 且不改动状态。
    ///
    /// 必须在关闭流程（在途写盘、草稿与冲突）完成后调用；本方法不取消在途
    /// 任务，移除后的迟到回执由会话槽的 `settle_*` 路径丢弃。
    pub(crate) fn close(&mut self, id: TabId) -> Option<ClosedTab> {
        let owner = self.tabs.entry(id).and_then(|entry| entry.owner());
        let outcome = self.tabs.close(id)?;
        let session = owner.and_then(|owner| self.sessions.remove(owner));
        debug_assert_eq!(
            owner.is_some(),
            session.is_some(),
            "已打开的 Markdown 标签必有会话"
        );
        Some(ClosedTab { outcome, session })
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::PathBuf;

    use aline_buffer::{HistoryBudget, LineIndexBudget, TextBudget};
    use aline_markdown::{ParseBudget, ParseConfig};
    use aline_source::StorageBudget;

    use crate::document::{DocLimits, ReadonlyOpenLimits, SessionOwner, TabId, WindowId};

    use super::WindowSessions;

    fn window(value: u64) -> WindowId {
        WindowId::from_value(value)
    }

    fn limits() -> ReadonlyOpenLimits {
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
    }

    #[test]
    fn opening_a_markdown_tab_creates_an_addressable_empty_session() -> Result<(), Box<dyn Error>> {
        let mut host = WindowSessions::new(window(5), limits());
        assert_eq!(host.window(), window(5));
        assert!(host.tabs().is_empty());
        assert!(host.sessions().is_empty());

        let (tab, owner) = host.open_markdown()?;
        assert_eq!(host.tabs().active(), Some(tab));
        assert_eq!(owner, SessionOwner::new(window(5), tab));
        assert!(
            host.session(owner)
                .ok_or("应存在会话")?
                .document()
                .is_none()
        );
        assert!(host.active_session().is_some());
        assert!(host.session_mut(owner).is_some());
        assert_eq!(host.sessions().len(), 1);
        Ok(())
    }

    #[test]
    fn closing_a_markdown_tab_also_removes_its_session() -> Result<(), Box<dyn Error>> {
        let mut host = WindowSessions::new(window(1), limits());
        let (first, first_owner) = host.open_markdown()?;
        let (second, second_owner) = host.open_markdown()?;

        let closed = host.close(first).ok_or("应关闭第一个标签")?;
        assert_eq!(closed.outcome().id(), first);
        assert!(closed.session().is_some());
        assert_eq!(closed.outcome().active(), Some(second));
        assert!(host.session(first_owner).is_none());
        assert!(host.session(second_owner).is_some());
        assert_eq!(host.tabs().len(), 1);
        assert_eq!(host.sessions().len(), 1);
        Ok(())
    }

    #[test]
    fn closing_the_active_tab_focuses_the_right_neighbor_and_keeps_its_session()
    -> Result<(), Box<dyn Error>> {
        let mut host = WindowSessions::new(window(1), limits());
        let (_first, first_owner) = host.open_markdown()?;
        let (second, second_owner) = host.open_markdown()?;
        let (third, third_owner) = host.open_markdown()?;
        assert!(host.activate(second));

        let closed = host.close(second).ok_or("应关闭活动标签")?;
        assert!(closed.outcome().was_active());
        assert_eq!(closed.outcome().active(), Some(third));
        assert!(host.session(second_owner).is_none());
        assert!(host.session(first_owner).is_some());
        assert!(host.session(third_owner).is_some());
        assert_eq!(host.tabs().active(), Some(third));
        assert_eq!(host.sessions().len(), 2);
        Ok(())
    }

    #[test]
    fn reopening_after_the_last_tab_closed_gets_a_fresh_owner_and_no_stale_session()
    -> Result<(), Box<dyn Error>> {
        let mut host = WindowSessions::new(window(1), limits());
        let (first, first_owner) = host.open_markdown()?;
        assert!(host.close(first).is_some());
        assert!(host.active_session().is_none());
        assert!(host.sessions().is_empty());

        let (reopened, reopened_owner) = host.open_markdown()?;
        assert_ne!(reopened, first);
        assert_ne!(reopened_owner, first_owner);
        assert!(host.session(first_owner).is_none());
        assert!(host.session(reopened_owner).is_some());
        assert_eq!(host.sessions().len(), 1);
        Ok(())
    }

    #[test]
    fn image_tabs_never_create_sessions() -> Result<(), Box<dyn Error>> {
        let mut host = WindowSessions::new(window(2), limits());
        let image = host.open_image(PathBuf::from("/tmp/one.png"))?;
        assert_eq!(host.tabs().active(), Some(image));
        assert!(host.sessions().is_empty());
        assert!(host.active_session().is_none());

        let again = host.open_image(PathBuf::from("/tmp/one.png"))?;
        assert_eq!(again, image);
        assert!(host.sessions().is_empty());

        let (markdown, markdown_owner) = host.open_markdown()?;
        assert_eq!(host.sessions().len(), 1);
        let closed = host.close(image).ok_or("应关闭图片标签")?;
        assert!(closed.session().is_none());
        assert!(host.session(markdown_owner).is_some());
        assert_eq!(host.tabs().active(), Some(markdown));
        Ok(())
    }

    #[test]
    fn activating_a_tab_does_not_change_the_session_set() -> Result<(), Box<dyn Error>> {
        let mut host = WindowSessions::new(window(1), limits());
        let (first, first_owner) = host.open_markdown()?;
        let (_second, second_owner) = host.open_markdown()?;

        assert!(host.activate(first));
        assert_eq!(host.tabs().active(), Some(first));
        assert!(host.session(first_owner).is_some());
        assert!(host.session(second_owner).is_some());
        assert!(!host.activate(TabId::from_value(99)));
        assert_eq!(host.tabs().active(), Some(first));
        assert_eq!(host.sessions().len(), 2);
        Ok(())
    }

    #[test]
    fn closing_an_unknown_tab_leaves_tabs_and_sessions_unchanged() -> Result<(), Box<dyn Error>> {
        let mut host = WindowSessions::new(window(1), limits());
        let (tab, owner) = host.open_markdown()?;

        assert!(host.close(TabId::from_value(99)).is_none());
        assert_eq!(host.tabs().active(), Some(tab));
        assert!(host.session(owner).is_some());
        assert!(
            host.session_mut(SessionOwner::new(window(1), TabId::from_value(99)))
                .is_none()
        );
        assert_eq!(host.sessions().len(), 1);
        Ok(())
    }
}
