//! 主题包的静态清单、封闭样式和三模式求值，不持有磁盘或平台资源。

mod json;
mod manifest;
mod schema;
mod style;

pub(crate) use manifest::valid_theme_id;
pub use manifest::{ThemeFont, ThemeManifest};
pub use schema::{is_font_size, is_line_height};
pub use style::{ThemeStyle, ThemeStyles};

use std::fmt;

use crate::{AppearanceMode, HighlightModeChoice, ThemeFamily};

/// 已解析的主题模式。随系统由调用方先解析成具体模式。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeMode {
    /// 白天。
    Light,
    /// 夜间。
    Dark,
    /// 护眼。
    Sepia,
}

impl ThemeMode {
    /// 包所支持的全部模式。
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::Sepia];

    /// 从外观偏好和当前系统明暗得到具体模式。
    pub const fn from_appearance(mode: AppearanceMode, system_dark: bool) -> Self {
        match mode {
            AppearanceMode::FollowSystem if system_dark => Self::Dark,
            AppearanceMode::FollowSystem | AppearanceMode::Light => Self::Light,
            AppearanceMode::Dark => Self::Dark,
            AppearanceMode::Sepia => Self::Sepia,
        }
    }

    /// 独立求值的高亮模式。
    pub const fn for_highlight(self, choice: HighlightModeChoice) -> Self {
        match choice {
            HighlightModeChoice::FollowApp => self,
            HighlightModeChoice::Light => Self::Light,
            HighlightModeChoice::Dark => Self::Dark,
            HighlightModeChoice::Sepia => Self::Sepia,
        }
    }

    /// 配置文件中的模式键。
    pub const fn token(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Sepia => "sepia",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Light => 0,
            Self::Dark => 1,
            Self::Sepia => 2,
        }
    }
}

/// 由包宿主确定的来源，清单内容不能自证为内置包。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeOrigin {
    /// 随应用提供的内置家族。
    Bundled(ThemeFamily),
    /// 应用已识别来源的可修改磁盘副本。
    BuiltinCopy(ThemeFamily),
    /// 普通导入包。
    Installed,
}

/// 读取失败或校验失败所涉及的固定文件。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeFile {
    /// 包清单。
    Manifest,
    /// 内容样式。
    Markdown,
    /// 应用界面样式。
    Application,
    /// 代码高亮配色。
    Highlight,
}

impl ThemeFile {
    /// 包内固定文件名。
    pub const fn filename(self) -> &'static str {
        match self {
            Self::Manifest => "theme.json",
            Self::Markdown => "markdown.json",
            Self::Application => "application.json",
            Self::Highlight => "highlight.json",
        }
    }
}

/// 读取主题时的结构与资源限额失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeErrorKind {
    /// JSON 语法或 UTF-8 错误。
    JsonSyntax {
        /// 从 1 开始的行号。
        line: usize,
        /// 字节列号。
        column: usize,
    },
    /// JSON 对象重复键。
    DuplicateKey,
    /// 缺少必需字段。
    MissingField,
    /// 封闭对象中出现未知字段。
    UnsupportedField,
    /// 清单版本不是受支持的整数版本。
    UnsupportedSchema,
    /// 类型与字段约定不符。
    InvalidType,
    /// 字段值不符合约定或越界。
    UnsupportedValue,
    /// 体积或结构预算超限。
    ResourceLimit,
    /// 路径不是可接受的包内普通文件路径。
    UnsafePath,
    /// 资源类型或相对目录不符合约定。
    InvalidResource,
    /// 重复登记同一资源。
    DuplicateResource,
    /// 包标识与来源或保留身份冲突。
    IdConflict,
}

/// 包内文件和错误字段，不保存配置值或宿主绝对路径。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThemeError {
    file: ThemeFile,
    pointer: String,
    kind: ThemeErrorKind,
}

impl ThemeError {
    fn new(file: ThemeFile, pointer: impl Into<String>, kind: ThemeErrorKind) -> Self {
        Self {
            file,
            pointer: pointer.into(),
            kind,
        }
    }

    /// 对应固定文件。
    pub const fn file(&self) -> ThemeFile {
        self.file
    }

    /// JSON Pointer，空字符串表示顶层。
    pub fn pointer(&self) -> &str {
        &self.pointer
    }

    /// 失败类别。
    pub const fn kind(&self) -> ThemeErrorKind {
        self.kind
    }
}

impl fmt::Display for ThemeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}{}: {:?}",
            self.file.filename(),
            self.pointer,
            self.kind
        )
    }
}

impl std::error::Error for ThemeError {}

fn child_pointer(parent: &str, key: &str) -> String {
    format!("{parent}/{}", key.replace('~', "~0").replace('/', "~1"))
}

/// 一次载入的四份配置。预览与字体字节另由宿主校验。
#[derive(Clone, Copy)]
pub struct ThemeDocuments<'a> {
    /// theme.json 的原始字节。
    pub manifest: &'a [u8],
    /// markdown.json 的原始字节。
    pub markdown: &'a [u8],
    /// application.json 的原始字节。
    pub application: &'a [u8],
    /// highlight.json 的原始字节。
    pub highlight: &'a [u8],
}

/// 封闭校验后的清单和覆盖。缺字段只能从受保护根解析。
#[derive(Clone, Debug)]
pub struct ThemePackage {
    manifest: ThemeManifest,
    markdown: style::Layers,
    application: style::Layers,
    highlight: style::Layers,
}

impl ThemePackage {
    /// 检查四文件与声明资源路径，不读取或激活资源文件。
    pub fn parse(documents: ThemeDocuments<'_>, origin: ThemeOrigin) -> Result<Self, ThemeError> {
        Self::parse_with_origin(documents, origin, false)
    }

    /// 仅用于重新读取磁盘目录。旧版允许同名自定义 aline 包，仍按普通安装包校验。
    pub fn parse_existing(
        documents: ThemeDocuments<'_>,
        origin: ThemeOrigin,
    ) -> Result<Self, ThemeError> {
        Self::parse_with_origin(documents, origin, true)
    }

    fn parse_with_origin(
        documents: ThemeDocuments<'_>,
        origin: ThemeOrigin,
        existing: bool,
    ) -> Result<Self, ThemeError> {
        Ok(Self {
            manifest: manifest::parse(documents.manifest, origin, existing)?,
            markdown: style::Layers::parse(documents.markdown, ThemeFile::Markdown)?,
            application: style::Layers::parse(documents.application, ThemeFile::Application)?,
            highlight: style::Layers::parse(documents.highlight, ThemeFile::Highlight)?,
        })
    }

    /// 清单含稳定标识与来源。
    pub const fn manifest(&self) -> &ThemeManifest {
        &self.manifest
    }

    /// 以相同职责、相同模式的根样式求值。
    pub fn resolve(&self, root: &ThemeRoot, mode: ThemeMode) -> ThemeStyles {
        self.resolve_on(Some(root.styles(mode)), mode)
    }

    fn resolve_on(&self, root: Option<&ThemeStyles>, mode: ThemeMode) -> ThemeStyles {
        ThemeStyles {
            markdown: self.markdown.resolve(root.map(ThemeStyles::markdown), mode),
            application: self
                .application
                .resolve(root.map(ThemeStyles::application), mode),
            highlight: self
                .highlight
                .resolve(root.map(ThemeStyles::highlight), mode),
        }
    }
}

/// 随应用提供且经三模式完整性校验的唯一受保护根。
#[derive(Clone, Debug)]
pub struct ThemeRoot {
    modes: [ThemeStyles; 3],
}

impl ThemeRoot {
    /// 将应用受保护资源读入为 GitHub 根，缺任何叶子均拒绝。
    pub fn parse(documents: ThemeDocuments<'_>) -> Result<Self, ThemeError> {
        let root = ThemePackage::parse(documents, ThemeOrigin::Bundled(ThemeFamily::GitHub))?;
        let modes = ThemeMode::ALL.map(|mode| root.resolve_on(None, mode));
        for (mode, styles) in ThemeMode::ALL.into_iter().zip(&modes) {
            styles.check_complete(mode)?;
        }
        Ok(Self { modes })
    }

    /// 已完成合并和检查的根样式。
    pub const fn styles(&self, mode: ThemeMode) -> &ThemeStyles {
        &self.modes[mode.index()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// THEME-02：随系统只在白天/夜间之间切换，护眼只能显式选择。
    #[test]
    fn follow_system_resolves_only_light_and_dark() {
        for system_dark in [false, true] {
            let resolved = ThemeMode::from_appearance(AppearanceMode::FollowSystem, system_dark);
            assert!(matches!(resolved, ThemeMode::Light | ThemeMode::Dark));
        }
        assert_eq!(
            ThemeMode::from_appearance(AppearanceMode::FollowSystem, false),
            ThemeMode::Light
        );
        assert_eq!(
            ThemeMode::from_appearance(AppearanceMode::FollowSystem, true),
            ThemeMode::Dark
        );
        // 显式模式不受系统明暗影响。
        assert_eq!(
            ThemeMode::from_appearance(AppearanceMode::Light, true),
            ThemeMode::Light
        );
        assert_eq!(
            ThemeMode::from_appearance(AppearanceMode::Dark, false),
            ThemeMode::Dark
        );
        assert_eq!(
            ThemeMode::from_appearance(AppearanceMode::Sepia, false),
            ThemeMode::Sepia
        );
        assert_eq!(
            ThemeMode::from_appearance(AppearanceMode::Sepia, true),
            ThemeMode::Sepia
        );
    }
}
