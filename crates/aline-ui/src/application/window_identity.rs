//! 应用级窗口身份分配：进程内递增，关闭后的编号不复用。
//!
//! 标签与会话身份引用该编号；迟到回执按身份判定归属，因此编号只增不减。

use std::cell::Cell;

use gpui::Global;

use crate::document::WindowId;

/// 进程级窗口编号分配器；由应用宿主在启动时装入 GPUI 全局。
#[derive(Default)]
pub(crate) struct WindowIdentity {
    next: Cell<u64>,
}

impl Global for WindowIdentity {}

impl WindowIdentity {
    /// 分配下一个窗口身份；编号从 1 开始，0 保留给未接线的合成身份。
    pub(crate) fn allocate(&self) -> WindowId {
        let value = self.next.get() + 1;
        self.next.set(value);
        WindowId::from_value(value)
    }
}

#[cfg(test)]
mod tests {
    use super::WindowIdentity;

    #[test]
    fn allocates_distinct_increasing_window_ids() {
        let identity = WindowIdentity::default();
        assert_eq!(identity.allocate().value(), 1, "首个窗口从 1 开始");
        assert_eq!(identity.allocate().value(), 2, "编号只增");
        let other = WindowIdentity::default();
        assert_eq!(other.allocate().value(), 1, "独立分配器各自从 1 开始");
    }
}
