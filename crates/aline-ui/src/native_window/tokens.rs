//! 内容和代码的私有语义色。
//!
//! 原始值只在 `palette` 定义；组件按用途消费外层常量。提取时保留现有数值与
//! RGB/RGBA 转换，未将原型候选色提升为产品决定。

use aline_plugin::SyntaxCategory;

mod palette {
    // UI §3.1 / PRD §6.2 已确认的 GitHub 白天画布、正文、次级、边框、强调、代码色。
    pub(super) const WHITE: u32 = 0xFFFFFF;
    pub(super) const GRAY_900: u32 = 0x1F2328;
    pub(super) const GRAY_600: u32 = 0x59636E;
    pub(super) const GRAY_300: u32 = 0xD1D9E0;
    pub(super) const BLUE_500: u32 = 0x0969DA;
    pub(super) const GRAY_050: u32 = 0xF6F8FA;
    // 原型 light.css 的 --accent-soft / --hover；保留既有 8 位 RGBA 量化值。
    pub(super) const BLUE_500_ALPHA_10: u32 = 0x0969DA1A;
    pub(super) const BLACK_ALPHA_05: u32 = 0x0000000D;
    // 原型 .editor mark 和五类 Alert；当前 M1 实验值，不冻结正式主题字段。
    pub(super) const YELLOW_100: u32 = 0xFFF8C5;
    pub(super) const GREEN_600: u32 = 0x1A7F37;
    pub(super) const PURPLE_500: u32 = 0x8250DF;
    pub(super) const YELLOW_700: u32 = 0x9A6700;
    pub(super) const RED_500: u32 = 0xCF222E;
    // 阅读器既有滚动条滑块候选色；V-09 未冻结该值。
    pub(super) const GRAY_500: u32 = 0x8C959F;
    // 自绘内容按底色亮度选择的对比墨色：浅底用深墨，深底用浅墨。
    pub(super) const BLACK: u32 = 0x000000;
    // 悬浮提示的深色底；沿用 M7 工具栏提示的原值。
    pub(super) const TOOLTIP_SURFACE: u32 = 0x20242BEB;
    // 窗口既有 RGBA 全透明边框，保留控件边框几何。
    pub(super) const TRANSPARENT: u32 = 0x00000000;
}

pub(super) const SURFACE: u32 = palette::WHITE;
pub(super) const TEXT: u32 = palette::GRAY_900;
pub(super) const SECONDARY: u32 = palette::GRAY_600;
pub(super) const BORDER: u32 = palette::GRAY_300;
pub(super) const ACCENT: u32 = palette::BLUE_500;
pub(super) const ACCENT_SOFT: u32 = palette::BLUE_500_ALPHA_10;
pub(super) const HOVER: u32 = palette::BLACK_ALPHA_05;
pub(super) const NOTICE_SURFACE: u32 = palette::GRAY_050;
pub(super) const CODE_SURFACE: u32 = palette::GRAY_050;
pub(super) const MARK_SURFACE: u32 = palette::YELLOW_100;
pub(super) const ALERT_NOTE: u32 = palette::BLUE_500;
pub(super) const ALERT_TIP: u32 = palette::GREEN_600;
pub(super) const ALERT_IMPORTANT: u32 = palette::PURPLE_500;
pub(super) const ALERT_WARNING: u32 = palette::YELLOW_700;
pub(super) const ALERT_CAUTION: u32 = palette::RED_500;
pub(super) const LINK: u32 = palette::BLUE_500;
pub(super) const SCROLLBAR_RAIL: u32 = palette::GRAY_050;
pub(super) const SCROLLBAR_THUMB: u32 = palette::GRAY_500;
/// 浅底上的对比墨色。
pub(super) const INK_ON_LIGHT: u32 = palette::BLACK;
/// 深底上的对比墨色。
pub(super) const INK_ON_DARK: u32 = palette::WHITE;
/// 悬浮提示的深色表面。
pub(super) const TOOLTIP_SURFACE: u32 = palette::TOOLTIP_SURFACE;
pub(super) const TRANSPARENT_BORDER: u32 = palette::TRANSPARENT;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_values_preserve_m1_pre_refactor_palette() {
        // 独立预期来自提取前的 shell/reader/window 常量，不从 palette 派生。
        assert_eq!(
            [
                SURFACE,
                TEXT,
                SECONDARY,
                BORDER,
                ACCENT,
                ACCENT_SOFT,
                HOVER,
                NOTICE_SURFACE,
                CODE_SURFACE,
                MARK_SURFACE,
                ALERT_NOTE,
                ALERT_TIP,
                ALERT_IMPORTANT,
                ALERT_WARNING,
                ALERT_CAUTION,
                LINK,
                SCROLLBAR_RAIL,
                SCROLLBAR_THUMB,
                TRANSPARENT_BORDER,
            ],
            [
                0xFFFFFF, 0x1F2328, 0x59636E, 0xD1D9E0, 0x0969DA, 0x0969DA1A, 0x0000000D, 0xF6F8FA,
                0xF6F8FA, 0xFFF8C5, 0x0969DA, 0x1A7F37, 0x8250DF, 0x9A6700, 0xCF222E, 0x0969DA,
                0xF6F8FA, 0x8C959F, 0x00000000,
            ]
        );
    }

    #[test]
    fn contrast_ink_pair_is_dark_on_light_and_light_on_dark() {
        // 公式等自绘内容按底色亮度选墨色；数值沿用改写前的白/黑字面量。
        assert_eq!([INK_ON_LIGHT, INK_ON_DARK], [0x000000, 0xFFFFFF]);
    }

    #[test]
    fn tooltip_surface_and_ink_keep_existing_values() {
        assert_eq!([TOOLTIP_SURFACE, INK_ON_DARK], [0x20242BEB, 0xFFFFFF]);
    }
}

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
    /// 从已解析的高亮主题投影阅读器需要的颜色。
    pub(super) fn from_theme(style: &aline_app_core::theme::ThemeStyle) -> Self {
        let code = |field| style.color(&["codeBlock", field]);
        let syntax = |field| {
            style
                .color(&["syntax", field])
                .or_else(|| code("color"))
                .unwrap_or(TEXT)
        };
        Self {
            background: code("background").unwrap_or(CODE_SURFACE),
            color: code("color").unwrap_or(TEXT),
            border: code("border").unwrap_or(BORDER),
            line_number_color: code("lineNumberColor").unwrap_or(SECONDARY),
            line_number_background: code("lineNumberBackground").unwrap_or(CODE_SURFACE),
            comment: syntax("comment"),
            keyword: syntax("keyword"),
            string: syntax("string"),
            number: syntax("number"),
            function: syntax("function"),
            type_name: syntax("type"),
            operator: syntax("operator"),
            punctuation: syntax("punctuation"),
            tag: syntax("tag"),
            attribute: syntax("attribute"),
            variable: syntax("variable"),
            macro_name: syntax("macro"),
            inserted: syntax("inserted"),
            deleted: syntax("deleted"),
        }
    }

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

// 调试采样时使用的五家族配色；正式绘制由有效主题资源提供。
pub(super) const ALINE_LIGHT: CodePalette = CodePalette {
    background: 0xF4F7F5,
    color: 0x444A48,
    border: 0xE2E8E4,
    line_number_color: 0x68726E,
    line_number_background: 0xF4F7F5,
    comment: 0x68726E,
    keyword: 0x267561,
    string: 0x1A7F5A,
    number: 0x087EA4,
    function: 0x7C3AED,
    operator: 0x444A48,
    punctuation: 0x444A48,
    tag: 0x267561,
    attribute: 0x7C3AED,
    variable: 0x444A48,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
    type_name: 0x267561,
    macro_name: 0x267561,
};

pub(super) const ALINE_DARK: CodePalette = CodePalette {
    background: 0x2D3232,
    color: 0xD6D9D7,
    border: 0x3A4140,
    line_number_color: 0xA4ABA8,
    line_number_background: 0x2D3232,
    comment: 0xA4ABA8,
    keyword: 0x8BD4BD,
    string: 0x86D9AC,
    number: 0x79C9E8,
    function: 0xB694FF,
    operator: 0xD6D9D7,
    punctuation: 0xD6D9D7,
    tag: 0x8BD4BD,
    attribute: 0xB694FF,
    variable: 0xD6D9D7,
    inserted: 0x6BC98D,
    deleted: 0xFF8585,
    type_name: 0x8BD4BD,
    macro_name: 0x8BD4BD,
};

pub(super) const ALINE_SEPIA: CodePalette = CodePalette {
    background: 0xF2EDDF,
    color: 0x565045,
    border: 0xE5DECE,
    line_number_color: 0x726958,
    line_number_background: 0xF2EDDF,
    comment: 0x726958,
    keyword: 0x466D53,
    string: 0x1A7F5A,
    number: 0x087EA4,
    function: 0x7C3AED,
    operator: 0x565045,
    punctuation: 0x565045,
    tag: 0x466D53,
    attribute: 0x7C3AED,
    variable: 0x565045,
    inserted: 0x1A7F37,
    deleted: 0xCF222E,
    type_name: 0x466D53,
    macro_name: 0x466D53,
};

pub(super) const GITHUB_LIGHT: CodePalette = CodePalette {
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

pub(super) const GITHUB_DARK: CodePalette = CodePalette {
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

pub(super) const GITHUB_SEPIA: CodePalette = CodePalette {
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

pub(super) const NOTION_LIGHT: CodePalette = CodePalette {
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

pub(super) const NOTION_DARK: CodePalette = CodePalette {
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

pub(super) const NOTION_SEPIA: CodePalette = CodePalette {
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

pub(super) const VUE_LIGHT: CodePalette = CodePalette {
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

pub(super) const VUE_DARK: CodePalette = CodePalette {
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

pub(super) const VUE_SEPIA: CodePalette = CodePalette {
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

pub(super) const FEISHU_LIGHT: CodePalette = CodePalette {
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

pub(super) const FEISHU_DARK: CodePalette = CodePalette {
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

pub(super) const FEISHU_SEPIA: CodePalette = CodePalette {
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
