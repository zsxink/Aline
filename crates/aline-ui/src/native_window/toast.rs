//! 操作结果浮层：承载分类、浮层队列与浮层渲染。
//!
//! 职责：判断一个提示键该由顶部通知横幅还是底部操作结果浮层承载，维护可见
//! 浮层的队列与到期时刻，并渲染不抢焦点、不拦点击的覆盖层。
//!
//! 状态所有者：`ToastQueue` 由 `NativeDocumentWindow` 持有，本模块不持有窗口
//! 状态；承载分类表是提示键到承载面的唯一判据。
//!
//! 输入：提示键、已解析的文案与当前时刻；输出：承载判据、队列变更与浮层元素。
//! 消费方：主窗口的提示写入口与渲染装配。
//!
//! 禁止承担的副作用：不写文档、不改选区与历史、不发起任何外部操作；文案解析
//! 与版本归属组合由窗口侧在入队前完成，本模块只按已给定的文案绘制。

use std::time::{Duration, Instant};

use gpui::{AnyElement, SharedString, div, prelude::*, px, rgb};

use super::geometry::STATUSBAR_HEIGHT;
use super::theme_style::NativeTheme;
use super::tokens;

/// 提示承载面。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Carrier {
    /// 顶部通知横幅：粘性，承载失败、进行中、拒绝与需要用户操作的提示。
    Banner,
    /// 操作结果浮层：自动消失，承载操作完成结果。
    Toast,
}

/// 操作结果类提示键；表外键一律由横幅承载。
///
/// 表内键是"操作真实完成后"的回执。`document.recovery_restored` 不在表内：
/// 它是"尚未保存"的状态告示，恢复面板已在面板内显示同一反馈。
pub(super) const RESULT_KEYS: [&str; 19] = [
    "document.save_saved",
    "document.external_reloaded",
    "document.format_unchanged",
    "image.copy_done",
    "image.save_done",
    "image.copy_path_done",
    "diagram.imported",
    "diagram.deleted",
    "diagram.copy_done",
    "diagram.save_done",
    "theme.imported",
    "theme.refreshed",
    "export.done",
    "export.done_earlier",
    "sidebar.create_done",
    "sidebar.duplicate_done",
    "sidebar.copy_path_done",
    "sidebar.move_done",
    "sidebar.trash_done",
];

/// 提示键 → 承载面。表内为操作结果类，表外默认横幅。
pub(super) fn carrier(key: &str) -> Carrier {
    if RESULT_KEYS.contains(&key) {
        Carrier::Toast
    } else {
        Carrier::Banner
    }
}

/// 普通结果提示的停留时长。
const DEFAULT_DURATION: Duration = Duration::from_millis(2500);
/// 导出类提示的停留时长；该类提示带版本与草稿代次，需要读完整句。
const EXPORT_DURATION: Duration = Duration::from_secs(4);

/// 按提示键取停留时长。
pub(super) fn duration(key: &str) -> Duration {
    match key {
        "export.done" | "export.done_earlier" => EXPORT_DURATION,
        _ => DEFAULT_DURATION,
    }
}

/// 浮层距窗口底边的额外留白；浮层整体位于状态栏之上。
const BOTTOM_GAP: f32 = 12.;
/// 浮层文字尺寸。
const TEXT_SIZE: f32 = 13.;
/// 浮层最大宽度；导出类提示带版本归属，需要能完整显示。
const MAX_WIDTH: f32 = 420.;
/// 浮层最多行数。
const MAX_LINES: usize = 3;
/// 浮层圆角。
const RADIUS: f32 = 8.;
/// 浮层内边距。
const PADDING_X: f32 = 14.;
const PADDING_Y: f32 = 9.;

/// 一条操作结果浮层。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ToastEntry {
    /// 入队时已解析的文案；已含版本、草稿代次等归属信息。
    pub(super) text: SharedString,
    /// 到期时刻。
    expires: Instant,
    /// 入队序号；用于给浮层卡片生成稳定的无障碍节点标识。
    seq: u64,
}

/// 操作结果浮层队列；纯逻辑，不依赖 GPUI。
#[derive(Debug, Default)]
pub(super) struct ToastQueue {
    entries: Vec<ToastEntry>,
    next_seq: u64,
}

impl ToastQueue {
    /// 同时可见的条数上限；超出时丢弃最旧的一条。
    const MAX_VISIBLE: usize = 4;

    pub(super) fn new() -> Self {
        Self::default()
    }

    /// 入队一条浮层；文案须在入队时刻已解析。
    pub(super) fn push(&mut self, text: SharedString, duration: Duration, now: Instant) {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push(ToastEntry {
            text,
            expires: now + duration,
            seq,
        });
        if self.entries.len() > Self::MAX_VISIBLE {
            self.entries.remove(0);
        }
    }

    /// 丢弃已到期的条目。
    pub(super) fn expire(&mut self, now: Instant) {
        self.entries.retain(|entry| entry.expires > now);
    }

    /// 最近的到期时刻；无条目时为 `None`。
    pub(super) fn earliest_expiry(&self) -> Option<Instant> {
        self.entries.iter().map(|entry| entry.expires).min()
    }

    /// 当前条目；是否已过期由渲染侧按时刻判断。
    pub(super) fn entries(&self) -> &[ToastEntry] {
        &self.entries
    }
}

/// 渲染操作结果浮层覆盖层；无可见条目时返回 `None`。
///
/// 覆盖层不含遮罩、不调用 `occlude()`、不可聚焦，因此不拦点击也不抢焦点。
pub(super) fn render_toasts(
    theme: &NativeTheme,
    entries: &[ToastEntry],
    now: Instant,
) -> Option<AnyElement> {
    let visible = entries
        .iter()
        .filter(|entry| entry.expires > now)
        .collect::<Vec<_>>();
    if visible.is_empty() {
        return None;
    }
    Some(
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .justify_end()
            .items_center()
            .gap_2()
            .pb(px(STATUSBAR_HEIGHT + BOTTOM_GAP))
            .children(visible.iter().map(|entry| toast_card(theme, entry)))
            .into_any_element(),
    )
}

/// 单条浮层卡片。
fn toast_card(theme: &NativeTheme, entry: &ToastEntry) -> AnyElement {
    div()
        .id(SharedString::from(format!("toast-{}", entry.seq)))
        .role(gpui::Role::Status)
        .aria_label(entry.text.clone())
        .max_w(px(MAX_WIDTH))
        .line_clamp(MAX_LINES)
        .px(px(PADDING_X))
        .py(px(PADDING_Y))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(rgb(theme.chrome("border", tokens::BORDER)))
        .bg(rgb(theme.chrome("surface", tokens::SURFACE)))
        .shadow_md()
        .text_size(px(TEXT_SIZE))
        .text_color(rgb(theme.chrome("text", tokens::TEXT)))
        .child(entry.text.clone())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 结果类键归浮层，其余归横幅。
    #[test]
    fn result_keys_use_toast_and_others_use_banner() {
        for key in RESULT_KEYS {
            assert_eq!(carrier(key), Carrier::Toast, "{key} 应由浮层承载");
        }
        for key in [
            "document.save_failed",
            "document.save_conflict",
            "document.recovery_restored",
            "sidebar.error_io",
            "sidebar.create_done_x",
            "export.failed",
            "theme.importing",
            "",
        ] {
            assert_eq!(carrier(key), Carrier::Banner, "{key} 应由横幅承载");
        }
    }

    /// 导出类停留更久，其余取默认值。
    #[test]
    fn export_results_keep_longer_duration() {
        assert_eq!(duration("export.done"), EXPORT_DURATION);
        assert_eq!(duration("export.done_earlier"), EXPORT_DURATION);
        assert_eq!(duration("document.save_saved"), DEFAULT_DURATION);
    }

    /// 入队按时间先后排列，最新的在最靠近状态栏的位置。
    #[test]
    fn queue_keeps_arrival_order() {
        let now = Instant::now();
        let mut queue = ToastQueue::new();
        queue.push(SharedString::from("first"), DEFAULT_DURATION, now);
        queue.push(SharedString::from("second"), DEFAULT_DURATION, now);
        let texts = queue
            .entries()
            .iter()
            .map(|entry| entry.text.to_string())
            .collect::<Vec<_>>();
        assert_eq!(texts, vec!["first", "second"]);
    }

    /// 同键重复出现各自成条，互不抑制。
    #[test]
    fn repeated_key_keeps_every_entry() {
        let now = Instant::now();
        let mut queue = ToastQueue::new();
        queue.push(SharedString::from("已保存"), DEFAULT_DURATION, now);
        queue.push(SharedString::from("已保存"), DEFAULT_DURATION, now);
        assert_eq!(queue.entries().len(), 2);
    }

    /// 超出可见上限时丢弃最旧的一条。
    #[test]
    fn queue_drops_oldest_beyond_visible_limit() {
        let now = Instant::now();
        let mut queue = ToastQueue::new();
        for index in 0..ToastQueue::MAX_VISIBLE + 1 {
            queue.push(SharedString::from(index.to_string()), DEFAULT_DURATION, now);
        }
        assert_eq!(queue.entries().len(), ToastQueue::MAX_VISIBLE);
        assert_eq!(queue.entries()[0].text.to_string(), "1");
    }

    /// 到期条目被丢弃，未到期条目保留。
    #[test]
    fn expiry_drops_only_elapsed_entries() {
        let now = Instant::now();
        let mut queue = ToastQueue::new();
        queue.push(SharedString::from("short"), Duration::from_millis(10), now);
        queue.push(SharedString::from("long"), Duration::from_secs(60), now);
        queue.expire(now + Duration::from_millis(50));
        assert_eq!(queue.entries().len(), 1);
        assert_eq!(queue.entries()[0].text.to_string(), "long");
    }

    /// 不同时长的条目并存时，短条目到期后仍有一条更晚的到期时刻。
    ///
    /// 窗口侧据此在回调里再安排一次定时器；缺了这一步，后一条会挂在屏上
    /// 直到下一次无关重绘。
    #[test]
    fn mixed_durations_keep_a_later_expiry_after_the_first_one_elapses() {
        let now = Instant::now();
        let mut queue = ToastQueue::new();
        queue.push(SharedString::from("short"), DEFAULT_DURATION, now);
        queue.push(SharedString::from("long"), EXPORT_DURATION, now);
        assert_eq!(queue.earliest_expiry(), Some(now + DEFAULT_DURATION));
        queue.expire(now + DEFAULT_DURATION);
        assert_eq!(queue.entries().len(), 1);
        assert_eq!(queue.earliest_expiry(), Some(now + EXPORT_DURATION));
    }

    /// 最近到期时刻取队列中的最小值。
    #[test]
    fn earliest_expiry_is_the_minimum() {
        let now = Instant::now();
        let mut queue = ToastQueue::new();
        queue.push(SharedString::from("later"), Duration::from_secs(60), now);
        queue.push(SharedString::from("sooner"), Duration::from_millis(10), now);
        assert_eq!(
            queue.earliest_expiry(),
            Some(now + Duration::from_millis(10))
        );
    }

    /// 入队文案是快照，后续结算不改写已入队条目。
    #[test]
    fn queued_text_is_a_snapshot() {
        let now = Instant::now();
        let mut queue = ToastQueue::new();
        queue.push(
            SharedString::from("正文已导出。版本 3，草稿代次 1。"),
            DEFAULT_DURATION,
            now,
        );
        let snapshot = queue.entries()[0].text.clone();
        queue.push(
            SharedString::from("正文已导出。版本 9，草稿代次 4。"),
            DEFAULT_DURATION,
            now,
        );
        assert_eq!(queue.entries()[0].text, snapshot);
    }
}
