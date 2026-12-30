//! 每窗口只记录失活时的正文归属。焦点句柄仍归 GPUI，选区、组合和历史仍归 DocCore。
//! 激活通知不主动聚焦；无论绘制还是平台回调，都要复验当前窗口、焦点、文档与输入帧。

use super::*;

#[derive(Default)]
pub(in crate::native_window) enum EditorFocus {
    #[default]
    Active,
    Away,
    Body(DocumentId, EditorMode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::native_window) enum BodyAccess {
    Hidden,
    Live,
    Static,
    Settling,
}

impl BodyAccess {
    pub(super) fn allows(self, intent: &InputIntent) -> bool {
        match self {
            Self::Live => true,
            Self::Settling => {
                matches!(intent, InputIntent::Replace(..))
                    || matches!(intent, InputIntent::Mark(_, text, _) if text.is_empty())
            }
            Self::Static | Self::Hidden => false,
        }
    }

    pub(super) fn registers(self) -> bool {
        matches!(self, Self::Live | Self::Settling)
    }
}

impl EditorFocus {
    /// 仅第一次正文失活可请求封口。组合期间保持原槽，等待平台自然结果。
    pub(super) fn transition(
        &mut self,
        active: bool,
        focused: bool,
        document: Option<&ReadonlyDocument>,
        busy: bool,
    ) -> bool {
        if active {
            *self = Self::Active;
            return false;
        }
        if !matches!(self, Self::Active) {
            return false;
        }
        *self = Self::Away;
        let Some(doc) =
            document.filter(|d| focused && d.is_editable() && d.core().is_document_alive())
        else {
            return false;
        };
        let core = doc.core();
        *self = Self::Body(core.document_id().clone(), core.mode());
        core.composition().is_none() && (core.open_block_draft().is_some() || busy)
    }

    pub(super) fn access(&self, active: bool, focused: bool, doc: &ReadonlyDocument) -> BodyAccess {
        let core = doc.core();
        if !focused || !doc.is_editable() || !core.is_document_alive() {
            return BodyAccess::Hidden;
        }
        match self {
            Self::Active if active => BodyAccess::Live,
            Self::Body(owner, mode)
                if !active && core.document_id() == owner && core.mode() == *mode =>
            {
                if core.composition().is_some() {
                    BodyAccess::Settling
                } else {
                    BodyAccess::Static
                }
            }
            _ => BodyAccess::Hidden,
        }
    }
}

impl NativeDocumentWindow {
    pub(in crate::native_window) fn editor_activation(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let seal = self.editor_focus.transition(
            window.is_window_active(),
            self.focus.is_focused(window),
            self.state.session().and_then(|s| s.document()),
            self.has_unsettled_input(),
        );
        if seal && let Some(doc) = self.state.session().and_then(|s| s.document()) {
            let owner = doc.core().document_id().clone();
            let input = ScheduledInput::new(InputIntent::Seal, self.input_millis());
            if let InputSubmission::Now(input) = self.input_scheduler.submit(&owner, input) {
                self.execute_focus_seal(input, window, cx);
            }
        }
        cx.notify();
    }

    /// 主动滚离编辑行后没有可见输入帧。封口只依赖文档身份，不寻址旧像素。
    pub(super) fn execute_focus_seal(
        &mut self,
        input: ScheduledInput,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self.state.session_mut().and_then(|s| s.document_mut()) else {
            return false;
        };
        if self.input_scheduler.document() != Some(doc.core().document_id())
            || doc.core().composition().is_some()
        {
            return false;
        }
        match focus_seal(doc, input.now_millis) {
            Ok(Some(job)) => {
                self.input_scheduler.start_direct(input);
                self.start_input_job(job, window, cx);
                true
            }
            Ok(None) => false,
            Err(error) => {
                self.show_edit_refusal(error, cx);
                cx.notify();
                false
            }
        }
    }

    pub(in crate::native_window) fn body_access(&self, window: &Window) -> BodyAccess {
        self.state
            .session()
            .and_then(|s| s.document())
            .map_or(BodyAccess::Hidden, |doc| {
                self.editor_focus.access(
                    window.is_window_active(),
                    self.focus.is_focused(window),
                    doc,
                )
            })
    }

    pub(super) fn frame_access(&self, frame: &InputFrame, window: &Window) -> BodyAccess {
        let access = self.body_access(window);
        let current = self
            .input_frame
            .as_ref()
            .or(self.composing_input_frame.as_ref());
        if current.is_some_and(|current| current.is_same(frame)) {
            access
        } else {
            BodyAccess::Hidden
        }
    }
}

pub(super) fn focus_seal(
    doc: &mut ReadonlyDocument,
    now_millis: u64,
) -> Result<Option<NativeInputJob>, DocError> {
    let identity = doc.input_identity()?;
    let current = doc.current_snapshot()?;
    prepare_input_seal(&identity, &current, doc, now_millis)
}
