//! M5 任务 1.2 最小实窗探针。
//!
//! 只使用锁定的 gpui-pre 0.3.9 在真实 macOS 窗口上记录平台生命周期事实：
//! 冷/热文件 URL、重新激活、原生文件拖入、关窗可否取消、菜单/快捷键/Dock
//! 退出。探针不读写用户文档、不参与产品判定；每行一条 JSON 事件，由
//! `scripts/probe_m5_window_lifecycle.py` 归一化后写入
//! `logs/validation/m5-application-shell/`。
//!
//! 配置从 `ALINE_M5_WINDOW_PROBE_CONFIG` 指向的文件读取（缺省为系统临时
//! 目录下的固定文件名），内容为三行：
//!
//! ```text
//! evidence=/绝对路径/evidence.jsonl
//! allow_close=0
//! quit_delay_ms=0
//! ```
//!
//! `allow_close=1` 时 `windowShouldClose` 返回 true，否则返回 false。
//! `quit_delay_ms` 让退出处理协程在记录 `app_quit` 后等待指定毫秒，用来实测
//! 锁定 GPUI 的 `SHUTDOWN_TIMEOUT` 上限与退出不可取消性。

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::{
    App, Application, Bounds, Context, ExternalPaths, KeyBinding, Menu, MenuItem, Modifiers,
    QuitMode, Render, Window, WindowBounds, WindowOptions, actions, div, px, rgb, size,
};
use gpui_macos::MacPlatform;

actions!(m5_window_probe, [QuitProbe]);

/// 把修饰键压成稳定字符串，便于证据里区分普通按键与快捷键。
fn modifiers_string(modifiers: &Modifiers) -> String {
    let mut parts = Vec::new();
    if modifiers.platform {
        parts.push("cmd");
    }
    if modifiers.control {
        parts.push("ctrl");
    }
    if modifiers.alt {
        parts.push("alt");
    }
    if modifiers.shift {
        parts.push("shift");
    }
    if modifiers.function {
        parts.push("fn");
    }
    parts.join("+")
}

/// 探针配置；缺文件或缺字段时直接失败，不产生伪造证据。
struct Config {
    evidence: PathBuf,
    allow_close: bool,
    quit_delay_ms: u64,
}

impl Config {
    fn load() -> Result<Self, String> {
        let path = std::env::var_os("ALINE_M5_WINDOW_PROBE_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("aline-m5-window-probe.conf"));
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("读取配置失败 {}: {error}", path.display()))?;
        let mut evidence = None;
        let mut allow_close = false;
        let mut quit_delay_ms = 0;
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("evidence=") {
                evidence = Some(PathBuf::from(value));
            } else if let Some(value) = line.strip_prefix("allow_close=") {
                allow_close = value == "1";
            } else if let Some(value) = line.strip_prefix("quit_delay_ms=") {
                quit_delay_ms = value.parse().map_err(|_| "quit_delay_ms 不是整数")?;
            }
        }
        let evidence = evidence.ok_or("配置缺少 evidence")?;
        if !evidence.is_absolute() {
            return Err("evidence 必须是绝对路径".to_owned());
        }
        Ok(Self {
            evidence,
            allow_close,
            quit_delay_ms,
        })
    }
}

/// 逐行 JSON 证据写入器；每次写入立即 flush，进程被退出信号终止也不丢行。
struct Evidence {
    file: File,
}

impl Evidence {
    fn open(path: &PathBuf) -> Result<Self, String> {
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .map_err(|error| format!("打开证据文件失败 {}: {error}", path.display()))?;
        Ok(Self { file })
    }

    fn line(&mut self, event: &str, fields: &str) {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis())
            .unwrap_or(0);
        let _ = writeln!(
            self.file,
            "{{\"event\":\"{event}\",\"ts_ms\":{ts_ms}{fields}}}"
        );
        let _ = self.file.flush();
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn json_strings(values: &[String]) -> String {
    values
        .iter()
        .map(|value| json_string(value))
        .collect::<Vec<_>>()
        .join(",")
}

/// 窗口根视图：显示累计按键数，作为「取消关窗后仍可继续输入」的可见状态。
struct ProbeView {
    evidence: Rc<std::cell::RefCell<Evidence>>,
    keys: u64,
}

impl Render for ProbeView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let evidence = self.evidence.clone();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x111111))
            .child(format!("keys: {}", self.keys))
            .on_drop::<ExternalPaths>(move |paths: &ExternalPaths, _window, _cx| {
                let paths = paths
                    .paths()
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                evidence
                    .borrow_mut()
                    .line("drop", &format!(",\"paths\":[{}]", json_strings(&paths)));
            })
    }
}

fn main() {
    let config = match Config::load() {
        Ok(config) => config,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let evidence = match Evidence::open(&config.evidence) {
        Ok(evidence) => Rc::new(std::cell::RefCell::new(evidence)),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    evidence.borrow_mut().line(
        "started",
        &format!(
            ",\"pid\":{},\"allow_close\":{},\"quit_delay_ms\":{},\"args\":[{}]",
            std::process::id(),
            config.allow_close,
            config.quit_delay_ms,
            json_strings(
                &std::env::args_os()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            )
        ),
    );

    let allow_close = config.allow_close;
    let quit_delay_ms = config.quit_delay_ms;
    let platform: Rc<dyn gpui::Platform> = Rc::new(MacPlatform::new(false));
    let application = Application::with_platform(platform).with_quit_mode(QuitMode::Explicit);
    {
        let evidence = evidence.clone();
        application.on_open_urls(move |urls: Vec<String>| {
            evidence
                .borrow_mut()
                .line("open_urls", &format!(",\"urls\":[{}]", json_strings(&urls)));
        });
    }
    {
        let evidence = evidence.clone();
        application.on_reopen(move |_cx: &mut App| {
            evidence.borrow_mut().line("reopen", "");
        });
    }
    application.run(move |cx: &mut App| {
        {
            // 产品需要自己提供退出菜单项与 Cmd+Q 绑定：锁定后端不会凭空生成
            // 带 Quit 菜单项的主菜单，没有菜单项时 Cmd+Q 只是一次普通按键。
            cx.bind_keys([KeyBinding::new("cmd-q", QuitProbe, None)]);
            cx.set_menus(vec![
                Menu::new("Aline M5 Window Probe")
                    .items([MenuItem::action("退出 Aline M5 Window Probe", QuitProbe)]),
            ]);
            let evidence = evidence.clone();
            cx.on_action(move |_: &QuitProbe, cx: &mut App| {
                evidence.borrow_mut().line("quit_action", "");
                cx.quit();
            });
        }
        {
            let evidence = evidence.clone();
            cx.on_app_quit(move |cx| {
                evidence
                    .borrow_mut()
                    .line("app_quit", &format!(",\"delay_ms\":{quit_delay_ms}"));
                // 退出处理协程最多获得 SHUTDOWN_TIMEOUT（200ms）；超时的
                // 协程被丢弃，quit 照常完成且无法取消。记录协程是否跑完。
                let timer = cx
                    .background_executor()
                    .timer(Duration::from_millis(quit_delay_ms));
                let evidence = evidence.clone();
                async move {
                    timer.await;
                    evidence.borrow_mut().line("app_quit_handler_done", "");
                }
            })
            .detach();
        }
        {
            let evidence = evidence.clone();
            cx.on_window_closed(move |_cx, window_id| {
                evidence.borrow_mut().line(
                    "window_closed",
                    &format!(",\"window_id\":{}", window_id.as_u64()),
                );
            })
            .detach();
        }
        let entity = cx.new(|_cx| ProbeView {
            evidence: evidence.clone(),
            keys: 0,
        });
        {
            let evidence = evidence.clone();
            let weak = entity.downgrade();
            cx.observe_keystrokes(move |event, _window, cx| {
                // 先更新视图计数再记录：证据里的 keys 是本次按键后的累计值，
                // 用来证明取消关窗后输入仍然进入视图状态。
                let keys = weak
                    .update(cx, |view, cx| {
                        view.keys += 1;
                        cx.notify();
                        view.keys
                    })
                    .ok();
                let keys_field = keys
                    .map(|keys| format!(",\"keys\":{keys}"))
                    .unwrap_or_default();
                evidence.borrow_mut().line(
                    "keystroke",
                    &format!(
                        ",\"key\":{},\"modifiers\":{}{keys_field}",
                        json_string(&event.keystroke.key),
                        json_string(&modifiers_string(&event.keystroke.modifiers))
                    ),
                );
            })
            .detach();
        }
        let bounds = Bounds::centered(None, size(px(520.0), px(320.0)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..WindowOptions::default()
            },
            {
                let evidence = evidence.clone();
                move |window, cx| {
                    window.set_window_title("Aline M5 Window Probe");
                    window.on_window_should_close(cx, move |_window, _cx| {
                        evidence
                            .borrow_mut()
                            .line("should_close", &format!(",\"allow\":{allow_close}"));
                        allow_close
                    });
                    entity.clone()
                }
            },
        );
        match opened {
            Ok(_) => evidence.borrow_mut().line("window_opened", ""),
            Err(error) => {
                evidence.borrow_mut().line(
                    "window_failed",
                    &format!(",\"error\":{}", json_string(&error.to_string())),
                );
                std::process::exit(3);
            }
        }
        cx.activate(true);
    });
}
