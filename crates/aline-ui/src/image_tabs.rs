//! 图片标签的逐标签视口集合：每个标签一个预览槽，互不共享缩放与平移。
//!
//! 标签顺序与活动项由 [`crate::window_tabs::WindowTabs`] 持有；本模块只按
//! 标签 ID 保存预览槽，并在关闭标签时移除对应槽。视口规则仍由
//! [`crate::image_preview::PreviewSlot`] 决定。

use std::path::{Path, PathBuf};

use crate::document::TabId;
use crate::image_preview::{FileVersion, PreviewEnable, PreviewSlot, PreviewViewport};

/// 重新启用后单个标签的结算结果；窗口据此决定是否启动后台加载。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ImageEnable {
    /// 对应的图片标签。
    pub(crate) tab: TabId,
    /// 保留的图片路径。
    pub(crate) path: PathBuf,
    /// 重新启用时读取到的文件版本；加载结果按它复验。
    pub(crate) version: Option<FileVersion>,
    /// 槽的恢复结果。
    pub(crate) outcome: PreviewEnable,
}

/// 按标签 ID 保存的预览槽集合；不读文件、不解码。
#[derive(Default)]
pub(crate) struct ImageTabs {
    slots: Vec<(TabId, PreviewSlot)>,
}

impl ImageTabs {
    /// 空集合。
    pub(crate) const fn new() -> Self {
        Self { slots: Vec::new() }
    }

    /// 标签数量。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    /// 按界面无关的登记顺序遍历标签。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn tabs(&self) -> impl Iterator<Item = TabId> + '_ {
        self.slots.iter().map(|(tab, _)| *tab)
    }

    /// 借用标签的槽；未登记时为 `None`。
    pub(crate) fn slot(&self, tab: TabId) -> Option<&PreviewSlot> {
        self.slots
            .iter()
            .find(|(id, _)| *id == tab)
            .map(|(_, slot)| slot)
    }

    /// 可变借用标签的槽；未登记时为 `None`。
    pub(crate) fn slot_mut(&mut self, tab: TabId) -> Option<&mut PreviewSlot> {
        self.slots
            .iter_mut()
            .find(|(id, _)| *id == tab)
            .map(|(_, slot)| slot)
    }

    /// 取得标签的槽，不存在时建立空槽。
    pub(crate) fn ensure(&mut self, tab: TabId) -> &mut PreviewSlot {
        let index = self
            .slots
            .iter()
            .position(|(id, _)| *id == tab)
            .unwrap_or_else(|| {
                self.slots.push((tab, PreviewSlot::new()));
                self.slots.len() - 1
            });
        &mut self.slots[index].1
    }

    /// 打开图片：同标签同路径复用现有视口，不同路径开始新加载。
    pub(crate) fn open(
        &mut self,
        tab: TabId,
        path: PathBuf,
        version: FileVersion,
        generation: u64,
        viewport: PreviewViewport,
    ) -> Option<u64> {
        self.ensure(tab).open(path, version, generation, viewport)
    }

    /// 移除标签的槽；未登记时返回 `false`。
    pub(crate) fn remove(&mut self, tab: TabId) -> bool {
        let Some(index) = self.slots.iter().position(|(id, _)| *id == tab) else {
            return false;
        };
        self.slots.remove(index);
        true
    }

    /// 只保留仍然存在的标签；返回移除数量。
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(TabId) -> bool) -> usize {
        let before = self.slots.len();
        self.slots.retain(|(tab, _)| keep(*tab));
        before - self.slots.len()
    }

    /// 停用所有预览：保留各自路径与视口，丢弃加载中的请求。
    pub(crate) fn disable_all(&mut self) {
        for (_, slot) in &mut self.slots {
            slot.disable();
        }
    }

    /// 重新启用所有保留路径的槽；版本由调用方提供，避免本模块访问文件系统。
    pub(crate) fn enable_all(
        &mut self,
        generation: u64,
        viewport: PreviewViewport,
        mut version_of: impl FnMut(TabId, &Path) -> Option<FileVersion>,
    ) -> Vec<ImageEnable> {
        let mut outcomes = Vec::with_capacity(self.slots.len());
        for (tab, slot) in &mut self.slots {
            let Some(path) = slot.path().map(Path::to_path_buf) else {
                continue;
            };
            let version = version_of(*tab, &path);
            outcomes.push(ImageEnable {
                tab: *tab,
                path,
                version,
                outcome: slot.enable(version, generation, viewport),
            });
        }
        outcomes
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::{Path, PathBuf};

    use super::ImageTabs;
    use crate::document::TabId;
    use crate::image_preview::{
        FileVersion, ImageSize, PreviewEnable, PreviewMode, PreviewPhase, PreviewSlot,
        PreviewViewport,
    };

    type TestResult = Result<(), Box<dyn Error>>;

    fn tab(value: u64) -> TabId {
        TabId::from_value(value)
    }

    fn version(length: u64) -> FileVersion {
        FileVersion::new(length, None)
    }

    fn viewport(width: f32, height: f32) -> PreviewViewport {
        PreviewViewport::new(width, height)
    }

    fn ready(tabs: &mut ImageTabs, id: TabId, path: &str, width: u32, height: u32) -> TestResult {
        let request = tabs
            .open(
                id,
                PathBuf::from(path),
                version(1),
                7,
                viewport(800.0, 600.0),
            )
            .ok_or("首次打开应请求加载")?;
        let size = ImageSize::new(width, height).ok_or("测试图片尺寸必须非零")?;
        assert!(
            tabs.slot_mut(id)
                .ok_or("缺少预览槽")?
                .accept_loaded(request, 7, size, version(1))
        );
        Ok(())
    }

    fn slot(tabs: &ImageTabs, id: TabId) -> Result<&PreviewSlot, Box<dyn Error>> {
        tabs.slot(id)
            .ok_or_else(|| format!("缺少标签 {id:?} 的预览槽").into())
    }

    #[test]
    fn each_tab_keeps_its_own_zoom_and_pan() -> TestResult {
        let mut tabs = ImageTabs::new();
        ready(&mut tabs, tab(1), "/tmp/a.png", 1600, 1200)?;
        ready(&mut tabs, tab(2), "/tmp/b.png", 800, 600)?;

        let a = tabs.slot_mut(tab(1)).ok_or("缺少甲槽")?;
        a.actual_size();
        assert!(a.zoom_in().ok_or("缩放")?.changed);
        assert!(a.pan_by(120.0, 80.0));
        assert_eq!(a.view().ok_or("缺少甲视图")?.percent(), 125);

        // 视口变化只作用于被寻址的标签。
        tabs.slot_mut(tab(1))
            .ok_or("缺少甲槽")?
            .set_viewport(viewport(400.0, 300.0));
        let b = slot(&tabs, tab(2))?.view().ok_or("缺少乙视图")?;
        assert_eq!(b.viewport(), viewport(800.0, 600.0));
        assert_eq!(b.mode(), PreviewMode::Fit);
        assert_eq!(b.percent(), 100);
        assert_eq!(tabs.len(), 2);
        Ok(())
    }

    #[test]
    fn removing_a_tab_drops_only_its_viewport() -> TestResult {
        let mut tabs = ImageTabs::new();
        ready(&mut tabs, tab(1), "/tmp/a.png", 800, 600)?;
        ready(&mut tabs, tab(2), "/tmp/b.png", 800, 600)?;

        assert!(tabs.remove(tab(1)));
        assert!(tabs.slot(tab(1)).is_none());
        assert_eq!(slot(&tabs, tab(2))?.phase(), PreviewPhase::Ready);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs.tabs().collect::<Vec<_>>(), vec![tab(2)]);
        assert!(!tabs.remove(tab(1)), "重复移除不改变集合");
        Ok(())
    }

    #[test]
    fn re_enabling_restores_each_tabs_own_fit_or_manual_view() -> TestResult {
        let mut tabs = ImageTabs::new();
        ready(&mut tabs, tab(1), "/tmp/a.png", 1600, 1200)?;
        ready(&mut tabs, tab(2), "/tmp/b.png", 1600, 1200)?;
        {
            let a = tabs.slot_mut(tab(1)).ok_or("缺少甲槽")?;
            a.actual_size();
            assert!(a.zoom_in().ok_or("缩放")?.changed);
            assert!(a.pan_by(600.0, 450.0));
        }

        tabs.disable_all();
        for id in [tab(1), tab(2)] {
            assert_eq!(slot(&tabs, id)?.phase(), PreviewPhase::Disabled);
        }
        assert_eq!(
            slot(&tabs, tab(1))?.path(),
            Some(Path::new("/tmp/a.png")),
            "停用期间保留路径"
        );

        // 窗口尺寸变化后重新启用：甲按手动 125% 恢复并夹取平移，
        // 乙按新视口重新计算适应比例。
        let outcomes = tabs.enable_all(9, viewport(1600.0, 1200.0), |_, _| Some(version(1)));
        assert_eq!(outcomes.len(), 2);
        let size = ImageSize::new(1600, 1200).ok_or("测试图片尺寸必须非零")?;
        for outcome in &outcomes {
            assert_eq!(
                outcome.path,
                PathBuf::from(match outcome.tab {
                    id if id == tab(1) => "/tmp/a.png",
                    _ => "/tmp/b.png",
                })
            );
            let PreviewEnable::Loading(request) = outcome.outcome else {
                return Err(format!("期望重新加载，实际 {:?}", outcome.outcome).into());
            };
            assert!(
                tabs.slot_mut(outcome.tab)
                    .ok_or("缺少重新启用的槽")?
                    .accept_loaded(request, 9, size, version(1))
            );
        }

        let a = slot(&tabs, tab(1))?.view().ok_or("缺少甲视图")?;
        assert_eq!(a.mode(), PreviewMode::Manual);
        assert_eq!(a.percent(), 125);
        assert!((a.pan().x() - 200.0).abs() < 0.01, "平移应夹到新边界");
        assert!((a.pan().y() - 150.0).abs() < 0.01);

        let b = slot(&tabs, tab(2))?.view().ok_or("缺少乙视图")?;
        assert_eq!(b.mode(), PreviewMode::Fit);
        assert_eq!(b.percent(), 100);
        assert_eq!(b.pan().x(), 0.0);
        Ok(())
    }

    #[test]
    fn opening_the_same_path_again_reuses_the_loaded_view() -> TestResult {
        let mut tabs = ImageTabs::new();
        ready(&mut tabs, tab(1), "/tmp/a.png", 1600, 1200)?;
        tabs.slot_mut(tab(1)).ok_or("缺少槽")?.actual_size();

        assert_eq!(
            tabs.open(
                tab(1),
                PathBuf::from("/tmp/a.png"),
                version(9),
                8,
                viewport(400.0, 300.0),
            ),
            None,
            "同标签同路径必须复用，不重新加载"
        );
        assert_eq!(slot(&tabs, tab(1))?.phase(), PreviewPhase::Ready);
        assert_eq!(
            slot(&tabs, tab(1))?.view().ok_or("视图")?.percent(),
            100,
            "复用保留原有手动缩放"
        );
        Ok(())
    }

    #[test]
    fn enable_all_ignores_tabs_without_a_disabled_preview() -> TestResult {
        let mut tabs = ImageTabs::new();
        ready(&mut tabs, tab(1), "/tmp/a.png", 800, 600)?;
        let outcomes = tabs.enable_all(9, viewport(400.0, 300.0), |_, _| Some(version(1)));
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].outcome, PreviewEnable::Idle);
        Ok(())
    }
}
