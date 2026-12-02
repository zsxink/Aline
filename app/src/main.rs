//! 应用入口。内部渲染与许可证命令先于语言检测和原生窗口初始化。

use std::{path::PathBuf, process::ExitCode};

use aline_app_core::Locale;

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

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.as_deref() == Some(std::ffi::OsStr::new(aline_ui::render_worker::WORKER_FLAG)) {
        return aline_ui::render_worker::run(
            args,
            std::io::stdin().lock(),
            std::io::stdout().lock(),
        );
    }
    if command.as_deref() == Some(std::ffi::OsStr::new("--third-party-notices"))
        && args.next().is_none()
    {
        let mut output = std::io::stdout().lock();
        return if std::io::Write::write_all(&mut output, FORMULA_NOTICES.as_bytes())
            .and_then(|()| std::io::Write::flush(&mut output))
            .is_ok()
        {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let selection = system_locale();
    match aline_ui::run_application_with_settings(
        selection.locale,
        selection.fallback_used,
        settings_path().as_deref(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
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
