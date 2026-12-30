//! 复用阅读行的主题、行内样式与间距。文字及选区只从当前输入投影读取。
//! 行计划不保存草稿和历史，不注册平台处理器。

use super::super::readonly_content::ContentIndex;
use super::*;
use aline_markdown::EditingProjection;

pub(in crate::native_window) struct EditingText {
    pub(in crate::native_window) element: AnyElement,
    pub(in crate::native_window) layout: PreparedLayout,
    pub(in crate::native_window) spacing: (f32, f32),
}

fn row_content<'a>(
    index: &'a ContentIndex,
    editing: &EditingProjection,
    span: &aline_markdown::DrawnRange,
) -> Option<(usize, &'a ContentRow)> {
    let anchor = editing.row_anchor(span).ok()?.byte_offset();
    let rows = index.rows();
    let next = rows.partition_point(|row| row.source.start <= anchor);
    let number = next.checked_sub(1)?;
    let row = rows.get(number)?;
    (anchor <= row.source.end).then_some((number, row))
}

fn row_text(
    content: &ContentRow,
    text: &str,
    theme: &NativeTheme,
) -> (TextAppearance, Vec<TextRun>) {
    let mut appearance = theme.text(content.heading.map_or(TextRole::Body, TextRole::Heading));
    let base = text_base(content, &appearance, theme);
    appearance.color = base.color;
    let leaves = match &content.block {
        Block::Text { leaves } => leaves.as_slice(),
        _ => &[],
    };
    let runs = build_runs(
        text,
        content.drawn.as_ref().map_or(0, |span| span.start),
        leaves,
        &base,
    );
    (appearance, runs)
}

pub(in crate::native_window) struct InputStyle<'a> {
    pub(in crate::native_window) reader: &'a ReaderSurface,
    pub(in crate::native_window) row: usize,
    pub(in crate::native_window) copy: &'a ContentCopy,
    pub(in crate::native_window) assets: &'a AssetPreview,
    pub(in crate::native_window) on_context: Rc<ContextCallback>,
    pub(in crate::native_window) window: &'a Window,
}

impl InputStyle<'_> {
    pub(in crate::native_window) fn theme(&self) -> &NativeTheme {
        &self.reader.theme
    }

    pub(in crate::native_window) fn editing_text(
        &self,
        document: &ReadonlyDocument,
        editing: &EditingProjection,
        selected: &Range<usize>,
        bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        cx: &App,
    ) -> Option<EditingText> {
        let theme = self.theme();
        let copy = self.copy;
        let index = ContentIndex::new(editing.semantics(), MAX_ROWS).ok()?;
        let blank = super::super::readonly_content::gap_row(0..0);
        let mut stack = div().w_full();
        let mut layouts = Vec::new();
        let mut spacing = (0., 0.);
        for (number, span) in editing.rows().iter().enumerate() {
            let (original, content) =
                row_content(&index, editing, span).unwrap_or((number, &blank));
            let text = editing.projection().drawn_text().get(span.byte_range())?;
            let (appearance, runs) = row_text(content, text, theme);
            let styled = styled_text(SharedString::from(text.to_owned()), runs);
            let layout = PreparedLayout::new(styled.layout().clone());
            let leaves = match &content.block {
                Block::Text { leaves } => leaves.as_slice(),
                _ => &[],
            };
            let row = self.row.checked_add(original)?;
            let images = self.reader.row_images(document, leaves, self.window, cx);
            let formulas = self.formulas(document, editing, row, content, span, selected);
            let line = div()
                .w_full()
                .flex()
                .items_start()
                .when_some(content.marker, |line, marker| {
                    line.child(marker_chip(
                        marker,
                        theme.content(&["list", "markerColor"], tokens::SECONDARY),
                    ))
                })
                .child(wrapping_text(
                    ("editable-text-scroll", number),
                    inline_math::with_inline_math(styled, formulas, None),
                    appearance.wrap,
                    layout.clone(),
                    if number == 0 {
                        bounds.clone()
                    } else {
                        Rc::default()
                    },
                ));
            let body = decorated_body(content, theme, copy)
                .w_full()
                .font(appearance.font)
                .text_size(px(appearance.size))
                .line_height(px(appearance.height))
                .min_h(px(appearance.height))
                .text_align(appearance.alignment)
                .text_color(rgb(appearance.color))
                .children(
                    images
                        .iter()
                        .enumerate()
                        .map(|(index, (destination, image))| {
                            body_image_element(
                                image,
                                self.reader.metrics.get().text_width,
                                body_image_element_id(row, index),
                                destination.clone(),
                                self.on_context.clone(),
                                None,
                            )
                        }),
                )
                .child(line);
            let (before, after) = themed_spacing(content, theme);
            let first = number == 0;
            let last = number + 1 == editing.rows().len();
            if first {
                spacing.0 = before;
            }
            if last {
                spacing.1 = after;
            }
            stack = stack.child(
                div()
                    .w_full()
                    .when(!first, |row| row.pt(px(before)))
                    .when(!last, |row| row.pb(px(after)))
                    .child(body),
            );
            layouts.push((span.clone(), layout));
        }
        Some(EditingText {
            element: stack.into_any_element(),
            layout: PreparedLayout::stack(layouts)?,
            spacing,
        })
    }

    // 只复用同一行中原文仍一致的公式。移入公式才露出该对象的可编辑原文。
    fn formulas(
        &self,
        document: &ReadonlyDocument,
        editing: &EditingProjection,
        row: usize,
        content: &ContentRow,
        span: &aline_markdown::DrawnRange,
        selected: &Range<usize>,
    ) -> Vec<inline_math::InlineMathImage> {
        let Some(original) = self.reader.index.content_row(row) else {
            return Vec::new();
        };
        let (Block::Text { leaves: old }, Block::Text { leaves }) =
            (&original.block, &content.block)
        else {
            return Vec::new();
        };
        let prior = document.parsed().projection();
        let local = editing.semantics().projection();
        let math = |leaf: &&Leaf| leaf.kind == LeafKind::InlineMath;
        old.iter()
            .filter(math)
            .zip(leaves.iter().filter(math))
            .filter_map(|(before, after)| {
                let source = prior.drawn_text().get(before.drawn.clone())?;
                if source != local.drawn_text().get(after.drawn.clone())? {
                    return None;
                }
                let drawn = local.drawn_range(content.drawn.clone()?).ok()?;
                let start = drawn.local_byte(after.drawn.start)?;
                let end = drawn.local_byte(after.drawn.end)?;
                let current = span.parent_byte(start)?..span.parent_byte(end)?;
                if editing.projection().drawn_text().get(current.clone())? != source
                    || (selected.start < current.end && selected.end > current.start)
                {
                    return None;
                }
                let asset = self
                    .assets
                    .inline_image(inline_math_key(prior, row, before)?)?;
                Some(inline_math::InlineMathImage {
                    range: local.drawn_range(start..end).ok()?,
                    image: Arc::clone(&asset.image),
                    dimensions: asset.size,
                    background: asset.background,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aline_buffer::{TextBudget, TextSnapshot};
    use aline_markdown::ParseConfig;

    #[test]
    fn input_rows_share_reading_typography_and_container_geometry()
    -> Result<(), Box<dyn std::error::Error>> {
        let theme = NativeTheme::default();
        for (raw, expected) in [
            ("> ", vec![("", None, 1, 0, false, false)]),
            ("- ", vec![("", None, 0, 1, false, false)]),
            (
                "> 甲\n> ",
                vec![
                    ("甲", None, 1, 0, false, false),
                    ("", None, 1, 0, false, false),
                ],
            ),
            (
                "> [!NOTE]\n> **正文**",
                vec![("正文", None, 1, 0, true, false)],
            ),
            (
                "- 甲\n\n- **乙**",
                vec![
                    ("甲", None, 0, 1, false, false),
                    ("乙", None, 0, 1, true, false),
                ],
            ),
            (
                "# 一号标题\n正文",
                vec![
                    ("一号标题", Some(1), 0, 0, false, false),
                    ("正文", None, 0, 0, false, false),
                ],
            ),
            (
                "> - **甲乙**\n> - [丙](url)",
                vec![
                    ("甲乙", None, 1, 1, true, false),
                    ("丙", None, 1, 1, false, true),
                ],
            ),
            (
                "- [x] 甲\n- [ ] 乙",
                vec![
                    ("☑ 甲", None, 0, 1, false, false),
                    ("☐ 乙", None, 0, 1, false, false),
                ],
            ),
            (
                "- 甲\n  - **乙**",
                vec![
                    ("甲", None, 0, 1, false, false),
                    ("乙", None, 0, 2, true, false),
                ],
            ),
        ] {
            let snapshot = TextSnapshot::new(raw.to_owned(), TextBudget::new(1024))?;
            let edit = EditingProjection::new(
                &snapshot,
                &snapshot.src_range(0..raw.len())?,
                &aline_markdown::parse(
                    &snapshot,
                    ParseConfig::m0(),
                    aline_markdown::ParseBudget::m0(),
                )?,
                None,
                MappingBudget::new(1024, 1025),
            )?;
            let plan = ContentIndex::new(edit.semantics(), 32)?;
            assert_eq!(edit.rows().len(), expected.len(), "{raw}");
            assert_eq!(plan.rows().len(), expected.len(), "{raw}");
            for ((row, span), (text, heading, quote, list, bold, link)) in
                plan.rows().iter().zip(edit.rows()).zip(expected)
            {
                let (_, actual) = row_content(&plan, &edit, span)
                    .ok_or_else(|| format!("缺少编辑行 {raw:?} {text}"))?;
                assert_eq!(actual.source, row.source, "{raw}");
                assert_eq!(
                    edit.projection().drawn_text().get(span.byte_range()),
                    Some(text)
                );
                assert_eq!(
                    (row.heading, row.quote_depth, row.list_depth),
                    (heading, quote, list),
                    "{raw}"
                );
                if list > 0 {
                    assert_eq!(row.marker, Some(ListMarker::Bullet));
                }
                let (appearance, runs) = row_text(row, text, &theme);
                let expected = theme.text(heading.map_or(TextRole::Body, TextRole::Heading));
                assert_eq!(
                    (appearance.height, appearance.size, appearance.wrap),
                    (expected.height, expected.size, expected.wrap)
                );
                assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), text.len());
                if bold {
                    assert!(runs.iter().all(|run| run.font.weight == FontWeight::BOLD));
                }
                assert_eq!(runs.iter().any(|run| run.underline.is_some()), link);
            }
        }
        Ok(())
    }
}
