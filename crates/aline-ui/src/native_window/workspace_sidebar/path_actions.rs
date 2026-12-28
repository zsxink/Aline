//! 树路径事务的原生入口。拖放、键盘选择和重命名共用同一确认与发布路径。

use std::path::{Path, PathBuf};

use aline_source::fs::{FileIdentity, file_identity};
use aline_source::{ExclusiveMoveError, ExclusiveMoveOutcome, PublishedMove};
use gpui::{
    AnyWindowHandle, App, Context, Div, PathPromptOptions, PromptButton, PromptLevel, Render,
    SharedString, Stateful, Window, WindowHandle, div, prelude::*, px, rgb,
};

use super::{CreateKind, FileMenuAction, NativeDocumentWindow, tokens};
use crate::application::trash_service::{TrashSettlement, trash_service};
use crate::document::{CaseSensitivity, ExternalCheckIntent, volume_case_sensitivity};
use crate::workspace::{
    MoveError, MovePlan, MoveRequest, TrackedPath, TrashConfirmation, TrashDocument,
    apply_published_move, plan_move, rebase_path, trash_detail,
};

pub(super) const PATH_MESSAGE_KEYS: [&str; 20] = [
    "sidebar.rename",
    "sidebar.move_to",
    "sidebar.move_confirm",
    "sidebar.move_impact",
    "sidebar.move_done",
    "sidebar.move_invalid",
    "sidebar.move_busy",
    "sidebar.move_changed",
    "sidebar.move_unconfirmed",
    "sidebar.move_cross_volume",
    "sidebar.trash",
    "sidebar.trash_confirm",
    "sidebar.trash_impact",
    "sidebar.trash_impact_open",
    "sidebar.trash_done",
    "sidebar.trash_failed",
    "sidebar.trash_unavailable",
    "sidebar.trash_dirty",
    "sidebar.trash_busy",
    "sidebar.trash_changed",
];

#[derive(Clone)]
pub(super) struct TreeDrag {
    pub(super) origin: crate::WindowId,
    pub(super) source: PathBuf,
}

/// 回收站结算反馈的落点：优先发起窗口，发起窗口已关闭时退回第一个存活文档窗口。
fn preferred_feedback_index<T: PartialEq>(items: &[T], preferred: &T) -> Option<usize> {
    items
        .iter()
        .position(|item| item == preferred)
        .or_else(|| (!items.is_empty()).then_some(0))
}

impl TreeDrag {
    pub(super) const fn new(origin: crate::WindowId, source: PathBuf) -> Self {
        Self { origin, source }
    }
}

pub(super) struct TreeDragLabel(SharedString);

impl TreeDragLabel {
    pub(super) fn new(name: String) -> Self {
        Self(name.into())
    }
}

impl Render for TreeDragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .text_size(px(13.0))
            .border_1()
            .border_color(rgb(tokens::BORDER))
            .bg(rgb(tokens::SURFACE))
            .text_color(rgb(tokens::TEXT))
            .child(self.0.clone())
    }
}

/// 选择和确认之间冻结已观察的父目录与源身份；发布前重新比对。
#[derive(Debug)]
struct MoveConfirmation {
    root: PathBuf,
    destination_parent: FileIdentity,
    source_parent: FileIdentity,
    plan: MovePlan,
}

impl MoveConfirmation {
    fn prepare(
        root: PathBuf,
        request: &MoveRequest,
        documents: &[TrackedPath],
    ) -> Result<Self, &'static str> {
        let Some((source_parent, destination_parent)) = request
            .source()
            .parent()
            .zip(request.destination().parent())
        else {
            return Err("sidebar.move_invalid");
        };
        let case = volume_case_sensitivity(destination_parent);
        let plan = plan_move(request, &root, case, documents, &[]).map_err(move_error_message)?;
        let source_parent = file_identity(source_parent).map_err(|_| "sidebar.move_changed")?;
        let destination_parent =
            file_identity(destination_parent).map_err(|_| "sidebar.move_changed")?;
        if plan.has_pending_work() {
            return Err("sidebar.move_busy");
        }
        if source_parent.dev != destination_parent.dev {
            return Err("sidebar.move_cross_volume");
        }
        Ok(Self {
            root,
            destination_parent,
            source_parent,
            plan,
        })
    }

    fn revalidate(&self, fresh: &Self) -> Result<(), &'static str> {
        if self.source_parent != fresh.source_parent
            || self.destination_parent != fresh.destination_parent
            || self.plan.source_identity() != fresh.plan.source_identity()
        {
            return Err("sidebar.move_changed");
        }
        Ok(())
    }
}

fn move_error_message(error: MoveError) -> &'static str {
    match error {
        MoveError::DestinationOccupied => "sidebar.error_already_exists",
        MoveError::SourceMissing => "sidebar.error_source_missing",
        MoveError::MissingDestinationParent => "sidebar.error_missing_directory",
        MoveError::OutsideWorkspace => "sidebar.error_outside_workspace",
        MoveError::Io(std::io::ErrorKind::PermissionDenied) => "sidebar.error_permission_denied",
        MoveError::Io(_) => "sidebar.error_io",
        MoveError::SourceChanged => "sidebar.move_changed",
        _ => "sidebar.move_invalid",
    }
}

fn publish_error_message(error: ExclusiveMoveError) -> &'static str {
    match error {
        ExclusiveMoveError::SourceChanged => "sidebar.move_changed",
        ExclusiveMoveError::SourceMissing => "sidebar.error_source_missing",
        ExclusiveMoveError::TargetOccupied => "sidebar.error_already_exists",
        ExclusiveMoveError::PermissionDenied => "sidebar.error_permission_denied",
        ExclusiveMoveError::CrossVolume => "sidebar.move_cross_volume",
        ExclusiveMoveError::Io(_) => "sidebar.error_io",
        _ => "sidebar.move_invalid",
    }
}

impl NativeDocumentWindow {
    pub(super) fn path_message(&self, key: &'static str) -> SharedString {
        self.copy.sidebar.message(key).unwrap_or_default()
    }

    fn path_feedback(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.publish_sidebar_feedback(key, cx);
        cx.notify();
    }

    pub(super) fn sidebar_path_action(
        &mut self,
        action: FileMenuAction,
        source: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            FileMenuAction::Rename => {
                if let Some(parent) = source.parent().map(Path::to_path_buf) {
                    self.open_sidebar_name_dialog(
                        CreateKind::File,
                        parent,
                        Some(source),
                        window,
                        cx,
                    );
                }
            }
            FileMenuAction::Move => self.choose_move_directory(source, window, cx),
            FileMenuAction::Trash => self.confirm_sidebar_trash(source, window, cx),
            _ => {}
        }
    }

    fn choose_move_directory(
        &mut self,
        source: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog_task.is_some() || self.sidebar.path_prompt.is_some() {
            return;
        }
        let root = self.sidebar.tree.root().map(Path::to_path_buf);
        let Some(expected) = file_identity(&source).ok() else {
            self.path_feedback("sidebar.error_source_missing", cx);
            return;
        };
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.path_message("sidebar.move_to")),
        });
        let return_focus = window.focused(cx);
        self.dialog_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let target = response
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|paths| paths.into_iter().next());
            let _ = weak.update_in(cx, |this, window, cx| {
                this.dialog_task = None;
                if let Some(focus) = return_focus {
                    focus.focus(window, cx);
                }
                let Some(directory) = target else {
                    cx.notify();
                    return;
                };
                if this.sidebar.tree.root() != root.as_deref()
                    || file_identity(&source).ok() != Some(expected)
                {
                    this.path_feedback("sidebar.move_changed", cx);
                    return;
                }
                if let Some(destination) = source.file_name().map(|name| directory.join(name)) {
                    this.confirm_sidebar_move(source, destination, window, cx);
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn sidebar_drop_row(
        &self,
        row: Stateful<Div>,
        directory: PathBuf,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let window_id = self.state.window();
        let drop_directory = directory.clone();
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        row.drag_over(move |style, drag: &TreeDrag, _, _| {
            if drag.origin != window_id
                || directory.starts_with(&drag.source)
                || drag.source.parent() == Some(directory.as_path())
            {
                style.cursor(gpui::CursorStyle::OperationNotAllowed)
            } else {
                style.border_2().border_color(rgb(accent))
            }
        })
        .on_drop(cx.listener(move |this, drag: &TreeDrag, window, cx| {
            if drag.origin != window_id {
                this.path_feedback("sidebar.error_outside_workspace", cx);
            } else if let Some(destination) = drag
                .source
                .file_name()
                .map(|name| drop_directory.join(name))
            {
                this.confirm_sidebar_move(drag.source.clone(), destination, window, cx);
            }
        }))
    }

    pub(super) fn confirm_sidebar_move(
        &mut self,
        source: PathBuf,
        destination: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.path_prompt.is_some() || window.has_active_prompt() {
            return;
        }
        let Some(root) = self.sidebar.tree.root().map(Path::to_path_buf) else {
            return;
        };
        let request = MoveRequest::new(source, destination);
        let documents = self.tracked_path_documents(window, cx);
        let prepared = match MoveConfirmation::prepare(root, &request, &documents) {
            Ok(prepared) => prepared,
            Err(key) => {
                self.path_feedback(key, cx);
                return;
            }
        };
        let detail = format!(
            "{}\n{} → {}",
            self.path_message("sidebar.move_impact"),
            request.source().display(),
            request.destination().display()
        );
        let response = window.prompt(
            PromptLevel::Warning,
            &self.path_message("sidebar.move_confirm"),
            Some(&detail),
            &[
                PromptButton::cancel(self.copy.sidebar.create_cancel.clone()),
                PromptButton::new(self.path_message("sidebar.move_confirm")),
            ],
            cx,
        );
        let return_focus = window.focused(cx);
        self.sidebar.path_prompt = Some(cx.spawn_in(window, async move |weak, cx| {
            let choice = response.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.sidebar.path_prompt = None;
                if let Some(focus) = return_focus {
                    focus.focus(window, cx);
                }
                if choice == Ok(1) {
                    this.publish_sidebar_move(prepared, request, window, cx);
                }
            });
        }));
    }

    fn publish_sidebar_move(
        &mut self,
        prepared: MoveConfirmation,
        request: MoveRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.tree.root() != Some(prepared.root.as_path()) {
            self.path_feedback("sidebar.move_changed", cx);
            return;
        }
        let documents = self.tracked_path_documents(window, cx);
        let fresh = MoveConfirmation::prepare(prepared.root.clone(), &request, &documents)
            .and_then(|fresh| {
                prepared.revalidate(&fresh)?;
                Ok(fresh)
            });
        let fresh = match fresh {
            Ok(fresh) => fresh,
            Err(key) => {
                self.path_feedback(key, cx);
                return;
            }
        };
        let case = fresh.plan.case_sensitivity();
        // 复核、排他 rename 与状态提交在同一次 UI 调度内完成。未确认时先进入外改复查。
        match fresh.plan.publish() {
            ExclusiveMoveOutcome::Published(published) => {
                let mut updated = true;
                for handle in Self::other_path_windows(window, cx) {
                    updated &= handle
                        .update(cx, |this, window, cx| {
                            this.apply_sidebar_move(&published, case, window, cx)
                        })
                        .unwrap_or(false);
                }
                updated &= self.apply_sidebar_move(&published, case, window, cx);
                if updated {
                    self.after_sidebar_file_success(
                        published.destination().to_path_buf(),
                        window,
                        cx,
                    );
                    self.path_feedback("sidebar.move_done", cx);
                } else {
                    self.path_feedback("sidebar.move_unconfirmed", cx);
                }
            }
            ExclusiveMoveOutcome::Unpublished(error) => {
                self.path_feedback(publish_error_message(error), cx);
            }
            ExclusiveMoveOutcome::PublishedUnverified(unverified) => {
                self.recheck_moved_source(unverified.source(), case, window, cx);
                for handle in Self::other_path_windows(window, cx) {
                    let _ = handle.update(cx, |this, window, cx| {
                        this.recheck_moved_source(unverified.source(), case, window, cx);
                    });
                }
                self.path_feedback("sidebar.move_unconfirmed", cx);
            }
        }
    }

    fn other_path_windows(window: &Window, cx: &Context<Self>) -> Vec<WindowHandle<Self>> {
        let current = window.window_handle();
        cx.windows()
            .into_iter()
            .filter(|handle| *handle != current)
            .filter_map(|handle| handle.downcast::<Self>())
            .collect()
    }

    fn tracked_path_documents(&self, window: &Window, cx: &Context<Self>) -> Vec<TrackedPath> {
        let mut documents = Vec::new();
        self.append_tracked_documents(&mut documents);
        for handle in Self::other_path_windows(window, cx) {
            if let Ok(other) = handle.read(cx) {
                other.append_tracked_documents(&mut documents);
            }
        }
        documents
    }

    fn append_tracked_documents(&self, documents: &mut Vec<TrackedPath>) {
        documents.extend(self.state.sessions.owners().filter_map(|owner| {
            let document = self.state.sessions.session(owner)?.document()?;
            Some(TrackedPath::new(
                document.path(),
                document.check_rebind_after_move().is_err(),
            ))
        }));
    }

    fn apply_sidebar_move(
        &mut self,
        published: &PublishedMove,
        case: CaseSensitivity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let old_root = self.sidebar.tree.root().map(Path::to_path_buf);
        let Ok(report) = apply_published_move(
            published,
            case,
            &mut self.state.sessions,
            std::slice::from_mut(&mut self.sidebar.tree),
        ) else {
            self.recheck_moved_source(published.source(), case, window, cx);
            self.path_feedback("sidebar.move_unconfirmed", cx);
            return false;
        };
        let active_tab = self.state.active_tab();
        if report
            .documents()
            .iter()
            .any(|owner| Some(owner.tab()) == active_tab)
            && let Some(name) = self.state.active_document_path().and_then(Path::file_name)
        {
            let name = SharedString::from(name.to_string_lossy().into_owned());
            window.set_window_title(name.as_ref());
            self.loaded_name = Some(name);
        }
        if !report.documents().is_empty() {
            self.reschedule_sessions(window, cx);
        }
        let images: Vec<_> = self
            .state
            .tabs
            .entries()
            .filter_map(|entry| {
                let path = rebase_path(
                    entry.image_path()?,
                    published.source(),
                    published.destination(),
                    case,
                )?;
                Some((entry.id(), path))
            })
            .collect();
        for (tab, path) in images {
            self.state.tabs.rebind_image_path(tab, path.clone());
            if Some(tab) == active_tab
                && let Some(name) = path.file_name()
            {
                window.set_window_title(name.to_string_lossy().as_ref());
            }
            if let Some(request) = self
                .image_tabs
                .slot_mut(tab)
                .and_then(|slot| slot.rebind_path(path.clone()))
                && let Some(version) = super::super::file_version(&path)
            {
                self.spawn_preview_load(
                    super::super::ImageLoad {
                        tab,
                        request,
                        path,
                        version,
                        generation: self.plugins.plugin_generation(),
                    },
                    window,
                    cx,
                );
            }
        }
        if old_root.as_deref() != self.sidebar.tree.root() {
            let root = self.sidebar.tree.root().map(Path::to_path_buf);
            self.record_workspace_root(root, cx);
        }
        if !report.scans().is_empty() {
            self.sidebar.scan_queue.clear();
            self.sidebar.scan_task = None;
            self.sidebar.synced = None;
            self.sidebar.reveal = self.sidebar.tree.selected().map(Path::to_path_buf);
            self.sidebar
                .scan_queue
                .extend(report.scans().iter().map(|(_, scan)| scan.clone()));
            self.pump_sidebar_scans(window, cx);
        }
        let asset_context = self.current_asset_context();
        self.asset_preview.synchronize(asset_context, cx);
        self.update_menu(cx);
        cx.notify();
        true
    }

    fn recheck_moved_source(
        &mut self,
        source: &Path,
        case: CaseSensitivity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owners: Vec<_> = self.state.sessions.owners().collect();
        for owner in owners {
            if let Some(document) = self
                .state
                .sessions
                .session_mut(owner)
                .and_then(|session| session.document_mut())
                && rebase_path(document.path(), source, source, case).is_some()
            {
                document.note_workspace_path_uncertain();
                self.check_external_for(owner, ExternalCheckIntent::Retry, window, cx);
            }
        }
        self.refresh_sidebar_tree(window, cx);
    }

    fn confirm_sidebar_trash(
        &mut self,
        source: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog_task.is_some()
            || self.sidebar.path_prompt.is_some()
            || self.sidebar.tasks.busy()
            || window.has_active_prompt()
        {
            return;
        }
        let Some(root) = self.sidebar.tree.root().map(Path::to_path_buf) else {
            return;
        };
        let Some(parent) = source.parent().map(Path::to_path_buf) else {
            self.path_feedback("sidebar.error_no_path", cx);
            return;
        };
        let case = volume_case_sensitivity(&parent);
        let documents = self.collect_trash_candidates(&source, case, window, cx);
        let prepared = match TrashConfirmation::prepare(&root, &source, case, &documents) {
            Ok(prepared) => prepared,
            Err(key) => {
                self.path_feedback(key, cx);
                return;
            }
        };
        let impact = self.path_message("sidebar.trash_impact");
        let open_documents = self.path_message("sidebar.trash_impact_open");
        let detail = trash_detail(
            &impact,
            &open_documents,
            prepared.source(),
            prepared.documents(),
        );
        let response = window.prompt(
            PromptLevel::Warning,
            &self.path_message("sidebar.trash_confirm"),
            Some(&detail),
            &[
                PromptButton::cancel(self.copy.sidebar.create_cancel.clone()),
                PromptButton::new(self.path_message("sidebar.trash_confirm")),
            ],
            cx,
        );
        let return_focus = window.focused(cx);
        self.sidebar.path_prompt = Some(cx.spawn_in(window, async move |weak, cx| {
            let choice = response.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.sidebar.path_prompt = None;
                if let Some(focus) = return_focus {
                    focus.focus(window, cx);
                }
                if choice == Ok(1) {
                    this.publish_sidebar_trash(prepared, case, window, cx);
                }
            });
        }));
    }

    /// 收集本窗口内位于删除源之下的已打开文档及其脏/在途状态。
    fn append_trash_candidates(
        &mut self,
        source: &Path,
        case: CaseSensitivity,
        documents: &mut Vec<TrashDocument>,
    ) {
        let owners: Vec<_> = self.state.sessions.owners().collect();
        for owner in owners {
            let Some(document) = self
                .state
                .sessions
                .session_mut(owner)
                .and_then(|session| session.document_mut())
            else {
                continue;
            };
            let path = document.path().to_path_buf();
            if rebase_path(&path, source, source, case).is_none() {
                continue;
            }
            let busy = document.check_rebind_after_move().is_err();
            let dirty = document.tab_modified();
            documents.push(TrashDocument::new(path, dirty, busy));
        }
    }

    /// 跨窗口收集受影响文档；同一文件在两个窗口打开时由预检去重。
    fn collect_trash_candidates(
        &mut self,
        source: &Path,
        case: CaseSensitivity,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<TrashDocument> {
        let mut documents = Vec::new();
        self.append_trash_candidates(source, case, &mut documents);
        for handle in Self::other_path_windows(window, cx) {
            let _ = handle.update(cx, |this, _, _| {
                this.append_trash_candidates(source, case, &mut documents);
            });
        }
        documents
    }

    /// 标记/清除本窗口内受影响文档的回收站在途暂停。
    fn set_workspace_trash_in_flight(
        &mut self,
        source: &Path,
        documents: &[PathBuf],
        case: CaseSensitivity,
        in_flight: bool,
    ) {
        let owners: Vec<_> = self.state.sessions.owners().collect();
        for owner in owners {
            let Some(document) = self
                .state
                .sessions
                .session_mut(owner)
                .and_then(|session| session.document_mut())
            else {
                continue;
            };
            let path = document.path().to_path_buf();
            if !documents.iter().any(|expected| expected == &path) {
                continue;
            }
            if rebase_path(&path, source, source, case).is_none() {
                continue;
            }
            if in_flight {
                document.begin_workspace_trash();
            } else {
                document.cancel_workspace_trash();
            }
        }
    }

    /// 跨窗口标记/清除回收站在途暂停；与候选收集使用同一路径判定。
    fn set_workspace_trash_in_flight_across_windows(
        &mut self,
        source: &Path,
        documents: &[PathBuf],
        case: CaseSensitivity,
        in_flight: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        for handle in Self::other_path_windows(window, cx) {
            let _ = handle.update(cx, |this, _, _| {
                this.set_workspace_trash_in_flight(source, documents, case, in_flight);
            });
        }
        self.set_workspace_trash_in_flight(source, documents, case, in_flight);
    }

    fn publish_sidebar_trash(
        &mut self,
        prepared: TrashConfirmation,
        case: CaseSensitivity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.sidebar.tree.root().map(Path::to_path_buf) else {
            self.path_feedback("sidebar.trash_changed", cx);
            return;
        };
        let documents = self.collect_trash_candidates(prepared.source(), case, window, cx);
        let fresh = TrashConfirmation::prepare(&root, prepared.source(), case, &documents)
            .and_then(|fresh| {
                prepared.revalidate(&fresh)?;
                Ok(fresh)
            });
        let fresh = match fresh {
            Ok(fresh) => fresh,
            Err(key) => {
                self.path_feedback(key, cx);
                return;
            }
        };
        let source = fresh.source().to_path_buf();
        let documents = fresh.documents().to_vec();
        // 平台移动作业与后续编辑/保存/重绑互斥：先覆盖全部窗口标记在途，
        // 结算失败或取消时再统一清除。
        self.set_workspace_trash_in_flight_across_windows(
            &source, &documents, case, true, window, cx,
        );
        let service = trash_service(cx);
        let target = source.clone();
        let origin = window.window_handle();
        let work = cx.background_executor().spawn(async move {
            let outcome = service.trash(&target);
            outcome.settle(&target)
        });
        self.sidebar.tasks.trash_settling = true;
        // 结算必须在发起窗口关闭后仍能到达其他窗口；任务 detach 到应用上下文，
        // 不挂在侧栏瞬时任务槽上，也不随窗口实体销毁而取消。
        cx.spawn(async move |_, cx| {
            let settlement = work.await;
            cx.update(|cx| {
                Self::settle_sidebar_trash_across_windows(
                    settlement, &source, &documents, case, origin, cx,
                );
            });
        })
        .detach();
        cx.notify();
    }

    /// 回收站结算不依赖发起窗口是否仍存活：对每个仍存在的文档窗口应用结果，
    /// 成功时进入缺失呈现，拒绝或不可用时清除全部窗口的在途标记。
    fn settle_sidebar_trash_across_windows(
        settlement: TrashSettlement,
        source: &Path,
        documents: &[PathBuf],
        case: CaseSensitivity,
        origin: AnyWindowHandle,
        cx: &mut App,
    ) {
        let mut windows = Vec::new();
        for handle in cx.windows() {
            let Some(typed) = handle.downcast::<Self>() else {
                continue;
            };
            windows.push((handle == origin, typed));
        }
        let mut delivered = Vec::new();
        for (is_origin, handle) in windows {
            if handle
                .update(cx, |this, window, cx| {
                    if is_origin {
                        this.sidebar.tasks.trash_settling = false;
                    }
                    match settlement {
                        TrashSettlement::Applied => {
                            this.apply_sidebar_trash(source, documents, case, window, cx);
                        }
                        TrashSettlement::Unavailable | TrashSettlement::Failed => {
                            this.set_workspace_trash_in_flight(source, documents, case, false);
                        }
                    }
                })
                .is_ok()
            {
                delivered.push((is_origin, handle));
            }
        }
        let origins: Vec<bool> = delivered.iter().map(|(is_origin, _)| *is_origin).collect();
        let Some(index) = preferred_feedback_index(&origins, &true) else {
            return;
        };
        let key = match settlement {
            TrashSettlement::Applied => "sidebar.trash_done",
            TrashSettlement::Unavailable => "sidebar.trash_unavailable",
            TrashSettlement::Failed => "sidebar.trash_failed",
        };
        let _ = delivered[index]
            .1
            .update(cx, |this, _, cx| this.path_feedback(key, cx));
    }

    /// 回收站成功后：相关文档进入缺失呈现，树回落到源父目录。
    ///
    /// 另一窗口的根位于被删目录之内时关闭该窗口的工作区；其余窗口刷新树。
    /// 文档内容、历史与恢复材料不被改写或删除。
    fn apply_sidebar_trash(
        &mut self,
        source: &Path,
        documents: &[PathBuf],
        case: CaseSensitivity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owners: Vec<_> = self.state.sessions.owners().collect();
        for owner in owners {
            let Some(document) = self
                .state
                .sessions
                .session_mut(owner)
                .and_then(|session| session.document_mut())
            else {
                continue;
            };
            let path = document.path().to_path_buf();
            if !documents.iter().any(|expected| expected == &path) {
                continue;
            }
            if rebase_path(&path, source, source, case).is_none() {
                continue;
            }
            let _ = document.note_workspace_path_missing();
        }
        let root_gone = self
            .sidebar
            .tree
            .root()
            .is_some_and(|root| rebase_path(root, source, source, case).is_some());
        if root_gone {
            self.set_workspace_root(None, window, cx);
            self.record_workspace_root(None, cx);
            self.update_menu(cx);
            cx.notify();
            return;
        }
        if let Some(parent) = source.parent().map(Path::to_path_buf).filter(|parent| {
            self.sidebar
                .tree
                .root()
                .is_some_and(|root| parent.starts_with(root))
        }) {
            self.sidebar.synced = self
                .sidebar
                .tree
                .root()
                .map(|root| (root.to_path_buf(), parent.clone()));
            self.sidebar.tree.select(Some(parent.clone()));
            self.sidebar.reveal = Some(parent);
        }
        self.sidebar.scan_queue.clear();
        self.sidebar.scan_task = None;
        self.refresh_sidebar_tree(window, cx);
        self.drive_sidebar_reveal();
        self.pump_sidebar_scans(window, cx);
        self.update_menu(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::preferred_feedback_index;

    #[test]
    fn trash_feedback_prefers_the_origin_and_falls_back_to_a_surviving_window() {
        assert_eq!(
            preferred_feedback_index(&[false, true, false], &true),
            Some(1),
            "发起窗口仍存在时反馈留在发起窗口"
        );
        assert_eq!(
            preferred_feedback_index(&[false, false], &true),
            Some(0),
            "发起窗口已关闭时反馈退回第一个存活文档窗口"
        );
        assert_eq!(
            preferred_feedback_index::<bool>(&[], &true),
            None,
            "没有文档窗口时没有反馈目标"
        );
    }
}
