//! 应用宿主转交请求的窄接口。
//!
//! 平台服务线程只把已解析的绝对路径或「仅激活」请求投递进来，由 GPUI 窗口
//! 在轮询时消费并回执；服务线程不得直接触碰窗口树。回执在派发后返回，用于
//! 第二进程确认「已交给当前实例」，不等待文件读取完成。

use std::path::PathBuf;
use std::sync::mpsc::{self, SyncSender};
use std::time::Duration;

use crate::application::open_route::OpenRequestQueue;

/// 宿主线程提交给当前实例的一件转交请求。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostOpenRequest {
    /// 在当前实例打开一组已解析的绝对路径。
    Open {
        /// 绝对路径，保持调用方顺序。
        paths: Vec<PathBuf>,
    },
    /// 不打开文件，只把当前实例带到前台。
    Activate,
}

/// 转交回执结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostOpenOutcome {
    /// 已在窗口或新窗口中派发。
    Routed,
    /// 已定位既有文档标签。
    Focused,
    /// 仅激活了既有窗口。
    Activated,
    /// 当前实例未接受请求。
    Rejected,
}

/// 转交回执。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostOpenAck {
    outcome: HostOpenOutcome,
    window: Option<u64>,
    tab: Option<u64>,
    detail: String,
}

impl HostOpenAck {
    /// 已派发到窗口标签。
    pub fn routed(window: u64, tab: u64) -> Self {
        Self {
            outcome: HostOpenOutcome::Routed,
            window: Some(window),
            tab: Some(tab),
            detail: String::new(),
        }
    }

    /// 已定位既有窗口标签。
    pub fn focused(window: u64, tab: u64) -> Self {
        Self {
            outcome: HostOpenOutcome::Focused,
            window: Some(window),
            tab: Some(tab),
            detail: String::new(),
        }
    }

    /// 已激活窗口但没有具体标签。
    pub fn activated(window: u64) -> Self {
        Self {
            outcome: HostOpenOutcome::Activated,
            window: Some(window),
            tab: None,
            detail: String::new(),
        }
    }

    /// 拒绝请求并附可诊断说明；说明不直接作为用户文案。
    pub fn rejected(detail: impl Into<String>) -> Self {
        Self {
            outcome: HostOpenOutcome::Rejected,
            window: None,
            tab: None,
            detail: detail.into(),
        }
    }

    /// 回执结果。
    pub const fn outcome(&self) -> HostOpenOutcome {
        self.outcome
    }

    /// 新建或定位的窗口编号。
    pub const fn window(&self) -> Option<u64> {
        self.window
    }

    /// 新建或定位的标签编号。
    pub const fn tab(&self) -> Option<u64> {
        self.tab
    }

    /// 拒绝说明；成功时为空。
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

/// 宿主转交确认失败：窗口未消费或已断开。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostOpenError {
    /// 在期限内没有窗口回执，调用方不得据此接管实例。
    Unconfirmed,
}

/// 应用级转交请求入口；平台服务线程与窗口共享同一队列。
#[derive(Clone, Default)]
pub struct HostOpenRequests {
    queue: OpenRequestQueue,
}

impl HostOpenRequests {
    /// 建立空入口。
    pub fn new() -> Self {
        Self::default()
    }

    /// 由原生宿主装入打开队列；仅 crate 内的窗口轮询使用。
    pub(crate) fn queue(&self) -> OpenRequestQueue {
        self.queue.clone()
    }

    /// 提交一件请求并等待窗口回执；不会触碰任何窗口状态。
    pub fn submit(
        &self,
        request: HostOpenRequest,
        timeout: Duration,
    ) -> Result<HostOpenAck, HostOpenError> {
        let (sender, receiver): (SyncSender<HostOpenAck>, _) = mpsc::sync_channel(1);
        self.queue.push_host(request, sender);
        receiver
            .recv_timeout(timeout)
            .map_err(|_| HostOpenError::Unconfirmed)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::time::Duration;

    use super::{HostOpenAck, HostOpenError, HostOpenOutcome, HostOpenRequest, HostOpenRequests};

    #[test]
    fn submit_open_waits_for_window_ack() -> Result<(), String> {
        let requests = HostOpenRequests::new();
        let queue = requests.queue();
        let consumer = std::thread::spawn(move || -> Result<(), String> {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            let batch = loop {
                if let Some(batch) = queue.pop() {
                    break batch;
                }
                if std::time::Instant::now() >= deadline {
                    return Err("等待宿主批次超时".to_owned());
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            assert_eq!(
                batch.inputs(),
                [OsString::from("/tmp/空格 目录/笔记.md")],
                "宿主路径必须原样交给窗口"
            );
            batch.complete(HostOpenAck::routed(7, 11));
            Ok(())
        });

        let ack = requests
            .submit(
                HostOpenRequest::Open {
                    paths: vec![PathBuf::from("/tmp/空格 目录/笔记.md")],
                },
                Duration::from_secs(2),
            )
            .map_err(|error| format!("提交失败: {error:?}"))?;
        assert_eq!(ack.outcome(), HostOpenOutcome::Routed);
        assert_eq!(ack.window(), Some(7));
        assert_eq!(ack.tab(), Some(11));
        consumer
            .join()
            .map_err(|_| "消费线程异常退出".to_owned())??;
        Ok(())
    }

    #[test]
    fn submit_without_consumer_is_unconfirmed() {
        let requests = HostOpenRequests::new();
        let result = requests.submit(
            HostOpenRequest::Open {
                paths: vec![PathBuf::from("/tmp/note.md")],
            },
            Duration::from_millis(20),
        );
        assert_eq!(result.err(), Some(HostOpenError::Unconfirmed));
    }

    #[test]
    fn activate_request_reaches_the_window_without_paths() -> Result<(), String> {
        let requests = HostOpenRequests::new();
        let queue = requests.queue();
        let consumer = std::thread::spawn(move || -> Result<(), String> {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            let batch = loop {
                if let Some(batch) = queue.pop() {
                    break batch;
                }
                if std::time::Instant::now() >= deadline {
                    return Err("等待宿主批次超时".to_owned());
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            assert!(batch.is_activate(), "激活批次不得携带路径");
            batch.complete(HostOpenAck::activated(4));
            Ok(())
        });

        let ack = requests
            .submit(HostOpenRequest::Activate, Duration::from_secs(2))
            .map_err(|error| format!("提交失败: {error:?}"))?;
        assert_eq!(ack.outcome(), HostOpenOutcome::Activated);
        assert_eq!(ack.window(), Some(4));
        assert_eq!(ack.tab(), None);
        consumer
            .join()
            .map_err(|_| "消费线程异常退出".to_owned())??;
        Ok(())
    }
}
