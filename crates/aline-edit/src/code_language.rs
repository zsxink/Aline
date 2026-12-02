//! 代码块语言命令的纯计划及候选复读。定位由快照的展示节点提供，正文取自源码。
//! 返回单个结构补丁，文档所有者负责提交与撤销。

use std::ops::Range;

use aline_buffer::{SelectionSpec, SrcRange, SrcSelection};
use aline_markdown::{Parsed, PresentationKind, PresentationNode};

use crate::block_commands::{SourceLine, lines};
use crate::budget::EditBudget;
use crate::command::{EditContext, GroupReason, SourceEdit};
use crate::errors::{map_batch_error, map_buffer_error};
use crate::plan::{NoChangeReason, PlanOutcome, StructuralChange, plan_structural};
use crate::refusal::{EditRefusal, RereadFailure};
use crate::reread::{Candidate, RereadContract};

/// 在指定的代码块上规划语言更改，空字符串表示纯文本。
///
/// 围栏块默认替换首个语言记号，保留围栏、其余 info 和正文。调用方确认
/// 完整 info 是一个语言名称时，传入该展示节点的 `previous_full_info`，
/// 使计划仅替换名称及其内部空白。缩进块从源码移除缩进语法并添加围栏，
/// 复读核对正文和块范围。选区保持原有方向。
///
/// # Errors
/// 过期目标、错误旧名称、非法语言、输入法组合、保护区或无法保真正文时拒绝。
pub fn plan_code_language(
    parsed: &Parsed,
    selection: &SrcSelection,
    context: &EditContext,
    code_range: &SrcRange,
    previous_full_info: Option<&str>,
    language: &str,
    budget: EditBudget,
) -> Result<PlanOutcome, EditRefusal> {
    crate::plan::precheck(context)?;
    let snapshot = parsed.snapshot();
    snapshot
        .validate_selection(selection)
        .map_err(map_buffer_error)?;
    let range = snapshot
        .validate_range(code_range)
        .map_err(map_buffer_error)?;
    if language.trim() != language
        || language.starts_with('~')
        || language
            .chars()
            .any(|character| character.is_control() || matches!(character, '`' | '\\' | '&'))
    {
        return Err(EditRefusal::InvalidPlan);
    }
    let node =
        find_code(parsed.presentation(), &range).ok_or(EditRefusal::UnsupportedVisualStructure)?;
    let PresentationKind::CodeBlock { fenced, info } = node.kind() else {
        return Err(EditRefusal::InvalidPlan);
    };
    if previous_full_info
        .is_some_and(|previous| !*fenced || previous.is_empty() || previous != info)
    {
        return Err(EditRefusal::InvalidPlan);
    }
    let change = if *fenced {
        fenced_change(
            parsed,
            selection,
            range,
            previous_full_info.is_some(),
            language,
            budget,
        )?
    } else if language.is_empty() {
        return Ok(PlanOutcome::Unchanged(NoChangeReason::ReplacementIdentical));
    } else {
        indented_change(parsed, selection, node, language, budget)?
    };
    plan_structural(parsed, selection, context, change, budget)
}

fn find_code<'a>(
    nodes: &'a [PresentationNode],
    target: &Range<usize>,
) -> Option<&'a PresentationNode> {
    for node in nodes {
        let range = node.source_range().byte_range();
        if range.start <= target.start && target.end <= range.end {
            if range == *target && matches!(node.kind(), PresentationKind::CodeBlock { .. }) {
                return Some(node);
            }
            if let Some(code) = find_code(node.children(), target) {
                return Some(code);
            }
        }
    }
    None
}

fn fenced_change(
    parsed: &Parsed,
    selection: &SrcSelection,
    range: Range<usize>,
    replace_whole_info: bool,
    language: &str,
    budget: EditBudget,
) -> Result<StructuralChange, EditRefusal> {
    let source = read(parsed, range.clone(), budget)?;
    let opening = source.split('\n').next().ok_or(EditRefusal::InvalidPlan)?;
    // 锁定解析器以 LF 扫描围栏首行，行中的孤立 CR 仍属于 info。
    let opening = opening.strip_suffix('\r').unwrap_or(opening);
    let fence = opening
        .as_bytes()
        .first()
        .copied()
        .ok_or(EditRefusal::InvalidPlan)?;
    if !matches!(fence, b'`' | b'~') {
        return Err(EditRefusal::UnsupportedVisualStructure);
    }
    let width = opening.bytes().take_while(|byte| *byte == fence).count();
    let remainder = opening.get(width..).ok_or(EditRefusal::InvalidPlan)?;
    let info = remainder.trim_start();
    let previous = if replace_whole_info {
        info.trim_end()
    } else {
        info.split_whitespace().next().unwrap_or_default()
    };
    let suffix = info.get(previous.len()..).ok_or(EditRefusal::InvalidPlan)?;
    let replacement = if language.is_empty() && !suffix.trim().is_empty() {
        // 保留附加参数；显式的纯文本记号避免参数占据语言位置。
        "text"
    } else {
        language
    };
    budget
        .patch()
        .check_input_totals(1, replacement.len())
        .map_err(map_batch_error)?;
    let start = add(range.start, opening.len() - info.len())?;
    let edit = start..add(start, previous.len())?;
    let after_end = shifted(range.end, edit.len(), replacement.len())?;
    let target = map_selection(selection, |offset| {
        if offset < edit.start {
            Ok(offset)
        } else if offset >= edit.end {
            shifted(offset, edit.len(), replacement.len())
        } else {
            // 记号内的端点不再有对应原文，移到新记号之后。
            add(edit.start, replacement.len())
        }
    })?;
    Ok(StructuralChange {
        edits: vec![SourceEdit::new(edit, previous, replacement)],
        target,
        reason: GroupReason::BlockCommand,
        contract: RereadContract::CodeLanguage(CodeLanguageExpectation {
            before: range.clone(),
            after: range.start..after_end,
            added_separator: false,
        }),
    })
}

struct IndentedLine<'a> {
    source: SourceLine<'a>,
    prefix: &'a str,
    body: &'a str,
}

fn indented_change(
    parsed: &Parsed,
    selection: &SrcSelection,
    node: &PresentationNode,
    language: &str,
    budget: EditBudget,
) -> Result<StructuralChange, EditRefusal> {
    let original = node.source_range().byte_range();
    let preceding = read(parsed, 0..original.start, budget)?;
    let line_start = preceding.rfind(['\r', '\n']).map_or(0, |offset| offset + 1);
    let range = line_start..original.end;
    let source = read(parsed, range.clone(), budget)?;
    let lines = indented_lines(&source, parsed.projection().drawn_text(), node)?;
    let first = lines.first().ok_or(EditRefusal::InvalidPlan)?;
    let last = lines.last().ok_or(EditRefusal::InvalidPlan)?;
    let eol = lines
        .iter()
        .map(|line| line.source.eol)
        .find(|ending| !ending.is_empty())
        .unwrap_or("\n");
    let separator = if !last.source.eol.is_empty() {
        ""
    } else if last.body.ends_with('\r') {
        // 额外的 CRLF 与正文末尾的孤立 CR 分开，避免把原 CR 并入新行尾。
        "\r\n"
    } else {
        eol
    };
    let added_separator = !separator.is_empty();
    let fence_width = lines
        .iter()
        .map(|line| {
            line.body
                .trim_start_matches([' ', '\t'])
                .bytes()
                .take_while(|byte| *byte == b'`')
                .count()
        })
        .max()
        .map_or(3, |width| width.saturating_add(1).max(3));
    let fence_line = add(first.prefix.len(), fence_width)?;
    let delimiters = add(add(fence_line, fence_line)?, language.len())?;
    let endings = add(eol.len(), last.source.eol.len())?;
    let capacity = add(add(delimiters, endings)?, separator.len())?;
    let capacity = lines.iter().try_fold(capacity, |length, line| {
        add(
            length,
            add(
                add(line.prefix.len(), line.body.len())?,
                line.source.eol.len(),
            )?,
        )
    })?;
    budget
        .patch()
        .check_input_totals(1, capacity)
        .map_err(map_batch_error)?;
    let mut output = String::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| EditRefusal::Allocation)?;
    output.push_str(first.prefix);
    output.extend(std::iter::repeat_n('`', fence_width));
    output.push_str(language);
    output.push_str(eol);

    let mut mapped = [None, None];
    let offsets = [
        selection.anchor().byte_offset(),
        selection.head().byte_offset(),
    ];
    for (index, line) in lines.iter().enumerate() {
        let original_start = add(range.start, line.source.start)?;
        let original_body = add(original_start, line.source.text.len() - line.body.len())?;
        let original_end = add(original_body, add(line.body.len(), line.source.eol.len())?)?;
        let new_start = add(range.start, output.len())?;
        if index == 0 {
            push_continuation(&mut output, line.prefix);
        } else {
            output.push_str(line.prefix);
        }
        let new_body = add(range.start, output.len())?;
        for (endpoint, mapped_endpoint) in offsets.into_iter().zip(&mut mapped) {
            if (original_start..original_end).contains(&endpoint)
                || added_separator && endpoint == range.end && index + 1 == lines.len()
            {
                *mapped_endpoint = Some(if endpoint < original_body {
                    add(
                        new_start,
                        (endpoint - original_start).min(new_body - new_start),
                    )?
                } else {
                    add(new_body, endpoint - original_body)?
                });
            }
        }
        output.push_str(line.body);
        output.push_str(line.source.eol);
    }
    output.push_str(separator);
    push_continuation(&mut output, first.prefix);
    output.extend(std::iter::repeat_n('`', fence_width));
    let after_end = add(range.start, output.len())?;
    output.push_str(last.source.eol);
    debug_assert_eq!(output.len(), capacity);
    let finish_endpoint = |offset, endpoint| {
        if let Some(endpoint) = endpoint {
            Ok(endpoint)
        } else if offset < range.start {
            Ok(offset)
        } else {
            shifted(offset, range.len(), output.len())
        }
    };
    let [anchor, head] = offsets;
    let [mapped_anchor, mapped_head] = mapped;
    let target = SelectionSpec::new(
        finish_endpoint(anchor, mapped_anchor)?,
        finish_endpoint(head, mapped_head)?,
    );
    Ok(StructuralChange {
        edits: vec![SourceEdit::new(range.clone(), source.as_ref(), output)],
        target,
        reason: GroupReason::BlockCommand,
        contract: RereadContract::CodeLanguage(CodeLanguageExpectation {
            before: original,
            after: add(range.start, first.prefix.len())?..after_end,
            added_separator,
        }),
    })
}

fn indented_lines<'a>(
    source: &'a str,
    drawn: &str,
    node: &PresentationNode,
) -> Result<Vec<IndentedLine<'a>>, EditRefusal> {
    let source_lines = lines(source);
    let code_lines = node.code_lines();
    if source_lines.len() != code_lines.len() {
        return Err(EditRefusal::UnsupportedVisualStructure);
    }
    source_lines
        .into_iter()
        .zip(code_lines)
        .map(|(source, code)| {
            let content = drawn
                .get(code.drawn_range().byte_range())
                .ok_or(EditRefusal::InvalidPlan)?;
            let indentation = source
                .text
                .strip_suffix(content)
                .ok_or(EditRefusal::UnsupportedVisualStructure)?;
            let prefix = strip_code_indent(indentation, content.is_empty())?;
            // 绘制行只用来定位原片段的边界，提交仍使用源码字节。
            let body = source
                .text
                .get(indentation.len()..)
                .ok_or(EditRefusal::InvalidPlan)?;
            Ok(IndentedLine {
                source,
                prefix,
                body,
            })
        })
        .collect()
}

fn strip_code_indent(prefix: &str, blank: bool) -> Result<&str, EditRefusal> {
    let container_len = prefix.trim_end_matches([' ', '\t']).len();
    let mut container_columns = 0usize;
    let mut columns = 0usize;
    for (offset, byte) in prefix.bytes().enumerate() {
        if offset == container_len {
            container_columns = columns;
        }
        columns = next_column(columns, byte)?;
    }
    if container_len == prefix.len() {
        container_columns = columns;
    }
    let kept_columns = columns.saturating_sub(4).max(container_columns);
    if !blank && columns - kept_columns != 4 {
        return Err(EditRefusal::UnsupportedVisualStructure);
    }
    let mut columns = 0;
    for (offset, byte) in prefix.bytes().enumerate() {
        if columns == kept_columns {
            return prefix.get(..offset).ok_or(EditRefusal::InvalidPlan);
        }
        columns = next_column(columns, byte)?;
    }
    if columns == kept_columns {
        Ok(prefix)
    } else {
        Err(EditRefusal::UnsupportedVisualStructure)
    }
}

fn next_column(column: usize, byte: u8) -> Result<usize, EditRefusal> {
    add(column, if byte == b'\t' { 4 - column % 4 } else { 1 })
}

fn push_continuation(output: &mut String, prefix: &str) {
    // 位于同一项首行的列表标记改为对齐空格，容器引用标记则继续写入。
    output.extend(prefix.bytes().map(|byte| match byte {
        b'>' | b'\t' => char::from(byte),
        _ => ' ',
    }));
}

fn read(
    parsed: &Parsed,
    range: Range<usize>,
    budget: EditBudget,
) -> Result<std::borrow::Cow<'_, str>, EditRefusal> {
    let snapshot = parsed.snapshot();
    snapshot
        .slice(
            &snapshot.src_range(range).map_err(map_buffer_error)?,
            budget.text(),
        )
        .map_err(map_buffer_error)
}

fn map_selection(
    selection: &SrcSelection,
    map: impl Fn(usize) -> Result<usize, EditRefusal>,
) -> Result<SelectionSpec, EditRefusal> {
    Ok(SelectionSpec::new(
        map(selection.anchor().byte_offset())?,
        map(selection.head().byte_offset())?,
    ))
}

fn add(left: usize, right: usize) -> Result<usize, EditRefusal> {
    left.checked_add(right).ok_or(EditRefusal::LengthOverflow)
}

fn shifted(offset: usize, removed: usize, inserted: usize) -> Result<usize, EditRefusal> {
    offset
        .checked_sub(removed)
        .and_then(|base| base.checked_add(inserted))
        .ok_or(EditRefusal::LengthOverflow)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CodeLanguageExpectation {
    before: Range<usize>,
    after: Range<usize>,
    added_separator: bool,
}

pub(crate) fn verify(
    expected: &CodeLanguageExpectation,
    before: &Parsed,
    after: &Candidate,
) -> Result<(), EditRefusal> {
    let after = &after.parsed;
    let old_code =
        find_code(before.presentation(), &expected.before).ok_or(EditRefusal::InvalidPlan)?;
    let new_code =
        find_code(after.presentation(), &expected.after).ok_or(EditRefusal::RereadFailed {
            reason: RereadFailure::BlockStructureChanged,
            cause: None,
        })?;
    if !matches!(
        new_code.kind(),
        PresentationKind::CodeBlock { fenced: true, .. }
    ) || !before
        .blocks()
        .iter()
        .map(|block| block.kind())
        .eq(after.blocks().iter().map(|block| block.kind()))
    {
        return Err(EditRefusal::RereadFailed {
            reason: RereadFailure::BlockStructureChanged,
            cause: None,
        });
    }
    let old_range = old_code.drawn_range().byte_range();
    let new_range = new_code.drawn_range().byte_range();
    let old_text = before.projection().drawn_text();
    let new_text = after.projection().drawn_text();
    let mut new_body = new_text
        .get(new_range.clone())
        .ok_or(EditRefusal::InvalidPlan)?;
    if expected.added_separator {
        new_body = new_body
            .strip_suffix('\n')
            .ok_or(EditRefusal::InvalidPlan)?;
    }
    if old_text.get(old_range.clone()) != Some(new_body)
        || old_text.get(..old_range.start) != new_text.get(..new_range.start)
        || old_text.get(old_range.end..) != new_text.get(new_range.end..)
    {
        return Err(EditRefusal::RereadFailed {
            reason: RereadFailure::VisibleTextChanged,
            cause: None,
        });
    }
    Ok(())
}
