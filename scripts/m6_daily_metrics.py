"""V-05 日常编辑诊断：从目标进程退出收据和已导出的主线程轨迹重算。

等待桌面帧只用于隔开操作，不计为 UI 停顿。复用 M1 的真实运行循环配对
及扣除 waiting_for_events 规则，按同一用例的首触发至最后屏障限定观察窗。
"""
import os
import subprocess
import time

from check_m6_v05_records import require
from m1_trace_metrics import (MAIN_IDENT, TRACE_UNCERTAINTY_NS, WAIT_IDENT, _longest_busy,
                              _pairs, _thread_belongs_to)


def wait_native(process, timeout):
    """只回收这个子进程；避免把同一父进程的编译器和 xctrace 算进应用峰值。"""
    deadline = time.monotonic() + timeout
    while True:
        pid, status, usage = os.wait4(process.pid, os.WNOHANG)
        if pid:
            process.returncode = os.waitstatus_to_exitcode(status)
            require(pid == process.pid and usage.ru_maxrss > 0, "目标 PID 或最大驻留内存无效")
            return {"pid": pid, "method": "darwin-wait4-ru_maxrss", "window": "process-including-warmup",
                    "peak_rss_bytes": int(usage.ru_maxrss)}
        if time.monotonic() >= deadline:
            raise subprocess.TimeoutExpired(process.args, timeout)
        time.sleep(0.01)


def process_peak(receipt, pid):
    rss = receipt["app_rss"]
    require(rss["pid"] == pid and rss["method"] == "darwin-wait4-ru_maxrss"
            and rss["window"] == "process-including-warmup"
            and type(rss["peak_rss_bytes"]) is int and rss["peak_rss_bytes"] > 0, "应用峰值收据无效")
    return rss


def stall(toc, tables, start_epoch_ns, end_epoch_ns):
    """最长连续忙碌段；只计完整、可配对且在时钟误差内未碰边界的主线程循环。"""
    lo = start_epoch_ns - toc["start_epoch_ns"] + TRACE_UNCERTAINTY_NS
    hi = end_epoch_ns - toc["start_epoch_ns"] - TRACE_UNCERTAINTY_NS
    require(0 < lo < hi and end_epoch_ns <= toc["end_epoch_ns"], "主线程观察窗越界")

    def owner(row):
        return (row["is-main"]["fmt"] == "Yes"
                and _thread_belongs_to(row["thread"]["fmt"], toc["pid"]))

    def intervals(name, pattern):
        pairs, missing = _pairs(tables["runloop"]["rows"], name, pattern)
        require(not any(owner(r) and lo <= int(r["timestamp"]["raw"]) <= hi for r in missing),
                "主线程区间缺少结束")
        selected = []
        ends = set()
        for pair in pairs:
            if not owner(pair["start_row"]):
                continue
            key = (pair["identifier"], pair["end"])
            require(key not in ends and owner(pair["end_row"]), "运行循环终点重复或进程身份变化")
            ends.add(key)
            selected.append(pair)
        return selected

    waits = intervals("waiting_for_events", WAIT_IDENT)
    best = None
    count = 0
    for event in intervals("individual_iteration", MAIN_IDENT):
        a, b = event["start"], event["end"]
        if a < lo or b > hi:
            continue
        overlap = [(w["start"], w["end"]) for w in waits if w["start"] < b and w["end"] > a]
        duration, segments, _ = _longest_busy(a, b, overlap)
        count += 1
        if best is None or duration > best["duration_ns"]:
            best = {"duration_ns": duration, "interval_id": event["identifier"],
                    "segments_trace_ns": [list(interval) for interval in segments],
                    "method": "trace-runloop-busy", "window_trace_ns": [lo, hi]}
    require(best is not None, "没有可核实的完整主线程循环")
    return {**best, "complete_iterations": count}
