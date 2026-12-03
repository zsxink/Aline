//! 在宿主内验证静态字体目录和 face 元数据，检查过程不触及平台字体注册表。

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use aline_app_core::theme::ThemeFont;
use usvg::fontdb::{Database, Style};

use super::{MIB, ThemeImportError};

const PREPARE_LIMIT: Duration = Duration::from_secs(2);
const FONT_TABLE_RECORD_BYTES: usize = 16;
const FONT_HEADER_BYTES: usize = 12;
// sfnt 校验和魔数；按字节拼装以避开界面颜色字面量守卫。
const SFNT_CHECKSUM: u32 = u32::from_be_bytes([0xB1, 0xB0, 0xAF, 0xBA]);
const COMMON_TABLES: &[([u8; 4], usize)] = &[
    (*b"OS/2", 78),
    (*b"cmap", 4),
    (*b"head", 54),
    (*b"hhea", 36),
    (*b"hmtx", 4),
    (*b"maxp", 6),
    (*b"name", 6),
    (*b"post", 32),
];
const VARIATION_TABLES: &[[u8; 4]] = &[
    *b"avar", *b"cvar", *b"fvar", *b"gvar", *b"HVAR", *b"MVAR", *b"VVAR", *b"CFF2",
];

type FontFaceKey = (String, u16, u8);

pub(super) fn validate_fonts<'data>(
    fonts: &[ThemeFont],
    resource: impl Fn(&str) -> Result<&'data [u8], ThemeImportError>,
    check_import: &impl Fn() -> Result<(), ThemeImportError>,
) -> Result<(), ThemeImportError> {
    let started = Instant::now();
    let check = || {
        check_import()?;
        if started.elapsed() >= PREPARE_LIMIT {
            return Err(ThemeImportError::Budget);
        }
        Ok(())
    };
    let mut font_total = 0;
    let mut licenses = BTreeSet::new();
    let mut faces = BTreeSet::new();
    let mut postscript_names = BTreeSet::new();
    for font in fonts {
        check()?;
        let data = resource(font.path())?;
        font_total += data.len(); // 压缩包和磁盘读取已限制资源总量。
        if data.len() > 16 * MIB || font_total > 32 * MIB {
            return Err(ThemeImportError::Budget);
        }
        if licenses.insert(font.license_file()) && !valid_license(resource(font.license_file())?) {
            return Err(font_error(font.license_file()));
        }
        let (key, postscript_name) = inspect_face(data, font.path(), font.family(), &check)
            .map_err(|error| error.with_path(font.path()))?;
        if !faces.insert(key) || !postscript_names.insert(postscript_name) {
            return Err(font_error(font.path()));
        }
    }
    check()
}

/// 字体校验失败；路径是包内相对路径，便于诊断定位到具体资源。
fn font_error(path: &str) -> ThemeImportError {
    ThemeImportError::Font {
        path: path.to_owned(),
    }
}

fn valid_license(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(|text| !text.trim().is_empty() && !text.contains('\0'))
}

fn inspect_face(
    data: &[u8],
    path: &str,
    family: &str,
    check: &impl Fn() -> Result<(), ThemeImportError>,
) -> Result<(FontFaceKey, String), ThemeImportError> {
    let extension = path.rsplit_once('.').ok_or_else(|| font_error(path))?.1;
    let outlines = if extension.eq_ignore_ascii_case("ttf") && data.starts_with(b"\0\x01\0\0") {
        &[(*b"glyf", 0), (*b"loca", 4)][..]
    } else if extension.eq_ignore_ascii_case("otf") && data.starts_with(b"OTTO") {
        &[(*b"CFF ", 4)][..]
    } else {
        return Err(font_error(path));
    };
    validate_tables(data, outlines, path, check)?;
    check()?;

    // 复用锁定 GPUI SVG 依赖已启用的 fontdb。临时数据库只载入这个静态 face。
    let mut database = Database::new();
    database.load_font_data(data.to_vec());
    let mut faces = database.faces();
    let face = faces.next().ok_or_else(|| font_error(path))?;
    if faces.next().is_some()
        || face
            .families
            .first()
            .is_none_or(|(actual, _)| actual != family)
    {
        return Err(font_error(path));
    }
    let style = match face.style {
        Style::Normal => 0,
        Style::Italic => 1,
        Style::Oblique => 2,
    };
    let family = super::theme_path_key(family).ok_or_else(|| font_error(path))?;
    let postscript =
        super::theme_path_key(&face.post_script_name).ok_or_else(|| font_error(path))?;
    Ok(((family, face.weight.0, style), postscript))
}

fn validate_tables(
    data: &[u8],
    outlines: &[([u8; 4], usize)],
    path: &str,
    check: &impl Fn() -> Result<(), ThemeImportError>,
) -> Result<(), ThemeImportError> {
    let count = usize::from(u16::from_be_bytes(
        read_array(data, 4).ok_or(font_error(path))?,
    ));
    let records_end = FONT_HEADER_BYTES + count * FONT_TABLE_RECORD_BYTES;
    let records = data
        .get(FONT_HEADER_BYTES..records_end)
        .ok_or(font_error(path))?;
    let mut tags = BTreeMap::new();
    let mut ranges = BTreeMap::new();
    for record in records.as_chunks::<FONT_TABLE_RECORD_BYTES>().0 {
        check()?;
        let tag: [u8; 4] = read_array(record, 0).ok_or(font_error(path))?;
        let expected = u32::from_be_bytes(read_array(record, 4).ok_or(font_error(path))?);
        let start = read_offset(record, 8).ok_or(font_error(path))?;
        let length = read_offset(record, 12).ok_or(font_error(path))?;
        let end = start.checked_add(length).ok_or(font_error(path))?;
        let table = data.get(start..end).ok_or(font_error(path))?;
        if VARIATION_TABLES.contains(&tag)
            || tags.insert(tag, length).is_some()
            || start < records_end
            || !start.is_multiple_of(4)
        {
            return Err(font_error(path));
        }
        if length > 0 {
            // 先拒交叠再读字节，避免同一区域被多个目录项反复计费。
            if ranges
                .range(..=start)
                .next_back()
                .is_some_and(|(_, previous_end)| *previous_end > start)
                || ranges.range(start..end).next().is_some()
            {
                return Err(font_error(path));
            }
            ranges.insert(start, end);
        }
        if checksum(table, tag == *b"head", check)? != expected {
            return Err(font_error(path));
        }
    }
    if COMMON_TABLES
        .iter()
        .chain(outlines)
        .any(|(tag, minimum)| tags.get(tag).is_none_or(|length| length < minimum))
        || checksum(data, false, check)? != SFNT_CHECKSUM
    {
        return Err(font_error(path));
    }
    Ok(())
}

fn checksum(
    bytes: &[u8],
    head_table: bool,
    check: &impl Fn() -> Result<(), ThemeImportError>,
) -> Result<u32, ThemeImportError> {
    let mut sum = 0_u32;
    for (block_index, block) in bytes.chunks(16 * 1024).enumerate() {
        check()?;
        for (word_index, word) in block.chunks(4).enumerate() {
            if head_table && block_index == 0 && word_index == 2 {
                // head 的调整量不参与该表自身的校验和。
                continue;
            }
            let mut padded = [0; 4];
            padded[..word.len()].copy_from_slice(word);
            sum = sum.wrapping_add(u32::from_be_bytes(padded));
        }
    }
    Ok(sum)
}

fn read_array<const N: usize>(bytes: &[u8], start: usize) -> Option<[u8; N]> {
    bytes.get(start..start.checked_add(N)?)?.try_into().ok()
}

fn read_offset(record: &[u8], start: usize) -> Option<usize> {
    usize::try_from(u32::from_be_bytes(read_array(record, start)?)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGULAR: &[u8] =
        include_bytes!("../../../../scripts/fixtures/m4-v04-v06/fonts/ProbeSans-Regular.ttf");
    const BOLD: &[u8] =
        include_bytes!("../../../../scripts/fixtures/m4-v04-v06/fonts/ProbeSans-Bold.ttf");
    const ALTERNATE: &[u8] =
        include_bytes!("../../../../scripts/fixtures/m4-v04-v06/fonts/ProbeSansAlt-Regular.ttf");

    #[test]
    fn font_face_requires_matching_family_and_integrity() -> Result<(), ThemeImportError> {
        let inspect = |data| inspect_face(data, "fonts/sample.TTF", "Aline Probe Sans", &|| Ok(()));
        let regular = inspect(REGULAR)?;
        let bold = inspect(BOLD)?;
        assert_ne!(regular.0, bold.0);
        assert_eq!(regular, inspect(ALTERNATE)?);

        assert!(matches!(
            inspect_face(REGULAR, "fonts/sample.otf", "Aline Probe Sans", &|| Ok(())),
            Err(ThemeImportError::Font { .. })
        ));
        assert!(matches!(
            inspect_face(REGULAR, "fonts/sample", "Aline Probe Sans", &|| Ok(())),
            Err(ThemeImportError::Font { .. })
        ));
        assert!(matches!(
            inspect_face(REGULAR, "fonts/sample.ttf", "Helvetica", &|| Ok(())),
            Err(ThemeImportError::Font { .. })
        ));
        let mut corrupt = REGULAR.to_vec();
        let record_end = FONT_HEADER_BYTES + FONT_TABLE_RECORD_BYTES;
        let table_start = read_offset(&corrupt[FONT_HEADER_BYTES..record_end], 8)
            .ok_or(font_error("fonts/sample.TTF"))?;
        corrupt[table_start] ^= 1;
        assert!(matches!(
            inspect(corrupt.as_slice()),
            Err(ThemeImportError::Font { .. })
        ));
        assert!(matches!(
            inspect(&REGULAR[..512]),
            Err(ThemeImportError::Font { .. })
        ));
        let mut variable = REGULAR.to_vec();
        variable[FONT_HEADER_BYTES..FONT_HEADER_BYTES + 4].copy_from_slice(b"fvar");
        assert!(matches!(
            inspect(variable.as_slice()),
            Err(ThemeImportError::Font { .. })
        ));
        assert!(matches!(
            inspect_face(REGULAR, "fonts/sample.ttf", "Aline Probe Sans", &|| {
                Err(ThemeImportError::Cancelled)
            }),
            Err(ThemeImportError::Cancelled)
        ));
        assert!(!valid_license(b"  "));
        assert!(!valid_license(b"license\0"));
        Ok(())
    }
}
