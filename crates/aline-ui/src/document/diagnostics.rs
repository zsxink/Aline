//! 单文档会话持有的降级摘要。仅从已采纳的结果提取诊断类别，
//! 按文档及工作版本提供给窗口，内存中不留范围、正文或路径。

use aline_markdown::DiagnosticKind;

use super::{DocCore, DocumentId, InputIdentity, WorkingVersion};

/// 当前生产输入只包含 Markdown 解析的两类降级。
pub(super) const PARSE_DOWNGRADE_CAPACITY: usize =
    [DiagnosticKind::RawFallback, DiagnosticKind::BudgetExceeded].len();

#[derive(Debug)]
pub(super) struct DowngradeSummary {
    capacity: usize,
    entry: Option<Entry>,
}

#[derive(Debug)]
struct Entry {
    document: DocumentId,
    version: WorkingVersion,
    categories: Vec<DiagnosticKind>,
}

impl DowngradeSummary {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entry: None,
        }
    }

    /// 发布已采纳的解析诊断。保留首次出现顺序，满容量忽略后续新类别。
    pub(super) fn publish_parse(
        &mut self,
        current: &DocCore,
        reported: &InputIdentity,
        kinds: impl Iterator<Item = DiagnosticKind>,
    ) {
        if current.document_id() != reported.document_id()
            || current.version() != reported.working_version()
        {
            return;
        }
        let mut categories = Vec::new();
        for kind in kinds {
            if categories.len() >= self.capacity {
                break;
            }
            if !categories.contains(&kind) {
                categories.push(kind);
            }
        }
        self.entry = (!categories.is_empty()).then(|| Entry {
            document: current.document_id().clone(),
            version: current.version(),
            categories,
        });
    }

    /// 文档前移到新版本时立即隐藏上一版类别，无需等待下一次解析。
    pub(super) fn categories(&self, current: &DocCore) -> &[DiagnosticKind] {
        self.entry
            .as_ref()
            .filter(|entry| {
                &entry.document == current.document_id() && entry.version == current.version()
            })
            .map_or(&[], |entry| entry.categories.as_slice())
    }

    /// 释放关闭文档的诊断及身份；会话释放时也随所有者一起释放。
    pub(super) fn clear(&mut self) {
        self.entry = None;
    }
}
