//! macOS 单实例宿主的进程级装配：竞选端点、后台转交服务与回执映射。
//!
//! 本模块只做平台服务与 UI 窄接口之间的粘合；窗口树仍由 `aline-ui` 持有，
//! 服务线程通过 [`HostOpenRequests`] 提交请求并等待窗口回执。

use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use aline_ui::{
    HostOpenAck, HostOpenError, HostOpenOutcome, HostOpenRequest, HostOpenRequests, OpenInputError,
    resolve_open_inputs,
};

use crate::platform::single_instance::{
    InstanceAck, InstanceAcquisition, InstanceError, InstancePaths, InstanceRequest,
    InstanceService, InstanceTiming, PrimaryInstance, acquire,
};

/// 主实例窗口层未在时限内确认时，回执中的诊断说明。
pub const HOST_UNCONFIRMED_DETAIL: &str = "host-unconfirmed";

/// 启动期实例竞选结果。
pub enum InstanceLaunch {
    /// 本进程成为主实例，后台服务线程已开始监听。
    Primary(InstanceHost),
    /// 既有实例持锁且端点已连接；调用方发送请求后退出。
    Contender(UnixStream),
}

/// 主实例后台服务句柄；丢弃时停止线程并释放选主锁。
pub struct InstanceHost {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    _primary: Arc<PrimaryInstance>,
}

impl Drop for InstanceHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // 服务循环每个重试间隔检查停止标志；退出后才释放选主锁。
            let _ = thread.join();
        }
    }
}

/// 启动实例竞选；主实例在后台线程内运行转交服务。
pub fn start<H>(
    paths: &InstancePaths,
    timing: InstanceTiming,
    handler: H,
) -> Result<InstanceLaunch, InstanceError>
where
    H: FnMut(&InstanceRequest) -> InstanceAck + Send + 'static,
{
    match acquire(paths, timing)? {
        InstanceAcquisition::Primary(primary) => {
            // 即使监听循环先失败，只要窗口可能写入，宿主就必须持有选主资格。
            let primary = Arc::new(primary);
            let thread_primary = Arc::clone(&primary);
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop);
            let thread = thread::Builder::new()
                .name("aline-instance-host".to_owned())
                .spawn(move || {
                    let mut service = InstanceService::default();
                    if let Err(error) = service.serve_until(
                        thread_primary.listener(),
                        &thread_stop,
                        timing,
                        handler,
                    ) {
                        // 诊断只进入 stderr；用户可见文案由启动失败路径负责。
                        eprintln!("m5-instance-host service stopped: {error:?}");
                    }
                })
                .map_err(|error| InstanceError::Io(error.kind()))?;
            Ok(InstanceLaunch::Primary(InstanceHost {
                stop,
                thread: Some(thread),
                _primary: primary,
            }))
        }
        InstanceAcquisition::Contender(stream) => Ok(InstanceLaunch::Contender(stream)),
    }
}

/// 以应用级窗口转交端口装配主实例服务。
pub fn start_host(
    paths: &InstancePaths,
    timing: InstanceTiming,
    requests: &HostOpenRequests,
) -> Result<InstanceLaunch, InstanceError> {
    let requests = requests.clone();
    start(paths, timing, move |request| {
        dispatch_request(request, timing.io_timeout, |request, timeout| {
            requests.submit(request, timeout)
        })
    })
}

/// 把协议请求转换为 UI 窄接口请求并映射回执。
pub fn dispatch_request<F>(request: &InstanceRequest, timeout: Duration, submit: F) -> InstanceAck
where
    F: FnOnce(HostOpenRequest, Duration) -> Result<HostOpenAck, HostOpenError>,
{
    let request = match request {
        InstanceRequest::Open { paths } => HostOpenRequest::Open {
            paths: paths.clone(),
        },
        InstanceRequest::Activate => HostOpenRequest::Activate,
    };
    match submit(request, timeout) {
        Ok(ack) => match ack.outcome() {
            HostOpenOutcome::Routed => match (ack.window(), ack.tab()) {
                (Some(window), Some(tab)) => InstanceAck::routed(window, tab),
                _ => InstanceAck::rejected("host-ack-malformed"),
            },
            HostOpenOutcome::Focused => match (ack.window(), ack.tab()) {
                (Some(window), Some(tab)) => InstanceAck::focused(window, tab),
                _ => InstanceAck::rejected("host-ack-malformed"),
            },
            HostOpenOutcome::Activated => match ack.window() {
                Some(window) => InstanceAck::activated(window),
                None => InstanceAck::rejected("host-ack-malformed"),
            },
            HostOpenOutcome::Rejected => InstanceAck::rejected(ack.detail()),
        },
        Err(HostOpenError::Unconfirmed) => InstanceAck::rejected(HOST_UNCONFIRMED_DETAIL),
    }
}

/// 按调用方目录把原始输入解析为绝对路径请求；无输入时只激活。
///
/// 单实例协议只承载已接受路径；任一输入被拒绝时整体失败，否则调用方会
/// 报告成功而没有任何窗口知道有输入被静默丢弃。
pub fn request_for_inputs(
    inputs: &[OsString],
    cwd: &Path,
) -> Result<InstanceRequest, OpenInputError> {
    if inputs.is_empty() {
        return Ok(InstanceRequest::Activate);
    }
    let resolved = resolve_open_inputs(inputs, cwd);
    if let Some(rejected) = resolved.rejected().first() {
        return Err(rejected.error());
    }
    Ok(InstanceRequest::Open {
        paths: resolved.accepted().to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use aline_ui::{HostOpenAck, HostOpenError, HostOpenRequest, OpenInputError};

    use super::{
        HOST_UNCONFIRMED_DETAIL, InstanceLaunch, dispatch_request, request_for_inputs, start,
    };
    use crate::platform::single_instance::{
        AckOutcome, InstanceAck, InstancePaths, InstanceRequest, InstanceTiming, next_request_id,
        send_request,
    };

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new(label: &str) -> Result<Self, Box<dyn Error>> {
            let path = PathBuf::from("/tmp").join(format!(
                "aline-host-{label}-{}-{:?}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos()
            ));
            fs::create_dir(&path)?;
            Ok(Self { path })
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn timing() -> InstanceTiming {
        InstanceTiming {
            connect_deadline: Duration::from_millis(500),
            io_timeout: Duration::from_millis(500),
            retry_interval: Duration::from_millis(5),
        }
    }

    #[test]
    fn empty_inputs_request_only_activation() -> Result<(), Box<dyn Error>> {
        assert_eq!(
            request_for_inputs(&[], Path::new("/tmp"))?,
            InstanceRequest::Activate
        );
        Ok(())
    }

    #[test]
    fn relative_inputs_resolve_against_caller_directory() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("resolve")?;
        let first = dir.path().join("笔记.md");
        let second = dir.path().join("b.md");
        fs::write(&first, b"a")?;
        fs::write(&second, b"b")?;
        let inputs = [
            std::ffi::OsString::from("笔记.md"),
            std::ffi::OsString::from("b.md"),
        ];
        assert_eq!(
            request_for_inputs(&inputs, dir.path())?,
            InstanceRequest::Open {
                paths: vec![first, second]
            }
        );
        Ok(())
    }

    #[test]
    fn rejected_input_reports_its_reason() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("reject")?;
        let inputs = [std::ffi::OsString::from("missing.md")];
        assert_eq!(
            request_for_inputs(&inputs, dir.path()),
            Err(OpenInputError::Missing)
        );
        Ok(())
    }

    #[test]
    fn partially_rejected_inputs_reject_the_whole_request() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("partial")?;
        fs::write(dir.path().join("good.md"), b"a")?;
        let inputs = [
            std::ffi::OsString::from("good.md"),
            std::ffi::OsString::from("missing.md"),
        ];
        assert_eq!(
            request_for_inputs(&inputs, dir.path()),
            Err(OpenInputError::Missing),
            "部分输入无效时不得静默打开其余文件并报成功"
        );
        Ok(())
    }

    #[test]
    fn dispatch_maps_routed_ack() {
        let ack = dispatch_request(
            &InstanceRequest::Open {
                paths: vec![PathBuf::from("/tmp/note.md")],
            },
            Duration::from_millis(50),
            |request, timeout| {
                assert_eq!(timeout, Duration::from_millis(50));
                assert!(
                    matches!(&request, HostOpenRequest::Open { paths } if paths.as_slice() == [PathBuf::from("/tmp/note.md")]),
                    "打开请求必须保留路径，不得转换为仅激活"
                );
                Ok(HostOpenAck::routed(7, 11))
            },
        );
        assert_eq!(ack, InstanceAck::routed(7, 11));
    }

    #[test]
    fn dispatch_maps_focused_activated_and_rejected_acks() {
        let focused = dispatch_request(
            &InstanceRequest::Open {
                paths: vec![PathBuf::from("/tmp/note.md")],
            },
            Duration::from_millis(50),
            |_, _| Ok(HostOpenAck::focused(3, 4)),
        );
        assert_eq!(focused, InstanceAck::focused(3, 4));

        let activated = dispatch_request(
            &InstanceRequest::Activate,
            Duration::from_millis(50),
            |request, _| {
                assert_eq!(request, HostOpenRequest::Activate);
                Ok(HostOpenAck::activated(4))
            },
        );
        assert_eq!(activated.outcome(), AckOutcome::Focused);
        assert_eq!(activated.window(), Some(4));
        assert_eq!(activated.tab(), None);

        let rejected = dispatch_request(
            &InstanceRequest::Activate,
            Duration::from_millis(50),
            |_, _| Ok(HostOpenAck::rejected("window-busy")),
        );
        assert_eq!(rejected, InstanceAck::rejected("window-busy"));
    }

    #[test]
    fn dispatch_maps_unconfirmed_to_rejected() {
        let ack = dispatch_request(
            &InstanceRequest::Activate,
            Duration::from_millis(20),
            |_, _| Err(HostOpenError::Unconfirmed),
        );
        assert_eq!(ack.outcome(), AckOutcome::Rejected);
        assert_eq!(ack.detail(), HOST_UNCONFIRMED_DETAIL);
    }

    #[test]
    fn primary_host_serves_requests_and_releases_lock_on_drop() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("primary")?;
        let paths = InstancePaths::new(dir.path().to_path_buf())?;
        let launch = start(&paths, timing(), |request| match request {
            InstanceRequest::Open { .. } => InstanceAck::routed(3, 9),
            InstanceRequest::Activate => InstanceAck::focused(3, 9),
        })?;
        let InstanceLaunch::Primary(host) = launch else {
            return Err("期望主实例".into());
        };

        let mut stream = UnixStream::connect(paths.socket_path())?;
        let ack = send_request(
            &mut stream,
            next_request_id(),
            &InstanceRequest::Open {
                paths: vec![dir.path().join("note.md")],
            },
            Duration::from_secs(2),
        )?;
        assert_eq!(ack, InstanceAck::routed(3, 9));

        drop(host);
        let relaunch = start(&paths, timing(), |_| InstanceAck::rejected("stop"))?;
        assert!(
            matches!(relaunch, InstanceLaunch::Primary(_)),
            "服务线程停止后必须释放选主锁"
        );
        Ok(())
    }

    #[test]
    fn second_start_connects_as_contender() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("contender")?;
        let paths = InstancePaths::new(dir.path().to_path_buf())?;
        let first = start(&paths, timing(), |_| InstanceAck::focused(1, 2))?;
        let InstanceLaunch::Primary(_host) = first else {
            return Err("首次启动应为主实例".into());
        };

        let second = start(&paths, timing(), |_| InstanceAck::rejected("unused"))?;
        let InstanceLaunch::Contender(mut stream) = second else {
            return Err("第二次启动应连接既有实例".into());
        };
        let ack = send_request(
            &mut stream,
            next_request_id(),
            &InstanceRequest::Activate,
            Duration::from_secs(2),
        )?;
        assert_eq!(ack, InstanceAck::focused(1, 2));
        Ok(())
    }
}
