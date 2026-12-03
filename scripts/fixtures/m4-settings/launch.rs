//! 原生设置验证宿主。仅注入测试专用设置路径，窗口与处理逻辑复用生产入口。

use std::path::PathBuf;

fn main() {
    let settings = std::env::args_os().nth(1).map(PathBuf::from);
    if let Err(error) = aline_ui::run_application_with_settings(
        aline_app_core::Locale::ZhCn,
        false,
        settings.as_deref(),
    ) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
