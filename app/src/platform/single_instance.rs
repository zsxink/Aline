//! 单实例端点：锁文件选主、Unix 域套接字转交与确认。
//!
//! 锁是权威：只有独占锁获取成功才算「已确认没有其它实例」，此时才允许清理
//! 遗留套接字并重新绑定。锁被占用但端点无响应、超时或权限不足，一律返回
//! 「无法确认」，不接管、不删除现场。
//!
//! 帧格式为定长头 + 有界正文；路径使用原始字节，不要求 UTF-8。每个请求带
//! 调用方生成的编号，服务端对同一编号重放首次回执，因此确认丢失后的重复
//! 投递不会重复执行。
//!
//! 端点只保证同一用户内可用：0700 目录与 0600 套接字挡住其他用户，但不做
//! 对端凭据校验；同一用户的进程仍可连接、替换端点文件或删除锁。该边界由
//! 设计接受，调用方不得把端点当作跨用户安全边界。
//!
//! 请求编号标识一次逻辑转交：新转交必须调用 [`next_request_id`]，失败重试
//! 复用同一编号；同号不同请求会被拒绝（`IdReuse`）。

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aline_source::fs::{FsError, try_lock_exclusive};

const REQUEST_MAGIC: &[u8; 8] = b"ALINE-I1";
const ACK_MAGIC: &[u8; 8] = b"ALINE-A1";
const ERROR_MAGIC: &[u8; 8] = b"ALINE-E1";
const REQUEST_KIND_OPEN: u8 = 1;
const REQUEST_KIND_ACTIVATE: u8 = 2;
const ACK_OUTCOME_ROUTED: u8 = 1;
const ACK_OUTCOME_FOCUSED: u8 = 2;
const ACK_OUTCOME_REJECTED: u8 = 3;
const ACK_FLAG_WINDOW: u8 = 1;
const ACK_FLAG_TAB: u8 = 2;
const ERROR_CODE_FRAME: u8 = 1;
const ERROR_CODE_TOO_LARGE: u8 = 2;
const ERROR_CODE_PATH: u8 = 3;
const ERROR_CODE_ID_REUSE: u8 = 4;
const ERROR_CODE_VERSION: u8 = 5;
const ERROR_CODE_KIND: u8 = 6;
const REQUEST_HEADER_BYTES: usize = 21;
const ACK_HEADER_BYTES: usize = 30;
const ERROR_HEADER_BYTES: usize = 13;
const MAX_DEDUPE_ENTRIES: usize = 128;

/// 单个请求正文的上限（字节）。
pub const INSTANCE_MAX_BODY_BYTES: usize = 64 * 1024;
/// 单个打开请求可携带的路径数上限。
pub const INSTANCE_MAX_PATHS: usize = 64;
/// 单个路径的原始字节上限。
pub const INSTANCE_MAX_PATH_BYTES: usize = 4096;
/// 回执中说明文本的上限（字节）。
pub const INSTANCE_MAX_DETAIL_BYTES: usize = 8 * 1024;
/// 套接字路径上限；macOS `sun_path` 为 104 字节且含结尾 NUL。
pub const INSTANCE_MAX_SOCKET_PATH_BYTES: usize = 100;

/// 实例端点路径。构造只校验路径形状，不接触磁盘。
#[derive(Clone, Debug)]
pub struct InstancePaths {
    directory: PathBuf,
    lock: PathBuf,
    socket: PathBuf,
}

impl InstancePaths {
    /// 由应用支持目录派生锁文件与套接字路径。
    ///
    /// 目录必须是绝对路径；套接字路径超过平台上限返回
    /// [`InstanceError::InvalidPath`]。
    pub fn new(directory: PathBuf) -> Result<Self, InstanceError> {
        if !directory.is_absolute() {
            return Err(InstanceError::InvalidPath);
        }
        let lock = directory.join("instance.lock");
        let socket = directory.join("instance.sock");
        if socket.as_os_str().as_bytes().len() >= INSTANCE_MAX_SOCKET_PATH_BYTES {
            return Err(InstanceError::InvalidPath);
        }
        Ok(Self {
            directory,
            lock,
            socket,
        })
    }

    /// 端点所在目录。
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// 选主锁文件路径。
    pub fn lock_path(&self) -> &Path {
        &self.lock
    }

    /// 转交套接字路径。
    pub fn socket_path(&self) -> &Path {
        &self.socket
    }
}

/// 转交与确认的时限。
#[derive(Clone, Copy, Debug)]
pub struct InstanceTiming {
    /// 锁被占用时等待既有实例开始监听的总期限。
    pub connect_deadline: Duration,
    /// 单个连接上的总读写期限；慢速滴灌不能延长它。
    pub io_timeout: Duration,
    /// 连接重试间隔与服务轮询间隔。
    pub retry_interval: Duration,
}

impl Default for InstanceTiming {
    fn default() -> Self {
        Self {
            connect_deadline: Duration::from_secs(2),
            io_timeout: Duration::from_secs(5),
            retry_interval: Duration::from_millis(10),
        }
    }
}

/// 转交给既有实例的请求。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InstanceRequest {
    /// 打开一组绝对路径；每个路径由调用方按自己的当前目录解析。
    Open {
        /// 待打开的绝对路径。
        paths: Vec<PathBuf>,
    },
    /// 不打开文件，只定位既有实例。
    Activate,
}

/// 回执结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AckOutcome {
    /// 已新建窗口或标签。
    Routed,
    /// 已定位既有窗口或标签。
    Focused,
    /// 既有实例拒绝请求。
    Rejected,
}

/// 既有实例返回的回执。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstanceAck {
    outcome: AckOutcome,
    window: Option<u64>,
    tab: Option<u64>,
    detail: String,
}

impl InstanceAck {
    /// 已新建文档并返回窗口与标签编号。
    pub fn routed(window: u64, tab: u64) -> Self {
        Self {
            outcome: AckOutcome::Routed,
            window: Some(window),
            tab: Some(tab),
            detail: String::new(),
        }
    }

    /// 已定位既有文档并返回窗口与标签编号。
    pub fn focused(window: u64, tab: u64) -> Self {
        Self {
            outcome: AckOutcome::Focused,
            window: Some(window),
            tab: Some(tab),
            detail: String::new(),
        }
    }

    /// 已激活既有窗口但没有具体标签。
    ///
    /// 协议沿用 `Focused` 结果并以标志位省略标签，用于纯激活请求。
    pub fn activated(window: u64) -> Self {
        Self {
            outcome: AckOutcome::Focused,
            window: Some(window),
            tab: None,
            detail: String::new(),
        }
    }

    /// 拒绝请求并附可诊断说明；说明不直接作为用户文案。
    pub fn rejected(detail: impl Into<String>) -> Self {
        Self {
            outcome: AckOutcome::Rejected,
            window: None,
            tab: None,
            detail: detail.into(),
        }
    }

    /// 回执结果。
    pub fn outcome(&self) -> AckOutcome {
        self.outcome
    }

    /// 新建或定位的窗口编号。
    pub fn window(&self) -> Option<u64> {
        self.window
    }

    /// 新建或定位的标签编号。
    pub fn tab(&self) -> Option<u64> {
        self.tab
    }

    /// 拒绝说明；成功时为空。
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

/// 协议错误类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtocolError {
    /// 帧头不完整或正文提前结束。
    Frame,
    /// 魔数或版本不匹配。
    Version,
    /// 请求种类未知或与正文不符。
    Kind,
    /// 长度字段非法。
    Length,
    /// 正文或说明超过上限。
    TooLarge,
    /// 路径数量超过上限。
    TooManyPaths,
    /// 路径为空、非绝对或超过单条上限。
    PathInvalid,
    /// 同一请求编号被用于不同请求。
    IdReuse,
    /// 回执帧无法解析。
    AckMalformed,
}

/// 实例端点错误。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstanceError {
    /// 端点路径形状非法。
    InvalidPath,
    /// 端点路径被非套接字文件、符号链接或非目录占用。
    EndpointInvalid,
    /// 权限不足；不得据此接管实例。
    Permission,
    /// 其它 I/O 失败。
    Io(io::ErrorKind),
    /// 锁被占用但无法确认既有实例；不得接管。
    Unconfirmed,
    /// 帧或回执协议错误。
    Protocol(ProtocolError),
}

impl fmt::Display for InstanceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for InstanceError {}

/// 获取实例的结果。
pub enum InstanceAcquisition {
    /// 本进程取得独占锁并持有监听端点。
    Primary(PrimaryInstance),
    /// 既有实例持有锁且端点可连接；调用方发送请求后退出。
    Contender(UnixStream),
}

/// 主实例持有的锁与监听端点；丢弃即释放选主资格。
///
/// 字段顺序保证监听端点先于锁释放：新进程只有在本实例完全退出后才可能
/// 取锁并清理端点。
pub struct PrimaryInstance {
    listener: UnixListener,
    _lock: File,
    paths: InstancePaths,
}

impl PrimaryInstance {
    /// 供服务循环接收连接的监听器。
    pub fn listener(&self) -> &UnixListener {
        &self.listener
    }

    /// 本实例的端点路径。
    pub fn paths(&self) -> &InstancePaths {
        &self.paths
    }
}

/// 取得实例资格：成功选主，或连接既有实例等待转交。
///
/// 只有独占锁获取成功才清理遗留套接字并绑定新端点；锁被占用时只尝试
/// 连接，连接失败或超时返回 [`InstanceError::Unconfirmed`]，不接管。
pub fn acquire(
    paths: &InstancePaths,
    timing: InstanceTiming,
) -> Result<InstanceAcquisition, InstanceError> {
    prepare_directory(paths.directory())?;
    let lock = open_lock(paths.lock_path())?;
    match try_lock_exclusive(&lock) {
        Ok(()) => {
            remove_stale_socket(paths.socket_path())?;
            let listener = UnixListener::bind(paths.socket_path()).map_err(map_io)?;
            fs::set_permissions(paths.socket_path(), fs::Permissions::from_mode(0o600))
                .map_err(map_io)?;
            Ok(InstanceAcquisition::Primary(PrimaryInstance {
                _lock: lock,
                listener,
                paths: paths.clone(),
            }))
        }
        Err(FsError::WouldBlock) => Ok(InstanceAcquisition::Contender(connect_until(
            paths.socket_path(),
            timing,
        )?)),
        Err(error) => Err(map_lock_error(error)),
    }
}

/// 在已连接的转交流上发送请求并读取回执。
///
/// 一个连接只处理一个请求；超时后重试必须重新 [`acquire`] 建立连接，并复用
/// 同一请求编号。读取超时、连接中断或无法配置时限返回
/// [`InstanceError::Unconfirmed`]；服务端会重放首次回执（包括 `Rejected`），
/// 不重复执行。回执帧无法解析时返回 `Protocol(AckMalformed)`，此时请求可能
/// 已执行，调用方应按「无法确认」处理。
pub fn send_request(
    stream: &mut UnixStream,
    request_id: u64,
    request: &InstanceRequest,
    timeout: Duration,
) -> Result<InstanceAck, InstanceError> {
    let deadline = Instant::now() + timeout;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|_| InstanceError::Unconfirmed)?;
    write_request(stream, request_id, request)?;
    stream.flush().map_err(map_write)?;
    read_ack(stream, deadline)
}

/// 为一次逻辑转交生成请求编号。
///
/// 每次新的转交都必须使用新编号；同一请求的失败重试必须复用原编号，
/// 服务端据此重放首次回执而不重复执行。优先读取系统随机源，失败时退化为
/// 时间、进程号与进程内序号混合，保证同一进程内不重复。
pub fn next_request_id() -> u64 {
    let mut bytes = [0_u8; 8];
    if let Ok(mut source) = File::open("/dev/urandom")
        && source.read_exact(&mut bytes).is_ok()
    {
        return u64::from_be_bytes(bytes);
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
        });
    nanos ^ (u64::from(std::process::id()) << 32) ^ NEXT.fetch_add(1, Ordering::Relaxed)
}

/// 单线程转交服务；保存已处理请求编号以重放回执。
#[derive(Default)]
pub struct InstanceService {
    seen: HashMap<u64, (InstanceRequest, InstanceAck)>,
    order: VecDeque<u64>,
}

impl InstanceService {
    /// 轮询监听器直到 `stop` 置位；每个连接只处理一个请求。
    ///
    /// 单个连接或 accept 的瞬时错误不会终止服务；只有监听器本身失效才
    /// 返回错误。对端可能在 accept 前已关闭，Darwin 对这类连接设置超时会
    /// 返回 `EINVAL`，因此连接级配置失败只丢弃该连接。
    pub fn serve_until<H>(
        &mut self,
        listener: &UnixListener,
        stop: &AtomicBool,
        timing: InstanceTiming,
        mut handler: H,
    ) -> Result<(), InstanceError>
    where
        H: FnMut(&InstanceRequest) -> InstanceAck,
    {
        listener.set_nonblocking(true).map_err(map_io)?;
        while !stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    if configure_connection(&stream, timing.io_timeout).is_err() {
                        continue;
                    }
                    let deadline = Instant::now() + timing.io_timeout;
                    let _ = self.handle_stream(stream, deadline, &mut handler);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(timing.retry_interval);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted
                    ) => {}
                Err(error) => return Err(map_io(error)),
            }
        }
        Ok(())
    }

    /// 处理单个已接受的连接；协议错误会尽量回写错误帧。
    ///
    /// `deadline` 是本次连接读取整个请求的总期限，慢速滴灌不能延长它。
    pub fn handle_stream<H>(
        &mut self,
        mut stream: UnixStream,
        deadline: Instant,
        handler: &mut H,
    ) -> Result<(), InstanceError>
    where
        H: FnMut(&InstanceRequest) -> InstanceAck,
    {
        let wire = match read_request(&mut stream, deadline) {
            Ok(wire) => wire,
            Err(InstanceError::Protocol(protocol)) => {
                let _ = write_error_ack(&mut stream, protocol);
                return Err(InstanceError::Protocol(protocol));
            }
            Err(error) => return Err(error),
        };
        if let Some((existing, ack)) = self.seen.get(&wire.id) {
            if existing != &wire.request {
                let _ = write_error_ack(&mut stream, ProtocolError::IdReuse);
                return Err(InstanceError::Protocol(ProtocolError::IdReuse));
            }
            return write_ack(&mut stream, ack);
        }
        let ack = handler(&wire.request);
        self.remember(wire.id, wire.request, ack.clone());
        write_ack(&mut stream, &ack)
    }

    fn remember(&mut self, id: u64, request: InstanceRequest, ack: InstanceAck) {
        if self.seen.len() >= MAX_DEDUPE_ENTRIES
            && let Some(oldest) = self.order.pop_front()
        {
            self.seen.remove(&oldest);
        }
        self.order.push_back(id);
        self.seen.insert(id, (request, ack));
    }
}

fn prepare_directory(directory: &Path) -> Result<(), InstanceError> {
    if let Some(parent) = directory.parent() {
        fs::create_dir_all(parent).map_err(map_io)?;
    }
    match fs::DirBuilder::new().mode(0o700).create(directory) {
        Ok(()) => {}
        // 冷启动的另一方可能刚创建此目录。两方均核对真实条目后再竞选。
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(map_io(error)),
    }
    let metadata = fs::symlink_metadata(directory).map_err(map_io)?;
    if !metadata.is_dir() {
        return Err(InstanceError::EndpointInvalid);
    }
    if metadata.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).map_err(map_io)?;
    }
    Ok(())
}

fn open_lock(path: &Path) -> Result<File, InstanceError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file() || metadata.file_type().is_symlink() {
                return Err(InstanceError::EndpointInvalid);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(map_io(error)),
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(map_io)
}

fn remove_stale_socket(path: &Path) -> Result<(), InstanceError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.file_type().is_socket() {
                return Err(InstanceError::EndpointInvalid);
            }
            fs::remove_file(path).map_err(map_io)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(map_io(error)),
    }
}

fn connect_until(socket: &Path, timing: InstanceTiming) -> Result<UnixStream, InstanceError> {
    let deadline = Instant::now() + timing.connect_deadline;
    loop {
        match UnixStream::connect(socket) {
            Ok(stream) => {
                // 对端可能在连接建立后立即关闭；Darwin 对这类连接设置时限
                // 返回 `EINVAL`，此时锁仍被占用，按「无法确认」处理。
                stream
                    .set_read_timeout(Some(timing.io_timeout))
                    .map_err(|_| InstanceError::Unconfirmed)?;
                stream
                    .set_write_timeout(Some(timing.io_timeout))
                    .map_err(|_| InstanceError::Unconfirmed)?;
                return Ok(stream);
            }
            Err(error) => match error.kind() {
                io::ErrorKind::NotFound
                | io::ErrorKind::ConnectionRefused
                | io::ErrorKind::Interrupted => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(InstanceError::Unconfirmed);
                    }
                    std::thread::sleep(timing.retry_interval.min(deadline - now));
                }
                io::ErrorKind::PermissionDenied => return Err(InstanceError::Permission),
                kind => return Err(InstanceError::Io(kind)),
            },
        }
    }
}

/// 为已接受的连接配置阻塞模式与写超时；读超时由 [`read_exact_until`] 按总
/// 期限逐次设置。对端在 accept 前已关闭时 Darwin 返回 `EINVAL`，调用方应
/// 丢弃该连接而不是终止服务。
fn configure_connection(stream: &UnixStream, io_timeout: Duration) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(io_timeout))
}

/// 在 `deadline` 前读满缓冲区；每次读取只获得剩余时间，慢速滴灌无法延长
/// 总期限。EOF、超时或无法设置读时限时返回 `eof`（读超时统一为
/// [`InstanceError::Unconfirmed`]）。
///
/// Darwin 在对端已关闭时拒绝设置读时限（`EINVAL`），即使接收缓冲仍有未读
/// 数据；此时阻塞读会立即返回缓冲数据或 EOF，沿用既有设置继续读即可。
fn read_exact_until(
    stream: &mut UnixStream,
    buffer: &mut [u8],
    deadline: Instant,
    eof: InstanceError,
) -> Result<(), InstanceError> {
    let mut filled = 0;
    while filled < buffer.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(InstanceError::Unconfirmed);
        }
        // 零时长会被拒绝且等于无限等待，至少给 1 毫秒。
        match stream.set_read_timeout(Some(remaining.max(Duration::from_millis(1)))) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {}
            Err(_) => return Err(InstanceError::Unconfirmed),
        }
        match stream.read(&mut buffer[filled..]) {
            Ok(0) => return Err(eof),
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(map_read(error)),
        }
    }
    Ok(())
}

#[derive(Debug)]
struct WireRequest {
    id: u64,
    request: InstanceRequest,
}

fn write_request(
    stream: &mut UnixStream,
    id: u64,
    request: &InstanceRequest,
) -> Result<(), InstanceError> {
    let (kind, body) = encode_request(request)?;
    let length =
        u32::try_from(body.len()).map_err(|_| InstanceError::Protocol(ProtocolError::TooLarge))?;
    let mut frame = Vec::with_capacity(REQUEST_HEADER_BYTES + body.len());
    frame.extend_from_slice(REQUEST_MAGIC);
    frame.push(kind);
    frame.extend_from_slice(&id.to_be_bytes());
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(&body);
    stream.write_all(&frame).map_err(map_write)
}

fn read_request(stream: &mut UnixStream, deadline: Instant) -> Result<WireRequest, InstanceError> {
    let mut header = [0_u8; REQUEST_HEADER_BYTES];
    read_exact_until(
        stream,
        &mut header,
        deadline,
        InstanceError::Protocol(ProtocolError::Frame),
    )?;
    if &header[..8] != REQUEST_MAGIC {
        return Err(InstanceError::Protocol(ProtocolError::Version));
    }
    let kind = header[8];
    let id = u64::from_be_bytes(
        header[9..17]
            .try_into()
            .map_err(|_| InstanceError::Protocol(ProtocolError::Frame))?,
    );
    let length = u32::from_be_bytes(
        header[17..21]
            .try_into()
            .map_err(|_| InstanceError::Protocol(ProtocolError::Frame))?,
    );
    let length =
        usize::try_from(length).map_err(|_| InstanceError::Protocol(ProtocolError::TooLarge))?;
    if length > INSTANCE_MAX_BODY_BYTES {
        return Err(InstanceError::Protocol(ProtocolError::TooLarge));
    }
    let mut body = vec![0_u8; length];
    read_exact_until(
        stream,
        &mut body,
        deadline,
        InstanceError::Protocol(ProtocolError::Frame),
    )?;
    let request = match kind {
        REQUEST_KIND_OPEN => InstanceRequest::Open {
            paths: decode_open_paths(&body).map_err(InstanceError::Protocol)?,
        },
        REQUEST_KIND_ACTIVATE if body.is_empty() => InstanceRequest::Activate,
        _ => return Err(InstanceError::Protocol(ProtocolError::Kind)),
    };
    Ok(WireRequest { id, request })
}

fn encode_request(request: &InstanceRequest) -> Result<(u8, Vec<u8>), InstanceError> {
    match request {
        InstanceRequest::Open { paths } => Ok((REQUEST_KIND_OPEN, encode_open_paths(paths)?)),
        InstanceRequest::Activate => Ok((REQUEST_KIND_ACTIVATE, Vec::new())),
    }
}

fn encode_open_paths(paths: &[PathBuf]) -> Result<Vec<u8>, InstanceError> {
    if paths.is_empty() {
        return Err(InstanceError::Protocol(ProtocolError::PathInvalid));
    }
    if paths.len() > INSTANCE_MAX_PATHS {
        return Err(InstanceError::Protocol(ProtocolError::TooManyPaths));
    }
    let mut body = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let bytes = path.as_os_str().as_bytes();
        if !path.is_absolute() || bytes.is_empty() || bytes.len() > INSTANCE_MAX_PATH_BYTES {
            return Err(InstanceError::Protocol(ProtocolError::PathInvalid));
        }
        if index > 0 {
            body.push(0);
        }
        body.extend_from_slice(bytes);
    }
    if body.len() > INSTANCE_MAX_BODY_BYTES {
        return Err(InstanceError::Protocol(ProtocolError::TooLarge));
    }
    Ok(body)
}

fn decode_open_paths(body: &[u8]) -> Result<Vec<PathBuf>, ProtocolError> {
    if body.is_empty() {
        return Err(ProtocolError::PathInvalid);
    }
    let mut paths = Vec::new();
    for segment in body.split(|byte| *byte == 0) {
        if segment.is_empty() || segment.len() > INSTANCE_MAX_PATH_BYTES {
            return Err(ProtocolError::PathInvalid);
        }
        let path = PathBuf::from(OsString::from_vec(segment.to_vec()));
        if !path.is_absolute() {
            return Err(ProtocolError::PathInvalid);
        }
        paths.push(path);
        if paths.len() > INSTANCE_MAX_PATHS {
            return Err(ProtocolError::TooManyPaths);
        }
    }
    Ok(paths)
}

fn write_ack(stream: &mut UnixStream, ack: &InstanceAck) -> Result<(), InstanceError> {
    let detail = truncate_detail(&ack.detail);
    let mut flags = 0_u8;
    if ack.window.is_some() {
        flags |= ACK_FLAG_WINDOW;
    }
    if ack.tab.is_some() {
        flags |= ACK_FLAG_TAB;
    }
    let outcome = match ack.outcome {
        AckOutcome::Routed => ACK_OUTCOME_ROUTED,
        AckOutcome::Focused => ACK_OUTCOME_FOCUSED,
        AckOutcome::Rejected => ACK_OUTCOME_REJECTED,
    };
    let length = u32::try_from(detail.len())
        .map_err(|_| InstanceError::Protocol(ProtocolError::TooLarge))?;
    let mut frame = Vec::with_capacity(ACK_HEADER_BYTES + detail.len());
    frame.extend_from_slice(ACK_MAGIC);
    frame.push(outcome);
    frame.push(flags);
    frame.extend_from_slice(&ack.window.unwrap_or(0).to_be_bytes());
    frame.extend_from_slice(&ack.tab.unwrap_or(0).to_be_bytes());
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(detail.as_bytes());
    stream.write_all(&frame).map_err(map_write)
}

fn read_ack(stream: &mut UnixStream, deadline: Instant) -> Result<InstanceAck, InstanceError> {
    let mut magic = [0_u8; 8];
    read_exact_until(stream, &mut magic, deadline, InstanceError::Unconfirmed)?;
    if magic == *ACK_MAGIC {
        let mut rest = [0_u8; ACK_HEADER_BYTES - 8];
        read_exact_until(stream, &mut rest, deadline, InstanceError::Unconfirmed)?;
        let outcome = match rest[0] {
            ACK_OUTCOME_ROUTED => AckOutcome::Routed,
            ACK_OUTCOME_FOCUSED => AckOutcome::Focused,
            ACK_OUTCOME_REJECTED => AckOutcome::Rejected,
            _ => return Err(InstanceError::Protocol(ProtocolError::AckMalformed)),
        };
        let flags = rest[1];
        let window = u64::from_be_bytes(
            rest[2..10]
                .try_into()
                .map_err(|_| InstanceError::Protocol(ProtocolError::AckMalformed))?,
        );
        let tab = u64::from_be_bytes(
            rest[10..18]
                .try_into()
                .map_err(|_| InstanceError::Protocol(ProtocolError::AckMalformed))?,
        );
        let length = u32::from_be_bytes(
            rest[18..22]
                .try_into()
                .map_err(|_| InstanceError::Protocol(ProtocolError::AckMalformed))?,
        );
        let length = usize::try_from(length)
            .map_err(|_| InstanceError::Protocol(ProtocolError::TooLarge))?;
        if length > INSTANCE_MAX_DETAIL_BYTES {
            return Err(InstanceError::Protocol(ProtocolError::TooLarge));
        }
        let mut detail = vec![0_u8; length];
        read_exact_until(stream, &mut detail, deadline, InstanceError::Unconfirmed)?;
        let detail = String::from_utf8(detail)
            .map_err(|_| InstanceError::Protocol(ProtocolError::AckMalformed))?;
        return Ok(InstanceAck {
            outcome,
            window: (flags & ACK_FLAG_WINDOW != 0).then_some(window),
            tab: (flags & ACK_FLAG_TAB != 0).then_some(tab),
            detail,
        });
    }
    if magic == *ERROR_MAGIC {
        let mut rest = [0_u8; ERROR_HEADER_BYTES - 8];
        read_exact_until(stream, &mut rest, deadline, InstanceError::Unconfirmed)?;
        let code = rest[0];
        let length = u32::from_be_bytes(
            rest[1..5]
                .try_into()
                .map_err(|_| InstanceError::Protocol(ProtocolError::AckMalformed))?,
        );
        let length = usize::try_from(length)
            .map_err(|_| InstanceError::Protocol(ProtocolError::TooLarge))?;
        if length > INSTANCE_MAX_DETAIL_BYTES {
            return Err(InstanceError::Protocol(ProtocolError::TooLarge));
        }
        let mut detail = vec![0_u8; length];
        read_exact_until(stream, &mut detail, deadline, InstanceError::Unconfirmed)?;
        let _detail = String::from_utf8(detail)
            .map_err(|_| InstanceError::Protocol(ProtocolError::AckMalformed))?;
        return Err(InstanceError::Protocol(error_code(code)));
    }
    Err(InstanceError::Protocol(ProtocolError::AckMalformed))
}

fn write_error_ack(stream: &mut UnixStream, error: ProtocolError) -> Result<(), InstanceError> {
    let code = match error {
        ProtocolError::Frame => ERROR_CODE_FRAME,
        ProtocolError::TooLarge => ERROR_CODE_TOO_LARGE,
        ProtocolError::TooManyPaths | ProtocolError::PathInvalid => ERROR_CODE_PATH,
        ProtocolError::IdReuse => ERROR_CODE_ID_REUSE,
        ProtocolError::Version => ERROR_CODE_VERSION,
        ProtocolError::Kind => ERROR_CODE_KIND,
        ProtocolError::Length | ProtocolError::AckMalformed => ERROR_CODE_FRAME,
    };
    let detail = format!("{error:?}");
    let length = u32::try_from(detail.len())
        .map_err(|_| InstanceError::Protocol(ProtocolError::TooLarge))?;
    let mut frame = Vec::with_capacity(ERROR_HEADER_BYTES + detail.len());
    frame.extend_from_slice(ERROR_MAGIC);
    frame.push(code);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(detail.as_bytes());
    stream.write_all(&frame).map_err(map_write)
}

fn error_code(code: u8) -> ProtocolError {
    match code {
        ERROR_CODE_FRAME => ProtocolError::Frame,
        ERROR_CODE_TOO_LARGE => ProtocolError::TooLarge,
        ERROR_CODE_PATH => ProtocolError::PathInvalid,
        ERROR_CODE_ID_REUSE => ProtocolError::IdReuse,
        ERROR_CODE_VERSION => ProtocolError::Version,
        ERROR_CODE_KIND => ProtocolError::Kind,
        _ => ProtocolError::AckMalformed,
    }
}

fn truncate_detail(detail: &str) -> &str {
    if detail.len() <= INSTANCE_MAX_DETAIL_BYTES {
        return detail;
    }
    let mut end = INSTANCE_MAX_DETAIL_BYTES;
    while end > 0 && !detail.is_char_boundary(end) {
        end -= 1;
    }
    &detail[..end]
}

fn map_io(error: io::Error) -> InstanceError {
    map_kind(error.kind())
}

fn map_read(error: io::Error) -> InstanceError {
    match error.kind() {
        io::ErrorKind::UnexpectedEof => InstanceError::Protocol(ProtocolError::Frame),
        io::ErrorKind::WouldBlock
        | io::ErrorKind::TimedOut
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::BrokenPipe => InstanceError::Unconfirmed,
        kind => map_kind(kind),
    }
}

fn map_write(error: io::Error) -> InstanceError {
    match error.kind() {
        io::ErrorKind::WouldBlock
        | io::ErrorKind::TimedOut
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::BrokenPipe => InstanceError::Unconfirmed,
        kind => map_kind(kind),
    }
}

fn map_kind(kind: io::ErrorKind) -> InstanceError {
    if kind == io::ErrorKind::PermissionDenied {
        InstanceError::Permission
    } else {
        InstanceError::Io(kind)
    }
}

fn map_lock_error(error: FsError) -> InstanceError {
    match error {
        FsError::WouldBlock => InstanceError::Unconfirmed,
        FsError::Io { kind, .. } => map_kind(kind),
        FsError::InvalidPath => InstanceError::InvalidPath,
        FsError::NotFound => InstanceError::Io(io::ErrorKind::NotFound),
        FsError::UnsupportedPlatform => InstanceError::Io(io::ErrorKind::Unsupported),
        FsError::AlreadyExists => InstanceError::Io(io::ErrorKind::AlreadyExists),
        FsError::NotOrdinary | FsError::Symlink => InstanceError::EndpointInvalid,
        FsError::IdentityChanged => InstanceError::Io(io::ErrorKind::Other),
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use aline_source::fs::try_lock_exclusive;

    use super::*;

    /// 测试用临时目录；Drop 先恢复权限再删除，避免权限用例残留。
    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new(label: &str) -> Result<Self, Box<dyn Error>> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            let path = PathBuf::from("/tmp").join(format!(
                "aline-instance-{label}-{}-{nanos}-{}",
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

        fn paths(&self) -> Result<InstancePaths, Box<dyn Error>> {
            Ok(InstancePaths::new(self.path.clone())?)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o700));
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

    fn short_timing(io_timeout: Duration) -> InstanceTiming {
        InstanceTiming {
            connect_deadline: Duration::from_millis(80),
            io_timeout,
            retry_interval: Duration::from_millis(5),
        }
    }

    fn primary(acquisition: InstanceAcquisition) -> Result<PrimaryInstance, Box<dyn Error>> {
        match acquisition {
            InstanceAcquisition::Primary(primary) => Ok(primary),
            InstanceAcquisition::Contender(_) => Err("期望主实例，实际得到转交连接".into()),
        }
    }

    /// 测试守卫：断言失败或提前返回时也停止服务线程，避免整个测试进程挂起。
    struct StopOnDrop<'a>(&'a AtomicBool);

    impl Drop for StopOnDrop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    fn request_frame(kind: u8, id: u64, body: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut frame = Vec::new();
        frame.extend_from_slice(REQUEST_MAGIC);
        frame.push(kind);
        frame.extend_from_slice(&id.to_be_bytes());
        frame.extend_from_slice(&u32::try_from(body.len())?.to_be_bytes());
        frame.extend_from_slice(body);
        Ok(frame)
    }

    fn read_frame_error(frame: Vec<u8>) -> Result<ProtocolError, Box<dyn Error>> {
        let (mut sender, mut receiver) = UnixStream::pair()?;
        sender.write_all(&frame)?;
        drop(sender);
        match read_request(&mut receiver, Instant::now() + Duration::from_secs(1)) {
            Err(InstanceError::Protocol(error)) => Ok(error),
            other => Err(format!("期望协议错误，实际得到 {other:?}").into()),
        }
    }

    #[test]
    fn paths_require_absolute_directory_and_short_socket_path() {
        assert!(matches!(
            InstancePaths::new(PathBuf::from("relative/dir")),
            Err(InstanceError::InvalidPath)
        ));
        let long = std::env::temp_dir().join("x".repeat(120));
        assert!(matches!(
            InstancePaths::new(long),
            Err(InstanceError::InvalidPath)
        ));
    }

    #[test]
    fn protocol_roundtrips_arbitrary_path_bytes() -> Result<(), Box<dyn Error>> {
        let (mut sender, mut receiver) = UnixStream::pair()?;
        let non_utf8 = PathBuf::from(OsString::from_vec(vec![
            b'/', b't', b'm', b'p', b'/', 0xff, 0xfe,
        ]));
        let request = InstanceRequest::Open {
            paths: vec![
                PathBuf::from("/tmp/空格 目录/笔记.md"),
                PathBuf::from("/tmp/with\nnewline.md"),
                non_utf8,
            ],
        };
        write_request(&mut sender, 7, &request)?;
        let wire = read_request(&mut receiver, Instant::now() + Duration::from_secs(1))?;
        assert_eq!(wire.id, 7);
        assert_eq!(wire.request, request);
        Ok(())
    }

    #[test]
    fn protocol_rejects_malformed_frames() -> Result<(), Box<dyn Error>> {
        let mut bad_magic = request_frame(REQUEST_KIND_OPEN, 1, b"/a")?;
        bad_magic[0] = b'X';
        assert_eq!(read_frame_error(bad_magic)?, ProtocolError::Version);

        assert_eq!(
            read_frame_error(request_frame(9, 1, b"/a")?)?,
            ProtocolError::Kind
        );
        assert_eq!(
            read_frame_error(request_frame(REQUEST_KIND_ACTIVATE, 1, b"x")?)?,
            ProtocolError::Kind
        );
        assert_eq!(
            read_frame_error(request_frame(REQUEST_KIND_OPEN, 1, b"")?)?,
            ProtocolError::PathInvalid
        );
        assert_eq!(
            read_frame_error(request_frame(REQUEST_KIND_OPEN, 1, b"relative.md")?)?,
            ProtocolError::PathInvalid
        );
        assert_eq!(
            read_frame_error(request_frame(REQUEST_KIND_OPEN, 1, b"/a\0")?)?,
            ProtocolError::PathInvalid
        );

        let too_many = (0..=INSTANCE_MAX_PATHS)
            .map(|index| format!("/tmp/{index}.md"))
            .collect::<Vec<_>>()
            .join("\0");
        assert_eq!(
            read_frame_error(request_frame(REQUEST_KIND_OPEN, 1, too_many.as_bytes())?)?,
            ProtocolError::TooManyPaths
        );

        let long_path = format!("/{}", "a".repeat(INSTANCE_MAX_PATH_BYTES));
        assert_eq!(
            read_frame_error(request_frame(REQUEST_KIND_OPEN, 1, long_path.as_bytes())?)?,
            ProtocolError::PathInvalid
        );

        let mut oversized = Vec::new();
        oversized.extend_from_slice(REQUEST_MAGIC);
        oversized.push(REQUEST_KIND_OPEN);
        oversized.extend_from_slice(&1_u64.to_be_bytes());
        oversized.extend_from_slice(&u32::try_from(INSTANCE_MAX_BODY_BYTES + 1)?.to_be_bytes());
        assert_eq!(read_frame_error(oversized)?, ProtocolError::TooLarge);

        let (mut sender, mut receiver) = UnixStream::pair()?;
        sender.write_all(&request_frame(REQUEST_KIND_OPEN, 1, b"/a")?[..10])?;
        drop(sender);
        assert!(matches!(
            read_request(&mut receiver, Instant::now() + Duration::from_secs(1)),
            Err(InstanceError::Protocol(ProtocolError::Frame))
        ));
        Ok(())
    }

    #[test]
    fn lock_election_is_exclusive_and_releases_on_drop() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("exclusive")?;
        let paths = dir.paths()?;
        let first = primary(acquire(&paths, timing())?)?;

        let mut contender = match acquire(&paths, timing())? {
            InstanceAcquisition::Contender(stream) => stream,
            InstanceAcquisition::Primary(_) => return Err("第二个获取者不得成为主实例".into()),
        };

        let handled = Mutex::new(Vec::new());
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
            let _stop_guard = StopOnDrop(&stop);
            let service = scope.spawn(|| {
                let mut service = InstanceService::default();
                service.serve_until(first.listener(), &stop, timing(), |request| {
                    if let Ok(mut handled) = handled.lock() {
                        handled.push(request.clone());
                    }
                    InstanceAck::routed(1, 2)
                })
            });
            let ack = send_request(
                &mut contender,
                1,
                &InstanceRequest::Activate,
                timing().io_timeout,
            )?;
            assert_eq!(ack, InstanceAck::routed(1, 2));
            stop.store(true, Ordering::Release);
            service.join().map_err(|_| "服务线程 panic")??;
            Ok(())
        })?;
        assert_eq!(handled.lock().map_err(|_| "锁被污染")?.len(), 1);

        drop(first);
        let _again = primary(acquire(&paths, timing())?)?;
        Ok(())
    }

    #[test]
    fn new_primary_replaces_stale_socket_and_refuses_foreign_files() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("stale")?;
        let paths = dir.paths()?;
        {
            let stale = UnixListener::bind(paths.socket_path())?;
            drop(stale);
        }
        assert!(paths.socket_path().exists());
        let primary = primary(acquire(&paths, timing())?)?;
        let stream = UnixStream::connect(paths.socket_path())?;
        drop(stream);
        drop(primary);

        let foreign = TestDir::new("foreign")?;
        let foreign_paths = foreign.paths()?;
        fs::write(foreign_paths.socket_path(), b"keep")?;
        assert!(matches!(
            acquire(&foreign_paths, timing()),
            Err(InstanceError::EndpointInvalid)
        ));
        assert_eq!(fs::read(foreign_paths.socket_path())?, b"keep");
        Ok(())
    }

    #[test]
    fn locked_instance_without_endpoint_is_not_taken_over() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("unconfirmed")?;
        let paths = dir.paths()?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(paths.lock_path())?;
        try_lock_exclusive(&lock).map_err(|error| format!("{error:?}"))?;

        assert!(matches!(
            acquire(&paths, short_timing(Duration::from_millis(80))),
            Err(InstanceError::Unconfirmed)
        ));
        assert!(
            !paths.socket_path().exists(),
            "无法确认时不得创建或接管端点"
        );

        drop(lock);
        let _primary = primary(acquire(&paths, timing())?)?;
        Ok(())
    }

    #[test]
    fn permission_errors_preserve_the_live_endpoint() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("permission")?;
        let paths = dir.paths()?;
        let primary = primary(acquire(&paths, timing())?)?;

        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o000))?;
        assert!(matches!(
            acquire(&paths, timing()),
            Err(InstanceError::Permission)
        ));
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        assert!(paths.socket_path().exists(), "权限失败不得删除在用端点");

        fs::set_permissions(paths.lock_path(), fs::Permissions::from_mode(0o000))?;
        assert!(matches!(
            acquire(&paths, timing()),
            Err(InstanceError::Permission)
        ));
        fs::set_permissions(paths.lock_path(), fs::Permissions::from_mode(0o600))?;

        let stream = UnixStream::connect(paths.socket_path())?;
        drop(stream);
        drop(primary);
        Ok(())
    }

    #[test]
    fn endpoint_and_directory_are_owner_only() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("modes")?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755))?;
        let paths = dir.paths()?;
        let primary = primary(acquire(&paths, timing())?)?;
        let directory_mode = fs::metadata(dir.path())?.permissions().mode() & 0o777;
        let socket_mode = fs::symlink_metadata(paths.socket_path())?
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(directory_mode, 0o700);
        assert_eq!(socket_mode, 0o600);
        drop(primary);
        Ok(())
    }

    #[test]
    fn symlink_endpoint_is_refused_without_removal() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("symlink")?;
        let paths = dir.paths()?;
        let target = dir.join("target");
        fs::write(&target, b"x")?;
        std::os::unix::fs::symlink(&target, paths.socket_path())?;
        assert!(matches!(
            acquire(&paths, timing()),
            Err(InstanceError::EndpointInvalid)
        ));
        assert!(
            fs::symlink_metadata(paths.socket_path())?
                .file_type()
                .is_symlink()
        );
        Ok(())
    }

    #[test]
    fn duplicate_request_id_replays_without_reinvoking_handler() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("dedupe")?;
        let paths = dir.paths()?;
        let primary = primary(acquire(&paths, timing())?)?;
        let calls = Mutex::new(0_u32);
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
            let _stop_guard = StopOnDrop(&stop);
            let service = scope.spawn(|| {
                let mut service = InstanceService::default();
                service.serve_until(primary.listener(), &stop, timing(), |_| {
                    if let Ok(mut calls) = calls.lock() {
                        *calls += 1;
                    }
                    InstanceAck::rejected("no router")
                })
            });
            let request = InstanceRequest::Open {
                paths: vec![PathBuf::from("/tmp/a.md")],
            };
            for _ in 0..2 {
                let mut stream = UnixStream::connect(paths.socket_path())?;
                let ack = send_request(&mut stream, 5, &request, timing().io_timeout)?;
                assert_eq!(ack, InstanceAck::rejected("no router"));
            }
            stop.store(true, Ordering::Release);
            service.join().map_err(|_| "服务线程 panic")??;
            Ok(())
        })?;
        assert_eq!(*calls.lock().map_err(|_| "锁被污染")?, 1);
        Ok(())
    }

    #[test]
    fn reused_id_with_different_request_is_rejected() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("id-reuse")?;
        let paths = dir.paths()?;
        let primary = primary(acquire(&paths, timing())?)?;
        let calls = Mutex::new(0_u32);
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
            let _stop_guard = StopOnDrop(&stop);
            let service = scope.spawn(|| {
                let mut service = InstanceService::default();
                service.serve_until(primary.listener(), &stop, timing(), |_| {
                    if let Ok(mut calls) = calls.lock() {
                        *calls += 1;
                    }
                    InstanceAck::focused(1, 1)
                })
            });
            let mut stream = UnixStream::connect(paths.socket_path())?;
            let ack = send_request(
                &mut stream,
                9,
                &InstanceRequest::Open {
                    paths: vec![PathBuf::from("/tmp/a.md")],
                },
                timing().io_timeout,
            )?;
            assert_eq!(ack, InstanceAck::focused(1, 1));

            let mut stream = UnixStream::connect(paths.socket_path())?;
            assert!(matches!(
                send_request(
                    &mut stream,
                    9,
                    &InstanceRequest::Activate,
                    timing().io_timeout
                ),
                Err(InstanceError::Protocol(ProtocolError::IdReuse))
            ));
            stop.store(true, Ordering::Release);
            service.join().map_err(|_| "服务线程 panic")??;
            Ok(())
        })?;
        assert_eq!(*calls.lock().map_err(|_| "锁被污染")?, 1);
        Ok(())
    }

    #[test]
    fn silent_client_does_not_block_later_requests() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("silent")?;
        let paths = dir.paths()?;
        let primary = primary(acquire(&paths, timing())?)?;
        let timing = short_timing(Duration::from_millis(120));
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
            let _stop_guard = StopOnDrop(&stop);
            let service = scope.spawn(|| {
                let mut service = InstanceService::default();
                service.serve_until(primary.listener(), &stop, timing, |_| {
                    InstanceAck::routed(2, 2)
                })
            });
            let silent = UnixStream::connect(paths.socket_path())?;
            std::thread::sleep(Duration::from_millis(200));
            drop(silent);

            let mut stream = UnixStream::connect(paths.socket_path())?;
            let ack = send_request(
                &mut stream,
                3,
                &InstanceRequest::Activate,
                Duration::from_secs(2),
            )?;
            assert_eq!(ack, InstanceAck::routed(2, 2));
            stop.store(true, Ordering::Release);
            service.join().map_err(|_| "服务线程 panic")??;
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    fn service_survives_connection_closed_before_accept() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("closed-before-accept")?;
        let paths = dir.paths()?;
        // 先连接并关闭，让对端已关闭的连接进入 backlog；服务随后才 accept。
        let listener = UnixListener::bind(paths.socket_path())?;
        let closed = UnixStream::connect(paths.socket_path())?;
        drop(closed);
        std::thread::sleep(Duration::from_millis(50));

        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
            let _stop_guard = StopOnDrop(&stop);
            let service = scope.spawn(|| {
                let mut service = InstanceService::default();
                service.serve_until(&listener, &stop, timing(), |_| InstanceAck::routed(1, 1))
            });
            let mut stream = UnixStream::connect(paths.socket_path())?;
            let ack = send_request(
                &mut stream,
                31,
                &InstanceRequest::Activate,
                Duration::from_secs(2),
            )?;
            assert_eq!(ack, InstanceAck::routed(1, 1));
            stop.store(true, Ordering::Release);
            service.join().map_err(|_| "服务线程 panic")??;
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    fn slow_drip_client_is_cut_off_at_the_total_deadline() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("drip")?;
        let paths = dir.paths()?;
        let primary = primary(acquire(&paths, timing())?)?;
        let timing = short_timing(Duration::from_millis(150));
        let body = format!("/tmp/{}.md", "x".repeat(80));
        let frame = request_frame(REQUEST_KIND_OPEN, 33, body.as_bytes())?;
        let drip_paths = paths.clone();
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
            let _stop_guard = StopOnDrop(&stop);
            let service = scope.spawn(|| {
                let mut service = InstanceService::default();
                service.serve_until(primary.listener(), &stop, timing, |_| {
                    InstanceAck::routed(6, 6)
                })
            });
            let drip = scope.spawn(move || -> Result<(), String> {
                let mut stream = UnixStream::connect(drip_paths.socket_path())
                    .map_err(|error| error.to_string())?;
                for byte in frame {
                    // 总期限切断后对端关闭，后续写入失败是预期结果。
                    if stream.write_all(&[byte]).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                Ok(())
            });
            std::thread::sleep(Duration::from_millis(100));
            let mut stream = UnixStream::connect(paths.socket_path())?;
            let started = Instant::now();
            let ack = send_request(
                &mut stream,
                34,
                &InstanceRequest::Activate,
                Duration::from_secs(1),
            )?;
            assert_eq!(ack, InstanceAck::routed(6, 6));
            assert!(
                started.elapsed() < Duration::from_millis(800),
                "滴灌连接未被总期限切断，正常请求被阻塞 {:?}",
                started.elapsed()
            );
            drip.join()
                .map_err(|_| "滴灌线程 panic")?
                .map_err(|error| -> Box<dyn Error> { error.into() })?;
            stop.store(true, Ordering::Release);
            service.join().map_err(|_| "服务线程 panic")??;
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    fn closed_peer_before_timeout_setup_is_unconfirmed() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("closed-before-timeout")?;
        let paths = dir.paths()?;
        let listener = UnixListener::bind(paths.socket_path())?;
        let mut stream = UnixStream::connect(paths.socket_path())?;
        let (server, _) = listener.accept()?;
        drop(server);
        std::thread::sleep(Duration::from_millis(50));
        assert!(matches!(
            send_request(
                &mut stream,
                41,
                &InstanceRequest::Activate,
                Duration::from_secs(1)
            ),
            Err(InstanceError::Unconfirmed)
        ));
        Ok(())
    }

    #[test]
    fn request_ids_are_unique_per_transfer() {
        let ids = (0..1024)
            .map(|_| next_request_id())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(ids.len(), 1024);
    }

    #[test]
    fn live_endpoint_is_not_removed_while_lock_is_held() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("live-endpoint")?;
        let paths = dir.paths()?;
        prepare_directory(paths.directory())?;
        let lock = open_lock(paths.lock_path())?;
        try_lock_exclusive(&lock).map_err(|error| format!("{error:?}"))?;
        let listener = UnixListener::bind(paths.socket_path())?;
        match acquire(&paths, timing())? {
            InstanceAcquisition::Contender(_) => {}
            InstanceAcquisition::Primary(_) => return Err("锁被占用时不得选主".into()),
        }
        assert!(
            fs::symlink_metadata(paths.socket_path())?
                .file_type()
                .is_socket()
        );
        drop(listener);
        Ok(())
    }

    #[test]
    fn detail_truncation_stops_on_a_character_boundary() {
        let prefix = "a".repeat(INSTANCE_MAX_DETAIL_BYTES - 1);
        let detail = format!("{prefix}中");
        let truncated = truncate_detail(&detail);
        assert_eq!(truncated.len(), INSTANCE_MAX_DETAIL_BYTES - 1);
        assert!(detail.starts_with(truncated));
    }

    #[test]
    fn connection_closed_without_ack_is_unconfirmed() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("closed-ack")?;
        let paths = dir.paths()?;
        let listener = UnixListener::bind(paths.socket_path())?;
        std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
            let server = scope.spawn(|| -> Result<(), String> {
                let (mut stream, _) = listener.accept().map_err(|error| error.to_string())?;
                read_request(&mut stream, Instant::now() + Duration::from_secs(1))
                    .map_err(|error| format!("{error:?}"))?;
                drop(stream);
                Ok(())
            });
            let mut stream = UnixStream::connect(paths.socket_path())?;
            assert!(matches!(
                send_request(
                    &mut stream,
                    21,
                    &InstanceRequest::Activate,
                    timing().io_timeout
                ),
                Err(InstanceError::Unconfirmed)
            ));
            server
                .join()
                .map_err(|_| "服务线程 panic")?
                .map_err(|error| -> Box<dyn Error> { error.into() })?;
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    fn lost_ack_is_unconfirmed_and_retry_replays_the_same_result() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("lost-ack")?;
        let paths = dir.paths()?;
        let primary = primary(acquire(&paths, timing())?)?;
        let calls = Mutex::new(0_u32);
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
            let _stop_guard = StopOnDrop(&stop);
            let service = scope.spawn(|| {
                let mut service = InstanceService::default();
                service.serve_until(primary.listener(), &stop, timing(), |_| {
                    std::thread::sleep(Duration::from_millis(200));
                    if let Ok(mut calls) = calls.lock() {
                        *calls += 1;
                    }
                    InstanceAck::routed(3, 4)
                })
            });
            let request = InstanceRequest::Activate;
            let mut first = UnixStream::connect(paths.socket_path())?;
            assert!(matches!(
                send_request(&mut first, 11, &request, Duration::from_millis(50)),
                Err(InstanceError::Unconfirmed)
            ));
            drop(first);

            let mut second = UnixStream::connect(paths.socket_path())?;
            let ack = send_request(&mut second, 11, &request, Duration::from_secs(2))?;
            assert_eq!(ack, InstanceAck::routed(3, 4));
            stop.store(true, Ordering::Release);
            service.join().map_err(|_| "服务线程 panic")??;
            Ok(())
        })?;
        assert_eq!(*calls.lock().map_err(|_| "锁被污染")?, 1);
        Ok(())
    }

    #[test]
    fn handler_rejection_is_delivered_with_detail() -> Result<(), Box<dyn Error>> {
        let dir = TestDir::new("reject")?;
        let paths = dir.paths()?;
        let primary = primary(acquire(&paths, timing())?)?;
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| -> Result<(), Box<dyn Error>> {
            let _stop_guard = StopOnDrop(&stop);
            let service = scope.spawn(|| {
                let mut service = InstanceService::default();
                service.serve_until(primary.listener(), &stop, timing(), |_| {
                    InstanceAck::rejected("routing unavailable")
                })
            });
            let mut stream = UnixStream::connect(paths.socket_path())?;
            let ack = send_request(
                &mut stream,
                12,
                &InstanceRequest::Activate,
                timing().io_timeout,
            )?;
            assert_eq!(ack.outcome(), AckOutcome::Rejected);
            assert_eq!(ack.detail(), "routing unavailable");
            stop.store(true, Ordering::Release);
            service.join().map_err(|_| "服务线程 panic")??;
            Ok(())
        })?;
        Ok(())
    }
}
