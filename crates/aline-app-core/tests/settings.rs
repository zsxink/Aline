//! 全局设置模型：PRD §5.13 默认值、损坏/旧值回退、分区重置与双语诊断键。

use aline_app_core::{
    AppearanceMode, CatalogError, DEFAULT_LARGE_DOCUMENT_SOURCE_THRESHOLD_BYTES, EditorOverrides,
    EffectiveHighlight, EffectiveSettings, HighlightModeChoice, HighlightOverrides,
    HighlightThemeChoice, InstalledThemeSelection, LARGE_SOURCE_REASON_KEY, LanguagePreference,
    Locale, PluginOverrides, Section, Settings, SettingsField, SettingsIssue, SettingsIssueReason,
    ThemeFamily, Translator,
    theme::{is_font_size, is_line_height},
};

const FULL_OVERRIDES: &str = r#"
[general]
language = "zh-CN"
autosave = false

[appearance]
theme = "vue"
mode = "sepia"

[editor]
body_wrap = false
source_wrap = false
code_wrap = true
large_document_source_threshold_bytes = 8388608

[images]
directory = "./assets images"

[plugins]
mermaid = false
export = false

[highlight]
code_theme = "feishu"
code_mode = "dark"
"#;

#[test]
fn defaults_follow_frozen_product_values() {
    let settings = Settings::default();
    let effective = settings.effective();
    assert_eq!(effective, EffectiveSettings::default());
    assert_eq!(effective.general.language, LanguagePreference::FollowSystem);
    assert!(effective.general.autosave);
    assert_eq!(effective.appearance.theme, ThemeFamily::Aline);
    assert_eq!(effective.appearance.mode, AppearanceMode::FollowSystem);
    assert!(effective.editor.body_wrap);
    assert!(effective.editor.source_wrap);
    assert!(!effective.editor.code_wrap);
    assert_eq!(
        effective.editor.large_document_source_threshold_bytes,
        4 * 1024 * 1024
    );
    assert_eq!(
        effective.editor.large_document_source_threshold_bytes,
        DEFAULT_LARGE_DOCUMENT_SOURCE_THRESHOLD_BYTES
    );
    assert_eq!(effective.images.directory, "./assets");
    assert!(effective.plugins.mermaid);
    assert!(effective.plugins.table);
    assert!(effective.plugins.export);
    assert!(effective.plugins.math);
    assert!(effective.plugins.highlight);
    assert!(effective.plugins.image_preview);
    assert_eq!(LARGE_SOURCE_REASON_KEY, "reading.large_source");
    for section in Section::ALL {
        for field in section.fields() {
            assert!(!settings.is_overridden(*field), "{field:?}");
            assert_eq!(field.section(), section);
        }
    }
    assert_eq!(settings.to_toml_string(), "");
}

#[test]
fn explicit_family_survives_default_change_and_reset_restores_aline() {
    for family in [
        ThemeFamily::GitHub,
        ThemeFamily::Notion,
        ThemeFamily::Vue,
        ThemeFamily::Feishu,
        ThemeFamily::Aline,
    ] {
        let token = family.token();
        let source =
            format!("[appearance]\ntheme = \"{token}\"\n[highlight]\ncode_theme = \"{token}\"\n");
        let mut settings = Settings::load(&source).settings;
        assert_eq!(settings.effective().appearance.theme, family);
        assert_eq!(
            settings.effective().highlight.code_theme,
            HighlightThemeChoice::Fixed(family)
        );
        assert_eq!(
            Settings::load(&settings.to_toml_string()).settings,
            settings
        );
        settings.reset_section(Section::Appearance);
        assert_eq!(settings.effective().appearance.theme, ThemeFamily::Aline);
        assert_eq!(
            settings.effective().highlight.code_theme,
            HighlightThemeChoice::Fixed(family)
        );
    }
}

#[test]
fn family_switch_preserves_mode_and_manual_mode_leaves_follow()
-> Result<(), Box<dyn std::error::Error>> {
    let mut settings = Settings::default();
    assert_eq!(
        settings.effective().appearance.mode,
        AppearanceMode::FollowSystem
    );

    // 显式选择模式后离开“随系统”。
    settings.select_appearance_mode(AppearanceMode::Sepia);
    assert!(settings.is_overridden(SettingsField::Mode));
    assert_eq!(settings.effective().appearance.mode, AppearanceMode::Sepia);

    // 切换内置家族只改家族，不改变已选模式。
    settings.select_theme_family(ThemeFamily::Vue);
    assert_eq!(settings.effective().appearance.theme, ThemeFamily::Vue);
    assert_eq!(settings.effective().appearance.mode, AppearanceMode::Sepia);

    // 选择已安装主题同样不改变模式。
    let installed = InstalledThemeSelection::restore(String::from("custom-theme"), false)
        .ok_or("测试主题 ID 应有效")?;
    settings.select_installed_theme(installed);
    assert!(settings.is_overridden(SettingsField::AppearanceInstalledTheme));
    assert_eq!(settings.effective().appearance.mode, AppearanceMode::Sepia);

    // 回到随系统后再换家族，仍保持随系统。
    settings.select_appearance_mode(AppearanceMode::FollowSystem);
    settings.select_theme_family(ThemeFamily::Feishu);
    assert_eq!(settings.effective().appearance.theme, ThemeFamily::Feishu);
    assert_eq!(
        settings.effective().appearance.mode,
        AppearanceMode::FollowSystem
    );
    Ok(())
}

#[test]
fn highlight_section_is_the_last_plugin_specific_section() {
    assert_eq!(
        Section::ALL,
        [
            Section::General,
            Section::Appearance,
            Section::Editor,
            Section::Images,
            Section::Plugins,
            Section::Diagram,
            Section::Export,
            Section::Formula,
            Section::Highlight,
        ]
    );
    assert_eq!(Section::Highlight.name(), "highlight");
    assert_eq!(
        Section::Highlight.fields(),
        [
            SettingsField::HighlightCodeTheme,
            SettingsField::HighlightInstalledTheme,
            SettingsField::HighlightCodeMode
        ]
    );
    assert_eq!(SettingsField::HighlightCodeTheme.key(), "code_theme");
    assert_eq!(SettingsField::HighlightCodeMode.key(), "code_mode");
    assert_eq!(
        SettingsField::HighlightCodeTheme.section(),
        Section::Highlight
    );
    assert_eq!(
        SettingsField::HighlightCodeMode.section(),
        Section::Highlight
    );
}

#[test]
fn highlight_choices_default_to_follow_app_and_resolve_against_current_appearance() {
    let effective = Settings::default().effective();
    assert_eq!(effective.highlight, EffectiveHighlight::default());
    assert_eq!(
        effective.highlight.code_theme,
        HighlightThemeChoice::FollowApp
    );
    assert_eq!(
        effective.highlight.code_mode,
        HighlightModeChoice::FollowApp
    );
    assert_eq!(
        effective.highlight.resolve_theme(ThemeFamily::Vue),
        ThemeFamily::Vue
    );
    assert_eq!(
        effective.highlight.resolve_mode(AppearanceMode::Dark),
        AppearanceMode::Dark
    );
}

#[test]
fn fixed_highlight_dimensions_ignore_later_app_appearance_changes()
-> Result<(), Box<dyn std::error::Error>> {
    let load = Settings::load("[highlight]\ncode_theme = \"notion\"\ncode_mode = \"sepia\"\n");
    assert!(load.issues.is_empty(), "{:?}", load.issues);
    assert!(
        load.settings
            .is_overridden(SettingsField::HighlightCodeTheme)
    );
    assert!(
        load.settings
            .is_overridden(SettingsField::HighlightCodeMode)
    );
    assert_eq!(
        load.settings.highlight.code_theme,
        Some(HighlightThemeChoice::Fixed(ThemeFamily::Notion))
    );
    assert_eq!(
        load.settings.highlight.code_mode,
        Some(HighlightModeChoice::Sepia)
    );
    let effective = load.settings.effective();
    assert_eq!(
        effective.highlight.resolve_theme(ThemeFamily::Vue),
        ThemeFamily::Notion
    );
    assert_eq!(
        effective.highlight.resolve_mode(AppearanceMode::Light),
        AppearanceMode::Sepia
    );
    Ok(())
}

#[test]
fn explicit_follow_app_tokens_are_recorded_as_overrides() -> Result<(), Box<dyn std::error::Error>>
{
    let load =
        Settings::load("[highlight]\ncode_theme = \"follow-app\"\ncode_mode = \"follow-app\"\n");
    assert!(load.issues.is_empty(), "{:?}", load.issues);
    assert!(
        load.settings
            .is_overridden(SettingsField::HighlightCodeTheme)
    );
    assert!(
        load.settings
            .is_overridden(SettingsField::HighlightCodeMode)
    );
    assert_eq!(
        load.settings.highlight.code_theme,
        Some(HighlightThemeChoice::FollowApp)
    );
    assert_eq!(
        load.settings.highlight.code_mode,
        Some(HighlightModeChoice::FollowApp)
    );
    assert_eq!(
        load.settings.to_toml_string(),
        "[highlight]\ncode_theme = \"follow-app\"\ncode_mode = \"follow-app\"\n"
    );
    Ok(())
}

#[test]
fn invalid_highlight_values_fall_back_per_field() {
    let load = Settings::load("[highlight]\ncode_theme = \"system\"\ncode_mode = \"auto\"\n");
    assert_eq!(load.settings, Settings::default());
    assert_eq!(
        load.issues,
        vec![
            SettingsIssue {
                field: Some(SettingsField::HighlightCodeTheme),
                reason: SettingsIssueReason::InvalidValue,
            },
            SettingsIssue {
                field: Some(SettingsField::HighlightCodeMode),
                reason: SettingsIssueReason::InvalidValue,
            },
        ]
    );
    let typed = Settings::load("[highlight]\ncode_theme = 1\n");
    assert_eq!(
        typed.issues,
        vec![SettingsIssue {
            field: Some(SettingsField::HighlightCodeTheme),
            reason: SettingsIssueReason::InvalidValue,
        }]
    );
}

#[test]
fn wrong_highlight_section_shape_reports_each_field() {
    let load = Settings::load("highlight = 1\n");
    assert_eq!(load.settings, Settings::default());
    assert_eq!(
        load.issues,
        vec![
            SettingsIssue {
                field: Some(SettingsField::HighlightCodeTheme),
                reason: SettingsIssueReason::InvalidValue,
            },
            SettingsIssue {
                field: Some(SettingsField::HighlightInstalledTheme),
                reason: SettingsIssueReason::InvalidValue,
            },
            SettingsIssue {
                field: Some(SettingsField::HighlightCodeMode),
                reason: SettingsIssueReason::InvalidValue,
            },
        ]
    );
}

#[test]
fn explicit_overrides_resolve_and_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    let load = Settings::load(FULL_OVERRIDES);
    assert!(load.issues.is_empty(), "{:?}", load.issues);
    let effective = load.settings.effective();
    assert_eq!(effective.general.language, LanguagePreference::ZhCn);
    assert!(!effective.general.autosave);
    assert_eq!(effective.appearance.theme, ThemeFamily::Vue);
    assert_eq!(effective.appearance.mode, AppearanceMode::Sepia);
    assert!(!effective.editor.body_wrap);
    assert!(!effective.editor.source_wrap);
    assert!(effective.editor.code_wrap);
    assert_eq!(
        effective.editor.large_document_source_threshold_bytes,
        8 * 1024 * 1024
    );
    assert_eq!(effective.images.directory, "./assets images");
    assert!(!effective.plugins.mermaid);
    assert!(!effective.plugins.export);
    assert!(effective.plugins.table);
    assert_eq!(
        effective.highlight.code_theme,
        HighlightThemeChoice::Fixed(ThemeFamily::Feishu)
    );
    assert_eq!(effective.highlight.code_mode, HighlightModeChoice::Dark);
    assert_eq!(
        effective
            .highlight
            .resolve_theme(effective.appearance.theme),
        ThemeFamily::Feishu
    );
    assert_eq!(
        effective.highlight.resolve_mode(effective.appearance.mode),
        AppearanceMode::Dark
    );
    let written = load.settings.to_toml_string();
    let reloaded = Settings::load(&written);
    assert!(reloaded.issues.is_empty(), "{:?}", reloaded.issues);
    assert_eq!(reloaded.settings, load.settings);
    Ok(())
}

#[test]
fn corrupted_document_is_unreadable_but_startup_stays_usable() {
    let load = Settings::load("[general\nlanguage = \"en\"\n");
    assert_eq!(load.settings, Settings::default());
    assert_eq!(
        load.issues,
        vec![SettingsIssue {
            field: None,
            reason: SettingsIssueReason::Unreadable,
        }]
    );
    assert_eq!(load.settings.effective(), EffectiveSettings::default());
}

#[test]
fn wrong_section_shape_reports_each_field_and_keeps_defaults() {
    let load = Settings::load("general = 1\n");
    assert_eq!(load.settings, Settings::default());
    assert_eq!(
        load.issues,
        vec![
            SettingsIssue {
                field: Some(SettingsField::Language),
                reason: SettingsIssueReason::InvalidValue,
            },
            SettingsIssue {
                field: Some(SettingsField::Autosave),
                reason: SettingsIssueReason::InvalidValue,
            },
        ]
    );
}

#[test]
fn invalid_and_old_values_fall_back_per_field_without_blocking_startup() {
    let source = r#"
[general]
language = "zh_CN"
autosave = false
legacy_theme = "solarized"

[appearance]
mode = "auto"
theme = "notion"

[editor]
large_document_source_threshold_bytes = -1
"#;
    let load = Settings::load(source);
    assert_eq!(load.settings.general.language, None);
    assert_eq!(load.settings.general.autosave, Some(false));
    assert_eq!(load.settings.appearance.mode, None);
    assert_eq!(load.settings.appearance.theme, Some(ThemeFamily::Notion));
    assert_eq!(
        load.settings.editor.large_document_source_threshold_bytes,
        None
    );
    assert_eq!(
        load.issues,
        vec![
            SettingsIssue {
                field: Some(SettingsField::Language),
                reason: SettingsIssueReason::InvalidValue,
            },
            SettingsIssue {
                field: Some(SettingsField::Mode),
                reason: SettingsIssueReason::InvalidValue,
            },
            SettingsIssue {
                field: Some(SettingsField::LargeDocumentSourceThreshold),
                reason: SettingsIssueReason::InvalidValue,
            },
        ]
    );
    let effective = load.settings.effective();
    assert_eq!(effective.general.language, LanguagePreference::FollowSystem);
    assert_eq!(effective.appearance.mode, AppearanceMode::FollowSystem);
    assert_eq!(effective.appearance.theme, ThemeFamily::Notion);
    assert_eq!(
        effective.editor.large_document_source_threshold_bytes,
        DEFAULT_LARGE_DOCUMENT_SOURCE_THRESHOLD_BYTES
    );
}

#[test]
fn section_reset_clears_only_that_section() {
    let mut settings = Settings::load(FULL_OVERRIDES).settings;
    settings.reset_section(Section::Editor);
    assert_eq!(settings.editor, EditorOverrides::default());
    assert_eq!(settings.general.language, Some(LanguagePreference::ZhCn));
    assert_eq!(settings.appearance.theme, Some(ThemeFamily::Vue));
    assert_eq!(
        settings.images.directory.as_deref(),
        Some("./assets images")
    );
    assert_eq!(settings.plugins.mermaid, Some(false));
    let effective = settings.effective();
    assert_eq!(
        effective.editor.large_document_source_threshold_bytes,
        DEFAULT_LARGE_DOCUMENT_SOURCE_THRESHOLD_BYTES
    );
    assert!(effective.editor.body_wrap);
    assert!(!effective.general.autosave);
    settings.reset_section(Section::Plugins);
    assert_eq!(settings.plugins, PluginOverrides::default());
    assert_eq!(settings.general.language, Some(LanguagePreference::ZhCn));
    assert_eq!(
        settings.highlight.code_theme,
        Some(HighlightThemeChoice::Fixed(ThemeFamily::Feishu))
    );
    settings.reset_section(Section::Highlight);
    assert_eq!(settings.highlight, HighlightOverrides::default());
    assert_eq!(settings.general.language, Some(LanguagePreference::ZhCn));
    settings.reset_section(Section::General);
    settings.reset_section(Section::Appearance);
    settings.reset_section(Section::Images);
    assert_eq!(settings, Settings::default());
}

#[test]
fn large_document_threshold_is_configurable_and_keeps_reason_key() {
    let load = Settings::load("[editor]\nlarge_document_source_threshold_bytes = 1048576\n");
    assert!(load.issues.is_empty(), "{:?}", load.issues);
    assert_eq!(
        load.settings
            .effective()
            .editor
            .large_document_source_threshold_bytes,
        1024 * 1024
    );
    let zero = Settings::load("[editor]\nlarge_document_source_threshold_bytes = 0\n");
    assert!(zero.issues.is_empty(), "{:?}", zero.issues);
    assert_eq!(
        zero.settings
            .effective()
            .editor
            .large_document_source_threshold_bytes,
        0
    );
    assert_eq!(LARGE_SOURCE_REASON_KEY, "reading.large_source");
}

#[test]
fn serialization_writes_only_explicit_overrides() {
    let mut settings = Settings::default();
    settings.plugins.export = Some(false);
    assert_eq!(settings.to_toml_string(), "[plugins]\nexport = false\n");
    settings.images.directory = Some(String::from("C:\\图 片\\\"assets\""));
    settings.highlight.code_theme = Some(HighlightThemeChoice::Fixed(ThemeFamily::Feishu));
    settings.highlight.code_mode = Some(HighlightModeChoice::Dark);
    let text = settings.to_toml_string();
    assert!(
        text.ends_with("[highlight]\ncode_theme = \"feishu\"\ncode_mode = \"dark\"\n"),
        "{text}"
    );
    let reloaded = Settings::load(&text);
    assert!(reloaded.issues.is_empty(), "{:?}", reloaded.issues);
    assert_eq!(reloaded.settings, settings);
}

#[test]
fn settings_issue_keys_are_bilingual_and_placeholders_interpolate()
-> Result<(), Box<dyn std::error::Error>> {
    for locale in [Locale::ZhCn, Locale::En] {
        let translator = Translator::embedded(locale)?;
        assert!(
            !translator
                .t(SettingsIssueReason::Unreadable.message_key())?
                .trim()
                .is_empty()
        );
        let key = SettingsIssueReason::InvalidValue.message_key();
        assert!(matches!(
            translator.t(key),
            Err(CatalogError::InterpolationMismatch(_))
        ));
        let label = match locale {
            Locale::ZhCn => "语言",
            Locale::En => "Language",
        };
        let rendered = translator.t_with(key, &[("field", label)])?;
        assert!(rendered.contains(label), "{locale:?}: {rendered}");
    }
    Ok(())
}

#[test]
fn typography_overrides_round_trip_and_only_appearance_reset_clears_them() {
    let mut settings = Settings::load(FULL_OVERRIDES).settings;
    settings.appearance.body_size = Some(19.5);
    settings.appearance.line_height = Some(1.65);
    let text = settings.to_toml_string();
    assert!(text.contains("body_size = 19.5"), "{text}");
    assert!(text.contains("line_height = 1.65"), "{text}");

    let reloaded = Settings::load(&text);
    assert!(reloaded.issues.is_empty(), "{:?}", reloaded.issues);
    assert_eq!(reloaded.settings.appearance.body_size, Some(19.5));
    assert_eq!(reloaded.settings.appearance.line_height, Some(1.65));
    let effective = reloaded.settings.effective();
    assert_eq!(effective.appearance.body_size, Some(19.5));
    assert_eq!(effective.appearance.line_height, Some(1.65));

    // 分区重置只清除外观分区：其它分区的显式覆盖保持不变。
    let mut settings = reloaded.settings;
    settings.reset_section(Section::Appearance);
    assert_eq!(settings.appearance.body_size, None);
    assert_eq!(settings.appearance.line_height, None);
    assert_eq!(settings.appearance.theme, None);
    assert_eq!(settings.general.language, Some(LanguagePreference::ZhCn));
    assert_eq!(settings.editor.body_wrap, Some(false));
    assert_eq!(settings.plugins.mermaid, Some(false));
    assert_eq!(
        settings.images.directory.as_deref(),
        Some("./assets images")
    );
    assert_eq!(settings.effective().appearance.body_size, None);
}

#[test]
fn integer_typography_values_are_read_as_numbers() {
    let load = Settings::load("[appearance]\nbody_size = 18\nline_height = 2\n");
    assert!(load.issues.is_empty(), "{:?}", load.issues);
    assert_eq!(load.settings.appearance.body_size, Some(18.0));
    assert_eq!(load.settings.appearance.line_height, Some(2.0));
}

#[test]
fn out_of_range_typography_falls_back_to_theme_and_reports_issue() {
    let load = Settings::load("[appearance]\nbody_size = 200.0\nline_height = 4.5\n");
    assert_eq!(load.issues.len(), 2, "{:?}", load.issues);
    assert!(load.issues.iter().any(|issue| {
        issue.field == Some(SettingsField::AppearanceBodySize)
            && issue.reason == SettingsIssueReason::InvalidValue
    }));
    assert!(load.issues.iter().any(|issue| {
        issue.field == Some(SettingsField::AppearanceLineHeight)
            && issue.reason == SettingsIssueReason::InvalidValue
    }));
    // 越界值不落到覆盖里：外观分区回到跟随主题。
    assert_eq!(load.settings.appearance.body_size, None);
    assert_eq!(load.settings.appearance.line_height, None);
    assert_eq!(load.settings.effective().appearance.body_size, None);
    assert_eq!(load.settings.effective().appearance.line_height, None);
}

#[test]
fn frozen_typography_ranges_accept_only_their_boundaries() {
    assert!(is_font_size(8.0) && is_font_size(96.0));
    assert!(!is_font_size(7.99) && !is_font_size(96.01));
    assert!(!is_font_size(f64::NAN) && !is_font_size(f64::INFINITY));
    assert!(is_line_height(1.0) && is_line_height(3.0));
    assert!(!is_line_height(0.99) && !is_line_height(3.01));
    assert!(!is_line_height(f64::NAN) && !is_line_height(f64::NEG_INFINITY));
}
