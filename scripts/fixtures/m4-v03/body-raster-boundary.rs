//! 用锁定 GPUI 的 Release 库逐张解码，打印源字节、尺寸、帧数、位图字节及耗时。

use gpui::{Image, ImageFormat, SvgRenderer};
use std::{path::Path, sync::Arc, time::Instant};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for path in std::env::args().skip(1) {
        let path = Path::new(&path);
        let format = match path.extension().and_then(|value| value.to_str()) {
            Some("png") => ImageFormat::Png,
            Some("jpg") => ImageFormat::Jpeg,
            Some("gif") => ImageFormat::Gif,
            Some("bmp") => ImageFormat::Bmp,
            Some("webp") => ImageFormat::Webp,
            _ => return Err("format".into()),
        };
        let started = Instant::now();
        let bytes = std::fs::read(path)?;
        let encoded = bytes.len();
        let image = Image::from_bytes(format, bytes);
        let decoded = image.to_image_data(SvgRenderer::new(Arc::new(())))?;
        let dimensions = decoded.size(0);
        let total = (0..decoded.frame_count())
            .map(|frame| decoded.as_bytes(frame).map_or(0, <[u8]>::len))
            .sum::<usize>();
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            path.file_name().ok_or("name")?.to_string_lossy(),
            encoded,
            dimensions.width.0,
            dimensions.height.0,
            decoded.frame_count(),
            total,
            started.elapsed().as_micros()
        );
    }
    Ok(())
}
