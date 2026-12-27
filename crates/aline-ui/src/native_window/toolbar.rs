//! 工具栏只负责分组、收纳和焦点。菜单项在执行前重新核对文档与选区，
//! 写入复用系统菜单的受检入口，不缓存可变文档句柄。

use aline_app_core::{AppearanceMode, theme::ThemeMode};
use aline_buffer::SelectionSpec;
use aline_plugin::CapabilityId;
use gpui::{
    AnyElement, Context, FocusHandle, Pixels, Role, ScrollHandle, Window, div, prelude::*, px, rgb,
    rgba,
};

use super::{
    NativeDocumentWindow,
    document_export::{CancelExportWait, ToolbarExport},
    geometry::{COMPACT_BREAKPOINT, TOOLBAR_HEIGHT},
    markdown_commands::{FormatAction, InsertImage},
    preferences::label,
    shell,
    table_commands::TableOperations,
    tokens,
    toolbar_icons::{icon, tooltip},
};
use crate::{DocumentId, EditorMode, ReadonlyDocument, TabId, WorkingVersion};

#[cfg(test)]
mod tests;

/// 顶栏各组共用同一命中区域与图标画板，按钮上下给拖动区域留白。
pub(super) const BUTTON_WIDTH: f32 = 29.;
pub(super) const BUTTON_HEIGHT: f32 = 26.;
pub(super) const ICON_SIZE: f32 = 15.;

/// 极窄窗口让出分隔线和明暗快捷入口，仍可从设置与状态栏切换主题。
const TIGHT_WIDTH: f32 = 400.;

const INLINE: [(FormatAction, &str); 5] = [
    (
        FormatAction::Bold,
        "M6 4H13A4 4 0 0 1 13 12H6ZM6 12H15A4 4 0 0 1 15 20H6Z",
    ),
    (FormatAction::Italic, "M10 4H19M5 20H14M15 4L9 20"),
    (
        FormatAction::Strike,
        "M17 6C14 2 6 3 6 7Q6 9 9 10M4 12H20M15 14C22 18 12 24 6 18",
    ),
    (
        FormatAction::InlineCode,
        "M7 7L2 12L7 17M17 7L22 12L17 17M14 4L10 20",
    ),
    (
        FormatAction::Link,
        "M10 8L13 5A4.5 4.5 0 0 1 19 11L16 14M8 10L5 13A4.5 4.5 0 0 0 11 19L14 16M9 15L15 9",
    ),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MenuKind {
    Paragraph,
    Insert,
    More,
    Export,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Entry {
    Format(FormatAction),
    Image,
    Table,
    Export(ToolbarExport),
}

impl Entry {
    fn key(self) -> &'static str {
        match self {
            Self::Format(action) => action.key(),
            Self::Image => "context.insert_image",
            Self::Table => "action.table_operations",
            Self::Export(command) => command.key(),
        }
    }
}

fn entries(kind: MenuKind, include_export: bool) -> Vec<Entry> {
    let mut items = Vec::new();
    if kind == MenuKind::More {
        items.extend(INLINE.map(|(action, _)| Entry::Format(action)));
    }
    if matches!(kind, MenuKind::Paragraph | MenuKind::More) {
        items.extend(
            FormatAction::ALL
                .iter()
                .copied()
                .filter(|action| {
                    !action.is_insert() && !INLINE.iter().any(|(inline, _)| inline == action)
                })
                .map(Entry::Format),
        );
        items.push(Entry::Table);
    }
    if matches!(kind, MenuKind::Insert | MenuKind::More) {
        if kind == MenuKind::Insert {
            items.push(Entry::Format(FormatAction::Link));
        }
        items.push(Entry::Image);
        items.extend(
            FormatAction::ALL
                .iter()
                .copied()
                .filter(|action| action.is_insert() && *action != FormatAction::Link)
                .map(Entry::Format),
        );
    }
    if kind == MenuKind::Export || (kind == MenuKind::More && include_export) {
        items.extend(ToolbarExport::choices().map(Entry::Export));
    }
    items
}

fn compact(width: f32) -> bool {
    width <= COMPACT_BREAKPOINT
}

fn edit_reason(
    preview: bool,
    document: Option<(bool, bool)>,
    pending: bool,
) -> Option<&'static str> {
    match document {
        _ if preview => Some("toolbar.image"),
        None => Some("find.no_document"),
        Some((false, _)) => Some("find.readonly"),
        Some((_, true)) => Some("document.composition_pending"),
        _ if pending => Some("document.edit_refused"),
        _ => None,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Target {
    tab: TabId,
    document: DocumentId,
    version: WorkingVersion,
    mode: EditorMode,
    selection: SelectionSpec,
    editable: bool,
}

impl Target {
    fn new(tab: TabId, document: &ReadonlyDocument) -> Self {
        let core = document.core();
        Self {
            tab,
            document: core.document_id().clone(),
            version: core.version(),
            mode: core.mode(),
            selection: core.current_selection(),
            editable: document.is_editable(),
        }
    }
}

pub(super) struct ToolbarMenu {
    target: Target,
    kind: MenuKind,
    items: Vec<Entry>,
    table: bool,
    active: usize,
    left: Pixels,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

#[derive(Clone, Copy)]
enum Button {
    NewDocument,
    Light,
    Dark,
    Format(FormatAction),
    Menu(MenuKind),
    CancelExport,
}

// 切换基于当前实际显示模式，跟随系统时也能正确选择相反的明暗。
fn appearance_button(mode: ThemeMode) -> (Button, &'static str) {
    match mode {
        ThemeMode::Dark => (
            Button::Light,
            "M17 12A5 5 0 1 1 7 12A5 5 0 1 1 17 12M12 1V3M12 21V23M1 12H3M21 12H23M4 4L5.5 5.5M18.5 18.5L20 20M4 20L5.5 18.5M18.5 5.5L20 4",
        ),
        ThemeMode::Light | ThemeMode::Sepia => {
            (Button::Dark, "M14 3A9 9 0 1 0 21 13A8 8 0 0 1 14 3Z")
        }
    }
}

impl Button {
    fn key(self) -> &'static str {
        match self {
            Self::Format(action) => action.key(),
            Self::NewDocument => "action.new_document",
            Self::Light => "settings.light",
            Self::Dark => "settings.dark",
            Self::Menu(MenuKind::Paragraph) => "toolbar.paragraph",
            Self::Menu(MenuKind::Insert) => "toolbar.insert",
            Self::Menu(MenuKind::More) => "toolbar.more",
            Self::Menu(MenuKind::Export) => "export.menu",
            Self::CancelExport => "export.cancel_wait",
        }
    }
}

impl NativeDocumentWindow {
    fn toolbar_target(&self) -> Option<Target> {
        if self.active_image_tab().is_some() {
            return None;
        }
        Some(Target::new(
            self.state.active_tab()?,
            self.state.session()?.document()?,
        ))
    }

    fn toolbar_reason(&self) -> Option<&'static str> {
        edit_reason(
            self.active_image_tab().is_some(),
            self.state
                .session()
                .and_then(|s| s.document())
                .map(|doc| (doc.is_editable(), doc.core().composition().is_some())),
            self.has_unsettled_input()
                || self.insert_dialog.is_some()
                || self.format_preview.is_some(),
        )
    }

    fn toolbar_export_enabled(&self) -> bool {
        self.plugins.check_capability(CapabilityId::EXPORT).is_ok()
            && self.state.has_active_document()
            && !self.document_export.busy()
    }

    pub(super) fn render_toolbar(
        &self,
        window: &Window,
        mode: Option<EditorMode>,
        preview: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let width = f32::from(window.viewport_size().width);
        let compact = compact(width) || preview;
        let tight = width < TIGHT_WIDTH;
        let border = self.appearance.chrome("border", tokens::BORDER);
        let divider = || {
            div()
                .w(px(1.))
                .h(px(13.))
                .flex_none()
                .mx(px(7.))
                .bg(rgb(border))
        };
        let mut row = shell::toolbar_row(&self.appearance)
            .child(self.sidebar_toggle_button(cx))
            .child(self.tool_button(
                Button::NewDocument,
                "M5 3H14L19 8V21H5ZM14 3V8H19M9 14H15M12 11V17",
                None,
                cx,
            ))
            .when(!tight, |row| row.child(divider()));
        if preview {
            row = row.child(
                div()
                    .id("preview-actions")
                    .flex()
                    .min_w_0()
                    .overflow_x_scroll()
                    .child(self.render_preview_controls(cx)),
            );
        } else if let Some(mode) = mode {
            row = row
                .child(self.mode_button(
                    "mode-visual",
                    self.copy.visual_view.clone(),
                    mode == EditorMode::Visual,
                    EditorMode::Visual,
                    cx,
                ))
                .child(self.mode_button(
                    "mode-source",
                    self.copy.source_view.clone(),
                    mode == EditorMode::Source,
                    EditorMode::Source,
                    cx,
                ))
                .when(!tight, |row| row.child(divider()));
        }
        // 查找框内的选区属于输入框，命令不能借用背后的文档选区。
        let unavailable = self
            .find_contains_focus(window, cx)
            .then_some("toolbar.find_focus");
        let reason = unavailable.or_else(|| self.toolbar_reason());
        let cancel = self.document_export.can_cancel_wait();
        let export = self.plugins.check_capability(CapabilityId::EXPORT).is_ok();
        if compact {
            row = row.child(self.tool_button(
                Button::Menu(MenuKind::More),
                "M5 12h.1M12 12h.1M19 12h.1M5 11v2M12 11v2M19 11v2",
                unavailable.or(reason.filter(|_| !self.toolbar_export_enabled())),
                cx,
            ));
        } else {
            row = row
                .children(INLINE.map(|(action, path)| {
                    self.tool_button(
                        Button::Format(action),
                        path,
                        reason.or_else(|| mode.and_then(|m| action.mode_refusal(m))),
                        cx,
                    )
                }))
                .child(divider())
                .child(self.tool_button(
                    Button::Menu(MenuKind::Paragraph),
                    "M4 5H20M4 10H16M4 15H11M4 20H11M15 17L18 20L21 17",
                    reason,
                    cx,
                ))
                .child(self.tool_button(
                    Button::Menu(MenuKind::Insert),
                    "M3 12H15M9 6V18M16 16L19 19L22 16",
                    reason,
                    cx,
                ))
                .child(divider());
        }
        if export && cancel {
            row = row.child(self.tool_button(Button::CancelExport, "M5 5H19V19H5Z", None, cx));
        } else if export && !compact {
            let disabled = if !self.state.has_active_document() {
                Some("export.no_document")
            } else if self.document_export.busy() {
                Some("export.waiting")
            } else {
                None
            };
            row = row.child(self.tool_button(
                Button::Menu(MenuKind::Export),
                "M12 3V15M7 10L12 15L17 10M3 15V20H21V15",
                unavailable.or(disabled),
                cx,
            ));
        }
        let (toggle, path) = appearance_button(self.resolved_theme_mode());
        row.child(self.preferences_button(cx))
            .when(!tight, |row| {
                row.child(self.tool_button(toggle, path, None, cx))
            })
            .when(mode.is_some() && reason == Some("find.readonly"), |row| {
                row.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(self.appearance.chrome("muted", tokens::SECONDARY)))
                        .child(self.copy.readonly.clone()),
                )
            })
            // 图片预览工具条可横滚，右侧至少保留一段空白供拖动窗口。
            .child(shell::title_bar_spacer().min_w(px(if tight && cancel { 16. } else { 32. })))
    }

    fn tool_button(
        &self,
        button: Button,
        path: &'static str,
        disabled: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = label(&self.copy.translator, button.key());
        let tip = disabled.map_or_else(|| name.clone(), |key| label(&self.copy.translator, key));
        let active = matches!(button, Button::Menu(kind) if self.toolbar_menu.as_ref().is_some_and(|menu| menu.kind == kind));
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let text = self.appearance.chrome("text", tokens::TEXT);
        let color = if active {
            accent
        } else {
            self.appearance.chrome("muted", tokens::SECONDARY)
        };
        div()
            .id(match button {
                Button::Light | Button::Dark => "toolbar-appearance",
                _ => button.key(),
            })
            .w(px(BUTTON_WIDTH))
            .h(px(BUTTON_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .role(Role::Button)
            .aria_label(name)
            .aria_description(tip.clone())
            .tooltip(move |_, cx| tooltip(tip.clone(), cx))
            .rounded_md()
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .capture_any_mouse_down(|_, window, _| window.prevent_default())
            .when(disabled.is_some(), |button| button.opacity(0.5))
            .when(active, |button| button.bg(rgba((accent << 8) | 0x1a)))
            .when(disabled.is_none(), |control| {
                control
                    .focusable()
                    .tab_stop(true)
                    .focus(move |s| s.border_color(rgb(accent)))
                    .hover(move |s| s.bg(rgba((text << 8) | 0x0d)))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(
                            move |this, event: &gpui::ClickEvent, window, cx| match button {
                                Button::NewDocument => {
                                    this.new_document(&super::NewDocument, window, cx)
                                }
                                Button::Light => {
                                    this.select_appearance_mode(AppearanceMode::Light, window, cx)
                                }
                                Button::Dark => {
                                    this.select_appearance_mode(AppearanceMode::Dark, window, cx)
                                }
                                Button::Menu(kind) => {
                                    this.open_toolbar_menu(kind, event.position().x, window, cx)
                                }
                                Button::Format(action) => {
                                    this.apply_toolbar_entry(Entry::Format(action), window, cx)
                                }
                                Button::CancelExport => {
                                    this.cancel_export_wait(&CancelExportWait, window, cx)
                                }
                            },
                        ),
                    )
            })
            .child(icon(path).size(px(ICON_SIZE)).text_color(rgb(color)))
            .into_any_element()
    }

    fn open_toolbar_menu(
        &mut self,
        kind: MenuKind,
        left: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.toolbar_target() else {
            return;
        };
        if self.find_contains_focus(window, cx) || self.insert_dialog.is_some() {
            return;
        }
        let export = self.toolbar_export_enabled();
        if kind == MenuKind::Export && !export {
            return;
        }
        let items = entries(kind, export);
        let table = self.has_table_menu_target();
        let Some(active) = items
            .iter()
            .position(|item| self.entry_reason(*item, table).is_none())
        else {
            return;
        };
        self.dismiss_context_menu(window, cx);
        self.dismiss_table_menu(window, cx);
        self.dismiss_tab_list(window, cx);
        self.dismiss_sidebar_menu(window, cx);
        self.dismiss_quick_appearance(window, cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.toolbar_menu = Some(ToolbarMenu {
            target,
            kind,
            items,
            left,
            active,
            table,
            focus,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    fn entry_reason(&self, entry: Entry, table: bool) -> Option<&'static str> {
        match entry {
            Entry::Export(_) => (!self.toolbar_export_enabled()).then_some("export.no_document"),
            Entry::Format(action) => self.toolbar_reason().or_else(|| {
                let mode = self.state.session()?.document()?.core().mode();
                action.mode_refusal(mode)
            }),
            Entry::Table if !table => Some("toolbar.table"),
            _ => self.toolbar_reason(),
        }
    }

    pub(super) fn dismiss_toolbar_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.toolbar_menu.take() else {
            return false;
        };
        if menu.focus.is_focused(window) {
            self.focus.focus(window, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn prune_toolbar_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &self.toolbar_menu
            && (self.preferences.is_open()
                || !menu.focus.is_focused(window)
                || self.toolbar_target().as_ref() != Some(&menu.target)
                || menu
                    .items
                    .iter()
                    .any(|item| matches!(item, Entry::Export(_)))
                    && !self.toolbar_export_enabled())
        {
            self.dismiss_toolbar_menu(window, cx);
        }
    }

    fn activate_toolbar_item(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.toolbar_menu else {
            return;
        };
        let Some(entry) = menu.items.get(index).copied() else {
            return;
        };
        let valid = self.toolbar_target().as_ref() == Some(&menu.target)
            && self.entry_reason(entry, menu.table).is_none();
        self.dismiss_toolbar_menu(window, cx);
        if valid {
            self.apply_toolbar_entry(entry, window, cx);
        }
    }

    fn apply_toolbar_entry(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if self.entry_reason(entry, true).is_some() || self.find_contains_focus(window, cx) {
            return;
        }
        self.focus.focus(window, cx);
        match entry {
            Entry::Format(action) => self.run_markdown_command(action.command(), window, cx),
            Entry::Image => self.insert_image_action(&InsertImage, window, cx),
            Entry::Table => self.show_table_operations(&TableOperations, window, cx),
            Entry::Export(command) => self.toolbar_export(command, window, cx),
        }
    }

    pub(super) fn move_toolbar_focus(
        &mut self,
        backward: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = &self.toolbar_menu else {
            return false;
        };
        if !menu.focus.is_focused(window) {
            return false;
        }
        let count = menu.items.len();
        let next = (1..=count)
            .map(|step| (menu.active + if backward { count - step } else { step }) % count)
            .find(|&index| self.entry_reason(menu.items[index], menu.table).is_none());
        if let Some(index) = next
            && let Some(menu) = &mut self.toolbar_menu
        {
            menu.active = index;
            menu.scroll.scroll_to_item(index);
            cx.notify();
        }
        true
    }

    fn toolbar_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = &self.toolbar_menu else {
            return;
        };
        let key = event.keystroke.key.as_str();
        match key {
            "up" | "down" | "tab" => {
                self.move_toolbar_focus(
                    key == "up" || (key == "tab" && event.keystroke.modifiers.shift),
                    window,
                    cx,
                );
            }
            "enter" | "space" => self.activate_toolbar_item(menu.active, window, cx),
            "escape" => {
                self.dismiss_toolbar_menu(window, cx);
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn render_toolbar_menu(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.toolbar_menu.as_ref()?;
        let size = window.viewport_size();
        let width = px(256.).min(size.width);
        let top = px(TOOLBAR_HEIGHT);
        let text = self.appearance.chrome("text", tokens::TEXT);
        let accent = self.appearance.chrome("accent", tokens::ACCENT);
        let muted = self.appearance.chrome("muted", tokens::SECONDARY);
        let border = self.appearance.chrome("border", tokens::BORDER);
        let panel = div()
            .id("toolbar-menu")
            .track_focus(&menu.focus)
            .absolute()
            .occlude()
            .left(menu.left.min(size.width - width).max(px(0.)))
            .top(top)
            .w(width)
            .max_h((size.height - top - px(6.)).max(px(1.)))
            .overflow_y_scroll()
            .track_scroll(&menu.scroll)
            .p_1()
            .rounded_lg()
            .shadow_md()
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(self.appearance.chrome("surface", tokens::SURFACE)))
            .text_size(px(13.))
            .text_color(rgb(text))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.dismiss_toolbar_menu(window, cx);
            }))
            .on_key_down(cx.listener(Self::toolbar_key))
            .children(menu.items.iter().copied().enumerate().map(|(index, item)| {
                let reason = self.entry_reason(item, menu.table);
                let name = label(&self.copy.translator, item.key());
                let split = index > 0
                    && matches!(
                        item,
                        Entry::Format(FormatAction::Paragraph)
                            | Entry::Image
                            | Entry::Table
                            | Entry::Export(
                                ToolbarExport::Pdf
                                    | ToolbarExport::Choice("export.html_styled_copy", ..)
                            )
                    );
                div()
                    .id(("toolbar-entry", index))
                    .role(Role::MenuItem)
                    .aria_label(name.clone())
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .when(split, |row| {
                        row.mt_1().border_t_1().border_color(rgb(border))
                    })
                    .when(index == menu.active, |row| {
                        row.bg(rgba((accent << 8) | 0x19)).text_color(rgb(accent))
                    })
                    .when_some(reason, |row, key| {
                        let tip = label(&self.copy.translator, key);
                        row.aria_description(tip.clone())
                            .text_color(rgb(muted))
                            .tooltip(move |_, cx| tooltip(tip.clone(), cx))
                    })
                    .when(reason.is_none(), |row| {
                        row.cursor_pointer()
                            .hover(move |s| s.bg(rgba((text << 8) | 0x10)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate_toolbar_item(index, window, cx)
                            }))
                    })
                    .child(name)
            }));
        Some(panel.into_any_element())
    }
}
