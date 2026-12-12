// 无窗口原始夹具验证：真实打开、字节补丁与过期身份；不声称有显示样本。
use aline_buffer::{HistoryBudget, LineIndexBudget, SelectionSpec, SrcSelection, TextBudget};
use aline_markdown::{ParseBudget, ParseConfig, parse};
use aline_source::StorageBudget;
use aline_ui::{
    DocCore, DocError, DocLimits, EditorMode, OpenDisposition, OpenError, ReadonlyOpenLimits,
    ReadonlySession,
};
use std::{error::Error, path::Path};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const B: usize = 16 * 1024 * 1024;
fn limits() -> DocLimits {
    DocLimits::new(
        TextBudget::new(B),
        LineIndexBudget::new(1_000_000),
        HistoryBudget::new(4096, 1 << 20),
    )
}
fn open(session: &mut ReadonlySession, path: &Path) -> Result<OpenDisposition> {
    let request = session.request_open()?;
    let job = session
        .accept_selection(&request, Some(vec![path.to_path_buf()]))?
        .ok_or("no request")?;
    Ok(session.accept_open(job.run()))
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 4 {
        return Err("expected sample, fixture and baseline".into());
    }
    let id = &args[1];
    let path = Path::new(&args[2]);
    let baseline = Path::new(&args[3]);
    let mut session = ReadonlySession::new(
        ReadonlyOpenLimits::new(
            StorageBudget::new(B),
            limits(),
            ParseConfig::m0(),
            ParseBudget::m0(),
        )
        .with_editing(),
    );
    assert!(matches!(
        open(&mut session, baseline)?,
        OpenDisposition::Applied
    ));
    let original = session.document().ok_or("missing baseline")?.core();
    let before = (
        original.document_id().clone(),
        original.version(),
        original.buffer_text()?,
    );
    let disposition = open(&mut session, path)?;
    let doc = session.document().ok_or("no document")?.core();
    if !matches!(disposition, OpenDisposition::Applied) {
        assert_eq!(
            before,
            (doc.document_id().clone(), doc.version(), doc.buffer_text()?)
        );
        let OpenDisposition::Failed(reason) = disposition else {
            return Err("unexpected stale receipt".into());
        };
        println!("rejected: {reason:?}; prior identity, version and source intact");
        match (id.as_str(), reason) {
            (
                "invalid-utf8",
                OpenError::Decode(aline_source::DecodeError::InvalidUtf8 {
                    valid_up_to: 16,
                    error_len: Some(1),
                }),
            )
            | (
                "size-5MiB-dense-entities",
                OpenError::Parse(aline_markdown::ParseError::Mapping(
                    aline_markdown::MappingError::BudgetExceeded,
                )),
            ) => (),
            _ => return Err("unexpected rejection".into()),
        }
        return Ok(());
    }
    assert!(!matches!(
        id.as_str(),
        "invalid-utf8" | "size-5MiB-dense-entities"
    ));
    let text = std::fs::read_to_string(path)?;
    assert_eq!(doc.buffer_text()?, text);
    println!("applied: {} source bytes preserved", text.len());
    if !matches!(
        id.as_str(),
        "ordinary-1MiB"
            | "m1-performance-4MiB"
            | "ordinary-4MiB-plus-one"
            | "m1-performance-5MiB-chinese"
            | "unicode-edit"
            | "m1-performance-32KiB"
            | "m1-performance-128KiB"
    ) {
        return Ok(());
    }
    let source = matches!(
        id.as_str(),
        "m1-performance-4MiB" | "ordinary-4MiB-plus-one" | "m1-performance-5MiB-chinese"
    );
    edit(&text, id, path, source)?;
    if id == "ordinary-1MiB" {
        edit(&text, id, path, true)?;
    }
    Ok(())
}
fn edit(text: &str, id: &str, path: &Path, source: bool) -> Result<()> {
    let (at, remove, replacement) = match id {
        "unicode-edit" => (
            text.find("原文").ok_or("missing CJK anchor")?,
            "原文".len(),
            "新文",
        ),
        "ordinary-1MiB" | "ordinary-4MiB-plus-one" => (
            text.find("常规文档").ok_or("missing ordinary anchor")?,
            0,
            "X",
        ),
        "m1-performance-5MiB-chinese" => (
            text.find("中文性能").ok_or("missing Chinese anchor")?,
            0,
            "X",
        ),
        _ => (12, 0, "X"),
    };
    let mut test = DocCore::new_editable(text, SelectionSpec::new(at, at + remove), limits())?;
    if source {
        test.switch_mode(EditorMode::Source, 0)?;
    } else {
        let snapshot = test.current_snapshot(TextBudget::new(B))?;
        let parsed = parse(snapshot.text(), ParseConfig::m0(), ParseBudget::m0())?;
        let selection = SrcSelection::new(
            snapshot.text().src_offset(at)?,
            snapshot.text().src_offset(at + remove)?,
        )?;
        let block = parsed
            .blocks()
            .iter()
            .find(|b| b.range().byte_range().contains(&at))
            .ok_or("no block")?;
        let ident = test.current_input_identity()?;
        test.open_visual_block(&ident, &parsed, block.range(), &selection)?;
    }
    let ident = test.current_input_identity()?;
    test.type_selection(&ident, replacement, 1)?;
    let mut expected = text.to_owned();
    expected.replace_range(at..at + remove, replacement);
    if id == "ordinary-1MiB" {
        assert!(matches!(
            test.accept_derived_result(&ident),
            Err(DocError::StaleResult)
        ));
        let next = test.current_input_identity()?;
        test.type_selection(&next, "Y", 2)?;
        expected.insert(at + 1, 'Y');
    }
    assert_eq!(test.version().revision().value(), 0);
    test.commit_open_block(3)?;
    assert_eq!(test.version().revision().value(), 1);
    assert_eq!(test.buffer_text()?, expected);
    assert!(matches!(
        test.accept_derived_result(&ident),
        Err(DocError::StaleResult)
    ));
    test.switch_mode(
        if source {
            EditorMode::Visual
        } else {
            EditorMode::Source
        },
        4,
    )?;
    assert_eq!(test.buffer_text()?, expected);
    while test.undo_depth() > 0 {
        test.undo()?;
    }
    assert_eq!(test.version().revision().value(), 2);
    assert_eq!(test.buffer_text()?, text);
    assert_eq!(std::fs::read(path)?, text.as_bytes());
    println!(
        "edit @ {at} source_mode={source}: exact patch, stale refusal, mode switch, undo, disk unchanged"
    );
    Ok(())
}
