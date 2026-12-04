//! 标签栏的纯展示模型：标题消歧、完整路径与无障碍名称。
//!
//! 本模块不依赖 GPUI、窗口或文件系统：调用方按标签顺序给出名称与已解析
//! 路径，这里只决定标签主体显示什么。同名文件用最短唯一父目录前缀区分；
//! 完整路径另存一份，供标签列表与无障碍名称使用。

use std::path::Path;

/// 一个标签的展示输入。
#[derive(Clone, Copy, Debug)]
pub(crate) struct TabLabelInput<'a> {
    /// 标签名称（文件名或未命名占位）；调用方保证非空。
    pub(crate) name: &'a str,
    /// 已解析的完整路径；未命名或没有路径的标签为 `None`。
    pub(crate) path: Option<&'a Path>,
}

/// 单个标签的展示结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TabLabel {
    /// 截断前的标签主体；同名文件带最短唯一父目录前缀。
    title: String,
    /// 主体含父目录时用中间省略，让前缀与文件名两端都保留。
    keep_two_ends: bool,
    /// 完整路径；没有路径时为 `None`。
    path: Option<String>,
}

impl TabLabel {
    /// 标签主体；渲染层据此截断。
    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    /// 是否用中间省略；带路径前缀时为 `true`。
    pub(crate) fn keep_two_ends(&self) -> bool {
        self.keep_two_ends
    }

    /// 完整路径。
    pub(crate) fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    /// 无障碍名称：名称与完整路径；没有路径时只有名称。
    pub(crate) fn accessible(&self) -> String {
        match &self.path {
            Some(path) => format!("{} — {path}", self.title),
            None => self.title.clone(),
        }
    }
}

/// 为按标签顺序给出的输入计算展示标签。
///
/// 名称唯一的标签直接显示名称；同名标签按路径尾部组件由短到长寻找能区分
/// 彼此的最短后缀，例如 `docs/a.md` 与 `archive/a.md`。没有路径的同名标签
/// （例如多个未命名窗口）无法用路径区分，保持名称不变。
pub(crate) fn label_tabs(inputs: &[TabLabelInput<'_>]) -> Vec<TabLabel> {
    let titles: Vec<String> = inputs
        .iter()
        .enumerate()
        .map(|(index, input)| disambiguated_title(inputs, index, input))
        .collect();
    inputs
        .iter()
        .zip(titles)
        .map(|(input, title)| TabLabel {
            keep_two_ends: title != input.name && title.contains('/'),
            title,
            path: input.path.map(|path| path.to_string_lossy().into_owned()),
        })
        .collect()
}

/// 唯一名称直接返回；同名时取能与其他同名路径区分的最短尾部组件。
fn disambiguated_title(
    inputs: &[TabLabelInput<'_>],
    index: usize,
    input: &TabLabelInput<'_>,
) -> String {
    let mut duplicates = inputs
        .iter()
        .enumerate()
        .filter(|(other, candidate)| *other != index && candidate.name == input.name)
        .map(|(_, candidate)| candidate);
    if duplicates.next().is_none() {
        return input.name.to_owned();
    }
    let Some(path) = input.path else {
        return input.name.to_owned();
    };
    let components: Vec<_> = path
        .components()
        .map(|component| component.as_os_str())
        .collect();
    for depth in 2..=components.len() {
        let suffix = &components[components.len() - depth..];
        let unique = inputs
            .iter()
            .enumerate()
            .filter(|(other, candidate)| *other != index && candidate.name == input.name)
            .all(|(_, candidate)| {
                let Some(other_path) = candidate.path else {
                    // 没有路径的同名标签保持原名，加前缀的这一个已经可区分。
                    return true;
                };
                let other: Vec<_> = other_path
                    .components()
                    .map(|component| component.as_os_str())
                    .collect();
                other.len() < depth || other[other.len() - depth..] != *suffix
            });
        if unique {
            return suffix
                .iter()
                .map(|component| component.to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
        }
    }
    input.name.to_owned()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{TabLabelInput, label_tabs};

    fn input<'a>(name: &'a str, path: Option<&'a str>) -> TabLabelInput<'a> {
        TabLabelInput {
            name,
            path: path.map(Path::new),
        }
    }

    #[test]
    fn distinct_names_keep_the_name_and_no_parent_prefix() {
        let labels = label_tabs(&[
            input("a.md", Some("/tmp/one/a.md")),
            input("b.md", Some("/tmp/two/b.md")),
        ]);
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[0].title(), "a.md");
        assert!(!labels[0].keep_two_ends());
        assert_eq!(labels[1].title(), "b.md");
        assert!(!labels[1].keep_two_ends());
    }

    #[test]
    fn identical_names_gain_their_shortest_unique_parent_suffix() {
        let labels = label_tabs(&[
            input("a.md", Some("/tmp/docs/a.md")),
            input("b.md", Some("/tmp/other/b.md")),
            input("a.md", Some("/tmp/archive/a.md")),
        ]);
        assert_eq!(labels[0].title(), "docs/a.md");
        assert!(labels[0].keep_two_ends());
        assert_eq!(labels[1].title(), "b.md");
        assert!(!labels[1].keep_two_ends());
        assert_eq!(labels[2].title(), "archive/a.md");
        assert!(labels[2].keep_two_ends());
    }

    #[test]
    fn identical_file_names_in_same_named_folders_widen_the_suffix_until_unique() {
        let labels = label_tabs(&[
            input("a.md", Some("/tmp/one/docs/a.md")),
            input("a.md", Some("/tmp/two/docs/a.md")),
        ]);
        assert_eq!(labels[0].title(), "one/docs/a.md");
        assert_eq!(labels[1].title(), "two/docs/a.md");
        assert!(labels[0].keep_two_ends());
        assert!(labels[1].keep_two_ends());
    }

    #[test]
    fn labels_without_a_path_stay_undecorated() {
        let labels = label_tabs(&[input("未命名文档", None), input("未命名文档", None)]);
        assert_eq!(labels[0].title(), "未命名文档");
        assert_eq!(labels[1].title(), "未命名文档");
        assert!(!labels[0].keep_two_ends());
        assert_eq!(labels[0].path(), None);
    }

    #[test]
    fn accessible_label_carries_the_full_path() {
        let labels = label_tabs(&[
            input("a.md", Some("/tmp/docs/a.md")),
            input("a.md", Some("/tmp/archive/a.md")),
        ]);
        assert_eq!(labels[0].path(), Some("/tmp/docs/a.md"));
        assert_eq!(labels[0].accessible(), "docs/a.md — /tmp/docs/a.md");
        assert_eq!(labels[1].accessible(), "archive/a.md — /tmp/archive/a.md");

        let untitled = label_tabs(&[input("未命名文档", None)]);
        assert_eq!(untitled[0].accessible(), "未命名文档");
    }
}
