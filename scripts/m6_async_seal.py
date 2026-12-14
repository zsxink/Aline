"""核对原生封口：分开捕获主线程冻结、后台排队和服务、回送与主线程发布。"""
from __future__ import annotations

from check_m6_v05_records import require
from m1_trace_metrics import TRACE_UNCERTAINTY_NS

METHOD = "native-input-seal/v1"
STAGES = ("seal_freeze", "seal_queue", "seal_engine", "seal_delivery", "seal_publish")


def validate_seal(row):
    require(row["behavior"] == "native-seal distinct-worker revision=1"
            and row["op"] == "commit" and row["revision"] == "1", "未证实后台封口及受检版本发布")
    return validate_segments(row, METHOD, "block_commit", STAGES)


FIND_METHOD = "native-find-panel/v1"
FIND_STAGES = ("find_queue", "find_worker", "find_delivery")


def validate_segments(row, method, enclosing, stages):
    """同一时钟域内，子阶段不可重叠，且不能晚于采纳及导航。"""
    def bounds(name):
        base = "stage_" + name + "_"
        values = [int(row[base + key]) for key in
                  ("started_epoch_ns", "finished_epoch_ns", "mono_start_ns", "mono_finish_ns", "duration_ns")]
        start, end, a, b, duration = values
        require(0 < a < b and b - a == duration and 0 < start <= end
                and abs(end - start - duration) <= TRACE_UNCERTAINTY_NS, "后台任务分段时钟或时长错误")
        return values

    begin, finish, start, end, total = bounds(enclosing)
    previous_epoch, previous_mono = begin, start
    parts = {}
    for name in stages:
        left, right, a, b, duration = bounds(name)
        require(previous_epoch <= left <= right <= finish and previous_mono <= a < b <= end
                and abs((left - begin) - (a - start)) <= TRACE_UNCERTAINTY_NS,
                "后台任务分段顺序、操作边界或跨时钟关联错误")
        previous_epoch, previous_mono = right, b
        parts[name + "_ns"] = duration
    overhead = total - sum(parts.values())
    require(overhead >= 0, "后台任务阶段重复计时")
    return {"method": method, **parts, "total_ns": total, "unassigned_ns": overhead}
