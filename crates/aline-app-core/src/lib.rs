//! 显式配置与 catalog 的纯模型，不持有 GPUI 或全局语言状态。

mod i18n;
mod settings;

pub mod theme;

pub use i18n::{CatalogError, Locale, Translator};
pub use settings::{
    AppearanceMode, AppearanceOverrides, DEFAULT_LARGE_DOCUMENT_SOURCE_THRESHOLD_BYTES,
    DiagramColor, DiagramOverrides, EditorOverrides, EffectiveAppearance, EffectiveEditor,
    EffectiveGeneral, EffectiveHighlight, EffectiveImages, EffectivePlugins, EffectiveSettings,
    ExportMargins, ExportOrientation, ExportOverrides, ExportPaper, FormulaBackground,
    FormulaOverrides, GeneralOverrides, HighlightModeChoice, HighlightOverrides,
    HighlightThemeChoice, ImageOverrides, InstalledThemeSelection, LARGE_SOURCE_REASON_KEY,
    LanguagePreference, PluginOverrides, Section, Settings, SettingsField, SettingsIssue,
    SettingsIssueReason, SettingsLoad, ThemeFamily, WordCode, WordTypography,
};
