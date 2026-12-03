//! 通过应用二进制验证无窗口的内部协议，不依赖原生窗口或选择器。

use std::error::Error;
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn render(
    kind: &str,
    source: &[u8],
    source_budget: usize,
    svg_budget: &str,
    pixels: &str,
) -> Result<Output, Box<dyn Error>> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_aline"))
        .args([
            "--internal-render-asset",
            kind,
            &source_budget.to_string(),
            svg_budget,
            pixels,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().ok_or("stdin")?.write_all(source)?;
    Ok(child.wait_with_output()?)
}

#[test]
fn worker_returns_svg_for_formula_and_themed_mermaid() -> Result<(), Box<dyn Error>> {
    let formula = render("formula", br"\frac{x}{y}", 11, "65536", "2000000")?;
    assert!(formula.status.success(), "{:?}", formula.status);
    assert!(std::str::from_utf8(&formula.stdout)?.contains("<path"));

    let source = "flowchart TD\n A[开始] --> B[结束]\n".as_bytes();
    let light = render("mermaid-light", source, source.len(), "65536", "2000000")?;
    let dark = render("mermaid-dark", source, source.len(), "65536", "2000000")?;
    for asset in [&light, &dark] {
        assert!(asset.status.success(), "{:?}", asset.status);
        let svg = std::str::from_utf8(&asset.stdout)?;
        assert!(svg.contains("<svg") && svg.contains("<path"));
        assert!(asset.stderr.is_empty());
    }
    assert_ne!(light.stdout, dark.stdout);
    Ok(())
}

#[test]
fn worker_refuses_invalid_input_and_limits_without_svg() -> Result<(), Box<dyn Error>> {
    let formula = br"\frac{x}{y}";
    for (source, source_limit, svg_limit, pixels, exit) in [
        (formula.as_slice(), formula.len() - 1, "65536", "2000000", 3),
        (b"\xff".as_slice(), 1, "65536", "2000000", 4),
        (formula.as_slice(), formula.len(), "1", "2000000", 6),
        (formula.as_slice(), formula.len(), "65536", "1", 6),
    ] {
        let output = render("formula", source, source_limit, svg_limit, pixels)?;
        assert_eq!(output.status.code(), Some(exit));
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
    }
    Ok(())
}

#[test]
fn worker_keeps_builtin_c4_person_icon() -> Result<(), Box<dyn Error>> {
    let source = b"C4Context\n Person(u, \"User\")\n System(s, \"System\")\n Rel(u, s, \"Uses\")\n";
    let output = render("mermaid-light", source, source.len(), "65536", "2000000")?;
    assert!(output.status.success(), "{:?}", output.status);
    assert_eq!(
        std::str::from_utf8(&output.stdout)?
            .matches("<image")
            .count(),
        1
    );
    Ok(())
}

#[test]
fn built_binary_exposes_formula_notices() -> Result<(), Box<dyn Error>> {
    let result = Command::new(env!("CARGO_BIN_EXE_aline"))
        .arg("--third-party-notices")
        .output()?;
    assert!(result.status.success());
    let notice = std::str::from_utf8(&result.stdout)?;
    assert!(notice.contains("SIL OPEN FONT LICENSE"));
    assert!(notice.contains("THIS FILE HAS BEEN MODIFIED"));
    assert!(notice.contains("LaTeX Project Public License"));
    Ok(())
}

#[test]
fn supervisor_executes_and_enforces_deadline_and_cancellation() -> Result<(), Box<dyn Error>> {
    use aline_ui::render_worker::{
        AssetRenderer, BuiltinDiagramTheme, Cancellation, ExecutionError, RenderLimits, execute,
    };
    use std::fmt::Write as _;
    use std::path::Path;
    use std::time::Duration;

    let application = Path::new(env!("CARGO_BIN_EXE_aline"));
    let limits = RenderLimits {
        source_bytes: 65_536,
        svg_bytes: 1_048_576,
        pixels: 8_000_000,
        timeout: Duration::from_secs(5),
    };
    let output = execute(
        application,
        AssetRenderer::Formula,
        r"\frac{x}{y}",
        limits,
        &Cancellation::new(),
    )
    .map_err(|error| format!("{error:?}"))?;
    assert!(std::str::from_utf8(&output)?.contains("<path"));

    let mut graph = String::from("flowchart TD\n");
    for node in 0..1024 {
        writeln!(&mut graph, "  n{node}[步骤 {node}] --> n{}", node + 1)?;
    }
    let renderer = AssetRenderer::Mermaid(BuiltinDiagramTheme::Light);
    assert_eq!(
        execute(
            application,
            renderer,
            &graph,
            RenderLimits {
                timeout: Duration::from_millis(80),
                ..limits
            },
            &Cancellation::new()
        ),
        Err(ExecutionError::Deadline),
    );

    let cancel = Cancellation::new();
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(40));
            cancel.cancel();
        });
        execute(application, renderer, &graph, limits, &cancel)
    });
    assert_eq!(result, Err(ExecutionError::Cancelled));
    Ok(())
}

#[test]
fn supervised_diagram_revalidates_custom_theme_and_applies_its_palette()
-> Result<(), Box<dyn Error>> {
    use aline_ui::render_worker::{
        Cancellation, ExecutionError, RenderLimits, execute_custom_diagram,
    };
    use std::{path::Path, time::Duration};

    let application = Path::new(env!("CARGO_BIN_EXE_aline"));
    let limits = RenderLimits {
        source_bytes: 64 * 1024,
        svg_bytes: 1024 * 1024,
        pixels: 8_000_000,
        timeout: Duration::from_secs(10),
    };
    let source = "flowchart TD\n A[开始] --> B[结束]";
    let theme = include_bytes!("../../scripts/fixtures/m4-v03/samples/diagram-theme.json");
    let token = Cancellation::new();
    let svg = execute_custom_diagram(application, theme, source, limits, &token)
        .map_err(|error| format!("{error:?}"))?;
    assert!(std::str::from_utf8(&svg)?.contains("#bada55"));
    let theme_text = std::str::from_utf8(theme)?;
    for invalid_size in ["-1000", "3e38"] {
        let invalid = theme_text.replace(
            "\"font_size\": 16.0",
            &format!("\"font_size\": {invalid_size}"),
        );
        assert_ne!(invalid, theme_text);
        assert_eq!(
            execute_custom_diagram(application, invalid.as_bytes(), source, limits, &token),
            Err(ExecutionError::Refused)
        );
    }

    assert_eq!(
        execute_custom_diagram(
            application,
            b"{\"font_family\":\"url(1)\"}",
            source,
            limits,
            &token
        ),
        Err(ExecutionError::Refused)
    );
    assert_eq!(
        execute_custom_diagram(application, b"", source, limits, &token),
        Err(ExecutionError::Limits)
    );
    Ok(())
}

#[test]
fn formula_light_ink_keeps_explicit_glyph_colors() -> Result<(), Box<dyn Error>> {
    let source = br"x+\color{red}{y}";
    let result = render("formula-light-ink", source, 1024, "1048576", "8000000")?;
    assert!(result.status.success());
    let svg = std::str::from_utf8(&result.stdout)?;
    assert!(svg.contains("#ffffff"));
    assert!(svg.contains("#ff0000"));
    Ok(())
}

#[test]
fn formula_theme_color_preserves_explicit_formula_colors() -> Result<(), Box<dyn Error>> {
    let source = br"x+\color{red}{y}";
    let result = render("formula-color:abc123", source, 1024, "1048576", "8000000")?;
    assert!(result.status.success());
    let svg = std::str::from_utf8(&result.stdout)?;
    assert!(svg.contains("#abc123"));
    assert!(svg.contains("#ff0000"));

    let invalid = render("formula-color:abc12g", source, 1024, "1048576", "8000000")?;
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    Ok(())
}
