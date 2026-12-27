//! 主窗三段骨架的元素装配：工具栏行、内容区、状态栏行与表面配色。
//!
//! 几何一律取自 `geometry.rs`，这里不持有第二套数值，也不持有窗口状态；
//! 窗口、工具栏与画布分别沿用主题的语义色。

use std::sync::Arc;

use gpui::{Div, Image, ImageFormat, ObjectFit, SharedString, div, img, prelude::*, px, rgb};

use super::geometry::{CANVAS_INSET, STATUSBAR_HEIGHT, TOOLBAR_HEIGHT};
use super::{theme_style::NativeTheme, tokens};

/// 应用内品牌图标；与 `docs/assets/app-icon/aline.png` 同一文件，按目标尺寸缩放。
const BRAND_ICON: &[u8] = include_bytes!("../../../../docs/assets/app-icon/aline.png");

/// 构造应用内品牌图标；只在窗口创建时调用一次，渲染路径复用同一实例。
pub(super) fn brand_icon() -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, BRAND_ICON.to_vec()))
}

/// 工具栏行：macOS 左侧避开原生红绿灯；整行空白与间隙可拖动窗口。
pub(super) fn toolbar_row(theme: &NativeTheme) -> Div {
    window_drag_area(
        div()
            .h(px(TOOLBAR_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap(px(1.0))
            .pl(px(if cfg!(target_os = "macos") { 86. } else { 8. }))
            .pr(px(8.))
            .flex_none()
            .bg(rgb(theme.chrome("toolbar", tokens::SURFACE)))
            .overflow_hidden(),
    )
}

/// 窗口 chrome 区域（工具栏整行、侧栏品牌行、标签栏空白、设置页顶条）共用的拖动接管：
/// 左键按下开始窗口拖动，双击执行系统标题栏双击动作。按钮等可交互子元素在鼠标按下时
/// 调用 `prevent_default`（捕获阶段或自动聚焦），这里据此跳过，避免点按钮时误启动拖动。
pub(super) fn window_drag_area(area: Div) -> Div {
    area.when(cfg!(target_os = "macos"), |area| {
        area.on_mouse_down(gpui::MouseButton::Left, |event, window, _| {
            if window.default_prevented() {
                return;
            }
            if event.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
    })
}

/// 顶栏或设置页顶条中占满剩余宽度的空白；所在容器由 [`window_drag_area`] 接管拖动。
pub(super) fn title_bar_spacer() -> Div {
    div().flex_1().h_full()
}

/// 内容区：占据剩余高度，内部保留一排容器以便后续插入侧栏列。
pub(super) fn content_row(sidebar_visible: bool) -> Div {
    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_row()
        .pr(px(CANVAS_INSET))
        .pb(px(CANVAS_INSET))
        .when(!sidebar_visible, |row| row.pl(px(CANVAS_INSET)))
        .overflow_hidden()
}

/// 状态栏行：固定高度、左右内边距、次级文字。
pub(super) fn status_row(theme: &NativeTheme) -> Div {
    div()
        .h(px(STATUSBAR_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .gap_4()
        .px_3()
        .bg(rgb(theme.chrome("statusBar", tokens::SURFACE)))
        .flex_none()
        .rounded_b(px(12.))
        .text_size(px(11.5))
        .text_color(rgb(theme.chrome("muted", tokens::SECONDARY)))
        .overflow_hidden()
}

/// 侧栏应用品牌区：透明 PNG 图标与产品名，不二次加白底或圆角。
pub(super) fn brand(icon: Arc<Image>, name: SharedString) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_1()
        .flex_none()
        .child(
            img(icon)
                .w(px(23.0))
                .h(px(23.0))
                .object_fit(ObjectFit::Contain),
        )
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(name),
        )
}
