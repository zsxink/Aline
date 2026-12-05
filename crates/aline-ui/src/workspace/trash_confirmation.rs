//! 回收站操作的影响预检。
//!
//! 只判断源身份与受影响的已打开文档，不调用平台服务、不读写条目内容。
//! 平台回收站的实际可用性与拒绝由注入的服务回答。

use std::path::{Path, PathBuf};

use aline_source::fs::{FileIdentity, file_identity};

use super::rebase_path;
use crate::document::CaseSensitivity;

/// 单个已打开文档在删除预检时的状态。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TrashDocument {
    path: PathBuf,
    dirty: bool,
    busy: bool,
}

impl TrashDocument {
    pub(crate) fn new(path: impl Into<PathBuf>, dirty: bool, busy: bool) -> Self {
        Self {
            path: path.into(),
            dirty,
            busy,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

/// 确认前冻结的影响范围：源身份与受影响的已打开文档。
#[derive(Debug)]
pub(crate) struct TrashConfirmation {
    source: PathBuf,
    source_identity: FileIdentity,
    documents: Vec<PathBuf>,
}

impl TrashConfirmation {
    /// 冻结一次删除的影响范围；脏文档与在途任务在弹窗之前拒绝。
    pub(crate) fn prepare(
        root: &Path,
        source: &Path,
        case: CaseSensitivity,
        documents: &[TrashDocument],
    ) -> Result<Self, &'static str> {
        let Some(_relative) = rebase_path(source, root, root, case) else {
            return Err("sidebar.error_unsupported_entry");
        };
        if source == root {
            return Err("sidebar.error_unsupported_entry");
        }
        let source_identity = file_identity(source).map_err(|_| "sidebar.error_source_missing")?;
        let mut affected = Vec::new();
        for document in documents {
            if rebase_path(document.path(), source, source, case).is_none() {
                continue;
            }
            if document.dirty {
                return Err("sidebar.trash_dirty");
            }
            if document.busy {
                return Err("sidebar.trash_busy");
            }
            affected.push(document.path().to_path_buf());
        }
        affected.sort();
        affected.dedup();
        Ok(Self {
            source: source.to_path_buf(),
            source_identity,
            documents: affected,
        })
    }

    pub(crate) fn source(&self) -> &Path {
        &self.source
    }

    pub(crate) fn documents(&self) -> &[PathBuf] {
        &self.documents
    }

    /// 发布前复核：源身份与受影响文档集合必须与确认时一致。
    pub(crate) fn revalidate(&self, fresh: &Self) -> Result<(), &'static str> {
        if self.source != fresh.source
            || self.source_identity != fresh.source_identity
            || self.documents != fresh.documents
        {
            return Err("sidebar.trash_changed");
        }
        Ok(())
    }
}

/// 确认详情中最多逐条列出的已打开文档数；其余以省略号收束。
const MAX_LISTED_DOCUMENTS: usize = 6;

/// 组装确认弹窗详情：源路径与受影响的已打开文档。
pub(crate) fn trash_detail(
    impact: &str,
    open_documents: &str,
    source: &Path,
    documents: &[PathBuf],
) -> String {
    let mut detail = format!("{impact}\n{}", source.display());
    if documents.is_empty() {
        return detail;
    }
    detail.push('\n');
    detail.push_str(open_documents);
    for path in documents.iter().take(MAX_LISTED_DOCUMENTS) {
        detail.push('\n');
        detail.push_str(&path.display().to_string());
    }
    if documents.len() > MAX_LISTED_DOCUMENTS {
        detail.push_str("\n…");
    }
    detail
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;

    use super::*;
    use crate::workspace::test_support::TempWorkspace;

    const CASE: CaseSensitivity = CaseSensitivity::Sensitive;

    fn write(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, bytes)?;
        Ok(())
    }

    #[test]
    fn dirty_document_under_source_blocks_before_confirmation() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("trash-dirty")?;
        let source = workspace.join("folder");
        let inside = source.join("a.md");
        let outside = workspace.join("outside.md");
        write(&inside, b"a\n")?;
        write(&outside, b"b\n")?;
        let documents = [
            TrashDocument::new(&inside, true, false),
            TrashDocument::new(&outside, true, true),
        ];

        assert_eq!(
            TrashConfirmation::prepare(workspace.path(), &source, CASE, &documents).err(),
            Some("sidebar.trash_dirty"),
            "源之下的脏文档必须在弹窗前拒绝；源之外的状态不参与"
        );
        Ok(())
    }

    #[test]
    fn busy_document_under_source_blocks_before_confirmation() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("trash-busy")?;
        let source = workspace.join("folder");
        let inside = source.join("a.md");
        write(&inside, b"a\n")?;
        let documents = [TrashDocument::new(&inside, false, true)];

        assert_eq!(
            TrashConfirmation::prepare(workspace.path(), &source, CASE, &documents).err(),
            Some("sidebar.trash_busy")
        );
        Ok(())
    }

    #[test]
    fn source_must_be_inside_workspace_and_not_the_root() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("trash-root")?;
        let outside = TempWorkspace::create("trash-outside")?;
        let missing = workspace.join("missing");

        assert_eq!(
            TrashConfirmation::prepare(workspace.path(), workspace.path(), CASE, &[]).err(),
            Some("sidebar.error_unsupported_entry"),
            "工作区根自身不支持删除"
        );
        assert_eq!(
            TrashConfirmation::prepare(workspace.path(), outside.path(), CASE, &[]).err(),
            Some("sidebar.error_unsupported_entry")
        );
        assert_eq!(
            TrashConfirmation::prepare(workspace.path(), &missing, CASE, &[]).err(),
            Some("sidebar.error_source_missing")
        );
        Ok(())
    }

    #[test]
    fn confirmation_lists_only_affected_documents_sorted_and_unique() -> Result<(), Box<dyn Error>>
    {
        let workspace = TempWorkspace::create("trash-list")?;
        let source = workspace.join("folder");
        let first = source.join("sub").join("b.md");
        let second = source.join("a.md");
        let outside = workspace.join("elsewhere.md");
        write(&first, b"b\n")?;
        write(&second, b"a\n")?;
        write(&outside, b"x\n")?;
        let documents = [
            TrashDocument::new(&first, false, false),
            TrashDocument::new(&outside, false, false),
            TrashDocument::new(&second, false, false),
            TrashDocument::new(&second, false, false),
        ];

        let prepared = TrashConfirmation::prepare(workspace.path(), &source, CASE, &documents)?;
        assert_eq!(
            prepared.documents(),
            [second, first],
            "影响清单只含源之下文档，按路径排序并去重"
        );
        Ok(())
    }

    #[test]
    fn revalidation_detects_source_identity_and_document_set_changes() -> Result<(), Box<dyn Error>>
    {
        let workspace = TempWorkspace::create("trash-revalidate")?;
        let source = workspace.join("notes.md");
        write(&source, b"a\n")?;
        let documents = [TrashDocument::new(&source, false, false)];
        let prepared = TrashConfirmation::prepare(workspace.path(), &source, CASE, &documents)?;
        let unchanged = TrashConfirmation::prepare(workspace.path(), &source, CASE, &documents)?;
        assert_eq!(prepared.revalidate(&unchanged), Ok(()));

        let replacement = workspace.join("replacement.md");
        write(&replacement, b"a\n")?;
        fs::remove_file(&source)?;
        fs::rename(&replacement, &source)?;
        let replaced = TrashConfirmation::prepare(workspace.path(), &source, CASE, &documents)?;
        assert_eq!(
            prepared.revalidate(&replaced),
            Err("sidebar.trash_changed"),
            "源身份变化必须要求重新确认"
        );

        let empty = TrashConfirmation::prepare(workspace.path(), &source, CASE, &[])?;
        assert_eq!(
            prepared.revalidate(&empty),
            Err("sidebar.trash_changed"),
            "受影响文档集合变化必须要求重新确认"
        );
        Ok(())
    }

    #[test]
    fn detail_lists_open_documents_and_truncates_long_sets() {
        let source = Path::new("/workspace/folder");
        let plain = trash_detail("影响说明", "受影响的已打开文档：", source, &[]);
        assert_eq!(plain, "影响说明\n/workspace/folder");
        assert!(
            !plain.contains("受影响的已打开文档："),
            "无打开文档时不显示标题"
        );

        let documents = [
            PathBuf::from("/workspace/folder/a.md"),
            PathBuf::from("/workspace/folder/b.md"),
        ];
        let listed = trash_detail("影响说明", "受影响的已打开文档：", source, &documents);
        assert!(listed.contains("受影响的已打开文档："));
        assert!(listed.contains("/workspace/folder/a.md"));
        assert!(listed.contains("/workspace/folder/b.md"));

        let many: Vec<_> = (0..8)
            .map(|index| PathBuf::from(format!("/workspace/folder/{index}.md")))
            .collect();
        let truncated = trash_detail("影响说明", "受影响的已打开文档：", source, &many);
        assert!(truncated.contains("/workspace/folder/5.md"));
        assert!(
            !truncated.contains("/workspace/folder/6.md"),
            "超出上限不再逐条列出"
        );
        assert!(truncated.ends_with('…'));
    }
}
