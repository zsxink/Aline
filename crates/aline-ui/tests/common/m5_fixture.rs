//! M5 双工作区夹具：同名文件、扩展名大小写、链接别名、不同尺寸图片、
//! 相对引用，以及干净/脏/未命名标签场景的期望值。
//!
//! 每次 `create` 在系统临时目录生成独立副本，测试结束删除；不依赖仓库内
//! 绝对路径，也不修改用户文件。

#![allow(dead_code)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// 工作区 A 的同名 Markdown 内容。
pub const NOTES_A: &[u8] = "# A\n\n同一名称\n".as_bytes();
/// 工作区 B 的同名 Markdown 内容。
pub const NOTES_B: &[u8] = "# B\n\n另一个工作区\n".as_bytes();
/// 大写扩展名 Markdown。
pub const UPPER_EXTENSION: &[u8] = "# upper\n".as_bytes();
/// 小写扩展名 Markdown。
pub const LOWER_EXTENSION: &[u8] = "# lower\n".as_bytes();
/// 使用相对图片引用的 Markdown。
pub const WITH_IMAGE: &[u8] = "# image\n\n![small](images/small.png)\n".as_bytes();

/// 1×1 红色 PNG。
pub const SMALL_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x56, 0xc7, 0x2f, 0x0d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// 3×2 蓝色 PNG；与 `SMALL_PNG` 尺寸和字节数均不同。
pub const LARGE_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x9d, 0x74, 0x66,
    0x1a, 0x00, 0x00, 0x00, 0x10, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x60, 0x60, 0xf8, 0xff,
    0x1f, 0x81, 0x91, 0x38, 0x00, 0x8f, 0x8a, 0x0b, 0xf5, 0x3f, 0xca, 0x35, 0xfd, 0x00, 0x00, 0x00,
    0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// 一张图片资源的期望清单。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageResource {
    /// 相对工作区 A 的路径。
    pub relative: &'static str,
    /// 像素宽度。
    pub width: u32,
    /// 像素高度。
    pub height: u32,
    /// 文件字节数。
    pub bytes: usize,
}

/// 夹具中的图片资源清单。
pub const IMAGE_RESOURCES: &[ImageResource] = &[
    ImageResource {
        relative: "images/small.png",
        width: 1,
        height: 1,
        bytes: 70,
    },
    ImageResource {
        relative: "images/large.png",
        width: 3,
        height: 2,
        bytes: 73,
    },
];

/// 标签场景：干净文件、带草稿的文件、未命名文档。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TabScenario {
    /// 已保存且无草稿。
    Clean {
        /// 相对夹具根的路径。
        relative: &'static str,
    },
    /// 有未保存草稿。
    Dirty {
        /// 相对夹具根的路径。
        relative: &'static str,
        /// 内存草稿。
        draft: &'static str,
    },
    /// 没有保存路径。
    Untitled {
        /// 内存草稿。
        draft: &'static str,
    },
}

/// 夹具自带的标签场景。
pub const TAB_SCENARIOS: &[TabScenario] = &[
    TabScenario::Clean {
        relative: "b/notes.md",
    },
    TabScenario::Dirty {
        relative: "a/notes.md",
        draft: "# A\n\n未保存的修改\n",
    },
    TabScenario::Untitled {
        draft: "# 未命名\n",
    },
];

/// 两个并列工作区；`Drop` 删除临时根。
pub struct DualWorkspace {
    root: PathBuf,
}

impl DualWorkspace {
    /// 建立夹具；`prefix` 只用于临时目录名，不参与断言。
    pub fn create(prefix: &str) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "aline-{prefix}-{}-{nanos}-{serial}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("a/images"))?;
        fs::create_dir_all(root.join("b"))?;
        let workspace = Self { root };
        workspace.write()?;
        Ok(workspace)
    }

    /// 临时根。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 工作区 A。
    pub fn a(&self) -> PathBuf {
        self.root.join("a")
    }

    /// 工作区 B。
    pub fn b(&self) -> PathBuf {
        self.root.join("b")
    }

    /// 工作区 A 中需要逐字节核对的普通文件。
    pub fn expected_a_files(&self) -> Vec<(&'static str, &'static [u8])> {
        let mut files = vec![
            ("notes.md", NOTES_A),
            ("UPPER.MD", UPPER_EXTENSION),
            ("lower.md", LOWER_EXTENSION),
            ("with-image.md", WITH_IMAGE),
            ("images/small.png", SMALL_PNG),
            ("images/large.png", LARGE_PNG),
        ];
        #[cfg(unix)]
        {
            files.push(("alias.md", NOTES_A));
            files.push(("hard.md", NOTES_A));
        }
        files
    }

    fn write(&self) -> io::Result<()> {
        let a = self.a();
        let b = self.b();
        fs::write(a.join("notes.md"), NOTES_A)?;
        fs::write(b.join("notes.md"), NOTES_B)?;
        fs::write(a.join("UPPER.MD"), UPPER_EXTENSION)?;
        fs::write(a.join("lower.md"), LOWER_EXTENSION)?;
        fs::write(a.join("with-image.md"), WITH_IMAGE)?;
        fs::write(a.join("images/small.png"), SMALL_PNG)?;
        fs::write(a.join("images/large.png"), LARGE_PNG)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("notes.md", a.join("alias.md"))?;
            fs::hard_link(a.join("notes.md"), a.join("hard.md"))?;
        }
        Ok(())
    }
}

impl Drop for DualWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
