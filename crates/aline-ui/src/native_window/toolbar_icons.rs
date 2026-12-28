//! 原生线性图标。只接收编译期自有路径，避免引入文件读取或外部资源。

use gpui::{Svg, prelude::*, px, rgb, rgba, svg};

/// 以原型的 24 单位画板、圆角笔画绘制，调用方按控件状态覆盖主题色。
pub(super) fn icon(path: &'static str) -> Svg {
    let data = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" d="{path}"/></svg>"#
    );
    svg()
        .data(data.as_bytes())
        .size(px(18.0))
        .flex_none()
        .text_color(rgb(super::tokens::TEXT))
}

struct IconTip(gpui::SharedString);

impl Render for IconTip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div()
            .max_w(px(320.))
            .bg(rgba(super::tokens::TOOLTIP_SURFACE))
            .text_color(rgb(super::tokens::INK_ON_DARK))
            .text_size(px(12.))
            .rounded_md()
            .px_2()
            .py_1()
            .child(self.0.clone())
    }
}

pub(super) fn tooltip(label: gpui::SharedString, cx: &mut gpui::App) -> gpui::AnyView {
    cx.new(|_| IconTip(label)).into()
}
