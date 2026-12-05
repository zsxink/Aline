//! 移动成功后的跨窗口路径更新。
//!
//! 发布结果只消费一次：以同一份源/目标映射更新所有窗口的文档会话、图片预览
//! 与文件树。文档重绑保留身份、基线、文本、历史与 dirty，不伪造保存；树与
//! 预览的路径缓存随移动失效。打开目标注册表以文件身份为键，同卷移动不改变
//! 身份，因此无需改写；跨卷复制删除不在此列。

use std::error::Error;
use std::fmt;
use std::path::PathBuf;

use aline_source::PublishedMove;

use crate::document::{CaseSensitivity, MarkdownSessions, RebindPathError, SessionOwner};
use crate::image_preview::PreviewSlot;

use super::move_plan::rebase_path;
use super::tree::{ScanRequest, WorkspaceTree};

/// 一次成功移动在各窗口造成的路径更新结果。
#[derive(Debug, Default)]
pub(crate) struct PathUpdateReport {
    documents: Vec<SessionOwner>,
    previews: Vec<usize>,
    preview_reloads: Vec<(usize, u64)>,
    scans: Vec<(usize, ScanRequest)>,
}

impl PathUpdateReport {
    /// 已重绑路径的文档会话，按会话插入顺序。
    pub(crate) fn documents(&self) -> &[SessionOwner] {
        &self.documents
    }

    /// 已重绑路径的预览槽下标；原生接线（6.4）前只由 crate 内测试读取。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn previews(&self) -> &[usize] {
        &self.previews
    }

    /// 需要重新加载的预览槽下标及新请求编号；就绪预览只换路径不重载。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn preview_reloads(&self) -> &[(usize, u64)] {
        &self.preview_reloads
    }

    /// 需要重扫的树下标及新根扫描请求。
    pub(crate) fn scans(&self) -> &[(usize, ScanRequest)] {
        &self.scans
    }
}

/// 路径更新被拒绝的原因；拒绝时整体不改动任何窗口状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PathUpdateError {
    /// 某文档的保存协调器不能重绑（在途、关闭或发布未确认）。
    Document {
        owner: SessionOwner,
        error: RebindPathError,
    },
}

impl fmt::Display for PathUpdateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Document { owner, error } => {
                write!(formatter, "移动后无法更新文档 {owner:?} 的路径: {error}")
            }
        }
    }
}

impl Error for PathUpdateError {}

/// 用已确认的移动事实更新所有窗口的文档、预览与文件树。
///
/// 先对所有受影响文档做重绑预检，任一拒绝即整体返回错误且不改动任何状态；
/// 预检通过后逐项应用。文档只换路径并递增路径代次，保留身份、读盘基线、
/// 当前文本、历史与 dirty；预览与树按同一映射重绑并让旧缓存/请求失效。
pub(crate) fn apply_published_move(
    published: &PublishedMove,
    case: CaseSensitivity,
    sessions: &mut MarkdownSessions,
    previews: &mut [PreviewSlot],
    trees: &mut [WorkspaceTree],
) -> Result<PathUpdateReport, PathUpdateError> {
    let source = published.source();
    let destination = published.destination();

    let owners: Vec<SessionOwner> = sessions.owners().collect();
    let mut planned: Vec<(SessionOwner, PathBuf)> = Vec::new();
    for owner in owners {
        let Some(document) = sessions
            .session(owner)
            .and_then(|session| session.document())
        else {
            continue;
        };
        let Some(new_path) = rebase_path(document.path(), source, destination, case) else {
            continue;
        };
        document
            .check_rebind_after_move()
            .map_err(|error| PathUpdateError::Document { owner, error })?;
        planned.push((owner, new_path));
    }

    let mut report = PathUpdateReport::default();
    for (owner, new_path) in planned {
        let document = sessions
            .session_mut(owner)
            .and_then(|session| session.document_mut());
        let Some(document) = document else {
            continue;
        };
        document
            .rebind_path_after_move(new_path)
            .map_err(|error| PathUpdateError::Document { owner, error })?;
        report.documents.push(owner);
    }

    for (index, preview) in previews.iter_mut().enumerate() {
        let Some(path) = preview.path() else {
            continue;
        };
        let Some(new_path) = rebase_path(path, source, destination, case) else {
            continue;
        };
        if let Some(request) = preview.rebind_path(new_path) {
            report.preview_reloads.push((index, request));
        }
        report.previews.push(index);
    }

    for (index, tree) in trees.iter_mut().enumerate() {
        if let Some(request) = tree.rebase_after_move(source, destination, case) {
            report.scans.push((index, request));
        }
    }

    Ok(report)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use aline_buffer::{HistoryBudget, LineIndexBudget, SelectionSpec, TextBudget};
    use aline_markdown::{ParseBudget, ParseConfig};
    use aline_source::{BaselineId, ExclusiveMoveOutcome, StorageBudget};

    use crate::document::{
        CaseSensitivity, DocLimits, DocumentId, MarkdownSessions, OpenDisposition,
        ReadonlyOpenLimits, ReadonlySession, RebindPathError, RecoveredPath, RecoveryConfig,
        RecoveryRoot, RecoveryStart, RecoveryStore, SaveCommand, SaveResult, SessionOwner, TabId,
        UnavailableResources, WindowId,
    };
    use crate::image_preview::{
        FileVersion, ImageSize, PreviewPhase, PreviewSlot, PreviewViewport,
    };

    use super::super::move_plan::{MoveRequest, TrackedPath, plan_move};
    use super::super::test_support::TempWorkspace;
    use super::super::tree::{TreeEntry, TreeEntryKind, WorkspaceTree};
    use super::{PathUpdateError, apply_published_move};

    fn owner(window: u64, tab: u64) -> SessionOwner {
        SessionOwner::new(WindowId::from_value(window), TabId::from_value(tab))
    }

    fn editable_limits() -> ReadonlyOpenLimits {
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
        .with_editing()
    }

    fn open_editable(path: &Path) -> Result<ReadonlySession, Box<dyn Error>> {
        let mut session = ReadonlySession::new(editable_limits());
        let request = session.request_open()?;
        let job = session
            .accept_selection(&request, Some(vec![path.to_path_buf()]))?
            .ok_or("应生成打开工作")?;
        if !matches!(session.accept_open(job.run()), OpenDisposition::Applied) {
            return Err("打开应成功发布可编辑文档".into());
        }
        Ok(session)
    }

    fn open_editable_with_recovery(
        path: &Path,
        store: &RecoveryStore,
    ) -> Result<ReadonlySession, Box<dyn Error>> {
        let mut session = ReadonlySession::new(editable_limits());
        session
            .configure_recovery(Some(RecoveryConfig {
                store: store.clone(),
                resources: Arc::new(UnavailableResources),
            }))
            .map_err(|error| format!("{error:?}"))?;
        let request = session.request_open()?;
        let job = session
            .accept_selection(&request, Some(vec![path.to_path_buf()]))?
            .ok_or("应生成打开工作")?;
        if !matches!(session.accept_open(job.run()), OpenDisposition::Applied) {
            return Err("打开应成功发布可编辑文档".into());
        }
        Ok(session)
    }

    fn make_dirty(session: &mut ReadonlySession) -> Result<(), Box<dyn Error>> {
        let document = session.document_mut().ok_or("应存在可编辑文档")?;
        let len = document.baseline().source().len();
        document
            .edit_core()?
            .open_block(0..len, SelectionSpec::new(0, 0))?;
        document.edit_core()?.type_text(1, "A", 0)?;
        Ok(())
    }

    struct DocumentFacts {
        id: DocumentId,
        baseline: BaselineId,
        path: PathBuf,
        text: String,
        selection: SelectionSpec,
        undo_depth: usize,
        history_nodes: usize,
        dirty: bool,
    }

    fn document_facts(session: &mut ReadonlySession) -> Result<DocumentFacts, Box<dyn Error>> {
        let document = session.document_mut().ok_or("应存在可编辑文档")?;
        let snapshot = document.current_snapshot()?;
        let text = snapshot.full_text(TextBudget::new(4096))?;
        let dirty = document
            .persistence_is_dirty(&snapshot)
            .ok_or("应存在保存协调器")?;
        Ok(DocumentFacts {
            id: document.core().document_id().clone(),
            baseline: document.baseline().id().clone(),
            path: document.path().to_path_buf(),
            text,
            selection: document.core().current_selection(),
            undo_depth: document.core().undo_depth(),
            history_nodes: document.core().history_node_count(),
            dirty,
        })
    }

    fn entry(path: PathBuf, kind: TreeEntryKind) -> Result<TreeEntry, Box<dyn Error>> {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or_else(|| format!("缺少文件名: {}", path.display()))?;
        TreeEntry::new(path, kind).ok_or_else(|| format!("无法构造条目: {name}").into())
    }

    fn save(session: &mut ReadonlySession) -> Result<SaveResult, Box<dyn Error>> {
        let document = session.document_mut().ok_or("应存在可编辑文档")?;
        let completion = match document.request_save_command() {
            SaveCommand::Run(job) => job.run(),
            SaveCommand::Wait(_) => return Err("无组合输入时应直接生成保存工作".into()),
            SaveCommand::Rejected(rejection) => {
                return Err(format!("保存被拒绝: {rejection:?}").into());
            }
        };
        Ok(document.settle_save_command(completion))
    }

    #[test]
    fn moving_a_directory_rebinds_documents_previews_and_trees_across_windows()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("path-update")?;
        let project = workspace.path().join("project");
        let archive = workspace.path().join("archive");
        let sub = project.join("sub");
        fs::create_dir(&project)?;
        fs::create_dir(&archive)?;
        fs::create_dir(&sub)?;
        let notes = project.join("notes.md");
        let other = project.join("other.md");
        let picture = project.join("pic.png");
        let keep = workspace.path().join("keep.md");
        fs::write(&notes, b"notes\n")?;
        fs::write(&other, b"other\n")?;
        fs::write(&picture, b"png-bytes")?;
        fs::write(&keep, b"keep\n")?;

        let recovery_dir = workspace.path().join("recovery");
        fs::create_dir(&recovery_dir)?;
        let store = RecoveryStore::open(
            RecoveryRoot::open(&recovery_dir).map_err(|error| format!("{error:?}"))?,
        )
        .map_err(|error| format!("{error:?}"))?;

        let owner_a = owner(1, 1);
        let owner_b = owner(2, 1);
        let owner_keep = owner(1, 2);
        let mut sessions = MarkdownSessions::new();
        sessions
            .insert(owner_a, open_editable_with_recovery(&notes, &store)?)
            .map_err(|error| format!("{error:?}"))?;
        sessions
            .insert(owner_b, open_editable(&other)?)
            .map_err(|error| format!("{error:?}"))?;
        sessions
            .insert(owner_keep, open_editable(&keep)?)
            .map_err(|error| format!("{error:?}"))?;

        make_dirty(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        let before = document_facts(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        if !before.dirty {
            return Err("移动前文档应为脏".into());
        }
        let keep_before = document_facts(sessions.session_mut(owner_keep).ok_or("缺少会话")?)?;

        // 移动前已开始的恢复准备：重绑后必须因路径代次变化被丢弃。
        let prepared = {
            let document = sessions
                .session_mut(owner_a)
                .ok_or("缺少会话 A")?
                .document_mut()
                .ok_or("应存在可编辑文档")?;
            document.recovery_arm(0);
            match document.recovery_start(10_000) {
                Some(RecoveryStart::Prepare(job)) => job.run(),
                other => return Err(format!("恢复应进入准备，实际 {other:?}").into()),
            }
        };

        let version = FileVersion::new(9, None);
        let mut preview = PreviewSlot::new();
        let request = preview
            .open(
                picture.clone(),
                version,
                3,
                PreviewViewport::new(640.0, 480.0),
            )
            .ok_or("不同路径应开始加载")?;
        if !preview.accept_loaded(request, 3, ImageSize::new(4, 3).ok_or("尺寸非零")?, version)
        {
            return Err("预览应就绪".into());
        }
        let view_before = *preview.view().ok_or("就绪预览应有视图")?;

        // 窗口 1 的根在工作区根，选中位于被移动目录内的文档。
        let mut tree_workspace = WorkspaceTree::new();
        let request = tree_workspace
            .set_root(Some(workspace.path().to_path_buf()))
            .ok_or("根扫描")?;
        if !tree_workspace.apply_scan(
            request,
            Ok(vec![
                entry(project.clone(), TreeEntryKind::Directory)?,
                entry(archive.clone(), TreeEntryKind::Directory)?,
                entry(keep.clone(), TreeEntryKind::Markdown)?,
            ]),
        ) {
            return Err("根扫描应被接受".into());
        }
        tree_workspace.select(Some(notes.clone()));

        // 窗口 2 的根就是被移动目录本身。
        let mut tree_project = WorkspaceTree::new();
        let request = tree_project
            .set_root(Some(project.clone()))
            .ok_or("项目根扫描")?;
        if !tree_project.apply_scan(
            request,
            Ok(vec![
                entry(notes.clone(), TreeEntryKind::Markdown)?,
                entry(other.clone(), TreeEntryKind::Markdown)?,
                entry(picture.clone(), TreeEntryKind::Image)?,
                entry(sub.clone(), TreeEntryKind::Directory)?,
            ]),
        ) {
            return Err("项目根扫描应被接受".into());
        }
        let stale = tree_project.expand(&sub).ok_or("展开子目录应产生扫描")?;
        tree_project.select(Some(picture.clone()));

        let mut previews = [preview];
        let mut trees = [tree_workspace, tree_project];

        let new_project = archive.join("project");
        let plan = plan_move(
            &MoveRequest::new(project.clone(), new_project.clone()),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[
                TrackedPath::new(notes.clone(), false),
                TrackedPath::new(other.clone(), false),
            ],
            &[TrackedPath::new(picture.clone(), false)],
        )?;
        let published = match plan.publish() {
            ExclusiveMoveOutcome::Published(published) => published,
            other => return Err(format!("预期已发布，实际 {other:?}").into()),
        };

        let report = apply_published_move(
            &published,
            CaseSensitivity::Sensitive,
            &mut sessions,
            &mut previews,
            &mut trees,
        )?;

        if report.documents() != [owner_a, owner_b] {
            return Err(format!("受影响文档应只有 A/B，实际 {:?}", report.documents()).into());
        }
        if report.previews() != [0] || !report.preview_reloads().is_empty() {
            return Err(format!("预览更新结果不符: {report:?}").into());
        }
        if report.scans().len() != 2 {
            return Err(format!("两棵树都应重扫，实际 {:?}", report.scans()).into());
        }

        let after = document_facts(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        let new_notes = new_project.join("notes.md");
        if after.id != before.id
            || after.baseline != before.baseline
            || after.text != before.text
            || after.selection != before.selection
            || after.undo_depth != before.undo_depth
            || after.history_nodes != before.history_nodes
            || !after.dirty
        {
            return Err("重绑不得改变文档身份、基线、文本、选区、历史或 dirty".into());
        }
        if after.path != new_notes {
            return Err(format!(
                "文档路径应重绑到 {}，实际 {}",
                new_notes.display(),
                after.path.display()
            )
            .into());
        }
        let other_after = sessions.session(owner_b).ok_or("缺少会话 B")?;
        if other_after.document().ok_or("应存在可编辑文档")?.path() != new_project.join("other.md")
        {
            return Err("另一窗口的文档路径也应重绑".into());
        }
        let keep_after = document_facts(sessions.session_mut(owner_keep).ok_or("缺少会话")?)?;
        if keep_after.path != keep_before.path || keep_after.text != keep_before.text {
            return Err("移动范围外的文档不得改变".into());
        }

        let new_picture = new_project.join("pic.png");
        if previews[0].path() != Some(new_picture.as_path())
            || previews[0].phase() != PreviewPhase::Ready
            || previews[0].view() != Some(&view_before)
        {
            return Err("已就绪预览应只替换路径并保留视图".into());
        }

        if trees[0].root() != Some(workspace.path())
            || trees[0].selected() != Some(new_notes.as_path())
        {
            return Err("未移动的根应保留，选区应重绑".into());
        }
        if trees[1].root() != Some(new_project.as_path())
            || trees[1].selected() != Some(new_picture.as_path())
        {
            return Err("被移动的根与选区都应重绑".into());
        }
        if trees[1].apply_scan(stale, Ok(Vec::new())) {
            return Err("旧路径的迟到扫描结果必须被丢弃".into());
        }
        let rescans: Vec<_> = report
            .scans()
            .iter()
            .filter(|(index, _)| *index == 1)
            .map(|(_, request)| request.clone())
            .collect();
        if rescans.len() != 1 || rescans[0].directory() != new_project.as_path() {
            return Err("窗口 2 应重扫新根".into());
        }
        if !trees[1].apply_scan(
            rescans[0].clone(),
            Ok(vec![entry(new_notes.clone(), TreeEntryKind::Markdown)?]),
        ) || trees[1].visible_children(&new_project).len() != 1
        {
            return Err("新根扫描应可写回".into());
        }

        // 旧恢复准备因路径代次变化被丢弃。
        let document = sessions
            .session_mut(owner_a)
            .ok_or("缺少会话 A")?
            .document_mut()
            .ok_or("应存在可编辑文档")?;
        match document.recovery_prepared(prepared, 10_000) {
            Some(RecoveryStart::Settled { feedback: None }) => {}
            other => return Err(format!("旧恢复准备应被丢弃，实际 {other:?}").into()),
        }

        // 新恢复记录必须关联新路径与递增后的代次。
        document.recovery_arm(10_000);
        let job = match document.recovery_start(20_000) {
            Some(RecoveryStart::Prepare(job)) => job,
            other => return Err(format!("重绑后恢复应可准备，实际 {other:?}").into()),
        };
        let prepared = job.run();
        let job = match document.recovery_prepared(prepared, 20_000) {
            Some(RecoveryStart::Publish(job)) => job,
            other => return Err(format!("重绑后恢复应可发布，实际 {other:?}").into()),
        };
        let settlement = job.run();
        if settlement.published.is_none() {
            return Err("重绑后的恢复代必须发布".into());
        }
        document.recovery_settled(settlement, 20_000);

        let scan = store.scan().map_err(|error| format!("{error:?}"))?;
        let lineage = scan
            .recoverable_lineages()
            .first()
            .copied()
            .ok_or("恢复谱系")?;
        let generation = lineage.latest_complete().ok_or("完整恢复代")?.generation;
        let restored = store
            .recover(lineage.document, generation)
            .map_err(|error| format!("{error:?}"))?;
        if restored.path_generation != 1 {
            return Err(format!("恢复记录代次应为 1，实际 {}", restored.path_generation).into());
        }
        match &restored.path {
            RecoveredPath::Unix(bytes) => {
                if bytes != new_notes.as_os_str().as_bytes() {
                    return Err("恢复记录必须关联移动后的路径".into());
                }
            }
            other => return Err(format!("恢复路径应为 Unix，实际 {other:?}").into()),
        }

        // 继续编辑并保存：必须写入新位置且不重建旧路径。
        let document = sessions
            .session_mut(owner_a)
            .ok_or("缺少会话 A")?
            .document_mut()
            .ok_or("应存在可编辑文档")?;
        document.edit_core()?.type_text(2, "B", 30)?;
        let text = document
            .current_snapshot()?
            .full_text(TextBudget::new(4096))?;
        let result = save(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        if result != SaveResult::Saved {
            return Err(format!("移动后保存应成功，实际 {result:?}").into());
        }
        if fs::read(&new_notes)? != text.as_bytes() {
            return Err("保存必须写入新路径".into());
        }
        if notes.exists() {
            return Err("保存不得重建旧路径".into());
        }
        let saved = document_facts(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;
        if saved.dirty || saved.baseline == before.baseline {
            return Err("保存后基线应更新且不再为脏".into());
        }
        Ok(())
    }

    #[test]
    fn an_already_published_recovery_record_is_republished_with_the_new_path_after_a_move()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("path-update-recovery")?;
        let project = workspace.path().join("project");
        let archive = workspace.path().join("archive");
        fs::create_dir(&project)?;
        fs::create_dir(&archive)?;
        let notes = project.join("notes.md");
        fs::write(&notes, b"notes\n")?;
        let recovery_dir = workspace.path().join("recovery");
        fs::create_dir(&recovery_dir)?;
        let store = RecoveryStore::open(
            RecoveryRoot::open(&recovery_dir).map_err(|error| format!("{error:?}"))?,
        )
        .map_err(|error| format!("{error:?}"))?;

        let owner_a = owner(1, 1);
        let mut sessions = MarkdownSessions::new();
        sessions
            .insert(owner_a, open_editable_with_recovery(&notes, &store)?)
            .map_err(|error| format!("{error:?}"))?;
        make_dirty(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;

        // 移动前已完整发布一代恢复记录（旧路径、代次 0）。
        let document = sessions
            .session_mut(owner_a)
            .ok_or("缺少会话 A")?
            .document_mut()
            .ok_or("应存在可编辑文档")?;
        document.recovery_arm(0);
        let job = match document.recovery_start(1_000) {
            Some(RecoveryStart::Prepare(job)) => job,
            other => return Err(format!("恢复应进入准备，实际 {other:?}").into()),
        };
        let prepared = job.run();
        let job = match document.recovery_prepared(prepared, 1_000) {
            Some(RecoveryStart::Publish(job)) => job,
            other => return Err(format!("恢复应进入发布，实际 {other:?}").into()),
        };
        let settlement = job.run();
        if settlement.published.is_none() {
            return Err("首代恢复必须发布".into());
        }
        document.recovery_settled(settlement, 1_000);

        // 无新编辑时移动：已发布记录必须按新路径重新发布，而不是按“未变化”跳过。
        let new_project = archive.join("project");
        let new_notes = new_project.join("notes.md");
        let plan = plan_move(
            &MoveRequest::new(project.clone(), new_project.clone()),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[TrackedPath::new(notes.clone(), false)],
            &[],
        )?;
        let published = match plan.publish() {
            ExclusiveMoveOutcome::Published(published) => published,
            other => return Err(format!("预期已发布，实际 {other:?}").into()),
        };
        let mut previews: [PreviewSlot; 0] = [];
        let mut trees: [WorkspaceTree; 0] = [];
        apply_published_move(
            &published,
            CaseSensitivity::Sensitive,
            &mut sessions,
            &mut previews,
            &mut trees,
        )?;

        let document = sessions
            .session_mut(owner_a)
            .ok_or("缺少会话 A")?
            .document_mut()
            .ok_or("应存在可编辑文档")?;
        document.recovery_arm(2_000);
        let job = match document.recovery_start(2_000) {
            Some(RecoveryStart::Prepare(job)) => job,
            other => return Err(format!("移动后恢复应按新路径重新准备，实际 {other:?}").into()),
        };
        let prepared = job.run();
        let job = match document.recovery_prepared(prepared, 2_000) {
            Some(RecoveryStart::Publish(job)) => job,
            other => return Err(format!("移动后恢复应可发布，实际 {other:?}").into()),
        };
        let settlement = job.run();
        if settlement.published.is_none() {
            return Err("移动后的恢复代必须发布".into());
        }
        document.recovery_settled(settlement, 2_000);

        let scan = store.scan().map_err(|error| format!("{error:?}"))?;
        let lineage = scan
            .recoverable_lineages()
            .first()
            .copied()
            .ok_or("恢复谱系")?;
        let generation = lineage.latest_complete().ok_or("完整恢复代")?.generation;
        let restored = store
            .recover(lineage.document, generation)
            .map_err(|error| format!("{error:?}"))?;
        if restored.path_generation != 1 {
            return Err(format!("最新恢复代次应为 1，实际 {}", restored.path_generation).into());
        }
        match &restored.path {
            RecoveredPath::Unix(bytes) => {
                if bytes != new_notes.as_os_str().as_bytes() {
                    return Err("最新恢复记录必须关联移动后的路径".into());
                }
            }
            other => return Err(format!("恢复路径应为 Unix，实际 {other:?}").into()),
        }
        Ok(())
    }

    #[test]
    fn a_save_in_flight_refuses_the_update_without_changing_any_path() -> Result<(), Box<dyn Error>>
    {
        let workspace = TempWorkspace::create("path-update-busy")?;
        let project = workspace.path().join("project");
        let archive = workspace.path().join("archive");
        fs::create_dir(&project)?;
        fs::create_dir(&archive)?;
        let notes = project.join("notes.md");
        let picture = project.join("pic.png");
        fs::write(&notes, b"notes\n")?;
        fs::write(&picture, b"png-bytes")?;

        let owner_a = owner(1, 1);
        let mut sessions = MarkdownSessions::new();
        sessions
            .insert(owner_a, open_editable(&notes)?)
            .map_err(|error| format!("{error:?}"))?;
        make_dirty(sessions.session_mut(owner_a).ok_or("缺少会话 A")?)?;

        // 冻结一次保存但不执行：协调器进入在途状态。
        let job = {
            let document = sessions
                .session_mut(owner_a)
                .ok_or("缺少会话 A")?
                .document_mut()
                .ok_or("应存在可编辑文档")?;
            match document.request_save_command() {
                SaveCommand::Run(job) => job,
                SaveCommand::Wait(_) => return Err("无组合输入时应直接生成保存工作".into()),
                SaveCommand::Rejected(rejection) => {
                    return Err(format!("保存被拒绝: {rejection:?}").into());
                }
            }
        };

        let mut preview = PreviewSlot::new();
        let version = FileVersion::new(9, None);
        let request = preview
            .open(
                picture.clone(),
                version,
                1,
                PreviewViewport::new(640.0, 480.0),
            )
            .ok_or("应开始加载")?;
        if !preview.accept_loaded(request, 1, ImageSize::new(4, 3).ok_or("尺寸非零")?, version)
        {
            return Err("预览应就绪".into());
        }
        let mut previews = [preview];
        let mut tree = WorkspaceTree::new();
        let request = tree.set_root(Some(project.clone())).ok_or("项目根扫描")?;
        if !tree.apply_scan(
            request,
            Ok(vec![entry(notes.clone(), TreeEntryKind::Markdown)?]),
        ) {
            return Err("项目根扫描应被接受".into());
        }
        tree.select(Some(notes.clone()));
        let mut trees = [tree];

        let new_project = archive.join("project");
        let plan = plan_move(
            &MoveRequest::new(project.clone(), new_project.clone()),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[TrackedPath::new(notes.clone(), true)],
            &[],
        )?;
        let published = match plan.publish() {
            ExclusiveMoveOutcome::Published(published) => published,
            other => return Err(format!("预期已发布，实际 {other:?}").into()),
        };

        match apply_published_move(
            &published,
            CaseSensitivity::Sensitive,
            &mut sessions,
            &mut previews,
            &mut trees,
        ) {
            Err(PathUpdateError::Document {
                owner,
                error: RebindPathError::Busy,
            }) if owner == owner_a => {}
            other => return Err(format!("在途保存必须拒绝更新，实际 {other:?}").into()),
        }

        let document = sessions
            .session(owner_a)
            .ok_or("缺少会话 A")?
            .document()
            .ok_or("应存在可编辑文档")?;
        if document.path() != notes {
            return Err("被拒绝的更新不得改动文档路径".into());
        }
        if previews[0].path() != Some(picture.as_path()) {
            return Err("被拒绝的更新不得改动预览路径".into());
        }
        if trees[0].root() != Some(project.as_path())
            || trees[0].selected() != Some(notes.as_path())
        {
            return Err("被拒绝的更新不得改动树状态".into());
        }
        drop(job);
        Ok(())
    }
}
