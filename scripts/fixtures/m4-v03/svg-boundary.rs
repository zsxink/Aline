//! V-06 探针。链接工作区 aline-ui 后从标准输入读取合成 SVG，测实际净化与预算。
use std::error::Error;
use std::io::{self, Read};
use std::time::Instant;

use aline_ui::media::{MediaBudget, sanitize_svg};

fn main() -> Result<(), Box<dyn Error>> {
    let mut bytes = Vec::new();
    io::stdin().lock().take(4_000_001).read_to_end(&mut bytes)?;
    let budget = MediaBudget::new(4_000_000, 8_000_000, 32_000_000, 1);
    let start = Instant::now();
    match sanitize_svg(&bytes, budget) {
        Ok(svg) => println!(
            "ok {} {} {} {}",
            svg.dimensions().width(),
            svg.dimensions().height(),
            svg.bytes().len(),
            start.elapsed().as_micros()
        ),
        Err(error) => println!("refused {error:?}"),
    }
    Ok(())
}
