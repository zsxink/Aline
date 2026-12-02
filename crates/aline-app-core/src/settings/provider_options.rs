//! 插件的纯设置值。导出与渲染的实现和资源仍由对应提供者管理。

macro_rules! token_values {
    ($(#[$type_doc:meta])* $name:ident, $default:ident, {$($(#[$doc:meta])* $variant:ident => $token:literal),+ $(,)?}) => {
        $(#[$type_doc])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $name {
            $($(#[$doc])* $variant),+
        }

        impl Default for $name {
            fn default() -> Self { Self::$default }
        }

        impl $name {
            /// 返回内部设置文件标识。
            pub(super) const fn token(self) -> &'static str {
                match self { $(Self::$variant => $token),+ }
            }

            /// 解析内部设置文件标识。
            pub(super) fn parse(token: &str) -> Option<Self> {
                match token { $($token => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}

token_values!(
    /// PDF 纸张规格。
    ExportPaper, A4, {
        /// 国际标准 A4。
        A4 => "a4",
        /// 国际标准 A3。
        A3 => "a3",
        /// 北美 Letter。
        Letter => "letter",
        /// 北美 Legal。
        Legal => "legal",
    }
);

token_values!(
    /// PDF 纸张方向。
    ExportOrientation, Portrait, {
        /// 纵向。
        Portrait => "portrait",
        /// 横向。
        Landscape => "landscape",
    }
);

token_values!(
    /// Word 文档的排版选择。
    WordTypography, Document, {
        /// 跟随文档。
        Document => "document",
        /// 紧凑。
        Compact => "compact",
        /// 标准。
        Standard => "standard",
    }
);

token_values!(
    /// Word 文档的代码样式选择。
    WordCode, Theme, {
        /// 跟随主题。
        Theme => "theme",
        /// 浅色。
        Light => "light",
        /// 深色。
        Dark => "dark",
        /// 纯文本。
        Plain => "plain",
    }
);

/// PDF 页边距上、右、下、左，单位为毫米。
///
/// 已拒绝非有限数值与负值；具体页面可用区域由导出后端校验。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExportMargins([f32; 4]);

impl ExportMargins {
    /// 创建四边边距。所有边距必须有限且非负。
    pub fn new(values: [f32; 4]) -> Option<Self> {
        values
            .iter()
            .all(|&value| value.is_finite() && value >= 0.)
            .then_some(Self(values))
    }

    /// 依上、右、下、左顺序返回毫米值。
    pub const fn mm(self) -> [f32; 4] {
        self.0
    }
}

impl Eq for ExportMargins {}

impl Default for ExportMargins {
    fn default() -> Self {
        Self([25.4; 4])
    }
}

/// 导出插件的显式选项覆盖。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExportOverrides {
    /// PDF 纸型。
    pub paper: Option<ExportPaper>,
    /// PDF 方向。
    pub orientation: Option<ExportOrientation>,
    /// PDF 四边边距。
    pub margins: Option<ExportMargins>,
    /// Word 标题与正文排版。
    pub word_typography: Option<WordTypography>,
    /// Word 代码样式。
    pub word_code: Option<WordCode>,
    /// HTML 是否包含样式。
    pub html_styled: Option<bool>,
    /// HTML 是否复制图片。
    pub html_copy_images: Option<bool>,
}

/// 公式背景选项。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FormulaBackground {
    /// 跟随内容主题。
    #[default]
    Content,
    /// 透明。
    Transparent,
    /// 固定 RGB 色。
    Custom([u8; 3]),
}

impl FormulaBackground {
    pub(super) fn token(self) -> String {
        match self {
            Self::Content => "content".to_owned(),
            Self::Transparent => "transparent".to_owned(),
            Self::Custom([red, green, blue]) => format!("#{red:02x}{green:02x}{blue:02x}"),
        }
    }

    pub(super) fn parse(token: &str) -> Option<Self> {
        match token {
            "content" => Some(Self::Content),
            "transparent" => Some(Self::Transparent),
            _ => {
                let rgb = token.strip_prefix('#')?;
                if rgb.len() != 6 || !rgb.bytes().all(|digit| digit.is_ascii_hexdigit()) {
                    return None;
                }
                let [_, red, green, blue] = u32::from_str_radix(rgb, 16).ok()?.to_be_bytes();
                Some(Self::Custom([red, green, blue]))
            }
        }
    }
}

/// Mermaid 内置配色。导入资源由宿主保管。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum DiagramColor {
    /// 跟随应用明暗。
    #[default]
    FollowApp,
    /// 固定亮色。
    Light,
    /// 固定暗色。
    Dark,
    /// 用户导入静态快照的识别名。
    Custom(String),
}

impl DiagramColor {
    pub(super) fn token(&self) -> String {
        match self {
            Self::FollowApp => "follow-app".to_owned(),
            Self::Light => "light".to_owned(),
            Self::Dark => "dark".to_owned(),
            Self::Custom(key) => format!("custom:{key}"),
        }
    }

    pub(super) fn parse(token: &str) -> Option<Self> {
        match token {
            "follow-app" => Some(Self::FollowApp),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => token
                .strip_prefix("custom:")
                .filter(|key| !key.is_empty() && !key.chars().any(char::is_control))
                .map(|key| Self::Custom(key.to_owned())),
        }
    }
}

/// Mermaid 插件的显式选项覆盖。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DiagramOverrides {
    /// 明暗跟随或固定选择。
    pub color: Option<DiagramColor>,
}

/// 公式插件的显式选项覆盖。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FormulaOverrides {
    /// 背景。
    pub background: Option<FormulaBackground>,
}
