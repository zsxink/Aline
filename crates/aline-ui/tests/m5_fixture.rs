//! M5 1.1 双工作区夹具的可复跑核对：磁盘字节、别名身份、图片清单与
//! 干净/脏/未命名标签场景。

mod common;

use std::error::Error;
use std::fs;

use aline_ui::resolve_target;
use common::m5_fixture::{
    DualWorkspace, IMAGE_RESOURCES, LARGE_PNG, NOTES_A, NOTES_B, SMALL_PNG, TAB_SCENARIOS,
    TabScenario,
};

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width, height)
}

#[test]
fn writes_exact_bytes_and_keeps_same_named_workspaces_separate() -> Result<(), Box<dyn Error>> {
    let workspace = DualWorkspace::create("m5-fixture-bytes")?;
    for (relative, expected) in workspace.expected_a_files() {
        let actual = fs::read(workspace.a().join(relative))?;
        assert_eq!(actual, expected, "工作区 A 文件字节不符: {relative}");
    }
    assert_eq!(fs::read(workspace.b().join("notes.md"))?, NOTES_B);
    assert_ne!(NOTES_A, NOTES_B, "同名文件必须能区分两个工作区");
    assert_eq!(
        fs::read(workspace.a().join("with-image.md"))?,
        b"# image\n\n![small](images/small.png)\n"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn symlink_and_hard_link_aliases_share_the_original_identity() -> Result<(), Box<dyn Error>> {
    let workspace = DualWorkspace::create("m5-fixture-alias")?;
    let direct = resolve_target(&workspace.a().join("notes.md"))?;
    let symlink = resolve_target(&workspace.a().join("alias.md"))?;
    let hard = resolve_target(&workspace.a().join("hard.md"))?;
    let other_workspace = resolve_target(&workspace.b().join("notes.md"))?;

    assert_eq!(direct.key(), symlink.key(), "符号链接应按文件身份归并");
    assert_eq!(direct.key(), hard.key(), "硬链接应按文件身份归并");
    assert_ne!(
        direct.key(),
        other_workspace.key(),
        "同名异目录必须是不同文件"
    );
    Ok(())
}

#[test]
fn image_manifest_matches_the_written_files() -> Result<(), Box<dyn Error>> {
    let workspace = DualWorkspace::create("m5-fixture-images")?;
    for resource in IMAGE_RESOURCES {
        let bytes = fs::read(workspace.a().join(resource.relative))?;
        assert_eq!(bytes.len(), resource.bytes, "{} 字节数", resource.relative);
        assert_eq!(
            png_dimensions(&bytes),
            (resource.width, resource.height),
            "{} 尺寸",
            resource.relative
        );
    }
    let small = fs::read(workspace.a().join("images/small.png"))?;
    let large = fs::read(workspace.a().join("images/large.png"))?;
    assert_ne!(small, large);
    assert_eq!(small, SMALL_PNG);
    assert_eq!(large, LARGE_PNG);
    Ok(())
}

#[test]
fn tab_scenarios_cover_clean_dirty_and_untitled_states() {
    assert_eq!(TAB_SCENARIOS.len(), 3);
    let mut clean = 0;
    let mut dirty = 0;
    let mut untitled = 0;
    for scenario in TAB_SCENARIOS {
        match scenario {
            TabScenario::Clean { relative } => {
                assert!(relative.ends_with(".md"));
                clean += 1;
            }
            TabScenario::Dirty { relative, draft } => {
                assert!(relative.ends_with(".md"));
                assert!(draft.contains("未保存"));
                dirty += 1;
            }
            TabScenario::Untitled { draft } => {
                assert!(draft.contains("未命名"));
                untitled += 1;
            }
        }
    }
    assert_eq!((clean, dirty, untitled), (1, 1, 1));
}
