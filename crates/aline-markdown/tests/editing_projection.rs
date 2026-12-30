//! 可编辑投影金样，源码与绘制偏移各自手写，避免由被测映射反推预期。

use aline_buffer::{
    Affinity::{After, Before},
    TextBudget, TextSnapshot,
};
use aline_markdown::{EditingProjection, MappingBudget, ParseConfig};
use std::error::Error;

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;
const LIMIT: MappingBudget = MappingBudget::new(16384, 16385);

fn snapshot(text: &str) -> Result<TextSnapshot> {
    Ok(TextSnapshot::new(text.to_owned(), TextBudget::new(16384))?)
}

fn context(text: &TextSnapshot) -> Result<aline_markdown::Parsed> {
    Ok(aline_markdown::parse(
        text,
        ParseConfig::m0(),
        aline_markdown::ParseBudget::m0(),
    )?)
}

fn edit(text: &str) -> Result<EditingProjection> {
    let source = snapshot(text)?;
    Ok(EditingProjection::new(
        &source,
        &source.src_range(0..text.len())?,
        &context(&source)?,
        None,
        LIMIT,
    )?)
}

#[test]
fn shared_boundary_retains_clicked_side_and_motion_skips_delimiters() -> Result {
    let input = edit("甲**乙丙**丁")?;
    let view = input.projection();
    assert_eq!(view.drawn_text(), "甲乙丙丁");
    for (drawn, side, source) in [
        (3, After, 3),
        (3, Before, 5),
        (9, After, 11),
        (9, Before, 13),
    ] {
        let caret = input.caret(&view.drawn_offset(drawn)?, side)?;
        assert_eq!(caret.byte_offset(), source);
    }
    let left = input.caret(&view.drawn_offset(9)?, After)?;
    assert_eq!(
        input
            .adjacent(&left, true)?
            .ok_or("缺少右端")?
            .byte_offset(),
        16
    );
    assert_eq!(
        input
            .adjacent(&left, false)?
            .ok_or("缺少左端")?
            .byte_offset(),
        8
    );
    let reversed = input.selection(&view.drawn_offset(9)?, &view.drawn_offset(3)?)?;
    assert!(reversed.is_reversed());
    assert_eq!(reversed.range().byte_range(), 5..11);
    Ok(())
}

#[test]
fn repeated_label_entity_and_escape_have_whole_source_coverage() -> Result {
    for (source, visible, drawn, expected) in [
        ("[甲乙](a \"注\")乙", "甲乙乙", 3..6, 4..7),
        ("[甲乙](a \"注\")乙", "甲乙乙", 6..9, 17..20),
        ("甲&amp;乙", "甲&乙", 3..4, 3..8),
        (r"甲\*乙", "甲*乙", 3..4, 3..5),
        ("**👩‍💻**", "👩‍💻", 0..11, 2..13),
    ] {
        let input = edit(source)?;
        let view = input.projection();
        assert_eq!(view.drawn_text(), visible);
        let range = input.selection(
            &view.drawn_offset(drawn.start)?,
            &view.drawn_offset(drawn.end)?,
        )?;
        assert_eq!(range.range().byte_range(), expected, "{source}");
    }
    let input = edit("甲&amp;乙")?;
    assert_eq!(
        input
            .caret(&input.projection().drawn_offset(3)?, Before)?
            .byte_offset(),
        3
    );
    Ok(())
}

#[test]
fn reject_synthetic_deletion_old_identity_partial_cluster_and_budget() -> Result {
    let input = edit("- [ ] 甲")?;
    let view = input.projection();
    assert!(view.drawn_text().starts_with("☐ "));
    assert!(
        input
            .selection(&view.drawn_offset(0)?, &view.drawn_offset(3)?)
            .is_err()
    );
    let other = edit("- [ ] 甲")?;
    assert!(other.caret(&view.drawn_offset(0)?, Before).is_err());
    let source = snapshot("甲")?;
    let range = source.src_range(0..3)?;
    assert!(
        EditingProjection::new(&snapshot("甲")?, &range, &context(&source)?, None, LIMIT).is_err()
    );
    assert!(
        EditingProjection::new(
            &source,
            &range,
            &context(&source)?,
            None,
            MappingBudget::new(2, 2)
        )
        .is_err()
    );
    let emoji = edit("👩‍💻")?;
    assert!(
        emoji
            .caret(&emoji.projection().drawn_offset(4)?, Before)
            .is_err()
    );
    let heavy = edit(&format!("a{}", "\u{301}".repeat(3000)))?;
    let start = heavy.caret(&heavy.projection().drawn_offset(0)?, Before)?;
    assert!(heavy.adjacent(&start, true).is_err());
    let partial = snapshot("e\u{301}")?;
    assert!(
        EditingProjection::new(
            &partial,
            &partial.src_range(0..1)?,
            &context(&partial)?,
            None,
            LIMIT
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn marked_syntax_is_literal_and_local_offsets_keep_document_identity() -> Result {
    let source = snapshot("前\n\n**甲*乙**")?;
    let input = EditingProjection::new(
        &source,
        &source.src_range(5..16)?,
        &context(&source)?,
        Some(&source.src_range(10..11)?),
        LIMIT,
    )?;
    assert_eq!(input.projection().drawn_text(), "甲*乙");
    assert_eq!(
        input
            .caret(&input.projection().drawn_offset(4)?, After)?
            .byte_offset(),
        11
    );
    Ok(())
}

#[test]
fn entity_at_end_round_trips_without_reusing_reading_units() -> Result {
    let input = edit("**&amp;**")?;
    let view = input.projection();
    let right = input.caret(&view.drawn_offset(1)?, After)?;
    assert_eq!(right.byte_offset(), 7);
    assert_eq!(input.drawn(&right)?.byte_offset(), 1);
    assert_eq!(
        input
            .adjacent(&right, false)?
            .ok_or("缺少实体起点")?
            .byte_offset(),
        2
    );
    assert!(
        view.drawn_from_utf16(&input.semantics().projection().utf16_offset(1)?)
            .is_err()
    );
    Ok(())
}

#[test]
fn input_projection_retains_line_boundaries_and_safe_text_around_objects() -> Result {
    for (raw, visible) in [
        ("> - **甲乙**\n> - [丙](u)", "甲乙\n丙"),
        ("- [x] 甲\n- [ ] 乙", "☑ 甲\n☐ 乙"),
        ("# 一号标题\n", "一号标题\n"),
        ("**甲**  ", "甲  "),
        ("甲\\*乙", "甲*乙"),
        ("&amp;&amp;", "&&"),
        ("**甲乙** ![图](a.png) $x$", "甲乙 图 $x$"),
        ("**甲** 正文**乙", "甲 正文**乙"),
    ] {
        let edit = edit(raw)?;
        let view = edit.projection();
        assert_eq!(view.drawn_text(), visible, "{raw} {:?}", view.segments());
        for byte in visible
            .char_indices()
            .map(|(byte, _)| byte)
            .chain([visible.len()])
        {
            let offset = view.drawn_offset(byte)?;
            for side in [Before, After] {
                let source = edit.caret(&offset, side)?;
                if !view.segments().iter().any(|part| {
                    part.precision() == aline_markdown::MappingPrecision::Synthetic
                        && part.source_range().byte_range().start == source.byte_offset()
                }) {
                    assert_eq!(edit.drawn(&source)?, offset, "{raw} at {byte} {side:?}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn escaped_character_anchor_differs_from_whole_source_removal() -> Result {
    let input = edit(r"甲\*乙")?;
    let view = input.projection();
    let star = view.drawn_offset(3)?;
    assert_eq!(input.caret(&star, Before)?.byte_offset(), 4);
    assert_eq!(input.caret(&star, After)?.byte_offset(), 3);
    assert_eq!(
        input
            .selection(&view.drawn_offset(4)?, &star)?
            .range()
            .byte_range(),
        3..5
    );
    Ok(())
}

#[test]
fn motion_crosses_a_single_decoded_source_without_stopping_inside_it() -> Result {
    let input = edit("a&fjlig;b")?;
    let view = input.projection();
    assert_eq!(view.drawn_text(), "afjb");
    let start = input.caret(&view.drawn_offset(1)?, Before)?;
    let end = input.caret(&view.drawn_offset(3)?, After)?;
    assert_eq!(input.adjacent(&start, true)?, Some(end.clone()));
    assert_eq!(input.adjacent(&end, false)?, Some(start));
    assert!(
        input
            .selection(&view.drawn_offset(1)?, &view.drawn_offset(2)?)
            .is_err()
    );
    Ok(())
}

#[test]
fn object_dialog_preserves_unchanged_fields_and_title() -> Result {
    use aline_markdown::{InlineMarkupKind, InlineTarget};
    for (raw, kind, expected) in [
        (
            "[**甲**](  url  \"注\")",
            InlineMarkupKind::Link,
            "[**甲**](  new  \"注\")",
        ),
        (
            "![甲](<url> '注')",
            InlineMarkupKind::Image,
            "![甲](new '注')",
        ),
    ] {
        let snapshot = TextSnapshot::new(raw.to_owned(), TextBudget::new(1024))?;
        let parsed = aline_markdown::parse(
            &snapshot,
            ParseConfig::m0(),
            aline_markdown::ParseBudget::m0(),
        )?;
        let at = raw.find('甲').ok_or("标签")?;
        let target = InlineTarget::at(&parsed, &snapshot.src_range(at..at)?, kind).ok_or("对象")?;
        assert_eq!(target.fields(), ("甲", "url"));
        assert_eq!(target.updated("甲", "new"), Ok(expected.to_owned()));
        assert_eq!(target.updated("甲", "url"), Ok(raw.to_owned()));
        assert!(InlineTarget::at(&parsed, &snapshot.src_range(0..0)?, kind).is_none());
    }
    Ok(())
}

#[test]
fn modifier_click_resolves_only_the_current_link_glyph() -> Result {
    let raw = "前文\n\n甲[乙](https://example.org)乙";
    let doc = snapshot(raw)?;
    let current = EditingProjection::new(
        &doc,
        &doc.src_range(8..raw.len())?,
        &context(&doc)?,
        None,
        LIMIT,
    )?;
    let view = current.projection();
    assert_eq!(view.drawn_text(), "甲乙乙");
    assert_eq!(current.link_at(&view.drawn_offset(0)?)?, None);
    assert_eq!(
        current.link_at(&view.drawn_offset(3)?)?,
        Some("https://example.org")
    );
    assert_eq!(current.link_at(&view.drawn_offset(6)?)?, None);
    assert!(
        current
            .link_at(&edit("甲乙乙")?.projection().drawn_offset(3)?)
            .is_err()
    );
    Ok(())
}
