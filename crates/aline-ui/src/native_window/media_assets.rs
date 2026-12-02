//! 只为锁定 GPUI 的 WebP 动图解码器提供已检查的内存资源。

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gpui::{
    App, Asset, AssetSource, Global, ImageAssetLoader, ImageCacheError, RenderImage, Resource,
    SharedString,
};

#[derive(Clone, Default)]
pub(crate) struct MediaAssets(Arc<Mutex<InFlight>>);

#[derive(Default)]
struct InFlight {
    next: u64,
    bytes: BTreeMap<String, Vec<u8>>,
}

impl Global for MediaAssets {}

impl AssetSource for MediaAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(self
            .0
            .lock()
            .ok()
            .and_then(|mut files| files.bytes.remove(path))
            .map(Cow::Owned))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

/// GPUI 的剪贴板图片解码器只取 WebP 首帧。其资源解码器支持完整动画，
/// 通过一次性、仅内存的资源名交接，避免解码器再次打开已预检的路径。
pub(super) fn animated_webp(
    bytes: Vec<u8>,
    cx: &mut App,
) -> Option<impl Future<Output = Result<Arc<RenderImage>, ImageCacheError>> + Send + 'static> {
    let assets = cx.try_global::<MediaAssets>()?.clone();
    let name = {
        let mut files = assets.0.lock().ok()?;
        files.next = files.next.checked_add(1)?;
        let name = format!("aline-media/{}", files.next);
        files.bytes.insert(name.clone(), bytes);
        name
    };
    let load = ImageAssetLoader::load(Resource::Embedded(name.clone().into()), cx);
    let registration = Registration { assets, name };
    Some(async move {
        let _registration = registration;
        load.await
    })
}

struct Registration {
    assets: MediaAssets,
    name: String,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut files) = self.assets.0.lock() {
            files.bytes.remove(&self.name);
        }
    }
}
