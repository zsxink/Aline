"""3.1 滚动：以同一操作内真实位移对应的呈现为帧间隔，不能拿绘制回调代替。"""
from __future__ import annotations

import math

from check_m6_v05_records import require
from m1_trace_metrics import TRACE_UNCERTAINTY_NS


# 固定 128 KiB 压力夹具的独立预期，分别锁住字节、节点和截断表格分支。
# 须由计划选择、实际提示绘制和完整零位移证据同时证明，不能从失败数据推断。
NOTICE = "item-bytes-131072-65536"
LIMITS = {
    "complexity-single-giant-paragraph": NOTICE,
    "complexity-long-line": NOTICE,
    "complexity-giant-table": "truncated-table-bytes-115007-65536",
    "complexity-dense-entities": "item-nodes-29958-4096",
}


def geometry(row, surface=None):
    require(surface in (None, "content") or surface in LIMITS.values(), "未知滚动表面")
    positions = []
    ids = [int(f) for f in row["frames"].split(",")]
    for raw in row["behavior"].split(","):
        fields = raw.split(":")
        require(len(fields) == (6 if surface is None else 9), "滚动诊断字段不完整")
        frame, top, count, offset, maximum, readonly = fields[:6]
        rendered = int(readonly)
        detail = {}
        if surface is not None:
            editable, visible, status = fields[6:]
            require(status == surface and int(readonly) >= 0 and int(editable) >= 0
                    and math.isfinite(float(visible)) and float(visible) > 0, "行未与视口相交或提示与预期不同")
            rendered += int(editable)
            detail = {"readonly_rows": int(readonly), "input_rows": int(editable),
                      "visible_top_px": float(visible), "surface": surface}
        y, limit = float(offset), float(maximum)
        require(math.isfinite(y) and math.isfinite(limit) and 0 <= y <= limit + 1
                and 0 <= int(top) < int(count) and int(rendered) > 0, "滚动视口无效或没有可见项")
        positions.append({"frame_id": int(frame), "top_item": int(top), "items": int(count),
                          "offset_px": y, "estimated_limit_px": limit, "rendered": int(rendered), **detail})
    require(ids == [p["frame_id"] for p in positions] == sorted(set(ids))
            and len(ids) == (3 if row["op"] == "scroll" else 1), "滚动位置与动作锚点不一一对应")
    if surface in LIMITS.values():
        require(all(p["items"] == p["readonly_rows"] == 1 and p["input_rows"] == p["top_item"] == 0
                    and p["offset_px"] == p["estimated_limit_px"] == 0 for p in positions),
                "预算提示不是完整、静止的唯一内容")
    elif row["op"] == "scroll":
        require(positions[0]["offset_px"] > 0 and all(
            a["items"] == b["items"] and a["offset_px"] < b["offset_px"]
            for a, b in zip(positions, positions[1:])), "滚动未持续前进")
    elif row["op"] == "scroll-start":
        require(positions[0]["top_item"] == 0 and positions[0]["offset_px"] <= 1, "未回到开头")
    else:
        p = positions[0]
        require(p["offset_px"] > 0 and abs(p["offset_px"] - p["estimated_limit_px"]) <= 1,
                "没有到达滚动末端")
    return positions


def scroll_displays(toc, tables, frames, row, buffers, first_display, surface=None):
    positions = geometry(row, surface)
    candidates = [int(v) for v in row["candidate_frames"].split(",")]
    bounds = [candidates.index(p["frame_id"]) for p in positions] + [len(candidates)]
    receipts = []
    first = None
    for index, position in enumerate(positions):
        ids = candidates[bounds[index]:bounds[index + 1]]
        require(ids and ids[0] == position["frame_id"], "滚动锚点缺失")
        packet = {**row, "candidate_frames": ",".join(map(str, ids))}
        actual = first_display(toc, tables, frames, packet, buffers)
        frame, link, skipped = actual
        shown = toc["start_epoch_ns"] + link["display_start_trace_ns"]
        require(frames[ids[0]]["utc_ns"] + TRACE_UNCERTAINTY_NS < shown
                < int(row["display_cutoff_epoch_ns"]) - TRACE_UNCERTAINTY_NS, "滚动帧显示越界")
        if first is None:
            first = actual
        else:
            require(first[1]["display"] == link["display"] and shown > receipts[-1]["display_epoch_ns"]
                    and link["commit_trace_ns"] > receipts[-1]["metal"]["commit_trace_ns"],
                    "滚动显示乱序或更换显示器")
        receipts.append({"position": position, "presented_frame": frame["frame_id"],
                         "display_epoch_ns": shown, "metal": link, "not_presented": skipped})
    if surface in LIMITS.values():
        # 仍验证每帧独立显示与顺序，但静止的诊断文案没有滚动帧率。
        return first, {"frames": receipts, "layout_notice": surface, "motion": False}
    intervals = [b["display_epoch_ns"] - a["display_epoch_ns"] for a, b in zip(receipts, receipts[1:])]
    details = {"frames": receipts, "intervals_ns": intervals}
    if intervals:
        details.update({"longest_interval_ns": max(intervals),
                        "effective_fps": 1_000_000_000 * len(intervals) / sum(intervals)})
    return first, details
