//! 主题诊断使用的 catalog 键必须在两种语言里都存在且占位符一致。
//!
//! 诊断键由诊断模块按类别产出，不经过 `t()`/`t_with()` 的字面首参，
//! 因此 `scripts/check_ui_catalog.py` 看不到它们；这里补上目录侧的核对。

use std::collections::BTreeSet;

use aline_app_core::{Locale, Translator};

/// 生产代码中可能出现诊断键的源文件。
const SOURCES: [&str; 2] = [
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/theme_import/diagnostic.rs"
    )),
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/native_window/preferences/appearance.rs"
    )),
];

/// 带占位符的诊断键及其占位符集合。
///
/// 其余诊断键都不带占位符，必须能被 `t()` 直接读出。
const INTERPOLATED_KEYS: [(&str, &[&str]); 7] = [
    ("theme.diagnostic.entry", &["status", "subject"]),
    ("theme.diagnostic.field", &["file"]),
    ("theme.diagnostic.fix", &["action"]),
    ("theme.diagnostic.pointer", &["value"]),
    ("theme.diagnostic.resource", &["value"]),
    ("theme.diagnostic.syntax", &["column", "line"]),
    ("theme.installed_failed", &["count"]),
];

/// 从源码里取出所有形如 `"theme.diagnostic…"`、`"theme.installed…"` 的字符串字面量。
fn source_keys() -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for source in SOURCES {
        let mut rest = source;
        while let Some(start) = rest.find('"') {
            rest = &rest[start + 1..];
            let Some(end) = rest.find('"') else {
                break;
            };
            let literal = &rest[..end];
            rest = &rest[end + 1..];
            if literal.starts_with("theme.diagnostic") || literal.starts_with("theme.installed_") {
                keys.insert(String::from(literal));
            }
        }
    }
    keys
}

#[test]
fn diagnostic_keys_resolve_in_both_catalogs() {
    let found = source_keys();
    assert!(
        found.len() >= 40,
        "诊断键扫描结果过少，可能漏读源文件：{found:?}"
    );
    for locale in [Locale::ZhCn, Locale::En] {
        let translator = Translator::embedded(locale);
        assert!(
            translator.is_ok(),
            "catalog must be embedded for {locale:?}"
        );
        let Ok(translator) = translator else {
            continue;
        };
        for key in &found {
            if INTERPOLATED_KEYS.iter().any(|(name, _)| name == key) {
                continue;
            }
            let translated = translator.t(key);
            assert!(
                matches!(translated, Ok(value) if !value.trim().is_empty()),
                "missing or empty {key} in {locale:?}"
            );
        }
        for (key, names) in INTERPOLATED_KEYS {
            assert!(found.contains(key), "带占位符的诊断键未在源码中出现：{key}");
            let arguments: Vec<(&str, &str)> = names.iter().map(|name| (*name, "x")).collect();
            let translated = translator.t_with(key, &arguments);
            assert!(
                matches!(translated, Ok(value) if value.contains('x') && !value.contains('{')),
                "missing interpolation for {key} in {locale:?}"
            );
            assert!(
                translator.t_with(key, &[]).is_err(),
                "{key} must require its placeholders in {locale:?}"
            );
        }
    }
}
