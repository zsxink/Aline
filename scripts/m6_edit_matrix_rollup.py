"""3.1 独立进程复算。进程内的帧和分段有关联，不扩大样本数。"""
from __future__ import annotations

import hashlib
import json

from check_m6_v05_records import evidence_file, json_object, require
from m1_trace_record import sha256
from m6_daily_evidence import finish
from m6_async_seal import STAGES, FIND_STAGES
from m6_edit_matrix_plan import N, SMOKE
from m6_scroll_evidence import LIMITS
from run_m1_readonly import nearest_rank


def schedule(plan, scope):
    profiles = plan["profiles"]
    if scope == "smoke":
        return [(key, kind, 1) for key, kind in SMOKE]
    if scope in ("long-doc-smoke", "long-doc"):
        # 只投影原矩阵；先导和正式开发样本不得混用，不承担发布判定。
        keys = {"chinese5", "equal4", "plus4"}
        jobs = [job for job in schedule(plan, "matrix") if job[0] in keys]
        require(len(jobs) == N * len(keys) and {job[0] for job in jobs} == keys
                and all(job[1] == "cold" for job in jobs), "长文原矩阵条件变化")
        return [job for job in jobs if scope == "long-doc" or job[2] == 1]
    if scope == "threshold":
        return [(key, "cold", 1) for key in ("equal1", "plus1")]
    if scope == "boundary":
        return [(key, "cold", 1) for key in ("invalid", "budget", "equal1", "plus1", "chinese5")]
    if scope == "structure":
        return [(key, "cold", 1) for key in profiles
                if key.startswith(("structure-", "valid-magic-")) and (key, "cold") not in SMOKE]
    if scope == "temperatures":
        return [(key, temp, 1) for key, profile in profiles.items() if "hot" in profile["cases"]
                for temp in profile["cases"] if (key, temp) not in SMOKE]
    require(scope == "matrix", "未知采集范围")
    return [(key, kind, trial) for trial in range(1, N + 1)
            for key, profile in profiles.items() if trial == 1 or profile["performance"]
            for kind in profile["cases"]]


def trace_digest(directory):
    """把原生 trace 包和已校验过的 XML 导出同时纳入检查点；合成 XML 不能入列。"""
    trace = directory / "record.trace"
    require(not trace.is_symlink() and (trace / "Trace1.run").is_dir()
            and (trace / "instrument_data").is_dir() and (trace / "form.template").is_file(),
            "没有原始 Instruments 记录包")
    files = {}
    for root in (trace, directory / "trace"):
        require(root.is_dir() and not root.is_symlink(), "原始记录或导出目录缺失")
        for path in sorted(root.rglob("*")):
            require(not path.is_symlink(), "原始记录不允许跨目录引用")
            if path.is_file():
                files[path.relative_to(directory).as_posix()] = sha256(path)
    require(any(name.startswith("record.trace/instrument_data/") for name in files),
            "原生追踪没有仪器数据")
    return hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest()


def recompute(directory, data, kind, build_path, build):
    digest = trace_digest(directory)
    row = finish(directory, data, kind, build_path, build)
    display = json_object(evidence_file(directory, "display-active.json"))["mode"]
    matched = [d for d in display["displays"] if d["display_id"] == display["window_display_id"]]
    require(len(matched) == 1 and matched[0]["refresh_hz"] > 0 and
            matched[0]["pixel_width"] == matched[0]["width"] * 2 and
            matched[0]["pixel_height"] == matched[0]["height"] * 2, "需要同一可核实的 2× 屏幕与刷新率")
    frame = row["operations"][0]["frame"]
    row["environment"] = {"display": matched[0], "metal": row["operations"][0]["metal"]["display"],
                          "viewport": [frame["viewport_width"], frame["viewport_height"]]}
    row["spawn_epoch_ns"] = json_object(evidence_file(directory, "launch.json"))["spawn_epoch_ns"]
    row["trace_digest"] = digest
    return row


def validate_independence(rows):
    seen = {field: set() for field in ("run_id", "spawn_epoch_ns", "raw_sha256", "presentation_sha256",
                                       "trace_digest", "spec_sha256")}
    previous = 0
    for row in rows:
        require(row["environment"] == rows[0]["environment"] and row["app_sha256"] == rows[0]["app_sha256"],
                "不同屏幕、刷新率、视口或构建不能合并")
        for field, values in seen.items():
            require(row[field] not in values, field + " 重复，不是独立样本")
            values.add(row[field])
        require(previous < row["spawn_epoch_ns"] < row["operations"][0]["trigger_epoch_ns"],
                "采集进程时间窗重复或乱序")
        previous = max(op.get("display_cutoff_epoch_ns", op["trigger_epoch_ns"]) for op in row["operations"])


def distribution(values, allowed):
    result = {"n": len(values)}
    if values:
        result["max"] = max(values)
    if allowed and len(values) >= N:
        result.update({"p50": nearest_rank(values, 50), "p95": nearest_rank(values, 95)})
    return result


def summarize(data, rows, scope):
    """按操作索引而非名字分格；正文与源码查找不可合并。"""
    eligible = scope in ("matrix", "long-doc") and data["performance"]
    def stats(values):
        return distribution(values, eligible)

    operations = []
    for i, (name, mode, revision, stage) in enumerate(data["steps"]):
        samples = [row["operations"][i] for row in rows]
        require(all(s["op_index"] == i and s["operation"] == name and s["stage"] == stage
                    and (("present_ns" in s) == (mode is not None)) for s in samples), "操作格不符")
        item = {"index": i, "mode": mode, "revision": revision, "operation": name, "stage": stage,
                "stage_ns": stats([s["stage_duration_ns"] for s in samples])}
        if mode:
            item["present_ns"] = stats([s["present_ns"] for s in samples])
        if name == "find" and "find_method" in data:
            item["find"] = {field: stats([r["find"][field] for r in samples])
                            for field in [*(name + "_ns" for name in FIND_STAGES), "unassigned_ns", "total_ns"]}
        if name == "commit":
            item["seal"] = {field: stats([r["seal"][field] for r in samples])
                            for field in [*(name + "_ns" for name in STAGES), "unassigned_ns", "total_ns"]}
        notice = data.get("scroll_surfaces", {}).get(mode)
        if name.startswith("scroll") and notice in LIMITS.values():
            require(all(s["scroll"].get("layout_notice") == notice and s["scroll"]["motion"] is False
                        and "effective_fps" not in s["scroll"] for s in samples), "预算诊断不能替代正常滚动")
            item["expected_layout_limit"] = notice
            item["motion"] = False
            item["scroll_fps_applicable"] = False
        elif name == "scroll":
            # 不能把每轮两个相邻间隔当成两次独立操作。另保留原始间隔供逐轮复查。
            scroll = [s["scroll"] for s in samples]
            item["frame_interval_ns_by_ordinal"] = [stats([s["intervals_ns"][j] for s in scroll])
                                                    for j in range(2)]
            item["longest_interval_ns"] = stats([s["longest_interval_ns"] for s in scroll])
            item["effective_fps"] = stats([s["effective_fps"] for s in scroll])
        operations.append(item)
    return {"n": len(rows), "operations": operations, "sha256": data["fixture_sha256"],
            "performance": data["performance"],
            "main_thread_busy_ns": stats([r["main_thread_stall"]["duration_ns"] for r in rows]),
            "process_peak_rss_bytes_including_warmup": stats([r["app_rss"]["peak_rss_bytes"] for r in rows])}


def checkpoint(plan, scope, jobs, rows, failures, build_digest):
    validate_independence(list(rows.values()))
    groups = {}
    for key, kind, _ in jobs:
        groups.setdefault((key, kind), [])
    for (key, kind, _), row in rows.items():
        groups[key, kind].append(row)
    cells = {}
    for (key, kind), samples in groups.items():
        data = plan["profiles"][key]
        cells[f"{key}/{kind}"] = {**summarize(data, samples, scope), "target": N
                                  if scope in ("matrix", "long-doc") and data["performance"] else 1}
    return {"schema": "aline-m6-edit-checkpoint/v1", "scope": scope, "build_sha256": build_digest,
            "attempted": len(rows) + len(failures), "planned": len(jobs), "accepted": len(rows),
            "failures": failures, "cells": cells, "pending_native": plan["pending_native"],
            "run_ids": [row["run_id"] for row in rows.values()], "release_matrix_complete": False,
            "scheduled_subset_complete": not failures and len(rows) == len(jobs),
            "diagnostic_only": True, "percentile": "nearest-rank, >=20 independent processes per performance cell"}
