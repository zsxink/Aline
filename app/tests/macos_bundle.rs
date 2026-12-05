//! 应用包清单的静态约束：Markdown 只作为打开候选，不声明默认处理者。
//!
//! 真实 LaunchServices 候选与默认应用比较由真窗驱动完成；本测试只锁定
//! 仓库内清单的声明，防止候选等级被改成 Owner/Default 或漏掉 Markdown。

#![cfg(target_os = "macos")]

use std::fs;
use std::path::PathBuf;

const MARKDOWN_UTI: &str = "net.daringfireball.markdown";

fn manifest() -> Result<String, String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/macos/Info.plist");
    fs::read_to_string(&path).map_err(|error| format!("应用包清单必须存在且可读：{error}"))
}

/// 读取 `<key>key</key>` 之后的第一个 `<string>` 值。
fn string_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("<key>{key}</key>");
    let start = text.find(&marker)? + marker.len();
    let rest = &text[start..];
    let open = rest.find("<string>")? + "<string>".len();
    let close = rest[open..].find("</string>")?;
    Some(&rest[open..open + close])
}

/// 读取 `<key>key</key>` 之后的数组块，直到匹配的 `</array>`。
fn array_block<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("<key>{key}</key>");
    let start = text.find(&marker)? + marker.len();
    let rest = &text[start..];
    let open = rest.find("<array>")?;
    let mut depth = 0usize;
    let mut end = None;
    let mut cursor = open;
    while let Some(offset) = rest[cursor..].find('<') {
        cursor += offset;
        if rest[cursor..].starts_with("<array>") {
            depth += 1;
        } else if rest[cursor..].starts_with("</array>") {
            depth -= 1;
            if depth == 0 {
                end = Some(cursor + "</array>".len());
                break;
            }
        }
        cursor += 1;
    }
    Some(&rest[open..end?])
}

#[test]
fn markdown_is_declared_as_an_alternate_open_candidate() -> Result<(), String> {
    let text = manifest()?;
    let types = array_block(&text, "CFBundleDocumentTypes").ok_or("必须声明文档类型".to_owned())?;
    assert!(
        types.contains(MARKDOWN_UTI),
        "文档类型必须包含 {MARKDOWN_UTI}，才能作为 Markdown 候选出现"
    );
    assert_eq!(
        string_value(types, "CFBundleTypeRole"),
        Some("Editor"),
        "Markdown 文档类型必须允许编辑"
    );
    assert_eq!(
        string_value(types, "LSHandlerRank"),
        Some("Alternate"),
        "候选关联不得声明 Owner/Default，否则可能自动成为默认应用"
    );
    let extensions =
        array_block(types, "CFBundleTypeExtensions").ok_or("必须声明扩展名".to_owned())?;
    for extension in ["md", "markdown"] {
        assert!(
            extensions.contains(&format!("<string>{extension}</string>")),
            "文档类型必须包含扩展名 {extension}"
        );
    }
    assert!(
        !types.contains("<string>Owner</string>") && !types.contains("<string>Default</string>"),
        "文档类型不得包含会把 Aline 设为首选处理者的等级"
    );
    Ok(())
}

#[test]
fn bundle_identity_matches_the_crate_and_icon_assets() -> Result<(), String> {
    let text = manifest()?;
    assert_eq!(string_value(&text, "CFBundleExecutable"), Some("aline"));
    assert_eq!(string_value(&text, "CFBundleIconFile"), Some("aline.icns"));
    assert_eq!(
        string_value(&text, "CFBundleShortVersionString"),
        Some(env!("CARGO_PKG_VERSION")),
        "清单版本必须与应用 crate 版本一致"
    );
    assert!(
        string_value(&text, "CFBundleIdentifier").is_some_and(|id| !id.trim().is_empty()),
        "应用包必须有稳定的 bundle identifier"
    );
    Ok(())
}
