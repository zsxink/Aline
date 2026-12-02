//! 保留已安装主题的选择身份和失效记忆，由宿主解析该包是否可用。

use std::fmt::Write as _;

use toml::Table;

use crate::theme::valid_theme_id;

use super::{SettingsField, SettingsIssue, SettingsIssueReason};

/// 已安装主题的选择。删除或损坏后仍记住原身份，直到用户显式重选。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstalledThemeSelection {
    id: String,
    needs_reselection: bool,
}

impl InstalledThemeSelection {
    /// 恢复已保存的 ID 和失效状态。保留 ID 由宿主核验是否为可信内置副本。
    pub fn restore(id: String, needs_reselection: bool) -> Option<Self> {
        valid_theme_id(&id).then_some(Self {
            id,
            needs_reselection,
        })
    }

    /// 返回原选择，即使该包目前无法使用。
    pub fn id(&self) -> &str {
        &self.id
    }

    /// 此选择曾失效，重新出现后仍需用户明确应用。
    pub const fn needs_reselection(&self) -> bool {
        self.needs_reselection
    }

    /// 记录已确认的失效。恢复可用后继续保留此状态。
    pub fn require_reselection(&mut self) {
        self.needs_reselection = true;
    }
}

pub(super) fn load(
    table: &Table,
    field: SettingsField,
    issues: &mut Vec<SettingsIssue>,
) -> Option<InstalledThemeSelection> {
    let value = table.get(field.key())?;
    let parsed = value.as_table().and_then(|selection| {
        let id = selection.get("id")?.as_str()?;
        let needs_reselection = selection.get("needs_reselection")?.as_bool()?;
        InstalledThemeSelection::restore(id.to_owned(), needs_reselection)
    });
    if parsed.is_none() {
        issues.push(SettingsIssue {
            field: Some(field),
            reason: SettingsIssueReason::InvalidValue,
        });
    }
    parsed
}

pub(super) fn persist(
    block: &mut String,
    field: SettingsField,
    selection: Option<&InstalledThemeSelection>,
) {
    if let Some(selection) = selection {
        // 已校验的 ID 只含 ASCII 小写字母、数字和连字符。
        let _ = writeln!(
            block,
            "{} = {{ id = \"{}\", needs_reselection = {} }}",
            field.key(),
            selection.id(),
            selection.needs_reselection()
        );
    }
}
