//! M6 显式封口：共享生产入口的冻结、后台执行与受检发布；不伪造下一次按键。
//! 只在独占探针用例启用。即使回送迟到也不允许发布到下一个用例。
use std::thread;
use std::time::Instant;

use gpui::{Context, Window};

use super::{M6Op, M6Phase, NativeDocumentWindow, ProbeState, StageTimer};
use crate::native_window::editable_input::prepare_input_seal;

#[derive(Clone, Copy)]
struct SealTicket {
    case_index: usize,
    op_index: usize,
}

impl SealTicket {
    fn current(self, probe: &ProbeState) -> bool {
        probe.index == self.case_index
            && probe.m6.as_ref().is_some_and(|run| {
                run.phase == M6Phase::WaitingCommit
                    && run.index == self.op_index
                    && run.active.as_ref().is_some_and(|active| {
                        active.op == M6Op::Commit
                            && active.op_index == self.op_index
                            && !active.failure
                            && Instant::now() < active.deadline
                    })
            })
    }
}

impl NativeDocumentWindow {
    pub(super) fn m6_start_seal(
        &mut self,
        probe: &mut ProbeState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let ticket = SealTicket {
            case_index: probe.index,
            op_index: probe.m6.as_ref().ok_or("no-run")?.index,
        };
        if !ticket.current(probe) || self.has_unsettled_input() || self.input_task.is_some() {
            return Err("seal-not-exclusive".to_owned());
        }
        let ui = thread::current().id();
        let total = StageTimer::start();
        let freeze = StageTimer::start();
        let now = self.now_millis();
        let document = self
            .state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or("no-document")?;
        let identity = document
            .input_identity()
            .map_err(|error| format!("{error:?}"))?;
        let current = document
            .current_snapshot()
            .map_err(|error| format!("{error:?}"))?;
        let job = prepare_input_seal(&identity, &current, document, now)
            .map_err(|error| format!("{error:?}"))?
            .ok_or("seal-no-draft")?;
        probe.m6_push_stage("seal_freeze", freeze.finish());
        let queue = StageTimer::start();
        self.dispatch_native_input(
            window,
            cx,
            async move {
                let queued = queue.finish();
                let distinct = thread::current().id() != ui;
                let worker = StageTimer::start();
                // 即使执行器退化到 UI，也不能在 UI 上执行全文解析。
                let result = distinct.then(|| job.run());
                (queued, worker.finish(), result, StageTimer::start())
            },
            move |this, (queued, engine, result, back), window, cx| {
                let delivery = back.finish();
                if !this
                    .probe
                    .as_ref()
                    .is_some_and(|state| ticket.current(state))
                {
                    return;
                }
                let publish = StageTimer::start();
                let outcome = match result {
                    Some(Ok(prepared))
                        if !this.has_unsettled_input() && thread::current().id() == ui =>
                    {
                        this.publish_native(prepared)
                            .map_err(|error| format!("{error:?}"))
                    }
                    Some(Err(error)) => Err(format!("{error:?}")),
                    _ => Err("seal-wrong-thread-or-interleaved".to_owned()),
                };
                let published = publish.finish();
                let completed = total.finish();
                let revision = this
                    .state
                    .session()
                    .and_then(|s| s.document())
                    .map(|d| d.core().version().revision().value());
                let success = matches!(outcome, Ok((true, false, false))) && revision.is_some();
                if let Some(probe) = this.probe.as_mut() {
                    for (name, time) in [
                        ("seal_queue", queued),
                        ("seal_engine", engine),
                        ("seal_delivery", delivery),
                        ("seal_publish", published),
                        ("block_commit", completed),
                    ] {
                        probe.m6_push_stage(name, time);
                    }
                    if let Some(run) = probe.m6.as_mut()
                        && let Some(active) = run.active.as_mut()
                    {
                        active.failure = !success;
                        active.behavior = match (success, revision) {
                            (true, Some(n)) => format!("native-seal distinct-worker revision={n}"),
                            _ => format!("seal-failure={outcome:?}"),
                        };
                        run.phase = M6Phase::WaitingParse;
                    }
                }
                if success {
                    this.settle_probe_seal(window, cx);
                }
                cx.notify();
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_window::probe::tests::{probe, start_test_open};
    use std::time::Duration;

    #[test]
    fn seal_rejects_wrong_case_duplicate_and_late_delivery() -> Result<(), &'static str> {
        let mut probe = probe();
        start_test_open(&mut probe, false);
        let ticket = SealTicket {
            case_index: probe.index,
            op_index: 0,
        };
        let run = probe.m6.as_mut().ok_or("run")?;
        run.phase = M6Phase::WaitingCommit;
        let active = run.active.as_mut().ok_or("operation")?;
        active.deadline = Instant::now() + Duration::from_secs(10);
        assert!(!ticket.current(&probe));
        probe
            .m6
            .as_mut()
            .and_then(|r| r.active.as_mut())
            .ok_or("operation")?
            .op = M6Op::Commit;
        assert!(ticket.current(&probe));
        assert!(
            !SealTicket {
                case_index: probe.index + 1,
                ..ticket
            }
            .current(&probe)
        );
        assert!(
            !SealTicket {
                op_index: 1,
                ..ticket
            }
            .current(&probe)
        );
        probe.m6.as_mut().ok_or("run")?.phase = M6Phase::WaitingParse;
        assert!(!ticket.current(&probe));
        let run = probe.m6.as_mut().ok_or("run")?;
        run.phase = M6Phase::WaitingCommit;
        run.active.as_mut().ok_or("operation")?.deadline = Instant::now();
        assert!(!ticket.current(&probe));
        Ok(())
    }
}
