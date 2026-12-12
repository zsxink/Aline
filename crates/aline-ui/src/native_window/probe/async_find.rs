//! M6 查找只驱动真实面板。通用探针时限覆盖排队、工作线程、回传和定位，
//! 导航采纳后才请求显示帧；不能将面板初次打开误报为结果已经可见。
use super::super::{OpenFind, find_panel::FindPanel};
use super::{
    Context, EditorMode, FindDirection, M6Phase, NativeDocumentWindow, ProbeCase, ProbeState,
    StageTimer, StageTiming, Window,
};
use gpui::Entity;

pub(super) struct PendingFind {
    panel: Entity<FindPanel>,
    generation: u64,
    query: String,
    timer: StageTimer,
}

impl NativeDocumentWindow {
    pub(super) fn m6_start_find(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<PendingFind, String> {
        if self.find_panel.is_some() || query.is_empty() {
            return Err("search-unexpected-panel-or-empty-query".into());
        }
        let timer = StageTimer::start();
        self.open_find(&OpenFind, window, cx);
        let panel = self
            .find_panel
            .as_ref()
            .ok_or("search-panel-not-open")?
            .0
            .clone();
        let generation = panel.update(cx, |p, cx| p.probe_submit(query.to_owned().into(), cx));
        Ok(PendingFind {
            panel,
            generation,
            query: query.to_owned(),
            timer,
        })
    }

    fn m6_navigate_ready_find(
        &mut self,
        pending: &PendingFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<([StageTiming; 3], String)>, String> {
        let panel = &pending.panel;
        if self.find_panel.as_ref().is_none_or(|(p, _)| p != panel) {
            return Err("search-panel-replaced".into());
        }
        let Some(receipt) = panel
            .read(cx)
            .probe_ready(pending.generation, &pending.query, cx)?
        else {
            return Ok(None);
        };
        self.navigate_find(panel, FindDirection::Next, window, cx)
            .map_err(|e| format!("{e:?}"))?;
        let (count, hit) = panel
            .read(cx)
            .probe_first_hit(pending.generation)
            .ok_or("search-first-target-not-accepted")?;
        let core = self
            .state
            .session()
            .and_then(|s| s.document())
            .ok_or("no-document")?
            .core();
        let actual = core.current_selection();
        if actual.anchor() != hit.start || actual.head() != hit.end {
            return Err("search-selection-mismatch".into());
        }
        let mode = if core.mode() == EditorMode::Source {
            "source"
        } else {
            "visual"
        };
        Ok(Some((
            receipt,
            format!(
                "matches={count} mode={mode} hit={}:{} selection={}:{}",
                hit.start,
                hit.end,
                actual.anchor(),
                actual.head()
            ),
        )))
    }

    pub(super) fn m6_poll_find(
        &mut self,
        probe: &mut ProbeState,
        case: &ProbeCase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = probe.m6.as_mut() else {
            return;
        };
        let result = run
            .pending_find
            .as_ref()
            .ok_or_else(|| "search-missing-request".to_owned())
            .and_then(|p| self.m6_navigate_ready_find(p, window, cx));
        match result {
            Ok(None) => self.m6_check_timeout(probe, case, window, cx),
            Ok(Some((receipt, mut behavior))) => {
                if let (Some(find), Some(active)) = (run.pending_find.take(), run.active.as_mut()) {
                    active.stages.push(("find_processing", find.timer.finish()));
                    active.stages.extend(
                        ["find_queue", "find_worker", "find_delivery"]
                            .into_iter()
                            .zip(receipt),
                    );
                    if !case.condition.starts_with("m6-")
                        && let Some((legacy, _)) = behavior.split_once(" hit=")
                    {
                        behavior = legacy.to_owned();
                    }
                    active.behavior = behavior;
                    active.awaiting_parse = true;
                    run.phase = M6Phase::WaitingFrame;
                    probe.m6_arm_frame();
                    cx.notify();
                }
            }
            Err(error) => {
                if let Some(active) = run.active.as_mut() {
                    active.failure = true;
                    active.behavior = error;
                }
                self.m6_finish_active(probe, case, window, cx, Some("behavior-failure"));
            }
        }
    }
}
