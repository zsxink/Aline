//! M6 窗口资源旁路取证。只在隔离原生操作探针与呈现取证均开启时创建。
//! 递增请求号不含路径或正文。帧号连接同窗口 presentation.tsv，不能单独证明呈现。
//! 窗口持有接收端，异步侧只持有有界发送端；不等待写盘，不修改采纳或取消条件。

use std::cell::Cell;
use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const CAPACITY: usize = 4096;

pub(super) struct Capture {
    receiver: Receiver<Event>,
    source: Frame,
}

#[derive(Clone)]
pub(super) struct Frame {
    next: Rc<Cell<u64>>,
    id: u64,
    origin: Instant,
    send: SyncSender<Event>,
}

#[derive(Clone)]
pub(super) struct Ticket {
    id: u64,
    requested: u64,
    render_start: Arc<OnceLock<Instant>>,
    kind: &'static str,
    origin: Instant,
    send: SyncSender<Event>,
}

struct Event {
    id: u64,
    requested: u64,
    frame: u64,
    kind: &'static str,
    stage: &'static str,
    elapsed_ns: u128,
    epoch_ns: u128,
}

impl Capture {
    pub(super) fn from_env() -> Option<Self> {
        (std::env::var("ALINE_M6_RESOURCE_EVENTS").as_deref() == Ok("1")
            && std::env::var_os("ALINE_M1_PROBE_SPEC").is_some())
        .then(Self::new)
    }

    fn new() -> Self {
        let (send, receiver) = sync_channel(CAPACITY);
        Self {
            receiver,
            source: Frame {
                next: Rc::new(Cell::new(1)),
                id: 0,
                origin: Instant::now(),
                send,
            },
        }
    }

    pub(super) fn frame(&self, id: u64) -> Frame {
        Frame {
            id,
            ..self.source.clone()
        }
    }

    /// 仅在探针结束时调用。达到上限或尾部事件不完整都不得进入性能汇总。
    pub(super) fn finish(self, directory: &Path) -> io::Result<()> {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(directory.join("resources.tsv"))?;
        let mut writer = BufWriter::new(file);
        writeln!(
            writer,
            "request\torigin_frame\tframe\tkind\tstage\telapsed_ns\tepoch_ns"
        )?;
        for (index, e) in self.receiver.try_iter().enumerate() {
            if index + 1 >= CAPACITY {
                writeln!(writer, "truncated")?;
                break;
            }
            writeln!(
                writer,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                e.id, e.requested, e.frame, e.kind, e.stage, e.elapsed_ns, e.epoch_ns
            )?;
        }
        writer.flush()
    }
}

impl Frame {
    pub(super) fn request(&self, kind: &'static str) -> Ticket {
        let id = self.next.get();
        self.next.set(id.saturating_add(1));
        let ticket = Ticket {
            id,
            requested: self.id,
            render_start: Arc::default(),
            kind,
            origin: self.origin,
            send: self.send.clone(),
        };
        self.show(&ticket, "request");
        ticket
    }

    pub(super) fn show(&self, ticket: &Ticket, stage: &'static str) {
        ticket.record(self.id, stage);
    }
}

impl Ticket {
    pub(super) fn mark(&self, stage: &'static str) {
        if stage == "render-start" {
            let _ = self.render_start.set(Instant::now());
        }
        self.record(0, stage);
    }

    pub(super) fn rendering_started(&self) -> bool {
        self.render_start
            .get()
            .is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(5))
    }

    fn record(&self, frame: u64, stage: &'static str) {
        let elapsed_ns = self.origin.elapsed().as_nanos();
        let epoch_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        // 容量触顶在落盘时显式拒绝；取证结束后不保活窗口。
        let _ = self.send.try_send(Event {
            id: self.id,
            requested: self.requested,
            frame,
            kind: self.kind,
            stage,
            elapsed_ns,
            epoch_ns,
        });
    }
}

/// 只把已有元素的实际子边界与当帧裁剪区相交的记录交给显示关联，不添加布局层。
pub(super) struct Witness(pub(super) Frame, pub(super) Ticket, pub(super) &'static str);

impl Witness {
    pub(super) fn observe(self, parent: gpui::Div) -> gpui::Div {
        use gpui::px;
        parent.on_children_prepainted(move |children, window, _| {
            if let Some(last) = children.last() {
                let visible = last.intersect(&window.content_mask().bounds);
                if visible.size.width > px(0.) && visible.size.height > px(0.) {
                    self.0.show(&self.1, self.2);
                }
            }
        })
    }
}

/// 前台等待任务可能因文档切换被 GPUI 丢弃，此时不能把后台完成记为采纳。
pub(super) struct Adoption(pub(super) Option<Ticket>);

impl Adoption {
    pub(super) fn finish(&mut self, stage: &'static str) {
        if let Some(ticket) = self.0.take() {
            ticket.mark(stage);
        }
    }
}

impl Drop for Adoption {
    fn drop(&mut self) {
        self.finish("dropped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_tickets_keep_request_and_visible_frame_distinct() {
        let capture = Capture::new();
        let first = capture.frame(4);
        let a = first.request("image");
        let b = first.request("image");
        drop(Adoption(Some(a)));
        let mut pending = Adoption(Some(b.clone()));
        pending.finish("adopt");
        drop(pending);
        capture.frame(8).show(&b, "ready");
        let events: Vec<_> = capture
            .receiver
            .try_iter()
            .map(|e| (e.id, e.requested, e.frame, e.stage))
            .collect();
        assert_eq!(
            events,
            [
                (1, 4, 4, "request"),
                (2, 4, 4, "request"),
                (1, 4, 0, "dropped"),
                (2, 4, 0, "adopt"),
                (2, 4, 8, "ready")
            ]
        );
    }
}
