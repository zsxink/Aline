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

pub(super) const FAMILIES: [ThemeFamily; 5] = [
    ThemeFamily::Aline,
    ThemeFamily::GitHub,
    ThemeFamily::Notion,
    ThemeFamily::Vue,
    ThemeFamily::Feishu,
];

fn documents(family: ThemeFamily) -> ThemeDocuments<'static> {
    match family {
        ThemeFamily::Aline => documents!("aline"),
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
    families: [[Rc<ThemeStyles>; 3]; FAMILIES.len()],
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
            ThemeFamily::Aline => 0,
            ThemeFamily::GitHub => 1,
            ThemeFamily::Notion => 2,
            ThemeFamily::Vue => 3,
            ThemeFamily::Feishu => 4,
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
        (ThemeFamily::Aline, ThemeMode::Light) => preview_png!("aline", "light"),
        (ThemeFamily::Aline, ThemeMode::Dark) => preview_png!("aline", "dark"),
        (ThemeFamily::Aline, ThemeMode::Sepia) => preview_png!("aline", "sepia"),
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
                    Some(if family == ThemeFamily::Aline {
                        15.5
                    } else {
                        16.0
                    })
                );
                assert_eq!(
                    styles
                        .application()
                        .number(&["window", "backgroundOpacity"]),
                    Some(1.0)
                );
                let canvas = styles.markdown().color(&["colors", "background"]);
                let color = |key| styles.application().color(&["colors", key]);
                assert_eq!(color("surface"), canvas);
                assert_eq!(color("tabBar"), canvas);
                assert_eq!(color("statusBar"), canvas);
                assert_eq!(color("toolbar"), color("sidebar"));
                assert_eq!(color("window"), color("sidebar"));
                assert_ne!(color("window"), canvas);
                assert_ne!(color("selection"), color("hover"));
                assert!(backgrounds.insert((color("window"), canvas)));
            }
        }
        assert_eq!(backgrounds.len(), 15);
        Ok(())
    }

    /// PRD 已确认的六个 GitHub 浅色基准色必须与随应用资源一致。
    ///
    /// 只锁定已确认的浅色值；dark/sepia 叶值仍待 V-09 视觉金样，不在本测试冻结。
    #[test]
    fn bundled_github_light_matches_confirmed_product_colors() -> Result<(), ThemeError> {
        let library = ThemeLibrary::load()?;
        let styles = library.styles(ThemeFamily::GitHub, ThemeMode::Light, None);
        let markdown = styles.markdown();
        assert_eq!(markdown.color(&["colors", "background"]), Some(0xFF_FF_FF));
        assert_eq!(markdown.color(&["colors", "body"]), Some(0x1F_23_28));
        assert_eq!(markdown.color(&["colors", "muted"]), Some(0x59_63_6E));
        assert_eq!(markdown.color(&["colors", "selection"]), Some(0xD1_D9_E0));
        assert_eq!(markdown.color(&["colors", "marker"]), Some(0x09_69_DA));
        assert_eq!(
            markdown.color(&["colors", "errorBackground"]),
            Some(0xF6_F8_FA)
        );
        Ok(())
    }

    /// 浮点叶值按 1e-9 比较，避免十进制往返带来的伪差异；缺失以 NaN 落入断言。
    fn assert_close(actual: Option<f64>, expected: f64, label: &str) {
        let actual = actual.unwrap_or(f64::NAN);
        assert!(
            (actual - expected).abs() < 1e-9,
            "{label}: 实际 {actual}，基线 {expected}"
        );
    }

    /// 2026-12-03 用户裁决：把当前随应用视觉默认值作为暂定基线冻结。
    ///
    /// 覆盖GitHub 继承根的三模式关键叶值。浅色六色
    /// 另有 PRD 已确认测试；本测试把 dark/sepia 与排版数值一并锁入暂定基线。
    /// 这些值未经 V-09 视觉金样，改动必须同步更新本测试、任务记录与验证计划。
    #[test]
    fn bundled_github_visual_defaults_match_tentative_baseline() -> Result<(), ThemeError> {
        let library = ThemeLibrary::load()?;
        let styles = |mode| library.styles(ThemeFamily::GitHub, mode, None);
        let modes = ThemeMode::ALL;

        // 内容表面色，顺序为白天 / 夜间 / 护眼。
        let markdown_colors: [(&str, [u32; 3]); 8] = [
            ("background", [0xFF_FF_FF, 0x0D_11_17, 0xF7_F1_E3]),
            ("body", [0x1F_23_28, 0xF0_F6_FC, 0x30_2F_2B]),
            ("muted", [0x59_63_6E, 0x91_98_A1, 0x6B_66_5B]),
            ("marker", [0x09_69_DA, 0x79_C0_FF, 0x956D32]),
            ("selection", [0xD1_D9_E0, 0x3D_44_4D, 0xDE_D7_C8]),
            ("caret", [0x09_69_DA, 0x79_C0_FF, 0x956D32]),
            ("error", [0xCF_22_2E, 0xFF_7B_72, 0xCF_22_2E]),
            ("errorBackground", [0xF6_F8_FA, 0x16_1B_22, 0xEE_E8_DA]),
        ];
        for (key, expected) in markdown_colors {
            for (index, mode) in modes.into_iter().enumerate() {
                let actual = styles(mode).markdown().color(&["colors", key]);
                assert_eq!(
                    actual,
                    Some(expected[index]),
                    "markdown.colors.{key}（{mode:?}）"
                );
            }
        }

        // 界面表面色，顺序为白天 / 夜间 / 护眼。
        let application_colors: [(&str, [u32; 3]); 12] = [
            ("window", [0xF2F4F7, 0x080D13, 0xEFE8D9]),
            ("surface", [0xFF_FF_FF, 0x0D_11_17, 0xF7_F1_E3]),
            ("toolbar", [0xF2F4F7, 0x080D13, 0xEFE8D9]),
            ("statusBar", [0xFFFFFF, 0x0D1117, 0xF7F1E3]),
            ("text", [0x1F_23_28, 0xF0_F6_FC, 0x30_2F_2B]),
            ("muted", [0x59_63_6E, 0x91_98_A1, 0x6B_66_5B]),
            ("accent", [0x09_69_DA, 0x79_C0_FF, 0x956D32]),
            ("border", [0xD1_D9_E0, 0x3D_44_4D, 0xDE_D7_C8]),
            ("selection", [0xCFDFF3, 0x192836, 0xE2D6C0]),
            ("hover", [0xE3E5E9, 0x181D23, 0xE2DBCD]),
            ("focus", [0x09_69_DA, 0x79_C0_FF, 0x956D32]),
            ("danger", [0xCF_22_2E, 0xFF_7B_72, 0xCF_22_2E]),
        ];
        for (key, expected) in application_colors {
            for (index, mode) in modes.into_iter().enumerate() {
                let actual = styles(mode).application().color(&["colors", key]);
                assert_eq!(
                    actual,
                    Some(expected[index]),
                    "application.colors.{key}（{mode:?}）"
                );
            }
        }

        // 排版、间距、代码块与表格数值：三模式共用 common。
        let markdown_numbers: &[(&[&str], f64)] = &[
            (&["typography", "bodySize"], 16.0),
            (&["typography", "bodyWeight"], 400.0),
            (&["typography", "lineHeight"], 1.75),
            (&["typography", "sourceSize"], 14.0),
            (&["typography", "sourceLineHeight"], 2.0),
            (&["spacing", "paragraphAfter"], 8.0),
            (&["spacing", "listItemGap"], 3.0),
            (&["spacing", "blockBefore"], 4.0),
            (&["spacing", "blockAfter"], 6.0),
            (&["spacing", "quotePadding"], 16.0),
            (&["inline", "strong", "weight"], 700.0),
            (&["inline", "codeSpan", "radius"], 3.0),
            (&["codeBlock", "radius"], 6.0),
            (&["codeBlock", "paddingX"], 20.0),
            (&["codeBlock", "paddingY"], 18.0),
            (&["codeBlock", "fontSize"], 13.0),
            (&["codeBlock", "lineHeight"], 1.6),
            (&["table", "headerWeight"], 600.0),
            (&["table", "cellPaddingX"], 13.0),
            (&["table", "cellPaddingY"], 9.0),
            (&["table", "rowLineHeight"], 1.65),
            (&["headings", "h1", "size"], 30.0),
            (&["headings", "h1", "lineHeight"], 1.4),
            (&["headings", "h1", "marginBefore"], 20.0),
            (&["headings", "h1", "marginAfter"], 12.0),
            (&["headings", "h2", "size"], 24.0),
            (&["headings", "h2", "lineHeight"], 1.416_666_666_666_666_7),
            (&["headings", "h2", "marginBefore"], 18.0),
            (&["headings", "h2", "marginAfter"], 10.0),
            (&["headings", "h3", "size"], 20.0),
            (&["headings", "h3", "lineHeight"], 1.4),
            (&["headings", "h3", "marginBefore"], 16.0),
            (&["headings", "h3", "marginAfter"], 8.0),
            (&["headings", "h4", "size"], 17.0),
            (&["headings", "h4", "lineHeight"], 1.470_588_235_294_117_8),
            (&["headings", "h4", "marginBefore"], 14.0),
            (&["headings", "h4", "marginAfter"], 8.0),
            (&["headings", "h5", "size"], 15.0),
            (&["headings", "h5", "lineHeight"], 1.533_333_333_333_333_4),
            (&["headings", "h5", "marginBefore"], 12.0),
            (&["headings", "h5", "marginAfter"], 6.0),
            (&["headings", "h6", "size"], 14.0),
            (&["headings", "h6", "lineHeight"], 1.571_428_571_428_571_4),
            (&["headings", "h6", "marginBefore"], 12.0),
            (&["headings", "h6", "marginAfter"], 6.0),
        ];
        for mode in modes {
            let resolved = styles(mode);
            let markdown = resolved.markdown();
            for (path, expected) in markdown_numbers {
                let label = format!("markdown.{path:?}（{mode:?}）");
                assert_close(markdown.number(path), *expected, &label);
            }
            assert_eq!(
                markdown.text(&["typography", "bodyAlign"]),
                Some("left"),
                "markdown.typography.bodyAlign（{mode:?}）"
            );
            assert_eq!(
                markdown.boolean(&["table", "zebra"]),
                Some(false),
                "markdown.table.zebra（{mode:?}）"
            );
            assert_eq!(
                markdown.boolean(&["inline", "link", "underline"]),
                Some(true),
                "markdown.inline.link.underline（{mode:?}）"
            );
        }

        // 界面数值与图标风格：三模式共用 common。
        for mode in modes {
            let resolved = styles(mode);
            let application = resolved.application();
            assert_close(
                application.number(&["typography", "uiSize"]),
                14.0,
                &format!("application.typography.uiSize（{mode:?}）"),
            );
            assert_close(
                application.number(&["typography", "uiWeight"]),
                400.0,
                &format!("application.typography.uiWeight（{mode:?}）"),
            );
            assert_close(
                application.number(&["window", "backgroundOpacity"]),
                1.0,
                &format!("application.window.backgroundOpacity（{mode:?}）"),
            );
            assert_close(
                application.number(&["icons", "strokeWidth"]),
                1.5,
                &format!("application.icons.strokeWidth（{mode:?}）"),
            );
            assert_eq!(
                application.text(&["icons", "style"]),
                Some("outline"),
                "application.icons.style（{mode:?}）"
            );
        }
        Ok(())
    }

    /// 原生布局更新后，五家族三模式的画布和窗口底色分别校验。
    ///
    /// 只锁背景、正文、强调色与窗口底色；其余叶值由继承与互异测试覆盖。
    #[test]
    fn bundled_family_surfaces_match_tentative_baseline() -> Result<(), ThemeError> {
        let library = ThemeLibrary::load()?;
        // 家族、模式、内容背景、内容正文、界面强调、窗口底色。
        let cases: [(ThemeFamily, ThemeMode, u32, u32, u32, u32); 15] = [
            (
                ThemeFamily::Aline,
                ThemeMode::Light,
                0xFFFFFF,
                0x444A48,
                0x267561,
                0xF1F2F1,
            ),
            (
                ThemeFamily::Aline,
                ThemeMode::Dark,
                0x252829,
                0xD6D9D7,
                0x8BD4BD,
                0x1C1E1F,
            ),
            (
                ThemeFamily::Aline,
                ThemeMode::Sepia,
                0xFAF5E9,
                0x565045,
                0x466D53,
                0xEEE7D9,
            ),
            (
                ThemeFamily::GitHub,
                ThemeMode::Light,
                0xFF_FF_FF,
                0x1F_23_28,
                0x09_69_DA,
                0xF2F4F7,
            ),
            (
                ThemeFamily::GitHub,
                ThemeMode::Dark,
                0x0D_11_17,
                0xF0_F6_FC,
                0x79_C0_FF,
                0x080D13,
            ),
            (
                ThemeFamily::GitHub,
                ThemeMode::Sepia,
                0xF7_F1_E3,
                0x30_2F_2B,
                0x956D32,
                0xEFE8D9,
            ),
            (
                ThemeFamily::Notion,
                ThemeMode::Light,
                0xFD_FC_FA,
                0x20_21_24,
                0x2E_67_D1,
                0xF2F1EE,
            ),
            (
                ThemeFamily::Notion,
                ThemeMode::Dark,
                0x20_20_1E,
                0xE9_E9_E7,
                0x8A_B4_F8,
                0x191917,
            ),
            (
                ThemeFamily::Notion,
                ThemeMode::Sepia,
                0xFA_F4_E7,
                0x31_2D_25,
                0x86_56_23,
                0xF1EADB,
            ),
            (
                ThemeFamily::Vue,
                ThemeMode::Light,
                0xFB_FD_FC,
                0x243B32,
                0x16_76_54,
                0xEEF3F0,
            ),
            (
                ThemeFamily::Vue,
                ThemeMode::Dark,
                0x12_1F_1A,
                0xD7_EC_E0,
                0x72_D5_A3,
                0x0E1814,
            ),
            (
                ThemeFamily::Vue,
                ThemeMode::Sepia,
                0xF4_F2_E3,
                0x27_37_2E,
                0x32_66_48,
                0xEBEADA,
            ),
            (
                ThemeFamily::Feishu,
                ThemeMode::Light,
                0xFB_FC_FF,
                0x1F_26_33,
                0x24_5B_DB,
                0xEFF2F8,
            ),
            (
                ThemeFamily::Feishu,
                ThemeMode::Dark,
                0x14_1A_27,
                0xE4_EA_F7,
                0x91_AE_FF,
                0x0E1420,
            ),
            (
                ThemeFamily::Feishu,
                ThemeMode::Sepia,
                0xF6_F0_E6,
                0x30_2F_33,
                0x61_50_8C,
                0xECE7DE,
            ),
        ];
        for (family, mode, background, body, accent, window) in cases {
            let styles = library.styles(family, mode, None);
            assert_eq!(
                styles.markdown().color(&["colors", "background"]),
                Some(background),
                "{family:?}/{mode:?} 内容背景"
            );
            assert_eq!(
                styles.markdown().color(&["colors", "body"]),
                Some(body),
                "{family:?}/{mode:?} 内容正文"
            );
            assert_eq!(
                styles.application().color(&["colors", "accent"]),
                Some(accent),
                "{family:?}/{mode:?} 界面强调"
            );
            assert_eq!(
                styles.application().color(&["colors", "window"]),
                Some(window),
                "{family:?}/{mode:?} 窗口底色"
            );
        }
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
        assert_eq!(seen.len(), 15);
    }
}
