//! 窗口内标签顺序、活动项与内容身份；不依赖 GPUI。
//!
//! 标签只保存稳定 ID 与内容身份：Markdown 标签引用会话槽的
//! [`SessionOwner`]，图片标签保存已解析路径。阅读锚点、图片视口与侧栏宽度
//! 仍由窗口宿主按标签 ID 保存；本层只保证标签顺序、活动项和关闭后的焦点。

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::document::{SessionOwner, TabId, WindowId};

/// 标签内容类别；关闭流程按类别决定是否询问保存。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TabKind {
    /// 持有文档会话的 Markdown 标签。
    Document,
    /// 只读图片标签。
    Image,
}

/// 标签内容身份。
#[derive(Clone, Debug, Eq, PartialEq)]
enum TabContent {
    /// Markdown 标签引用会话槽；正文与历史仍由会话持有。
    Markdown(SessionOwner),
    /// 图片标签保存已解析路径；视口由宿主按标签 ID 保存。
    Image(PathBuf),
}

/// 窗口内的一个标签。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TabEntry {
    id: TabId,
    content: TabContent,
}

impl TabEntry {
    /// 稳定标签 ID。
    pub(crate) const fn id(&self) -> TabId {
        self.id
    }

    /// 内容类别。
    pub(crate) const fn kind(&self) -> TabKind {
        match self.content {
            TabContent::Markdown(_) => TabKind::Document,
            TabContent::Image(_) => TabKind::Image,
        }
    }

    /// Markdown 标签的会话身份；图片标签为 `None`。
    pub(crate) const fn owner(&self) -> Option<SessionOwner> {
        match self.content {
            TabContent::Markdown(owner) => Some(owner),
            TabContent::Image(_) => None,
        }
    }

    /// 图片标签的已解析路径；Markdown 标签为 `None`。
    pub(crate) fn image_path(&self) -> Option<&Path> {
        match &self.content {
            TabContent::Image(path) => Some(path),
            TabContent::Markdown(_) => None,
        }
    }
}

/// 标签 ID 分配失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TabOpenError {
    /// 标签编号耗尽；调用方不能再新建标签。
    Exhausted,
}

impl fmt::Display for TabOpenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exhausted => formatter.write_str("标签编号已耗尽"),
        }
    }
}

impl Error for TabOpenError {}

/// 关闭一个标签后的焦点结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TabCloseOutcome {
    id: TabId,
    was_active: bool,
    active: Option<TabId>,
}

impl TabCloseOutcome {
    /// 被关闭的标签。
    pub(crate) const fn id(self) -> TabId {
        self.id
    }

    /// 关闭前是否为活动标签。
    pub(crate) const fn was_active(self) -> bool {
        self.was_active
    }

    /// 关闭后的活动标签；窗口已无标签时为 `None`。
    pub(crate) const fn active(self) -> Option<TabId> {
        self.active
    }
}

/// 一个窗口的标签顺序与活动项。
///
/// 标签 ID 只增不复用，避免关闭后重开把旧异步结果投到新标签。活动标签始终
/// 是现存标签之一；关闭活动标签时优先右邻居，没有右邻居则取新的末项。
#[derive(Debug)]
pub(crate) struct WindowTabs {
    window: WindowId,
    tabs: Vec<TabEntry>,
    active: Option<TabId>,
    next: u64,
}

impl WindowTabs {
    /// 创建空窗口；没有活动标签。
    pub(crate) const fn new(window: WindowId) -> Self {
        Self {
            window,
            tabs: Vec::new(),
            active: None,
            next: 0,
        }
    }

    /// 创建恰好含一个空 Markdown 标签的窗口。
    ///
    /// 只用于窗口首标签：编号从 1 开始，后续标签仍由 `open_markdown` 单调分配。
    pub(crate) fn with_first_markdown(window: WindowId) -> (Self, TabId, SessionOwner) {
        let id = TabId::from_value(1);
        let owner = SessionOwner::new(window, id);
        let mut tabs = Self::new(window);
        tabs.tabs.push(TabEntry {
            id,
            content: TabContent::Markdown(owner),
        });
        tabs.active = Some(id);
        tabs.next = 1;
        (tabs, id, owner)
    }

    /// 所属窗口。
    pub(crate) const fn window(&self) -> WindowId {
        self.window
    }

    /// 标签数量。
    pub(crate) fn len(&self) -> usize {
        self.tabs.len()
    }

    /// 是否没有标签。
    pub(crate) fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// 活动标签；空窗口为 `None`。
    pub(crate) const fn active(&self) -> Option<TabId> {
        self.active
    }

    /// 按界面顺序遍历标签。
    pub(crate) fn entries(&self) -> impl Iterator<Item = &TabEntry> + '_ {
        self.tabs.iter()
    }

    /// 按稳定 ID 查找标签。
    pub(crate) fn entry(&self, id: TabId) -> Option<&TabEntry> {
        self.tabs.iter().find(|entry| entry.id == id)
    }

    /// 新建 Markdown 标签并激活；返回标签与会话身份。
    pub(crate) fn open_markdown(&mut self) -> Result<(TabId, SessionOwner), TabOpenError> {
        let id = self.allocate()?;
        let owner = SessionOwner::new(self.window, id);
        self.tabs.push(TabEntry {
            id,
            content: TabContent::Markdown(owner),
        });
        self.active = Some(id);
        Ok((id, owner))
    }

    /// 打开图片标签；同一路径已打开时只激活原标签，不新建。
    ///
    /// 路径必须是调用方解析后的规范路径，本层不做文件系统访问。
    pub(crate) fn open_image(&mut self, path: PathBuf) -> Result<TabId, TabOpenError> {
        if let Some(existing) = self
            .tabs
            .iter()
            .find(|entry| matches!(&entry.content, TabContent::Image(current) if current == &path))
        {
            self.active = Some(existing.id);
            return Ok(existing.id);
        }
        let id = self.allocate()?;
        self.tabs.push(TabEntry {
            id,
            content: TabContent::Image(path),
        });
        self.active = Some(id);
        Ok(id)
    }

    /// 已确认移动后的图片路径；标签编号与顺序保持原样。
    #[cfg(target_os = "macos")]
    pub(crate) fn rebind_image_path(&mut self, id: TabId, path: PathBuf) {
        if let Some(entry) = self.tabs.iter_mut().find(|entry| entry.id == id)
            && let TabContent::Image(current) = &mut entry.content
        {
            *current = path;
        }
    }

    /// 激活现存标签；未知 ID 返回 `false` 且不改动活动项。
    pub(crate) fn activate(&mut self, id: TabId) -> bool {
        if self.entry(id).is_none() {
            return false;
        }
        self.active = Some(id);
        true
    }

    /// 按会话身份定位本窗口的 Markdown 标签；其它窗口或未知身份为 `None`。
    pub(crate) fn tab_of_owner(&self, owner: SessionOwner) -> Option<TabId> {
        if owner.window() != self.window {
            return None;
        }
        self.tabs
            .iter()
            .find(|entry| entry.owner() == Some(owner))
            .map(|entry| entry.id)
    }

    /// 关闭标签并返回焦点结果；未知 ID 返回 `None` 且不改动状态。
    pub(crate) fn close(&mut self, id: TabId) -> Option<TabCloseOutcome> {
        let index = self.tabs.iter().position(|entry| entry.id == id)?;
        let was_active = self.active == Some(id);
        self.tabs.remove(index);
        if was_active {
            self.active = self
                .tabs
                .get(index)
                .or_else(|| self.tabs.last())
                .map(|entry| entry.id);
        }
        Some(TabCloseOutcome {
            id,
            was_active,
            active: self.active,
        })
    }

    fn allocate(&mut self) -> Result<TabId, TabOpenError> {
        let value = self.next.checked_add(1).ok_or(TabOpenError::Exhausted)?;
        self.next = value;
        Ok(TabId::from_value(value))
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::{Path, PathBuf};

    use crate::document::{SessionOwner, TabId, WindowId};

    use super::{TabKind, WindowTabs};

    fn window(value: u64) -> WindowId {
        WindowId::from_value(value)
    }

    fn ids(tabs: &WindowTabs) -> Vec<TabId> {
        tabs.entries().map(|entry| entry.id()).collect()
    }

    #[test]
    fn empty_window_has_no_tabs_and_no_active_tab() {
        let tabs = WindowTabs::new(window(1));
        assert_eq!(tabs.window(), window(1));
        assert!(tabs.is_empty());
        assert_eq!(tabs.len(), 0);
        assert_eq!(tabs.active(), None);
        assert!(tabs.entries().next().is_none());
    }

    #[test]
    fn open_markdown_allocates_distinct_ids_and_activates_the_new_tab() -> Result<(), Box<dyn Error>>
    {
        let mut tabs = WindowTabs::new(window(7));
        let (first, first_owner) = tabs.open_markdown()?;
        let (second, second_owner) = tabs.open_markdown()?;
        assert_ne!(first, second);
        assert_eq!(first_owner, SessionOwner::new(window(7), first));
        assert_eq!(second_owner, SessionOwner::new(window(7), second));
        assert_eq!(tabs.active(), Some(second));
        assert_eq!(ids(&tabs), vec![first, second]);
        assert_eq!(
            tabs.entry(first).map(|entry| entry.kind()),
            Some(TabKind::Document)
        );
        assert_eq!(
            tabs.entry(first).and_then(|entry| entry.owner()),
            Some(first_owner)
        );
        assert_eq!(
            tabs.entry(second).and_then(|entry| entry.owner()),
            Some(second_owner)
        );
        assert_eq!(tabs.tab_of_owner(first_owner), Some(first));
        assert_eq!(tabs.tab_of_owner(second_owner), Some(second));
        Ok(())
    }

    #[test]
    fn open_image_reuses_the_tab_for_the_same_path() -> Result<(), Box<dyn Error>> {
        let mut tabs = WindowTabs::new(window(3));
        let first = tabs.open_image(PathBuf::from("/tmp/first.png"))?;
        let second = tabs.open_image(PathBuf::from("/tmp/second.png"))?;
        let again = tabs.open_image(PathBuf::from("/tmp/first.png"))?;
        assert_ne!(first, second);
        assert_eq!(again, first);
        assert_eq!(tabs.active(), Some(first));
        assert_eq!(ids(&tabs), vec![first, second]);
        assert_eq!(
            tabs.entry(first).map(|entry| entry.kind()),
            Some(TabKind::Image)
        );
        assert_eq!(
            tabs.entry(first).and_then(|entry| entry.image_path()),
            Some(Path::new("/tmp/first.png"))
        );
        assert_eq!(tabs.entry(first).and_then(|entry| entry.owner()), None);
        Ok(())
    }

    #[test]
    fn activate_switches_only_the_active_tab() -> Result<(), Box<dyn Error>> {
        let mut tabs = WindowTabs::new(window(1));
        let (first, _) = tabs.open_markdown()?;
        let (second, _) = tabs.open_markdown()?;
        let (third, _) = tabs.open_markdown()?;
        assert!(tabs.activate(first));
        assert_eq!(tabs.active(), Some(first));
        assert_eq!(ids(&tabs), vec![first, second, third]);
        assert!(!tabs.activate(TabId::from_value(99)));
        assert_eq!(tabs.active(), Some(first));
        assert_eq!(ids(&tabs), vec![first, second, third]);
        Ok(())
    }

    #[test]
    fn closing_the_active_tab_focuses_the_right_neighbor() -> Result<(), Box<dyn Error>> {
        let mut tabs = WindowTabs::new(window(1));
        let (first, _) = tabs.open_markdown()?;
        let (second, _) = tabs.open_markdown()?;
        let (third, _) = tabs.open_markdown()?;
        assert!(tabs.activate(second));
        let outcome = tabs.close(second).ok_or("second tab must close")?;
        assert_eq!(outcome.id(), second);
        assert!(outcome.was_active());
        assert_eq!(outcome.active(), Some(third));
        assert_eq!(tabs.active(), Some(third));
        assert_eq!(ids(&tabs), vec![first, third]);
        Ok(())
    }

    #[test]
    fn closing_the_last_active_tab_focuses_the_left_neighbor() -> Result<(), Box<dyn Error>> {
        let mut tabs = WindowTabs::new(window(1));
        let (first, _) = tabs.open_markdown()?;
        let (second, _) = tabs.open_markdown()?;
        let outcome = tabs.close(second).ok_or("second tab must close")?;
        assert!(outcome.was_active());
        assert_eq!(outcome.active(), Some(first));
        assert_eq!(tabs.active(), Some(first));
        Ok(())
    }

    #[test]
    fn closing_a_non_active_tab_keeps_the_active_tab() -> Result<(), Box<dyn Error>> {
        let mut tabs = WindowTabs::new(window(1));
        let (first, _) = tabs.open_markdown()?;
        let (second, _) = tabs.open_markdown()?;
        let (third, _) = tabs.open_markdown()?;
        let outcome = tabs.close(first).ok_or("first tab must close")?;
        assert!(!outcome.was_active());
        assert_eq!(outcome.active(), Some(third));
        assert_eq!(tabs.active(), Some(third));
        assert_eq!(ids(&tabs), vec![second, third]);
        Ok(())
    }

    #[test]
    fn closing_the_only_tab_leaves_an_empty_window_that_can_open_again()
    -> Result<(), Box<dyn Error>> {
        let mut tabs = WindowTabs::new(window(1));
        let (first, _) = tabs.open_markdown()?;
        let outcome = tabs.close(first).ok_or("only tab must close")?;
        assert!(outcome.was_active());
        assert_eq!(outcome.active(), None);
        assert!(tabs.is_empty());
        assert_eq!(tabs.active(), None);
        let (reopened, _) = tabs.open_markdown()?;
        assert_ne!(reopened, first);
        assert_eq!(tabs.active(), Some(reopened));
        assert_eq!(tabs.len(), 1);
        Ok(())
    }

    #[test]
    fn tab_of_owner_ignores_owners_from_other_windows() -> Result<(), Box<dyn Error>> {
        let mut tabs = WindowTabs::new(window(1));
        let (first, first_owner) = tabs.open_markdown()?;
        assert_eq!(tabs.tab_of_owner(first_owner), Some(first));
        assert_eq!(tabs.tab_of_owner(SessionOwner::new(window(2), first)), None);
        assert_eq!(
            tabs.tab_of_owner(SessionOwner::new(window(1), TabId::from_value(99))),
            None
        );
        Ok(())
    }

    #[test]
    fn closing_an_unknown_tab_changes_nothing() -> Result<(), Box<dyn Error>> {
        let mut tabs = WindowTabs::new(window(1));
        let (first, _) = tabs.open_markdown()?;
        assert!(tabs.close(TabId::from_value(99)).is_none());
        assert_eq!(tabs.active(), Some(first));
        assert_eq!(ids(&tabs), vec![first]);
        Ok(())
    }
}
