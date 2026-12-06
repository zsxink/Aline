//! 只读焦点几何查询。控件保存本帧外框与裁剪区，设置页使用自己的滚动句柄决定是否揭示。

use std::{cell::Cell, rc::Rc};

use gpui::{App, Bounds, Div, Entity, Pixels, Window, canvas, prelude::*};

#[derive(Clone, Copy)]
pub(super) struct FocusGeometry {
    pub(super) control: Bounds<Pixels>,
    pub(super) clip: Bounds<Pixels>,
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = m5_preferences, no_json, no_register)]
struct ReadFocusGeometry(Entity<Option<FocusGeometry>>);

/// 记录控件在当前窗口绘制坐标系中的外框，不改变布局、命中或焦点。
pub(super) fn report_focus_geometry(control: Div) -> Div {
    let geometry = Rc::new(Cell::new(None));
    let capture = geometry.clone();
    control
        .relative()
        .child(
            canvas(
                move |control, window, _| {
                    capture.set(Some(FocusGeometry {
                        control,
                        clip: window.content_mask().bounds,
                    }));
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .on_action(move |request: &ReadFocusGeometry, _, cx| {
            request.0.update(cx, |result, _| *result = geometry.get());
        })
}

/// 直接向当前焦点派发同步查询，避免被下一次焦点切换或关页过期。
pub(super) fn focused_geometry(window: &mut Window, cx: &mut App) -> Option<FocusGeometry> {
    let focus = window.focused(cx)?;
    let result = cx.new(|_| None);
    focus.dispatch_action(&ReadFocusGeometry(result.clone()), window, cx);
    *result.read(cx)
}
