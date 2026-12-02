//! 从已校验主题发布原生文字样式、颜色和布局代次。

use std::rc::Rc;

use aline_app_core::{
    AppearanceMode, EffectiveEditor, EffectiveHighlight, ThemeFamily,
    theme::{ThemeMode, ThemeStyle, ThemeStyles},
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
    font_generation: u64,
    wrap: EditorWrap,
}

impl NativeDocumentWindow {
    pub(super) fn synchronize_appearance(&mut self, window: &Window, cx: &gpui::App) {
        let key = AppearanceKey {
            family: self.content_plugins.app_theme,
            mode: self.content_plugins.app_mode,
            highlight: self
                .content_plugins
                .plugins
                .highlight
                .then_some(self.content_plugins.highlight),
            font_generation: self.fonts.generation(),
            wrap: self.preferences.settings().effective().editor.into(),
        };
        let Some(themes) = &self.bundled_themes else {
            return;
        };
        if self.appearance_key == Some(key) {
            return;
        }
        let mode = ThemeMode::from_appearance(key.mode, false);
        let styles = themes.styles(key.family, mode, None);
        let highlight = key.highlight.map(|highlight| {
            themes.styles(
                highlight.resolve_theme(key.family),
                mode.for_highlight(highlight.code_mode),
                None,
            )
        });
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
