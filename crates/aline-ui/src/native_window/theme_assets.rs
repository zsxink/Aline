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

const FAMILIES: [ThemeFamily; 4] = [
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

pub(super) fn preview(_family: ThemeFamily, _mode: ThemeMode) -> Option<&'static [u8]> {
    None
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
}
