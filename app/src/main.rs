//! 应用入口。内部渲染与许可证命令先于语言检测和原生窗口初始化。

use std::{path::PathBuf, process::ExitCode};

use aline_app_core::{Locale, Translator};

const FORMULA_NOTICES: &str = concat!(
    include_str!("../../crates/aline-plugin/licenses/latex-rust/NOTICE"),
    "\n",
    include_str!("../../crates/aline-plugin/licenses/latex-rust/OFL.txt"),
    "\n",
    include_str!("../../crates/aline-plugin/licenses/latex-rust/dvipsnames-header.txt"),
    "\n",
    include_str!("../../crates/aline-plugin/licenses/latex-rust/LPPL-1.3c.txt"),
    "\n",
    include_str!("../../crates/aline-plugin/licenses/latex-rust/LICENSE-MIT"),
    "\n",
    include_str!("../../crates/aline-plugin/licenses/latex-rust/LICENSE-APACHE"),
    "\n",
    include_str!("../../crates/aline-ui/src/render_assets/LICENSE-MIT"),
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LocaleSelection {
    locale: Locale,
    fallback_used: bool,
}

fn system_locale() -> LocaleSelection {
    select_locale(sys_locale::get_locales())
}

fn select_locale<T: AsRef<str>>(tags: impl IntoIterator<Item = T>) -> LocaleSelection {
    let locale = tags
        .into_iter()
        .next()
        .and_then(|tag| locale_from_tag(tag.as_ref()));
    LocaleSelection {
        locale: locale.unwrap_or(Locale::En),
        fallback_used: locale.is_none(),
    }
}

fn locale_from_tag(tag: &str) -> Option<Locale> {
    let language = tag.split(['-', '_']).next()?;
    if language.eq_ignore_ascii_case("zh") {
        Some(Locale::ZhCn)
    } else if language.eq_ignore_ascii_case("en") {
        Some(Locale::En)
    } else {
        None
    }
}

fn settings_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        home.is_absolute()
            .then(|| home.join("Library/Application Support/Aline/settings.toml"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn instance_error_key(error: aline::platform::single_instance::InstanceError) -> &'static str {
    use aline::platform::single_instance::InstanceError;

    match error {
        InstanceError::Permission => "app.instance_permission",
        // AckMalformed 可能在请求已执行后发生；其余协议错误都在服务端执行前拒绝。
        InstanceError::Unconfirmed
        | InstanceError::Protocol(aline::platform::single_instance::ProtocolError::AckMalformed) => {
            "app.instance_unconfirmed"
        }
        _ => "app.instance_failed",
    }
}

#[cfg(target_os = "macos")]
fn rejection_message_key(ack: &aline::platform::single_instance::InstanceAck) -> &'static str {
    // 主实例已收到请求但窗口层无法在时限内确认：语义是「无法确认」，不是拒绝。
    if ack.detail() == aline::platform::instance_host::HOST_UNCONFIRMED_DETAIL {
        "app.instance_unconfirmed"
    } else {
        "app.instance_rejected"
    }
}

#[cfg(target_os = "macos")]
fn instance_message(locale: Locale, key: &str) -> String {
    Translator::embedded(locale)
        .map_err(|error| error.to_string())
        .and_then(|translator| translator.t(key).map_err(|error| error.to_string()))
        .unwrap_or_else(|error| error)
}

/// macOS 启动入口：先竞选实例；主实例把转交端口装进 UI，转交进程只确认回执。
#[cfg(target_os = "macos")]
fn run_macos_application(
    selection: LocaleSelection,
    inputs: Vec<std::ffi::OsString>,
) -> Result<(), String> {
    use aline::platform::instance_host::{self, InstanceLaunch};
    use aline::platform::single_instance::{
        AckOutcome, InstancePaths, InstanceTiming, next_request_id, send_request,
    };

    let settings = settings_path();
    let requests = aline_ui::HostOpenRequests::new();
    // 只有取得选主资格才可建立可写窗口；端点配置失败时直接返回诊断。
    let directory = settings
        .as_deref()
        .and_then(std::path::Path::parent)
        .ok_or_else(|| instance_message(selection.locale, "app.instance_failed"))?;
    let paths = InstancePaths::new(directory.to_path_buf())
        .map_err(|error| instance_message(selection.locale, instance_error_key(error)))?;
    let timing = InstanceTiming::default();
    match instance_host::start_host(&paths, timing, &requests) {
        Ok(InstanceLaunch::Primary(host)) => {
            let services = aline_ui::PlatformServices::new(std::sync::Arc::new(
                aline::platform::dialogs::MacTrashService,
            ));
            let result = aline_ui::run_application_with_host_and_services(
                selection.locale,
                selection.fallback_used,
                settings.as_deref(),
                &inputs,
                &requests,
                services,
            );
            drop(host);
            result
        }
        Ok(InstanceLaunch::Contender(mut stream)) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let request = instance_host::request_for_inputs(&inputs, &cwd)
                .map_err(|_| instance_message(selection.locale, "app.instance_invalid_input"))?;
            match send_request(&mut stream, next_request_id(), &request, timing.io_timeout) {
                Ok(ack) if ack.outcome() == AckOutcome::Rejected => Err(instance_message(
                    selection.locale,
                    rejection_message_key(&ack),
                )),
                Ok(_) => Ok(()),
                Err(error) => Err(instance_message(
                    selection.locale,
                    instance_error_key(error),
                )),
            }
        }
        Err(error) => Err(instance_message(
            selection.locale,
            instance_error_key(error),
        )),
    }
}

/// 命令行分派：内部命令优先，其余参数全部保留给应用打开路由。
#[derive(Debug, Eq, PartialEq)]
enum CliCommand {
    /// 渲染 worker；其后的所有参数原样转交。
    RenderWorker(Vec<std::ffi::OsString>),
    /// 打印第三方声明；带附加参数时不是声明命令。
    ThirdPartyNotices,
    /// 启动应用；参数按平台原始编码保留。
    RunApplication(Vec<std::ffi::OsString>),
}

fn classify(args: impl IntoIterator<Item = std::ffi::OsString>) -> CliCommand {
    let mut args = args.into_iter();
    let Some(first) = args.next() else {
        return CliCommand::RunApplication(Vec::new());
    };
    if first == std::ffi::OsStr::new(aline_ui::render_worker::WORKER_FLAG) {
        return CliCommand::RenderWorker(args.collect());
    }
    let mut remaining = args.collect::<Vec<_>>();
    if first == std::ffi::OsStr::new("--third-party-notices") && remaining.is_empty() {
        return CliCommand::ThirdPartyNotices;
    }
    let mut inputs = Vec::with_capacity(remaining.len() + 1);
    inputs.push(first);
    inputs.append(&mut remaining);
    CliCommand::RunApplication(inputs)
}

fn main() -> ExitCode {
    match classify(std::env::args_os().skip(1)) {
        CliCommand::RenderWorker(args) => aline_ui::render_worker::run(
            args.into_iter(),
            std::io::stdin().lock(),
            std::io::stdout().lock(),
        ),
        CliCommand::ThirdPartyNotices => {
            let mut output = std::io::stdout().lock();
            if std::io::Write::write_all(&mut output, FORMULA_NOTICES.as_bytes())
                .and_then(|()| std::io::Write::flush(&mut output))
                .is_ok()
            {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        CliCommand::RunApplication(inputs) => {
            let selection = system_locale();
            #[cfg(target_os = "macos")]
            let result = run_macos_application(selection, inputs);
            #[cfg(not(target_os = "macos"))]
            let result = aline_ui::run_application_with_open_inputs(
                selection.locale,
                selection.fallback_used,
                settings_path().as_deref(),
                &inputs,
            );
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(message) => {
                    eprintln!("{message}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

#[cfg(test)]
mod cli_tests {
    use std::ffi::OsString;

    use super::{CliCommand, classify};

    fn strings(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn worker_flag_keeps_all_following_arguments_for_the_render_worker() {
        assert_eq!(
            classify(strings(&[
                aline_ui::render_worker::WORKER_FLAG,
                "note.md",
                "--third-party-notices"
            ])),
            CliCommand::RenderWorker(strings(&["note.md", "--third-party-notices"])),
            "worker 参数不得被应用打开路由消费"
        );
    }

    #[test]
    fn third_party_notices_requires_no_extra_arguments() {
        assert_eq!(
            classify(strings(&["--third-party-notices"])),
            CliCommand::ThirdPartyNotices
        );
        assert_eq!(
            classify(strings(&["--third-party-notices", "note.md"])),
            CliCommand::RunApplication(strings(&["--third-party-notices", "note.md"])),
            "带附加参数时不是声明命令，必须留给应用判定"
        );
    }

    #[test]
    fn file_arguments_preserve_order_and_platform_bytes() {
        #[cfg(unix)]
        let raw = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![b'n', 0xFF, b'.', b'm', b'd'])
        };
        #[cfg(not(unix))]
        let raw = OsString::from("note.md");
        assert_eq!(
            classify(vec![
                OsString::from("b.md"),
                raw.clone(),
                OsString::from("a.md")
            ]),
            CliCommand::RunApplication(vec![OsString::from("b.md"), raw, OsString::from("a.md")]),
            "参数顺序与非 UTF-8 字节必须保留"
        );
    }

    #[test]
    fn no_arguments_starts_the_application_without_open_inputs() {
        assert_eq!(
            classify(std::iter::empty::<OsString>()),
            CliCommand::RunApplication(Vec::new())
        );
    }
}

#[cfg(test)]
mod instance_tests {
    use aline::platform::single_instance::{InstanceError, ProtocolError};

    use super::instance_error_key;

    #[test]
    fn permission_and_unconfirmed_have_distinct_catalog_messages() {
        assert_eq!(
            instance_error_key(InstanceError::Permission),
            "app.instance_permission"
        );
        assert_eq!(
            instance_error_key(InstanceError::Unconfirmed),
            "app.instance_unconfirmed"
        );
        assert_eq!(
            instance_error_key(InstanceError::Io(std::io::ErrorKind::ConnectionRefused)),
            "app.instance_failed"
        );
    }

    #[test]
    fn malformed_ack_is_reported_as_unconfirmed() {
        assert_eq!(
            instance_error_key(InstanceError::Protocol(ProtocolError::AckMalformed)),
            "app.instance_unconfirmed",
            "回执无法解析时请求可能已执行，必须按无法确认处理"
        );
    }

    #[test]
    fn host_unconfirmed_rejection_reports_unconfirmed() {
        use aline::platform::instance_host::HOST_UNCONFIRMED_DETAIL;
        use aline::platform::single_instance::InstanceAck;

        assert_eq!(
            super::rejection_message_key(&InstanceAck::rejected(HOST_UNCONFIRMED_DETAIL)),
            "app.instance_unconfirmed"
        );
        assert_eq!(
            super::rejection_message_key(&InstanceAck::rejected("window-busy")),
            "app.instance_rejected"
        );
    }
}

#[cfg(test)]
mod locale_tests {
    use super::{LocaleSelection, locale_from_tag, select_locale, system_locale};
    use aline_app_core::Locale;

    #[test]
    fn language_tags_map_to_the_supported_catalogs() {
        assert_eq!(locale_from_tag("zh-Hans-CN"), Some(Locale::ZhCn));
        assert_eq!(locale_from_tag("zh_CN"), Some(Locale::ZhCn));
        assert_eq!(locale_from_tag("en-US"), Some(Locale::En));
        assert_eq!(locale_from_tag("fr-FR"), None);
        assert_eq!(locale_from_tag(""), None);
    }

    #[test]
    fn unsupported_first_preference_uses_visible_english_fallback() {
        assert_eq!(
            select_locale(["fr-FR", "zh-Hans-CN", "en-US"]),
            LocaleSelection {
                locale: Locale::En,
                fallback_used: true,
            }
        );
        assert_eq!(
            select_locale(["zh-Hans-CN", "en-US"]),
            LocaleSelection {
                locale: Locale::ZhCn,
                fallback_used: false,
            }
        );
        assert_eq!(
            select_locale(std::iter::empty::<&str>()),
            LocaleSelection {
                locale: Locale::En,
                fallback_used: true,
            }
        );
    }

    #[test]
    fn default_locale_reads_the_system_provider() {
        let tags = sys_locale::get_locales().collect::<Vec<_>>();
        let expected = tags.first().and_then(|tag| locale_from_tag(tag));
        assert_eq!(
            system_locale(),
            LocaleSelection {
                locale: expected.unwrap_or(Locale::En),
                fallback_used: expected.is_none(),
            }
        );
    }
}
