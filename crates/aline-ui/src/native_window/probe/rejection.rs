//! 只核对候选读取与拒绝前后的原文档；不接管文档或改变正常打开判定。
use std::path::{Path, PathBuf};

use crate::ReadonlyDocument;

use super::write_evidence;

/// 打开前已存在文档的只读身份，用于拒绝打开时证明旧文档未被替换。
pub(super) struct PriorDocument {
    document_id: crate::DocumentId,
    version: crate::WorkingVersion,
    bytes: usize,
    path: PathBuf,
}

impl PriorDocument {
    pub(super) fn capture(document: &ReadonlyDocument) -> Self {
        Self {
            document_id: document.core().document_id().clone(),
            version: document.core().version(),
            bytes: document.baseline().storage().bytes().len(),
            path: document.path().to_path_buf(),
        }
    }

    pub(super) fn matches(&self, current: Option<&ReadonlyDocument>) -> bool {
        current.is_some_and(|document| {
            document.core().document_id() == &self.document_id
                && document.core().version() == self.version
                && document.baseline().storage().bytes().len() == self.bytes
                && document.path() == self.path
        })
    }

    pub(super) fn capture_unchanged(
        &self,
        current: Option<&ReadonlyDocument>,
        file: &Path,
    ) -> bool {
        self.matches(current)
            && current
                .and_then(|document| document.core().buffer_text().ok())
                .is_some_and(|bytes| write_evidence(file, bytes.as_bytes()).is_ok())
    }
}

/// 只识别固定夹具的具体失败；同属内部错误的其它原因不能替代映射超限。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CandidateFailure {
    InvalidUtf8,
    MappingBudget,
}

impl CandidateFailure {
    pub(super) fn from_error(error: Option<&crate::OpenError>) -> Option<Self> {
        match error {
            Some(crate::OpenError::Decode(aline_source::DecodeError::InvalidUtf8 {
                valid_up_to: 16,
                error_len: Some(1),
            })) => Some(Self::InvalidUtf8),
            Some(crate::OpenError::Parse(aline_markdown::ParseError::Mapping(
                aline_markdown::MappingError::BudgetExceeded,
            ))) => Some(Self::MappingBudget),
            _ => None,
        }
    }

    pub(super) fn confirm(self, feedback: Option<&str>) -> Option<&'static str> {
        match (self, feedback) {
            (Self::InvalidUtf8, Some("open_error.decode")) => {
                Some("invalid-utf8 feedback=open_error.decode")
            }
            (Self::MappingBudget, Some("open_error.internal")) => {
                Some("mapping-budget feedback=open_error.internal")
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CandidateFailure;

    #[test]
    fn a_generic_internal_error_does_not_prove_mapping_budget() {
        assert!(CandidateFailure::from_error(Some(&crate::OpenError::Cancelled)).is_none());
        assert!(CandidateFailure::MappingBudget.confirm(None).is_none());
        assert!(
            CandidateFailure::InvalidUtf8
                .confirm(Some("open_error.internal"))
                .is_none()
        );
        assert!(
            CandidateFailure::MappingBudget
                .confirm(Some("open_error.decode"))
                .is_none()
        );
    }
}
