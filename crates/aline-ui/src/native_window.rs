//! 原生单窗的打开、编辑动作及文档派生视图。
//!
//! 窗口持有一个文档会话。读取和解析刷新各保留一个在途任务及至多一个最新候选；
//! 文件选择、任务与焦点在本层装配，render 只读已采用的解析。

mod asset_preview;
mod body_image_cache;
mod close_prompt;
mod code_controls;
mod code_highlight;
mod code_palette;
mod context_menu;
mod diagram_output;
mod diagram_settings;
mod document_export;
mod edit_actions;
mod editable_input;
mod find_panel;
mod focus_geometry;
mod font_invalidate;
mod formula_settings;
mod geometry;
mod insert_dialog;
mod m2_evidence;
mod markdown_commands;
pub(crate) mod media_assets;
#[cfg(any(target_os = "macos", test))]
mod menu_snapshot;
pub(super) mod preferences;
mod presentation_evidence;
mod probe;
mod readonly_content;
mod readonly_evidence;
mod readonly_hit;
mod readonly_layout;
mod readonly_reader;
mod recovery_panel;
mod recovery_runtime;
mod recovery_slot;
mod resource_evidence;
pub(super) mod settings_store;
mod shell;
mod tab_bar;
mod table_commands;
mod text_field;
mod theme_assets;
mod theme_host;
mod theme_style;
mod toast;
mod tokens;
mod toolbar;
mod toolbar_icons;
mod workspace_sidebar;

/// 原生窗口同源协调器的无窗口回归；真实 chooser/菜单/焦点另作 macOS 实验。
#[cfg(test)]
mod tests;

use body_image_cache::spawn_decode;
use edit_actions::{EditAction, edit_error_key};
use find_panel::FindPanel;
use geometry::{content_metrics, preview_viewport};
use readonly_content::NavigationIntent;
use readonly_hit::{CaretHit, HitError, HitTarget, PreparedLayout};
use readonly_layout::LayoutError;
use readonly_reader::{ContentCopy, ReaderSurface, SourceNavigationTarget};
use recovery_panel::{
    RecoveryClaims, RecoveryPanelAction, RecoveryPanelEntryStatus, RecoveryPanelState,
    RecoveryPanelStep,
};
use recovery_runtime::{RecoveryRuntime, production_recovery};

use crate::application::open_route::{
    OpenRequestPayload, OpenRequestQueue, OpenRequestSource, OpenRoute, WindowDocuments,
    plan_open_routes,
};
use crate::application::open_service::HostOpenAck;
use crate::application::recovery_owner::{RecoveryGlobal, RecoveryScanSettle};
use crate::application::settings_owner::SettingsGlobal;
use crate::application::window_identity::WindowIdentity;
use crate::close_flow::{
    CloseChoice, CloseFinished, CloseFlow, CloseScope, CloseStep, CloseStopped, CloseTab,
    CloseTabKind, SaveOutcome, StopReason,
};

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aline_app_core::{AppearanceMode, LARGE_SOURCE_REASON_KEY, Translator};
use aline_buffer::{HistoryBudget, LineIndexBudget, TextBudget};
use aline_markdown::{DiagnosticKind, ParseBudget, ParseConfig, Parsed};
use aline_plugin::CapabilityId;
use aline_source::StorageBudget;
use gpui::{
    AnyElement, App, Bounds, Context, Entity, ExternalPaths, FocusHandle, Global, Image,
    KeyBinding, Menu, MenuItem, MouseButton, ObjectFit, PathPromptOptions, Role, ScrollHandle,
    SharedString, Subscription, Task, Window, WindowAppearance, WindowBounds, WindowHandle,
    WindowOptions, div, img, prelude::*, px, rgb, rgba, size,
};

use crate::document::{
    AssociationCommand, AssociationOutcome, AssociationStep, AutosaveAction, CloseStatus,
    DocumentStatistics, ExternalApplyResult, ExternalCheckCommand, ExternalCheckCompletion,
    ExternalCheckIntent, ExternalCheckJob, ExternalCheckRejection, ExternalConflictView,
    ExternalDiskState, ImageSettings, MarkdownSessions, PreparedRecovery, RecoveryAction,
    RecoveryCloseJob, RecoveryConfig, RecoveryConfigError, RecoveryDocumentId, RecoveryPrepareJob,
    RecoveryPublishJob, RecoveryRestoreCompletion, RecoveryRestoreJob, RecoveryScan,
    RecoverySettlement, RecoveryStart, RecoveryStore, ResourceCleanupJob, ResourceMigrationJob,
    RestoredRecovery, SaveCommand, SaveJob, SaveRejection, SaveResult, SaveTargetCommand,
    SessionOwner, StageTimer, StageTiming, TabId, TempRoot, WindowId, WriteCompletion, WriteKind,
};
use crate::fonts::{FontEnvironment, FontStatus};
use crate::image_preview::{
    FileVersion, ImageSize, PreviewEnable, PreviewFailure, PreviewPhase, PreviewSlot, PreviewView,
    PreviewViewport, failure_from_body_image, file_version,
};
use crate::image_tabs::ImageTabs;
use crate::window_tabs::{TabEntry, TabKind, WindowTabs};
use crate::{
    DocLimits, DocumentId, EditorMode, ModeSwitchOutcome, OpenDisposition, OpenError,
    OpenRequestId, PluginGate, PublicationKind, PublicationOutcome, ReadonlyDocument,
    ReadonlyOpenCompletion, ReadonlyOpenJob, ReadonlyOpenLimits, ReadonlySession, TabCondition,
    WaitHandle, WorkspacePreferences, WorkspaceStartup,
};

gpui::actions!(
    m1_window,
    [
        NewDocument,
        NewWindow,
        NewTab,
        NextTab,
        PreviousTab,
        OpenDocument,
        OpenFolder,
        CloseWorkspace,
        ToggleSidebar,
        ShowFilesView,
        ShowOutlineView,
        Quit,
        SaveDocument,
        SaveAs,
        CancelSaveWait,
        LoadDisk,
        ConfirmOverwrite,
        RetryExternalCheck,
        DismissConflict,
        CloseDocument,
        CloseOtherTabs,
        CloseAllTabs,
        FocusNext,
        FocusPrevious,
        VisualView,
        SourceView,
        ReadPageUp,
        ReadPageDown,
        ReadStart,
        ReadEnd,
        CancelNavigation,
        InvalidateFont,
        ToggleImagePreview
    ]
);

gpui::actions!(
    m2_document,
    [
        Cut, Copy, Paste, PastePlain, SelectAll, Undo, Redo, OpenFind
    ]
);

#[cfg(debug_assertions)]
gpui::actions!(
    m1_debug,
    [
        ReportLayout,
        ToggleHighlight,
        ToggleTableEnhancement,
        CycleCodeTheme,
        CycleCodeMode,
        CycleAppAppearance
    ]
);

/// 退出序列中的窗口状态：只有可开始的窗口会被推进。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum QuitWindowState {
    /// 窗口还有标签，开始其退出关闭流程。
    Ready,
    /// 窗口没有标签，无需询问。
    Empty,
    /// 窗口已由其他关闭范围结算。
    Closed,
    /// 窗口正推进另一条关闭序列；退出必须让路，不能跳过。
    Busy,
}

/// 退出序列的下一步。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum QuitStep {
    /// 开始该索引窗口的退出关闭流程；完成后再次推进。
    Start(usize),
    /// 所有窗口处理完毕，请求平台退出。
    Quit,
    /// 有窗口仍在其他关闭序列中，取消本次退出。
    Cancel,
}

/// 按窗口顺序推进退出：空窗与已结算窗口跳过，忙窗取消，全部处理完才退出。
#[derive(Debug)]
pub(super) struct QuitSequence {
    states: Vec<QuitWindowState>,
    next: usize,
}

impl QuitSequence {
    pub(super) fn new(states: Vec<QuitWindowState>) -> Self {
        Self { states, next: 0 }
    }

    pub(super) fn advance(&mut self) -> QuitStep {
        while let Some(state) = self.states.get(self.next) {
            match state {
                QuitWindowState::Ready => {
                    let index = self.next;
                    self.next += 1;
                    return QuitStep::Start(index);
                }
                QuitWindowState::Empty | QuitWindowState::Closed => self.next += 1,
                QuitWindowState::Busy => return QuitStep::Cancel,
            }
        }
        QuitStep::Quit
    }
}

/// 一次应用级退出的窗口清单与推进状态；全局唯一。
struct QuitRun {
    sequence: QuitSequence,
    /// 与序列状态一一对应；非文档窗口没有句柄，也无需询问。
    handles: Vec<Option<WindowHandle<NativeDocumentWindow>>>,
}

impl Global for QuitRun {}

/// 单个窗口启动退出关闭流程的结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum QuitStart {
    /// 退出关闭流程已开始；完成后再次推进序列。
    Started,
    /// 窗口已结算或没有标签，无需询问。
    Skipped,
    /// 窗口正推进另一条关闭序列，退出必须让路。
    Busy,
}

/// 推进应用级退出：开始下一个窗口的退出关闭流程，全部完成后请求平台退出。
///
/// 由退出动作与各窗口关闭序列完成后的延迟回调驱动；全局被取消后不再动作。
fn advance_quit_run(cx: &mut App) {
    loop {
        if !cx.has_global::<QuitRun>() {
            return;
        }
        let mut run = cx.remove_global::<QuitRun>();
        match run.sequence.advance() {
            QuitStep::Start(index) => {
                let handle = run.handles.get(index).copied().flatten();
                cx.set_global(run);
                let Some(handle) = handle else {
                    // 状态为可开始时必然有句柄；缺句柄只可能是窗口已不存在。
                    continue;
                };
                let started = handle.update(cx, |this, window, cx| {
                    this.start_quit_close_flow(window, cx)
                });
                match started {
                    Ok(QuitStart::Started) => return,
                    Ok(QuitStart::Skipped) | Err(_) => continue,
                    Ok(QuitStart::Busy) => {
                        // 快照之后窗口又开始了别的关闭序列：退出让路。
                        if cx.has_global::<QuitRun>() {
                            cx.remove_global::<QuitRun>();
                        }
                        return;
                    }
                }
            }
            QuitStep::Quit => {
                cx.quit();
                return;
            }
            QuitStep::Cancel => return,
        }
    }
}

/// M1 不随包分发字体；V-04 取得授权夹具后再在此登记（字族, 静态 TTF/OTF 字节）。
const BUNDLED_FONTS: &[(&str, &[u8])] = &[];

/// M2 实验预算沿用现有 16 MiB 解析输入上限；不是发布限额。
const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;

/// M2 实验预算：可编辑会话的历史节点上限；不是发布限额。
const MAX_HISTORY_NODES: usize = 4096;

/// M2 实验预算：可编辑会话的历史补丁字节上限；不是发布限额。
const MAX_HISTORY_PATCH_BYTES: usize = 1 << 20;

/// 原生窗口预算：M2 起生产打开即可编辑；历史预算为实验值。
pub(super) fn open_limits() -> ReadonlyOpenLimits {
    ReadonlyOpenLimits::new(
        StorageBudget::new(MAX_DOCUMENT_BYTES),
        DocLimits::new(
            TextBudget::new(MAX_DOCUMENT_BYTES),
            LineIndexBudget::new(1_000_000),
            HistoryBudget::new(MAX_HISTORY_NODES, MAX_HISTORY_PATCH_BYTES),
        ),
        ParseConfig::m0(),
        ParseBudget::m0(),
    )
    .with_editing()
}

/// 调试取证可以显式覆盖单图预算。常规窗口使用 V-06 的实测值。
#[cfg(debug_assertions)]
fn native_media_budget() -> crate::media::MediaBudget {
    std::env::var("ALINE_M4_MEDIA_BUDGET")
        .ok()
        .and_then(|raw| parse_media_budget(&raw))
        .unwrap_or(crate::media::BODY_IMAGE_BUDGET)
}

#[cfg(not(debug_assertions))]
fn native_media_budget() -> crate::media::MediaBudget {
    crate::media::BODY_IMAGE_BUDGET
}

/// 解析 `源字节,像素,解码字节,帧`；缺项、多项或坏值都返回 `None`。
#[cfg_attr(not(debug_assertions), allow(dead_code))]
fn parse_media_budget(raw: &str) -> Option<crate::media::MediaBudget> {
    let mut parts = raw.split(',');
    let mut field = || parts.next()?.trim().parse::<u64>().ok();
    let source = field()?;
    let pixels = field()?;
    let decoded = field()?;
    let frames = u32::try_from(field()?).ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(crate::media::MediaBudget::new(
        source, pixels, decoded, frames,
    ))
}

/// 验证用预览加载延迟：只有 debug 构建且显式设置
/// `ALINE_M4_PREVIEW_DELAY_MS` 时才放慢后台读取，用于旧结果拒绝取证；
/// 生产构建恒为 `None`（fail-closed）。
#[cfg(debug_assertions)]
fn preview_load_delay_from_env() -> Option<std::time::Duration> {
    let millis = std::env::var("ALINE_M4_PREVIEW_DELAY_MS")
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    (millis > 0).then(|| std::time::Duration::from_millis(millis.min(60_000)))
}

/// 发布构建永不延迟预览加载。
#[cfg(not(debug_assertions))]
fn preview_load_delay_from_env() -> Option<std::time::Duration> {
    None
}

/// 窗口层保存宿主状态；只记录阶段与等待句柄，不复制文档队列。
#[derive(Clone, Debug)]
enum SaveHost {
    /// 当前没有显式保存请求。
    Idle,
    /// 组合期内等待平台自然结束；句柄用于取消或结算。
    Waiting(WaitHandle),
    /// 目标选择器尚未打开；组合自然结束前仅保存后续意图。
    WaitingTarget {
        handle: WaitHandle,
        request: TargetRequest,
    },
    /// 平台已结束组合，等待窗口延后回调消费选择器资格。
    ReadyTarget(TargetRequest),
    /// 原生位置选择器在途，回执只能由同一请求消费。
    ChoosingTarget(TargetRequest),
    /// 已完成冻结并交给后台执行，等待结算回执；只有原身份的回执可结算。
    Running {
        owner: SessionOwner,
        automatic: bool,
    },
}

/// 位置选择请求只持实例身份与种类；不复制当前文本或组合状态。
#[derive(Clone, Debug)]
struct TargetRequest {
    document: DocumentId,
    kind: WriteKind,
    token: Rc<()>,
}

impl TargetRequest {
    fn matches(&self, other: &Self) -> bool {
        self.document == other.document && Rc::ptr_eq(&self.token, &other.token)
    }
}

/// 标签栏单个标签的展示快照；不借用文档或会话。
///
/// 名称取文件名，未命名或无文档的 Markdown 标签为 `None`，由渲染层显示
/// 本地化占位；完整路径用于同名区分与无障碍名称。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct TabView {
    id: TabId,
    name: Option<String>,
    path: Option<PathBuf>,
    modified: bool,
    active: bool,
}

impl TabView {
    /// 稳定标签 ID。
    pub(super) const fn id(&self) -> TabId {
        self.id
    }

    /// 文件名；无路径时为 `None`。
    pub(super) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// 完整路径；无路径时为 `None`。
    pub(super) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// 是否有未保存编辑。
    pub(super) const fn modified(&self) -> bool {
        self.modified
    }

    /// 是否为活动标签。
    pub(super) const fn active(&self) -> bool {
        self.active
    }
}

/// 无 GPUI 的窗口协调规则；会话继续独占文档与请求资格。
pub(super) struct NativeOpenCoordinator {
    /// 宿主分配的稳定窗口编号；身份路由按它区分窗口。
    window: WindowId,
    /// 本窗口活动 Markdown 标签的会话身份；写盘/外改/恢复回执按它判定归属。
    ///
    /// 只在标签切换、新建与关闭的同一方法内与 `tabs`/`sessions` 一起更新；
    /// 空窗口保留最后一次身份，此时按身份找不到会话，所有入口都安全空转。
    owner: SessionOwner,
    /// 按身份寻址的正文与文档级任务槽；单标签阶段只含本窗口的会话。
    sessions: MarkdownSessions,
    /// 本窗口的标签顺序与活动项；活动标签身份同时写入 `owner`。
    tabs: WindowTabs,
    /// “打开/新建”为避开已有文档而新建的空标签应回退到的原标签。
    ///
    /// 只在这些入口内被设置；打开被取消或失败时消费，成功采纳后清空。
    open_return_tab: Option<TabId>,
    /// 新建标签使用的打开预算；首标签与后续标签共用。
    limits: ReadonlyOpenLimits,
    reading: bool,
    queued: Option<ReadonlyOpenJob>,
    refreshing: bool,
    queued_refresh: Option<edit_actions::ReaderRefresh>,
    save_host: SaveHost,
    external_checking: bool,
    /// 冲突后待补检查的身份；窗口按它发起静默检查，不落到别的文档。
    pending_external_refresh: Option<SessionOwner>,
    feedback: Option<&'static str>,
    return_focus: bool,
    closed: bool,
    /// 启动恢复面板的纯状态；渲染与任务派生由窗口负责。
    panel: RecoveryPanelState,
    /// 生产恢复存储与临时根；仅在配置成功时存在。
    recovery_store: Option<RecoveryStore>,
    recovery_temp_root: Option<TempRoot>,
    /// 窗口级恢复配置；新建标签的会话必须继承，否则该标签的文档永不产生恢复副本。
    recovery_config: Option<RecoveryConfig>,
    /// 应用设置发布的图片目录快照，创建新标签时继承。
    image_settings: ImageSettings,
    /// 生效的大文档阈值（字节）；由设置发布方写入，影响后续打开的初始视图。
    large_document_source_threshold: usize,
    /// 非活动标签关闭后待退役的恢复谱系；由 `take_retired` 与活动会话一并交出。
    retired_closed_recoveries: Vec<RecoveryCloseJob>,
    /// 非活动标签关闭后待清理的资源目录。
    retired_closed_cleanups: Vec<ResourceCleanupJob>,
    /// 正在进行的关闭序列；同一时刻至多一个。
    close_flow: Option<CloseFlowHost>,
    /// 已路由到本窗口、等待串行打开的路径；前一条读取结算后再取下一条。
    pending_open_paths: VecDeque<PathBuf>,
    /// 后台读取完成前保留文件目标，供其它窗口检查打开和保存冲突。
    read_target: Option<PathBuf>,
}

/// 一次关闭序列的宿主状态：状态机、当前询问与挂起的保存步骤。
struct CloseFlowHost {
    flow: CloseFlow,
    prompt: Option<ClosePromptInfo>,
    pending_save: Option<CloseSavePending>,
}

/// 关闭序列完成后的窗口归属。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CloseFlowFinish {
    /// 整窗范围：会话结算，窗口由调用方销毁。
    CloseWindow,
    /// 退出范围：窗口留给平台退出统一收尾，不提前标记关闭。
    QuitApplication,
    /// 当前/其他/全部：只恢复焦点与计时。
    Restore,
}

/// 关闭询问展示所需的标签身份；不复制正文或修改状态。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ClosePromptInfo {
    tab: TabId,
    name: Option<String>,
    path: Option<PathBuf>,
}

impl ClosePromptInfo {
    pub(super) const fn tab(&self) -> TabId {
        self.tab
    }

    pub(super) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub(super) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

/// 关闭序列的保存步骤；`started` 区分“等待保存宿主空闲”与“已交给写盘”。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CloseSavePending {
    tab: TabId,
    owner: SessionOwner,
    started: bool,
}

/// 关闭序列中已实际释放的标签；活动项供窗口清理输入与视图。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ClosedTab {
    tab: TabId,
    was_active: bool,
}

impl ClosedTab {
    pub(super) const fn tab(&self) -> TabId {
        self.tab
    }

    pub(super) const fn was_active(&self) -> bool {
        self.was_active
    }
}

/// 关闭序列推进后的宿主动作。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) enum CloseFlowAction {
    /// 等待用户在关闭询问中选择。
    Prompt,
    /// 请窗口为该标签发起保存；保存结算后回传 `close_flow_save_result`。
    Save { tab: TabId, owner: SessionOwner },
    /// 等待未结算写入或组合输入结束后重新推进。
    Wait,
    /// 全部目标处理完毕。
    Finished(CloseFinished),
    /// 序列被取消或保存问题停止。
    Stopped(CloseStopped),
    /// 无关闭序列或本次没有推进。
    #[default]
    None,
}

/// 一次推进的累计结果：已关闭标签按发生顺序排列。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct CloseFlowProgress {
    closed: Vec<ClosedTab>,
    action: CloseFlowAction,
}

impl CloseFlowProgress {
    pub(super) fn closed(&self) -> &[ClosedTab] {
        &self.closed
    }

    pub(super) const fn action(&self) -> &CloseFlowAction {
        &self.action
    }
}

/// 关闭序列推进时收集的取证包；正常启动为空，不改变任何文档行为。
#[derive(Default)]
struct CloseEvidenceBatch {
    readonly: Vec<readonly_evidence::ClosedEvidence>,
    m2: Vec<m2_evidence::FinishPacket>,
}

/// 在标签释放前抓取活动文档的证据；只为显式启用的取证器收集一次。
struct CloseEvidenceCapture<'a> {
    active: Option<TabId>,
    readonly: Option<readonly_evidence::SharedEvidence>,
    m2: Option<&'a mut m2_evidence::M2Evidence>,
    readonly_closed: bool,
    m2_closed: bool,
    batch: CloseEvidenceBatch,
}

impl<'a> CloseEvidenceCapture<'a> {
    fn new(
        active: Option<TabId>,
        readonly: Option<readonly_evidence::SharedEvidence>,
        m2: Option<&'a mut m2_evidence::M2Evidence>,
    ) -> Self {
        Self {
            active,
            readonly,
            m2,
            readonly_closed: false,
            m2_closed: false,
            batch: CloseEvidenceBatch::default(),
        }
    }

    /// 只有活动文档持有取证上下文；关闭其它标签不写证据。
    fn before_close(&mut self, tab: TabId, document: &ReadonlyDocument) {
        if Some(tab) != self.active {
            return;
        }
        if let Some(readonly) = &self.readonly
            && !self.readonly_closed
        {
            match readonly.borrow_mut().closing(document) {
                Ok(packet) => {
                    self.batch.readonly.push(packet);
                    self.readonly_closed = true;
                }
                Err(error) => eprintln!("m1-readonly-evidence close failed: {error}"),
            }
        }
        if let Some(m2) = self.m2.as_deref_mut()
            && !self.m2_closed
        {
            self.batch.m2.push(m2.closing(document));
            self.m2_closed = true;
        }
    }

    fn take_batch(&mut self) -> CloseEvidenceBatch {
        std::mem::take(&mut self.batch)
    }
}

/// 关闭序列的一次宿主推进；保存结算与询问选择也走同一取证入口。
enum CloseFlowStep {
    Advance,
    Resolve(CloseChoice),
    SaveResult {
        owner: SessionOwner,
        outcome: SaveOutcome,
    },
}

/// 外改检查结算后窗口应执行的副作用；反馈键已选定。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ExternalHostOutcome {
    pub(super) feedback: Option<&'static str>,
    pub(super) refresh: bool,
    pub(super) start_save: bool,
}

/// 保存结算结果；反馈键已按手工/自动入口选定。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SaveSettlement {
    /// 自动保存成功静默；失败/冲突/不确定保留既有反馈键。
    pub(super) feedback: Option<&'static str>,
    /// 写盘结算分类；迟到或外来回执为 `None`。关闭序列据此推进。
    pub(super) result: Option<SaveResult>,
}

/// 保存入口派生给窗口的下一步；目标对话框与迁移任务都由窗口装配。
#[allow(clippy::large_enum_variant)]
pub(super) enum SaveIntent {
    /// 后台执行一次写盘。
    Save(SaveJob),
    /// 后台执行一次图片迁移，完成后交回协调器复验。
    Migrate(ResourceMigrationJob),
    /// 打开系统保存位置选择器。
    ChooseTarget(WriteKind),
}

/// 冲突面板展示数据：状态、保存基线、当前编辑、磁盘文本（不可读时为 None）。
type ConflictPanelData = (ExternalDiskState, Arc<str>, Arc<str>, Option<Arc<str>>);

/// 滚轮增量换算为预览平移；行增量按固定行高折算为逻辑像素。
///
/// 预览不把滚轮当缩放手势（UI §9）：只平移，方向与系统滚动一致。
fn preview_scroll_delta(delta: gpui::ScrollDelta) -> (f32, f32) {
    const LINE_HEIGHT: f32 = 20.0;
    match delta {
        gpui::ScrollDelta::Pixels(point) => (f32::from(point.x), f32::from(point.y)),
        gpui::ScrollDelta::Lines(point) => (point.x * LINE_HEIGHT, point.y * LINE_HEIGHT),
    }
}

/// 预览工具条上的可执行控件。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PreviewControl {
    /// 适应窗口。
    Fit,
    /// 1:1 实际尺寸。
    ActualSize,
    /// 放大一档。
    ZoomIn,
    /// 缩小一档。
    ZoomOut,
    /// 失败后重试。
    Retry,
    /// 关闭预览。
    Close,
}

/// 打开选择结果的去向。
pub(super) enum DialogOutcome {
    /// 只读 Markdown 读取任务。
    Read(ReadonlyOpenJob),
    /// 图片预览请求；打开意图已取消，文档会话保持原状。
    Preview(PathBuf),
    /// 取消、拒绝或旧请求；无任务。
    Rejected,
}

impl NativeOpenCoordinator {
    /// 建立窗口的首个空 Markdown 标签；身份由窗口编号与首个标签编号组成。
    pub(super) fn new(window: WindowId, limits: ReadonlyOpenLimits) -> Self {
        let (tabs, _, owner) = WindowTabs::with_first_markdown(window);
        let mut sessions = MarkdownSessions::new();
        // 首标签身份唯一，插入不可能失败；若失败也不伪造会话，按空窗口运行。
        let _ = sessions.insert(owner, ReadonlySession::new(limits));
        Self {
            window,
            owner,
            sessions,
            tabs,
            open_return_tab: None,
            limits,
            reading: false,
            queued: None,
            refreshing: false,
            queued_refresh: None,
            save_host: SaveHost::Idle,
            external_checking: false,
            pending_external_refresh: None,
            feedback: None,
            return_focus: false,
            closed: false,
            panel: RecoveryPanelState::default(),
            recovery_store: None,
            recovery_temp_root: None,
            recovery_config: None,
            image_settings: ImageSettings::default(),
            large_document_source_threshold: readonly_layout::default_source_threshold(),
            retired_closed_recoveries: Vec::new(),
            retired_closed_cleanups: Vec::new(),
            close_flow: None,
            pending_open_paths: VecDeque::new(),
            read_target: None,
        }
    }

    /// 测试用协调器：合成窗口身份，不参与宿主分配。
    #[cfg(test)]
    pub(super) fn for_test(limits: ReadonlyOpenLimits) -> Self {
        Self::new(WindowId::from_value(0), limits)
    }

    /// 本窗口的宿主编号。
    pub(super) const fn window(&self) -> WindowId {
        self.window
    }

    /// 提示条写入口：只承载横幅类提示。
    ///
    /// 操作结果类提示由窗口侧写入口分流到底部浮层，不进本槽；误写会在
    /// 调试构建里直接失败，避免同一结果既不出现在浮层又占住横幅。
    pub(super) fn set_feedback(&mut self, key: &'static str) {
        debug_assert_eq!(
            toast::carrier(key),
            toast::Carrier::Banner,
            "结果类提示必须走窗口侧 publish_feedback"
        );
        self.feedback = Some(key);
    }

    /// 提示条写入口：可空键；`None` 表示清掉当前条目。
    pub(super) fn set_feedback_opt(&mut self, key: Option<&'static str>) {
        match key {
            Some(key) => self.set_feedback(key),
            None => self.clear_feedback(),
        }
    }

    /// 清掉提示条当前条目；浮层按到期时间自行消失，不在此清除。
    pub(super) fn clear_feedback(&mut self) {
        self.feedback = None;
    }

    /// 追加一批待打开路径；同一批保持输入顺序。
    pub(super) fn queue_open_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.pending_open_paths.extend(paths);
    }

    /// 取下一条待打开路径。
    pub(super) fn next_pending_open(&mut self) -> Option<PathBuf> {
        self.pending_open_paths.pop_front()
    }

    /// 把未能立即打开的一条放回队首，后续输入仍按原顺序等待。
    pub(super) fn requeue_pending_open(&mut self, path: PathBuf) {
        self.pending_open_paths.push_front(path);
    }

    /// 排队中或正在读取的文档路径。
    pub(super) fn pending_read_targets(&self) -> impl Iterator<Item = &Path> {
        self.read_target
            .iter()
            .chain(&self.pending_open_paths)
            .map(PathBuf::as_path)
    }

    /// 按标签顺序列出有实体路径的已打开文档；空标签与未命名文档跳过。
    ///
    /// 图片标签按其路径参与同一身份比较；`resolve_target` 负责把符号链接与
    /// 硬链接归并到同一文件身份。
    pub(super) fn open_documents(&self) -> Vec<(TabId, PathBuf)> {
        self.tabs
            .entries()
            .filter_map(|entry| {
                let path = match entry.image_path() {
                    Some(image) => image.to_path_buf(),
                    None => {
                        let owner = entry.owner()?;
                        let path = self
                            .sessions
                            .session(owner)?
                            .document()?
                            .path()
                            .to_path_buf();
                        if path.as_os_str().is_empty() {
                            return None;
                        }
                        path
                    }
                };
                Some((entry.id(), path))
            })
            .collect()
    }

    /// 当前窗口各文档尚未完成的首次保存或另存为。
    pub(super) fn pending_save_targets(&self) -> impl Iterator<Item = &Path> {
        self.sessions.owners().filter_map(|owner| {
            self.sessions
                .session(owner)?
                .document()?
                .association_target()
        })
    }

    fn save_target_taken(&self, key: &crate::document::TargetKey, exclude: Option<TabId>) -> bool {
        let matches = |path: &Path| {
            crate::document::resolve_target(path).is_ok_and(|target| target.key() == key)
        };
        self.open_documents()
            .iter()
            .any(|(tab, path)| Some(*tab) != exclude && matches(path))
            || self.pending_save_targets().any(matches)
            || self.pending_read_targets().any(matches)
    }

    /// 标签数量；空窗口为 0。
    pub(super) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// 活动标签；空窗口为 `None`。
    pub(super) fn active_tab(&self) -> Option<TabId> {
        self.tabs.active()
    }

    /// 按界面顺序生成标签栏快照：名称、路径、修改标识与活动项。
    ///
    /// 名称取文件名；未命名、无文档或空标签的 Markdown 标签为 `None`，由
    /// 渲染层显示占位。修改标识只读取该标签自己的会话，不落到活动文档。
    pub(super) fn tab_views(&mut self) -> Vec<TabView> {
        let active = self.tabs.active();
        let entries: Vec<(TabId, Option<SessionOwner>, Option<PathBuf>)> = self
            .tabs
            .entries()
            .map(|entry| {
                (
                    entry.id(),
                    entry.owner(),
                    entry.image_path().map(Path::to_path_buf),
                )
            })
            .collect();
        entries
            .into_iter()
            .map(|(id, owner, image_path)| {
                let path = match (owner, image_path) {
                    (_, Some(image)) => Some(image),
                    (Some(owner), None) => self
                        .sessions
                        .session(owner)
                        .and_then(|session| session.document())
                        .map(|document| document.path().to_path_buf())
                        .filter(|path| !path.as_os_str().is_empty()),
                    (None, None) => None,
                };
                let name = path
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned());
                let modified = owner.is_some_and(|owner| {
                    self.sessions
                        .session_mut(owner)
                        .and_then(|session| session.document_mut())
                        .is_some_and(ReadonlyDocument::tab_modified)
                });
                TabView {
                    id,
                    name,
                    path,
                    modified,
                    active: active == Some(id),
                }
            })
            .collect()
    }

    /// 关闭未激活标签的最后一步；调用方已确认可以关闭。
    fn finish_inactive_close(&mut self, id: TabId) -> bool {
        if self.open_return_tab == Some(id) {
            self.open_return_tab = None;
        }
        if self.tabs.close(id).is_none() {
            return false;
        }
        self.clear_feedback();
        true
    }

    /// 为新标签建立会话，继承有效的图片目录、恢复配置和临时根。
    ///
    /// 恢复运行时只在窗口构造时装配一次；若新标签不继承配置，其文档永不布防
    /// 恢复，关闭后也没有谱系可退役。新会话尚无文档，配置注入不可能被拒绝。
    fn new_tab_session(&self) -> ReadonlySession {
        let mut session = ReadonlySession::new(self.limits);
        if let Some(config) = self.recovery_config.clone() {
            let _ = session.configure_recovery(Some(config));
        }
        session.configure_temp_root(self.recovery_temp_root.clone());
        let configured = session.configure_image_settings(self.image_settings.clone());
        debug_assert!(configured.is_ok());
        session
    }

    /// 新建空 Markdown 标签并激活；在途打开或标签选择中拒绝。
    ///
    /// 标签、会话与活动身份在同一方法内一起更新，避免回执投到未插会话的新标签。
    pub(super) fn open_tab(&mut self) -> Option<SessionOwner> {
        if let Some(key) = self.tab_change_blocker() {
            self.set_feedback(key);
            return None;
        }
        let (tab, owner) = match self.tabs.open_markdown() {
            Ok(opened) => opened,
            Err(_) => {
                self.set_feedback("document.tab_busy");
                return None;
            }
        };
        if self.sessions.insert(owner, self.new_tab_session()).is_err() {
            // 身份由标签宿主单调分配，正常路径不可达；仍回滚标签以保持“标签必有会话”。
            let _ = self.tabs.close(tab);
            self.set_feedback("document.tab_busy");
            return None;
        }
        self.owner = owner;
        self.clear_feedback();
        Some(owner)
    }

    /// 激活现存标签；未知 ID 或在途打开时返回 `false` 且不改活动项。
    ///
    /// 图片标签没有文档会话：激活只换活动项，`owner` 仍指向最后的文档标签，
    /// 使后台保存与恢复回执继续落到原文档。
    pub(super) fn activate_tab(&mut self, id: TabId) -> bool {
        if self.tabs.active() == Some(id) {
            return true;
        }
        let Some(entry) = self.tabs.entry(id) else {
            return false;
        };
        let owner = entry.owner();
        if let Some(key) = self.tab_change_blocker() {
            self.set_feedback(key);
            return false;
        }
        if !self.tabs.activate(id) {
            return false;
        }
        if let Some(owner) = owner {
            self.owner = owner;
        }
        self.clear_feedback();
        true
    }

    /// 关闭序列内部激活目标标签：绕过用户动作的切换拦截。
    ///
    /// 保存意图仍按活动文档实现，序列在发起保存前必须先激活目标；调用方
    /// 负责确认输入已结算，避免 `show_active_tab` 清掉待发布键入。
    pub(super) fn force_activate_tab(&mut self, id: TabId) -> bool {
        let Some(entry) = self.tabs.entry(id) else {
            return false;
        };
        if entry.kind() != TabKind::Document {
            return false;
        }
        let Some(owner) = entry.owner() else {
            return false;
        };
        if self.tabs.active() != Some(id) && !self.tabs.activate(id) {
            return false;
        }
        self.owner = owner;
        true
    }

    /// 保存宿主是否空闲；关闭序列据此重试挂起的保存步骤。
    pub(super) fn save_host_idle(&self) -> bool {
        matches!(self.save_host, SaveHost::Idle)
    }

    /// 打开或定位图片标签；同路径复用原标签并切为活动。
    ///
    /// 返回 `None` 表示标签变更被拒绝（在途打开、组合或保存），反馈已选定。
    pub(super) fn open_image_tab(&mut self, path: PathBuf) -> Option<TabId> {
        if let Some(key) = self.tab_change_blocker() {
            self.set_feedback(key);
            return None;
        }
        let tab = match self.tabs.open_image(path) {
            Ok(tab) => tab,
            Err(_) => {
                self.set_feedback("document.tab_busy");
                return None;
            }
        };
        self.clear_feedback();
        Some(tab)
    }

    /// 标签内容类别；未知 ID 为 `None`。
    pub(super) fn tab_kind(&self, id: TabId) -> Option<TabKind> {
        self.tabs.entry(id).map(TabEntry::kind)
    }

    /// 关闭序列读取的标签状态；未知 ID 为 `None`。
    ///
    /// 图片标签没有草稿与恢复材料，总是干净；空 Markdown 标签没有可结算
    /// 内容。文档标签先看组合输入（等待结束，不弹询问），再交给会话统一
    /// 的关闭判定。活动标签的窗口级输入由窗口层另行叠加。
    pub(super) fn tab_condition_at(&mut self, id: TabId) -> Option<TabCondition> {
        let entry = self.tabs.entry(id)?;
        if entry.kind() == TabKind::Image {
            return Some(TabCondition::Clean);
        }
        let Some(owner) = entry.owner() else {
            return Some(TabCondition::Clean);
        };
        let Some(session) = self.sessions.session_mut(owner) else {
            // 标签必有会话；异常缺失按干净处理，避免关闭序列被查不到的条目卡住。
            return Some(TabCondition::Clean);
        };
        let Some(document) = session.document_mut() else {
            return Some(TabCondition::Clean);
        };
        if document.core().composition().is_some() {
            return Some(TabCondition::Composing);
        }
        Some(match document.close_status() {
            CloseStatus::Waiting => TabCondition::Unsettled,
            CloseStatus::NeedsDecision => TabCondition::NeedsDecision,
            CloseStatus::Ready => TabCondition::Clean,
        })
    }

    /// 图片标签的路径；Markdown 标签或未知 ID 为 `None`。
    pub(super) fn image_tab_path(&self, id: TabId) -> Option<&Path> {
        self.tabs.entry(id).and_then(TabEntry::image_path)
    }

    /// 标签是否仍然存在。
    pub(super) fn has_tab(&self, id: TabId) -> bool {
        self.tabs.entry(id).is_some()
    }

    /// 关闭活动标签；正文必须已由关闭流程结算，空标签直接移除。
    ///
    /// 关闭最后一个标签后窗口保留旧身份但不含会话，按空窗口渲染。
    pub(super) fn close_tab(&mut self, id: TabId) -> bool {
        if self.tabs.active() != Some(id) {
            return false;
        }
        let Some(entry) = self.tabs.entry(id) else {
            return false;
        };
        let owner = entry.owner();
        // 图片标签没有会话可结算，关闭不需要保存；文档标签必须已由关闭流程释放。
        if owner.is_some() && self.session().and_then(ReadonlySession::document).is_some() {
            return false;
        }
        let Some(outcome) = self.tabs.close(id) else {
            return false;
        };
        if let Some(owner) = owner {
            let removed = self.sessions.remove(owner);
            debug_assert!(removed.is_some(), "已打开的 Markdown 标签必有会话");
        }
        if let Some(next) = outcome
            .active()
            .and_then(|tab| self.tabs.entry(tab))
            .and_then(TabEntry::owner)
        {
            self.owner = next;
        }
        true
    }

    /// 活动标签在会话已释放后的最后一步；更新活动身份与新活动标签。
    fn finish_active_close(&mut self, id: TabId) -> bool {
        if self.tabs.active() != Some(id) {
            return false;
        }
        let Some(entry) = self.tabs.entry(id) else {
            return false;
        };
        let owner = entry.owner();
        if owner.is_some_and(|owner| self.sessions.session(owner).is_some()) {
            return false;
        }
        let Some(outcome) = self.tabs.close(id) else {
            return false;
        };
        if let Some(next) = outcome
            .active()
            .and_then(|tab| self.tabs.entry(tab))
            .and_then(TabEntry::owner)
        {
            self.owner = next;
        }
        true
    }

    /// 开始一次关闭序列；已有序列或窗口已结算时拒绝。
    ///
    /// 目标顺序在开始时按当前标签顺序固定；后续标签增删通过条件重读体现，
    /// 不在中途改写目标集合。
    pub(super) fn begin_close_flow(&mut self, scope: CloseScope, requested: Option<TabId>) -> bool {
        if self.close_flow.is_some() || self.closed {
            return false;
        }
        let tabs: Vec<CloseTab> = self
            .tabs
            .entries()
            .map(|entry| {
                let kind = match entry.kind() {
                    TabKind::Document => CloseTabKind::Document,
                    TabKind::Image => CloseTabKind::Image,
                };
                CloseTab::new(entry.id(), kind)
            })
            .collect();
        let flow = CloseFlow::start_on(scope, &tabs, self.tabs.active(), requested);
        self.close_flow = Some(CloseFlowHost {
            flow,
            prompt: None,
            pending_save: None,
        });
        true
    }

    /// 是否有正在进行的关闭序列。
    pub(super) fn close_flow_active(&self) -> bool {
        self.close_flow.is_some()
    }

    /// 关闭序列完成后的窗口归属；退出范围不提前结算窗口会话。
    pub(super) fn finish_close_flow_scope(&mut self, scope: CloseScope) -> CloseFlowFinish {
        match scope {
            CloseScope::Quit => CloseFlowFinish::QuitApplication,
            CloseScope::Window => {
                self.mark_window_closed();
                CloseFlowFinish::CloseWindow
            }
            CloseScope::Current | CloseScope::Others | CloseScope::All => CloseFlowFinish::Restore,
        }
    }

    /// 当前关闭询问；无询问时为 `None`。
    pub(super) fn close_flow_prompt(&self) -> Option<&ClosePromptInfo> {
        self.close_flow
            .as_ref()
            .and_then(|host| host.prompt.as_ref())
    }

    /// 平台已释放窗口时的收尾：不再询问或启动保存。
    ///
    /// 干净文档可安全退役恢复材料；脏或在途文档原样保留，由下次启动按恢复
    /// 记录认领，绝不因退出通知丢失未确认内容。
    pub(super) fn finalize_release(&mut self) {
        if self.closed {
            return;
        }
        self.close_flow = None;
        let owners: Vec<SessionOwner> = self.sessions.owners().collect();
        for owner in owners {
            let Some(session) = self.sessions.session_mut(owner) else {
                continue;
            };
            let Some(document) = session.document_mut() else {
                continue;
            };
            if document.close_status() == CloseStatus::Ready {
                let _ = session.close_document_with(|_| ());
            }
        }
        self.closed = true;
    }

    /// 推进关闭序列，直到需要用户选择、保存、等待或结束。
    ///
    /// `active_input_busy` 是窗口级输入屏障：有未结算键入或组合输入时不读取
    /// 条件也不切换活动标签，直接返回 `Wait`，避免丢弃输入。
    pub(super) fn advance_close_flow(
        &mut self,
        active_input_busy: bool,
        before_close: impl FnMut(TabId, &ReadonlyDocument),
    ) -> CloseFlowProgress {
        if self.close_flow.is_none() {
            return CloseFlowProgress::default();
        }
        if self
            .close_flow
            .as_ref()
            .is_some_and(|host| host.prompt.is_some())
        {
            return CloseFlowProgress {
                closed: Vec::new(),
                action: CloseFlowAction::Prompt,
            };
        }
        self.drive_close_flow(None, active_input_busy, before_close)
    }

    /// 提交关闭询问中的选择；无询问时返回 `None`。
    pub(super) fn resolve_close_flow(
        &mut self,
        choice: CloseChoice,
        active_input_busy: bool,
        before_close: impl FnMut(TabId, &ReadonlyDocument),
    ) -> Option<CloseFlowProgress> {
        let host = self.close_flow.as_mut()?;
        let prompt = host.prompt.take()?;
        let step = host.flow.resolve(prompt.tab(), choice);
        Some(self.drive_close_flow(Some(step), active_input_busy, before_close))
    }

    /// 回传关闭保存步骤的真实结算结果。
    ///
    /// 仅接受当前挂起保存的同一会话；迟到或重复回执返回 `None` 且不改状态。
    pub(super) fn close_flow_save_result(
        &mut self,
        owner: SessionOwner,
        outcome: SaveOutcome,
        active_input_busy: bool,
        before_close: impl FnMut(TabId, &ReadonlyDocument),
    ) -> Option<CloseFlowProgress> {
        let host = self.close_flow.as_mut()?;
        let pending = host.pending_save?;
        if pending.owner != owner {
            return None;
        }
        host.pending_save = None;
        let step = host.flow.saved(pending.tab, outcome);
        Some(self.drive_close_flow(Some(step), active_input_busy, before_close))
    }

    /// 关闭序列停止后的状态收尾：切回停止焦点标签，再落下停止原因反馈。
    ///
    /// `activate_tab` 会清空旧反馈；若先写反馈再切换，保存失败等提示会被
    /// 立刻抹掉。这里固定顺序，保证停止原因出现在最终活动标签上。
    pub(super) fn settle_close_flow_stop(&mut self, stopped: &CloseStopped) {
        if let Some(tab) = stopped.focus()
            && self.active_tab() != Some(tab)
        {
            let _ = self.activate_tab(tab);
        }
        self.set_feedback_opt(save_stop_feedback(stopped.reason()));
    }

    /// 标记挂起的关闭保存已交给写盘；选择目标等阶段仍为未开始。
    pub(super) fn mark_close_flow_save_started(&mut self, owner: SessionOwner) -> bool {
        let Some(host) = self.close_flow.as_mut() else {
            return false;
        };
        let Some(pending) = host.pending_save.as_mut() else {
            return false;
        };
        if pending.owner != owner {
            return false;
        }
        pending.started = true;
        true
    }

    /// 挂起保存步骤的标签、会话与是否已开始。
    pub(super) fn close_flow_pending_save(&self) -> Option<(TabId, SessionOwner, bool)> {
        self.close_flow
            .as_ref()
            .and_then(|host| host.pending_save)
            .map(|pending| (pending.tab, pending.owner, pending.started))
    }

    /// 关闭保存期间收到新编辑：结算后重新询问，不直接丢弃。
    pub(super) fn close_flow_edited(&mut self, tab: TabId) {
        if let Some(host) = self.close_flow.as_mut() {
            host.flow.edited(tab);
        }
    }

    /// 按当前标签组装关闭询问；只读取名称与路径，不触碰文档正文。
    fn close_prompt_info(&self, id: TabId) -> ClosePromptInfo {
        let path = match self.tabs.entry(id) {
            Some(entry) if entry.kind() == TabKind::Image => {
                entry.image_path().map(Path::to_path_buf)
            }
            Some(entry) => entry
                .owner()
                .and_then(|owner| self.sessions.session(owner))
                .and_then(ReadonlySession::document)
                .map(|document| document.path().to_path_buf())
                .filter(|path| !path.as_os_str().is_empty()),
            None => None,
        };
        let name = path
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned());
        ClosePromptInfo {
            tab: id,
            name,
            path,
        }
    }

    /// 释放关闭序列指定的标签；`before_close` 在会话仍可读时回调。
    ///
    /// 与旧的非活动关闭不同，这里按序列决定放弃脏文档；仍在组合或在途写入
    /// 的文档拒绝释放并保持原状。
    fn release_close_tab(
        &mut self,
        id: TabId,
        before_close: &mut impl FnMut(TabId, &ReadonlyDocument),
    ) -> bool {
        let Some(entry) = self.tabs.entry(id) else {
            return false;
        };
        let kind = entry.kind();
        let active = self.tabs.active() == Some(id);
        if kind == TabKind::Image {
            return if active {
                self.close_tab(id)
            } else {
                self.finish_inactive_close(id)
            };
        }
        let Some(owner) = entry.owner() else {
            return false;
        };
        let Some(mut session) = self.sessions.remove(owner) else {
            return false;
        };
        let status = session.document_mut().map(ReadonlyDocument::close_status);
        let released = match status {
            None => true,
            Some(CloseStatus::Ready) => session
                .close_document_with(|document| before_close(id, document))
                .is_ok(),
            Some(CloseStatus::NeedsDecision) => session
                .discard_document_with(|document| before_close(id, document))
                .is_ok(),
            Some(CloseStatus::Waiting) => false,
        };
        if !released {
            let _ = self.sessions.insert(owner, session);
            return false;
        }
        self.retired_closed_recoveries
            .extend(session.take_retired_recoveries());
        self.retired_closed_cleanups
            .extend(session.take_retired_cleanups());
        if active {
            self.finish_active_close(id)
        } else {
            self.finish_inactive_close(id)
        }
    }

    /// 从指定步骤或当前目标开始驱动序列，直到产生外部动作。
    fn drive_close_flow(
        &mut self,
        initial: Option<CloseStep>,
        active_input_busy: bool,
        mut before_close: impl FnMut(TabId, &ReadonlyDocument),
    ) -> CloseFlowProgress {
        let mut progress = CloseFlowProgress::default();
        let mut initial = initial;
        loop {
            // 待处理步骤可能刚刚把序列标记为完成；先释放该标签，再取终结结果。
            if initial.is_none() {
                let terminal = self.close_flow.as_ref().and_then(|host| {
                    if let Some(finished) = host.flow.finished() {
                        Some(CloseFlowAction::Finished(finished.clone()))
                    } else {
                        host.flow.stopped().cloned().map(CloseFlowAction::Stopped)
                    }
                });
                if let Some(action) = terminal {
                    self.close_flow = None;
                    progress.action = action;
                    return progress;
                }
            }
            let step = match initial.take() {
                Some(step) => step,
                None => {
                    if active_input_busy {
                        progress.action = CloseFlowAction::Wait;
                        return progress;
                    }
                    let Some(tab) = self
                        .close_flow
                        .as_ref()
                        .and_then(|host| host.flow.current())
                    else {
                        progress.action = CloseFlowAction::None;
                        return progress;
                    };
                    let Some(condition) = self.tab_condition_at(tab) else {
                        progress.action = CloseFlowAction::Wait;
                        return progress;
                    };
                    let Some(host) = self.close_flow.as_mut() else {
                        progress.action = CloseFlowAction::None;
                        return progress;
                    };
                    host.flow.step(tab, condition)
                }
            };
            match step {
                CloseStep::Close(id) => {
                    let was_active = self.tabs.active() == Some(id);
                    if !self.release_close_tab(id, &mut before_close) {
                        progress.action = CloseFlowAction::Wait;
                        return progress;
                    }
                    progress.closed.push(ClosedTab {
                        tab: id,
                        was_active,
                    });
                }
                CloseStep::Decide(id) => {
                    let info = self.close_prompt_info(id);
                    if let Some(host) = self.close_flow.as_mut() {
                        host.prompt = Some(info);
                        progress.action = CloseFlowAction::Prompt;
                    }
                    return progress;
                }
                CloseStep::Save(id) => {
                    let owner = self.tabs.entry(id).and_then(TabEntry::owner);
                    let Some(owner) = owner else {
                        // 文档标签必有会话；异常缺失按保存失败停止，绝不静默关闭。
                        initial = self
                            .close_flow
                            .as_mut()
                            .map(|host| host.flow.saved(id, SaveOutcome::Failed));
                        continue;
                    };
                    if let Some(host) = self.close_flow.as_mut() {
                        host.pending_save = Some(CloseSavePending {
                            tab: id,
                            owner,
                            started: false,
                        });
                        progress.action = CloseFlowAction::Save { tab: id, owner };
                    }
                    return progress;
                }
                CloseStep::Wait(_) => {
                    progress.action = CloseFlowAction::Wait;
                    return progress;
                }
                CloseStep::Stopped(stopped) => {
                    self.close_flow = None;
                    progress.action = CloseFlowAction::Stopped(stopped);
                    return progress;
                }
                CloseStep::Ignored => {
                    progress.action = CloseFlowAction::None;
                    return progress;
                }
            }
        }
    }

    /// 活动文档的展示路径；无文档或未命名文档返回 `None`。
    pub(super) fn active_document_path(&self) -> Option<&Path> {
        self.session()
            .and_then(|session| session.document())
            .map(ReadonlyDocument::path)
            .filter(|path| !path.as_os_str().is_empty())
    }

    /// 取消当前标签的打开请求；请求不属于本标签时返回 `false`。
    pub(super) fn cancel_open(&mut self, request: &OpenRequestId) -> bool {
        self.session_mut()
            .is_some_and(|session| session.cancel_open(request))
    }

    /// 按展示路径定位本窗口已打开的文档；未打开或空路径返回 `None`。
    ///
    /// 同一文件的不同词法写法（相对别名、`.` 段、符号链接目录）按规范形式
    /// 合并；无法读取文件系统时退回逐字比较。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn owner_for_path(&self, path: &Path) -> Option<SessionOwner> {
        if path.as_os_str().is_empty() {
            return None;
        }
        let resolved = std::fs::canonicalize(path).ok();
        self.sessions.owners().find(|owner| {
            self.sessions
                .session(*owner)
                .and_then(|session| session.document())
                .is_some_and(|document| {
                    document.path() == path
                        || resolved.as_ref().is_some_and(|candidate| {
                            std::fs::canonicalize(document.path())
                                .is_ok_and(|stored| &stored == candidate)
                        })
                })
        })
    }

    /// 循环切换的目标标签；只有一个标签或空窗口返回 `None`。
    pub(super) fn adjacent_tab(&self, forward: bool) -> Option<TabId> {
        let ids: Vec<TabId> = self.tabs.entries().map(TabEntry::id).collect();
        if ids.len() < 2 {
            return None;
        }
        let active = self.tabs.active()?;
        let index = ids.iter().position(|id| *id == active)?;
        let next = if forward {
            (index + 1) % ids.len()
        } else {
            (index + ids.len() - 1) % ids.len()
        };
        ids.get(next).copied()
    }

    /// 为“打开/新建”准备承接标签：空窗口重建首标签，活动标签已有文档时
    /// 另建空标签并记录回退目标。
    ///
    /// 返回 `false` 表示标签变更被拒绝，反馈已选定，调用方不得开始选择。
    pub(super) fn prepare_open_target(&mut self) -> bool {
        let Some(previous) = self.tabs.active() else {
            return self.open_tab().is_some();
        };
        // 图片标签不能承接打开请求：先建临时 Markdown 标签，回退目标仍是原图。
        if self.active_is_image() {
            if self.open_tab().is_none() {
                return false;
            }
            self.open_return_tab = Some(previous);
            return true;
        }
        if self.session().and_then(ReadonlySession::document).is_none() {
            return true;
        }
        if self.open_tab().is_none() {
            return false;
        }
        self.open_return_tab = Some(previous);
        true
    }

    /// 本次打开是否落在专为它新建的标签中。
    pub(super) const fn open_in_new_tab(&self) -> bool {
        self.open_return_tab.is_some()
    }

    /// 打开未生效：移除专为它新建的空标签并返回原标签；返回恢复后的活动标签。
    ///
    /// 未记录回退目标或新标签已载入文档时不做任何改动。
    pub(super) fn revert_open_target(&mut self) -> Option<TabId> {
        let previous = self.open_return_tab.take()?;
        let active = self.tabs.active()?;
        if self.session().and_then(ReadonlySession::document).is_some() {
            return None;
        }
        if !self.close_tab(active) {
            return None;
        }
        // 回退是打开失败的一部分：直接换活动项，不再经过 `activate_tab`——
        // 它会被在途检查二次拦截，也会把刚写入的失败说明清空。
        if !self.tabs.activate(previous) {
            return None;
        }
        // 关闭临时标签可能先激活右邻居：按回退目标（图片则取最后的 Markdown
        // 标签）把 owner 校正回来，后台回执继续落到原文档。
        self.owner = self
            .tabs
            .entry(previous)
            .and_then(TabEntry::owner)
            .or_else(|| self.tabs.entries().filter_map(TabEntry::owner).last())
            .unwrap_or(self.owner);
        self.tabs.active()
    }

    /// 在途文档操作会按活动身份结算；此时禁止切换或新建标签。
    fn tab_change_blocker(&self) -> Option<&'static str> {
        // 关闭序列是窗口级单队列；询问或保存期间不得切换、新建或再打开标签。
        if self.close_flow.is_some() {
            return Some("document.tab_busy");
        }
        let composing = self
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| document.core().composition().is_some());
        if composing {
            return Some("document.composition_pending");
        }
        if self.reading || self.queued.is_some() || self.refreshing || self.queued_refresh.is_some()
        {
            return Some("document.tab_busy");
        }
        if matches!(
            self.save_host,
            SaveHost::Waiting(_)
                | SaveHost::WaitingTarget { .. }
                | SaveHost::ReadyTarget(_)
                | SaveHost::ChoosingTarget(_)
        ) {
            return Some("document.tab_busy");
        }
        None
    }

    /// 本窗口 Markdown 标签的会话身份。
    pub(super) const fn owner(&self) -> SessionOwner {
        self.owner
    }

    /// 设置发布方在有效配置变化时写入阈值；不改变已打开文档的当前视图。
    pub(super) fn set_large_document_source_threshold(&mut self, bytes: u64) {
        self.large_document_source_threshold = usize::try_from(bytes).unwrap_or(usize::MAX);
    }

    /// 将受检的设置快照发布到所有已建立的会话，并供后续新标签继承。
    fn publish_image_settings(&mut self, settings: ImageSettings) {
        let configured = self.sessions.configure_image_settings(&settings);
        if configured.is_ok() {
            self.image_settings = settings;
        }
        debug_assert!(configured.is_ok());
    }

    /// 活动标签是否为图片；图片标签没有文档会话。
    fn active_is_image(&self) -> bool {
        self.tabs
            .active()
            .and_then(|id| self.tabs.entry(id))
            .is_some_and(|entry| entry.kind() == TabKind::Image)
    }

    /// 活动标签是否承载可作用的 Markdown 文档；图片标签与空窗为否。
    ///
    /// 菜单、快捷键与工具栏共用这一判断，避免对错误文档执行命令。
    pub(super) fn has_active_document(&self) -> bool {
        self.session()
            .and_then(|session| session.document())
            .is_some()
    }

    /// 本标签的会话；活动标签是图片或身份未登记时为空。
    pub(super) fn session(&self) -> Option<&ReadonlySession> {
        if self.active_is_image() {
            return None;
        }
        self.session_at(self.owner)
    }

    /// 按身份借用会话；外来标签返回 `None`，不借用本窗口正文。
    pub(super) fn session_at(&self, owner: SessionOwner) -> Option<&ReadonlySession> {
        self.sessions.session(owner)
    }

    /// 仅供窗口层在原子采纳路径上执行恢复文档构造与准备。
    ///
    /// 活动标签是图片时没有可承接输入或打开的文档，返回 `None`；后台文档仍
    /// 按各自身份通过 [`Self::session_mut_at`] 结算。
    pub(super) fn session_mut(&mut self) -> Option<&mut ReadonlySession> {
        if self.active_is_image() {
            return None;
        }
        self.session_mut_at(self.owner)
    }

    /// 按身份可变借用会话；外来标签返回 `None`。
    pub(super) fn session_mut_at(&mut self, owner: SessionOwner) -> Option<&mut ReadonlySession> {
        self.sessions.session_mut(owner)
    }

    /// 测试用第二会话装配；生产多标签接线（3.1）由标签宿主分配身份。
    #[cfg(test)]
    pub(super) fn insert_session(&mut self, owner: SessionOwner, session: ReadonlySession) -> bool {
        self.sessions.insert(owner, session).is_ok()
    }

    pub(super) fn feedback_key(&self) -> Option<&'static str> {
        self.feedback
    }

    /// 取走打开失败后的回焦请求；窗口级路由已在同一窗口继续执行。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn take_focus_return(&mut self) -> bool {
        std::mem::take(&mut self.return_focus)
    }

    /// 请求保存活动文档；返回 Some(job) 时窗口负责后台执行。反馈已在内部设置。
    /// 活动标签便捷入口；窗口内部一律显式传身份，生产构建仅测试使用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn request_save(&mut self) -> Option<SaveJob> {
        self.request_save_at(self.owner)
    }

    /// 请求保存指定文档；返回 Some(job) 时窗口负责后台执行。
    pub(super) fn request_save_at(&mut self, owner: SessionOwner) -> Option<SaveJob> {
        if !matches!(self.save_host, SaveHost::Idle) {
            self.set_feedback("document.save_busy");
            return None;
        }
        let Some(document) = self
            .sessions
            .session_mut(owner)
            .and_then(|session| session.document_mut())
        else {
            self.set_feedback("document.save_unavailable");
            return None;
        };
        match document.request_save_command() {
            SaveCommand::Run(job) => {
                self.save_host = SaveHost::Running {
                    owner,
                    automatic: false,
                };
                // 成功进入执行即清除旧错误提示，避免过期反馈留在通知区。
                self.clear_feedback();
                Some(job)
            }
            SaveCommand::Wait(handle) => {
                self.save_host = SaveHost::Waiting(handle);
                self.set_feedback("document.save_waiting");
                None
            }
            SaveCommand::Rejected(rejection) => {
                self.set_feedback(save_rejection_key(rejection));
                None
            }
        }
    }

    /// 自动保存请求；任何拒绝都不写反馈，不进入 ED-01 等待。
    /// 活动标签便捷入口；窗口内部一律显式传身份，生产构建仅测试使用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn request_autosave(&mut self) -> Option<SaveJob> {
        self.request_autosave_at(self.owner)
    }

    /// 指定文档的自动保存请求；只读取该身份的会话与到期状态。
    pub(super) fn request_autosave_at(&mut self, owner: SessionOwner) -> Option<SaveJob> {
        if !matches!(self.save_host, SaveHost::Idle) {
            return None;
        }
        let document = self.sessions.session_mut(owner)?.document_mut()?;
        match document.request_save_command() {
            SaveCommand::Run(job) => {
                self.save_host = SaveHost::Running {
                    owner,
                    automatic: true,
                };
                // 与手工保存一致：进入执行即清除旧错误提示。
                self.clear_feedback();
                Some(job)
            }
            SaveCommand::Wait(handle) => {
                // 组合已在 poll 前排除；理论不可达，撤掉等待避免协调器卡死。
                let _ = document.cancel_save_wait(handle);
                None
            }
            SaveCommand::Rejected(_) => None,
        }
    }

    /// 全部会话中最早的自动保存到期时刻；无待办返回 None。
    ///
    /// 窗口每次只唤醒最早的一份，处理完再重查，避免后台标签的计时被
    /// 前台文档的保存或重布防覆盖。
    pub(super) fn autosave_deadline(&self) -> Option<(SessionOwner, u64)> {
        self.sessions
            .owners()
            .filter_map(|owner| {
                let deadline = self
                    .sessions
                    .session(owner)?
                    .document()?
                    .autosave_deadline()?;
                Some((owner, deadline))
            })
            .min_by_key(|(_, deadline)| *deadline)
    }

    /// 结算指定身份的自动保存计时；只读该会话的纯状态机。
    ///
    /// 到期即 `Fire` 会一次性消费计时；若窗口保存主机正被其他文档占用，
    /// 本次无法开始保存，必须为该身份重新布防，否则它要等到下一次编辑。
    pub(super) fn autosave_poll_at(
        &mut self,
        owner: SessionOwner,
        now_millis: u64,
    ) -> Option<AutosaveAction> {
        let host_idle = self.save_host_idle();
        let action = self
            .sessions
            .session_mut(owner)?
            .document_mut()?
            .autosave_poll(now_millis);
        if action == AutosaveAction::Fire && !host_idle {
            let document = self.sessions.session_mut(owner)?.document_mut()?;
            return Some(document.defer_autosave(now_millis));
        }
        Some(action)
    }

    /// 取消保存等待或首次关联复制；返回是否确实取消了。反馈已设置。
    pub(super) fn cancel_save_wait(&mut self) -> bool {
        if let SaveHost::WaitingTarget { handle, request } = &self.save_host {
            let handle = *handle;
            let document_id = request.document.clone();
            self.save_host = SaveHost::Idle;
            let result = self
                .session_mut()
                .and_then(|session| session.document_mut())
                .filter(|document| document.core().document_id() == &document_id)
                .map(|document| document.edit_core()?.request_cancel_wait(handle));
            self.set_feedback(if matches!(result, Some(Ok(()))) {
                "document.save_cancelled"
            } else {
                "document.save_failed"
            });
            return matches!(result, Some(Ok(())));
        }
        if matches!(self.save_host, SaveHost::ReadyTarget(_)) {
            self.save_host = SaveHost::Idle;
            self.set_feedback("document.save_cancelled");
            return true;
        }
        if matches!(self.save_host, SaveHost::Running { .. }) {
            // 迁移/关联写盘复用 `Running` 表达忙态；只有关联活动时可取消，
            // 普通保存仍在后台执行，取消菜单不得声称已取消。
            let Some(document) = self
                .session_mut()
                .and_then(|session| session.document_mut())
            else {
                return false;
            };
            if !document.association_active() {
                return false;
            }
            document.cancel_association();
            self.save_host = SaveHost::Idle;
            self.set_feedback("document.save_cancelled");
            return true;
        }
        let SaveHost::Waiting(handle) = self.save_host else {
            return false;
        };
        // 无论文档结算结果如何都回到 Idle：句柄已不可复用，避免宿主死锁。
        self.save_host = SaveHost::Idle;
        if let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
            && document.association_wait_matches(handle)
        {
            document.cancel_association();
            self.set_feedback("document.save_cancelled");
            return true;
        }
        let result = match self
            .session_mut()
            .and_then(|session| session.document_mut())
        {
            Some(document) => document.cancel_save_wait(handle),
            None => Err(SaveRejection::NoTarget),
        };
        match result {
            Ok(()) => {
                self.set_feedback("document.save_cancelled");
                true
            }
            Err(_) => {
                self.set_feedback("document.save_failed");
                false
            }
        }
    }

    /// 平台自然结束后按意图返回；关联等待可转入迁移任务。
    pub(super) fn finish_save_wait_intent(
        &mut self,
        outcome: PublicationOutcome,
        now_millis: u64,
    ) -> Option<SaveIntent> {
        if let SaveHost::WaitingTarget { handle, request } = &self.save_host {
            let handle = *handle;
            let request = request.clone();
            if self
                .session()
                .and_then(|session| session.document())
                .is_some_and(|document| {
                    document.core().document_id() == &request.document
                        && document.core().composition().is_some()
                })
            {
                return None;
            }
            let result = self
                .session_mut()
                .and_then(|session| session.document_mut())
                .filter(|document| document.core().document_id() == &request.document)
                .map(|document| {
                    document
                        .edit_core()?
                        .finish_publication(handle, outcome, now_millis)
                });
            if matches!(result, Some(Ok(_))) {
                let kind = request.kind;
                self.save_host = SaveHost::ReadyTarget(request);
                self.clear_feedback();
                return Some(SaveIntent::ChooseTarget(kind));
            }
            self.save_host = SaveHost::Idle;
            self.set_feedback("document.save_failed");
            return None;
        }
        let SaveHost::Waiting(handle) = self.save_host else {
            return None;
        };
        let association = match self
            .session_mut()
            .and_then(|session| session.document_mut())
        {
            Some(document) if document.association_wait_matches(handle) => {
                Some(document.finish_association_wait(handle, outcome, now_millis))
            }
            Some(_) => None,
            None => {
                self.save_host = SaveHost::Idle;
                self.set_feedback("document.save_failed");
                return None;
            }
        };
        if let Some(command) = association {
            return match command {
                // 关联等待已结束并转入迁移复制：与 Save 分支一致进入运行态，
                // 使复制阶段 `cancel_save_wait` 走 `association_active` 语义。
                AssociationCommand::Run(job) => {
                    self.save_host = SaveHost::Running {
                        owner: self.owner,
                        automatic: false,
                    };
                    self.clear_feedback();
                    Some(SaveIntent::Migrate(job))
                }
                AssociationCommand::Save(command) => self.apply_save_command(command),
                AssociationCommand::Wait(_) => {
                    self.save_host = SaveHost::Idle;
                    self.set_feedback("document.save_failed");
                    None
                }
                AssociationCommand::Rejected(rejection) => {
                    self.save_host = SaveHost::Idle;
                    self.set_feedback(save_rejection_key(rejection));
                    None
                }
            };
        }
        let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            self.save_host = SaveHost::Idle;
            self.set_feedback("document.save_failed");
            return None;
        };
        match document.finish_save_wait_command(handle, outcome, now_millis) {
            SaveCommand::Run(job) => {
                self.save_host = SaveHost::Running {
                    owner: self.owner,
                    automatic: false,
                };
                self.clear_feedback();
                Some(SaveIntent::Save(job))
            }
            // 自然结束后不可能再次进入等待；按内部失败落回空闲。
            SaveCommand::Wait(_) => {
                self.save_host = SaveHost::Idle;
                self.set_feedback("document.save_failed");
                None
            }
            SaveCommand::Rejected(rejection) => {
                self.save_host = SaveHost::Idle;
                self.set_feedback(save_rejection_key(rejection));
                None
            }
        }
    }

    /// 回执是否属于本窗口仍在的标签；已关闭标签的迟到结果一律丢弃。
    fn owns(&self, owner: SessionOwner) -> bool {
        self.sessions.session(owner).is_some()
    }

    /// 保存结算结果；反馈键已按手工/自动入口选定。
    pub(super) fn settle_save(
        &mut self,
        owner: SessionOwner,
        completion: WriteCompletion,
    ) -> SaveSettlement {
        if !self.owns(owner) {
            return SaveSettlement {
                feedback: None,
                result: None,
            };
        }
        // 只有发起该次写盘的身份可以清除运行态；其它身份的迟到回执只结算文档。
        let automatic = matches!(
            self.save_host,
            SaveHost::Running { owner: running, automatic: true } if running == owner
        );
        if matches!(
            self.save_host,
            SaveHost::Running { owner: running, .. } if running == owner
        ) {
            self.save_host = SaveHost::Idle;
        }
        // 文档已关闭时完成项只能是迟到结果，不产生新反馈。
        let Some(result) = self.sessions.settle_save(owner, completion) else {
            return SaveSettlement {
                feedback: None,
                result: None,
            };
        };
        if result == SaveResult::Conflict {
            // Ruling W4-31：保存冲突后补一次静默检查，刷新磁盘事实。
            self.pending_external_refresh = Some(owner);
        }
        let feedback = save_result_key(result);
        // 自动保存成功静默；失败/冲突/不确定保留既有反馈键。
        let feedback = if automatic && feedback == Some("document.save_saved") {
            None
        } else {
            feedback
        };
        SaveSettlement {
            feedback,
            result: Some(result),
        }
    }

    /// 是否存在组合期保存等待（菜单取消项可用性）。
    pub(super) fn save_waiting(&self) -> bool {
        matches!(
            self.save_host,
            SaveHost::Waiting(_) | SaveHost::WaitingTarget { .. }
        )
    }

    /// 取消菜单是否可用：组合期等待或首次保存/另存为关联（复制/写盘）活动。
    pub(super) fn save_cancel_enabled(&self) -> bool {
        self.save_waiting()
            || matches!(self.save_host, SaveHost::ReadyTarget(_))
            || self
                .session()
                .and_then(|session| session.document())
                .is_some_and(ReadonlyDocument::association_active)
    }

    /// 保存类入口（含另存为）是否应被禁用；关联态同样视为忙碌。
    pub(super) fn save_busy(&self) -> bool {
        !matches!(self.save_host, SaveHost::Idle)
            || self
                .session()
                .and_then(|session| session.document())
                .is_some_and(ReadonlyDocument::association_active)
    }

    /// 另存为菜单项可用性：仅可编辑且空闲文档可另存为。
    pub(super) fn save_as_enabled(&self) -> bool {
        self.session()
            .and_then(|session| session.document())
            .is_some_and(ReadonlyDocument::is_editable)
            && !self.save_busy()
    }

    /// 计算保存位置选择器参数；无可用初始目录时失败并反馈。
    /// 恢复文档优先用展示原路径的父目录，未命名记录才回退 HOME。
    pub(super) fn save_target_plan(&mut self, home: Option<&Path>) -> Option<(PathBuf, String)> {
        let current = self
            .session()
            .and_then(|session| session.document())
            .map(|document| {
                if document.save_target_required()
                    && let Some(original) = document.recovered_original_path()
                {
                    return original.as_path();
                }
                document.path()
            });
        let plan = target_dialog_plan(current, home);
        if plan.is_none() {
            self.set_feedback("document.save_target_failed");
        }
        plan
    }

    /// 取走关闭/替换后待执行的两类任务：恢复退役在前，资源清理在后。
    pub(super) fn take_retired(&mut self) -> (Vec<RecoveryCloseJob>, Vec<ResourceCleanupJob>) {
        let mut recoveries = std::mem::take(&mut self.retired_closed_recoveries);
        recoveries.extend(self.take_retired_recoveries());
        let mut cleanups = std::mem::take(&mut self.retired_closed_cleanups);
        cleanups.extend(
            self.session_mut()
                .map(|session| session.take_retired_cleanups())
                .unwrap_or_default(),
        );
        (recoveries, cleanups)
    }

    /// 装配生产恢复运行时；失败返回 None 并保留反馈键。
    /// 存储句柄同时留在协调器内，供扫描、恢复与丢弃任务克隆使用。
    pub(super) fn install_recovery_runtime(
        &mut self,
        runtime: RecoveryRuntime,
    ) -> Option<RecoveryStore> {
        let RecoveryRuntime {
            config,
            temp_root,
            feedback,
        } = runtime;
        if let Some(key) = feedback {
            self.set_feedback(key);
        }
        let config = config?;
        let store = config.store.clone();
        let Some(session) = self.session_mut() else {
            self.set_feedback("document.recovery_disabled");
            return None;
        };
        if session.configure_recovery(Some(config.clone())).is_err() {
            self.set_feedback("document.recovery_disabled");
            return None;
        }
        session.configure_temp_root(temp_root.clone());
        self.recovery_temp_root = temp_root;
        self.recovery_store = Some(store.clone());
        self.recovery_config = Some(config);
        Some(store)
    }

    /// 采纳应用级所有者安装的启动扫描；重复代次不覆盖面板条目。
    pub(super) fn install_startup_scan(&mut self, generation: u64, scan: &RecoveryScan) -> bool {
        let installed = self.panel.install_scan(generation, scan);
        // 扫描成功本身静默；只在面板给出反馈键时覆盖，避免清掉启动期的工作区诊断。
        if installed && let Some(key) = self.panel.feedback_key() {
            self.set_feedback(key);
        }
        installed
    }

    /// 启动扫描失败：提示一次，不自动循环重扫；是否重试由应用级所有者裁决。
    pub(super) fn startup_scan_failed(&mut self) {
        self.set_feedback("document.recovery_scan_failed");
    }

    /// 手工保存入口：无目标时请求选择器，待重试迁移优先重试。
    ///
    /// 无目标且组合未结束时等待平台自然结束，再打开目标选择器。
    pub(super) fn request_save_intent(&mut self) -> Option<SaveIntent> {
        if !matches!(self.save_host, SaveHost::Idle) {
            self.set_feedback("document.save_busy");
            return None;
        }
        let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            self.set_feedback("document.save_unavailable");
            return None;
        };
        if document.core().composition().is_some() && document.save_target_required() {
            return self.wait_for_target(WriteKind::Create);
        }
        let command = document.request_save_or_target();
        self.apply_save_target_command(command)
    }

    /// 另存为入口：总是先请求新目标。
    ///
    /// 组合未结束时仅登记可取消等待，平台自然结束后才请求位置选择器。
    pub(super) fn request_save_as_intent(&mut self) -> Option<SaveIntent> {
        if !matches!(self.save_host, SaveHost::Idle) {
            self.set_feedback("document.save_busy");
            return None;
        }
        let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            self.set_feedback("document.save_unavailable");
            return None;
        };
        if document.core().composition().is_some() {
            return self.wait_for_target(WriteKind::SaveAs);
        }
        let command = document.request_save_as_target();
        self.apply_save_target_command(command)
    }

    fn wait_for_target(&mut self, kind: WriteKind) -> Option<SaveIntent> {
        let document = self
            .session_mut()
            .and_then(|session| session.document_mut())?;
        let publication = if kind == WriteKind::SaveAs {
            PublicationKind::SaveAs
        } else {
            PublicationKind::Save
        };
        let request = TargetRequest {
            document: document.core().document_id().clone(),
            kind,
            token: Rc::new(()),
        };
        match document
            .edit_core()
            .and_then(|core| core.begin_publication_wait(publication))
        {
            Ok(handle) => {
                self.save_host = SaveHost::WaitingTarget { handle, request };
                self.set_feedback("document.save_waiting");
            }
            Err(_) => self.set_feedback("document.save_failed"),
        }
        None
    }

    fn ready_target(&self) -> Option<TargetRequest> {
        match &self.save_host {
            SaveHost::ReadyTarget(request) => Some(request.clone()),
            _ => None,
        }
    }

    fn target_is_current(&self, request: &TargetRequest) -> bool {
        self.session()
            .and_then(|session| session.document())
            .is_some_and(|document| document.core().document_id() == &request.document)
    }

    fn ready_target_matches(&self, request: &TargetRequest) -> bool {
        matches!(&self.save_host, SaveHost::ReadyTarget(current) if current.matches(request))
            && self.target_is_current(request)
    }

    /// 在窗口副作用边界消费资格；Ready 请求取消或文档替换后不能打开面板。
    fn begin_target_selection(&mut self, kind: WriteKind) -> Option<TargetRequest> {
        let request = match &self.save_host {
            SaveHost::Idle => TargetRequest {
                document: self
                    .session()
                    .and_then(|session| session.document())?
                    .core()
                    .document_id()
                    .clone(),
                kind,
                token: Rc::new(()),
            },
            SaveHost::ReadyTarget(request)
                if request.kind == kind && self.target_is_current(request) =>
            {
                request.clone()
            }
            _ => return None,
        };
        if let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
            && document.core().composition().is_some()
        {
            let publication = if kind == WriteKind::SaveAs {
                PublicationKind::SaveAs
            } else {
                PublicationKind::Save
            };
            match document
                .edit_core()
                .and_then(|core| core.begin_publication_wait(publication))
            {
                Ok(handle) => {
                    self.save_host = SaveHost::WaitingTarget { handle, request };
                    self.set_feedback("document.save_waiting");
                }
                Err(_) => {
                    self.save_host = SaveHost::Idle;
                    self.set_feedback("document.save_failed");
                }
            }
            return None;
        }
        self.save_host = SaveHost::ChoosingTarget(request.clone());
        Some(request)
    }

    fn target_selection_matches(&self, request: &TargetRequest) -> bool {
        matches!(&self.save_host, SaveHost::ChoosingTarget(current) if current.matches(request))
            && self.target_is_current(request)
    }

    fn finish_target_selection(
        &mut self,
        request: &TargetRequest,
        selection: Result<Option<PathBuf>, ()>,
        now_millis: u64,
    ) -> Option<SaveIntent> {
        if !matches!(&self.save_host, SaveHost::ChoosingTarget(current) if current.matches(request))
        {
            return None;
        }
        self.save_host = SaveHost::Idle;
        if !self.target_is_current(request) {
            return None;
        }
        self.accept_save_target(request.kind, selection, now_millis)
    }

    fn apply_save_target_command(&mut self, command: SaveTargetCommand) -> Option<SaveIntent> {
        match command {
            SaveTargetCommand::Save(command) => self.apply_save_command(command),
            SaveTargetCommand::ChooseTarget { kind } => Some(SaveIntent::ChooseTarget(kind)),
            SaveTargetCommand::RetryAssociation => self.retry_association_intent(),
        }
    }

    /// 保存命令到宿主意图的唯一映射；反馈在此选定。
    fn apply_save_command(&mut self, command: SaveCommand) -> Option<SaveIntent> {
        match command {
            SaveCommand::Run(job) => {
                self.save_host = SaveHost::Running {
                    owner: self.owner,
                    automatic: false,
                };
                self.clear_feedback();
                Some(SaveIntent::Save(job))
            }
            SaveCommand::Wait(handle) => {
                self.save_host = SaveHost::Waiting(handle);
                self.set_feedback("document.save_waiting");
                None
            }
            SaveCommand::Rejected(rejection) => {
                self.set_feedback(save_rejection_key(rejection));
                None
            }
        }
    }

    /// 用保留的迁移材料重试；迁移任务、写盘与失败反馈统一在此选定。
    fn retry_association_intent(&mut self) -> Option<SaveIntent> {
        let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            self.set_feedback("document.save_unavailable");
            return None;
        };
        match document.retry_association() {
            Ok(AssociationStep::Run(job)) => {
                self.save_host = SaveHost::Running {
                    owner: self.owner,
                    automatic: false,
                };
                self.clear_feedback();
                Some(SaveIntent::Migrate(job))
            }
            Ok(AssociationStep::Write(job)) => {
                self.save_host = SaveHost::Running {
                    owner: self.owner,
                    automatic: false,
                };
                self.clear_feedback();
                Some(SaveIntent::Save(job))
            }
            Ok(AssociationStep::Settled(outcome)) => {
                self.save_host = SaveHost::Idle;
                self.set_feedback_opt(association_outcome_key(outcome));
                None
            }
            Err(rejection) => {
                self.set_feedback(save_rejection_key(rejection));
                None
            }
        }
    }

    /// 采纳系统选择器结果；取消/失败不创建关联，反馈已设置。
    pub(super) fn accept_save_target(
        &mut self,
        kind: WriteKind,
        selection: Result<Option<PathBuf>, ()>,
        now_millis: u64,
    ) -> Option<SaveIntent> {
        let target = match selection {
            Err(()) => {
                self.set_feedback("document.save_target_failed");
                return None;
            }
            Ok(None) => {
                self.set_feedback("document.save_cancelled");
                return None;
            }
            Ok(Some(path)) => path,
        };
        let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            self.set_feedback("document.save_unavailable");
            return None;
        };
        match document.begin_association_save(kind, target, now_millis) {
            AssociationCommand::Run(job) => {
                self.save_host = SaveHost::Running {
                    owner: self.owner,
                    automatic: false,
                };
                self.clear_feedback();
                Some(SaveIntent::Migrate(job))
            }
            AssociationCommand::Wait(handle) => {
                self.save_host = SaveHost::Waiting(handle);
                self.set_feedback("document.save_waiting");
                None
            }
            AssociationCommand::Save(command) => self.apply_save_command(command),
            AssociationCommand::Rejected(rejection) => {
                self.set_feedback(save_rejection_key(rejection));
                None
            }
        }
    }

    /// 复验后台迁移结果；写盘任务交回窗口继续执行。
    pub(super) fn association_finished(
        &mut self,
        completion: crate::document::MigrationCompletion,
        now_millis: u64,
    ) -> Option<SaveIntent> {
        let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            self.save_host = SaveHost::Idle;
            return None;
        };
        match document.association_prepared(completion, now_millis) {
            AssociationStep::Run(job) => Some(SaveIntent::Migrate(job)),
            AssociationStep::Write(job) => {
                self.save_host = SaveHost::Running {
                    owner: self.owner,
                    automatic: false,
                };
                self.clear_feedback();
                Some(SaveIntent::Save(job))
            }
            AssociationStep::Settled(AssociationOutcome::Stale) => {
                // 取消后或已被新关联取代的迟到完成：不改宿主状态、不覆盖反馈、
                // 不改路径或文档；后续保存可继续使用当前空闲/在途状态。
                None
            }
            AssociationStep::Settled(outcome) => {
                self.save_host = SaveHost::Idle;
                self.set_feedback_opt(association_outcome_key(outcome));
                None
            }
        }
    }

    /// 首次关联成功后，宿主消费一次恢复布防请求。
    pub(super) fn take_recovery_pending_arm(&mut self) -> bool {
        self.session_mut()
            .and_then(|session| session.document_mut())
            .is_some_and(ReadonlyDocument::take_recovery_pending_arm)
    }

    /// 请求本窗口活动文档的外改检查；Some(job) 时窗口后台执行。
    /// 活动标签便捷入口；窗口内部一律显式传身份，生产构建仅测试使用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn request_external_check(
        &mut self,
        intent: ExternalCheckIntent,
    ) -> Option<ExternalCheckJob> {
        self.request_external_check_at(self.owner, intent)
    }

    /// 请求指定身份的外改检查；显式入口设置反馈，Focus 静默。
    pub(super) fn request_external_check_at(
        &mut self,
        owner: SessionOwner,
        intent: ExternalCheckIntent,
    ) -> Option<ExternalCheckJob> {
        let Some(document) = self
            .sessions
            .session_mut(owner)
            .and_then(|session| session.document_mut())
        else {
            if intent != ExternalCheckIntent::Focus {
                self.set_feedback("document.save_unavailable");
            }
            return None;
        };
        match document.request_external_check(intent) {
            ExternalCheckCommand::Run(job) => {
                self.external_checking = true;
                if intent != ExternalCheckIntent::Focus {
                    self.clear_feedback();
                }
                Some(job)
            }
            ExternalCheckCommand::Rejected(rejection) => {
                if intent != ExternalCheckIntent::Focus {
                    self.set_feedback(external_rejection_key(rejection));
                }
                None
            }
        }
    }

    /// 结算完成项；不改 save_host。
    pub(super) fn external_check_finished(
        &mut self,
        owner: SessionOwner,
        completion: ExternalCheckCompletion,
        now_millis: u64,
    ) -> ExternalHostOutcome {
        if !self.owns(owner) {
            return ExternalHostOutcome::default();
        }
        self.external_checking = false;
        let intent = completion.intent();
        let Some(applied) = self
            .sessions
            .apply_external_check(owner, completion, now_millis)
        else {
            return ExternalHostOutcome::default();
        };
        let silent = intent == ExternalCheckIntent::Focus
            && matches!(
                applied,
                ExternalApplyResult::Presented(_)
                    | ExternalApplyResult::Deferred
                    | ExternalApplyResult::Failed
            );
        let outcome = match applied {
            ExternalApplyResult::Reloaded => ExternalHostOutcome {
                feedback: Some("document.external_reloaded"),
                refresh: true,
                start_save: false,
            },
            ExternalApplyResult::Unchanged | ExternalApplyResult::Stale => {
                ExternalHostOutcome::default()
            }
            ExternalApplyResult::OverwriteReady => ExternalHostOutcome {
                start_save: true,
                ..ExternalHostOutcome::default()
            },
            ExternalApplyResult::Presented(state) => ExternalHostOutcome {
                feedback: Some(external_state_key(state)),
                ..ExternalHostOutcome::default()
            },
            ExternalApplyResult::Deferred => ExternalHostOutcome {
                feedback: Some("document.external_deferred"),
                ..ExternalHostOutcome::default()
            },
            ExternalApplyResult::Failed => ExternalHostOutcome {
                feedback: Some("document.external_failed"),
                ..ExternalHostOutcome::default()
            },
        };
        if silent {
            // Ruling W4-33：Focus 静默只覆盖呈现类结果；Reloaded 始终提示来源。
            ExternalHostOutcome {
                feedback: None,
                ..outcome
            }
        } else {
            outcome
        }
    }

    /// 取走“保存冲突后补检查”的待办身份；窗口按它发起静默检查。
    pub(super) fn take_external_refresh(&mut self) -> Option<SessionOwner> {
        self.pending_external_refresh.take()
    }

    /// 收起冲突呈现；冲突状态与暂停不因此改变。
    pub(super) fn dismiss_external(&mut self) {
        if let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
        {
            document.dismiss_external();
        }
    }

    /// 组合活动时拒绝发起打开：原生面板会夺取焦点并打断组合。
    ///
    /// 返回 true 时只设置 `document.composition_pending`，不改打开请求、文档或焦点。
    pub(super) fn open_blocked_by_composition(&mut self) -> bool {
        let composing = self
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| document.core().composition().is_some());
        if composing {
            self.set_feedback("document.composition_pending");
        }
        composing
    }

    pub(super) fn request_open(&mut self) -> Result<OpenRequestId, OpenError> {
        // 用户开始打开/替换文档：在飞恢复立即失效，迟到完成不得接管新文档。
        self.panel.invalidate_restore();
        let request = self
            .session_mut()
            .ok_or(OpenError::ClosedWindow)?
            .request_open()?;
        self.invalidate_target_selection();
        self.queued = None;
        self.clear_feedback();
        self.return_focus = false;
        Ok(request)
    }

    fn invalidate_target_selection(&mut self) {
        if matches!(self.save_host, SaveHost::WaitingTarget { .. }) {
            let _ = self.cancel_save_wait();
        }
        if matches!(
            self.save_host,
            SaveHost::ReadyTarget(_) | SaveHost::ChoosingTarget(_)
        ) {
            self.save_host = SaveHost::Idle;
        }
    }

    /// 配置下一次打开使用的恢复会话；仅转发，不复制状态。
    /// 生产启动装配直接调用 session；本转发入口当前仅由 crate 内测试驱动。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn configure_recovery(
        &mut self,
        config: Option<RecoveryConfig>,
    ) -> Option<Result<(), RecoveryConfigError>> {
        self.session_mut()
            .map(|session| session.configure_recovery(config))
    }

    /// 取走关闭/替换后待后台退役的恢复谱系；无会话即无谱系。
    pub(super) fn take_retired_recoveries(&mut self) -> Vec<RecoveryCloseJob> {
        self.session_mut()
            .map(ReadonlySession::take_retired_recoveries)
            .unwrap_or_default()
    }

    /// 布防活动文档的恢复并返回下一次到期时刻；无文档返回 None。
    /// 活动标签便捷入口；窗口内部一律显式传身份，生产构建仅测试使用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn arm_recovery(&mut self, now: u64) -> Option<u64> {
        self.arm_recovery_at(self.owner, now)
    }

    /// 布防指定身份的恢复并返回该文档的下一次到期时刻。
    pub(super) fn arm_recovery_at(&mut self, owner: SessionOwner, now: u64) -> Option<u64> {
        let document = self.sessions.session_mut(owner)?.document_mut()?;
        document.recovery_arm(now);
        document.recovery_deadline()
    }

    /// 全部会话中最早的恢复到期时刻；无待办返回 None。
    pub(super) fn recovery_next(&self) -> Option<(SessionOwner, u64)> {
        self.sessions
            .owners()
            .filter_map(|owner| {
                let deadline = self
                    .sessions
                    .session(owner)?
                    .document()?
                    .recovery_deadline()?;
                Some((owner, deadline))
            })
            .min_by_key(|(_, deadline)| *deadline)
    }

    /// 结算活动文档的恢复计时；无文档返回 None。
    /// 活动标签便捷入口；窗口内部一律显式传身份，生产构建仅测试使用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn recovery_poll(&mut self, now: u64) -> Option<RecoveryAction> {
        self.recovery_poll_at(self.owner, now)
    }

    /// 结算指定身份的恢复计时；无文档返回 None。
    pub(super) fn recovery_poll_at(
        &mut self,
        owner: SessionOwner,
        now: u64,
    ) -> Option<RecoveryAction> {
        self.sessions
            .session_mut(owner)?
            .document_mut()?
            .recovery_poll(now)
    }

    /// 开始活动文档的恢复准备；无文档或无会话返回 None。
    /// 活动标签便捷入口；窗口内部一律显式传身份，生产构建仅测试使用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn recovery_start(&mut self, now: u64) -> Option<RecoveryStart> {
        self.recovery_start_at(self.owner, now)
    }

    /// 开始指定身份的恢复准备；无文档或无会话返回 None。
    pub(super) fn recovery_start_at(
        &mut self,
        owner: SessionOwner,
        now: u64,
    ) -> Option<RecoveryStart> {
        self.sessions
            .session_mut(owner)?
            .document_mut()?
            .recovery_start(now)
    }

    /// 复验活动文档的后台准备结果；无文档或无会话返回 None。
    /// 活动标签便捷入口；窗口内部一律显式传身份，生产构建仅测试使用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn recovery_prepared(
        &mut self,
        prepared: PreparedRecovery,
        now: u64,
    ) -> Option<RecoveryStart> {
        self.recovery_prepared_at(self.owner, prepared, now)
    }

    /// 复验指定身份的后台准备结果；无文档或无会话返回 None。
    pub(super) fn recovery_prepared_at(
        &mut self,
        owner: SessionOwner,
        prepared: PreparedRecovery,
        now: u64,
    ) -> Option<RecoveryStart> {
        self.sessions
            .session_mut(owner)?
            .document_mut()?
            .recovery_prepared(prepared, now)
    }

    /// 结算后台发布；外来标签返回 None。
    pub(super) fn recovery_settled(
        &mut self,
        owner: SessionOwner,
        settlement: RecoverySettlement,
        now: u64,
    ) -> Option<&'static str> {
        if !self.owns(owner) {
            return None;
        }
        self.sessions
            .recovery_settled(owner, settlement, now)
            .flatten()
    }

    /// 取消在途恢复并清除计时；无文档时零副作用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn cancel_recovery(&mut self) {
        if let Some(document) = self
            .session_mut()
            .and_then(|session| session.document_mut())
        {
            document.cancel_recovery();
        }
    }

    /// 成功与正常跳过保持静默；只有 Some 反馈键才写入通知区。
    pub(super) fn apply_recovery_feedback(&mut self, feedback: Option<&'static str>) {
        if let Some(key) = feedback {
            self.set_feedback(key);
        }
    }

    pub(super) fn accept_dialog(
        &mut self,
        request: &OpenRequestId,
        selection: Result<Option<Vec<PathBuf>>, ()>,
    ) -> Option<ReadonlyOpenJob> {
        let selection = match selection {
            Ok(selection) => selection,
            Err(()) => {
                if let Some(session) = self.session_mut()
                    && session.cancel_open(request)
                {
                    self.set_feedback("open_error.dialog");
                    self.return_focus = !self.closed;
                }
                return None;
            }
        };
        let session = self.session_mut()?;
        match session.accept_selection(request, selection) {
            Ok(job) => {
                self.return_focus = !self.closed;
                self.clear_feedback();
                self.queued = job;
                self.take_next_read()
            }
            Err(OpenError::StaleRequest | OpenError::ClosedWindow) => None,
            Err(error) => {
                self.set_feedback(open_error_key(&error));
                self.return_focus = !self.closed;
                None
            }
        }
    }

    fn accept_untitled(&mut self, request: &OpenRequestId) -> Option<ReadonlyOpenJob> {
        let session = self.session_mut()?;
        match session.accept_untitled(request) {
            Ok(job) => {
                self.queued = Some(job);
                self.take_next_read()
            }
            Err(error) => {
                self.set_feedback(open_error_key(&error));
                None
            }
        }
    }

    fn read_finished<T>(
        &mut self,
        completion: ReadonlyOpenCompletion,
        unsettled_input: bool,
        prepare: impl FnOnce(&ReadonlyDocument) -> Result<T, LayoutError>,
    ) -> (Option<ReadonlyOpenJob>, Option<T>) {
        self.reading = false;
        let threshold = self.large_document_source_threshold;
        let Some(session) = self.session_mut() else {
            return (None, None);
        };
        let result = session.accept_open_with(completion, |document| {
            // 输入 job 尚未发布时核心仍可能干净，替换资格须包含宿主已接收的输入。
            if unsettled_input {
                return Err("document.close_pending_changes");
            }
            let parsed = document.parsed();
            let (mut mode, reason) =
                readonly_layout::initial_view(parsed.snapshot().len_bytes(), threshold);
            if parse_fallback_key(parsed).is_some() {
                mode = EditorMode::Source;
            }
            document
                .switch_mode(mode)
                .map_err(|_| "open_error.internal")?;
            let prepared = prepare(document).map_err(layout_error_key)?;
            Ok((prepared, reason))
        });
        let prepared = match result {
            Ok((_, Some((prepared, reason)))) => {
                self.queued_refresh = None;
                self.set_feedback_opt(reason);
                Some(prepared)
            }
            Ok((OpenDisposition::Failed(error), None)) => {
                self.set_feedback(open_error_key(&error));
                None
            }
            Ok((OpenDisposition::RejectedUnresolvedDocument, None)) => {
                self.set_feedback(
                    self.session()
                        .map_or("document.close_save_failed", |session| {
                            session.close_blocked_key()
                        }),
                );
                None
            }
            Err(key) => {
                self.set_feedback(key);
                None
            }
            Ok((_, None)) => None,
        };
        // 打开已采纳：新标签不再是临时目标；失败时保留回退目标供宿主撤销。
        if prepared.is_some() {
            self.open_return_tab = None;
        }
        (self.take_next_read(), prepared)
    }

    fn take_next_read(&mut self) -> Option<ReadonlyOpenJob> {
        if self.reading || self.closed {
            return None;
        }
        let job = self.queued.take()?;
        if job.is_cancelled() {
            return None;
        }
        self.reading = true;
        Some(job)
    }

    #[cfg(test)]
    fn close_document_with<T>(
        &mut self,
        unsettled_input: bool,
        before_close: impl FnOnce(&ReadonlyDocument) -> T,
    ) -> Result<Option<T>, ()> {
        // 用户开始关闭/替换或窗口关闭：在飞恢复立即失效；即使关闭随后被拒绝，
        // 迟到完成也不得重开文档。
        self.panel.invalidate_restore();
        if unsettled_input {
            self.set_feedback("document.close_pending_changes");
            return Err(());
        }
        let Some(session) = self.session_mut() else {
            self.set_feedback("document.close_save_failed");
            return Err(());
        };
        match session.close_document_with(before_close) {
            Ok(value) => {
                self.invalidate_target_selection();
                self.queued = None;
                self.queued_refresh = None;
                self.open_return_tab = None;
                self.clear_feedback();
                self.return_focus = false;
                Ok(value)
            }
            Err(crate::CloseDisposition::Refused) => {
                // 拒绝原因决定用户能做什么：保存失败可重试，冲突需先处理，
                // 不确定发布只能另存为；不能统一提示为「有未结算编辑」。
                self.set_feedback(
                    self.session()
                        .map_or("document.close_save_failed", |session| {
                            session.close_blocked_key()
                        }),
                );
                Err(())
            }
            Err(crate::CloseDisposition::Closed) => Err(()),
        }
    }

    #[cfg(test)]
    fn close_document(&mut self) -> bool {
        self.close_document_with(false, |_| ()).is_ok()
    }

    /// 按扩展名分流选择结果：支持的图片扩展名取消打开意图并交给预览，
    /// Markdown 与其它扩展名沿用只读打开校验；插件关闭时拦截并说明。
    ///
    /// 图片分流只看扩展名，签名与预算由预览加载在后台校验；`.md` 永不走预览。
    pub(super) fn accept_dialog_routed(
        &mut self,
        request: &OpenRequestId,
        selection: Result<Option<Vec<PathBuf>>, ()>,
        preview_allowed: bool,
    ) -> DialogOutcome {
        if let Ok(Some(paths)) = &selection
            && paths.len() == 1
            && crate::image_preview::has_preview_extension(&paths[0])
        {
            if !preview_allowed {
                if let Some(session) = self.session_mut()
                    && session.cancel_open(request)
                {
                    self.set_feedback("open_error.preview_blocked");
                    self.return_focus = !self.closed;
                }
                return DialogOutcome::Rejected;
            }
            if let Some(session) = self.session_mut()
                && session.cancel_open(request)
            {
                self.clear_feedback();
                self.return_focus = !self.closed;
                return DialogOutcome::Preview(paths[0].clone());
            }
            return DialogOutcome::Rejected;
        }
        match self.accept_dialog(request, selection) {
            Some(job) => DialogOutcome::Read(job),
            None => DialogOutcome::Rejected,
        }
    }

    #[cfg(test)]
    pub(super) fn close_window(&mut self, unsettled_input: bool) -> bool {
        if self.close_document_with(unsettled_input, |_| ()).is_err() {
            return false;
        }
        self.mark_window_closed();
        true
    }

    /// 文档已由关闭入口结算并释放后，只终止窗口会话资格。
    fn mark_window_closed(&mut self) {
        let Some(session) = self.session_mut() else {
            self.closed = true;
            return;
        };
        debug_assert!(session.document().is_none());
        session.close_window();
        self.closed = true;
    }
}

/// 外部打开输入被拒绝的原因到状态栏反馈键的映射。
pub(crate) fn open_input_error_key(error: crate::OpenInputError) -> &'static str {
    match error {
        crate::OpenInputError::EmptyPath => "open_error.input_empty",
        crate::OpenInputError::InvalidPath => "open_error.input_invalid",
        crate::OpenInputError::InvalidCwd => "open_error.input_cwd",
        crate::OpenInputError::UnsupportedUrl
        | crate::OpenInputError::RemoteHost
        | crate::OpenInputError::InvalidUrl => "open_error.input_url",
        crate::OpenInputError::InvalidUtf8Url => "open_error.input_utf8",
        crate::OpenInputError::Missing => "open_error.input_missing",
        crate::OpenInputError::NotAFile => "open_error.input_not_file",
        crate::OpenInputError::PermissionDenied | crate::OpenInputError::Io(_) => {
            "open_error.input_io"
        }
    }
}

fn open_error_key(error: &OpenError) -> &'static str {
    match error {
        OpenError::SelectionCount => "open_error.selection",
        OpenError::UnsupportedExtension => "open_error.extension",
        OpenError::NotRegularFile => "open_error.not_regular",
        OpenError::BudgetExceeded => "open_error.budget",
        OpenError::Io(_) => "open_error.io",
        OpenError::Decode(_) => "open_error.decode",
        OpenError::ClosedWindow
        | OpenError::RequestExhausted
        | OpenError::StaleRequest
        | OpenError::Cancelled
        | OpenError::InvalidRead
        | OpenError::Storage(_)
        | OpenError::Document(_)
        | OpenError::Parse(_)
        | OpenError::Allocation(_) => "open_error.internal",
    }
}

/// 保存拒绝类别到窗口反馈键的映射。
fn save_rejection_key(rejection: SaveRejection) -> &'static str {
    match rejection {
        SaveRejection::ReadOnly | SaveRejection::NoTarget => "document.save_unavailable",
        SaveRejection::Busy | SaveRejection::Closing => "document.save_busy",
        SaveRejection::Conflict => "document.save_conflict",
        SaveRejection::Uncertain => "document.save_uncertain",
        SaveRejection::Internal => "document.save_failed",
    }
}

/// 关联结算类别到窗口反馈键；成功写盘反馈由保存结算另行给出。
fn association_outcome_key(outcome: AssociationOutcome) -> Option<&'static str> {
    match outcome {
        AssociationOutcome::NeedsRetry => Some("document.save_migration_retry"),
        AssociationOutcome::Failed => Some("document.save_resources_failed"),
        AssociationOutcome::Cancelled => Some("document.save_cancelled"),
        AssociationOutcome::Stale => None,
    }
}

/// 外改检查拒绝类别到窗口反馈键的映射。
fn external_rejection_key(rejection: ExternalCheckRejection) -> &'static str {
    match rejection {
        ExternalCheckRejection::NoTarget => "document.save_unavailable",
        ExternalCheckRejection::Busy => "document.save_busy",
        ExternalCheckRejection::Deferred => "document.external_deferred",
        ExternalCheckRejection::Uncertain => "document.save_uncertain",
    }
}

/// 呈现状态到窗口反馈键的映射。
fn external_state_key(state: ExternalDiskState) -> &'static str {
    match state {
        ExternalDiskState::Changed => "document.save_conflict",
        ExternalDiskState::Missing => "document.external_missing",
        ExternalDiskState::Unreadable | ExternalDiskState::Unstable => {
            "document.external_unreadable"
        }
        ExternalDiskState::Unsupported => "document.external_unsupported",
    }
}

/// 冲突四出口的可用性。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ConflictExits {
    pub(super) load_disk: bool,
    pub(super) overwrite: bool,
    pub(super) retry: bool,
    pub(super) dismiss: bool,
}

/// 四出口可用性；载入磁盘/覆盖都要求可解码的 Changed 观察（Ruling W4-23 修正）。
pub(super) fn conflict_exits(editable: bool, view: Option<&ExternalConflictView>) -> ConflictExits {
    let loadable =
        view.is_some_and(|view| view.state == ExternalDiskState::Changed && view.disk.is_some());
    ConflictExits {
        load_disk: editable && loadable,
        overwrite: editable && loadable,
        retry: editable && view.is_some(),
        dismiss: view.is_some(),
    }
}

/// 保存结算类别到窗口反馈键；迟到/外来结果不产生反馈。
fn save_result_key(result: SaveResult) -> Option<&'static str> {
    match result {
        SaveResult::Saved => Some("document.save_saved"),
        SaveResult::SavedUncertain => Some("document.save_uncertain"),
        SaveResult::Conflict => Some("document.save_conflict"),
        SaveResult::Failed => Some("document.save_failed"),
        SaveResult::Cancelled => Some("document.save_cancelled"),
        SaveResult::Stale => None,
    }
}

/// 写盘结算到关闭序列的分类；无法确认、迟到或外来结果都不算已保存。
fn save_outcome_for(result: SaveResult) -> SaveOutcome {
    match result {
        SaveResult::Saved => SaveOutcome::Saved,
        SaveResult::SavedUncertain | SaveResult::Failed | SaveResult::Stale => SaveOutcome::Failed,
        SaveResult::Conflict => SaveOutcome::Conflict,
        SaveResult::Cancelled => SaveOutcome::SelectorCancelled,
    }
}

/// 关闭序列被保存问题挡住时的反馈；用户主动取消保持静默。
fn save_stop_feedback(reason: StopReason) -> Option<&'static str> {
    match reason {
        StopReason::Cancelled => None,
        StopReason::SaveFailed => Some("document.save_failed"),
        StopReason::SaveConflict => Some("document.save_conflict"),
        StopReason::PermissionDenied => Some("document.save_unavailable"),
        StopReason::SelectorCancelled => Some("document.save_cancelled"),
    }
}

/// 整篇原文回退没有重写映射，原因始终随当前文档显示。
fn parse_fallback_key(parsed: &Parsed) -> Option<&'static str> {
    if parsed.rewrite_map().is_some() {
        return None;
    }
    parsed
        .diagnostics()
        .first()
        .map(|diagnostic| parse_fallback_message(diagnostic.kind()))
}

/// 整源回退的两个原因各自对应一条双语文案。
fn parse_fallback_message(kind: DiagnosticKind) -> &'static str {
    match kind {
        DiagnosticKind::BudgetExceeded => "reading.parse_budget_fallback",
        DiagnosticKind::RawFallback => "reading.parse_raw_fallback",
    }
}

/// 布局失败反馈：预算类提示预算，其余归为内部错误，避免把所有失败都写成预算。
fn layout_error_key(error: LayoutError) -> &'static str {
    match error {
        LayoutError::Budget
        | LayoutError::ItemBytes { .. }
        | LayoutError::ItemNodes { .. }
        | LayoutError::TableColumns { .. } => "open_error.budget",
        LayoutError::InvalidEnvironment
        | LayoutError::InvalidRange
        | LayoutError::StaleInput
        | LayoutError::GenerationExhausted => "open_error.internal",
    }
}

/// 保存选择器完整参数：初始目录与建议名都可用时才返回。
pub(super) fn target_dialog_plan(
    current: Option<&Path>,
    home: Option<&Path>,
) -> Option<(PathBuf, String)> {
    Some((
        target_initial_directory(current, home)?,
        target_suggested_name(current),
    ))
}

/// 保存选择器初始目录：绝对路径父目录优先，其次 HOME；都不可用返回 None。
pub(super) fn target_initial_directory(
    current: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    current
        .filter(|path| path.is_absolute())
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| home.map(Path::to_path_buf))
}

/// 保存选择器建议名：当前绝对路径文件名，否则固定 `untitled.md`。
pub(super) fn target_suggested_name(current: Option<&Path>) -> String {
    current
        .filter(|path| path.is_absolute())
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "untitled.md".to_owned())
}

/// 取出只读文档冻结的源码文本，作为统计的不可变输入；不含窗口或可变核心。
fn statistics_source(document: &ReadonlyDocument) -> Option<String> {
    let snapshot = document.parsed().snapshot();
    let range = snapshot.src_range(0..snapshot.len_bytes()).ok()?;
    snapshot
        .slice(&range, TextBudget::new(MAX_DOCUMENT_BYTES))
        .ok()
        .map(|text| text.into_owned())
}

#[derive(Clone)]
pub(super) struct NativeWindowCopy {
    translator: Rc<Translator>,
    title: SharedString,
    empty: SharedString,
    new_document: SharedString,
    new_window: SharedString,
    new_tab: SharedString,
    next_tab: SharedString,
    previous_tab: SharedString,
    close_all_tabs: SharedString,
    close_other_tabs: SharedString,
    close_prompt_save: SharedString,
    close_prompt_discard: SharedString,
    close_prompt_cancel: SharedString,
    close_prompt_hint: SharedString,
    close_prompt_untitled: SharedString,
    tab_list: SharedString,
    tab_modified: SharedString,
    tab_list_empty: SharedString,
    open: SharedString,
    save: SharedString,
    save_as: SharedString,
    cancel_save_wait: SharedString,
    load_disk: SharedString,
    confirm_overwrite: SharedString,
    retry_external_check: SharedString,
    dismiss_conflict: SharedString,
    close: SharedString,
    file_menu: SharedString,
    edit_menu: SharedString,
    view_menu: SharedString,
    find_action: SharedString,
    edit_actions: [SharedString; 7],
    markdown_commands: markdown_commands::MarkdownCommandCopy,
    selecting: SharedString,
    loading: SharedString,
    readonly: SharedString,
    preview_label: SharedString,
    preview_fit: SharedString,
    preview_actual_size: SharedString,
    preview_zoom_in: SharedString,
    preview_zoom_out: SharedString,
    preview_close: SharedString,
    preview_retry: SharedString,
    preview_loading: SharedString,
    preview_disabled: SharedString,
    visual_view: SharedString,
    source_view: SharedString,
    cancel_navigation: SharedString,
    locate_protected_source: SharedString,
    statistics_pending: SharedString,
    recovery_title: SharedString,
    recovery_restore: SharedString,
    recovery_discard: SharedString,
    recovery_discard_prompt: SharedString,
    recovery_discard_confirm: SharedString,
    recovery_discard_cancel: SharedString,
    recovery_unnamed: SharedString,
    content: ContentCopy,
    sidebar: workspace_sidebar::SidebarCopy,
    insert: insert_dialog::InsertCopy,
    errors: BTreeMap<&'static str, SharedString>,
}

impl NativeWindowCopy {
    pub(super) fn new(translator: Translator) -> Result<Self, String> {
        let text = |key| {
            translator
                .t(key)
                .map(SharedString::from)
                .map_err(|error| error.to_string())
        };
        let mut errors = BTreeMap::new();
        for key in [
            "document.close_pending_changes",
            "document.close_save_failed",
            "document.close_save_conflict",
            "document.close_save_uncertain",
            "document.edit_refused",
            "document.edit_protected",
            "document.format_unchanged",
            "document.format_preview_expired",
            "document.input_dropped",
            "document.input_applied_after_failure",
            "document.composition_pending",
            "document.tab_busy",
            "document.refresh_failed",
            "document.source_input_waiting",
            "document.save_saved",
            "document.save_failed",
            "document.save_conflict",
            "document.save_uncertain",
            "document.save_waiting",
            "document.save_cancelled",
            "document.save_busy",
            "document.save_unavailable",
            "document.external_conflict",
            "document.external_missing",
            "document.external_unreadable",
            "document.external_unsupported",
            "document.external_reloaded",
            "document.external_deferred",
            "document.external_failed",
            "document.reload_undo_paused",
            "document.conflict_baseline",
            "document.conflict_local",
            "document.conflict_disk",
            "document.recovery_failed",
            "document.recovery_incomplete",
            "document.save_resources_failed",
            "document.save_migration_retry",
            "document.save_target_failed",
            "document.save_target_taken",
            "document.resource_insert_failed",
            "document.image_unsupported",
            "document.image_too_large",
            "document.image_insert_failed",
            "document.recovery_disabled",
            "document.recovery_restore_failed",
            "document.recovery_discard_failed",
            "document.recovery_scan_failed",
            "document.recovery_claimed",
            "document.recovery_restored",
            "find.failed",
            "find.refused",
            "find.no_document",
            "open_error.selection",
            "open_error.extension",
            "open_error.not_regular",
            "open_error.budget",
            "open_error.io",
            "open_error.decode",
            "open_error.internal",
            "open_error.dialog",
            "open_error.input_empty",
            "open_error.input_invalid",
            "open_error.input_cwd",
            "open_error.input_url",
            "open_error.input_utf8",
            "open_error.input_missing",
            "open_error.input_not_file",
            "open_error.input_io",
            "startup.window_failed",
            LARGE_SOURCE_REASON_KEY,
            "reading.parse_budget_fallback",
            "reading.parse_raw_fallback",
            "reading.layout_budget",
            "reading.asset_pending",
            "reading.asset_failed",
            "reading.inline_asset_capacity",
            "diagram.read_failed",
            "diagram.invalid",
            "diagram.too_large",
            "diagram.duplicate",
            "diagram.imported",
            "diagram.deleted",
            "diagram.no_asset",
            "export.waiting",
            "export.preparing",
            "export.cancelled",
            "export.cancel_failed",
            "export.failed",
            "export.pdf_invalid_margins",
            "export.done",
            "export.done_earlier",
            "theme.refreshed",
            "theme.refresh_partial",
            "theme.refresh_failed",
            "theme.imported",
            "theme.import_failed",
            "theme.import_invalid",
            "theme.import_font_unavailable",
            "theme.import_conflict",
            "theme.import_uncertain",
            "theme.directory_unavailable",
            "theme.requested_unavailable",
            "settings.save_failed",
            "settings.save_uncertain",
            "settings.save_conflict",
            "settings.save_refused",
            "settings.save_too_large",
            "settings.save_invalid",
            "settings.save_path",
            "settings.save_busy",
            "settings.saving",
            "workspace.preference.unreadable",
            "workspace.preference.invalid_value",
            "workspace.preference.unsupported_version",
            "workspace.preference.root_unavailable",
            "workspace.preference.write_failed",
            "export.image_unavailable",
            "export.target_conflict",
            "export.budget",
            "export.publication_uncertain",
            "export.no_document",
            "diagram.copy_done",
            "diagram.copy_failed",
            "diagram.save_done",
            "diagram.save_failed",
            "font.register_failed",
            "font.family_missing",
            "link.allowed",
            "link.rejected.empty",
            "link.rejected.scheme",
            "link.rejected.unsupported",
            "open_error.preview_blocked",
            "preview.disabled",
            "preview.zoom_limit",
            "preview.error.no_budget",
            "preview.error.unsupported",
            "preview.error.too_large",
            "preview.error.io",
            "preview.error.changed",
            "insert.rejected.empty",
            "insert.rejected.scheme",
            "insert.rejected.line_break",
            "image.copy_done",
            "image.copy_failed",
            "image.save_done",
            "image.save_failed",
            "image.copy_path_done",
            "image.unavailable.remote",
            "image.unavailable.missing",
            "image.unavailable.inline",
            "image.unavailable.unsupported",
            "image.unavailable.too_large",
            "image.unavailable.platform",
        ] {
            errors.insert(key, text(key)?);
        }
        Ok(Self {
            title: text("app.name")?,
            empty: text("window.empty")?,
            new_document: text("action.new_document")?,
            new_window: text("action.new_window")?,
            new_tab: text("action.new_tab")?,
            next_tab: text("action.next_tab")?,
            previous_tab: text("action.previous_tab")?,
            close_all_tabs: text("action.close_all_tabs")?,
            close_other_tabs: text("action.close_other_tabs")?,
            close_prompt_save: text("document.close_prompt_save")?,
            close_prompt_discard: text("document.close_prompt_discard")?,
            close_prompt_cancel: text("document.close_prompt_cancel")?,
            close_prompt_hint: text("document.close_prompt_hint")?,
            close_prompt_untitled: text("document.close_prompt_untitled")?,
            tab_list: text("action.tab_list")?,
            tab_modified: text("document.tab_modified")?,
            tab_list_empty: text("document.tab_list_empty")?,
            open: text("action.open")?,
            save: text("action.save")?,
            save_as: text("action.save_as")?,
            cancel_save_wait: text("action.cancel_save_wait")?,
            load_disk: text("action.load_disk")?,
            confirm_overwrite: text("action.confirm_overwrite")?,
            retry_external_check: text("action.retry_external_check")?,
            dismiss_conflict: text("action.dismiss_conflict")?,
            close: text("action.close_document")?,
            file_menu: text("menu.file")?,
            edit_menu: text("menu.edit")?,
            view_menu: text("menu.view")?,
            markdown_commands: markdown_commands::MarkdownCommandCopy::new(&translator)?,
            find_action: text("action.find")?,
            edit_actions: [
                text("action.undo")?,
                text("action.redo")?,
                text("action.cut")?,
                text("action.copy")?,
                text("action.paste")?,
                text("action.paste_plain")?,
                text("action.select_all")?,
            ],
            selecting: text("window.selecting")?,
            loading: text("window.loading")?,
            readonly: text("find.readonly")?,
            preview_label: text("action.preview_label")?,
            preview_fit: text("action.preview_fit")?,
            preview_actual_size: text("action.preview_actual_size")?,
            preview_zoom_in: text("action.preview_zoom_in")?,
            preview_zoom_out: text("action.preview_zoom_out")?,
            preview_close: text("action.preview_close")?,
            preview_retry: text("action.preview_retry")?,
            preview_loading: text("preview.loading")?,
            preview_disabled: text("preview.disabled")?,
            visual_view: text("action.visual_view")?,
            source_view: text("action.source_view")?,
            cancel_navigation: text("action.cancel_navigation")?,
            locate_protected_source: text("action.locate_protected_source")?,
            statistics_pending: text("status.pending")?,
            recovery_title: text("document.recovery_panel_title")?,
            recovery_restore: text("document.recovery_restore")?,
            recovery_discard: text("document.recovery_discard")?,
            recovery_discard_prompt: text("document.recovery_discard_prompt")?,
            recovery_discard_confirm: text("document.recovery_discard_confirm")?,
            recovery_discard_cancel: text("document.recovery_discard_cancel")?,
            recovery_unnamed: text("document.recovery_unnamed")?,
            content: ContentCopy::new(
                text("content.front_matter")?,
                text("content.footnote")?,
                text("content.toc_empty")?,
                text("content.code_language")?,
                text("content.plain_code")?,
                [
                    text("content.copy_code")?,
                    text("content.code_copied")?,
                    text("content.code_copy_failed")?,
                ],
                [
                    text("content.alert.note")?,
                    text("content.alert.tip")?,
                    text("content.alert.important")?,
                    text("content.alert.warning")?,
                    text("content.alert.caution")?,
                ],
            ),
            sidebar: workspace_sidebar::SidebarCopy::new(&translator)?,
            insert: insert_dialog::InsertCopy::new(&translator)?,
            errors,
            translator: Rc::new(translator),
        })
    }

    /// 关闭询问标题按文件名插值；缺键时由调用方退回裸文件名。
    pub(super) fn close_prompt_title(&self, name: &str) -> Result<SharedString, String> {
        self.translator
            .t_with("document.close_prompt_title", &[("name", name)])
            .map(SharedString::from)
            .map_err(|error| error.to_string())
    }

    /// 用插值模板生成状态栏统计标签；键与占位符在 catalog 构造时已校验。
    fn statistics_labels(
        &self,
        statistics: DocumentStatistics,
    ) -> Result<(SharedString, SharedString), String> {
        let characters = statistics.characters().to_string();
        let lines = statistics.lines().to_string();
        let text = |key, count: &str| {
            self.translator
                .t_with(key, &[("count", count)])
                .map(SharedString::from)
                .map_err(|error| error.to_string())
        };
        Ok((
            text("status.characters", &characters)?,
            text("status.lines", &lines)?,
        ))
    }

    /// 预览百分比文案；插值失败时退回裸百分比，不丢当前缩放信息。
    fn preview_percent(&self, percent: u32) -> SharedString {
        let percent = percent.to_string();
        self.translator
            .t_with("preview.percent", &[("percent", &percent)])
            .map(SharedString::from)
            .unwrap_or_else(|_| SharedString::from(format!("{percent}%")))
    }

    /// 恢复记录标题按 `{id}` 现取；缺键或占位符错误时返回 Err。
    fn recovery_record_label(&self, id: u64) -> Result<SharedString, String> {
        let id = id.to_string();
        self.translator
            .t_with("document.recovery_record", &[("id", &id)])
            .map(SharedString::from)
            .map_err(|error| error.to_string())
    }

    /// 不可恢复计数按 `{count}` 现取；缺键或占位符错误时返回 Err。
    fn recovery_unrecoverable_label(&self, count: usize) -> Result<SharedString, String> {
        let count = count.to_string();
        self.translator
            .t_with("document.recovery_unrecoverable", &[("count", &count)])
            .map(SharedString::from)
            .map_err(|error| error.to_string())
    }

    fn install_menu(
        &self,
        cx: &App,
        (can_close, can_view, can_close_workspace): (bool, bool, bool),
        (can_edit, can_edit_table, mode): (bool, bool, Option<EditorMode>),
        (can_save_as, can_cancel_save): (bool, bool),
        exits: ConflictExits,
        (export_menu, additional_menus): (Option<Menu>, [Option<Menu>; 3]),
    ) {
        let [undo, redo, cut, copy, paste, paste_plain, select_all] = &self.edit_actions;
        let preferences = || {
            MenuItem::action(
                preferences::label(&self.translator, "settings.menu"),
                preferences::OpenPreferences,
            )
        };
        let quit = || MenuItem::action(preferences::label(&self.translator, "settings.quit"), Quit);
        // 菜单退出与 Cmd+Q 走同一保护序列；平台系统项由系统自行补齐。
        let application = cfg!(target_os = "macos").then(|| {
            Menu::new(self.title.clone()).items([
                MenuItem::action(
                    preferences::label(&self.translator, "settings.about"),
                    preferences::ShowAbout,
                ),
                preferences(),
                MenuItem::separator(),
                quit(),
            ])
        });
        let menus = [
            Menu::new(self.file_menu.clone()).items(
                [
                    MenuItem::action(self.new_document.clone(), NewDocument),
                    MenuItem::action(self.new_window.clone(), NewWindow),
                    MenuItem::action(self.new_tab.clone(), NewTab),
                    MenuItem::action(self.open.clone(), OpenDocument),
                    MenuItem::action(self.sidebar.open_folder.clone(), OpenFolder),
                    MenuItem::separator(),
                    MenuItem::action(self.save.clone(), SaveDocument).disabled(!can_edit),
                    MenuItem::action(self.save_as.clone(), SaveAs).disabled(!can_save_as),
                    MenuItem::separator(),
                    MenuItem::action(self.close.clone(), CloseDocument).disabled(!can_close),
                    MenuItem::action(self.close_other_tabs.clone(), CloseOtherTabs)
                        .disabled(!can_close),
                    MenuItem::action(self.close_all_tabs.clone(), CloseAllTabs)
                        .disabled(!can_close),
                    MenuItem::action(self.sidebar.close_workspace.clone(), CloseWorkspace)
                        .disabled(!can_close_workspace),
                ]
                .into_iter()
                .chain(
                    export_menu
                        .into_iter()
                        .flat_map(|menu| [MenuItem::separator(), MenuItem::submenu(menu)]),
                )
                .chain([
                    MenuItem::separator(),
                    MenuItem::action(self.previous_tab.clone(), PreviousTab),
                    MenuItem::action(self.next_tab.clone(), NextTab),
                    MenuItem::separator(),
                    MenuItem::action(self.cancel_save_wait.clone(), CancelSaveWait)
                        .disabled(!can_cancel_save),
                    MenuItem::separator(),
                    MenuItem::action(self.load_disk.clone(), LoadDisk).disabled(!exits.load_disk),
                    MenuItem::action(self.confirm_overwrite.clone(), ConfirmOverwrite)
                        .disabled(!exits.overwrite),
                    MenuItem::action(self.retry_external_check.clone(), RetryExternalCheck)
                        .disabled(!exits.retry),
                    MenuItem::action(self.dismiss_conflict.clone(), DismissConflict)
                        .disabled(!exits.dismiss),
                ])
                .chain(
                    (!cfg!(target_os = "macos"))
                        .then(|| [MenuItem::separator(), preferences(), quit()])
                        .into_iter()
                        .flatten(),
                ),
            ),
            Menu::new(self.edit_menu.clone()).items([
                MenuItem::action(undo.clone(), Undo).disabled(!can_edit),
                MenuItem::action(redo.clone(), Redo).disabled(!can_edit),
                MenuItem::action(cut.clone(), Cut).disabled(!can_edit),
                MenuItem::action(copy.clone(), Copy).disabled(!can_edit),
                MenuItem::action(paste.clone(), Paste).disabled(!can_edit),
                MenuItem::action(paste_plain.clone(), PastePlain).disabled(!can_edit),
                MenuItem::action(select_all.clone(), SelectAll).disabled(!can_edit),
                MenuItem::separator(),
                MenuItem::action(self.find_action.clone(), OpenFind),
                MenuItem::separator(),
                MenuItem::action(
                    self.markdown_commands.format.clone(),
                    markdown_commands::FormatMarkdown,
                )
                .disabled(!can_edit),
            ]),
            Menu::new(self.markdown_commands.insert.clone()).items(markdown_commands::menu_items(
                &self.markdown_commands,
                can_edit,
                can_edit_table,
                mode,
                true,
            )),
            Menu::new(self.markdown_commands.menu.clone()).items(markdown_commands::menu_items(
                &self.markdown_commands,
                can_edit,
                can_edit_table,
                mode,
                false,
            )),
            Menu::new(self.view_menu.clone()).items([
                MenuItem::action(self.visual_view.clone(), VisualView).disabled(!can_view),
                MenuItem::action(self.source_view.clone(), SourceView).disabled(!can_view),
                MenuItem::separator(),
                MenuItem::action(self.sidebar.toggle.clone(), ToggleSidebar),
                MenuItem::action(self.sidebar.files_view.clone(), ShowFilesView),
                MenuItem::action(self.sidebar.outline_view.clone(), ShowOutlineView),
            ]),
        ];
        let requested = application
            .into_iter()
            .chain(menus)
            .chain(additional_menus.into_iter().flatten())
            .chain([preferences::help_menu(&self.translator)])
            .collect::<Vec<_>>();
        #[cfg(target_os = "macos")]
        if cx
            .get_menus()
            .is_some_and(|old| menu_snapshot::same_bar(&requested, &old))
        {
            return;
        }
        cx.set_menus(requested);
    }
}

/// 新窗口建立后立即串行打开的输入；命令行与系统 URL 共用同一队列。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct InitialOpen {
    paths: Vec<PathBuf>,
    notices: Vec<&'static str>,
}

impl InitialOpen {
    /// 按调用方目录解析平台原始参数；接受项保持顺序，拒绝项选首个可展示原因。
    pub(crate) fn from_inputs(inputs: &[std::ffi::OsString], cwd: &Path) -> Self {
        let resolved = crate::resolve_open_inputs(inputs, cwd);
        // 启动首窗尚无已开标签，仍让接受项经过同一身份规划器：同批硬链接/
        // 符号链接别名只保留首次出现，避免一个文件打开成两个可写标签。
        let accepted = resolved.accepted();
        let routes = plan_open_routes(
            OpenRequestSource::CommandLine,
            WindowId::from_value(0),
            &[],
            accepted,
        );
        Self {
            paths: accepted
                .iter()
                .zip(routes)
                .filter(|(_, route)| !matches!(route, OpenRoute::DuplicateOfEarlier))
                .map(|(path, _)| path.clone())
                .collect(),
            notices: resolved
                .rejected()
                .iter()
                .map(|rejected| open_input_error_key(rejected.error()))
                .collect(),
        }
    }

    /// 指定启动首窗要打开的已解析路径。
    pub(crate) fn with_paths(paths: Vec<PathBuf>) -> Self {
        Self {
            paths,
            notices: Vec::new(),
        }
    }

    /// 启动后依次打开的绝对路径。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// 第一条被拒绝输入的反馈键；全部有效时为 `None`。
    pub(crate) fn first_notice(&self) -> Option<&'static str> {
        self.notices.first().copied()
    }
}

pub(crate) fn open_initial_window(
    cx: &mut App,
    copy: NativeWindowCopy,
    preferences: preferences::Preferences,
    theme_root: Option<PathBuf>,
    workspace: WorkspaceStartup,
    window_id: WindowId,
    initial_open: InitialOpen,
) -> Result<Option<TabId>, String> {
    cx.bind_keys([
        KeyBinding::new("cmd-n", NewDocument, Some("M1Window")),
        KeyBinding::new("cmd-shift-n", NewWindow, Some("M1Window")),
        KeyBinding::new("cmd-t", NewTab, Some("M1Window")),
        KeyBinding::new("cmd-shift-]", NextTab, Some("M1Window")),
        KeyBinding::new("cmd-shift-[", PreviousTab, Some("M1Window")),
        KeyBinding::new("cmd-o", OpenDocument, Some("M1Window")),
        KeyBinding::new("cmd-q", Quit, Some("M1Window")),
        KeyBinding::new("cmd-,", preferences::OpenPreferences, Some("M1Window")),
        KeyBinding::new(
            "escape",
            preferences::ClosePreferences,
            Some("M4Preferences"),
        ),
        KeyBinding::new("tab", FocusNext, Some("M4Preferences")),
        KeyBinding::new("shift-tab", FocusPrevious, Some("M4Preferences")),
        KeyBinding::new("cmd-s", SaveDocument, Some("M1Window")),
        KeyBinding::new("cmd-shift-s", SaveAs, Some("M1Window")),
        KeyBinding::new("cmd-.", CancelSaveWait, Some("M1Window")),
        KeyBinding::new("cmd-w", CloseDocument, Some("M1Window")),
        KeyBinding::new("tab", FocusNext, Some("M1Window")),
        KeyBinding::new("shift-tab", FocusPrevious, Some("M1Window")),
        KeyBinding::new("pageup", ReadPageUp, Some("M1Window")),
        KeyBinding::new("pagedown", ReadPageDown, Some("M1Window")),
        KeyBinding::new("home", ReadStart, Some("M1Window")),
        KeyBinding::new("end", ReadEnd, Some("M1Window")),
        KeyBinding::new("escape", CancelNavigation, Some("M1Window")),
        KeyBinding::new("cmd-x", Cut, Some("M2Editor")),
        KeyBinding::new("cmd-c", Copy, Some("M2Editor")),
        KeyBinding::new("cmd-v", Paste, Some("M2Editor")),
        KeyBinding::new("cmd-shift-v", PastePlain, Some("M2Editor")),
        KeyBinding::new("cmd-a", SelectAll, Some("M2Editor")),
        KeyBinding::new("cmd-z", Undo, Some("M2Editor")),
        KeyBinding::new("cmd-shift-z", Redo, Some("M2Editor")),
        KeyBinding::new("cmd-f", OpenFind, Some("M1Window")),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-b"
            } else {
                "ctrl-b"
            },
            markdown_commands::Bold,
            Some("M2Editor"),
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-i"
            } else {
                "ctrl-i"
            },
            markdown_commands::Italic,
            Some("M2Editor"),
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-k"
            } else {
                "ctrl-k"
            },
            markdown_commands::Link,
            Some("M2Editor"),
        ),
    ]);
    #[cfg(debug_assertions)]
    cx.bind_keys([
        KeyBinding::new("cmd-alt-l", ReportLayout, Some("M1Window")),
        KeyBinding::new("cmd-alt-p", ToggleImagePreview, Some("M1Window")),
        KeyBinding::new("cmd-alt-h", ToggleHighlight, Some("M1Window")),
        KeyBinding::new("cmd-alt-t", ToggleTableEnhancement, Some("M1Window")),
        KeyBinding::new("cmd-alt-y", CycleCodeTheme, Some("M1Window")),
        KeyBinding::new("cmd-alt-u", CycleCodeMode, Some("M1Window")),
        KeyBinding::new("cmd-alt-a", CycleAppAppearance, Some("M1Window")),
    ]);
    // 字体失效触发只在两个验证环境变量齐全时绑定；生产没有任何快捷键。
    if font_invalidate::FontInvalidation::from_env().is_some() {
        cx.bind_keys([KeyBinding::new(
            "cmd-alt-i",
            InvalidateFont,
            Some("M1Window"),
        )]);
    }
    let bounds = Bounds::centered(None, size(px(960.0), px(640.0)), cx);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                #[cfg(target_os = "macos")]
                titlebar: Some(gpui::TitlebarOptions {
                    appears_transparent: true,
                    traffic_light_position: Some(gpui::point(px(15.), px(12.))),
                    ..Default::default()
                }),
                #[cfg(target_os = "macos")]
                app_owns_titlebar_drag: true,
                ..WindowOptions::default()
            },
            move |window, cx| {
                window.set_window_title(copy.title.as_ref());
                let entity = cx.new(|cx| {
                    NativeDocumentWindow::new(
                        copy,
                        preferences,
                        theme_root,
                        workspace,
                        window_id,
                        initial_open,
                        window,
                        cx,
                    )
                });
                let weak = entity.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |this, cx| this.request_window_close(window, cx))
                        .unwrap_or(true)
                });
                entity
            },
        )
        .map_err(|error| error.to_string())?;
    let tab = handle
        .read(cx)
        .ok()
        .and_then(|window| window.state.active_tab());
    Ok(tab)
}

fn effective_content_mode(preference: AppearanceMode, native: WindowAppearance) -> AppearanceMode {
    match preference {
        AppearanceMode::FollowSystem => match native {
            WindowAppearance::Light | WindowAppearance::VibrantLight => AppearanceMode::Light,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => AppearanceMode::Dark,
        },
        explicit => explicit,
    }
}

/// 已发布外观模式对应的原生窗口外观；随系统返回 `None`，交回平台跟踪。
///
/// 应用级设置只有一个所有者，因此原生外观也是应用级的：任一窗口发布
/// 新值后，所有原生窗口在下一帧按同一外观绘制。
pub(crate) fn platform_appearance(mode: AppearanceMode) -> Option<WindowAppearance> {
    match mode {
        AppearanceMode::FollowSystem => None,
        AppearanceMode::Light | AppearanceMode::Sepia => Some(WindowAppearance::Light),
        AppearanceMode::Dark => Some(WindowAppearance::Dark),
    }
}

/// 单个图片标签的窗口侧运行时：解码结果与在途加载任务。
///
/// 路径、视口与阶段由 [`ImageTabs`] 中的预览槽持有；这里只保存不能跨标签
/// 复用、也不参与纯视口计算的 GPUI 对象。
struct ImageRuntime {
    tab: TabId,
    image: Option<Arc<gpui::RenderImage>>,
    task: Option<(u64, Task<()>)>,
}

/// 一次图片读取：标签、请求编号、路径、文件版本与插件代次。
struct ImageLoad {
    tab: TabId,
    request: u64,
    path: PathBuf,
    version: FileVersion,
    generation: u64,
}

struct NativeDocumentWindow {
    /// macOS 菜单是整个应用共用的。这里只保存 GPUI 窗口身份，不另存菜单快照。
    #[cfg(target_os = "macos")]
    menu_window: gpui::WindowId,
    copy: NativeWindowCopy,
    preferences: preferences::Preferences,
    /// 设置目录派生的主题根；新建窗口沿用它。
    theme_root: Option<PathBuf>,
    settings_button_focus: FocusHandle,
    /// 关闭询问三按钮的焦点；顺序为保存、放弃更改、取消。
    close_prompt_save_focus: FocusHandle,
    close_prompt_discard_focus: FocusHandle,
    close_prompt_cancel_focus: FocusHandle,
    state: NativeOpenCoordinator,
    focus: FocusHandle,
    brand: Arc<Image>,
    dialog_task: Option<Task<()>>,
    dialog_return_focus: Option<FocusHandle>,
    /// 侧栏拖宽的偏好写盘防抖；其余离散变更立即写盘。
    workspace_write_task: Option<Task<()>>,
    read_task: Option<Task<()>>,
    save_task: Option<Task<()>>,
    autosave_task: Option<Task<()>>,
    autosave_enabled: bool,
    /// 恢复计时槽代次；与 `recovery_task` 一一对应，迟到回调不得清除新任务。
    recovery_slot: recovery_slot::RecoverySlot,
    recovery_task: Option<Task<()>>,
    /// 启动扫描任务；每窗口只派生一次。
    startup_scan_task: Option<Task<()>>,
    /// 启动恢复面板的恢复/丢弃任务；面板保证同时只有一个。
    recovery_panel_task: Option<Task<()>>,
    /// 本窗持有的恢复记录认领；随面板活动条目取得与归还。
    recovery_claims: RecoveryClaims,
    external_task: Option<Task<()>>,
    activation_subscription: Option<Subscription>,
    appearance_subscription: Option<Subscription>,
    parse_task: Option<Task<()>>,
    /// 每窗最多一个只析构不可变值的回收任务；不回调窗口，也不排队。
    reader_retirement: Option<Task<()>>,
    find_panel: Option<(Entity<FindPanel>, Subscription)>,
    find_return_focus: Option<FocusHandle>,
    find_replace_task: Option<Task<()>>,
    started: Instant,
    loaded_name: Option<SharedString>,
    reader: Option<ReaderSurface>,
    source_input_site: Option<editable_input::SourceInputSite>,
    /// 各后台源码标签暂存的最小输入站点；无平台帧、文本或排队键入。
    suspended_source_inputs: Vec<(TabId, editable_input::SuspendedSourceInput)>,
    visual_input_restore: Option<edit_actions::VisualInputRestore>,
    protected_source_location: Option<edit_actions::ProtectedSourceLocation>,
    format_preview: Option<markdown_commands::FormatPreview>,
    table_menu: Option<table_commands::TableMenu>,
    code_language_menu: Option<code_controls::LanguageMenu>,
    code_copy_receipt: Option<code_controls::CopyReceipt>,
    asset_preview: asset_preview::AssetPreview,
    highlight_work: code_highlight::HighlightWork,
    diagram_settings: diagram_settings::DiagramSettings,
    diagram_output: Option<diagram_output::DiagramOutput>,
    document_export: document_export::DocumentExport,
    themes: theme_host::ThemeHost,
    formula_settings: formula_settings::FormulaSettings,
    /// 链接/图片编辑弹窗；确认前不改文档。
    insert_dialog: Option<insert_dialog::InsertDialog>,
    /// 正文右键菜单；绑定打开时的文档工作版本。
    context_menu: Option<context_menu::ContextMenu>,
    toolbar_menu: Option<toolbar::ToolbarMenu>,
    /// 图片复制任务；同时只允许一个在途读取。
    image_task: Option<Task<()>>,
    /// 图片另存为任务；与复制分开，避免互相清除。
    image_save_task: Option<Task<()>>,
    editor_focus: editable_input::EditorFocus,
    wrap_preference: Option<readonly_hit::WrapPreference>,
    input_frame: Option<editable_input::InputFrame>,
    composing_input_frame: Option<editable_input::InputFrame>,
    input_task: Option<Task<()>>,
    input_scheduler: editable_input::InputScheduler,
    next_reader_generation: u64,
    statistics: Option<(DocumentId, SharedString, SharedString)>,
    statistics_task: Option<(DocumentId, Task<()>)>,
    fonts: FontEnvironment,
    bundled_themes: Option<theme_assets::ThemeLibrary>,
    appearance: theme_style::NativeTheme,
    appearance_key: Option<theme_style::AppearanceKey>,
    probe: Option<probe::ProbeState>,
    evidence: Option<readonly_evidence::SharedEvidence>,
    /// 显式启用的 M2 状态采样；只在 `ALINE_M2_EVIDENCE_DIR` 存在时创建。
    m2_evidence: Option<m2_evidence::M2Evidence>,
    /// 显式启用的 M6 呈现取证；只在 `ALINE_M6_PRESENTATION_EVIDENCE_DIR` 存在时创建。
    presentation_evidence: Option<presentation_evidence::PresentationEvidence>,
    font_invalidation: Option<font_invalidate::FontInvalidation>,
    /// 正文图片预算；生产默认不注入，只有显式设置后才解码图片。
    media_budget: Option<crate::media::MediaBudget>,
    /// 内容插件呈现配置：六开关、高亮两维与应用外观。
    content_plugins: code_palette::ContentPluginConfig,
    /// 内置插件门控；建窗先按有效设置发布启用集合。
    plugins: PluginGate,
    /// 逐标签图片预览槽：每个图片标签独立保存路径、视口与阶段。
    image_tabs: ImageTabs,
    /// 图片标签的窗口侧运行时；按标签 ID 与槽一一对应。
    image_runtime: Vec<ImageRuntime>,
    /// 左键拖拽平移的上一个位置。
    preview_drag: Option<(f32, f32)>,
    /// 标签栏横向滚动；滚轮按轴映射驱动，不显示滚动条。
    tab_scroll: ScrollHandle,
    /// 上一帧用于滚动揭示的活动标签；避免每帧重复滚动。
    tab_reveal: tab_bar::TabReveal,
    /// 标签列表面板是否打开。
    tab_list_open: bool,
    /// 文件/大纲侧栏：偏好、树、扫描队列、揭示与拖宽锚点。
    sidebar: workspace_sidebar::WorkspaceSidebar,
    /// 操作结果浮层队列；与提示条槽互不影响，各自消长。
    toasts: toast::ToastQueue,
    /// 已安排的浮层到期时刻；用于避免重复安排定时器。
    toast_expiry_at: Option<Instant>,
}

/// 状态栏模式按钮的目标模式：两种视图互为切换目标。
const fn toggled_mode(mode: EditorMode) -> EditorMode {
    match mode {
        EditorMode::Visual => EditorMode::Source,
        EditorMode::Source => EditorMode::Visual,
    }
}

/// 只有窗口没有任何标签（包括未命名文档标签）时，画布才显示空状态页。
const fn start_page_visible(tab_count: usize) -> bool {
    tab_count == 0
}

impl NativeDocumentWindow {
    fn system_appearance_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.preferences.settings().effective();
        let mode = effective_content_mode(settings.appearance.mode, window.appearance());
        if mode == self.content_plugins.app_mode {
            return;
        }
        self.content_plugins.app_mode = mode;
        self.synchronize_appearance(window, cx);
        cx.notify();
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "窗口构造同时装配偏好、启动工作区与待打开队列"
    )]
    fn new(
        copy: NativeWindowCopy,
        preferences: preferences::Preferences,
        theme_root: Option<PathBuf>,
        workspace: WorkspaceStartup,
        window_id: WindowId,
        initial_open: InitialOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // 文件区悬停由渲染层处理；键盘焦点进入/离开整棵子树由焦点订阅驱动树头显隐。
        let sidebar_focus = cx.focus_handle();
        let sidebar_subscriptions = vec![
            cx.on_focus_in(&sidebar_focus, window, |this, _, cx| {
                this.sidebar.set_focus_inside(true, cx);
            }),
            cx.on_focus_out(
                &sidebar_focus,
                window,
                |this, _event: gpui::FocusOutEvent, _, cx| {
                    this.sidebar.set_focus_inside(false, cx);
                },
            ),
        ];
        cx.on_release(|this, cx| {
            // 后台完成不会再送达本窗：先归还应用级恢复认领。
            this.release_recovery_claims(cx);
            if this.state.closed {
                return;
            }
            // 平台已释放窗口：只清干净文档的恢复材料，脏文档留给下次启动恢复。
            this.state.finalize_release();
            this.drain_retired(cx);
        })
        .detach();
        let settings = preferences.settings().effective();
        let mut fonts = FontEnvironment::new();
        fonts.activate_bundled(cx.text_system().as_ref(), BUNDLED_FONTS);
        // 首个 Markdown 标签由协调器随窗口建立；后续标签由标签宿主分配。
        let mut state = NativeOpenCoordinator::new(window_id, open_limits());
        state.set_large_document_source_threshold(
            settings.editor.large_document_source_threshold_bytes,
        );
        if let Some(image_settings) = preferences::image_settings(&settings.images.directory) {
            state.publish_image_settings(image_settings);
        }
        state.set_feedback_opt(match fonts.status() {
            FontStatus::RegisterFailed | FontStatus::Rejected => Some("font.register_failed"),
            FontStatus::FamilyMissing => Some("font.family_missing"),
            FontStatus::System | FontStatus::Active => None,
        });
        let content_plugins = code_palette::ContentPluginConfig {
            plugins: settings.plugins,
            highlight: settings.highlight,
            app_theme: settings.appearance.theme,
            app_mode: effective_content_mode(settings.appearance.mode, window.appearance()),
        };
        let initial = preferences.settings();
        let mut diagram_settings = diagram_settings::DiagramSettings::default();
        diagram_settings.apply_preferences(&initial.diagram);
        let mut document_export = document_export::DocumentExport::default();
        document_export.apply_preferences(initial.export);
        let mut formula_settings = formula_settings::FormulaSettings::default();
        formula_settings.apply_preferences(initial.formula);
        let mut state = Self {
            #[cfg(target_os = "macos")]
            menu_window: window.window_handle().window_id(),
            copy,
            preferences,
            theme_root: theme_root.clone(),
            settings_button_focus: cx.focus_handle().tab_stop(true),
            close_prompt_save_focus: cx.focus_handle().tab_stop(true),
            close_prompt_discard_focus: cx.focus_handle().tab_stop(true),
            close_prompt_cancel_focus: cx.focus_handle().tab_stop(true),
            state,
            focus,
            brand: shell::brand_icon(),
            dialog_task: None,
            dialog_return_focus: None,
            workspace_write_task: None,
            read_task: None,
            save_task: None,
            autosave_task: None,
            autosave_enabled: settings.general.autosave,
            recovery_slot: recovery_slot::RecoverySlot::new(),
            recovery_task: None,
            startup_scan_task: None,
            recovery_panel_task: None,
            recovery_claims: RecoveryClaims::default(),
            external_task: None,
            activation_subscription: None,
            appearance_subscription: None,
            parse_task: None,
            reader_retirement: None,
            find_panel: None,
            find_return_focus: None,
            find_replace_task: None,
            started: Instant::now(),
            loaded_name: None,
            reader: None,
            source_input_site: None,
            suspended_source_inputs: Vec::new(),
            visual_input_restore: None,
            protected_source_location: None,
            format_preview: None,
            table_menu: None,
            code_language_menu: None,
            code_copy_receipt: None,
            asset_preview: asset_preview::AssetPreview::new(),
            highlight_work: code_highlight::HighlightWork::default(),
            diagram_settings,
            diagram_output: None,
            document_export,
            themes: theme_host::ThemeHost::new(theme_root),
            formula_settings,
            insert_dialog: None,
            context_menu: None,
            toolbar_menu: None,
            image_task: None,
            image_save_task: None,
            editor_focus: editable_input::EditorFocus::default(),
            wrap_preference: None,
            input_frame: None,
            composing_input_frame: None,
            input_task: None,
            input_scheduler: editable_input::InputScheduler::new(),
            next_reader_generation: 0,
            statistics: None,
            statistics_task: None,
            fonts,
            bundled_themes: theme_assets::ThemeLibrary::load()
                .map_err(|err| {
                    eprintln!("内置主题资源校验失败：{err}");
                })
                .ok(),
            appearance: Default::default(),
            appearance_key: None,
            probe: probe::ProbeState::from_env(),
            evidence: readonly_evidence::ReadonlyEvidence::from_env(),
            m2_evidence: m2_evidence::M2Evidence::from_env(),
            presentation_evidence: presentation_evidence::PresentationEvidence::from_env(),
            font_invalidation: font_invalidate::FontInvalidation::from_env(),
            media_budget: Some(native_media_budget()),
            content_plugins,
            plugins: {
                // 注册失败只让对应能力留在 UnknownCapability，不影响文档与会话。
                let mut gate = PluginGate::with_builtin_providers().unwrap_or_default();
                gate.publish_enabled(crate::enabled_capabilities(content_plugins.plugins));
                gate
            },
            image_tabs: ImageTabs::new(),
            image_runtime: Vec::new(),
            preview_drag: None,
            tab_scroll: ScrollHandle::new(),
            tab_reveal: tab_bar::TabReveal::default(),
            tab_list_open: false,
            sidebar: workspace_sidebar::WorkspaceSidebar::new(sidebar_focus, sidebar_subscriptions),
            toasts: toast::ToastQueue::new(),
            toast_expiry_at: None,
        };
        state.apply_workspace_startup(&workspace, window, cx);
        let initial_notice = initial_open.first_notice();
        let start_untitled = initial_open.paths().is_empty();
        state.state.queue_open_paths(initial_open.paths);
        if let Some(notice) = initial_notice {
            state.publish_feedback(notice, cx);
        }
        if state.probe.is_some() {
            cx.spawn_in(window, async move |weak, cx| {
                let mut last = std::time::Instant::now();
                let mut max_gap_ns = 0u128;
                loop {
                    let finished =
                        weak.update_in(cx, |this, window, cx| this.probe_tick(window, cx));
                    let again = matches!(finished, Ok(false));
                    let gap = last.elapsed().as_nanos();
                    last = std::time::Instant::now();
                    max_gap_ns = max_gap_ns.max(gap);
                    if !again {
                        break;
                    }
                    cx.background_executor().timer(probe::PROBE_TICK).await;
                }
                eprintln!(
                    "m1-probe event_loop_gap_ns={max_gap_ns} tick_ns={}",
                    probe::PROBE_TICK.as_nanos()
                );
            })
            .detach();
        }
        // M2 取证只在显式请求时运行：周期采样真实文档状态，不触发任何文档动作。
        if state.m2_evidence.is_some() {
            cx.spawn_in(window, async move |weak, cx| {
                loop {
                    let keep = weak.update_in(cx, |this, _window, _cx| {
                        let Some(evidence) = this.m2_evidence.as_mut() else {
                            return false;
                        };
                        if let Some(document) = this
                            .state
                            .session_mut()
                            .and_then(|session| session.document_mut())
                        {
                            evidence.sample(document);
                        }
                        true
                    });
                    if !matches!(keep, Ok(true)) {
                        break;
                    }
                    cx.background_executor()
                        .timer(m2_evidence::SAMPLE_TICK)
                        .await;
                }
            })
            .detach();
        }
        // M6 呈现取证只按固定间隔把内存中的帧记录交给后台追加，不驱动绘制。
        if state.presentation_evidence.is_some() {
            cx.spawn_in(window, async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(presentation_evidence::FLUSH_TICK)
                        .await;
                    let keep = weak.update_in(cx, |this, _window, cx| {
                        this.flush_presentation_evidence(cx);
                        this.presentation_evidence.is_some()
                    });
                    if !matches!(keep, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
        }
        // `observe_window_activation` 的激活只标记 active、不立即回调；注册安全，
        // 且不做初始检查（Ruling W4-30）。
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            this.editor_activation(window, cx);
            if window.is_window_active() {
                // 另一窗口可能安装了不同的命令或启用状态，即使本窗本身没有编辑。
                #[cfg(target_os = "macos")]
                this.update_menu(cx);
                this.check_external(ExternalCheckIntent::Focus, window, cx);
            }
        });
        state.activation_subscription = Some(activation);
        let weak = cx.entity().downgrade();
        state.appearance_subscription =
            Some(window.observe_window_appearance(move |window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.system_appearance_changed(window, cx);
                });
            }));
        state.asset_preview.install_quit_hook(cx);
        state.update_menu(cx);
        state.initialize_themes(window, cx);
        // 生产恢复只接 HOME：配置失败也不影响内存文档与保存。扫描资格由应用级
        // 所有者裁决：第一个窗口发起，后续窗口只采纳已安装结果。
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let runtime = production_recovery(home.as_deref());
        if let Some(store) = state.state.install_recovery_runtime(runtime) {
            let begin = cx
                .global_mut::<RecoveryGlobal>()
                .with_mut(|owner| owner.begin_scan());
            if let Some(generation) = begin {
                let work = cx.background_executor().spawn(async move { store.scan() });
                state.startup_scan_task = Some(cx.spawn_in(window, async move |weak, cx| {
                    let result = work.await;
                    let _ = weak.update_in(cx, |this, _, cx| {
                        this.startup_scan_task = None;
                        let settled = cx
                            .global_mut::<RecoveryGlobal>()
                            .with_mut(|owner| owner.finish_scan(generation, result));
                        match settled {
                            RecoveryScanSettle::Installed { generation } => {
                                cx.global::<RecoveryGlobal>().with(|owner| {
                                    if let Some(scan) = owner.scan() {
                                        this.state.install_startup_scan(generation, scan);
                                    }
                                });
                            }
                            RecoveryScanSettle::Failed => this.state.startup_scan_failed(),
                            RecoveryScanSettle::Ignored => {}
                        }
                        this.update_menu(cx);
                        cx.notify();
                    });
                }));
            } else {
                // 其他窗口已开始或已安装扫描：直接采纳已安装结果。
                cx.global::<RecoveryGlobal>().with(|owner| {
                    if let (Some(generation), Some(scan)) = (owner.scan_generation(), owner.scan())
                    {
                        state.state.install_startup_scan(generation, scan);
                    }
                });
            }
        }
        // 启动首窗的命令行输入按队列串行打开；系统 URL 由应用级回调入队，
        // 这里轮询消费，保证平台回调本身不触碰窗口。
        state.pump_pending_open(window, cx);
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let keep = weak.update_in(cx, |this, window, cx| this.drain_open_urls(window, cx));
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        // 常规启动且没有显式打开文件时，首个标签按「新建文档」进入未命名文档编辑器，
        // 不再停留在只有空状态页、没有文档的悬浮标签。
        if start_untitled {
            state.new_document(&NewDocument, window, cx);
        }
        state
    }

    fn begin_document_selection(&mut self, cx: &mut Context<Self>) -> Option<OpenRequestId> {
        if self.dialog_task.is_some()
            || self.diagram_settings.importing()
            || self.themes.importing()
        {
            return None;
        }
        // 组合未结束时不开原生面板：面板会夺取焦点并打断组合，候选可能丢失。
        // 必须在 `request_open` 之前判定，否则旧请求已被取消、反馈也会被清空。
        if self.state.open_blocked_by_composition() {
            cx.notify();
            return None;
        }
        match self.state.request_open() {
            Ok(request) => Some(request),
            Err(error) => {
                self.publish_feedback(open_error_key(&error), cx);
                cx.notify();
                None
            }
        }
    }

    /// 新建窗口：沿用应用级已发布设置与主题根，窗口编号由宿主统一分配。
    fn new_window(&mut self, _: &NewWindow, _: &mut Window, cx: &mut Context<Self>) {
        let window_id = cx.default_global::<WindowIdentity>().allocate();
        let preferences = cx.global::<SettingsGlobal>().with(|owner| {
            self.preferences.for_new_window(
                owner.settings().clone(),
                owner.issues().to_vec(),
                owner.generation(),
            )
        });
        if let Err(error) = open_initial_window(
            cx,
            self.copy.clone(),
            preferences,
            self.theme_root.clone(),
            WorkspacePreferences::default().startup(),
            window_id,
            InitialOpen::default(),
        ) {
            eprintln!("m5-new-window open failed: {error}");
            self.publish_feedback("startup.window_failed", cx);
            cx.notify();
        }
    }

    /// 新建空标签；切换与新建共用未结算输入检查，避免切走时丢键。
    fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_change_tab(cx) {
            cx.notify();
            return;
        }
        if self.state.open_tab().is_some() {
            self.show_active_tab(window, cx);
        }
        self.update_menu(cx);
        cx.notify();
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_tab(true, window, cx);
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_tab(false, window, cx);
    }

    /// 循环切换相邻标签；单标签时没有目标，保持原状。
    fn switch_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_change_tab(cx) {
            cx.notify();
            return;
        }
        let Some(target) = self.state.adjacent_tab(forward) else {
            return;
        };
        if self.state.activate_tab(target) {
            self.show_active_tab(window, cx);
        }
        self.update_menu(cx);
        cx.notify();
    }

    /// 标签切换前置检查：在途输入先落定，拒绝时给出统一反馈。
    fn can_change_tab(&mut self, cx: &mut Context<Self>) -> bool {
        if self.has_unsettled_input() {
            self.publish_feedback("document.tab_busy", cx);
            return false;
        }
        true
    }

    /// 打开/新建未生效：撤销专为它新建的空标签并恢复原文档视图。
    fn abandon_open_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.revert_open_target().is_some() {
            self.show_active_tab(window, cx);
        }
    }

    fn new_document(&mut self, _: &NewDocument, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.save_busy() {
            self.publish_feedback("document.save_busy", cx);
            cx.notify();
            return;
        }
        if !self.can_change_tab(cx) {
            cx.notify();
            return;
        }
        // 活动标签已有文档时另建空标签，新建失败不得替换原文档。
        if !self.state.prepare_open_target() {
            self.update_menu(cx);
            cx.notify();
            return;
        }
        let Some(request) = self.begin_document_selection(cx) else {
            self.abandon_open_target(window, cx);
            self.update_menu(cx);
            cx.notify();
            return;
        };
        if let Some(job) = self.state.accept_untitled(&request) {
            self.start_read(job, window, cx);
        } else {
            self.abandon_open_target(window, cx);
        }
        self.update_menu(cx);
        cx.notify();
    }

    fn open_document(&mut self, _: &OpenDocument, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_change_tab(cx) {
            cx.notify();
            return;
        }
        if !self.state.prepare_open_target() {
            self.update_menu(cx);
            cx.notify();
            return;
        }
        let Some(request) = self.begin_document_selection(cx) else {
            self.abandon_open_target(window, cx);
            self.update_menu(cx);
            cx.notify();
            return;
        };
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(self.copy.open.clone()),
        });
        self.dialog_return_focus = window.focused(cx);
        self.dialog_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let selection = match selection.await {
                Ok(Ok(selection)) => selection.unwrap_or_default(),
                _ => Vec::new(),
            };
            let _ = weak.update_in(cx, |this, window, cx| {
                this.dialog_task = None;
                // 选择器只是收集输入：取消临时打开意图后统一走身份路由。
                let _ = this.state.cancel_open(&request);
                this.abandon_open_target(window, cx);
                if let Some(handle) = this.dialog_return_focus.take() {
                    handle.focus(window, cx);
                } else {
                    this.focus.focus(window, cx);
                }
                if selection.is_empty() {
                    // 取消选择器后继续消费排队中的外部打开请求，避免批次滞留。
                    this.pump_pending_open(window, cx);
                } else {
                    this.open_external_paths(OpenRequestSource::Menu, selection, window, cx);
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
        self.update_menu(cx);
        cx.notify();
    }

    /// 外部输入的统一身份路由：已在任一窗口打开则定位，未打开按来源落当前或新窗口。
    ///
    /// 平台回调只把原始输入入队；本方法只在窗口内执行，保证同一文件身份只对应
    /// 一个标签。拖入的预览扩展名保持既有图片插入语义，其余路径参与路由。
    fn open_external_paths(
        &mut self,
        source: OpenRequestSource,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> HostOpenAck {
        let (images, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|path| {
            source == OpenRequestSource::Drop && crate::image_preview::has_preview_extension(path)
        });
        if !images.is_empty() {
            self.drop_images(&images, window, cx);
        }
        if paths.is_empty() {
            return HostOpenAck::rejected("open-images-only");
        }
        let mut routed: Option<(WindowId, Option<TabId>)> = None;
        let mut focused: Option<(WindowId, TabId)> = None;
        let mut rejected: Option<&'static str> = None;
        let current = window.window_handle();
        let mut windows = vec![self.open_route_snapshot()];
        let mut handles = Vec::new();
        for handle in cx.windows() {
            if handle == current {
                continue;
            }
            let Some(typed) = handle.downcast::<NativeDocumentWindow>() else {
                continue;
            };
            let Ok(snapshot) = typed
                .read(cx)
                .map(NativeDocumentWindow::open_route_snapshot)
            else {
                continue;
            };
            handles.push((snapshot.window(), typed));
            windows.push(snapshot);
        }
        let routes = plan_open_routes(source, self.state.window(), &windows, &paths);
        for (path, route) in paths.into_iter().zip(routes) {
            match route {
                OpenRoute::Focus {
                    window: target_window,
                    tab,
                } => {
                    if target_window == self.state.window() {
                        if self.focus_external_tab(tab, window, cx) {
                            focused = Some((target_window, tab));
                        } else {
                            rejected = Some("tab-missing");
                        }
                    } else if let Some((_, handle)) = handles
                        .iter()
                        .find(|(window_id, _)| *window_id == target_window)
                    {
                        // 目标窗口有未结算输入时只给提示，不夺焦点也不改标签。
                        let activated = handle
                            .update(cx, |this, window, cx| {
                                this.focus_external_tab(tab, window, cx)
                            })
                            .unwrap_or(false);
                        if activated {
                            focused = Some((target_window, tab));
                        } else {
                            rejected = Some("window-busy");
                        }
                    } else {
                        rejected = Some("window-missing");
                    }
                }
                OpenRoute::OpenInCurrent => {
                    if source == OpenRequestSource::SystemUrl
                        && self.state.open_documents().is_empty()
                        && let Some(parent) = path.parent()
                    {
                        // 启动首窗为空时系统打开落在该窗，工作区定位到文件父目录。
                        self.set_workspace_root(Some(parent.to_path_buf()), window, cx);
                    }
                    self.state.queue_open_paths([path]);
                    if routed.is_none() {
                        routed = Some((self.state.window(), None));
                    }
                }
                OpenRoute::OpenInNewWindow => {
                    if let Some((window_id, tab)) = self.open_in_new_window(path, cx) {
                        if routed.is_none() {
                            routed = Some((window_id, tab));
                        }
                    } else {
                        rejected = Some("window-failed");
                    }
                }
                OpenRoute::DuplicateOfEarlier => {}
                OpenRoute::Pending => {
                    self.publish_feedback("document.tab_busy", cx);
                    rejected = Some("open-target-pending");
                    cx.notify();
                }
            }
        }
        self.pump_pending_open(window, cx);
        // 本窗新排入的路径在泵送后一定有活动标签；新窗口由其构造函数保证首个空标签。
        if let Some((target_window, tab)) = routed {
            let tab = if target_window == self.state.window() {
                self.state.active_tab().or(tab)
            } else {
                tab
            };
            return match tab {
                Some(tab) => HostOpenAck::routed(target_window.value(), tab.value()),
                None => HostOpenAck::rejected(rejected.unwrap_or("open-no-tab")),
            };
        }
        if let Some((target_window, tab)) = focused {
            return HostOpenAck::focused(target_window.value(), tab.value());
        }
        HostOpenAck::rejected(rejected.unwrap_or("open-duplicate"))
    }

    fn open_route_snapshot(&self) -> WindowDocuments {
        WindowDocuments::new(self.state.window(), self.state.open_documents()).with_pending(
            self.state
                .pending_read_targets()
                .chain(self.state.pending_save_targets()),
        )
    }

    fn focus_external_tab(
        &mut self,
        tab: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // 重复打开活动标签只应定位窗口，不能清掉该标签正在组合的输入。
        if self.state.active_tab() != Some(tab) {
            if !self.can_change_tab(cx) || !self.state.activate_tab(tab) {
                cx.notify();
                return false;
            }
            self.show_active_tab(window, cx);
        }
        window.activate_window();
        true
    }

    /// 为未打开的系统文件建立新窗口；工作区根取文件父目录，不写偏好。
    fn open_in_new_window(
        &mut self,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Option<(WindowId, Option<TabId>)> {
        let window_id = cx.default_global::<WindowIdentity>().allocate();
        let preferences = cx.global::<SettingsGlobal>().with(|owner| {
            self.preferences.for_new_window(
                owner.settings().clone(),
                owner.issues().to_vec(),
                owner.generation(),
            )
        });
        let mut workspace = WorkspacePreferences::default();
        workspace.set_last_root(path.parent().map(Path::to_path_buf));
        let workspace = workspace.startup();
        match open_initial_window(
            cx,
            self.copy.clone(),
            preferences,
            self.theme_root.clone(),
            workspace,
            window_id,
            InitialOpen::with_paths(vec![path]),
        ) {
            Ok(tab) => Some((window_id, tab)),
            Err(error) => {
                eprintln!("m5-external-open window failed: {error}");
                self.publish_feedback("startup.window_failed", cx);
                cx.notify();
                None
            }
        }
    }

    /// 串行消费已路由到本窗口的路径；一次只允许一个 Markdown 读取在途。
    fn pump_pending_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_task.is_some() || self.read_task.is_some() {
            return;
        }
        while let Some(path) = self.state.next_pending_open() {
            if !self.can_change_tab(cx) {
                self.state.requeue_pending_open(path);
                return;
            }
            if crate::image_preview::has_preview_extension(&path) {
                self.open_image(path, window, cx);
                continue;
            }
            if !self.state.prepare_open_target() {
                self.state.requeue_pending_open(path);
                return;
            }
            let Some(request) = self.begin_document_selection(cx) else {
                self.abandon_open_target(window, cx);
                self.state.requeue_pending_open(path);
                return;
            };
            let outcome = self.state.accept_dialog_routed(
                &request,
                Ok(Some(vec![path])),
                self.preview_enabled(),
            );
            match outcome {
                DialogOutcome::Read(job) => {
                    self.start_read(job, window, cx);
                    return;
                }
                DialogOutcome::Preview(path) => {
                    self.abandon_open_target(window, cx);
                    self.open_image(path, window, cx);
                }
                DialogOutcome::Rejected => self.abandon_open_target(window, cx),
            }
        }
    }

    /// 消费平台排队的外部打开批次；返回窗口是否仍存活。
    fn drain_open_urls(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !cx.has_global::<OpenRequestQueue>() {
            return true;
        }
        let queue = cx.global::<OpenRequestQueue>().clone();
        let cwd = std::env::current_dir().unwrap_or_default();
        let mut processed = false;
        while let Some(batch) = queue.pop() {
            processed = true;
            let ack = match batch.payload() {
                OpenRequestPayload::Activate => {
                    window.activate_window();
                    match self.state.active_tab() {
                        Some(tab) => HostOpenAck::focused(self.state.window().value(), tab.value()),
                        None => HostOpenAck::activated(self.state.window().value()),
                    }
                }
                OpenRequestPayload::Inputs(_) => {
                    let resolved = crate::resolve_open_inputs(batch.inputs(), &cwd);
                    if let Some(rejected) = resolved.rejected().first() {
                        self.publish_feedback(open_input_error_key(rejected.error()), cx);
                    }
                    if resolved.accepted().is_empty() {
                        let detail = resolved
                            .rejected()
                            .first()
                            .map_or("open-empty", |rejected| {
                                open_input_error_key(rejected.error())
                            });
                        HostOpenAck::rejected(detail)
                    } else {
                        self.open_external_paths(
                            batch.source(),
                            resolved.accepted().to_vec(),
                            window,
                            cx,
                        )
                    }
                }
            };
            batch.complete(ack);
        }
        if processed {
            self.update_menu(cx);
            cx.notify();
        }
        true
    }

    /// 把活动标签的会话呈现到窗口：有文档时重建阅读面，空标签回到无文档态。
    ///
    /// 切换不重写自动保存/恢复的到期时刻：后台标签的计时继续有效，窗口只
    /// 替换正文表面与焦点。
    fn show_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_statistics();
        self.clear_input_state();
        self.invalidate_document_export();
        self.invalidate_diagram_output();
        self.asset_preview.synchronize(None, cx);
        self.preview_drag = None;
        if let Some(tab) = self.active_image_tab() {
            self.show_image_tab(tab, window, cx);
            self.update_menu(cx);
            cx.notify();
            return;
        }
        let Some(generation) = self.next_reader_generation.checked_add(1) else {
            self.publish_feedback("open_error.internal", cx);
            cx.notify();
            return;
        };
        let metrics = self.reader_metrics(window);
        let prepared = self
            .state
            .session()
            .and_then(ReadonlySession::document)
            .map(|document| {
                ReaderSurface::new(
                    document,
                    generation,
                    self.evidence.clone(),
                    self.media_budget,
                )
                .and_then(|mut reader| {
                    reader.prepare(document, window, metrics, &self.appearance)?;
                    Ok(reader)
                })
            });
        match prepared {
            Some(Ok(reader)) => {
                reader.schedule_height_hint(window, cx);
                self.reader = Some(reader);
                self.next_reader_generation = generation;
                let (name, untitled) =
                    match self.state.session().and_then(ReadonlySession::document) {
                        Some(document) => (
                            self.state
                                .active_document_path()
                                .and_then(Path::file_name)
                                .map(|name| SharedString::from(name.to_string_lossy().into_owned()))
                                .unwrap_or_else(|| self.copy.recovery_unnamed.clone()),
                            document.path().as_os_str().is_empty(),
                        ),
                        None => (self.copy.recovery_unnamed.clone(), true),
                    };
                window.set_window_title(name.as_ref());
                self.loaded_name = Some(name);
                if untitled {
                    self.focus.focus(window, cx);
                }
                let stale_source = self
                    .state
                    .session()
                    .and_then(ReadonlySession::document)
                    .is_some_and(|document| {
                        document.is_editable()
                            && document.core().mode() == EditorMode::Source
                            && !document.is_parse_current()
                    });
                self.refresh_find(cx);
                if stale_source {
                    // 先登记当前草稿的解析，再按新请求代次重绑旧阅读行上的输入。
                    // 等待后台解析时，仍由现有正文输入处理器接收用户输入。
                    self.refresh_after_source_resume(window, cx);
                    let resumed = self.resume_source_input();
                    if !resumed && self.state.feedback.is_none() {
                        self.publish_feedback("document.source_input_waiting", cx);
                    }
                } else {
                    self.discard_active_suspended_source_input();
                    self.refresh_statistics(window, cx);
                }
            }
            Some(Err(error)) => {
                // 布局失败保留会话；提示错误而不是伪造空文档。
                self.reader = None;
                self.loaded_name = None;
                self.publish_feedback(layout_error_key(error), cx);
                window.set_window_title(self.copy.title.as_ref());
                self.refresh_find(cx);
            }
            None => {
                self.reader = None;
                self.loaded_name = None;
                window.set_window_title(self.copy.title.as_ref());
                self.refresh_find(cx);
            }
        }
        if self.state.feedback != Some("document.source_input_waiting") {
            self.focus.focus(window, cx);
        }
        self.update_menu(cx);
        cx.notify();
    }

    fn suspend_source_input(&mut self) {
        let Some(binding) = self.source_input_site.take() else {
            return;
        };
        // 调用时活动标签可能已变更，按输入站点原本的文档身份找到原槽。
        let Some((tab, document)) = self.state.sessions.owners().find_map(|owner| {
            let document = self.state.session_at(owner)?.document()?;
            (document.core().document_id() == binding.document_id())
                .then_some((owner.tab(), document))
        }) else {
            return;
        };
        self.suspended_source_inputs.retain(|(id, _)| *id != tab);
        if let Some(site) = editable_input::SuspendedSourceInput::suspend(binding, document) {
            self.suspended_source_inputs.push((tab, site));
        }
    }

    fn take_active_suspended_source_input(
        &mut self,
    ) -> Option<editable_input::SuspendedSourceInput> {
        let tab = self.state.active_tab()?;
        let index = self
            .suspended_source_inputs
            .iter()
            .position(|(id, _)| *id == tab)?;
        Some(self.suspended_source_inputs.swap_remove(index).1)
    }

    fn discard_active_suspended_source_input(&mut self) {
        self.take_active_suspended_source_input();
    }

    fn resume_source_input(&mut self) -> bool {
        let Some(site) = self.take_active_suspended_source_input() else {
            return false;
        };
        let Some(document) = self
            .state
            .session_mut()
            .and_then(ReadonlySession::document_mut)
        else {
            return false;
        };
        let Some(binding) = site.resume(document) else {
            return false;
        };
        if self.reader.as_ref().is_none_or(|reader| {
            reader
                .reveal_source_input_row(document, binding.reader_row())
                .is_err()
        }) {
            return false;
        }
        self.source_input_site = Some(binding);
        true
    }

    fn start_read(&mut self, job: ReadonlyOpenJob, window: &Window, cx: &mut Context<Self>) {
        self.state.read_target = job.path().map(Path::to_path_buf);
        // 新候选开始读取即作废当前统计：旧文档的数值不得伴随候选读取继续显示。
        self.invalidate_statistics();
        let dispatch_started = StageTimer::start();
        let work = cx.background_executor().spawn(async move {
            let dispatch_wait = dispatch_started.finish();
            let (mut completion, index) = job.run_preparing(ReaderSurface::prepare_index);
            completion.timings.dispatch_wait = dispatch_wait;
            (completion, index, StageTimer::start())
        });
        self.read_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let (mut completion, index, result_wait) = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                completion.timings.result_wait = result_wait.finish();
                let background = completion.timings;
                if let Some(probe) = this.probe.as_mut() {
                    probe.observe_candidate_error(completion.failure());
                }
                let generation = this.next_reader_generation.checked_add(1);
                let mut layout_timing = StageTiming::default();
                let mut adopt_started = None;
                let unsettled_input = this.has_unsettled_input();
                let metrics = this.reader_metrics(window);
                let (next, prepared) =
                    this.state
                        .read_finished(completion, unsettled_input, |document| {
                            let generation = generation.ok_or(LayoutError::GenerationExhausted)?;
                            let layout_started = StageTimer::start();
                            let result = index
                                .ok_or(LayoutError::StaleInput)
                                .and_then(|candidate| {
                                    ReaderSurface::from_open_index(
                                        candidate?,
                                        document,
                                        generation,
                                        this.evidence.clone(),
                                        this.media_budget,
                                    )
                                })
                                .and_then(|mut reader| {
                                    reader.prepare(document, window, metrics, &this.appearance)?;
                                    Ok((reader, generation))
                                });
                            layout_timing = layout_started.finish();
                            adopt_started = Some(StageTimer::start());
                            result
                        });
                let applied = prepared.is_some();
                if applied {
                    // 新文档接管窗口：旧文档的未完成输入、恢复计时与在途结果全部作废。
                    this.asset_preview.synchronize(None, cx);
                    this.invalidate_document_export();
                    this.invalidate_diagram_output();
                    this.clear_input_state();
                    // 先作废旧恢复任务槽，再为新文档布防；旧计时迟到回调随后被拒绝。
                    this.reset_recovery_tasks();
                    this.arm_recovery(window, cx);
                    // 替换前会话已取消旧恢复；退役与清理任务在同一后台链执行。
                    this.drain_retired(cx);
                }
                if let Some((reader, generation)) = prepared {
                    reader.schedule_height_hint(window, cx);
                    this.reader = Some(reader);
                    this.next_reader_generation = generation;
                    if let Some(document) =
                        this.state.session().and_then(|session| session.document())
                    {
                        let name = document
                            .path()
                            .file_name()
                            .map(|name| SharedString::from(name.to_string_lossy().into_owned()))
                            .unwrap_or_else(|| this.copy.recovery_unnamed.clone());
                        let untitled = document.path().as_os_str().is_empty();
                        window.set_window_title(name.as_ref());
                        this.loaded_name = Some(name);
                        if untitled {
                            // 打开落在文档标签；并存的图片标签不受影响。
                            this.focus.focus(window, cx);
                        }
                    }
                    this.refresh_find(cx);
                }
                let adopt_timing =
                    adopt_started.map_or_else(StageTiming::default, StageTimer::finish);
                if applied
                    && let (Some(evidence), Some(document)) = (
                        &this.evidence,
                        this.state.session().and_then(|session| session.document()),
                    )
                    && let Err(error) = evidence.borrow_mut().opened(document)
                {
                    eprintln!("m1-readonly-evidence open failed: {error}");
                }
                this.read_task = None;
                this.state.read_target = None;
                this.probe_read_finished(background, layout_timing, adopt_timing, applied, cx);
                match next {
                    Some(job) => this.start_read(job, window, cx),
                    None => {
                        // 新标签的打开未生效：撤销临时标签并恢复原文档，不得替换活跃文档。
                        if !applied && this.state.open_in_new_tab() {
                            this.abandon_open_target(window, cx);
                        }
                        this.refresh_statistics(window, cx);
                        // 串行队列：上一条读取结算后才继续下一条。
                        this.pump_pending_open(window, cx);
                    }
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
    }

    fn close_document(&mut self, _: &CloseDocument, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.state.active_tab() else {
            cx.notify();
            return;
        };
        self.tab_list_open = false;
        self.start_close_flow(CloseScope::Current, Some(tab), window, cx);
    }

    /// 文件菜单“关闭其他标签”：保留触发标签，按标签顺序处理其余项。
    fn close_other_tabs_action(
        &mut self,
        _: &CloseOtherTabs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.state.active_tab() else {
            cx.notify();
            return;
        };
        self.tab_list_open = false;
        self.start_close_flow(CloseScope::Others, Some(tab), window, cx);
    }

    /// 文件菜单“关闭全部标签”。
    fn close_all_tabs_action(
        &mut self,
        _: &CloseAllTabs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_list_open = false;
        self.start_close_flow(CloseScope::All, None, window, cx);
    }

    /// 开始一次关闭序列；已有序列时保持原序列不动。
    fn start_close_flow(
        &mut self,
        scope: CloseScope,
        requested: Option<TabId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.close_flow_active() {
            return;
        }
        if !self.state.begin_close_flow(scope, requested) {
            return;
        }
        self.pump_close_flow(window, cx);
    }

    /// Aline 菜单“退出”与 Cmd+Q：先按窗口顺序走完退出关闭范围，再请求平台退出。
    ///
    /// 平台退出通知不可延迟或否决，所以菜单与快捷键必须自己先执行同一套
    /// 逐标签保护；系统发起的终止仍只用于收尾。
    fn quit_app(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if cx.has_global::<QuitRun>() {
            return;
        }
        let current = window.window_handle();
        let mut states = Vec::new();
        let mut handles = Vec::new();
        for handle in cx.windows() {
            if handle == current {
                continue;
            }
            let typed = handle.downcast::<NativeDocumentWindow>();
            let state = match typed {
                Some(typed) => typed
                    .update(cx, |this, _window, _cx| this.quit_window_state())
                    .unwrap_or(QuitWindowState::Closed),
                // 非文档窗口没有标签可询问，随平台退出一起关闭。
                None => QuitWindowState::Empty,
            };
            states.push(state);
            handles.push(typed);
        }
        let current_state = self.quit_window_state();
        if current_state == QuitWindowState::Busy || states.contains(&QuitWindowState::Busy) {
            return;
        }
        cx.set_global(QuitRun {
            sequence: QuitSequence::new(states),
            handles,
        });
        // 当前窗口先处理，其余窗口按打开顺序随后推进。
        if current_state == QuitWindowState::Ready {
            match self.start_quit_close_flow(window, cx) {
                QuitStart::Started => return,
                QuitStart::Busy => {
                    cx.remove_global::<QuitRun>();
                    return;
                }
                QuitStart::Skipped => {}
            }
        }
        advance_quit_run(cx);
    }

    /// 本窗口在退出序列中的状态；忙窗不能被跳过。
    fn quit_window_state(&self) -> QuitWindowState {
        if self.state.close_flow_active() {
            QuitWindowState::Busy
        } else if self.state.closed {
            QuitWindowState::Closed
        } else if self.state.tab_count() == 0 {
            QuitWindowState::Empty
        } else {
            QuitWindowState::Ready
        }
    }

    /// 开始本窗口的退出关闭流程；空窗与已结算窗口跳过，忙窗让路。
    fn start_quit_close_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) -> QuitStart {
        if self.state.close_flow_active() {
            return QuitStart::Busy;
        }
        if self.state.closed || self.state.tab_count() == 0 {
            return QuitStart::Skipped;
        }
        self.tab_list_open = false;
        if !self.state.begin_close_flow(CloseScope::Quit, None) {
            return QuitStart::Skipped;
        }
        self.pump_close_flow(window, cx);
        QuitStart::Started
    }

    /// 原生关窗：干净且可同步完成的整窗序列直接放行，其余先否决再异步推进。
    fn request_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.state.closed {
            return true;
        }
        // 关窗先落定侧栏拖宽的防抖写入，避免最后一次宽度变化丢失。
        self.flush_workspace_preferences_save(cx);
        // 已有任意关闭序列（含正在进行的整窗序列）都由它继续推进，不能再开第二队列。
        if self.state.close_flow_active() {
            return false;
        }
        if !self.state.begin_close_flow(CloseScope::Window, None) {
            return false;
        }
        let Some(progress) = self.run_close_flow_step(CloseFlowStep::Advance, cx) else {
            return false;
        };
        let finished_window = matches!(
            progress.action(),
            CloseFlowAction::Finished(finished)
                if matches!(finished.scope(), CloseScope::Window | CloseScope::Quit)
        );
        self.apply_close_flow_progress(progress, false, window, cx);
        finished_window && self.state.closed
    }

    /// 关闭询问的选择：交给协调器推进序列，再按宿主动作执行。
    pub(super) fn resolve_close_prompt_choice(
        &mut self,
        choice: CloseChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.close_flow_prompt().is_none() {
            return;
        }
        let Some(progress) = self.run_close_flow_step(CloseFlowStep::Resolve(choice), cx) else {
            return;
        };
        self.apply_close_flow_progress(progress, true, window, cx);
    }

    /// 推进关闭序列并收集取证；一次推进最多释放一个活动文档。
    ///
    /// 取证器只在显式启用时存在；正常启动不产生额外 I/O，也不改变推进结果。
    fn run_close_flow_step(
        &mut self,
        step: CloseFlowStep,
        cx: &mut Context<Self>,
    ) -> Option<CloseFlowProgress> {
        self.sample_m2_evidence();
        self.flush_presentation_evidence(cx);
        let busy = self.input_scheduler.close_flow_input_busy(&self.state);
        let active = self.state.active_tab();
        let readonly = self.evidence.clone();
        let mut m2 = self.m2_evidence.take();
        let (progress, batch, m2_closed) = {
            let mut capture = CloseEvidenceCapture::new(active, readonly, m2.as_mut());
            let progress = match step {
                CloseFlowStep::Advance => {
                    Some(self.state.advance_close_flow(busy, |tab, document| {
                        capture.before_close(tab, document);
                    }))
                }
                CloseFlowStep::Resolve(choice) => {
                    self.state
                        .resolve_close_flow(choice, busy, |tab, document| {
                            capture.before_close(tab, document);
                        })
                }
                CloseFlowStep::SaveResult { owner, outcome } => {
                    self.state
                        .close_flow_save_result(owner, outcome, busy, |tab, document| {
                            capture.before_close(tab, document);
                        })
                }
            };
            (progress, capture.take_batch(), capture.m2_closed)
        };
        self.m2_evidence = if m2_closed { None } else { m2 };
        self.write_close_evidence(batch, cx);
        progress
    }

    /// 在渲染边界记录当帧身份；未启用时不分配记录，也不修改 Metal 标签。
    fn record_presentation_frame(&mut self, window: &mut Window) -> Option<u64> {
        let evidence = self.presentation_evidence.as_mut()?;
        let document = self.state.session().and_then(ReadonlySession::document);
        let document_id = document.map(|document| document.core().document_id());
        let revision = document.map_or(0, |document| document.core().version().revision().value());
        let mode = match document.map(|document| document.core().mode()) {
            Some(EditorMode::Visual) => "visual",
            Some(EditorMode::Source) => "source",
            None => "none",
        };
        let viewport = window.viewport_size();
        let frame_id = evidence.record(
            window.window_handle().window_id().as_u64(),
            document_id,
            mode,
            revision,
            f32::from(viewport.width),
            f32::from(viewport.height),
        );
        if let Some(trace) = evidence.resource_frame(frame_id) {
            self.asset_preview.trace = Some(trace.clone());
            if let Some(reader) = &self.reader {
                reader.resource_frame(trace);
            }
        }
        if mode == "none"
            && let Some(probe) = &mut self.probe
        {
            probe.observe_close(frame_id, || {
                self.state.tab_count() == 0 && self.state.session().is_none()
            });
        }
        window.set_diagnostic_frame_id(frame_id);
        Some(frame_id)
    }

    /// 探针退出前同步落盘，避免后台批次尚未写完就销毁窗口证据。
    fn flush_presentation_evidence_blocking(&mut self) {
        let Some(evidence) = self.presentation_evidence.as_mut() else {
            return;
        };
        if let Err(error) = evidence.finish_resources() {
            eprintln!("m6-resource-evidence: {error}");
        }
        while let Some(batch) = evidence.take_pending() {
            if batch.write().is_err() {
                eprintln!("m6-presentation-evidence final write failed");
            }
        }
    }

    /// 把当前缓冲交给后台追加；绘制线程不做文件 I/O。
    fn flush_presentation_evidence(&mut self, cx: &mut Context<Self>) {
        let Some(batch) = self
            .presentation_evidence
            .as_mut()
            .and_then(presentation_evidence::PresentationEvidence::take_pending)
        else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                if batch.write().is_err() {
                    eprintln!("m6-presentation-evidence write failed");
                }
            })
            .detach();
    }

    /// 关闭前补采一次活动文档状态，保留旧关闭路径的最终采样语义。
    fn sample_m2_evidence(&mut self) {
        if let Some(evidence) = self.m2_evidence.as_mut()
            && let Some(document) = self
                .state
                .session_mut()
                .and_then(ReadonlySession::document_mut)
        {
            evidence.sample(document);
        }
    }

    /// 把关闭时抓取的取证包交给后台写盘；只创建新文件，失败不伪造。
    fn write_close_evidence(&self, batch: CloseEvidenceBatch, cx: &mut Context<Self>) {
        for packet in batch.readonly {
            cx.background_executor()
                .spawn(async move {
                    if packet.write(true).is_err() {
                        eprintln!("m1-readonly-evidence write failed");
                    }
                })
                .detach();
        }
        for packet in batch.m2 {
            cx.background_executor()
                .spawn(async move {
                    if packet.write().is_err() {
                        eprintln!("m2-evidence write failed");
                    }
                })
                .detach();
        }
    }

    /// 重新推进关闭序列：先重试挂起保存，再读取条件。
    fn pump_close_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.close_flow_active() {
            return;
        }
        if let Some((tab, owner, started)) = self.state.close_flow_pending_save() {
            if !started && self.state.save_host_idle() {
                self.start_close_flow_save(tab, owner, window, cx);
            }
            return;
        }
        let Some(progress) = self.run_close_flow_step(CloseFlowStep::Advance, cx) else {
            return;
        };
        self.apply_close_flow_progress(progress, true, window, cx);
    }

    /// 应用一次关闭推进：清理已关闭标签的窗口运行时，再执行后续动作。
    fn apply_close_flow_progress(
        &mut self,
        progress: CloseFlowProgress,
        remove_window: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let action = progress.action().clone();
        if !matches!(action, CloseFlowAction::Stopped(_)) {
            // 关闭序列的中间状态不再显示上一轮保存成功等旧反馈。
            self.publish_feedback_opt(None, cx);
        }
        let mut closed_any = false;
        let mut active_closed = false;
        for closed in progress.closed() {
            self.image_tabs.remove(closed.tab());
            self.remove_image_runtime(closed.tab());
            closed_any = true;
            active_closed |= closed.was_active();
        }
        if closed_any {
            self.tab_list_open = false;
            self.drain_retired(cx);
        }
        if active_closed {
            self.show_active_tab(window, cx);
            self.reschedule_sessions(window, cx);
        }
        match action {
            CloseFlowAction::Prompt => self.focus_close_prompt(window, cx),
            CloseFlowAction::Save { tab, owner } => {
                self.start_close_flow_save(tab, owner, window, cx)
            }
            CloseFlowAction::Wait => {
                self.update_menu(cx);
                cx.notify();
            }
            CloseFlowAction::Finished(finished) => {
                self.finish_close_flow(finished, remove_window, window, cx)
            }
            CloseFlowAction::Stopped(stopped) => self.stop_close_flow(stopped, window, cx),
            CloseFlowAction::None => {
                self.update_menu(cx);
                cx.notify();
            }
        }
    }

    /// 为关闭序列的保存步骤激活目标标签并发起既有保存意图。
    ///
    /// 保存意图只按活动文档工作，所以先绕开用户切换拦截激活目标；输入已在
    /// 序列推进前结算，这里换视图不会丢待发布键入。
    fn start_close_flow_save(
        &mut self,
        tab: TabId,
        owner: SessionOwner,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((pending_tab, pending_owner, started)) = self.state.close_flow_pending_save()
        else {
            return;
        };
        if pending_tab != tab || pending_owner != owner || started {
            return;
        }
        if !self.state.force_activate_tab(tab) {
            self.feed_close_flow_save_outcome(owner, SaveOutcome::Failed, window, cx);
            return;
        }
        self.show_active_tab(window, cx);
        let Some(intent) = self.state.request_save_intent() else {
            // 等待类拒绝由后续等待结算继续；真正拒绝（宿主已空闲）按保存失败停止。
            if self.state.save_host_idle() {
                self.feed_close_flow_save_outcome(owner, SaveOutcome::Failed, window, cx);
            }
            return;
        };
        self.run_save_intent(intent, window, cx);
        self.update_menu(cx);
        cx.notify();
    }

    /// 把关闭保存的结算交回序列；迟到或非当前保存的结果被忽略。
    fn feed_close_flow_save_outcome(
        &mut self,
        owner: SessionOwner,
        outcome: SaveOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(progress) =
            self.run_close_flow_step(CloseFlowStep::SaveResult { owner, outcome }, cx)
        else {
            return;
        };
        self.apply_close_flow_progress(progress, true, window, cx);
    }

    /// 关闭序列全部完成：整窗范围销毁窗口，退出范围交给平台退出，其余恢复焦点与计时。
    fn finish_close_flow(
        &mut self,
        finished: CloseFinished,
        remove_window: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_list_open = false;
        self.drain_retired(cx);
        match self.state.finish_close_flow_scope(finished.scope()) {
            CloseFlowFinish::QuitApplication => {
                self.autosave_task = None;
                self.reset_recovery_tasks();
                // 窗口留给平台退出统一收尾；这里只推进下一个窗口或请求退出。
                cx.defer(advance_quit_run);
                return;
            }
            CloseFlowFinish::CloseWindow => {
                self.autosave_task = None;
                self.reset_recovery_tasks();
                if remove_window {
                    window.remove_window();
                }
                return;
            }
            CloseFlowFinish::Restore => {}
        }
        if let Some(tab) = finished.focus()
            && self.state.active_tab() != Some(tab)
        {
            let _ = self.state.activate_tab(tab);
        }
        self.show_active_tab(window, cx);
        self.reschedule_sessions(window, cx);
        self.update_menu(cx);
        cx.notify();
    }

    /// 关闭序列停止：保留停止标签及其后标签，按原因显示反馈并聚焦原活动项。
    ///
    /// 任何关闭序列的停止都取消尚未完成的退出序列：保护行为不能因等待而被绕过。
    fn stop_close_flow(
        &mut self,
        stopped: CloseStopped,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cx.has_global::<QuitRun>() {
            cx.remove_global::<QuitRun>();
        }
        self.state.settle_close_flow_stop(&stopped);
        self.show_active_tab(window, cx);
        self.reschedule_sessions(window, cx);
        self.update_menu(cx);
        cx.notify();
    }

    /// 按剩余会话重排自动保存与恢复计时；不改写任何文档的到期时刻。
    fn reschedule_sessions(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.arm_autosave(window, cx);
        if !self.recovery_slot.can_arm() {
            return;
        }
        let now = self.now_millis();
        let Some((_, deadline)) = self.state.recovery_next() else {
            return;
        };
        self.spawn_recovery_timer(deadline.saturating_sub(now), window, cx);
    }

    /// 预览视口：窗口逻辑尺寸减去工具栏与状态栏。
    fn current_preview_viewport(&self, window: &Window) -> PreviewViewport {
        let size = window.viewport_size();
        let area_width = self.content_area_width(f32::from(size.width));
        let (width, height) = preview_viewport(area_width, f32::from(size.height));
        PreviewViewport::new(width, height)
    }

    /// 图片预览能力当前是否可用（已注册且已启用）。
    fn preview_enabled(&self) -> bool {
        self.plugins
            .check_capability(CapabilityId::IMAGE_PREVIEW)
            .is_ok()
    }

    /// 当前内容插件呈现状态；每帧传给阅读面，不驻留在阅读面内。
    fn reader_plugin_state(&self) -> readonly_reader::ReaderPluginState {
        readonly_reader::ReaderPluginState {
            code_palette: self.appearance.code_palette().filter(|_| {
                self.plugins
                    .check_capability(CapabilityId::HIGHLIGHT)
                    .is_ok()
            }),
            highlight_generation: self.plugins.highlight_generation(),
            table_enhancements: self.content_plugins.table_enhancements(),
        }
    }

    /// 活动标签是图片时返回其标签 ID。
    fn active_image_tab(&self) -> Option<TabId> {
        let tab = self.state.active_tab()?;
        (self.state.tab_kind(tab) == Some(TabKind::Image)).then_some(tab)
    }

    /// 图片标签的窗口运行时；未登记时为 `None`。
    fn image_runtime(&self, tab: TabId) -> Option<&ImageRuntime> {
        self.image_runtime.iter().find(|runtime| runtime.tab == tab)
    }

    /// 取得或建立图片标签的运行时。
    fn image_runtime_mut(&mut self, tab: TabId) -> &mut ImageRuntime {
        let index = self
            .image_runtime
            .iter()
            .position(|runtime| runtime.tab == tab)
            .unwrap_or_else(|| {
                self.image_runtime.push(ImageRuntime {
                    tab,
                    image: None,
                    task: None,
                });
                self.image_runtime.len() - 1
            });
        &mut self.image_runtime[index]
    }

    /// 关闭标签后移除其运行时；迟到的加载结果随任务一起作废。
    fn remove_image_runtime(&mut self, tab: TabId) {
        self.image_runtime.retain(|runtime| runtime.tab != tab);
    }

    /// 活动图片标签的预览快照；非图片标签返回空阶段。
    fn active_preview_state(&self) -> (PreviewPhase, Option<PreviewView>, Option<PreviewFailure>) {
        let Some(tab) = self.active_image_tab() else {
            return (PreviewPhase::Closed, None, None);
        };
        let Some(slot) = self.image_tabs.slot(tab) else {
            return (PreviewPhase::Closed, None, None);
        };
        (slot.phase(), slot.view().copied(), slot.failure())
    }

    /// 打开图片：建立或复用标签，随后按该标签的视口开始加载。
    fn open_image(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.preview_enabled() {
            self.publish_feedback("open_error.preview_blocked", cx);
            self.update_menu(cx);
            cx.notify();
            return;
        }
        // 同一文件的不同词法写法（别名、`.` 段、符号链接目录）合并到同一标签。
        let resolved = std::fs::canonicalize(&path).unwrap_or(path);
        if self.state.open_image_tab(resolved).is_none() {
            self.update_menu(cx);
            cx.notify();
            return;
        }
        self.show_active_tab(window, cx);
    }

    /// 呈现图片标签：标题取文件名，视口按当前窗口重算，尚未加载则开始读取。
    fn show_image_tab(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.reader = None;
        self.loaded_name = None;
        let path = self.state.image_tab_path(tab).map(Path::to_path_buf);
        match path.as_deref().and_then(Path::file_name) {
            Some(name) => window.set_window_title(name.to_string_lossy().as_ref()),
            None => window.set_window_title(self.copy.title.as_ref()),
        }
        let viewport = self.current_preview_viewport(window);
        self.image_tabs.ensure(tab).set_viewport(viewport);
        let closed = self
            .image_tabs
            .slot(tab)
            .is_some_and(|slot| slot.phase() == PreviewPhase::Closed);
        if closed && let Some(path) = path {
            let generation = self.plugins.plugin_generation();
            match file_version(&path) {
                Some(version) => self.start_image_load(tab, path, version, generation, window, cx),
                None => {
                    // 元数据都读不到时不必进入后台：直接给可重试的读取失败。
                    if let Some(slot) = self.image_tabs.slot_mut(tab) {
                        let request =
                            slot.open(path, FileVersion::new(0, None), generation, viewport);
                        if let Some(request) = request {
                            let _ = slot.accept_failed(request, PreviewFailure::Io);
                        }
                    }
                    self.publish_feedback(PreviewFailure::Io.key(), cx);
                }
            }
        }
        self.focus.focus(window, cx);
    }

    /// 开始读取图片标签；完成时按标签与请求编号回填槽与解码结果。
    fn start_image_load(
        &mut self,
        tab: TabId,
        path: PathBuf,
        version: FileVersion,
        generation: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let viewport = self.current_preview_viewport(window);
        let Some(request) = self
            .image_tabs
            .open(tab, path.clone(), version, generation, viewport)
        else {
            // 同一标签同一路径：保留当前模式、缩放与平移，只按新视口重算。
            return;
        };
        self.spawn_preview_load(
            ImageLoad {
                tab,
                request,
                path,
                version,
                generation,
            },
            window,
            cx,
        );
    }

    /// 后台读取并校验图片；结果连同完成时的文件版本按标签交回槽复验。
    fn spawn_preview_load(&mut self, load: ImageLoad, window: &Window, cx: &mut Context<Self>) {
        let ImageLoad {
            tab,
            request,
            path,
            version,
            generation,
        } = load;
        let budget = self.media_budget;
        let delay = preview_load_delay_from_env();
        let load_path = path.clone();
        let timer = delay.map(|delay| cx.background_executor().timer(delay));
        let work = cx.background_executor().spawn(async move {
            if let Some(timer) = timer {
                timer.await;
            }
            let result = crate::body_image::resolve_local_image(&load_path, budget);
            let after = file_version(&load_path);
            (result, after)
        });
        let task = cx.spawn_in(window, async move |weak, cx| {
            let (snapshot, after) = work.await;
            let result = match (snapshot, after) {
                (Ok(image), Some(after)) if after == version => {
                    let size =
                        ImageSize::new(image.dimensions().width(), image.dimensions().height());
                    let format = image.format();
                    let animated = image.frames() > 1;
                    let task = cx
                        .update(|_, app| {
                            spawn_decode(image.into_bytes(), format, animated, None, app)
                        })
                        .ok()
                        .flatten();
                    match (task, size) {
                        (Some(task), Some(size)) => task
                            .await
                            .map(|decoded| (decoded, size, after))
                            .map_err(|_| PreviewFailure::Unsupported),
                        _ => Err(PreviewFailure::Unsupported),
                    }
                }
                (Ok(_), _) => Err(PreviewFailure::Changed),
                (Err(error), _) => Err(failure_from_body_image(error)),
            };
            let _ = weak.update_in(cx, |this, _window, cx| {
                let Some(runtime) = this
                    .image_runtime
                    .iter_mut()
                    .find(|runtime| runtime.tab == tab)
                else {
                    // 标签已关闭：迟到结果不再可达。
                    return;
                };
                if runtime
                    .task
                    .as_ref()
                    .is_none_or(|(pending, _)| *pending != request)
                {
                    return;
                }
                runtime.task = None;
                // 停用预览会撤回本请求。其他插件开关不改变已读取的本地图像。
                if !this.preview_enabled() {
                    return;
                }
                match result {
                    Ok((image, size, after)) => {
                        let accepted = this.image_tabs.slot_mut(tab).is_some_and(|slot| {
                            slot.accept_loaded(request, generation, size, after)
                        });
                        if let Some(runtime) = this
                            .image_runtime
                            .iter_mut()
                            .find(|runtime| runtime.tab == tab)
                        {
                            runtime.image = accepted.then_some(image);
                        }
                    }
                    Err(error) => {
                        if let Some(slot) = this.image_tabs.slot_mut(tab) {
                            let _ = slot.accept_failed(request, error);
                        }
                        if let Some(runtime) = this
                            .image_runtime
                            .iter_mut()
                            .find(|runtime| runtime.tab == tab)
                        {
                            runtime.image = None;
                        }
                    }
                }
                cx.notify();
            });
        });
        let runtime = self.image_runtime_mut(tab);
        runtime.image = None;
        runtime.task = Some((request, task));
        self.update_menu(cx);
        cx.notify();
    }

    /// 关闭图片标签：不询问保存，焦点交给相邻标签。
    fn close_image_tab(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.close_tab(tab) {
            self.image_tabs.remove(tab);
            self.remove_image_runtime(tab);
            let state = &self.state;
            self.image_tabs.retain(|open| state.has_tab(open));
            self.show_active_tab(window, cx);
            self.reschedule_sessions(window, cx);
        }
        self.update_menu(cx);
        cx.notify();
    }

    /// 失败后按当前文件版本重试该标签。
    fn retry_preview(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.preview_enabled() {
            self.publish_feedback("open_error.preview_blocked", cx);
            cx.notify();
            return;
        }
        let Some(slot) = self.image_tabs.slot(tab) else {
            return;
        };
        let Some(path) = slot.path().map(Path::to_path_buf) else {
            return;
        };
        let Some(version) = file_version(&path) else {
            self.publish_feedback(PreviewFailure::Io.key(), cx);
            cx.notify();
            return;
        };
        let viewport = self.current_preview_viewport(window);
        let generation = self.plugins.plugin_generation();
        let request = self
            .image_tabs
            .slot_mut(tab)
            .and_then(|slot| slot.retry(version, generation, viewport));
        if let Some(request) = request {
            self.spawn_preview_load(
                ImageLoad {
                    tab,
                    request,
                    path,
                    version,
                    generation,
                },
                window,
                cx,
            );
        }
    }

    /// 预览工具按钮动作；缩放边界与关闭都经过同一入口。
    fn preview_control(
        &mut self,
        control: PreviewControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.active_image_tab() else {
            return;
        };
        match control {
            PreviewControl::Fit => {
                if let Some(slot) = self.image_tabs.slot_mut(tab) {
                    slot.fit();
                }
            }
            PreviewControl::ActualSize => {
                if let Some(slot) = self.image_tabs.slot_mut(tab) {
                    slot.actual_size();
                }
            }
            PreviewControl::ZoomIn => {
                let outcome = self.image_tabs.slot_mut(tab).and_then(PreviewSlot::zoom_in);
                if outcome.is_some_and(|outcome| outcome.at_limit) {
                    self.publish_feedback("preview.zoom_limit", cx);
                }
            }
            PreviewControl::ZoomOut => {
                let outcome = self
                    .image_tabs
                    .slot_mut(tab)
                    .and_then(PreviewSlot::zoom_out);
                if outcome.is_some_and(|outcome| outcome.at_limit) {
                    self.publish_feedback("preview.zoom_limit", cx);
                }
            }
            PreviewControl::Retry => self.retry_preview(tab, window, cx),
            PreviewControl::Close => {
                self.close_image_tab(tab, window, cx);
                return;
            }
        }
        cx.notify();
    }

    /// 预览状态文案：就绪显示百分比，其余显示对应说明。
    fn preview_state_label(
        &self,
        phase: PreviewPhase,
        view: Option<&PreviewView>,
        failure: Option<PreviewFailure>,
    ) -> SharedString {
        match phase {
            PreviewPhase::Closed => SharedString::from(""),
            PreviewPhase::Loading => self.copy.preview_loading.clone(),
            PreviewPhase::Disabled => self.copy.preview_disabled.clone(),
            PreviewPhase::Failed => failure
                .and_then(|failure| self.copy.errors.get(failure.key()).cloned())
                .unwrap_or_else(|| self.copy.preview_label.clone()),
            PreviewPhase::Ready => view.map_or_else(
                || self.copy.preview_loading.clone(),
                |view| self.copy.preview_percent(view.percent()),
            ),
        }
    }

    /// 预览工具按钮：可聚焦、Tab 可达，Enter/Space 与点击等价。
    fn preview_button(
        &self,
        id: &'static str,
        label: SharedString,
        enabled: bool,
        control: PreviewControl,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let colors = self.appearance.field_colors();
        div()
            .id(id)
            .aria_label(label.clone())
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(colors.border))
            .text_xs()
            .text_color(rgb(if enabled {
                colors.text
            } else {
                colors.secondary
            }))
            .when(enabled, |button| {
                button
                    .focusable()
                    .tab_stop(true)
                    .role(Role::Button)
                    .focus(move |style| style.border_color(rgb(colors.accent)))
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgba(colors.hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.preview_control(control, window, cx);
                    }))
                    .on_key_down(cx.listener(
                        move |this, event: &gpui::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                                this.preview_control(control, window, cx);
                                cx.stop_propagation();
                            }
                        },
                    ))
            })
            .child(label)
            .into_any_element()
    }

    /// 工具栏内的预览控件：适应、1:1、缩放、百分比、重试与关闭。
    fn render_preview_controls(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let colors = self.appearance.field_colors();
        let (phase, view, failure) = self.active_preview_state();
        let ready = phase == PreviewPhase::Ready;
        div()
            .flex()
            .items_center()
            .gap_1()
            .pl_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(colors.secondary))
                    .child(self.copy.preview_label.clone()),
            )
            .child(self.preview_button(
                "preview-fit",
                self.copy.preview_fit.clone(),
                ready,
                PreviewControl::Fit,
                cx,
            ))
            .child(self.preview_button(
                "preview-actual",
                self.copy.preview_actual_size.clone(),
                ready,
                PreviewControl::ActualSize,
                cx,
            ))
            .child(self.preview_button(
                "preview-zoom-out",
                self.copy.preview_zoom_out.clone(),
                ready,
                PreviewControl::ZoomOut,
                cx,
            ))
            .child(
                div()
                    .min_w(px(44.0))
                    .text_center()
                    .text_xs()
                    .text_color(rgb(colors.secondary))
                    .child(self.preview_state_label(phase, view.as_ref(), failure)),
            )
            .child(self.preview_button(
                "preview-zoom-in",
                self.copy.preview_zoom_in.clone(),
                ready,
                PreviewControl::ZoomIn,
                cx,
            ))
            .when(phase == PreviewPhase::Failed, |row| {
                row.child(self.preview_button(
                    "preview-retry",
                    self.copy.preview_retry.clone(),
                    true,
                    PreviewControl::Retry,
                    cx,
                ))
            })
            .child(self.preview_button(
                "preview-close",
                self.copy.preview_close.clone(),
                true,
                PreviewControl::Close,
                cx,
            ))
            .into_any_element()
    }

    /// 预览视口：整块内容区，图片按缩放尺寸居中并按平移偏移绘制。
    fn render_preview(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let colors = self.appearance.field_colors();
        let Some(tab) = self.active_image_tab() else {
            return div().into_any_element();
        };
        let (phase, view, failure) = self.active_preview_state();
        let mut area = div()
            .id("image-preview")
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(colors.surface))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    this.preview_drag =
                        Some((f32::from(event.position.x), f32::from(event.position.y)));
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                let Some((last_x, last_y)) = this.preview_drag else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.preview_drag = None;
                    return;
                }
                let x = f32::from(event.position.x);
                let y = f32::from(event.position.y);
                this.preview_drag = Some((x, y));
                let Some(tab) = this.active_image_tab() else {
                    return;
                };
                if let Some(slot) = this.image_tabs.slot_mut(tab)
                    && slot.pan_by(x - last_x, y - last_y)
                {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.preview_drag = None;
                }),
            )
            .on_scroll_wheel(cx.listener(|this, event: &gpui::ScrollWheelEvent, _, cx| {
                let (dx, dy) = preview_scroll_delta(event.delta);
                if let Some(tab) = this.active_image_tab()
                    && let Some(slot) = this.image_tabs.slot_mut(tab)
                    && slot.pan_by(dx, dy)
                {
                    cx.notify();
                }
                cx.stop_propagation();
            }));
        let image = self
            .image_runtime(tab)
            .and_then(|runtime| runtime.image.as_ref());
        if let (Some(image), Some(view)) = (image, view) {
            let source = image.clone();
            let scale = view.scale();
            let width = view.image().width() as f32 * scale;
            let height = view.image().height() as f32 * scale;
            let pan = view.pan();
            let viewport = view.viewport();
            area = area.child(
                img(source)
                    .id("preview-image")
                    .absolute()
                    .left(px((viewport.width() - width) / 2.0 + pan.x()))
                    .top(px((viewport.height() - height) / 2.0 + pan.y()))
                    .w(px(width))
                    .h(px(height))
                    .object_fit(ObjectFit::Fill),
            );
        } else {
            let mut message = div()
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .w_full()
                .h_full()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(colors.text))
                        .child(self.preview_state_label(phase, view.as_ref(), failure)),
                );
            if let Some(path) = self.image_tabs.slot(tab).and_then(PreviewSlot::path) {
                message = message.child(
                    div()
                        .text_xs()
                        .text_color(rgb(colors.secondary))
                        .child(SharedString::from(path.display().to_string())),
                );
            }
            area = area.child(message);
        }
        area.into_any_element()
    }

    /// 插件开关（debug 取证入口）：关闭转说明状态，重新启用按 PL-03 恢复。
    #[cfg(debug_assertions)]
    fn toggle_image_preview(
        &mut self,
        _: &ToggleImagePreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let enabled = !self.preview_enabled();
        self.content_plugins.plugins.image_preview = enabled;
        let generation = self
            .plugins
            .publish_enabled(crate::enabled_capabilities(self.content_plugins.plugins));
        self.apply_preview_enabled(enabled, generation, window, cx);
        self.update_menu(cx);
        cx.notify();
    }

    fn apply_preview_enabled(
        &mut self,
        enabled: bool,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !enabled {
            // 停用保留每个标签的路径与视口；解码结果与在途任务全部撤回。
            self.image_tabs.disable_all();
            self.image_runtime.clear();
            self.preview_drag = None;
        } else {
            let viewport = self.current_preview_viewport(window);
            let outcomes = self
                .image_tabs
                .enable_all(generation, viewport, |_, path| file_version(path));
            for outcome in outcomes {
                match outcome.outcome {
                    PreviewEnable::Idle => {}
                    PreviewEnable::Failed(failure) => {
                        self.remove_image_runtime(outcome.tab);
                        self.publish_feedback(failure.key(), cx);
                    }
                    PreviewEnable::Loading(request) => {
                        if let Some(version) = outcome.version {
                            self.spawn_preview_load(
                                ImageLoad {
                                    tab: outcome.tab,
                                    request,
                                    path: outcome.path,
                                    version,
                                    generation,
                                },
                                window,
                                cx,
                            );
                        }
                    }
                }
            }
        }
    }

    /// 插件开关（debug 取证入口）：高亮关闭后代码块按 PL-02 回退内容主题，
    /// 独立配置保留且在重新启用时按当前有效配置恢复。
    #[cfg(debug_assertions)]
    fn toggle_highlight(&mut self, _: &ToggleHighlight, _: &mut Window, cx: &mut Context<Self>) {
        let enabled = self.content_plugins.toggle_highlight();
        let generation = self
            .plugins
            .publish_enabled(crate::enabled_capabilities(self.content_plugins.plugins));
        eprintln!(
            "m4-highlight enabled={enabled} plugin_generation={generation} theme={} mode={} app={:?}/{:?} palette_bg={:06X}",
            self.content_plugins.highlight.code_theme.token(),
            self.content_plugins.highlight.code_mode.token(),
            self.content_plugins.app_theme,
            self.content_plugins.app_mode,
            self.content_plugins
                .palette()
                .map_or(0, |palette| palette.background),
        );
        cx.notify();
    }

    /// 插件开关（debug 取证入口）：表格增强关闭只移除悬停插入按钮。
    #[cfg(debug_assertions)]
    fn toggle_table_enhancement(
        &mut self,
        _: &ToggleTableEnhancement,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let enabled = self.content_plugins.toggle_table();
        let generation = self
            .plugins
            .publish_enabled(crate::enabled_capabilities(self.content_plugins.plugins));
        eprintln!("m4-table enabled={enabled} plugin_generation={generation}");
        cx.notify();
    }

    /// 主题维度（debug 取证入口）：推进代码主题家族并推进主题代次。
    #[cfg(debug_assertions)]
    fn cycle_code_theme(&mut self, _: &CycleCodeTheme, _: &mut Window, cx: &mut Context<Self>) {
        let choice = self.content_plugins.cycle_code_theme();
        let generation = self.plugins.advance_theme_generation();
        eprintln!(
            "m4-code-theme choice={} theme_generation={generation} app={:?}/{:?} palette_bg={:06X}",
            choice.token(),
            self.content_plugins.app_theme,
            self.content_plugins.app_mode,
            self.content_plugins
                .palette()
                .map_or(0, |palette| palette.background),
        );
        cx.notify();
    }

    /// 模式维度（debug 取证入口）：推进代码高亮模式并推进主题代次。
    #[cfg(debug_assertions)]
    fn cycle_code_mode(&mut self, _: &CycleCodeMode, _: &mut Window, cx: &mut Context<Self>) {
        let choice = self.content_plugins.cycle_code_mode();
        let generation = self.plugins.advance_theme_generation();
        eprintln!(
            "m4-code-mode choice={} theme_generation={generation} app={:?}/{:?} palette_bg={:06X}",
            choice.token(),
            self.content_plugins.app_theme,
            self.content_plugins.app_mode,
            self.content_plugins
                .palette()
                .map_or(0, |palette| palette.background),
        );
        cx.notify();
    }

    /// 应用外观（debug 取证入口）：四家族 × 三模式推进，供“跟随”维度取证。
    #[cfg(debug_assertions)]
    fn cycle_app_appearance(
        &mut self,
        _: &CycleAppAppearance,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (theme, mode) = self.content_plugins.cycle_appearance();
        let generation = self.plugins.advance_theme_generation();
        eprintln!(
            "m4-app-appearance theme={theme:?} mode={mode:?} theme_generation={generation} theme_choice={} mode_choice={} palette_bg={:06X}",
            self.content_plugins.highlight.code_theme.token(),
            self.content_plugins.highlight.code_mode.token(),
            self.content_plugins
                .palette()
                .map_or(0, |palette| palette.background),
        );
        cx.notify();
    }

    /// 显式保存：已有目标直接写盘，无目标或待重试迁移走各自入口。
    fn save_document(&mut self, _: &SaveDocument, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(intent) = self.state.request_save_intent() {
            self.run_save_intent(intent, window, cx);
        }
        self.update_menu(cx);
        cx.notify();
    }

    /// 另存为：总是先请求系统选择器；忙碌/只读由协调器反馈。
    fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(intent) = self.state.request_save_as_intent() {
            self.run_save_intent(intent, window, cx);
        }
        self.update_menu(cx);
        cx.notify();
    }

    /// 保存意图分派：写盘、图片迁移与目标选择器都在宿主派生。
    fn run_save_intent(&mut self, intent: SaveIntent, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(intent, SaveIntent::Save(_) | SaveIntent::Migrate(_))
            && let Some((_, owner, false)) = self.state.close_flow_pending_save()
        {
            // 真正交给写盘或迁移后才算关闭保存开始；选择目标阶段仍可取消。
            self.state.mark_close_flow_save_started(owner);
        }
        match intent {
            SaveIntent::Save(job) => self.start_save(job, window, cx),
            SaveIntent::Migrate(job) => self.start_association(job, window, cx),
            SaveIntent::ChooseTarget(kind) => self.begin_target_dialog(kind, window, cx),
        }
    }

    /// 打开保存位置选择器；初始目录与建议名在进入异步前算好。
    fn begin_target_dialog(
        &mut self,
        kind: WriteKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog_task.is_some() {
            return;
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let Some((directory, suggested)) = self.state.save_target_plan(home.as_deref()) else {
            if matches!(self.state.save_host, SaveHost::ReadyTarget(_)) {
                self.state.save_host = SaveHost::Idle;
            }
            self.update_menu(cx);
            cx.notify();
            return;
        };
        let Some(request) = self.state.begin_target_selection(kind) else {
            self.update_menu(cx);
            cx.notify();
            return;
        };
        let selection = cx.prompt_for_new_path(&directory, Some(&suggested));
        let return_focus = window.focused(cx);
        self.dialog_return_focus = return_focus.clone();
        self.dialog_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let selection = match selection.await {
                Ok(Ok(selection)) => Ok(selection),
                _ => Err(()),
            };
            let _ = weak.update_in(cx, |this, window, cx| {
                this.dialog_task = None;
                if !this.state.target_selection_matches(&request) {
                    // 同一旧请求在文档替换后也必须退出 Choosing；新请求不受影响。
                    this.state.finish_target_selection(&request, Err(()), 0);
                    this.dialog_return_focus = None;
                    return;
                }
                let now = this.now_millis();
                let selection_for_close = selection.clone();
                // 选择器返回时重新比较所有窗口；同一主线程回调内立即登记文档关联。
                let mut taken = false;
                let selection = selection.and_then(|path| {
                    if let Some(path) = &path {
                        let target = crate::document::resolve_target(path).map_err(|_| ())?;
                        taken = this
                            .state
                            .save_target_taken(target.key(), this.state.active_tab())
                            || cx
                                .windows()
                                .into_iter()
                                .filter(|handle| *handle != window.window_handle())
                                .filter_map(|handle| handle.downcast::<NativeDocumentWindow>())
                                .any(|handle| {
                                    handle.read(cx).map_or(true, |other| {
                                        other.state.save_target_taken(target.key(), None)
                                    })
                                });
                        if taken {
                            return Err(());
                        }
                    }
                    Ok(path)
                });
                if let Some(intent) = this.state.finish_target_selection(&request, selection, now) {
                    this.run_save_intent(intent, window, cx);
                } else if this.state.close_flow_active()
                    && this.state.save_host_idle()
                    && let Some((_, owner, false)) = this.state.close_flow_pending_save()
                {
                    // 关闭保存的目标选择被取消/失败或关联建立被拒绝：按保存问题停止。
                    let outcome = match &selection_for_close {
                        Ok(None) | Err(()) => SaveOutcome::SelectorCancelled,
                        Ok(Some(_)) => SaveOutcome::Failed,
                    };
                    this.feed_close_flow_save_outcome(owner, outcome, window, cx);
                }
                if taken {
                    this.publish_feedback("document.save_target_taken", cx);
                }
                if let Some(focus) = this.dialog_return_focus.take().or(return_focus.clone()) {
                    focus.focus(window, cx);
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
        self.update_menu(cx);
        cx.notify();
    }

    /// 载入磁盘内容；检查结算后按结果刷新派生视图。
    fn load_disk(&mut self, _: &LoadDisk, window: &mut Window, cx: &mut Context<Self>) {
        self.check_external(ExternalCheckIntent::Reload, window, cx);
    }

    /// 确认以磁盘观察为新基线，随后走既有保存发布本地文本。
    fn confirm_overwrite(
        &mut self,
        _: &ConfirmOverwrite,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.check_external(ExternalCheckIntent::Overwrite, window, cx);
    }

    /// 用户显式重试磁盘检查。
    fn retry_external_check(
        &mut self,
        _: &RetryExternalCheck,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.check_external(ExternalCheckIntent::Retry, window, cx);
    }

    /// 收起冲突呈现；冲突状态与暂停保持。
    fn dismiss_conflict(&mut self, _: &DismissConflict, _: &mut Window, cx: &mut Context<Self>) {
        self.state.dismiss_external();
        self.update_menu(cx);
        cx.notify();
    }

    /// 宿主串行执行一次外改检查；Focus 入口静默。
    fn check_external(
        &mut self,
        intent: ExternalCheckIntent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let owner = self.state.owner();
        self.check_external_for(owner, intent, window, cx);
    }

    /// 宿主串行执行指定标签的外改检查；回执只结算原文档。
    fn check_external_for(
        &mut self,
        owner: SessionOwner,
        intent: ExternalCheckIntent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.external_task.is_some() || self.state.external_checking {
            return; // 宿主串行，同一时刻只跑一次检查
        }
        let Some(job) = self.state.request_external_check_at(owner, intent) else {
            self.update_menu(cx);
            cx.notify();
            return;
        };
        let work = cx.background_executor().spawn(async move { job.run() });
        self.external_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let completion = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.external_task = None;
                let now_millis =
                    u64::try_from(this.started.elapsed().as_millis()).unwrap_or(u64::MAX);
                let outcome = this
                    .state
                    .external_check_finished(owner, completion, now_millis);
                if let Some(key) = outcome.feedback {
                    this.publish_feedback(key, cx);
                }
                if owner == this.state.owner() && outcome.refresh {
                    // 重载已关闭旧块。重新解析之前撤销旧投影的回调资格。
                    this.input_frame = None;
                    this.composing_input_frame = None;
                    this.source_input_site = None;
                    this.wrap_preference = None;
                    this.visual_input_restore = this
                        .state
                        .session()
                        .and_then(|s| s.document())
                        .filter(|d| {
                            d.core().mode() == EditorMode::Visual && this.focus.is_focused(window)
                        })
                        .map(edit_actions::VisualInputRestore::new);
                    this.refresh_after_edit(window, cx);
                }
                if outcome.start_save
                    && let Some(job) = this.state.request_save_at(owner)
                {
                    this.start_save_for(owner, job, window, cx);
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
    }

    /// 返回窗口启动以来的单调毫秒；饱和转换避免长期运行溢出。
    fn now_millis(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// 记录一次内容活动并确保有且只有一个待办唤醒任务。
    fn note_document_activity(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.check_diagram_output();
        if !self.autosave_enabled {
            return;
        }
        let now = self.now_millis();
        if let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
        {
            document.note_document_activity(now);
        } else {
            return;
        }
        self.arm_autosave(window, cx);
    }

    /// 按当前到期时刻布防；已有任务时直接复用（提前唤醒会自行重算剩余时间）。
    fn arm_autosave(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.autosave_task.is_some() {
            return;
        }
        let Some((_, deadline)) = self.state.autosave_deadline() else {
            return;
        };
        let remaining = deadline.saturating_sub(self.now_millis());
        self.spawn_autosave_timer(remaining, window, cx);
    }

    /// 调度一次“叫醒”任务；所有时间判定仍在会话的纯状态机里。
    fn spawn_autosave_timer(&mut self, delay_millis: u64, window: &Window, cx: &mut Context<Self>) {
        self.autosave_task = Some(cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(delay_millis))
                .await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.autosave_task = None;
                this.autosave_tick(window, cx);
            });
        }));
    }

    /// 一次到期结算：可能发起一次自动保存、重新布防或什么都不做。
    ///
    /// 只处理最早到期的身份；其余文档保持各自的到期时刻，结算后重查。
    fn autosave_tick(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.autosave_enabled {
            return;
        }
        let now = self.now_millis();
        let Some((owner, deadline)) = self.state.autosave_deadline() else {
            self.update_menu(cx);
            cx.notify();
            return;
        };
        if deadline > now {
            self.spawn_autosave_timer(deadline - now, window, cx);
            self.update_menu(cx);
            cx.notify();
            return;
        }
        match self.state.autosave_poll_at(owner, now) {
            Some(AutosaveAction::Fire) => {
                if let Some(job) = self.state.request_autosave_at(owner) {
                    self.start_save_for(owner, job, window, cx);
                }
            }
            Some(AutosaveAction::NotDue { remaining_millis }) => {
                self.spawn_autosave_timer(remaining_millis, window, cx);
            }
            Some(
                AutosaveAction::Idle
                | AutosaveAction::DeferredComposition
                | AutosaveAction::Paused
                | AutosaveAction::NoTarget
                | AutosaveAction::NotDirty
                | AutosaveAction::Busy,
            )
            | None => {}
        }
        self.update_menu(cx);
        cx.notify();
    }

    /// 布防本窗口活动文档的恢复，并按全部会话的最早到期调度计时。
    fn arm_recovery(&mut self, window: &Window, cx: &mut Context<Self>) {
        let owner = self.state.owner();
        self.arm_recovery_at(owner, window, cx);
    }

    /// 布防指定身份的恢复；即使已有计时或工作也先写入该文档的到期时刻，
    /// 因为计时槽只唤醒全部会话中最早的一份。
    fn arm_recovery_at(&mut self, owner: SessionOwner, window: &Window, cx: &mut Context<Self>) {
        let now = self.now_millis();
        if self.state.arm_recovery_at(owner, now).is_none() {
            return;
        }
        if !self.recovery_slot.can_arm() {
            return;
        }
        let Some((_, deadline)) = self.state.recovery_next() else {
            return;
        };
        let remaining = deadline.saturating_sub(now);
        self.spawn_recovery_timer(remaining, window, cx);
    }

    /// 替换文档或关闭窗口：作废旧恢复任务槽，迟到完成因代次不匹配被拒绝。
    fn reset_recovery_tasks(&mut self) {
        self.recovery_slot.reset();
        self.recovery_task = None;
    }

    /// 调度一次恢复“叫醒”任务；所有时间判定仍在会话的纯状态机里。
    fn spawn_recovery_timer(&mut self, delay_millis: u64, window: &Window, cx: &mut Context<Self>) {
        let Some(task_id) = self.recovery_slot.begin_timer() else {
            return;
        };
        self.recovery_task = Some(cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(delay_millis))
                .await;
            let _ = weak.update_in(cx, |this, window, cx| {
                // 槽已被替换或关闭：迟到唤醒不得清除新任务或结算新文档。
                if !this.recovery_slot.finish_timer(task_id) {
                    return;
                }
                this.recovery_task = None;
                this.recovery_tick(window, cx);
            });
        }));
    }

    /// 一次恢复到期结算：可能开始准备、重新布防或什么都不做。
    ///
    /// 只处理最早到期的身份；其它文档的到期时刻保持不动。
    fn recovery_tick(&mut self, window: &Window, cx: &mut Context<Self>) {
        let now = self.now_millis();
        let Some((owner, deadline)) = self.state.recovery_next() else {
            return;
        };
        if deadline > now {
            self.spawn_recovery_timer(deadline - now, window, cx);
            return;
        }
        match self.state.recovery_poll_at(owner, now) {
            Some(RecoveryAction::Fire) => match self.state.recovery_start_at(owner, now) {
                Some(RecoveryStart::Prepare(job)) => {
                    self.start_recovery_prepare(owner, job, window, cx)
                }
                Some(RecoveryStart::Settled { feedback }) => {
                    self.state.apply_recovery_feedback(feedback);
                    self.arm_recovery_at(owner, window, cx);
                }
                // 防御分支：正常开始只返回 Prepare/Settled；若有已分配谱系仍须退役。
                Some(RecoveryStart::Retire(job)) => {
                    self.spawn_recovery_retire(job, cx);
                }
                Some(RecoveryStart::Publish(_)) | None => {}
            },
            Some(RecoveryAction::NotDue { remaining_millis }) => {
                self.spawn_recovery_timer(remaining_millis, window, cx);
            }
            Some(RecoveryAction::Idle) | None => {}
        }
    }

    /// 后台完成整段物化；回到窗口复验版本后再决定发布。
    fn start_recovery_prepare(
        &mut self,
        owner: SessionOwner,
        job: RecoveryPrepareJob,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task_id) = self.recovery_slot.begin_work() else {
            return;
        };
        let work = cx.background_executor().spawn(async move { job.run() });
        self.recovery_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let prepared = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                // 槽已被替换或关闭：迟到准备不得清除新任务；已分配的谱系在此退役。
                if !this.recovery_slot.finish_work(task_id) {
                    if let Some(job) = prepared.into_close_job() {
                        this.spawn_recovery_retire(job, cx);
                    }
                    return;
                }
                this.recovery_task = None;
                let now = this.now_millis();
                match this.state.recovery_prepared_at(owner, prepared, now) {
                    Some(RecoveryStart::Publish(job)) => {
                        this.start_recovery_publish(owner, job, window, cx);
                    }
                    Some(RecoveryStart::Settled { feedback }) => {
                        this.state.apply_recovery_feedback(feedback);
                        this.arm_recovery_at(owner, window, cx);
                    }
                    // 防御分支：正常准备完成不会直接退役；测试可构造该路径。
                    Some(RecoveryStart::Retire(job)) => {
                        this.spawn_recovery_retire(job, cx);
                        this.arm_recovery_at(owner, window, cx);
                    }
                    // 防御分支：准备任务不会再产出准备任务；出现时按新任务继续。
                    Some(RecoveryStart::Prepare(job)) => {
                        this.start_recovery_prepare(owner, job, window, cx);
                    }
                    None => {}
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
    }

    /// 后台发布一代恢复记录；回到窗口结算反馈并重新布防。
    fn start_recovery_publish(
        &mut self,
        owner: SessionOwner,
        job: RecoveryPublishJob,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task_id) = self.recovery_slot.begin_work() else {
            return;
        };
        let work = cx.background_executor().spawn(async move { job.run() });
        self.recovery_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let settlement = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                // 槽已被替换或关闭：迟到发布结算不得清除新任务。
                if !this.recovery_slot.finish_work(task_id) {
                    return;
                }
                this.recovery_task = None;
                let now = this.now_millis();
                let feedback = this.state.recovery_settled(owner, settlement, now);
                this.state.apply_recovery_feedback(feedback);
                this.arm_recovery_at(owner, window, cx);
                this.update_menu(cx);
                cx.notify();
            });
        }));
    }

    /// 在后台退役已归属旧会话或迟到准备的恢复谱系（W4-53）。
    fn spawn_recovery_retire(&mut self, job: RecoveryCloseJob, cx: &mut Context<Self>) {
        cx.background_executor()
            .spawn(async move {
                job.run();
            })
            .detach();
    }

    /// 后台执行图片迁移；完成后复验引用再决定写盘或反馈。
    fn start_association(
        &mut self,
        job: ResourceMigrationJob,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let work = cx.background_executor().spawn(async move { job.run() });
        self.save_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let completion = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.save_task = None;
                let now = this.now_millis();
                let next = this.state.association_finished(completion, now);
                if let Some(intent) = next {
                    this.run_save_intent(intent, window, cx);
                } else if this.state.close_flow_active()
                    && this.state.save_host_idle()
                    && let Some((_, owner, true)) = this.state.close_flow_pending_save()
                {
                    // 关闭保存的关联复制失败或取消：按保存问题停止，不能继续关闭。
                    this.feed_close_flow_save_outcome(owner, SaveOutcome::Failed, window, cx);
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
    }

    /// 后台执行真实写盘；完成后回到窗口结算并显示本地化反馈。
    fn start_save(&mut self, job: SaveJob, window: &Window, cx: &mut Context<Self>) {
        // 手工入口总是针对活动标签。
        let owner = self.state.owner();
        self.start_save_for(owner, job, window, cx);
    }

    /// 后台执行指定标签的写盘；回执只结算原文档，界面刷新只作用于活动标签。
    fn start_save_for(
        &mut self,
        owner: SessionOwner,
        job: SaveJob,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let work = cx.background_executor().spawn(async move { job.run() });
        self.save_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let completion = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.save_task = None;
                let active = owner == this.state.owner();
                let version_before = this
                    .state
                    .session_at(owner)
                    .and_then(|session| session.document())
                    .map(|document| document.core().version());
                let settlement = this.state.settle_save(owner, completion);
                // 图片迁移发布的引用补丁会使阅读投影和查找结果失效；只刷新活动视图。
                if active
                    && this
                        .state
                        .session_at(owner)
                        .and_then(|session| session.document())
                        .is_some_and(|document| Some(document.core().version()) != version_before)
                {
                    this.refresh_after_edit(window, cx);
                    this.refresh_find(cx);
                }
                let name = this
                    .state
                    .session_at(owner)
                    .and_then(|session| session.document())
                    .and_then(|document| document.path().file_name())
                    .map(|name| SharedString::from(name.to_string_lossy().into_owned()));
                if active
                    && let Some(name) = name
                    && this.loaded_name.as_ref() != Some(&name)
                {
                    window.set_window_title(name.as_ref());
                    this.loaded_name = Some(name);
                }
                if let Some(key) = settlement.feedback {
                    this.publish_feedback(key, cx);
                }
                // 首次关联成功后才创建恢复会话：宿主在此消费一次布防。
                if active && this.state.take_recovery_pending_arm() {
                    this.reset_recovery_tasks();
                    this.arm_recovery_at(owner, window, cx);
                }
                if let Some(owner) = this.state.take_external_refresh() {
                    this.check_external_for(owner, ExternalCheckIntent::Focus, window, cx);
                }
                // 关闭序列的保存步骤只采纳本次写盘结果；自动保存不会标记为已开始。
                if let Some((_, pending_owner, true)) = this.state.close_flow_pending_save()
                    && pending_owner == owner
                    && let Some(result) = settlement.result
                    && let Some(progress) = this.run_close_flow_step(
                        CloseFlowStep::SaveResult {
                            owner,
                            outcome: save_outcome_for(result),
                        },
                        cx,
                    )
                {
                    this.apply_close_flow_progress(progress, true, window, cx);
                }
                // 保存期间到期但被 Busy 挡下的自动保存，或保存期间的新输入，在结算后立即重查。
                this.autosave_tick(window, cx);
                // 关闭序列的挂起保存可能一直在等宿主的写盘槽空闲。
                if this.state.close_flow_active() {
                    this.pump_close_flow(window, cx);
                }
                this.update_menu(cx);
                cx.notify();
            });
        }));
    }

    /// 取消组合期保存等待；不触碰焦点、组合或输入状态。
    fn cancel_save_wait_action(
        &mut self,
        _: &CancelSaveWait,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cancelled = self.state.cancel_save_wait();
        if cancelled && let Some((_, owner, true)) = self.state.close_flow_pending_save() {
            // 关闭保存被用户取消：停止序列并保留当前与后续标签。
            self.feed_close_flow_save_outcome(owner, SaveOutcome::SelectorCancelled, window, cx);
        }
        self.update_menu(cx);
        cx.notify();
    }

    /// 面板“恢复”按钮：只读该代记录，成功后由窗口原子采纳内存文档。
    fn recovery_restore(
        &mut self,
        document: RecoveryDocumentId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.recovery_panel_action(RecoveryPanelAction::Restore { document }, window, cx);
    }

    /// 面板“丢弃”按钮：先进入二次确认，不直接退役。
    fn recovery_request_discard(
        &mut self,
        document: RecoveryDocumentId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.recovery_panel_action(RecoveryPanelAction::RequestDiscard { document }, window, cx);
    }

    fn recovery_cancel_discard(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.recovery_panel_action(RecoveryPanelAction::CancelDiscard, window, cx);
    }

    /// 确认丢弃：只有确认态匹配的条目才派生 `RecoveryStore::discard`。
    fn recovery_confirm_discard(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.recovery_panel_action(RecoveryPanelAction::ConfirmDiscard, window, cx);
    }

    /// 所有面板动作的入口；同一时刻只允许一个在途操作。
    ///
    /// 受理动作后立即向应用级所有者申请该记录的独占认领；另一窗口正在
    /// 处理同一记录时撤销刚建立的面板状态并报告，绝不并发读取或退役。
    fn recovery_panel_action(
        &mut self,
        action: RecoveryPanelAction,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.recovery_panel_task.is_some() {
            return;
        }
        let Some(store) = self.state.recovery_store.clone() else {
            return;
        };
        let temp_root = self.state.recovery_temp_root.clone();
        match self.state.panel.request(action, &store, temp_root) {
            RecoveryPanelStep::Read(job) => {
                if self.claim_recovery(job.document(), cx) {
                    self.start_recovery_restore(job, window, cx);
                } else {
                    self.state.panel.abandon_pending(job.operation());
                    self.recovery_claim_refused(cx);
                }
            }
            RecoveryPanelStep::Discard(job) => {
                if self.claim_recovery(job.document(), cx) {
                    self.start_recovery_discard(job, window, cx);
                } else {
                    self.state.panel.abandon_pending(job.operation());
                    self.recovery_claim_refused(cx);
                }
            }
            RecoveryPanelStep::Ignore => {
                // 进入丢弃确认态同样占用认领；被拒时退出确认并报告。
                if let Some(document) = self.state.panel.confirming()
                    && !self.claim_recovery(document, cx)
                {
                    self.state.panel.cancel_confirmation();
                    self.recovery_claim_refused(cx);
                } else {
                    self.publish_feedback_opt(self.state.panel.feedback_key(), cx);
                    self.sync_recovery_claims(cx);
                    self.update_menu(cx);
                    cx.notify();
                }
            }
            RecoveryPanelStep::Recovered(_) => {
                self.publish_feedback_opt(self.state.panel.feedback_key(), cx);
                self.sync_recovery_claims(cx);
                self.update_menu(cx);
                cx.notify();
            }
        }
    }

    /// 认领被拒后的统一反馈：面板状态已回退，只报告并刷新界面。
    fn recovery_claim_refused(&mut self, cx: &mut Context<Self>) {
        self.sync_recovery_claims(cx);
        self.publish_feedback("document.recovery_claimed", cx);
        self.update_menu(cx);
        cx.notify();
    }

    /// 为本窗取得该恢复记录的独占认领；失败表示另一窗口正在处理。
    fn claim_recovery(&mut self, document: RecoveryDocumentId, cx: &mut Context<Self>) -> bool {
        cx.global_mut::<RecoveryGlobal>()
            .with_mut(|owner| self.recovery_claims.hold(owner, document))
            .is_ok()
    }

    /// 只保留与面板当前活动条目一致的认领；完成、取消或作废后归还。
    fn sync_recovery_claims(&mut self, cx: &mut Context<Self>) {
        let active = self.state.panel.active_document();
        cx.global_mut::<RecoveryGlobal>()
            .with_mut(|owner| self.recovery_claims.retain(owner, active));
    }

    /// 窗口释放时归还全部认领；后台任务完成不会再回到本窗。
    fn release_recovery_claims(&mut self, cx: &mut App) {
        cx.global_mut::<RecoveryGlobal>()
            .with_mut(|owner| self.recovery_claims.release_all(owner));
    }

    /// 后台读取一代恢复记录；完成后构造内存文档或保留记录报告失败。
    fn start_recovery_restore(
        &mut self,
        job: RecoveryRestoreJob,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let work = cx.background_executor().spawn(async move { job.run() });
        self.recovery_panel_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let completion: RecoveryRestoreCompletion = work.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.recovery_panel_task = None;
                let document = completion.document;
                let step = this.state.panel.restore_finished(completion);
                this.sync_recovery_claims(cx);
                match step {
                    RecoveryPanelStep::Recovered(restored) => {
                        this.open_recovered_document(document, restored, window, cx);
                    }
                    _ => {
                        this.publish_feedback_opt(this.state.panel.feedback_key(), cx);
                        this.update_menu(cx);
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// 后台丢弃一代恢复记录；只有退役成功才隐藏条目。
    fn start_recovery_discard(
        &mut self,
        job: crate::document::RecoveryDiscardJob,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let work = cx.background_executor().spawn(async move { job.run() });
        self.recovery_panel_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let completion = work.await;
            let _ = weak.update_in(cx, |this, _, cx| {
                this.recovery_panel_task = None;
                this.state.panel.discard_finished(completion);
                this.sync_recovery_claims(cx);
                this.publish_feedback_opt(this.state.panel.feedback_key(), cx);
                this.update_menu(cx);
                cx.notify();
            });
        }));
    }

    /// 把恢复结果构造成当前可编辑文档；不授予路径代次、不布防自动保存/恢复。
    fn open_recovered_document(
        &mut self,
        document: RecoveryDocumentId,
        restored: RestoredRecovery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 启动/新建的未命名文档可能占着活动标签：恢复文档沿用普通打开的
        // 目标规则，已有文档时另建临时标签，失败时回退原标签。
        if !self.state.prepare_open_target() {
            self.publish_feedback_opt(self.state.feedback_key(), cx);
            self.update_menu(cx);
            cx.notify();
            return;
        }
        self.invalidate_statistics();
        let generation = self.next_reader_generation.checked_add(1);
        let mut layout_timing = StageTiming::default();
        let mut adopt_started = None;
        let metrics = self.reader_metrics(window);
        let result = self.state.session_mut().map(|session| {
            session.open_recovered_with(restored, |candidate| {
                let generation = generation.ok_or(LayoutError::GenerationExhausted)?;
                let layout_started = StageTimer::start();
                let result = ReaderSurface::new(
                    candidate,
                    generation,
                    self.evidence.clone(),
                    self.media_budget,
                )
                .and_then(|mut reader| {
                    reader.prepare(candidate, window, metrics, &self.appearance)?;
                    Ok((reader, generation))
                });
                layout_timing = layout_started.finish();
                adopt_started = Some(StageTimer::start());
                result
            })
        });
        let adopt_timing = adopt_started.map_or_else(StageTiming::default, StageTimer::finish);
        match result {
            Some(Ok((open, Some((reader, generation))))) => {
                // 新文档接管窗口：旧状态与在途输入全部作废；恢复/自动保存等待首次关联。
                self.clear_input_state();
                self.reset_recovery_tasks();
                // 文档接管活动文档标签；并存的图片标签保留各自的视口。
                self.preview_drag = None;
                self.state.panel.mark_restored(document);
                self.state.open_return_tab = None;
                reader.schedule_height_hint(window, cx);
                self.reader = Some(reader);
                self.next_reader_generation = generation;
                self.loaded_name = Some(
                    open.original_path
                        .as_deref()
                        .and_then(Path::file_name)
                        .map(|name| SharedString::from(name.to_string_lossy().into_owned()))
                        .unwrap_or_else(|| self.copy.recovery_unnamed.clone()),
                );
                if let Some(name) = &self.loaded_name {
                    window.set_window_title(name.as_ref());
                }
                self.refresh_find(cx);
                self.publish_feedback("document.recovery_restored", cx);
                if let (Some(evidence), Some(adopted)) = (
                    &self.evidence,
                    self.state.session().and_then(|session| session.document()),
                ) && let Err(error) = evidence.borrow_mut().opened(adopted)
                {
                    eprintln!("m1-readonly-evidence recovered open failed: {error}");
                }
                self.probe_read_finished(
                    crate::document::OpenTimings::default(),
                    layout_timing,
                    adopt_timing,
                    true,
                    cx,
                );
                self.refresh_statistics(window, cx);
                // 采纳恢复文档等同一次文档打开：焦点落在窗口根，保证按键
                // 走窗口根的 key context，而不是悬空的恢复面板按钮。
                self.focus.focus(window, cx);
            }
            Some(Ok((_, None))) => {}
            Some(Err(_)) | None => {
                self.abandon_open_target(window, cx);
                self.state.panel.restore_open_failed(document);
                self.publish_feedback("document.recovery_restore_failed", cx);
            }
        }
        self.update_menu(cx);
        cx.notify();
    }

    /// 取走关闭/替换后待退役的恢复任务与资源清理任务，按序在同一后台链执行。
    fn drain_retired(&mut self, cx: &mut App) {
        let (recoveries, cleanups) = self.state.take_retired();
        self.suspended_source_inputs
            .retain(|(tab, _)| self.state.has_tab(*tab));
        self.document_export
            .retire_documents(recoveries, cleanups, cx.background_executor());
    }

    /// 立即作废统计值与在途任务；关闭、替换或开始新读取时调用。
    fn invalidate_statistics(&mut self) {
        self.statistics = None;
        self.statistics_task = None;
    }

    /// 为当前文档在后台执行器调度一次统计；同一文档只算一次。
    ///
    /// 计算与文案插值都不在 render 路径：结果连同 `DocumentId` 回到窗口，
    /// 与当前文档身份一致才被采纳，文档已替换或关闭时直接丢弃。
    fn refresh_statistics(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(document) = self.state.session().and_then(|session| session.document()) else {
            self.invalidate_statistics();
            return;
        };
        let id = document.core().document_id().clone();
        if self
            .statistics
            .as_ref()
            .is_some_and(|(current, _, _)| current == &id)
            || self
                .statistics_task
                .as_ref()
                .is_some_and(|(current, _)| current == &id)
        {
            return;
        }
        // 先取源码再作废旧值：取文本只需要只读文档，作废会改写窗口状态。
        let source = statistics_source(document);
        // 文档已替换或旧任务属于旧文档：两者都作废，晚到结果还会按身份再拒绝。
        self.invalidate_statistics();
        let Some(source) = source else {
            self.publish_feedback("open_error.internal", cx);
            return;
        };
        let work = cx
            .background_executor()
            .spawn(async move { DocumentStatistics::compute(&source) });
        let expected = id.clone();
        let task = cx.spawn_in(window, async move |weak, cx| {
            let statistics = work.await;
            let _ = weak.update_in(cx, |this, _, cx| {
                let current = this
                    .state
                    .session()
                    .and_then(|session| session.document())
                    .map(|document| document.core().document_id().clone());
                if current.as_ref() != Some(&expected) {
                    return;
                }
                match this.copy.statistics_labels(statistics) {
                    Ok((characters, lines)) => {
                        this.statistics = Some((expected.clone(), characters, lines));
                    }
                    Err(_) => this.publish_feedback("open_error.internal", cx),
                }
                this.statistics_task = None;
                cx.notify();
            });
        });
        self.statistics_task = Some((id, task));
    }

    fn switch_view(&mut self, mode: EditorMode, cx: &mut Context<Self>) {
        if let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
        {
            let before = document.core().mode();
            match document.switch_mode(mode) {
                Err(error) => self.publish_feedback(edit_error_key(error), cx),
                Ok(ModeSwitchOutcome::Deferred) => {
                    self.publish_feedback("document.composition_pending", cx);
                }
                Ok(ModeSwitchOutcome::Ready) => {
                    if let Some(evidence) = &self.evidence {
                        evidence.borrow_mut().switching(before, mode);
                    }
                    if self.state.feedback == Some(LARGE_SOURCE_REASON_KEY) {
                        self.publish_feedback_opt(None, cx);
                    }
                }
            }
            self.refresh_find(cx);
            cx.notify();
        }
    }

    fn dispatch_edit(&mut self, action: EditAction, window: &Window, cx: &mut Context<Self>) {
        if !self.find_contains_focus(window, cx) {
            self.edit_document(action, window, cx);
            self.refresh_find(cx);
        }
    }

    /// 验证专用：推进一次字体代次，让布局缓存键失效并重新测量。
    ///
    /// 只有 `ALINE_M1_FONT_INVALIDATE_FAMILY` 与 `ALINE_M1_FONT_INVALIDATE_MARK`
    /// 同时设置时 `font_invalidation` 才存在，快捷键也只在此时绑定；生产路径
    /// 不会走到这里。触发后显式重测，因为字体代次进入布局缓存键，
    /// `prepare` 会在下一帧发现键不同并重置高度缓存。
    fn invalidate_font(&mut self, _: &InvalidateFont, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = &self.font_invalidation else {
            return;
        };
        let invalidated = request.apply(&mut self.fonts, cx.text_system().as_ref());
        self.synchronize_appearance(window, cx);
        match invalidated {
            Some(result) => {
                if let Some(evidence) = &self.evidence {
                    evidence.borrow_mut().event("font-invalidated");
                }
                eprintln!(
                    "m1-font-invalidate family={} generation={}",
                    result.family, result.generation
                );
            }
            None => eprintln!("m1-font-invalidate not activated"),
        }
        let metrics = self.reader_metrics(window);
        let mut reset = false;
        let mut error = None;
        if let (Some(reader), Some(document)) = (
            &mut self.reader,
            self.state.session().and_then(|session| session.document()),
        ) {
            match reader.prepare(document, window, metrics, &self.appearance) {
                Ok(reader_reset) => reset = reader_reset,
                Err(layout_error) => error = Some(layout_error),
            }
        }
        // 字体代次变化会重置行高缓存；与 render 路径一致，必须在本帧末给
        // 未测量行补正文行高提示，否则滚动条比例与 End/PageUp 会低估总高。
        if reset && let Some(reader) = &self.reader {
            reader.schedule_height_hint(window, cx);
        }
        if let Some(error) = error {
            self.publish_feedback(layout_error_key(error), cx);
        }
        cx.notify();
    }

    fn render_reading_row(
        &mut self,
        row: usize,
        top: usize,
        container: Option<&editable_input::ContainerInput>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        // 先取内容插件状态：随后文档的可变借用会覆盖 `self.state`，不能再整借 `self`。
        let plugins = self.reader_plugin_state();
        let body_access = self.body_access(window);
        let code = cx.entity().downgrade();
        let code_controls = code_controls::CodeControls {
            dispatch: Rc::new(move |intent, window, cx| {
                let _ = code.update(cx, |this, cx| {
                    this.run_code_action(intent, window, cx);
                });
            }),
            copied: self.recent_code_copy(),
        };
        let Some(reader) = &self.reader else {
            return div().into_any_element();
        };
        let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            return div().into_any_element();
        };
        // 组合活动时解析身份必然失效，行级 `HitTarget` 创建失败，reader 不会挂
        // 命中回调；因此反馈必须在本层行容器上给出。
        let composing = document.core().composition().is_some();
        let context: Rc<readonly_reader::ContextCallback> = {
            let entity = cx.entity().downgrade();
            Rc::new(move |target, position, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.open_context_menu(target, position, window, cx);
                });
            })
        };
        let block_key = asset_preview::PreviewKey::block(row);
        let preview_copy = self
            .copy
            .errors
            .get("reading.asset_pending")
            .cloned()
            .zip(self.copy.errors.get("reading.asset_failed").cloned());
        let asset = preview_copy
            .clone()
            .and_then(|(pending, failed)| self.asset_preview.element(block_key, pending, failed));
        let asset = asset.map(|preview| {
            if self.asset_preview.diagram(block_key).is_none() {
                return preview;
            }
            let open = context.clone();
            div()
                .child(preview)
                .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    open(
                        readonly_reader::ContextTarget::Diagram(block_key),
                        event.position,
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                })
                .into_any_element()
        });
        let input_style = readonly_reader::InputStyle {
            reader,
            row,
            copy: &self.copy.content,
            assets: &self.asset_preview,
            on_context: context.clone(),
            window,
        };
        if let Some(container) = container.filter(|container| container.rows.start == row) {
            let (input, frame, geometry) = container.render(
                reader.input_appearance(row, false),
                (document, input_style),
                self.focus.clone(),
                cx,
            );
            if let Some(preference) = &mut self.wrap_preference
                && !preference.apply(
                    &geometry.prepared,
                    &geometry.projection,
                    reader.layout_token(),
                    document.core().current_selection().head(),
                )
            {
                self.wrap_preference = None;
            }
            self.source_input_site = frame.source_site();
            self.input_frame = Some(frame);
            return reader.wrap_input_row(document, row, input, geometry, context, None);
        }
        if plugins.code_palette.is_some()
            && self.highlight_work.is_idle()
            && let Some(request) =
                reader.request_highlight(document, row, top, plugins.highlight_generation)
        {
            self.highlight_work.defer(request, cx);
        }
        let mut table_input = None;
        if document.is_editable()
            && let Some(range) = reader.input_row(document, row)
            && let Some(site) =
                editable_input::InputSite::for_row(document, range, self.source_input_site.as_ref())
            && let Some((input, frame, geometry)) = {
                let syntax = document
                    .is_parse_current()
                    .then(|| reader.source_highlight(document.parsed(), row, plugins))
                    .flatten();
                editable_input::render(
                    document,
                    site.clone(),
                    reader.input_appearance(row, site.cell().is_some()),
                    input_style,
                    self.focus.clone(),
                    cx,
                    syntax,
                )
            }
        {
            if let Some(preference) = &mut self.wrap_preference
                && !preference.apply(
                    &geometry.prepared,
                    &geometry.projection,
                    reader.layout_token(),
                    document.core().current_selection().head(),
                )
            {
                self.wrap_preference = None;
            }
            self.source_input_site = frame.source_site();
            self.input_frame = Some(frame);
            if let Some((row, column)) = site.cell() {
                table_input = Some(readonly_reader::TableCellInput {
                    row,
                    column,
                    element: input,
                });
            } else {
                if let (Some(maximum), Some(expected)) = (
                    self.asset_preview.source_limit(block_key, top),
                    self.asset_preview.context.clone(),
                ) && let Some((renderer, _)) = reader.asset_source(document, row, &expected, 0)
                    && self
                        .plugins
                        .check_capability(asset_preview::capability(renderer))
                        .is_ok()
                {
                    let text = geometry.projection.drawn_text();
                    let source = u64::try_from(text.len())
                        .is_ok_and(|length| length <= maximum)
                        .then(|| {
                            asset_preview::PreviewSource::Draft(
                                text.to_owned(),
                                document.parsed().config(),
                            )
                        });
                    self.asset_preview
                        .defer_preview(block_key, top, expected, renderer, source, cx);
                }
                let code =
                    reader.source_code_controls(document, row, &self.copy.content, code_controls);
                let input = match asset {
                    Some(preview) => div().child(input).child(preview).into_any_element(),
                    None => input,
                };
                return reader.wrap_input_row(document, row, input, geometry, context, code);
            }
        }
        if document.is_parse_current()
            && self.asset_preview.can_schedule()
            && let Some(expected) = self.asset_preview.context.clone()
        {
            let block = self
                .asset_preview
                .source_limit(block_key, top)
                .and_then(|maximum| reader.asset_source(document, row, &expected, maximum))
                .filter(|(renderer, _)| {
                    self.plugins
                        .check_capability(asset_preview::capability(*renderer))
                        .is_ok()
                })
                .map(|(renderer, source)| (block_key, renderer, source));
            let next = block.or_else(|| {
                self.plugins
                    .check_capability(aline_plugin::CapabilityId::MATH)
                    .ok()?;
                reader
                    .inline_formulas(document, row)
                    .take(asset_preview::INLINE_PER_ROW)
                    .find_map(|(key, body)| {
                        let maximum = self.asset_preview.source_limit(key, top)?;
                        let source = body
                            .filter(|body| {
                                u64::try_from(body.len()).is_ok_and(|length| length <= maximum)
                            })
                            .map(str::to_owned);
                        Some((key, crate::render_worker::AssetRenderer::Formula, source))
                    })
            });
            if let Some((key, renderer, source)) = next {
                self.asset_preview.defer_preview(
                    key,
                    top,
                    expected,
                    renderer,
                    source.map(asset_preview::PreviewSource::Body),
                    cx,
                );
            }
        }
        let asset = asset.or_else(|| {
            let (pending, failed) = preview_copy?;
            self.asset_preview.inline_feedback(row, pending, failed)
        });
        let inline_capacity = (self.asset_preview.context.is_some()
            && document.is_parse_current()
            && self.plugins.check_capability(CapabilityId::MATH).is_ok()
            && reader
                .inline_formulas(document, row)
                .nth(asset_preview::INLINE_PER_ROW)
                .is_some())
        .then(|| {
            self.copy
                .errors
                .get("reading.inline_asset_capacity")
                .cloned()
        })
        .flatten();
        let asset = match inline_capacity {
            Some(notice) => Some(div().children(asset).child(notice).into_any_element()),
            None => asset,
        };
        let failure = self
            .copy
            .errors
            .get("reading.layout_budget")
            .cloned()
            .unwrap_or_default();
        // 普通行、虚拟列表行与源码行统一经 `render_row` 产出；闭包只持有弱实体，
        // 不借用 `self.reader` / `document` / `self.copy`。
        let element = {
            let weak = cx.entity().downgrade();
            let navigate = cx.entity().downgrade();
            let insert = cx.entity().downgrade();
            reader.render_row(
                document,
                body_access,
                row,
                failure,
                &self.copy.content,
                table_input,
                plugins,
                move |target, operation, window, cx| {
                    let _ = insert.update(cx, |this, cx| {
                        this.apply_table_insert(target, operation, window, cx);
                    });
                },
                move |target, candidate, prepared, platform_modifier, window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.accept_reading_hit(
                            target,
                            candidate,
                            prepared,
                            platform_modifier,
                            window,
                            cx,
                        )
                    });
                },
                move |target, _, cx| {
                    let _ = navigate.update(cx, |this, cx| this.navigate_to_source(target, cx));
                },
                context,
                code_controls,
                asset,
                &self.asset_preview,
                window,
                cx,
            )
        };
        if composing {
            // 组合期间行容器兜底：只给既有组合待定反馈，不记录 hit、不滚动、
            // 不改选区、不结束组合，避免跨块点击无声无息。
            let dismiss = cx.entity().downgrade();
            return div()
                .w_full()
                // 窗口根可聚焦：按下时它的自动焦点转移会把焦点从输入框
                // 挪走，平台输入法随之结束组合。捕获阶段取消默认行为，
                // 点击仍会冒泡给出组合待定反馈。
                .capture_any_mouse_down(|_, window, _| window.prevent_default())
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = dismiss.update(cx, |this, cx| {
                        this.publish_feedback("document.composition_pending", cx);
                        cx.notify();
                    });
                })
                .child(element)
                .into_any_element();
        }
        element
    }

    /// 目录与脚注跳转：先写入只读导航锚点，再把目标行滚到顶部。
    fn navigate_to_source(&mut self, target: SourceNavigationTarget, cx: &mut Context<Self>) {
        let Some(reader) = &self.reader else {
            return;
        };
        let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            return;
        };
        if !document.is_parse_current()
            || reader.check_index(document.parsed()).is_err()
            || reader.layout_token() != Some(target.layout)
            || document.parsed().projection().id() != &target.projection
            || target.source.snapshot_id() != document.parsed().snapshot().id()
        {
            return;
        }
        let Ok(identity) = document.input_identity() else {
            return;
        };
        if target.identity.validate(&identity).is_err() {
            return;
        }
        let Ok(selection) =
            aline_buffer::SrcSelection::new(target.source.clone(), target.source.clone())
        else {
            return;
        };
        if document.navigate(&target.identity, &selection).is_err() {
            return;
        }
        if reader
            .scroll_to_source(document, target.source.byte_offset())
            .is_ok()
            && let Some(evidence) = &self.evidence
        {
            evidence.borrow_mut().event("jump");
        }
        cx.notify();
    }

    fn open_body_link(&mut self, destination: &str, cx: &mut Context<Self>) {
        match aline_markdown::link_verdict(destination) {
            aline_markdown::LinkVerdict::Allowed => {
                // 只有 http/https/mailto 能交给系统打开；`#` 锚点、
                // `/` 绝对路径与 `//host` 尚无站内/本地打开动作。
                if let Some(url) = aline_markdown::external_link_url(destination) {
                    cx.open_url(url);
                }
            }
            verdict => self.publish_feedback(verdict.message_key(), cx),
        }
        cx.notify();
    }

    fn accept_reading_hit(
        &mut self,
        target: &HitTarget,
        hit: Result<CaretHit, HitError>,
        prepared: &PreparedLayout,
        platform_modifier: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(reader) = &self.reader else {
            return;
        };
        let Some(document) = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
        else {
            return;
        };
        // 设计决定 3：组合活动时先等平台自然结束。组合态主要由行容器守卫；
        // 此处兜底旧帧竞态（组合开始后、下一次重绘前，旧元素仍持有命中回调）。
        // 只给反馈，不记录 hit、不滚动、不改选区、不结束组合。
        if document.core().composition().is_some() {
            self.publish_feedback("document.composition_pending", cx);
            cx.notify();
            return;
        }
        if let Some((cell, point)) = target.table_menu() {
            if target.validate(document, reader.layout_token()).is_ok() {
                self.open_table_menu(cell.clone(), *point, window, cx);
            }
            return;
        }
        self.table_menu = None;
        self.code_language_menu = None;
        self.code_copy_receipt = None;
        let directed = hit.ok().map(|hit| target.with_hit_side(hit));
        let target = directed.as_ref().unwrap_or(target);
        let candidate = hit.map(|hit| hit.candidate);
        let glyph = hit.map(|hit| hit.glyph);
        if target.is_draft_hit() {
            window.prevent_default();
            if !platform_modifier
                && let Ok(hit) = hit
                && let Ok(job) = target.prepare_retarget(
                    document,
                    reader.layout_token(),
                    hit.candidate,
                    u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
                )
            {
                self.start_visual_retarget(job.with_downstream(hit.downstream), window, cx);
            }
            return;
        }
        // IMAGE-03/06：平台修饰键（Cmd/Ctrl）+ 点击才处理链接；普通点击仍按
        // 原路径进入块编辑或只读定位，不因为落在链接文字上而改行为。
        if platform_modifier {
            let index = match &glyph {
                Ok(Ok(index)) => Some(*index),
                Ok(Err(_)) | Err(_) => None,
            };
            let destination = index
                .filter(|_| target.validate(document, reader.layout_token()).is_ok())
                .and_then(|index| {
                    target
                        .resolve(Ok(index), aline_buffer::Affinity::Before)
                        .ok()
                })
                .and_then(|(_, hit)| {
                    let start = hit.source_range().byte_range().start;
                    aline_markdown::link_destination_at(document.parsed(), start).map(str::to_owned)
                });
            if let Some(destination) = destination {
                self.open_body_link(&destination, cx);
                return;
            }
        }
        if document.is_editable()
            && document.core().mode() == EditorMode::Visual
            && let Ok(Ok(index)) = glyph
            && target.validate(document, reader.layout_token()).is_ok()
            && let Ok((_, hit)) = target.resolve(Ok(index), aline_buffer::Affinity::Before)
            && hit.precision() == aline_markdown::MappingPrecision::Synthetic
            && markdown_commands::is_task_marker(
                document.parsed().presentation(),
                hit.source_range(),
            )
        {
            self.execute_markdown_command(
                markdown_commands::MarkdownCommand::TaskMarker(
                    hit.source_range().byte_range().start,
                ),
                window,
                cx,
            );
            return;
        }
        let navigation = glyph
            .ok()
            .and_then(|raw| target.glyph_navigation(document, raw));
        if navigation.is_none()
            && document.is_editable()
            && document.core().mode() == EditorMode::Visual
        {
            // 冒泡阶段 GPUI 会自动聚焦整行链接，拒绝的正文落点也不能抢焦点。
            window.prevent_default();
        }
        let outcome = if navigation.is_some() {
            glyph.and_then(|raw| {
                target.navigate(
                    document,
                    reader.layout_token(),
                    raw,
                    aline_buffer::Affinity::Before,
                )
            })
        } else {
            candidate.and_then(|candidate| {
                target.navigate_candidate(document, reader.layout_token(), candidate)
            })
        };
        let mut table_site = None;
        if outcome.is_ok() && navigation.is_none() {
            self.wrap_preference = hit.ok().and_then(|hit| {
                let current = document.current_snapshot().ok()?;
                readonly_hit::WrapPreference::new(
                    hit,
                    current.selection().head().clone(),
                    reader.layout_token(),
                )
            });
        }
        if let Ok(hit) = &outcome {
            if let Some(evidence) = &self.evidence {
                evidence.borrow_mut().event("hit");
            }
            debug_assert_eq!(
                hit.is_edge_candidate(),
                matches!(candidate, Ok(Err(_))) && navigation.is_none()
            );
            match navigation {
                Some(NavigationIntent::Jump { target }) => {
                    if reader.scroll_to_source(document, target.start).is_ok()
                        && let Some(evidence) = &self.evidence
                    {
                        evidence.borrow_mut().event("jump");
                    }
                }
                _ if document.is_editable() => {
                    self.focus.focus(window, cx);
                    if let Some(cell) = target.table_cell()
                        && let Ok(identity) = document.input_identity()
                        && let Ok(snapshot) = document.current_snapshot()
                    {
                        table_site = editable_input::SourceInputSite::for_table(
                            document.parsed(),
                            &snapshot,
                            &identity,
                            cell,
                            cell.table_range().clone(),
                            document.text_budget(),
                        );
                    }
                }
                _ => {}
            }
            debug_assert!(match hit.precision() {
                aline_markdown::MappingPrecision::Exact
                | aline_markdown::MappingPrecision::Synthetic => hit.source_range().is_empty(),
                aline_markdown::MappingPrecision::Aligned
                | aline_markdown::MappingPrecision::Hidden => !hit.source_range().is_empty(),
            });
        }
        #[cfg(debug_assertions)]
        match &outcome {
            Ok(outcome) => eprintln!(
                "m1-hit accepted precision={:?} source_start={} source_end={} anchor={} edge={} layout_text_matches_projection={} open={} history={} revision={}",
                outcome.precision(),
                outcome.source_range().byte_range().start,
                outcome.source_range().byte_range().end,
                document.core().buffer_selection().head(),
                outcome.is_edge_candidate(),
                target.layout_text_matches(prepared).unwrap_or(false),
                document.core().has_open_block(),
                document.core().history_node_count(),
                document.core().version().revision().value()
            ),
            Err(error) => eprintln!("m1-hit rejected={error:?}"),
        }
        #[cfg(not(debug_assertions))]
        let _ = (outcome, prepared);
        if let Some(site) = table_site {
            self.replace_table_site(site);
        }
        self.update_menu(cx);
        cx.notify();
    }

    fn route_tab(&mut self, backward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.move_toolbar_focus(backward, window, cx)
            || self.move_close_prompt_focus(backward, window, cx)
            || self.move_quick_appearance_focus(backward, window, cx)
            || self.move_insert_dialog_focus(backward, window, cx)
            || self.move_context_menu_focus(backward, window, cx)
            || self.move_sidebar_name_dialog_focus(backward, window, cx)
            || self.move_sidebar_menu_focus(backward, window, cx)
            || self.move_table_menu_focus(backward, window, cx)
            || (self.focus.is_focused(window) && self.markdown_key("tab", backward, window, cx))
        {
            return;
        }
        self.move_window_focus(!backward, window, cx);
    }

    /// 状态栏编辑模式切换按钮：显示当前模式，点击在可视化与源码间切换。
    fn status_mode_toggle(&self, mode: EditorMode, cx: &mut Context<Self>) -> AnyElement {
        let text = self.appearance.chrome("muted", tokens::SECONDARY);
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let hover = (text << 8) | 0x0D;
        let (label, tip) = match mode {
            EditorMode::Visual => (self.copy.visual_view.clone(), self.copy.source_view.clone()),
            EditorMode::Source => (self.copy.source_view.clone(), self.copy.visual_view.clone()),
        };
        let target = toggled_mode(mode);
        div()
            .id("status-mode-toggle")
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_description(tip.clone())
            .focus(move |style| style.border_color(rgb(accent)))
            .cursor_pointer()
            .flex()
            .items_center()
            .h(px(24.))
            .px(px(6.))
            .flex_none()
            .rounded_md()
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .text_color(rgb(text))
            .hover(move |style| style.bg(rgba(hover)))
            .capture_any_mouse_down(cx.listener(|this, _: &gpui::MouseDownEvent, window, _cx| {
                // 组合期间点击模式切换按钮属于拒绝路径。按钮可聚焦，按下时
                // GPUI 的自动焦点转移会移走输入框焦点，平台输入法随即
                // 结束组合并丢掉 marked 草稿（继续输入会从零重新组合）。
                // 捕获阶段取消默认焦点转移即可保留组合；点击照常冒泡到
                // on_click，由 request_view 给出「组合待定」反馈。
                let composing = this
                    .state
                    .session()
                    .and_then(|session| session.document())
                    .is_some_and(|document| document.core().composition().is_some());
                if composing {
                    window.prevent_default();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.request_view(target, window, cx)))
            .tooltip(move |_, cx| toolbar_icons::tooltip(tip.clone(), cx))
            .child(label)
            .into_any_element()
    }

    fn update_menu(&mut self, cx: &App) {
        #[cfg(target_os = "macos")]
        if !menu_snapshot::is_publisher(self.menu_window, cx.active_window().map(|w| w.window_id()))
        {
            return;
        }
        let editable = self
            .state
            .session()
            .and_then(|session| session.document())
            .is_some_and(ReadonlyDocument::is_editable);
        let exits = conflict_exits(
            editable,
            self.state
                .session()
                .and_then(|session| session.document())
                .and_then(ReadonlyDocument::external_view),
        );
        let table = editable && self.has_table_menu_target();
        let export = self
            .plugins
            .check_capability(CapabilityId::EXPORT)
            .is_ok()
            .then(|| {
                self.document_export
                    .menu(&self.copy.translator, self.state.has_active_document())
            });
        self.copy.install_menu(
            cx,
            (
                self.state
                    .session()
                    .and_then(|session| session.document())
                    .is_some()
                    || self
                        .state
                        .session()
                        .is_some_and(ReadonlySession::is_loading)
                    || self.active_image_tab().is_some(),
                self.state
                    .session()
                    .and_then(|session| session.document())
                    .is_some(),
                self.has_workspace(),
            ),
            (
                editable,
                table,
                self.state
                    .session()
                    .and_then(|s| s.document())
                    .map(|d| d.core().mode()),
            ),
            (
                self.state.save_as_enabled(),
                self.state.save_cancel_enabled(),
            ),
            exits,
            (
                export,
                [
                    self.plugins
                        .check_capability(CapabilityId::MERMAID)
                        .is_ok()
                        .then(|| self.diagram_settings.menu(&self.copy.translator)),
                    self.plugins
                        .check_capability(CapabilityId::MATH)
                        .is_ok()
                        .then(|| self.formula_settings.menu(&self.copy.translator)),
                    self.themes.menu(&self.copy.translator),
                ],
            ),
        );
    }

    /// 冲突面板的只读预览节：标签 + 限高可滚动文本。
    fn conflict_preview(
        &self,
        id: &'static str,
        key: &'static str,
        text: Arc<str>,
    ) -> gpui::AnyElement {
        let colors = self.appearance.field_colors();
        let label = self.copy.errors.get(key).cloned().unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(colors.secondary))
                    .child(label),
            )
            .child(
                div()
                    .id(id)
                    .overflow_y_scroll()
                    .max_h(px(80.0))
                    .text_xs()
                    .text_color(rgb(colors.text))
                    .child(SharedString::from(text)),
            )
            .into_any_element()
    }

    /// 冲突面板按钮：可用时有焦点、悬停与鼠标/键盘触发；禁用项不聚焦、不响应。
    fn conflict_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: SharedString,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let colors = self.appearance.field_colors();
        let click = action.clone();
        let key = action;
        div()
            .id(id)
            .aria_label(label.clone())
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(colors.border))
            .text_xs()
            .text_color(rgb(if enabled {
                colors.text
            } else {
                colors.secondary
            }))
            .when(enabled, |button| {
                button
                    .focusable()
                    .tab_stop(true)
                    .role(Role::Button)
                    .focus(move |style| style.border_color(rgb(colors.accent)))
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgba(colors.hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        click(this, window, cx);
                        // 按钮在按下时接管焦点；动作可能移除按钮本身（面板消失、
                        // 条目退役），悬空的焦点会让后续按键落不到窗口根的
                        // key context，必须把焦点还给窗口根。
                        this.focus.focus(window, cx);
                    }))
                    .on_key_down(cx.listener(
                        move |this, event: &gpui::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                                key(this, window, cx);
                                this.focus.focus(window, cx);
                                cx.stop_propagation();
                            }
                        },
                    ))
            })
            .child(label)
            .into_any_element()
    }

    /// 渲染启动恢复面板（W4-56）：逐文档恢复/丢弃，无批量入口；
    /// 不可恢复项只报告，丢弃需二次确认。仅在无文档时显示。
    fn render_recovery_panel(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let colors = self.appearance.field_colors();
        if !self.state.panel.is_visible() {
            return None;
        }
        let busy = self.state.panel.is_busy();
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(rgb(colors.border))
            .bg(rgb(colors.surface))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(colors.text))
                    .child(self.copy.recovery_title.clone()),
            );
        if let Some(message) = self
            .state
            .panel
            .feedback_key()
            .and_then(|key| self.copy.errors.get(key))
        {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(colors.secondary))
                    .child(message.clone()),
            );
        }
        let unrecoverable = self.state.panel.unrecoverable();
        if unrecoverable > 0
            && let Ok(label) = self.copy.recovery_unrecoverable_label(unrecoverable)
        {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(colors.secondary))
                    .child(label),
            );
        }
        let confirming = self.state.panel.confirming();
        for entry in self.state.panel.entries() {
            let id = entry.document.get().get();
            let document_id = entry.document;
            let status = entry.status;
            let label = self
                .copy
                .recovery_record_label(id)
                .unwrap_or_else(|_| self.copy.recovery_title.clone());
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().text_xs().text_color(rgb(colors.text)).child(label))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(colors.secondary))
                        .child(SharedString::from(format!("{} B", entry.payload_bytes))),
                );
            if confirming == Some(entry.document) {
                row = row
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(colors.secondary))
                            .child(self.copy.recovery_discard_prompt.clone()),
                    )
                    .child(self.conflict_button(
                        SharedString::from(format!("recovery-confirm-{id}")),
                        self.copy.recovery_discard_confirm.clone(),
                        !busy,
                        |this, window, cx| this.recovery_confirm_discard(window, cx),
                        cx,
                    ))
                    .child(self.conflict_button(
                        SharedString::from(format!("recovery-cancel-{id}")),
                        self.copy.recovery_discard_cancel.clone(),
                        !busy,
                        |this, window, cx| this.recovery_cancel_discard(window, cx),
                        cx,
                    ));
            } else {
                if status == RecoveryPanelEntryStatus::Available {
                    row = row.child(self.conflict_button(
                        SharedString::from(format!("recovery-restore-{id}")),
                        self.copy.recovery_restore.clone(),
                        !busy,
                        move |this, window, cx| {
                            this.recovery_restore(document_id, window, cx);
                        },
                        cx,
                    ));
                }
                row = row.child(self.conflict_button(
                    SharedString::from(format!("recovery-discard-{id}")),
                    self.copy.recovery_discard.clone(),
                    !busy,
                    move |this, window, cx| {
                        this.recovery_request_discard(document_id, window, cx);
                    },
                    cx,
                ));
            }
            panel = panel.child(row);
        }
        Some(panel.into_any_element())
    }

    /// 渲染冲突面板；无视图时不渲染。
    fn render_conflict_panel(
        &self,
        conflict: Option<ConflictPanelData>,
        exits: ConflictExits,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let colors = self.appearance.field_colors();
        let (state, baseline, local, disk) = conflict?;
        let title = self
            .copy
            .errors
            .get(external_state_key(state))
            .cloned()
            .unwrap_or_default();
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .bg(rgb(colors.surface))
            .border_b_1()
            .border_color(rgb(colors.border))
            .child(div().text_xs().text_color(rgb(colors.text)).child(title))
            .child(self.conflict_preview(
                "conflict-baseline",
                "document.conflict_baseline",
                baseline,
            ))
            .child(self.conflict_preview("conflict-local", "document.conflict_local", local));
        if let Some(disk) = disk {
            panel =
                panel.child(self.conflict_preview("conflict-disk", "document.conflict_disk", disk));
        }
        let buttons = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(self.conflict_button(
                "conflict-load-disk",
                self.copy.load_disk.clone(),
                exits.load_disk,
                |this, window, cx| {
                    this.check_external(ExternalCheckIntent::Reload, window, cx);
                },
                cx,
            ))
            .child(self.conflict_button(
                "conflict-confirm-overwrite",
                self.copy.confirm_overwrite.clone(),
                exits.overwrite,
                |this, window, cx| {
                    this.check_external(ExternalCheckIntent::Overwrite, window, cx);
                },
                cx,
            ))
            .child(self.conflict_button(
                "conflict-retry",
                self.copy.retry_external_check.clone(),
                exits.retry,
                |this, window, cx| {
                    this.check_external(ExternalCheckIntent::Retry, window, cx);
                },
                cx,
            ))
            .child(self.conflict_button(
                "conflict-save-as",
                self.copy.save_as.clone(),
                false,
                |_, _, _| {},
                cx,
            ))
            .child(self.conflict_button(
                "conflict-dismiss",
                self.copy.dismiss_conflict.clone(),
                exits.dismiss,
                |this, _, cx| {
                    this.state.dismiss_external();
                    this.update_menu(cx);
                    cx.notify();
                },
                cx,
            ));
        Some(panel.child(buttons).into_any_element())
    }

    /// 窗口侧提示写入口：按承载分类表分流。
    ///
    /// 操作结果类提示进入底部浮层并自行消失；其余提示进入顶部通知横幅，
    /// 粘性可读。两个承载面互不影响：结果类不占用也不清掉横幅槽。
    pub(super) fn publish_feedback(&mut self, key: &'static str, cx: &mut Context<Self>) {
        match toast::carrier(key) {
            toast::Carrier::Toast => {
                let text = self.resolve_feedback_text(key);
                debug_assert!(
                    text.is_some(),
                    "结果类提示键 {key} 没有可解析的文案，浮层会渲染成空卡片"
                );
                if let Some(text) = text {
                    self.publish_toast_text(text, toast::duration(key), cx);
                }
            }
            toast::Carrier::Banner => self.state.set_feedback(key),
        }
        cx.notify();
    }

    /// 把已解析的文案推入浮层队列。
    ///
    /// 归属信息必须在调用前固定：导出版本与"先前文档"前缀只存在于结算现场。
    pub(super) fn publish_toast_text(
        &mut self,
        text: SharedString,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        self.toasts.push(text, duration, Instant::now());
        self.schedule_toast_expiry(cx);
    }

    /// 窗口侧提示写入口：可空键；`None` 表示清掉提示条当前条目。
    ///
    /// 浮层按到期时间自行消失，不随提示条一起清除。
    pub(super) fn publish_feedback_opt(
        &mut self,
        key: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        match key {
            Some(key) => self.publish_feedback(key, cx),
            None => {
                self.state.clear_feedback();
                cx.notify();
            }
        }
    }

    /// 解析提示文案；导出类在此刻组合版本与草稿代次归属。
    ///
    /// 归属信息在入队时刻固定：导出版本只存在于单槽状态，切换标签即失效，
    /// 渲染期再解析会让先前的浮层显示后一次导出的数值。
    fn resolve_feedback_text(&self, key: &str) -> Option<SharedString> {
        let message = self
            .copy
            .errors
            .get(key)
            .cloned()
            .or_else(|| self.copy.sidebar.message(key))?;
        Some(self.export_feedback(key, &message).unwrap_or(message))
    }

    /// 安排一次浮层到期重绘；已有定时器覆盖时不重复安排。
    ///
    /// 定时器只负责唤醒重绘，过期判定由队列按时刻完成，因此迟到的回调
    /// 不会误删新条目。回调在丢弃已到期条目后**再安排一次**：不同时长的
    /// 条目并存时，后一条必须有自己的到期时刻，否则会一直挂在屏上。
    fn schedule_toast_expiry(&mut self, cx: &mut Context<Self>) {
        let Some(expiry) = self.toasts.earliest_expiry() else {
            return;
        };
        if self.toast_expiry_at.is_some_and(|at| at <= expiry) {
            return;
        }
        self.toast_expiry_at = Some(expiry);
        let delay = expiry.saturating_duration_since(Instant::now());
        let timer = cx.background_executor().timer(delay);
        cx.spawn(async move |weak, cx| {
            timer.await;
            let _ = weak.update(cx, |this, cx| {
                this.toast_expiry_at = None;
                this.toasts.expire(Instant::now());
                this.schedule_toast_expiry(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 渲染操作结果浮层；无可见条目时返回 `None`。
    fn render_toasts(&self) -> Option<AnyElement> {
        toast::render_toasts(&self.appearance, self.toasts.entries(), Instant::now())
    }
}

impl Render for NativeDocumentWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presentation_frame = self.record_presentation_frame(window);
        // 其它窗口发布设置后由应用级代次唤醒；在布局前应用，首帧即用新文案。
        self.adopt_published_settings(window, cx);
        self.synchronize_appearance(window, cx);
        self.check_diagram_output();
        self.sync_sidebar_active_document(window, cx);
        let colors = self.appearance.field_colors();
        if let Some((panel, _)) = &self.find_panel {
            panel.update(cx, |panel, cx| panel.set_colors(colors, cx));
        }
        self.push_preference_colors(colors, cx);
        self.push_formula_colors(colors, cx);
        self.push_pdf_margin_colors(colors, cx);
        self.push_code_menu_colors(colors, cx);
        self.prune_toolbar_menu(window, cx);
        if self.preferences.is_open() {
            let page = self.render_preferences(window, cx);
            return div()
                .size_full()
                .flex()
                .flex_col()
                .bg(self.appearance.window_background())
                .when(cfg!(target_os = "macos"), |root| {
                    root.child(shell::window_drag_area(
                        div()
                            .flex()
                            .flex_none()
                            .h(px(32.))
                            .w_full()
                            .child(shell::title_bar_spacer()),
                    ))
                })
                .child(div().flex_1().min_h_0().child(page))
                .children(self.render_toasts())
                .into_any_element();
        }
        self.prune_insert_dialog();
        self.prune_context_menu();
        let probe_ticket = self
            .probe
            .as_mut()
            .and_then(|probe| probe.begin_render(presentation_frame));
        let phase = self
            .state
            .session()
            .and_then(ReadonlySession::pending_phase)
            .map(|phase| match phase {
                crate::ReadonlyOpenPhase::Selecting => self.copy.selecting.clone(),
                crate::ReadonlyOpenPhase::Loading => self.copy.loading.clone(),
            });
        let asset_context = self.current_asset_context();
        self.asset_preview.synchronize(asset_context, cx);
        let viewport_width = f32::from(window.viewport_size().width);
        let metrics = self.reader_metrics(window);
        // 预览占据整块内容区：每帧按当前窗口重算视口，适应模式随之收敛。
        let active_image = self.active_image_tab();
        let preview_active = active_image.is_some();
        if let Some(tab) = active_image {
            // 每帧按当前窗口重算活动图片的视口；其它标签保持各自上次的视口。
            let viewport = self.current_preview_viewport(window);
            if let Some(slot) = self.image_tabs.slot_mut(tab) {
                slot.set_viewport(viewport);
            }
        }
        let mut reader_reset = false;
        if let (Some(reader), Some(document)) = (
            &mut self.reader,
            self.state.session().and_then(|session| session.document()),
        ) {
            if self.probe.is_some() && presentation_frame.is_some() {
                reader.begin_probe_rows();
            }
            match reader.prepare(document, window, metrics, &self.appearance) {
                Ok(reset) => reader_reset = reset,
                Err(error) => self.publish_feedback(layout_error_key(error), cx),
            }
        }
        if reader_reset && let Some(reader) = &self.reader {
            reader.schedule_height_hint(window, cx);
        }
        let document_open = self
            .state
            .session()
            .and_then(|session| session.document())
            .is_some();
        let editable = self
            .state
            .session()
            .and_then(|session| session.document())
            .is_some_and(ReadonlyDocument::is_editable);
        let mode = self
            .state
            .session()
            .and_then(|session| session.document())
            .map(|document| document.core().mode());
        let entity = cx.entity().downgrade();
        self.input_frame = None;
        let container_input = self.reader.as_mut().and_then(|reader| {
            reader.prepare_container_input(
                self.state
                    .session_mut()
                    .and_then(|session| session.document_mut())?,
                self.source_input_site.as_ref(),
            )
        });
        let reader_element = self.reader.as_ref().map(|reader| {
            let top = reader.top_content_row();
            reader.render(move |row, window, cx| {
                entity
                    .update(cx, |this, cx| {
                        this.render_reading_row(row, top, container_input.as_ref(), window, cx)
                    })
                    .unwrap_or_else(|_| div().into_any_element())
            })
        });
        let mut notices: Vec<SharedString> = Vec::new();
        let mut probe_notice = None;
        if let Some(phase) = phase {
            notices.push(phase);
        }
        if let Some(key) = self.state.feedback_key()
            && let Some(message) = self.copy.errors.get(key)
        {
            let text = self
                .export_feedback(key, message)
                .unwrap_or_else(|| message.clone());
            if self.probe.is_some() {
                probe_notice = Some((notices.len(), text.clone()));
            }
            notices.push(text);
        }
        notices.extend(self.detached_export_feedback());
        let downgrade_notices = self
            .state
            .session()
            .map_or(&[][..], ReadonlySession::downgrade_categories)
            .iter()
            .copied()
            .map(parse_fallback_message)
            .filter_map(|key| {
                self.copy
                    .errors
                    .get(key)
                    .map(|message| (key, message.clone()))
            })
            .collect::<Vec<_>>();
        notices.extend(self.preferences.startup_notices(&self.copy.translator));
        let cancel_pending = self
            .reader
            .as_ref()
            .is_some_and(|reader| reader.has_pending_restore());
        let source_location = self.state.feedback_key() == Some("document.edit_protected")
            && self
                .protected_source_location
                .as_ref()
                .is_some_and(|target| {
                    self.state
                        .session()
                        .and_then(|session| session.document())
                        .is_some_and(|document| target.matches(document))
                });
        let watch = self.probe.as_ref().and_then(|probe| {
            probe.observe_visible_frame(presentation_frame, probe_notice, window, cx)
        });
        let notice =
            (!notices.is_empty() || !downgrade_notices.is_empty() || cancel_pending).then(|| {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .bg(rgb(colors.surface))
                    .border_b_1()
                    .border_color(rgb(colors.border))
                    .text_xs()
                    .text_color(rgb(colors.secondary))
                    .when_some(watch, |banner, watch| {
                        banner.on_children_prepainted(move |children, window, _| {
                            watch(&children, window);
                        })
                    })
                    .children(notices)
                    .children(downgrade_notices.into_iter().map(|(key, message)| {
                        div()
                            .id(key)
                            .focusable()
                            .tab_stop(true)
                            .role(Role::Label)
                            .aria_label(message.clone())
                            .focus(move |style| style.text_color(rgb(colors.text)).underline())
                            .child(message)
                    }))
                    .when(source_location, |banner| {
                        let enabled = !self.has_unsettled_input()
                            && self
                                .state
                                .session()
                                .and_then(|session| session.document())
                                .is_some_and(|document| document.core().composition().is_none());
                        banner.child(self.conflict_button(
                            "locate-protected-source",
                            self.copy.locate_protected_source.clone(),
                            enabled,
                            Self::locate_protected_source,
                            cx,
                        ))
                    })
                    .when(cancel_pending, |banner| {
                        banner.child(
                            div()
                                .id("cancel-navigation")
                                .focusable()
                                .tab_stop(true)
                                .role(Role::Button)
                                .aria_label(self.copy.cancel_navigation.clone())
                                .focus(move |style| style.border_color(rgb(colors.accent)))
                                .cursor_pointer()
                                .px_2()
                                .rounded_md()
                                .border_1()
                                .border_color(rgb(colors.border))
                                .hover(move |style| style.bg(rgba(colors.hover)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.visual_input_restore = None;
                                    if let Some(reader) = &this.reader {
                                        reader.cancel_restore();
                                        cx.notify();
                                    }
                                }))
                                .on_key_down(cx.listener(
                                    |this, event: &gpui::KeyDownEvent, _, cx| {
                                        if event.keystroke.key == "enter"
                                            || event.keystroke.key == "space"
                                        {
                                            this.visual_input_restore = None;
                                            if let Some(reader) = &this.reader {
                                                reader.cancel_restore();
                                                cx.notify();
                                            }
                                            cx.stop_propagation();
                                        }
                                    },
                                ))
                                .child(self.copy.cancel_navigation.clone()),
                        )
                    })
            });
        let conflict_view = self
            .state
            .session()
            .and_then(|session| session.document())
            .and_then(ReadonlyDocument::external_view);
        let conflict_exits_now = conflict_exits(editable, conflict_view);
        let conflict = conflict_view.map(|view| {
            (
                view.state,
                view.baseline.clone(),
                view.local.clone(),
                view.disk.clone(),
            )
        });
        let conflict_panel = self.render_conflict_panel(conflict, conflict_exits_now, cx);
        let format_preview = self.render_format_preview(cx);
        let formula_color = self.render_formula_color(cx);
        let pdf_margins = self.render_pdf_margins(cx);
        let recovery_panel = if self.state.panel.is_visible() {
            self.render_recovery_panel(cx)
        } else {
            None
        };
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let muted = self.appearance.chrome("muted", tokens::SECONDARY);
        let selection = self.appearance.chrome("selection", tokens::SURFACE);
        let open_button = div()
            .id("open-document")
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(self.copy.open.clone())
            .focus(move |style| style.border_color(rgb(accent)))
            .cursor_pointer()
            .px_4()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .bg(rgb(selection))
            .text_color(rgb(accent))
            .text_size(px(13.0))
            .hover(move |style| style.border_color(rgb(accent)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    this.open_document(&OpenDocument, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_click(
                cx.listener(|this, _, window, cx| this.open_document(&OpenDocument, window, cx)),
            )
            .child(self.copy.open.clone());
        let new_button = div()
            .id("new-document")
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(self.copy.new_document.clone())
            .focus(move |style| style.border_color(rgb(accent)))
            .cursor_pointer()
            .px_4()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .bg(rgb(selection))
            .text_color(rgb(accent))
            .text_size(px(13.0))
            .hover(move |style| style.border_color(rgb(accent)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    this.new_document(&NewDocument, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_click(
                cx.listener(|this, _, window, cx| this.new_document(&NewDocument, window, cx)),
            )
            .child(self.copy.new_document.clone());
        let content_body = if preview_active {
            self.render_preview(cx)
        } else {
            match reader_element {
                Some(reader) => div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .when_some(recovery_panel, |body, panel| body.child(panel))
                    .child(reader)
                    .into_any_element(),
                None => {
                    let mut body = div().flex_1().min_h_0().w_full().flex().flex_col();
                    if let Some(panel) = recovery_panel {
                        body = body.child(panel);
                    }
                    body.when(start_page_visible(self.state.tab_count()), |body| {
                        body.child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .text_color(rgb(muted))
                                        .child(self.copy.empty.clone()),
                                )
                                .child(div().flex().gap_2().child(open_button).child(new_button)),
                        )
                    })
                    .into_any_element()
                }
            }
        };
        let toolbar = self.render_toolbar(window, mode, preview_active, cx);
        let current_id = self
            .state
            .session()
            .and_then(|session| session.document())
            .map(|document| document.core().document_id());
        let adopted = self
            .statistics
            .as_ref()
            .filter(|(id, _, _)| current_id.is_some_and(|current| current == id));
        let status = if preview_active {
            let (preview_phase, preview_view, preview_failure) = self.active_preview_state();
            shell::status_row(&self.appearance)
                .child(div().child(self.copy.preview_label.clone()))
                .when_some(
                    self.state
                        .feedback_key()
                        .and_then(|key| self.copy.errors.get(key).cloned()),
                    |row, message| row.child(div().child(message)),
                )
                .child(div().flex_1())
                .child(div().child(self.preview_state_label(
                    preview_phase,
                    preview_view.as_ref(),
                    preview_failure,
                )))
        } else {
            let mut row = shell::status_row(&self.appearance)
                .when(document_open, |row| match adopted {
                    Some((_, characters, lines)) => row
                        .child(div().child(characters.clone()))
                        .child(div().child(lines.clone())),
                    None => row.child(div().child(self.copy.statistics_pending.clone())),
                })
                .child(div().flex_1());
            if let Some(mode) = mode {
                row = row.child(self.status_mode_toggle(mode, cx));
            }
            row
        };
        let status = status.child(self.render_quick_appearance(cx));
        let sidebar = self
            .sidebar
            .visible()
            .then(|| self.render_sidebar(viewport_width, cx));
        // 标签栏与列表共用同一帧快照：每个标签的修改标识每帧只读取一次。
        let tab_views = self.state.tab_views();
        let tab_labels = self.tab_labels(&tab_views);
        let area_width = self.content_area_width(viewport_width);
        self.reveal_active_tab(&tab_views, area_width, window, cx);
        let content = shell::content_row(sidebar.is_some())
            .children(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .rounded(px(12.))
                    .overflow_hidden()
                    .child(self.render_tab_bar(&tab_views, &tab_labels, cx))
                    .when(!preview_active, |body| {
                        body.bg(rgb(self
                            .appearance
                            .content(&["colors", "background"], tokens::SURFACE)))
                            .children(notice)
                            .children(conflict_panel)
                            .children(format_preview)
                            .children(formula_color)
                            .children(pdf_margins)
                            .children(self.find_panel.as_ref().map(|(panel, _)| panel.clone()))
                    })
                    .child(content_body)
                    .child(status),
            );
        let root = div()
            .size_full()
            .bg(self.appearance.window_background())
            .text_color(rgb(self.appearance.chrome("text", tokens::TEXT)))
            .font(self.appearance.ui_font())
            .text_size(px(self.appearance.ui_size()))
            .key_context(if editable {
                "M1Window M2Editor"
            } else {
                "M1Window"
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::document_key))
            .on_action(cx.listener(Self::new_document))
            .on_action(cx.listener(Self::open_workspace_folder))
            .on_action(cx.listener(Self::close_workspace))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::show_files_view))
            .on_action(cx.listener(Self::show_outline_view))
            .on_action(cx.listener(Self::new_window))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(Self::open_document))
            .on_action(cx.listener(Self::select_diagram_theme))
            .on_action(cx.listener(Self::import_diagram_theme))
            .on_action(cx.listener(Self::delete_diagram_theme))
            .on_action(cx.listener(Self::diagram_output_action))
            .on_action(cx.listener(Self::export_html))
            .on_action(cx.listener(Self::export_pdf))
            .on_action(cx.listener(Self::export_docx))
            .on_action(cx.listener(Self::change_pdf_setting))
            .on_action(cx.listener(Self::edit_pdf_margins))
            .on_action(cx.listener(Self::select_docx_typography))
            .on_action(cx.listener(Self::select_docx_code_style))
            .on_action(cx.listener(Self::refresh_themes))
            .on_action(cx.listener(Self::open_theme_directory))
            .on_action(cx.listener(Self::import_theme_package))
            .on_action(cx.listener(Self::cancel_export_wait))
            .on_action(cx.listener(Self::follow_formula_surface))
            .on_action(cx.listener(Self::transparent_formula))
            .on_action(cx.listener(Self::edit_formula_color))
            .on_action(cx.listener(Self::save_document))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::load_disk))
            .on_action(cx.listener(Self::confirm_overwrite))
            .on_action(cx.listener(Self::retry_external_check))
            .on_action(cx.listener(Self::dismiss_conflict))
            .on_action(cx.listener(Self::cancel_save_wait_action))
            .on_action(cx.listener(Self::close_document))
            .on_action(cx.listener(Self::close_other_tabs_action))
            .on_action(cx.listener(Self::close_all_tabs_action))
            .on_action(cx.listener(Self::quit_app))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::format_markdown))
            .on_action(cx.listener(Self::show_table_operations))
            .on_action(cx.listener(Self::on_bold))
            .on_action(cx.listener(Self::on_italic))
            .on_action(cx.listener(Self::on_strike))
            .on_action(cx.listener(Self::on_inline_code))
            .on_action(cx.listener(Self::on_link))
            .on_action(cx.listener(Self::insert_image_action))
            .on_action(cx.listener(Self::on_paragraph))
            .on_action(cx.listener(Self::on_heading_one))
            .on_action(cx.listener(Self::on_heading_two))
            .on_action(cx.listener(Self::on_heading_three))
            .on_action(cx.listener(Self::on_heading_four))
            .on_action(cx.listener(Self::on_heading_five))
            .on_action(cx.listener(Self::on_heading_six))
            .on_action(cx.listener(Self::on_quote))
            .on_action(cx.listener(Self::on_ordered_list))
            .on_action(cx.listener(Self::on_unordered_list))
            .on_action(cx.listener(Self::on_task_list))
            .on_action(cx.listener(Self::on_code_block))
            .on_action(cx.listener(Self::on_math_block))
            .on_action(cx.listener(Self::on_thematic_break))
            .on_action(cx.listener(|this, _: &Cut, window, cx| {
                this.dispatch_edit(EditAction::Cut, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Copy, window, cx| {
                this.dispatch_edit(EditAction::Copy, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Paste, window, cx| {
                this.dispatch_edit(EditAction::Paste, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PastePlain, window, cx| {
                this.dispatch_edit(EditAction::PastePlain, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                this.dispatch_edit(EditAction::SelectAll, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Undo, window, cx| {
                this.dispatch_edit(EditAction::Undo, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Redo, window, cx| {
                this.dispatch_edit(EditAction::Redo, window, cx)
            }))
            .on_drag_move::<workspace_sidebar::SidebarResize>(
                cx.listener(Self::resize_sidebar_drag),
            )
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.open_external_paths(
                    OpenRequestSource::Drop,
                    paths.paths().to_vec(),
                    window,
                    cx,
                );
                this.update_menu(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CancelNavigation, window, cx| {
                if this.state.close_flow_prompt().is_some() {
                    this.cancel_close_prompt(window, cx);
                    return;
                }
                if this.dismiss_toolbar_menu(window, cx) || this.dismiss_tab_list(window, cx) {
                    return;
                }
                if this.dismiss_sidebar_menu(window, cx)
                    || this.dismiss_sidebar_name_dialog(window, cx)
                {
                    return;
                }
                if this.dismiss_pdf_margins(window, cx)
                    || this.dismiss_formula_color(window, cx)
                    || this.cancel_code_language_menu(window, cx)
                    || this.dismiss_quick_appearance(window, cx)
                {
                    return;
                }
                if this.dismiss_insert_dialog(window, cx) {
                    return;
                }
                if this.dismiss_context_menu(window, cx) {
                    return;
                }
                if this.dismiss_table_menu(window, cx) {
                    return;
                }
                if this.dismiss_format_preview(window, cx) {
                    return;
                }
                if this.close_focused_find(window, cx) || this.escape_document_input(window, cx) {
                    return;
                }
                let input_restore_cancelled = this.visual_input_restore.take().is_some();
                let navigation_cancelled = this
                    .reader
                    .as_ref()
                    .is_some_and(ReaderSurface::cancel_restore);
                if navigation_cancelled || input_restore_cancelled {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &VisualView, window, cx| {
                this.request_view(EditorMode::Visual, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SourceView, window, cx| {
                this.request_view(EditorMode::Source, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ReadPageUp, window, cx| {
                if let Some(reader) = &this.reader {
                    reader.page(-1.0, window.viewport_size().height);
                    if let Some(evidence) = &this.evidence {
                        evidence.borrow_mut().event("scroll-key");
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ReadPageDown, window, cx| {
                if let Some(reader) = &this.reader {
                    reader.page(1.0, window.viewport_size().height);
                    if let Some(evidence) = &this.evidence {
                        evidence.borrow_mut().event("scroll-key");
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ReadStart, _, cx| {
                if let Some(reader) = &this.reader {
                    reader.start();
                    if let Some(evidence) = &this.evidence {
                        evidence.borrow_mut().event("scroll-key");
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ReadEnd, _, cx| {
                if let Some(reader) = &this.reader {
                    reader.end();
                    if let Some(evidence) = &this.evidence {
                        evidence.borrow_mut().event("scroll-key");
                    }
                    cx.notify();
                }
            }))
            .on_action(
                cx.listener(|this, _: &FocusNext, window, cx| this.route_tab(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FocusPrevious, window, cx| this.route_tab(true, window, cx)),
            )
            .on_action(cx.listener(Self::invalidate_font))
            .on_action(cx.listener(Self::open_preferences))
            .on_action(cx.listener(Self::show_shortcuts))
            .on_action(cx.listener(Self::show_about))
            .flex()
            .flex_col()
            .child(toolbar)
            // GPUI 0.3.9 采用最后注册的 handler，正文绘制时覆盖此组合借位。
            .children(self.offscreen_input(cx))
            .child(content)
            .children(self.render_quick_appearance_options(window, cx))
            .children(self.render_table_menu(window, cx))
            .children(self.render_code_language_menu(window, cx))
            .children(self.render_context_menu(window, cx))
            .children(self.render_toolbar_menu(window, cx))
            .children(self.render_insert_dialog(cx))
            .children(self.render_sidebar_menu(window, cx))
            .children(self.render_sidebar_name_dialog(cx))
            .children(self.render_tab_list(&tab_views, &tab_labels, area_width, cx))
            .children(self.render_close_prompt(cx))
            .children(self.render_toasts());
        #[cfg(debug_assertions)]
        let root = root.on_action(cx.listener(|this, _: &ReportLayout, _, _| {
            if let Some(reader) = &this.reader {
                reader.report();
            }
        }));
        #[cfg(debug_assertions)]
        let root = root
            .on_action(cx.listener(Self::toggle_image_preview))
            .on_action(cx.listener(Self::toggle_highlight))
            .on_action(cx.listener(Self::toggle_table_enhancement))
            .on_action(cx.listener(Self::cycle_code_theme))
            .on_action(cx.listener(Self::cycle_code_mode))
            .on_action(cx.listener(Self::cycle_app_appearance));
        if let Some(serial) = probe_ticket {
            let submitted = cx.entity().downgrade();
            // 锁定 GPUI 在同一 window update 中 draw 后调用 present；effect 回调
            // 因而观察到提交后的虚拟项，但不代表 GPU 完成或屏幕扫描输出。
            window.defer(cx, move |_, cx| {
                let _ = submitted.update(cx, |this, _| this.probe_frame(serial));
            });
            let laid_out = cx.entity().downgrade();
            root.on_children_prepainted(move |_, _, cx| {
                let _ = laid_out.update(cx, |this, _| this.probe_layout(serial));
            })
            .into_any_element()
        } else {
            root.into_any_element()
        }
    }
}
