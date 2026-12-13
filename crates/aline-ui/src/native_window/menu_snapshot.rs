//! 对照 GPUI 当前应用级菜单，不把某一窗口上次发布的状态当作全局状态。

use gpui::{Menu, MenuItem, OwnedMenu, OwnedMenuItem};

/// NSApp 还没有主窗口时允许首次安装；已建主窗口后忽略其它窗口的迟到刷新。
pub(super) fn is_publisher(owner: gpui::WindowId, active: Option<gpui::WindowId>) -> bool {
    active.is_none_or(|id| id == owner)
}

pub(super) fn same_bar(requested: &[Menu], installed: &[OwnedMenu]) -> bool {
    requested.len() == installed.len()
        && requested
            .iter()
            .zip(installed)
            .all(|(a, b)| same_menu(a, b))
}

fn same_menu(a: &Menu, b: &OwnedMenu) -> bool {
    a.name == b.name
        && a.disabled == b.disabled
        && a.items.len() == b.items.len()
        && a.items
            .iter()
            .zip(&b.items)
            .all(|(item, old)| match (item, old) {
                (MenuItem::Separator, OwnedMenuItem::Separator) => true,
                (MenuItem::Submenu(x), OwnedMenuItem::Submenu(y)) => same_menu(x, y),
                (MenuItem::SystemMenu(x), OwnedMenuItem::SystemMenu(y)) => {
                    x.name == y.name && x.menu_type == y.menu_type
                }
                (
                    MenuItem::Action {
                        name,
                        action,
                        os_action,
                        checked,
                        disabled,
                    },
                    OwnedMenuItem::Action {
                        name: old_name,
                        action: old_action,
                        os_action: old_os,
                        checked: old_checked,
                        disabled: old_disabled,
                    },
                ) => {
                    name.as_ref() == old_name.as_str()
                        && os_action == old_os
                        && checked == old_checked
                        && disabled == old_disabled
                        && action.partial_eq(old_action.as_ref())
                }
                _ => false,
            })
}

#[cfg(test)]
mod tests {
    use super::{is_publisher, same_bar};
    use crate::native_window::{Copy, Cut};
    use gpui::{Menu, MenuItem, OsAction, OwnedMenu, SystemMenuType, WindowId};

    #[derive(Clone, PartialEq, gpui::Action)]
    #[action(namespace = m6_menu_snapshot, no_json)]
    struct SelectChoice(u8);

    fn bar(choice: u8, checked: bool, disabled: bool) -> Vec<Menu> {
        vec![
            Menu::new("A").items([
                MenuItem::submenu(
                    Menu::new("B").items([MenuItem::action("C", SelectChoice(choice))
                        .disabled(disabled)
                        .checked(checked)]),
                ),
                MenuItem::separator(),
                MenuItem::os_action("D", Copy, OsAction::Copy),
                MenuItem::os_submenu("E", SystemMenuType::Services),
            ]),
        ]
    }

    fn owned(bar: Vec<Menu>) -> Vec<OwnedMenu> {
        bar.into_iter().map(Menu::owned).collect()
    }

    #[test]
    fn unchanged_menu_reuses_only_the_current_application_snapshot() {
        let a = owned(bar(1, false, false));
        let b = owned(bar(2, true, true));
        assert!(same_bar(&bar(1, false, false), &a));
        assert!(!same_bar(&bar(1, false, false), &b));
        assert!(same_bar(&bar(2, true, true), &b));
        assert!(!same_bar(&bar(2, true, true), &a));
        assert!(!same_bar(&bar(1, false, false), &[]));
    }

    #[test]
    fn action_payload_disabled_checked_and_platform_command_each_invalidate() {
        let a = owned(bar(1, false, false));
        assert!(!same_bar(&bar(2, false, false), &a));
        assert!(!same_bar(&bar(1, true, false), &a));
        assert!(!same_bar(&bar(1, false, true), &a));
        let mut change = bar(1, false, false);
        change[0].items[2] = MenuItem::os_action("D", Cut, OsAction::Copy);
        assert!(!same_bar(&change, &a));
        change[0].items[2] = MenuItem::os_action("D", Copy, OsAction::Cut);
        assert!(!same_bar(&change, &a));
        change[0].items[2] = MenuItem::os_action("F", Copy, OsAction::Copy);
        assert!(!same_bar(&change, &a));
    }

    #[test]
    fn order_structure_and_top_level_state_cannot_be_skipped() {
        let a = owned(bar(1, false, false));
        let mut change = bar(1, false, false);
        change[0].disabled = true;
        assert!(!same_bar(&change, &a));
        change[0].disabled = false;
        change[0].items.swap(0, 1);
        assert!(!same_bar(&change, &a));
        change[0].items.swap(0, 1);
        change[0].items.pop();
        assert!(!same_bar(&change, &a));
        change[0]
            .items
            .push(MenuItem::os_submenu("F", SystemMenuType::Services));
        assert!(!same_bar(&change, &a));
    }

    #[test]
    fn focus_switch_restores_active_bar_and_rejects_late_background_refresh() {
        let a = WindowId::from(0x1_0000_0001);
        let b = WindowId::from(0x1_0000_0002);
        let mut current = Vec::new();
        let mut publications = Vec::new();
        for (publisher, active, choice) in [
            (a, None, 1),
            (a, Some(a), 1),
            (b, Some(b), 2),
            (a, Some(b), 3),
            (b, Some(b), 2),
            (a, Some(a), 3),
            (b, Some(a), 2),
        ] {
            let requested = bar(choice, false, false);
            if is_publisher(publisher, active) && !same_bar(&requested, &current) {
                publications.push(choice);
                current = owned(requested);
            }
        }
        assert_eq!(publications, [1, 2, 3]);
        assert!(same_bar(&bar(3, false, false), &current));
    }
}
