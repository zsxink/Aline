//! M1 验证探针：默认关闭，由四个显式环境变量同时启用。
//!
//! 在真实原生窗口内按固定序列重放只读阅读生命周期，把分段计时、虚拟化规模
//! 与内存可写回字节写成可复跑的原始证据。探针不参与业务判定、不写用户文档、
//! 不新增依赖、不新增公开 API；缺少任一环境变量时生产行为完全不变。
//!
//! 输出是制表符分隔的 `key=value` 行，由 `scripts/collect_m1_readonly.py`
//! 组装成 `run_m1_readonly.py` 需要的 JSONL/JSON；这里不做结果判定。

mod async_find;
mod async_seal;
mod display_barrier;
mod rejection;
mod threshold;
mod visible;

use rejection::{CandidateFailure, PriorDocument};

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
#[cfg(test)]
use std::time::{SystemTime, UNIX_EPOCH};

use aline_app_core::LARGE_SOURCE_REASON_KEY;
use aline_buffer::SrcSelection;
use aline_edit::FindCase;
use display_barrier::{DisplayBarrier, EmptyCalibration};
use gpui::{Context, SharedString, Window};

use crate::EditorMode;
use crate::document::{OpenTimings, StageTimer, StageTiming};

use super::find_panel::{FindDirection, SearchState};
use super::{CloseDocument, NativeDocumentWindow, ReaderSurface};
use async_find::PendingFind;

/// 探针循环让出主线程的最小间隔；真实帧仍由 GPUI 事件循环驱动。
pub(super) const PROBE_TICK: Duration = Duration::from_millis(2);

/// 探针步骤：每步触发一次真实窗口帧，部分步骤对应 V-05 的阶段。
#[derive(Clone, Copy)]
struct Step {
    action: Action,
    stage: Option<&'static str>,
}

#[derive(Clone, Copy)]
enum Action {
    Present,
    Scroll,
    Hit,
    Jump,
    Source,
    Visual,
}

const STEPS: [Step; 6] = [
    Step {
        action: Action::Present,
        stage: Some("first_present"),
    },
    Step {
        action: Action::Scroll,
        stage: Some("scroll"),
    },
    Step {
        action: Action::Hit,
        stage: None,
    },
    Step {
        action: Action::Jump,
        stage: None,
    },
    Step {
        action: Action::Source,
        stage: Some("mode_switch"),
    },
    Step {
        action: Action::Visual,
        stage: None,
    },
];

/// 这里只记录真实已执行的自动动作；像素命中与目录/脚注激活仍须真实 UI 事件。
const BYTE_STEPS: &str = "open,scroll,visual_to_source,source_to_visual,close";

/// 仅向验证目录创建新文件，拒绝覆盖已有文件、符号链接或夹具的硬链接。
fn write_evidence(path: &Path, contents: &[u8]) -> io::Result<()> {
    let root = std::env::current_dir()?.join("logs/validation");
    write_evidence_under(&root, path, contents)
}

fn write_evidence_under(root: &Path, path: &Path, contents: &[u8]) -> io::Result<()> {
    let root = root.canonicalize()?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("缺少证据目录"))?;
    if !parent.canonicalize()?.starts_with(root) {
        return Err(io::Error::other("证据目录不在 logs/validation 内"));
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(contents)
}

/// 单个采样用例；条件/冷热/编号只用于证据分组，不参与业务。
#[derive(Clone)]
struct ProbeCase {
    name: String,
    condition: String,
    temperature: String,
    sample_id: u64,
    path: PathBuf,
    suite: Suite,
    ops: Vec<M6Op>,
    expected_outcome: M6Expect,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Suite {
    Performance,
    Bytes,
    Warmup,
}

/// M6 操作脚本中的单步；文本按 UTF-8 原样传入，不参与转义。
#[derive(Clone, Debug, Eq, PartialEq)]
enum M6Op {
    Open,
    SetThreshold,
    Reopen,
    PositionSource { at: usize },
    Input { at: usize, text: String },
    Replace { at: usize, len: usize, text: String },
    Commit,
    CrossBlock { at: usize },
    Find { query: String },
    Switch(EditorMode),
    Scroll(usize),
    ScrollStart,
    ScrollEnd,
    Stale { at: usize, text: String },
    UndoAll,
}

impl M6Op {
    fn name(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::SetThreshold => "set-threshold",
            Self::Reopen => "reopen",
            Self::PositionSource { .. } => "position-source",
            Self::Input { .. } => "input",
            Self::Replace { .. } => "replace",
            Self::Commit => "commit",
            Self::CrossBlock { .. } => "cross-block",
            Self::Find { .. } => "find",
            Self::Switch(EditorMode::Visual) => "switch-visual",
            Self::Switch(EditorMode::Source) => "switch-source",
            Self::Scroll(_) => "scroll",
            Self::ScrollStart => "scroll-start",
            Self::ScrollEnd => "scroll-end",
            Self::Stale { .. } => "stale-result",
            Self::UndoAll => "undo-all",
        }
    }
}

/// 打开操作期望；行为矩阵只在打开用例上使用。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum M6Expect {
    Visual,
    Source,
    SourceReason,
    OpenOrReject,
    RejectOpen,
    RejectKeep,
    Any,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum M6Phase {
    Start,
    Calibrating,
    WaitingOpen,
    WaitingCommit,
    WaitingFind,
    WaitingSettings,
    Ready,
    WaitingFrame,
    WaitingParse,
    WaitingDisplay,
}

struct M6Active {
    op_index: usize,
    op: M6Op,
    trigger: StageTimer,
    queue_wait: Option<StageTimer>,
    stages: Vec<(&'static str, StageTiming)>,
    frames: Vec<u64>,
    frame_serial: u64,
    frame_done: bool,
    candidates: Vec<u64>,
    visible: Vec<String>,
    barrier: Option<DisplayBarrier>,
    pending_presentation_frame: Option<u64>,
    scroll_remaining: usize,
    awaiting_parse: bool,
    behavior: String,
    failure: bool,
    deadline: Instant,
}

struct M6Run {
    resource_wait: Option<Instant>,
    phase: M6Phase,
    calibration: Option<EmptyCalibration>,
    pending_find: Option<PendingFind>,
    pending_settings: Option<threshold::PendingSettings>,
    index: usize,
    active: Option<M6Active>,
    opened: bool,
    open_done: bool,
    open_applied: bool,
    open_feedback: Option<&'static str>,
    candidate_failure: Option<CandidateFailure>,
    open_behavior: String,
    open_mode: EditorMode,
    prior: Option<PriorDocument>,
    final_captured: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Start,
    WaitingRead,
    WaitingFrame,
    Closing(CloseFrame),
    Done,
}

/// 生命周期单次对照专用；不驱动重绘、不延迟资源任务，不把渲染记录称为上屏。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CloseFrame {
    after: u64,
    deadline: Instant,
    observed: Option<u64>,
}

impl CloseFrame {
    fn observe(&mut self, id: u64, empty: bool, now: Instant) {
        if id > self.after && empty && now < self.deadline && self.observed.is_none() {
            self.observed = Some(id);
        }
    }

    fn poll(self, now: Instant, empty: bool) -> Result<Option<u64>, &'static str> {
        if now >= self.deadline {
            return Err("close-frame-timeout");
        }
        if self.observed.is_some() && !empty {
            return Err("close-session-changed");
        }
        Ok(self.observed)
    }
}

/// 窗口内唯一的探针状态；不设全局状态，随窗口实体一起释放。
pub(super) struct ProbeState {
    cases: Vec<ProbeCase>,
    index: usize,
    phase: Phase,
    step: usize,
    lines: Vec<String>,
    errors: Vec<String>,
    out: PathBuf,
    done: PathBuf,
    memory_dir: PathBuf,
    background: OpenTimings,
    reader_index: StageTiming,
    adopt: StageTiming,
    applied: bool,
    read_done: bool,
    frame_started: Option<StageTimer>,
    frame_done: bool,
    frame_timing: StageTiming,
    frame_rendered: usize,
    revision_before: u64,
    initial_mode: EditorMode,
    open_started: Option<StageTimer>,
    render_started: Option<StageTimer>,
    run_id: String,
    clock_origin: Instant,
    frame_serial: u64,
    frame_scheduled: bool,
    /// 外部 trace 采集器释放后才进入测量序列；未设置时生产行为不变。
    gate: Option<PathBuf>,
    gate_ready: Option<PathBuf>,
    gate_ready_written: bool,
    gate_passed: bool,
    gate_epoch_ns: u128,
    /// M6 操作矩阵状态；仅八字段规格启用，六字段 M1 规格保持原路径。
    m6: Option<M6Run>,
}

#[cfg(test)]
fn epoch_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0)
}

fn parse_spec(text: &str) -> Result<Vec<ProbeCase>, String> {
    let mut cases = Vec::new();
    for (number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('|').collect();
        if fields.len() != 6 && fields.len() != 8 {
            return Err(format!("spec 第 {} 行字段数不为 6 或 8", number + 1));
        }
        let suite = match fields[5] {
            "perf" => Suite::Performance,
            "warmup" => Suite::Warmup,
            "bytes" => Suite::Bytes,
            other => return Err(format!("spec 第 {} 行套件未知: {other}", number + 1)),
        };
        let sample_id = fields[3]
            .parse::<u64>()
            .map_err(|_| format!("spec 第 {} 行编号无效", number + 1))?;
        if fields[0].is_empty() || fields[4].is_empty() {
            return Err(format!("spec 第 {} 行缺少名称或路径", number + 1));
        }
        if !fields[0]
            .bytes()
            .all(|value| value.is_ascii_alphanumeric() || value == b'-' || value == b'_')
        {
            return Err(format!(
                "spec 第 {} 行名称必须是 ASCII 字母数字、短横线或下划线",
                number + 1
            ));
        }
        let (ops, expect) = if fields.len() == 8 {
            let ops = parse_ops(fields[6])
                .map_err(|error| format!("spec 第 {} 行操作无效: {error}", number + 1))?;
            let expect = parse_expect(fields[7])
                .map_err(|error| format!("spec 第 {} 行期望无效: {error}", number + 1))?;
            if ops.first() != Some(&M6Op::Open) {
                return Err(format!("spec 第 {} 行 M6 操作必须以 open 开始", number + 1));
            }
            if ops.iter().skip(1).any(|op| *op == M6Op::Open) {
                return Err(format!("spec 第 {} 行 M6 操作只能打开一次", number + 1));
            }
            if ops
                .iter()
                .any(|op| matches!(op, M6Op::Reopen | M6Op::SetThreshold))
                && !(matches!(fields[1], "m6-equal1" | "m6-plus1")
                    && fields[2] == "cold"
                    && ops == [M6Op::Open, M6Op::SetThreshold, M6Op::Reopen, M6Op::UndoAll])
            {
                return Err("更改阈值只允许固定的独立重开对照".to_owned());
            }
            (ops, expect)
        } else {
            (Vec::new(), M6Expect::Any)
        };
        cases.push(ProbeCase {
            name: fields[0].to_owned(),
            condition: fields[1].to_owned(),
            temperature: fields[2].to_owned(),
            sample_id,
            path: PathBuf::from(fields[4]),
            suite,
            ops,
            expected_outcome: expect,
        });
    }
    if cases.is_empty() {
        return Err("spec 没有用例".to_owned());
    }
    Ok(cases)
}

/// `;` 分隔操作，操作内用 `:` 分隔前两个整数或模式，剩余全部属于文本。
fn parse_ops(text: &str) -> Result<Vec<M6Op>, String> {
    let mut ops = Vec::new();
    for token in text
        .split(';')
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        let (kind, rest) = token
            .split_once(':')
            .map_or((token, ""), |(kind, rest)| (kind, rest));
        let op = match kind {
            "open" if rest.is_empty() => M6Op::Open,
            "set-threshold" if rest.is_empty() => M6Op::SetThreshold,
            "reopen" if rest.is_empty() => M6Op::Reopen,
            "position-source" => M6Op::PositionSource {
                at: parse_usize(Some(rest), "源码定位")?,
            },
            "commit" if rest.is_empty() => M6Op::Commit,
            "cross-block" => M6Op::CrossBlock {
                at: parse_usize(Some(rest), "跨块目标")?,
            },
            "scroll-start" if rest.is_empty() => M6Op::ScrollStart,
            "scroll-end" if rest.is_empty() => M6Op::ScrollEnd,
            "undo-all" if rest.is_empty() => M6Op::UndoAll,
            "input" => {
                let (at, text) = rest.split_once(':').ok_or("input 缺少文本")?;
                M6Op::Input {
                    at: parse_usize(Some(at), "input 偏移")?,
                    text: text.to_owned(),
                }
            }
            "replace" => {
                let (at, rest) = rest.split_once(':').ok_or("replace 缺少长度")?;
                let (len, text) = rest.split_once(':').ok_or("replace 缺少文本")?;
                M6Op::Replace {
                    at: parse_usize(Some(at), "replace 偏移")?,
                    len: parse_usize(Some(len), "replace 长度")?,
                    text: text.to_owned(),
                }
            }
            "find" => M6Op::Find {
                query: rest.to_owned(),
            },
            "switch" => match rest {
                "visual" => M6Op::Switch(EditorMode::Visual),
                "source" => M6Op::Switch(EditorMode::Source),
                _ => return Err(format!("switch 目标未知: {token}")),
            },
            "scroll" => M6Op::Scroll(parse_usize(Some(rest), "scroll 页数")?),
            "stale" => {
                let (at, text) = rest.split_once(':').ok_or("stale 缺少文本")?;
                M6Op::Stale {
                    at: parse_usize(Some(at), "stale 偏移")?,
                    text: text.to_owned(),
                }
            }
            other => return Err(format!("未知操作: {other}")),
        };
        ops.push(op);
    }
    if ops.is_empty() {
        return Err("操作列表为空".to_owned());
    }
    Ok(ops)
}

fn parse_usize(value: Option<&str>, label: &str) -> Result<usize, String> {
    value
        .ok_or_else(|| format!("{label}缺失"))?
        .parse::<usize>()
        .map_err(|_| format!("{label}不是整数"))
}

fn parse_expect(text: &str) -> Result<M6Expect, String> {
    match text.trim() {
        "" | "any" => Ok(M6Expect::Any),
        "visual" => Ok(M6Expect::Visual),
        "source" => Ok(M6Expect::Source),
        "source-reason" => Ok(M6Expect::SourceReason),
        "open-or-reject" => Ok(M6Expect::OpenOrReject),
        "reject-open" => Ok(M6Expect::RejectOpen),
        "reject-keep" => Ok(M6Expect::RejectKeep),
        other => Err(format!("期望未知: {other}")),
    }
}

impl ProbeState {
    pub(super) fn observe_close(&mut self, id: u64, empty: impl FnOnce() -> bool) {
        if let Phase::Closing(wait) = &mut self.phase {
            wait.observe(id, empty(), Instant::now());
        }
    }

    /// 四个环境变量齐全才启用；解析失败也写出可检查的失败证据。
    pub(super) fn from_env() -> Option<Self> {
        let spec = std::env::var_os("ALINE_M1_PROBE_SPEC")?;
        let out = std::env::var_os("ALINE_M1_PROBE_OUT")?;
        let done = std::env::var_os("ALINE_M1_PROBE_DONE")?;
        let memory_dir = std::env::var_os("ALINE_M1_PROBE_MEMORY_DIR")?;
        let text = fs::read_to_string(PathBuf::from(spec)).unwrap_or_default();
        let (cases, errors) = match parse_spec(&text) {
            Ok(cases) => (cases, Vec::new()),
            Err(error) => (Vec::new(), vec![error]),
        };
        eprintln!(
            "m1-probe enabled cases={} errors={}",
            cases.len(),
            errors.len()
        );
        Some(Self {
            cases,
            index: 0,
            phase: Phase::Start,
            step: 0,
            lines: vec![format!(
                "kind=run\trun_id={}\tapp_sha256={}\tspec_sha256={}\tpid={}",
                std::env::var("ALINE_M1_PROBE_RUN_ID").unwrap_or_default(),
                std::env::var("ALINE_M1_PROBE_APP_SHA256").unwrap_or_default(),
                std::env::var("ALINE_M1_PROBE_SPEC_SHA256").unwrap_or_default(),
                std::process::id(),
            )],
            errors,
            out: PathBuf::from(out),
            done: PathBuf::from(done),
            memory_dir: PathBuf::from(memory_dir),
            background: OpenTimings::default(),
            reader_index: StageTiming::default(),
            adopt: StageTiming::default(),
            applied: false,
            read_done: false,
            frame_started: None,
            frame_done: false,
            frame_timing: StageTiming::default(),
            frame_rendered: 0,
            revision_before: 0,
            initial_mode: EditorMode::Visual,
            open_started: None,
            render_started: None,
            run_id: std::env::var("ALINE_M1_PROBE_RUN_ID").unwrap_or_default(),
            clock_origin: Instant::now(),
            frame_serial: 0,
            frame_scheduled: false,
            gate: std::env::var_os("ALINE_M1_PROBE_GATE").map(PathBuf::from),
            gate_ready: std::env::var_os("ALINE_M1_PROBE_GATE_READY").map(PathBuf::from),
            gate_ready_written: false,
            gate_passed: false,
            gate_epoch_ns: 0,
            m6: None,
        })
    }

    /// 帧提交后的 effect 回调；这不是 GPU 完成或屏幕扫描输出时间。
    pub(super) fn on_frame(&mut self, serial: u64, rendered: usize) {
        if serial != self.frame_serial || self.frame_done {
            return;
        }
        let Some(started) = self.frame_started.take() else {
            return;
        };
        self.frame_timing = started.finish();
        self.frame_rendered = rendered;
        self.frame_done = true;
        if let Some(active) = self.m6.as_mut().and_then(|run| run.active.as_mut()) {
            if active.frame_serial != serial {
                return;
            }
            active.frame_done = true;
            if let Some(frame_id) = active.pending_presentation_frame.take() {
                active.frames.push(frame_id);
            } else {
                active.failure = true;
                active.behavior.push_str(" missing-presentation-frame");
            }
        }
    }

    /// 记录后台读取三段、主线程 layout/adopt 的真实耗时与采纳结果。
    pub(super) fn on_read_finished(
        &mut self,
        background: OpenTimings,
        reader_index: StageTiming,
        adopt: StageTiming,
        applied: bool,
    ) {
        self.background = background;
        self.reader_index = reader_index;
        self.adopt = adopt;
        self.applied = applied;
        self.read_done = true;
        if applied {
            self.record_background_stages();
            self.step = 0;
            self.frame_serial = self.frame_serial.saturating_add(1);
            self.frame_scheduled = false;
            self.frame_started = self.open_started.take();
            self.phase = Phase::WaitingFrame;
        }
    }

    /// 第一份待测元素树开始构造；后续重绘不覆盖同一动作的开始时间。
    pub(super) fn begin_render(&mut self, presentation_frame: Option<u64>) -> Option<u64> {
        if let Some(control) = self.m6.as_mut().and_then(|run| run.calibration.as_mut()) {
            control.observe(presentation_frame);
            return None;
        }
        // 第一帧可能被合成器丢弃。只在已武装的同一操作内记录自然重绘，
        // 不替换提交帧号，也不把重绘冒充新的样本或重新开始计时。
        if let Some(active) = self.m6.as_mut().and_then(|run| run.active.as_mut())
            && active.frame_serial != 0
            && active.frame_serial == self.frame_serial
            && let Some(frame) = presentation_frame
        {
            active.candidates.push(frame);
            if let Some(barrier) = active.barrier.as_mut() {
                barrier.on_redraw();
            }
        }
        if self.frame_started.is_none() || self.frame_done || self.frame_scheduled {
            return None;
        }
        self.frame_scheduled = true;
        self.render_started = Some(StageTimer::start());
        if let Some(active) = self.m6.as_mut().and_then(|run| run.active.as_mut()) {
            active.pending_presentation_frame = presentation_frame;
        }
        Some(self.frame_serial)
    }

    /// 全部根子节点 prepaint 完成；成本包含 root render、布局与 prepaint。
    pub(super) fn on_layout(&mut self, serial: u64, rendered: usize) {
        if serial != self.frame_serial {
            return;
        }
        let Some(started) = self.render_started.take() else {
            return;
        };
        if self.step == 0
            && let Some(case) = self.cases.get(self.index).cloned()
        {
            self.stage_line(&case, "first_layout", started.finish(), rendered);
        }
    }

    fn case_label(&self) -> String {
        self.cases
            .get(self.index)
            .map(|case| case.name.clone())
            .unwrap_or_else(|| "unknown".to_owned())
    }

    fn error(&mut self, reason: String) {
        let label = self.case_label();
        self.errors.push(reason.clone());
        self.lines
            .push(format!("kind=error\tcase={label}\treason={reason}"));
    }

    fn stage_line(&mut self, case: &ProbeCase, stage: &str, timing: StageTiming, rendered: usize) {
        if case.suite == Suite::Warmup {
            return;
        }
        let Some((started_monotonic_ns, finished_monotonic_ns)) =
            timing.monotonic_bounds(self.clock_origin)
        else {
            self.error(format!("{}: {stage} 缺少真实单调边界", case.name));
            return;
        };
        self.lines.push(format!(
            "kind=stage\trun_id={}\tcase={}\tcondition={}\ttemperature={}\tsample_id={}\tstage={}\tduration_ns={}\tstarted_epoch_ns={}\tepoch_ns={}\tclock_uncertainty_ns={}\ttiming_origin=measured-boundaries\ttiming_clock=instant-monotonic\tstarted_monotonic_ns={started_monotonic_ns}\tfinished_monotonic_ns={finished_monotonic_ns}\tvirtual_items={rendered}",
            self.run_id, case.name, case.condition, case.temperature, case.sample_id, stage,
            timing.duration_ns, timing.started_epoch_ns, timing.finished_epoch_ns,
            timing.clock_uncertainty_ns,
        ));
    }

    /// 后台真实阶段保留各自起止边界，不能以回到主线程的时刻倒推。
    fn record_background_stages(&mut self) {
        let Some(case) = self.cases.get(self.index).cloned() else {
            return;
        };
        for (stage, timing) in [
            ("read_decode", self.background.read_decode),
            ("snapshot", self.background.snapshot),
            ("parse_mapping", self.background.parse_mapping),
            ("main_thread_adopt", self.adopt),
        ] {
            self.stage_line(&case, stage, timing, 0);
        }
        if let Some(index) = self.background.reader_index {
            self.diagnostic_line(&case, "reader_index_build_ns", index);
            self.diagnostic_line(&case, "reader_surface_prepare_ns", self.reader_index);
        } else {
            self.diagnostic_line(&case, "reader_index_build_ns", self.reader_index);
        }
        self.diagnostic_line(
            &case,
            "background_dispatch_wait_ns",
            self.background.dispatch_wait,
        );
        self.diagnostic_line(
            &case,
            "main_thread_result_wait_ns",
            self.background.result_wait,
        );
    }

    fn diagnostic_line(&mut self, case: &ProbeCase, metric: &str, timing: StageTiming) {
        let monotonic = timing.monotonic_bounds(self.clock_origin).map_or_else(
            || "timing_clock=unavailable".to_owned(),
            |(started, finished)| format!("timing_clock=instant-monotonic\tstarted_monotonic_ns={started}\tfinished_monotonic_ns={finished}"),
        );
        self.lines.push(format!(
            "kind=diagnostic\trun_id={}\tcase={}\tmetric={metric}\tvalue={}\tstarted_epoch_ns={}\tepoch_ns={}\tclock_uncertainty_ns={}\t{monotonic}",
            self.run_id, case.name, timing.duration_ns, timing.started_epoch_ns,
            timing.finished_epoch_ns, timing.clock_uncertainty_ns,
        ));
    }

    fn record_frame_stage(&mut self) {
        let Some(step) = STEPS.get(self.step) else {
            return;
        };
        let Some(stage) = step.stage else {
            return;
        };
        let Some(case) = self.cases.get(self.index).cloned() else {
            return;
        };
        // effect 只证明平台 draw 提交。首次屏幕呈现必须由外部真实能力补齐，
        // 这里故意不产生 first_present 样本，标准汇总因此保持失败关闭。
        if stage == "first_present" {
            self.diagnostic_line(&case, "first_draw_submission_ns", self.frame_timing);
        } else {
            self.stage_line(&case, stage, self.frame_timing, self.frame_rendered);
        }
    }

    fn m6_begin(&mut self) {
        self.m6 = Some(M6Run {
            resource_wait: None,
            phase: M6Phase::Start,
            calibration: None,
            pending_find: None,
            pending_settings: None,
            index: 0,
            active: None,
            opened: false,
            open_done: false,
            open_applied: false,
            open_feedback: None,
            candidate_failure: None,
            open_behavior: String::new(),
            open_mode: EditorMode::Visual,
            prior: None,
            final_captured: false,
        });
    }

    fn m6_arm_frame(&mut self) {
        self.frame_serial = self.frame_serial.saturating_add(1);
        self.frame_scheduled = false;
        self.frame_started = Some(StageTimer::start());
        self.frame_done = false;
        let serial = self.frame_serial;
        if let Some(active) = self.m6.as_mut().and_then(|run| run.active.as_mut()) {
            active.frame_serial = serial;
            active.frame_done = false;
            active.pending_presentation_frame = None;
        }
    }

    fn m6_push_stage(&mut self, name: &'static str, timing: StageTiming) {
        if let Some(active) = self.m6.as_mut().and_then(|run| run.active.as_mut()) {
            active.stages.push((name, timing));
        }
    }

    fn m6_finish_queue_wait(&mut self) {
        if let Some(active) = self.m6.as_mut().and_then(|run| run.active.as_mut())
            && let Some(timer) = active.queue_wait.take()
        {
            active.stages.push(("queue_wait", timer.finish()));
        }
    }

    /// 限定到当前请求的候选错误；不能由本地化提示倒推具体的解析失败。
    pub(super) fn observe_candidate_error(&mut self, error: Option<&crate::OpenError>) {
        if let Some(run) = self.m6.as_mut() {
            run.candidate_failure = CandidateFailure::from_error(error);
        }
    }

    fn m6_on_read_finished(
        &mut self,
        applied: bool,
        mode: EditorMode,
        feedback: Option<&'static str>,
    ) {
        self.m6_finish_queue_wait();
        if let Some(run) = self.m6.as_mut() {
            run.open_done = true;
            run.open_applied = applied;
            run.open_mode = mode;
            run.open_feedback = feedback;
        }
        if applied
            || self
                .cases
                .get(self.index)
                .is_some_and(|case| case.expected_outcome == M6Expect::RejectKeep)
        {
            self.m6_arm_frame();
        }
    }

    fn m6_emit_active(
        &mut self,
        case: &ProbeCase,
        status: &'static str,
        behavior: &str,
        revision: u64,
        window_id: u64,
    ) {
        let Some(active) = self.m6.as_mut().and_then(|run| run.active.take()) else {
            return;
        };
        // 预热及收尾不计入性能样本，但失败仍必须使整次运行不可采信。
        if status != "ok" {
            let behavior = behavior.replace(['\t', '\n'], " ");
            self.error(format!(
                "{}: M6 操作 {} ({}) {status}: {behavior}",
                case.name,
                active.op_index,
                active.op.name(),
            ));
        }
        let trigger = active.trigger.finish();
        let frames = active
            .frames
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let action_end = active
            .barrier
            .as_ref()
            .map_or(trigger.finished_epoch_ns, |barrier| {
                barrier.action_end_epoch_ns
            });
        let turns = active.barrier.as_ref().map_or(0, DisplayBarrier::turns);
        let candidates = active
            .candidates
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut stage_fields = format!(
            "\tcandidate_frames={candidates}\tdisplay_turns={turns}\tdisplay_cutoff_epoch_ns={}",
            trigger.finished_epoch_ns,
        );
        if !active.visible.is_empty() {
            stage_fields.push_str(&format!("\tvisible_frames={}", active.visible.join(",")));
        }
        for (name, timing) in &active.stages {
            stage_fields.push_str(&format!(
                "\tstage_{name}_started_epoch_ns={}\tstage_{name}_finished_epoch_ns={}\tstage_{name}_duration_ns={}",
                timing.started_epoch_ns, timing.finished_epoch_ns, timing.duration_ns
            ));
            if matches!(active.op, M6Op::Commit | M6Op::Find { .. })
                && let Some((start, finish)) = timing.monotonic_bounds(self.clock_origin)
            {
                stage_fields.push_str(&format!(
                    "\tstage_{name}_mono_start_ns={start}\tstage_{name}_mono_finish_ns={finish}"
                ));
            }
        }
        let behavior = behavior.replace(['\t', '\n'], " ");
        if case.suite != Suite::Warmup && active.op != M6Op::UndoAll {
            self.lines.push(format!(
                "kind=op\trun_id={}\tcase={}\tcondition={}\ttemperature={}\tsample_id={}\top_index={}\top={}\tstatus={}\tbehavior={}\twindow_id={}\ttrigger_epoch_ns={}\taction_end_epoch_ns={}\trevision={}\tframes={}{}",
                self.run_id,
                case.name,
                case.condition,
                case.temperature,
                case.sample_id,
                active.op_index,
                active.op.name(),
                status,
                behavior,
                window_id,
                trigger.started_epoch_ns,
                action_end,
                revision,
                frames,
                stage_fields,
            ));
        }
    }

    fn write_output(&mut self) {
        for reason in &self.errors {
            self.lines
                .push(format!("kind=error\tcase=none\treason={reason}"));
        }
        self.lines.push("kind=method\tfirst_layout=root-render-through-children-prepaint\tfirst_present=external-trace-display-chain\tfirst_present_fallback=request-through-platform-draw-submission-effect\tscanout_measured=external-trace\tmain_thread_stall=external-trace-runloop-busy\tcold_cache_managed_by=external-collector".to_owned());
        self.lines.push("kind=done".to_owned());
        let content = self.lines.join("\n") + "\n";
        let written = write_evidence(&self.out, content.as_bytes()).is_ok();
        let status = if written && self.errors.is_empty() && !self.cases.is_empty() {
            "ok"
        } else {
            "failed"
        };
        let _ = write_evidence(&self.done, status.as_bytes());
    }

    fn next_case(&mut self) {
        self.index += 1;
        self.step = 0;
        self.frame_done = false;
        self.frame_started = None;
        if self.index >= self.cases.len() {
            self.phase = Phase::Done;
            self.write_output();
        } else {
            self.phase = Phase::Start;
        }
    }
}

/// 用例结束后是否关闭文档：只有最后一个用例收尾才关闭。
///
/// hot 重放在同一进程内先跑 `warmup-*` 再跑正式用例；若 warmup 结束就关闭
/// 唯一标签页，窗口会话为空，下一用例 `request_open()` 会返回 `ClosedWindow`。
/// 保留窗口后 `request_open()` 会在同一窗口替换文档，正是同进程热态语义。
fn close_after_case(index: usize, case_count: usize) -> bool {
    index + 1 >= case_count
}

impl NativeDocumentWindow {
    /// 验证探针的一次推进；返回 true 表示已写出证据，可以结束循环。
    pub(super) fn probe_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut probe) = self.probe.take() else {
            return true;
        };
        let finished = self.probe_tick_with(&mut probe, window, cx);
        self.probe = Some(probe);
        if finished {
            self.flush_presentation_evidence_blocking();
            cx.quit();
        }
        finished
    }

    fn probe_tick_with(
        &mut self,
        probe: &mut ProbeState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Phase::Closing(wait) = probe.phase {
            let empty = self.state.tab_count() == 0 && self.state.session().is_none();
            match wait.poll(Instant::now(), empty) {
                Ok(None) => return false,
                Ok(Some(id)) => probe.lines.push(format!(
                    "kind=closed-frame\tafter={}\tframe_id={id}\tmode=none\tsession_empty=true",
                    wait.after
                )),
                Err(error) => probe.error(error.into()),
            }
            probe.next_case();
            return true;
        }
        if probe.phase == Phase::Done {
            return true;
        }
        if probe.cases.is_empty() {
            probe.phase = Phase::Done;
            probe.write_output();
            return true;
        }
        if !probe.gate_passed {
            let gate = probe.gate.clone();
            if let Some(gate) = gate.as_ref() {
                if !probe.gate_ready_written {
                    let ready = probe.gate_ready.clone();
                    if let Some(ready) = ready.as_ref()
                        && let Err(error) = write_evidence(
                            ready,
                            format!("pid={}\n", std::process::id()).as_bytes(),
                        )
                    {
                        probe.error(format!("gate ready 写出失败 {error}"));
                    }
                    probe.gate_ready_written = true;
                }
                if !gate.exists() {
                    return false;
                }
            }
            probe.gate_passed = true;
            let passed = StageTimer::start().finish();
            probe.gate_epoch_ns = passed.started_epoch_ns;
            probe.lines.push(format!(
                "kind=gate\trun_id={}\tpid={}\tepoch_ns={}",
                probe.run_id,
                std::process::id(),
                probe.gate_epoch_ns,
            ));
        }
        if probe
            .cases
            .get(probe.index)
            .is_some_and(|case| !case.ops.is_empty())
        {
            return self.m6_probe_tick(probe, window, cx);
        }
        probe.m6 = None;
        match probe.phase {
            Phase::Done | Phase::Closing(_) => true,
            Phase::Start => {
                let Some(case) = probe.cases.get(probe.index).cloned() else {
                    probe.phase = Phase::Done;
                    probe.write_output();
                    return true;
                };
                probe.open_started = Some(StageTimer::start());
                probe.applied = false;
                probe.read_done = false;
                probe.background = OpenTimings::default();
                probe.reader_index = StageTiming::default();
                probe.adopt = StageTiming::default();
                match self.state.request_open() {
                    Ok(request) => {
                        let job = self
                            .state
                            .accept_dialog(&request, Ok(Some(vec![case.path.clone()])));
                        match job {
                            Some(job) => {
                                self.start_read(job, window, cx);
                                probe.phase = Phase::WaitingRead;
                            }
                            None => {
                                probe.error(format!("{}: 打开请求被拒绝", case.name));
                                probe.next_case();
                            }
                        }
                    }
                    Err(error) => {
                        probe.error(format!("{}: 打开请求失败 {error:?}", case.name));
                        probe.next_case();
                    }
                }
                false
            }
            Phase::WaitingRead => {
                if !probe.read_done {
                    return false;
                }
                if !probe.applied {
                    let label = probe.case_label();
                    probe.error(format!("{label}: 文档未采纳"));
                    probe.next_case();
                    return false;
                }
                // 成功完成回调已在首个内容帧之前切换到 WaitingFrame。
                false
            }
            Phase::WaitingFrame => {
                if !probe.frame_done {
                    return false;
                }
                probe.record_frame_stage();
                probe.frame_done = false;
                probe.step += 1;
                if probe.step < STEPS.len() {
                    self.start_step(probe, window, cx);
                    return false;
                }
                self.probe_emit_bytes(probe);
                if close_after_case(probe.index, probe.cases.len()) {
                    self.close_document(&CloseDocument, window, cx);
                }
                probe.next_case();
                false
            }
        }
    }

    /// 触发一步真实交互并等待下一帧；帧耗时含动作、排队与 render 全过程。
    fn start_step(&mut self, probe: &mut ProbeState, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = STEPS.get(probe.step).copied() else {
            return;
        };
        probe.frame_serial = probe.frame_serial.saturating_add(1);
        probe.frame_scheduled = false;
        probe.frame_started = Some(StageTimer::start());
        probe.frame_done = false;
        let height = window.viewport_size().height;
        match step.action {
            Action::Present => {}
            Action::Scroll => {
                if let Some(reader) = &self.reader {
                    reader.page(1.0, height);
                }
            }
            Action::Hit | Action::Jump => {
                if probe
                    .cases
                    .get(probe.index)
                    .is_some_and(|case| case.suite == Suite::Bytes)
                {
                    probe.error(
                        "自动探针未提供真实像素命中与目录/脚注激活事件，不能认定完整阅读步骤通过"
                            .to_owned(),
                    );
                }
            }
            Action::Source => {
                let target = match probe.initial_mode {
                    EditorMode::Visual => EditorMode::Source,
                    EditorMode::Source => EditorMode::Visual,
                };
                self.switch_view(target, cx);
            }
            Action::Visual => self.switch_view(probe.initial_mode, cx),
        }
        cx.notify();
    }

    /// M6 操作矩阵推进：每步使用真实文档核心与真实窗口帧。
    fn m6_probe_tick(
        &mut self,
        probe: &mut ProbeState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if probe.m6.is_none() {
            probe.m6_begin();
        }
        let Some(case) = probe.cases.get(probe.index).cloned() else {
            probe.phase = Phase::Done;
            probe.write_output();
            return true;
        };
        let phase = probe.m6.as_ref().map_or(M6Phase::Start, |run| run.phase);
        match phase {
            M6Phase::Start => {
                // 两臂同口径：新进程只在首次触碰夹具前请求一次空窗口对照。
                // 不改变 M1、未请求校准的 M6、同进程正式热态重放的路径。
                if probe.index == 0
                    && std::env::var("ALINE_M6_PROBE_CALIBRATE").as_deref() == Ok("empty-window")
                    && let Some(run) = probe.m6.as_mut()
                {
                    run.phase = M6Phase::Calibrating;
                    run.calibration = Some(EmptyCalibration::new());
                    cx.notify();
                    return false;
                }
                if let Some(run) = probe.m6.as_mut() {
                    run.phase = M6Phase::Ready;
                    run.index = 0;
                    run.opened = false;
                    run.open_done = false;
                    run.active = None;
                    run.final_captured = false;
                }
                self.m6_execute_next(probe, &case, window, cx);
                false
            }
            M6Phase::Calibrating => {
                let ready = probe
                    .m6
                    .as_mut()
                    .and_then(|run| run.calibration.as_mut())
                    .is_some_and(|control| control.ready(window));
                if !ready {
                    // 未收到真实渲染则绝不开始工作负载，宿主有独立进程时限。
                    return false;
                }
                let receipt = probe
                    .m6
                    .as_mut()
                    .and_then(|run| run.calibration.take())
                    .and_then(|control| {
                        control.receipt(&probe.run_id, window.window_handle().window_id().as_u64())
                    });
                if let Some(line) = receipt
                    && self
                        .state
                        .session()
                        .and_then(|session| session.document())
                        .is_none()
                    && let Some(run) = probe.m6.as_mut()
                {
                    probe.lines.push(line);
                    run.phase = M6Phase::Ready;
                } else {
                    probe.error("空窗口校准前已有文档或缺失校准帧".to_owned());
                    probe.write_output();
                    return true;
                }
                false
            }
            M6Phase::WaitingOpen => {
                let open_done = probe.m6.as_ref().is_some_and(|run| run.open_done);
                if !open_done {
                    self.m6_check_timeout(probe, &case, window, cx);
                    return false;
                }
                self.m6_settle_open(probe, &case);
                if probe.m6.as_ref().is_some_and(|run| {
                    run.open_applied
                        || (case.expected_outcome == M6Expect::RejectKeep
                            && run.active.as_ref().is_some_and(|active| !active.failure))
                }) {
                    if let Some(run) = probe.m6.as_mut() {
                        run.phase = M6Phase::WaitingFrame;
                    }
                    if let Some(active) = probe.m6.as_mut().and_then(|run| run.active.as_mut()) {
                        active.awaiting_parse = true;
                    }
                    false
                } else {
                    self.m6_finish_active(probe, &case, window, cx, None);
                    false
                }
            }
            M6Phase::Ready => {
                self.m6_execute_next(probe, &case, window, cx);
                false
            }
            M6Phase::WaitingSettings => {
                self.m6_poll_settings(probe, &case, window, cx);
                false
            }
            M6Phase::WaitingFind => {
                self.m6_poll_find(probe, &case, window, cx);
                false
            }
            M6Phase::WaitingCommit => {
                self.m6_check_timeout(probe, &case, window, cx);
                false
            }
            M6Phase::WaitingFrame => {
                let frame_done = probe
                    .m6
                    .as_ref()
                    .and_then(|run| run.active.as_ref())
                    .is_some_and(|active| active.frame_done);
                if !frame_done {
                    self.m6_check_timeout(probe, &case, window, cx);
                    return false;
                }
                let scroll_remaining = probe
                    .m6
                    .as_ref()
                    .and_then(|run| run.active.as_ref())
                    .map_or(0, |active| active.scroll_remaining);
                if scroll_remaining > 0 {
                    let height = window.viewport_size().height;
                    if let Some(reader) = &self.reader {
                        reader.page(1.0, height);
                    }
                    if let Some(active) = probe.m6.as_mut().and_then(|run| run.active.as_mut()) {
                        active.scroll_remaining -= 1;
                    }
                    probe.m6_arm_frame();
                    cx.notify();
                    return false;
                }
                let awaiting_parse = probe
                    .m6
                    .as_ref()
                    .and_then(|run| run.active.as_ref())
                    .is_some_and(|active| active.awaiting_parse);
                if awaiting_parse {
                    if let Some(run) = probe.m6.as_mut() {
                        run.phase = M6Phase::WaitingParse;
                    }
                    false
                } else {
                    self.m6_finish_active(probe, &case, window, cx, None);
                    false
                }
            }
            M6Phase::WaitingDisplay => {
                let ready = probe
                    .m6
                    .as_mut()
                    .and_then(|run| run.active.as_mut())
                    .and_then(|active| active.barrier.as_mut())
                    .is_some_and(|barrier| barrier.poll(window));
                if ready {
                    self.m6_finish_active(probe, &case, window, cx, None);
                } else {
                    self.m6_check_timeout(probe, &case, window, cx);
                }
                false
            }
            M6Phase::WaitingParse => {
                // 不以旧版数据尚在释放中的时间点提前结束取证。
                let parse_ready = self.parse_task.is_none()
                    && self
                        .reader_retirement
                        .as_ref()
                        .is_none_or(|task| task.is_ready())
                    && self
                        .state
                        .session()
                        .and_then(|session| session.document())
                        .is_none_or(|document| document.is_parse_current());
                if !parse_ready {
                    self.m6_check_timeout(probe, &case, window, cx);
                    return false;
                }
                self.m6_finish_active(probe, &case, window, cx, None);
                false
            }
        }
    }

    fn m6_check_timeout(
        &mut self,
        probe: &mut ProbeState,
        case: &ProbeCase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let timed_out = probe
            .m6
            .as_ref()
            .and_then(|run| run.active.as_ref())
            .is_some_and(|active| Instant::now() >= active.deadline);
        if !timed_out {
            return;
        }
        if let Some(active) = probe.m6.as_mut().and_then(|run| run.active.as_mut()) {
            active.failure = true;
            active.behavior.push_str(" timeout");
        }
        self.m6_finish_active(probe, case, window, cx, Some("timeout"));
        probe.error(format!("{}: 操作超时", case.name));
        self.m6_abort_case(probe, window, cx);
    }

    fn m6_abort_case(
        &mut self,
        probe: &mut ProbeState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = probe.index + 1 >= probe.cases.len();
        if last {
            self.close_document(&CloseDocument, window, cx);
        }
        probe.m6 = None;
        probe.next_case();
    }

    fn m6_execute_next(
        &mut self,
        probe: &mut ProbeState,
        case: &ProbeCase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = probe.m6.as_ref() else {
            return;
        };
        let op_index = run.index;
        let Some(op) = case.ops.get(op_index).cloned() else {
            self.m6_finish_case(probe, case, window, cx);
            return;
        };
        // 只调整隔离探针发出输入的时机，不阻塞、不延迟生产任务。
        // 真实重叠仍须由后台终结时间和同一子进程的独立观测证明。
        if case.condition == "resource-render"
            && matches!(op, M6Op::Input { .. })
            && !self.asset_preview.render_started()
            && let Some(run) = probe.m6.as_mut()
        {
            if run.resource_wait.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(3)
            {
                probe.error("resource-render: 未观察到后台渲染".into());
                self.m6_abort_case(probe, window, cx);
            }
            return;
        }
        let mut active = M6Active {
            op_index,
            op: op.clone(),
            trigger: StageTimer::start(),
            queue_wait: None,
            stages: Vec::new(),
            frames: Vec::new(),
            frame_serial: 0,
            frame_done: false,
            candidates: Vec::new(),
            visible: Vec::new(),
            barrier: None,
            pending_presentation_frame: None,
            scroll_remaining: 0,
            awaiting_parse: false,
            behavior: String::new(),
            failure: false,
            deadline: Instant::now() + Duration::from_secs(if op == M6Op::Open { 90 } else { 20 }),
        };
        if matches!(op, M6Op::Open | M6Op::Reopen) {
            if op == M6Op::Reopen {
                self.close_document(&CloseDocument, window, cx);
                if self.state.has_active_document() || self.state.active_tab().is_some() {
                    probe.error("threshold-close-not-applied".into());
                    self.m6_abort_case(probe, window, cx);
                    return;
                }
                // 关闭末个标签会移除会话。走生产“打开”入口的建标签步骤，不能复用已关闭的会话。
                if !self.can_change_tab(cx) || !self.state.prepare_open_target() {
                    probe.error("threshold-new-target-unavailable".into());
                    self.m6_abort_case(probe, window, cx);
                    return;
                }
            }
            let prior = self
                .state
                .session()
                .and_then(|session| session.document())
                .map(PriorDocument::capture);
            if let Some(run) = probe.m6.as_mut() {
                run.prior = prior;
                active.queue_wait = Some(StageTimer::start());
                run.active = Some(active);
                run.phase = M6Phase::WaitingOpen;
                run.open_done = false;
            }
            match self.state.request_open() {
                Ok(request) => match self
                    .state
                    .accept_dialog(&request, Ok(Some(vec![case.path.clone()])))
                {
                    Some(job) => self.start_read(job, window, cx),
                    None => {
                        probe.m6_finish_queue_wait();
                        if let Some(run) = probe.m6.as_mut() {
                            run.open_done = true;
                            run.open_applied = false;
                            run.open_feedback = self.state.feedback;
                        }
                    }
                },
                Err(error) => {
                    probe.m6_finish_queue_wait();
                    if let Some(run) = probe.m6.as_mut() {
                        run.open_done = true;
                        run.open_applied = false;
                        run.open_feedback = self.state.feedback;
                        run.open_behavior = format!("request-error={error:?}");
                    }
                }
            }
            return;
        }
        if !probe.m6.as_ref().is_some_and(|run| run.opened) {
            active.failure = true;
            active.behavior = "prior-open-not-applied".to_owned();
            if let Some(run) = probe.m6.as_mut() {
                run.active = Some(active);
            }
            self.m6_finish_active(probe, case, window, cx, Some("behavior-failure"));
            return;
        }
        let result = match &op {
            M6Op::Open | M6Op::Reopen => Err("unexpected-open-operation".to_owned()),
            M6Op::SetThreshold => match self.m6_start_settings(window, cx) {
                Ok(settings) => {
                    if let Some(run) = probe.m6.as_mut() {
                        run.pending_settings = Some(settings);
                        run.active = Some(active);
                        run.phase = M6Phase::WaitingSettings;
                    }
                    return;
                }
                Err(reason) => Err(reason),
            },
            M6Op::PositionSource { at } => self.m6_position_source(*at),
            M6Op::Input { at, text } => self.m6_edit(window, cx, *at, None, text, false),
            M6Op::Replace { at, len, text } => {
                self.m6_edit(window, cx, *at, Some(*len), text, false)
            }
            M6Op::Stale { at, text } => self.m6_edit(window, cx, *at, None, text, true),
            M6Op::Commit => {
                if let Some(run) = probe.m6.as_mut() {
                    run.active = Some(active);
                    run.phase = M6Phase::WaitingCommit;
                }
                if let Err(error) = self.m6_start_seal(probe, window, cx) {
                    if let Some(active) = probe.m6.as_mut().and_then(|run| run.active.as_mut()) {
                        active.failure = true;
                        active.behavior = error;
                    }
                    self.m6_finish_active(probe, case, window, cx, Some("behavior-failure"));
                }
                return;
            }
            M6Op::CrossBlock { at } => self.m6_cross_block(*at, window, cx),
            M6Op::Find { query } => match self.m6_start_find(query, window, cx) {
                Ok(find) => {
                    if let Some(run) = probe.m6.as_mut() {
                        run.pending_find = Some(find);
                        run.phase = M6Phase::WaitingFind;
                        run.active = Some(active);
                    }
                    return;
                }
                Err(reason) => Err(reason),
            },
            M6Op::Switch(mode) => self.m6_switch(probe, cx, *mode),
            M6Op::Scroll(_) | M6Op::ScrollStart | M6Op::ScrollEnd => {
                let timer = StageTimer::start();
                if let Some(reader) = &self.reader {
                    match &op {
                        M6Op::Scroll(pages) => {
                            active.scroll_remaining = pages.saturating_sub(1);
                            reader.page(1.0, window.viewport_size().height);
                        }
                        M6Op::ScrollStart => reader.start(),
                        M6Op::ScrollEnd => reader.end(),
                        _ => active.failure = true,
                    }
                } else {
                    active.failure = true;
                    active.behavior = "no-reader".to_owned();
                }
                active.stages.push(("scroll_dispatch", timer.finish()));
                if let Some(run) = probe.m6.as_mut() {
                    run.active = Some(active);
                    run.phase = M6Phase::WaitingFrame;
                }
                probe.m6_arm_frame();
                cx.notify();
                return;
            }
            M6Op::UndoAll => self.m6_undo_all(probe, case, window, cx),
        };
        match result {
            Ok((stage_name, timing, behavior)) => {
                if let Some(run) = probe.m6.as_mut() {
                    run.active = Some(active);
                }
                if let Some(name) = stage_name {
                    probe.m6_push_stage(name, timing);
                }
                let no_frame = probe
                    .m6
                    .as_ref()
                    .and_then(|run| run.active.as_ref())
                    .is_some_and(|active| active.op == M6Op::UndoAll);
                if let Some(active) = probe.m6.as_mut().and_then(|run| run.active.as_mut()) {
                    active.behavior = behavior;
                    // 原生源码输入保留局部草稿，后台全文解析归下一个显式封口，不属于输入。
                    active.awaiting_parse = !(matches!(active.op, M6Op::Input { .. })
                        && self
                            .state
                            .session()
                            .and_then(|s| s.document())
                            .is_some_and(|d| {
                                d.core().mode() == EditorMode::Source
                                    && d.core().open_block_draft().is_some()
                            }));
                }
                if no_frame {
                    if let Some(run) = probe.m6.as_mut() {
                        run.phase = M6Phase::WaitingParse;
                        if run
                            .active
                            .as_ref()
                            .is_some_and(|active| active.op == M6Op::UndoAll)
                        {
                            run.final_captured = true;
                        }
                    }
                    cx.notify();
                } else {
                    probe.m6_arm_frame();
                    if let Some(run) = probe.m6.as_mut() {
                        run.phase = M6Phase::WaitingFrame;
                    }
                    cx.notify();
                }
            }
            Err(error) => {
                if let Some(run) = probe.m6.as_mut() {
                    run.active = Some(active);
                }
                if let Some(active) = probe.m6.as_mut().and_then(|run| run.active.as_mut()) {
                    active.failure = true;
                    active.behavior = format!("error={error}");
                }
                self.m6_finish_active(probe, case, window, cx, Some("behavior-failure"));
            }
        }
    }

    fn m6_settle_open(&mut self, probe: &mut ProbeState, case: &ProbeCase) {
        let Some(run) = probe.m6.as_ref() else {
            return;
        };
        let applied = run.open_applied;
        let feedback = run.open_feedback;
        let prior = run.prior.as_ref();
        let mode = self
            .state
            .session()
            .and_then(|session| session.document())
            .map_or(EditorMode::Visual, |document| document.core().mode());
        let mut failure = false;
        let mut behavior = if applied {
            let feedback_name = match feedback {
                Some(LARGE_SOURCE_REASON_KEY) => "large-source".to_owned(),
                Some(value) => format!("feedback={value}"),
                None => "feedback=none".to_owned(),
            };
            format!(
                "applied mode={} {feedback_name}",
                if mode == EditorMode::Source {
                    "source"
                } else {
                    "visual"
                }
            )
        } else {
            "rejected".to_owned()
        };
        let expected = if run.index == 0 && case.ops.contains(&M6Op::Reopen) {
            M6Expect::Visual
        } else {
            case.expected_outcome
        };
        match expected {
            M6Expect::Visual => {
                if !applied || mode != EditorMode::Visual {
                    failure = true;
                }
            }
            M6Expect::Source | M6Expect::SourceReason => {
                if !applied || mode != EditorMode::Source {
                    failure = true;
                }
                if case.expected_outcome == M6Expect::SourceReason
                    && feedback != Some(LARGE_SOURCE_REASON_KEY)
                {
                    failure = true;
                }
            }
            M6Expect::RejectOpen | M6Expect::RejectKeep => {
                if applied {
                    failure = true;
                } else {
                    let current = self.state.session().and_then(|session| session.document());
                    if prior.is_some_and(|before| !before.matches(current)) {
                        failure = true;
                        behavior.push_str(" prior-document-changed");
                    } else if case.expected_outcome == M6Expect::RejectKeep {
                        if let (Some(_), Some(reason), EditorMode::Visual) = (
                            prior,
                            run.candidate_failure
                                .and_then(|cause| cause.confirm(feedback)),
                            mode,
                        ) {
                            behavior = format!("rejected {reason} prior-intact");
                        } else {
                            failure = true;
                            behavior.push_str(" missing-prior-or-wrong-rejection");
                        }
                    }
                }
            }
            M6Expect::OpenOrReject => {
                if applied {
                    behavior = format!(
                        "applied mode={}",
                        if mode == EditorMode::Source {
                            "source"
                        } else {
                            "visual"
                        }
                    );
                }
            }
            M6Expect::Any => {
                if !applied {
                    failure = true;
                }
            }
        }
        if failure {
            behavior.push_str(" behavior-mismatch");
        }
        if (applied || (case.expected_outcome == M6Expect::RejectKeep && !failure))
            && let Some(run) = probe.m6.as_mut()
        {
            run.opened = applied;
            run.open_mode = mode;
            run.open_behavior = behavior.clone();
        }
        if let Some(active) = probe.m6.as_mut().and_then(|run| run.active.as_mut()) {
            active.behavior = behavior;
            active.failure = failure;
        }
    }

    fn m6_finish_active(
        &mut self,
        probe: &mut ProbeState,
        case: &ProbeCase,
        window: &mut Window,
        cx: &mut Context<Self>,
        status_override: Option<&'static str>,
    ) {
        let (status, behavior, revision, window_id) = {
            let Some(run) = probe.m6.as_mut() else {
                return;
            };
            let Some(active) = run.active.as_mut() else {
                return;
            };
            // 保留原动作结束边界。在操作仍拥有文档的情况下等待独立显示机会；
            // 未应用、超时、引擎提交及还原没有待验收的画面，不引入等待。
            if status_override.is_none()
                && !active.failure
                && active.frame_done
                && active.barrier.is_none()
            {
                let end = StageTimer::start().finish().started_epoch_ns;
                active.barrier = Some(DisplayBarrier::start(window, end));
                run.phase = M6Phase::WaitingDisplay;
                return;
            }
            let revision = self
                .state
                .session()
                .and_then(|session| session.document())
                .map_or(0, |document| document.core().version().revision().value());
            let status = status_override.unwrap_or(if active.failure {
                "behavior-failure"
            } else {
                "ok"
            });
            let behavior = active.behavior.clone();
            (
                status,
                behavior,
                revision,
                window.window_handle().window_id().as_u64(),
            )
        };
        // 保留面板至显示屏障结束，不能把打开面板的空帧或关闭后的帧归给导航。
        if probe
            .m6
            .as_ref()
            .and_then(|run| run.active.as_ref())
            .is_some_and(|a| matches!(a.op, M6Op::Find { .. }))
            && self.find_panel.is_some()
        {
            self.close_find(window, cx);
        }
        probe.m6_emit_active(case, status, &behavior, revision, window_id);
        if let Some(run) = probe.m6.as_mut() {
            run.active = None;
            run.phase = M6Phase::Ready;
            run.index += 1;
        }
    }

    fn m6_finish_case(
        &mut self,
        probe: &mut ProbeState,
        case: &ProbeCase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if case.expected_outcome == M6Expect::RejectKeep
            && case.suite != Suite::Warmup
            && let Some(run) = probe.m6.as_mut()
        {
            // 在计时窗外从活动文档回读实际字节，不能直接复制磁盘基准充当结果。
            let current = self.state.session().and_then(|session| session.document());
            run.final_captured = run.prior.as_ref().is_some_and(|before| {
                before.capture_unchanged(
                    current,
                    &probe.memory_dir.join(format!("{}.final.bin", case.name)),
                )
            });
            if !run.final_captured {
                probe.error("reject-prior-not-captured".to_owned());
            }
        }
        if let Some(run) = probe.m6.as_ref()
            && case.suite != Suite::Warmup
        {
            let final_file = format!("{}.final.bin", case.name);
            let mode = self
                .state
                .session()
                .and_then(|session| session.document())
                .map_or(EditorMode::Visual, |document| document.core().mode());
            let revision = self
                .state
                .session()
                .and_then(|session| session.document())
                .map_or(0, |document| document.core().version().revision().value());
            probe.lines.push(format!(
                "kind=case\trun_id={}\tcase={}\tcondition={}\ttemperature={}\tsample_id={}\texpect={:?}\topen_mode={:?}\topen_behavior={}\tfinal_file={}\tfinal_revision={}\tfinal_mode={:?}\tfinal_captured={}\tthreshold_bytes={}",
                probe.run_id,
                case.name,
                case.condition,
                case.temperature,
                case.sample_id,
                case.expected_outcome,
                run.open_mode,
                run.open_behavior.replace(['\t', '\n'], " "),
                final_file,
                revision,
                mode,
                run.final_captured,
                self.state.large_document_source_threshold,
            ));
        }
        let last = probe.index + 1 >= probe.cases.len();
        if last {
            self.close_document(&CloseDocument, window, cx);
        }
        if last
            && case.condition == "resource"
            && std::env::var("ALINE_M6_LIFECYCLE_CLOSE_FRAME").as_deref() == Ok("1")
        {
            // 只在真正发出关闭之后武装。旧文档、启动空窗和旧帧回调不能满足屏障。
            let after = self
                .presentation_evidence
                .as_ref()
                .map_or(0, |e| e.last_frame_id());
            probe.phase = Phase::Closing(CloseFrame {
                after,
                deadline: Instant::now() + Duration::from_secs(1),
                observed: None,
            });
            probe.m6 = None;
            return;
        }
        probe.m6 = None;
        probe.next_case();
    }

    /// 独立定位实际的源码输入行。等该行呈现后才触发输入，保留两步各自的时钟。
    fn m6_position_source(
        &mut self,
        at: usize,
    ) -> Result<(Option<&'static str>, StageTiming, String), String> {
        let timer = StageTimer::start();
        let doc = self
            .state
            .session_mut()
            .and_then(|s| s.document_mut())
            .ok_or("source-no-document")?;
        if !doc.is_parse_current()
            || doc.core().mode() != EditorMode::Source
            || doc.core().open_block_draft().is_some()
        {
            return Err("source-position-not-ready".into());
        }
        let id = doc.input_identity().map_err(|e| format!("{e:?}"))?;
        let offset = doc
            .parsed()
            .snapshot()
            .src_offset(at)
            .map_err(|e| format!("{e:?}"))?;
        let selection = SrcSelection::new(offset.clone(), offset).map_err(|e| format!("{e:?}"))?;
        doc.navigate(&id, &selection)
            .map_err(|e| format!("{e:?}"))?;
        self.reader
            .as_ref()
            .ok_or("source-no-reader")?
            .scroll_to_source(doc, at)
            .map_err(|e| format!("{e:?}"))?;
        Ok((
            Some("source_position"),
            timer.finish(),
            format!("source-position at={at}"),
        ))
    }

    fn m6_edit(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        at: usize,
        replace_len: Option<usize>,
        text: &str,
        stale: bool,
    ) -> Result<(Option<&'static str>, StageTiming, String), String> {
        let now = self.now_millis();
        let source = self
            .state
            .session()
            .and_then(|s| s.document())
            .is_some_and(|d| d.core().mode() == EditorMode::Source);
        if source && (replace_len.is_some() || stale || !self.probe_source_ready()) {
            return Err("source-no-active-input-frame".into());
        }
        let document = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or_else(|| "no-document".to_owned())?;
        if !document.is_parse_current() {
            return Err("parse-not-current".to_owned());
        }
        let identity = document
            .input_identity()
            .map_err(|error| format!("{error:?}"))?;
        let snapshot = document.parsed().snapshot();
        let start = snapshot
            .src_offset(at)
            .map_err(|error| format!("{error:?}"))?
            .clone();
        let end = match replace_len {
            Some(len) => snapshot
                .src_offset(at.checked_add(len).ok_or("offset-overflow")?)
                .map_err(|error| format!("{error:?}"))?
                .clone(),
            None => start.clone(),
        };
        let selection = SrcSelection::new(start, end).map_err(|error| format!("{error:?}"))?;
        let mode = document.core().mode();
        if mode == EditorMode::Visual {
            document
                .open_visual_at(&identity, &selection)
                .map_err(|error| format!("{error:?}"))?;
        } else if document.core().current_selection().anchor() != at
            || document.core().current_selection().head() != at
        {
            return Err("source-active-selection-not-at-trigger".into());
        }
        let identity = document
            .input_identity()
            .map_err(|error| format!("{error:?}"))?;
        // 制造可复现的迟到结果：提交真正的旧快照查找，先输入，再运行旧任务。
        // 不依赖线程调度碰巧发生竞争，也不把它计为单次普通输入耗时。
        let mut search = SearchState::default();
        let marker = SharedString::from("ALINE_V05_END");
        let pending = if stale {
            let old = document
                .current_snapshot()
                .map_err(|error| format!("{error:?}"))?;
            Some(
                search
                    .submit(Some(old), marker.clone(), FindCase::Sensitive)
                    .ok_or("stale-search-not-started")?,
            )
        } else {
            None
        };
        let timer = StageTimer::start();
        document
            .edit_core()
            .map_err(|error| format!("{error:?}"))?
            .type_selection(&identity, text, now)
            .map_err(|error| format!("{error:?}"))?;
        if let Some(job) = pending {
            let (key, results) = job.run();
            let current = document
                .current_snapshot()
                .map_err(|error| format!("{error:?}"))?;
            if !search.complete(&key, results)
                || search.match_count() != 1
                || !matches!(
                    search.target(&current, marker, FindCase::Sensitive, FindDirection::Next),
                    Err(aline_edit::EditRefusal::StaleFindResults)
                )
            {
                return Err("stale-search-not-rejected".to_owned());
            }
            let old_identity = identity.clone();
            let stale_rejected = matches!(
                document
                    .edit_core()
                    .map_err(|error| format!("{error:?}"))?
                    .accept_derived_result(&old_identity),
                Err(crate::DocError::StaleResult)
            );
            if !stale_rejected {
                return Err("stale-result-accepted".to_owned());
            }
            let identity = document
                .input_identity()
                .map_err(|error| format!("{error:?}"))?;
            document
                .edit_core()
                .map_err(|error| format!("{error:?}"))?
                .type_selection(&identity, text, now)
                .map_err(|error| format!("{error:?}"))?;
        }
        let timing = timer.finish();
        let revision = document.core().version().revision().value();
        let behavior = if stale {
            format!("stale-rejected old-search=1 revision={revision}")
        } else {
            format!(
                "mode={} revision={}",
                if mode == EditorMode::Source {
                    "source"
                } else {
                    "visual"
                },
                revision
            )
        };
        if source {
            if document.core().open_block_draft().is_none()
                || !self.settle_probe_source_draft(window, cx)
            {
                return Err("source-draft-rebind-failed".into());
            }
        } else {
            self.refresh_after_edit(window, cx);
        }
        Ok((Some("text_processing"), timing, behavior))
    }

    /// 与视觉编辑定位相同：切到另一个真实块，不能用显式封口代替。
    fn m6_cross_block(
        &mut self,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(Option<&'static str>, StageTiming, String), String> {
        let document = self
            .state
            .session_mut()
            .and_then(|s| s.document_mut())
            .ok_or("no-document")?;
        if !document.is_parse_current()
            || document.core().mode() != EditorMode::Visual
            || document.core().open_block_draft().is_none()
            || document.core().composition().is_some()
        {
            return Err("cross-block-no-current-visual-draft".into());
        }
        let identity = document.input_identity().map_err(|e| format!("{e:?}"))?;
        let offset = document
            .parsed()
            .snapshot()
            .src_offset(at)
            .map_err(|e| format!("{e:?}"))?;
        let selection = SrcSelection::new(offset.clone(), offset).map_err(|e| format!("{e:?}"))?;
        let before = document.core().version().revision().value();
        let timer = StageTimer::start();
        let opened = document
            .open_visual_at(&identity, &selection)
            .map_err(|e| format!("{e:?}"))?;
        let timing = timer.finish();
        let core = document.core();
        let revision = core.version().revision().value();
        if !opened
            || !core.has_open_block()
            || core.open_block_draft().is_some()
            || before.checked_add(1) != Some(revision)
            || core.current_selection().anchor() != at
            || core.current_selection().head() != at
        {
            return Err("cross-block-retarget-not-committed".into());
        }
        self.refresh_after_edit(window, cx);
        Ok((
            Some("block_commit"),
            timing,
            format!("visual-retarget target={at} revision={revision}"),
        ))
    }

    fn m6_switch(
        &mut self,
        probe: &mut ProbeState,
        cx: &mut Context<Self>,
        target: EditorMode,
    ) -> Result<(Option<&'static str>, StageTiming, String), String> {
        let _ = probe;
        let timer = StageTimer::start();
        self.switch_view(target, cx);
        let timing = timer.finish();
        let actual = self
            .state
            .session()
            .and_then(|session| session.document())
            .map_or(EditorMode::Visual, |document| document.core().mode());
        if actual != target {
            return Err("mode-switch-not-applied".to_owned());
        }
        Ok((
            Some("mode_switch"),
            timing,
            format!(
                "mode={}",
                if actual == EditorMode::Source {
                    "source"
                } else {
                    "visual"
                }
            ),
        ))
    }

    fn m6_undo_all(
        &mut self,
        probe: &mut ProbeState,
        case: &ProbeCase,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<(Option<&'static str>, StageTiming, String), String> {
        let now = self.now_millis();
        let document = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or_else(|| "no-document".to_owned())?;
        let timer = StageTimer::start();
        let revision = document.core().version().revision().value();
        let bytes = document
            .core()
            .buffer_text()
            .map_err(|error| format!("{error:?}"))?;
        if case.suite != Suite::Warmup {
            write_evidence(
                &probe.memory_dir.join(format!("{}.final.bin", case.name)),
                bytes.as_bytes(),
            )
            .map_err(|error| format!("final-write:{error}"))?;
        }
        let _ = document
            .edit_core()
            .map_err(|error| format!("{error:?}"))?
            .leave_block(now);
        for _ in 0..100_000 {
            if document.core().undo_depth() == 0 {
                break;
            }
            document
                .edit_core()
                .map_err(|error| format!("{error:?}"))?
                .undo()
                .map_err(|error| format!("undo:{error:?}"))?;
        }
        if document.core().undo_depth() != 0 {
            return Err("undo-depth-not-cleared".to_owned());
        }
        let restored = document
            .core()
            .buffer_text()
            .map_err(|error| format!("{error:?}"))?
            .as_bytes()
            == document.baseline().storage().bytes();
        if !restored {
            return Err("baseline-not-restored".to_owned());
        }
        let timing = timer.finish();
        self.refresh_after_edit(window, cx);
        Ok((
            Some("undo_all"),
            timing,
            format!("revision_before={revision} baseline-restored=true"),
        ))
    }

    /// 由 `start_read` 的真实完成回调调用，记录打开分段耗时与采纳结果。
    pub(super) fn probe_read_finished(
        &mut self,
        background: OpenTimings,
        reader_index: StageTiming,
        adopt: StageTiming,
        applied: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(probe) = &mut self.probe {
            let mode = self
                .state
                .session()
                .and_then(|session| session.document())
                .map_or(EditorMode::Visual, |document| document.core().mode());
            let revision = self
                .state
                .session()
                .and_then(|session| session.document())
                .map(|document| document.core().version().revision().value())
                .unwrap_or(0);
            if probe.m6.is_some() {
                let feedback = self.state.feedback;
                probe.m6_on_read_finished(applied, mode, feedback);
                cx.notify();
                return;
            }
            probe.initial_mode = mode;
            probe.revision_before = revision;
            probe.on_read_finished(background, reader_index, adopt, applied);
        }
    }

    /// 根节点的子节点全部 prepaint 后，读取实际构造的虚拟项数。
    pub(super) fn probe_layout(&mut self, serial: u64) {
        let rendered = self
            .reader
            .as_ref()
            .map_or(0, ReaderSurface::rendered_item_count);
        if let Some(probe) = &mut self.probe {
            probe.on_layout(serial, rendered);
        }
    }

    /// 由 draw/present 所在 effect 周期结束后的回调调用。
    pub(super) fn probe_frame(&mut self, serial: u64) {
        let rendered = self
            .reader
            .as_ref()
            .map_or(0, ReaderSurface::rendered_item_count);
        if let Some(probe) = &mut self.probe {
            let pending =
                serial == probe.frame_serial && !probe.frame_done && probe.frame_started.is_some();
            probe.on_frame(serial, rendered);
            if pending
                && let Some(active) = probe.m6.as_mut().and_then(|run| run.active.as_mut())
                && active.frame_serial == serial
                && active.frame_done
                && matches!(
                    active.op,
                    M6Op::Scroll(_) | M6Op::ScrollStart | M6Op::ScrollEnd
                )
                && let Some(frame) = active.frames.last()
                && let Some(reader) = &self.reader
            {
                if !active.behavior.is_empty() {
                    active.behavior.push(',');
                }
                active
                    .behavior
                    .push_str(&format!("{frame}:{}", reader.probe_scroll_position()));
            }
        }
    }

    /// bytes 套件：直接导出当前缓冲区源码，不经过存储编码或行尾重放。
    fn probe_emit_bytes(&mut self, probe: &mut ProbeState) {
        let Some(case) = probe.cases.get(probe.index).cloned() else {
            return;
        };
        let Some(document) = self.state.session().and_then(|session| session.document()) else {
            probe.error(format!("{}: 关闭前无文档", case.name));
            return;
        };
        if case.suite != Suite::Warmup
            && let Err(error) = write_evidence(
                &probe.memory_dir.join(format!("{}.opened.bin", case.name)),
                document.baseline().storage().bytes(),
            )
        {
            probe.error(format!("实际打开字节写出失败 {error}"));
        }
        if case.suite != Suite::Bytes {
            return;
        }
        let revision_after = document.core().version().revision().value();
        let has_draft = document.core().open_block_range().is_some()
            || document.core().open_block_draft().is_some()
            || document.core().composition().is_some();
        let history_len = document.core().history_node_count();
        let source = document
            .core()
            .buffer_text()
            .map_err(|error| format!("{error:?}"));
        let memory_file = probe.memory_dir.join(format!("{}.bin", case.name));
        let write_result = source.and_then(|value| {
            write_evidence(&memory_file, value.as_bytes()).map_err(|error| format!("{error:?}"))
        });
        match write_result {
            Ok(()) => probe.lines.push(format!(
                "kind=bytes\tcase={}\tsteps={}\tmemory_file={}\thas_draft={}\thistory_len={}\trevision_before={}\trevision_after={}",
                case.name,
                BYTE_STEPS,
                format_args!("{}.bin", case.name),
                has_draft,
                history_len,
                probe.revision_before,
                revision_after
            )),
            Err(error) => probe.error(format!("{}: 内存字节写出失败 {error}", case.name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_rejects_existing_files_and_outside_directory() -> io::Result<()> {
        let directory =
            std::env::temp_dir().join(format!("aline-probe-{}-{}", std::process::id(), epoch_ns()));
        let root = directory.join("evidence");
        fs::create_dir_all(&root)?;
        let output = root.join("sample");
        write_evidence_under(&root, &output, b"original")?;
        assert!(write_evidence_under(&root, &output, b"replacement").is_err());
        assert_eq!(fs::read(&output)?, b"original");
        let linked = root.join("linked");
        fs::hard_link(&output, &linked)?;
        assert!(write_evidence_under(&root, &linked, b"replacement").is_err());
        assert_eq!(fs::read(&output)?, b"original");
        assert!(write_evidence_under(&root, &directory.join("outside"), b"x").is_err());
        fs::remove_dir_all(directory)?;
        Ok(())
    }

    #[test]
    fn spec_rejects_unknown_suite_and_invalid_sample() {
        assert!(parse_spec("a|32KiB|cold|1|sample.md|unknown").is_err());
        assert!(parse_spec("a|32KiB|cold|bad|sample.md|perf").is_err());
        assert!(parse_spec("").is_err());
        assert!(parse_spec("../outside|32KiB|cold|1|sample.md|perf").is_err());
        assert!(parse_spec("a|32KiB|cold|1|sample.md|perf").is_ok());
    }

    #[test]
    fn m6_ops_preserve_colons_in_text_and_validate_open_prefix() -> Result<(), String> {
        let ops = parse_ops(
            "open;input:12:你好:世界;find:a:b;replace:3:2:x:y;stale:5:新:文;scroll:3;switch:source;commit;undo-all",
        )?;
        assert_eq!(
            ops,
            vec![
                M6Op::Open,
                M6Op::Input {
                    at: 12,
                    text: "你好:世界".to_owned()
                },
                M6Op::Find {
                    query: "a:b".to_owned()
                },
                M6Op::Replace {
                    at: 3,
                    len: 2,
                    text: "x:y".to_owned()
                },
                M6Op::Stale {
                    at: 5,
                    text: "新:文".to_owned()
                },
                M6Op::Scroll(3),
                M6Op::Switch(EditorMode::Source),
                M6Op::Commit,
                M6Op::UndoAll,
            ]
        );
        let cases = parse_spec("edit-cold|c|1|1|sample.md|perf|open;input:0:x|visual")?;
        assert_eq!(cases[0].ops.len(), 2);
        assert_eq!(cases[0].expected_outcome, M6Expect::Visual);
        assert!(parse_spec("bad|c|1|1|sample.md|perf|input:0:x|visual").is_err());
        assert!(parse_spec("bad|c|1|1|sample.md|perf|open;open|visual").is_err());
        Ok(())
    }

    pub(super) fn probe() -> ProbeState {
        ProbeState {
            cases: vec![ProbeCase {
                name: "sample".to_owned(),
                condition: "32KiB".to_owned(),
                temperature: "cold".to_owned(),
                sample_id: 1,
                path: PathBuf::from("sample.md"),
                suite: Suite::Performance,
                ops: Vec::new(),
                expected_outcome: M6Expect::Any,
            }],
            index: 0,
            phase: Phase::WaitingRead,
            step: 0,
            lines: Vec::new(),
            errors: Vec::new(),
            out: PathBuf::new(),
            done: PathBuf::new(),
            memory_dir: PathBuf::new(),
            background: OpenTimings::default(),
            reader_index: StageTiming::default(),
            adopt: StageTiming::default(),
            applied: false,
            read_done: false,
            frame_started: None,
            frame_done: false,
            frame_timing: StageTiming::default(),
            frame_rendered: 0,
            revision_before: 0,
            initial_mode: EditorMode::Visual,
            open_started: Some(StageTimer::start()),
            render_started: None,
            run_id: std::env::var("ALINE_M1_PROBE_RUN_ID").unwrap_or_default(),
            clock_origin: Instant::now(),
            frame_serial: 0,
            frame_scheduled: false,
            gate: None,
            gate_ready: None,
            gate_ready_written: false,
            gate_passed: true,
            gate_epoch_ns: 0,
            m6: None,
        }
    }

    pub(super) fn start_test_open(probe: &mut ProbeState, failure: bool) {
        probe.m6_begin();
        if let Some(run) = probe.m6.as_mut() {
            run.active = Some(M6Active {
                op_index: 0,
                op: M6Op::Open,
                trigger: StageTimer::start(),
                queue_wait: None,
                stages: Vec::new(),
                frames: Vec::new(),
                frame_serial: 0,
                frame_done: false,
                candidates: Vec::new(),
                visible: Vec::new(),
                barrier: None,
                pending_presentation_frame: None,
                scroll_remaining: 0,
                awaiting_parse: false,
                behavior: String::new(),
                failure,
                deadline: Instant::now(),
            });
        }
    }

    #[test]
    fn reject_keep_is_armed_only_by_the_read_completion_and_keeps_the_exact_cause()
    -> Result<(), String> {
        let mut state = probe();
        state.cases = parse_spec("measured|m6-invalid|cold|1|fixture.md|perf|open|reject-keep")?;
        start_test_open(&mut state, false);
        let cause = crate::OpenError::Decode(aline_source::DecodeError::InvalidUtf8 {
            valid_up_to: 16,
            error_len: Some(1),
        });
        state.observe_candidate_error(Some(&cause));
        assert_eq!(
            state.m6.as_ref().and_then(|run| run.candidate_failure),
            Some(CandidateFailure::InvalidUtf8)
        );
        assert!(state.begin_render(Some(4)).is_none());
        state.m6_on_read_finished(false, EditorMode::Visual, Some("open_error.decode"));
        assert!(state.begin_render(Some(5)).is_some());
        state.observe_candidate_error(Some(&crate::OpenError::UnsupportedExtension));
        assert_eq!(
            state.m6.as_ref().and_then(|run| run.candidate_failure),
            None
        );
        state.observe_candidate_error(Some(&crate::OpenError::Parse(
            aline_markdown::ParseError::Mapping(aline_markdown::MappingError::BudgetExceeded),
        )));
        assert_eq!(
            state.m6.as_ref().and_then(|run| run.candidate_failure),
            Some(CandidateFailure::MappingBudget)
        );
        state.observe_candidate_error(None);
        assert_eq!(
            state.m6.as_ref().and_then(|run| run.candidate_failure),
            None
        );
        Ok(())
    }

    #[test]
    fn lifecycle_close_rejects_previous_frames_and_open_sessions() {
        let now = Instant::now();
        let mut wait = CloseFrame {
            after: 8,
            deadline: now + Duration::from_secs(1),
            observed: None,
        };
        wait.observe(7, true, now);
        wait.observe(8, true, now);
        wait.observe(9, false, now);
        assert_eq!(wait.poll(now, true), Ok(None));
        wait.observe(10, true, now);
        wait.observe(11, true, now);
        assert_eq!(wait.poll(now, true), Ok(Some(10)));
        assert_eq!(wait.poll(now, false), Err("close-session-changed"));
    }

    #[test]
    fn lifecycle_close_never_passes_on_timeout_or_late_frame() {
        let now = Instant::now();
        let mut wait = CloseFrame {
            after: 3,
            deadline: now,
            observed: None,
        };
        wait.observe(4, true, now);
        assert_eq!(wait.observed, None);
        assert_eq!(wait.poll(now, true), Err("close-frame-timeout"));
        wait.observe(5, true, now + Duration::from_millis(1));
        assert_eq!(wait.observed, None);
    }

    #[test]
    fn m6_preserves_anchor_and_tags_only_the_active_operations_redraws() -> Result<(), String> {
        let mut probe = probe();
        let cases = parse_spec("measured|32KiB|cold|1|sample.md|perf|open|visual")?;
        start_test_open(&mut probe, false);
        assert!(probe.begin_render(Some(3)).is_none());
        probe.m6_arm_frame();
        let serial = probe.begin_render(Some(4)).ok_or("missing anchor")?;
        probe.on_frame(serial, 1);
        assert!(probe.begin_render(Some(5)).is_none());
        probe.m6_emit_active(&cases[0], "ok", "open", 0, 1);
        assert!(probe.begin_render(Some(6)).is_none());
        let row = probe.lines.last().ok_or("missing op")?;
        assert!(row.contains("\tframes=4\tcandidate_frames=4,5\t"));
        Ok(())
    }

    #[test]
    fn m6_warmup_failure_invalidates_run_without_emitting_performance_sample() -> Result<(), String>
    {
        let mut probe = probe();
        let cases = parse_spec("warm|32KiB|hot|0|sample.md|warmup|open|visual")?;
        start_test_open(&mut probe, true);
        probe.m6_emit_active(&cases[0], "timeout", "no-frame", 0, 1);
        assert!(probe.lines.iter().all(|line| !line.starts_with("kind=op")));
        assert_eq!(probe.errors.len(), 1);
        assert!(probe.errors[0].contains("warm: M6 操作 0 (open) timeout: no-frame"));
        Ok(())
    }

    #[test]
    fn first_content_frame_is_armed_before_render_and_stale_callbacks_are_ignored()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut probe = probe();
        probe.on_read_finished(
            OpenTimings {
                read_decode: StageTimer::start().finish(),
                snapshot: StageTimer::start().finish(),
                parse_mapping: StageTimer::start().finish(),
                ..OpenTimings::default()
            },
            StageTimer::start().finish(),
            StageTimer::start().finish(),
            true,
        );
        assert_eq!(probe.phase, Phase::WaitingFrame);
        assert!(probe.frame_started.is_some());
        let serial = probe.begin_render(None).ok_or("frame was not armed")?;
        assert!(probe.begin_render(None).is_none());
        probe.on_layout(serial + 1, 99);
        assert!(
            !probe
                .lines
                .iter()
                .any(|line| line.contains("stage=first_layout"))
        );
        probe.on_layout(serial, 7);
        assert!(probe.lines.iter().any(|line| {
            line.contains("stage=first_layout") && line.contains("virtual_items=7")
        }));
        probe.on_frame(serial + 1, 99);
        assert!(!probe.frame_done);
        probe.on_frame(serial, 7);
        assert!(probe.frame_done);
        assert_eq!(probe.frame_rendered, 7);
        Ok(())
    }

    #[test]
    fn byte_steps_do_not_claim_unprovided_ui_events() {
        let steps: Vec<_> = BYTE_STEPS.split(',').collect();
        assert!(!steps.contains(&"hit"));
        assert!(!steps.contains(&"jump"));
    }

    #[test]
    fn hot_replay_keeps_window_until_last_case() {
        // warmup-* + 正式用例同进程热态重放：warmup 结束不得关闭唯一标签页。
        assert!(!close_after_case(0, 2));
        assert!(close_after_case(1, 2));
        // 单用例冷态仍在收尾时关闭。
        assert!(close_after_case(0, 1));
        // 多用例套件只在最后一个收尾。
        assert!(!close_after_case(1, 3));
        assert!(close_after_case(2, 3));
    }
}
