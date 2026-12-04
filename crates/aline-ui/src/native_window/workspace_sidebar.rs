//! 工作区侧栏：文件树与大纲的视图状态，以及可测试的纯布局步骤。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use aline_app_core::Translator;
use gpui::{
    AnyElement, Context, CursorStyle, Div, DragMoveEvent, EmptyView, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, PathPromptOptions, Role, ScrollHandle, SharedString, Subscription,
    Task, Window, div, prelude::*, px, rgb, rgba,
};

use super::geometry::{ContentMetrics, content_metrics};
use super::readonly_content::{TocEntry, outline_entries};
use super::{
    DialogOutcome, NativeDocumentWindow, OpenFolder, ShowFilesView, ShowOutlineView, ToggleSidebar,
    tokens,
};
use crate::workspace::{
    BulkAction, DirectoryState, ScanRequest, SidebarPreferences, SidebarView, TreeEntry,
    TreeEntryKind, TreeScanError, WorkspaceTree, scan_directory,
};

// 侧栏图标暂用文本字形；具体图形与描边按 V-09 图标专项冻结。
const CHEVRON_EXPANDED: &str = "▾";
const CHEVRON_COLLAPSED: &str = "▸";
const ROW_FILE_SPACER: &str = " ";
const HEADER_NEW_FILE: &str = "＋";
const HEADER_NEW_FOLDER: &str = "⊞";
const HEADER_REFRESH: &str = "⟳";
const HEADER_EXPAND: &str = "⌄";
const HEADER_COLLAPSE: &str = "⌃";
const SIDEBAR_TOGGLE_GLYPH: &str = "▤";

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
    pub(super) pending_actions: SharedString,
}

impl SidebarCopy {
    pub(super) fn new(translator: &Translator) -> Result<Self, String> {
        let text = |key| {
            translator
                .t(key)
                .map(SharedString::from)
                .map_err(|error| error.to_string())
        };
        Ok(Self {
            toggle: text("sidebar.toggle")?,
            files: text("sidebar.files")?,
            outline: text("sidebar.outline")?,
            files_view: text("sidebar.files_view")?,
            outline_view: text("sidebar.outline_view")?,
            no_folder: text("sidebar.no_folder")?,
            open_folder: text("sidebar.open_folder")?,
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
            pending_actions: text("sidebar.pending_actions")?,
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

/// 渲染宽度：窗口变窄时让步于正文最小宽度，但不改写用户选择的存储值。
pub(super) fn effective_width(stored: f32, viewport: f32) -> f32 {
    stored.min((viewport - SIDEBAR_CONTENT_MIN_WIDTH).max(0.0))
}

/// 拖拽中的宽度：以按下时的宽度与指针横坐标为锚，再按存储边界钳制。
pub(super) fn dragged_width(start_width: f32, start_x: f32, current_x: f32) -> f32 {
    clamp_stored_width(start_width + (current_x - start_x))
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

/// 树行的左内边距：首层 5px，每深一层加 13px（UI 规范 §8）。
pub(super) fn row_indent(depth: usize) -> f32 {
    5.0 + 13.0 * depth as f32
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
    resize_anchor: Option<(f32, f32)>,
    synced: Option<(PathBuf, PathBuf)>,
    scroll_to_selection: bool,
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
            _focus_subscriptions: focus_subscriptions,
        }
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
        if !visible {
            // 侧栏子树被移除后不会补发焦点/指针离开事件，树头显隐状态在此复位。
            self.sidebar.clear_actions_reveal();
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
        }
        if view == SidebarView::Outline {
            self.sidebar.clear_actions_reveal();
            if self.sidebar.files_focus.contains_focused(window, cx) {
                self.focus.focus(window, cx);
            }
        }
        self.sync_sidebar_active_document(window, cx);
        cx.notify();
    }

    /// 侧栏占用后的正文区域宽度；隐藏时等于窗口视口宽度。
    pub(super) fn content_area_width(&self, viewport_width: f32) -> f32 {
        if !self.sidebar.preferences.visible() {
            return viewport_width;
        }
        let sidebar = effective_width(self.sidebar.preferences.width(), viewport_width);
        (viewport_width - sidebar).max(0.0)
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

    /// 从文件树打开文件：已打开则定位原标签，图片走预览，其余按只读打开。
    fn open_sidebar_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_change_tab() {
            cx.notify();
            return;
        }
        if !self.state.prepare_open_target() {
            self.update_menu(cx);
            cx.notify();
            return;
        }
        let Some(request) = self.begin_document_selection(cx) else {
            self.abandon_open_target(window, cx);
            self.update_menu(cx);
            cx.notify();
            return;
        };
        let selection: Result<Option<Vec<PathBuf>>, ()> = Ok(Some(vec![path]));
        let preview_allowed = self.preview_enabled();
        if let Some(owner) = self.selection_already_open(&selection) {
            self.state.cancel_open(&request);
            self.abandon_open_target(window, cx);
            if let Some(tab) = self.state.tab_of_owner(owner)
                && self.state.activate_tab(tab)
            {
                self.show_active_tab(window, cx);
            }
            self.update_menu(cx);
            cx.notify();
            return;
        }
        let outcome = self
            .state
            .accept_dialog_routed(&request, selection, preview_allowed);
        if self.state.take_focus_return() {
            self.dialog_return_focus
                .take()
                .unwrap_or_else(|| self.focus.clone())
                .focus(window, cx);
        }
        match outcome {
            DialogOutcome::Read(job) => self.start_read(job, window, cx),
            DialogOutcome::Preview(path) => {
                self.abandon_open_target(window, cx);
                self.open_image(path, window, cx);
            }
            DialogOutcome::Rejected => self.abandon_open_target(window, cx),
        }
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
                    this.set_workspace_root(root, window, cx);
                }
                if let Some(handle) = this.dialog_return_focus.take() {
                    handle.focus(window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// 更换工作区根：清空旧树相关状态，开始根扫描并定位活动文档。
    fn set_workspace_root(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.scan_queue.clear();
        self.sidebar.scan_task = None;
        self.sidebar.expanding_all = false;
        self.sidebar.reveal = None;
        self.sidebar.synced = None;
        self.sidebar.scroll_to_selection = false;
        if let Some(request) = self.sidebar.tree.set_root(Some(root)) {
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
        let Some((start_width, start_x)) = self.sidebar.resize_anchor else {
            return;
        };
        let width = dragged_width(start_width, start_x, f32::from(event.event.position.x));
        let current = self.sidebar.preferences;
        if width == current.width() {
            return;
        }
        self.sidebar.preferences =
            SidebarPreferences::new(current.visible(), width, current.view());
        cx.notify();
    }

    /// 大纲跳转：把标题源码偏移换算成导航目标并落到正文。
    fn jump_to_outline_offset(&mut self, offset: usize, cx: &mut Context<Self>) {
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
        let Some(target) = reader.navigation_target(document, offset) else {
            return;
        };
        self.navigate_to_source(target, cx);
    }

    /// 侧栏整列：视图切换、内容区、底部打开文件夹与右缘拖宽手柄。
    pub(super) fn render_sidebar(&mut self, viewport_width: f32, cx: &mut Context<Self>) -> Div {
        let width = effective_width(self.sidebar.preferences.width(), viewport_width);
        let border = self.appearance.chrome("border", tokens::BORDER);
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
            .bg(rgb(self.appearance.chrome("window", tokens::SURFACE)))
            .border_r_1()
            .border_color(rgb(border))
            .child(self.render_sidebar_switch(cx))
            .child(content)
            .child(self.render_sidebar_footer(cx))
            .child(self.render_sidebar_resize_handle(cx))
    }

    /// 文件/大纲两列切换；选中项用强调色文字与 2px 底边线。
    fn render_sidebar_switch(&self, cx: &mut Context<Self>) -> Div {
        let view = self.sidebar.preferences.view();
        div()
            .h(px(36.0))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .border_b_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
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
            .relative()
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
                    .text_color(rgb(accent))
            })
            .when(!selected, |tab| tab.text_color(rgb(muted)))
            .hover(move |style| style.bg(rgba(hover)))
            .focus(move |style| style.border_color(rgb(accent)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_sidebar_view(view, window, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    this.set_sidebar_view(view, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(label)
            .when(selected, |tab| {
                tab.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.0))
                        .bg(rgb(accent)),
                )
            })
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
        let list = div()
            .id("sidebar-tree")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.sidebar.files_scroll)
            .py_1()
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
            .h(px(36.0))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
                    .child(name),
            );
        if root.is_some() {
            let mut actions = div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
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
        let placeholder = matches!(
            action,
            SidebarHeaderAction::NewFile | SidebarHeaderAction::NewFolder
        );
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
            .aria_label(label)
            .when(placeholder, |button| {
                button.aria_description(copy.pending_actions.clone())
            })
            .focusable()
            .tab_stop(true)
            .text_size(px(13.0))
            .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .hover(move |style| style.bg(rgba(hover)).text_color(rgb(text)))
            .focus(move |style| style.border_color(rgb(accent)))
            .when(placeholder && revealed, |button| button.opacity(0.45))
            .when(revealed && !placeholder, |button| {
                button
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.sidebar_header_action(action, window, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                            this.sidebar_header_action(action, window, cx);
                            cx.stop_propagation();
                        }
                    }))
            })
            .child(glyph)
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
            SidebarHeaderAction::NewFile | SidebarHeaderAction::NewFolder => {}
        }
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
        let accent_soft = (accent << 8) | 0x1A;
        let id = SharedString::from(format!("sidebar-row-{}", path.to_string_lossy()));
        let accessible = SharedString::from(name.clone());
        let chevron = if directory {
            if expanded {
                CHEVRON_EXPANDED
            } else {
                CHEVRON_COLLAPSED
            }
        } else {
            ROW_FILE_SPACER
        };
        let click_path = path.clone();
        let key_path = path.clone();
        div()
            .id(id)
            .role(Role::TreeItem)
            .aria_label(accessible)
            .aria_level(depth + 1)
            .aria_selected(selected)
            .when(directory, |row| row.aria_expanded(expanded))
            .focusable()
            .tab_stop(true)
            .w_full()
            .h(px(24.0))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .pl(px(row_indent(depth)))
            .pr_3()
            .text_size(px(13.0))
            .cursor_pointer()
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .when(selected, |row| {
                row.bg(rgba(accent_soft)).text_color(rgb(accent))
            })
            .when(!selected, |row| row.text_color(rgb(text)))
            .hover(move |style| style.bg(rgba(hover)))
            .focus(move |style| style.border_color(rgb(accent)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate_sidebar_row(click_path.clone(), directory, window, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    this.activate_sidebar_row(key_path.clone(), directory, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .w(px(12.0))
                    .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
                    .child(chevron),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(name)),
            )
            .into_any_element()
    }

    fn render_sidebar_notice_row(&self, label: SharedString, depth: usize) -> Div {
        div()
            .w_full()
            .h(px(24.0))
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
    fn render_sidebar_footer(&self, cx: &mut Context<Self>) -> Div {
        let copy = &self.copy.sidebar;
        let label = copy.open_folder.clone();
        let text = self.appearance.chrome("text", tokens::TEXT);
        let hover = (text << 8) | 0x0D;
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        div()
            .h(px(36.0))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .px_2()
            .border_t_1()
            .border_color(rgb(self.appearance.chrome("border", tokens::BORDER)))
            .child(
                div()
                    .id("sidebar-open-folder")
                    .w_full()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .rounded(px(4.0))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
                    .border_1()
                    .border_color(rgba(tokens::TRANSPARENT_BORDER))
                    .hover(move |style| style.bg(rgba(hover)).text_color(rgb(text)))
                    .focus(move |style| style.border_color(rgb(accent)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_workspace_folder(&OpenFolder, window, cx);
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                            this.open_workspace_folder(&OpenFolder, window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(label),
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
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.sidebar.resize_anchor = Some((
                        this.sidebar.preferences.width(),
                        f32::from(event.position.x),
                    ));
                }),
            )
            .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| EmptyView))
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
                for entry in entries {
                    children.push(self.render_sidebar_outline_row(entry, cx));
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

    fn render_sidebar_outline_row(&self, entry: TocEntry, cx: &mut Context<Self>) -> AnyElement {
        let offset = entry.source.start;
        let level = entry.level;
        let title = SharedString::from(entry.title);
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let text = self.appearance.chrome("text", tokens::TEXT);
        let hover = (text << 8) | 0x0D;
        let indent = 8.0 + 13.0 * f32::from(level.saturating_sub(1));
        div()
            .id(("sidebar-outline-row", offset))
            .role(Role::TreeItem)
            .aria_label(title.clone())
            .aria_level(usize::from(level))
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
            .text_size(px(12.0))
            .text_color(rgb(text))
            .cursor_pointer()
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .hover(move |style| style.bg(rgba(hover)))
            .focus(move |style| style.border_color(rgb(accent)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.jump_to_outline_offset(offset, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    this.jump_to_outline_offset(offset, cx);
                    cx.stop_propagation();
                }
            }))
            .child(div().w_full().min_w_0().truncate().child(title))
            .into_any_element()
    }

    /// 工具栏最左的侧栏开关；激活时沿用强调色底。
    pub(super) fn sidebar_toggle_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = self.copy.sidebar.toggle.clone();
        let visible = self.sidebar.preferences.visible();
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let text = self.appearance.chrome("text", tokens::TEXT);
        let hover = (text << 8) | 0x0D;
        let accent_soft = (accent << 8) | 0x1A;
        div()
            .id("sidebar-toggle")
            .size(px(28.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .role(Role::Button)
            .aria_label(label)
            .aria_expanded(visible)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .text_size(px(15.0))
            .when(visible, |button| {
                button.bg(rgba(accent_soft)).text_color(rgb(accent))
            })
            .when(!visible, |button| button.text_color(rgb(text)))
            .hover(move |style| style.bg(rgba(hover)))
            .focus(move |style| style.border_color(rgb(accent)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_sidebar(&ToggleSidebar, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    this.toggle_sidebar(&ToggleSidebar, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(SIDEBAR_TOGGLE_GLYPH)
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
        DirectoryNotice, RevealStep, SidebarRow, clamp_stored_width, effective_width, flatten_rows,
        reveal_step, selection_child_index,
    };
    use crate::workspace::{TreeEntry, TreeEntryKind, TreeScanError, WorkspaceTree};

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
}
