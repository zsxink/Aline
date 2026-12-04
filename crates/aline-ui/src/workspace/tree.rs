//! 工作区文件树模型：根、目录展开、刷新、筛选与选中。
//!
//! 扫描是调用方驱动的异步步骤；模型只接受带代次的扫描结果，并丢弃换根或
//! 刷新之前的迟到结果。模型不打开或解码文件，不渲染 UI。

use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::document::CaseSensitivity;

use super::move_plan::rebase_path;

/// 目录扫描代次；同一目录只接受最近一次请求的结果。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ScanGeneration(u64);

impl ScanGeneration {
    /// 返回代次数值，便于日志与测试断言。
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// 文件树条目的类别；目录与默认显示的文件类型由扫描时确定。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TreeEntryKind {
    /// 目录。
    Directory,
    /// Markdown 文件（扩展名 `md`，大小写不敏感）。
    Markdown,
    /// 默认预览的图片文件。
    Image,
    /// 其它文件，仅在“显示其他文件”开启时出现在树中。
    Other,
}

impl TreeEntryKind {
    /// 是否为目录。
    pub const fn is_directory(self) -> bool {
        matches!(self, Self::Directory)
    }

    /// 是否为图片。
    pub const fn is_image(self) -> bool {
        matches!(self, Self::Image)
    }

    /// 默认筛选下是否显示；目录、Markdown 与图片默认显示。
    pub const fn shown_by_default(self) -> bool {
        !matches!(self, Self::Other)
    }
}

/// 文件树中的一个直接子条目。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeEntry {
    path: PathBuf,
    name: String,
    kind: TreeEntryKind,
}

impl TreeEntry {
    /// 由路径与类别构造条目；没有文件名分量的路径不构成条目。
    pub fn new(path: PathBuf, kind: TreeEntryKind) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().into_owned();
        Some(Self { path, name, kind })
    }

    /// 条目的绝对路径（由扫描结果提供）。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 用于显示的单个文件名。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 条目类别。
    pub const fn kind(&self) -> TreeEntryKind {
        self.kind
    }
}

/// 目录扫描失败分类；调用方据此区分空目录与读取失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TreeScanError {
    /// 没有读取权限。
    PermissionDenied,
    /// 目录不存在。
    NotFound,
    /// 其它 I/O 失败。
    Io(io::ErrorKind),
}

impl fmt::Display for TreeScanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PermissionDenied => formatter.write_str("目录无权读取"),
            Self::NotFound => formatter.write_str("目录不存在"),
            Self::Io(kind) => write!(formatter, "目录读取失败: {kind:?}"),
        }
    }
}

impl Error for TreeScanError {}

/// 一次目录扫描请求；结果必须原样带回才能被模型接受。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScanRequest {
    generation: ScanGeneration,
    directory: PathBuf,
}

impl ScanRequest {
    /// 本次扫描的代次。
    pub const fn generation(&self) -> ScanGeneration {
        self.generation
    }

    /// 要扫描的目录。
    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

/// 目录子项排序与批量展开/收起的目标动作。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BulkAction {
    /// 展开全部已知目录。
    Expand,
    /// 收起全部目录。
    Collapse,
}

/// 树中单个目录的可见状态；`Loading` 与 `Unknown` 需要调用方渲染不同提示。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DirectoryState {
    /// 尚未请求过扫描。
    Unknown,
    /// 已有扫描请求但结果未回。
    Loading,
    /// 扫描完成；`total` 为全部条目，`visible` 为当前筛选后条目。
    Ready {
        /// 当前筛选下可见的条目数。
        visible: usize,
        /// 扫描得到的全部条目数。
        total: usize,
    },
    /// 扫描失败。
    Failed(TreeScanError),
}

#[derive(Clone, Debug)]
enum RecordedState {
    Ready(Vec<TreeEntry>),
    Failed(TreeScanError),
}

#[derive(Clone, Debug)]
struct DirectoryRecord {
    directory: PathBuf,
    state: RecordedState,
}

/// 工作区文件树模型；不持有文档、预览或 UI 状态。
#[derive(Debug, Default)]
pub struct WorkspaceTree {
    root: Option<PathBuf>,
    show_other_files: bool,
    next_generation: u64,
    records: Vec<DirectoryRecord>,
    pending: Vec<ScanRequest>,
    expanded: Vec<PathBuf>,
    selection: Option<PathBuf>,
}

impl WorkspaceTree {
    /// 创建未打开工作区的空树。
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前根；`None` 表示未打开工作区。
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// 更换或关闭工作区；返回新根的扫描请求。
    ///
    /// 换根会清空旧记录、展开状态、选中和未完成请求，旧扫描结果即使迟到也
    /// 无法写回。
    pub fn set_root(&mut self, root: Option<PathBuf>) -> Option<ScanRequest> {
        self.records.clear();
        self.pending.clear();
        self.expanded.clear();
        self.selection = None;
        self.root = root;
        let directory = self.root.clone()?;
        Some(self.begin_scan(directory))
    }

    /// 移动发布成功后重绑根、展开状态与选区。
    ///
    /// 所有缓存记录与未完成扫描失效（返回新根的扫描请求）；根、展开项与
    /// 选区位于移动范围内时改到新位置，否则保持不变。移动可能涉及任意窗口
    /// 的树，因此调用方对每棵树都执行本方法。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn rebase_after_move(
        &mut self,
        source: &Path,
        destination: &Path,
        case: CaseSensitivity,
    ) -> Option<ScanRequest> {
        let root = std::mem::take(&mut self.root)
            .map(|root| rebase_path(&root, source, destination, case).unwrap_or(root));
        let within = |path: &Path| root.as_ref().is_some_and(|root| path.starts_with(root));
        let expanded: Vec<PathBuf> = std::mem::take(&mut self.expanded)
            .into_iter()
            .filter_map(|path| {
                let path = rebase_path(&path, source, destination, case).unwrap_or(path);
                within(&path).then_some(path)
            })
            .collect();
        let selection = std::mem::take(&mut self.selection)
            .map(|path| rebase_path(&path, source, destination, case).unwrap_or(path))
            .filter(|path| within(path));
        self.records.clear();
        self.pending.clear();
        self.expanded = expanded;
        self.selection = selection;
        self.root = root;
        let directory = self.root.clone()?;
        Some(self.begin_scan(directory))
    }

    /// 请求刷新某个目录；目录必须位于当前根之下。
    pub fn request_scan(&mut self, directory: PathBuf) -> Option<ScanRequest> {
        if !self.is_in_workspace(&directory) {
            return None;
        }
        Some(self.begin_scan(directory))
    }

    /// 应用扫描结果；只有仍处于待处理状态的请求会被接受。
    ///
    /// 返回 `false` 表示结果已过期（换根或同目录刷新后到达），调用方应丢弃。
    pub fn apply_scan(
        &mut self,
        request: ScanRequest,
        result: Result<Vec<TreeEntry>, TreeScanError>,
    ) -> bool {
        let Some(index) = self.pending.iter().position(|pending| *pending == request) else {
            return false;
        };
        self.pending.remove(index);
        let directory = request.directory;
        let state = match result {
            Ok(entries) => RecordedState::Ready(
                entries
                    .into_iter()
                    .filter(|entry| entry.path.parent() == Some(directory.as_path()))
                    .collect(),
            ),
            Err(error) => RecordedState::Failed(error),
        };
        if let Some(record) = self
            .records
            .iter_mut()
            .find(|record| record.directory == directory)
        {
            record.state = state;
        } else {
            self.records.push(DirectoryRecord { directory, state });
        }
        true
    }

    /// 展开一个已知目录；未加载过时返回扫描请求，已缓存时返回 `None`。
    pub fn expand(&mut self, directory: &Path) -> Option<ScanRequest> {
        if !self.is_in_workspace(directory) || !self.is_known_directory(directory) {
            return None;
        }
        let path = directory.to_path_buf();
        if self.expanded.iter().any(|item| item == &path) {
            return None;
        }
        self.expanded.push(path.clone());
        if self.records.iter().any(|record| record.directory == path)
            || self.pending.iter().any(|pending| pending.directory == path)
        {
            None
        } else {
            Some(self.begin_scan(path))
        }
    }

    /// 收起目录；已扫描的缓存保留，再次展开不重复扫描。
    pub fn collapse(&mut self, directory: &Path) {
        self.expanded.retain(|path| path != directory);
    }

    /// 目录是否处于展开状态。
    pub fn is_expanded(&self, directory: &Path) -> bool {
        self.expanded.iter().any(|path| path == directory)
    }

    /// 是否有目录处于展开状态。
    pub fn any_expanded(&self) -> bool {
        !self.expanded.is_empty()
    }

    /// 当前展开的目录快照；刷新按此逐个重扫，保持已展开层级的内容最新。
    pub fn expanded_directories(&self) -> Vec<PathBuf> {
        self.expanded.clone()
    }

    /// 树头批量按钮的当前动作：有展开项时收起，否则展开。
    pub fn bulk_action(&self) -> BulkAction {
        if self.any_expanded() {
            BulkAction::Collapse
        } else {
            BulkAction::Expand
        }
    }

    /// 展开所有已知目录，并为尚未加载的目录返回扫描请求。
    pub fn expand_all(&mut self) -> Vec<ScanRequest> {
        let directories: Vec<PathBuf> = self
            .records
            .iter()
            .filter_map(|record| match &record.state {
                RecordedState::Ready(entries) => Some(entries),
                RecordedState::Failed(_) => None,
            })
            .flatten()
            .filter(|entry| entry.kind.is_directory())
            .map(|entry| entry.path.clone())
            .collect();
        let mut requests = Vec::new();
        for directory in directories {
            if let Some(request) = self.expand(&directory) {
                requests.push(request);
            }
        }
        requests
    }

    /// 收起所有目录。
    pub fn collapse_all(&mut self) {
        self.expanded.clear();
    }

    /// 设置是否显示非默认扩展名的文件；不触发重新扫描。
    pub fn set_show_other_files(&mut self, show: bool) {
        self.show_other_files = show;
    }

    /// 是否显示其他文件。
    pub fn show_other_files(&self) -> bool {
        self.show_other_files
    }

    /// 某目录当前可见的直接子项：目录优先，其余按大小写不敏感名称排序。
    pub fn visible_children(&self, directory: &Path) -> Vec<&TreeEntry> {
        let Some(record) = self
            .records
            .iter()
            .find(|record| record.directory == directory)
        else {
            return Vec::new();
        };
        let RecordedState::Ready(entries) = &record.state else {
            return Vec::new();
        };
        let mut visible: Vec<&TreeEntry> = entries
            .iter()
            .filter(|entry| self.show_other_files || entry.kind.shown_by_default())
            .collect();
        visible.sort_by(|left, right| {
            right
                .kind
                .is_directory()
                .cmp(&left.kind.is_directory())
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
                .then_with(|| left.name.cmp(&right.name))
        });
        visible
    }

    /// 目录加载状态；用于区分未加载、加载中、空目录与读取失败。
    pub fn directory_state(&self, directory: &Path) -> DirectoryState {
        if let Some(record) = self
            .records
            .iter()
            .find(|record| record.directory == directory)
        {
            return match &record.state {
                RecordedState::Failed(error) => DirectoryState::Failed(*error),
                RecordedState::Ready(entries) => DirectoryState::Ready {
                    visible: entries
                        .iter()
                        .filter(|entry| self.show_other_files || entry.kind.shown_by_default())
                        .count(),
                    total: entries.len(),
                },
            };
        }
        if self
            .pending
            .iter()
            .any(|pending| pending.directory == directory)
        {
            DirectoryState::Loading
        } else {
            DirectoryState::Unknown
        }
    }

    /// 设置选中路径；只有位于当前根之下的路径会被接受。
    pub fn select(&mut self, path: Option<PathBuf>) {
        if let Some(path) = path {
            if self.is_in_workspace(&path) {
                self.selection = Some(path);
            }
            return;
        }
        self.selection = None;
    }

    /// 当前选中路径。
    pub fn selected(&self) -> Option<&Path> {
        self.selection.as_deref()
    }

    fn begin_scan(&mut self, directory: PathBuf) -> ScanRequest {
        self.next_generation = self.next_generation.saturating_add(1);
        let request = ScanRequest {
            generation: ScanGeneration(self.next_generation),
            directory: directory.clone(),
        };
        self.pending
            .retain(|pending| pending.directory != directory);
        self.pending.push(request.clone());
        request
    }

    fn is_in_workspace(&self, path: &Path) -> bool {
        self.root
            .as_ref()
            .is_some_and(|root| path.starts_with(root))
    }

    fn is_known_directory(&self, directory: &Path) -> bool {
        if self.root.as_deref() == Some(directory) {
            return true;
        }
        self.records.iter().any(|record| match &record.state {
            RecordedState::Ready(entries) => entries
                .iter()
                .any(|entry| entry.path == directory && entry.kind.is_directory()),
            RecordedState::Failed(_) => false,
        })
    }
}

/// 扫描一个目录的直接子项；目录内容不被解码或打开。
pub fn scan_directory(directory: &Path) -> Result<Vec<TreeEntry>, TreeScanError> {
    let read = fs::read_dir(directory).map_err(map_io_error)?;
    let mut entries = Vec::new();
    for entry in read {
        let entry = entry.map_err(map_io_error)?;
        let path = entry.path();
        let kind = match fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => TreeEntryKind::Directory,
            Ok(metadata) if metadata.is_file() => classify_name(&path),
            Ok(_) => TreeEntryKind::Other,
            // 断链或扫描期间消失的条目按其他文件列出，避免一次刷新失败。
            Err(_) => TreeEntryKind::Other,
        };
        if let Some(entry) = TreeEntry::new(path, kind) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

fn map_io_error(error: io::Error) -> TreeScanError {
    match error.kind() {
        io::ErrorKind::NotFound => TreeScanError::NotFound,
        io::ErrorKind::PermissionDenied => TreeScanError::PermissionDenied,
        kind => TreeScanError::Io(kind),
    }
}

fn classify_name(path: &Path) -> TreeEntryKind {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return TreeEntryKind::Other;
    };
    if extension.eq_ignore_ascii_case("md") {
        return TreeEntryKind::Markdown;
    }
    if ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"]
        .iter()
        .any(|allowed| extension.eq_ignore_ascii_case(allowed))
    {
        return TreeEntryKind::Image;
    }
    TreeEntryKind::Other
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{
        BulkAction, DirectoryState, TreeEntry, TreeEntryKind, TreeScanError, WorkspaceTree,
        scan_directory,
    };
    use crate::document::CaseSensitivity;

    fn entry(path: &str, kind: TreeEntryKind) -> Result<TreeEntry, Box<dyn Error>> {
        TreeEntry::new(PathBuf::from(path), kind)
            .ok_or_else(|| format!("缺少文件名: {path}").into())
    }

    fn names<'a>(entries: &[&'a TreeEntry]) -> Vec<&'a str> {
        entries.iter().map(|entry| entry.name()).collect()
    }

    fn loaded_tree(entries: Vec<TreeEntry>) -> Result<WorkspaceTree, Box<dyn Error>> {
        let mut tree = WorkspaceTree::new();
        let request = tree
            .set_root(Some(PathBuf::from("/root")))
            .ok_or("换根应产生扫描请求")?;
        assert!(tree.apply_scan(request, Ok(entries)));
        Ok(tree)
    }

    #[test]
    fn directories_sort_before_files_and_names_ignore_case() -> Result<(), Box<dyn Error>> {
        let tree = loaded_tree(vec![
            entry("/root/zeta.md", TreeEntryKind::Markdown)?,
            entry("/root/alpha", TreeEntryKind::Directory)?,
            entry("/root/Beta.md", TreeEntryKind::Markdown)?,
            entry("/root/delta", TreeEntryKind::Directory)?,
        ])?;
        let visible = tree.visible_children(Path::new("/root"));
        assert_eq!(names(&visible), ["alpha", "delta", "Beta.md", "zeta.md"]);
        Ok(())
    }

    #[test]
    fn default_filter_accepts_every_documented_extension_in_any_case() -> Result<(), Box<dyn Error>>
    {
        let mut entries = Vec::new();
        for name in [
            "a.md", "b.MD", "c.png", "d.PNG", "e.jpg", "f.JPEG", "g.gif", "h.Gif", "i.webp",
            "j.WEBP", "k.bmp", "l.svg",
        ] {
            let kind = super::classify_name(Path::new(name));
            entries.push(entry(&format!("/root/{name}"), kind)?);
        }
        entries.push(entry("/root/m.txt", TreeEntryKind::Other)?);
        entries.push(entry("/root/n.mdx", TreeEntryKind::Other)?);
        entries.push(entry("/root/o.markdown", TreeEntryKind::Other)?);
        entries.push(entry("/root/p.pngx", TreeEntryKind::Other)?);
        let tree = loaded_tree(entries)?;
        let visible = tree.visible_children(Path::new("/root"));
        assert_eq!(visible.len(), 12);
        assert!(
            visible
                .iter()
                .all(|entry| entry.kind() != TreeEntryKind::Other)
        );
        Ok(())
    }

    #[test]
    fn show_other_files_reveals_other_extensions_without_rescanning() -> Result<(), Box<dyn Error>>
    {
        let tree = loaded_tree(vec![
            entry("/root/note.md", TreeEntryKind::Markdown)?,
            entry("/root/data.txt", TreeEntryKind::Other)?,
        ])?;
        assert_eq!(tree.visible_children(Path::new("/root")).len(), 1);
        assert!(!tree.show_other_files());
        let mut tree = tree;
        tree.set_show_other_files(true);
        assert!(tree.show_other_files());
        let visible = tree.visible_children(Path::new("/root"));
        assert_eq!(names(&visible), ["data.txt", "note.md"]);
        Ok(())
    }

    #[test]
    fn empty_directory_and_filtered_empty_are_distinguishable() -> Result<(), Box<dyn Error>> {
        let empty = loaded_tree(Vec::new())?;
        match empty.directory_state(Path::new("/root")) {
            DirectoryState::Ready { visible, total } => {
                assert_eq!((visible, total), (0, 0));
            }
            other => return Err(format!("空目录状态不符: {other:?}").into()),
        }

        let filtered = loaded_tree(vec![entry("/root/data.txt", TreeEntryKind::Other)?])?;
        match filtered.directory_state(Path::new("/root")) {
            DirectoryState::Ready { visible, total } => {
                assert_eq!((visible, total), (0, 1));
            }
            other => return Err(format!("筛选空集状态不符: {other:?}").into()),
        }
        Ok(())
    }

    #[test]
    fn bulk_action_reports_collapse_when_any_directory_is_expanded() -> Result<(), Box<dyn Error>> {
        let mut tree = loaded_tree(vec![entry("/root/sub", TreeEntryKind::Directory)?])?;
        assert_eq!(tree.bulk_action(), BulkAction::Expand);
        assert!(tree.expand(Path::new("/root/sub")).is_some());
        assert_eq!(tree.bulk_action(), BulkAction::Collapse);
        tree.collapse(Path::new("/root/sub"));
        assert_eq!(tree.bulk_action(), BulkAction::Expand);
        Ok(())
    }

    #[test]
    fn is_expanded_tracks_each_directory_independently() -> Result<(), Box<dyn Error>> {
        let mut tree = loaded_tree(vec![
            entry("/root/alpha", TreeEntryKind::Directory)?,
            entry("/root/beta", TreeEntryKind::Directory)?,
        ])?;
        assert!(!tree.is_expanded(Path::new("/root/alpha")));
        assert!(tree.expand(Path::new("/root/alpha")).is_some());
        assert!(tree.is_expanded(Path::new("/root/alpha")));
        assert!(!tree.is_expanded(Path::new("/root/beta")));
        tree.collapse(Path::new("/root/alpha"));
        assert!(!tree.is_expanded(Path::new("/root/alpha")));
        Ok(())
    }

    #[test]
    fn expanded_directories_lists_each_open_directory() -> Result<(), Box<dyn Error>> {
        let mut tree = loaded_tree(vec![
            entry("/root/alpha", TreeEntryKind::Directory)?,
            entry("/root/beta", TreeEntryKind::Directory)?,
        ])?;
        assert!(tree.expanded_directories().is_empty());
        assert!(tree.expand(Path::new("/root/alpha")).is_some());
        assert!(tree.expand(Path::new("/root/beta")).is_some());
        assert_eq!(
            tree.expanded_directories(),
            [PathBuf::from("/root/alpha"), PathBuf::from("/root/beta")]
        );
        tree.collapse(Path::new("/root/alpha"));
        assert_eq!(tree.expanded_directories(), [PathBuf::from("/root/beta")]);
        tree.collapse_all();
        assert!(tree.expanded_directories().is_empty());
        Ok(())
    }

    #[test]
    fn expand_all_requests_each_unloaded_directory_once() -> Result<(), Box<dyn Error>> {
        let mut tree = loaded_tree(vec![
            entry("/root/alpha", TreeEntryKind::Directory)?,
            entry("/root/beta", TreeEntryKind::Directory)?,
            entry("/root/note.md", TreeEntryKind::Markdown)?,
        ])?;
        let requests = tree.expand_all();
        assert_eq!(requests.len(), 2);
        assert!(
            requests
                .iter()
                .all(|request| request.generation().value() > 0)
        );
        assert!(
            requests
                .iter()
                .all(|request| request.directory().parent() == Some(Path::new("/root")))
        );
        assert!(tree.any_expanded());
        assert!(tree.expand_all().is_empty());
        tree.collapse_all();
        assert!(!tree.any_expanded());
        Ok(())
    }

    #[test]
    fn changing_root_discards_late_scans_from_the_previous_root() -> Result<(), Box<dyn Error>> {
        let mut tree = WorkspaceTree::new();
        let first = tree
            .set_root(Some(PathBuf::from("/first")))
            .ok_or("首次换根应产生请求")?;
        let second = tree
            .set_root(Some(PathBuf::from("/second")))
            .ok_or("再次换根应产生请求")?;
        assert!(!tree.apply_scan(
            first,
            Ok(vec![entry("/first/stale.md", TreeEntryKind::Markdown)?])
        ));
        assert!(tree.apply_scan(
            second,
            Ok(vec![entry("/second/fresh.md", TreeEntryKind::Markdown)?])
        ));
        let visible = tree.visible_children(Path::new("/second"));
        assert_eq!(names(&visible), ["fresh.md"]);
        assert!(matches!(
            tree.directory_state(Path::new("/first")),
            DirectoryState::Unknown
        ));
        Ok(())
    }

    #[test]
    fn refresh_discards_the_older_result_for_the_same_directory() -> Result<(), Box<dyn Error>> {
        let mut tree = WorkspaceTree::new();
        let root = tree
            .set_root(Some(PathBuf::from("/root")))
            .ok_or("换根应产生请求")?;
        let older = tree
            .request_scan(PathBuf::from("/root"))
            .ok_or("应允许刷新")?;
        assert!(!tree.apply_scan(
            root,
            Ok(vec![entry("/root/old.md", TreeEntryKind::Markdown)?])
        ));
        assert!(tree.apply_scan(
            older,
            Ok(vec![entry("/root/new.md", TreeEntryKind::Markdown)?])
        ));
        let visible = tree.visible_children(Path::new("/root"));
        assert_eq!(names(&visible), ["new.md"]);
        Ok(())
    }

    #[test]
    fn closing_the_workspace_clears_root_expansion_and_selection() -> Result<(), Box<dyn Error>> {
        let mut tree = loaded_tree(vec![entry("/root/sub", TreeEntryKind::Directory)?])?;
        tree.select(Some(PathBuf::from("/root/sub")));
        assert_eq!(tree.selected(), Some(Path::new("/root/sub")));
        assert!(tree.expand(Path::new("/root/sub")).is_some());
        assert!(tree.set_root(None).is_none());
        assert_eq!(tree.root(), None);
        assert_eq!(tree.selected(), None);
        assert!(!tree.any_expanded());
        Ok(())
    }

    #[test]
    fn entries_outside_the_requested_directory_are_dropped() -> Result<(), Box<dyn Error>> {
        let tree = loaded_tree(vec![
            entry("/root/inside.md", TreeEntryKind::Markdown)?,
            entry("/root/nested/outside.md", TreeEntryKind::Markdown)?,
        ])?;
        let visible = tree.visible_children(Path::new("/root"));
        assert_eq!(names(&visible), ["inside.md"]);
        Ok(())
    }

    #[test]
    fn unknown_directories_report_the_filtered_state_without_loading() -> Result<(), Box<dyn Error>>
    {
        let tree = WorkspaceTree::new();
        assert!(matches!(
            tree.directory_state(Path::new("/root")),
            DirectoryState::Unknown
        ));
        Ok(())
    }

    // ---- 真实目录扫描：任务 5.1 的文件系统边界 ----

    #[cfg(unix)]
    use crate::workspace::test_support::TempWorkspace;

    #[cfg(unix)]
    #[test]
    fn scan_lists_directories_before_files_and_reads_all_whitelisted_extensions()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("scan")?;
        fs::create_dir(workspace.path().join("sub"))?;
        for name in ["note.md", "UPPER.MD", "pic.PNG", "doc.pdf"] {
            fs::write(workspace.path().join(name), b"x")?;
        }
        let entries = scan_directory(workspace.path()).map_err(|error| format!("{error:?}"))?;
        assert_eq!(entries.len(), 5);
        assert!(
            entries
                .iter()
                .any(|entry| entry.name() == "sub" && entry.kind() == TreeEntryKind::Directory)
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.name() == "UPPER.MD" && entry.kind() == TreeEntryKind::Markdown)
        );
        assert!(entries.iter().any(|entry| entry.name() == "pic.PNG"
            && entry.kind() == TreeEntryKind::Image
            && entry.kind().is_image()
            && entry.path() == workspace.path().join("pic.PNG")));
        assert!(
            entries
                .iter()
                .any(|entry| entry.name() == "doc.pdf" && entry.kind() == TreeEntryKind::Other)
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn corrupt_markdown_is_listed_without_decoding() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("corrupt")?;
        fs::write(workspace.path().join("broken.md"), [0xff, 0xfe, 0x00])?;
        let entries = scan_directory(workspace.path()).map_err(|error| format!("{error:?}"))?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind(), TreeEntryKind::Markdown);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_directory_reports_permission_denied() -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt;

        let workspace = TempWorkspace::create("permission")?;
        let locked = workspace.path().join("locked");
        fs::create_dir(&locked)?;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
        let result = scan_directory(&locked);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
        match result {
            Err(TreeScanError::PermissionDenied) => Ok(()),
            other => Err(format!("无权限目录应报拒绝，实际 {other:?}").into()),
        }
    }

    #[cfg(unix)]
    #[test]
    fn scan_reports_a_missing_root_instead_of_an_empty_tree() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("missing-root")?;
        match scan_directory(&workspace.path().join("absent")) {
            Err(TreeScanError::NotFound) => Ok(()),
            other => Err(format!("缺失目录应报不存在，实际 {other:?}").into()),
        }
    }

    #[test]
    fn rebase_after_move_rebinds_root_selection_and_expansion_and_discards_caches()
    -> Result<(), Box<dyn Error>> {
        let mut tree = WorkspaceTree::new();
        let request = tree
            .set_root(Some(PathBuf::from("/ws/project")))
            .ok_or("换根应产生扫描请求")?;
        assert!(tree.apply_scan(
            request,
            Ok(vec![
                entry("/ws/project/sub", TreeEntryKind::Directory)?,
                entry("/ws/project/a.md", TreeEntryKind::Markdown)?,
            ]),
        ));
        let stale = tree
            .expand(Path::new("/ws/project/sub"))
            .ok_or("展开子目录")?;
        tree.select(Some(PathBuf::from("/ws/project/a.md")));

        let request = tree
            .rebase_after_move(
                Path::new("/ws/project"),
                Path::new("/ws/archive/project"),
                CaseSensitivity::Sensitive,
            )
            .ok_or("重绑后应重扫新根")?;
        assert_eq!(tree.root(), Some(Path::new("/ws/archive/project")));
        assert_eq!(tree.selected(), Some(Path::new("/ws/archive/project/a.md")));
        assert!(tree.any_expanded(), "展开状态应随移动重绑");
        assert!(!tree.apply_scan(stale, Ok(Vec::new())), "旧扫描必须失效");
        assert!(
            tree.visible_children(Path::new("/ws/archive/project"))
                .is_empty(),
            "旧缓存不得残留"
        );
        assert!(tree.apply_scan(
            request,
            Ok(vec![entry(
                "/ws/archive/project/b.md",
                TreeEntryKind::Markdown
            )?]),
        ));
        assert_eq!(
            names(&tree.visible_children(Path::new("/ws/archive/project"))),
            vec!["b.md"]
        );
        Ok(())
    }

    #[test]
    fn rebase_after_move_keeps_paths_outside_the_move() -> Result<(), Box<dyn Error>> {
        let mut tree = WorkspaceTree::new();
        let request = tree
            .set_root(Some(PathBuf::from("/ws")))
            .ok_or("换根应产生扫描请求")?;
        assert!(tree.apply_scan(
            request,
            Ok(vec![
                entry("/ws/project", TreeEntryKind::Directory)?,
                entry("/ws/keep", TreeEntryKind::Directory)?,
            ]),
        ));
        assert!(tree.expand(Path::new("/ws/keep")).is_some());
        tree.select(Some(PathBuf::from("/ws/keep/x.md")));

        let request = tree
            .rebase_after_move(
                Path::new("/ws/project"),
                Path::new("/elsewhere/project"),
                CaseSensitivity::Sensitive,
            )
            .ok_or("根未移动也应重扫")?;
        assert_eq!(tree.root(), Some(Path::new("/ws")));
        assert_eq!(tree.selected(), Some(Path::new("/ws/keep/x.md")));
        assert!(tree.any_expanded());
        assert!(tree.apply_scan(request, Ok(Vec::new())));
        Ok(())
    }

    #[test]
    fn rebase_after_move_without_a_root_returns_no_request() {
        let mut tree = WorkspaceTree::new();
        assert!(
            tree.rebase_after_move(Path::new("/a"), Path::new("/b"), CaseSensitivity::Sensitive)
                .is_none()
        );
        assert_eq!(tree.root(), None);
    }
}
