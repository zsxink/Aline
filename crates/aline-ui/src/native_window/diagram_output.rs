//! 当前 Mermaid 图像的复制和文件输出。消费已采纳的净化 SVG 与同代位图。

use std::sync::Arc;

use gpui::RenderImage;
use tiny_skia::{ColorU8, Pixmap};

use std::path::Path;

use aline_plugin::CapabilityId;
use aline_source::Cancellation;
use gpui::{ClipboardEntry, ClipboardItem, Context, Image, ImageFormat, Task, Window};

use super::NativeDocumentWindow;
use super::asset_preview::{PreviewContext, PreviewKey};
use super::document_export::{
    html_publish::HtmlPublishError,
    output_target::{OutputTarget, confirm_replace},
};
use crate::{DocumentId, EditorMode, PluginTaskKey};

const MAX_PIXELS: u64 = 8_000_000;
const MAX_PNG_BYTES: usize = 32_000_000;

#[derive(Clone)]
pub(super) struct DiagramAsset {
    pub(super) svg: Arc<[u8]>,
    pub(super) raster: Arc<RenderImage>,
}

impl DiagramAsset {
    pub(super) fn png(&self) -> Option<Vec<u8>> {
        encode_raster_png(&self.raster).map(|(png, _, _)| png)
    }
}

/// 用已经解码的图像生成受限 PNG；多帧输出取首帧。
pub(super) fn encode_raster_png(raster: &RenderImage) -> Option<(Vec<u8>, u32, u32)> {
    let size = raster.size(0);
    let width = u32::try_from(size.width.0).ok()?;
    let height = u32::try_from(size.height.0).ok()?;
    let bytes = png_from_bgra(width, height, raster.as_bytes(0)?)?;
    Some((bytes, width, height))
}

fn png_from_bgra(width: u32, height: u32, bgra: &[u8]) -> Option<Vec<u8>> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > MAX_PIXELS || u64::try_from(bgra.len()).ok()? != pixels * 4 {
        return None;
    }
    let mut image = Pixmap::new(width, height)?;
    let (pixels, _) = bgra.as_chunks::<4>();
    for (pixel, &[blue, green, red, alpha]) in image.pixels_mut().iter_mut().zip(pixels) {
        *pixel = ColorU8::from_rgba(red, green, blue, alpha).premultiply();
    }
    let bytes = image.encode_png().ok()?;
    (bytes.len() <= MAX_PNG_BYTES).then_some(bytes)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DiagramCommand {
    Copy,
    SaveSvg,
    SavePng,
}

impl DiagramCommand {
    pub(super) const fn label_key(self) -> &'static str {
        match self {
            Self::Copy => "diagram.copy_image",
            Self::SaveSvg => "diagram.save_svg",
            Self::SavePng => "diagram.save_png",
        }
    }

    fn extension(self) -> Option<&'static str> {
        match self {
            Self::Copy => None,
            Self::SaveSvg => Some("svg"),
            Self::SavePng => Some("png"),
        }
    }

    fn payload(self, asset: &DiagramAsset) -> Option<Arc<[u8]>> {
        match self {
            Self::SaveSvg => Some(asset.svg.clone()),
            Self::Copy | Self::SavePng => asset.png().map(Arc::from),
        }
    }
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = m4_diagram, no_json)]
pub(super) struct DiagramOutputAction(pub(super) DiagramCommand);

pub(super) const DIAGRAM_COMMANDS: [DiagramCommand; 3] = [
    DiagramCommand::Copy,
    DiagramCommand::SaveSvg,
    DiagramCommand::SavePng,
];

struct OutputSnapshot {
    document: DocumentId,
    context: PreviewContext,
    ticket: PluginTaskKey,
    asset: DiagramAsset,
}

pub(super) struct DiagramOutput {
    snapshot: OutputSnapshot,
    cancellation: Cancellation,
    _task: Task<()>,
}

impl Drop for DiagramOutput {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

impl NativeDocumentWindow {
    fn begin_diagram_output(&mut self, explicit: Option<PreviewKey>) -> Option<OutputSnapshot> {
        let document = self
            .state
            .session()
            .and_then(|session| session.document())?;
        let key = explicit.or_else(|| {
            self.reader
                .as_ref()?
                .diagram_at(document, document.core().current_selection().head())
        })?;
        let context = self.current_asset_context()?;
        if self.asset_preview.context.as_ref() != Some(&context) {
            return None;
        }
        let asset = self.asset_preview.diagram(key)?;
        let ticket = self.plugins.begin_diagram_task(document.core()).ok()?;
        Some(OutputSnapshot {
            document: document.core().document_id().clone(),
            context,
            ticket,
            asset,
        })
    }

    fn diagram_output_is_current(&self, output: &OutputSnapshot) -> bool {
        output.context.matches_diagram_theme(
            &self
                .diagram_settings
                .effective(self.content_plugins.app_mode),
        ) && self
            .state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| {
                let core = document.core();
                core.mode() == EditorMode::Visual
                    && core.composition().is_none()
                    && self.plugins.validate_task(&output.ticket, core).is_ok()
            })
    }

    pub(super) fn invalidate_diagram_output(&self) {
        if let Some(output) = &self.diagram_output {
            output.cancellation.cancel();
        }
    }

    pub(super) fn check_diagram_output(&self) {
        if let Some(output) = &self.diagram_output
            && !self.diagram_output_is_current(&output.snapshot)
        {
            output.cancellation.cancel();
        }
    }

    fn finish_diagram_output(&mut self, status: &'static str, cx: &mut Context<Self>) {
        let Some(output) = self.diagram_output.take() else {
            return;
        };
        if self
            .state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| document.core().document_id() == &output.snapshot.document)
        {
            self.state.feedback = Some(status);
        }
        cx.notify();
    }

    pub(super) fn diagram_output_action(
        &mut self,
        action: &DiagramOutputAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_diagram_command(action.0, None, window, cx);
    }

    pub(super) fn run_diagram_command(
        &mut self,
        command: DiagramCommand,
        key: Option<PreviewKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.diagram_output.is_some()
            || self.dialog_task.is_some()
            || self
                .plugins
                .check_capability(CapabilityId::MERMAID)
                .is_err()
        {
            return;
        }
        let Some(output) = self.begin_diagram_output(key) else {
            self.state.feedback = Some("diagram.no_asset");
            cx.notify();
            return;
        };
        let executor = cx.background_executor().clone();
        let cancellation = Cancellation::new();
        let task_cancellation = cancellation.clone();
        let asset = output.asset.clone();
        let task = if let Some(extension) = command.extension() {
            let source = self
                .state
                .session()
                .and_then(|session| session.document())
                .map(|document| document.path().to_path_buf())
                .unwrap_or_default();
            let directory = source.parent().unwrap_or(Path::new("."));
            let suggested = format!("diagram.{extension}");
            let chooser = cx.prompt_for_new_path(directory, Some(&suggested));
            let focus = window.focused(cx).unwrap_or_else(|| self.focus.clone());
            cx.spawn_in(window, async move |weak, cx| {
                let status = async {
                    let target = chooser
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .flatten()
                        .ok_or(HtmlPublishError::Cancelled)?;
                    let inspect_cancellation = task_cancellation.clone();
                    let target = executor
                        .spawn(async move {
                            OutputTarget::observe(target, &source, extension, &inspect_cancellation)
                        })
                        .await?;
                    let confirm = weak
                        .update_in(cx, |this, window, cx| {
                            this.check_diagram_output();
                            (!task_cancellation.is_cancelled()).then(|| {
                                confirm_replace(window, cx, &this.copy.translator, &target)
                            })
                        })
                        .ok()
                        .flatten()
                        .ok_or(HtmlPublishError::Cancelled)?;
                    if !confirm.await {
                        return Err(HtmlPublishError::Cancelled);
                    }
                    let payload = executor
                        .spawn(async move { command.payload(&asset) })
                        .await
                        .ok_or(HtmlPublishError::Io)?;
                    let _ = weak.update_in(cx, |this, _, _| this.check_diagram_output());
                    executor
                        .spawn(async move { target.publish(&payload, &task_cancellation) })
                        .await
                }
                .await;
                let status = match status {
                    Ok(()) => "diagram.save_done",
                    Err(HtmlPublishError::Io) => "diagram.save_failed",
                    Err(error) => error.message_key(),
                };
                let _ = weak.update_in(cx, |this, window, cx| {
                    if this.diagram_output.as_ref().is_some_and(|output| {
                        this.state
                            .session()
                            .and_then(|session| session.document())
                            .is_some_and(|document| {
                                document.core().document_id() == &output.snapshot.document
                            })
                    }) {
                        focus.focus(window, cx);
                    }
                    this.finish_diagram_output(status, cx);
                });
            })
        } else {
            cx.spawn_in(window, async move |weak, cx| {
                let png = executor.spawn(async move { asset.png() }).await;
                let _ = weak.update_in(cx, |this, _, cx| {
                    this.check_diagram_output();
                    let status = if task_cancellation.is_cancelled() {
                        "diagram.no_asset"
                    } else if let Some(png) = png {
                        let image = Image::from_bytes(ImageFormat::Png, png);
                        cx.write_to_clipboard(ClipboardItem::new_image(&image));
                        let copied = cx.read_from_clipboard().is_some_and(|item| {
                            matches!(item.entries(), [ClipboardEntry::Image(value)] if value.format() == ImageFormat::Png && value.bytes() == image.bytes())
                        });
                        if copied { "diagram.copy_done" } else { "diagram.copy_failed" }
                    } else {
                        "diagram.copy_failed"
                    };
                    this.finish_diagram_output(status, cx);
                });
            })
        };
        self.diagram_output = Some(DiagramOutput {
            snapshot: output,
            cancellation,
            _task: task,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagram_png_uses_visual_channels_and_rejects_invalid_bounds() -> Result<(), &'static str> {
        let png = png_from_bgra(2, 1, &[0, 0, 255, 255, 255, 0, 0, 128]).ok_or("编码 PNG")?;
        let data = Pixmap::decode_png(&png).map_err(|_| "解码 PNG")?;
        assert_eq!(data.width(), 2);
        assert_eq!(data.height(), 1);
        assert_eq!(data.data(), &[255, 0, 0, 255, 0, 0, 128, 128]);
        assert!(png_from_bgra(0, 1, &[]).is_none());
        assert!(png_from_bgra(2, 1, &[0; 4]).is_none());
        assert!(png_from_bgra(8_000_001, 1, &[]).is_none());
        Ok(())
    }
}
