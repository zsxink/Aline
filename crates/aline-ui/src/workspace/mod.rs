//! 工作区文件树与路径模型。
//!
//! 树模型只处理目录条目、展开状态、筛选与选中，不打开文档、不解码文件内容，
//! 也不依赖 GPUI；原生视图通过调用方驱动的扫描请求与结果接入。

mod file_actions;
mod move_plan;
mod open_input;
/// 移动发布后的跨窗口路径更新；原生接线（6.4）前只由 crate 内测试驱动。
#[cfg_attr(not(test), allow(dead_code))]
mod path_update;
mod preferences;
#[cfg(test)]
mod test_support;
mod tree;

pub use file_actions::{
    FileActionError, copy_path_text, create_directory, create_file, duplicate_file, reveal_request,
};
pub use move_plan::{
    ImpactKind, MoveError, MovePlan, MoveRequest, PathImpact, TrackedPath, plan_move,
};
pub use open_input::{OpenInputError, OpenInputs, RejectedOpenInput, resolve_open_inputs};
pub use preferences::{
    SidebarPreferences, SidebarView, WORKSPACE_PREFERENCES_MAX_BYTES,
    WORKSPACE_PREFERENCES_VERSION, WorkspacePreferenceError, WorkspacePreferenceField,
    WorkspacePreferenceIssue, WorkspacePreferenceIssueReason, WorkspacePreferenceOwner,
    WorkspacePreferenceStore, WorkspacePreferences, WorkspaceStartup, WorkspaceUseOrder,
};
pub use tree::{
    BulkAction, DirectoryState, ScanGeneration, ScanRequest, TreeEntry, TreeEntryKind,
    TreeScanError, WorkspaceTree, scan_directory,
};
