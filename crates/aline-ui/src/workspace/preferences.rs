//! 最后工作区偏好：版本化字段、字段级回退与按使用顺序合并的应用级写入口。
//!
//! 只保存最后使用的工作区根与侧栏显隐、宽度、文件/大纲视图三项；不保存标签
//! 会话。关闭工作区写空根，侧栏字段保持不变。迟到的旧窗口写入由调用方提供
//! 的使用顺序拒绝，不能复活已关闭或已被替换的根。

use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use aline_source::fs::{FsError, create_staging, discard_staging, file_identity, sync_directory};
use toml::{Table, Value};

/// 当前工作区偏好文件版本。
pub const WORKSPACE_PREFERENCES_VERSION: u32 = 1;

/// 偏好文件的读取上限；偏好只含固定字段，超限按不可读处理。
pub const WORKSPACE_PREFERENCES_MAX_BYTES: usize = 64 * 1024;

/// 侧栏默认宽度取原型 250px，仅作为测量起点；范围与最小宽度仍待 V-09 冻结。
const DEFAULT_SIDEBAR_WIDTH: f32 = 250.0;

/// 侧栏当前显示文件树还是当前文档大纲。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SidebarView {
    /// 文件树。
    Files,
    /// 当前文档大纲。
    Outline,
}

impl SidebarView {
    /// 持久化使用的稳定标识。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Outline => "outline",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        if value.eq_ignore_ascii_case("files") {
            Some(Self::Files)
        } else if value.eq_ignore_ascii_case("outline") {
            Some(Self::Outline)
        } else {
            None
        }
    }
}

/// 侧栏显隐、宽度与文件/大纲视图三项。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidebarPreferences {
    visible: bool,
    width: f32,
    view: SidebarView,
}

impl SidebarPreferences {
    /// 组合三项侧栏偏好。
    pub const fn new(visible: bool, width: f32, view: SidebarView) -> Self {
        Self {
            visible,
            width,
            view,
        }
    }

    /// 侧栏是否显示。
    pub const fn visible(self) -> bool {
        self.visible
    }

    /// 侧栏宽度（逻辑像素）。
    pub const fn width(self) -> f32 {
        self.width
    }

    /// 文件/大纲视图。
    pub const fn view(self) -> SidebarView {
        self.view
    }
}

impl Default for SidebarPreferences {
    fn default() -> Self {
        Self {
            visible: true,
            width: DEFAULT_SIDEBAR_WIDTH,
            view: SidebarView::Files,
        }
    }
}

/// 偏好文件中可单独回退的字段。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspacePreferenceField {
    /// 文件版本。
    Version,
    /// 最后使用的工作区根。
    LastRoot,
    /// 侧栏显隐。
    SidebarVisible,
    /// 侧栏宽度。
    SidebarWidth,
    /// 文件/大纲视图。
    SidebarView,
}

impl WorkspacePreferenceField {
    /// 诊断与测试使用的稳定标识。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Version => "version",
            Self::LastRoot => "last_root",
            Self::SidebarVisible => "sidebar_visible",
            Self::SidebarWidth => "sidebar_width",
            Self::SidebarView => "sidebar_view",
        }
    }
}

/// 偏好读取问题的类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspacePreferenceIssueReason {
    /// 文件无法读取、不是 UTF-8 或超出大小上限。
    Unreadable,
    /// 单个字段类型或取值无效，已使用默认值。
    InvalidValue,
    /// 文件版本高于当前实现，整份文件回退默认值。
    UnsupportedVersion,
    /// 上次工作区根不存在、不是目录或不是绝对路径。
    RootUnavailable,
}

impl WorkspacePreferenceIssueReason {
    /// 用户可见反馈的 catalog key。
    pub const fn message_key(self) -> &'static str {
        match self {
            Self::Unreadable => "workspace.preference.unreadable",
            Self::InvalidValue => "workspace.preference.invalid_value",
            Self::UnsupportedVersion => "workspace.preference.unsupported_version",
            Self::RootUnavailable => "workspace.preference.root_unavailable",
        }
    }
}

/// 一条偏好读取诊断。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkspacePreferenceIssue {
    field: Option<WorkspacePreferenceField>,
    reason: WorkspacePreferenceIssueReason,
}

impl WorkspacePreferenceIssue {
    const fn new(
        field: Option<WorkspacePreferenceField>,
        reason: WorkspacePreferenceIssueReason,
    ) -> Self {
        Self { field, reason }
    }

    /// 受影响字段；文件级问题为 `None`。
    pub const fn field(self) -> Option<WorkspacePreferenceField> {
        self.field
    }

    /// 问题类别。
    pub const fn reason(self) -> WorkspacePreferenceIssueReason {
        self.reason
    }

    /// 用户可见反馈的 catalog key。
    pub const fn message_key(self) -> &'static str {
        self.reason.message_key()
    }
}

/// 最后工作区偏好。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkspacePreferences {
    last_root: Option<PathBuf>,
    sidebar: SidebarPreferences,
    issues: Vec<WorkspacePreferenceIssue>,
}

impl WorkspacePreferences {
    /// 解析偏好文本；损坏字段逐项回退，未知版本整份回退。
    pub fn parse(source: &str) -> Self {
        let table: Table = match source.parse() {
            Ok(table) => table,
            Err(_) => return Self::unreadable(),
        };
        match table.get("version") {
            None => {}
            Some(Value::Integer(version))
                if *version == i64::from(WORKSPACE_PREFERENCES_VERSION) => {}
            Some(Value::Integer(_)) => {
                let mut preferences = Self::default();
                preferences.issues.push(WorkspacePreferenceIssue::new(
                    Some(WorkspacePreferenceField::Version),
                    WorkspacePreferenceIssueReason::UnsupportedVersion,
                ));
                return preferences;
            }
            Some(_) => {
                let mut preferences = Self::default();
                preferences.issues.push(WorkspacePreferenceIssue::new(
                    Some(WorkspacePreferenceField::Version),
                    WorkspacePreferenceIssueReason::InvalidValue,
                ));
                return preferences;
            }
        }

        let mut preferences = Self::default();
        match table.get("last_root") {
            None => {}
            Some(Value::String(root)) if root.is_empty() => {}
            Some(Value::String(root)) => {
                let path = PathBuf::from(root);
                if path.is_absolute() {
                    preferences.last_root = Some(path);
                } else {
                    preferences.issues.push(WorkspacePreferenceIssue::new(
                        Some(WorkspacePreferenceField::LastRoot),
                        WorkspacePreferenceIssueReason::InvalidValue,
                    ));
                }
            }
            Some(_) => preferences.issues.push(WorkspacePreferenceIssue::new(
                Some(WorkspacePreferenceField::LastRoot),
                WorkspacePreferenceIssueReason::InvalidValue,
            )),
        }

        match table.get("sidebar_visible") {
            None => {}
            Some(Value::Boolean(visible)) => preferences.sidebar.visible = *visible,
            Some(_) => preferences.issues.push(WorkspacePreferenceIssue::new(
                Some(WorkspacePreferenceField::SidebarVisible),
                WorkspacePreferenceIssueReason::InvalidValue,
            )),
        }

        match table.get("sidebar_width") {
            None => {}
            Some(Value::Float(width)) => match width_from_f64(*width) {
                Some(width) => preferences.sidebar.width = width,
                None => preferences.issues.push(WorkspacePreferenceIssue::new(
                    Some(WorkspacePreferenceField::SidebarWidth),
                    WorkspacePreferenceIssueReason::InvalidValue,
                )),
            },
            Some(Value::Integer(width)) => match width_from_f64(*width as f64) {
                Some(width) => preferences.sidebar.width = width,
                None => preferences.issues.push(WorkspacePreferenceIssue::new(
                    Some(WorkspacePreferenceField::SidebarWidth),
                    WorkspacePreferenceIssueReason::InvalidValue,
                )),
            },
            Some(_) => preferences.issues.push(WorkspacePreferenceIssue::new(
                Some(WorkspacePreferenceField::SidebarWidth),
                WorkspacePreferenceIssueReason::InvalidValue,
            )),
        }

        match table.get("sidebar_view") {
            None => {}
            Some(Value::String(view)) => match SidebarView::parse(view) {
                Some(view) => preferences.sidebar.view = view,
                None => preferences.issues.push(WorkspacePreferenceIssue::new(
                    Some(WorkspacePreferenceField::SidebarView),
                    WorkspacePreferenceIssueReason::InvalidValue,
                )),
            },
            Some(_) => preferences.issues.push(WorkspacePreferenceIssue::new(
                Some(WorkspacePreferenceField::SidebarView),
                WorkspacePreferenceIssueReason::InvalidValue,
            )),
        }
        preferences
    }

    fn unreadable() -> Self {
        let mut preferences = Self::default();
        preferences.issues.push(WorkspacePreferenceIssue::new(
            None,
            WorkspacePreferenceIssueReason::Unreadable,
        ));
        preferences
    }

    /// 编码为当前版本；空根表示工作区已关闭，不写出 `last_root`。
    ///
    /// 字段固定且只含字符串、布尔与浮点，因此直接拼写 TOML，不启用 `toml`
    /// 的序列化 feature；路径按 TOML 基本字符串转义。
    pub fn encode(&self) -> String {
        let mut text = format!("version = {WORKSPACE_PREFERENCES_VERSION}\n");
        if let Some(root) = &self.last_root {
            text.push_str(&format!(
                "last_root = {}\n",
                quoted(&root.to_string_lossy())
            ));
        }
        text.push_str(&format!("sidebar_visible = {}\n", self.sidebar.visible));
        text.push_str(&format!("sidebar_width = {:?}\n", self.sidebar.width));
        text.push_str(&format!(
            "sidebar_view = {}\n",
            quoted(self.sidebar.view.key())
        ));
        text
    }

    /// 最后使用的工作区根；`None` 表示没有工作区或已关闭。
    pub fn last_root(&self) -> Option<&Path> {
        self.last_root.as_deref()
    }

    /// 侧栏三项。
    pub const fn sidebar(&self) -> SidebarPreferences {
        self.sidebar
    }

    /// 解析时发现的字段级问题。
    pub fn issues(&self) -> &[WorkspacePreferenceIssue] {
        &self.issues
    }

    /// 写入最后工作区根；`None` 即关闭工作区。
    pub fn set_last_root(&mut self, root: Option<PathBuf>) {
        self.last_root = root;
    }

    /// 写入侧栏三项。
    pub fn set_sidebar(&mut self, sidebar: SidebarPreferences) {
        self.sidebar = sidebar;
    }

    /// 启动时校验根是否仍可用；失效根不进入启动计划并产生反馈。
    pub fn startup(&self) -> WorkspaceStartup {
        let mut issues = self.issues.clone();
        let root = match &self.last_root {
            Some(path) if path.is_absolute() => match fs::metadata(path) {
                Ok(metadata) if metadata.is_dir() => Some(path.clone()),
                _ => {
                    issues.push(WorkspacePreferenceIssue::new(
                        Some(WorkspacePreferenceField::LastRoot),
                        WorkspacePreferenceIssueReason::RootUnavailable,
                    ));
                    None
                }
            },
            Some(_) => {
                issues.push(WorkspacePreferenceIssue::new(
                    Some(WorkspacePreferenceField::LastRoot),
                    WorkspacePreferenceIssueReason::RootUnavailable,
                ));
                None
            }
            None => None,
        };
        WorkspaceStartup {
            root,
            sidebar: self.sidebar,
            issues,
        }
    }
}

/// 启动时可直接使用的偏好结果。
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceStartup {
    root: Option<PathBuf>,
    sidebar: SidebarPreferences,
    issues: Vec<WorkspacePreferenceIssue>,
}

impl WorkspaceStartup {
    /// 可用工作区根；失效根已丢弃。
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// 侧栏三项。
    pub const fn sidebar(&self) -> SidebarPreferences {
        self.sidebar
    }

    /// 需要展示给用户的诊断。
    pub fn issues(&self) -> &[WorkspacePreferenceIssue] {
        &self.issues
    }
}

/// 一次工作区使用事件的应用级顺序；由宿主按实际发生顺序分配。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct WorkspaceUseOrder(u64);

impl WorkspaceUseOrder {
    /// 包装宿主分配的顺序号。
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// 返回顺序号。
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// 应用级单一偏好写入口：按使用顺序合并，拒绝迟到的旧写入。
#[derive(Debug)]
pub struct WorkspacePreferenceOwner {
    preferences: WorkspacePreferences,
    root_order: Option<u64>,
    sidebar_order: Option<u64>,
}

impl WorkspacePreferenceOwner {
    /// 用启动时读取的偏好建立所有者。
    pub fn new(preferences: WorkspacePreferences) -> Self {
        Self {
            preferences,
            root_order: None,
            sidebar_order: None,
        }
    }

    /// 当前合并结果。
    pub fn preferences(&self) -> &WorkspacePreferences {
        &self.preferences
    }

    /// 应用一次根变更；返回 `false` 表示顺序不新于已应用的根写入。
    pub fn set_root(&mut self, root: Option<PathBuf>, order: WorkspaceUseOrder) -> bool {
        if self
            .root_order
            .is_some_and(|applied| order.value() <= applied)
        {
            return false;
        }
        self.root_order = Some(order.value());
        self.preferences.set_last_root(root);
        true
    }

    /// 应用一次侧栏变更；返回 `false` 表示顺序不新于已应用的侧栏写入。
    pub fn set_sidebar(&mut self, sidebar: SidebarPreferences, order: WorkspaceUseOrder) -> bool {
        if self
            .sidebar_order
            .is_some_and(|applied| order.value() <= applied)
        {
            return false;
        }
        self.sidebar_order = Some(order.value());
        self.preferences.set_sidebar(sidebar);
        true
    }
}

/// 偏好文件读写失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspacePreferenceError {
    /// 路径不是绝对路径或缺少文件名/父目录。
    InvalidPath,
    /// 编码结果超出读取上限或无法回读。
    InvalidValues,
    /// 读取或写入的 I/O 失败。
    Io(io::ErrorKind),
    /// 写入已发生但无法确认目标身份或目录同步。
    Unconfirmed,
    /// 当前平台没有实现所需的文件原语。
    UnsupportedPlatform,
}

impl fmt::Display for WorkspacePreferenceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl Error for WorkspacePreferenceError {}

/// 偏好文件的磁盘适配；调用方保证同一时刻只有一个写入口。
#[derive(Clone, Debug)]
pub struct WorkspacePreferenceStore {
    path: PathBuf,
}

impl WorkspacePreferenceStore {
    /// 校验路径为带文件名的绝对路径；不创建目录。
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, WorkspacePreferenceError> {
        let path = path.into();
        if !path.is_absolute() || path.file_name().is_none() || path.parent().is_none() {
            return Err(WorkspacePreferenceError::InvalidPath);
        }
        Ok(Self { path })
    }

    /// 读取偏好；文件缺失、不可读或超限都返回可启动的默认值并带诊断。
    pub fn load(&self) -> Result<WorkspacePreferences, WorkspacePreferenceError> {
        let metadata = match fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(WorkspacePreferences::default());
            }
            Err(_) => return Ok(WorkspacePreferences::unreadable()),
        };
        if !metadata.file_type().is_file()
            || metadata.len() > WORKSPACE_PREFERENCES_MAX_BYTES as u64
        {
            return Ok(WorkspacePreferences::unreadable());
        }
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(_) => return Ok(WorkspacePreferences::unreadable()),
        };
        let Ok(source) = std::str::from_utf8(&bytes) else {
            return Ok(WorkspacePreferences::unreadable());
        };
        Ok(WorkspacePreferences::parse(source))
    }

    /// 原子替换偏好文件；写入后回读核对身份与目录同步。
    pub fn save(&self, preferences: &WorkspacePreferences) -> Result<(), WorkspacePreferenceError> {
        let text = preferences.encode();
        if text.is_empty() || text.len() > WORKSPACE_PREFERENCES_MAX_BYTES {
            return Err(WorkspacePreferenceError::InvalidValues);
        }
        let reparsed = WorkspacePreferences::parse(&text);
        if !reparsed.issues().is_empty()
            || reparsed.last_root() != preferences.last_root()
            || reparsed.sidebar() != preferences.sidebar()
        {
            return Err(WorkspacePreferenceError::InvalidValues);
        }
        let parent = self
            .path
            .parent()
            .ok_or(WorkspacePreferenceError::InvalidPath)?;
        let name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(WorkspacePreferenceError::InvalidPath)?;
        let staged = create_staging(parent, &format!(".{name}.workspace"), text.as_bytes())
            .map_err(map_fs_error)?;
        let identity = staged.identity();
        if let Err(error) = fs::rename(staged.path(), &self.path) {
            let _ = discard_staging(staged);
            return Err(WorkspacePreferenceError::Io(error.kind()));
        }
        let identity_matches = file_identity(&self.path).is_ok_and(|current| current == identity);
        let synced = sync_directory(parent).is_ok();
        if !identity_matches || !synced {
            return Err(WorkspacePreferenceError::Unconfirmed);
        }
        Ok(())
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "宽度先检查为有限正数且不超过 f32 上界，并拒绝转换后归零的值"
)]
fn width_from_f64(width: f64) -> Option<f32> {
    if !width.is_finite() || width <= 0.0 || width > f64::from(f32::MAX) {
        return None;
    }
    let width = width as f32;
    (width > 0.0).then_some(width)
}

/// 把字符串写成 TOML 基本字符串；偏好字段只可能是路径与固定标识。
fn quoted(value: &str) -> String {
    use std::fmt::Write;

    let mut output = String::with_capacity(value.len() + 2);
    output.push('"');
    for character in value.chars() {
        match character {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            control if control.is_control() => {
                let _ = write!(output, "\\u{:04X}", control as u32);
            }
            other => output.push(other),
        }
    }
    output.push('"');
    output
}

fn map_fs_error(error: FsError) -> WorkspacePreferenceError {
    match error {
        FsError::UnsupportedPlatform => WorkspacePreferenceError::UnsupportedPlatform,
        FsError::InvalidPath => WorkspacePreferenceError::InvalidPath,
        FsError::Io { kind, .. } => WorkspacePreferenceError::Io(kind),
        FsError::AlreadyExists => WorkspacePreferenceError::Io(io::ErrorKind::AlreadyExists),
        FsError::WouldBlock => WorkspacePreferenceError::Io(io::ErrorKind::WouldBlock),
        FsError::NotFound => WorkspacePreferenceError::Io(io::ErrorKind::NotFound),
        FsError::NotOrdinary | FsError::Symlink | FsError::IdentityChanged => {
            WorkspacePreferenceError::Unconfirmed
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::path::{Path, PathBuf};

    use crate::workspace::test_support::TempWorkspace;

    use super::{
        SidebarPreferences, SidebarView, WORKSPACE_PREFERENCES_VERSION, WorkspacePreferenceError,
        WorkspacePreferenceField, WorkspacePreferenceIssueReason, WorkspacePreferenceOwner,
        WorkspacePreferenceStore, WorkspacePreferences, WorkspaceUseOrder,
    };

    fn order(value: u64) -> WorkspaceUseOrder {
        WorkspaceUseOrder::new(value)
    }

    fn sidebar(visible: bool, width: f32, view: SidebarView) -> SidebarPreferences {
        SidebarPreferences::new(visible, width, view)
    }

    fn root_path(workspace: &TempWorkspace) -> PathBuf {
        workspace.join("notes")
    }

    #[test]
    fn defaults_have_no_root_and_the_prototype_sidebar_start_values() {
        let preferences = WorkspacePreferences::default();
        assert_eq!(preferences.last_root(), None);
        assert_eq!(
            preferences.sidebar(),
            sidebar(true, 250.0, SidebarView::Files)
        );
        assert!(preferences.issues().is_empty());
    }

    #[test]
    fn round_trip_writes_version_root_and_exactly_three_sidebar_fields()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-round-trip")?;
        let root = root_path(&workspace);
        fs::create_dir(&root)?;
        let mut preferences = WorkspacePreferences::default();
        preferences.set_last_root(Some(root.clone()));
        preferences.set_sidebar(sidebar(false, 321.5, SidebarView::Outline));

        let text = preferences.encode();
        let table: toml::Table = text.parse()?;
        let mut keys: Vec<&str> = table.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "last_root",
                "sidebar_view",
                "sidebar_visible",
                "sidebar_width",
                "version"
            ]
        );
        assert_eq!(
            table.get("version").and_then(toml::Value::as_integer),
            Some(i64::from(WORKSPACE_PREFERENCES_VERSION))
        );

        let parsed = WorkspacePreferences::parse(&text);
        assert_eq!(parsed.last_root(), Some(root.as_path()));
        assert_eq!(
            parsed.sidebar(),
            sidebar(false, 321.5, SidebarView::Outline)
        );
        assert!(parsed.issues().is_empty());
        Ok(())
    }

    #[test]
    fn missing_fields_fall_back_without_issues() {
        let parsed = WorkspacePreferences::parse("version = 1\n");
        assert_eq!(parsed.last_root(), None);
        assert_eq!(parsed.sidebar(), sidebar(true, 250.0, SidebarView::Files));
        assert!(parsed.issues().is_empty());

        let parsed = WorkspacePreferences::parse("sidebar_width = 300.0\n");
        assert_eq!(parsed.sidebar().width(), 300.0);
        assert!(parsed.sidebar().visible());
        assert_eq!(parsed.sidebar().view(), SidebarView::Files);
        assert!(parsed.issues().is_empty());
    }

    #[test]
    fn invalid_fields_fall_back_independently_and_keep_valid_fields() {
        let parsed = WorkspacePreferences::parse(
            r#"
version = 1
last_root = "/tmp/kept"
sidebar_visible = "yes"
sidebar_width = -5.0
sidebar_view = "grid"
"#,
        );
        assert_eq!(parsed.last_root(), Some(Path::new("/tmp/kept")));
        assert_eq!(parsed.sidebar(), sidebar(true, 250.0, SidebarView::Files));
        let fields: Vec<_> = parsed.issues().iter().map(|issue| issue.field()).collect();
        assert_eq!(
            fields,
            [
                Some(WorkspacePreferenceField::SidebarVisible),
                Some(WorkspacePreferenceField::SidebarWidth),
                Some(WorkspacePreferenceField::SidebarView)
            ]
        );
        assert!(
            parsed
                .issues()
                .iter()
                .all(|issue| issue.reason() == WorkspacePreferenceIssueReason::InvalidValue)
        );
    }

    #[test]
    fn unsupported_version_discards_every_field() {
        let parsed = WorkspacePreferences::parse(
            "version = 99\nlast_root = \"/tmp/ignored\"\nsidebar_width = 400.0\n",
        );
        assert_eq!(parsed.last_root(), None);
        assert_eq!(parsed.sidebar(), sidebar(true, 250.0, SidebarView::Files));
        assert_eq!(parsed.issues().len(), 1);
        assert_eq!(
            parsed.issues()[0].reason(),
            WorkspacePreferenceIssueReason::UnsupportedVersion
        );
    }

    #[test]
    fn corrupt_toml_falls_back_to_defaults() {
        let parsed = WorkspacePreferences::parse("version = [not toml");
        assert_eq!(parsed.last_root(), None);
        assert_eq!(parsed.sidebar(), sidebar(true, 250.0, SidebarView::Files));
        assert_eq!(parsed.issues().len(), 1);
        assert_eq!(
            parsed.issues()[0].reason(),
            WorkspacePreferenceIssueReason::Unreadable
        );
    }

    #[test]
    fn an_empty_root_string_means_the_workspace_was_closed() {
        let parsed = WorkspacePreferences::parse("version = 1\nlast_root = \"\"\n");
        assert_eq!(parsed.last_root(), None);
        assert!(parsed.issues().is_empty());
    }

    #[test]
    fn width_must_be_finite_and_positive() {
        for source in [
            "sidebar_width = 0.0\n",
            "sidebar_width = -1.0\n",
            "sidebar_width = 1e-100\n",
            "sidebar_width = nan\n",
            "sidebar_width = inf\n",
            "sidebar_width = \"250\"\n",
        ] {
            let parsed = WorkspacePreferences::parse(source);
            assert_eq!(parsed.sidebar().width(), 250.0, "{source}");
            assert_eq!(parsed.issues().len(), 1, "{source}");
            assert_eq!(
                parsed.issues()[0].field(),
                Some(WorkspacePreferenceField::SidebarWidth),
                "{source}"
            );
        }
    }

    #[test]
    fn view_accepts_the_two_known_tokens_case_insensitively() {
        for (source, expected) in [
            ("sidebar_view = \"files\"\n", SidebarView::Files),
            ("sidebar_view = \"Outline\"\n", SidebarView::Outline),
        ] {
            let parsed = WorkspacePreferences::parse(source);
            assert_eq!(parsed.sidebar().view(), expected, "{source}");
            assert!(parsed.issues().is_empty(), "{source}");
        }
    }

    #[test]
    fn closing_the_workspace_clears_the_root_and_keeps_the_sidebar() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-close-root")?;
        let root = root_path(&workspace);
        fs::create_dir(&root)?;
        let mut preferences = WorkspacePreferences::default();
        preferences.set_last_root(Some(root));
        preferences.set_sidebar(sidebar(false, 280.0, SidebarView::Outline));

        preferences.set_last_root(None);

        let text = preferences.encode();
        assert!(!text.contains("last_root"), "{text}");
        let parsed = WorkspacePreferences::parse(&text);
        assert_eq!(parsed.last_root(), None);
        assert_eq!(
            parsed.sidebar(),
            sidebar(false, 280.0, SidebarView::Outline)
        );
        Ok(())
    }

    #[test]
    fn startup_accepts_an_existing_directory_root() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-startup-ok")?;
        let root = root_path(&workspace);
        fs::create_dir(&root)?;
        let mut preferences = WorkspacePreferences::default();
        preferences.set_last_root(Some(root.clone()));

        let startup = preferences.startup();
        assert_eq!(startup.root(), Some(root.as_path()));
        assert!(startup.issues().is_empty());
        Ok(())
    }

    #[test]
    fn startup_drops_a_missing_root_and_reports_it() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-startup-missing")?;
        let root = root_path(&workspace);
        let mut preferences = WorkspacePreferences::default();
        preferences.set_last_root(Some(root));

        let startup = preferences.startup();
        assert_eq!(startup.root(), None);
        assert_eq!(startup.issues().len(), 1);
        assert_eq!(
            startup.issues()[0].reason(),
            WorkspacePreferenceIssueReason::RootUnavailable
        );
        Ok(())
    }

    #[test]
    fn startup_drops_a_file_or_relative_root() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-startup-file")?;
        let file = workspace.join("note.md");
        fs::write(&file, b"x")?;

        let mut preferences = WorkspacePreferences::default();
        preferences.set_last_root(Some(file));
        assert_eq!(preferences.startup().root(), None);

        let mut preferences = WorkspacePreferences::default();
        preferences.set_last_root(Some(PathBuf::from("relative/dir")));
        let startup = preferences.startup();
        assert_eq!(startup.root(), None);
        assert_eq!(
            startup.issues()[0].reason(),
            WorkspacePreferenceIssueReason::RootUnavailable
        );
        Ok(())
    }

    #[test]
    fn late_root_write_from_an_old_window_cannot_revive_the_closed_root()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-late-root")?;
        let root = root_path(&workspace);
        fs::create_dir(&root)?;
        let mut owner = WorkspacePreferenceOwner::new(WorkspacePreferences::default());

        assert!(owner.set_root(Some(root.clone()), order(1)));
        assert!(owner.set_root(None, order(2)));
        assert!(!owner.set_root(Some(root), order(1)));
        assert_eq!(owner.preferences().last_root(), None);
        Ok(())
    }

    #[test]
    fn newer_root_wins_and_a_late_sidebar_write_still_applies() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-interleaved")?;
        let first = workspace.join("first");
        let second = workspace.join("second");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        let mut owner = WorkspacePreferenceOwner::new(WorkspacePreferences::default());

        assert!(owner.set_root(Some(first), order(1)));
        assert!(owner.set_root(Some(second.clone()), order(2)));
        assert!(!owner.set_root(Some(workspace.join("first")), order(1)));
        assert!(owner.set_sidebar(sidebar(false, 310.0, SidebarView::Outline), order(3)));

        assert_eq!(owner.preferences().last_root(), Some(second.as_path()));
        assert_eq!(
            owner.preferences().sidebar(),
            sidebar(false, 310.0, SidebarView::Outline)
        );
        Ok(())
    }

    #[test]
    fn equal_order_is_ignored_so_a_replayed_write_cannot_win_twice() {
        let mut owner = WorkspacePreferenceOwner::new(WorkspacePreferences::default());
        assert!(owner.set_root(Some(PathBuf::from("/tmp/first")), order(7)));
        assert!(!owner.set_root(Some(PathBuf::from("/tmp/second")), order(7)));
        assert_eq!(
            owner.preferences().last_root(),
            Some(Path::new("/tmp/first"))
        );
    }

    #[test]
    fn sidebar_update_does_not_touch_the_root() {
        let mut owner = WorkspacePreferenceOwner::new(WorkspacePreferences::default());
        assert!(owner.set_root(Some(PathBuf::from("/tmp/root")), order(1)));
        assert!(owner.set_sidebar(sidebar(false, 300.0, SidebarView::Outline), order(2)));
        assert_eq!(
            owner.preferences().last_root(),
            Some(Path::new("/tmp/root"))
        );
    }

    #[test]
    fn store_round_trips_through_disk() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-store")?;
        let root = root_path(&workspace);
        fs::create_dir(&root)?;
        let path = workspace.join("workspace.toml");
        let store = WorkspacePreferenceStore::new(&path)?;
        let mut preferences = WorkspacePreferences::default();
        preferences.set_last_root(Some(root.clone()));
        preferences.set_sidebar(sidebar(false, 275.0, SidebarView::Outline));

        store.save(&preferences)?;
        let loaded = store.load()?;

        assert_eq!(loaded.last_root(), Some(root.as_path()));
        assert_eq!(
            loaded.sidebar(),
            sidebar(false, 275.0, SidebarView::Outline)
        );
        assert!(loaded.issues().is_empty());
        Ok(())
    }

    #[test]
    fn store_loads_defaults_for_a_missing_file() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-missing")?;
        let store = WorkspacePreferenceStore::new(workspace.join("workspace.toml"))?;
        let loaded = store.load()?;
        assert_eq!(loaded, WorkspacePreferences::default());
        Ok(())
    }

    #[test]
    fn store_treats_unreadable_or_oversized_bytes_as_defaults_with_a_diagnostic()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-unreadable")?;
        let path = workspace.join("workspace.toml");
        fs::write(&path, [0xff, 0xfe, 0x00])?;
        let store = WorkspacePreferenceStore::new(&path)?;
        let loaded = store.load()?;
        assert_eq!(loaded.last_root(), None);
        assert_eq!(loaded.issues().len(), 1);
        assert_eq!(
            loaded.issues()[0].reason(),
            WorkspacePreferenceIssueReason::Unreadable
        );

        let oversized = vec![b'a'; super::WORKSPACE_PREFERENCES_MAX_BYTES + 1];
        fs::write(&path, oversized)?;
        let loaded = store.load()?;
        assert_eq!(loaded.issues().len(), 1);
        assert_eq!(
            loaded.issues()[0].reason(),
            WorkspacePreferenceIssueReason::Unreadable
        );
        Ok(())
    }

    #[test]
    fn store_rejects_relative_paths() {
        assert_eq!(
            WorkspacePreferenceStore::new("relative/workspace.toml").err(),
            Some(WorkspacePreferenceError::InvalidPath)
        );
    }

    #[test]
    fn saved_file_contains_only_the_versioned_fields() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("prefs-saved-keys")?;
        let path = workspace.join("workspace.toml");
        let store = WorkspacePreferenceStore::new(&path)?;
        store.save(&WorkspacePreferences::default())?;
        let text = fs::read_to_string(&path)?;
        let table: toml::Table = text.parse()?;
        let mut keys: Vec<&str> = table.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "sidebar_view",
                "sidebar_visible",
                "sidebar_width",
                "version"
            ]
        );
        Ok(())
    }

    #[test]
    fn every_issue_exposes_a_catalog_key() {
        for reason in [
            WorkspacePreferenceIssueReason::Unreadable,
            WorkspacePreferenceIssueReason::InvalidValue,
            WorkspacePreferenceIssueReason::UnsupportedVersion,
            WorkspacePreferenceIssueReason::RootUnavailable,
        ] {
            assert!(reason.message_key().starts_with("workspace.preference."));
        }
        for field in [
            WorkspacePreferenceField::Version,
            WorkspacePreferenceField::LastRoot,
            WorkspacePreferenceField::SidebarVisible,
            WorkspacePreferenceField::SidebarWidth,
            WorkspacePreferenceField::SidebarView,
        ] {
            assert!(!field.key().is_empty());
        }
    }
}
