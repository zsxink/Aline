#!/usr/bin/env python3
"""校验 M6 证据包并重算汇总。采集器负责原生关联，本工具检查其记录与工件。

计划置于证据根，文件引用使用相对该根的 path 和 SHA-256。读取锁定构建
收据、夹具、JSONL 操作记录及相关原始证据，按预登记格重算 nearest-rank。
成功退出只代表当前计划的证据完整，不判定任何发布预算，也不启动应用。
原生追踪事件的窗口归属、内容因果、实际观察行为以及计划覆盖是否完整
由采集器与验证计划确认；本工具只能检查记录字段和原始证据的字节身份。

复核命令：python3 scripts/check_m6_v05_records_self_test.py
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path, PurePath
import re
import sys

from collect_m1_readonly import SHA256, STALL_METHOD, TRACE_METHOD, require, sha256
from evidence_paths import display_path, write_json
from run_m1_readonly import nearest_rank
from validation_output import require_validation_path

PLAN_SCHEMA = "aline-m6-v05-plan/v1"
RECORD_SCHEMA = "aline-m6-v05-record/v1"
METHODS = {
    "first_present_ns": TRACE_METHOD,
    "input_present_ns": TRACE_METHOD,
    "find_present_ns": TRACE_METHOD,
    "mode_switch_present_ns": TRACE_METHOD,
    "resource_present_ns": TRACE_METHOD,
    "scroll_frame_interval_ns": TRACE_METHOD,
    "main_thread_stall_ns": STALL_METHOD,
    "app_peak_rss_bytes": "process-rss-high-water",
    "worker_peak_rss_bytes": "process-rss-high-water",
    "text_processing_ns": "monotonic-stage",
    "block_commit_ns": "monotonic-stage",
    "find_processing_ns": "monotonic-stage",
    "resource_processing_ns": "monotonic-stage",
    "queue_wait_ns": "monotonic-stage",
}
END_TO_END = {name for name in METHODS if name.endswith("_present_ns")}
COLD_HOT = {"cold", "hot"}
RSS_METRICS = {"app_peak_rss_bytes", "worker_peak_rss_bytes"}
SAMPLED_RSS_METHOD = "process-rss-sampled-peak"


def fields(value, names, label):
    require(isinstance(value, dict), f"{label} 必须为对象")
    for name in names.split():
        require(name in value, f"{label} 缺少字段 {name}")
    return value


def integer(value, label, minimum=0):
    require(type(value) is int and value >= minimum, f"{label} 必须为大于等于 {minimum} 的整数")
    return value


def string(value, label):
    require(isinstance(value, str) and value.strip(), f"{label} 缺少有效文本")
    return value


def items(value, label):
    require(isinstance(value, list) and value, f"{label} 必须为非空数组")
    return value


def unique_by(rows, key, label):
    indexed = {}
    for row in items(rows, label):
        name = string(fields(row, key, label)[key], key)
        require(name not in indexed, f"{label} {name} 重复")
        indexed[name] = row
    return indexed


def json_object(path):
    return fields(json.loads(path.read_text(encoding="utf-8")), "", path.name)


def evidence_file(root, relative):
    relative = PurePath(string(relative, "证据路径"))
    require(not relative.is_absolute() and ".." not in relative.parts,
            f"证据路径逃逸：{relative}")
    path = (root / relative).resolve(strict=True)
    require(path.is_relative_to(root), f"证据路径逃逸：{relative}")
    require(path.is_file(), f"证据需指向普通文件：{relative}")
    return path


def checked_file(root, receipt, label, fingerprints):
    fields(receipt, "path sha256", label)
    expected = string(receipt["sha256"], f"{label} SHA-256")
    require(SHA256.fullmatch(expected), f"{label} SHA-256 格式无效")
    path = evidence_file(root, receipt["path"])
    if path not in fingerprints:
        fingerprints[path] = sha256(path)
    require(fingerprints[path] == expected, f"{label} SHA-256 不匹配：{receipt['path']}")
    return path


def check_build(root, build, fingerprints):
    fields(build, "commit source_manifest_sha256 profile target toolchain features "
                  "binary lockfile source_manifest command artifact", "构建身份")
    require(re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", string(build["commit"], "commit")),
            "构建 commit 无效")
    require(SHA256.fullmatch(string(build["source_manifest_sha256"], "源码清单 SHA-256")),
            "源码清单 SHA-256 无效")
    require(build["profile"] == "release", "需要 Release 构建")
    string(build["target"], "构建目标")
    string(build["toolchain"], "构建工具链")
    require(isinstance(build["features"], list) and all(isinstance(value, str) for value in build["features"]),
            "构建 features 无效")
    binary = checked_file(root, build["binary"], "构建二进制", fingerprints)
    checked_file(root, build["lockfile"], "Cargo.lock", fingerprints)
    receipt = json_object(checked_file(root, build["source_manifest"], "源码清单", fingerprints))
    fields(receipt, "commit manifest_sha256 files", "源码清单")
    files = fields(receipt["files"], "", "源码清单文件")
    require(files and all(isinstance(value, str) and SHA256.fullmatch(value) for value in files.values()),
            "源码清单文件 SHA-256 无效")
    manifest_sha = hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    require(receipt["commit"] == build["commit"]
            and receipt["manifest_sha256"] == build["source_manifest_sha256"] == manifest_sha,
            "源码清单 commit 或 SHA-256 不匹配")
    require(files.get("Cargo.lock") == build["lockfile"]["sha256"], "源码清单 Cargo.lock SHA-256 不匹配")
    command = json_object(checked_file(root, build["command"], "构建命令", fingerprints))
    argv = fields(command, "argv exit_code", "构建命令")
    require(type(argv["exit_code"]) is int and argv["exit_code"] == 0
            and isinstance(argv["argv"], list)
            and argv["argv"][:6] == ["cargo", "build", "-p", "aline", "--release", "--locked"],
            "构建命令缺少成功的 cargo build -p aline --release --locked")
    artifact = json_object(checked_file(root, build["artifact"], "Cargo 工件", fingerprints))
    require(artifact.get("reason") == "compiler-artifact"
            and fields(artifact.get("target"), "name", "Cargo 工件目标")["name"] == "aline"
            and fields(artifact.get("profile"), "debug_assertions", "Cargo 工件 profile")["debug_assertions"] is False
            and artifact.get("features") == build["features"]
            and Path(string(artifact.get("executable"), "Cargo 工件 executable")).name == binary.name,
            "Cargo 工件与 Release 构建身份不匹配")


def cell_plan(root, plan, fingerprints):
    fixture_path = checked_file(root, plan["fixtures"], "夹具清单", fingerprints)
    fixtures = json_object(fixture_path)
    fields(fixtures, "schema path_base samples scenarios", "夹具清单")
    require(fixtures["schema"] == "aline-m6-v05-fixtures/v1"
            and fixtures["path_base"] == "evidence-root", "夹具清单 schema 或路径基准不匹配")
    scenarios = unique_by(fixtures["scenarios"], "id", "场景")
    samples = fields(fixtures["samples"], "", "夹具条目")
    cells = unique_by(plan["cells"], "id", "计划格")
    seen = set()
    for cell in cells.values():
        fields(cell, "scenario sample mode temperature operation metrics", "计划格")
        for key in ("scenario", "sample", "mode", "temperature", "operation"):
            string(cell[key], f"计划格 {key}")
        require(cell["scenario"] in scenarios, f"计划格场景未登记：{cell['scenario']}")
        scenario = fields(scenarios[cell["scenario"]], "sample temperature", "场景")
        sample_ids = scenario["sample"] if isinstance(scenario["sample"], list) else [scenario["sample"]]
        require(cell["sample"] in sample_ids and cell["sample"] in samples, "计划格夹具不属于场景")
        require(cell["temperature"] in COLD_HOT and cell["temperature"] in scenario["temperature"],
                "计划格冷热条件不属于场景")
        fixture = fields(samples[cell["sample"]], "path sha256 size_bytes", "夹具")
        fixture_file = checked_file(root, fixture, "夹具", fingerprints)
        require(fixture_file.stat().st_size == integer(fixture["size_bytes"], "夹具字节数"),
                "夹具字节数不匹配")
        identity = (fixture["sha256"], cell["mode"], cell["temperature"], cell["operation"])
        require(identity not in seen, "计划格重复（含同 SHA-256 别名）")
        seen.add(identity)
        metric_names = items(cell["metrics"], "必需指标")
        require(all(isinstance(name, str) and name in METHODS for name in metric_names)
                and len(set(metric_names)) == len(metric_names), "必需指标存在未知或重复名称")
        methods = fields(cell.get("metric_methods", {}), "", "计划格指标方法")
        for name, method in methods.items():
            require(name in metric_names and name in RSS_METRICS and method == SAMPLED_RSS_METHOD,
                    "计划格只可将 RSS 显式指定为采样峰值")
        integer(cell.get("min_samples", 20), "最低样本数", 1)
    return cells, samples


def read_records(path):
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
        if line.strip():
            row = fields(json.loads(line), "schema kind", f"第 {number} 行")
            require(row["schema"] == RECORD_SCHEMA, f"第 {number} 行记录 schema 无效")
            require(row["kind"] in ("run", "operation"), f"第 {number} 行记录类型无效")
            yield row


def check_run(root, run, plan, plan_sha, fingerprints):
    fields(run, "pid app_sha256 plan_sha256 clock environment start_ns end_ns launch", "运行")
    integer(run["pid"], "运行 PID", 1)
    require(run["app_sha256"] == plan["build"]["binary"]["sha256"], "运行二进制 SHA-256 不匹配")
    require(run["plan_sha256"] == plan_sha, "运行事前计划 SHA-256 不匹配")
    string(run["clock"], "运行单调时钟")
    environment = fields(run["environment"], "os arch cpu display tracker", "运行环境")
    for key in ("os", "arch", "cpu", "display", "tracker"):
        string(environment[key], f"环境 {key}")
    bounded_interval(run["start_ns"], run["end_ns"], 0, None, "运行")
    launch = json_object(checked_file(root, run["launch"], "启动收据", fingerprints))
    for key in ("run_id", "pid", "app_sha256", "plan_sha256", "clock", "start_ns", "end_ns"):
        require(type(launch.get(key)) is type(run[key]) and launch[key] == run[key],
                f"启动收据 {key} 与运行不匹配")
    require(launch.get("app_sha256_after") == run["app_sha256"], "运行后构建 SHA-256 不匹配")


def bounded_interval(start, end, lower, upper, label):
    integer(start, f"{label} 起始纳秒")
    integer(end, f"{label} 结束纳秒")
    require(lower <= start < end and (upper is None or end <= upper),
            f"{label} 时钟逆序或超出所属窗口")
    return end - start


def sampled_rss(path, name, pid, run, start_ns, end_ns):
    report = fields(json_object(path), "schema clock requested_interval_ns failures samples", "RSS 采样")
    require(report["schema"] == "aline-m6-sampled-rss/v1"
            and report["clock"] == run["clock"] == "CLOCK_UPTIME_RAW"
            and report["failures"] == [], "RSS 采样失败或时钟不匹配")
    requested = integer(report["requested_interval_ns"], "RSS 请求采样周期", 1)
    observations = []
    previous_end = 0
    for sample in items(report["samples"], "RSS 原始样本"):
        fields(sample, "start_ns end_ns application matching_children unavailable_children", "RSS 样本")
        start, end = sample["start_ns"], sample["end_ns"]
        bounded_interval(start, end, previous_end, None, "RSS 样本")
        previous_end = end
        if start < start_ns or end > end_ns:
            continue
        app = fields(sample["application"], "process resident_bytes", "应用 RSS")
        require(fields(app["process"], "pid", "应用 RSS 进程")["pid"] == run["pid"],
                "RSS 样本应用 PID 不匹配")
        is_application = name == "app_peak_rss_bytes"
        rows = [app] if is_application else sample["matching_children"]
        require(isinstance(rows, list), "RSS 子进程样本无效")
        if not is_application:
            require(sample["unavailable_children"] == 0, "RSS 采样期间有子进程身份不可读")
        candidates = []
        for row in rows:
            fields(row, "process resident_bytes", "RSS 观测")
            identity = fields(row["process"], "pid parent_pid started_unix_us", "RSS 进程身份")
            if identity["pid"] == pid:
                require(is_application or identity["parent_pid"] == run["pid"], "RSS 子进程归属不符")
                candidates.append((integer(identity["started_unix_us"], "RSS 进程启动时间", 1),
                                   integer(row["resident_bytes"], "RSS 采样驻留字节数", 1)))
        require(len(candidates) <= 1, "同一时刻 RSS 进程重复")
        if candidates:
            started, resident = candidates[0]
            observations.append((start, started, resident))
    require(len(observations) >= 2, "RSS 有效采样不足")
    require(len({started for _, started, _ in observations}) == 1, "RSS 采样期间 PID 已复用")
    gaps = [stop[0] - start[0] for start, stop in zip(observations, observations[1:])]
    return max(value for _, _, value in observations), {
        "samples": len(observations), "requested_interval_ns": requested,
        "longest_sample_gap_ns": max(gaps),
    }


def check_metric(name, expected_method, metric, operation, run, root, fingerprints):
    fields(metric, "method start_ns end_ns raw", "指标 " + name)
    require(metric["method"] == expected_method, f"指标 {name} 观测方法无效，禁止替代指标")
    raw = checked_file(root, metric["raw"], f"{name} 原始证据", fingerprints)
    require(raw.stat().st_size > 0, f"指标 {name} 缺少有效原始证据")
    duration = bounded_interval(metric["start_ns"], metric["end_ns"],
                                operation["trigger_ns"], operation["end_ns"], name)
    if name in END_TO_END or name == "scroll_frame_interval_ns":
        require(metric["start_ns"] == operation["trigger_ns"], f"指标 {name} 起点未计入排队")
        frames = items(metric.get("frames"), "显示帧")
        require(len(frames) >= (2 if name == "scroll_frame_interval_ns" else 1), "滚动显示帧不足")
        times = []
        ids = set()
        for frame in frames:
            fields(frame, "id display_ns window_id document_revision", "显示帧")
            require(frame["window_id"] == operation["window_id"]
                    and type(frame["document_revision"]) is int
                    and frame["document_revision"] == operation["document_revision"],
                    "显示帧窗口或版本不匹配")
            frame_id = string(frame["id"], "显示帧身份")
            require(frame_id not in ids, "显示帧身份重复")
            ids.add(frame_id)
            when = integer(frame["display_ns"], "屏幕呈现纳秒", 1)
            require((times[-1] if times else metric["start_ns"]) < when <= metric["end_ns"],
                    "显示帧时钟逆序或超出所属窗口")
            times.append(when)
        require(times[-1] == metric["end_ns"], "显示帧时刻与指标结束不符")
        if name == "scroll_frame_interval_ns":
            intervals = [stop - start for start, stop in zip(times, times[1:])]
            return max(intervals), {
                "frame_count": len(times),
                "effective_fps": 1_000_000_000 * len(intervals) / (times[-1] - times[0]),
                "p50_interval_ns": nearest_rank(intervals, 50),
                "p95_interval_ns": nearest_rank(intervals, 95),
                "longest_interval_ns": max(intervals),
            }
    if name in RSS_METRICS:
        pid = integer(metric.get("pid"), "RSS PID", 1)
        require((pid == run["pid"]) == (name == "app_peak_rss_bytes"), "RSS 进程角色不符")
        string(metric.get("sampling"), "RSS 采集周期/高水位口径")
        peak = integer(metric.get("value_bytes"), "RSS 峰值字节数", 1)
        if expected_method == SAMPLED_RSS_METHOD:
            observed, details = sampled_rss(raw, name, pid, run, metric["start_ns"], metric["end_ns"])
            require(peak == observed, "RSS 采样峰值与原始观察不符")
            return peak, details
        return peak, None
    return duration, None


def analyze(root, plan_path, records_path):
    plan = fields(json_object(plan_path), "schema build fixtures cells", "计划")
    require(plan["schema"] == PLAN_SCHEMA, "计划 schema 无效")
    plan_sha = sha256(plan_path)
    fingerprints = {}
    check_build(root, plan["build"], fingerprints)
    cells, samples = cell_plan(root, plan, fingerprints)
    rows = list(read_records(records_path))
    runs = unique_by([row for row in rows if row["kind"] == "run"], "run_id", "运行")
    launches = set()
    for run in runs.values():
        check_run(root, run, plan, plan_sha, fingerprints)
        identity = (run["pid"], run["clock"], run["start_ns"])
        require(identity not in launches, "应用进程启动记录重复")
        launches.add(identity)
    by_cell = {cell_id: [] for cell_id in cells}
    attempts = []
    seen = set()
    triggers = set()
    for row in (row for row in rows if row["kind"] == "operation"):
        fields(row, "run_id window_id operation_id cell_id fixture_sha256 trigger_ns end_ns "
                    "document_revision status behavior evidence metrics", "操作")
        for key in ("run_id", "window_id", "operation_id", "cell_id", "behavior", "status"):
            string(row[key], f"操作 {key}")
        require(row["run_id"] in runs and row["cell_id"] in cells, "操作引用未知运行或计划格")
        run, cell = runs[row["run_id"]], cells[row["cell_id"]]
        require(row["fixture_sha256"] == samples[cell["sample"]]["sha256"], "操作夹具 SHA-256 不匹配")
        identity = (row["run_id"], row["operation_id"])
        require(identity not in seen, "操作身份重复")
        seen.add(identity)
        integer(row["document_revision"], "文档版本")
        bounded_interval(row["trigger_ns"], row["end_ns"], run["start_ns"], run["end_ns"], "操作")
        trigger = (row["run_id"], row["window_id"], row["trigger_ns"])
        require(trigger not in triggers, "同次运行窗口的操作触发重复")
        triggers.add(trigger)
        checked_file(root, row["evidence"], "操作原始证据", fingerprints)
        attempt = {key: row[key] for key in ("run_id", "window_id", "operation_id", "cell_id", "status", "behavior")}
        attempts.append(attempt)
        if row["status"] != "ok":
            require(row["status"] in ("invalid-attempt", "behavior-failure", "timeout"), "操作状态无效")
            continue
        metrics = fields(row["metrics"], "", "操作指标")
        values = {}
        for name in cell["metrics"]:
            require(name in metrics, f"操作缺少必需指标 {name}")
            method = cell.get("metric_methods", {}).get(name, METHODS[name])
            value, details = check_metric(name, method, metrics[name], row, run, root, fingerprints)
            values[name] = value
            if details is not None:
                attempt[name] = details
        by_cell[row["cell_id"]].append(values)

    failures = []
    for attempt in attempts:
        if attempt["status"] in ("behavior-failure", "timeout"):
            failures.append(f"{attempt['cell_id']} 操作 {attempt['operation_id']} {attempt['status']}")
    summary = {}
    for cell_id, operations in by_cell.items():
        cell = cells[cell_id]
        minimum = cell.get("min_samples", 20)
        if len(operations) < minimum:
            failures.append(f"{cell_id} 缺采样：{len(operations)}/{minimum}")
        metrics = {}
        for name in cell["metrics"]:
            if operations:
                values = [row[name] for row in operations]
                metrics[name] = {"p50": nearest_rank(values, 50), "p95": nearest_rank(values, 95),
                                 "max": max(values),
                                 "unit": "bytes" if name.endswith("_bytes") else "ns",
                                 "method": cell.get("metric_methods", {}).get(name, METHODS[name])}
        summary[cell_id] = {"samples": len(operations), "min_samples": minimum, "metrics": metrics}
    return {"schema": "aline-m6-v05-summary/v1", "evidence_complete": not failures,
            "plan_sha256": plan_sha, "records_sha256": sha256(records_path), "plan": plan,
            "cells": summary, "attempts": attempts, "failures": failures}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--records", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    args = parser.parse_args()
    try:
        plan = require_validation_path(args.plan)
        root = plan.parent
        records = require_validation_path(args.records)
        require(records.is_relative_to(root), "测量记录须位于计划证据根")
        output = require_validation_path(args.output_dir)
        output.mkdir(parents=True, exist_ok=False)
    except (OSError, ValueError) as error:
        print(f"证据路径无效：{error}", file=sys.stderr)
        return 1
    try:
        result = analyze(root, plan, records)
    except (OSError, ValueError, TypeError) as error:
        result = {"schema": "aline-m6-v05-summary/v1", "evidence_complete": False,
                  "failures": [str(error)]}
    summary = output / "summary.json"
    write_json(summary, result)
    for failure in result["failures"]:
        print(failure, file=sys.stderr)
    print(display_path(summary))
    return 0 if result["evidence_complete"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
