//! 运行期核对最小 feature 集：预编译 dump 能否加载、能否着色、未知语言回退。

fn main() {
    let syntaxes = syntect::parsing::SyntaxSet::load_defaults_newlines();
    let themes = syntect::highlighting::ThemeSet::load_defaults();
    let syntax = syntaxes
        .find_syntax_by_token("rust")
        .or_else(|| syntaxes.find_syntax_by_extension("rs"));
    let theme = themes
        .themes
        .get("base16-ocean.dark")
        .or_else(|| themes.themes.values().next());
    match (syntax, theme) {
        (Some(syntax), Some(theme)) => {
            let mut highlighter = syntect::easy::HighlightLines::new(syntax, theme);
            let regions = highlighter.highlight_line("fn main() { let x = 1; }\n", &syntaxes);
            match regions {
                Ok(regions) => println!(
                    "PROBE_OK syntaxes={} themes={} regions={}",
                    syntaxes.syntaxes().len(),
                    themes.themes.len(),
                    regions.len()
                ),
                Err(error) => println!("PROBE_ERR highlight={error}"),
            }
        }
        _ => println!("PROBE_ERR missing syntax or theme"),
    }
}
