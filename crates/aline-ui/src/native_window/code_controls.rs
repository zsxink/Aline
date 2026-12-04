//! 代码块语言入口。菜单绑定打开时的文档工作版本，由现有命令事务提交。

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use aline_buffer::SrcRange;
use aline_edit::plan_code_language;
use aline_markdown::ProjectionId;
use aline_plugin::{resolve_language, supported_languages};
use gpui::{
    AnyElement, App, ClipboardEntry, ClipboardItem, Context, Div, Entity, FocusHandle, MouseButton,
    Pixels, Point, Role, SharedString, Stateful, Subscription, Window, div, point, prelude::*, px,
    rgb,
};

use super::text_field::{ChromeColors, TextField, TextFieldEvent};
use super::{NativeDocumentWindow, tokens};
use crate::{DocError, EditorMode, InputIdentity, ReadonlyDocument};

#[derive(Clone)]
pub(super) struct LanguageTarget {
    identity: InputIdentity,
    range: SrcRange,
    projection: ProjectionId,
    mode: EditorMode,
    current_language: Option<&'static str>,
    full_info: Option<String>,
}

impl LanguageTarget {
    pub(super) fn new(
        document: &mut ReadonlyDocument,
        source: Range<usize>,
        info: &str,
    ) -> Option<Self> {
        if !document.is_parse_current() {
            return None;
        }
        let first = info.split_whitespace().next().unwrap_or_default();
        let current_language = resolve_language(info);
        let full_info = current_language
            .filter(|resolved| Some(*resolved) != resolve_language(first))
            .map(|_| info.to_owned());
        Some(Self {
            identity: document.input_identity().ok()?,
            range: document.parsed().snapshot().src_range(source).ok()?,
            projection: document.parsed().projection().id().clone(),
            mode: document.core().mode(),
            current_language,
            full_info,
        })
    }

    fn matches(&self, document: &ReadonlyDocument) -> bool {
        document.is_parse_current()
            && self.identity.document_id() == document.core().document_id()
            && self.identity.working_version() == document.core().version()
            && self.range.snapshot_id() == document.parsed().snapshot().id()
            && &self.projection == document.parsed().projection().id()
            && self.mode == document.core().mode()
    }
}

pub(super) enum CodeIntent {
    Language(LanguageTarget, Point<Pixels>),
    Copy(LanguageTarget, SharedString),
}

pub(super) type CodeAction = dyn Fn(CodeIntent, &mut Window, &mut App);

pub(super) struct CopyReceipt {
    range: SrcRange,
    expires: Instant,
    succeeded: bool,
}

#[derive(Clone)]
pub(super) struct CodeControls {
    pub(super) dispatch: Rc<CodeAction>,
    pub(super) copied: Option<(SrcRange, bool)>,
}

const COPY_FEEDBACK: Duration = Duration::from_secs(2);
const COPY_ERROR_FEEDBACK: Duration = Duration::from_secs(4);

fn clipboard_confirms_copy(item: &ClipboardItem, receipt: &str, text: &str) -> bool {
    item.metadata().map(String::as_str) == Some(receipt)
        && matches!(item.entries(), [ClipboardEntry::String(entry)] if entry.text() == text)
}

pub(super) fn copy_button(
    target: LanguageTarget,
    group: SharedString,
    text: SharedString,
    copy: &[SharedString; 3],
    controls: CodeControls,
) -> Stateful<Div> {
    let outcome = controls
        .copied
        .as_ref()
        .filter(|(range, _)| range == &target.range)
        .map(|(_, success)| *success);
    let label = match outcome {
        None => copy[0].clone(),
        Some(true) => copy[1].clone(),
        Some(false) => copy[2].clone(),
    };
    let activate = move |window: &mut Window, cx: &mut App| {
        (controls.dispatch)(CodeIntent::Copy(target.clone(), text.clone()), window, cx);
        cx.stop_propagation();
    };
    let click = activate.clone();
    div()
        .id("code-copy")
        .absolute()
        .right(px(6.))
        .top(px(3.))
        .px_2()
        .rounded_sm()
        .bg(rgb(tokens::CODE_SURFACE))
        .text_color(rgb(tokens::SECONDARY))
        .text_size(px(12.))
        .opacity(if outcome.is_some() { 1. } else { 0. })
        .group_hover(group, |style| style.opacity(1.))
        .focus(|style| style.opacity(1.))
        .role(Role::Button)
        .aria_label(label.clone())
        .occlude()
        .focusable()
        .tab_stop(true)
        .child(if outcome == Some(true) {
            SharedString::from("✓")
        } else {
            label
        })
        .on_click(move |_, window, cx| click(window, cx))
        .on_key_down(move |event, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                activate(window, cx);
            }
        })
}

pub(super) fn language_button(
    target: LanguageTarget,
    group: SharedString,
    info: &str,
    label: SharedString,
    plain: SharedString,
    open: Rc<CodeAction>,
) -> Stateful<Div> {
    let anchor = Rc::new(Cell::new(point(px(0.), px(0.))));
    let tracked = anchor.clone();
    let click_anchor = anchor.clone();
    let click_open = open.clone();
    let click_target = target.clone();
    div()
        .absolute()
        .right(px(112.))
        .top(px(3.))
        .px_2()
        .rounded_sm()
        .bg(rgb(tokens::CODE_SURFACE))
        .text_color(rgb(tokens::SECONDARY))
        .text_size(px(12.))
        .opacity(0.)
        .group_hover(group, |style| style.opacity(1.))
        .child(
            resolve_language(info)
                .map(SharedString::from)
                .unwrap_or(plain),
        )
        .on_children_prepainted(move |bounds, _, _| {
            if let Some(child) = bounds.first() {
                tracked.set(point(child.left(), child.bottom()));
            }
        })
        .id("code-language")
        .occlude()
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true)
        .focus(|style| style.opacity(1.))
        .on_click(move |_, window, cx| {
            click_open(
                CodeIntent::Language(click_target.clone(), click_anchor.get()),
                window,
                cx,
            );
            cx.stop_propagation();
        })
        .on_key_down(move |event, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                open(
                    CodeIntent::Language(target.clone(), anchor.get()),
                    window,
                    cx,
                );
                cx.stop_propagation();
            }
        })
}

pub(super) struct LanguageMenu {
    target: LanguageTarget,
    anchor: Point<Pixels>,
    search: Entity<TextField>,
    plain: SharedString,
    empty: SharedString,
    languages: Vec<&'static str>,
    return_focus: Option<FocusHandle>,
    _subscription: Subscription,
}

impl LanguageMenu {
    fn matches<'a>(&'a self, query: &'a SharedString) -> impl Iterator<Item = (&'a str, &'a str)> {
        let query = query.trim().to_lowercase();
        std::iter::once(("", self.plain.as_ref()))
            .chain(self.languages.iter().map(|&name| (name, name)))
            .filter(move |(_, name)| name.to_lowercase().contains(&query))
    }
}

impl NativeDocumentWindow {
    pub(super) fn recent_code_copy(&self) -> Option<(SrcRange, bool)> {
        self.code_copy_receipt
            .as_ref()
            .filter(|receipt| Instant::now() < receipt.expires)
            .map(|receipt| (receipt.range.clone(), receipt.succeeded))
    }

    pub(super) fn run_code_action(
        &mut self,
        intent: CodeIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match intent {
            CodeIntent::Language(target, anchor) => {
                self.open_code_language_menu(target, anchor, window, cx)
            }
            CodeIntent::Copy(target, text) => self.copy_code(target, text, window, cx),
        }
    }

    fn copy_code(
        &mut self,
        target: LanguageTarget,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_copy_receipt = None;
        cx.notify();
        if !self
            .state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|doc| target.matches(doc))
        {
            return;
        }
        // GPUI 写入没有回执；验证本次的标记与正文，避免同文旧剪贴板误报成功。
        let receipt = format!("aline-code:{}:{:?}", std::process::id(), Instant::now());
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
            text.to_string(),
            receipt.clone(),
        ));
        let copied = cx
            .read_from_clipboard()
            .is_some_and(|item| clipboard_confirms_copy(&item, &receipt, text.as_ref()));
        let duration = if copied {
            COPY_FEEDBACK
        } else {
            COPY_ERROR_FEEDBACK
        };
        self.code_copy_receipt = Some(CopyReceipt {
            range: target.range,
            expires: Instant::now() + duration,
            succeeded: copied,
        });
        let timer = cx.background_executor().timer(duration);
        cx.spawn_in(window, async move |weak, cx| {
            timer.await;
            let _ = weak.update_in(cx, |_, _, cx| cx.notify());
        })
        .detach();
    }

    pub(super) fn open_code_language_menu(
        &mut self,
        target: LanguageTarget,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_unsettled_input()
            || !self
                .state
                .session()
                .and_then(|session| session.document())
                .is_some_and(|doc| target.matches(doc))
        {
            return;
        }
        let (Ok(placeholder), Ok(plain), Ok(empty)) = (
            self.copy.translator.t("content.search_code_language"),
            self.copy.translator.t("content.plain_code"),
            self.copy.translator.t("content.no_code_languages"),
        ) else {
            return;
        };
        let search = cx.new(|cx| {
            TextField::new(
                "code-language-search",
                placeholder.into(),
                px(196.),
                "".into(),
                cx,
            )
        });
        let subscription =
            cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
                TextFieldEvent::Cancel => this.close_code_language_menu(window, cx),
                TextFieldEvent::Submit { .. } => {
                    let first = this.code_language_menu.as_ref().and_then(|menu| {
                        let query = menu.search.read(cx).committed();
                        menu.matches(&query).next().map(|(name, _)| name.to_owned())
                    });
                    if let Some(name) = first {
                        this.change_code_language(&name, window, cx);
                    }
                }
                TextFieldEvent::Changed | TextFieldEvent::Composition => cx.notify(),
            });
        let return_focus = window.focused(cx);
        self.code_language_menu = Some(LanguageMenu {
            target,
            anchor,
            search: search.clone(),
            plain: plain.into(),
            empty: empty.into(),
            languages: supported_languages(),
            return_focus,
            _subscription: subscription,
        });
        search.update(cx, |field, cx| field.focus.focus(window, cx));
        cx.notify();
    }

    pub(super) fn cancel_code_language_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = &self.code_language_menu else {
            return false;
        };
        if !menu.search.read(cx).is_composing() {
            self.close_code_language_menu(window, cx);
        }
        true
    }

    fn close_code_language_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.code_language_menu.take() else {
            return;
        };
        menu.return_focus
            .as_ref()
            .unwrap_or(&self.focus)
            .focus(window, cx);
        cx.notify();
    }

    fn change_code_language(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.code_language_menu.take() else {
            return;
        };
        self.focus.focus(window, cx);
        let spelling = name.replace(' ', "-");
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let outcome = (|| {
            if self.has_unsettled_input() {
                return Err(DocError::PendingInput);
            }
            let doc = self
                .state
                .session_mut()
                .and_then(|session| session.document_mut())
                .ok_or(DocError::ClosedTarget)?;
            if !menu.target.matches(doc) {
                return Err(DocError::StaleResult);
            }
            let core = doc.edit_core()?;
            core.prepare_command(|parsed, selection, context, budget| {
                plan_code_language(
                    parsed,
                    selection,
                    context,
                    &menu.target.range,
                    menu.target.full_info.as_deref(),
                    &spelling,
                    budget,
                )
            })?
            .map(|prepared| core.publish_command(&prepared, now))
            .transpose()
        })();
        self.finish_markdown_command(outcome, window, cx);
    }

    pub(super) fn render_code_language_menu(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.code_language_menu.as_ref()?;
        if !menu.target.matches(
            self.state
                .session()
                .and_then(|session| session.document())?,
        ) {
            return None;
        }
        let query = menu.search.read(cx).committed();
        let mut matches = menu.matches(&query).peekable();
        let no_matches = matches.peek().is_none();
        let width = px(214.);
        let height = px(240.).min(window.viewport_size().height);
        let x = menu
            .anchor
            .x
            .min((window.viewport_size().width - width).max(px(0.)));
        let y = menu
            .anchor
            .y
            .min((window.viewport_size().height - height).max(px(0.)));
        Some(
            div()
                .absolute()
                .inset_0()
                .child(div().absolute().inset_0().occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_code_language_menu(window, cx);
                        cx.stop_propagation();
                    }),
                ))
                .child(
                    div()
                        .absolute()
                        .top(y)
                        .left(x)
                        .w(width)
                        .max_h(height)
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .occlude()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(tokens::BORDER))
                        .bg(rgb(tokens::SURFACE))
                        .child(menu.search.clone())
                        .child(
                            div()
                                .id("code-language-options")
                                .min_h_0()
                                .overflow_y_scroll()
                                .when(no_matches, |list| {
                                    list.child(div().px_2().py_1().child(menu.empty.clone()))
                                })
                                .children(matches.map(|(name, display)| {
                                    let current =
                                        name == menu.target.current_language.unwrap_or("");
                                    let name = name.to_owned();
                                    let key_name = name.clone();
                                    div()
                                        .id(SharedString::from(name.clone()))
                                        .role(Role::Button)
                                        .aria_selected(current)
                                        .focusable()
                                        .tab_stop(true)
                                        .px_2()
                                        .py_1()
                                        .when(current, |item| item.bg(rgb(tokens::CODE_SURFACE)))
                                        .focus(|style| style.bg(rgb(tokens::CODE_SURFACE)))
                                        .hover(|style| style.bg(rgb(tokens::CODE_SURFACE)))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.change_code_language(&name, window, cx);
                                        }))
                                        .on_key_down(cx.listener(
                                            move |this, event: &gpui::KeyDownEvent, window, cx| {
                                                if matches!(
                                                    event.keystroke.key.as_str(),
                                                    "enter" | "space"
                                                ) {
                                                    this.change_code_language(
                                                        &key_name, window, cx,
                                                    );
                                                    cx.stop_propagation();
                                                } else if event.keystroke.key == "escape" {
                                                    this.close_code_language_menu(window, cx);
                                                    cx.stop_propagation();
                                                }
                                            },
                                        ))
                                        .child(SharedString::from(display.to_owned()))
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl NativeDocumentWindow {
    /// 把当前主题配色推送给代码语言搜索框。
    pub(super) fn push_code_menu_colors(&self, colors: ChromeColors, cx: &mut Context<Self>) {
        if let Some(menu) = &self.code_language_menu {
            menu.search
                .update(cx, |field, cx| field.set_colors(colors, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ClipboardItem, clipboard_confirms_copy};

    #[test]
    fn copy_verification_rejects_identical_text_from_an_earlier_write() {
        let item = ClipboardItem::new_string_with_metadata("a\nb".into(), "first".into());
        assert!(clipboard_confirms_copy(&item, "first", "a\nb"));
        assert!(!clipboard_confirms_copy(&item, "second", "a\nb"));
        assert!(!clipboard_confirms_copy(&item, "first", "a\nb\n"));
        let blank = ClipboardItem::new_string_with_metadata(String::new(), "blank".into());
        assert!(clipboard_confirms_copy(&blank, "blank", ""));
    }
}
