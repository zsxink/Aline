//! 通过真实子进程验证单实例选主、热转交、遗留端点接管与无法确认保护。
//!
//! 子进程复用当前集成测试二进制：父进程以 `--exact` 重新执行本测试并注入
//! 角色环境变量，子进程不再启动 GUI，也不会触碰真实用户端点。

#![cfg(target_os = "macos")]

use std::env;
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aline::platform::single_instance::{
    AckOutcome, InstanceAck, InstanceAcquisition, InstanceError, InstancePaths, InstanceRequest,
    InstanceService, InstanceTiming, ProtocolError, acquire, next_request_id, send_request,
};
use aline_source::fs::try_lock_exclusive;

const ROLE_ENV: &str = "ALINE_INSTANCE_TEST_ROLE";
const DIR_ENV: &str = "ALINE_INSTANCE_TEST_DIR";
const GO_ENV: &str = "ALINE_INSTANCE_TEST_GO";
const LOG_ENV: &str = "ALINE_INSTANCE_TEST_LOG";
const FILE_ENV: &str = "ALINE_INSTANCE_TEST_FILE";
const DEADLINE_ENV: &str = "ALINE_INSTANCE_TEST_DEADLINE_MS";
const IO_ENV: &str = "ALINE_INSTANCE_TEST_IO_MS";
const ID_ENV: &str = "ALINE_INSTANCE_TEST_ID";
const TEST_NAME: &str = "dual_process_election_handoff_and_takeover";

/// 测试用临时目录；Drop 先恢复权限再删除。
struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(label: &str) -> Result<Self, Box<dyn Error>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = PathBuf::from("/tmp").join(format!(
            "aline-open-{label}-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|error| format!("创建测试目录失败: {error}"))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// 子进程守卫：断言失败时也回收主实例，避免遗留服务进程。
struct RoleChild {
    child: Option<Child>,
}

impl RoleChild {
    fn spawn(
        role: &str,
        directory: &Path,
        go: Option<&Path>,
        log: Option<&Path>,
        file: Option<&Path>,
        deadline_ms: Option<u64>,
        request_id: Option<u64>,
    ) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            child: Some(spawn_role(
                role,
                directory,
                go,
                log,
                file,
                deadline_ms,
                request_id,
            )?),
        })
    }

    fn is_running(&mut self) -> Result<bool, Box<dyn Error>> {
        match &mut self.child {
            Some(child) => Ok(child.try_wait()?.is_none()),
            None => Ok(false),
        }
    }

    fn wait_for_line(&mut self, expected: &str) -> Result<(), Box<dyn Error>> {
        let child = self.child.as_mut().ok_or("子进程已回收")?;
        wait_for_line(child, expected)
    }

    fn wait_with_output(mut self) -> Result<Output, Box<dyn Error>> {
        let child = self.child.take().ok_or("子进程已回收")?;
        Ok(child.wait_with_output()?)
    }

    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for RoleChild {
    fn drop(&mut self) {
        self.kill();
    }
}

#[test]
fn dual_process_election_handoff_and_takeover() -> Result<(), Box<dyn Error>> {
    if let Some(role) = env::var_os(ROLE_ENV) {
        return run_role(&role.to_string_lossy());
    }
    for round in 0..3 {
        cold_start_round(round)?;
    }
    hot_handoff_to_running_instance()?;
    stale_endpoint_takeover_after_kill()?;
    unconfirmed_handoff_is_protected()?;
    Ok(())
}

fn cold_start_round(round: usize) -> Result<(), Box<dyn Error>> {
    let dir = TestDir::new(&format!("cold-{round}"))?;
    let go = dir.join("go");
    let log = dir.join("handled.log");
    let file = dir.join("note.md");
    fs::write(&file, b"# note\n")?;

    let mut first = RoleChild::spawn(
        "launch",
        dir.path(),
        Some(&go),
        Some(&log),
        Some(&file),
        None,
        None,
    )?;
    let mut second = RoleChild::spawn(
        "launch",
        dir.path(),
        Some(&go),
        Some(&log),
        Some(&file),
        None,
        None,
    )?;
    fs::write(&go, b"go")?;

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let first_done = !first.is_running()?;
        let second_done = !second.is_running()?;
        match (first_done, second_done) {
            (true, true) => return Err(format!("轮 {round}: 两个进程都退出，没有主实例").into()),
            (true, false) | (false, true) => break,
            (false, false) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            (false, false) => return Err(format!("轮 {round}: 等待冷启动竞选超时").into()),
        }
    }

    let (mut survivor, forwarder) = if first.is_running()? {
        (first, second)
    } else {
        (second, first)
    };
    assert!(
        survivor.is_running()?,
        "轮 {round}: 必须恰有一个主实例保持运行"
    );

    let output = forwarder.wait_with_output()?;
    assert!(
        output.status.success(),
        "轮 {round}: 转交进程失败: {:?}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout)?;
    assert!(
        stdout.contains("FORWARDED"),
        "轮 {round}: 转交进程未确认回执: {stdout}"
    );

    let handled = fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(
        handled.lines().count(),
        1,
        "轮 {round}: 期望恰好一次打开被处理，实际 {handled:?}"
    );
    assert!(
        handled.contains(&file.to_string_lossy().to_string()),
        "轮 {round}: 处理记录缺少目标路径: {handled:?}"
    );

    survivor.kill();
    Ok(())
}

fn hot_handoff_to_running_instance() -> Result<(), Box<dyn Error>> {
    let dir = TestDir::new("hot")?;
    let log = dir.join("handled.log");
    let file = dir.join("note.md");
    fs::write(&file, b"# note\n")?;

    let mut primary = RoleChild::spawn(
        "launch",
        dir.path(),
        None,
        Some(&log),
        Some(&file),
        None,
        None,
    )?;
    primary.wait_for_line("PRIMARY")?;
    assert!(paths_for(dir.path())?.socket_path().exists());

    let forwarder = RoleChild::spawn(
        "launch",
        dir.path(),
        None,
        Some(&log),
        Some(&file),
        None,
        None,
    )?;
    let output = forwarder.wait_with_output()?;
    assert!(
        output.status.success(),
        "热转交失败: {:?}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout)?;
    assert!(stdout.contains("FORWARDED"), "未确认回执: {stdout}");
    assert_eq!(fs::read_to_string(&log)?.lines().count(), 1);

    primary.kill();
    Ok(())
}

/// 两个转发进程投递同一编号的同一请求时，主实例只执行一次并重放回执；
/// 同一编号改投不同请求会被拒绝。
#[test]
fn duplicate_delivery_across_processes() -> Result<(), Box<dyn Error>> {
    const RETRY_ID: u64 = 4242;
    let dir = TestDir::new("dedupe")?;
    let log = dir.join("handled.log");
    let file = dir.join("note.md");
    fs::write(&file, b"# note\n")?;
    let paths = paths_for(dir.path())?;

    let mut primary = RoleChild::spawn(
        "launch",
        dir.path(),
        None,
        Some(&log),
        Some(&file),
        None,
        None,
    )?;
    primary.wait_for_line("PRIMARY")?;

    // 首次投递与「确认丢失后的重试」由两个独立进程完成，编号相同。
    let first = RoleChild::spawn(
        "launch",
        dir.path(),
        None,
        Some(&log),
        Some(&file),
        None,
        Some(RETRY_ID),
    )?;
    let second = RoleChild::spawn(
        "launch",
        dir.path(),
        None,
        Some(&log),
        Some(&file),
        None,
        Some(RETRY_ID),
    )?;
    for (label, forwarder) in [("首次", first), ("重试", second)] {
        let output = forwarder.wait_with_output()?;
        assert!(
            output.status.success(),
            "{label}投递失败: {:?}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout)?;
        assert!(
            stdout.contains("FORWARDED"),
            "{label}投递未得到回执: {stdout}"
        );
    }
    assert_eq!(
        fs::read_to_string(&log)?.lines().count(),
        1,
        "同号同请求只应执行一次"
    );

    // 同一编号改投不同请求：拒绝且不再执行。
    let mut stream = UnixStream::connect(paths.socket_path())?;
    assert!(matches!(
        send_request(
            &mut stream,
            RETRY_ID,
            &InstanceRequest::Activate,
            Duration::from_secs(5)
        ),
        Err(InstanceError::Protocol(ProtocolError::IdReuse))
    ));
    assert_eq!(fs::read_to_string(&log)?.lines().count(), 1);

    primary.kill();
    Ok(())
}

fn stale_endpoint_takeover_after_kill() -> Result<(), Box<dyn Error>> {
    let dir = TestDir::new("stale-takeover")?;
    let log = dir.join("handled.log");
    let file = dir.join("note.md");
    fs::write(&file, b"# note\n")?;
    let paths = paths_for(dir.path())?;

    let mut primary = RoleChild::spawn(
        "launch",
        dir.path(),
        None,
        Some(&log),
        Some(&file),
        None,
        None,
    )?;
    primary.wait_for_line("PRIMARY")?;
    primary.kill();
    assert!(
        paths.socket_path().exists(),
        "SIGKILL 后应遗留套接字，供下一次接管清理"
    );

    let mut takeover = RoleChild::spawn(
        "launch",
        dir.path(),
        None,
        Some(&log),
        Some(&file),
        None,
        None,
    )?;
    takeover.wait_for_line("PRIMARY")?;

    let mut stream = UnixStream::connect(paths.socket_path())?;
    let ack = send_request(
        &mut stream,
        next_request_id(),
        &InstanceRequest::Open {
            paths: vec![file.clone()],
        },
        Duration::from_secs(5),
    )?;
    assert_eq!(ack.outcome(), AckOutcome::Routed);
    assert_eq!(fs::read_to_string(&log)?.lines().count(), 1);

    takeover.kill();
    Ok(())
}

fn unconfirmed_handoff_is_protected() -> Result<(), Box<dyn Error>> {
    let dir = TestDir::new("unconfirmed")?;
    let file = dir.join("note.md");
    fs::write(&file, b"# note\n")?;
    let paths = paths_for(dir.path())?;

    let mut holder = RoleChild::spawn("hold", dir.path(), None, None, None, None, None)?;
    holder.wait_for_line("HELD")?;

    let forwarder = RoleChild::spawn(
        "launch",
        dir.path(),
        None,
        None,
        Some(&file),
        Some(200),
        None,
    )?;
    let output = forwarder.wait_with_output()?;
    assert!(output.status.success(), "无法确认时子进程应正常反馈后退出");
    let stdout = String::from_utf8(output.stdout)?;
    assert!(
        stdout.contains("UNCONFIRMED"),
        "锁被占用且端点无响应时必须报告无法确认: {stdout}"
    );
    assert!(
        !paths.socket_path().exists(),
        "无法确认的进程不得创建或接管端点"
    );

    holder.kill();

    let mut recovered =
        RoleChild::spawn("launch", dir.path(), None, None, Some(&file), None, None)?;
    recovered.wait_for_line("PRIMARY")?;
    recovered.kill();
    Ok(())
}

fn run_role(role: &str) -> Result<(), Box<dyn Error>> {
    let dir = PathBuf::from(env::var_os(DIR_ENV).ok_or("缺少端点目录")?);
    let paths = InstancePaths::new(dir)?;
    let timing = timing_from_env();

    if role == "hold" {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(paths.lock_path())?;
        try_lock_exclusive(&lock).map_err(|error| format!("{error:?}"))?;
        println!("HELD");
        io::stdout().flush()?;
        std::thread::sleep(Duration::from_secs(30));
        return Ok(());
    }

    if let Some(go) = env::var_os(GO_ENV) {
        wait_for_path(Path::new(&go), Duration::from_secs(10))?;
    }

    let acquisition = match acquire(&paths, timing) {
        Ok(acquisition) => acquisition,
        Err(InstanceError::Unconfirmed) => {
            println!("UNCONFIRMED");
            io::stdout().flush()?;
            return Ok(());
        }
        Err(error) => return Err(format!("获取实例失败: {error:?}").into()),
    };

    match acquisition {
        InstanceAcquisition::Primary(primary) => {
            println!("PRIMARY");
            io::stdout().flush()?;
            let log = env::var_os(LOG_ENV).map(PathBuf::from);
            let stop = AtomicBool::new(false);
            let mut service = InstanceService::default();
            service.serve_until(primary.listener(), &stop, timing, |request| {
                if let InstanceRequest::Open { paths } = request {
                    if let Some(log) = &log
                        && let Ok(mut file) = OpenOptions::new().append(true).create(true).open(log)
                    {
                        for path in paths {
                            let _ = writeln!(file, "{}", path.display());
                        }
                    }
                    InstanceAck::routed(1, 1)
                } else {
                    InstanceAck::focused(1, 1)
                }
            })?;
            Ok(())
        }
        InstanceAcquisition::Contender(mut stream) => {
            let request = match env::var_os(FILE_ENV) {
                Some(file) => InstanceRequest::Open {
                    paths: vec![PathBuf::from(file)],
                },
                None => InstanceRequest::Activate,
            };
            let request_id = env_u64(ID_ENV).unwrap_or_else(next_request_id);
            match send_request(&mut stream, request_id, &request, timing.io_timeout) {
                Ok(ack) => {
                    println!("FORWARDED {:?} {}", ack.outcome(), ack.detail());
                    io::stdout().flush()?;
                    Ok(())
                }
                Err(InstanceError::Unconfirmed) => {
                    println!("UNCONFIRMED");
                    io::stdout().flush()?;
                    Ok(())
                }
                Err(error) => Err(format!("转交失败: {error:?}").into()),
            }
        }
    }
}

fn paths_for(directory: &Path) -> Result<InstancePaths, Box<dyn Error>> {
    Ok(InstancePaths::new(directory.to_path_buf())?)
}

fn spawn_role(
    role: &str,
    directory: &Path,
    go: Option<&Path>,
    log: Option<&Path>,
    file: Option<&Path>,
    deadline_ms: Option<u64>,
    request_id: Option<u64>,
) -> Result<Child, Box<dyn Error>> {
    let mut command = Command::new(env::current_exe()?);
    command
        .arg("--exact")
        .arg(TEST_NAME)
        .arg("--nocapture")
        .env(ROLE_ENV, role)
        .env(DIR_ENV, directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(go) = go {
        command.env(GO_ENV, go);
    }
    if let Some(log) = log {
        command.env(LOG_ENV, log);
    }
    if let Some(file) = file {
        command.env(FILE_ENV, file);
    }
    if let Some(deadline_ms) = deadline_ms {
        command.env(DEADLINE_ENV, deadline_ms.to_string());
    }
    if let Some(request_id) = request_id {
        command.env(ID_ENV, request_id.to_string());
    }
    Ok(command.spawn()?)
}

fn timing_from_env() -> InstanceTiming {
    let mut timing = InstanceTiming::default();
    if let Some(ms) = env_u64(DEADLINE_ENV) {
        timing.connect_deadline = Duration::from_millis(ms);
    }
    if let Some(ms) = env_u64(IO_ENV) {
        timing.io_timeout = Duration::from_millis(ms);
    }
    timing
}

fn env_u64(name: &str) -> Option<u64> {
    env::var(name).ok().and_then(|value| value.parse().ok())
}

fn wait_for_line(child: &mut Child, expected: &str) -> Result<(), Box<dyn Error>> {
    let stdout = child.stdout.take().ok_or("子进程没有 stdout")?;
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(format!("子进程在输出 {expected} 前退出").into());
        }
        if line.contains(expected) {
            return Ok(());
        }
    }
}

fn wait_for_path(path: &Path, deadline: Duration) -> Result<(), Box<dyn Error>> {
    let end = Instant::now() + deadline;
    while !path.exists() {
        if Instant::now() >= end {
            return Err(format!("等待 {} 超时", path.display()).into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}
