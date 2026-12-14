"""连接 trace 后的空窗口对照。不是文档样本，也不替代启动指标。"""
from __future__ import annotations

import re

from check_m6_v05_records import require
from m1_trace_metrics import TRACE_UNCERTAINTY_NS
from m6_mode_switch_trace import raw, submission_for_frame


def check_empty_control(control, launch, gate, operations, presentation, *, reject_keep=False):
    opening = operations[0]
    begin, cutoff = int(control["started_epoch_ns"]), int(control["cutoff_epoch_ns"])
    first = int(opening["trigger_epoch_ns"])
    frame_id = int(control["frame_id"])
    require(control["run_id"] == launch["run_id"] and control["pid"] == str(launch["pid"])
            and control["window_id"] == opening["window_id"] and control["display_turns"] == "6"
            and gate <= begin < cutoff < first, "空窗口对照不属于本轮，或覆盖了被测操作")
    empty = [row for row in presentation if row["utc_ns"] < cutoff]
    control_frames = [row for row in empty if row["utc_ns"] >= begin]
    require(control_frames and control_frames[0]["frame_id"] == frame_id
            and all(row["window_id"] == int(control["window_id"]) and row["mode"] == "none"
                    and row["document_seq"] == row["revision"] == 0 for row in empty),
            "校准前不应有文档，且不允许重标首个空窗口对照帧")
    measured = next(row for row in presentation if row["frame_id"] == int(opening["frames"]))
    require(all((row["viewport_width"], row["viewport_height"])
                == (measured["viewport_width"], measured["viewport_height"]) for row in control_frames),
            "空窗口校准与测量窗口尺寸不符")
    prior = [row for row in presentation if row["utc_ns"] < first and row["document_seq"] > 0]
    if reject_keep:
        # 只有拒绝对照允许先显示不同的基准文档；它不构成性能格或热态预热。
        require(launch["temperature"] == "cold" and prior and len(operations) == 1
                and measured["mode"] == "visual" and measured["revision"] == 0, "拒绝对照缺少原文档")
        keys = ("window_id", "document_seq", "mode", "revision", "viewport_width", "viewport_height")
        require(all(frame["frame_id"] < measured["frame_id"] and
                    all(frame[k] == measured[k] for k in keys) for frame in prior),
                "前置文档与拒绝后文档、模式或版本不同")
    else:
        require(bool(prior) == (launch["temperature"] == "hot"), "冷热预热身份与真实文档帧不符")
    require(all(int(n) > empty[-1]["frame_id"] for row in operations
                for n in row["candidate_frames"].split(",") if n), "校准帧不能参与测量")
    return control_frames[0]


def trace_control(toc, tables, control, frame):
    """只证明同 PID、同一空窗口在测量前已提交。首条缺陷保留，不计呈现。

    控制组发生 assignment 与 CA 不一致时不能推断成功上屏。要求原始
    submission、assignment、CA、显示标签与时序可逐一追踪，且与测量互斥。
    """
    origin, pid = toc["start_epoch_ns"], toc["pid"]
    submission = submission_for_frame(tables, pid, frame["frame_id"])
    require(submission is not None, "空窗口没有同进程 Metal 提交")
    buffer = raw(submission, "cmdbuffer-id")
    require(buffer.isdecimal(), "空窗口缓冲号无效")
    def unique(table):
        rows = [r for r in tables[table]["rows"] if raw(r, "cmdbuffer-id") == buffer]
        require(len(rows) == 1, f"空窗口 {table} 缺失或多义")
        return rows[0]

    assignment, request = unique("assignment"), unique("request")
    require(raw(assignment, "pid") == str(pid) and request["process"]["fmt"] == f"aline ({pid})"
            and all(int(p) == pid for p in re.findall(r"pid:\s*(\d+)", request["thread"]["fmt"])),
            "空窗口对照 PID 不符")
    number, surface = raw(assignment, "frame-number"), raw(request, "surface-id")
    has_present = raw(assignment, "has-present")
    require(number.isdecimal() and int(number) > 0 and surface.isdecimal() and int(surface) > 0
            and (has_present, raw(assignment, "present-surface-id")) in {("1", surface), ("0", "0")},
            "空窗口对照帧号或表面号不符")
    label = re.compile(r"(?<!\w)" + re.escape(f"aline ({pid}):Frame {number}:Surface {surface}") + r"(?!\d)")
    matches = [r for r in tables["display"]["rows"] if label.search(r["event-label"]["fmt"].replace(",", ""))]
    require(len(matches) == 1, "空窗口对照显示标签缺失或重复")
    commit, requested, displayed = (int(raw(assignment, "commit-time")), int(raw(request, "timestamp")),
                                    int(raw(matches[0], "start")))
    require(frame["utc_ns"] - TRACE_UNCERTAINTY_NS <= origin + commit < origin + requested
            < origin + displayed < int(control["cutoff_epoch_ns"]) - TRACE_UNCERTAINTY_NS
            and displayed - int(raw(matches[0], "cpu-to-display-latency")) == commit,
            "空窗口对照越界、延迟不符或与工作负载重叠")
    return {"application_frame_id": frame["frame_id"], "command_buffer": buffer,
            "assignment_has_present": has_present == "1", "ca_surface": surface,
            "assignment_ca_conflict": has_present == "0", "counted_as_sample": False,
            "start_epoch_ns": int(control["started_epoch_ns"]), "cutoff_epoch_ns": int(control["cutoff_epoch_ns"])}


def startup_receipt(launch, gate):
    start, ready = launch["spawn_epoch_ns"], launch["gate_ready_epoch_ns"]
    delta = launch["spawn_to_probe_ready_ns"]
    require(0 < start < ready <= gate and delta > 0 and abs((ready - start) - delta) <= TRACE_UNCERTAINTY_NS,
            "独立启动记录不符")
    return {"spawn_to_probe_ready_ns": delta, "method": "host-monotonic-until-gate-ready",
            "is_first_present": False}
