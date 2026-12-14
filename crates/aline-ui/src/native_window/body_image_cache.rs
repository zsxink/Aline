//! 正文图片视口缓存及其受限后台读取。
//!
//! 未注入预算时缓存恒为空，渲染层只能显示替代文字。远程目标与读取失败按
//! “不可渲染”缓存，避免每帧重复分类；缓存按固定容量淘汰最早条目。

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Image, ImageCacheError, ImageFormat, RenderImage, Task, Window};

use super::resource_evidence::{Adoption, Frame, Ticket};
use crate::body_image::{BodyImage, resolve_body_image, resolve_local_image};
use crate::media::{ImageDimensions, MediaBudget, MediaFormat};

/// 渲染缓存容量；只保存入口结果与已解码的 `data:` 图片。
const CACHE_CAPACITY: usize = 64;
const CONCURRENT_READS: usize = 2;

/// 已成功解码的图片，和它的布局尺寸。
pub(super) struct RenderableImage {
    image: Arc<RenderImage>,
    dimensions: ImageDimensions,
    cost: u64,
}

impl RenderableImage {
    pub(super) fn source(&self) -> Arc<RenderImage> {
        self.image.clone()
    }

    pub(super) const fn dimensions(&self) -> ImageDimensions {
        self.dimensions
    }
}

pub(super) fn spawn_decode(
    bytes: Vec<u8>,
    format: MediaFormat,
    animated: bool,
    trace: Option<Ticket>,
    cx: &mut App,
) -> Option<Task<Result<Arc<RenderImage>, ImageCacheError>>> {
    if format == MediaFormat::Webp && animated {
        let load = super::media_assets::animated_webp(bytes, cx)?;
        return Some(cx.background_executor().spawn(load));
    }
    let renderer = cx.svg_renderer();
    let image = Image::from_bytes(image_format(format), bytes);
    Some(cx.background_executor().spawn(async move {
        if let Some(t) = &trace {
            t.mark("decode-start");
        }
        let result = image.to_image_data(renderer).map_err(Into::into);
        if let Some(t) = &trace {
            t.mark(if result.is_ok() {
                "decode-ok"
            } else {
                "decode-failed"
            });
        }
        result
    }))
}

/// 按目标字符串缓存入口结果；`None` 表示该目标不可渲染。
pub(super) struct BodyImageCache {
    pub(super) trace: Option<Frame>,
    traces: HashMap<String, Ticket>,
    budget: Option<MediaBudget>,
    directory: PathBuf,
    pending: HashMap<String, Task<()>>,
    entries: HashMap<String, Option<Rc<RenderableImage>>>,
    order: VecDeque<String>,
    resident_bytes: u64,
}

impl BodyImageCache {
    pub(super) fn new(budget: Option<MediaBudget>) -> Self {
        Self {
            trace: None,
            traces: HashMap::new(),
            budget,
            directory: PathBuf::new(),
            pending: HashMap::new(),
            entries: HashMap::new(),
            order: VecDeque::new(),
            resident_bytes: 0,
        }
    }

    pub(super) fn witness(&self, destination: &str) -> Option<super::resource_evidence::Witness> {
        let frame = self.trace.as_ref()?;
        let ticket = self.traces.get(destination)?;
        let stage = match self.entries.get(destination) {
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

    /// 可视行只查询缓存。首次请求由当前阅读面持有，离开阅读面即停止采纳。
    pub(super) fn request(
        cache: &Rc<RefCell<Self>>,
        destination: &str,
        document_dir: &Path,
        temporary: Option<PathBuf>,
        window: &Window,
        cx: &App,
    ) -> Option<Rc<RenderableImage>> {
        let mut state = cache.borrow_mut();
        let budget = state.budget?;
        state.set_directory(document_dir);
        if let Some(frame) = &state.trace
            && let Some(ticket) = state.traces.get(destination)
        {
            let stage = match state.entries.get(destination) {
                Some(Some(_)) => "ready",
                Some(None) => "fallback",
                None => "pending",
            };
            frame.show(ticket, stage);
        }
        if let Some(entry) = state.entries.get(destination) {
            return entry.clone();
        }
        if state.pending.contains_key(destination) || state.pending.len() >= CONCURRENT_READS {
            return None;
        }
        let directory = document_dir.to_owned();
        let destination = destination.to_owned();
        let target = destination.clone();
        let ticket = state.trace.as_ref().map(|frame| frame.request("image"));
        if let Some(t) = &ticket {
            state.traces.insert(destination.clone(), t.clone());
        }
        let mut adoption = Adoption(ticket.clone());
        let work = cx.background_executor().spawn(async move {
            if let Some(t) = &ticket {
                t.mark("read-start");
            }
            let result = read_target(&target, &directory, temporary.as_deref(), budget);
            if let Some(t) = &ticket {
                t.mark(if result.is_some() {
                    "read-ok"
                } else {
                    "read-failed"
                });
            }
            result
        });
        let weak = Rc::downgrade(cache);
        let task = window.spawn(cx, {
            let destination = destination.clone();
            async move |cx| {
                let image = match work.await {
                    Some(image) => decode_target(image, adoption.0.clone(), cx).await,
                    None => None,
                };
                let Some(cache) = weak.upgrade() else {
                    return;
                };
                let _ = cx.update(|window, _| {
                    let mut state = cache.borrow_mut();
                    let Some(_settled) = state.pending.remove(&destination) else {
                        return;
                    };
                    let stage = if image.is_some() { "adopt" } else { "diagnose" };
                    state.insert(destination, image.map(Rc::new));
                    adoption.finish(stage);
                    window.refresh();
                });
            }
        });
        state.pending.insert(destination, task);
        None
    }

    fn set_directory(&mut self, directory: &Path) {
        if self.directory != directory {
            self.traces.clear();
            self.pending.clear();
            self.entries.clear();
            self.order.clear();
            self.resident_bytes = 0;
            directory.clone_into(&mut self.directory);
        }
    }

    fn insert(&mut self, key: String, value: Option<Rc<RenderableImage>>) {
        let cost = value.as_ref().map_or(0, |image| image.cost);
        // 缓存只持有位图。两个加载槽另按单图预算限制执行中的字节。
        let limit = self.budget.map_or(0, |budget| {
            budget
                .max_source_bytes()
                .saturating_add(budget.max_decoded_bytes())
        });
        while self.entries.len() >= CACHE_CAPACITY
            || self.resident_bytes.saturating_add(cost) > limit
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.traces.remove(&oldest);
            if let Some(Some(image)) = self.entries.remove(&oldest) {
                self.resident_bytes -= image.cost;
            }
        }
        self.resident_bytes = self.resident_bytes.saturating_add(cost);
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
    }
}

async fn decode_target(
    image: BodyImage,
    trace: Option<Ticket>,
    cx: &mut gpui::AsyncWindowContext,
) -> Option<RenderableImage> {
    let dimensions = image.dimensions();
    let format = image.format();
    let animated = image.frames() > 1;
    if let Some(t) = &trace {
        t.mark("decode-queue");
    }
    let work = cx
        .update(|_, app| spawn_decode(image.into_bytes(), format, animated, trace, app))
        .ok()
        .flatten()?;
    let image = work.await.ok()?;
    let cost = (0..image.frame_count()).try_fold(0u64, |total, frame| {
        let bytes = u64::try_from(image.as_bytes(frame)?.len()).ok()?;
        total.checked_add(bytes)
    })?;
    Some(RenderableImage {
        image,
        dimensions,
        cost,
    })
}

fn read_target(
    destination: &str,
    directory: &Path,
    temporary: Option<&Path>,
    budget: MediaBudget,
) -> Option<BodyImage> {
    match temporary {
        Some(path) => resolve_local_image(path, Some(budget)),
        None => resolve_body_image(destination, directory, Some(budget)),
    }
    .ok()
}

/// 把图片固有尺寸等比缩进正文可用宽度；小于列宽时保持原尺寸，不放大。
pub(super) fn fitted_size(dimensions: ImageDimensions, max_width: f32) -> (f32, f32) {
    let width = dimensions.width() as f32;
    let height = dimensions.height() as f32;
    let max_width = max_width.max(1.0);
    if width <= max_width {
        return (width, height);
    }
    (max_width, height * (max_width / width))
}

pub(super) fn image_format(format: MediaFormat) -> ImageFormat {
    match format {
        MediaFormat::Png => ImageFormat::Png,
        MediaFormat::Jpeg => ImageFormat::Jpeg,
        MediaFormat::Gif => ImageFormat::Gif,
        MediaFormat::Webp => ImageFormat::Webp,
        MediaFormat::Bmp => ImageFormat::Bmp,
        MediaFormat::Svg => ImageFormat::Svg,
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::{Path, PathBuf};

    use super::read_target;
    use crate::media::{ImageDimensions, MediaBudget};

    fn samples() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/fixtures/m4-v03/samples")
    }

    fn budget() -> MediaBudget {
        MediaBudget::new(1 << 20, 1 << 24, 1 << 28, 8)
    }

    #[test]
    fn remote_and_missing_targets_are_not_read() {
        assert!(read_target("https://example.test/a.png", &samples(), None, budget()).is_none());
        assert!(read_target("//example.test/a.png", &samples(), None, budget()).is_none());
        assert!(read_target("missing.png", &samples(), None, budget()).is_none());
    }

    #[test]
    fn images_fit_the_text_column_without_upscaling() {
        let (width, height) = super::fitted_size(ImageDimensions::new(1000, 500), 400.0);
        assert!((width - 400.0).abs() < 0.01, "{width}");
        assert!((height - 200.0).abs() < 0.01, "{height}");

        let (width, height) = super::fitted_size(ImageDimensions::new(2, 2), 400.0);
        assert!((width - 2.0).abs() < 0.01, "{width}");
        assert!((height - 2.0).abs() < 0.01, "{height}");

        let (width, height) = super::fitted_size(ImageDimensions::new(300, 600), 600.0);
        assert!((width - 300.0).abs() < 0.01, "{width}");
        assert!((height - 600.0).abs() < 0.01, "{height}");
    }

    #[test]
    fn a_checked_snapshot_and_its_rendering_use_identical_bytes() -> Result<(), Box<dyn Error>> {
        let file = samples().join("plain.png");
        let checked = read_target("plain.png", &samples(), None, budget()).ok_or("png")?;
        assert_eq!(checked.dimensions(), ImageDimensions::new(2, 2));
        assert_eq!(checked.into_bytes(), std::fs::read(file)?);

        let temporary = samples().join("plain.svg");
        let checked = read_target(
            "aline-temp:local/fixture.svg",
            Path::new(""),
            Some(&temporary),
            budget(),
        )
        .ok_or("svg")?;
        assert!(!checked.into_bytes().is_empty());
        Ok(())
    }
}
