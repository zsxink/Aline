//! 磁盘主题注册表与显式重选状态。只采纳整次成功的扫描。

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use aline_app_core::{
    InstalledThemeSelection,
    theme::{ThemeMode, ThemePackage, ThemeRoot, ThemeStyles},
};

use super::{ThemeDirectoryStatus, ThemeDiscoveryError, ThemeInstallError};

/// 单一有效注册表。扫描的诊断与目前可应用的已验证配置独立保留。
#[derive(Debug, Default)]
pub struct ThemeRegistry {
    latest_request: u64,
    generation: u64,
    available: BTreeMap<String, Box<ThemePackage>>,
    diagnostics: BTreeMap<String, ThemeDirectoryStatus>,
}

impl ThemeRegistry {
    /// 标识本次扫描。计数饱和时停止签发，避免迟到结果复用旧身份。
    pub fn begin_refresh(&mut self) -> Option<u64> {
        self.latest_request = self.latest_request.checked_add(1)?;
        Some(self.latest_request)
    }

    /// 已采纳的注册表代次。失败或旧结果不推进代次。
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// 采纳最新请求的完整结果。根扫描失败由调用方保留旧注册表。
    pub fn apply_refresh(
        &mut self,
        request: u64,
        entries: BTreeMap<String, ThemeDirectoryStatus>,
        selections: &mut [Option<InstalledThemeSelection>],
    ) -> bool {
        if request == 0 || request != self.latest_request || request <= self.generation {
            return false;
        }
        let mut previous = std::mem::take(&mut self.available);
        let mut available = BTreeMap::new();
        let mut diagnostics = BTreeMap::new();
        for (id, status) in entries {
            match status {
                ThemeDirectoryStatus::Available(package) => {
                    available.insert(id, package);
                }
                status => {
                    if may_retry(&status)
                        && let Some(package) = previous.remove(&id)
                    {
                        available.insert(id.clone(), package);
                    }
                    diagnostics.insert(id, status);
                }
            }
        }
        for selection in selections.iter_mut().flatten() {
            if !available.contains_key(selection.id())
                && !diagnostics.get(selection.id()).is_some_and(may_retry)
            {
                selection.require_reselection();
            }
        }
        self.available = available;
        self.diagnostics = diagnostics;
        self.generation = request;
        true
    }

    /// 提交后采纳本次事务已验证的新主题。未结算磁盘结果须重新扫描。
    pub(crate) fn apply_install(&mut self, request: u64, package: ThemePackage) -> bool {
        if request == 0 || request != self.latest_request || request <= self.generation {
            return false;
        }
        let id = package.manifest().id().to_owned();
        let Entry::Vacant(entry) = self.available.entry(id) else {
            return false;
        };
        self.diagnostics.remove(entry.key());
        entry.insert(Box::new(package));
        self.generation = request;
        true
    }

    /// 快照导入期间已占用的标识，包含暂时不可读且继续生效的包。
    pub(crate) fn occupied_ids(&self) -> BTreeSet<String> {
        self.available.keys().cloned().collect()
    }

    /// 供主题列表展示已验证主题。
    pub fn available(&self) -> impl Iterator<Item = &ThemePackage> {
        self.available.values().map(Box::as_ref)
    }

    /// 供主题列表解释损坏、待字体准备、隔离或暂时读取失败。
    pub const fn diagnostics(&self) -> &BTreeMap<String, ThemeDirectoryStatus> {
        &self.diagnostics
    }

    /// 只允许显式选择已验证且当前可用的包。
    ///
    /// 暂时读取失败的包保留上一版已验证内容，仍可显式选择；
    /// 损坏、隔离或待准备字体的包不进入可选集合，选择一律拒绝。
    pub fn select(&self, id: &str) -> Option<InstalledThemeSelection> {
        if !self.available.contains_key(id) {
            return None;
        }
        if self
            .diagnostics
            .get(id)
            .is_some_and(|status| !may_retry(status))
        {
            return None;
        }
        InstalledThemeSelection::restore(id.to_owned(), false)
    }

    /// 仅在选择可用且无需重选时返回已验证包。
    pub fn active(&self, selection: &InstalledThemeSelection) -> Option<&ThemePackage> {
        if selection.needs_reselection() {
            return None;
        }
        self.available.get(selection.id()).map(Box::as_ref)
    }

    /// 解析有效样式。失效选择或尚未扫描到的选择均回退受保护根。
    pub fn resolve(
        &self,
        selection: &InstalledThemeSelection,
        root: &ThemeRoot,
        mode: ThemeMode,
    ) -> ThemeStyles {
        match self.active(selection) {
            Some(package) => package.resolve(root, mode),
            _ => root.styles(mode).clone(),
        }
    }
}

fn may_retry(status: &ThemeDirectoryStatus) -> bool {
    matches!(
        status,
        ThemeDirectoryStatus::Rejected(
            ThemeDiscoveryError::Changed
                | ThemeDiscoveryError::Disk(ThemeInstallError::Io(
                    std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::NotFound
                ))
        )
    )
}

#[cfg(test)]
mod tests {
    use aline_app_core::theme::{ThemeDocuments, ThemeOrigin};
    use aline_plugin::theme_archive::{ThemeArchive, ascii_path_key};

    use super::*;

    #[test]
    fn refresh_preserves_transient_selection_and_requires_reselection_after_loss()
    -> Result<(), Box<dyn std::error::Error>> {
        let bytes = include_bytes!("../../../../scripts/fixtures/m4-v04-v06/minimal-theme.zip");
        let archive = ThemeArchive::read(bytes, ascii_path_key, || false)
            .map_err(|error| format!("{error:?}"))?;
        let resource = |name| {
            archive
                .files()
                .get(name)
                .map(Vec::as_slice)
                .ok_or("缺少测试配置")
        };
        let package = ThemePackage::parse(
            ThemeDocuments {
                manifest: resource("theme.json")?,
                markdown: resource("markdown.json")?,
                application: resource("application.json")?,
                highlight: resource("highlight.json")?,
            },
            ThemeOrigin::Installed,
        )
        .map_err(|error| format!("{error:?}"))?;
        let id = package.manifest().id().to_owned();
        let available = || {
            BTreeMap::from([(
                id.clone(),
                ThemeDirectoryStatus::Available(Box::new(package.clone())),
            )])
        };
        let mut registry = ThemeRegistry::default();
        let mut selections = [None, None];

        let request = registry.begin_refresh().ok_or("缺少扫描身份")?;
        assert!(registry.apply_refresh(request, available(), &mut selections));
        for selection in &mut selections {
            *selection = Some(registry.select(&id).ok_or("可用主题不能选择")?);
        }

        let older = registry.begin_refresh().ok_or("缺少旧请求")?;
        let newer = registry.begin_refresh().ok_or("缺少最新请求")?;
        let unreadable = ThemeDirectoryStatus::Rejected(ThemeDiscoveryError::Disk(
            ThemeInstallError::Io(std::io::ErrorKind::PermissionDenied),
        ));
        assert!(registry.apply_refresh(
            newer,
            BTreeMap::from([(id.clone(), unreadable)]),
            &mut selections
        ));
        assert!(!registry.apply_refresh(older, BTreeMap::new(), &mut selections));
        assert_eq!(registry.generation(), newer);
        assert_eq!(registry.available().count(), 1);
        // 暂时不可读的包保留上一版已验证内容，仍可显式选择；原因另行诊断。
        assert!(registry.select(&id).is_some());
        assert!(
            !selections[0]
                .as_ref()
                .ok_or("选择丢失")?
                .needs_reselection()
        );

        let removed = registry.begin_refresh().ok_or("缺少删除刷新")?;
        assert!(registry.apply_refresh(removed, BTreeMap::new(), &mut selections));
        for selection in selections.iter().flatten() {
            assert_eq!(selection.id(), id);
            assert!(selection.needs_reselection());
        }

        let mut restarted = ThemeRegistry::default();
        let request = restarted.begin_refresh().ok_or("缺少重启请求")?;
        assert!(restarted.apply_refresh(request, available(), &mut selections));
        assert!(
            restarted
                .active(selections[0].as_ref().ok_or("选择丢失")?)
                .is_none()
        );
        selections[0] = restarted.select(&id);
        assert!(
            restarted
                .active(selections[0].as_ref().ok_or("显式重选失败")?)
                .is_some()
        );
        assert!(
            restarted
                .active(selections[1].as_ref().ok_or("代码选择丢失")?)
                .is_none()
        );
        Ok(())
    }
}
