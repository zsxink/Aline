//! 关闭未保存文档时的三选一询问：保存、放弃更改、取消。
//!
//! 询问只读展示标签文件名与路径；按钮固定顺序，Tab/Shift+Tab 在三项之间
//! 循环，Escape 等同取消。真正的状态推进由 `NativeOpenCoordinator` 的
//! 关闭序列负责，本模块只提供按钮枚举与渲染。

use gpui::{
    AnyElement, Context, FocusHandle, MouseButton, SharedString, Window, div, prelude::*, px, rgb,
};

use super::NativeDocumentWindow;
use super::text_field::ChromeColors;
use crate::close_flow::CloseChoice;

/// 关闭询问中的按钮，顺序即视觉与 Tab 顺序。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ClosePromptButton {
    /// 保存后关闭。
    Save,
    /// 放弃更改并关闭。
    Discard,
    /// 取消本次关闭。
    Cancel,
}

impl ClosePromptButton {
    /// 固定的按钮顺序：保存、放弃更改、取消。
    pub(super) const ALL: [Self; 3] = [Self::Save, Self::Discard, Self::Cancel];

    /// 循环到相邻按钮；`backward` 对应 Shift+Tab。
    pub(super) const fn next(self, backward: bool) -> Self {
        let index = match self {
            Self::Save => 0,
            Self::Discard => 1,
            Self::Cancel => 2,
        };
        let next = if backward {
            (index + 2) % 3
        } else {
            (index + 1) % 3
        };
        match next {
            0 => Self::Save,
            1 => Self::Discard,
            _ => Self::Cancel,
        }
    }

    /// 按钮对应的关闭选择。
    const fn choice(self) -> CloseChoice {
        match self {
            Self::Save => CloseChoice::Save,
            Self::Discard => CloseChoice::Discard,
            Self::Cancel => CloseChoice::Cancel,
        }
    }
}

impl NativeDocumentWindow {
    /// 三个询问按钮的焦点句柄，顺序与 `ClosePromptButton::ALL` 一致。
    fn close_prompt_focuses(&self) -> [&FocusHandle; 3] {
        [
            &self.close_prompt_save_focus,
            &self.close_prompt_discard_focus,
            &self.close_prompt_cancel_focus,
        ]
    }

    /// 打开询问时把焦点放到“保存”，与默认安全选择一致。
    pub(super) fn focus_close_prompt(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_prompt_save_focus.focus(window, cx);
        cx.notify();
    }

    /// Tab/Shift+Tab：保存 → 放弃更改 → 取消 循环；无询问时返回 `false`。
    pub(super) fn move_close_prompt_focus(
        &mut self,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.close_flow_prompt().is_none() {
            return false;
        }
        let focused = self
            .close_prompt_focuses()
            .into_iter()
            .position(|handle| handle.is_focused(window));
        let Some(current) = focused else {
            self.focus_close_prompt(window, cx);
            return true;
        };
        let button = ClosePromptButton::ALL[current].next(backward);
        self.close_prompt_focuses()[button as usize].focus(window, cx);
        cx.notify();
        true
    }

    /// 取消关闭询问；Escape 与“取消”按钮共用。
    pub(super) fn cancel_close_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resolve_close_prompt_choice(CloseChoice::Cancel, window, cx);
    }

    /// 渲染三选一询问；没有询问时不生成任何元素。
    ///
    /// 遮罩拦截底层鼠标但不响应点击：关闭询问必须由三项之一或 Escape
    /// 结算，不能因点到面板外而含糊取消。
    pub(super) fn render_close_prompt(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prompt = self.state.close_flow_prompt()?;
        let colors = self.appearance.field_colors();
        let title = match prompt.name() {
            Some(name) => self
                .copy
                .close_prompt_title(name)
                .unwrap_or_else(|_| SharedString::from(name.to_owned())),
            None => self.copy.close_prompt_untitled.clone(),
        };
        let location = prompt
            .path()
            .map(|path| SharedString::from(path.display().to_string()))
            .unwrap_or_else(|| self.copy.close_prompt_untitled.clone());
        let panel = div()
            .id("close-prompt")
            .occlude()
            .flex()
            .flex_col()
            .gap_3()
            .w(px(440.0))
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(rgb(colors.border))
            .bg(rgb(colors.surface))
            .shadow_md()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_close_prompt(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_lg().text_color(rgb(colors.text)).child(title))
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(colors.secondary))
                            .child(location),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(colors.secondary))
                    .child(self.copy.close_prompt_hint.clone()),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(Self::close_prompt_button(
                        colors,
                        "close-prompt-save",
                        self.copy.close_prompt_save.clone(),
                        &self.close_prompt_save_focus,
                        true,
                        ClosePromptButton::Save,
                        cx,
                    ))
                    .child(Self::close_prompt_button(
                        colors,
                        "close-prompt-discard",
                        self.copy.close_prompt_discard.clone(),
                        &self.close_prompt_discard_focus,
                        false,
                        ClosePromptButton::Discard,
                        cx,
                    ))
                    .child(Self::close_prompt_button(
                        colors,
                        "close-prompt-cancel",
                        self.copy.close_prompt_cancel.clone(),
                        &self.close_prompt_cancel_focus,
                        false,
                        ClosePromptButton::Cancel,
                        cx,
                    )),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("close-prompt-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(panel),
                )
                .into_any_element(),
        )
    }

    fn close_prompt_button(
        colors: ChromeColors,
        id: &'static str,
        label: SharedString,
        focus: &FocusHandle,
        primary: bool,
        button: ClosePromptButton,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .track_focus(focus)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(colors.border))
            .when(primary, |button| {
                button
                    .bg(gpui::rgba(colors.accent_soft))
                    .text_color(rgb(colors.accent))
            })
            .focus(move |style| style.border_color(rgb(colors.accent)))
            .hover(move |style| style.bg(gpui::rgba(colors.hover)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.resolve_close_prompt_choice(button.choice(), window, cx);
            }))
            .on_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.resolve_close_prompt_choice(button.choice(), window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(label)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::ClosePromptButton;

    #[test]
    fn close_prompt_buttons_cycle_forward_and_backward() {
        assert_eq!(
            ClosePromptButton::ALL,
            [
                ClosePromptButton::Save,
                ClosePromptButton::Discard,
                ClosePromptButton::Cancel,
            ]
        );
        assert_eq!(
            ClosePromptButton::Save.next(false),
            ClosePromptButton::Discard
        );
        assert_eq!(
            ClosePromptButton::Cancel.next(false),
            ClosePromptButton::Save
        );
        assert_eq!(
            ClosePromptButton::Save.next(true),
            ClosePromptButton::Cancel
        );
    }
}
