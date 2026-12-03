//! 首次保存/另存为的资源迁移：把临时资源复制到文档资产目录，并生成引用重写
//! 计划。迁移只读写资产目录与临时根，不修改文本；引用重写由会话层通过编辑协议
//! 提交，保证一次历史步且可撤销。
//!
//! 复制阶段在后台执行，只持有快照、条目快照、设置与取消句柄。

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::fs;
use std::io::Read;
use std::ops::Range;
#[cfg(target_os = "macos")]
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use aline_buffer::{HistoryStepHandle, TextBudget, TextSnapshot};
use aline_source::Cancellation;
use aline_source::fs::{self as platform_fs, FileIdentity, FsError};

use super::catalog::{TempResource, resource_extension};
use crate::document::CurrentSnapshot;
use crate::document::persistence::WriteKind;
use crate::document::recovery::{
    MAX_GENERATION_RESOURCE_BYTES, MAX_RESOURCE_BYTES, MAX_RESOURCE_COUNT,
};

/// 资产目录设置；相对形式以目标文档目录为基准。
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum ImageDirectory {
    Relative(String),
    Absolute(PathBuf),
}

/// 内部注入的图片资产设置；4.2 不提供 UI、不持久化。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ImageSettings {
    pub(crate) directory: ImageDirectory,
}

impl Default for ImageSettings {
    fn default() -> Self {
        Self {
            directory: ImageDirectory::Relative("assets".to_owned()),
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl ImageSettings {
    /// 校验目录设置；相对形式不得为空、不得为绝对路径、不得含 `..`。
    pub(crate) fn validate(&self) -> Result<(), MigrationError> {
        match &self.directory {
            ImageDirectory::Relative(dir) => {
                if dir.is_empty()
                    || dir.contains('\0')
                    || Path::new(dir).is_absolute()
                    || Path::new(dir)
                        .components()
                        .any(|part| matches!(part, Component::ParentDir))
                {
                    return Err(MigrationError::InvalidSettings);
                }
            }
            ImageDirectory::Absolute(dir) => {
                if dir.as_os_str().is_empty()
                    || !dir.is_absolute()
                    || dir
                        .components()
                        .any(|part| matches!(part, Component::ParentDir))
                {
                    return Err(MigrationError::InvalidSettings);
                }
            }
        }
        Ok(())
    }
}

/// 图片目录设置不符合受检路径要求。
#[derive(Debug, Eq, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum ImageSettingsError {
    Invalid,
}

/// 一条 locator 到新引用文本的映射；`from` 逐字匹配当前文本。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ResourceMapping {
    pub(crate) from: String,
    pub(crate) to: String,
}

/// 源码历史的只读共享句柄；复制任务只重放补丁，不拥有可变 Buffer 或历史。
pub(crate) struct ResourceHistory {
    pub(crate) snapshot: TextSnapshot,
    pub(crate) nodes: Vec<Vec<HistoryStepHandle>>,
    pub(crate) cursor: usize,
    pub(crate) typing_redo: Option<TextSnapshot>,
}

/// 当前文档关联的受管相对资产。身份只在本会话内比较，关联成功后换为目标侧身份。
pub(crate) type ManagedRelativeAssets = BTreeMap<PathBuf, FileIdentity>;

/// 此文档打开期间曾用于旧文档识别的相对目录。
pub(crate) type FormerImageDirectories = BTreeSet<String>;

/// 已复制资产的路径级复验凭据：身份（dev/ino 等）＋冻结字节。
///
/// 残余窗口：verify→read→verify 能识别换名/替换（身份变化）与内容差异，但
/// 「同 inode 原地改写后又在读取间隙改回」无法用路径级 stat 根治（需持 fd）。
/// 该误判方向安全：判「未变」时目标终态仍等于冻结字节，不产生坏引用；
/// 反向误判只导致保守拒绝重试。不得把本凭据当作跨进程强一致保证。
#[derive(Clone, Debug)]
struct AssetProof {
    path: PathBuf,
    identity: FileIdentity,
    bytes: Arc<[u8]>,
}

impl AssetProof {
    fn capture(path: PathBuf, bytes: Vec<u8>) -> Result<Self, MigrationError> {
        let identity = platform_fs::verify_ordinary_file(&path).map_err(|_| MigrationError::Io)?;
        if read_ordinary_file(&path)? != bytes
            || platform_fs::verify_ordinary_file(&path).map_err(|_| MigrationError::Io)? != identity
        {
            return Err(MigrationError::StaleResourceSet);
        }
        Ok(Self {
            path,
            identity,
            bytes: bytes.into(),
        })
    }

    fn unchanged(&self) -> bool {
        platform_fs::verify_ordinary_file(&self.path)
            .is_ok_and(|identity| identity == self.identity)
            && read_ordinary_file(&self.path).is_ok_and(|bytes| bytes == self.bytes.as_ref())
            && platform_fs::verify_ordinary_file(&self.path)
                .is_ok_and(|identity| identity == self.identity)
    }
}

/// 一次迁移的成果：目标路径、引用映射与已就位的资产路径。
#[derive(Clone, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ResourceMigration {
    /// 目标文档路径；会话结算使用迁移前冻结的 association 状态。
    #[allow(dead_code)]
    pub(crate) target: PathBuf,
    pub(crate) mappings: Vec<ResourceMapping>,
    pub(crate) copied: Vec<PathBuf>,
    /// 当前文本与全部可撤销/可重做历史逐步骤状态中已复制的相对引用，
    /// 供写盘前/结算时复验资源覆盖；被裁剪节点与已截断 redo 不在可达集合内。
    relative_sources: ManagedRelativeAssets,
    pub(crate) managed_targets: ManagedRelativeAssets,
    proofs: Vec<AssetProof>,
    legacy_directories: LegacyImageDirectories,
    writes: AssetWrites,
}

impl ResourceMigration {
    pub(crate) fn assets_unchanged(&self) -> bool {
        self.proofs.iter().all(AssetProof::unchanged)
    }
    /// 最新源码与逐步骤历史状态不得引入复制清单外的相对资产。
    pub(crate) fn covers_relative_resources(
        &self,
        source: &str,
        history: &ResourceHistory,
        directory: &Path,
        managed: &ManagedRelativeAssets,
        budget: TextBudget,
    ) -> bool {
        let covers = |text: &str| {
            discover_migration_assets(text, directory, &self.legacy_directories, managed)
                .iter()
                .all(|asset| {
                    self.relative_sources
                        .get(&asset.relative)
                        .is_some_and(|known| {
                            asset
                                .expected_identity
                                .is_none_or(|expected| expected == *known)
                        })
                })
        };
        let mut covered = covers(source);
        visit_history_sources(history, budget, |historical| covered &= covers(historical)).is_ok()
            && covered
    }

    /// Markdown 已发布后这些资产可能被侧目标引用，不能再按准备失败撤回。
    pub(crate) fn protect_published_assets(&mut self) {
        self.writes = AssetWrites::default();
    }

    /// 撤回本次迁移新建且身份未变化的资产；已存在或非本次创建的不动。
    ///
    /// 清理失败只保留残留，不向调用方伪造成功。
    pub(crate) fn rollback_assets(&self) {
        self.writes.rollback();
    }
}

/// 命名文档正文插入已写入的资产；失败时按身份撤回本次新建的文件。
pub(crate) struct PlacedAsset {
    reference: String,
    created: Vec<(PathBuf, FileIdentity)>,
    directory: PathBuf,
    prepared_directory: PreparedDirectory,
    managed_relative: Option<(PathBuf, FileIdentity)>,
}

impl PlacedAsset {
    /// 返回可直接写入 Markdown 的目标文本。
    pub(crate) fn reference(&self) -> &str {
        &self.reference
    }

    /// 只有已提交引用的相对资产需要随文档迁移。
    pub(crate) fn into_managed_relative(self) -> Option<(PathBuf, FileIdentity)> {
        self.managed_relative
    }

    /// 只在引用提交失败时调用；只删除本次新建且身份未变的文件与空目录。
    pub(crate) fn rollback(self) {
        self.prepared_directory
            .rollback(&self.directory, &self.created);
    }
}

/// 为命名文档写一张正文图片并返回待提交引用；不修改文本。
///
/// 与首次保存/另存为迁移共用目录规则、去重命名与引用格式；任何失败都不留下
/// 非本次创建的副作用，调用方可以放弃插入。
pub(crate) fn place_body_image(
    settings: &ImageSettings,
    document_dir: &Path,
    display_name: &str,
    extension: &str,
    bytes: &[u8],
    max_bytes: u64,
) -> Result<PlacedAsset, MigrationError> {
    // 与迁移一致：非 macOS 在任何文件系统副作用之前失败关闭。
    if !cfg!(target_os = "macos") {
        return Err(MigrationError::UnsupportedPlatform);
    }
    settings.validate()?;
    if bytes.len() > MAX_RESOURCE_BYTES
        || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes
    {
        return Err(MigrationError::BudgetExceeded);
    }
    if !document_dir.is_absolute() {
        return Err(MigrationError::InvalidTarget);
    }
    let directory = match &settings.directory {
        ImageDirectory::Relative(dir) => document_dir.join(dir),
        ImageDirectory::Absolute(dir) => dir.clone(),
    };
    let prepared_directory = ensure_asset_directory(&directory)?;
    let mut created = Vec::new();
    let (file_name, _) = match place_asset(
        &directory,
        &asset_stem(display_name, 0),
        extension,
        bytes,
        &mut created,
    ) {
        Ok(placed) => placed,
        Err(error) => {
            prepared_directory.rollback(&directory, &created);
            return Err(error);
        }
    };
    if !prepared_directory.unchanged(&directory) || platform_fs::sync_directory(&directory).is_err()
    {
        prepared_directory.rollback(&directory, &created);
        return Err(MigrationError::Io);
    }
    let managed_relative = if let ImageDirectory::Relative(dir) = &settings.directory {
        let relative = relative_asset_path(Path::new(dir).join(&file_name));
        let identity = platform_fs::verify_ordinary_file(&directory.join(&file_name));
        match (relative, identity) {
            (Some(relative), Ok(identity)) => Some((relative, identity)),
            _ => {
                prepared_directory.rollback(&directory, &created);
                return Err(MigrationError::Io);
            }
        }
    } else {
        None
    };
    Ok(PlacedAsset {
        reference: reference_text(settings, &directory, &file_name),
        created,
        directory,
        prepared_directory,
        managed_relative,
    })
}

/// 迁移失败分类；任何失败都不报告成功，已发布资产按身份撤回。
#[derive(Debug, Eq, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum MigrationError {
    InvalidTarget,
    InvalidSettings,
    UnsupportedPlatform,
    TooManyResources,
    BudgetExceeded,
    NameExhausted,
    Io,
    Cancelled,
    StaleResourceSet,
}

/// 复制阶段的后台包；只持有快照、条目、设置与取消句柄。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ResourceMigrationJob {
    document: crate::document::DocumentId,
    operation: u64,
    kind: WriteKind,
    target: PathBuf,
    current_dir: Option<PathBuf>,
    snapshot: CurrentSnapshot,
    entries: Vec<TempResource>,
    settings: ImageSettings,
    managed: ManagedRelativeAssets,
    former_directories: FormerImageDirectories,
    temp_directory: PathBuf,
    text_budget: TextBudget,
    cancellation: Cancellation,
    history: Option<ResourceHistory>,
}

/// 后台迁移完成项；由会话按文档与操作序号校验是否过期。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct MigrationCompletion {
    pub(crate) document: crate::document::DocumentId,
    pub(crate) operation: u64,
    pub(crate) result: Result<ResourceMigration, MigrationError>,
    pub(crate) cancelled: bool,
}

#[cfg_attr(not(test), allow(dead_code))]
impl ResourceMigrationJob {
    /// 与结构字段一一对应；调用方负责冻结快照与条目。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        document: crate::document::DocumentId,
        operation: u64,
        kind: WriteKind,
        target: PathBuf,
        current_dir: Option<PathBuf>,
        snapshot: CurrentSnapshot,
        entries: Vec<TempResource>,
        settings: ImageSettings,
        temp_directory: PathBuf,
        text_budget: TextBudget,
        cancellation: Cancellation,
    ) -> Self {
        Self {
            document,
            operation,
            kind,
            target,
            current_dir,
            snapshot,
            entries,
            settings,
            managed: ManagedRelativeAssets::new(),
            former_directories: FormerImageDirectories::new(),
            temp_directory,
            text_budget,
            cancellation,
            history: None,
        }
    }

    pub(crate) fn with_history(mut self, history: ResourceHistory) -> Self {
        self.history = Some(history);
        self
    }

    pub(crate) fn with_document_assets(
        mut self,
        managed: ManagedRelativeAssets,
        former_directories: FormerImageDirectories,
    ) -> Self {
        self.managed = managed;
        self.former_directories = former_directories;
        self
    }

    /// 执行复制阶段；不做任何文本修改。
    pub(crate) fn run(self) -> MigrationCompletion {
        let document = self.document.clone();
        let operation = self.operation;
        let result = self.execute();
        let cancelled = self.cancellation.is_cancelled();
        MigrationCompletion {
            document,
            operation,
            result,
            cancelled,
        }
    }

    fn execute(&self) -> Result<ResourceMigration, MigrationError> {
        // 非 macOS 必须在任何文件系统副作用之前失败关闭。`cfg!` 是编译期常量，
        // 非 macOS 分支只会在对应平台实际执行，macOS 上不改变任何正常路径。
        if !cfg!(target_os = "macos") {
            return Err(MigrationError::UnsupportedPlatform);
        }
        self.settings.validate()?;
        if !self.target.is_absolute() {
            return Err(MigrationError::InvalidTarget);
        }
        match fs::symlink_metadata(&self.target) {
            Ok(metadata) if metadata.is_dir() => return Err(MigrationError::InvalidTarget),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(MigrationError::InvalidTarget),
        }
        let parent = self.target.parent().ok_or(MigrationError::InvalidTarget)?;
        let target_dir = match &self.settings.directory {
            ImageDirectory::Relative(dir) => parent.join(dir),
            ImageDirectory::Absolute(dir) => dir.clone(),
        };
        let source = self
            .snapshot
            .full_text(self.text_budget)
            .map_err(|_| MigrationError::Io)?;
        let referenced: Vec<&TempResource> = self
            .entries
            .iter()
            .filter(|entry| source.contains(&entry.locator))
            .collect();
        let legacy_directories =
            LegacyImageDirectories::new(&self.settings, &self.former_directories);
        let discovered = if self.kind == WriteKind::SaveAs {
            let document_dir = match self.current_dir.as_deref() {
                Some(directory) => directory,
                None => return Err(MigrationError::InvalidTarget),
            };
            let find = |text: &str| {
                discover_migration_assets(text, document_dir, &legacy_directories, &self.managed)
            };
            let mut assets = find(&source);
            if let Some(history) = &self.history {
                let visited = visit_history_sources(history, self.text_budget, |historical| {
                    for asset in find(historical) {
                        if !assets.iter().any(|known| known.relative == asset.relative) {
                            assets.push(asset);
                        }
                    }
                });
                visited?;
            }
            assets
        } else {
            Vec::new()
        };
        if referenced.len().saturating_add(discovered.len()) > MAX_RESOURCE_COUNT {
            return Err(MigrationError::TooManyResources);
        }
        // M2 只迁移配置资产目录内的平面文件；不能把子目录文件扁平复制后保留坏引用。
        if discovered.iter().any(|asset| asset.legacy_nested) {
            return Err(MigrationError::InvalidTarget);
        }
        let mut writes = AssetWrites::default();
        let copied_assets =
            match self.copy_all(parent, &target_dir, &referenced, &discovered, &mut writes) {
                Ok(result) => result,
                Err(error) => {
                    writes.rollback();
                    return Err(error);
                }
            };
        if !writes.synchronize() {
            writes.rollback();
            return Err(MigrationError::Io);
        }
        Ok(ResourceMigration {
            target: self.target.clone(),
            mappings: copied_assets.mappings,
            copied: copied_assets.copied,
            relative_sources: copied_assets.relative_sources,
            managed_targets: copied_assets.managed_targets,
            proofs: copied_assets.proofs,
            legacy_directories,
            writes,
        })
    }

    /// 逐条复制并建立映射；失败时由调用方统一按身份撤回本次新建文件。
    fn copy_all(
        &self,
        target_document_dir: &Path,
        target_dir: &Path,
        referenced: &[&TempResource],
        discovered: &[DiscoveredAsset],
        writes: &mut AssetWrites,
    ) -> Result<CopiedAssets, MigrationError> {
        let mut copied = Vec::new();
        let mut mappings = Vec::new();
        let mut proofs = Vec::new();
        let mut relative_sources = ManagedRelativeAssets::new();
        let mut managed_targets = ManagedRelativeAssets::new();
        let mut total_bytes = 0_u64;
        for entry in referenced {
            check_cancelled(&self.cancellation)?;
            let bytes = read_temp_resource(&self.temp_directory, &entry.file_name)?;
            total_bytes = charge_bytes(total_bytes, bytes.len())?;
            let stem = asset_stem(&entry.display_name, entry.id.value());
            let extension = resource_extension(&entry.display_name);
            let (file_name, _created) = place_asset(
                target_dir,
                &stem,
                &extension,
                &bytes,
                match &self.settings.directory {
                    ImageDirectory::Relative(_) => {
                        writes.prepare_relative(target_document_dir, target_dir)?
                    }
                    ImageDirectory::Absolute(_) => writes.prepare(target_dir)?,
                },
            )?;
            let path = target_dir.join(&file_name);
            copied.push(path.clone());
            let proof = AssetProof::capture(path, bytes)?;
            if let ImageDirectory::Relative(dir) = &self.settings.directory {
                let relative = relative_asset_path(Path::new(dir).join(&file_name))
                    .ok_or(MigrationError::InvalidTarget)?;
                managed_targets.insert(relative, proof.identity);
            }
            proofs.push(proof);
            mappings.push(ResourceMapping {
                from: entry.locator.clone(),
                to: reference_text(&self.settings, target_dir, &file_name),
            });
            check_cancelled(&self.cancellation)?;
        }
        for asset in discovered {
            check_cancelled(&self.cancellation)?;
            let observed = platform_fs::verify_ordinary_file(&asset.absolute)
                .map_err(|_| MigrationError::Io)?;
            if asset
                .expected_identity
                .is_some_and(|expected| expected != observed)
            {
                return Err(MigrationError::Io);
            }
            let bytes = read_ordinary_file(&asset.absolute)?;
            if platform_fs::verify_ordinary_file(&asset.absolute).map_err(|_| MigrationError::Io)?
                != observed
            {
                return Err(MigrationError::StaleResourceSet);
            }
            total_bytes = charge_bytes(total_bytes, bytes.len())?;
            // 保留相对路径，正文与逐步撤销/重做的引用无需改写。
            let destination = target_document_dir.join(&asset.relative);
            let directory = destination.parent().ok_or(MigrationError::InvalidTarget)?;
            let created = writes.prepare_relative(target_document_dir, directory)?;
            match fs::symlink_metadata(&destination) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() || !metadata.is_file() {
                        return Err(MigrationError::Io);
                    }
                    let existing = read_ordinary_file(&destination)?;
                    if existing != bytes {
                        return Err(MigrationError::Io);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    write_asset(directory, &destination, &bytes, created)
                        .map_err(|_| MigrationError::Io)?;
                }
                Err(_) => return Err(MigrationError::Io),
            }
            copied.push(destination.clone());
            let proof = AssetProof::capture(destination, bytes)?;
            relative_sources.insert(asset.relative.clone(), observed);
            managed_targets.insert(asset.relative.clone(), proof.identity);
            proofs.push(proof);
            check_cancelled(&self.cancellation)?;
        }
        Ok(CopiedAssets {
            copied,
            mappings,
            proofs,
            relative_sources,
            managed_targets,
        })
    }
}

/// 复制阶段产出的资源位置、引用映射及来源和目标复验凭据。
struct CopiedAssets {
    copied: Vec<PathBuf>,
    mappings: Vec<ResourceMapping>,
    proofs: Vec<AssetProof>,
    relative_sources: ManagedRelativeAssets,
    managed_targets: ManagedRelativeAssets,
}

/// 本次写入涉及的目录及逐文件回撤凭据。
#[derive(Clone, Debug, Default)]
struct AssetWrites(BTreeMap<PathBuf, DirectoryWrites>);

#[derive(Clone, Debug)]
struct DirectoryWrites {
    prepared: PreparedDirectory,
    created: Vec<(PathBuf, FileIdentity)>,
}

impl AssetWrites {
    /// 逐层检查相对目标目录，拒绝通过目录内的符号链接跳出文档所在目录。
    fn prepare_relative(
        &mut self,
        document_dir: &Path,
        path: &Path,
    ) -> Result<&mut Vec<(PathBuf, FileIdentity)>, MigrationError> {
        let relative = path
            .strip_prefix(document_dir)
            .map_err(|_| MigrationError::InvalidTarget)?;
        let mut directory = document_dir.to_path_buf();
        for part in relative.components() {
            if let Component::Normal(name) = part {
                directory.push(name);
                self.prepare(&directory)?;
            }
        }
        self.prepare(&directory)
    }

    fn prepare(
        &mut self,
        path: &Path,
    ) -> Result<&mut Vec<(PathBuf, FileIdentity)>, MigrationError> {
        let directory = match self.0.entry(path.to_path_buf()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(DirectoryWrites {
                prepared: ensure_asset_directory(path)?,
                created: Vec::new(),
            }),
        };
        if directory.prepared.unchanged(path) {
            Ok(&mut directory.created)
        } else {
            Err(MigrationError::StaleResourceSet)
        }
    }

    fn synchronize(&self) -> bool {
        self.0.iter().all(|(path, directory)| {
            directory.prepared.unchanged(path) && platform_fs::sync_directory(path).is_ok()
        })
    }

    fn rollback(&self) {
        for (path, directory) in self.0.iter().rev() {
            directory.prepared.rollback(path, &directory.created);
        }
    }
}

/// 每次只读重放一个历史节点；输出用于后台发现资源，不形成可提交全文或新历史。
fn visit_history_sources(
    history: &ResourceHistory,
    budget: TextBudget,
    mut visit: impl FnMut(&str),
) -> Result<(), MigrationError> {
    let base_range = history
        .snapshot
        .src_range(0..history.snapshot.len_bytes())
        .map_err(|_| MigrationError::StaleResourceSet)?;
    let mut current = history
        .snapshot
        .slice(&base_range, budget)
        .map_err(|_| MigrationError::BudgetExceeded)?
        .into_owned();
    for node in history
        .nodes
        .get(..history.cursor)
        .ok_or(MigrationError::StaleResourceSet)?
        .iter()
        .rev()
    {
        for step in node.iter().rev() {
            replay_history(
                &mut current,
                step.get().inverse_patches(),
                step.get().after_len(),
                budget,
            )?;
            // 多步骤节点的每个中间态都可经逐步撤销/重做到达，逐步骤访问。
            visit(&current);
        }
    }
    current = history
        .snapshot
        .slice(&base_range, budget)
        .map_err(|_| MigrationError::BudgetExceeded)?
        .into_owned();
    for node in history
        .nodes
        .get(history.cursor..)
        .ok_or(MigrationError::StaleResourceSet)?
    {
        for step in node {
            replay_history(
                &mut current,
                step.get().forward_patches(),
                step.get().before_len(),
                budget,
            )?;
            // redo 分支同样逐步骤访问，覆盖多步骤节点的中间态。
            visit(&current);
        }
    }
    if let Some(redo) = &history.typing_redo {
        let range = redo
            .src_range(0..redo.len_bytes())
            .map_err(|_| MigrationError::StaleResourceSet)?;
        current = redo
            .slice(&range, budget)
            .map_err(|_| MigrationError::BudgetExceeded)?
            .into_owned();
        visit(&current);
    }
    Ok(())
}

fn replay_history(
    source: &mut String,
    patches: &[(Range<usize>, String)],
    expected_len: usize,
    budget: TextBudget,
) -> Result<(), MigrationError> {
    if source.len() != expected_len {
        return Err(MigrationError::StaleResourceSet);
    }
    for (range, replacement) in patches.iter().rev() {
        if range.start > range.end
            || range.end > source.len()
            || !source.is_char_boundary(range.start)
            || !source.is_char_boundary(range.end)
        {
            return Err(MigrationError::StaleResourceSet);
        }
        let len = source
            .len()
            .checked_sub(range.len())
            .and_then(|len| len.checked_add(replacement.len()))
            .ok_or(MigrationError::BudgetExceeded)?;
        if len > budget.max_bytes() {
            return Err(MigrationError::BudgetExceeded);
        }
        source.replace_range(range.clone(), replacement);
    }
    Ok(())
}

/// 仅当设置为相对目录时发现既有相对资产；结果按文件名排序并去重。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn discover_relative_assets(
    source: &str,
    document_dir: &Path,
    settings: &ImageSettings,
) -> Vec<DiscoveredAsset> {
    discover_migration_assets(
        source,
        document_dir,
        &LegacyImageDirectories::new(settings, &FormerImageDirectories::new()),
        &ManagedRelativeAssets::new(),
    )
}

/// 根重叠时优先用最具体的目录，保留旧版的平面文件边界。
#[derive(Clone, Debug)]
struct LegacyImageDirectories(Vec<LegacyImageDirectory>);

#[derive(Clone, Debug)]
struct LegacyImageDirectory {
    directory: PathBuf,
    prefixes: [String; 2],
}

impl LegacyImageDirectories {
    fn new(settings: &ImageSettings, former: &FormerImageDirectories) -> Self {
        let active = match &settings.directory {
            ImageDirectory::Relative(dir) => Some(dir),
            _ => None,
        };
        Self(
            former
                .iter()
                // 曾设为文档所在目录时，不能把所有旧相对链接都推断为受管。
                .filter(|dir| {
                    Some(*dir) != active
                        && Path::new(dir)
                            .components()
                            .any(|part| matches!(part, Component::Normal(_)))
                })
                .chain(active)
                .map(|dir| {
                    let directory = PathBuf::from(dir);
                    let encoded = encode_destination_path(&directory);
                    let prefix = encoded.trim_end_matches('/');
                    LegacyImageDirectory {
                        directory,
                        prefixes: [format!("./{prefix}/"), format!("{prefix}/")],
                    }
                })
                .collect(),
        )
    }

    fn matching_path(&self, token: &str) -> Option<(PathBuf, bool)> {
        self.0
            .iter()
            .filter_map(|root| {
                let tail = root
                    .prefixes
                    .iter()
                    .find_map(|prefix| token.strip_prefix(prefix.as_str()))?;
                let decoded =
                    crate::body_image::local_destination_path(tail, Path::new("")).ok()?;
                valid_asset_segments(&decoded).then_some((&root.directory, decoded))
            })
            .min_by_key(|(_, tail)| tail.components().count())
            .and_then(|(root, tail)| {
                let nested = tail.components().count() > 1;
                relative_asset_path(root.join(tail)).map(|relative| (relative, nested))
            })
    }
}

fn discover_migration_assets(
    source: &str,
    document_dir: &Path,
    legacy: &LegacyImageDirectories,
    managed: &ManagedRelativeAssets,
) -> Vec<DiscoveredAsset> {
    if legacy.0.is_empty() && managed.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<DiscoveredAsset> = Vec::new();
    for (index, _) in source.match_indices("](") {
        let start = index + 2;
        let rest = &source[start..];
        let Some(end) = rest.find(')') else {
            continue;
        };
        let token = &rest[..end];
        if !acceptable_asset_token(token) {
            continue;
        }
        let managed_asset = (!managed.is_empty())
            .then(|| local_relative_path(token))
            .flatten()
            .and_then(|path| managed.get_key_value(&path));
        if let Some((relative, identity)) = managed_asset {
            if !found.iter().any(|asset| asset.relative == *relative) {
                found.push(DiscoveredAsset {
                    reference: token.to_owned(),
                    absolute: document_dir.join(relative),
                    relative: relative.clone(),
                    expected_identity: Some(*identity),
                    legacy_nested: false,
                });
            }
            continue;
        }
        let Some((relative, legacy_nested)) = legacy.matching_path(token) else {
            continue;
        };
        let absolute = document_dir.join(&relative);
        if !is_ordinary_file(&absolute) {
            continue;
        }
        if found.iter().any(|asset| asset.relative == relative) {
            continue;
        }
        found.push(DiscoveredAsset {
            reference: token.to_owned(),
            absolute,
            relative,
            expected_identity: None,
            legacy_nested,
        });
    }
    found.sort_by(|left, right| {
        let left_name = left.absolute.file_name().unwrap_or_default();
        let right_name = right.absolute.file_name().unwrap_or_default();
        left_name.cmp(right_name)
    });
    found
}

fn local_relative_path(token: &str) -> Option<PathBuf> {
    let path = crate::body_image::local_destination_path(token, Path::new("")).ok()?;
    relative_asset_path(path)
}

fn relative_asset_path(path: PathBuf) -> Option<PathBuf> {
    let relative = path
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect::<PathBuf>();
    valid_asset_segments(&relative).then_some(relative)
}

/// 另存为时发现的既有相对资产；文本引用保持不变，不产生映射。
#[derive(Clone, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct DiscoveredAsset {
    /// 诊断用的原引用文本；复制只使用 `absolute`。
    #[allow(dead_code)]
    pub(crate) reference: String,
    pub(crate) absolute: PathBuf,
    relative: PathBuf,
    expected_identity: Option<FileIdentity>,
    legacy_nested: bool,
}

/// 按单遍扫描把已知 locator 替换为新引用；长匹配优先。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn rewrite_locators(source: &str, mappings: &[ResourceMapping]) -> String {
    let mut result = String::with_capacity(source.len());
    let mut position = 0;
    while position < source.len() {
        let Some(ch) = source[position..].chars().next() else {
            break;
        };
        if let Some(index) = longest_match(&source[position..], mappings) {
            result.push_str(&mappings[index].to);
            position += mappings[index].from.len();
        } else {
            result.push(ch);
            position += ch.len_utf8();
        }
    }
    result
}

/// 返回与 [`rewrite_locators`] 相同的单遍匹配位置；供会话生成逐段替换编辑。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn locator_spans(
    source: &str,
    mappings: &[ResourceMapping],
) -> Vec<(Range<usize>, usize)> {
    let mut spans = Vec::new();
    let mut position = 0;
    while position < source.len() {
        let Some(ch) = source[position..].chars().next() else {
            break;
        };
        if let Some(index) = longest_match(&source[position..], mappings) {
            let length = mappings[index].from.len();
            spans.push((position..position + length, index));
            position += length;
        } else {
            position += ch.len_utf8();
        }
    }
    spans
}

#[cfg_attr(not(test), allow(dead_code))]
fn longest_match(rest: &str, mappings: &[ResourceMapping]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (index, mapping) in mappings.iter().enumerate() {
        if mapping.from.is_empty() || !rest.starts_with(&mapping.from) {
            continue;
        }
        let better = best.is_none_or(|current| mapping.from.len() > mappings[current].from.len());
        if better {
            best = Some(index);
        }
    }
    best
}

#[derive(Clone, Debug)]
struct PreparedDirectory {
    identity: FileIdentity,
    created: bool,
}

impl PreparedDirectory {
    fn unchanged(&self, path: &Path) -> bool {
        platform_fs::verify_ordinary_directory(path).is_ok_and(|identity| identity == self.identity)
    }

    fn rollback(&self, path: &Path, files: &[(PathBuf, FileIdentity)]) {
        if self.unchanged(path) {
            rollback_assets(path, files, self.created);
        }
    }
}

/// 独占创建最终目录；已存在的目录不归入撤回范围。
fn ensure_asset_directory(path: &Path) -> Result<PreparedDirectory, MigrationError> {
    // 目录创建同样是可观察的文件系统副作用；非 macOS 在入口处直接失败关闭。
    if !cfg!(target_os = "macos") {
        return Err(MigrationError::UnsupportedPlatform);
    }
    let created = match fs::create_dir(path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = path.parent().ok_or(MigrationError::InvalidTarget)?;
            fs::create_dir_all(parent).map_err(|_| MigrationError::InvalidTarget)?;
            match fs::create_dir(path) {
                Ok(()) => true,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
                Err(_) => return Err(MigrationError::InvalidTarget),
            }
        }
        Err(_) => return Err(MigrationError::InvalidTarget),
    };
    let identity =
        platform_fs::verify_ordinary_directory(path).map_err(|_| MigrationError::InvalidTarget)?;
    Ok(PreparedDirectory { identity, created })
}

#[cfg_attr(not(test), allow(dead_code))]
fn read_temp_resource(directory: &Path, file_name: &str) -> Result<Vec<u8>, MigrationError> {
    let path = directory.join(file_name);
    platform_fs::verify_ordinary_file(&path).map_err(|_| MigrationError::Io)?;
    read_ordinary_file(&path)
}

#[cfg_attr(not(test), allow(dead_code))]
fn read_ordinary_file(path: &Path) -> Result<Vec<u8>, MigrationError> {
    let identity = platform_fs::verify_ordinary_file(path).map_err(|_| MigrationError::Io)?;
    let file = fs::File::open(path).map_err(|_| MigrationError::Io)?;
    let metadata = file.metadata().map_err(|_| MigrationError::Io)?;
    if !metadata.is_file() || metadata.len() > MAX_RESOURCE_BYTES as u64 {
        return Err(MigrationError::BudgetExceeded);
    }
    #[cfg(target_os = "macos")]
    if metadata.dev() != identity.dev || metadata.ino() != identity.ino {
        return Err(MigrationError::StaleResourceSet);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(
            usize::try_from(metadata.len()).map_err(|_| MigrationError::BudgetExceeded)?,
        )
        .map_err(|_| MigrationError::BudgetExceeded)?;
    let mut reader = file.take(MAX_RESOURCE_BYTES as u64 + 1);
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let read = reader.read(&mut chunk).map_err(|_| MigrationError::Io)?;
        if read == 0 {
            break;
        }
        if bytes
            .len()
            .checked_add(read)
            .is_none_or(|len| len > MAX_RESOURCE_BYTES)
        {
            return Err(MigrationError::BudgetExceeded);
        }
        bytes
            .try_reserve_exact(read)
            .map_err(|_| MigrationError::BudgetExceeded)?;
        bytes.extend_from_slice(&chunk[..read]);
    }
    if platform_fs::verify_ordinary_file(path).map_err(|_| MigrationError::Io)? != identity {
        return Err(MigrationError::StaleResourceSet);
    }
    Ok(bytes)
}

#[cfg_attr(not(test), allow(dead_code))]
fn charge_bytes(current: u64, length: usize) -> Result<u64, MigrationError> {
    if length > MAX_RESOURCE_BYTES {
        return Err(MigrationError::BudgetExceeded);
    }
    let length = u64::try_from(length).map_err(|_| MigrationError::BudgetExceeded)?;
    let total = current
        .checked_add(length)
        .ok_or(MigrationError::BudgetExceeded)?;
    if total > MAX_GENERATION_RESOURCE_BYTES as u64 {
        return Err(MigrationError::BudgetExceeded);
    }
    Ok(total)
}

#[cfg_attr(not(test), allow(dead_code))]
fn check_cancelled(cancellation: &Cancellation) -> Result<(), MigrationError> {
    if cancellation.is_cancelled() {
        Err(MigrationError::Cancelled)
    } else {
        Ok(())
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn asset_stem(display_name: &str, resource: u64) -> String {
    let stem = display_name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(display_name);
    let sanitized: String = stem
        .chars()
        .map(|ch| {
            if ch == '/' || ch == '\\' || ch.is_control() {
                '_'
            } else {
                ch
            }
        })
        .collect();
    if sanitized.is_empty() {
        format!("image-{resource:016x}")
    } else {
        sanitized
    }
}

/// 选择不冲突的文件名并复制；已存在且字节相同则直接复用。
#[cfg_attr(not(test), allow(dead_code))]
fn place_asset(
    directory: &Path,
    stem: &str,
    extension: &str,
    bytes: &[u8],
    created: &mut Vec<(PathBuf, FileIdentity)>,
) -> Result<(String, bool), MigrationError> {
    for suffix in 0..1000_u32 {
        let file_name = if suffix == 0 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem}-{suffix}.{extension}")
        };
        let target = directory.join(&file_name);
        match fs::symlink_metadata(&target) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    continue;
                }
                if metadata.len() != bytes.len() as u64 {
                    continue;
                }
                let existing = read_ordinary_file(&target)?;
                if existing == bytes {
                    return Ok((file_name, false));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match write_asset(directory, &target, bytes, created) {
                    Ok(()) => return Ok((file_name, true)),
                    Err(FsError::AlreadyExists) => {
                        if read_ordinary_file(&target).ok().as_deref() == Some(bytes) {
                            return Ok((file_name, false));
                        }
                    }
                    Err(_) => return Err(MigrationError::Io),
                }
            }
            Err(_) => return Err(MigrationError::Io),
        }
    }
    Err(MigrationError::NameExhausted)
}

#[cfg_attr(not(test), allow(dead_code))]
fn write_asset(
    directory: &Path,
    target: &Path,
    bytes: &[u8],
    created: &mut Vec<(PathBuf, FileIdentity)>,
) -> Result<(), FsError> {
    let staged = platform_fs::create_staging(directory, ".aline-asset", bytes)?;
    let staged_identity = staged.identity();
    let published = platform_fs::publish_staged_new(&staged, target);
    // 创建硬链接后仍可能在目录同步阶段失败；回撤按实际出现的文件身份结算。
    if published.is_ok()
        || platform_fs::file_identity(target).is_ok_and(|identity| identity == staged_identity)
    {
        created.push((target.to_path_buf(), staged_identity));
    }
    let _ = platform_fs::discard_staging(staged);
    published.map(|_| ())
}

fn rollback_assets(directory: &Path, created: &[(PathBuf, FileIdentity)], remove_empty_dir: bool) {
    for (path, identity) in created {
        if platform_fs::file_identity(path).is_ok_and(|current| current == *identity) {
            let _ = fs::remove_file(path);
        }
    }
    // 仅本次新建且已空的目录可删除；既有或非空目录保持原状，失败只留残留。
    if remove_empty_dir && fs::remove_dir(directory).is_ok() {
        if let Some(parent) = directory.parent() {
            let _ = platform_fs::sync_directory(parent);
        }
        return;
    }
    let _ = platform_fs::sync_directory(directory);
}

#[cfg_attr(not(test), allow(dead_code))]
fn reference_text(settings: &ImageSettings, target_dir: &Path, file_name: &str) -> String {
    match &settings.directory {
        ImageDirectory::Relative(dir) => {
            let mut path: PathBuf = Path::new(dir)
                .components()
                .filter(|part| *part != Component::CurDir)
                .collect();
            path.push(file_name);
            format!("./{}", encode_destination_path(&path))
        }
        ImageDirectory::Absolute(_) => {
            let path = target_dir.join(file_name);
            format!("<{}>", encode_destination_path(&path))
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn encode_destination_path(path: &Path) -> String {
    use std::fmt::Write as _;
    let value = path.to_string_lossy();
    let mut encoded = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch == std::path::MAIN_SEPARATOR {
            encoded.push('/');
        } else if ch.is_whitespace()
            || ch.is_control()
            || matches!(
                ch,
                '(' | ')' | '<' | '>' | '#' | '%' | '&' | '\\' | '?' | '"'
            )
        {
            let mut buffer = [0; 4];
            for byte in ch.encode_utf8(&mut buffer).bytes() {
                let _ = write!(encoded, "%{byte:02X}");
            }
        } else {
            encoded.push(ch);
        }
    }
    encoded
}

#[cfg_attr(not(test), allow(dead_code))]
fn valid_asset_segments(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

#[cfg_attr(not(test), allow(dead_code))]
fn acceptable_asset_token(token: &str) -> bool {
    !token.is_empty()
        && !token
            .chars()
            .any(|ch| ch.is_whitespace() || ch == '<' || ch == '>' || ch.is_control())
}

#[cfg_attr(not(test), allow(dead_code))]
fn is_ordinary_file(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) => !metadata.file_type().is_symlink() && metadata.is_file(),
        Err(_) => false,
    }
}
