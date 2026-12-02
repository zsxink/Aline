//! 在归档库分配目录前预检单卷 ZIP/ZIP64，并绑定中央目录与本地头。

use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::ops::Range;

use super::ThemeArchiveError;

const EOCD: &[u8; 4] = b"PK\x05\x06";
const EOCD_SIZE: usize = 22;
const MAX_ENTRIES: usize = 512;

type Result<T> = std::result::Result<T, ThemeArchiveError>;

pub(super) struct Directory {
    pub(super) start: usize,
    footer: usize,
    pub(super) entries: Vec<usize>,
}

impl Directory {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        let tail_size = EOCD_SIZE + usize::from(u16::MAX);
        let tail_start = bytes.len().saturating_sub(tail_size);
        let tail = &bytes[tail_start..];
        let footer = tail
            .windows(EOCD_SIZE)
            .enumerate()
            .rev()
            .find_map(|(offset, block)| {
                let comment_size = usize::from(number16(block, 20).ok()?);
                (block.starts_with(EOCD) && offset + EOCD_SIZE + comment_size == tail.len())
                    .then_some(tail_start + offset)
            })
            .ok_or(ThemeArchiveError::InvalidArchive)?;
        let end = &bytes[footer..];
        if number16(end, 4)? != 0 || number16(end, 6)? != 0 {
            return Err(ThemeArchiveError::InvalidArchive);
        }
        let disk_entries = number16(end, 8)?;
        let total_entries = number16(end, 10)?;
        let size = number32(end, 12)?;
        let offset = number32(end, 16)?;
        let locator = footer
            .checked_sub(20)
            .and_then(|start| bytes.get(start..footer));
        let locator = locator.filter(|block| block.starts_with(b"PK\x06\x07"));
        let (count, start, size, end) = match locator {
            Some(locator) => {
                let (count, start, length, record) = read_zip64(bytes, locator, footer - 20)?;
                if !zip64_matches(u64::from(disk_entries), u64::from(u16::MAX), count)
                    || !zip64_matches(u64::from(total_entries), u64::from(u16::MAX), count)
                    || !zip64_matches(u64::from(size), u64::from(u32::MAX), length)
                    || !zip64_matches(u64::from(offset), u64::from(u32::MAX), start)
                {
                    return Err(ThemeArchiveError::InvalidArchive);
                }
                (count, start, length, record)
            }
            None if disk_entries == total_entries => (
                u64::from(total_entries),
                u64::from(offset),
                u64::from(size),
                footer,
            ),
            None => return Err(ThemeArchiveError::InvalidArchive),
        };
        if count > MAX_ENTRIES as u64 {
            return Err(ThemeArchiveError::Budget);
        }
        let count = narrow(count)?;
        let start = narrow(start)?;
        let size = narrow(size)?;
        if count == 0 || start.checked_add(size) != Some(end) {
            return Err(ThemeArchiveError::InvalidArchive);
        }
        let mut entries = Vec::with_capacity(count);
        let mut offset = start;
        for _ in 0..count {
            let header = CentralEntry::parse(bytes, offset, end)?;
            entries.push(offset);
            offset = header.end;
        }
        if offset != end {
            return Err(ThemeArchiveError::InvalidArchive);
        }
        Ok(Self {
            start,
            footer,
            entries,
        })
    }

    pub(super) fn cursor<'a>(&self, bytes: &'a [u8], finding: &'a Cell<bool>) -> CheckedCursor<'a> {
        CheckedCursor {
            cursor: Cursor::new(bytes),
            finding,
            directory: self.start,
            footer: self.footer,
        }
    }
}

// zip 8.6.0 可以在错误时回退到较旧的 EOCD。元数据阶段屏蔽载荷与注释，
// 并拒绝尝试采用中央目录字段内嵌的 EOCD，避免绕过已预检的条目数。
pub(super) struct CheckedCursor<'a> {
    cursor: Cursor<&'a [u8]>,
    finding: &'a Cell<bool>,
    directory: usize,
    footer: usize,
}

impl Read for CheckedCursor<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let start = usize::try_from(self.cursor.position()).map_err(io::Error::other)?;
        let count = self.cursor.read(output)?;
        if self.finding.get() {
            output[..self.directory.saturating_sub(start).min(count)].fill(0);
            let comment = self.footer + EOCD_SIZE;
            output[comment.saturating_sub(start).min(count)..count].fill(0);
        }
        Ok(count)
    }
}

impl Seek for CheckedCursor<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let offset = self.cursor.seek(position)?;
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        if self.finding.get()
            && (self.directory..self.footer).contains(&start)
            && self.cursor.get_ref()[start..].starts_with(EOCD)
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "EOCD"));
        }
        Ok(offset)
    }
}

fn zip64_matches(classic: u64, marker: u64, actual: u64) -> bool {
    classic == marker || classic == actual
}

fn read_zip64(
    bytes: &[u8],
    locator: &[u8],
    locator_start: usize,
) -> Result<(u64, u64, u64, usize)> {
    if number32(locator, 4)? != 0 || number32(locator, 16)? != 1 {
        return Err(ThemeArchiveError::InvalidArchive);
    }
    let position = narrow(number64(locator, 8)?)?;
    let record = bytes
        .get(position..locator_start)
        .ok_or(ThemeArchiveError::InvalidArchive)?;
    if !record.starts_with(b"PK\x06\x06")
        || record.len() < 56
        || narrow(number64(record, 4)?)?.checked_add(12) != Some(record.len())
        || number32(record, 16)? != 0
        || number32(record, 20)? != 0
        || number64(record, 24)? != number64(record, 32)?
    {
        return Err(ThemeArchiveError::InvalidArchive);
    }
    Ok((
        number64(record, 32)?,
        number64(record, 48)?,
        number64(record, 40)?,
        position,
    ))
}

pub(super) struct CentralEntry<'a> {
    end: usize,
    name: &'a [u8],
    flags: u16,
    method: u16,
    attributes: u32,
    crc: u32,
    zip64_sizes: bool,
}

impl<'a> CentralEntry<'a> {
    pub(super) fn parse(bytes: &'a [u8], start: usize, limit: usize) -> Result<Self> {
        let bytes = bytes
            .get(start..limit)
            .ok_or(ThemeArchiveError::InvalidArchive)?;
        if !bytes.starts_with(b"PK\x01\x02") || number16(bytes, 34)? != 0 {
            return Err(ThemeArchiveError::InvalidArchive);
        }
        let flags = number16(bytes, 8)?;
        let method = number16(bytes, 10)?;
        if flags & !0x080e != 0 || !matches!(method, 0 | 8) {
            return Err(ThemeArchiveError::UnsupportedEntry);
        }
        let name_end = 46 + usize::from(number16(bytes, 28)?);
        let extra_end = name_end + usize::from(number16(bytes, 30)?);
        let entry_end = extra_end + usize::from(number16(bytes, 32)?);
        bytes
            .get(..entry_end)
            .ok_or(ThemeArchiveError::InvalidArchive)?;
        let name = &bytes[46..name_end];
        if flags & 0x0800 != 0 && str::from_utf8(name).is_err() {
            return Err(ThemeArchiveError::UnsafePath);
        }
        validate_extra(&bytes[name_end..extra_end])?;
        Ok(Self {
            end: start + entry_end,
            name,
            flags,
            method,
            attributes: number32(bytes, 38)?,
            crc: number32(bytes, 16)?,
            zip64_sizes: number32(bytes, 20)? == u32::MAX || number32(bytes, 24)? == u32::MAX,
        })
    }

    pub(super) fn bind_local<R: Read>(
        &self,
        bytes: &[u8],
        file: &zip::read::ZipFile<'_, R>,
        directory: usize,
    ) -> Result<Range<usize>> {
        let start = narrow(file.header_start())?;
        let compressed = narrow(file.compressed_size())?;
        let size = narrow(file.size())?;
        let local = bytes
            .get(start..directory)
            .ok_or(ThemeArchiveError::InvalidArchive)?;
        if !local.starts_with(b"PK\x03\x04")
            || self.flags != number16(local, 6)?
            || self.method != number16(local, 8)?
            || file.name_raw() != self.name
            || self.crc != file.crc32()
            || (self.method == 0 && compressed != size)
        {
            return Err(ThemeArchiveError::InvalidArchive);
        }
        let name_end = 30 + usize::from(number16(local, 26)?);
        let data_offset = name_end + usize::from(number16(local, 28)?);
        let extra = local
            .get(name_end..data_offset)
            .ok_or(ThemeArchiveError::InvalidArchive)?;
        if local.get(30..name_end) != Some(self.name)
            || file
                .data_start()
                .and_then(|position| usize::try_from(position).ok())
                != Some(start + data_offset)
        {
            return Err(ThemeArchiveError::InvalidArchive);
        }
        validate_extra(extra)?;
        let stored_end = data_offset
            .checked_add(compressed)
            .ok_or(ThemeArchiveError::InvalidArchive)?;
        let remainder = local
            .get(stored_end..)
            .ok_or(ThemeArchiveError::InvalidArchive)?;
        let local_compressed = number32(local, 18)?;
        let local_size = number32(local, 22)?;
        let extended = local_compressed == u32::MAX || local_size == u32::MAX;
        let end = if self.flags & 8 == 0 {
            let (local_size, local_compressed) = local_sizes(extra, local_size, local_compressed)?;
            if number32(local, 14)? != self.crc
                || local_size != file.size()
                || local_compressed != file.compressed_size()
            {
                return Err(ThemeArchiveError::InvalidArchive);
            }
            stored_end
        } else {
            let descriptor_size =
                self.descriptor_size(remainder, file.compressed_size(), file.size(), extended)?;
            stored_end + descriptor_size
        };
        Ok(start..(start + end))
    }

    fn descriptor_size(
        &self,
        bytes: &[u8],
        compressed: u64,
        size: u64,
        extended: bool,
    ) -> Result<usize> {
        let zip64 = extended || self.zip64_sizes;
        let has_signature = bytes.starts_with(b"PK\x07\x08");
        let optional_signature = if has_signature { &[4, 0][..] } else { &[0][..] };
        for &offset in optional_signature {
            let part = &bytes[offset..];
            let (recorded_compressed, recorded_size, length) = if zip64 {
                (number64(part, 4), number64(part, 12), 20)
            } else {
                (
                    number32(part, 4).map(u64::from),
                    number32(part, 8).map(u64::from),
                    12,
                )
            };
            if number32(part, 0) == Ok(self.crc)
                && recorded_compressed == Ok(compressed)
                && recorded_size == Ok(size)
            {
                return Ok(offset + length);
            }
        }
        Err(ThemeArchiveError::InvalidArchive)
    }

    pub(super) fn validate_kind(&self, directory: bool, mode: Option<u32>) -> Result<()> {
        let unix_type = mode.unwrap_or(0) & 0o170_000;
        let expected = if directory { 0o040_000 } else { 0o100_000 };
        // DOS 卷标、重解析点、目录属性与本地文件类型冲突均拒绝。
        if (unix_type != 0 && unix_type != expected)
            || self.attributes & 0x0408 != 0
            || (!directory && self.attributes & 0x10 != 0)
        {
            return Err(ThemeArchiveError::UnsupportedEntry);
        }
        Ok(())
    }
}

fn local_sizes(extra: &[u8], size: u32, compressed: u32) -> Result<(u64, u64)> {
    if size != u32::MAX && compressed != u32::MAX {
        return Ok((u64::from(size), u64::from(compressed)));
    }
    let mut extra = extra;
    while !extra.is_empty() {
        let id = number16(extra, 0)?;
        let length = usize::from(number16(extra, 2)?);
        let field = extra
            .get(4..4 + length)
            .ok_or(ThemeArchiveError::InvalidArchive)?;
        if id == 0x0001 {
            let (size, offset) = if size == u32::MAX {
                (number64(field, 0)?, 8)
            } else {
                (u64::from(size), 0)
            };
            let compressed = if compressed == u32::MAX {
                number64(field, offset)?
            } else {
                u64::from(compressed)
            };
            return Ok((size, compressed));
        }
        extra = &extra[4 + length..];
    }
    Err(ThemeArchiveError::InvalidArchive)
}

fn validate_extra(mut bytes: &[u8]) -> Result<()> {
    while !bytes.is_empty() {
        let id = number16(bytes, 0)?;
        let size = usize::from(number16(bytes, 2)?);
        if id == 0x756e || (id == 0x000d && size > 12) {
            return Err(ThemeArchiveError::UnsupportedEntry);
        }
        bytes = bytes
            .get(4 + size..)
            .ok_or(ThemeArchiveError::InvalidArchive)?;
    }
    Ok(())
}

fn integer<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N]> {
    bytes
        .get(offset..offset + N)
        .and_then(|window| window.try_into().ok())
        .ok_or(ThemeArchiveError::InvalidArchive)
}

fn number16(bytes: &[u8], offset: usize) -> Result<u16> {
    integer(bytes, offset).map(u16::from_le_bytes)
}

fn number32(bytes: &[u8], offset: usize) -> Result<u32> {
    integer(bytes, offset).map(u32::from_le_bytes)
}

fn number64(bytes: &[u8], offset: usize) -> Result<u64> {
    integer(bytes, offset).map(u64::from_le_bytes)
}

fn narrow(value: u64) -> Result<usize> {
    usize::try_from(value).map_err(|_| ThemeArchiveError::InvalidArchive)
}
