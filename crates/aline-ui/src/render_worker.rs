//! 带字节边界的一次性内部渲染入口。app 调用本入口前不初始化原生窗口。
//! 宿主仍需监督进程期限和退出。本模块不缓存、发布或访问文档文件。

use std::ffi::OsString;
use std::io::{Read, Write};
use std::process::ExitCode;

mod supervisor;

pub use aline_plugin::render_asset::{AssetRenderer, BuiltinDiagramTheme};
use aline_plugin::{
    diagram_theme::DiagramTheme,
    render_asset::{render_formula_svg, render_svg},
};
pub use aline_source::Cancellation;
#[cfg(target_os = "macos")]
pub(crate) use supervisor::execute_formula_color;
pub use supervisor::{ExecutionError, RenderLimits, execute, execute_custom_diagram};

use crate::media::{MediaBudget, sanitize_generated_svg};

/// 应用识别的内部启动参数。
pub const WORKER_FLAG: &str = "--internal-render-asset";

const MAX_INPUT: u64 = 1024 * 1024;
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
const MAX_PIXELS: u64 = 16_000_000;

/// 执行内部协议。参数为渲染器、源码字节、SVG 字节与像素三个上限。
/// 自定义主题请求末尾另传主题字节数，stdin 先传主题再传源码。
/// 退出非零时 stdout 不可采纳。
pub fn run(
    args: impl Iterator<Item = OsString>,
    mut input: impl Read,
    mut output: impl Write,
) -> ExitCode {
    let Some(request) = arguments(args) else {
        return ExitCode::from(2);
    };
    let custom = if let WorkerRenderer::Custom { theme_bytes } = request.renderer {
        let mut theme = vec![0; theme_bytes];
        if input.read_exact(&mut theme).is_err() {
            return ExitCode::from(1);
        }
        let Ok(theme) = DiagramTheme::parse(&theme) else {
            return ExitCode::from(5);
        };
        Some(theme)
    } else {
        None
    };
    let mut source = Vec::new();
    if input
        .take(request.source_limit + 1)
        .read_to_end(&mut source)
        .is_err()
    {
        return ExitCode::from(1);
    }
    if !within(source.len(), request.source_limit) {
        return ExitCode::from(3);
    }
    let Ok(source) = std::str::from_utf8(&source) else {
        return ExitCode::from(4);
    };
    let result = match (request.renderer, custom) {
        (WorkerRenderer::Builtin(renderer), _) => render_svg(renderer, source),
        (WorkerRenderer::FormulaColor(color), _) => render_formula_svg(source, color),
        (WorkerRenderer::Custom { .. }, Some(theme)) => theme.render_svg(source),
        _ => return ExitCode::from(5),
    };
    let Ok(svg) = result else {
        return ExitCode::from(5);
    };
    let Ok(svg) = sanitize_generated_svg(
        svg.as_bytes(),
        MediaBudget::new(
            request.svg_limit,
            request.pixel_limit,
            request.pixel_limit * 4,
            1,
        ),
    ) else {
        return ExitCode::from(6);
    };
    if !within(svg.bytes().len(), request.svg_limit) {
        return ExitCode::from(6);
    }
    if output
        .write_all(svg.bytes())
        .and_then(|()| output.flush())
        .is_err()
    {
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

#[derive(Clone, Copy)]
enum WorkerRenderer {
    Builtin(AssetRenderer),
    FormulaColor([u8; 3]),
    Custom { theme_bytes: usize },
}

struct WorkerRequest {
    renderer: WorkerRenderer,
    source_limit: u64,
    svg_limit: u64,
    pixel_limit: u64,
}

fn arguments(mut args: impl Iterator<Item = OsString>) -> Option<WorkerRequest> {
    let kind = args.next()?;
    let source_limit = positive_limit(args.next()?, MAX_INPUT)?;
    let svg_limit = positive_limit(args.next()?, MAX_OUTPUT)?;
    let pixel_limit = positive_limit(args.next()?, MAX_PIXELS)?;
    let renderer = match kind.to_str()? {
        "formula" => WorkerRenderer::Builtin(AssetRenderer::Formula),
        "formula-light-ink" => WorkerRenderer::Builtin(AssetRenderer::FormulaLightInk),
        kind if kind.starts_with("formula-color:") => {
            let digits = kind.strip_prefix("formula-color:")?;
            if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            let [_, red, green, blue] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
            WorkerRenderer::FormulaColor([red, green, blue])
        }
        "mermaid-light" => {
            WorkerRenderer::Builtin(AssetRenderer::Mermaid(BuiltinDiagramTheme::Light))
        }
        "mermaid-dark" => {
            WorkerRenderer::Builtin(AssetRenderer::Mermaid(BuiltinDiagramTheme::Dark))
        }
        "mermaid-custom" => {
            let theme_bytes = args.next()?.to_str()?.parse().ok()?;
            if !(1..=DiagramTheme::MAX_BYTES).contains(&theme_bytes) {
                return None;
            }
            WorkerRenderer::Custom { theme_bytes }
        }
        _ => return None,
    };
    args.next().is_none().then_some(WorkerRequest {
        renderer,
        source_limit,
        svg_limit,
        pixel_limit,
    })
}

fn positive_limit(value: OsString, maximum: u64) -> Option<u64> {
    let value = value.to_str()?.parse().ok()?;
    (1..=maximum).contains(&value).then_some(value)
}

fn within(bytes: usize, limit: u64) -> bool {
    u64::try_from(bytes).is_ok_and(|value| value <= limit)
}
