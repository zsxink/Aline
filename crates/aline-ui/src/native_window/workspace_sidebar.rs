//! 工作区侧栏：文件树与大纲的视图状态，以及可测试的纯布局步骤。

mod path_actions;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aline_app_core::Translator;
use gpui::{
    AnyElement, ClipboardItem, Context, CursorStyle, Div, DragMoveEvent, EmptyView, Entity,
    FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Point, Role,
    ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*, px, rgb, rgba,
};

use super::geometry::{CANVAS_INSET, ContentMetrics, content_metrics};
use super::readonly_content::{TocEntry, outline_entries};
use super::text_field::{ChromeColors, TextField, TextFieldEvent};
use super::toolbar_icons::{icon, tooltip};
use super::{
    CloseWorkspace, Copy, Cut, NativeDocumentWindow, OpenFolder, OpenRequestSource, Paste,
    PastePlain, Redo, SelectAll, ShowFilesView, ShowOutlineView, ToggleSidebar, Undo, toast,
    tokens,
};
use crate::application::workspace_preferences_owner::WorkspacePreferencesGlobal;
use crate::workspace::{
    BulkAction, DirectoryState, FileActionError, ScanRequest, SidebarPreferences, SidebarView,
    TreeEntry, TreeEntryKind, TreeScanError, WorkspacePreferenceIssue,
    WorkspacePreferenceIssueReason, WorkspaceStartup, WorkspaceTree, copy_path_text,
    create_directory, create_file, duplicate_file, reveal_request, scan_directory,
};

// 与原型同义的内置路径，使用 24 单位画板，图标颜色由当前主题解析。
const CHEVRON_EXPANDED: &str = "M5 9L12 16L19 9";
const CHEVRON_COLLAPSED: &str = "M9 5L16 12L9 19";
const FOLDER: &str = "M3 6Q3 4 5 4H10L13 7H19Q21 7 21 9V18Q21 20 19 20H5Q3 20 3 18Z";
const FILE: &str = "M5 3H14L19 8V21H5ZM14 3V8H19";
const HEADER_NEW_FILE: &str = "M5 3H14L19 8V21H5ZM14 3V8H19M9 14H15M12 11V17";
const HEADER_NEW_FOLDER: &str = "M3 4H10L13 7H21V20H3ZM9 13H15M12 10V16";
const HEADER_REFRESH: &str = "M21 5V10H16M3 19V14H8M21 10A9 9 0 0 0 4 8M3 14A9 9 0 0 0 20 16";
const HEADER_EXPAND: &str = "M6 9L12 3L18 9M6 15L12 21L18 15";
const HEADER_COLLAPSE: &str = "M6 3L12 9L18 3M6 21L12 15L18 21";

/// 侧栏文案；键与两种语言的目录一致，构造期即校验。
#[derive(Clone)]
pub(super) struct SidebarCopy {
    pub(super) toggle: SharedString,
    pub(super) files: SharedString,
    pub(super) outline: SharedString,
    pub(super) files_view: SharedString,
    pub(super) outline_view: SharedString,
    pub(super) no_folder: SharedString,
    pub(super) open_folder: SharedString,
    pub(super) close_workspace: SharedString,
    pub(super) open_folder_prompt: SharedString,
    pub(super) new_file: SharedString,
    pub(super) new_folder: SharedString,
    pub(super) refresh: SharedString,
    pub(super) expand: SharedString,
    pub(super) collapse: SharedString,
    pub(super) resize: SharedString,
    pub(super) empty: SharedString,
    pub(super) filtered_empty: SharedString,
    pub(super) load_failed: SharedString,
    pub(super) loading: SharedString,
    pub(super) outline_no_document: SharedString,
    pub(super) outline_empty: SharedString,
    pub(super) outline_image: SharedString,
    pub(super) outline_truncated: SharedString,
    duplicate: SharedString,
    duplicate_suffix: SharedString,
    copy_file_path: SharedString,
    copy_folder_path: SharedString,
    copy_absolute_path: SharedString,
    reveal: SharedString,
    create_title_file: SharedString,
    create_title_folder: SharedString,
    create_name_label: SharedString,
    create_name_placeholder: SharedString,
    create_confirm: SharedString,
    create_cancel: SharedString,
    create_done: SharedString,
    duplicate_done: SharedString,
    copy_path_done: SharedString,
    error_no_path: SharedString,
    error_invalid_name: SharedString,
    error_outside_workspace: SharedString,
    error_missing_directory: SharedString,
    error_already_exists: SharedString,
    error_source_missing: SharedString,
    error_unsupported_entry: SharedString,
    error_permission_denied: SharedString,
    error_no_available_name: SharedString,
    error_io: SharedString,
    path_messages: [(&'static str, SharedString); path_actions::PATH_MESSAGE_KEYS.len()],
}

impl SidebarCopy {
    pub(super) fn new(translator: &Translator) -> Result<Self, String> {
        let text = |key| {
            translator
                .t(key)
                .map(SharedString::from)
                .map_err(|error| error.to_string())
        };
        let mut path_messages =
            path_actions::PATH_MESSAGE_KEYS.map(|key| (key, SharedString::default()));
        for (key, value) in &mut path_messages {
            *value = text(*key)?;
        }
        Ok(Self {
            path_messages,
            toggle: text("sidebar.toggle")?,
            files: text("sidebar.files")?,
            outline: text("sidebar.outline")?,
            files_view: text("sidebar.files_view")?,
            outline_view: text("sidebar.outline_view")?,
            no_folder: text("sidebar.no_folder")?,
            open_folder: text("sidebar.open_folder")?,
            close_workspace: text("sidebar.close_workspace")?,
            open_folder_prompt: text("sidebar.open_folder_prompt")?,
            new_file: text("sidebar.new_file")?,
            new_folder: text("sidebar.new_folder")?,
            refresh: text("sidebar.refresh")?,
            expand: text("sidebar.expand")?,
            collapse: text("sidebar.collapse")?,
            resize: text("sidebar.resize")?,
            empty: text("sidebar.empty")?,
            filtered_empty: text("sidebar.filtered_empty")?,
            load_failed: text("sidebar.load_failed")?,
            loading: text("sidebar.loading")?,
            outline_no_document: text("sidebar.outline_no_document")?,
            outline_empty: text("sidebar.outline_empty")?,
            outline_image: text("sidebar.outline_image")?,
            outline_truncated: text("sidebar.outline_truncated")?,
            duplicate: text("sidebar.duplicate")?,
            duplicate_suffix: text("sidebar.duplicate_suffix")?,
            copy_file_path: text("sidebar.copy_file_path")?,
            copy_folder_path: text("sidebar.copy_folder_path")?,
            copy_absolute_path: text("sidebar.copy_absolute_path")?,
            reveal: text("sidebar.reveal")?,
            create_title_file: text("sidebar.create_title_file")?,
            create_title_folder: text("sidebar.create_title_folder")?,
            create_name_label: text("sidebar.create_name_label")?,
            create_name_placeholder: text("sidebar.create_name_placeholder")?,
            create_confirm: text("sidebar.create_confirm")?,
            create_cancel: text("sidebar.create_cancel")?,
            create_done: text("sidebar.create_done")?,
            duplicate_done: text("sidebar.duplicate_done")?,
            copy_path_done: text("sidebar.copy_path_done")?,
            error_no_path: text("sidebar.error_no_path")?,
            error_invalid_name: text("sidebar.error_invalid_name")?,
            error_outside_workspace: text("sidebar.error_outside_workspace")?,
            error_missing_directory: text("sidebar.error_missing_directory")?,
            error_already_exists: text("sidebar.error_already_exists")?,
            error_source_missing: text("sidebar.error_source_missing")?,
            error_unsupported_entry: text("sidebar.error_unsupported_entry")?,
            error_permission_denied: text("sidebar.error_permission_denied")?,
            error_no_available_name: text("sidebar.error_no_available_name")?,
            error_io: text("sidebar.error_io")?,
        })
    }

    /// 把状态提示键解析为当前语言文案；未知键不显示。
    pub(super) fn message(&self, key: &str) -> Option<SharedString> {
        Some(match key {
            "sidebar.create_done" => self.create_done.clone(),
            "sidebar.duplicate_done" => self.duplicate_done.clone(),
            "sidebar.copy_path_done" => self.copy_path_done.clone(),
            "sidebar.error_no_path" => self.error_no_path.clone(),
            "sidebar.error_invalid_name" => self.error_invalid_name.clone(),
            "sidebar.error_outside_workspace" => self.error_outside_workspace.clone(),
            "sidebar.error_missing_directory" => self.error_missing_directory.clone(),
            "sidebar.error_already_exists" => self.error_already_exists.clone(),
            "sidebar.error_source_missing" => self.error_source_missing.clone(),
            "sidebar.error_unsupported_entry" => self.error_unsupported_entry.clone(),
            "sidebar.error_permission_denied" => self.error_permission_denied.clone(),
            "sidebar.error_no_available_name" => self.error_no_available_name.clone(),
            "sidebar.error_io" => self.error_io.clone(),
            _ => {
                return self
                    .path_messages
                    .iter()
                    .find(|(candidate, _)| *candidate == key)
                    .map(|(_, value)| value.clone());
            }
        })
    }
}

/// 侧栏拖拽允许存储的最小宽度（逻辑像素）。
pub(super) const SIDEBAR_MIN_WIDTH: f32 = 200.0;
/// 侧栏拖拽允许存储的最大宽度（逻辑像素）。
pub(super) const SIDEBAR_MAX_WIDTH: f32 = 480.0;
/// 侧栏展开时正文区域保留的最小宽度。
pub(super) const SIDEBAR_CONTENT_MIN_WIDTH: f32 = 320.0;

/// 拖拽得到的宽度写入偏好前的存储钳制。
pub(super) fn clamp_stored_width(width: f32) -> f32 {
    width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
}

/// 启动读取的侧栏偏好先按拖拽边界钳制，避免手改文件中的极端宽度直接上屏。
pub(super) fn startup_sidebar_preferences(sidebar: SidebarPreferences) -> SidebarPreferences {
    SidebarPreferences::new(
        sidebar.visible(),
        clamp_stored_width(sidebar.width()),
        sidebar.view(),
    )
}

/// 启动反馈键：失效根优先于其它字段诊断，避免空窗口只报字段错误。
pub(super) fn startup_feedback_key(issues: &[WorkspacePreferenceIssue]) -> Option<&'static str> {
    issues
        .iter()
        .find(|issue| issue.reason() == WorkspacePreferenceIssueReason::RootUnavailable)
        .or_else(|| issues.first())
        .map(|issue| issue.message_key())
}

/// 文件树目标菜单可执行的命令。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FileMenuAction {
    NewFile,
    NewFolder,
    Duplicate,
    CopyPath,
    CopyAbsolutePath,
    Reveal,
    Move,
    Rename,
    Trash,
}

/// 目标菜单面对的条目类别；根与空白区按文件夹处理。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FileMenuTargetKind {
    Folder,
    File,
}

/// 目标可用的菜单命令。没有工作区根时不提供任何文件动作。
pub(super) fn file_menu_actions(has_root: bool, target: FileMenuTargetKind) -> Vec<FileMenuAction> {
    if !has_root {
        return Vec::new();
    }
    match target {
        FileMenuTargetKind::Folder => vec![
            FileMenuAction::NewFile,
            FileMenuAction::NewFolder,
            FileMenuAction::CopyPath,
            FileMenuAction::Reveal,
        ],
        FileMenuTargetKind::File => vec![
            FileMenuAction::Duplicate,
            FileMenuAction::CopyPath,
            FileMenuAction::CopyAbsolutePath,
            FileMenuAction::Reveal,
        ],
    }
}

/// 新建文件/目录的目标目录：选中的目录、选中文件的父目录，否则工作区根。
pub(super) fn creation_directory(root: &Path, selected: Option<(&Path, TreeEntryKind)>) -> PathBuf {
    match selected {
        Some((path, TreeEntryKind::Directory)) => path.to_path_buf(),
        Some((path, _)) => path
            .parent()
            .map_or_else(|| root.to_path_buf(), Path::to_path_buf),
        None => root.to_path_buf(),
    }
}

/// 文件动作错误对应的侧栏提示键。
pub(super) fn file_action_feedback(error: FileActionError) -> &'static str {
    match error {
        FileActionError::NoPath => "sidebar.error_no_path",
        FileActionError::InvalidName => "sidebar.error_invalid_name",
        FileActionError::OutsideWorkspace => "sidebar.error_outside_workspace",
        FileActionError::MissingDirectory => "sidebar.error_missing_directory",
        FileActionError::AlreadyExists => "sidebar.error_already_exists",
        FileActionError::SourceMissing => "sidebar.error_source_missing",
        FileActionError::UnsupportedEntry => "sidebar.error_unsupported_entry",
        FileActionError::PermissionDenied => "sidebar.error_permission_denied",
        FileActionError::NoAvailableName => "sidebar.error_no_available_name",
        FileActionError::Io(_) => "sidebar.error_io",
    }
}

/// 复制路径文本：相对形式优先，越界时退回绝对路径；绝对形式始终为原路径。
pub(super) fn path_text(root: &Path, path: &Path, absolute: bool) -> String {
    if absolute {
        return path.to_string_lossy().into_owned();
    }
    let relative = path.strip_prefix(root).unwrap_or(path);
    if relative.as_os_str().is_empty() {
        return ".".to_owned();
    }
    relative.to_string_lossy().into_owned()
}

/// 渲染宽度：窗口变窄时让步于正文最小宽度，但不改写用户选择的存储值。
pub(super) fn effective_width(stored: f32, viewport: f32) -> f32 {
    stored.min((viewport - SIDEBAR_CONTENT_MIN_WIDTH).max(0.0))
}

/// 画布右侧始终留边，收起侧栏后左侧补相同留白。正文、图片与标签共用该宽度。
fn canvas_width(viewport: f32, sidebar: Option<f32>) -> f32 {
    (viewport - sidebar.unwrap_or(CANVAS_INSET) - CANVAS_INSET).max(0.)
}

/// 拖拽中的宽度：以按下时的宽度与指针横坐标为锚，再按存储边界钳制。
pub(super) fn dragged_width(start_width: f32, start_x: f32, current_x: f32) -> f32 {
    clamp_stored_width(start_width + (current_x - start_x))
}

/// 以可见边界为拖动起点。受限时向外拖或退回原位，不覆盖用户的宽窗偏好。
#[derive(Clone, Copy)]
struct ResizeAnchor {
    stored: f32,
    limit: f32,
    pointer: f32,
}

impl ResizeAnchor {
    fn new(stored: f32, viewport: f32, pointer: f32) -> Self {
        Self {
            stored,
            limit: effective_width(SIDEBAR_MAX_WIDTH, viewport),
            pointer,
        }
    }

    fn width_at(self, pointer: f32) -> f32 {
        if self.limit <= SIDEBAR_MIN_WIDTH || (self.stored >= self.limit && pointer >= self.pointer)
        {
            return self.stored;
        }
        dragged_width(self.stored.min(self.limit), self.pointer, pointer).min(self.limit)
    }
}

/// 活动标签是否需要同步树选中：目标须在当前根内，且与上次同步的（根，路径）不同。
///
/// 未命名标签与图片标签没有可定位的文档路径，调用方在取路径时即跳过。
pub(super) fn needs_selection_sync(
    synced: Option<(&Path, &Path)>,
    root: &Path,
    active: &Path,
) -> bool {
    if !active.starts_with(root) {
        return false;
    }
    !synced.is_some_and(|(synced_root, synced_path)| synced_root == root && synced_path == active)
}

/// 展开目录下方的状态提示；与真实条目分开渲染，不可点击打开。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DirectoryNotice {
    /// 扫描请求在途。
    Loading,
    /// 空目录。
    Empty,
    /// 有内容但当前筛选下为空。
    FilteredEmpty,
    /// 读取失败。
    Failed(TreeScanError),
}

/// 侧栏树的一行；展开状态已按目录解析，渲染层不再查询树模型。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SidebarRow {
    /// 条目绝对路径。
    pub path: PathBuf,
    /// 用于显示的单个文件名。
    pub name: String,
    /// 条目类别。
    pub kind: TreeEntryKind,
    /// 相对根子项的缩进层级；根的直接子项为 0。
    pub depth: usize,
    /// 目录是否展开；文件恒为 `false`。
    pub expanded: bool,
    /// 是否为当前树选中项。
    pub selected: bool,
    /// 展开目录的加载状态提示。
    pub notice: Option<DirectoryNotice>,
}

/// 把当前展开状态下的可见条目扁平化为按显示顺序排列的行。
pub(super) fn flatten_rows(tree: &WorkspaceTree) -> Vec<SidebarRow> {
    let Some(root) = tree.root() else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    append_children(tree, root, 0, &mut rows);
    rows
}

fn append_children(
    tree: &WorkspaceTree,
    directory: &Path,
    depth: usize,
    rows: &mut Vec<SidebarRow>,
) {
    let selected = tree.selected();
    for entry in tree.visible_children(directory) {
        let expanded = entry.kind().is_directory() && tree.is_expanded(entry.path());
        let notice = if expanded {
            notice_for(tree.directory_state(entry.path()))
        } else {
            None
        };
        rows.push(SidebarRow {
            path: entry.path().to_path_buf(),
            name: entry.name().to_owned(),
            kind: entry.kind(),
            depth,
            expanded,
            selected: selected == Some(entry.path()),
            notice,
        });
        if expanded && notice.is_none() {
            append_children(tree, entry.path(), depth + 1, rows);
        }
    }
}

/// 让目标路径在树中可见的下一步。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum RevealStep {
    /// 全部祖先已展开；目标行随扫描结果出现。
    Done,
    /// 已展开一个祖先，等待该目录的扫描结果后再继续。
    Scan(ScanRequest),
    /// 下一层祖先尚未扫描，等待在途结果后重试。
    Waiting,
    /// 目标不在当前根内，或目标就是根。
    OutOfWorkspace,
}

/// 逐层展开目标路径的祖先；每次最多产生一个扫描请求。
///
/// 深层祖先要等上层扫描回填后才可知，因此调用方在每次扫描应用后重跑本函数，
/// 直到 `Done` 或 `OutOfWorkspace`。
pub(super) fn reveal_step(tree: &mut WorkspaceTree, target: &Path) -> RevealStep {
    let Some(root) = tree.root() else {
        return RevealStep::OutOfWorkspace;
    };
    let Ok(relative) = target.strip_prefix(root) else {
        return RevealStep::OutOfWorkspace;
    };
    let Some(parent) = relative.parent() else {
        return RevealStep::OutOfWorkspace;
    };
    let mut directory = root.to_path_buf();
    for component in parent.components() {
        directory.push(component);
        if tree.is_expanded(&directory) {
            continue;
        }
        let request = tree.expand(&directory);
        // 展开失败说明该层目录尚未被上层扫描列出（或读取失败），等结果再试。
        if !tree.is_expanded(&directory) {
            return RevealStep::Waiting;
        }
        if let Some(request) = request {
            return RevealStep::Scan(request);
        }
    }
    RevealStep::Done
}

/// 目录左边缘与展开箭头对齐，按照原型每级缩进 13px。
pub(super) fn row_indent(depth: usize) -> f32 {
    5.0 + 13.0 * depth as f32
}

fn entry_indent(depth: usize, directory: bool) -> f32 {
    row_indent(depth) + if directory { 0.0 } else { 11.0 }
}

fn outline_indent(level: u8) -> f32 {
    16.0 + 12.0 * f32::from(level.saturating_sub(1))
}

/// 以光标所在章节标识当前标题。被截断的大纲无法判定末尾标题之后的章节。
fn active_heading(
    entries: &[TocEntry],
    truncated: bool,
    selection: aline_buffer::SelectionSpec,
) -> Option<usize> {
    let source_head = selection.head();
    if truncated && source_head >= entries.last()?.source.end {
        return None;
    }
    entries
        .iter()
        .rposition(|entry| entry.source.start <= source_head)
}

fn tree_icon_key(kind: TreeEntryKind, expanded: bool) -> &'static str {
    match kind {
        TreeEntryKind::Directory if expanded => "folderOpen",
        TreeEntryKind::Directory => "folderClosed",
        TreeEntryKind::Markdown => "markdownFile",
        TreeEntryKind::Image => "imageFile",
        TreeEntryKind::Other => "otherFile",
    }
}

fn entry_icon(directory: bool, filled: bool, color: u32) -> gpui::Svg {
    let shape = if filled {
        let data = if directory {
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><path d="M2 4H10L13 7H22V20H2Z"/></svg>"#
        } else {
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><path d="M5 3H13V9H19V21H5ZM15 3L19 7H15Z"/></svg>"#
        };
        gpui::svg().data(data.as_bytes())
    } else {
        icon(if directory { FOLDER } else { FILE })
    };
    shape.size(px(14.0)).flex_none().text_color(rgb(color))
}

/// 选中行在滚动容器直接子元素中的索引；根状态提示与目录提示各占一个位置。
pub(super) fn selection_child_index(rows: &[SidebarRow], root_notice: bool) -> Option<usize> {
    let mut index = usize::from(root_notice);
    for row in rows {
        if row.selected {
            return Some(index);
        }
        index += 1;
        if row.notice.is_some() {
            index += 1;
        }
    }
    None
}

/// 侧栏拖宽的拖拽载荷；空视图只用于让 GPUI 跟踪拖拽会话。
pub(super) struct SidebarResize;

/// 文件树目标菜单的目标；根与空白区等价。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum SidebarMenuTarget {
    Root,
    Entry { path: PathBuf, kind: TreeEntryKind },
}

impl SidebarMenuTarget {
    fn kind(&self) -> FileMenuTargetKind {
        match self {
            Self::Root
            | Self::Entry {
                kind: TreeEntryKind::Directory,
                ..
            } => FileMenuTargetKind::Folder,
            Self::Entry { .. } => FileMenuTargetKind::File,
        }
    }
}

/// 打开中的文件树目标菜单。
pub(super) struct SidebarFileMenu {
    target: SidebarMenuTarget,
    position: Point<Pixels>,
    actions: Vec<FileMenuAction>,
    active: Option<usize>,
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
}

/// 新建弹窗的条目类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CreateKind {
    File,
    Folder,
}

/// 新建文件/目录的命名弹窗。
pub(super) struct SidebarNameDialog {
    kind: CreateKind,
    directory: PathBuf,
    rename_source: Option<PathBuf>,
    field: Entity<TextField>,
    confirm_focus: FocusHandle,
    cancel_focus: FocusHandle,
    error: Option<&'static str>,
    return_focus: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

/// 在后台执行的文件动作；结果只用于刷新磁盘树，不直接插入行。
enum SidebarFileJob {
    CreateFile {
        root: PathBuf,
        directory: PathBuf,
        name: String,
    },
    CreateDirectory {
        root: PathBuf,
        directory: PathBuf,
        name: String,
    },
    Duplicate {
        root: PathBuf,
        source: PathBuf,
        suffix: String,
    },
}

impl SidebarFileJob {
    fn run(self) -> Result<PathBuf, FileActionError> {
        match self {
            Self::CreateFile {
                root,
                directory,
                name,
            } => create_file(&root, &directory, &name, b""),
            Self::CreateDirectory {
                root,
                directory,
                name,
            } => create_directory(&root, &directory, &name),
            Self::Duplicate {
                root,
                source,
                suffix,
            } => duplicate_file(&root, &source, &suffix),
        }
    }
}

/// 侧栏后台任务：文件动作属于瞬时 UI，回收站结算必须跨窗口完成。
#[derive(Default)]
struct SidebarTasks {
    /// 新建/重命名/复制等文件动作；侧栏子树清理时取消。
    file: Option<Task<()>>,
    /// 回收站结算在途；结算任务已 detach，清理侧栏不得取消。
    trash_settling: bool,
}

impl SidebarTasks {
    /// 清空随侧栏子树消失而取消的文件动作；回收站结算由结算函数负责清零。
    fn clear_transient(&mut self) {
        self.file = None;
    }

    /// 是否有文件动作或回收站结算占用。
    fn busy(&self) -> bool {
        self.file.is_some() || self.trash_settling
    }
}

/// 工作区侧栏的窗口内状态：偏好、树模型、扫描队列与交互状态。
pub(super) struct WorkspaceSidebar {
    preferences: SidebarPreferences,
    tree: WorkspaceTree,
    files_scroll: ScrollHandle,
    outline_scroll: ScrollHandle,
    files_focus: FocusHandle,
    /// 指针位于文件区（树头与列表）内；悬停即显示树头四项。
    pointer_inside: bool,
    /// 键盘焦点位于文件区子树内；聚焦同样显示树头四项。
    focus_inside: bool,
    expanding_all: bool,
    reveal: Option<PathBuf>,
    scan_queue: VecDeque<ScanRequest>,
    scan_task: Option<Task<()>>,
    resize_anchor: Option<ResizeAnchor>,
    synced: Option<(PathBuf, PathBuf)>,
    scroll_to_selection: bool,
    menu: Option<SidebarFileMenu>,
    name_dialog: Option<SidebarNameDialog>,
    feedback: Option<&'static str>,
    tasks: SidebarTasks,
    path_prompt: Option<Task<()>>,
    _focus_subscriptions: Vec<Subscription>,
}

impl WorkspaceSidebar {
    pub(super) fn new(files_focus: FocusHandle, focus_subscriptions: Vec<Subscription>) -> Self {
        Self {
            preferences: SidebarPreferences::default(),
            tree: WorkspaceTree::new(),
            files_scroll: ScrollHandle::new(),
            outline_scroll: ScrollHandle::new(),
            files_focus,
            pointer_inside: false,
            focus_inside: false,
            expanding_all: false,
            reveal: None,
            scan_queue: VecDeque::new(),
            scan_task: None,
            resize_anchor: None,
            synced: None,
            scroll_to_selection: false,
            menu: None,
            name_dialog: None,
            feedback: None,
            tasks: SidebarTasks::default(),
            path_prompt: None,
            _focus_subscriptions: focus_subscriptions,
        }
    }

    /// 侧栏子树移除或换根时清掉可取消的瞬时操作状态；回收站结算不受影响。
    fn clear_transient_actions(&mut self) {
        self.menu = None;
        self.name_dialog = None;
        self.feedback = None;
        self.tasks.clear_transient();
    }

    /// 侧栏当前是否可见。
    pub(super) fn visible(&self) -> bool {
        self.preferences.visible()
    }

    /// 悬停或键盘焦点进入文件区时显示树头四项。
    pub(super) const fn actions_visible(&self) -> bool {
        self.pointer_inside || self.focus_inside
    }

    /// 指针进入/离开文件区；仅在状态变化时重绘。
    pub(super) fn set_pointer_inside(
        &mut self,
        inside: bool,
        cx: &mut Context<NativeDocumentWindow>,
    ) {
        if self.pointer_inside != inside {
            self.pointer_inside = inside;
            cx.notify();
        }
    }

    /// 键盘焦点进入/离开文件区子树；仅在状态变化时重绘。
    pub(super) fn set_focus_inside(
        &mut self,
        inside: bool,
        cx: &mut Context<NativeDocumentWindow>,
    ) {
        if self.focus_inside != inside {
            self.focus_inside = inside;
            cx.notify();
        }
    }

    /// 子树被移除时复位两种进入状态（移除不会补发指针/焦点离开事件）。
    pub(super) fn clear_actions_reveal(&mut self) {
        self.pointer_inside = false;
        self.focus_inside = false;
    }
}

fn notice_for(state: DirectoryState) -> Option<DirectoryNotice> {
    match state {
        DirectoryState::Loading => Some(DirectoryNotice::Loading),
        DirectoryState::Failed(error) => Some(DirectoryNotice::Failed(error)),
        DirectoryState::Ready {
            visible: 0,
            total: 0,
        } => Some(DirectoryNotice::Empty),
        DirectoryState::Ready { visible: 0, total } if total > 0 => {
            Some(DirectoryNotice::FilteredEmpty)
        }
        _ => None,
    }
}

impl NativeDocumentWindow {
    /// 侧栏提示写入口：结果类进底部浮层，其余留在侧栏反馈行。
    ///
    /// 侧栏反馈行是粘性的，承载失败与需要用户处理的信息；操作完成结果由
    /// 浮层承载，写入时清掉反馈行，避免同一条结果在两处重复出现。
    fn publish_sidebar_feedback(&mut self, key: &'static str, cx: &mut Context<Self>) {
        match toast::carrier(key) {
            toast::Carrier::Toast => {
                self.publish_sidebar_feedback_opt(None, cx);
                self.publish_feedback(key, cx);
            }
            toast::Carrier::Banner => {
                self.publish_sidebar_feedback(key, cx);
                cx.notify();
            }
        }
    }

    /// 侧栏提示写入口：可空键；`None` 表示清掉侧栏反馈行。
    pub(super) fn publish_sidebar_feedback_opt(
        &mut self,
        key: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        match key {
            Some(key) => self.publish_sidebar_feedback(key, cx),
            None => {
                self.publish_sidebar_feedback_opt(None, cx);
                cx.notify();
            }
        }
    }

    /// 工具栏侧栏开关；与菜单动作共用同一显隐状态。
    pub(super) fn toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let visible = self.sidebar.preferences.visible();
        self.set_sidebar_visible(!visible, window, cx);
    }

    /// 显示或隐藏侧栏；隐藏时把仍停在文件区的焦点归还编辑器。
    fn set_sidebar_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.sidebar.preferences;
        if current.visible() == visible {
            return;
        }
        self.sidebar.preferences =
            SidebarPreferences::new(visible, current.width(), current.view());
        self.record_workspace_sidebar(cx);
        if !visible {
            // 侧栏子树被移除后不会补发焦点/指针离开事件，树头显隐状态在此复位。
            self.sidebar.clear_actions_reveal();
            self.sidebar.clear_transient_actions();
            if self.sidebar.files_focus.contains_focused(window, cx) {
                self.focus.focus(window, cx);
            }
        }
        self.sync_sidebar_active_document(window, cx);
        cx.notify();
    }

    pub(super) fn show_files_view(
        &mut self,
        _: &ShowFilesView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_sidebar_view(SidebarView::Files, window, cx);
        self.set_sidebar_visible(true, window, cx);
    }

    pub(super) fn show_outline_view(
        &mut self,
        _: &ShowOutlineView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_sidebar_view(SidebarView::Outline, window, cx);
        self.set_sidebar_visible(true, window, cx);
    }

    /// 切换文件/大纲视图；离开文件视图时释放文件区焦点与树头显隐。
    fn set_sidebar_view(&mut self, view: SidebarView, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.sidebar.preferences;
        if current.view() != view {
            self.sidebar.preferences =
                SidebarPreferences::new(current.visible(), current.width(), view);
            self.record_workspace_sidebar(cx);
        }
        if view == SidebarView::Outline {
            self.sidebar.clear_actions_reveal();
            self.sidebar.clear_transient_actions();
            if self.sidebar.files_focus.contains_focused(window, cx) {
                self.focus.focus(window, cx);
            }
        }
        self.sync_sidebar_active_document(window, cx);
        cx.notify();
    }

    /// 扣除侧栏和画布留边后的文档区域宽度。
    pub(super) fn content_area_width(&self, viewport_width: f32) -> f32 {
        let sidebar = self
            .sidebar
            .preferences
            .visible()
            .then(|| effective_width(self.sidebar.preferences.width(), viewport_width));
        canvas_width(viewport_width, sidebar)
    }

    /// 阅读面布局参数：窗口宽度决定留白档位，正文区宽度决定实际列宽。
    pub(super) fn reader_metrics(&self, window: &Window) -> ContentMetrics {
        let viewport_width = f32::from(window.viewport_size().width);
        content_metrics(viewport_width, self.content_area_width(viewport_width))
    }

    /// 活动标签变化时在文件树中定位：选中、逐层展开祖先并滚动到该行。
    ///
    /// 只在文件视图可见时运行；图片标签按图片路径参与定位。
    pub(super) fn sync_sidebar_active_document(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sidebar.preferences.visible()
            || self.sidebar.preferences.view() != SidebarView::Files
        {
            return;
        }
        let Some(root) = self.sidebar.tree.root().map(Path::to_path_buf) else {
            return;
        };
        let active = self
            .state
            .active_document_path()
            .map(Path::to_path_buf)
            .or_else(|| {
                self.active_image_tab()
                    .and_then(|tab| self.state.image_tab_path(tab))
                    .map(Path::to_path_buf)
            });
        let Some(active) = active else {
            return;
        };
        if !needs_selection_sync(
            self.sidebar
                .synced
                .as_ref()
                .map(|(synced_root, synced_path)| (synced_root.as_path(), synced_path.as_path())),
            &root,
            &active,
        ) {
            return;
        }
        self.sidebar.tree.select(Some(active.clone()));
        self.sidebar.synced = Some((root, active.clone()));
        self.sidebar.reveal = Some(active);
        self.drive_sidebar_reveal();
        self.pump_sidebar_scans(window, cx);
    }

    /// 推进一次揭示：展开一个祖先并排队扫描，或完成后请求滚动到选中行。
    fn drive_sidebar_reveal(&mut self) {
        let Some(target) = self.sidebar.reveal.clone() else {
            return;
        };
        match reveal_step(&mut self.sidebar.tree, &target) {
            RevealStep::Done => {
                self.sidebar.reveal = None;
                self.sidebar.scroll_to_selection = true;
            }
            RevealStep::Scan(request) => self.sidebar.scan_queue.push_back(request),
            RevealStep::Waiting => {
                // 扫描全部结束仍无法展开祖先：目标不可达（父目录读取失败或不存在）。
                if self.sidebar_scans_idle() {
                    self.sidebar.reveal = None;
                }
            }
            RevealStep::OutOfWorkspace => self.sidebar.reveal = None,
        }
    }

    fn sidebar_scans_idle(&self) -> bool {
        self.sidebar.scan_task.is_none() && self.sidebar.scan_queue.is_empty()
    }

    /// 串行驱动目录扫描：同一时刻只有一个后台扫描，结果按请求原样回投。
    fn pump_sidebar_scans(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.scan_task.is_some() {
            return;
        }
        let Some(request) = self.sidebar.scan_queue.pop_front() else {
            // 队列清空即批量展开结束；此后刷新不再自动展开新发现的目录。
            self.sidebar.expanding_all = false;
            return;
        };
        let directory = request.directory().to_path_buf();
        let work = cx.background_executor().spawn(async move {
            let result = scan_directory(&directory);
            (request, result)
        });
        self.sidebar.scan_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let (request, result) = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.sidebar.scan_task = None;
                this.apply_sidebar_scan(request, result, window, cx);
            });
        }));
    }

    fn apply_sidebar_scan(
        &mut self,
        request: ScanRequest,
        result: Result<Vec<TreeEntry>, TreeScanError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.tree.apply_scan(request, result) {
            self.advance_sidebar_after_scan();
        }
        self.pump_sidebar_scans(window, cx);
        cx.notify();
    }

    /// 扫描落地后继续批量展开与揭示；两者都可能追加下一批请求。
    fn advance_sidebar_after_scan(&mut self) {
        if self.sidebar.expanding_all {
            for request in self.sidebar.tree.expand_all() {
                self.sidebar.scan_queue.push_back(request);
            }
        }
        self.drive_sidebar_reveal();
    }

    /// 刷新根与全部已展开目录，保持已展开层级的内容最新。
    fn refresh_sidebar_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.sidebar.tree.root().map(Path::to_path_buf) else {
            return;
        };
        let mut directories = vec![root];
        directories.extend(self.sidebar.tree.expanded_directories());
        for directory in directories {
            if let Some(request) = self.sidebar.tree.request_scan(directory) {
                self.sidebar.scan_queue.push_back(request);
            }
        }
        self.pump_sidebar_scans(window, cx);
        cx.notify();
    }

    /// 树头批量按钮：全部收起，或展开所有已知子文件夹（根保持原状态）。
    fn sidebar_bulk_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.tree.root().is_none() {
            return;
        }
        match self.sidebar.tree.bulk_action() {
            BulkAction::Expand => {
                self.sidebar.expanding_all = true;
                for request in self.sidebar.tree.expand_all() {
                    self.sidebar.scan_queue.push_back(request);
                }
                self.pump_sidebar_scans(window, cx);
            }
            BulkAction::Collapse => {
                self.sidebar.expanding_all = false;
                self.sidebar.tree.collapse_all();
            }
        }
        cx.notify();
    }

    fn toggle_sidebar_directory(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.tree.is_expanded(path) {
            self.sidebar.tree.collapse(path);
        } else if let Some(request) = self.sidebar.tree.expand(path) {
            self.sidebar.scan_queue.push_back(request);
        }
        self.pump_sidebar_scans(window, cx);
        cx.notify();
    }

    /// 树行激活：目录切换展开，文件打开或定位到对应标签。
    fn activate_sidebar_row(
        &mut self,
        path: PathBuf,
        directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if directory {
            self.toggle_sidebar_directory(&path, window, cx);
        } else {
            self.open_sidebar_file(path, window, cx);
        }
    }

    /// 从文件树打开文件：与菜单、拖放和系统 URL 共用同一身份路由。
    fn open_sidebar_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_change_tab(cx) {
            cx.notify();
            return;
        }
        self.open_external_paths(OpenRequestSource::Menu, vec![path], window, cx);
        self.update_menu(cx);
        cx.notify();
    }

    /// 底部按钮：选择工作区文件夹；成功后换根并开始首轮扫描。
    pub(super) fn open_workspace_folder(
        &mut self,
        _: &OpenFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog_task.is_some() {
            return;
        }
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.copy.sidebar.open_folder_prompt.clone()),
        });
        self.dialog_return_focus = window.focused(cx);
        self.dialog_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let selection = match selection.await {
                Ok(Ok(selection)) => selection,
                _ => None,
            };
            let _ = weak.update_in(cx, |this, window, cx| {
                this.dialog_task = None;
                if let Some(root) = selection.and_then(|paths| paths.into_iter().next()) {
                    this.set_workspace_root(Some(root.clone()), window, cx);
                    this.record_workspace_root(Some(root), cx);
                    this.update_menu(cx);
                }
                if let Some(handle) = this.dialog_return_focus.take() {
                    handle.focus(window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// 关闭工作区：仅退出本窗文件夹上下文，保留标签、输入与恢复材料。
    pub(super) fn close_workspace(
        &mut self,
        _: &CloseWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.tree.root().is_none() {
            return;
        }
        self.set_workspace_root(None, window, cx);
        self.record_workspace_root(None, cx);
        self.update_menu(cx);
        if self.sidebar.files_focus.contains_focused(window, cx) {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// 应用启动偏好：侧栏三项、字段诊断与有效工作区根；不恢复标签。
    pub(super) fn apply_workspace_startup(
        &mut self,
        workspace: &WorkspaceStartup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.preferences = startup_sidebar_preferences(workspace.sidebar());
        if let Some(key) = startup_feedback_key(workspace.issues()) {
            self.publish_feedback(key, cx);
        }
        if let Some(root) = workspace.root() {
            self.set_workspace_root(Some(root.to_path_buf()), window, cx);
        }
    }

    /// 当前窗口是否有工作区根。
    pub(super) fn has_workspace(&self) -> bool {
        self.sidebar.tree.root().is_some()
    }

    /// 记录一次根使用并立刻写盘；关闭工作区写空根。
    pub(super) fn record_workspace_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        cx.global::<WorkspacePreferencesGlobal>().record_root(root);
        self.persist_workspace_preferences(cx);
    }

    /// 记录侧栏变更并立刻写盘；显隐与视图切换使用。
    pub(super) fn record_workspace_sidebar(&mut self, cx: &mut Context<Self>) {
        let sidebar = self.sidebar.preferences;
        cx.global::<WorkspacePreferencesGlobal>()
            .record_sidebar(sidebar);
        self.persist_workspace_preferences(cx);
    }

    /// 拖宽期间只更新内存并防抖写盘，避免每个像素都同步落盘。
    fn record_workspace_sidebar_delayed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sidebar = self.sidebar.preferences;
        cx.global::<WorkspacePreferencesGlobal>()
            .record_sidebar(sidebar);
        self.workspace_write_task = Some(cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let _ = weak.update_in(cx, |this, _window, cx| {
                this.workspace_write_task = None;
                this.persist_workspace_preferences(cx);
            });
        }));
    }

    /// 拖宽结束时取消防抖并立即写盘。
    pub(super) fn flush_workspace_preferences_save(&mut self, cx: &mut Context<Self>) {
        self.workspace_write_task = None;
        self.persist_workspace_preferences(cx);
    }

    fn persist_workspace_preferences(&mut self, cx: &mut Context<Self>) {
        if cx
            .global::<WorkspacePreferencesGlobal>()
            .save_current()
            .is_err()
        {
            self.publish_feedback("workspace.preference.write_failed", cx);
            cx.notify();
        }
    }

    /// 更换或关闭工作区根：清空旧树相关状态并扫描新根。
    pub(super) fn set_workspace_root(
        &mut self,
        root: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.clear_transient_actions();
        self.sidebar.scan_queue.clear();
        self.sidebar.scan_task = None;
        self.sidebar.expanding_all = false;
        self.sidebar.reveal = None;
        self.sidebar.synced = None;
        self.sidebar.scroll_to_selection = false;
        if let Some(request) = self.sidebar.tree.set_root(root) {
            self.sidebar.scan_queue.push_back(request);
        }
        self.sync_sidebar_active_document(window, cx);
        self.pump_sidebar_scans(window, cx);
        cx.notify();
    }

    /// 拖宽：以按下时的宽度与横坐标为锚，按指针位移重写存储宽度。
    pub(super) fn resize_sidebar_drag(
        &mut self,
        event: &DragMoveEvent<SidebarResize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor) = self.sidebar.resize_anchor else {
            return;
        };
        let width = anchor.width_at(f32::from(event.event.position.x));
        let current = self.sidebar.preferences;
        if width == current.width() {
            return;
        }
        self.sidebar.preferences =
            SidebarPreferences::new(current.visible(), width, current.view());
        self.record_workspace_sidebar_delayed(_window, cx);
        cx.notify();
    }

    /// 大纲跳转：把标题源码偏移换算成导航目标并落到正文。
    fn jump_to_outline_offset(
        &mut self,
        identity: &crate::InputIdentity,
        offset: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(reader) = self.reader.as_ref() else {
            return;
        };
        let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            return;
        };
        if document.parsed_identity() != identity {
            return;
        }
        let Some(target) = reader.navigation_target(document, offset) else {
            return;
        };
        self.navigate_to_source(target, cx);
    }

    /// 侧栏整列：视图切换、内容区、底部打开文件夹与右缘拖宽手柄。
    pub(super) fn render_sidebar(&mut self, viewport_width: f32, cx: &mut Context<Self>) -> Div {
        let width = effective_width(self.sidebar.preferences.width(), viewport_width);
        let content = match self.sidebar.preferences.view() {
            SidebarView::Files => self.render_sidebar_files(cx).into_any_element(),
            SidebarView::Outline => self.render_sidebar_outline(cx),
        };
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(self.appearance.chrome("sidebar", tokens::SURFACE)))
            .px(px(11.0_f32.min(width / 2.0)))
            .child(super::shell::window_drag_area(
                super::shell::brand(self.brand.clone(), self.copy.title.clone())
                    .w_full()
                    .h(px(34.0))
                    .pl(px(7.0))
                    .mb(px(10.0)),
            ))
            .child(self.render_sidebar_switch(cx))
            .child(content)
            .child(self.render_sidebar_footer(width, cx))
            .child(self.render_sidebar_resize_handle(cx))
    }

    /// 文件与大纲共用分段控件，当前视图使用主题表面色。
    fn render_sidebar_switch(&self, cx: &mut Context<Self>) -> Div {
        let view = self.sidebar.preferences.view();
        div()
            .h(px(29.0))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .rounded(px(9.0))
            .bg(rgba(
                (self.appearance.chrome("text", tokens::TEXT) << 8) | 0x10,
            ))
            .p(px(3.0))
            .mb(px(10.0))
            .child(self.render_sidebar_switch_button(
                "sidebar-files-tab",
                self.copy.sidebar.files.clone(),
                self.copy.sidebar.files_view.clone(),
                view == SidebarView::Files,
                SidebarView::Files,
                cx,
            ))
            .child(self.render_sidebar_switch_button(
                "sidebar-outline-tab",
                self.copy.sidebar.outline.clone(),
                self.copy.sidebar.outline_view.clone(),
                view == SidebarView::Outline,
                SidebarView::Outline,
                cx,
            ))
    }

    fn render_sidebar_switch_button(
        &self,
        id: &'static str,
        label: SharedString,
        accessible: SharedString,
        selected: bool,
        view: SidebarView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let muted = self.appearance.chrome("muted", tokens::SECONDARY);
        let hover = (self.appearance.chrome("text", tokens::TEXT) << 8) | 0x0D;
        div()
            .id(id)
            .rounded(px(6.0))
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .role(Role::Tab)
            .aria_label(accessible)
            .aria_selected(selected)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .text_size(px(12.0))
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .when(selected, |tab| {
                tab.font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(self.appearance.chrome("text", tokens::TEXT)))
                    .bg(rgb(self.appearance.chrome("surface", tokens::SURFACE)))
                    .shadow_sm()
            })
            .when(!selected, |tab| {
                tab.text_color(rgb(muted))
                    .hover(move |style| style.bg(rgba(hover)))
            })
            .focus(move |style| style.border_color(rgb(accent)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_sidebar_view(view, window, cx);
            }))
            .child(label)
            .into_any_element()
    }

    /// 文件视图：固定树头 + 可滚动条目列表；底部打开文件夹由整列统一渲染。
    fn render_sidebar_files(&mut self, cx: &mut Context<Self>) -> Div {
        let root = self.sidebar.tree.root().map(Path::to_path_buf);
        let root_notice = root
            .as_deref()
            .and_then(|root| notice_for(self.sidebar.tree.directory_state(root)));
        let rows = flatten_rows(&self.sidebar.tree);
        let selection_index = selection_child_index(&rows, root_notice.is_some());
        let mut children: Vec<AnyElement> = Vec::new();
        if let Some(notice) = root_notice {
            children.push(
                self.render_sidebar_notice_row(self.notice_label(notice), 0)
                    .into_any_element(),
            );
        }
        for row in rows {
            let notice = row.notice;
            let depth = row.depth;
            children.push(self.render_sidebar_row(row, cx));
            if let Some(notice) = notice {
                children.push(
                    self.render_sidebar_notice_row(self.notice_label(notice), depth + 1)
                        .into_any_element(),
                );
            }
        }
        if self.sidebar.scroll_to_selection
            && let Some(index) = selection_index
        {
            self.sidebar.files_scroll.scroll_to_item(index);
            self.sidebar.scroll_to_selection = false;
        }
        let revealed = self.sidebar.actions_visible();
        let header = self.render_sidebar_tree_header(root.as_deref(), revealed, cx);
        let feedback = self
            .sidebar
            .feedback
            .and_then(|key| self.copy.sidebar.message(key));
        let list = div()
            .id("sidebar-tree")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.sidebar.files_scroll)
            .py_1()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.open_sidebar_menu(SidebarMenuTarget::Root, event.position, window, cx);
                    cx.stop_propagation();
                }),
            )
            .children(children);
        let region = div()
            .id("sidebar-files-area")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .track_focus(&self.sidebar.files_focus)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.sidebar.set_pointer_inside(*hovered, cx);
            }))
            .child(header)
            .when_some(feedback, |region, message| {
                region.child(self.render_sidebar_feedback_row(message))
            })
            .child(list);
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(region)
    }

    /// 固定树头：根名与四项操作；悬停或键盘焦点进入文件区时显形。
    fn render_sidebar_tree_header(
        &self,
        root: Option<&Path>,
        revealed: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let copy = &self.copy.sidebar;
        let name = match root {
            Some(root) => root
                .file_name()
                .map(|name| SharedString::from(name.to_string_lossy().into_owned()))
                .unwrap_or_else(|| SharedString::from(root.to_string_lossy().into_owned())),
            None => copy.no_folder.clone(),
        };
        let mut header = div()
            .h(px(28.0))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .pl(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .id("sidebar-workspace-name")
                    .truncate()
                    .text_size(px(11.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
                    .child(name.clone())
                    .tooltip(move |_, cx| tooltip(name.clone(), cx)),
            );
        if root.is_some() {
            let mut actions = div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .when(!revealed, |actions| actions.opacity(0.0));
            for action in SidebarHeaderAction::ALL {
                actions = actions.child(self.render_sidebar_header_action(action, revealed, cx));
            }
            header = header.child(actions);
        }
        header
    }

    fn render_sidebar_header_action(
        &self,
        action: SidebarHeaderAction,
        revealed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy = &self.copy.sidebar;
        let (glyph, label) = match action {
            SidebarHeaderAction::NewFile => (HEADER_NEW_FILE, copy.new_file.clone()),
            SidebarHeaderAction::NewFolder => (HEADER_NEW_FOLDER, copy.new_folder.clone()),
            SidebarHeaderAction::Refresh => (HEADER_REFRESH, copy.refresh.clone()),
            SidebarHeaderAction::Bulk => match self.sidebar.tree.bulk_action() {
                BulkAction::Expand => (HEADER_EXPAND, copy.expand.clone()),
                BulkAction::Collapse => (HEADER_COLLAPSE, copy.collapse.clone()),
            },
        };
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let text = self.appearance.chrome("text", tokens::TEXT);
        let hover = (text << 8) | 0x0D;
        div()
            .id(("sidebar-header-action", action.index()))
            .size(px(24.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .role(Role::Button)
            .aria_label(label.clone())
            .focusable()
            .tab_stop(true)
            .text_size(px(13.0))
            .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .hover(move |style| style.bg(rgba(hover)).text_color(rgb(text)))
            .focus(move |style| style.border_color(rgb(accent)))
            .when(revealed, |button| {
                button
                    .cursor_pointer()
                    .tooltip(move |_, cx| tooltip(label.clone(), cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.sidebar_header_action(action, window, cx);
                    }))
            })
            .child(
                icon(glyph)
                    .size(px(15.0))
                    .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY))),
            )
            .into_any_element()
    }

    fn sidebar_header_action(
        &mut self,
        action: SidebarHeaderAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            SidebarHeaderAction::Refresh => self.refresh_sidebar_tree(window, cx),
            SidebarHeaderAction::Bulk => self.sidebar_bulk_action(window, cx),
            SidebarHeaderAction::NewFile => {
                self.open_sidebar_create_dialog(CreateKind::File, window, cx)
            }
            SidebarHeaderAction::NewFolder => {
                self.open_sidebar_create_dialog(CreateKind::Folder, window, cx);
            }
        }
    }

    /// 文件树右键菜单：目标已确定，命令集合由目标类别决定。
    fn open_sidebar_menu(
        &mut self,
        target: SidebarMenuTarget,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.name_dialog.is_some() {
            return;
        }
        let has_root = self.sidebar.tree.root().is_some();
        let mut actions = file_menu_actions(has_root, target.kind());
        if matches!(target, SidebarMenuTarget::Entry { .. }) {
            actions.extend([
                FileMenuAction::Rename,
                FileMenuAction::Move,
                FileMenuAction::Trash,
            ]);
        }
        if actions.is_empty() {
            return;
        }
        let return_focus = self
            .sidebar
            .menu
            .as_ref()
            .and_then(|menu| menu.return_focus.clone())
            .or_else(|| window.focused(cx));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.publish_sidebar_feedback_opt(None, cx);
        self.sidebar.menu = Some(SidebarFileMenu {
            target,
            position,
            actions,
            active: Some(0),
            focus,
            return_focus,
        });
        cx.notify();
    }

    /// 收起文件树菜单；返回是否确有菜单被关闭。
    pub(super) fn dismiss_sidebar_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.sidebar.menu.take() else {
            return false;
        };
        if let Some(handle) = menu.return_focus {
            handle.focus(window, cx);
        } else {
            self.sidebar.files_focus.focus(window, cx);
        }
        cx.notify();
        true
    }

    /// 菜单内的 Up/Down/Tab 循环移动高亮项。
    pub(super) fn move_sidebar_menu_focus(
        &mut self,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.sidebar.menu.as_mut() else {
            return false;
        };
        if !menu.focus.is_focused(window) || menu.actions.is_empty() {
            return false;
        }
        let count = menu.actions.len();
        let current = menu.active.unwrap_or(0);
        menu.active = Some(if backward {
            (current + count - 1) % count
        } else {
            (current + 1) % count
        });
        cx.notify();
        true
    }

    fn sidebar_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "up" | "down" | "tab" => {
                let backward = event.keystroke.key == "up"
                    || event.keystroke.key == "tab" && event.keystroke.modifiers.shift;
                self.move_sidebar_menu_focus(backward, window, cx);
            }
            "enter" | "space" => {
                let action = self.sidebar.menu.as_ref().and_then(|menu| {
                    menu.active
                        .and_then(|index| menu.actions.get(index).copied())
                });
                if let Some(action) = action {
                    self.run_sidebar_menu_action(action, window, cx);
                }
            }
            "escape" => {
                self.dismiss_sidebar_menu(window, cx);
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    /// 菜单目标对应的目录：目录本身、文件的父目录，根目标即工作区根。
    fn sidebar_target_directory(&self, target: &SidebarMenuTarget) -> Option<PathBuf> {
        let root = self.sidebar.tree.root()?.to_path_buf();
        Some(match target {
            SidebarMenuTarget::Root => root,
            SidebarMenuTarget::Entry { path, kind } => {
                creation_directory(&root, Some((path.as_path(), *kind)))
            }
        })
    }

    fn sidebar_menu_path(&self, target: &SidebarMenuTarget) -> Option<PathBuf> {
        match target {
            SidebarMenuTarget::Root => self.sidebar.tree.root().map(Path::to_path_buf),
            SidebarMenuTarget::Entry { path, .. } => Some(path.clone()),
        }
    }

    fn run_sidebar_menu_action(
        &mut self,
        action: FileMenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.sidebar.menu.take() else {
            return;
        };
        if let Some(handle) = menu.return_focus.clone() {
            handle.focus(window, cx);
        } else {
            self.sidebar.files_focus.focus(window, cx);
        }
        self.publish_sidebar_feedback_opt(None, cx);
        match action {
            FileMenuAction::NewFile | FileMenuAction::NewFolder => {
                let Some(directory) = self.sidebar_target_directory(&menu.target) else {
                    self.publish_sidebar_feedback("sidebar.error_no_path", cx);
                    cx.notify();
                    return;
                };
                let kind = if action == FileMenuAction::NewFile {
                    CreateKind::File
                } else {
                    CreateKind::Folder
                };
                self.open_sidebar_create_dialog_at(kind, directory, window, cx);
            }
            FileMenuAction::Duplicate => {
                let Some(source) = self.sidebar_menu_path(&menu.target) else {
                    self.publish_sidebar_feedback("sidebar.error_no_path", cx);
                    cx.notify();
                    return;
                };
                let Some(root) = self.sidebar.tree.root().map(Path::to_path_buf) else {
                    self.publish_sidebar_feedback("sidebar.error_no_path", cx);
                    cx.notify();
                    return;
                };
                let suffix = self.copy.sidebar.duplicate_suffix.to_string();
                self.start_sidebar_file_job(
                    SidebarFileJob::Duplicate {
                        root,
                        source,
                        suffix,
                    },
                    "sidebar.duplicate_done",
                    window,
                    cx,
                );
            }
            FileMenuAction::CopyPath | FileMenuAction::CopyAbsolutePath => {
                let Some(path) = self.sidebar_menu_path(&menu.target) else {
                    self.publish_sidebar_feedback("sidebar.error_no_path", cx);
                    cx.notify();
                    return;
                };
                let Some(root) = self.sidebar.tree.root().map(Path::to_path_buf) else {
                    self.publish_sidebar_feedback("sidebar.error_no_path", cx);
                    cx.notify();
                    return;
                };
                match copy_path_text(Some(&path)) {
                    Ok(_) => {
                        let text =
                            path_text(&root, &path, action == FileMenuAction::CopyAbsolutePath);
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.publish_sidebar_feedback("sidebar.copy_path_done", cx);
                    }
                    Err(error) => {
                        self.publish_sidebar_feedback(file_action_feedback(error), cx);
                    }
                }
            }
            FileMenuAction::Move | FileMenuAction::Rename | FileMenuAction::Trash => {
                if let Some(path) = self.sidebar_menu_path(&menu.target) {
                    self.sidebar_path_action(action, path, window, cx);
                }
            }
            FileMenuAction::Reveal => {
                let Some(path) = self.sidebar_menu_path(&menu.target) else {
                    self.publish_sidebar_feedback("sidebar.error_no_path", cx);
                    cx.notify();
                    return;
                };
                match reveal_request(Some(&path)) {
                    Ok(path) => cx.reveal_path(&path),
                    Err(error) => {
                        self.publish_sidebar_feedback(file_action_feedback(error), cx);
                    }
                }
            }
        }
        cx.notify();
    }

    fn sidebar_menu_label(
        &self,
        action: FileMenuAction,
        target: FileMenuTargetKind,
    ) -> SharedString {
        let copy = &self.copy.sidebar;
        match action {
            FileMenuAction::NewFile => copy.new_file.clone(),
            FileMenuAction::NewFolder => copy.new_folder.clone(),
            FileMenuAction::Duplicate => copy.duplicate.clone(),
            FileMenuAction::CopyPath => match target {
                FileMenuTargetKind::Folder => copy.copy_folder_path.clone(),
                FileMenuTargetKind::File => copy.copy_file_path.clone(),
            },
            FileMenuAction::CopyAbsolutePath => copy.copy_absolute_path.clone(),
            FileMenuAction::Reveal => copy.reveal.clone(),
            FileMenuAction::Rename => self.path_message("sidebar.rename"),
            FileMenuAction::Move => self.path_message("sidebar.move_to"),
            FileMenuAction::Trash => self.path_message("sidebar.trash"),
        }
    }

    /// 新建入口使用当前树选区决定目标目录。
    fn open_sidebar_create_dialog(
        &mut self,
        kind: CreateKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = self.sidebar_selected_directory() else {
            self.publish_sidebar_feedback("sidebar.error_no_path", cx);
            cx.notify();
            return;
        };
        self.open_sidebar_create_dialog_at(kind, directory, window, cx);
    }

    fn sidebar_selected_directory(&self) -> Option<PathBuf> {
        let root = self.sidebar.tree.root()?.to_path_buf();
        let selected = self.sidebar.tree.selected().and_then(|path| {
            let path = path.to_path_buf();
            flatten_rows(&self.sidebar.tree)
                .into_iter()
                .find(|row| row.path == path)
                .map(|row| (path, row.kind))
        });
        Some(creation_directory(
            &root,
            selected
                .as_ref()
                .map(|(path, kind)| (path.as_path(), *kind)),
        ))
    }

    fn open_sidebar_create_dialog_at(
        &mut self,
        kind: CreateKind,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_sidebar_name_dialog(kind, directory, None, window, cx);
    }

    fn open_sidebar_name_dialog(
        &mut self,
        kind: CreateKind,
        directory: PathBuf,
        rename_source: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.name_dialog.is_some() {
            return;
        }
        let initial = rename_source
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| SharedString::from(name.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let placeholder = self.copy.sidebar.create_name_placeholder.clone();
        let field =
            cx.new(|cx| TextField::new("sidebar-name", placeholder, px(320.0), initial, cx));
        let subscriptions =
            vec![cx.subscribe_in(&field, window, Self::handle_sidebar_name_field_event)];
        let return_focus = window.focused(cx);
        self.sidebar.name_dialog = Some(SidebarNameDialog {
            kind,
            directory,
            rename_source,
            field: field.clone(),
            confirm_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            error: None,
            return_focus,
            _subscriptions: subscriptions,
        });
        self.publish_sidebar_feedback_opt(None, cx);
        field.update(cx, |field, cx| field.focus.focus(window, cx));
        cx.notify();
    }

    fn handle_sidebar_name_field_event(
        &mut self,
        _sender: &Entity<TextField>,
        event: &TextFieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.name_dialog.is_none() {
            return;
        }
        match *event {
            TextFieldEvent::Submit { .. } => self.confirm_sidebar_name_dialog(window, cx),
            TextFieldEvent::Cancel => {
                self.dismiss_sidebar_name_dialog(window, cx);
            }
            TextFieldEvent::Changed | TextFieldEvent::Composition => {}
        }
    }

    /// 确认新建：名称交给后台文件操作，失败时把错误留在弹窗内。
    fn confirm_sidebar_name_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.sidebar.name_dialog.as_ref() else {
            return;
        };
        if dialog.field.read(cx).is_composing() {
            return;
        }
        let name = dialog.field.read(cx).committed().to_string();
        let kind = dialog.kind;
        let directory = dialog.directory.clone();
        if let Some(source) = dialog.rename_source.clone() {
            if let Err(error) = crate::workspace::validate_name(&name) {
                if let Some(dialog) = self.sidebar.name_dialog.as_mut() {
                    dialog.error = Some(file_action_feedback(error));
                }
                cx.notify();
                return;
            }
            self.dismiss_sidebar_name_dialog(window, cx);
            self.confirm_sidebar_move(source, directory.join(name), window, cx);
            return;
        }
        let Some(root) = self.sidebar.tree.root().map(Path::to_path_buf) else {
            if let Some(dialog) = self.sidebar.name_dialog.as_mut() {
                dialog.error = Some("sidebar.error_no_path");
            }
            cx.notify();
            return;
        };
        let job = match kind {
            CreateKind::File => SidebarFileJob::CreateFile {
                root,
                directory,
                name,
            },
            CreateKind::Folder => SidebarFileJob::CreateDirectory {
                root,
                directory,
                name,
            },
        };
        if let Some(dialog) = self.sidebar.name_dialog.as_mut() {
            dialog.error = None;
        }
        self.start_sidebar_file_job(job, "sidebar.create_done", window, cx);
    }

    /// 关闭新建弹窗；返回是否确有弹窗被关闭。
    pub(super) fn dismiss_sidebar_name_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(dialog) = self.sidebar.name_dialog.take() else {
            return false;
        };
        if let Some(handle) = dialog.return_focus {
            handle.focus(window, cx);
        } else {
            self.sidebar.files_focus.focus(window, cx);
        }
        cx.notify();
        true
    }

    fn cancel_sidebar_name_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_sidebar_name_dialog(window, cx);
    }

    /// Tab/Shift+Tab：名称 → 创建 → 取消 循环。
    pub(super) fn move_sidebar_name_dialog_focus(
        &mut self,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(dialog) = self.sidebar.name_dialog.as_ref() else {
            return false;
        };
        let handles = [
            dialog.field.read(cx).focus.clone(),
            dialog.confirm_focus.clone(),
            dialog.cancel_focus.clone(),
        ];
        let Some(current) = handles.iter().position(|handle| handle.is_focused(window)) else {
            return false;
        };
        let count = handles.len();
        let next = if backward {
            (current + count - 1) % count
        } else {
            (current + 1) % count
        };
        handles[next].focus(window, cx);
        cx.notify();
        true
    }

    /// 后台文件任务：完成后只以磁盘重扫生成条目，绝不先插入假行。
    fn start_sidebar_file_job(
        &mut self,
        job: SidebarFileJob,
        success: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.tasks.busy() {
            return;
        }
        let work = cx.background_executor().spawn(async move { job.run() });
        self.sidebar.tasks.file = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.sidebar.tasks.file = None;
                match result {
                    Ok(path) => {
                        if let Some(dialog) = this.sidebar.name_dialog.take() {
                            if let Some(handle) = dialog.return_focus {
                                handle.focus(window, cx);
                            } else {
                                this.sidebar.files_focus.focus(window, cx);
                            }
                        }
                        this.publish_sidebar_feedback(success, cx);
                        this.after_sidebar_file_success(path, window, cx);
                    }
                    Err(error) => {
                        let key = file_action_feedback(error);
                        if let Some(dialog) = this.sidebar.name_dialog.as_mut() {
                            dialog.error = Some(key);
                        } else {
                            this.publish_sidebar_feedback(key, cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// 文件动作成功：选中结果、从磁盘刷新树并逐层揭示。
    fn after_sidebar_file_success(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.sidebar.tree.root().map(Path::to_path_buf) else {
            return;
        };
        self.sidebar.synced = Some((root, path.clone()));
        self.sidebar.tree.select(Some(path.clone()));
        self.sidebar.reveal = Some(path);
        self.refresh_sidebar_tree(window, cx);
        self.drive_sidebar_reveal();
        self.pump_sidebar_scans(window, cx);
        cx.notify();
    }

    /// 文件树目标菜单：与正文右键菜单共用定位与遮罩模式，但状态独立。
    pub(super) fn render_sidebar_menu(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.sidebar.menu.as_ref()?;
        self.sidebar.tree.root()?;
        let panel_width = px(220.);
        let panel_height = px(menu.actions.len() as f32 * 30.0 + 8.0);
        let width = window.viewport_size().width;
        let height = window.viewport_size().height;
        let left = menu.position.x.min((width - panel_width).max(px(0.)));
        let top = menu.position.y.min((height - panel_height).max(px(0.)));
        let target = menu.target.kind();
        let panel = div()
            .id("sidebar-file-menu")
            .track_focus(&menu.focus)
            .absolute()
            .left(left)
            .top(top)
            .w(panel_width)
            .occlude()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .bg(rgb(self.appearance.chrome("window", tokens::SURFACE)))
            .p_1()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.sidebar_menu_key(event, window, cx);
            }))
            .children(menu.actions.iter().enumerate().map(|(index, action)| {
                let action = *action;
                let label = self.sidebar_menu_label(action, target);
                let active = menu.active == Some(index);
                div()
                    .id(("sidebar-menu-item", index))
                    .role(Role::MenuItem)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .when(active, |entry| entry.bg(rgb(tokens::CODE_SURFACE)))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(tokens::CODE_SURFACE)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_sidebar_menu_action(action, window, cx);
                        cx.stop_propagation();
                    }))
                    .child(div().child(label))
                    .into_any_element()
            }));
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.dismiss_sidebar_menu(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, window, cx| {
                                this.dismiss_sidebar_menu(window, cx);
                                cx.stop_propagation();
                            }),
                        ),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    /// 新建文件/目录弹窗；错误显示在弹窗内，取消只关闭不产生条目。
    pub(super) fn render_sidebar_name_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.sidebar.name_dialog.as_ref()?;
        let copy = &self.copy.sidebar;
        let colors = self.appearance.field_colors();
        dialog
            .field
            .update(cx, |field, cx| field.set_colors(colors, cx));
        let title = if dialog.rename_source.is_some() {
            self.path_message("sidebar.rename")
        } else {
            match dialog.kind {
                CreateKind::File => copy.create_title_file.clone(),
                CreateKind::Folder => copy.create_title_folder.clone(),
            }
        };
        let error = dialog.error.and_then(|key| copy.message(key));
        let panel = div()
            .id("sidebar-name-dialog")
            .occlude()
            .flex()
            .flex_col()
            .gap_3()
            .w(px(384.0))
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(rgb(colors.border))
            .bg(rgb(colors.surface))
            .shadow_md()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.dismiss_sidebar_name_dialog(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|_, _: &Copy, _, cx| cx.stop_propagation()))
            .on_action(cx.listener(|_, _: &Cut, _, cx| cx.stop_propagation()))
            .on_action(cx.listener(|_, _: &Paste, _, cx| cx.stop_propagation()))
            .on_action(cx.listener(|_, _: &PastePlain, _, cx| cx.stop_propagation()))
            .on_action(cx.listener(|_, _: &SelectAll, _, cx| cx.stop_propagation()))
            .on_action(cx.listener(|_, _: &Undo, _, cx| cx.stop_propagation()))
            .on_action(cx.listener(|_, _: &Redo, _, cx| cx.stop_propagation()))
            .child(div().text_lg().child(title))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(colors.secondary))
                            .child(copy.create_name_label.clone()),
                    )
                    .child(dialog.field.clone()),
            )
            .when_some(error, |panel, message| {
                panel.child(
                    div()
                        .text_sm()
                        .text_color(rgb(colors.danger))
                        .child(message),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(Self::sidebar_dialog_button(
                        colors,
                        "sidebar-create-cancel",
                        copy.create_cancel.clone(),
                        &dialog.cancel_focus,
                        false,
                        Self::cancel_sidebar_name_dialog,
                        cx,
                    ))
                    .child(Self::sidebar_dialog_button(
                        colors,
                        "sidebar-create-confirm",
                        copy.create_confirm.clone(),
                        &dialog.confirm_focus,
                        true,
                        Self::confirm_sidebar_name_dialog,
                        cx,
                    )),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("sidebar-name-dialog-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.dismiss_sidebar_name_dialog(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, window, cx| {
                                this.dismiss_sidebar_name_dialog(window, cx);
                                cx.stop_propagation();
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(panel),
                )
                .into_any_element(),
        )
    }

    fn sidebar_dialog_button(
        colors: ChromeColors,
        id: &'static str,
        label: SharedString,
        focus: &FocusHandle,
        primary: bool,
        action: fn(&mut Self, &mut Window, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .track_focus(focus)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(colors.border))
            .when(primary, |button| {
                button
                    .bg(rgba(colors.accent_soft))
                    .text_color(rgb(colors.accent))
            })
            .focus(move |style| style.border_color(rgb(colors.accent)))
            .hover(move |style| style.bg(rgba(colors.hover)))
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
            .child(label)
            .into_any_element()
    }

    fn render_sidebar_feedback_row(&self, message: SharedString) -> AnyElement {
        div()
            .id("sidebar-feedback")
            .w_full()
            .flex_none()
            .px_2()
            .py_1()
            .role(Role::Label)
            .aria_label(message.clone())
            .text_size(px(12.0))
            .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
            .child(message)
            .into_any_element()
    }

    /// 树行：目录点击切换展开，文件点击打开或定位标签。
    fn render_sidebar_row(&self, row: SidebarRow, cx: &mut Context<Self>) -> AnyElement {
        let SidebarRow {
            path,
            name,
            kind,
            depth,
            expanded,
            selected,
            notice: _,
        } = row;
        let directory = kind.is_directory();
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let text = self.appearance.chrome("text", tokens::TEXT);
        let hover = (text << 8) | 0x0D;
        let accent_soft = (accent << 8) | 0x21;
        let id = SharedString::from(format!("sidebar-row-{}", path.to_string_lossy()));
        let accessible = SharedString::from(name.clone());
        let (icon_color, filled) = self
            .appearance
            .tree_icon_style(tree_icon_key(kind, expanded));
        let click_path = path.clone();
        let menu_path = path.clone();
        let drag = path_actions::TreeDrag::new(self.state.window(), path.clone());
        let keyboard_context_path = path.clone();
        let drag_preview = name.clone();
        let row = div()
            .id(id)
            .role(Role::TreeItem)
            .aria_label(accessible.clone())
            .tooltip(move |_, cx| tooltip(accessible.clone(), cx))
            .aria_level(depth + 1)
            .aria_selected(selected)
            .when(directory, |row| row.aria_expanded(expanded))
            .focusable()
            .tab_stop(true)
            .w_full()
            .h(px(30.0))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .rounded(px(7.0))
            .pl(px(entry_indent(depth, directory)))
            .pr_3()
            .text_size(px(12.5))
            .cursor_pointer()
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .when(selected, |row| {
                row.bg(rgba(accent_soft))
                    .text_color(rgb(accent))
                    .font_weight(gpui::FontWeight::MEDIUM)
            })
            .when(!selected, |row| {
                row.text_color(rgb(text))
                    .hover(move |style| style.bg(rgba(hover)))
            })
            .focus(move |style| style.border_color(rgb(accent)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate_sidebar_row(click_path.clone(), directory, window, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    // enter/space 是 Div 内建的键盘点击（按键抬起时触发 on_click），
                    // 这里不能再激活一次。
                    "menu" | "f10"
                        if event.keystroke.key == "menu" || event.keystroke.modifiers.shift =>
                    {
                        this.open_sidebar_menu(
                            SidebarMenuTarget::Entry {
                                path: keyboard_context_path.clone(),
                                kind,
                            },
                            window.mouse_position(),
                            window,
                            cx,
                        );
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.open_sidebar_menu(
                        SidebarMenuTarget::Entry {
                            path: menu_path.clone(),
                            kind,
                        },
                        event.position,
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                }),
            )
            .on_drag(drag, move |_, _, _, cx| {
                cx.new(|_| path_actions::TreeDragLabel::new(drag_preview.clone()))
            })
            .when(directory, |row| {
                row.child(
                    icon(if expanded {
                        CHEVRON_EXPANDED
                    } else {
                        CHEVRON_COLLAPSED
                    })
                    .size(px(12.0))
                    .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY))),
                )
            })
            .child(entry_icon(directory, filled, icon_color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(name)),
            );
        if directory {
            return self.sidebar_drop_row(row, path, cx).into_any_element();
        }
        row.into_any_element()
    }

    fn render_sidebar_notice_row(&self, label: SharedString, depth: usize) -> Div {
        div()
            .w_full()
            .h(px(30.0))
            .flex_none()
            .flex()
            .items_center()
            .pl(px(row_indent(depth)))
            .pr_3()
            .text_size(px(12.0))
            .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
            .child(label)
    }

    fn notice_label(&self, notice: DirectoryNotice) -> SharedString {
        let copy = &self.copy.sidebar;
        match notice {
            DirectoryNotice::Loading => copy.loading.clone(),
            DirectoryNotice::Empty => copy.empty.clone(),
            DirectoryNotice::FilteredEmpty => copy.filtered_empty.clone(),
            DirectoryNotice::Failed(_) => copy.load_failed.clone(),
        }
    }

    /// 底部常驻的打开文件夹按钮；位于悬停/焦点显形区域之外。
    fn render_sidebar_footer(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let copy = &self.copy.sidebar;
        let label = copy.open_folder.clone();
        let text = self.appearance.chrome("text", tokens::TEXT);
        let hover = (text << 8) | 0x0D;
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        div()
            .h(px(30.0))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .mb(px(4.0))
            .child(
                div()
                    .id("sidebar-open-folder")
                    .w_full()
                    .h(px(30.0))
                    .flex()
                    .items_center()
                    .pl(px(8.0))
                    .gap(px(7.0))
                    .rounded(px(7.0))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
                    .border_1()
                    .border_color(rgba(tokens::TRANSPARENT_BORDER))
                    .hover(move |style| style.bg(rgba(hover)).text_color(rgb(text)))
                    .focus(move |style| style.border_color(rgb(accent)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_workspace_folder(&OpenFolder, window, cx);
                    }))
                    .child(
                        icon(FOLDER)
                            .size(px(14.0))
                            .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY))),
                    )
                    .when(width >= 140., |button| button.child(label.clone()))
                    .tooltip(move |_, cx| super::toolbar_icons::tooltip(label.clone(), cx)),
            )
    }

    /// 右缘 5px 拖宽把手；拖动时按按下锚点重写侧栏宽度。
    fn render_sidebar_resize_handle(&self, cx: &mut Context<Self>) -> AnyElement {
        let resize = self.copy.sidebar.resize.clone();
        div()
            .id("sidebar-resize")
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .w(px(5.0))
            .role(Role::Splitter)
            .aria_label(resize)
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, _| {
                    this.sidebar.resize_anchor = Some(ResizeAnchor::new(
                        this.sidebar.preferences.width(),
                        f32::from(window.viewport_size().width),
                        f32::from(event.position.x),
                    ));
                }),
            )
            .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| EmptyView))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.sidebar.resize_anchor = None;
                    this.flush_workspace_preferences_save(cx);
                }),
            )
            .into_any_element()
    }

    /// 大纲视图：无文档、图片预览、无标题与截断提示各自成态。
    fn render_sidebar_outline(&self, cx: &mut Context<Self>) -> AnyElement {
        let copy = &self.copy.sidebar;
        let mut children: Vec<AnyElement> = Vec::new();
        if self.active_image_tab().is_some() {
            children.push(
                self.render_sidebar_notice_row(copy.outline_image.clone(), 0)
                    .into_any_element(),
            );
        } else if let Some(document) = self.state.session().and_then(|session| session.document()) {
            let (entries, truncated) = outline_entries(document.parsed());
            if entries.is_empty() {
                children.push(
                    self.render_sidebar_notice_row(copy.outline_empty.clone(), 0)
                        .into_any_element(),
                );
            } else {
                // 仅在解析与选区属于同一版源码时标出当前章节，避免跨版本误选。
                let selected = if document.is_parse_current() {
                    active_heading(&entries, truncated, document.core().current_selection())
                } else {
                    None
                };
                for (index, entry) in entries.into_iter().enumerate() {
                    children.push(self.render_sidebar_outline_row(
                        entry,
                        selected == Some(index),
                        document.parsed_identity().clone(),
                        cx,
                    ));
                }
                if truncated {
                    children.push(
                        self.render_sidebar_notice_row(copy.outline_truncated.clone(), 0)
                            .into_any_element(),
                    );
                }
            }
        } else {
            children.push(
                self.render_sidebar_notice_row(copy.outline_no_document.clone(), 0)
                    .into_any_element(),
            );
        }
        div()
            .id("sidebar-outline")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.sidebar.outline_scroll)
            .py_1()
            .children(children)
            .into_any_element()
    }

    fn render_sidebar_outline_row(
        &self,
        entry: TocEntry,
        selected: bool,
        identity: crate::InputIdentity,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let offset = entry.source.start;
        let level = entry.level;
        let title = SharedString::from(entry.title);
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let text = self.appearance.chrome("text", tokens::TEXT);
        let hover = self.appearance.chrome("hover", tokens::NOTICE_SURFACE);
        let indent = outline_indent(level);
        div()
            .id(("sidebar-outline-row", offset))
            .role(Role::TreeItem)
            .aria_label(title.clone())
            .aria_level(usize::from(level))
            .aria_selected(selected)
            .focusable()
            .tab_stop(true)
            .w_full()
            .min_h(px(30.0))
            .flex_none()
            .flex()
            .items_center()
            .pl(px(indent))
            .pr_3()
            .py_1()
            .text_size(px(12.5))
            .text_color(rgb(text))
            .cursor_pointer()
            .rounded(px(7.0))
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .when(selected, |row| {
                row.bg(rgba((accent << 8) | 0x21))
                    .text_color(rgb(accent))
                    .font_weight(gpui::FontWeight::MEDIUM)
            })
            .when(!selected, |row| {
                row.hover(move |style| style.bg(rgb(hover)).text_color(rgb(accent)))
            })
            .focus(move |style| style.border_color(rgb(accent)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.jump_to_outline_offset(&identity, offset, cx);
            }))
            .child(div().w_full().min_w_0().truncate().child(title))
            .into_any_element()
    }

    /// 工具栏最左的侧栏开关，展开状态由图标颜色与无障碍属性传达。
    pub(super) fn sidebar_toggle_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = self.copy.sidebar.toggle.clone();
        let visible = self.sidebar.preferences.visible();
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let text = self.appearance.chrome("text", tokens::TEXT);
        let hover = (text << 8) | 0x0D;
        let muted = self.appearance.chrome("muted", tokens::SECONDARY);
        div()
            .id("sidebar-toggle")
            .w(px(super::toolbar::BUTTON_WIDTH))
            .h(px(super::toolbar::BUTTON_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .role(Role::Button)
            .aria_label(label.clone())
            .tooltip(move |_, cx| tooltip(label.clone(), cx))
            .aria_expanded(visible)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .text_size(px(15.0))
            .hover(move |style| style.bg(rgba(hover)))
            .focus(move |style| style.border_color(rgb(accent)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_sidebar(&ToggleSidebar, window, cx);
            }))
            .child(
                icon("M3 4H21V20H3ZM9 4V20")
                    .size(px(super::toolbar::ICON_SIZE))
                    .text_color(rgb(if visible { text } else { muted })),
            )
            .into_any_element()
    }
}

/// 树头四项操作的固定顺序；索引用于稳定元素标识与焦点顺序。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SidebarHeaderAction {
    NewFile,
    NewFolder,
    Refresh,
    Bulk,
}

impl SidebarHeaderAction {
    const ALL: [Self; 4] = [Self::NewFile, Self::NewFolder, Self::Refresh, Self::Bulk];

    const fn index(self) -> usize {
        match self {
            Self::NewFile => 0,
            Self::NewFolder => 1,
            Self::Refresh => 2,
            Self::Bulk => 3,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::{Path, PathBuf};

    use super::{
        DirectoryNotice, FileMenuAction, FileMenuTargetKind, RevealStep, SidebarRow, SidebarTasks,
        clamp_stored_width, creation_directory, effective_width, file_action_feedback,
        file_menu_actions, flatten_rows, path_text, reveal_step, selection_child_index,
    };
    use crate::workspace::{
        FileActionError, SidebarPreferences, SidebarView, TreeEntry, TreeEntryKind, TreeScanError,
        WorkspaceTree,
    };

    fn entry(path: &str, kind: TreeEntryKind) -> Result<TreeEntry, Box<dyn Error>> {
        TreeEntry::new(PathBuf::from(path), kind)
            .ok_or_else(|| format!("缺少文件名: {path}").into())
    }

    fn tree_with_root(
        root: &str,
        entries: Vec<TreeEntry>,
    ) -> Result<WorkspaceTree, Box<dyn Error>> {
        let mut tree = WorkspaceTree::new();
        let request = tree
            .set_root(Some(PathBuf::from(root)))
            .ok_or("换根应产生扫描请求")?;
        assert!(tree.apply_scan(request, Ok(entries)));
        Ok(tree)
    }

    fn expand_with(
        tree: &mut WorkspaceTree,
        directory: &str,
        entries: Result<Vec<TreeEntry>, TreeScanError>,
    ) -> Result<(), Box<dyn Error>> {
        let request = tree
            .expand(Path::new(directory))
            .ok_or("已知目录应可展开")?;
        assert!(tree.apply_scan(request, entries));
        Ok(())
    }

    #[test]
    fn clearing_transient_actions_keeps_trash_settlement_in_flight() {
        let mut tasks = SidebarTasks {
            trash_settling: true,
            ..SidebarTasks::default()
        };
        tasks.clear_transient();
        assert!(tasks.trash_settling, "回收站结算不得随侧栏瞬时动作清理取消");
        assert!(tasks.busy(), "结算在途时侧栏必须保持忙碌");
    }

    fn summary(rows: &[super::SidebarRow]) -> Vec<(&str, usize, bool)> {
        rows.iter()
            .map(|row| (row.name.as_str(), row.depth, row.expanded))
            .collect()
    }

    #[test]
    fn rows_follow_expansion_and_indent_by_depth() -> Result<(), Box<dyn Error>> {
        let mut tree = tree_with_root(
            "/root",
            vec![
                entry("/root/zeta.md", TreeEntryKind::Markdown)?,
                entry("/root/alpha", TreeEntryKind::Directory)?,
            ],
        )?;
        expand_with(
            &mut tree,
            "/root/alpha",
            Ok(vec![
                entry("/root/alpha/a.md", TreeEntryKind::Markdown)?,
                entry("/root/alpha/beta", TreeEntryKind::Directory)?,
            ]),
        )?;
        expand_with(
            &mut tree,
            "/root/alpha/beta",
            Ok(vec![entry(
                "/root/alpha/beta/b.md",
                TreeEntryKind::Markdown,
            )?]),
        )?;
        let rows = flatten_rows(&tree);
        assert_eq!(
            summary(&rows),
            [
                ("alpha", 0, true),
                ("beta", 1, true),
                ("b.md", 2, false),
                ("a.md", 1, false),
                ("zeta.md", 0, false),
            ]
        );
        Ok(())
    }

    #[test]
    fn collapsed_directory_hides_children() -> Result<(), Box<dyn Error>> {
        let mut tree = tree_with_root(
            "/root",
            vec![entry("/root/alpha", TreeEntryKind::Directory)?],
        )?;
        expand_with(
            &mut tree,
            "/root/alpha",
            Ok(vec![entry("/root/alpha/a.md", TreeEntryKind::Markdown)?]),
        )?;
        tree.collapse(Path::new("/root/alpha"));
        let rows = flatten_rows(&tree);
        assert_eq!(summary(&rows), [("alpha", 0, false)]);
        Ok(())
    }

    #[test]
    fn rows_mark_the_selected_path_only_when_visible() -> Result<(), Box<dyn Error>> {
        let mut tree = tree_with_root(
            "/root",
            vec![entry("/root/alpha", TreeEntryKind::Directory)?],
        )?;
        tree.select(Some(PathBuf::from("/root/alpha/a.md")));
        let collapsed = flatten_rows(&tree);
        assert!(collapsed.iter().all(|row| !row.selected));
        expand_with(
            &mut tree,
            "/root/alpha",
            Ok(vec![entry("/root/alpha/a.md", TreeEntryKind::Markdown)?]),
        )?;
        let rows = flatten_rows(&tree);
        let selected: Vec<&str> = rows
            .iter()
            .filter(|row| row.selected)
            .map(|row| row.name.as_str())
            .collect();
        assert_eq!(selected, ["a.md"]);
        Ok(())
    }

    #[test]
    fn expanded_directory_states_render_distinct_notices() -> Result<(), Box<dyn Error>> {
        let mut tree = tree_with_root(
            "/root",
            vec![
                entry("/root/empty", TreeEntryKind::Directory)?,
                entry("/root/failed", TreeEntryKind::Directory)?,
                entry("/root/filtered", TreeEntryKind::Directory)?,
                entry("/root/loading", TreeEntryKind::Directory)?,
                entry("/root/normal", TreeEntryKind::Directory)?,
            ],
        )?;
        expand_with(&mut tree, "/root/empty", Ok(Vec::new()))?;
        expand_with(
            &mut tree,
            "/root/failed",
            Err(TreeScanError::PermissionDenied),
        )?;
        expand_with(
            &mut tree,
            "/root/filtered",
            Ok(vec![entry(
                "/root/filtered/data.txt",
                TreeEntryKind::Other,
            )?]),
        )?;
        let _pending = tree
            .expand(Path::new("/root/loading"))
            .ok_or("应产生请求")?;
        expand_with(
            &mut tree,
            "/root/normal",
            Ok(vec![entry(
                "/root/normal/note.md",
                TreeEntryKind::Markdown,
            )?]),
        )?;
        let rows = flatten_rows(&tree);
        let notice = |name: &str| {
            rows.iter()
                .find(|row| row.name == name)
                .and_then(|row| row.notice)
        };
        assert_eq!(notice("empty"), Some(DirectoryNotice::Empty));
        assert_eq!(notice("filtered"), Some(DirectoryNotice::FilteredEmpty));
        assert_eq!(
            notice("failed"),
            Some(DirectoryNotice::Failed(TreeScanError::PermissionDenied))
        );
        assert_eq!(notice("loading"), Some(DirectoryNotice::Loading));
        assert_eq!(notice("normal"), None);
        let children: Vec<&str> = rows
            .iter()
            .filter(|row| row.depth == 1)
            .map(|row| row.name.as_str())
            .collect();
        assert_eq!(children, ["note.md"]);
        Ok(())
    }

    #[test]
    fn resize_tracks_the_visible_edge_without_saving_a_clipped_width() {
        // 600px 窗口里存储的 400px 只能显示 280px。往左拖 20px 应立即生效。
        let drag = super::ResizeAnchor::new(400.0, 600.0, 278.0);
        assert_eq!(drag.width_at(258.0), 260.0);
        assert_eq!(drag.width_at(278.0), 400.0);
        assert_eq!(drag.width_at(320.0), 400.0);
        let narrow = super::ResizeAnchor::new(400.0, 440.0, 118.0);
        assert_eq!(narrow.width_at(88.0), 400.0);
        let normal = super::ResizeAnchor::new(250.0, 600.0, 248.0);
        assert_eq!(normal.width_at(360.0), 280.0);
    }

    #[test]
    fn active_heading_uses_selection_head_and_respects_truncation() {
        use super::{TocEntry, active_heading};
        use aline_buffer::SelectionSpec;
        let entries = [3..7, 10..14].map(|source| TocEntry {
            title: "同名".into(),
            source,
            level: 1,
        });
        assert_eq!(
            active_heading(&entries, false, SelectionSpec::new(0, 1)),
            None
        );
        assert_eq!(
            active_heading(&entries, false, SelectionSpec::new(12, 9)),
            Some(0)
        );
        assert_eq!(
            active_heading(&entries, true, SelectionSpec::new(3, 10)),
            Some(1)
        );
        assert_eq!(
            active_heading(&entries, true, SelectionSpec::new(14, 14)),
            None
        );
        assert_eq!(
            active_heading(&entries, false, SelectionSpec::new(14, 14)),
            Some(1)
        );
    }

    #[test]
    fn canvas_width_accounts_for_gutters_and_clipped_sidebar() {
        use super::{CANVAS_INSET, canvas_width};
        assert_eq!(canvas_width(960., None), 960. - 2. * CANVAS_INSET);
        assert_eq!(canvas_width(960., Some(230.)), 730. - CANVAS_INSET);
        assert_eq!(
            canvas_width(400., Some(effective_width(230., 400.))),
            320. - CANVAS_INSET
        );
        assert_eq!(canvas_width(0., None), 0.);
    }

    #[test]
    fn sidebar_indents_distinguish_folders_files_and_outline_levels() {
        assert_eq!(super::entry_indent(0, true), 5.0);
        assert_eq!(super::entry_indent(0, false), 16.0);
        assert_eq!(super::entry_indent(1, false), 29.0);
        assert_eq!(super::outline_indent(1), 16.0);
        assert_eq!(super::outline_indent(2), 28.0);
        assert_eq!(super::outline_indent(6), 76.0);
    }

    #[test]
    fn tree_icons_distinguish_open_folders_and_file_kinds() {
        use super::tree_icon_key;
        use TreeEntryKind::{Directory, Image, Markdown, Other};
        assert_eq!(tree_icon_key(Directory, false), "folderClosed");
        assert_eq!(tree_icon_key(Directory, true), "folderOpen");
        assert_eq!(tree_icon_key(Markdown, false), "markdownFile");
        assert_eq!(tree_icon_key(Image, false), "imageFile");
        assert_eq!(tree_icon_key(Other, false), "otherFile");
    }

    #[test]
    fn dragged_width_follows_the_pointer_delta_and_clamps() {
        assert_eq!(super::dragged_width(250.0, 500.0, 560.0), 310.0);
        assert_eq!(super::dragged_width(250.0, 500.0, 500.0), 250.0);
        // 向左拖过下限、向右拖过上限都只落到存储钳制边界。
        assert_eq!(super::dragged_width(250.0, 500.0, 400.0), 200.0);
        assert_eq!(super::dragged_width(460.0, 500.0, 900.0), 480.0);
    }

    #[test]
    fn selection_sync_skips_unchanged_and_outside_paths() {
        let root = Path::new("/root");
        let a = Path::new("/root/a.md");
        assert!(super::needs_selection_sync(None, root, a));
        assert!(!super::needs_selection_sync(Some((root, a)), root, a));
        assert!(super::needs_selection_sync(
            Some((root, a)),
            root,
            Path::new("/root/b.md")
        ));
        // 换根后即使活动路径相同也要重新定位。
        assert!(super::needs_selection_sync(
            Some((Path::new("/old"), a)),
            root,
            Path::new("/root/a.md")
        ));
        assert!(!super::needs_selection_sync(
            None,
            root,
            Path::new("/other/a.md")
        ));
    }

    #[test]
    fn row_indent_starts_at_five_and_adds_thirteen_per_level() {
        assert_eq!(super::row_indent(0), 5.0);
        assert_eq!(super::row_indent(1), 18.0);
        assert_eq!(super::row_indent(2), 31.0);
        assert_eq!(super::row_indent(3), 44.0);
    }

    #[test]
    fn stored_width_clamps_to_drag_limits() {
        assert_eq!(clamp_stored_width(120.0), 200.0);
        assert_eq!(clamp_stored_width(300.0), 300.0);
        assert_eq!(clamp_stored_width(900.0), 480.0);
    }

    #[test]
    fn startup_feedback_prefers_root_unavailable_over_other_issues() {
        use crate::workspace::{WorkspacePreferences, WorkspaceStartup};

        let startup_with =
            |source: &str| -> WorkspaceStartup { WorkspacePreferences::parse(source).startup() };
        let both = startup_with(
            "version = 1\nlast_root = \"/definitely/missing/aline-workspace-root\"\nsidebar_width = \"wide\"\n",
        );
        assert_eq!(
            super::startup_feedback_key(both.issues()),
            Some("workspace.preference.root_unavailable")
        );
        let width_only = startup_with("version = 1\nsidebar_width = \"wide\"\n");
        assert_eq!(
            super::startup_feedback_key(width_only.issues()),
            Some("workspace.preference.invalid_value")
        );
        assert_eq!(super::startup_feedback_key(&[]), None);
    }

    #[test]
    fn startup_sidebar_width_is_clamped_to_drag_limits() {
        assert_eq!(
            super::startup_sidebar_preferences(SidebarPreferences::new(
                false,
                900.0,
                SidebarView::Outline,
            )),
            SidebarPreferences::new(false, super::SIDEBAR_MAX_WIDTH, SidebarView::Outline)
        );
        assert_eq!(
            super::startup_sidebar_preferences(SidebarPreferences::new(
                true,
                10.0,
                SidebarView::Files,
            )),
            SidebarPreferences::new(true, super::SIDEBAR_MIN_WIDTH, SidebarView::Files)
        );
    }

    #[test]
    fn effective_width_yields_to_content_minimum_without_rewriting_stored() {
        assert_eq!(effective_width(250.0, 1000.0), 250.0);
        assert_eq!(effective_width(400.0, 600.0), 280.0);
        assert_eq!(effective_width(250.0, 400.0), 80.0);
        assert_eq!(effective_width(250.0, 300.0), 0.0);
        // 存储值本身不受窗口宽度影响，窗口变宽后恢复用户选择。
        assert_eq!(effective_width(400.0, 1400.0), 400.0);
    }

    #[test]
    fn rows_are_empty_without_workspace_root() {
        let tree = WorkspaceTree::new();
        assert!(flatten_rows(&tree).is_empty());
    }

    #[test]
    fn reveal_expands_ancestors_one_scan_at_a_time() -> Result<(), Box<dyn Error>> {
        let mut tree = tree_with_root(
            "/root",
            vec![entry("/root/alpha", TreeEntryKind::Directory)?],
        )?;
        let step = reveal_step(&mut tree, Path::new("/root/alpha/a.md"));
        let RevealStep::Scan(request) = step else {
            return Err(format!("应先扫描 alpha: {step:?}").into());
        };
        assert_eq!(request.directory(), Path::new("/root/alpha"));
        assert!(tree.apply_scan(
            request,
            Ok(vec![entry("/root/alpha/a.md", TreeEntryKind::Markdown)?])
        ));
        assert_eq!(
            reveal_step(&mut tree, Path::new("/root/alpha/a.md")),
            RevealStep::Done
        );
        Ok(())
    }

    #[test]
    fn reveal_descends_only_after_the_parent_scan_applies() -> Result<(), Box<dyn Error>> {
        let mut tree = tree_with_root(
            "/root",
            vec![entry("/root/alpha", TreeEntryKind::Directory)?],
        )?;
        let step = reveal_step(&mut tree, Path::new("/root/alpha/beta/b.md"));
        let RevealStep::Scan(alpha) = step else {
            return Err(format!("应先扫描 alpha: {step:?}").into());
        };
        assert!(tree.apply_scan(
            alpha,
            Ok(vec![entry("/root/alpha/beta", TreeEntryKind::Directory)?])
        ));
        let step = reveal_step(&mut tree, Path::new("/root/alpha/beta/b.md"));
        let RevealStep::Scan(beta) = step else {
            return Err(format!("应再扫描 beta: {step:?}").into());
        };
        assert_eq!(beta.directory(), Path::new("/root/alpha/beta"));
        assert!(tree.apply_scan(
            beta,
            Ok(vec![entry(
                "/root/alpha/beta/b.md",
                TreeEntryKind::Markdown
            )?])
        ));
        assert_eq!(
            reveal_step(&mut tree, Path::new("/root/alpha/beta/b.md")),
            RevealStep::Done
        );
        Ok(())
    }

    #[test]
    fn reveal_waits_while_the_parent_scan_is_pending() -> Result<(), Box<dyn Error>> {
        let mut tree = tree_with_root(
            "/root",
            vec![entry("/root/alpha", TreeEntryKind::Directory)?],
        )?;
        let pending = tree.expand(Path::new("/root/alpha")).ok_or("应产生请求")?;
        assert_eq!(
            reveal_step(&mut tree, Path::new("/root/alpha/beta/b.md")),
            RevealStep::Waiting
        );
        assert!(tree.apply_scan(
            pending,
            Ok(vec![entry("/root/alpha/beta", TreeEntryKind::Directory)?])
        ));
        let step = reveal_step(&mut tree, Path::new("/root/alpha/beta/b.md"));
        assert!(
            matches!(&step, RevealStep::Scan(request) if request.directory() == Path::new("/root/alpha/beta")),
            "父扫描应用后应继续展开 beta: {step:?}"
        );
        Ok(())
    }

    #[test]
    fn reveal_ignores_targets_outside_the_root() -> Result<(), Box<dyn Error>> {
        let mut tree = tree_with_root(
            "/root",
            vec![entry("/root/alpha", TreeEntryKind::Directory)?],
        )?;
        assert_eq!(
            reveal_step(&mut tree, Path::new("/other/a.md")),
            RevealStep::OutOfWorkspace
        );
        assert_eq!(
            reveal_step(&mut tree, Path::new("/root")),
            RevealStep::OutOfWorkspace
        );
        assert!(!tree.any_expanded());
        let mut empty = WorkspaceTree::new();
        assert_eq!(
            reveal_step(&mut empty, Path::new("/root/a.md")),
            RevealStep::OutOfWorkspace
        );
        Ok(())
    }

    #[test]
    fn selection_child_index_counts_root_and_directory_notices() {
        let rows = vec![
            SidebarRow {
                path: PathBuf::from("/root/a"),
                name: String::from("a"),
                kind: TreeEntryKind::Directory,
                depth: 0,
                expanded: true,
                selected: false,
                notice: Some(DirectoryNotice::Loading),
            },
            SidebarRow {
                path: PathBuf::from("/root/b.md"),
                name: String::from("b.md"),
                kind: TreeEntryKind::Markdown,
                depth: 0,
                expanded: false,
                selected: true,
                notice: None,
            },
        ];
        assert_eq!(selection_child_index(&rows, true), Some(3));
        assert_eq!(selection_child_index(&rows, false), Some(2));
        assert_eq!(selection_child_index(&rows[..1], false), None);
        assert_eq!(selection_child_index(&[], true), None);
    }

    #[test]
    fn file_menu_actions_follow_the_target_kind() {
        assert_eq!(
            file_menu_actions(true, FileMenuTargetKind::Folder),
            vec![
                FileMenuAction::NewFile,
                FileMenuAction::NewFolder,
                FileMenuAction::CopyPath,
                FileMenuAction::Reveal,
            ]
        );
        assert_eq!(
            file_menu_actions(true, FileMenuTargetKind::File),
            vec![
                FileMenuAction::Duplicate,
                FileMenuAction::CopyPath,
                FileMenuAction::CopyAbsolutePath,
                FileMenuAction::Reveal,
            ]
        );
        assert!(file_menu_actions(false, FileMenuTargetKind::Folder).is_empty());
        assert!(file_menu_actions(false, FileMenuTargetKind::File).is_empty());
    }

    #[test]
    fn creation_directory_prefers_a_selected_directory_then_a_files_parent() {
        let root = Path::new("/root");
        assert_eq!(creation_directory(root, None), PathBuf::from("/root"));
        assert_eq!(
            creation_directory(
                root,
                Some((Path::new("/root/alpha"), TreeEntryKind::Directory))
            ),
            PathBuf::from("/root/alpha")
        );
        assert_eq!(
            creation_directory(
                root,
                Some((Path::new("/root/a.md"), TreeEntryKind::Markdown))
            ),
            PathBuf::from("/root")
        );
        assert_eq!(
            creation_directory(
                root,
                Some((Path::new("/root/alpha/b.md"), TreeEntryKind::Markdown))
            ),
            PathBuf::from("/root/alpha")
        );
        assert_eq!(
            creation_directory(
                root,
                Some((Path::new("/root/pic.png"), TreeEntryKind::Image))
            ),
            PathBuf::from("/root")
        );
    }

    #[test]
    fn file_action_errors_each_have_a_feedback_key() {
        let errors = [
            FileActionError::NoPath,
            FileActionError::InvalidName,
            FileActionError::OutsideWorkspace,
            FileActionError::MissingDirectory,
            FileActionError::AlreadyExists,
            FileActionError::SourceMissing,
            FileActionError::UnsupportedEntry,
            FileActionError::PermissionDenied,
            FileActionError::NoAvailableName,
            FileActionError::Io(std::io::ErrorKind::Other),
        ];
        let expected = errors.len();
        let keys: std::collections::HashSet<_> =
            errors.into_iter().map(file_action_feedback).collect();
        assert_eq!(keys.len(), expected);
        assert!(keys.iter().all(|key| key.starts_with("sidebar.")));
    }

    #[test]
    fn path_text_prefers_a_workspace_relative_form() {
        let root = Path::new("/root");
        let inside = Path::new("/root/alpha/b.md");
        let outside = Path::new("/elsewhere/b.md");
        assert_eq!(path_text(root, inside, false), "alpha/b.md");
        assert_eq!(path_text(root, inside, true), "/root/alpha/b.md");
        assert_eq!(path_text(root, outside, false), "/elsewhere/b.md");
        assert_eq!(path_text(root, root, false), ".");
    }
}
