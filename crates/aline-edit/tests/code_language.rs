//! 代码块语言命令的独立源码金样与拒绝分支。

use std::error::Error;

use aline_buffer::{
    HistoryBudget, LineIndexBudget, OperationSource, PatchBudget, SelectionSpec, SrcSelection,
    StringBuffer, TextBudget, TextSnapshot,
};
use aline_edit::{
    EditBudget, EditContext, EditMode, EditRefusal, PlanOutcome, plan_code_language,
    validate_change,
};
use aline_markdown::{ParseBudget, ParseConfig, PresentationKind, PresentationNode, parse};

const TEXT: TextBudget = TextBudget::new(8192);
const EDIT: EditBudget = EditBudget::new(PatchBudget::new(1, 8192, 8192), TEXT, ParseBudget::m0());
type TestResult = Result<(), Box<dyn Error>>;

fn first_code(nodes: &[PresentationNode]) -> Option<&PresentationNode> {
    for node in nodes {
        if matches!(node.kind(), PresentationKind::CodeBlock { .. }) {
            return Some(node);
        }
        if let Some(code) = first_code(node.children()) {
            return Some(code);
        }
    }
    None
}

fn change(
    source: &str,
    selection: (usize, usize),
    previous_full_info: Option<&str>,
    language: &str,
    mode: EditMode,
) -> Result<(String, SelectionSpec), Box<dyn Error>> {
    let snapshot = TextSnapshot::new(source.into(), TEXT)?;
    let parsed = parse(&snapshot, ParseConfig::m0(), ParseBudget::m0())?;
    let code = first_code(parsed.presentation()).ok_or("fixture has no code block")?;
    let selection = SrcSelection::new(
        snapshot.src_offset(selection.0)?,
        snapshot.src_offset(selection.1)?,
    )?;
    let context = EditContext::new(mode);
    let plan = plan_code_language(
        &parsed,
        &selection,
        &context,
        code.source_range(),
        previous_full_info,
        language,
        EDIT,
    )
    .map_err(|error| format!("{source:?} → {language:?}: {error}"))?;
    let PlanOutcome::Changed(change) = plan else {
        return Err("expected one language change".into());
    };
    let checked = validate_change(&change, &snapshot, &parsed, &selection, &context)?;
    let [(range, replacement)] = checked.batch().patches() else {
        return Err("expected one patch".into());
    };
    let mut output = source.to_owned();
    output.replace_range(range.clone(), replacement);
    Ok((output, checked.target_selection()))
}

#[test]
fn language_change_keeps_fence_padding_metadata_code_and_neighbours() -> TestResult {
    for (mode, source, language, expected) in [
        (
            EditMode::Visual,
            "前\r\n\r\n  ~~~~  unknown-tag\ttrack=1 \r\n  x  \r\n  ~~~~\r\n\r\n后",
            "Rust",
            "前\r\n\r\n  ~~~~  Rust\ttrack=1 \r\n  x  \r\n  ~~~~\r\n\r\n后",
        ),
        (
            EditMode::Source,
            "- ``` python\n    x\n  ```\n- 后",
            "C++",
            "- ``` C++\n    x\n  ```\n- 后",
        ),
        (EditMode::Visual, "> ```\n> x", "Rust", "> ```Rust\n> x"),
        (
            EditMode::Visual,
            "```unknown-tag\n  x\n```",
            "",
            "```\n  x\n```",
        ),
        (
            EditMode::Visual,
            "```rust linenos\n  x\n```",
            "",
            "```text linenos\n  x\n```",
        ),
    ] {
        let (output, _) = change(source, (0, 0), None, language, mode)?;
        assert_eq!(output, expected, "{source:?}");
    }
    Ok(())
}

#[test]
fn language_change_converts_indented_code_without_reencoding_content() -> TestResult {
    for (source, expected) in [
        (
            "前\r\n\r\n    甲  \r\n\t x\r\n\r\n  \tb\r\n\r\n后",
            "前\r\n\r\n```Rust\r\n甲  \r\n x\r\n\r\nb\r\n```\r\n\r\n后",
        ),
        ("    a\n    ```\n    b", "````Rust\na\n```\nb\n````"),
        (">     x\n>     y\n\n后", "> ```Rust\n> x\n> y\n> ```\n\n后"),
        (
            "- 项\n\n      x\n      y\n\n- 后",
            "- 项\n\n  ```Rust\n  x\n  y\n  ```\n\n- 后",
        ),
        (
            "-     x\n      y\n\n- 后",
            "- ```Rust\n  x\n  y\n  ```\n\n- 后",
        ),
    ] {
        let (output, _) = change(source, (0, 0), None, "Rust", EditMode::Visual)?;
        assert_eq!(output, expected, "{source:?}");
    }
    Ok(())
}

#[test]
fn language_change_remaps_reversed_selection_to_the_same_source_content() -> TestResult {
    let source = "前\n\n    甲乙\n    丙\n\n后";
    let anchor = source.find('丙').ok_or("left endpoint")? + '丙'.len_utf8();
    let head = source.find('乙').ok_or("right endpoint")?;
    let (result, target) = change(source, (anchor, head), None, "Rust", EditMode::Visual)?;
    assert!(target.anchor() > target.head());
    assert_eq!(result.get(target.head()..target.anchor()), Some("乙\n丙"));
    Ok(())
}

#[test]
fn language_change_preserves_lone_cr_bytes_in_code_and_neighbours() -> TestResult {
    for (source, expected) in [
        ("    x\r    y\r", "```Rust\nx\r    y\r\r\n```"),
        ("前\r\r    x\r    y\r", "前\r\r```Rust\nx\r    y\r\r\n```"),
        ("    x\r    y", "```Rust\nx\r    y\n```"),
        ("```Python\rtrack=1\nx\n```", "```Rust\rtrack=1\nx\n```"),
    ] {
        let (output, _) = change(source, (0, 0), None, "Rust", EditMode::Visual)?;
        assert_eq!(output, expected, "{source:?}");
    }
    Ok(())
}

#[test]
fn language_change_rejects_stale_targets_and_line_injection() -> TestResult {
    let source = "```rust\nx\n```";
    let snapshot = TextSnapshot::new(source.into(), TEXT)?;
    let other = TextSnapshot::new(source.into(), TEXT)?;
    let parsed = parse(&snapshot, ParseConfig::m0(), ParseBudget::m0())?;
    let selection = SrcSelection::new(snapshot.src_offset(0)?, snapshot.src_offset(0)?)?;
    let context = EditContext::new(EditMode::Visual);
    assert!(matches!(
        plan_code_language(
            &parsed,
            &selection,
            &context,
            &other.src_range(0..source.len())?,
            None,
            "Rust",
            EDIT
        ),
        Err(EditRefusal::WrongSnapshot)
    ));
    assert!(matches!(
        plan_code_language(
            &parsed,
            &selection,
            &context,
            &snapshot.src_range(0..source.len())?,
            None,
            "rust\n```",
            EDIT
        ),
        Err(EditRefusal::InvalidPlan)
    ));
    assert!(matches!(
        plan_code_language(
            &parsed,
            &selection,
            &context.with_composition_active(true),
            &snapshot.src_range(0..source.len())?,
            None,
            "Python",
            EDIT
        ),
        Err(EditRefusal::CompositionActive)
    ));
    Ok(())
}

#[test]
fn language_change_replaces_a_verified_multiword_spelling() -> TestResult {
    let source = "  ~~~~  Regular Expression \t\r\n  x\r\n  ~~~~";
    let (output, _) = change(
        source,
        (0, 0),
        Some("Regular Expression"),
        "Rust",
        EditMode::Visual,
    )?;
    assert_eq!(output, "  ~~~~  Rust \t\r\n  x\r\n  ~~~~");

    let snapshot = TextSnapshot::new(source.into(), TEXT)?;
    let parsed = parse(&snapshot, ParseConfig::m0(), ParseBudget::m0())?;
    let code = first_code(parsed.presentation()).ok_or("fixture has no code block")?;
    let selection = SrcSelection::new(snapshot.src_offset(0)?, snapshot.src_offset(0)?)?;
    assert!(matches!(
        plan_code_language(
            &parsed,
            &selection,
            &EditContext::new(EditMode::Visual),
            code.source_range(),
            Some("Regular"),
            "Rust",
            EDIT
        ),
        Err(EditRefusal::InvalidPlan)
    ));
    Ok(())
}

#[test]
fn language_change_converts_and_undoes_as_one_command() -> TestResult {
    let original = "    甲\n    乙\n";
    let mut buffer = StringBuffer::new(
        original.into(),
        SelectionSpec::new(7, 4),
        TEXT,
        LineIndexBudget::new(16),
        HistoryBudget::new(16, 8192),
    )?;
    let snapshot = buffer.snapshot();
    let parsed = parse(snapshot, ParseConfig::m0(), ParseBudget::m0())?;
    let code = first_code(parsed.presentation()).ok_or("fixture has no code block")?;
    let context = EditContext::new(EditMode::Visual);
    assert!(matches!(
        plan_code_language(
            &parsed,
            buffer.selection(),
            &context,
            code.source_range(),
            None,
            "",
            EDIT
        )?,
        PlanOutcome::Unchanged(_)
    ));
    let PlanOutcome::Changed(plan) = plan_code_language(
        &parsed,
        buffer.selection(),
        &context,
        code.source_range(),
        None,
        "Rust",
        EDIT,
    )?
    else {
        return Err("expected one language change".into());
    };
    let checked = validate_change(&plan, snapshot, &parsed, buffer.selection(), &context)?;
    buffer.apply(
        checked.batch(),
        checked.target_selection(),
        OperationSource::Command,
        0,
        TEXT,
    )?;
    assert_eq!(buffer.text(TEXT)?.as_ref(), "```Rust\n甲\n乙\n```\n");
    assert_eq!(buffer.undo_depth(), 1);
    buffer.undo(TEXT)?;
    assert_eq!(buffer.text(TEXT)?.as_ref(), original);
    assert_eq!(buffer.selection().anchor().byte_offset(), 7);
    assert_eq!(buffer.selection().head().byte_offset(), 4);
    Ok(())
}
