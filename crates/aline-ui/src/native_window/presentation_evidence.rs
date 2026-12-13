//! 显式启用的 M6 呈现取证：按窗口渲染边界记录帧身份、文档版本与视口。
//!
//! 每个被渲染的帧分配非零身份并写入当次 `Scene`；macOS 后端据此为 Metal
//! command buffer 打标签。记录先留在内存，由固定间隔的后台任务追加到
//! `presentation.tsv`，不占绘制线程做文件 I/O。未设置证据目录的窗口不分配
//! 记录、不写盘，也不修改 Metal 标签；正常启动完全没有此状态。
//!
//! 采集不替代验收：它只把应用侧帧记录与原始 trace 关联，不判断行为是否正确。

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::DocumentId;

/// 后台追加间隔；只影响证据落盘粒度，不驱动任何渲染行为。
pub(super) const FLUSH_TICK: Duration = Duration::from_millis(100);

/// 帧记录上限；达到后停止缓冲并写出截断标记。
const RECORD_LIMIT: usize = 16_384;

/// 证据目录环境变量；只在显式设置且位于仓库 `logs/validation` 内时启用。
const DIRECTORY_ENV: &str = "ALINE_M6_PRESENTATION_EVIDENCE_DIR";

/// 窗口层持有的呈现证据采集器；写盘由后台任务串行追加。
pub(super) struct PresentationEvidence {
    directory: PathBuf,
    resources: Option<super::resource_evidence::Capture>,
    started: Instant,
    records: Vec<FrameRecord>,
    next_frame_id: u64,
    document_seq: u64,
    document: Option<DocumentId>,
    truncated: bool,
    truncated_reported: bool,
    writer: Arc<PresentationWriter>,
}

struct FrameRecord {
    frame_id: u64,
    elapsed_ns: u128,
    utc_ns: u128,
    document_seq: u64,
    revision: u64,
    mode: &'static str,
    viewport_width: f32,
    viewport_height: f32,
    window_id: u64,
}

impl FrameRecord {
    fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.frame_id,
            self.elapsed_ns,
            self.utc_ns,
            self.document_seq,
            self.revision,
            self.mode,
            self.viewport_width,
            self.viewport_height,
            self.window_id,
        )
    }
}

/// 待写盘的一批记录；由后台任务消费，同一个采集器的批次保持先后顺序。
pub(super) struct FlushBatch {
    directory: PathBuf,
    writer: Arc<PresentationWriter>,
    records: Vec<FrameRecord>,
    truncated: bool,
}

struct PresentationWriter {
    state: Mutex<WriterState>,
}

#[derive(Default)]
struct WriterState {
    file: Option<File>,
    truncated_written: bool,
}

impl PresentationWriter {
    fn new() -> Self {
        Self {
            state: Mutex::new(WriterState::default()),
        }
    }

    fn write(&self, directory: &Path, records: &[FrameRecord], truncated: bool) -> io::Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("presentation evidence lock poisoned"))?;
        let mut buffer = String::new();
        if state.file.is_none() {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(directory.join("presentation.tsv"))?;
            writeln!(
                file,
                "frame_id\telapsed_ns\tutc_ns\tdocument_seq\trevision\tmode\t\
                 viewport_width\tviewport_height\twindow_id"
            )?;
            state.file = Some(file);
        }
        for record in records {
            buffer.push_str(&record.line());
            buffer.push('\n');
        }
        if truncated && !state.truncated_written {
            buffer.push_str("truncated=true\n");
            state.truncated_written = true;
        }
        if let Some(file) = state.file.as_mut() {
            file.write_all(buffer.as_bytes())?;
            file.sync_data()?;
        }
        Ok(())
    }
}

impl PresentationEvidence {
    pub(super) fn last_frame_id(&self) -> u64 {
        self.next_frame_id.saturating_sub(1)
    }

    pub(super) fn resource_frame(&self, id: u64) -> Option<super::resource_evidence::Frame> {
        self.resources.as_ref().map(|capture| capture.frame(id))
    }

    pub(super) fn finish_resources(&mut self) -> io::Result<()> {
        if let Some(capture) = self.resources.take() {
            capture.finish(&self.directory)?;
        }
        Ok(())
    }

    /// 仅当显式设置证据目录且目录位于当前仓库 `logs/validation` 内时启用。
    pub(super) fn from_env() -> Option<Self> {
        let directory = std::env::var_os(DIRECTORY_ENV).map(PathBuf::from);
        let root = std::env::current_dir().ok()?;
        Self::from_environment(directory, &root)
    }

    fn from_environment(directory: Option<PathBuf>, root: &Path) -> Option<Self> {
        let directory = directory?.canonicalize().ok()?;
        let validation_root = root.join("logs/validation").canonicalize().ok()?;
        if !directory.is_dir() || !directory.starts_with(validation_root) {
            eprintln!("m6-presentation-evidence rejected: invalid evidence directory");
            return None;
        }
        Some(Self {
            directory,
            resources: super::resource_evidence::Capture::from_env(),
            started: Instant::now(),
            records: Vec::new(),
            next_frame_id: 1,
            document_seq: 0,
            document: None,
            truncated: false,
            truncated_reported: false,
            writer: Arc::new(PresentationWriter::new()),
        })
    }

    /// 记录一帧并返回不可为零的帧身份；容量耗尽后仍返回身份但不再缓冲。
    pub(super) fn record(
        &mut self,
        window_id: u64,
        document: Option<&DocumentId>,
        mode: &'static str,
        revision: u64,
        viewport_width: f32,
        viewport_height: f32,
    ) -> u64 {
        let frame_id = self.next_frame_id;
        self.next_frame_id = self.next_frame_id.saturating_add(1);
        if let Some(document) = document
            && self.document.as_ref() != Some(document)
        {
            self.document = Some(document.clone());
            self.document_seq = self.document_seq.saturating_add(1);
        }
        if self.records.len() >= RECORD_LIMIT {
            self.truncated = true;
            return frame_id;
        }
        self.records.push(FrameRecord {
            frame_id,
            elapsed_ns: self.started.elapsed().as_nanos(),
            utc_ns: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos()),
            document_seq: self.document_seq,
            revision,
            mode,
            viewport_width,
            viewport_height,
            window_id,
        });
        frame_id
    }

    /// 取走当前缓冲；没有新记录且无需补写截断标记时返回 None。
    pub(super) fn take_pending(&mut self) -> Option<FlushBatch> {
        if self.records.is_empty() && (!self.truncated || self.truncated_reported) {
            return None;
        }
        let truncated = self.truncated && !self.truncated_reported;
        if truncated {
            self.truncated_reported = true;
        }
        Some(FlushBatch {
            directory: self.directory.clone(),
            writer: Arc::clone(&self.writer),
            records: std::mem::take(&mut self.records),
            truncated,
        })
    }

    #[cfg(test)]
    fn buffered(&self) -> usize {
        self.records.len()
    }
}

impl FlushBatch {
    /// 追加到证据文件；首次创建使用 create-new，失败不伪装成成功。
    pub(super) fn write(self) -> io::Result<()> {
        self.writer
            .write(&self.directory, &self.records, self.truncated)
    }
}

#[cfg(test)]
mod tests {
    use super::{FLUSH_TICK, PresentationEvidence, RECORD_LIMIT};
    use crate::DocumentId;
    use std::io;

    fn test_directory(name: &str) -> io::Result<std::path::PathBuf> {
        let root = std::env::temp_dir().join(format!(
            "aline-m6-presentation-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos()),
        ));
        std::fs::create_dir_all(root.join("logs/validation/out"))?;
        Ok(root)
    }

    fn enabled(root: &std::path::Path) -> io::Result<PresentationEvidence> {
        PresentationEvidence::from_environment(Some(root.join("logs/validation/out")), root)
            .ok_or_else(|| io::Error::other("evidence not enabled"))
    }

    #[test]
    fn evidence_directory_must_live_under_validation_root() -> io::Result<()> {
        let root = test_directory("reject")?;
        let outside = std::env::temp_dir().join(format!(
            "aline-m6-presentation-outside-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&outside)?;
        assert!(PresentationEvidence::from_environment(Some(outside.clone()), &root).is_none());
        assert!(
            PresentationEvidence::from_environment(Some(root.join("logs/validation/out")), &root)
                .is_some()
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
        Ok(())
    }

    #[test]
    fn frame_ids_are_nonzero_monotonic_and_capacity_is_bounded() -> io::Result<()> {
        let root = test_directory("capacity")?;
        let mut evidence = enabled(&root)?;
        let document = DocumentId::new();
        assert_eq!(
            evidence.record(7, Some(&document), "visual", 3, 960.0, 672.0),
            1
        );
        assert_eq!(
            evidence.record(7, Some(&document), "visual", 3, 960.0, 672.0),
            2
        );
        for _ in 0..RECORD_LIMIT {
            evidence.record(7, Some(&document), "visual", 3, 960.0, 672.0);
        }
        assert_eq!(evidence.buffered(), RECORD_LIMIT);
        assert!(evidence.truncated);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn flush_writes_header_rows_and_refuses_overwrite() -> io::Result<()> {
        let root = test_directory("flush")?;
        let output = root.join("logs/validation/out");
        let mut evidence = enabled(&root)?;
        let document = DocumentId::new();
        let frame_id = evidence.record(9, Some(&document), "source", 5, 1024.0, 768.0);
        let batch = evidence
            .take_pending()
            .ok_or_else(|| io::Error::other("first batch missing"))?;
        batch.write()?;
        let text = std::fs::read_to_string(output.join("presentation.tsv"))?;
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0],
            "frame_id\telapsed_ns\tutc_ns\tdocument_seq\trevision\tmode\tviewport_width\tviewport_height\twindow_id"
        );
        let fields: Vec<&str> = lines[1].split('\t').collect();
        assert_eq!(fields.len(), 9);
        assert_eq!(fields[0], frame_id.to_string());
        assert_eq!(fields[3], "1");
        assert_eq!(fields[4], "5");
        assert_eq!(fields[5], "source");
        assert_eq!(fields[6], "1024");
        assert_eq!(fields[7], "768");
        assert_eq!(fields[8], "9");

        std::fs::write(output.join("presentation.tsv"), b"existing")?;
        let mut second = enabled(&root)?;
        second.record(9, Some(&document), "visual", 6, 1024.0, 768.0);
        let batch = second
            .take_pending()
            .ok_or_else(|| io::Error::other("second batch missing"))?;
        assert!(batch.write().is_err(), "已有证据文件不得被覆盖");
        assert_eq!(std::fs::read(output.join("presentation.tsv"))?, b"existing");
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn flush_tick_stays_below_sampling_interval() {
        assert!(FLUSH_TICK.as_millis() >= 50);
        assert!(FLUSH_TICK.as_millis() <= 250);
    }
}
