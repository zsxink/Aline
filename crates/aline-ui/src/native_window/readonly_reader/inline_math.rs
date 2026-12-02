//! 使用文字层实际预绘制的字形槽位呈现行内公式。

use std::panic::Location;
use std::sync::Arc;

use aline_markdown::DrawnRange;
use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Point, RenderImage, StyledText, TextAlign, TextLayout, Window,
    fill, point, rgb, size,
};

use super::super::readonly_hit::{InlineMathAlignment, PreparedLayout};
use crate::media::ImageDimensions;

pub(super) struct InlineMathImage {
    pub(super) range: DrawnRange,
    pub(super) image: Arc<RenderImage>,
    pub(super) dimensions: ImageDimensions,
    pub(super) background: Option<u32>,
}

pub(super) fn with_inline_math(
    text: StyledText,
    images: Vec<InlineMathImage>,
    alignment: Option<PreparedLayout>,
) -> AnyElement {
    if images.is_empty() {
        return text.into_any_element();
    }
    InlineMathText {
        text,
        images,
        alignment,
    }
    .into_any_element()
}

struct InlineMathText {
    text: StyledText,
    images: Vec<InlineMathImage>,
    alignment: Option<PreparedLayout>,
}

impl IntoElement for InlineMathText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

struct PaintedSlot {
    source: Bounds<Pixels>,
    image: Bounds<Pixels>,
    asset: Arc<RenderImage>,
    background: Option<u32>,
}

impl Element for InlineMathText {
    type RequestLayoutState = ();
    type PrepaintState = Vec<PaintedSlot>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.text.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.text
            .prepaint(id, inspector_id, bounds, request, window, cx);
        let layout = self.text.layout();
        let align = window.text_style().text_align;
        let mut alignment = Vec::new();
        let slots = self
            .images
            .iter()
            .filter_map(|asset| {
                let (source, horizontal) = source_slot(layout, &asset.range, bounds, align)?;
                let image = fit_in_slot(source, asset.dimensions)?;
                if self.alignment.is_some() && horizontal != Pixels::ZERO {
                    alignment.push(InlineMathAlignment {
                        bounds: source,
                        range: asset.range.clone(),
                        horizontal,
                    });
                }
                Some(PaintedSlot {
                    source,
                    image,
                    asset: Arc::clone(&asset.image),
                    background: asset.background,
                })
            })
            .collect();
        if let Some(prepared) = &self.alignment {
            prepared.set_inline_math_alignment(alignment);
        }
        slots
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        slots: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = self.text.layout();
        let _ = layout.paint_background(window, cx);
        let shown: Vec<_> = slots
            .iter()
            .filter(|slot| {
                if let Some(background) = slot.background {
                    window.paint_quad(fill(slot.image, rgb(background)));
                }
                window
                    .paint_image(
                        slot.image,
                        slot.image,
                        Default::default(),
                        Arc::clone(&slot.asset),
                        0,
                        false,
                    )
                    .is_ok()
            })
            .map(|slot| slot.source)
            .collect();
        if shown.is_empty() {
            let _ = layout.paint_foreground(window, cx);
            return;
        }
        let cover = window.content_mask().bounds;
        for foreground in foreground_regions(cover, bounds, shown) {
            window.with_content_mask(Some(ContentMask { bounds: foreground }), |window| {
                let _ = layout.paint_foreground(window, cx);
            });
        }
    }
}

fn source_slot(
    layout: &TextLayout,
    range: &DrawnRange,
    bounds: Bounds<Pixels>,
    align: TextAlign,
) -> Option<(Bounds<Pixels>, Pixels)> {
    let bytes = range.byte_range();
    let mut start = layout.position_for_index(bytes.start)?;
    let mut end = layout.position_for_index(bytes.end)?;
    if start.y != end.y || start.x >= end.x {
        return None;
    }
    let align_offset = match align {
        TextAlign::Left => Pixels::ZERO,
        TextAlign::Center | TextAlign::Right => {
            let line = layout.line_layout_for_index(bytes.start)?;
            if !line.wrap_boundaries().is_empty() {
                return None;
            }
            let margin = bounds.size.width - line.width();
            if align == TextAlign::Center {
                margin / 2.
            } else {
                margin
            }
        }
    };
    start.x += align_offset;
    end.x += align_offset;
    let line_height = layout.line_height();
    (line_height > Pixels::ZERO && start.x >= bounds.left() && end.x <= bounds.right()).then_some((
        Bounds::new(start, size(end.x - start.x, line_height)),
        align_offset,
    ))
}

fn fit_in_slot(slot: Bounds<Pixels>, dimensions: ImageDimensions) -> Option<Bounds<Pixels>> {
    let width = dimensions.width() as f32;
    let height = dimensions.height() as f32;
    if width <= 0. || height <= 0. {
        return None;
    }
    let scale = 1_f32
        .min(f32::from(slot.size.width) / width)
        .min(f32::from(slot.size.height) / height);
    let image_size = size(gpui::px(width * scale), gpui::px(height * scale));
    Some(Bounds::new(
        point(
            slot.left(),
            slot.top() + (slot.size.height - image_size.height) / 2.,
        ),
        image_size,
    ))
}

fn foreground_regions(
    clip: Bounds<Pixels>,
    text: Bounds<Pixels>,
    mut slots: Vec<Bounds<Pixels>>,
) -> Vec<Bounds<Pixels>> {
    // 行盒外的字形外伸仍属原文字层；纵向只在替换槽位处裁剪。
    slots.sort_by(|a, b| {
        f32::from(a.top())
            .total_cmp(&f32::from(b.top()))
            .then_with(|| f32::from(a.left()).total_cmp(&f32::from(b.left())))
    });
    let mut regions = Vec::with_capacity(slots.len() * 3 + 1);
    let mut top = clip.top();
    let mut line_right = clip.left();
    let mut line: Option<Bounds<Pixels>> = None;
    for slot in slots {
        if line.is_none_or(|line| line.top() != slot.top()) {
            if let Some(line) = line {
                push_region(
                    &mut regions,
                    point(line_right, line.top()),
                    point(clip.right(), line.bottom()),
                    clip,
                );
                top = line.bottom();
            }
            push_region(
                &mut regions,
                point(clip.left(), top),
                point(clip.right(), slot.top()),
                clip,
            );
            line_right = clip.left();
            line = Some(slot);
        }
        push_region(
            &mut regions,
            point(line_right, slot.top()),
            point(slot.left(), slot.bottom()),
            clip,
        );
        line_right = line_right.max(slot.right());
    }
    if let Some(line) = line {
        push_region(
            &mut regions,
            point(line_right, line.top()),
            point(clip.right(), line.bottom()),
            clip,
        );
        top = line.bottom();
    }
    push_region(
        &mut regions,
        point(clip.left(), top),
        point(clip.right(), clip.bottom()),
        clip,
    );
    // 避免重复进入完全不接触文本的纵向裁剪带。
    regions.retain(|region| region.bottom() >= text.top() && region.top() <= text.bottom());
    regions
}

fn push_region(
    regions: &mut Vec<Bounds<Pixels>>,
    start: Point<Pixels>,
    end: Point<Pixels>,
    clip: Bounds<Pixels>,
) {
    if end.x > start.x && end.y > start.y {
        let region = Bounds::new(start, size(end.x - start.x, end.y - start.y)).intersect(&clip);
        if region.size.width > Pixels::ZERO && region.size.height > Pixels::ZERO {
            regions.push(region);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    #[test]
    fn foreground_masks_leave_text_around_two_formulas_on_one_line() {
        let clip = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(48.)));
        let first = Bounds::new(point(px(10.), px(0.)), size(px(10.), px(24.)));
        let second = Bounds::new(point(px(40.), px(0.)), size(px(30.), px(24.)));
        let regions = foreground_regions(clip, clip, vec![second, first]);
        assert_eq!(
            regions,
            [
                Bounds::new(point(px(0.), px(0.)), size(px(10.), px(24.))),
                Bounds::new(point(px(20.), px(0.)), size(px(20.), px(24.))),
                Bounds::new(point(px(70.), px(0.)), size(px(30.), px(24.))),
                Bounds::new(point(px(0.), px(24.)), size(px(100.), px(24.))),
            ]
        );
    }
}
