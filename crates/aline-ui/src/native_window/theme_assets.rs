//! 随应用分发的 schema 1 主题资源。运行时由 app-core 校验和继承。

use std::rc::Rc;

use aline_app_core::{
    ThemeFamily,
    theme::{
        ThemeDocuments, ThemeError, ThemeMode, ThemeOrigin, ThemePackage, ThemeRoot, ThemeStyles,
    },
};

macro_rules! documents {
    ($family:literal) => {
        ThemeDocuments {
            manifest: include_bytes!(concat!("../../resources/themes/", $family, "/theme.json")),
            markdown: include_bytes!(concat!(
                "../../resources/themes/",
                $family,
                "/markdown.json"
            )),
            application: include_bytes!(concat!(
                "../../resources/themes/",
                $family,
                "/application.json"
            )),
            highlight: include_bytes!(concat!(
                "../../resources/themes/",
                $family,
                "/highlight.json"
            )),
        }
    };
}

pub(super) const FAMILIES: [ThemeFamily; 4] = [
    ThemeFamily::GitHub,
    ThemeFamily::Notion,
    ThemeFamily::Vue,
    ThemeFamily::Feishu,
];

fn documents(family: ThemeFamily) -> ThemeDocuments<'static> {
    match family {
        ThemeFamily::GitHub => documents!("github"),
        ThemeFamily::Notion => documents!("notion"),
        ThemeFamily::Vue => documents!("vue"),
        ThemeFamily::Feishu => documents!("feishu"),
    }
}

/// 磁盘副本与受保护根使用同一份应用资源，发布后由目录事务独立管理。
pub(super) fn copy_files(family: ThemeFamily) -> Option<[(&'static str, &'static [u8]); 7]> {
    let documents = documents(family);
    Some([
        ("theme.json", documents.manifest),
        ("markdown.json", documents.markdown),
        ("application.json", documents.application),
        ("highlight.json", documents.highlight),
        ("previews/light.png", preview(family, ThemeMode::Light)?),
        ("previews/dark.png", preview(family, ThemeMode::Dark)?),
        ("previews/sepia.png", preview(family, ThemeMode::Sepia)?),
    ])
}

pub(super) struct ThemeLibrary {
    root: ThemeRoot,
    families: [[Rc<ThemeStyles>; 3]; 4],
}

impl ThemeLibrary {
    pub(super) fn load() -> Result<Self, ThemeError> {
        let root = ThemeRoot::parse(documents(ThemeFamily::GitHub))?;
        let mut families = Vec::with_capacity(FAMILIES.len());
        for family in FAMILIES {
            families.push(if family == ThemeFamily::GitHub {
                ThemeMode::ALL.map(|mode| Rc::new(root.styles(mode).clone()))
            } else {
                let theme = ThemePackage::parse(documents(family), ThemeOrigin::Bundled(family))?;
                ThemeMode::ALL.map(|mode| Rc::new(theme.resolve(&root, mode)))
            });
        }
        // 每个已声明家族恰好解析一次，包括只读 GitHub 根。
        let mut families = families.into_iter();
        Ok(Self {
            families: FAMILIES.map(|_| {
                families.next().unwrap_or_else(|| {
                    ThemeMode::ALL.map(|mode| Rc::new(root.styles(mode).clone()))
                })
            }),
            root,
        })
    }

    pub(super) fn styles(
        &self,
        family: ThemeFamily,
        mode: ThemeMode,
        installed: Option<&ThemePackage>,
    ) -> Rc<ThemeStyles> {
        if let Some(package) = installed {
            return Rc::new(package.resolve(&self.root, mode));
        }
        let family_index = match family {
            ThemeFamily::GitHub => 0,
            ThemeFamily::Notion => 1,
            ThemeFamily::Vue => 2,
            ThemeFamily::Feishu => 3,
        };
        let mode_index = match mode {
            ThemeMode::Light => 0,
            ThemeMode::Dark => 1,
            ThemeMode::Sepia => 2,
        };
        self.families[family_index][mode_index].clone()
    }
}

macro_rules! preview_png {
    ($family:literal, $mode:literal) => {
        Some(
            include_bytes!(concat!(
                "../../resources/themes/",
                $family,
                "/previews/",
                $mode,
                ".png"
            ))
            .as_slice(),
        )
    };
}

/// 随应用分发的主题预览图，由真实应用窗口截取。
pub(super) fn preview(family: ThemeFamily, mode: ThemeMode) -> Option<&'static [u8]> {
    match (family, mode) {
        (ThemeFamily::GitHub, ThemeMode::Light) => preview_png!("github", "light"),
        (ThemeFamily::GitHub, ThemeMode::Dark) => preview_png!("github", "dark"),
        (ThemeFamily::GitHub, ThemeMode::Sepia) => preview_png!("github", "sepia"),
        (ThemeFamily::Notion, ThemeMode::Light) => preview_png!("notion", "light"),
        (ThemeFamily::Notion, ThemeMode::Dark) => preview_png!("notion", "dark"),
        (ThemeFamily::Notion, ThemeMode::Sepia) => preview_png!("notion", "sepia"),
        (ThemeFamily::Vue, ThemeMode::Light) => preview_png!("vue", "light"),
        (ThemeFamily::Vue, ThemeMode::Dark) => preview_png!("vue", "dark"),
        (ThemeFamily::Vue, ThemeMode::Sepia) => preview_png!("vue", "sepia"),
        (ThemeFamily::Feishu, ThemeMode::Light) => preview_png!("feishu", "light"),
        (ThemeFamily::Feishu, ThemeMode::Dark) => preview_png!("feishu", "dark"),
        (ThemeFamily::Feishu, ThemeMode::Sepia) => preview_png!("feishu", "sepia"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn bundled_theme_styles_resolve_for_each_family_and_mode() -> Result<(), ThemeError> {
        let library = ThemeLibrary::load()?;
        let mut backgrounds = BTreeSet::new();
        for family in FAMILIES {
            for mode in ThemeMode::ALL {
                let styles = library.styles(family, mode, None);
                assert_eq!(
                    styles.markdown().number(&["typography", "bodySize"]),
                    Some(16.0)
                );
                assert_eq!(
                    styles
                        .application()
                        .number(&["window", "backgroundOpacity"]),
                    Some(1.0)
                );
                assert!(backgrounds.insert(styles.markdown().color(&["colors", "background"])));
            }
        }
        assert_eq!(backgrounds.len(), 12);
        Ok(())
    }

    #[test]
    fn bundled_previews_fit_budget_and_are_distinct() {
        let mut seen = BTreeSet::new();
        for family in FAMILIES {
            for mode in ThemeMode::ALL {
                let bytes = preview(family, mode).unwrap_or_default();
                assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]));
                assert!(bytes.len() <= 8 * 1024 * 1024);
                let dim = |range: std::ops::Range<usize>| {
                    bytes
                        .get(range)
                        .and_then(|b| <[u8; 4]>::try_from(b).ok())
                        .map(u32::from_be_bytes)
                        .unwrap_or(0)
                };
                let (width, height) = (dim(16..20), dim(20..24));
                assert!((1..=2048).contains(&width));
                assert!((1..=2048).contains(&height));
                assert!(seen.insert(bytes));
            }
        }
        assert_eq!(seen.len(), 12);
    }
}
