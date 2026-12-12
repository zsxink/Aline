"""3.1 滚动：以同一操作内真实位移对应的呈现为帧间隔，不能拿绘制回调代替。"""
from __future__ import annotations

import math

from check_m6_v05_records import require
from m1_trace_metrics import TRACE_UNCERTAINTY_NS


def geometry(row):
    positions = []
    ids = [int(f) for f in row["frames"].split(",")]
    for raw in row["behavior"].split(","):
        frame, top, count, offset, maximum, rendered = raw.split(":")
        y, limit = float(offset), float(maximum)
        require(math.isfinite(y) and math.isfinite(limit) and 0 <= y <= limit + 1
                and 0 <= int(top) < int(count) and int(rendered) > 0, "滚动视口无效或没有可见项")
        positions.append({"frame_id": int(frame), "top_item": int(top), "items": int(count),
                          "offset_px": y, "estimated_limit_px": limit, "rendered": int(rendered)})
    require(ids == [p["frame_id"] for p in positions] == sorted(set(ids))
            and len(ids) == (3 if row["op"] == "scroll" else 1), "滚动位置与动作锚点不一一对应")
    if row["op"] == "scroll":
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


def scroll_displays(toc, tables, frames, row, buffers, first_display):
    positions = geometry(row)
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
    intervals = [b["display_epoch_ns"] - a["display_epoch_ns"] for a, b in zip(receipts, receipts[1:])]
    details = {"frames": receipts, "intervals_ns": intervals}
    if intervals:
        details.update({"longest_interval_ns": max(intervals),
                        "effective_fps": 1_000_000_000 * len(intervals) / sum(intervals)})
    return first, details
