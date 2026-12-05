//! 外部打开请求的身份路由：命令行、菜单、系统本地文件 URL 与窗口拖放共用。
//!
//! 纯决策层：输入已按调用方目录归一化的绝对路径与各窗口当前已打开文档快照，
//! 输出每个路径的落点。文件身份由 [`resolve_target`] 提供，硬链接与符号链接
//! 自然归并；这里不创建窗口、不读取文档内容。

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use gpui::Global;

use crate::application::open_service::{HostOpenAck, HostOpenRequest};
use crate::document::{TabId, WindowId};

/// 外部打开请求的来源；决定未打开文件落到当前窗口还是新窗口。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OpenRequestSource {
    /// 命令行参数：启动首窗承载。
    CommandLine,
    /// 菜单或文件树选择：当前窗口标签。
    Menu,
    /// 系统本地文件 URL：未打开时新窗口定位父目录。
    SystemUrl,
    /// 窗口拖放：当前窗口标签。
    Drop,
}

/// 一个窗口对外暴露的已打开文档快照。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WindowDocuments {
    window: WindowId,
    documents: Vec<(TabId, PathBuf)>,
    pending: Vec<PathBuf>,
}

impl WindowDocuments {
    /// 构造快照；顺序保持标签顺序。
    pub(crate) fn new(window: WindowId, documents: Vec<(TabId, PathBuf)>) -> Self {
        Self {
            window,
            documents,
            pending: Vec::new(),
        }
    }

    /// 加入本窗尚未完成的读写目标供同批路由检查。
    pub(crate) fn with_pending<'a>(
        mut self,
        paths: impl Iterator<Item = &'a std::path::Path>,
    ) -> Self {
        self.pending.extend(paths.map(std::path::Path::to_path_buf));
        self
    }

    /// 所属窗口。
    pub(crate) const fn window(&self) -> WindowId {
        self.window
    }

    /// 按标签顺序排列的已打开文档路径。
    pub(crate) fn documents(&self) -> &[(TabId, PathBuf)] {
        &self.documents
    }
}

/// 单个路径的路由结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OpenRoute {
    /// 已在某个窗口的标签打开：聚焦该窗口并激活标签。
    Focus { window: WindowId, tab: TabId },
    /// 在发起窗口打开新标签。
    OpenInCurrent,
    /// 新建窗口承载；工作区根取文件父目录。
    OpenInNewWindow,
    /// 同批中已有别名先出现：首个请求已覆盖，跳过。
    DuplicateOfEarlier,
    /// 尚有其它读写在途；该目标未取得第二个打开资格。
    Pending,
}

/// 一批打开请求的载荷。
#[derive(Clone, Debug)]
pub(crate) enum OpenRequestPayload {
    /// 平台原始输入（路径或 URL）；由消费方按调用方目录解析。
    Inputs(Vec<OsString>),
    /// 只激活窗口，不打开任何路径。
    Activate,
}

/// 一批尚未消费的外部打开输入；宿主只入队，窗口轮询消费。
#[derive(Debug)]
pub(crate) struct OpenRequestBatch {
    source: OpenRequestSource,
    payload: OpenRequestPayload,
    reply: Option<SyncSender<HostOpenAck>>,
}

impl OpenRequestBatch {
    /// 请求来源。
    pub(crate) const fn source(&self) -> OpenRequestSource {
        self.source
    }

    /// 请求载荷。
    pub(crate) const fn payload(&self) -> &OpenRequestPayload {
        &self.payload
    }

    /// 平台原始输入（路径或 URL）；激活批次为空。
    pub(crate) fn inputs(&self) -> &[OsString] {
        match &self.payload {
            OpenRequestPayload::Inputs(inputs) => inputs,
            OpenRequestPayload::Activate => &[],
        }
    }

    /// 是否为仅激活请求。
    pub(crate) const fn is_activate(&self) -> bool {
        matches!(self.payload, OpenRequestPayload::Activate)
    }

    /// 向等待中的宿主服务发送回执；无等待者时丢弃。
    pub(crate) fn complete(mut self, ack: HostOpenAck) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(ack);
        }
    }
}

/// 跨窗口共享的打开请求队列；平台回调只入队，不做窗口操作。
#[derive(Clone, Default)]
pub(crate) struct OpenRequestQueue {
    batches: Arc<Mutex<VecDeque<OpenRequestBatch>>>,
}

impl OpenRequestQueue {
    /// 空队列。
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 追加一批输入，保持到达顺序。
    pub(crate) fn push(&self, source: OpenRequestSource, inputs: Vec<OsString>) {
        if inputs.is_empty() {
            return;
        }
        self.enqueue(OpenRequestBatch {
            source,
            payload: OpenRequestPayload::Inputs(inputs),
            reply: None,
        });
    }

    /// 追加一件需要确认的宿主转交请求。
    pub(crate) fn push_host(&self, request: HostOpenRequest, reply: SyncSender<HostOpenAck>) {
        let (source, payload) = match request {
            HostOpenRequest::Open { paths } => (
                OpenRequestSource::CommandLine,
                OpenRequestPayload::Inputs(
                    paths
                        .into_iter()
                        .map(PathBuf::into_os_string)
                        .collect::<Vec<_>>(),
                ),
            ),
            HostOpenRequest::Activate => {
                (OpenRequestSource::CommandLine, OpenRequestPayload::Activate)
            }
        };
        if matches!(&payload, OpenRequestPayload::Inputs(inputs) if inputs.is_empty()) {
            let _ = reply.send(HostOpenAck::rejected("open-empty"));
            return;
        }
        self.enqueue(OpenRequestBatch {
            source,
            payload,
            reply: Some(reply),
        });
    }

    fn enqueue(&self, batch: OpenRequestBatch) {
        if let Ok(mut batches) = self.batches.lock() {
            batches.push_back(batch);
        }
    }

    /// 取出最早一批；队列为空或锁中毒时为 `None`。
    pub(crate) fn pop(&self) -> Option<OpenRequestBatch> {
        self.batches.lock().ok()?.pop_front()
    }
}

impl Global for OpenRequestQueue {}

/// 规划一批路径的落点，输出与输入等长且同序。
///
/// 本函数是基于当前窗口快照的同步检查：从采集 [`WindowDocuments`] 到执行落点
/// 必须在同一主线程回调内完成，不得插入 await 或后台往返。若未来打开或另存为
/// 出现异步间隙，必须改用 `OpenRegistry` 的 reserve/confirm 预留式身份，
/// 否则同一文件的两条路径别名可能同时通过检查而形成双写者。
pub(crate) fn plan_open_routes(
    source: OpenRequestSource,
    current: WindowId,
    windows: &[WindowDocuments],
    paths: &[PathBuf],
) -> Vec<OpenRoute> {
    let resolved = paths
        .iter()
        .map(|path| crate::document::resolve_target(path).ok())
        .collect::<Vec<_>>();
    let mut routes = Vec::with_capacity(paths.len());
    for (index, target) in resolved.iter().enumerate() {
        let duplicate = resolved[..index]
            .iter()
            .any(|earlier| match (earlier, target) {
                (Some(earlier), Some(target)) => earlier.key() == target.key(),
                _ => false,
            });
        if duplicate {
            routes.push(OpenRoute::DuplicateOfEarlier);
            continue;
        }
        let found = target.as_ref().and_then(|target| {
            windows.iter().find_map(|window| {
                window
                    .documents()
                    .iter()
                    .find(|(_, path)| {
                        crate::document::resolve_target(path)
                            .is_ok_and(|document| document.key() == target.key())
                    })
                    .map(|(tab, _)| OpenRoute::Focus {
                        window: window.window(),
                        tab: *tab,
                    })
            })
        });
        let pending = target.as_ref().is_some_and(|target| {
            windows.iter().any(|window| {
                window.pending.iter().any(|path| {
                    crate::document::resolve_target(path)
                        .is_ok_and(|pending| pending.key() == target.key())
                })
            })
        });
        routes.push(found.unwrap_or_else(|| {
            if pending {
                return OpenRoute::Pending;
            }
            match source {
                OpenRequestSource::SystemUrl if current_window_has_documents(current, windows) => {
                    OpenRoute::OpenInNewWindow
                }
                _ => OpenRoute::OpenInCurrent,
            }
        }));
    }
    routes
}

/// 当前窗口是否已有实体文档；启动首窗为空时系统打开直接落回该窗。
fn current_window_has_documents(current: WindowId, windows: &[WindowDocuments]) -> bool {
    windows
        .iter()
        .find(|window| window.window() == current)
        .is_some_and(|window| !window.documents().is_empty())
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;

    use crate::document::{TabId, WindowId};
    use crate::workspace::test_support::TempWorkspace;

    use super::{
        OpenRequestQueue, OpenRequestSource, OpenRoute, WindowDocuments, plan_open_routes,
    };

    fn window(value: u64, documents: &[(u64, std::path::PathBuf)]) -> WindowDocuments {
        WindowDocuments::new(
            WindowId::from_value(value),
            documents
                .iter()
                .map(|(tab, path)| (TabId::from_value(*tab), path.clone()))
                .collect(),
        )
    }

    #[test]
    fn locates_existing_documents_across_windows_by_file_identity() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("route-identity")?;
        let original = workspace.join("note.md");
        fs::write(&original, b"note")?;
        let hard_link = workspace.join("alias.md");
        fs::hard_link(&original, &hard_link)?;
        let other = workspace.join("other.md");
        fs::write(&other, b"other")?;
        let windows = [
            window(1, &[(10, other)]),
            window(2, &[(20, original.clone())]),
        ];

        assert_eq!(
            plan_open_routes(
                OpenRequestSource::Menu,
                WindowId::from_value(1),
                &windows,
                &[hard_link]
            ),
            [OpenRoute::Focus {
                window: WindowId::from_value(2),
                tab: TabId::from_value(20),
            }],
            "硬链接别名必须定位到已打开的原标签"
        );
        Ok(())
    }

    #[test]
    fn menu_and_drop_open_unopened_files_in_the_current_window() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("route-current")?;
        let first = workspace.join("a.md");
        let second = workspace.join("b.md");
        fs::write(&first, b"a")?;
        fs::write(&second, b"b")?;
        for source in [OpenRequestSource::Menu, OpenRequestSource::Drop] {
            assert_eq!(
                plan_open_routes(
                    source,
                    WindowId::from_value(7),
                    &[window(7, &[])],
                    &[first.clone(), second.clone()]
                ),
                [OpenRoute::OpenInCurrent, OpenRoute::OpenInCurrent]
            );
        }
        Ok(())
    }

    #[test]
    fn system_url_opens_unopened_files_in_a_new_window_but_locates_open_ones()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("route-system")?;
        let opened = workspace.join("opened.md");
        let fresh = workspace.join("fresh.md");
        fs::write(&opened, b"opened")?;
        fs::write(&fresh, b"fresh")?;
        let windows = [window(3, &[(30, opened.clone())])];

        assert_eq!(
            plan_open_routes(
                OpenRequestSource::SystemUrl,
                WindowId::from_value(3),
                &windows,
                &[opened, fresh]
            ),
            [
                OpenRoute::Focus {
                    window: WindowId::from_value(3),
                    tab: TabId::from_value(30),
                },
                OpenRoute::OpenInNewWindow,
            ]
        );
        Ok(())
    }

    #[test]
    fn system_url_uses_an_empty_current_window_instead_of_creating_another()
    -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("route-system-empty")?;
        let fresh = workspace.join("fresh.md");
        fs::write(&fresh, b"fresh")?;
        let occupied = workspace.join("occupied.md");
        fs::write(&occupied, b"occupied")?;
        let windows = [window(4, &[]), window(5, &[(50, occupied)])];

        assert_eq!(
            plan_open_routes(
                OpenRequestSource::SystemUrl,
                WindowId::from_value(4),
                &windows,
                &[fresh]
            ),
            [OpenRoute::OpenInCurrent],
            "启动首窗为空时系统打开应直接使用该窗，不额外建窗"
        );
        Ok(())
    }

    #[test]
    fn request_queue_preserves_source_and_arrival_order() -> Result<(), Box<dyn Error>> {
        let queue = OpenRequestQueue::new();
        queue.push(
            OpenRequestSource::SystemUrl,
            vec![std::ffi::OsString::from("file:///a.md")],
        );
        queue.push(
            OpenRequestSource::CommandLine,
            vec![std::ffi::OsString::from("b.md")],
        );

        let first = queue.pop().ok_or("第一批")?;
        assert_eq!(first.source(), OpenRequestSource::SystemUrl);
        assert_eq!(first.inputs(), [std::ffi::OsString::from("file:///a.md")]);
        let second = queue.pop().ok_or("第二批")?;
        assert_eq!(second.source(), OpenRequestSource::CommandLine);
        assert_eq!(second.inputs(), [std::ffi::OsString::from("b.md")]);
        assert!(queue.pop().is_none());
        Ok(())
    }

    #[test]
    fn multiple_paths_keep_order_and_skip_later_aliases() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("route-order")?;
        let first = workspace.join("a.md");
        let second = workspace.join("b.md");
        fs::write(&first, b"a")?;
        fs::write(&second, b"b")?;
        let alias = workspace.join("a-alias.md");
        fs::hard_link(&first, &alias)?;

        assert_eq!(
            plan_open_routes(
                OpenRequestSource::CommandLine,
                WindowId::from_value(1),
                &[],
                &[second.clone(), alias, first.clone()]
            ),
            [
                OpenRoute::OpenInCurrent,
                OpenRoute::OpenInCurrent,
                OpenRoute::DuplicateOfEarlier,
            ]
        );
        Ok(())
    }

    #[test]
    fn same_name_in_different_directories_is_not_merged() -> Result<(), Box<dyn Error>> {
        let workspace = TempWorkspace::create("route-same-name")?;
        let left_dir = workspace.join("left");
        let right_dir = workspace.join("right");
        fs::create_dir(&left_dir)?;
        fs::create_dir(&right_dir)?;
        let left = left_dir.join("note.md");
        let right = right_dir.join("note.md");
        fs::write(&left, b"left")?;
        fs::write(&right, b"right")?;
        let windows = [window(1, &[(5, left)])];

        assert_eq!(
            plan_open_routes(
                OpenRequestSource::Menu,
                WindowId::from_value(1),
                &windows,
                &[right]
            ),
            [OpenRoute::OpenInCurrent],
            "同名不同目录是两个文件，不能按文件名合并"
        );
        Ok(())
    }
}
