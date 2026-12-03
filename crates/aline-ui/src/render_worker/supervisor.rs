//! 单次渲染进程的监督。调度方在后台调用，并负责并发上限与结果采纳。

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use aline_plugin::diagram_theme::DiagramTheme;
use aline_source::Cancellation;

use super::{AssetRenderer, BuiltinDiagramTheme, MAX_INPUT, MAX_OUTPUT, MAX_PIXELS, WORKER_FLAG};

/// 宿主注入的单次渲染约束。
#[derive(Clone, Copy, Debug)]
pub struct RenderLimits {
    /// UTF-8 源字节上限。
    pub source_bytes: u64,
    /// 原始及净化后 SVG 字节上限。
    pub svg_bytes: u64,
    /// 按渲染比例核算的像素上限。
    pub pixels: u64,
    /// 启动、生成、净化及交付共享的墙钟期限。
    pub timeout: Duration,
}

/// 不包含源码或底层诊断的执行结果类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionError {
    /// 限额或输入大小不合规。
    Limits,
    /// 当前请求已取消。
    Cancelled,
    /// 已超过墙钟期限。
    Deadline,
    /// 子进程启动或管道失败。
    Transport,
    /// 渲染器未交付资产。
    Refused,
    /// 子进程输出超过上限。
    OutputLimit,
}

const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// 通过受信任的 Aline 可执行文件运行一次渲染。
///
/// 必须在后台调用。函数返回前关闭所有管道并回收子进程，仅在进程成功且
/// 输出完整受限时交付字节。窗口负责在发布前再次校验请求身份。
pub fn execute(
    executable: &Path,
    renderer: AssetRenderer,
    source: &str,
    limits: RenderLimits,
    cancel: &Cancellation,
) -> Result<Vec<u8>, ExecutionError> {
    execute_with(
        executable,
        renderer_argument(renderer),
        None,
        source,
        limits,
        cancel,
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn execute_formula_color(
    executable: &Path,
    [red, green, blue]: [u8; 3],
    source: &str,
    limits: RenderLimits,
    cancel: &Cancellation,
) -> Result<Vec<u8>, ExecutionError> {
    let renderer = format!("formula-color:{red:02x}{green:02x}{blue:02x}");
    execute_with(executable, &renderer, None, source, limits, cancel)
}

/// 在限额内以静态 JSON 主题渲染 Mermaid。子进程会完整复验主题。
pub fn execute_custom_diagram(
    executable: &Path,
    theme: &[u8],
    source: &str,
    limits: RenderLimits,
    cancel: &Cancellation,
) -> Result<Vec<u8>, ExecutionError> {
    if !(1..=DiagramTheme::MAX_BYTES).contains(&theme.len()) {
        return Err(ExecutionError::Limits);
    }
    execute_with(
        executable,
        "mermaid-custom",
        Some(theme),
        source,
        limits,
        cancel,
    )
}

fn execute_with(
    executable: &Path,
    renderer: &str,
    theme: Option<&[u8]>,
    source: &str,
    limits: RenderLimits,
    cancel: &Cancellation,
) -> Result<Vec<u8>, ExecutionError> {
    let deadline = Instant::now()
        .checked_add(limits.timeout)
        .ok_or(ExecutionError::Limits)?;
    if !(1..=MAX_INPUT).contains(&limits.source_bytes)
        || !(1..=MAX_OUTPUT).contains(&limits.svg_bytes)
        || !(1..=MAX_PIXELS).contains(&limits.pixels)
        || !super::within(source.len(), limits.source_bytes)
    {
        return Err(ExecutionError::Limits);
    }
    check_active(deadline, cancel)?;
    thread::scope(|scope| {
        let mut command = Command::new(executable);
        command
            .arg(WORKER_FLAG)
            .arg(renderer)
            .arg(limits.source_bytes.to_string())
            .arg(limits.svg_bytes.to_string())
            .arg(limits.pixels.to_string());
        if let Some(theme) = theme {
            command.arg(theme.len().to_string());
        }
        let mut child = RenderChild(
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| ExecutionError::Transport)?,
        );
        let mut input = child.0.stdin.take().ok_or(ExecutionError::Transport)?;
        let output = child.0.stdout.take().ok_or(ExecutionError::Transport)?;
        let writer = thread::Builder::new()
            .spawn_scoped(scope, move || {
                if let Some(theme) = theme {
                    input.write_all(theme)?;
                }
                input.write_all(source.as_bytes())
            })
            .map_err(|_| ExecutionError::Transport)?;
        let reader = thread::Builder::new()
            .spawn_scoped(scope, move || {
                let mut bytes = Vec::new();
                output.take(limits.svg_bytes + 1).read_to_end(&mut bytes)?;
                Ok::<_, std::io::Error>(bytes)
            })
            .map_err(|_| ExecutionError::Transport)?;

        let status = await_child(&mut child.0, deadline, cancel)?;
        let bytes = reader
            .join()
            .map_err(|_| ExecutionError::Transport)?
            .map_err(|_| ExecutionError::Transport)?;
        let written = writer.join().map_err(|_| ExecutionError::Transport)?;
        check_active(deadline, cancel)?;
        if !super::within(bytes.len(), limits.svg_bytes) {
            return Err(ExecutionError::OutputLimit);
        }
        if !status.success() || bytes.is_empty() {
            return Err(ExecutionError::Refused);
        }
        written.map_err(|_| ExecutionError::Transport)?;
        Ok(bytes)
    })
}

fn check_active(deadline: Instant, cancel: &Cancellation) -> Result<(), ExecutionError> {
    if cancel.is_cancelled() {
        return Err(ExecutionError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(ExecutionError::Deadline);
    }
    Ok(())
}

fn await_child(
    child: &mut Child,
    deadline: Instant,
    cancel: &Cancellation,
) -> Result<ExitStatus, ExecutionError> {
    loop {
        check_active(deadline, cancel)?;
        if let Some(status) = child.try_wait().map_err(|_| ExecutionError::Transport)? {
            return Ok(status);
        }
        thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

fn renderer_argument(renderer: AssetRenderer) -> &'static str {
    match renderer {
        AssetRenderer::Formula => "formula",
        AssetRenderer::FormulaLightInk => "formula-light-ink",
        AssetRenderer::Mermaid(BuiltinDiagramTheme::Light) => "mermaid-light",
        AssetRenderer::Mermaid(BuiltinDiagramTheme::Dark) => "mermaid-dark",
    }
}

struct RenderChild(Child);

impl Drop for RenderChild {
    fn drop(&mut self) {
        // 先回收以关闭对端管道，随后离开 scope 才等待两个读写线程。
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
