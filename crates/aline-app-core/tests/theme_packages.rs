//! 以独立完整样本验证 M4 主题包纯契约。数值只用于测试。

use aline_app_core::{
    HighlightModeChoice, HighlightThemeChoice, ThemeFamily,
    theme::{
        ThemeDocuments, ThemeErrorKind, ThemeFile, ThemeMode, ThemeOrigin, ThemePackage, ThemeRoot,
    },
};

const EMPTY: &[u8] = b"{}";

fn manifest(id: &str, extra: &str) -> String {
    format!(
        r#"{{
            "schemaVersion":1,"id":"{id}","name":"示例","version":"1.2.0",
            "files":{{"markdown":"markdown.json","application":"application.json","highlight":"highlight.json"}},
            "previews":{{"light":"previews/light.png","dark":"previews/dark.png","sepia":"previews/sepia.png"}}
            {extra}
        }}"#
    )
}

fn minimal(manifest: &[u8]) -> ThemeDocuments<'_> {
    ThemeDocuments {
        manifest,
        markdown: EMPTY,
        application: EMPTY,
        highlight: EMPTY,
    }
}

fn root() -> Result<ThemeRoot, Box<dyn std::error::Error>> {
    Ok(ThemeRoot::parse(ThemeDocuments {
        manifest: manifest("github", "").as_bytes(),
        markdown: include_bytes!("fixtures/theme/markdown.json"),
        application: include_bytes!("fixtures/theme/application.json"),
        highlight: include_bytes!("fixtures/theme/highlight.json"),
    })?)
}

#[test]
fn complete_root_and_five_families_resolve_all_modes() -> Result<(), Box<dyn std::error::Error>> {
    let root = root()?;
    let families = [
        ThemeFamily::Aline,
        ThemeFamily::GitHub,
        ThemeFamily::Notion,
        ThemeFamily::Vue,
        ThemeFamily::Feishu,
    ];
    for (family, expected_font) in families.into_iter().zip([
        "Aline Test",
        "GitHub Test",
        "Notion Test",
        "Vue Test",
        "Feishu Test",
    ]) {
        let markdown =
            format!(r#"{{"common":{{"typography":{{"bodyFamilies":["{expected_font}"]}}}}}}"#);
        let package = ThemePackage::parse(
            ThemeDocuments {
                markdown: markdown.as_bytes(),
                ..minimal(manifest(family.token(), "").as_bytes())
            },
            ThemeOrigin::Bundled(family),
        )?;
        assert_eq!(package.manifest().id(), family.token());
        for (mode, expected) in ThemeMode::ALL
            .into_iter()
            .zip([0x11_22_33, 0x55_66_77, 0x99_aa_bb])
        {
            let style = package.resolve(&root, mode);
            assert_eq!(style.markdown().color(&["colors", "body"]), Some(expected));
            assert_eq!(
                style.application().color(&["colors", "text"]),
                Some(expected)
            );
            assert_eq!(
                style.highlight().color(&["codeBlock", "color"]),
                Some(expected)
            );
            assert!(
                style
                    .markdown()
                    .families(&["typography", "bodyFamilies"])
                    .eq([expected_font])
            );
        }
    }
    Ok(())
}

#[test]
fn common_and_mode_merge_recursively_without_merging_arrays_or_duties()
-> Result<(), Box<dyn std::error::Error>> {
    let root = root()?;
    let document = br##"{
        "common": {"typography":{"codeFamilies":["Test Mono"]},"spacing":{"paragraphAfter":0},"table":{"zebra":false}},
        "modes": {"dark":{"typography":{},"colors":{"body":"#DDEEFF"}}}
    }"##;
    let package = ThemePackage::parse(
        ThemeDocuments {
            markdown: document,
            ..minimal(manifest("test-paper", "").as_bytes())
        },
        ThemeOrigin::Installed,
    )?;
    let dark = package.resolve(&root, ThemeMode::Dark);
    assert_eq!(dark.markdown().color(&["colors", "body"]), Some(0xdd_ee_ff));
    assert_eq!(
        dark.markdown().color(&["colors", "background"]),
        Some(0x10_20_30)
    );
    assert_eq!(
        dark.application().color(&["colors", "text"]),
        Some(0x55_66_77)
    );
    assert_eq!(
        dark.highlight().color(&["codeBlock", "color"]),
        Some(0x55_66_77)
    );
    assert!(
        dark.markdown()
            .families(&["typography", "codeFamilies"])
            .eq(["Test Mono"])
    );
    assert_eq!(
        dark.markdown().number(&["spacing", "paragraphAfter"]),
        Some(0.0)
    );
    assert_eq!(dark.markdown().boolean(&["table", "zebra"]), Some(false));
    assert_eq!(
        package
            .resolve(&root, ThemeMode::Light)
            .markdown()
            .color(&["colors", "body"]),
        Some(0x11_22_33)
    );
    let overridden = dark.with_body_typography(Some(22.0), Some(1.8))?;
    assert_eq!(
        overridden.markdown().number(&["typography", "bodySize"]),
        Some(22.0)
    );
    assert_eq!(
        overridden.markdown().number(&["typography", "lineHeight"]),
        Some(1.8)
    );
    let cleared = package
        .resolve(&root, ThemeMode::Dark)
        .with_body_typography(None, None)?;
    assert_eq!(
        cleared.markdown().number(&["typography", "bodySize"]),
        Some(12.0)
    );
    assert_eq!(
        cleared.markdown().number(&["typography", "lineHeight"]),
        Some(1.5)
    );
    for (size, line_height, accepted) in [
        (Some(8.0), None, true),
        (Some(96.0), None, true),
        (Some(7.99), None, false),
        (Some(96.01), None, false),
        (Some(1024.0), None, false),
        (Some(f64::NAN), None, false),
        (None, Some(1.0), true),
        (None, Some(3.0), true),
        (None, Some(0.99), false),
        (None, Some(3.01), false),
        (None, Some(1e-100), false),
    ] {
        let styles = package.resolve(&root, ThemeMode::Dark);
        assert_eq!(
            styles.with_body_typography(size, line_height).is_ok(),
            accepted
        );
    }
    Ok(())
}

#[test]
fn existing_aline_is_untrusted_and_new_imports_stay_reserved()
-> Result<(), Box<dyn std::error::Error>> {
    let aline = manifest("aline", "");
    let docs = || minimal(aline.as_bytes());
    let legacy = ThemePackage::parse_existing(docs(), ThemeOrigin::Installed)?;
    assert_eq!(legacy.manifest().origin(), ThemeOrigin::Installed);
    assert_eq!(
        ThemePackage::parse(docs(), ThemeOrigin::Installed)
            .err()
            .ok_or("新导入未拒绝")?
            .kind(),
        ThemeErrorKind::IdConflict
    );
    let github = manifest("github", "");
    assert_eq!(
        ThemePackage::parse_existing(minimal(github.as_bytes()), ThemeOrigin::Installed)
            .err()
            .ok_or("旧保留身份未拒绝")?
            .kind(),
        ThemeErrorKind::IdConflict
    );
    Ok(())
}

#[test]
fn protected_root_is_complete_and_unchanged_by_modified_github_copy()
-> Result<(), Box<dyn std::error::Error>> {
    let github = manifest("github", "");
    let error = ThemeRoot::parse(minimal(github.as_bytes()))
        .err()
        .ok_or("空根未拒绝")?;
    assert_eq!(error.kind(), ThemeErrorKind::MissingField);
    assert!(error.pointer().starts_with("/modes/light/"));

    let root = root()?;
    let copy = ThemePackage::parse(
        ThemeDocuments {
            markdown: br##"{"common":{"colors":{"body":"#445566"}}}"##,
            ..minimal(github.as_bytes())
        },
        ThemeOrigin::BuiltinCopy(ThemeFamily::GitHub),
    )?;
    let notion = ThemePackage::parse(
        minimal(manifest("notion", "").as_bytes()),
        ThemeOrigin::Bundled(ThemeFamily::Notion),
    )?;
    let mode = ThemeMode::Dark;
    assert_eq!(
        copy.resolve(&root, mode)
            .markdown()
            .color(&["colors", "body"]),
        Some(0x44_55_66)
    );
    assert_eq!(
        notion
            .resolve(&root, mode)
            .markdown()
            .color(&["colors", "body"]),
        Some(0x55_66_77)
    );
    assert_eq!(
        ThemePackage::parse(minimal(github.as_bytes()), ThemeOrigin::Installed)
            .err()
            .ok_or("未拒绝冒用保留ID")?
            .kind(),
        ThemeErrorKind::IdConflict
    );
    Ok(())
}

#[test]
fn rejects_null_and_closed_fields_before_a_mode_can_overwrite_them()
-> Result<(), Box<dyn std::error::Error>> {
    let manifest = manifest("test-paper", "");
    for (markdown, pointer, kind) in [
        (
            r##"{"common":{"colors":{"body":null}},"modes":{"light":{"colors":{"body":"#FFFFFF"}}}}"##,
            "/common/colors/body",
            ThemeErrorKind::InvalidType,
        ),
        (
            r##"{"modes":{"sepia":{"colors":{"link":"#FFFFFF"}}}}"##,
            "/modes/sepia/colors/link",
            ThemeErrorKind::UnsupportedField,
        ),
        (
            r#"{"modes":{"system":{}}}"#,
            "/modes/system",
            ThemeErrorKind::UnsupportedField,
        ),
        (
            r#"{"common":{"typography":{"bodyFamilies":[]}}}"#,
            "/common/typography/bodyFamilies",
            ThemeErrorKind::UnsupportedValue,
        ),
        (
            r#"{"common":{"typography":{"bodySize":"16"}}}"#,
            "/common/typography/bodySize",
            ThemeErrorKind::InvalidType,
        ),
        (
            r#"{"common":{"typography":{"lineHeight":0}}}"#,
            "/common/typography/lineHeight",
            ThemeErrorKind::UnsupportedValue,
        ),
        (
            r#"{"common":{"typography":{"bodySize":1025}}}"#,
            "/common/typography/bodySize",
            ThemeErrorKind::UnsupportedValue,
        ),
        (
            r#"{"common":{"spacing":{"paragraphAfter":512.01}}}"#,
            "/common/spacing/paragraphAfter",
            ThemeErrorKind::UnsupportedValue,
        ),
        (
            r#"{"common":{"spacing":{"blockBefore":-0.01}}}"#,
            "/common/spacing/blockBefore",
            ThemeErrorKind::UnsupportedValue,
        ),
        (
            r#"{"common":{"typography":{"bodySize":7.99}}}"#,
            "/common/typography/bodySize",
            ThemeErrorKind::UnsupportedValue,
        ),
        (
            r#"{"common":{"typography":{"lineHeight":3.01}}}"#,
            "/common/typography/lineHeight",
            ThemeErrorKind::UnsupportedValue,
        ),
        (
            r#"{"common":{"codeBlock":{"paddingX":512.01}}}"#,
            "/common/codeBlock/paddingX",
            ThemeErrorKind::UnsupportedValue,
        ),
        (
            r#"{"modes":{"dark":{},"\u0064ark":{}}}"#,
            "/modes/dark",
            ThemeErrorKind::DuplicateKey,
        ),
    ] {
        let error = ThemePackage::parse(
            ThemeDocuments {
                markdown: markdown.as_bytes(),
                ..minimal(manifest.as_bytes())
            },
            ThemeOrigin::Installed,
        )
        .err()
        .ok_or("应拒绝非法声明")?;
        assert_eq!(error.file(), ThemeFile::Markdown);
        assert_eq!(error.pointer(), pointer);
        assert_eq!(error.kind(), kind);
    }
    Ok(())
}

/// 冻结范围端点（字号 8~96、行高 1.0~3.0、间距 0~512）必须被接受。
/// 冻结值，未经金样：此处只证明校验行为，不证明端点视觉可用（V-04/V-09）。
#[test]
fn frozen_visual_range_endpoints_are_accepted() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = manifest("test-paper", "");
    for markdown in [
        r#"{"common":{"typography":{"bodySize":8,"sourceSize":96,"lineHeight":1.0,"sourceLineHeight":3.0}}}"#,
        r#"{"common":{"spacing":{"paragraphAfter":0,"listItemGap":512,"blockBefore":0,"blockAfter":512,"quotePadding":512}}}"#,
        r#"{"common":{"codeBlock":{"fontSize":8,"lineHeight":3.0,"paddingX":0,"paddingY":512}}}"#,
        r#"{"common":{"table":{"cellPaddingX":0,"cellPaddingY":512,"rowLineHeight":1.0}}}"#,
    ] {
        ThemePackage::parse(
            ThemeDocuments {
                markdown: markdown.as_bytes(),
                ..minimal(manifest.as_bytes())
            },
            ThemeOrigin::Installed,
        )?;
    }
    ThemePackage::parse(
        ThemeDocuments {
            application: br#"{"common":{"typography":{"uiSize":96}}}"#,
            ..minimal(manifest.as_bytes())
        },
        ThemeOrigin::Installed,
    )?;
    Ok(())
}

#[test]
fn window_opacity_retains_the_entire_unit_interval() -> Result<(), Box<dyn std::error::Error>> {
    let root = root()?;
    let manifest = manifest("test-paper", "");
    for opacity in [0.0, 1e-40, 1.0] {
        let application = format!(r#"{{"common":{{"window":{{"backgroundOpacity":{opacity}}}}}}}"#);
        let package = ThemePackage::parse(
            ThemeDocuments {
                application: application.as_bytes(),
                ..minimal(manifest.as_bytes())
            },
            ThemeOrigin::Installed,
        )?;
        let styles = package.resolve(&root, ThemeMode::Light);
        assert_eq!(
            styles
                .application()
                .number(&["window", "backgroundOpacity"]),
            Some(opacity)
        );
    }
    Ok(())
}

#[test]
fn manifest_preview_font_and_schema_constraints_have_distinct_failures()
-> Result<(), Box<dyn std::error::Error>> {
    let valid = manifest("test-paper", "");
    let font = r#","fonts":[{"path":"fonts/Example.ttf","family":"Example","license":"OFL","licenseFile":"licenses/OFL.txt"}]"#;
    let package = ThemePackage::parse(
        minimal(manifest("test-paper", font).as_bytes()),
        ThemeOrigin::Installed,
    )?;
    assert_eq!(
        package.manifest().preview(ThemeMode::Dark),
        "previews/dark.png"
    );
    assert_eq!(
        package
            .manifest()
            .fonts()
            .first()
            .map(|font| font.license_file()),
        Some("licenses/OFL.txt")
    );
    for (document, expected) in [
        (
            valid.replace(r#""schemaVersion":1"#, r#""schemaVersion":3"#),
            ThemeErrorKind::UnsupportedSchema,
        ),
        (
            valid.replace("previews/dark.png", "previews/light.png"),
            ThemeErrorKind::DuplicateResource,
        ),
        (
            valid.replace("previews/dark.png", "previews/../dark.png"),
            ThemeErrorKind::UnsafePath,
        ),
        (
            valid.replace("previews/dark.png", "previews/dark.svg"),
            ThemeErrorKind::InvalidResource,
        ),
        (
            valid.replace("previews/dark.png", "previews/CON.png"),
            ThemeErrorKind::UnsafePath,
        ),
        (
            manifest(
                "test-paper",
                &font.replace(r#""family":"Example""#, r#""family":"MONOSPACE""#),
            ),
            ThemeErrorKind::UnsupportedValue,
        ),
    ] {
        let error = ThemePackage::parse(minimal(document.as_bytes()), ThemeOrigin::Installed)
            .err()
            .ok_or("应拒绝非法清单")?;
        assert_eq!(error.kind(), expected);
    }
    Ok(())
}

#[test]
fn independent_highlight_axes_select_colors_only() -> Result<(), Box<dyn std::error::Error>> {
    let root = root()?;
    let code = ThemePackage::parse(
        ThemeDocuments {
            highlight: br##"{"modes":{"dark":{"codeBlock":{"background":"#AABBCC"}}}}"##,
            ..minimal(manifest("vue", "").as_bytes())
        },
        ThemeOrigin::Bundled(ThemeFamily::Vue),
    )?;
    let content = ThemePackage::parse(
        ThemeDocuments {
            markdown: br##"{"common":{"codeBlock":{"fontSize":18,"background":"#334455"}}}"##,
            ..minimal(manifest("notion", "").as_bytes())
        },
        ThemeOrigin::Bundled(ThemeFamily::Notion),
    )?;
    let app_mode = ThemeMode::Sepia;
    let code_mode = app_mode.for_highlight(HighlightModeChoice::Dark);
    assert_eq!(
        HighlightThemeChoice::Fixed(ThemeFamily::Vue).resolve(ThemeFamily::Notion),
        ThemeFamily::Vue
    );
    assert_eq!(
        HighlightThemeChoice::FollowApp.resolve(ThemeFamily::Notion),
        ThemeFamily::Notion
    );
    assert_eq!(
        app_mode.for_highlight(HighlightModeChoice::FollowApp),
        app_mode
    );
    let content = content.resolve(&root, app_mode);
    let code = code.resolve(&root, code_mode);
    assert_eq!(
        content.code_color("background", Some(code.highlight())),
        Some(0xaa_bb_cc)
    );
    assert_eq!(content.code_color("background", None), Some(0x33_44_55));
    assert_eq!(
        content.markdown().number(&["codeBlock", "fontSize"]),
        Some(18.0)
    );
    assert_eq!(code.syntax_color("unmapped"), Some(0x55_66_77));
    Ok(())
}

#[test]
fn enforces_json_budgets_before_validation_and_rejects_bad_json()
-> Result<(), Box<dyn std::error::Error>> {
    let manifest = manifest("test-paper", "");
    for bytes in [
        vec![b' '; 1024 * 1024 + 1],
        format!("{{\"a\":{}0{}}}", "[".repeat(31), "]".repeat(31)).into_bytes(),
        format!("{{\"a\":\"{}\"}}", "字".repeat(4097)).into_bytes(),
        format!("{{\"a\":[{}0]}}", "0,".repeat(4096)).into_bytes(),
    ] {
        let error = ThemePackage::parse(
            ThemeDocuments {
                markdown: &bytes,
                ..minimal(manifest.as_bytes())
            },
            ThemeOrigin::Installed,
        )
        .err()
        .ok_or("应拒绝超限 JSON")?;
        assert_eq!(error.kind(), ThemeErrorKind::ResourceLimit);
    }
    for markdown in [
        b"\xef\xbb\xbf{}".as_slice(),
        b"{\"common\":{},}",
        b"/*comment*/{}",
        b"{\"a\":NaN}",
        b"{\"a\":\"\xff\"}",
    ] {
        let error = ThemePackage::parse(
            ThemeDocuments {
                markdown,
                ..minimal(manifest.as_bytes())
            },
            ThemeOrigin::Installed,
        )
        .err()
        .ok_or("应拒绝非法 JSON")?;
        assert!(matches!(error.kind(), ThemeErrorKind::JsonSyntax { .. }));
    }
    Ok(())
}
