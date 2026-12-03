//! 原生字体适配边界：替换内存字体集、发布有效字体代次并报告失败。
//!
//! 字体只在启动或显式切换时安装；渲染路径只读取已发布的字体快照，不读字体
//! 文件。代次表示“有效字体环境”，只在字族确实切换后推进，布局缓存键据此
//! 失效；安装失败、宿主校验拒绝或缺字族不冒充激活成功，也不改变当前有效字族。
//!
//! 安装是**替换**语义：每次非空安装整体替换此前的内存字体集（见锁定 GPUI 的
//! `replace_memory_fonts`）。替换后若校验不通过，则按保存的上一份字体数据回滚，
//! 使平台字体集与已发布环境保持一致。已加载的 face 到进程退出才释放，内存上界
//! 为“切换次数 × 单次字体预算”，该上界记录在 V-06。

use std::borrow::Cow;

use gpui::{Font, FontFallbacks, SharedString, TextSystem, px};

/// 保留的通用字体角色名；字体包不得占用（V-04 主题字体角色保留）。
const RESERVED_FAMILIES: &[&str] = &[
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
    "ui-serif",
    "ui-sans-serif",
    "ui-monospace",
    "ui-rounded",
    "emoji",
    "math",
    "fangsong",
];

/// 最近一次字体动作的结果；失败保留此前的有效字体环境。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FontStatus {
    /// 使用平台默认字体。
    System,
    /// 指定字族已注册且可见。
    Active,
    /// 字体数据无法注册；有效字族与代次不变。
    RegisterFailed,
    /// 字体数据已注册但字族不可见；有效字族与代次不变。
    FamilyMissing,
    /// 宿主校验拒绝：占用保留角色名、遮蔽系统字族，或 `m` 字形/前进宽度无效。
    Rejected,
}

/// 字体安装后端；测试注入替身，生产实现转发 `TextSystem`。
pub(super) trait FontBackend {
    /// 整体替换内存字体集；失败不改变文本系统。空集合表示清空。
    fn replace_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<(), ()>;
    /// 字族是否对平台文本系统可见。
    fn has_family(&self, family: &str) -> bool;
    /// 字族中 `m` 的前进宽度（逻辑像素）；缺字形或无法度量返回 `None`。
    fn m_advance(&self, family: &str) -> Option<f32>;
}

impl FontBackend for TextSystem {
    fn replace_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<(), ()> {
        TextSystem::replace_memory_fonts(self, fonts).map_err(|_| ())
    }

    fn has_family(&self, family: &str) -> bool {
        self.all_font_names().iter().any(|name| name == family)
    }

    fn m_advance(&self, family: &str) -> Option<f32> {
        let font = Font {
            family: SharedString::from(family.to_owned()),
            ..Font::default()
        };
        let id = self.resolve_font(&font);
        self.advance(id, px(16.0), 'm')
            .ok()
            .map(|size| f32::from(size.width))
    }
}

/// 字族名是否占用保留角色名（忽略大小写与首尾空白）。
fn is_reserved_family(family: &str) -> bool {
    let name = family.trim().to_ascii_lowercase();
    name.is_empty() || name.starts_with('.') || RESERVED_FAMILIES.contains(&name.as_str())
}

/// 有效字体环境；`font()` 是渲染唯一可读的字体快照。
pub(super) struct FontEnvironment {
    generation: u64,
    status: FontStatus,
    family: SharedString,
    fallbacks: Option<FontFallbacks>,
    /// 当前内存字体集对应的请求字族；系统字族为 `None`。
    memory_family: Option<SharedString>,
    /// 当前已安装字体数据，供失败回滚；`Borrowed` 复制代价为零。
    installed: Vec<Cow<'static, [u8]>>,
}

impl Default for FontEnvironment {
    fn default() -> Self {
        Self::new()
    }
}

impl FontEnvironment {
    /// 平台默认字体，代次 0。
    pub(super) fn new() -> Self {
        Self {
            generation: 0,
            status: FontStatus::System,
            family: Font::default().family,
            fallbacks: None,
            memory_family: None,
            installed: Vec::new(),
        }
    }

    fn reject(&mut self, status: FontStatus) -> Result<(), FontStatus> {
        self.status = status;
        Err(status)
    }

    /// 安装并切换字族；只有校验通过且字族可见才推进代次并替换快照。
    ///
    /// `fonts` 非空时为事务：宿主校验 → 整体替换 → 可见性与 `m` 前进宽度验证，
    /// 任一步失败都回滚到上一份字体集。`fonts` 为空表示只选择平台已有字族，
    /// 不触碰内存字体集。
    pub(super) fn activate<B: FontBackend + ?Sized>(
        &mut self,
        backend: &B,
        fonts: Vec<Cow<'static, [u8]>>,
        family: SharedString,
        fallbacks: Vec<String>,
    ) -> Result<(), FontStatus> {
        let installing = !fonts.is_empty();
        if installing {
            if is_reserved_family(&family) {
                return self.reject(FontStatus::Rejected);
            }
            // 已可见且不是当前内存字族：字体包会遮蔽系统字族。
            if backend.has_family(&family) && self.memory_family.as_ref() != Some(&family) {
                return self.reject(FontStatus::Rejected);
            }
            let next = fonts.clone();
            if backend.replace_fonts(fonts).is_err() {
                return self.reject(FontStatus::RegisterFailed);
            }
            let failure = if !backend.has_family(&family) {
                Some(FontStatus::FamilyMissing)
            } else if !backend
                .m_advance(&family)
                .is_some_and(|advance| advance.is_finite() && advance > 0.0)
            {
                Some(FontStatus::Rejected)
            } else {
                None
            };
            if let Some(status) = failure {
                // 回滚到上一份字体集；回滚本身失败时平台状态不可知，仍报告原失败。
                let _ = backend.replace_fonts(self.installed.clone());
                return self.reject(status);
            }
            self.installed = next;
            self.memory_family = Some(family.clone());
        } else if !backend.has_family(&family) {
            return self.reject(FontStatus::FamilyMissing);
        }
        self.generation = self.generation.saturating_add(1);
        self.family = family;
        self.fallbacks = (!fallbacks.is_empty()).then(|| FontFallbacks::from_fonts(fallbacks));
        self.status = FontStatus::Active;
        Ok(())
    }

    /// 启动时安装内置字体；M1 不随包分发字体，列表为空时保持平台字体。
    ///
    /// 替换语义下多份内置字体合成一个字体集，以第一项字族为活动字族。
    pub(super) fn activate_bundled<B: FontBackend + ?Sized>(
        &mut self,
        backend: &B,
        fonts: &[(&'static str, &'static [u8])],
    ) {
        let Some((family, _)) = fonts.first() else {
            return;
        };
        let data = fonts
            .iter()
            .map(|(_, bytes)| Cow::Borrowed(*bytes))
            .collect();
        let _ = self.activate(backend, data, SharedString::from(*family), Vec::new());
    }

    /// 当前有效字体代次；进入布局缓存键。
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// 最近一次字体动作的结果；失败必须在界面可见。
    pub(super) fn status(&self) -> FontStatus {
        self.status
    }

    /// 正文字体快照；族与回退来自已发布环境。
    pub(super) fn font(&self) -> Font {
        Font {
            family: self.family.clone(),
            fallbacks: self.fallbacks.clone(),
            ..Font::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::cell::{Cell, RefCell};

    use super::{FontBackend, FontEnvironment, FontStatus};

    struct FakeBackend {
        accept: bool,
        /// 平台已有（系统）字族。
        system: Vec<&'static str>,
        /// 安装成功后可见的字族。
        provides: Vec<&'static str>,
        m_advance: Cell<Option<f32>>,
        added: Cell<usize>,
        installed: RefCell<Vec<Vec<u8>>>,
    }

    impl FakeBackend {
        fn new(accept: bool, system: &[&'static str], provides: &[&'static str]) -> Self {
            Self {
                accept,
                system: system.to_vec(),
                provides: provides.to_vec(),
                m_advance: Cell::new(Some(9.0)),
                added: Cell::new(0),
                installed: RefCell::new(Vec::new()),
            }
        }
    }

    impl FontBackend for FakeBackend {
        fn replace_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<(), ()> {
            self.added.set(self.added.get() + 1);
            if !self.accept {
                return Err(());
            }
            *self.installed.borrow_mut() = fonts.into_iter().map(|bytes| bytes.to_vec()).collect();
            Ok(())
        }

        fn has_family(&self, family: &str) -> bool {
            self.system.contains(&family)
                || (!self.installed.borrow().is_empty() && self.provides.contains(&family))
        }

        fn m_advance(&self, _family: &str) -> Option<f32> {
            self.m_advance.get()
        }
    }

    fn font(bytes: &'static [u8]) -> Vec<Cow<'static, [u8]>> {
        vec![Cow::Borrowed(bytes)]
    }

    #[test]
    fn registration_failure_keeps_previous_generation_and_family() {
        let backend = FakeBackend::new(false, &[], &[]);
        let mut fonts = FontEnvironment::new();
        let result = fonts.activate(&backend, font(b"broken"), "Fixture Sans".into(), Vec::new());
        assert_eq!(result, Err(FontStatus::RegisterFailed));
        assert_eq!(fonts.status(), FontStatus::RegisterFailed);
        assert_eq!(fonts.generation(), 0);
        assert_eq!(fonts.font().family, gpui::Font::default().family);
    }

    #[test]
    fn missing_family_does_not_claim_activation() {
        let backend = FakeBackend::new(true, &[], &["Other Sans"]);
        let mut fonts = FontEnvironment::new();
        let result = fonts.activate(&backend, font(b"font"), "Fixture Sans".into(), Vec::new());
        assert_eq!(result, Err(FontStatus::FamilyMissing));
        assert_eq!(fonts.status(), FontStatus::FamilyMissing);
        assert_eq!(fonts.generation(), 0);
        assert_eq!(fonts.font().family, gpui::Font::default().family);
        assert!(fonts.font().fallbacks.is_none());
        assert!(backend.installed.borrow().is_empty(), "失败后回滚为空集");
    }

    #[test]
    fn activation_publishes_generation_family_and_fallbacks() {
        let backend = FakeBackend::new(true, &[], &["Fixture Sans"]);
        let mut fonts = FontEnvironment::new();
        let result = fonts.activate(
            &backend,
            font(b"font"),
            "Fixture Sans".into(),
            vec!["PingFang SC".to_owned()],
        );
        assert_eq!(result, Ok(()));
        assert_eq!(fonts.status(), FontStatus::Active);
        assert_eq!(fonts.generation(), 1);
        let font = fonts.font();
        assert_eq!(font.family, "Fixture Sans");
        assert!(font.fallbacks.is_some());
        if let Some(fallbacks) = font.fallbacks {
            assert_eq!(fallbacks.fallback_list(), ["PingFang SC"]);
        }
    }

    #[test]
    fn repeated_activation_of_same_family_is_replace_not_shadow() {
        let backend = FakeBackend::new(true, &[], &["Fixture Sans"]);
        let mut fonts = FontEnvironment::new();
        for _ in 0..2 {
            assert_eq!(
                fonts.activate(&backend, font(b"font"), "Fixture Sans".into(), Vec::new()),
                Ok(())
            );
        }
        assert_eq!(fonts.generation(), 2);
        assert_eq!(backend.added.get(), 2);
    }

    #[test]
    fn reserved_role_names_are_rejected_before_install() {
        for name in [
            "monospace",
            "Sans-Serif",
            " system-ui ",
            ".SystemUIFont",
            "",
        ] {
            let backend = FakeBackend::new(true, &[], &[]);
            let mut fonts = FontEnvironment::new();
            let result = fonts.activate(&backend, font(b"font"), name.into(), Vec::new());
            assert_eq!(result, Err(FontStatus::Rejected), "{name:?}");
            assert_eq!(backend.added.get(), 0, "拒绝发生在安装之前");
            assert_eq!(fonts.generation(), 0);
        }
    }

    #[test]
    fn font_shadowing_a_system_family_is_rejected() {
        let backend = FakeBackend::new(true, &["Helvetica"], &["Helvetica"]);
        let mut fonts = FontEnvironment::new();
        let result = fonts.activate(&backend, font(b"font"), "Helvetica".into(), Vec::new());
        assert_eq!(result, Err(FontStatus::Rejected));
        assert_eq!(fonts.status(), FontStatus::Rejected);
        assert_eq!(backend.added.get(), 0);
        assert_eq!(fonts.generation(), 0);
    }

    #[test]
    fn invalid_m_advance_is_rejected_and_rolls_back_to_previous_set() {
        let backend = FakeBackend::new(true, &[], &["Fixture Sans", "Next Sans"]);
        let mut fonts = FontEnvironment::new();
        assert_eq!(
            fonts.activate(&backend, font(b"v1"), "Fixture Sans".into(), Vec::new()),
            Ok(())
        );
        for bad in [None, Some(0.0), Some(f32::NAN), Some(-1.0)] {
            backend.m_advance.set(bad);
            let result = fonts.activate(&backend, font(b"v2"), "Next Sans".into(), Vec::new());
            assert_eq!(result, Err(FontStatus::Rejected), "{bad:?}");
            assert_eq!(*backend.installed.borrow(), vec![b"v1".to_vec()]);
            assert_eq!(fonts.generation(), 1);
            assert_eq!(fonts.font().family, "Fixture Sans");
        }
    }

    #[test]
    fn empty_font_set_selects_existing_family_without_touching_memory_fonts() {
        let backend = FakeBackend::new(false, &["Menlo"], &[]);
        let mut fonts = FontEnvironment::new();
        let result = fonts.activate(&backend, Vec::new(), "Menlo".into(), Vec::new());
        assert_eq!(result, Ok(()));
        assert_eq!(backend.added.get(), 0);
        assert_eq!(fonts.generation(), 1);
        assert_eq!(
            fonts.activate(&backend, Vec::new(), "Missing".into(), Vec::new()),
            Err(FontStatus::FamilyMissing)
        );
    }

    #[test]
    fn bundled_list_is_explicit_and_optional() {
        let backend = FakeBackend::new(true, &[], &[]);
        let mut fonts = FontEnvironment::new();
        fonts.activate_bundled(&backend, &[]);
        assert_eq!(fonts.generation(), 0);
        assert_eq!(fonts.status(), FontStatus::System);
        assert_eq!(backend.added.get(), 0);
    }

    #[test]
    fn bundled_fonts_install_as_one_set_with_first_family_active() {
        let backend = FakeBackend::new(true, &[], &["Fixture Sans"]);
        let mut fonts = FontEnvironment::new();
        fonts.activate_bundled(&backend, &[("Fixture Sans", b"a"), ("Fixture Mono", b"b")]);
        assert_eq!(backend.added.get(), 1);
        assert_eq!(backend.installed.borrow().len(), 2);
        assert_eq!(fonts.font().family, "Fixture Sans");
    }
}
