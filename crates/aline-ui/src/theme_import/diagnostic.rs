//! 主题导入与刷新的可读诊断。
//!
//! 诊断只保留包内相对路径、JSON Pointer、失败类别与修复动作，
//! 不保存资源内容、配置值或宿主绝对路径。

use aline_app_core::theme::{ThemeError, ThemeErrorKind};
use aline_plugin::theme_archive::ThemeArchiveError;

use super::ThemeImportError;

/// 诊断类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeDiagnosticCategory {
    /// 压缩包结构。
    Archive,
    /// 主题配置字段。
    Configuration,
    /// 资源集合。
    Resources,
    /// 预览图。
    Preview,
    /// 字体。
    Font,
    /// 资源限额。
    Budget,
    /// 操作已取消。
    Cancelled,
    /// 未结算的安装。
    Pending,
    /// 读取期间发生变化。
    Changed,
    /// 磁盘读取。
    Disk,
    /// 残留的隐藏条目清理。
    Cleanup,
}

impl ThemeDiagnosticCategory {
    /// 类别在双语目录中的键。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Archive => "theme.diagnostic.category_archive",
            Self::Configuration => "theme.diagnostic.category_configuration",
            Self::Resources => "theme.diagnostic.category_resources",
            Self::Preview => "theme.diagnostic.category_preview",
            Self::Font => "theme.diagnostic.category_font",
            Self::Budget => "theme.diagnostic.category_budget",
            Self::Cancelled => "theme.diagnostic.category_cancelled",
            Self::Pending => "theme.diagnostic.category_pending",
            Self::Changed => "theme.diagnostic.category_changed",
            Self::Disk => "theme.diagnostic.category_disk",
            Self::Cleanup => "theme.diagnostic.category_cleanup",
        }
    }

    /// 只读条目的状态标签：区分损坏、隔离、待准备字体与暂时不可读。
    pub const fn status_key(self) -> &'static str {
        match self {
            Self::Pending => "theme.diagnostic.status_quarantined",
            Self::Font => "theme.diagnostic.status_font",
            Self::Changed | Self::Disk => "theme.diagnostic.status_unreadable",
            Self::Cleanup => "theme.diagnostic.status_cleanup",
            _ => "theme.diagnostic.status_damaged",
        }
    }
}

/// 一条面向用户的主题诊断。
///
/// 字段错误给出包内固定文件名与 JSON Pointer；资源错误给出包内相对路径。
/// 语法错误另附行列号。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThemeDiagnostic {
    /// 失败类别。
    pub category: ThemeDiagnosticCategory,
    /// 出错文件；字段错误给出包内固定文件名。
    pub file: Option<&'static str>,
    /// 定位信息：字段错误是 JSON Pointer，资源错误是包内相对路径。
    pub location: Option<String>,
    /// 预期与实际的说明键。
    pub fact_key: &'static str,
    /// JSON 语法错误的行号（从 1 开始）与字节列号。
    pub syntax: Option<(usize, usize)>,
    /// 可采取的修复动作的键。
    pub fix_key: &'static str,
}

impl ThemeDiagnostic {
    /// 由包内字段错误构造诊断。
    ///
    /// `ThemeError` 已带文件、JSON Pointer 与失败类别，这里不丢弃任何一项。
    pub fn from_theme_error(error: &ThemeError) -> Self {
        let (category, fact_key, fix_key) = match error.kind() {
            ThemeErrorKind::JsonSyntax { .. } => (
                ThemeDiagnosticCategory::Configuration,
                "theme.diagnostic.fact_json_syntax",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::DuplicateKey => (
                ThemeDiagnosticCategory::Configuration,
                "theme.diagnostic.fact_duplicate_key",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::MissingField => (
                ThemeDiagnosticCategory::Configuration,
                "theme.diagnostic.fact_missing_field",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::UnsupportedField => (
                ThemeDiagnosticCategory::Configuration,
                "theme.diagnostic.fact_unsupported_field",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::UnsupportedSchema => (
                ThemeDiagnosticCategory::Configuration,
                "theme.diagnostic.fact_unsupported_schema",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::InvalidType => (
                ThemeDiagnosticCategory::Configuration,
                "theme.diagnostic.fact_invalid_type",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::UnsupportedValue => (
                ThemeDiagnosticCategory::Configuration,
                "theme.diagnostic.fact_unsupported_value",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::ResourceLimit => (
                ThemeDiagnosticCategory::Budget,
                "theme.diagnostic.fact_resource_limit",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::UnsafePath => (
                ThemeDiagnosticCategory::Archive,
                "theme.diagnostic.fact_unsafe_path",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::InvalidResource => (
                ThemeDiagnosticCategory::Resources,
                "theme.diagnostic.fact_invalid_resource",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::DuplicateResource => (
                ThemeDiagnosticCategory::Resources,
                "theme.diagnostic.fact_duplicate_resource",
                "theme.diagnostic.fix_package",
            ),
            ThemeErrorKind::IdConflict => (
                ThemeDiagnosticCategory::Configuration,
                "theme.diagnostic.fact_id_conflict",
                "theme.diagnostic.fix_remove",
            ),
        };
        let syntax = match error.kind() {
            ThemeErrorKind::JsonSyntax { line, column } => Some((line, column)),
            _ => None,
        };
        Self {
            category,
            file: Some(error.file().filename()),
            location: located(error.pointer()),
            fact_key,
            syntax,
            fix_key,
        }
    }

    /// 由压缩包失败构造诊断。
    pub fn from_archive_error(error: &ThemeArchiveError) -> Self {
        let (category, fact_key, fix_key) = match error {
            ThemeArchiveError::InvalidArchive | ThemeArchiveError::UnsupportedEntry => (
                ThemeDiagnosticCategory::Archive,
                "theme.diagnostic.fact_archive",
                "theme.diagnostic.fix_package",
            ),
            ThemeArchiveError::UnsafePath => (
                ThemeDiagnosticCategory::Archive,
                "theme.diagnostic.fact_unsafe_path",
                "theme.diagnostic.fix_package",
            ),
            ThemeArchiveError::PathCollision => (
                ThemeDiagnosticCategory::Archive,
                "theme.diagnostic.fact_archive_collision",
                "theme.diagnostic.fix_package",
            ),
            ThemeArchiveError::InvalidRoot => (
                ThemeDiagnosticCategory::Archive,
                "theme.diagnostic.fact_archive_root",
                "theme.diagnostic.fix_package",
            ),
            ThemeArchiveError::Budget => (
                ThemeDiagnosticCategory::Budget,
                "theme.diagnostic.fact_budget",
                "theme.diagnostic.fix_package",
            ),
            ThemeArchiveError::Cancelled => (
                ThemeDiagnosticCategory::Cancelled,
                "theme.diagnostic.fact_cancelled",
                "theme.diagnostic.fix_none",
            ),
            ThemeArchiveError::TimedOut => (
                ThemeDiagnosticCategory::Budget,
                "theme.diagnostic.fact_budget",
                "theme.diagnostic.fix_package",
            ),
        };
        Self {
            category,
            file: None,
            location: None,
            fact_key,
            syntax: None,
            fix_key,
        }
    }

    /// 由导入失败构造诊断。
    pub fn from_import_error(error: &ThemeImportError) -> Self {
        match error {
            ThemeImportError::Archive(error) => Self::from_archive_error(error),
            ThemeImportError::Configuration(error) => Self::from_theme_error(error),
            ThemeImportError::Resources { path } => Self::resource(
                ThemeDiagnosticCategory::Resources,
                path,
                "theme.diagnostic.fact_invalid_resource",
            ),
            ThemeImportError::Preview { path } => Self::resource(
                ThemeDiagnosticCategory::Preview,
                path,
                "theme.diagnostic.fact_preview",
            ),
            ThemeImportError::Font { path } => Self::resource(
                ThemeDiagnosticCategory::Font,
                path,
                "theme.diagnostic.fact_font",
            ),
            ThemeImportError::Budget => Self::plain(
                ThemeDiagnosticCategory::Budget,
                "theme.diagnostic.fact_budget",
                "theme.diagnostic.fix_package",
            ),
            ThemeImportError::Cancelled => Self::plain(
                ThemeDiagnosticCategory::Cancelled,
                "theme.diagnostic.fact_cancelled",
                "theme.diagnostic.fix_none",
            ),
        }
    }

    /// 由磁盘扫描失败构造诊断。
    #[cfg(target_os = "macos")]
    pub fn from_discovery_error(error: &super::ThemeDiscoveryError) -> Self {
        use super::ThemeDiscoveryError;
        match error {
            ThemeDiscoveryError::Pending => Self::plain(
                ThemeDiagnosticCategory::Pending,
                "theme.diagnostic.fact_pending",
                "theme.diagnostic.fix_wait",
            ),
            ThemeDiscoveryError::Changed => Self::plain(
                ThemeDiagnosticCategory::Changed,
                "theme.diagnostic.fact_changed",
                "theme.diagnostic.fix_retry",
            ),
            ThemeDiscoveryError::Disk(_) => Self::plain(
                ThemeDiagnosticCategory::Disk,
                "theme.diagnostic.fact_disk",
                "theme.diagnostic.fix_retry",
            ),
            ThemeDiscoveryError::Invalid(error) => Self::from_import_error(error),
        }
    }

    /// 由扫描出的目录状态构造诊断；已可用的条目没有诊断。
    #[cfg(target_os = "macos")]
    pub fn from_directory_status(status: &super::ThemeDirectoryStatus) -> Option<Self> {
        use super::ThemeDirectoryStatus;
        match status {
            ThemeDirectoryStatus::Available(_) => None,
            ThemeDirectoryStatus::FontPreparationRequired(_) => Some(Self::plain(
                ThemeDiagnosticCategory::Font,
                "theme.diagnostic.fact_font_pending",
                "theme.diagnostic.fix_font",
            )),
            ThemeDirectoryStatus::Quarantined => Some(Self::plain(
                ThemeDiagnosticCategory::Pending,
                "theme.diagnostic.fact_quarantined",
                "theme.diagnostic.fix_quarantined",
            )),
            ThemeDirectoryStatus::CleanupFailed => Some(Self::plain(
                ThemeDiagnosticCategory::Cleanup,
                "theme.diagnostic.fact_cleanup",
                "theme.diagnostic.fix_cleanup",
            )),
            ThemeDirectoryStatus::Rejected(error) => Some(Self::from_discovery_error(error)),
        }
    }

    /// 资源类失败的诊断；`path` 是包内相对路径。
    pub fn resource(category: ThemeDiagnosticCategory, path: &str, fact_key: &'static str) -> Self {
        Self {
            category,
            file: None,
            location: located(path),
            fact_key,
            syntax: None,
            fix_key: "theme.diagnostic.fix_package",
        }
    }

    /// 没有具体位置的诊断。
    pub fn plain(
        category: ThemeDiagnosticCategory,
        fact_key: &'static str,
        fix_key: &'static str,
    ) -> Self {
        Self {
            category,
            file: None,
            location: None,
            fact_key,
            syntax: None,
            fix_key,
        }
    }
}

/// 空路径表示位置不可用；顶层 JSON Pointer 也按无定位处理。
fn located(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use aline_app_core::theme::{ThemeDocuments, ThemeError, ThemeOrigin, ThemePackage};

    use super::*;

    fn parse_error(manifest: &str) -> Result<ThemeError, &'static str> {
        match ThemePackage::parse(
            ThemeDocuments {
                manifest: manifest.as_bytes(),
                markdown: b"{}",
                application: b"{}",
                highlight: b"{}",
            },
            ThemeOrigin::Installed,
        ) {
            Ok(_) => Err("主题包未按预期失败"),
            Err(error) => Ok(error),
        }
    }

    #[test]
    fn field_errors_keep_file_pointer_and_syntax_position() -> Result<(), &'static str> {
        let error = parse_error(r#"{"schemaVersion":1,"id":"x","name":"x","version":"1.0.0"}"#)?;
        let diagnostic = ThemeDiagnostic::from_theme_error(&error);
        assert_eq!(diagnostic.file, Some("theme.json"));
        assert_eq!(diagnostic.category, ThemeDiagnosticCategory::Configuration);
        assert_eq!(diagnostic.fact_key, "theme.diagnostic.fact_missing_field");
        // 缺失字段没有行列信息。
        assert_eq!(diagnostic.syntax, None);
        Ok(())
    }

    #[test]
    fn json_syntax_errors_report_line_and_column() -> Result<(), &'static str> {
        let error = parse_error("{")?;
        let diagnostic = ThemeDiagnostic::from_theme_error(&error);
        assert_eq!(diagnostic.fact_key, "theme.diagnostic.fact_json_syntax");
        let (line, column) = diagnostic.syntax.ok_or("语法错误须给出行列")?;
        assert!(line >= 1);
        assert!(column >= 1);
        Ok(())
    }

    #[test]
    fn resource_errors_keep_the_package_relative_path() {
        let error = ThemeImportError::Resources {
            path: String::from("previews/dark.png"),
        };
        let diagnostic = ThemeDiagnostic::from_import_error(&error);
        assert_eq!(diagnostic.category, ThemeDiagnosticCategory::Resources);
        assert_eq!(
            diagnostic.location.as_deref(),
            Some("previews/dark.png"),
            "资源错误须给出包内相对路径"
        );
        assert_eq!(diagnostic.file, None);
    }

    #[test]
    fn archive_failures_keep_their_own_category() {
        let diagnostic = ThemeDiagnostic::from_import_error(&ThemeImportError::Archive(
            ThemeArchiveError::PathCollision,
        ));
        assert_eq!(diagnostic.category, ThemeDiagnosticCategory::Archive);
        assert_eq!(
            diagnostic.fact_key,
            "theme.diagnostic.fact_archive_collision"
        );
        let budget = ThemeDiagnostic::from_import_error(&ThemeImportError::Archive(
            ThemeArchiveError::Budget,
        ));
        assert_eq!(budget.category, ThemeDiagnosticCategory::Budget);
    }

    #[test]
    fn budget_and_cancellation_have_their_own_facts() {
        assert_eq!(
            ThemeDiagnostic::from_import_error(&ThemeImportError::Budget).fact_key,
            "theme.diagnostic.fact_budget"
        );
        assert_eq!(
            ThemeDiagnostic::from_import_error(&ThemeImportError::Cancelled).category,
            ThemeDiagnosticCategory::Cancelled
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cleanup_failure_has_its_own_category() -> Result<(), &'static str> {
        let diagnostic = ThemeDiagnostic::from_directory_status(
            &super::super::ThemeDirectoryStatus::CleanupFailed,
        )
        .ok_or("清理失败应有独立诊断")?;
        assert_eq!(diagnostic.category, ThemeDiagnosticCategory::Cleanup);
        assert_eq!(diagnostic.fact_key, "theme.diagnostic.fact_cleanup");
        assert_eq!(diagnostic.fix_key, "theme.diagnostic.fix_cleanup");
        assert_eq!(
            diagnostic.category.status_key(),
            "theme.diagnostic.status_cleanup"
        );
        Ok(())
    }
}
