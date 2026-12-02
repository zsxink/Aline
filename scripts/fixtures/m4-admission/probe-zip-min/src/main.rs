//! 最小 feature 集的运行时验证：`deflate-flate2` 只打开 zip 的 flate2 分支，
//! 而 zip 对 flate2 声明 `default-features = false`。若没有其它依赖把
//! flate2 的后端 feature 打开，flate2 编译后没有解压实现。这里实际读一个
//! deflate 条目，把“feature 组合是否可用”变成运行期事实而不是文档推断。

use std::io::{Cursor, Read, Write};

fn main() {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("probe.txt", options).expect("start_file");
        writer.write_all(b"aline zip feature probe").expect("write");
        writer.finish().expect("finish");
    }
    let bytes = buffer.into_inner();
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open archive");
    let mut entry = archive.by_name("probe.txt").expect("by_name");
    let mut text = String::new();
    match entry.read_to_string(&mut text) {
        Ok(_) => println!("PROBE_OK deflate={text:?}"),
        Err(error) => println!("PROBE_ERR deflate={error}"),
    }
}
