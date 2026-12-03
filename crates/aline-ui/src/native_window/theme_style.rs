//! 从已校验主题发布原生文字样式、颜色和布局代次。

use std::rc::Rc;

use aline_app_core::{
    AppearanceMode, EffectiveEditor, EffectiveHighlight, ThemeFamily,
    theme::{ThemeMode, ThemePackage, ThemeStyle, ThemeStyles},
};
use gpui::{
    Font, FontFallbacks, FontWeight, Rgba, TextAlign, TextSystem, Window,
    WindowBackgroundAppearance, rgb,
};

use crate::fonts::{FontEnvironment, FontStatus};

use super::{
    NativeDocumentWindow,
    geometry::{BODY_FONT_SIZE, BODY_LINE_HEIGHT},
    text_field::ChromeColors,
    theme_assets::ThemeLibrary,
    tokens::{self, CodePalette},
};

#[derive(Clone)]
pub(super) struct NativeTheme {
    styles: Option<Rc<ThemeStyles>>,
    pub(super) generation: u64,
    body: Font,
    code: Font,
    ui: Font,
    headings: [Font; 6],
    code_palette: Option<CodePalette>,
    wrap: EditorWrap,
}

impl Default for NativeTheme {
    fn default() -> Self {
        Self {
            styles: None,
            generation: 0,
            body: Font::default(),
            code: gpui::font(default_monospace()),
            ui: Font::default(),
            headings: std::array::from_fn(|_| Font::default()),
            code_palette: None,
            wrap: EditorWrap::default(),
        }
    }
}

#[derive(Clone)]
pub(super) struct TextAppearance {
    pub(super) font: Font,
    pub(super) size: f32,
    pub(super) height: f32,
    pub(super) color: u32,
    pub(super) alignment: TextAlign,
    pub(super) wrap: bool,
}

#[derive(Clone, Copy)]
pub(super) enum TextRole {
    Source,
    Body,
    Heading(u8),
    Code,
    Table,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct EditorWrap {
    body: bool,
    source: bool,
    code: bool,
}

impl Default for EditorWrap {
    fn default() -> Self {
        Self {
            body: true,
            source: true,
            code: false,
        }
    }
}

impl From<EffectiveEditor> for EditorWrap {
    fn from(effective: EffectiveEditor) -> Self {
        Self {
            body: effective.body_wrap,
            source: effective.source_wrap,
            code: effective.code_wrap,
        }
    }
}

impl NativeTheme {
    fn resolve(
        styles: Rc<ThemeStyles>,
        highlight: Option<&ThemeStyle>,
        fonts: &FontEnvironment,
        system: &TextSystem,
        generation: u64,
    ) -> Self {
        let available = system.all_font_names();
        let markdown = styles.markdown();
        let application = styles.application();
        let selected = fonts.font();
        let body = if fonts.status() == FontStatus::Active {
            selected
        } else {
            resolve_font(
                markdown,
                &["typography", "bodyFamilies"],
                Font::default(),
                &available,
            )
        };
        let code = resolve_font(
            markdown,
            &["typography", "codeFamilies"],
            gpui::font(default_monospace()),
            &available,
        );
        let ui = resolve_font(
            application,
            &["typography", "uiFamilies"],
            Font::default(),
            &available,
        );
        let headings = std::array::from_fn(|index| {
            resolve_font(
                markdown,
                &[
                    "headings",
                    heading_key(u8::try_from(index + 1).unwrap_or(1)),
                    "families",
                ],
                body.clone(),
                &available,
            )
        });
        Self {
            code_palette: highlight.map(CodePalette::from_theme),
            wrap: EditorWrap::default(),
            styles: Some(styles),
            generation,
            body,
            code,
            ui,
            headings,
        }
    }

    pub(super) fn code_palette(&self) -> Option<CodePalette> {
        self.code_palette
    }

    fn markdown(&self) -> Option<&ThemeStyle> {
        self.styles.as_deref().map(ThemeStyles::markdown)
    }

    fn application(&self) -> Option<&ThemeStyle> {
        self.styles.as_deref().map(ThemeStyles::application)
    }

    pub(super) fn content(&self, path: &[&str], fallback: u32) -> u32 {
        self.markdown()
            .and_then(|style| style.color(path))
            .unwrap_or(fallback)
    }

    pub(super) fn chrome(&self, key: &str, fallback: u32) -> u32 {
        self.application()
            .and_then(|style| style.color(&["colors", key]))
            .unwrap_or(fallback)
    }

    /// 查找面板、插入对话框与其输入框使用的界面配色；缺项回退白天 token。
    pub(super) fn field_colors(&self) -> ChromeColors {
        let text = self.chrome("text", tokens::TEXT);
        let accent = self.chrome("accent", tokens::ACCENT);
        ChromeColors {
            surface: self.chrome("surface", tokens::SURFACE),
            text,
            secondary: self.chrome("muted", tokens::SECONDARY),
            border: self.chrome("border", tokens::BORDER),
            accent,
            accent_soft: (accent << 8) | 0x1A,
            hover: (text << 8) | 0x0D,
            danger: self.chrome("danger", tokens::ALERT_CAUTION),
        }
    }

    /// 链接聚焦底色：链接色加约 10% 透明度，`0xRRGGBBAA`。
    pub(super) fn link_focus(&self) -> u32 {
        (self.content(&["inline", "link", "color"], tokens::ACCENT) << 8) | 0x1A
    }

    pub(super) fn content_number(&self, path: &[&str], fallback: f32) -> f32 {
        visual_number(self.markdown(), path, fallback)
    }

    pub(super) fn content_flag(&self, path: &[&str], fallback: bool) -> bool {
        self.markdown()
            .and_then(|style| style.boolean(path))
            .unwrap_or(fallback)
    }

    pub(super) fn content_weight(&self, path: &[&str], fallback: FontWeight) -> FontWeight {
        weight(self.markdown(), path, fallback)
    }

    pub(super) fn ui_font(&self) -> Font {
        Font {
            weight: weight(
                self.application(),
                &["typography", "uiWeight"],
                FontWeight::NORMAL,
            ),
            ..self.ui.clone()
        }
    }

    pub(super) fn ui_size(&self) -> f32 {
        visual_number(self.application(), &["typography", "uiSize"], 14.0)
    }

    fn opacity(&self) -> f32 {
        visual_number(self.application(), &["window", "backgroundOpacity"], 1.0)
    }

    pub(super) fn window_background(&self) -> Rgba {
        let mut color = rgb(self.chrome("window", tokens::SURFACE));
        color.a = self.opacity();
        color
    }

    pub(super) fn text(&self, role: TextRole) -> TextAppearance {
        let content = |field| self.content(&["colors", field], tokens::TEXT);
        let dimension = |path: &[&str], fallback| self.content_number(path, fallback);
        let body = || TextAppearance {
            font: Font {
                weight: self.content_weight(&["typography", "bodyWeight"], FontWeight::NORMAL),
                ..self.body.clone()
            },
            size: dimension(&["typography", "bodySize"], BODY_FONT_SIZE),
            height: self.markdown().map_or(BODY_LINE_HEIGHT, |_| {
                dimension(&["typography", "bodySize"], BODY_FONT_SIZE)
                    * dimension(&["typography", "lineHeight"], 1.75)
            }),
            color: content("body"),
            alignment: align(self.markdown(), &["typography", "bodyAlign"]),
            wrap: self.wrap.body,
        };
        match role {
            TextRole::Body => body(),
            TextRole::Source => {
                let size = dimension(&["typography", "sourceSize"], BODY_FONT_SIZE);
                TextAppearance {
                    font: self.code.clone(),
                    size,
                    height: size * dimension(&["typography", "sourceLineHeight"], 1.75),
                    color: content("body"),
                    alignment: TextAlign::Left,
                    wrap: self.wrap.source,
                }
            }
            TextRole::Heading(level) => {
                let key = heading_key(level);
                let (default_size, default_height) = super::readonly_reader::heading_metrics(level);
                let size = dimension(&["headings", key, "size"], default_size);
                TextAppearance {
                    font: Font {
                        weight: self
                            .content_weight(&["headings", key, "weight"], FontWeight::SEMIBOLD),
                        ..self.headings[usize::from(level.clamp(1, 6) - 1)].clone()
                    },
                    size,
                    height: size
                        * dimension(
                            &["headings", key, "lineHeight"],
                            default_height / default_size,
                        ),
                    color: self.content(&["headings", key, "color"], content("body")),
                    alignment: align(self.markdown(), &["headings", key, "align"]),
                    wrap: self.wrap.body,
                }
            }
            TextRole::Code => {
                let size = dimension(&["codeBlock", "fontSize"], 13.0);
                TextAppearance {
                    font: self.code.clone(),
                    size,
                    height: size * dimension(&["codeBlock", "lineHeight"], 1.6),
                    color: self.content(&["codeBlock", "color"], content("body")),
                    alignment: TextAlign::Left,
                    wrap: self.wrap.code,
                }
            }
            TextRole::Table => TextAppearance {
                height: 14.0 * dimension(&["table", "rowLineHeight"], 1.65),
                size: 14.0,
                wrap: true,
                ..body()
            },
        }
    }
}

pub(super) const fn heading_key(level: u8) -> &'static str {
    match level {
        1 => "h1",
        2 => "h2",
        3 => "h3",
        4 => "h4",
        5 => "h5",
        _ => "h6",
    }
}

fn align(style: Option<&ThemeStyle>, path: &[&str]) -> TextAlign {
    match style.and_then(|style| style.text(path)) {
        Some("center") => TextAlign::Center,
        Some("right") => TextAlign::Right,
        // 锁定 GPUI 仅提供左、中、右，justify 在当前宿主按左对齐。
        _ => TextAlign::Left,
    }
}

fn weight(style: Option<&ThemeStyle>, path: &[&str], fallback: FontWeight) -> FontWeight {
    style
        .and_then(|style| style.integer(path))
        .and_then(|weight| u16::try_from(weight).ok())
        .map(|weight| FontWeight(f32::from(weight)))
        .unwrap_or(fallback)
}

// 样式数值已限定在 0..=1024，f64→f32 转换只丢精度而不改量级。
#[expect(
    clippy::cast_possible_truncation,
    reason = "样式数值已限定 0..=1024，f64→f32 只丢精度不改量级"
)]
fn visual_number(style: Option<&ThemeStyle>, path: &[&str], fallback: f32) -> f32 {
    // GPUI 布局使用 f32；拒绝将下溢/非有限值以及足以溢出整张列表高度的数值传入。
    style
        .and_then(|style| style.number(path))
        .filter(|number| (0.0..=1024.0).contains(number))
        .map(|number| number as f32)
        .filter(|number| {
            number.is_finite() && (*number == 0.0 && fallback == 0.0 || number.is_normal())
        })
        .unwrap_or_else(|| {
            // 透明度为零是有效的完全透明窗口背景。
            if path.ends_with(&["backgroundOpacity"])
                && style.and_then(|style| style.number(path)) == Some(0.0)
            {
                0.0
            } else {
                fallback
            }
        })
}

const fn default_monospace() -> &'static str {
    "Menlo"
}

fn resolve_font(style: &ThemeStyle, path: &[&str], fallback: Font, available: &[String]) -> Font {
    let platform = Font::default();
    let mut candidates = style.families(path).filter_map(|family| match family {
        "system-ui" | "sans-serif" => Some(platform.family.as_ref()),
        "monospace" => Some(default_monospace()),
        name => available
            .iter()
            .any(|available| available == name)
            .then_some(name),
    });
    let Some(family) = candidates.next() else {
        return fallback;
    };
    let remaining: Vec<String> = candidates.map(str::to_owned).collect();
    Font {
        family: family.to_owned().into(),
        fallbacks: (!remaining.is_empty()).then(|| FontFallbacks::from_fonts(remaining)),
        ..Font::default()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct AppearanceKey {
    family: ThemeFamily,
    mode: AppearanceMode,
    highlight: Option<EffectiveHighlight>,
    installed_content_generation: Option<u64>,
    installed_code_generation: Option<u64>,
    font_generation: u64,
    wrap: EditorWrap,
}

impl AppearanceKey {
    fn resolve_styles(
        self,
        themes: &ThemeLibrary,
        content: Option<&ThemePackage>,
        code: Option<&ThemePackage>,
    ) -> (Rc<ThemeStyles>, Option<Rc<ThemeStyles>>) {
        let mode = ThemeMode::from_appearance(self.mode, false);
        let content = themes.styles(self.family, mode, content);
        let code = self.highlight.map(|highlight| {
            themes.styles(
                highlight.resolve_theme(self.family),
                mode.for_highlight(highlight.code_mode),
                code,
            )
        });
        (content, code)
    }
}

impl NativeDocumentWindow {
    pub(super) fn synchronize_appearance(&mut self, window: &Window, cx: &gpui::App) {
        let Some(themes) = &self.bundled_themes else {
            return;
        };
        let highlight = self
            .content_plugins
            .plugins
            .highlight
            .then_some(self.content_plugins.highlight);
        let installed_content = self.active_content_package();
        let installed_code = highlight.and_then(|highlight| self.active_code_package(highlight));
        let key = AppearanceKey {
            family: self.content_plugins.app_theme,
            mode: self.content_plugins.app_mode,
            highlight,
            installed_content_generation: installed_content.map(|_| self.themes.generation()),
            installed_code_generation: installed_code.map(|_| self.themes.generation()),
            font_generation: self.fonts.generation(),
            wrap: self.preferences.settings().effective().editor.into(),
        };
        if self.appearance_key == Some(key) {
            return;
        }
        let (styles, highlight) = key.resolve_styles(themes, installed_content, installed_code);
        let generation = self.appearance.generation.saturating_add(1);
        self.appearance = NativeTheme::resolve(
            styles,
            highlight.as_deref().map(ThemeStyles::highlight),
            &self.fonts,
            cx.text_system().as_ref(),
            generation,
        );
        self.appearance.wrap = key.wrap;
        self.appearance_key = Some(key);
        self.plugins.advance_theme_generation();
        window.set_background_appearance(if self.appearance.opacity() < 1.0 {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        });
    }
}

#[cfg(test)]
mod tests {
    use aline_app_core::{
        HighlightModeChoice, HighlightThemeChoice,
        theme::{ThemeDocuments, ThemeError, ThemeOrigin},
    };

    use super::*;

    fn installed_theme(
        id: &str,
        background: &str,
        dark_code: &str,
        sepia_code: &str,
    ) -> Result<ThemePackage, ThemeError> {
        let manifest = format!(
            r#"{{"schemaVersion":1,"id":"{id}","name":"主题","version":"1.0.0",
                "files":{{"markdown":"markdown.json","application":"application.json",
                          "highlight":"highlight.json"}},
                "previews":{{"light":"previews/light.png","dark":"previews/dark.png",
                             "sepia":"previews/sepia.png"}}}}"#
        );
        let markdown =
            format!(r##"{{"common":{{"codeBlock":{{"background":"#{background}"}}}}}}"##);
        let application = format!(r##"{{"common":{{"colors":{{"window":"#{background}"}}}}}}"##);
        let highlight = format!(
            r##"{{"modes":{{"dark":{{"codeBlock":{{"background":"#{dark_code}"}}}},
                          "sepia":{{"codeBlock":{{"background":"#{sepia_code}"}}}}}}}}"##
        );
        ThemePackage::parse(
            ThemeDocuments {
                manifest: manifest.as_bytes(),
                markdown: markdown.as_bytes(),
                application: application.as_bytes(),
                highlight: highlight.as_bytes(),
            },
            ThemeOrigin::Installed,
        )
    }

    #[test]
    fn installed_styles_keep_content_and_code_package_modes_independent() -> Result<(), ThemeError>
    {
        let themes = ThemeLibrary::load()?;
        let content = installed_theme("sample-content", "123456", "234567", "345678")?;
        let code = installed_theme("sample-code", "456789", "56789a", "6789ab")?;
        let mut key = AppearanceKey {
            family: ThemeFamily::GitHub,
            mode: AppearanceMode::Sepia,
            highlight: Some(EffectiveHighlight {
                code_theme: HighlightThemeChoice::Fixed(ThemeFamily::GitHub),
                code_mode: HighlightModeChoice::Dark,
            }),
            installed_content_generation: Some(1),
            installed_code_generation: Some(1),
            font_generation: 0,
            wrap: EditorWrap::default(),
        };
        let (styles, highlight) = key.resolve_styles(&themes, Some(&content), Some(&code));
        assert_eq!(
            styles.application().color(&["colors", "window"]),
            Some(0x123456)
        );
        assert_eq!(
            styles.markdown().color(&["codeBlock", "background"]),
            Some(0x123456)
        );
        assert_eq!(
            styles.code_color(
                "background",
                highlight.as_deref().map(ThemeStyles::highlight)
            ),
            Some(0x56789a)
        );

        // 固定高亮家族失效后回到 GitHub，固定暗色保留。
        let (styles, highlight) = key.resolve_styles(&themes, Some(&content), None);
        let root_dark = themes.styles(ThemeFamily::GitHub, ThemeMode::Dark, None);
        assert_eq!(
            styles.code_color(
                "background",
                highlight.as_deref().map(ThemeStyles::highlight)
            ),
            root_dark.highlight().color(&["codeBlock", "background"])
        );

        key.highlight = Some(EffectiveHighlight {
            code_theme: HighlightThemeChoice::FollowApp,
            code_mode: HighlightModeChoice::FollowApp,
        });
        let (styles, highlight) = key.resolve_styles(&themes, Some(&content), Some(&content));
        assert_eq!(
            styles.code_color(
                "background",
                highlight.as_deref().map(ThemeStyles::highlight)
            ),
            Some(0x345678)
        );

        key.highlight = None;
        let (styles, highlight) = key.resolve_styles(&themes, Some(&content), None);
        assert!(highlight.is_none());
        assert_eq!(styles.code_color("background", None), Some(0x123456));
        Ok(())
    }
}
