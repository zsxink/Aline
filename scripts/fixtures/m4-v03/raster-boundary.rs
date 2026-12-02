//! 用工作区 Release 的 GPUI 库验证已净化 SVG 的图像元素解码路径。
//! 逐行报告宽、高、BGRA 字节数及解码耗时（微秒）。

use std::sync::Arc;
use std::time::Instant;

use gpui::{Image, ImageFormat, SvgRenderer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let renderer = SvgRenderer::new(Arc::new(()));
    for path in std::env::args_os().skip(1) {
        let bytes = std::fs::read(path)?;
        let image = Image::from_bytes(ImageFormat::Svg, bytes);
        let start = Instant::now();
        let result = image.to_image_data(renderer.clone())?;
        let size = result.size(0);
        println!(
            "{}\t{}\t{}\t{}",
            size.width.0,
            size.height.0,
            result.as_bytes(0).map_or(0, <[u8]>::len),
            start.elapsed().as_micros()
        );
    }
    Ok(())
}
