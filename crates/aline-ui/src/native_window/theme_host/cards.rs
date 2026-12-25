//! 主题宿主独占设置页的卡片缓存。后台逐包读取已登记的当前模式，
//! 只向卡片发布缩略图，不读写大图状态、应用选择或磁盘配置。

use std::{collections::BTreeMap, path::Path, sync::Arc};

use aline_app_core::theme::{ThemeManifest, ThemeMode, ThemeOrigin};
use aline_source::Cancellation;
use gpui::{App, Context, RenderImage, SvgRenderer, Task};
use tiny_skia::{FilterQuality, IntSize, Pixmap, PixmapPaint, Transform};

use super::{MAX_SCAN_ENTRIES, NativeDocumentWindow, PreviewRequest, ThemeHost};
use crate::theme_import::{decode_theme_preview, read_theme_directory};

// 与 194 × 98 的卡片按钮接近。512 张 BGRA 像素共不超过 40.5 MiB。
const WIDTH: u32 = 192;
const HEIGHT: u32 = 108;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Batch {
    generation: u64,
    mode: ThemeMode,
}

type Images = BTreeMap<String, Option<Arc<RenderImage>>>;

#[derive(Default)]
pub(super) struct CardPreviews {
    batch: Option<Batch>,
    // None 是本轮已失败的卡片，重绘时不自动重试。
    images: Images,
    pending: Option<(PreviewRequest, Cancellation)>,
    task: Option<Task<()>>,
}

impl Drop for CardPreviews {
    fn drop(&mut self) {
        if let Some((_, cancel)) = &self.pending {
            cancel.cancel();
        }
    }
}

impl CardPreviews {
    fn reset(&mut self, batch: Option<Batch>) -> Images {
        if self.batch == batch {
            return Images::new();
        }
        self.batch = batch;
        // 取消后仍占用唯一在途槽，直至后台实际返回，防止快速切换叠加解码。
        if let Some((_, cancel)) = &self.pending {
            cancel.cancel();
        }
        std::mem::take(&mut self.images)
    }

    fn synchronize(&mut self, batch: Option<Batch>, cx: &mut App) {
        let retired = self.reset(batch);
        if !retired.is_empty() {
            cx.defer(move |cx| {
                for image in retired.into_values().flatten() {
                    cx.drop_image(image, None);
                }
            });
        }
    }

    fn begin<'a>(
        &mut self,
        ids: impl Iterator<Item = &'a str>,
    ) -> Option<(PreviewRequest, Cancellation)> {
        let batch = self.batch?;
        if self.pending.is_some() || self.images.len() >= MAX_SCAN_ENTRIES {
            return None;
        }
        let id = ids
            .take(MAX_SCAN_ENTRIES)
            .find(|id| !self.images.contains_key(*id))?;
        let request = PreviewRequest {
            id: id.to_owned(),
            mode: batch.mode,
            generation: batch.generation,
        };
        let cancel = Cancellation::new();
        self.pending = Some((request.clone(), cancel.clone()));
        Some((request, cancel))
    }

    fn finish(&mut self, request: PreviewRequest, image: Option<Arc<RenderImage>>) {
        let Some((pending, cancel)) = &self.pending else {
            return;
        };
        if *pending != request {
            return;
        }
        if !cancel.is_cancelled()
            && self.batch
                == Some(Batch {
                    generation: request.generation,
                    mode: request.mode,
                })
        {
            self.images.insert(request.id, image);
        }
        self.pending = None;
        self.task = None;
    }
}

impl ThemeHost {
    pub(in crate::native_window) fn installed_card(
        &self,
        id: &str,
        mode: ThemeMode,
    ) -> Option<&Arc<RenderImage>> {
        if self.cards.batch
            != Some(Batch {
                generation: self.generation(),
                mode,
            })
        {
            return None;
        }
        self.cards.images.get(id)?.as_ref()
    }

    pub(in crate::native_window) fn clear_theme_cards(&mut self, cx: &mut App) {
        self.cards.synchronize(None, cx);
    }
}

impl NativeDocumentWindow {
    fn card_batch(&self) -> Option<Batch> {
        self.preferences.is_open().then(|| Batch {
            generation: self.themes.generation(),
            mode: self.resolved_theme_mode(),
        })
    }

    pub(in crate::native_window) fn prepare_theme_cards(&mut self, cx: &mut Context<Self>) {
        let batch = self.card_batch();
        let host = &mut self.themes;
        host.cards.synchronize(batch, cx);
        let Some(root) = host.root.as_ref() else {
            return;
        };
        let ids = host
            .registry
            .available()
            .map(|package| package.manifest().id());
        let Some((request, cancel)) = host.cards.begin(ids) else {
            return;
        };
        let manifest = host
            .registry
            .select(&request.id)
            .and_then(|selection| host.registry.active(&selection))
            .map(|package| package.manifest().clone());
        let root = root.clone();
        let renderer = cx.svg_renderer();
        let mode = request.mode;
        let worker = cx
            .background_executor()
            .spawn(async move { load_card(&root, &manifest?, mode, &renderer, &cancel) });
        host.cards.task = Some(cx.spawn(async move |weak, cx| {
            let image = worker.await;
            let _ = weak.update(cx, |this, cx| {
                let batch = this.card_batch();
                this.themes.cards.synchronize(batch, cx);
                this.themes.cards.finish(request, image);
                if batch.is_some() {
                    cx.notify();
                }
            });
        }));
    }
}

fn load_card(
    root: &Path,
    manifest: &ThemeManifest,
    mode: ThemeMode,
    renderer: &SvgRenderer,
    cancel: &Cancellation,
) -> Option<Arc<RenderImage>> {
    let (package, files) = read_theme_directory(
        root,
        manifest.id(),
        ThemeOrigin::Installed,
        renderer,
        || cancel.is_cancelled(),
    )
    .ok()?;
    // 同目录被替换但用户尚未刷新时，拒绝把另一份清单的图放在旧名称下。
    if cancel.is_cancelled() || package.manifest() != manifest {
        return None;
    }
    let path = manifest.preview(mode);
    let bytes = files.get(path)?;
    let scaled = thumbnail(bytes)?;
    if cancel.is_cancelled() {
        return None;
    }
    decode_theme_preview(&scaled, path, renderer).ok()
}

// 只接收已通过 read_theme_directory 的限额、静态 PNG 和完整解码检查的字节。
fn thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
    let source = Pixmap::decode_png(bytes).ok()?;
    if source.width() <= WIDTH && source.height() <= HEIGHT {
        return Some(bytes.to_vec());
    }
    let size = IntSize::from_wh(source.width(), source.height())?;
    let fitted = size.scale_to(IntSize::from_wh(WIDTH, HEIGHT)?);
    let mut target = Pixmap::new(fitted.width(), fitted.height())?;
    let from = size.to_size();
    let to = fitted.to_size();
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    target.draw_pixmap(
        0,
        0,
        source.as_ref(),
        &paint,
        Transform::from_scale(to.width() / from.width(), to.height() / from.height()),
        None,
    );
    target.encode_png().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_window::theme_assets;
    use aline_app_core::ThemeFamily;

    const LIGHT: Batch = Batch {
        generation: 0,
        mode: ThemeMode::Light,
    };

    #[test]
    fn installed_cards_are_independent_and_failed_reads_stop_until_reset()
    -> Result<(), &'static str> {
        let mut host = ThemeHost::new(None);
        let ids = || ["a", "b", "c"].into_iter();
        host.cards.reset(Some(LIGHT));
        let (first, _) = host.cards.begin(ids()).ok_or("未请求第一张")?;
        assert_eq!(first.id, "a");
        assert!(host.cards.begin(ids()).is_none());
        let renderer = SvgRenderer::new(Arc::new(()));
        let mut cards = vec![];
        for family in [ThemeFamily::GitHub, ThemeFamily::Notion] {
            let source = theme_assets::preview(family, LIGHT.mode).ok_or("缺少内置预览")?;
            let bytes = thumbnail(source).ok_or("缩略失败")?;
            let image =
                decode_theme_preview(&bytes, "light.png", &renderer).map_err(|_| "解码失败")?;
            assert!(image.size(0).width.0 <= 192 && image.size(0).height.0 <= 108);
            cards.push(image);
        }
        let mut wrong = first.clone();
        wrong.id = "b".into();
        host.cards.finish(wrong, Some(cards[1].clone()));
        assert!(host.cards.images.is_empty());
        host.cards.finish(first, Some(cards[0].clone()));
        let (second, _) = host.cards.begin(ids()).ok_or("未请求第二张")?;
        assert_eq!(second.id, "b");
        host.cards.finish(second, Some(cards[1].clone()));
        let (failed, _) = host.cards.begin(ids()).ok_or("未请求第三张")?;
        host.cards.finish(failed, None);
        assert!(host.cards.begin(ids()).is_none());
        host.invalidate_preview();
        assert_eq!(host.installed_card("a", LIGHT.mode), Some(&cards[0]));
        assert_eq!(host.installed_card("b", LIGHT.mode), Some(&cards[1]));
        assert!(host.installed_card("c", LIGHT.mode).is_none());
        assert!(host.installed_card("a", ThemeMode::Dark).is_none());
        assert!(host.installed_preview("a", LIGHT.mode).is_none());
        Ok(())
    }

    #[test]
    fn cancelled_card_occupies_slot_until_settlement_even_after_reopening()
    -> Result<(), &'static str> {
        let mut cards = CardPreviews::default();
        let ids = || ["a"].into_iter();
        for next in [
            Some(Batch {
                mode: ThemeMode::Dark,
                ..LIGHT
            }),
            Some(Batch {
                generation: 1,
                ..LIGHT
            }),
            None,
        ] {
            cards.reset(Some(LIGHT));
            let (stale, cancel) = cards.begin(ids()).ok_or("未发起请求")?;
            cards.reset(next);
            assert!(cancel.is_cancelled());
            cards.reset(Some(LIGHT));
            assert!(cards.begin(ids()).is_none());
            cards.finish(stale, None);
            assert!(cards.images.is_empty());
        }
        let (_, cancel) = cards.begin(ids()).ok_or("结算后未释放槽位")?;
        drop(cards);
        assert!(cancel.is_cancelled());
        Ok(())
    }

    #[test]
    fn card_cache_stops_at_scan_limit_and_clears_on_mode_change() {
        let mut cards = CardPreviews::default();
        cards.reset(Some(LIGHT));
        for n in 0..MAX_SCAN_ENTRIES {
            cards.images.insert(n.to_string(), None);
        }
        assert!(cards.begin(["extra"].into_iter()).is_none());
        assert_eq!(
            cards
                .reset(Some(Batch {
                    mode: ThemeMode::Sepia,
                    ..LIGHT
                }))
                .len(),
            MAX_SCAN_ENTRIES
        );
        assert!(cards.images.is_empty());
        assert!(cards.begin(["extra"].into_iter()).is_some());
    }
}
