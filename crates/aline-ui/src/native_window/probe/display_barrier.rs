//! M6 取证时隔开两个操作，不把 GPUI 帧回调当作已经上屏。
//!
//! 旧探针在提交后立刻输入；实机观察到显示器还滞后约 2–4 个刷新周期。
//! 这里留出六次独立平台帧请求，不用定时器模拟帧，不触发额外重绘。
//! 真正的判据仍是采集器里的 Metal 呈现区间；超出边界的样本依旧拒绝。

use std::cell::Cell;
use std::rc::{Rc, Weak};

use gpui::Window;

const FRAME_TURNS: u8 = 6;

/// 每个操作各自持有回调计数；操作退出即使上轮有未消费回调也无法推进下一轮。
pub(super) struct DisplayBarrier {
    pub(super) action_end_epoch_ns: u128,
    turns: Rc<Cell<u8>>,
}

impl DisplayBarrier {
    pub(super) fn start(window: &Window, action_end_epoch_ns: u128) -> Self {
        let turns = Rc::new(Cell::new(0));
        request_turn(window, Rc::downgrade(&turns));
        Self {
            action_end_epoch_ns,
            turns,
        }
    }

    pub(super) fn turns(&self) -> u8 {
        self.turns.get()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_barrier_requires_distinct_turns_and_isolates_expired_callbacks() {
        let barrier = DisplayBarrier {
            action_end_epoch_ns: 42,
            turns: Rc::new(Cell::new(0)),
        };
        let token = Rc::downgrade(&barrier.turns);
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
            turns: Rc::new(Cell::new(0)),
        };
        assert!(!advance(&token));
        assert_eq!(next.turns(), 0);
    }
}
