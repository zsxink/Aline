//! 只消费同帧的排版和裁剪。落点经局部绘制投影选择，源码和选区仍由文档管理。

use super::{HitError, HitTarget, LayoutToken, PreparedLayout};
use aline_buffer::SrcOffset;
use aline_markdown::Projection;
use gpui::{Bounds, Pixels, Point, Size, TextAlign, Window, point, px};

#[derive(Clone, Copy)]
pub(in crate::native_window) struct CaretHit {
    pub(in crate::native_window) candidate: Result<usize, usize>,
    pub(in crate::native_window) glyph: Result<usize, usize>,
    pub(in crate::native_window) downstream: bool,
}

pub(super) struct CaretLine {
    pub(super) origin: Point<Pixels>,
    pub(super) height: Pixels,
    pub(super) clip: Bounds<Pixels>,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) wrapped: bool,
}

impl CaretLine {
    pub(super) fn pick(
        &self,
        projection: &Projection,
        click: Point<Pixels>,
        glyph: Result<usize, usize>,
        x: impl Fn(usize) -> Option<Pixels>,
    ) -> Option<CaretHit> {
        if !(click.y >= self.origin.y
            && click.y < self.origin.y + self.height
            && click.x >= self.clip.left()
            && click.x < self.clip.right()
            && click.y >= self.clip.top()
            && click.y < self.clip.bottom())
        {
            return None;
        }
        let (byte, edge) = match glyph {
            Err(byte)
                if (byte == self.end && click.x >= x(byte)?)
                    || (byte == self.start && click.x < self.origin.x) =>
            {
                let offset = projection.drawn_offset(byte).ok()?;
                if byte < projection.drawn_text().len()
                    && projection.hit_grapheme(&offset).ok()?.byte_range().start != byte
                {
                    return None;
                }
                (byte, true)
            }
            Err(_) => return None,
            Ok(byte) => {
                let offset = projection.drawn_offset(byte).ok()?;
                let span = projection.hit_grapheme(&offset).ok()?.byte_range();
                if span.start < self.start || span.end > self.end {
                    return None;
                }
                let left = (click.x - x(span.start)?).abs();
                let right = (click.x - x(span.end)?).abs();
                (if left <= right { span.start } else { span.end }, false)
            }
        };
        Some(CaretHit {
            candidate: if edge { Err(byte) } else { Ok(byte) },
            glyph,
            downstream: self.wrapped && byte == self.start,
        })
    }
}

/// 行首偏好没有像素坐标，重排或源锚点变化后失效。
pub(in crate::native_window) struct WrapPreference {
    source: SrcOffset,
    token: Option<LayoutToken>,
}

impl WrapPreference {
    pub(in crate::native_window) fn new(
        hit: CaretHit,
        source: SrcOffset,
        token: Option<LayoutToken>,
    ) -> Option<Self> {
        Some(Self {
            source,
            token: Some(token.filter(|_| hit.downstream)?),
        })
    }
    // 离块回执只带新快照的锚点，新阅读面的首次排版才能确定布局代次。
    pub(in crate::native_window) fn after_retarget(source: SrcOffset) -> Self {
        Self {
            source,
            token: None,
        }
    }

    pub(in crate::native_window) fn apply(
        &mut self,
        layout: &PreparedLayout,
        projection: &Projection,
        token: Option<LayoutToken>,
        head: usize,
    ) -> bool {
        if token.is_none()
            || self.token.is_some_and(|old| Some(old) != token)
            || self.source.byte_offset() != head
        {
            return false;
        }
        let Ok(drawn) = projection.drawn_at(&self.source, aline_buffer::Affinity::After) else {
            return false;
        };
        self.token = token;
        let byte = drawn.value().byte_offset();
        let (row, local) = layout.row_at(byte).unwrap_or((layout, byte));
        row.downstream.set(Some(local));
        true
    }
}

#[derive(Clone, Copy)]
pub(super) struct LayoutFrame {
    clip: Bounds<Pixels>,
    viewport: Size<Pixels>,
    scale: u32,
    align: TextAlign,
}

impl PreparedLayout {
    pub(in crate::native_window) fn record_frame(&self, bounds: Bounds<Pixels>, window: &Window) {
        self.frame.set(Some(LayoutFrame {
            clip: bounds.intersect(&window.content_mask().bounds),
            viewport: window.viewport_size(),
            scale: window.scale_factor().to_bits(),
            align: window.text_style().text_align,
        }));
    }

    pub(super) fn line_at(&self, y: Pixels) -> Option<CaretLine> {
        let frame = self.frame.get()?;
        let bounds = self.layout.bounds();
        let height = self.layout.line_height();
        if height <= Pixels::ZERO || y < bounds.top() || y >= bounds.bottom() {
            return None;
        }
        let top = bounds.top() + height * ((y - bounds.top()) / height).floor();
        // 在行中点查询两端，避开锁定 GPUI 在逻辑行交界处的闭区间判定。
        let middle = top + height / 2.;
        let start = self
            .layout
            .index_for_position(point(bounds.left() - px(1.), middle))
            .err()?;
        let end = self
            .layout
            .index_for_position(point(Pixels::MAX, middle))
            .err()?;
        let last = self.layout.position_for_index(end)?;
        if (last.y - top).abs() >= height / 2. {
            return None;
        }
        let wrapped = self.layout.position_for_index(start)?.y < top - height / 2.;
        let margin = bounds.right() - last.x;
        let shift = match frame.align {
            TextAlign::Left => Pixels::ZERO,
            TextAlign::Center => margin / 2.,
            TextAlign::Right => margin,
        };
        Some(CaretLine {
            origin: point(bounds.left() + shift, top),
            height,
            clip: frame.clip,
            start,
            end,
            wrapped,
        })
    }

    pub(super) fn caret_position(&self, byte: usize) -> Option<Point<Pixels>> {
        let mut location = self.layout.position_for_index(byte)?;
        if self.downstream.get() == Some(byte)
            && let Some(next) = self.line_at(location.y + self.layout.line_height() * 1.5)
            && next.wrapped
            && next.start == byte
        {
            return Some(next.origin);
        }
        if self.inline_math_alignment.is_none()
            && self.frame.get().is_some_and(|f| f.align != TextAlign::Left)
            && let Some(line) = self.line_at(location.y + self.layout.line_height() / 2.)
        {
            location.x += line.origin.x - self.layout.bounds().left();
        }
        Some(location)
    }

    pub(in crate::native_window) fn hit(
        &self,
        projection: &Projection,
        click: Point<Pixels>,
        window: &Window,
    ) -> Option<CaretHit> {
        if let Some(rows) = &self.rows {
            return rows.iter().find_map(|(span, row)| {
                if span.projection_id() != projection.id() || row.ensure_prepainted().is_err() {
                    return None;
                }
                let frame = row.frame.get()?;
                if window.viewport_size() != frame.viewport
                    || window.scale_factor().to_bits() != frame.scale
                    || row.layout.len() != span.byte_range().len()
                {
                    return None;
                }
                let mut line = row.line_at(click.y)?;
                let shift = line.origin.x - row.layout.bounds().left();
                let glyph = row
                    .layout
                    .index_for_position(point(click.x - shift, line.origin.y + line.height / 2.));
                let byte = span.parent_byte(glyph.unwrap_or_else(|byte| byte))?;
                let glyph = if glyph.is_ok() { Ok(byte) } else { Err(byte) };
                line.start = span.parent_byte(line.start)?;
                line.end = span.parent_byte(line.end)?;
                line.pick(projection, click, glyph, |byte| {
                    if byte == line.start {
                        return Some(line.origin.x);
                    }
                    Some(row.layout.position_for_index(span.local_byte(byte)?)?.x + shift)
                })
            });
        }
        self.ensure_prepainted().ok()?;
        let frame = self.frame.get()?;
        if window.viewport_size() != frame.viewport
            || window.scale_factor().to_bits() != frame.scale
            || projection.drawn_text().len() != self.layout.len()
        {
            return None;
        }
        let line = self.line_at(click.y)?;
        let shift = line.origin.x - self.layout.bounds().left();
        let glyph = self
            .layout
            .index_for_position(point(click.x - shift, line.origin.y + line.height / 2.));
        line.pick(projection, click, glyph, |byte| {
            if byte == line.start {
                return Some(line.origin.x);
            }
            Some(self.layout.position_for_index(byte)?.x + shift)
        })
    }
}

impl HitTarget {
    pub(in crate::native_window) fn click(
        &self,
        layout: &PreparedLayout,
        click: Point<Pixels>,
        window: &Window,
    ) -> Result<CaretHit, HitError> {
        layout
            .hit(&self.projection, click, window)
            .ok_or(HitError::InvalidPosition)
    }
}

impl PreparedLayout {
    /// 仅枚举裁剪范围内的行，折行接缝分别取本行首、尾，不沿用插入点的单侧偏好。
    pub(in crate::native_window) fn paint_range(
        &self,
        range: std::ops::Range<usize>,
        color: u32,
        window: &mut Window,
    ) {
        if let Some(rows) = &self.rows {
            for (span, row) in rows.iter() {
                let bytes = span.byte_range();
                if let (Some(start), Some(end)) = (
                    span.local_byte(range.start.max(bytes.start)),
                    span.local_byte(range.end.min(bytes.end)),
                ) {
                    row.paint_range(start..end, color, window);
                }
            }
            return;
        }
        let Some(frame) = self.frame.get() else {
            return;
        };
        if range.is_empty() || self.ensure_prepainted().is_err() {
            return;
        }
        let bounds = self.layout.bounds();
        let mut y = frame.clip.top().max(bounds.top());
        while y < frame.clip.bottom().min(bounds.bottom()) {
            let Some(line) = self.line_at(y) else { break };
            let bottom = line.origin.y + line.height;
            if bottom <= y {
                break;
            }
            y = bottom + line.height * 0.01;
            if range.end <= line.start {
                break;
            }
            if range.start >= line.end && line.start != line.end {
                continue;
            }
            if range.start > line.end {
                continue;
            }
            let x = |byte| {
                if byte == line.start {
                    return Some(line.origin.x);
                }
                Some(self.layout.position_for_index(byte)?.x + (line.origin.x - bounds.left()))
            };
            let Some(start) = x(range.start.max(line.start)) else {
                continue;
            };
            let Some(end) = x(range.end.min(line.end)) else {
                continue;
            };
            let underline = Bounds::new(
                point(start.min(end), bottom - px(2.)),
                gpui::size((end - start).abs().max(px(2.)), px(2.)),
            )
            .intersect(&frame.clip);
            if underline.size.width > Pixels::ZERO && underline.size.height > Pixels::ZERO {
                window.paint_quad(gpui::fill(underline, gpui::rgb(color)));
            }
        }
    }

    pub(in crate::native_window) fn paint_caret(
        &self,
        byte: usize,
        color: u32,
        inactive: bool,
        window: &mut Window,
    ) {
        if self.rows.is_some() {
            if let Some((row, local)) = self.row_at(byte) {
                row.paint_caret(local, color, inactive, window);
            }
            return;
        }
        let Some(frame) = self.frame.get() else {
            return;
        };
        let Ok(Some(caret)) = self.position_for_index(byte) else {
            return;
        };
        let width = px(if inactive { 3. } else { 1.5 });
        let height = self.layout.line_height();
        if caret.x < frame.clip.left()
            || caret.x > frame.clip.right()
            || caret.y >= frame.clip.bottom()
            || caret.y + height <= frame.clip.top()
        {
            return;
        }
        let origin = point(caret.x.min(frame.clip.right() - width), caret.y);
        let bounds = Bounds::new(origin, gpui::size(width, height)).intersect(&frame.clip);
        window.paint_quad(if inactive {
            gpui::outline(bounds, gpui::rgb(color), gpui::BorderStyle::default())
        } else {
            gpui::fill(bounds, gpui::rgb(color))
        });
    }
}
