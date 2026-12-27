//! 工具栏与菜单的共用动作、分组、宽度收纳、命令目标和拒绝路径。
use super::*;
use crate::native_window::editable_input::tests::session;
use aline_app_core::{Locale, Translator};
use aline_buffer::HistoryBudget;

#[test]
fn overflow_keeps_every_format_and_insert_action_once() -> Result<(), Box<dyn std::error::Error>> {
    let overflow = entries(MenuKind::More, false);
    // 宽窗链接兼有行内按钮与插入菜单入口，收纳后只保留一个入口。
    let mut expected = vec![Entry::Table, Entry::Image];
    expected.extend(FormatAction::ALL.iter().copied().map(Entry::Format));
    assert!(entries(MenuKind::Insert, false).contains(&Entry::Format(FormatAction::Link)));
    assert_eq!(overflow.len(), expected.len());
    for action in expected {
        assert_eq!(overflow.iter().filter(|item| **item == action).count(), 1);
    }
    assert_eq!(INLINE.len(), 5);
    assert!(compact(420.0));
    assert!(!compact(960.0));
    for locale in [Locale::ZhCn, Locale::En] {
        let catalog = Translator::embedded(locale)?;
        for item in overflow
            .iter()
            .chain(entries(MenuKind::Export, false).iter())
        {
            assert!(!catalog.t(item.key())?.is_empty());
        }
        for key in [
            "toolbar.more",
            "toolbar.paragraph",
            "toolbar.insert",
            "toolbar.image",
            "toolbar.table",
        ] {
            assert!(!catalog.t(key)?.is_empty());
        }
    }
    Ok(())
}

#[test]
fn toolbar_gates_preview_empty_readonly_composition_and_exports() {
    assert_eq!(edit_reason(true, None, false), Some("toolbar.image"));
    assert_eq!(edit_reason(false, None, false), Some("find.no_document"));
    assert_eq!(
        edit_reason(false, Some((false, false)), false),
        Some("find.readonly")
    );
    assert_eq!(
        edit_reason(false, Some((true, true)), false),
        Some("document.composition_pending")
    );
    assert_eq!(
        edit_reason(false, Some((true, false)), true),
        Some("document.edit_refused")
    );
    assert!(edit_reason(false, Some((true, false)), false).is_none());
    assert!(
        entries(MenuKind::More, false)
            .iter()
            .all(|item| !matches!(item, Entry::Export(_)))
    );
    assert!(
        entries(MenuKind::More, true)
            .iter()
            .any(|item| matches!(item, Entry::Export(_)))
    );
}

#[test]
fn menu_target_requires_same_document_selection_version_and_mode()
-> Result<(), Box<dyn std::error::Error>> {
    let mut host = session("中文正文", HistoryBudget::new(8, 4096), EditorMode::Visual)?;
    let document = host.document_mut().ok_or("缺少文档")?;
    let target = Target::new(TabId::from_value(1), document);
    let mut changed = target.clone();
    changed.tab = TabId::from_value(2);
    assert_ne!(target, changed);
    changed = target.clone();
    changed.selection = SelectionSpec::new(0, 6);
    assert_ne!(target, changed);
    changed = target.clone();
    changed.version = changed.version.next_draft()?;
    assert_ne!(target, changed);
    changed = target.clone();
    changed.document = DocumentId::new();
    assert_ne!(target, changed);
    changed = target.clone();
    changed.mode = EditorMode::Source;
    assert_ne!(target, changed);
    Ok(())
}

#[test]
fn source_mode_keeps_link_dialog_but_disables_visual_only_inline_actions() {
    for (action, _) in INLINE {
        assert!(action.mode_refusal(EditorMode::Visual).is_none());
        assert_eq!(
            action.mode_refusal(EditorMode::Source).is_none(),
            action == FormatAction::Link
        );
    }
}

#[test]
fn new_document_and_appearance_keep_bilingual_labels_and_switch_targets()
-> Result<(), Box<dyn std::error::Error>> {
    let (dark, moon) = appearance_button(ThemeMode::Light);
    let (light, sun) = appearance_button(ThemeMode::Dark);
    assert_eq!(dark.key(), "settings.dark");
    assert_eq!(light.key(), "settings.light");
    assert_eq!(appearance_button(ThemeMode::Sepia).0.key(), dark.key());
    assert_ne!(moon, sun);
    for locale in [Locale::ZhCn, Locale::En] {
        let catalog = Translator::embedded(locale)?;
        for button in [Button::NewDocument, dark, light] {
            assert!(!catalog.t(button.key())?.is_empty());
        }
    }
    Ok(())
}
