//! 3.2 同版 Release 库补充回归。只测预检及真实门控 API，不冒充窗口采纳或呈现。
//! 正文图片通过阅读面缓存加载；IMAGE_PREVIEW 只代表插件预览，不等于正文图片。
#![forbid(unsafe_code)]

use aline_buffer::{HistoryBudget, LineIndexBudget, SelectionSpec, SrcSelection, TextBudget};
use aline_markdown::{BlockKind, ParseBudget, ParseConfig, parse};
use aline_plugin::{CapabilityId, EnabledCapabilities, RequestInput};
use aline_ui::media::{MediaBudget, MediaError, probe_image};
use aline_ui::{DocCore, DocLimits, PluginGate, PluginGateError};
use std::{error::Error, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const MIB: usize = 1024 * 1024;
const BUDGET: MediaBudget = MediaBudget::new(64 * 1024 * 1024, 4096 * 4096, 64 * 1024 * 1024, 64);

fn limits() -> DocLimits {
    DocLimits::new(
        TextBudget::new(MIB),
        LineIndexBudget::new(4096),
        HistoryBudget::new(16, MIB),
    )
}

fn check_images(root: &Path) -> Result<()> {
    let check = |name: &str| -> Result<_> {
        let image = fs::read(root.join(name))?;
        let result = probe_image(&image, BUDGET);
        println!("{name} {} bytes {result:?}", image.len());
        Ok(result)
    };
    assert_eq!(check("image-corrupt.png")?, Err(MediaError::InvalidHeader));
    assert_eq!(
        check("image-at-limit.png")??.dimensions.pixels(),
        Some(4096 * 4096)
    );
    assert!(matches!(
        check("image-over-limit.png")?,
        Err(MediaError::PixelLimit {
            width: 4097,
            height: 4096,
            limit: 16777216
        })
    ));
    assert_eq!(check("at-source.png")??.dimensions.pixels(), Some(1));
    assert!(matches!(
        check("over-source.png")?,
        Err(MediaError::SourceTooLarge {
            limit: 67108864,
            actual: 67108865
        })
    ));
    assert_eq!(check("at-frames.gif")??.frames, 64);
    assert!(matches!(
        check("over-frames.gif")?,
        Err(MediaError::FrameLimit {
            frames: 65,
            limit: 64
        })
    ));
    assert!(matches!(
        check("over-decoded.gif")?,
        Err(MediaError::DecodedLimit {
            bytes: 67239936,
            limit: 67108864
        })
    ));
    Ok(())
}

fn check_gate(path: &Path, capability: CapabilityId) -> Result<()> {
    let text = fs::read_to_string(path)?;
    let marker = if capability == CapabilityId::IMAGE_PREVIEW {
        "ALINE_IMAGE_EDIT"
    } else {
        "ALINE_ASSET_EDIT"
    };
    let at = text.find(marker).ok_or("missing marker")? + marker.len();
    let caret = || SelectionSpec::new(at, at);
    let mut doc = DocCore::new_editable(&text, caret(), limits())?;
    let mut gate = PluginGate::with_builtin_providers()?;
    gate.publish_enabled(EnabledCapabilities::from_ids([capability]));
    let ticket = if capability == CapabilityId::MERMAID {
        gate.begin_diagram_task(&doc)?
    } else {
        gate.begin_task(capability, &doc)?
    };
    gate.adopt(&ticket, &doc, RequestInput::None)?;
    let snapshot = doc.current_snapshot(TextBudget::new(MIB))?;
    let parsed = parse(snapshot.text(), ParseConfig::m0(), ParseBudget::m0())?;
    if capability == CapabilityId::MATH {
        assert!(parsed.blocks().iter().any(|b| b.kind() == BlockKind::Math));
    }
    let block = parsed
        .blocks()
        .iter()
        .find(|b| b.range().byte_range().contains(&(at - 1)))
        .ok_or("missing block")?;
    let identity = doc.current_input_identity()?;
    let selection = SrcSelection::new(
        snapshot.text().src_offset(at)?,
        snapshot.text().src_offset(at)?,
    )?;
    doc.open_visual_block(&identity, &parsed, block.range(), &selection)?;
    let current = doc.current_input_identity()?;
    doc.type_selection(&current, "IN", 1)?;
    assert_eq!(doc.version().revision().value(), 0);
    assert!(matches!(
        gate.adopt(&ticket, &doc, RequestInput::None),
        Err(PluginGateError::StaleWorkingVersion)
    ));
    doc.commit_open_block(2)?;
    assert_eq!(doc.version().revision().value(), 1);
    let mut expected = text.clone();
    expected.insert_str(at, "IN");
    let before = (doc.version(), doc.undo_depth());
    assert!(matches!(
        gate.adopt(&ticket, &doc, RequestInput::None),
        Err(PluginGateError::StaleWorkingVersion)
    ));
    assert_eq!((doc.version(), doc.undo_depth()), before);
    assert_eq!(doc.buffer_text()?, expected);
    let mut other = DocCore::new_readonly(&text, caret(), limits())?;
    assert!(matches!(
        gate.adopt(&ticket, &other, RequestInput::None),
        Err(PluginGateError::WrongDocument)
    ));
    let closing = gate.begin_task(capability, &other)?;
    other.close_readonly()?;
    assert!(matches!(
        gate.adopt(&closing, &other, RequestInput::None),
        Err(PluginGateError::ClosedTarget)
    ));
    assert_eq!(fs::read(path)?, text.as_bytes());
    println!(
        "{capability:?}: current accepted; draft/commit/other/closed rejected; patch and disk intact"
    );
    Ok(())
}

fn main() -> Result<()> {
    let directory = std::env::args_os()
        .nth(1)
        .ok_or("missing fixture directory")?;
    let root = Path::new(&directory);
    check_images(root)?;
    for (name, capability) in [
        ("valid-formula", CapabilityId::MATH),
        ("valid-mermaid", CapabilityId::MERMAID),
        ("multi-image", CapabilityId::IMAGE_PREVIEW),
        ("unknown-formula", CapabilityId::MATH),
    ] {
        check_gate(&root.join(format!("{name}.md")), capability)?;
    }
    let invalid = fs::read_to_string(root.join("error-formula.md"))?;
    let mut doc = DocCore::new_readonly(&invalid, SelectionSpec::new(0, 0), limits())?;
    let snapshot = doc.current_snapshot(TextBudget::new(MIB))?;
    let parsed = parse(snapshot.text(), ParseConfig::m0(), ParseBudget::m0())?;
    assert!(!parsed.blocks().iter().any(|b| b.kind() == BlockKind::Math));
    println!("error-formula: no Math block; not a worker error case");
    Ok(())
}
