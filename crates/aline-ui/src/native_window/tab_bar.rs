//! 标签栏与标签列表面板：装配、关闭与揭示。
//!
//! 布局取自 UI §4.1 与 `docs/prototype/modern` 的标签区：整行 36px，左侧
//! 标签区横向滚动并隐藏滚动条，右侧新建与列表按钮固定。GPUI 在只开 x 轴时
//! 把纵向滚轮增量映射为横向，因此标签区照常滚动，不额外拦截滚轮。
//!
//! 标签名称来自 `tab_strip::label_tabs`：同名文件带最短唯一父目录前缀，带
//! 前缀时用中间省略保留两端；完整路径只出现在无障碍名称与列表里，主界面不
//! 贴绝对路径。活动标签变化（含键盘切换）后滚动一次，让目标完整可见。

use gpui::{Context, Div, MouseButton, Role, SharedString, Window, div, prelude::*, px, rgb, rgba};

use super::geometry::{TAB_BAR_HEIGHT, TAB_LIST_INSET, tab_list_metrics};
use super::toolbar_icons::icon;
use super::{NativeDocumentWindow, TabView, tokens};
use crate::close_flow::CloseScope;
use crate::tab_strip::{TabLabel, TabLabelInput, label_tabs};

/// 未保存标识：符号本身不随语言变化，因此不进入翻译目录。
const DIRTY_MARK: &str = "•";

/// 关闭标识。
const CLOSE_MARK: &str = "×";

/// 仅在标签或文档列宽度变动时重新揭示，保留用户主动滚动的位置。
#[derive(Default)]
pub(super) struct TabReveal {
    active: Option<super::TabId>,
    width: f32,
}

impl TabReveal {
    fn update(&mut self, active: Option<super::TabId>, width: f32) -> bool {
        let changed = self.active != active || self.width != width;
        self.active = active;
        self.width = width;
        changed && active.is_some()
    }
}

impl NativeDocumentWindow {
    /// 为按界面顺序的标签计算展示标签；未命名标签用本地化占位。
    pub(super) fn tab_labels(&self, views: &[TabView]) -> Vec<TabLabel> {
        let unnamed = self.copy.recovery_unnamed.as_ref();
        let inputs: Vec<TabLabelInput<'_>> = views
            .iter()
            .map(|view| TabLabelInput {
                name: view.name().unwrap_or(unnamed),
                path: view.path(),
            })
            .collect();
        label_tabs(&inputs)
    }

    /// GPUI 在预绘制中先揭示条目再更新视口边界。尺寸变化后用下一帧的新边界校正。
    pub(super) fn reveal_active_tab(
        &mut self,
        views: &[TabView],
        area_width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.state.active_tab();
        let resized = self.tab_reveal.width != area_width;
        if !self.tab_reveal.update(active, area_width) {
            return;
        }
        if let Some(index) = views.iter().position(|view| view.active()) {
            self.tab_scroll.scroll_to_item(index);
            if resized {
                let entity = cx.weak_entity();
                window.on_next_frame(move |_, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        if this.state.active_tab() == active
                            && this.tab_reveal.width == area_width
                            && this
                                .state
                                .tabs
                                .entries()
                                .nth(index)
                                .is_some_and(|entry| Some(entry.id()) == active)
                        {
                            this.tab_scroll.scroll_to_item(index);
                            cx.notify();
                        }
                    });
                });
            }
        }
    }

    /// 标签栏整行；标签区滚动，右侧动作固定。
    pub(super) fn render_tab_bar(
        &self,
        views: &[TabView],
        labels: &[TabLabel],
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.appearance;
        let border = rgb(theme.chrome("border", tokens::BORDER));
        let canvas = rgb(theme.chrome("tabBar", tokens::SURFACE));
        let text = rgb(theme.chrome("text", tokens::TEXT));

        let mut strip = div()
            .id("tab-items")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .items_stretch()
            .role(Role::TabList)
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll);
        for (view, label) in views.iter().zip(labels) {
            strip = strip.child(self.render_tab(view, label, cx));
        }

        let actions = div()
            .flex_none()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .pl(px(4.0))
            .pr(px(10.0))
            .child(self.tab_bar_button(
                "tab-new",
                "M5 12h14M12 5v14",
                self.copy.new_tab.clone(),
                false,
                |this, window, cx| {
                    this.tab_list_open = false;
                    this.new_tab(&super::NewTab, window, cx);
                },
                cx,
            ))
            .child(self.tab_bar_button(
                "tab-list",
                "M6 9l6 6 6-6",
                self.copy.tab_list.clone(),
                self.tab_list_open,
                |this, _, cx| this.toggle_tab_list(cx),
                cx,
            ));

        // 整行空白与标签间隙可拖动窗口；标签与右侧按钮在按下时 prevent_default，不触发拖动。
        super::shell::window_drag_area(
            div()
                .flex_none()
                .h(px(TAB_BAR_HEIGHT))
                .w_full()
                .flex()
                .flex_row()
                .items_stretch()
                .pl(px(12.0))
                .rounded_t(px(12.0))
                .bg(canvas)
                .border_b_1()
                .border_color(border)
                .overflow_hidden()
                .text_size(px(12.0))
                .text_color(text)
                .child(strip)
                .child(actions),
        )
    }

    /// 单个标签：文件图标、名称、修改标识与关闭控件，底线只标识当前标签。
    fn render_tab(
        &self,
        view: &TabView,
        label: &TabLabel,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.appearance;
        let text = rgb(theme.chrome("text", tokens::TEXT));
        let muted = rgb(theme.chrome("muted", tokens::SECONDARY));
        let accent = rgb(theme.chrome("accent", tokens::ACCENT));
        let hover = rgb(theme.chrome("hover", tokens::NOTICE_SURFACE));
        let id = view.id();
        let group = format!("tab-{}", id.value());
        let close_label = self
            .copy
            .translator
            .t_with("action.close_tab", &[("name", label.title())])
            .map(SharedString::from)
            .unwrap_or_else(|_| SharedString::from(CLOSE_MARK));

        let accessible = SharedString::from(label.accessible());
        let title = SharedString::from(label.title().to_owned());
        let title = if label.keep_two_ends() {
            div()
                .text_ellipsis_middle()
                .whitespace_nowrap()
                .child(title)
        } else {
            div().text_ellipsis().whitespace_nowrap().child(title)
        };

        let dirty = div()
            .id(("tab-dirty", id.value()))
            .flex_none()
            .text_color(accent)
            .child(DIRTY_MARK);

        let close_hover = rgba((theme.chrome("text", tokens::TEXT) << 8) | 0x17);
        let close = div()
            .id(("tab-close", id.value()))
            .role(Role::Button)
            .aria_label(close_label)
            .focusable()
            .tab_stop(true)
            .flex_none()
            .size(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .opacity(if view.active() { 1.0 } else { 0.0 })
            .group_hover(group.clone(), |style| style.opacity(1.0))
            .hover(move |style| style.bg(close_hover))
            .focus(move |style| style.opacity(1.0).border_color(accent))
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_tab_from_strip(id, window, cx);
                cx.stop_propagation();
            }))
            .on_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                        this.close_tab_from_strip(id, window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(
                icon("M6 6L18 18M18 6L6 18")
                    .size(px(13.0))
                    .text_color(if view.active() { accent } else { muted }),
            );

        div()
            .id(("tab", id.value()))
            .group(group)
            .role(Role::Tab)
            .aria_selected(view.active())
            .aria_label(accessible.clone())
            .tooltip(move |_, cx| super::toolbar_icons::tooltip(accessible.clone(), cx))
            .when(view.modified(), |tab| {
                tab.aria_description(self.copy.tab_modified.clone())
            })
            .focusable()
            .tab_stop(true)
            .focus(move |style| style.border_color(accent))
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .cursor_pointer()
            .flex_none()
            .min_w(px(116.0))
            .max_w(px(220.0))
            .flex()
            .flex_col()
            .relative()
            .text_color(muted)
            .when(view.active(), |tab| {
                tab.text_color(text).font_weight(gpui::FontWeight::SEMIBOLD)
            })
            .hover(move |style| style.bg(hover).text_color(text))
            .h_full()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate_tab_from_strip(id, window, cx);
            }))
            .when(view.active(), |tab| {
                tab.child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .right(px(5.))
                        .bottom(px(-1.))
                        .h(px(2.))
                        .rounded_full()
                        .bg(accent),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(9.0))
                    .pr(px(5.0))
                    .child(
                        icon("M5 3H14L19 8V21H5ZM14 3V8H19")
                            .size(px(14.0))
                            .text_color(if view.active() { accent } else { muted }),
                    )
                    .child(div().flex_1().min_w_0().child(title))
                    .when(view.modified(), |row| row.child(dirty))
                    .child(close),
            )
    }
}

impl NativeDocumentWindow {
    /// 右侧动作按钮的公共外观：标签区不抢它的鼠标。
    fn tab_bar_button(
        &self,
        id: &'static str,
        glyph: &'static str,
        label: SharedString,
        active: bool,
        on_click: impl Fn(&mut NativeDocumentWindow, &mut Window, &mut Context<NativeDocumentWindow>)
        + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.appearance;
        let accent = theme.chrome("accent", tokens::ACCENT);
        let muted = theme.chrome("muted", tokens::SECONDARY);
        let hover = rgb(theme.chrome("hover", tokens::NOTICE_SURFACE));
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .tooltip(move |_, cx| super::toolbar_icons::tooltip(label.clone(), cx))
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .size(px(27.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .focus(move |style| style.border_color(rgb(accent)))
            .border_1()
            .border_color(rgba(tokens::TRANSPARENT_BORDER))
            .hover(move |style| style.bg(hover))
            .when(active, |button| button.bg(rgba((accent << 8) | 0x21)))
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .child(
                icon(glyph)
                    .size(px(15.))
                    .text_color(rgb(if active { accent } else { muted })),
            )
    }

    /// 标签列表面板：顶部全部关闭与分隔线，下面只滚动条目。
    pub(super) fn render_tab_list(
        &self,
        views: &[TabView],
        labels: &[TabLabel],
        area_width: f32,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.tab_list_open {
            return None;
        }
        let theme = &self.appearance;
        let border = rgb(theme.chrome("border", tokens::BORDER));
        let surface = rgb(theme.chrome("surface", tokens::SURFACE));
        let text = rgb(theme.chrome("text", tokens::TEXT));
        let muted = rgb(theme.chrome("muted", tokens::SECONDARY));
        let accent = rgb(theme.chrome("accent", tokens::ACCENT));
        let hover = rgb(theme.chrome("hover", tokens::NOTICE_SURFACE));
        let tint = rgba((theme.chrome("accent", tokens::ACCENT) << 8) | 0x21);
        let close_all_enabled = !views.is_empty();

        let close_all = div()
            .id("close-all-tabs")
            .role(Role::Button)
            .aria_label(self.copy.close_all_tabs.clone())
            .focusable()
            .tab_stop(true)
            .px(px(8.0))
            .py(px(4.0))
            .rounded_sm()
            .text_color(accent)
            .when(close_all_enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .focus(|style| style.border_color(accent))
                    .border_1()
                    .border_color(rgba(tokens::TRANSPARENT_BORDER))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_all_tabs(window, cx);
                    }))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                            this.close_all_tabs(window, cx);
                            cx.stop_propagation();
                        }
                    }))
            })
            .when(!close_all_enabled, |button| {
                button
                    .opacity(0.5)
                    .aria_description(self.copy.tab_list_empty.clone())
            })
            .child(self.copy.close_all_tabs.clone());

        let mut items = div()
            .id("tab-list-items")
            .flex()
            .flex_col()
            .gap(px(2.0))
            .min_h(px(0.0))
            .max_h(px(300.0))
            .overflow_y_scroll();
        for (view, label) in views.iter().zip(labels) {
            let id = view.id();
            let title = div()
                .flex_1()
                .min_w_0()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(SharedString::from(label.title().to_owned()));
            let mut head = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(title);
            if view.modified() {
                head = head.child(div().flex_none().text_color(accent).child(DIRTY_MARK));
            }
            let mut row = div()
                .id(("tab-list-item", id.value()))
                .role(Role::MenuItem)
                .aria_selected(view.active())
                .aria_label(SharedString::from(label.accessible()))
                .when(view.modified(), |row| {
                    row.aria_description(self.copy.tab_modified.clone())
                })
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded_sm()
                .when(view.active(), |row| row.bg(tint).text_color(accent))
                .when(!view.active(), |row| row.text_color(text))
                .hover(move |style| style.bg(hover))
                .border_1()
                .border_color(rgba(tokens::TRANSPARENT_BORDER))
                .focus(|style| style.border_color(accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_tab_from_strip(id, window, cx);
                }))
                .child(head);
            if let Some(path) = label.path() {
                // 完整路径放在条目第二行；宽度不足时中间省略，文件尾与根都保留。
                row = row.child(
                    div()
                        .min_w_0()
                        .text_size(px(11.0))
                        .text_color(muted)
                        .text_ellipsis_middle()
                        .whitespace_nowrap()
                        .child(SharedString::from(path)),
                );
            }
            items = items.child(row);
        }
        if views.is_empty() {
            items = items.child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_color(muted)
                    .child(self.copy.tab_list_empty.clone()),
            );
        }

        let (width, top) = tab_list_metrics(area_width);
        let panel = div()
            .id("tab-list")
            .absolute()
            .right(px(TAB_LIST_INSET))
            .top(px(top))
            .w(px(width))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .p(px(6.0))
            .rounded_md()
            .border_1()
            .border_color(border)
            .shadow_md()
            .bg(surface)
            .child(close_all)
            .child(div().h(px(1.0)).w_full().bg(border))
            .child(items);

        Some(
            div()
                .absolute()
                .inset_0()
                .child(div().absolute().inset_0().occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.dismiss_tab_list(window, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(panel)
                .into_any_element(),
        )
    }

    /// 点击标签：先撤列表，再按同一前置检查切换并重建阅读面。
    fn activate_tab_from_strip(
        &mut self,
        id: crate::document::TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_list_open = false;
        if self.state.active_tab() == Some(id) {
            cx.notify();
            return;
        }
        if !self.can_change_tab(cx) {
            cx.notify();
            return;
        }
        if self.state.activate_tab(id) {
            self.show_active_tab(window, cx);
        }
        self.update_menu(cx);
        cx.notify();
    }

    /// 关闭控件只关闭命中标签；当前/未激活统一交给关闭序列，不激活目标。
    fn close_tab_from_strip(
        &mut self,
        id: crate::document::TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_list_open = false;
        self.start_close_flow(CloseScope::Current, Some(id), window, cx);
    }

    /// 新建与列表共用的标签动作入口；列表已脱离，注意同步开合。
    fn toggle_tab_list(&mut self, cx: &mut Context<Self>) {
        self.tab_list_open = !self.tab_list_open;
        cx.notify();
    }

    /// 标签列表面板：撤下并交还窗口焦点；返回是否真的关闭过。
    pub(super) fn dismiss_tab_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.tab_list_open {
            return false;
        }
        self.tab_list_open = false;
        self.focus.focus(window, cx);
        cx.notify();
        true
    }

    /// 全部关闭：交给关闭序列按标签顺序逐项处理；脏文档逐项询问。
    fn close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.tab_count() == 0 {
            cx.notify();
            return;
        }
        self.tab_list_open = false;
        self.start_close_flow(CloseScope::All, None, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_rechecks_the_new_viewport_once_without_overriding_wheel_scroll() {
        let mut reveal = TabReveal::default();
        let first = super::super::TabId::from_value(1);
        let last = super::super::TabId::from_value(8);
        assert!(reveal.update(Some(first), 960.));
        assert!(!reveal.update(Some(first), 960.));
        assert!(reveal.update(Some(last), 960.));
        assert!(reveal.update(Some(last), 710.));
        assert!(!reveal.update(Some(last), 710.));
        assert!(!reveal.update(None, 710.));
        assert!(reveal.update(Some(last), 710.));
    }
}
