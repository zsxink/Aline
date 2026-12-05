//! 全应用打开目标的身份注册表：把同一个实际文件或同一个尚不存在的保存目标
//! 归并为唯一身份，并在打开、另存为和路径变更之间保留唯一可写会话。
//!
//! 本模块是无窗口纯逻辑；平台适配层负责把路径解析为 [`OpenTarget`]，注册表只
//! 持有身份到窗口/标签的映射，不持有文档内容、文件句柄或窗口状态。

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use aline_source::fs::FileIdentity;

/// 窗口的稳定身份；由应用宿主分配，注册表只比较，不解释其数值。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowId(u64);

impl WindowId {
    /// 包装宿主分配的窗口编号；调用方负责保证同一进程内不重复。
    pub const fn from_value(value: u64) -> Self {
        Self(value)
    }

    /// 返回宿主分配的编号。
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// 标签的稳定身份；由窗口宿主分配，避免用下标识别异步目标。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TabId(u64);

impl TabId {
    /// 包装宿主分配的标签编号；调用方负责保证同一窗口内不重复。
    pub const fn from_value(value: u64) -> Self {
        Self(value)
    }

    /// 返回宿主分配的编号。
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// 一个窗口内某个标签的可写会话身份。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionOwner {
    window: WindowId,
    tab: TabId,
}

impl SessionOwner {
    /// 组合窗口与标签身份；两者都由宿主保证稳定。
    pub const fn new(window: WindowId, tab: TabId) -> Self {
        Self { window, tab }
    }

    /// 返回所属窗口身份。
    pub const fn window(self) -> WindowId {
        self.window
    }

    /// 返回所属标签身份。
    pub const fn tab(self) -> TabId {
        self.tab
    }
}

/// 卷上的文件名比较语义；由解析器按实际文件系统给出。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaseSensitivity {
    /// 大小写不同即不同文件。
    Sensitive,
    /// 大小写不同仍指向同一目标。
    Insensitive,
}

/// 打开目标的身份键。
///
/// 已存在文件用设备号与 inode 识别，因此符号链接和硬链接别名自然归并；尚不
/// 存在的另存为目标用已验证父目录身份与文件名识别，避免两个窗口各自创建。
#[derive(Clone, Debug)]
pub enum TargetKey {
    /// 已存在的普通文件；`(dev, ino)` 是卷内身份。
    Existing(FileIdentity),
    /// 尚不存在的目标；父目录必须已存在并验证。
    Missing {
        /// 已验证父目录的文件身份。
        parent: FileIdentity,
        /// 文件名；只用于身份比较，展示仍走 `OpenTarget::path`。
        name: String,
        /// 该卷的文件名比较语义。
        case: CaseSensitivity,
    },
}

impl TargetKey {
    /// 用实际文件身份构造键；通常由 [`resolve_target`] 产生。
    pub const fn existing(identity: FileIdentity) -> Self {
        Self::Existing(identity)
    }

    /// 用已验证父目录与文件名构造键；通常由 [`resolve_target`] 产生。
    pub fn missing(parent: FileIdentity, name: impl Into<String>, case: CaseSensitivity) -> Self {
        Self::Missing {
            parent,
            name: name.into(),
            case,
        }
    }
}

impl PartialEq for TargetKey {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Existing(left), Self::Existing(right)) => left == right,
            (
                Self::Missing {
                    parent: left_parent,
                    name: left_name,
                    case: left_case,
                },
                Self::Missing {
                    parent: right_parent,
                    name: right_name,
                    case: right_case,
                },
            ) => {
                if left_parent != right_parent {
                    return false;
                }
                match (left_case, right_case) {
                    (CaseSensitivity::Sensitive, CaseSensitivity::Sensitive) => {
                        left_name == right_name
                    }
                    // 任一侧声明不敏感时按不敏感比较：宁可多拦一个目标，
                    // 也不让大小写差异产生两个可写会话。
                    _ => unicase::eq(left_name, right_name),
                }
            }
            _ => false,
        }
    }
}

impl Eq for TargetKey {}

/// 已解析的打开或另存为目标。
#[derive(Clone, Debug)]
pub struct OpenTarget {
    key: TargetKey,
    path: PathBuf,
    canonical: Option<PathBuf>,
}

impl OpenTarget {
    /// 返回身份键，供注册表比较。
    pub fn key(&self) -> &TargetKey {
        &self.key
    }

    /// 返回调用方给出的展示路径；保留用户选择的别名写法。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 返回规范化路径；目录不可解析时为空。
    pub fn canonical_path(&self) -> Option<&Path> {
        self.canonical.as_deref()
    }
}

/// 路径解析失败分类；UI 层据此选择本地化反馈。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetError {
    /// 调用方传入了相对路径；相对路径必须先由入口按调用方工作目录解析。
    RelativePath,
    /// 目标是目录或其它非普通文件。
    NotAFile,
    /// 尚不存在的目标的父目录缺失或不是目录。
    MissingParent,
    /// 路径没有可用的文件名。
    NameUnavailable,
    /// 当前平台未实现文件身份解析。
    #[cfg_attr(unix, allow(dead_code, reason = "只有非 Unix 解析入口构造该分类"))]
    UnsupportedPlatform,
    /// 其它文件系统失败，保留原始分类供诊断。
    Io(std::io::ErrorKind),
}

impl fmt::Display for TargetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RelativePath => formatter.write_str("打开目标必须是绝对路径"),
            Self::NotAFile => formatter.write_str("打开目标不是普通文件"),
            Self::MissingParent => formatter.write_str("目标父目录不可用"),
            Self::NameUnavailable => formatter.write_str("目标缺少文件名"),
            Self::UnsupportedPlatform => formatter.write_str("当前平台不支持文件身份解析"),
            Self::Io(kind) => write!(formatter, "文件系统操作失败: {kind:?}"),
        }
    }
}

impl Error for TargetError {}

/// 把绝对路径解析为可比较的打开目标。
///
/// 已存在文件按实际文件身份识别（跟随符号链接）；不存在的目标要求父目录已
/// 存在且为目录，并按该卷的大小写语义构造身份键。
pub fn resolve_target(path: &Path) -> Result<OpenTarget, TargetError> {
    if !path.is_absolute() {
        return Err(TargetError::RelativePath);
    }
    #[cfg(unix)]
    {
        resolve_target_unix(path)
    }
    #[cfg(not(unix))]
    {
        Err(TargetError::UnsupportedPlatform)
    }
}

#[cfg(unix)]
fn resolve_target_unix(path: &Path) -> Result<OpenTarget, TargetError> {
    use std::os::unix::fs::MetadataExt;

    match std::fs::metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(TargetError::NotAFile);
            }
            let key = TargetKey::existing(FileIdentity {
                dev: metadata.dev(),
                ino: metadata.ino(),
            });
            Ok(OpenTarget {
                key,
                path: path.to_path_buf(),
                canonical: std::fs::canonicalize(path).ok(),
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = path.parent().ok_or(TargetError::MissingParent)?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or(TargetError::NameUnavailable)?;
            let parent_metadata = match std::fs::metadata(parent) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Err(TargetError::MissingParent);
                }
                Err(error) => return Err(TargetError::Io(error.kind())),
            };
            if !parent_metadata.is_dir() {
                return Err(TargetError::MissingParent);
            }
            let canonical_parent =
                std::fs::canonicalize(parent).map_err(|error| TargetError::Io(error.kind()))?;
            let case = volume_case_sensitivity(&canonical_parent);
            let key = TargetKey::missing(
                FileIdentity {
                    dev: parent_metadata.dev(),
                    ino: parent_metadata.ino(),
                },
                name,
                case,
            );
            Ok(OpenTarget {
                key,
                path: path.to_path_buf(),
                canonical: Some(canonical_parent.join(name)),
            })
        }
        Err(error) => Err(TargetError::Io(error.kind())),
    }
}

/// 只读探测目录所在卷的大小写语义。
///
/// 做法是翻转某一层目录名的字母大小写再 `metadata`：解析到同一目录即为不敏
/// 感卷，明确不存在即为敏感卷。含无可翻转字符的目录会逐层向上；两者同时存在
/// 或探测失败时保守返回不敏感，使误判方向落在「多拦一次」而不是「多开一个
/// 写者」。
#[cfg(unix)]
pub(crate) fn volume_case_sensitivity(parent: &Path) -> CaseSensitivity {
    use std::os::unix::fs::MetadataExt;

    let mut cursor = Some(parent);
    while let Some(directory) = cursor {
        if let Some(probe) = toggled_case_path(directory)
            && let Ok(base) = std::fs::metadata(directory)
        {
            match std::fs::metadata(&probe) {
                Ok(other) if other.dev() == base.dev() && other.ino() == base.ino() => {
                    return CaseSensitivity::Insensitive;
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return CaseSensitivity::Sensitive;
                }
                Err(_) => return CaseSensitivity::Insensitive,
            }
        }
        cursor = directory.parent();
    }
    CaseSensitivity::Insensitive
}

/// 生成只翻转大小写的探测路径；没有可翻转字符时返回 `None`。
#[cfg(unix)]
fn toggled_case_path(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let mut changed = false;
    let mut toggled = String::with_capacity(name.len());
    for character in name.chars() {
        if character.is_lowercase() {
            toggled.extend(character.to_uppercase());
            changed = true;
        } else if character.is_uppercase() {
            toggled.extend(character.to_lowercase());
            changed = true;
        } else {
            toggled.push(character);
        }
    }
    changed.then(|| path.with_file_name(toggled))
}

/// 预留编号；只说明「某个在途请求占住了目标」。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReservationId(u64);

impl ReservationId {
    /// 返回预留编号，供诊断与测试断言。
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// 目标当前占用情况。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetState {
    /// 没有在途请求或已打开会话。
    Free,
    /// 已被在途打开或另存为请求预留。
    Reserved(ReservationId),
    /// 已有可写会话持有。
    Open(SessionOwner),
}

/// 预留失败分类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReserveError {
    /// 目标已有可写会话；调用方应聚焦原会话。
    AlreadyOpen(SessionOwner),
    /// 目标已被另一在途请求预留。
    Reserved(ReservationId),
    /// 预留编号耗尽。
    Exhausted,
}

impl fmt::Display for ReserveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyOpen(owner) => write!(
                formatter,
                "目标已有可写会话（窗口 {} 标签 {}）",
                owner.window().value(),
                owner.tab().value()
            ),
            Self::Reserved(id) => write!(formatter, "目标已被预留 {}", id.value()),
            Self::Exhausted => formatter.write_str("预留编号已耗尽"),
        }
    }
}

impl Error for ReserveError {}

/// 确认预留失败分类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfirmError {
    /// 预留已释放或从未存在；迟到确认不得接管目标。
    UnknownReservation,
    /// 该标签已持有一个文档；路径变化应走重绑。
    OwnerAlreadyBound,
}

impl fmt::Display for ConfirmError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownReservation => formatter.write_str("预留已释放或不存在"),
            Self::OwnerAlreadyBound => formatter.write_str("标签已持有文档"),
        }
    }
}

impl Error for ConfirmError {}

/// 通过预留绑定新目标失败分类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BindError {
    /// 预留已释放或从未存在；迟到确认不得接管目标。
    UnknownReservation,
    /// 发布后重新解析的目标已有其它可写会话。
    TargetOwned(SessionOwner),
    /// 发布后重新解析的目标被另一在途请求预留。
    TargetReserved(ReservationId),
}

impl fmt::Display for BindError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownReservation => formatter.write_str("预留已释放或不存在"),
            Self::TargetOwned(owner) => write!(
                formatter,
                "发布目标已有可写会话（窗口 {} 标签 {}）",
                owner.window().value(),
                owner.tab().value()
            ),
            Self::TargetReserved(id) => write!(formatter, "发布目标已被预留 {}", id.value()),
        }
    }
}

impl Error for BindError {}

/// 路径重绑失败分类。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RekeyError {
    /// 该所有者没有已打开条目。
    OwnerMissing,
    /// 新目标已有其它可写会话。
    TargetOwned(SessionOwner),
    /// 新目标被在途请求预留。
    TargetReserved(ReservationId),
}

impl fmt::Display for RekeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OwnerMissing => formatter.write_str("会话没有打开条目"),
            Self::TargetOwned(owner) => write!(
                formatter,
                "新目标已有可写会话（窗口 {} 标签 {}）",
                owner.window().value(),
                owner.tab().value()
            ),
            Self::TargetReserved(id) => write!(formatter, "新目标已被预留 {}", id.value()),
        }
    }
}

impl Error for RekeyError {}

struct OpenEntry {
    target: TargetKey,
    owner: SessionOwner,
}

struct PendingEntry {
    id: ReservationId,
    target: TargetKey,
}

/// 全应用打开目标索引；同一目标最多一个可写会话或一个在途预留。
#[derive(Default)]
pub struct OpenRegistry {
    opens: Vec<OpenEntry>,
    pending: Vec<PendingEntry>,
    next: u64,
}

impl OpenRegistry {
    /// 创建空索引。
    pub const fn new() -> Self {
        Self {
            opens: Vec::new(),
            pending: Vec::new(),
            next: 0,
        }
    }

    /// 查询目标当前占用情况。
    pub fn state(&self, target: &TargetKey) -> TargetState {
        if let Some(entry) = self.opens.iter().find(|entry| &entry.target == target) {
            return TargetState::Open(entry.owner);
        }
        if let Some(pending) = self
            .pending
            .iter()
            .find(|pending| &pending.target == target)
        {
            return TargetState::Reserved(pending.id);
        }
        TargetState::Free
    }

    /// 返回持有目标的可写会话。
    pub fn owner_of(&self, target: &TargetKey) -> Option<SessionOwner> {
        self.opens
            .iter()
            .find(|entry| &entry.target == target)
            .map(|entry| entry.owner)
    }

    /// 为在途打开或另存为预留目标；失败时目标占用不变。
    pub fn reserve(&mut self, target: TargetKey) -> Result<ReservationId, ReserveError> {
        if let Some(entry) = self.opens.iter().find(|entry| entry.target == target) {
            return Err(ReserveError::AlreadyOpen(entry.owner));
        }
        if let Some(pending) = self.pending.iter().find(|pending| pending.target == target) {
            return Err(ReserveError::Reserved(pending.id));
        }
        let value = self.next.checked_add(1).ok_or(ReserveError::Exhausted)?;
        self.next = value;
        let id = ReservationId(value);
        self.pending.push(PendingEntry { id, target });
        Ok(id)
    }

    /// 放弃在途请求；只有仍存在的预留会释放目标。
    pub fn release(&mut self, reservation: ReservationId) -> bool {
        let before = self.pending.len();
        self.pending.retain(|pending| pending.id != reservation);
        self.pending.len() != before
    }

    /// 把成功的预留绑定到窗口/标签；失败时预留保持原状。
    pub fn confirm(
        &mut self,
        reservation: ReservationId,
        owner: SessionOwner,
    ) -> Result<(), ConfirmError> {
        let index = self
            .pending
            .iter()
            .position(|pending| pending.id == reservation)
            .ok_or(ConfirmError::UnknownReservation)?;
        if self.opens.iter().any(|entry| entry.owner == owner) {
            return Err(ConfirmError::OwnerAlreadyBound);
        }
        let pending = self.pending.remove(index);
        self.opens.push(OpenEntry {
            target: pending.target,
            owner,
        });
        Ok(())
    }

    /// 关闭会话并释放其目标；返回被释放的身份。
    pub fn remove_owner(&mut self, owner: SessionOwner) -> Option<TargetKey> {
        let index = self.opens.iter().position(|entry| entry.owner == owner)?;
        Some(self.opens.remove(index).target)
    }

    /// 另存为或移动成功后，用该操作自己的预留绑定新目标。
    ///
    /// `published` 必须是写盘成功后重新解析的目标身份：预留时的「缺失名称」
    /// 键在文件出现后已失效，绑定旧键会让同一文件以新身份的第二个可写会话
    /// 再次打开。新目标已有其它会话、或被其它在途请求预留时拒绝，预留保持
    /// 原状供调用方释放或重试。
    ///
    /// 与 [`Self::confirm`] 的区别：标签已持有文档时改绑而不是报错；与
    /// [`Self::rekey`] 的区别：新目标处于本次操作的预留中，允许消费该预留。
    /// 成功后返回被绑定的目标，供调用方同步展示路径或树选区。
    pub fn bind_reserved(
        &mut self,
        reservation: ReservationId,
        owner: SessionOwner,
        published: TargetKey,
    ) -> Result<TargetKey, BindError> {
        let index = self
            .pending
            .iter()
            .position(|pending| pending.id == reservation)
            .ok_or(BindError::UnknownReservation)?;
        if let Some(entry) = self
            .opens
            .iter()
            .find(|entry| entry.target == published && entry.owner != owner)
        {
            return Err(BindError::TargetOwned(entry.owner));
        }
        if let Some(pending) = self
            .pending
            .iter()
            .find(|pending| pending.id != reservation && pending.target == published)
        {
            return Err(BindError::TargetReserved(pending.id));
        }
        self.pending.remove(index);
        match self.opens.iter_mut().find(|entry| entry.owner == owner) {
            Some(entry) => entry.target = published.clone(),
            None => self.opens.push(OpenEntry {
                target: published.clone(),
                owner,
            }),
        }
        Ok(published)
    }

    /// 保存替换 inode、移动或外部路径变化后，把会话重绑到新目标。
    pub fn rekey(&mut self, owner: SessionOwner, target: TargetKey) -> Result<(), RekeyError> {
        let index = self
            .opens
            .iter()
            .position(|entry| entry.owner == owner)
            .ok_or(RekeyError::OwnerMissing)?;
        if let Some(entry) = self
            .opens
            .iter()
            .find(|entry| entry.target == target && entry.owner != owner)
        {
            return Err(RekeyError::TargetOwned(entry.owner));
        }
        if let Some(pending) = self.pending.iter().find(|pending| pending.target == target) {
            return Err(RekeyError::TargetReserved(pending.id));
        }
        self.opens[index].target = target;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    use aline_source::fs::FileIdentity;

    use super::{
        BindError, CaseSensitivity, ConfirmError, OpenRegistry, RekeyError, ReserveError,
        SessionOwner, TabId, TargetError, TargetKey, TargetState, WindowId, resolve_target,
    };

    fn owner(window: u64, tab: u64) -> SessionOwner {
        SessionOwner::new(WindowId::from_value(window), TabId::from_value(tab))
    }

    fn existing(dev: u64, ino: u64) -> TargetKey {
        TargetKey::existing(FileIdentity { dev, ino })
    }

    fn missing(parent: FileIdentity, name: &str, case: CaseSensitivity) -> TargetKey {
        TargetKey::missing(parent, name, case)
    }

    fn parent(dev: u64, ino: u64) -> FileIdentity {
        FileIdentity { dev, ino }
    }

    #[test]
    fn new_registry_starts_with_every_target_free() {
        let registry = OpenRegistry::new();
        assert_eq!(registry.state(&existing(1, 2)), TargetState::Free);
        assert_eq!(
            registry.state(&missing(
                parent(1, 2),
                "Note.md",
                CaseSensitivity::Insensitive
            )),
            TargetState::Free
        );
    }

    #[test]
    fn case_sensitive_missing_names_stay_distinct() {
        let first = missing(parent(1, 2), "Note.md", CaseSensitivity::Sensitive);
        let second = missing(parent(1, 2), "note.md", CaseSensitivity::Sensitive);
        assert_ne!(first, second);
    }

    #[test]
    fn case_insensitive_missing_names_collapse_to_one_reservation() {
        let first = missing(parent(1, 2), "Note.md", CaseSensitivity::Insensitive);
        let second = missing(parent(1, 2), "note.md", CaseSensitivity::Insensitive);
        assert_eq!(first, second);
    }

    #[test]
    fn same_missing_name_in_two_parents_stays_distinct() {
        let first = missing(parent(1, 2), "Note.md", CaseSensitivity::Insensitive);
        let second = missing(parent(1, 3), "Note.md", CaseSensitivity::Insensitive);
        assert_ne!(first, second);
    }

    #[test]
    fn second_reservation_of_one_target_is_refused() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let target = existing(1, 2);
        let first = registry.reserve(target.clone())?;
        assert!(matches!(
            registry.reserve(target),
            Err(ReserveError::Reserved(id)) if id == first
        ));
        Ok(())
    }

    #[test]
    fn release_allows_the_next_reservation() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let target = existing(1, 2);
        let first = registry.reserve(target.clone())?;
        assert!(registry.release(first));
        assert!(registry.reserve(target).is_ok());
        Ok(())
    }

    #[test]
    fn stale_reservation_cannot_confirm_a_released_target() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let target = existing(1, 2);
        let first = registry.reserve(target.clone())?;
        assert!(registry.release(first));
        let second = registry.reserve(target)?;
        assert!(matches!(
            registry.confirm(first, owner(1, 1)),
            Err(ConfirmError::UnknownReservation)
        ));
        assert!(registry.confirm(second, owner(1, 1)).is_ok());
        Ok(())
    }

    #[test]
    fn confirm_binds_owner_and_close_releases_the_identity() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let target = existing(1, 2);
        let reservation = registry.reserve(target.clone())?;
        let first = owner(1, 1);
        registry.confirm(reservation, first)?;
        assert_eq!(registry.owner_of(&target), Some(first));
        assert_eq!(registry.state(&target), TargetState::Open(first));
        assert_eq!(registry.remove_owner(first), Some(target.clone()));
        assert_eq!(registry.state(&target), TargetState::Free);
        Ok(())
    }

    #[test]
    fn untitled_save_target_can_only_be_confirmed_by_one_window() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let target = missing(parent(1, 2), "new.md", CaseSensitivity::Insensitive);
        let reservation = registry.reserve(target.clone())?;
        registry.confirm(reservation, owner(1, 1))?;
        assert!(matches!(
            registry.reserve(target),
            Err(ReserveError::AlreadyOpen(current)) if current == owner(1, 1)
        ));
        Ok(())
    }

    #[test]
    fn first_save_binds_an_unbound_owner_through_its_reservation() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let target = missing(parent(1, 2), "New.md", CaseSensitivity::Insensitive);
        let reservation = registry.reserve(target.clone())?;
        let first = owner(1, 1);
        assert_eq!(
            registry.bind_reserved(reservation, first, target.clone())?,
            target
        );
        assert_eq!(registry.owner_of(&target), Some(first));
        Ok(())
    }

    #[test]
    fn save_as_rebinds_the_existing_owner_and_releases_the_old_target() -> Result<(), Box<dyn Error>>
    {
        let mut registry = OpenRegistry::new();
        let first = owner(1, 1);
        let old = existing(1, 2);
        let new = existing(1, 3);
        let opened = registry.reserve(old.clone())?;
        registry.confirm(opened, first)?;
        let target = registry.reserve(new.clone())?;
        assert_eq!(registry.bind_reserved(target, first, new.clone())?, new);
        assert_eq!(registry.owner_of(&new), Some(first));
        assert_eq!(registry.state(&old), TargetState::Free);
        Ok(())
    }

    #[test]
    fn stale_bind_does_not_create_an_entry() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let target = existing(1, 2);
        let reservation = registry.reserve(target.clone())?;
        assert!(registry.release(reservation));
        assert_eq!(
            registry.bind_reserved(reservation, owner(1, 1), target.clone()),
            Err(BindError::UnknownReservation)
        );
        assert_eq!(registry.state(&target), TargetState::Free);
        Ok(())
    }

    #[test]
    fn published_target_rebinds_to_the_re_resolved_identity() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let first = owner(1, 1);
        let reserved = missing(parent(1, 2), "New.md", CaseSensitivity::Insensitive);
        let published = existing(1, 7);
        let reservation = registry.reserve(reserved.clone())?;
        assert_eq!(
            registry.bind_reserved(reservation, first, published.clone())?,
            published
        );
        assert_eq!(registry.owner_of(&published), Some(first));
        assert_eq!(registry.state(&reserved), TargetState::Free);
        assert!(matches!(
            registry.reserve(published),
            Err(ReserveError::AlreadyOpen(current)) if current == first
        ));
        Ok(())
    }

    #[test]
    fn bind_refuses_a_published_target_owned_by_another_session() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let first = owner(1, 1);
        let second = owner(2, 1);
        let owned = existing(1, 3);
        let opened = registry.reserve(owned.clone())?;
        registry.confirm(opened, second)?;

        let reservation = registry.reserve(missing(
            parent(1, 2),
            "New.md",
            CaseSensitivity::Insensitive,
        ))?;
        assert_eq!(
            registry.bind_reserved(reservation, first, owned.clone()),
            Err(BindError::TargetOwned(second))
        );
        assert_eq!(registry.owner_of(&owned), Some(second));
        assert_eq!(registry.state(&owned), TargetState::Open(second));
        Ok(())
    }

    #[test]
    fn bind_refuses_a_published_target_reserved_by_another_request() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let published = existing(1, 3);
        let other = registry.reserve(published.clone())?;

        let reserved = missing(parent(1, 2), "New.md", CaseSensitivity::Insensitive);
        let reservation = registry.reserve(reserved.clone())?;
        assert_eq!(
            registry.bind_reserved(reservation, owner(1, 1), published.clone()),
            Err(BindError::TargetReserved(other))
        );
        assert_eq!(registry.state(&published), TargetState::Reserved(other));
        assert_eq!(
            registry.state(&reserved),
            TargetState::Reserved(reservation),
            "失败的绑定不能吞掉本次预留"
        );
        Ok(())
    }

    #[test]
    fn rekey_replaces_the_identity_after_atomic_save() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let first = owner(1, 1);
        let old = existing(1, 2);
        let new = existing(1, 3);
        let reservation = registry.reserve(old.clone())?;
        registry.confirm(reservation, first)?;
        registry.rekey(first, new.clone())?;
        assert_eq!(registry.owner_of(&new), Some(first));
        assert_eq!(registry.state(&old), TargetState::Free);
        Ok(())
    }

    #[test]
    fn rekey_refuses_a_target_owned_by_another_session() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let first = owner(1, 1);
        let second = owner(2, 1);
        let first_target = existing(1, 2);
        let second_target = existing(1, 3);
        let a = registry.reserve(first_target)?;
        registry.confirm(a, first)?;
        let b = registry.reserve(second_target.clone())?;
        registry.confirm(b, second)?;
        assert!(matches!(
            registry.rekey(first, second_target),
            Err(RekeyError::TargetOwned(current)) if current == second
        ));
        Ok(())
    }

    #[test]
    fn state_distinguishes_free_reserved_and_open() -> Result<(), Box<dyn Error>> {
        let mut registry = OpenRegistry::new();
        let target = existing(1, 2);
        assert_eq!(registry.state(&target), TargetState::Free);
        let reservation = registry.reserve(target.clone())?;
        assert_eq!(registry.state(&target), TargetState::Reserved(reservation));
        registry.confirm(reservation, owner(1, 1))?;
        assert_eq!(registry.state(&target), TargetState::Open(owner(1, 1)));
        Ok(())
    }

    // ---- 真实文件系统解析：任务 1.1 的最小夹具 ----

    struct TempWorkspace(PathBuf);

    impl TempWorkspace {
        fn create(prefix: &str) -> Result<Self, Box<dyn Error>> {
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            for attempt in 0..100u32 {
                let path = std::env::temp_dir().join(format!(
                    "aline-m5-{prefix}-{}-{nanos:x}-{attempt}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error.into()),
                }
            }
            Err("无法创建临时工作区".into())
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolver_follows_hard_links_and_symlinks_to_one_identity() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("aliases")?;
        let original = workspace.path().join("Note.md");
        fs::write(&original, "正文\n")?;
        let hard = workspace.path().join("hard.md");
        fs::hard_link(&original, &hard)?;
        let symlink = workspace.path().join("link.md");
        std::os::unix::fs::symlink(&original, &symlink)?;

        let a = resolve_target(&original)?;
        let b = resolve_target(&hard)?;
        let c = resolve_target(&symlink)?;
        assert_eq!(a.key(), b.key());
        assert_eq!(a.key(), c.key());
        assert_eq!(a.canonical_path(), c.canonical_path());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn resolver_merges_dot_segments_of_the_same_file() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("dot-segments")?;
        let original = workspace.path().join("Note.md");
        fs::write(&original, "正文\n")?;
        let dotted = workspace.path().join(".").join("Note.md");
        let a = resolve_target(&original)?;
        let b = resolve_target(&dotted)?;
        assert_eq!(a.key(), b.key());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn opening_one_file_twice_through_aliases_is_refused() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("alias-registry")?;
        let original = workspace.path().join("Note.md");
        fs::write(&original, "正文\n")?;
        let symlink = workspace.path().join("link.md");
        std::os::unix::fs::symlink(&original, &symlink)?;

        let mut registry = OpenRegistry::new();
        let first = resolve_target(&original)?;
        let second = resolve_target(&symlink)?;
        let reservation = registry.reserve(first.key().clone())?;
        let opened = owner(1, 1);
        registry.confirm(reservation, opened)?;
        assert!(matches!(
            registry.reserve(second.key().clone()),
            Err(ReserveError::AlreadyOpen(current)) if current == opened
        ));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn resolver_requires_an_absolute_path() -> Result<(), Box<dyn Error>> {
        match resolve_target(Path::new("relative.md")) {
            Err(TargetError::RelativePath) => Ok(()),
            other => Err(format!("相对路径应被拒绝，实际 {other:?}").into()),
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolver_rejects_a_directory() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("directory")?;
        match resolve_target(workspace.path()) {
            Err(TargetError::NotAFile) => Ok(()),
            other => Err(format!("目录应被拒绝，实际 {other:?}").into()),
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolver_keys_a_missing_target_by_parent_and_name() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("missing")?;
        let target = resolve_target(&workspace.path().join("New.md"))?;
        assert!(matches!(target.key(), TargetKey::Missing { .. }));
        assert_eq!(target.path(), workspace.path().join("New.md"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn resolver_rejects_a_missing_parent() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("no-parent")?;
        let target = workspace.path().join("absent").join("New.md");
        match resolve_target(&target) {
            Err(TargetError::MissingParent) => Ok(()),
            other => Err(format!("缺失父目录应被拒绝，实际 {other:?}").into()),
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolver_distinguishes_same_name_in_two_directories() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("two-dirs")?;
        let first = workspace.path().join("a");
        let second = workspace.path().join("b");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        let a = resolve_target(&first.join("Note.md"))?;
        let b = resolve_target(&second.join("Note.md"))?;
        assert_ne!(a.key(), b.key());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn resolver_uses_the_volume_case_semantics() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("case")?;
        fs::write(workspace.path().join("Note.md"), "正文\n")?;
        let lower = resolve_target(&workspace.path().join("note.md"))?;
        match super::volume_case_sensitivity(workspace.path()) {
            CaseSensitivity::Insensitive => {
                assert!(matches!(lower.key(), TargetKey::Existing { .. }));
            }
            CaseSensitivity::Sensitive => {
                assert!(matches!(lower.key(), TargetKey::Missing { .. }));
            }
        }
        Ok(())
    }
}
