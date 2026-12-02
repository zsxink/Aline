//! 受限读取一个主题包。宿主持有输入字节、取消状态和后续安装事务。
//! 本模块识别归档、预检路径与大小，并在内存返回普通文件，不访问磁盘或加载字体。

mod directory;
mod path;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::Read;
use std::ops::Range;
use std::time::{Duration, Instant};

use zip::ZipArchive;
use zip::read::{ArchiveOffset, Config};

use directory::{CentralEntry, Directory};
pub use path::ThemePaths;

/// ZIP 源字节上限，宿主读取文件时也应使用同一限额。
pub const MAX_THEME_ZIP_BYTES: usize = 64 * 1024 * 1024;

const MAX_EXPANDED_BYTES: usize = 128 * 1024 * 1024;
const MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_RATIO: u64 = 100;
const READ_LIMIT: Duration = Duration::from_secs(5);
const READ_CHUNK: usize = 32 * 1024;

/// ZIP 传输层校验错误。内容格式及磁盘发布错误归安装宿主。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeArchiveError {
    /// ZIP 结构、条目头、实际大小或校验和无效。
    InvalidArchive,
    /// 条目类型、压缩算法、加密或其他条目标志不受支持。
    UnsupportedEntry,
    /// 路径结构越界，或宿主不能为该路径生成安全的等价键。
    UnsafePath,
    /// 重复路径、同义路径或文件占用目录路径。
    PathCollision,
    /// 目录不是单个主题包，或缺少固定 JSON 文件。
    InvalidRoot,
    /// 包体、条目、路径、压缩比或实际读取达到冻结限额。
    Budget,
    /// 宿主取消本次读取。
    Cancelled,
    /// 归档读取耗时超限，未向调用方返回数据。
    TimedOut,
}

/// 受检归档的包根及所有普通文件。
///
/// 键保留原始拼写并以包根为基准。调用方仍需核对包根和清单 ID、
/// 资源集合、所有数据及字体激活，然后才可发布安装。
#[derive(Debug)]
pub struct ThemeArchive {
    root: Option<String>,
    files: BTreeMap<String, Vec<u8>>,
}

impl ThemeArchive {
    /// 检查并读取归档。比较键应实现 Unicode NFC 后完整的不依赖语言的
    /// 大小写折叠，无法提供正确等价键时返回 `None` 拒绝该路径。
    ///
    /// 比较键仅供碰撞检查，绝不作为文件名。建议后台执行；本函数在各阶段
    /// 检查取消，在解压过程中按固定大小读取并计量。
    pub fn read(
        bytes: &[u8],
        comparison_key: impl Fn(&str) -> Option<String>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, ThemeArchiveError> {
        if bytes.len() > MAX_THEME_ZIP_BYTES {
            return Err(ThemeArchiveError::Budget);
        }
        let started = Instant::now();
        let check = || {
            if cancelled() {
                Err(ThemeArchiveError::Cancelled)
            } else if started.elapsed() >= READ_LIMIT {
                Err(ThemeArchiveError::TimedOut)
            } else {
                Ok(())
            }
        };
        check()?;
        let directory = Directory::parse(bytes)?;
        let finding = Cell::new(true);
        let config = Config {
            archive_offset: ArchiveOffset::Known(0),
        };
        let mut archive = ZipArchive::with_config(config, directory.cursor(bytes, &finding))
            .map_err(|_| ThemeArchiveError::InvalidArchive)?;
        finding.set(false);
        if archive.central_directory_start() != directory.start as u64 || archive.offset() != 0 {
            return Err(ThemeArchiveError::InvalidArchive);
        }
        if archive.len() != directory.entries.len() {
            // 锁定版本会合并重名，物理计数和去重后个数必须相等。
            return Err(ThemeArchiveError::PathCollision);
        }

        let mut paths = ThemePaths::default();
        let mut entries = Vec::with_capacity(archive.len());
        let mut spans = Vec::with_capacity(archive.len());
        let mut declared_total = 0;
        for (index, offset) in directory.entries.into_iter().enumerate() {
            check()?;
            let entry = archive
                .by_index_raw(index)
                .map_err(|_| ThemeArchiveError::InvalidArchive)?;
            if entry.central_header_start() != offset as u64 || entry.encrypted() {
                return Err(ThemeArchiveError::InvalidArchive);
            }
            let central = CentralEntry::parse(bytes, offset, bytes.len())?;
            let is_dir = entry.is_dir();
            central.validate_kind(is_dir, entry.unix_mode())?;
            if is_dir && entry.size() != 0 {
                return Err(ThemeArchiveError::InvalidArchive);
            }
            paths.record(entry.name(), is_dir, &comparison_key)?;
            let size = checked_declared_size(entry.size(), entry.compressed_size())?;
            declared_total = push_size(declared_total, size)?;
            spans.push(central.bind_local(bytes, &entry, directory.start)?);
            entries.push(EntryMeta {
                name: entry.name().to_owned(),
                is_dir,
                size,
            });
        }
        check_spans(spans, directory.start)?;
        let root = package_root(&entries)?.map(str::to_owned);

        let mut files = BTreeMap::new();
        let mut total = 0;
        let mut buffer = vec![0; READ_CHUNK];
        for (index, slot) in entries.into_iter().enumerate() {
            check()?;
            let mut stream = archive
                .by_index(index)
                .map_err(|_| ThemeArchiveError::InvalidArchive)?;
            let data = read_entry(&mut stream, &mut buffer, &mut total, slot.size, &check)?;
            if !slot.is_dir {
                let relative = relative_name(&slot.name, root.as_deref())?;
                files.insert(relative.to_owned(), data);
            }
        }
        check()?;
        Ok(Self { root, files })
    }

    /// 包含所有文件的单层包装目录。根放置形式没有包装目录。
    pub fn root_name(&self) -> Option<&str> {
        self.root.as_deref()
    }

    /// 所有普通文件的相对路径及其内容，供宿主验证清单集合。
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.files
    }

    /// 将已验证的普通文件交给安装宿主。
    pub fn into_files(self) -> BTreeMap<String, Vec<u8>> {
        self.files
    }
}

/// 供仅允许 ASCII 的调用方使用的比较键。
///
/// 非 ASCII 路径返回 `None`。任意主题包导入须提供完整 Unicode 后端。
pub fn ascii_path_key(path: &str) -> Option<String> {
    path.is_ascii().then(|| path.to_ascii_lowercase())
}

struct EntryMeta {
    name: String,
    is_dir: bool,
    size: usize,
}

fn checked_declared_size(plain: u64, compressed: u64) -> Result<usize, ThemeArchiveError> {
    if plain > MAX_ENTRY_BYTES as u64
        || compressed > MAX_THEME_ZIP_BYTES as u64
        || plain > compressed.saturating_mul(MAX_RATIO)
    {
        return Err(ThemeArchiveError::Budget);
    }
    usize::try_from(plain).map_err(|_| ThemeArchiveError::Budget)
}

fn push_size(before: usize, size: usize) -> Result<usize, ThemeArchiveError> {
    before
        .checked_add(size)
        .filter(|&total| total <= MAX_EXPANDED_BYTES)
        .ok_or(ThemeArchiveError::Budget)
}

fn check_spans(mut spans: Vec<Range<usize>>, directory: usize) -> Result<(), ThemeArchiveError> {
    spans.sort_unstable_by_key(|span| span.start);
    let mut offset = 0;
    for span in spans {
        if span.start != offset {
            return Err(ThemeArchiveError::InvalidArchive);
        }
        offset = span.end;
    }
    if offset != directory {
        return Err(ThemeArchiveError::InvalidArchive);
    }
    Ok(())
}

fn package_root(entries: &[EntryMeta]) -> Result<Option<&str>, ThemeArchiveError> {
    let mut manifests = entries
        .iter()
        .filter(|entry| !entry.is_dir && entry.name.rsplit('/').next() == Some("theme.json"));
    let manifest = manifests.next().ok_or(ThemeArchiveError::InvalidRoot)?;
    let root = manifest.name.rsplit_once('/').map(|(root, _)| root);
    if manifests.next().is_some() || root.is_some_and(|root| root.contains('/')) {
        return Err(ThemeArchiveError::InvalidRoot);
    }
    let mut required = ["application.json", "highlight.json", "markdown.json"];
    for entry in entries {
        if entry.is_dir && root.is_some_and(|name| entry.name.strip_suffix('/') == Some(name)) {
            continue;
        }
        let relative = relative_name(&entry.name, root)?;
        if !entry.is_dir
            && let Some(name) = required.iter_mut().find(|name| **name == relative)
        {
            *name = "";
        }
    }
    if required.into_iter().any(|name| !name.is_empty()) {
        return Err(ThemeArchiveError::InvalidRoot);
    }
    Ok(root)
}

fn relative_name<'a>(path: &'a str, root: Option<&str>) -> Result<&'a str, ThemeArchiveError> {
    match root {
        Some(root) => path
            .strip_prefix(root)
            .and_then(|remaining| remaining.strip_prefix('/'))
            .ok_or(ThemeArchiveError::InvalidRoot),
        None => Ok(path),
    }
}

fn read_entry(
    stream: &mut impl Read,
    buffer: &mut [u8],
    total: &mut usize,
    declared: usize,
    check: &impl Fn() -> Result<(), ThemeArchiveError>,
) -> Result<Vec<u8>, ThemeArchiveError> {
    // 分片增长；归档声明即使在预算内，也不能预先要求分配那么多。
    let mut data = Vec::new();
    loop {
        check()?;
        // 预算端点仍探读一字节，触发真实 EOF/CRC 校验，防止截断后成功。
        let capacity = (declared - data.len() + 1).min(buffer.len());
        let read = stream
            .read(&mut buffer[..capacity])
            .map_err(|_| ThemeArchiveError::InvalidArchive)?;
        if read == 0 {
            if data.len() != declared {
                return Err(ThemeArchiveError::InvalidArchive);
            }
            return Ok(data);
        }
        if read > declared - data.len() {
            return Err(ThemeArchiveError::InvalidArchive);
        }
        *total = push_size(*total, read)?;
        data.extend_from_slice(&buffer[..read]);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    use super::{ThemeArchive, ThemeArchiveError, ascii_path_key};

    fn archive(
        root: &str,
        extra: &[(&str, &[u8])],
        method: CompressionMethod,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(method);
        for name in [
            "theme.json",
            "markdown.json",
            "application.json",
            "highlight.json",
        ] {
            writer.start_file(format!("{root}{name}"), options)?;
            writer.write_all(b"{}")?;
        }
        for (name, bytes) in extra {
            writer.start_file(*name, options)?;
            writer.write_all(bytes)?;
        }
        Ok(writer.finish()?.into_inner())
    }

    #[test]
    fn reads_root_and_single_wrapper_with_bounded_file_bytes()
    -> Result<(), Box<dyn std::error::Error>> {
        for (root, method) in [
            ("", CompressionMethod::Stored),
            ("sample/", CompressionMethod::Deflated),
        ] {
            let name = format!("{root}previews/light.png");
            let bytes = archive(root, &[(&name, b"png bytes")], method)?;
            let parsed = ThemeArchive::read(&bytes, ascii_path_key, || false)
                .map_err(|error| format!("{error:?}"))?;
            assert_eq!(parsed.root_name(), root.strip_suffix('/'));
            assert_eq!(
                parsed.files().get("previews/light.png").map(Vec::as_slice),
                Some(&b"png bytes"[..])
            );
            assert_eq!(parsed.files().len(), 5);
        }
        Ok(())
    }

    #[test]
    fn rejects_traversal_collisions_corruption_and_cancelled_reads()
    -> Result<(), Box<dyn std::error::Error>> {
        for (extra, wanted) in [
            (
                vec![("../escape", &b"x"[..])],
                ThemeArchiveError::UnsafePath,
            ),
            (
                vec![("THEME.JSON", &b"x"[..])],
                ThemeArchiveError::PathCollision,
            ),
            (
                vec![("fonts", &b"x"[..]), ("fonts/a.otf", &b"x"[..])],
                ThemeArchiveError::PathCollision,
            ),
        ] {
            let bytes = archive("", &extra, CompressionMethod::Stored)?;
            assert_eq!(
                ThemeArchive::read(&bytes, ascii_path_key, || false).err(),
                Some(wanted)
            );
        }

        let mut bytes = archive("", &[], CompressionMethod::Stored)?;
        assert_eq!(
            ThemeArchive::read(&bytes, ascii_path_key, || true).err(),
            Some(ThemeArchiveError::Cancelled)
        );
        let first_data = 30 + "theme.json".len();
        *bytes.get_mut(first_data).ok_or("缺少首项内容")? ^= 1;
        assert_eq!(
            ThemeArchive::read(&bytes, ascii_path_key, || false).err(),
            Some(ThemeArchiveError::InvalidArchive)
        );
        Ok(())
    }
}
