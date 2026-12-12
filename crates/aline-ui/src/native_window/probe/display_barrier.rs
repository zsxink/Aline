//! M6 取证时隔开两个操作，不把 GPUI 帧回调当作已经上屏。
//!
//! 旧探针在提交后立刻输入；实机观察到显示器还滞后约 2–4 个刷新周期。
//! 这里留出六次独立平台帧请求，不用定时器模拟帧，不触发额外重绘。
//! 真正的判据仍是采集器里的 Metal 呈现区间；超出边界的样本依旧拒绝。

use std::cell::Cell;
use std::rc::{Rc, Weak};

use gpui::Window;

use super::StageTimer;

const FRAME_TURNS: u8 = 6;

/// 每个操作各自持有回调计数；操作退出即使上轮有未消费回调也无法推进下一轮。
pub(super) struct DisplayBarrier {
    pub(super) action_end_epoch_ns: u128,
    turns: Option<Rc<Cell<u8>>>,
}

impl DisplayBarrier {
    pub(super) fn start(window: &Window, action_end_epoch_ns: u128) -> Self {
        let mut barrier = Self {
            action_end_epoch_ns,
            turns: None,
        };
        barrier.poll(window);
        barrier
    }

    /// 旧回调只持有弱引用；新候选出现时立即作废上一代计数，不移动动作结束点。
    pub(super) fn on_redraw(&mut self) {
        self.turns = None;
    }

    /// 在重绘返回事件循环后，再为同一个操作申请完整一轮独立的刷新机会。
    pub(super) fn poll(&mut self, window: &Window) -> bool {
        if let Some(token) = self.arm() {
            request_turn(window, token);
        }
        self.ready()
    }

    fn arm(&mut self) -> Option<Weak<Cell<u8>>> {
        if self.turns.is_some() {
            return None;
        }
        let turns = Rc::new(Cell::new(0));
        let token = Rc::downgrade(&turns);
        self.turns = Some(turns);
        Some(token)
    }

    pub(super) fn turns(&self) -> u8 {
        self.turns.as_ref().map_or(0, |turns| turns.get())
    }

    pub(super) fn ready(&self) -> bool {
        self.turns() == FRAME_TURNS
    }
}

fn request_turn(window: &Window, token: Weak<Cell<u8>>) {
    window.on_next_frame(move |window, _| {
        if advance(&token) {
            request_turn(window, token);
        }
    });
}

/// 只有本轮任务还存活且下一帧仍有需求时继续调度。
fn advance(token: &Weak<Cell<u8>>) -> bool {
    let Some(turns) = token.upgrade() else {
        return false;
    };
    turns.set(turns.get().saturating_add(1).min(FRAME_TURNS));
    turns.get() < FRAME_TURNS
}

/// 连接 trace 后的空窗口对照。只记录第一帧的提交身份，不能作为文档呈现样本。
pub(super) struct EmptyCalibration {
    started: StageTimer,
    first_frame: Option<u64>,
    barrier: Option<DisplayBarrier>,
}

impl EmptyCalibration {
    pub(super) fn new() -> Self {
        Self {
            started: StageTimer::start(),
            first_frame: None,
            barrier: None,
        }
    }

    pub(super) fn observe(&mut self, frame: Option<u64>) {
        if self.first_frame.is_none() {
            self.first_frame = frame;
        }
    }

    pub(super) fn ready(&mut self, window: &Window) -> bool {
        if self.first_frame.is_none() {
            return false;
        }
        self.barrier
            .get_or_insert_with(|| {
                DisplayBarrier::start(window, StageTimer::start().finish().started_epoch_ns)
            })
            .ready()
    }

    pub(super) fn receipt(self, run_id: &str, window_id: u64) -> Option<String> {
        let barrier = self.barrier?;
        let frame = self.first_frame?;
        if !barrier.ready() {
            return None;
        }
        let timing = self.started.finish();
        Some(format!(
            "kind=empty-calibration\trun_id={run_id}\tpid={}\twindow_id={window_id}\tframe_id={frame}\tstarted_epoch_ns={}\tcutoff_epoch_ns={}\tdisplay_turns={}",
            std::process::id(),
            timing.started_epoch_ns,
            timing.finished_epoch_ns,
            barrier.turns()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_calibration_cannot_relabel_a_later_redraw_or_finish_without_barrier() {
        let mut calibration = EmptyCalibration::new();
        calibration.observe(Some(4));
        calibration.observe(Some(5));
        assert_eq!(calibration.first_frame, Some(4));
        assert!(calibration.receipt("test", 1).is_none());
    }

    #[test]
    fn display_barrier_requires_distinct_turns_and_isolates_expired_callbacks() -> Result<(), String>
    {
        let mut barrier = DisplayBarrier {
            action_end_epoch_ns: 42,
            turns: None,
        };
        let token = barrier.arm().ok_or("first generation")?;
        for _ in 1..FRAME_TURNS {
            assert!(!barrier.ready());
            assert!(advance(&token));
        }
        assert!(!barrier.ready());
        assert!(!advance(&token));
        assert!(barrier.ready());
        drop(barrier);
        let next = DisplayBarrier {
            action_end_epoch_ns: 43,
            turns: None,
        };
        assert!(!advance(&token));
        assert_eq!(next.turns(), 0);
        Ok(())
    }

    #[test]
    fn redraw_discards_pending_or_finished_turns_without_moving_action_end() -> Result<(), String> {
        let mut barrier = DisplayBarrier {
            action_end_epoch_ns: 92_249_000,
            turns: None,
        };
        for completed in [FRAME_TURNS - 1, FRAME_TURNS] {
            let prior = barrier.arm().ok_or("original fence")?;
            for _ in 0..completed {
                advance(&prior);
            }
            assert_eq!(barrier.ready(), completed == FRAME_TURNS);
            barrier.on_redraw();
            assert!(!barrier.ready());
            let current = barrier.arm().ok_or("redraw fence")?;
            assert!(barrier.arm().is_none());
            assert!(!advance(&prior));
            assert_eq!(barrier.turns(), 0);
            for _ in 1..FRAME_TURNS {
                assert!(advance(&current));
                assert!(!barrier.ready());
            }
            assert!(!advance(&current));
            assert!(barrier.ready());
            assert_eq!(barrier.action_end_epoch_ns, 92_249_000);
            barrier.on_redraw();
        }
        Ok(())
    }
}
