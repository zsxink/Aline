//! 窗口拥有的派生预览。按当前投影作废，单任务防抖，后台回收后才接下一项。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aline_app_core::AppearanceMode;
use aline_buffer::{TextBudget, TextSnapshot};
use aline_markdown::{DrawnRange, ParseBudget, ParseConfig, PresentationKind, ProjectionId, parse};
use aline_plugin::{CapabilityId, RequestInput};
use gpui::{
    AnyElement, App, Context, Image, ImageFormat, ImageSource, ObjectFit, RenderImage,
    SharedString, div, img, prelude::*, px,
};

use super::{NativeDocumentWindow, diagram_output::DiagramAsset};
use crate::media::{ImageDimensions, MediaBudget, probe_image};
use crate::render_worker::{
    AssetRenderer, BuiltinDiagramTheme, Cancellation, RenderLimits, execute,
    execute_custom_diagram, execute_formula_color,
};
use crate::{EditorMode, ParseConfigGeneration, PluginTaskKey, ReadonlyDocument, WorkingVersion};

const DEBOUNCE: Duration = Duration::from_millis(300);
const CACHE_ASSETS: usize = 8;
pub(super) const INLINE_PER_ROW: usize = CACHE_ASSETS;
// V-06 的应用二进制取证覆盖了源码、净化后 SVG、2× 像素和子进程期限。
const RENDER_LIMITS: RenderLimits = RenderLimits {
    source_bytes: 64 * 1024,
    svg_bytes: 1024 * 1024,
    pixels: 8_000_000,
    timeout: Duration::from_secs(2),
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PreviewContext {
    projection: ProjectionId,
    version: WorkingVersion,
    parse_config: ParseConfigGeneration,
    open_block: bool,
    plugins: u64,
    theme: u64,
    diagram_theme: BuiltinDiagramTheme,
    custom_diagram: Option<Arc<[u8]>>,
    formula_background: Option<u32>,
    formula_color: Option<[u8; 3]>,
}

impl PreviewContext {
    pub(super) fn current(
        document: &ReadonlyDocument,
        generation: u64,
        theme: u64,
        mode: AppearanceMode,
    ) -> Option<Self> {
        if document.core().mode() != EditorMode::Visual
            || document.core().composition().is_some()
            || (!document.is_parse_current() && !document.core().has_open_block())
        {
            return None;
        }
        Some(Self {
            projection: document.parsed().projection().id().clone(),
            version: document.core().version(),
            parse_config: document.core().parse_config_generation(),
            open_block: document.core().has_open_block(),
            plugins: generation,
            theme,
            diagram_theme: if mode == AppearanceMode::Dark {
                BuiltinDiagramTheme::Dark
            } else {
                BuiltinDiagramTheme::Light
            },
            custom_diagram: None,
            formula_background: None,
            formula_color: None,
        })
    }

    pub(super) fn with_diagram(
        mut self,
        (theme, custom): (BuiltinDiagramTheme, Option<Arc<[u8]>>),
    ) -> Self {
        self.diagram_theme = theme;
        self.custom_diagram = custom;
        self
    }

    pub(super) fn with_formula(mut self, background: Option<u32>, color: Option<[u8; 3]>) -> Self {
        self.formula_background = background;
        self.formula_color = color;
        self
    }

    pub(super) fn mermaid(&self) -> AssetRenderer {
        AssetRenderer::Mermaid(self.diagram_theme)
    }

    pub(super) fn matches_diagram_theme(
        &self,
        (theme, custom): &(BuiltinDiagramTheme, Option<Arc<[u8]>>),
    ) -> bool {
        self.diagram_theme == *theme && self.custom_diagram.as_ref() == custom.as_ref()
    }
}

/// 从整文绘制投影校验过的公式起点生成；缓存上下文负责隔离投影身份。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct InlineMathId(usize);

impl InlineMathId {
    pub(super) fn new(range: &DrawnRange) -> Self {
        Self(range.byte_range().start)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct PreviewKey {
    row: usize,
    inline: Option<InlineMathId>,
}

impl PreviewKey {
    pub(super) const fn block(row: usize) -> Self {
        Self { row, inline: None }
    }

    pub(super) const fn inline(row: usize, id: InlineMathId) -> Self {
        Self {
            row,
            inline: Some(id),
        }
    }

    fn priority(self, top: usize) -> (bool, usize, Option<InlineMathId>) {
        (self.row < top, self.row.abs_diff(top), self.inline)
    }
}

pub(super) struct AssetPreview {
    pub(super) trace: Option<super::resource_evidence::Frame>,
    traces: BTreeMap<PreviewKey, super::resource_evidence::Ticket>,
    executable: Option<PathBuf>,
    limits: RenderLimits,
    pub(super) context: Option<PreviewContext>,
    queued: Option<PreviewKey>,
    pending: Option<(PreviewKey, Cancellation)>,
    entries: BTreeMap<PreviewKey, Option<PreviewImage>>,
    lifetime: Arc<Mutex<WorkerLifetime>>,
}

#[derive(Default)]
struct WorkerLifetime {
    quitting: bool,
    active: Option<Cancellation>,
}

struct ActiveWorker(Arc<Mutex<WorkerLifetime>>);

impl ActiveWorker {
    fn begin(lifetime: Arc<Mutex<WorkerLifetime>>, cancel: &Cancellation) -> Option<Self> {
        {
            let mut state = lifetime.lock().ok()?;
            if state.quitting || state.active.is_some() || cancel.is_cancelled() {
                return None;
            }
            state.active = Some(cancel.clone());
        }
        Some(Self(lifetime))
    }
}

impl Drop for ActiveWorker {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.lock() {
            state.active = None;
        }
    }
}

pub(super) enum PreviewSource {
    Body(String),
    Draft(String, ParseConfig),
}

impl PreviewSource {
    fn render_body(self, renderer: AssetRenderer) -> Option<String> {
        match self {
            Self::Body(source) => Some(source),
            Self::Draft(source, config) => {
                let source_len = source.len();
                let snapshot = TextSnapshot::new(source, TextBudget::new(source_len)).ok()?;
                let budget = ParseBudget::m0().with_max_source_bytes(source_len);
                let parsed = parse(&snapshot, config, budget).ok()?;
                let [root] = parsed.presentation() else {
                    return None;
                };
                let node = match (renderer, root.kind()) {
                    (AssetRenderer::Formula, PresentationKind::Paragraph) => {
                        let [child] = root.children() else {
                            return None;
                        };
                        child
                    }
                    _ => root,
                };
                let drawn = parsed
                    .projection()
                    .drawn_text()
                    .get(node.drawn_range().byte_range())?;
                let source = match (renderer, node.kind()) {
                    (AssetRenderer::Formula, PresentationKind::DisplayMath) => {
                        drawn.trim().strip_prefix("$$")?.strip_suffix("$$")?.trim()
                    }
                    (
                        AssetRenderer::Mermaid(_),
                        PresentationKind::CodeBlock { info, fenced: true },
                    ) if info.split_whitespace().next() == Some("mermaid") => drawn.trim(),
                    _ => return None,
                };
                (!source.is_empty()).then(|| source.to_owned())
            }
        }
    }
}

pub(super) struct PreviewImage {
    pub(super) image: Arc<RenderImage>,
    pub(super) size: ImageDimensions,
    pub(super) background: Option<u32>,
    diagram_svg: Option<Arc<[u8]>>,
}

impl AssetPreview {
    pub(super) fn new() -> Self {
        #[cfg(debug_assertions)]
        let limits = trial_limits().unwrap_or(RENDER_LIMITS);
        #[cfg(not(debug_assertions))]
        let limits = RENDER_LIMITS;
        Self {
            trace: None,
            traces: BTreeMap::new(),
            executable: std::env::current_exe().ok(),
            limits,
            context: None,
            queued: None,
            pending: None,
            entries: BTreeMap::new(),
            lifetime: Arc::new(Mutex::new(WorkerLifetime::default())),
        }
    }

    pub(super) fn install_quit_hook(&self, cx: &App) {
        if self.executable.is_none() {
            return;
        }
        let lifetime = self.lifetime.clone();
        cx.on_app_quit(move |cx| {
            let lifetime = lifetime.clone();
            let executor = cx.background_executor().clone();
            if let Ok(mut state) = lifetime.lock() {
                state.quitting = true;
                if let Some(cancel) = &state.active {
                    cancel.cancel();
                }
            }
            async move {
                while lifetime.lock().is_ok_and(|state| state.active.is_some()) {
                    executor.timer(Duration::from_millis(5)).await;
                }
            }
        })
        .detach();
    }

    pub(super) fn synchronize(&mut self, context: Option<PreviewContext>, cx: &mut App) {
        if self.context != context {
            self.context = context;
            if let Some((key, cancel)) = &self.pending
                && !cancel.is_cancelled()
                && let Some(t) = self.traces.get(key)
            {
                t.mark("cancel");
            }
            self.traces.clear();
            let images: Vec<_> = std::mem::take(&mut self.entries)
                .into_values()
                .flatten()
                .map(|preview| preview.image)
                .collect();
            if !images.is_empty() {
                cx.defer(move |cx| {
                    for image in images {
                        cx.drop_image(image, None);
                    }
                });
            }
            self.queued = None;
            if let Some((_, cancel)) = &self.pending {
                cancel.cancel();
            }
        }
    }

    pub(super) fn can_schedule(&self) -> bool {
        self.queued.is_none()
            && self.pending.is_none()
            && self.executable.is_some()
            && self.context.is_some()
    }

    pub(super) fn source_limit(&self, key: PreviewKey, top: usize) -> Option<u64> {
        if !self.can_schedule()
            || self.entries.contains_key(&key)
            || (self.entries.len() >= CACHE_ASSETS && self.evict_for(key, top).is_none())
        {
            return None;
        }
        Some(self.limits.source_bytes)
    }

    fn reserve(&mut self, key: PreviewKey, top: usize) -> Option<PreviewImage> {
        self.queued = Some(key);
        if self.entries.len() < CACHE_ASSETS {
            return None;
        }
        let victim = self.evict_for(key, top)?;
        self.traces.remove(&victim);
        self.entries.remove(&victim).flatten()
    }

    pub(super) fn defer_preview(
        &mut self,
        key: PreviewKey,
        top: usize,
        expected: PreviewContext,
        renderer: AssetRenderer,
        source: Option<PreviewSource>,
        cx: &mut Context<NativeDocumentWindow>,
    ) {
        let retired = self.reserve(key, top);
        if let Some(frame) = &self.trace {
            let kind = if matches!(renderer, AssetRenderer::Mermaid(_)) {
                "mermaid"
            } else {
                "formula"
            };
            self.traces.insert(key, frame.request(kind));
        }

        let entity = cx.entity().downgrade();
        cx.defer(move |cx| {
            if let Some(preview) = retired {
                cx.drop_image(preview.image, None);
            }
            let _ = entity.update(cx, |this, cx| {
                if let Some(source) = source {
                    this.schedule_asset_preview(key, expected, renderer, source, cx);
                } else if this.asset_preview.queued == Some(key)
                    && this.asset_preview.context.as_ref() == Some(&expected)
                {
                    this.asset_preview.queued = None;
                    this.asset_preview.entries.insert(key, None);
                    if let Some(t) = this.asset_preview.traces.get(&key) {
                        t.mark("diagnose");
                    }
                    cx.notify();
                }
            });
        });
    }

    fn evict_for(&self, key: PreviewKey, top: usize) -> Option<PreviewKey> {
        let last = self
            .entries
            .keys()
            .copied()
            .max_by_key(|key| key.priority(top))?;
        (key.priority(top) < last.priority(top)).then_some(last)
    }

    pub(super) fn inline_image(&self, key: PreviewKey) -> Option<&PreviewImage> {
        self.entries.get(&key)?.as_ref()
    }

    pub(super) fn inline_feedback(
        &self,
        row: usize,
        pending: SharedString,
        failed: SharedString,
    ) -> Option<AnyElement> {
        let matches = |key: &PreviewKey| key.row == row && key.inline.is_some();
        if self
            .entries
            .iter()
            .any(|(key, entry)| matches(key) && entry.is_none())
        {
            return Some(div().child(failed).into_any_element());
        }
        self.pending
            .as_ref()
            .filter(|(key, token)| matches(key) && !token.is_cancelled())
            .map(|_| div().child(pending).into_any_element())
    }

    pub(super) fn diagram(&self, key: PreviewKey) -> Option<DiagramAsset> {
        let preview = self.entries.get(&key)?.as_ref()?;
        Some(DiagramAsset {
            svg: preview.diagram_svg.clone()?,
            raster: preview.image.clone(),
        })
    }

    pub(super) fn render_started(&self) -> bool {
        self.traces
            .values()
            .any(|ticket| ticket.rendering_started())
    }

    pub(super) fn witness(&self, row: usize) -> Option<super::resource_evidence::Witness> {
        let frame = self.trace.as_ref()?;
        let key = PreviewKey::block(row);
        let ticket = self.traces.get(&key)?;
        let stage = match self.entries.get(&key) {
            Some(Some(_)) => "visible-ready",
            Some(None) => "visible-fallback",
            None => "visible-pending",
        };
        Some(super::resource_evidence::Witness(
            frame.clone(),
            ticket.clone(),
            stage,
        ))
    }

    pub(super) fn element(
        &self,
        key: PreviewKey,
        pending: SharedString,
        failed: SharedString,
    ) -> Option<AnyElement> {
        if let Some(frame) = &self.trace
            && let Some(ticket) = self.traces.get(&key)
        {
            let stage = match self.entries.get(&key) {
                Some(Some(_)) => Some("ready"),
                Some(None) => Some("fallback"),
                None if self
                    .pending
                    .as_ref()
                    .is_some_and(|(index, token)| *index == key && !token.is_cancelled()) =>
                {
                    Some("pending")
                }
                _ => None,
            };
            if let Some(stage) = stage {
                frame.show(ticket, stage);
            }
        }
        match self.entries.get(&key) {
            Some(Some(asset)) => {
                let width = asset.size.width() as f32;
                let height = asset.size.height() as f32;
                let scale = (240. / height).min(1.);
                Some(
                    img(ImageSource::Render(asset.image.clone()))
                        .w(px(width * scale))
                        .max_w_full()
                        .h(px(height * scale))
                        .object_fit(ObjectFit::Contain)
                        .when_some(asset.background, |preview, color| {
                            preview.bg(gpui::rgb(color))
                        })
                        .into_any_element(),
                )
            }
            Some(None) => Some(div().child(failed).into_any_element()),
            None if self
                .pending
                .as_ref()
                .is_some_and(|(index, token)| *index == key && !token.is_cancelled()) =>
            {
                Some(div().child(pending).into_any_element())
            }
            None => None,
        }
    }
}

impl Drop for AssetPreview {
    fn drop(&mut self) {
        if let Some((_, token)) = &self.pending {
            token.cancel();
        }
    }
}

impl NativeDocumentWindow {
    pub(super) fn schedule_asset_preview(
        &mut self,
        key: PreviewKey,
        expected: PreviewContext,
        renderer: AssetRenderer,
        source: PreviewSource,
        cx: &mut Context<Self>,
    ) {
        if self.asset_preview.queued != Some(key)
            || self.asset_preview.context.as_ref() != Some(&expected)
        {
            return;
        }
        self.asset_preview.queued = None;
        let capability = capability(renderer);
        let Some(document) = self.state.session().and_then(|session| session.document()) else {
            return;
        };
        let ticket = if capability == CapabilityId::MERMAID {
            self.plugins.begin_diagram_task(document.core())
        } else {
            self.plugins.begin_task(capability, document.core())
        };
        let Ok(ticket) = ticket else {
            return;
        };
        let Some(executable) = self.asset_preview.executable.clone() else {
            return;
        };
        let limits = self.asset_preview.limits;
        let cancel = Cancellation::new();
        self.asset_preview.pending = Some((key, cancel.clone()));
        let trace = self.asset_preview.traces.get(&key).cloned();
        let mut adoption = super::resource_evidence::Adoption(trace.clone());
        if let Some(t) = &trace {
            t.mark("debounce");
        }
        let timer = cx.background_executor().timer(DEBOUNCE);
        let svg_renderer = cx.svg_renderer();
        let lifetime = self.asset_preview.lifetime.clone();
        let custom = expected.custom_diagram.clone();
        let background = if renderer == AssetRenderer::Formula {
            expected.formula_background
        } else {
            None
        };
        let canvas = self
            .appearance
            .content(&["colors", "background"], super::tokens::SURFACE);
        let work = cx.background_executor().spawn(async move {
            timer.await;
            let running = ActiveWorker::begin(lifetime, &cancel)?;
            let source = source.render_body(renderer)?;
            let formula_color = match renderer {
                AssetRenderer::Formula => expected.formula_color,
                _ => None,
            };
            let renderer = match (renderer, formula_color) {
                (AssetRenderer::Formula, None)
                    if super::formula_settings::prefers_light_ink(background.unwrap_or(canvas)) =>
                {
                    AssetRenderer::FormulaLightInk
                }
                _ => renderer,
            };
            if let Some(t) = &trace {
                t.mark("render-start");
            }
            let result = match (renderer, custom, formula_color) {
                (AssetRenderer::Formula, _, Some(color)) => {
                    execute_formula_color(&executable, color, &source, limits, &cancel)
                }
                (AssetRenderer::Mermaid(_), Some(theme), _) => {
                    execute_custom_diagram(&executable, &theme, &source, limits, &cancel)
                }
                _ => execute(&executable, renderer, &source, limits, &cancel),
            };
            drop(running);
            if let Some(t) = &trace {
                t.mark(if result.is_ok() {
                    "render-ok"
                } else {
                    "render-failed"
                });
            }
            let bytes = result.ok()?;
            let diagram_svg =
                matches!(renderer, AssetRenderer::Mermaid(_)).then(|| Arc::from(bytes.as_slice()));
            let budget = MediaBudget::new(limits.svg_bytes, limits.pixels, limits.pixels * 4, 1);
            let size = probe_image(&bytes, budget).ok()?.dimensions;
            let preview = PreviewImage {
                size,
                background,
                diagram_svg,
                image: Image::from_bytes(ImageFormat::Svg, bytes)
                    .to_image_data(svg_renderer)
                    .ok()?,
            };
            if let Some(t) = &trace {
                t.mark("raster-ok");
            }
            Some(preview)
        });
        cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |this, cx| {
                let active = this
                    .asset_preview
                    .pending
                    .take()
                    .is_some_and(|(index, token)| index == key && !token.is_cancelled());
                if active && this.accept_asset_ticket(&expected, &ticket) {
                    let stage = if result.is_some() {
                        "adopt"
                    } else {
                        "diagnose"
                    };
                    this.asset_preview.entries.insert(key, result);
                    adoption.finish(stage);
                } else {
                    adoption.finish("reject");
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn current_asset_context(&self) -> Option<PreviewContext> {
        let document = self
            .state
            .session()
            .and_then(|session| session.document())?;
        PreviewContext::current(
            document,
            self.plugins.asset_generation(),
            self.plugins.theme_generation(),
            self.content_plugins.app_mode,
        )
        .map(|context| {
            context
                .with_diagram(
                    self.diagram_settings
                        .effective(self.content_plugins.app_mode),
                )
                .with_formula(
                    self.formula_settings.background(self.formula_surface()),
                    self.formula_color(),
                )
        })
    }

    fn accept_asset_ticket(&self, expected: &PreviewContext, ticket: &PluginTaskKey) -> bool {
        let Some(document) = self.state.session().and_then(|session| session.document()) else {
            return false;
        };
        let current = self.current_asset_context();
        current.as_ref() == Some(expected)
            && self
                .plugins
                .adopt(ticket, document.core(), RequestInput::None)
                .is_ok()
    }
}

pub(super) fn capability(renderer: AssetRenderer) -> CapabilityId {
    match renderer {
        AssetRenderer::Formula | AssetRenderer::FormulaLightInk => CapabilityId::MATH,
        AssetRenderer::Mermaid(_) => CapabilityId::MERMAID,
    }
}

#[cfg(debug_assertions)]
fn trial_limits() -> Option<RenderLimits> {
    let raw = std::env::var("ALINE_M4_RENDER_BUDGET").ok()?;
    let mut fields = raw.split(',').map(|field| field.parse::<u64>().ok());
    let source_bytes = fields.next()??;
    let svg_bytes = fields.next()??;
    let pixels = fields.next()??;
    let timeout = Duration::from_millis(fields.next()??);
    fields.next().is_none().then_some(RenderLimits {
        source_bytes,
        svg_bytes,
        pixels,
        timeout,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagram_theme_matches_even_when_only_formula_settings_change() -> Result<(), String> {
        let snapshot = TextSnapshot::new(String::new(), TextBudget::new(1))
            .map_err(|error| format!("{error:?}"))?;
        let parsed = parse(&snapshot, ParseConfig::m0(), ParseBudget::m0())
            .map_err(|error| format!("{error:?}"))?;
        let original = PreviewContext {
            projection: parsed.projection().id().clone(),
            version: WorkingVersion::new(
                aline_buffer::DocumentRevision::initial(),
                crate::DraftGeneration::initial(),
            ),
            parse_config: ParseConfigGeneration::initial(),
            open_block: false,
            plugins: 0,
            theme: 0,
            diagram_theme: BuiltinDiagramTheme::Light,
            custom_diagram: None,
            formula_background: None,
            formula_color: None,
        };
        let mut changed = original.clone().with_formula(Some(0x121212), None);
        changed.plugins += 1;
        assert_ne!(original, changed);
        assert!(changed.matches_diagram_theme(&(BuiltinDiagramTheme::Light, None)));
        assert!(!changed.matches_diagram_theme(&(BuiltinDiagramTheme::Dark, None)));
        Ok(())
    }

    #[test]
    fn draft_extracts_current_body_and_rejects_changed_block_kind() {
        let draft = |source: &str| PreviewSource::Draft(source.into(), ParseConfig::m0());
        let mermaid = AssetRenderer::Mermaid(BuiltinDiagramTheme::Light);
        assert_eq!(
            draft(r"$$\frac{2}{3}$$").render_body(AssetRenderer::Formula),
            Some(r"\frac{2}{3}".into())
        );
        assert_eq!(
            draft("~~~mermaid\nflowchart LR\n A --> C\n~~~").render_body(mermaid),
            Some("flowchart LR\n A --> C".into())
        );
        assert_eq!(
            draft("~~~rust\nfn main() {}\n~~~").render_body(mermaid),
            None
        );
        assert_eq!(draft("$x$").render_body(AssetRenderer::Formula), None);
    }

    #[test]
    fn preview_cache_prioritizes_the_current_viewport() {
        let mut preview = AssetPreview::new();
        for row in 0..CACHE_ASSETS {
            preview.entries.insert(PreviewKey::block(row), None);
        }

        assert_eq!(preview.evict_for(PreviewKey::block(CACHE_ASSETS), 0), None);
        assert!(
            preview
                .reserve(PreviewKey::block(CACHE_ASSETS), CACHE_ASSETS)
                .is_none()
        );
        assert!(!preview.entries.contains_key(&PreviewKey::block(0)));
        assert_eq!(preview.queued, Some(PreviewKey::block(CACHE_ASSETS)));
    }

    #[test]
    fn worker_lifetime_rejects_launch_after_quit_and_clears_active_on_drop() -> Result<(), String> {
        let lifetime = Arc::new(Mutex::new(WorkerLifetime::default()));
        let token = Cancellation::new();
        let running = ActiveWorker::begin(lifetime.clone(), &token);
        assert!(running.is_some());
        assert!(ActiveWorker::begin(lifetime.clone(), &token).is_none());
        drop(running);

        {
            let mut state = lifetime.lock().map_err(|error| error.to_string())?;
            assert!(state.active.is_none());
            state.quitting = true;
        }
        assert!(ActiveWorker::begin(lifetime, &token).is_none());
        Ok(())
    }
}
