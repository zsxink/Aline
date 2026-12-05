//! 应用级工作区偏好写入口：跨窗口按实际使用顺序合并根与侧栏字段。
//!
//! 偏好文件由本所有者唯一写入；窗口只报告“打开/关闭工作区”和侧栏变更，
//! 所有者分配顺序号并合并。迟到的旧窗口事件不会复活已关闭的根。

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use gpui::Global;

use crate::workspace::{
    SidebarPreferences, WorkspacePreferenceError, WorkspacePreferenceOwner,
    WorkspacePreferenceStore, WorkspacePreferences, WorkspaceUseOrder,
};

/// 应用宿主持有的工作区偏好所有者。
#[derive(Debug)]
pub(crate) struct WorkspacePreferencesGlobal {
    owner: RefCell<WorkspacePreferenceOwner>,
    store: Option<WorkspacePreferenceStore>,
    next_order: Cell<u64>,
}

impl Global for WorkspacePreferencesGlobal {}

impl WorkspacePreferencesGlobal {
    /// 用启动时读取的偏好与可选磁盘存储建立所有者。
    pub(crate) fn new(
        preferences: WorkspacePreferences,
        store: Option<WorkspacePreferenceStore>,
    ) -> Self {
        Self {
            owner: RefCell::new(WorkspacePreferenceOwner::new(preferences)),
            store,
            next_order: Cell::new(0),
        }
    }

    /// 记录一次根使用事件；`None` 表示关闭工作区。
    pub(crate) fn record_root(&self, root: Option<PathBuf>) -> bool {
        let order = self.next_order.get();
        self.next_order.set(order + 1);
        self.owner
            .borrow_mut()
            .set_root(root, WorkspaceUseOrder::new(order))
    }

    /// 记录一次侧栏变更事件。
    pub(crate) fn record_sidebar(&self, sidebar: SidebarPreferences) -> bool {
        let order = self.next_order.get();
        self.next_order.set(order + 1);
        self.owner
            .borrow_mut()
            .set_sidebar(sidebar, WorkspaceUseOrder::new(order))
    }

    /// 把当前合并结果写入磁盘；未配置存储时视为成功。
    pub(crate) fn save_current(&self) -> Result<(), WorkspacePreferenceError> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        store.save(self.owner.borrow().preferences())
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;

    use crate::workspace::test_support::TempWorkspace;
    use crate::workspace::{
        SidebarPreferences, SidebarView, WorkspacePreferenceStore, WorkspacePreferences,
    };

    use super::WorkspacePreferencesGlobal;

    type TestResult = Result<(), Box<dyn Error>>;

    fn global(store: WorkspacePreferenceStore) -> WorkspacePreferencesGlobal {
        WorkspacePreferencesGlobal::new(WorkspacePreferences::default(), Some(store))
    }

    #[test]
    fn closing_one_window_root_clears_last_root_and_keeps_sidebar() -> TestResult {
        let workspace = TempWorkspace::create("prefs-global-close")?;
        let root = workspace.join("notes");
        fs::create_dir(&root)?;
        let store = WorkspacePreferenceStore::new(workspace.join("workspace-preferences.toml"))?;
        let preferences = global(store.clone());

        assert!(preferences.record_root(Some(root)));
        assert!(preferences.record_sidebar(SidebarPreferences::new(
            false,
            321.5,
            SidebarView::Outline
        )));
        preferences.save_current()?;

        assert!(preferences.record_root(None));
        preferences.save_current()?;

        let disk = store.load()?;
        assert_eq!(disk.last_root(), None);
        assert_eq!(
            disk.sidebar(),
            SidebarPreferences::new(false, 321.5, SidebarView::Outline)
        );
        Ok(())
    }

    #[test]
    fn interleaved_window_root_changes_follow_use_order() -> TestResult {
        let workspace = TempWorkspace::create("prefs-global-interleave")?;
        let first = workspace.join("first");
        let second = workspace.join("second");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        let store = WorkspacePreferenceStore::new(workspace.join("workspace-preferences.toml"))?;
        let preferences = global(store.clone());

        assert!(preferences.record_root(Some(first)));
        assert!(preferences.record_root(Some(second)));
        assert!(preferences.record_sidebar(SidebarPreferences::new(
            true,
            360.0,
            SidebarView::Files
        )));
        let flush_delayed_sidebar = || preferences.save_current();
        assert!(preferences.record_root(None));
        preferences.save_current()?;
        // 拖宽回调触发在关闭工作区之后，仍只写当前合并结果。
        flush_delayed_sidebar()?;

        let disk = store.load()?;
        assert_eq!(disk.last_root(), None);
        assert_eq!(disk.sidebar().width(), 360.0);
        Ok(())
    }

    #[test]
    fn sidebar_only_change_does_not_touch_the_root() -> TestResult {
        let workspace = TempWorkspace::create("prefs-global-sidebar")?;
        let root = workspace.join("notes");
        fs::create_dir(&root)?;
        let store = WorkspacePreferenceStore::new(workspace.join("workspace-preferences.toml"))?;
        let preferences = global(store.clone());

        assert!(preferences.record_root(Some(root.clone())));
        assert!(preferences.record_sidebar(SidebarPreferences::new(
            true,
            400.0,
            SidebarView::Files
        )));
        preferences.save_current()?;

        let disk = store.load()?;
        assert_eq!(disk.last_root(), Some(root.as_path()));
        assert_eq!(disk.sidebar().width(), 400.0);
        Ok(())
    }
}
