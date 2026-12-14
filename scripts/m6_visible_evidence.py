"""M6 真实呈现帧的正文交集、原因文案与查找位置；不从后续帧补证。"""
from __future__ import annotations

import math

from check_m6_v05_records import require


# 受测平台为简体中文；独立固定预期，不从被测反馈键或实际消息反推。
MESSAGES = {
    "large-source": "文档超过设定的大小阈值，已默认以源码视图打开；你仍可切换到可视化视图。",
    "open_error.decode": "文档不是有效的 UTF-8 文本。",
    "open_error.internal": "无法准备该文档进行阅读。",
}


def validate_visible(row, frame, data):
    raw = [s.split("/") for s in row["visible_frames"].split(",")]
    ids = [int(s[0]) for s in raw]
    require(all(len(s) == 4 for s in raw) and ids == list(map(int, row["candidate_frames"].split(",")))
            and len(ids) == len(set(ids)) and frame["frame_id"] in ids, "候选帧可见性记录不唯一或乱序")
    _, position, label, glyphs = raw[ids.index(frame["frame_id"])]
    w, h = frame["viewport_width"], frame["viewport_height"]
    top, count, y, limit, reading, inputs, estimate, kind, row_index, width, visible = position.split(":")
    surface = data.get("scroll_surfaces", {}).get(frame["mode"], "content")
    require(kind == surface and 0 <= int(top) < int(count) and 0 <= float(y) <= float(limit) + 1
            and math.isfinite(float(limit)) and 0 <= float(estimate) <= h
            and 0 <= int(row_index) < int(count) and 0 < float(width) <= w and 0 < float(visible) <= h
            and min(int(reading), int(inputs)) >= 0 and int(reading) + int(inputs) > 0,
            "目标内容、实际可见行或视口交集不符")
    result = {"frame_id": frame["frame_id"], "surface": surface, "visible_row": int(row_index),
              "row_width_px": float(width), "row_height_px": float(visible), "estimated_top_px": float(estimate)}
    reason = next((key for key in MESSAGES if key in row["behavior"]), None)
    editing = row["op"] in ("input", "replace", "stale-result")
    if row["op"] == "position-source":
        require(int(inputs) == 1, "未出现唯一可编辑的源码输入行")
    if (editing or row["op"] == "position-source") and label != "none" and data["open_behavior"] == "applied mode=source large-source":
        reason = "large-source"
    if reason:
        require(label not in ("none", "missing"), "缺少真实原因文案子项")
        text, x, y, width, height = label.split(":")
        x, y, width, height = map(float, (x, y, width, height))
        require(bytes.fromhex(text).decode() == MESSAGES[reason] and 0 <= x < x + width <= w
                and 0 <= y < y + height <= h, "原因文案不符、为空或超出视口")
        result.update({"message": MESSAGES[reason], "bounds": [x, y, width, height]})
    else:
        require(label == "none", "正常后态存在意外反馈")
    if editing or row["op"] == "find":
        require(glyphs not in ("none", "missing"), "输入或查找命中字形未出现在实际列表视口")
        start, end, text, ax, ay, bx, by = glyphs.split(":")
        if editing:
            left, query = data["edits"][row["op_index"]]
            right = left + len(query.encode())
        else:
            _, left, right = data["hits"][row["op_index"]]
            query = data["hit_text"][row["op_index"]]
        require((int(start), int(end)) == (left, right) and bytes.fromhex(text).decode() == query
                and 0 <= float(ax) < w and 0 <= float(bx) < w and 0 <= float(ay) < h and 0 <= float(by) < h
                and (float(ay), float(ax)) < (float(by), float(bx)), "命中投影、原文范围或字形坐标不符")
        result.update({"edit" if editing else "query": query, "glyphs": list(map(float, (ax, ay, bx, by)))})
    else:
        require(glyphs == "none", "非查找操作借用选区")
    return result
