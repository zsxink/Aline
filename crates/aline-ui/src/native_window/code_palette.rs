//! 代码高亮的独立家族/模式调色板与内容插件呈现配置（PLUGIN-05/08、PL-02）。
//!
//! 数值取自原型主题包（UI 实现参照），不是已冻结的产品默认值；任务 5.1
//! 接入真实主题解析后由主题资源替换。按 PL-02，本模块只提供“高亮开启时”
//! 的代码颜色：关闭、未知语言或解析失败的回退由阅读面决定；关闭时使用
//! 内容主题的普通代码表面，独立配置保留但暂停作用。
//!
//! 两维（家族、模式）各自独立解析“随应用/固定”：固定的维度不被应用外观
//! 变化覆盖，跟随的维度取应用当前值。字体、行高与布局不在本模块内，始终
//! 来自内容主题。

use aline_app_core::{
    AppearanceMode, EffectiveHighlight, EffectivePlugins, EffectiveSettings, HighlightModeChoice,
    HighlightThemeChoice, ThemeFamily,
};
use aline_plugin::SyntaxCategory;

/// 一种代码配色：`codeBlock.*` 表面色与 14 个 `syntax.*` 语义色。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CodePalette {
    /// 代码块背景（`codeBlock.background`）。
    pub(super) background: u32,
    /// 代码默认文字（`codeBlock.color`）。
    pub(super) color: u32,
    /// 代码块边框（`codeBlock.border`）。
    pub(super) border: u32,
    /// 行号文字（`codeBlock.lineNumberColor`）。
    pub(super) line_number_color: u32,
    /// 行号栏背景（`codeBlock.lineNumberBackground`）。
    pub(super) line_number_background: u32,
    comment: u32,
    keyword: u32,
    string: u32,
    number: u32,
    function: u32,
    type_name: u32,
    operator: u32,
    punctuation: u32,
    tag: u32,
    attribute: u32,
    variable: u32,
    macro_name: u32,
    inserted: u32,
    deleted: u32,
}

impl CodePalette {
    /// 返回语义类别的前景色；未识别字节由 `color` 绘制。
    pub(super) const fn syntax(self, category: SyntaxCategory) -> u32 {
        match category {
            SyntaxCategory::Comment => self.comment,
            SyntaxCategory::Keyword => self.keyword,
            SyntaxCategory::String => self.string,
            SyntaxCategory::Number => self.number,
            SyntaxCategory::Function => self.function,
            SyntaxCategory::Type => self.type_name,
            SyntaxCategory::Operator => self.operator,
            SyntaxCategory::Punctuation => self.punctuation,
            SyntaxCategory::Tag => self.tag,
            SyntaxCategory::Attribute => self.attribute,
            SyntaxCategory::Variable => self.variable,
            SyntaxCategory::Macro => self.macro_name,
            SyntaxCategory::Inserted => self.inserted,
            SyntaxCategory::Deleted => self.deleted,
        }
    }
}

/// 按家族与具体模式取调色板；`FollowSystem` 的解析归外观层，未解析时按浅色。
pub(super) const fn palette(family: ThemeFamily, mode: AppearanceMode) -> &'static CodePalette {
    match family {
        ThemeFamily::GitHub => match mode {
            AppearanceMode::Dark => &GITHUB_DARK,
            AppearanceMode::Sepia => &GITHUB_SEPIA,
            _ => &GITHUB_LIGHT,
        },
        ThemeFamily::Notion => match mode {
            AppearanceMode::Dark => &NOTION_DARK,
            AppearanceMode::Sepia => &NOTION_SEPIA,
            _ => &NOTION_LIGHT,
        },
        ThemeFamily::Vue => match mode {
            AppearanceMode::Dark => &VUE_DARK,
            AppearanceMode::Sepia => &VUE_SEPIA,
            _ => &VUE_LIGHT,
        },
        ThemeFamily::Feishu => match mode {
            AppearanceMode::Dark => &FEISHU_DARK,
            AppearanceMode::Sepia => &FEISHU_SEPIA,
            _ => &FEISHU_LIGHT,
        },
    }
}

/// 解析高亮开关与两维配置为调色板；关闭时返回 `None`（调用方回退内容主题）。
pub(super) fn resolve_code_palette(
    enabled: bool,
    highlight: EffectiveHighlight,
    app_theme: ThemeFamily,
    app_mode: AppearanceMode,
) -> Option<&'static CodePalette> {
    if !enabled {
        return None;
    }
    Some(palette(
        highlight.resolve_theme(app_theme),
        highlight.resolve_mode(app_mode),
    ))
}

/// 内容插件的宿主配置：六个开关、高亮两维与应用外观。
///
/// 设置页与主题服务（5.4）接入前由宿主以默认值构造，调试钩子可逐项推进，
/// 供 PL-02 固定/跟随矩阵与禁用保护取证。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ContentPluginConfig {
    /// 六个插件开关；本轮调试钩子只改 `table` 与 `highlight`。
    pub(super) plugins: EffectivePlugins,
    /// 高亮两维（家族、模式）。
    pub(super) highlight: EffectiveHighlight,
    /// 应用内容家族。
    pub(super) app_theme: ThemeFamily,
    /// 应用外观模式（已解析的具体值；调试钩子不产生“随系统”）。
    pub(super) app_mode: AppearanceMode,
}

impl Default for ContentPluginConfig {
    fn default() -> Self {
        Self {
            plugins: EffectiveSettings::default().plugins,
            highlight: EffectiveHighlight::default(),
            app_theme: ThemeFamily::GitHub,
            app_mode: AppearanceMode::Light,
        }
    }
}

impl ContentPluginConfig {
    /// 当前代码调色板；高亮关闭时为 `None`。
    pub(super) fn palette(&self) -> Option<&'static CodePalette> {
        resolve_code_palette(
            self.plugins.highlight,
            self.highlight,
            self.app_theme,
            self.app_mode,
        )
    }

    /// 表格增强开关；关闭只移除悬停快捷按钮。
    pub(super) const fn table_enhancements(&self) -> bool {
        self.plugins.table
    }

    /// 调试钩子：翻转高亮开关并返回新值。
    pub(super) fn toggle_highlight(&mut self) -> bool {
        self.plugins.highlight = !self.plugins.highlight;
        self.plugins.highlight
    }

    /// 调试钩子：翻转表格增强开关并返回新值。
    pub(super) fn toggle_table(&mut self) -> bool {
        self.plugins.table = !self.plugins.table;
        self.plugins.table
    }

    /// 调试钩子：按“随应用 → 四家族 → 随应用”推进代码主题维度。
    pub(super) fn cycle_code_theme(&mut self) -> HighlightThemeChoice {
        let next = match self.highlight.code_theme {
            HighlightThemeChoice::FollowApp => HighlightThemeChoice::Fixed(ThemeFamily::GitHub),
            HighlightThemeChoice::Fixed(ThemeFamily::GitHub) => {
                HighlightThemeChoice::Fixed(ThemeFamily::Notion)
            }
            HighlightThemeChoice::Fixed(ThemeFamily::Notion) => {
                HighlightThemeChoice::Fixed(ThemeFamily::Vue)
            }
            HighlightThemeChoice::Fixed(ThemeFamily::Vue) => {
                HighlightThemeChoice::Fixed(ThemeFamily::Feishu)
            }
            HighlightThemeChoice::Fixed(ThemeFamily::Feishu) => HighlightThemeChoice::FollowApp,
        };
        self.highlight.code_theme = next;
        next
    }

    /// 调试钩子：按“随应用 → 亮/暗/护眼 → 随应用”推进高亮模式维度。
    pub(super) fn cycle_code_mode(&mut self) -> HighlightModeChoice {
        let next = match self.highlight.code_mode {
            HighlightModeChoice::FollowApp => HighlightModeChoice::Light,
            HighlightModeChoice::Light => HighlightModeChoice::Dark,
            HighlightModeChoice::Dark => HighlightModeChoice::Sepia,
            HighlightModeChoice::Sepia => HighlightModeChoice::FollowApp,
        };
        self.highlight.code_mode = next;
        next
    }

    /// 调试钩子：按四家族 × 三模式推进应用外观，用于“跟随”维度取证。
    pub(super) fn cycle_appearance(&mut self) -> (ThemeFamily, AppearanceMode) {
        let next = match (self.app_theme, self.app_mode) {
            (ThemeFamily::GitHub, AppearanceMode::Light) => {
                (ThemeFamily::GitHub, AppearanceMode::Dark)
            }
            (ThemeFamily::GitHub, AppearanceMode::Dark) => {
                (ThemeFamily::GitHub, AppearanceMode::Sepia)
            }
            (ThemeFamily::GitHub, AppearanceMode::Sepia) => {
                (ThemeFamily::Notion, AppearanceMode::Light)
            }
            (ThemeFamily::Notion, AppearanceMode::Light) => {
                (ThemeFamily::Notion, AppearanceMode::Dark)
            }
            (ThemeFamily::Notion, AppearanceMode::Dark) => {
                (ThemeFamily::Notion, AppearanceMode::Sepia)
            }
            (ThemeFamily::Notion, AppearanceMode::Sepia) => {
                (ThemeFamily::Vue, AppearanceMode::Light)
            }
            (ThemeFamily::Vue, AppearanceMode::Light) => (ThemeFamily::Vue, AppearanceMode::Dark),
            (ThemeFamily::Vue, AppearanceMode::Dark) => (ThemeFamily::Vue, AppearanceMode::Sepia),
            (ThemeFamily::Vue, AppearanceMode::Sepia) => {
                (ThemeFamily::Feishu, AppearanceMode::Light)
            }
            (ThemeFamily::Feishu, AppearanceMode::Light) => {
                (ThemeFamily::Feishu, AppearanceMode::Dark)
            }
            (ThemeFamily::Feishu, AppearanceMode::Dark) => {
                (ThemeFamily::Feishu, AppearanceMode::Sepia)
            }
            (ThemeFamily::Feishu, AppearanceMode::Sepia) => {
                (ThemeFamily::GitHub, AppearanceMode::Light)
            }
            // 宿主只产生具体模式；“随系统”留给外观层解析，推进时按浅色起步。
            (family, AppearanceMode::FollowSystem) => (family, AppearanceMode::Light),
        };
        self.app_theme = next.0;
        self.app_mode = next.1;
        next
    }
}

const GITHUB_LIGHT: CodePalette = CodePalette {
    background: 0xF6F8FA,
    color: 0x1F2328,
    border: 0xD1D9E0,
    line_number_color: 0x59636E,
    line_number_background: 0xF6F8FA,
    comment: 0x59636E,
    keyword: 0xCF222E,
    string: 0x0A3069,
    number: 0x0550AE,
    function: 0x8250DF,
    type_name: 0x0969DA,
    operator: 0x1F2328,
    punctuation: 0x1F2328,
    tag: 0x0969DA,
    attribute: 0x8250DF,
    variable: 0x1F2328,
    macro_name: 0xCF222E,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
};

const GITHUB_DARK: CodePalette = CodePalette {
    background: 0x161B22,
    color: 0xF0F6FC,
    border: 0x3D444D,
    line_number_color: 0x9198A1,
    line_number_background: 0x161B22,
    comment: 0x9198A1,
    keyword: 0xFF7B72,
    string: 0xA5D6FF,
    number: 0x79C0FF,
    function: 0xD2A8FF,
    type_name: 0x79C0FF,
    operator: 0xF0F6FC,
    punctuation: 0xF0F6FC,
    tag: 0x7EE787,
    attribute: 0xD2A8FF,
    variable: 0xF0F6FC,
    macro_name: 0xFF7B72,
    inserted: 0x3FB950,
    deleted: 0xFF7B72,
};

const GITHUB_SEPIA: CodePalette = CodePalette {
    background: 0xEEE8DA,
    color: 0x302F2B,
    border: 0xDED7C8,
    line_number_color: 0x6B665B,
    line_number_background: 0xEEE8DA,
    comment: 0x6B665B,
    keyword: 0xCF222E,
    string: 0x0A3069,
    number: 0x0550AE,
    function: 0x8250DF,
    type_name: 0x956D32,
    operator: 0x302F2B,
    punctuation: 0x302F2B,
    tag: 0x956D32,
    attribute: 0x8250DF,
    variable: 0x302F2B,
    macro_name: 0xCF222E,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
};

const NOTION_LIGHT: CodePalette = CodePalette {
    background: 0xF1F1EF,
    color: 0x202124,
    border: 0xE7E7E5,
    line_number_color: 0x777873,
    line_number_background: 0xF1F1EF,
    comment: 0x777873,
    keyword: 0xAD4E00,
    string: 0x0B6E99,
    number: 0x3565C9,
    function: 0x6940A5,
    type_name: 0x2E67D1,
    operator: 0x202124,
    punctuation: 0x202124,
    tag: 0x2E67D1,
    attribute: 0x6940A5,
    variable: 0x202124,
    macro_name: 0xAD4E00,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
};

const NOTION_DARK: CodePalette = CodePalette {
    background: 0x292927,
    color: 0xE9E9E7,
    border: 0x373735,
    line_number_color: 0xA0A09D,
    line_number_background: 0x292927,
    comment: 0xA0A09D,
    keyword: 0xFF9B73,
    string: 0x76D4F2,
    number: 0x8BB4FF,
    function: 0xC4A1FF,
    type_name: 0x8AB4F8,
    operator: 0xE9E9E7,
    punctuation: 0xE9E9E7,
    tag: 0x8AB4F8,
    attribute: 0xC4A1FF,
    variable: 0xE9E9E7,
    macro_name: 0xFF9B73,
    inserted: 0x6BC98D,
    deleted: 0xFF8585,
};

const NOTION_SEPIA: CodePalette = CodePalette {
    background: 0xEFEBE1,
    color: 0x39362F,
    border: 0xE3DED2,
    line_number_color: 0x777166,
    line_number_background: 0xEFEBE1,
    comment: 0x777166,
    keyword: 0xAD4E00,
    string: 0x0B6E99,
    number: 0x3565C9,
    function: 0x6940A5,
    type_name: 0x9A6B3F,
    operator: 0x39362F,
    punctuation: 0x39362F,
    tag: 0x9A6B3F,
    attribute: 0x6940A5,
    variable: 0x39362F,
    macro_name: 0xAD4E00,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
};

const VUE_LIGHT: CodePalette = CodePalette {
    background: 0xF6F8F7,
    color: 0x213547,
    border: 0xE2E8E7,
    line_number_color: 0x62717F,
    line_number_background: 0xF6F8F7,
    comment: 0x62717F,
    keyword: 0x42B883,
    string: 0x1A7F5A,
    number: 0x087EA4,
    function: 0x7C3AED,
    type_name: 0x42B883,
    operator: 0x213547,
    punctuation: 0x213547,
    tag: 0x42B883,
    attribute: 0x7C3AED,
    variable: 0x213547,
    macro_name: 0x42B883,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
};

const VUE_DARK: CodePalette = CodePalette {
    background: 0x18181C,
    color: 0xDFDFD6,
    border: 0x34363F,
    line_number_color: 0x98989F,
    line_number_background: 0x18181C,
    comment: 0x98989F,
    keyword: 0x42D392,
    string: 0x86D9AC,
    number: 0x79C9E8,
    function: 0xB694FF,
    type_name: 0x42D392,
    operator: 0xDFDFD6,
    punctuation: 0xDFDFD6,
    tag: 0x42D392,
    attribute: 0xB694FF,
    variable: 0xDFDFD6,
    macro_name: 0x42D392,
    inserted: 0x6BC98D,
    deleted: 0xFF8585,
};

const VUE_SEPIA: CodePalette = CodePalette {
    background: 0xF0EFE6,
    color: 0x303B37,
    border: 0xDFDFD4,
    line_number_color: 0x6E7974,
    line_number_background: 0xF0EFE6,
    comment: 0x6E7974,
    keyword: 0x42B883,
    string: 0x1A7F5A,
    number: 0x087EA4,
    function: 0x7C3AED,
    type_name: 0x32855F,
    operator: 0x303B37,
    punctuation: 0x303B37,
    tag: 0x32855F,
    attribute: 0x7C3AED,
    variable: 0x303B37,
    macro_name: 0x42B883,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
};

const FEISHU_LIGHT: CodePalette = CodePalette {
    background: 0xF5F7FA,
    color: 0x1F2329,
    border: 0xE5E8ED,
    line_number_color: 0x646A73,
    line_number_background: 0xF5F7FA,
    comment: 0x646A73,
    keyword: 0x3370FF,
    string: 0x087E6E,
    number: 0xD97706,
    function: 0x7B61FF,
    type_name: 0x3370FF,
    operator: 0x1F2329,
    punctuation: 0x1F2329,
    tag: 0x3370FF,
    attribute: 0x7B61FF,
    variable: 0x1F2329,
    macro_name: 0x3370FF,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
};

const FEISHU_DARK: CodePalette = CodePalette {
    background: 0x20252B,
    color: 0xEDF0F4,
    border: 0x3B414A,
    line_number_color: 0xA0A8B2,
    line_number_background: 0x20252B,
    comment: 0xA0A8B2,
    keyword: 0x8BB4FF,
    string: 0x6FD6C5,
    number: 0xFFBD76,
    function: 0xB6A4FF,
    type_name: 0x8BB4FF,
    operator: 0xEDF0F4,
    punctuation: 0xEDF0F4,
    tag: 0x8BB4FF,
    attribute: 0xB6A4FF,
    variable: 0xEDF0F4,
    macro_name: 0x8BB4FF,
    inserted: 0x6BC98D,
    deleted: 0xFF8585,
};

const FEISHU_SEPIA: CodePalette = CodePalette {
    background: 0xEEE9DD,
    color: 0x38352E,
    border: 0xE1DBCE,
    line_number_color: 0x70695D,
    line_number_background: 0xEEE9DD,
    comment: 0x70695D,
    keyword: 0x3370FF,
    string: 0x087E6E,
    number: 0xD97706,
    function: 0x7B61FF,
    type_name: 0x917243,
    operator: 0x38352E,
    punctuation: 0x38352E,
    tag: 0x917243,
    attribute: 0x7B61FF,
    variable: 0x38352E,
    macro_name: 0x3370FF,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
};

#[cfg(test)]
mod tests {
    use super::*;

    const CATEGORIES: [SyntaxCategory; 14] = [
        SyntaxCategory::Comment,
        SyntaxCategory::Keyword,
        SyntaxCategory::String,
        SyntaxCategory::Number,
        SyntaxCategory::Function,
        SyntaxCategory::Type,
        SyntaxCategory::Operator,
        SyntaxCategory::Punctuation,
        SyntaxCategory::Tag,
        SyntaxCategory::Attribute,
        SyntaxCategory::Variable,
        SyntaxCategory::Macro,
        SyntaxCategory::Inserted,
        SyntaxCategory::Deleted,
    ];

    fn colors(palette: &CodePalette) -> [u32; 14] {
        CATEGORIES.map(|category| palette.syntax(category))
    }

    #[test]
    fn prototype_palettes_cover_all_twelve_combinations() {
        // 该表逐项来自 `docs/prototype/legacy/themes/*/highlight.json`；
        // 5.1 接入真实主题包后由主题解析替换，届时更新本测试。
        let expected = [
            (
                ThemeFamily::GitHub,
                AppearanceMode::Light,
                [0xF6F8FA, 0x1F2328, 0xD1D9E0, 0x59636E, 0xF6F8FA],
            ),
            (
                ThemeFamily::GitHub,
                AppearanceMode::Dark,
                [0x161B22, 0xF0F6FC, 0x3D444D, 0x9198A1, 0x161B22],
            ),
            (
                ThemeFamily::GitHub,
                AppearanceMode::Sepia,
                [0xEEE8DA, 0x302F2B, 0xDED7C8, 0x6B665B, 0xEEE8DA],
            ),
            (
                ThemeFamily::Notion,
                AppearanceMode::Light,
                [0xF1F1EF, 0x202124, 0xE7E7E5, 0x777873, 0xF1F1EF],
            ),
            (
                ThemeFamily::Notion,
                AppearanceMode::Dark,
                [0x292927, 0xE9E9E7, 0x373735, 0xA0A09D, 0x292927],
            ),
            (
                ThemeFamily::Notion,
                AppearanceMode::Sepia,
                [0xEFEBE1, 0x39362F, 0xE3DED2, 0x777166, 0xEFEBE1],
            ),
            (
                ThemeFamily::Vue,
                AppearanceMode::Light,
                [0xF6F8F7, 0x213547, 0xE2E8E7, 0x62717F, 0xF6F8F7],
            ),
            (
                ThemeFamily::Vue,
                AppearanceMode::Dark,
                [0x18181C, 0xDFDFD6, 0x34363F, 0x98989F, 0x18181C],
            ),
            (
                ThemeFamily::Vue,
                AppearanceMode::Sepia,
                [0xF0EFE6, 0x303B37, 0xDFDFD4, 0x6E7974, 0xF0EFE6],
            ),
            (
                ThemeFamily::Feishu,
                AppearanceMode::Light,
                [0xF5F7FA, 0x1F2329, 0xE5E8ED, 0x646A73, 0xF5F7FA],
            ),
            (
                ThemeFamily::Feishu,
                AppearanceMode::Dark,
                [0x20252B, 0xEDF0F4, 0x3B414A, 0xA0A8B2, 0x20252B],
            ),
            (
                ThemeFamily::Feishu,
                AppearanceMode::Sepia,
                [0xEEE9DD, 0x38352E, 0xE1DBCE, 0x70695D, 0xEEE9DD],
            ),
        ];
        let mut backgrounds = Vec::new();
        for (family, mode, values) in expected {
            let code = palette(family, mode);
            assert_eq!(
                [
                    code.background,
                    code.color,
                    code.border,
                    code.line_number_color,
                    code.line_number_background,
                ],
                values,
                "{family:?}/{mode:?}"
            );
            backgrounds.push(code.background);
        }
        backgrounds.sort_unstable();
        backgrounds.dedup();
        assert_eq!(backgrounds.len(), 12, "十二种组合的背景必须互不相同");
    }

    #[test]
    fn prototype_palettes_define_every_syntax_category() {
        let github_light = colors(palette(ThemeFamily::GitHub, AppearanceMode::Light));
        assert_eq!(
            github_light,
            [
                0x59636E, 0xCF222E, 0x0A3069, 0x0550AE, 0x8250DF, 0x0969DA, 0x1F2328, 0x1F2328,
                0x0969DA, 0x8250DF, 0x1F2328, 0xCF222E, 0x1A7F37, 0xCF222E,
            ]
        );
        let vue_dark = colors(palette(ThemeFamily::Vue, AppearanceMode::Dark));
        assert_eq!(
            vue_dark,
            [
                0x98989F, 0x42D392, 0x86D9AC, 0x79C9E8, 0xB694FF, 0x42D392, 0xDFDFD6, 0xDFDFD6,
                0x42D392, 0xB694FF, 0xDFDFD6, 0x42D392, 0x6BC98D, 0xFF8585,
            ]
        );
        let feishu_sepia = colors(palette(ThemeFamily::Feishu, AppearanceMode::Sepia));
        assert_eq!(
            feishu_sepia,
            [
                0x70695D, 0x3370FF, 0x087E6E, 0xD97706, 0x7B61FF, 0x917243, 0x38352E, 0x38352E,
                0x917243, 0x7B61FF, 0x38352E, 0x3370FF, 0x1A7F37, 0xCF222E,
            ]
        );
        for family in [
            ThemeFamily::GitHub,
            ThemeFamily::Notion,
            ThemeFamily::Vue,
            ThemeFamily::Feishu,
        ] {
            for mode in [
                AppearanceMode::Light,
                AppearanceMode::Dark,
                AppearanceMode::Sepia,
            ] {
                let code = palette(family, mode);
                assert_eq!(
                    colors(code).len(),
                    14,
                    "{family:?}/{mode:?} 必须定义全部语法类别"
                );
            }
        }
    }

    #[test]
    fn follow_dimensions_track_the_current_app_appearance() {
        let highlight = EffectiveHighlight::default();
        let resolved =
            resolve_code_palette(true, highlight, ThemeFamily::Vue, AppearanceMode::Dark);
        assert_eq!(
            resolved,
            Some(palette(ThemeFamily::Vue, AppearanceMode::Dark))
        );
        let changed =
            resolve_code_palette(true, highlight, ThemeFamily::Notion, AppearanceMode::Sepia);
        assert_eq!(
            changed,
            Some(palette(ThemeFamily::Notion, AppearanceMode::Sepia))
        );
    }

    #[test]
    fn fixed_dimensions_ignore_later_app_appearance_changes() {
        let highlight = EffectiveHighlight {
            code_theme: HighlightThemeChoice::Fixed(ThemeFamily::Vue),
            code_mode: HighlightModeChoice::Dark,
        };
        let resolved =
            resolve_code_palette(true, highlight, ThemeFamily::Feishu, AppearanceMode::Light);
        assert_eq!(
            resolved,
            Some(palette(ThemeFamily::Vue, AppearanceMode::Dark))
        );
        let follow_mode = EffectiveHighlight {
            code_theme: HighlightThemeChoice::Fixed(ThemeFamily::Vue),
            code_mode: HighlightModeChoice::FollowApp,
        };
        assert_eq!(
            resolve_code_palette(
                true,
                follow_mode,
                ThemeFamily::Feishu,
                AppearanceMode::Sepia
            ),
            Some(palette(ThemeFamily::Vue, AppearanceMode::Sepia))
        );
    }

    #[test]
    fn fixed_follow_matrix_covers_every_app_appearance() {
        // PL-02 固定/跟随矩阵：两维各自跟随/固定时，只有跟随维随应用外观
        // 变化，固定维不被覆盖；灰度表按 12 种应用外观逐一核对。
        let families = [
            ThemeFamily::GitHub,
            ThemeFamily::Notion,
            ThemeFamily::Vue,
            ThemeFamily::Feishu,
        ];
        let modes = [
            AppearanceMode::Light,
            AppearanceMode::Dark,
            AppearanceMode::Sepia,
        ];
        let followed = EffectiveHighlight::default();
        let fixed_theme = EffectiveHighlight {
            code_theme: HighlightThemeChoice::Fixed(ThemeFamily::Notion),
            code_mode: HighlightModeChoice::FollowApp,
        };
        let fixed_mode = EffectiveHighlight {
            code_theme: HighlightThemeChoice::FollowApp,
            code_mode: HighlightModeChoice::Dark,
        };
        let fixed_both = EffectiveHighlight {
            code_theme: HighlightThemeChoice::Fixed(ThemeFamily::Feishu),
            code_mode: HighlightModeChoice::Sepia,
        };
        let mut followed_backgrounds = Vec::new();
        for family in families {
            for mode in modes {
                let resolved = resolve_code_palette(true, followed, family, mode);
                assert_eq!(
                    resolved,
                    Some(palette(family, mode)),
                    "两维跟随 {family:?}/{mode:?}"
                );
                followed_backgrounds.push(resolved.map(|palette| palette.background));
                assert_eq!(
                    resolve_code_palette(true, fixed_theme, family, mode),
                    Some(palette(ThemeFamily::Notion, mode)),
                    "固定家族、跟随模式 {family:?}/{mode:?}"
                );
                assert_eq!(
                    resolve_code_palette(true, fixed_mode, family, mode),
                    Some(palette(family, AppearanceMode::Dark)),
                    "跟随家族、固定模式 {family:?}/{mode:?}"
                );
                assert_eq!(
                    resolve_code_palette(true, fixed_both, family, mode),
                    Some(palette(ThemeFamily::Feishu, AppearanceMode::Sepia)),
                    "两维固定 {family:?}/{mode:?}"
                );
            }
        }
        followed_backgrounds.dedup();
        assert_eq!(
            followed_backgrounds.len(),
            12,
            "两维跟随时 12 种应用外观必须得到 12 个不同底色"
        );
    }

    #[test]
    fn disabling_returns_none_and_reenabling_restores_the_fixed_config() {
        let mut config = ContentPluginConfig {
            highlight: EffectiveHighlight {
                code_theme: HighlightThemeChoice::Fixed(ThemeFamily::Vue),
                code_mode: HighlightModeChoice::Dark,
            },
            ..ContentPluginConfig::default()
        };
        assert_eq!(
            config.palette(),
            Some(palette(ThemeFamily::Vue, AppearanceMode::Dark))
        );
        assert!(!config.toggle_highlight());
        assert_eq!(config.palette(), None, "关闭后回退内容主题普通代码");
        assert_eq!(
            config.highlight,
            EffectiveHighlight {
                code_theme: HighlightThemeChoice::Fixed(ThemeFamily::Vue),
                code_mode: HighlightModeChoice::Dark,
            },
            "关闭时独立配置必须保留"
        );
        assert!(config.toggle_highlight());
        assert_eq!(
            config.palette(),
            Some(palette(ThemeFamily::Vue, AppearanceMode::Dark)),
            "再启用按保留配置恢复"
        );
    }

    #[test]
    fn unresolved_follow_system_mode_falls_back_to_light() {
        assert_eq!(
            palette(ThemeFamily::GitHub, AppearanceMode::FollowSystem),
            palette(ThemeFamily::GitHub, AppearanceMode::Light)
        );
        assert_eq!(
            palette(ThemeFamily::Notion, AppearanceMode::FollowSystem).background,
            0xF1F1EF,
            "未解析的“随系统”不能落到别的家族"
        );
        assert_eq!(
            palette(ThemeFamily::Vue, AppearanceMode::FollowSystem).background,
            0xF6F8F7
        );
    }

    #[test]
    fn debug_cycles_visit_every_state_and_wrap() {
        let mut config = ContentPluginConfig::default();
        let mut themes = vec![config.highlight.code_theme];
        for _ in 0..4 {
            themes.push(config.cycle_code_theme());
        }
        assert_eq!(
            themes,
            vec![
                HighlightThemeChoice::FollowApp,
                HighlightThemeChoice::Fixed(ThemeFamily::GitHub),
                HighlightThemeChoice::Fixed(ThemeFamily::Notion),
                HighlightThemeChoice::Fixed(ThemeFamily::Vue),
                HighlightThemeChoice::Fixed(ThemeFamily::Feishu),
            ]
        );
        assert_eq!(
            config.cycle_code_theme(),
            HighlightThemeChoice::FollowApp,
            "第五步回到随应用"
        );

        let mut modes = vec![config.highlight.code_mode];
        for _ in 0..3 {
            modes.push(config.cycle_code_mode());
        }
        assert_eq!(
            modes,
            vec![
                HighlightModeChoice::FollowApp,
                HighlightModeChoice::Light,
                HighlightModeChoice::Dark,
                HighlightModeChoice::Sepia,
            ]
        );
        assert_eq!(config.cycle_code_mode(), HighlightModeChoice::FollowApp);

        let mut appearances = vec![(config.app_theme, config.app_mode)];
        for _ in 0..11 {
            appearances.push(config.cycle_appearance());
        }
        assert_eq!(appearances.len(), 12);
        assert_eq!(
            config.cycle_appearance(),
            (ThemeFamily::GitHub, AppearanceMode::Light),
            "十二步覆盖四家族三模式后回到起点"
        );
        let mut seen = appearances
            .iter()
            .map(|(family, mode)| format!("{family:?}/{mode:?}"))
            .collect::<Vec<_>>();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 12);
    }

    #[test]
    fn table_enhancement_toggle_only_flips_its_own_switch() {
        let mut config = ContentPluginConfig::default();
        assert!(config.table_enhancements());
        assert!(!config.toggle_table());
        assert!(!config.table_enhancements());
        assert!(config.plugins.highlight, "表格开关不得影响高亮");
        assert!(config.toggle_table());
        assert!(config.table_enhancements());
    }
}
