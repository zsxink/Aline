//! 移动/重命名预检与引用影响清单。
//!
//! 预检只读取元数据，不执行任何移动；[`MovePlan::publish`] 用平台排他移动发布。
//! 发布前后文件身份可能变化，发布前由平台原语以新的源身份复核，发布后再确认
//! 目标身份。

use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};

use aline_source::fs::FileIdentity;
use aline_source::{ExclusiveMoveOutcome, publish_exclusive_move};

use crate::document::CaseSensitivity;

/// 一次移动/重命名请求。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MoveRequest {
    source: PathBuf,
    destination: PathBuf,
}

impl MoveRequest {
    /// 构造请求；路径必须是绝对路径，预检会拒绝相对路径。
    pub fn new(source: impl Into<PathBuf>, destination: impl Into<PathBuf>) -> Self {
        Self {
            source: source.into(),
            destination: destination.into(),
        }
    }

    /// 被移动的源路径。
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// 目标路径；可以尚不存在，但父目录必须存在。
    pub fn destination(&self) -> &Path {
        &self.destination
    }
}

/// 调用方跟踪的一个路径（打开文档或资源引用）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackedPath {
    path: PathBuf,
    work_in_flight: bool,
}

impl TrackedPath {
    /// 记录路径及该路径上是否有保存/资源任务在途。
    pub fn new(path: impl Into<PathBuf>, work_in_flight: bool) -> Self {
        Self {
            path: path.into(),
            work_in_flight,
        }
    }

    /// 跟踪的路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 是否有尚未结算的保存或资源任务。
    pub const fn work_in_flight(&self) -> bool {
        self.work_in_flight
    }
}

/// 受影响路径的类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImpactKind {
    /// 打开文档。
    Document,
    /// 资源引用（例如内嵌图片）。
    Resource,
}

/// 一条路径影响：原路径与移动后的新路径。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PathImpact {
    original: PathBuf,
    updated: PathBuf,
    kind: ImpactKind,
    work_in_flight: bool,
}

impl PathImpact {
    /// 移动前的路径。
    pub fn original(&self) -> &Path {
        &self.original
    }

    /// 移动后的路径。
    pub fn updated(&self) -> &Path {
        &self.updated
    }

    /// 影响类别。
    pub const fn kind(&self) -> ImpactKind {
        self.kind
    }

    /// 该路径上是否有保存/资源任务在途。
    pub const fn work_in_flight(&self) -> bool {
        self.work_in_flight
    }
}

/// 预检通过后的移动计划；不代表移动已经发生。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MovePlan {
    source: PathBuf,
    destination: PathBuf,
    source_identity: FileIdentity,
    impacts: Vec<PathImpact>,
    case: CaseSensitivity,
}

impl MovePlan {
    /// 源路径。
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// 目标路径。
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// 预检时观察到的源文件身份；发布前应用新身份复核。
    pub const fn source_identity(&self) -> FileIdentity {
        self.source_identity
    }

    /// 受影响的文档与资源路径清单。
    pub fn impacts(&self) -> &[PathImpact] {
        &self.impacts
    }

    /// 是否有受影响的文档/资源仍带在途任务；调用方应等待结算后再发布。
    pub fn has_pending_work(&self) -> bool {
        self.impacts.iter().any(|impact| impact.work_in_flight)
    }

    /// 用发布前重新读取的源身份复核计划；身份变化时拒绝继续。
    pub fn revalidate(&self, source_now: FileIdentity) -> Result<(), MoveError> {
        if source_now == self.source_identity {
            Ok(())
        } else {
            Err(MoveError::SourceChanged)
        }
    }

    /// 用平台排他移动发布本计划；消费计划，重试必须先重新预检。
    ///
    /// 发布前由平台原语以 [`Self::source_identity`] 复核源身份，发布后确认目标持有
    /// 该身份。三种结果见 [`ExclusiveMoveOutcome`]：未发布、已发布并确认、已发布但
    /// 无法确认；未确认时调用方必须暂停相关写入并重新观察磁盘身份，禁止盲目重试、
    /// 删除源或伪造回滚。调用方还应在发布前确认 [`Self::has_pending_work`] 为假。
    pub fn publish(self) -> ExclusiveMoveOutcome {
        publish_exclusive_move(&self.source, &self.destination, self.source_identity)
    }

    /// 计划采用的路径比较语义。
    pub const fn case_sensitivity(&self) -> CaseSensitivity {
        self.case
    }
}

/// 预检失败分类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MoveError {
    /// 源、目标或工作区根是相对路径。
    RelativePath,
    /// 源不存在。
    SourceMissing,
    /// 目标没有可用的文件名。
    DestinationMissingName,
    /// 目标父目录不存在或不是目录。
    MissingDestinationParent,
    /// 目标解析后落在工作区根之外（例如穿过指向外部的符号链接）。
    OutsideWorkspace,
    /// 目标位于源目录自身或其后代中。
    DestinationInsideSource,
    /// 目标已存在且不是同一个文件身份。
    DestinationOccupied,
    /// 源与目标解析为同一路径，无需移动。
    NoChange,
    /// 复核时源文件身份已变化。
    SourceChanged,
    /// 当前平台未实现预检。
    UnsupportedPlatform,
    /// 其它 I/O 失败。
    Io(io::ErrorKind),
}

impl fmt::Display for MoveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RelativePath => formatter.write_str("移动路径必须是绝对路径"),
            Self::SourceMissing => formatter.write_str("移动源不存在"),
            Self::DestinationMissingName => formatter.write_str("目标缺少文件名"),
            Self::MissingDestinationParent => formatter.write_str("目标父目录不存在"),
            Self::OutsideWorkspace => formatter.write_str("目标位于工作区之外"),
            Self::DestinationInsideSource => formatter.write_str("目标位于源目录内部"),
            Self::DestinationOccupied => formatter.write_str("目标已存在"),
            Self::NoChange => formatter.write_str("源与目标相同"),
            Self::SourceChanged => formatter.write_str("源文件身份已变化"),
            Self::UnsupportedPlatform => formatter.write_str("当前平台不支持移动预检"),
            Self::Io(kind) => write!(formatter, "移动预检失败: {kind:?}"),
        }
    }
}

impl Error for MoveError {}

/// 预检一次移动：校验路径关系与目标占用，并列出受影响的文档和资源。
///
/// 不执行移动、不创建目录、不修改任何文件；`case` 由调用方按目标卷语义提供。
pub fn plan_move(
    request: &MoveRequest,
    workspace_root: &Path,
    case: CaseSensitivity,
    documents: &[TrackedPath],
    resources: &[TrackedPath],
) -> Result<MovePlan, MoveError> {
    if !request.source.is_absolute()
        || !request.destination.is_absolute()
        || !workspace_root.is_absolute()
    {
        return Err(MoveError::RelativePath);
    }
    #[cfg(unix)]
    {
        plan_move_unix(request, workspace_root, case, documents, resources)
    }
    #[cfg(not(unix))]
    {
        let _ = (request, workspace_root, case, documents, resources);
        Err(MoveError::UnsupportedPlatform)
    }
}

#[cfg(unix)]
fn plan_move_unix(
    request: &MoveRequest,
    workspace_root: &Path,
    case: CaseSensitivity,
    documents: &[TrackedPath],
    resources: &[TrackedPath],
) -> Result<MovePlan, MoveError> {
    use std::os::unix::fs::MetadataExt;

    let name = request
        .destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(MoveError::DestinationMissingName)?;
    let destination_parent = request
        .destination
        .parent()
        .ok_or(MoveError::MissingDestinationParent)?;
    match std::fs::metadata(destination_parent) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(MoveError::MissingDestinationParent),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(MoveError::MissingDestinationParent);
        }
        Err(error) => return Err(MoveError::Io(error.kind())),
    }
    let canonical_parent =
        std::fs::canonicalize(destination_parent).map_err(|error| MoveError::Io(error.kind()))?;
    let canonical_root =
        std::fs::canonicalize(workspace_root).map_err(|error| MoveError::Io(error.kind()))?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(MoveError::OutsideWorkspace);
    }

    let source_metadata = match std::fs::symlink_metadata(&request.source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(MoveError::SourceMissing);
        }
        Err(error) => return Err(MoveError::Io(error.kind())),
    };
    let source_identity = FileIdentity {
        dev: source_metadata.dev(),
        ino: source_metadata.ino(),
    };
    if request.source == request.destination {
        return Err(MoveError::NoChange);
    }

    let canonical_destination = canonical_parent.join(name);
    if source_metadata.is_dir() {
        let canonical_source =
            std::fs::canonicalize(&request.source).map_err(|error| MoveError::Io(error.kind()))?;
        if canonical_destination == canonical_source {
            return Err(MoveError::NoChange);
        }
        if canonical_destination.starts_with(&canonical_source) {
            return Err(MoveError::DestinationInsideSource);
        }
    }

    match std::fs::symlink_metadata(&request.destination) {
        Ok(destination_metadata) => {
            let destination_identity = FileIdentity {
                dev: destination_metadata.dev(),
                ino: destination_metadata.ino(),
            };
            if destination_identity != source_identity {
                return Err(MoveError::DestinationOccupied);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(MoveError::Io(error.kind())),
    }

    let mut impacts: Vec<PathImpact> = Vec::new();
    for (tracked, kind) in documents
        .iter()
        .map(|tracked| (tracked, ImpactKind::Document))
        .chain(
            resources
                .iter()
                .map(|tracked| (tracked, ImpactKind::Resource)),
        )
    {
        let Some(updated) =
            rebase_path(tracked.path(), &request.source, &request.destination, case)
        else {
            continue;
        };
        if let Some(existing) = impacts
            .iter_mut()
            .find(|impact| impact.original == tracked.path)
        {
            // 同一路径可能同时出现在文档和资源清单；任一处在途都不能被丢弃。
            existing.work_in_flight |= tracked.work_in_flight;
            continue;
        }
        impacts.push(PathImpact {
            original: tracked.path.clone(),
            updated,
            kind,
            work_in_flight: tracked.work_in_flight,
        });
    }

    Ok(MovePlan {
        source: request.source.clone(),
        destination: request.destination.clone(),
        source_identity,
        impacts,
        case,
    })
}

/// 把位于移动源之下的路径重绑到目标位置；不在源之下返回 `None`。
///
/// 大小写语义由调用方按目标卷提供；源自身重绑为目标本身。
pub(crate) fn rebase_path(
    path: &Path,
    source: &Path,
    destination: &Path,
    case: CaseSensitivity,
) -> Option<PathBuf> {
    let rest = strip_prefix_case(path, source, case)?;
    if rest.as_os_str().is_empty() {
        Some(destination.to_path_buf())
    } else {
        Some(destination.join(rest))
    }
}

fn strip_prefix_case(path: &Path, prefix: &Path, case: CaseSensitivity) -> Option<PathBuf> {
    match case {
        CaseSensitivity::Sensitive => path.strip_prefix(prefix).ok().map(Path::to_path_buf),
        CaseSensitivity::Insensitive => {
            let path_components: Vec<Component<'_>> = path.components().collect();
            let prefix_components: Vec<Component<'_>> = prefix.components().collect();
            if path_components.len() < prefix_components.len() {
                return None;
            }
            let matches = path_components
                .iter()
                .zip(&prefix_components)
                .all(|(left, right)| {
                    left.as_os_str().to_string_lossy().to_lowercase()
                        == right.as_os_str().to_string_lossy().to_lowercase()
                });
            if !matches {
                return None;
            }
            Some(path_components[prefix_components.len()..].iter().collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::path::{Path, PathBuf};

    use aline_source::fs::FileIdentity;
    use aline_source::{ExclusiveMoveError, ExclusiveMoveOutcome};

    use crate::document::CaseSensitivity;
    use crate::workspace::test_support::TempWorkspace;

    use super::{MoveError, MoveRequest, PathImpact, TrackedPath, plan_move};

    fn write(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, bytes)?;
        Ok(())
    }

    fn unix_identity(path: &Path) -> Result<FileIdentity, Box<dyn Error>> {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::symlink_metadata(path)?;
        Ok(FileIdentity {
            dev: metadata.dev(),
            ino: metadata.ino(),
        })
    }

    fn empty_context() -> (&'static [TrackedPath], &'static [TrackedPath]) {
        (&[], &[])
    }

    fn impact_pairs(impacts: &[PathImpact]) -> Vec<(PathBuf, PathBuf)> {
        impacts
            .iter()
            .map(|impact| {
                (
                    impact.original().to_path_buf(),
                    impact.updated().to_path_buf(),
                )
            })
            .collect()
    }

    #[test]
    fn rejects_relative_paths() {
        let error = plan_move(
            &MoveRequest::new(PathBuf::from("a.md"), PathBuf::from("/tmp/b.md")),
            Path::new("/tmp"),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        );
        assert!(matches!(error, Err(MoveError::RelativePath)));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_moving_a_directory_into_itself() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("into-self")?;
        let directory = workspace.join("dir");
        fs::create_dir(&directory)?;
        let error = plan_move(
            &MoveRequest::new(directory.clone(), directory.join("inside")),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        );
        assert!(matches!(error, Err(MoveError::DestinationInsideSource)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_moving_a_directory_into_its_descendant() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("descendant")?;
        let directory = workspace.join("dir");
        fs::create_dir_all(directory.join("sub"))?;
        let error = plan_move(
            &MoveRequest::new(directory.clone(), directory.join("sub/deeper")),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        );
        assert!(matches!(error, Err(MoveError::DestinationInsideSource)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_destinations_that_escape_through_a_symlink() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("escape")?;
        let outside = TempWorkspace::create("outside")?;
        std::os::unix::fs::symlink(outside.path(), workspace.join("escape"))?;
        let source = workspace.join("a.md");
        write(&source, b"a")?;
        let error = plan_move(
            &MoveRequest::new(source, workspace.join("escape/b.md")),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        );
        assert!(matches!(error, Err(MoveError::OutsideWorkspace)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn same_prefix_sibling_is_not_affected() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("sibling")?;
        let source = workspace.join("a");
        fs::create_dir(&source)?;
        let sibling = workspace.join("ab/x.md");
        write(&sibling, b"x")?;
        let documents = [TrackedPath::new(sibling.clone(), false)];
        let (_, resources) = empty_context();
        let plan = plan_move(
            &MoveRequest::new(source.clone(), workspace.join("a2")),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &documents,
            resources,
        )?;
        assert!(plan.impacts().is_empty());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_an_occupied_destination_without_touching_either_file() -> Result<(), Box<dyn Error>>
    {
        let workspace = TempWorkspace::create("occupied")?;
        let source = workspace.join("a.md");
        let target = workspace.join("b.md");
        write(&source, b"source")?;
        write(&target, b"target")?;
        let error = plan_move(
            &MoveRequest::new(source.clone(), target.clone()),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        );
        assert!(matches!(error, Err(MoveError::DestinationOccupied)));
        assert_eq!(fs::read(&source)?, b"source");
        assert_eq!(fs::read(&target)?, b"target");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn case_only_rename_is_allowed_and_maps_the_document() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("case-only")?;
        let source = workspace.join("Note.md");
        write(&source, b"note")?;
        let documents = [TrackedPath::new(source.clone(), true)];
        let plan = plan_move(
            &MoveRequest::new(source, workspace.join("note.md")),
            workspace.path(),
            CaseSensitivity::Insensitive,
            &documents,
            &[],
        )?;
        assert_eq!(
            impact_pairs(plan.impacts()),
            [(workspace.join("Note.md"), workspace.join("note.md"),)]
        );
        assert!(plan.impacts()[0].work_in_flight());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn case_semantics_decide_whether_a_reference_is_affected() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("case-refs")?;
        let source = workspace.join("a.md");
        write(&source, b"a")?;
        let upper = workspace.join("A.md");
        let documents = [TrackedPath::new(upper.clone(), false)];

        let insensitive = plan_move(
            &MoveRequest::new(source.clone(), workspace.join("b.md")),
            workspace.path(),
            CaseSensitivity::Insensitive,
            &documents,
            &[],
        )?;
        assert_eq!(
            impact_pairs(insensitive.impacts()),
            [(upper.clone(), workspace.join("b.md"))]
        );

        let sensitive = plan_move(
            &MoveRequest::new(source, workspace.join("c.md")),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &documents,
            &[],
        )?;
        assert!(sensitive.impacts().is_empty());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn duplicate_tracking_entries_merge_in_flight_work() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("duplicate-track")?;
        let directory = workspace.join("dir");
        fs::create_dir(&directory)?;
        let resource = workspace.join("dir/img.png");
        write(&resource, b"png")?;
        let documents = [TrackedPath::new(resource.clone(), false)];
        let resources = [TrackedPath::new(resource.clone(), true)];

        let plan = plan_move(
            &MoveRequest::new(directory, workspace.join("moved")),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &documents,
            &resources,
        )?;
        assert_eq!(plan.impacts().len(), 1, "同一路径只保留一条影响");
        assert!(
            plan.impacts()[0].work_in_flight(),
            "后出现的在途标记不能被丢弃"
        );
        assert!(plan.has_pending_work());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn moving_the_tracked_file_itself_keeps_an_exact_destination_path() -> Result<(), Box<dyn Error>>
    {
        let workspace = TempWorkspace::create("self-move")?;
        let source = workspace.join("note.md");
        write(&source, b"note")?;
        let destination = workspace.join("renamed.md");
        let documents = [TrackedPath::new(source.clone(), false)];

        let plan = plan_move(
            &MoveRequest::new(source, destination.clone()),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &documents,
            &[],
        )?;
        assert_eq!(plan.impacts().len(), 1);
        assert_eq!(
            plan.impacts()[0].updated().as_os_str(),
            destination.as_os_str(),
            "移动文件自身时新路径不能带尾分隔符"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn moving_a_directory_maps_documents_and_resources() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("directory")?;
        let directory = workspace.join("dir");
        fs::create_dir_all(&directory)?;
        let document = workspace.join("dir/note.md");
        let resource = workspace.join("dir/img.png");
        write(&document, b"note")?;
        write(&resource, b"png")?;
        let documents = [TrackedPath::new(document.clone(), true)];
        let resources = [TrackedPath::new(resource.clone(), true)];

        let plan = plan_move(
            &MoveRequest::new(directory, workspace.join("moved")),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &documents,
            &resources,
        )?;
        assert_eq!(
            impact_pairs(plan.impacts()),
            [
                (document, workspace.join("moved/note.md")),
                (resource, workspace.join("moved/img.png")),
            ]
        );
        assert!(plan.impacts().iter().all(|impact| impact.work_in_flight()));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_target_outside_the_moved_directory_is_not_affected() -> Result<(), Box<dyn Error>>
    {
        let workspace = TempWorkspace::create("link-target")?;
        let directory = workspace.join("dir");
        fs::create_dir_all(&directory)?;
        let target = workspace.join("outside/target.md");
        write(&target, b"target")?;
        let link = directory.join("link.md");
        std::os::unix::fs::symlink(&target, &link)?;
        let documents = [
            TrackedPath::new(link.clone(), false),
            TrackedPath::new(target.clone(), false),
        ];

        let plan = plan_move(
            &MoveRequest::new(directory, workspace.join("moved")),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &documents,
            &[],
        )?;
        assert_eq!(
            impact_pairs(plan.impacts()),
            [(link, workspace.join("moved/link.md"))]
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn revalidate_rejects_a_source_identity_change() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("revalidate")?;
        let source = workspace.join("a.md");
        write(&source, b"before")?;
        let original = unix_identity(&source)?;
        let plan = plan_move(
            &MoveRequest::new(source.clone(), workspace.join("b.md")),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        )?;
        assert_eq!(plan.source_identity(), original);
        plan.revalidate(original)?;

        fs::remove_file(&source)?;
        write(&source, b"after replacement")?;
        let replaced = unix_identity(&source)?;
        assert_ne!(replaced, original);
        assert!(matches!(
            plan.revalidate(replaced),
            Err(MoveError::SourceChanged)
        ));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn publish_moves_the_planned_file_and_reports_the_observed_identity()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("publish")?;
        let source = workspace.join("note.md");
        let destination = workspace.join("renamed.md");
        write(&source, b"note")?;
        let plan = plan_move(
            &MoveRequest::new(source.clone(), destination.clone()),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        )?;
        let expected = plan.source_identity();

        match plan.publish() {
            ExclusiveMoveOutcome::Published(published) => {
                assert_eq!(published.identity(), expected);
                assert_eq!(published.source(), source.as_path());
                assert_eq!(published.destination(), destination.as_path());
            }
            other => return Err(format!("预期已发布，实际 {other:?}").into()),
        }
        assert_eq!(fs::read(&destination)?, b"note");
        assert_eq!(unix_identity(&destination)?, expected);
        assert!(matches!(
            fs::symlink_metadata(&source),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        ));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn publish_follows_a_symlinked_destination_parent_like_preflight() -> Result<(), Box<dyn Error>>
    {
        let workspace = TempWorkspace::create("publish-symlink")?;
        let real = workspace.join("real");
        fs::create_dir(&real)?;
        let link = workspace.join("link");
        std::os::unix::fs::symlink(&real, &link)?;
        let source = workspace.join("note.md");
        write(&source, b"note")?;
        let destination = link.join("renamed.md");
        let plan = plan_move(
            &MoveRequest::new(source.clone(), destination.clone()),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        )?;
        let expected = plan.source_identity();

        match plan.publish() {
            ExclusiveMoveOutcome::Published(published) => {
                assert_eq!(published.identity(), expected);
                assert_eq!(published.destination(), destination.as_path());
            }
            other => return Err(format!("预期已发布，实际 {other:?}").into()),
        }
        assert_eq!(fs::read(real.join("renamed.md"))?, b"note");
        assert_eq!(unix_identity(&real.join("renamed.md"))?, expected);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn publish_refuses_a_target_created_after_planning_and_replanning_reports_occupation()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("publish-race")?;
        let source = workspace.join("a.md");
        let destination = workspace.join("b.md");
        write(&source, b"source")?;
        let request = MoveRequest::new(source.clone(), destination.clone());
        let plan = plan_move(
            &request,
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        )?;

        write(&destination, b"victim")?;
        let victim = unix_identity(&destination)?;
        match plan.publish() {
            ExclusiveMoveOutcome::Unpublished(ExclusiveMoveError::TargetOccupied) => {}
            other => return Err(format!("预期目标占用，实际 {other:?}").into()),
        }
        assert_eq!(fs::read(&source)?, b"source");
        assert_eq!(fs::read(&destination)?, b"victim");
        assert_eq!(unix_identity(&destination)?, victim);
        assert!(matches!(
            plan_move(
                &request,
                workspace.path(),
                CaseSensitivity::Sensitive,
                &[],
                &[]
            ),
            Err(MoveError::DestinationOccupied)
        ));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn publish_refuses_a_replaced_source_and_replanning_captures_the_new_identity()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("publish-replaced")?;
        let source = workspace.join("a.md");
        let destination = workspace.join("b.md");
        write(&source, b"before")?;
        let request = MoveRequest::new(source.clone(), destination.clone());
        let plan = plan_move(
            &request,
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        )?;
        let original = plan.source_identity();

        fs::remove_file(&source)?;
        write(&source, b"replacement")?;
        let replaced = unix_identity(&source)?;
        assert_ne!(replaced, original);

        match plan.publish() {
            ExclusiveMoveOutcome::Unpublished(ExclusiveMoveError::SourceChanged) => {}
            other => return Err(format!("预期源身份变化，实际 {other:?}").into()),
        }
        assert_eq!(fs::read(&source)?, b"replacement");
        assert_eq!(unix_identity(&source)?, replaced);
        assert!(matches!(
            fs::symlink_metadata(&destination),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        ));

        let replanned = plan_move(
            &request,
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        )?;
        assert_eq!(replanned.source_identity(), replaced);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn publish_refuses_a_hard_link_alias_that_preflight_allows() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("publish-alias")?;
        let source = workspace.join("a.md");
        let destination = workspace.join("b.md");
        write(&source, b"shared")?;
        fs::hard_link(&source, &destination)?;
        let plan = plan_move(
            &MoveRequest::new(source.clone(), destination.clone()),
            workspace.path(),
            CaseSensitivity::Sensitive,
            &[],
            &[],
        )?;
        let shared = unix_identity(&source)?;
        assert_eq!(plan.source_identity(), shared);

        match plan.publish() {
            ExclusiveMoveOutcome::Unpublished(ExclusiveMoveError::TargetAliasesSource) => {}
            other => return Err(format!("预期同身份别名，实际 {other:?}").into()),
        }
        assert_eq!(fs::read(&source)?, b"shared");
        assert_eq!(fs::read(&destination)?, b"shared");
        assert_eq!(unix_identity(&source)?, shared);
        assert_eq!(unix_identity(&destination)?, shared);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn missing_source_and_missing_destination_parent_are_distinct() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("missing")?;
        let source = workspace.join("exists.md");
        write(&source, b"x")?;

        assert!(matches!(
            plan_move(
                &MoveRequest::new(workspace.join("absent.md"), workspace.join("b.md")),
                workspace.path(),
                CaseSensitivity::Sensitive,
                &[],
                &[],
            ),
            Err(MoveError::SourceMissing)
        ));
        assert!(matches!(
            plan_move(
                &MoveRequest::new(source, workspace.join("absent/b.md")),
                workspace.path(),
                CaseSensitivity::Sensitive,
                &[],
                &[],
            ),
            Err(MoveError::MissingDestinationParent)
        ));
        Ok(())
    }
}
