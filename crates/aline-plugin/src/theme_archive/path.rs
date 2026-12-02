//! 包路径原样保留，等价键只用于碰撞判断。

use std::collections::BTreeMap;

use super::ThemeArchiveError;

const PATH_BYTES: usize = 255;
const PATH_SEGMENTS: usize = 16;

/// 按归档的跨平台规则累积并验证同一包内的路径。
#[derive(Default)]
pub struct ThemePaths {
    entries: BTreeMap<String, PathRecord>,
}

struct PathRecord {
    spelling: String,
    directory: bool,
    explicit: bool,
}

impl ThemePaths {
    /// 登记一条普通文件路径或带终止斜杠的目录路径。
    pub fn record(
        &mut self,
        name: &str,
        directory: bool,
        key: &impl Fn(&str) -> Option<String>,
    ) -> Result<(), ThemeArchiveError> {
        use std::collections::btree_map::Entry;

        let path = if directory {
            name.strip_suffix('/')
                .ok_or(ThemeArchiveError::UnsafePath)?
        } else {
            name
        };
        validate(path)?;
        // 隐式父目录也参与碰撞判断，例如 Fonts/a 与 fonts/b。
        let parents = path
            .match_indices('/')
            .map(|(end, _)| (&path[..end], false));
        for (spelling, explicit) in parents.chain([(path, true)]) {
            let directory = !explicit || directory;
            let comparison = key(spelling).ok_or(ThemeArchiveError::UnsafePath)?;
            if comparison.is_empty() {
                return Err(ThemeArchiveError::UnsafePath);
            }
            match self.entries.entry(comparison) {
                Entry::Occupied(mut entry) => {
                    let record = entry.get_mut();
                    if record.spelling != spelling
                        || !record.directory
                        || !directory
                        || (record.explicit && explicit)
                    {
                        return Err(ThemeArchiveError::PathCollision);
                    }
                    record.explicit |= explicit;
                }
                Entry::Vacant(entry) => {
                    entry.insert(PathRecord {
                        spelling: spelling.to_owned(),
                        directory,
                        explicit,
                    });
                }
            }
        }
        Ok(())
    }
}

fn validate(path: &str) -> Result<(), ThemeArchiveError> {
    if path.len() > PATH_BYTES || path.split('/').count() > PATH_SEGMENTS {
        return Err(ThemeArchiveError::Budget);
    }
    if path.split('/').any(|segment| {
        segment.is_empty()
            || segment.ends_with([' ', '.'])
            || segment.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            || segment.chars().any(char::is_control)
            || windows_device(segment)
    }) {
        return Err(ThemeArchiveError::UnsafePath);
    }
    Ok(())
}

fn windows_device(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let stem = stem.to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) || stem
        .strip_prefix("com")
        .or_else(|| stem.strip_prefix("lpt"))
        .is_some_and(|number| {
            matches!(
                number,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}
