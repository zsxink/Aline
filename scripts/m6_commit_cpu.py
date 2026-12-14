#!/usr/bin/env python3
"""只读重算已采集的 M6 封口诊断，区分主线程忙段、采样栈和墙钟。
用已有 trace 的 time-profile 导出，不启动应用，不把采样点换算为 CPU 毫秒。
"""
from __future__ import annotations

import argparse
from collections import Counter
from pathlib import Path
import re
import subprocess
import xml.etree.ElementTree as ET

from check_m6_v05_records import check_build, evidence_file, json_object, require
from evidence_paths import normalize_record, write_json
from m1_trace_metrics import TRACE_UNCERTAINTY_NS, parse_tsv
from m1_trace_record import build_export_argv, run_export, sha256
from m6_daily_evidence import trace_inputs
from m6_daily_metrics import stall
from m6_edit_matrix_rollup import trace_digest
from validation_output import require_validation_path


def profile_rows(path, pid, uuid):
    tree = ET.parse(path)
    schemas = tree.findall(".//schema")
    require(len(schemas) == 1 and schemas[0].get("name") == "time-profile"
            and [e.text for e in schemas[0].findall("col/mnemonic")]
            == ["time", "thread", "process", "core", "thread-state", "weight", "stack"],
            "time-profile 结构不符")
    ids = {}
    for element in tree.iter():
        key = element.get("id")
        if key:
            require(key not in ids, "采样表重复身份")
            ids[key] = element

    def resolve(node):
        return ids[node.get("ref")] if node.get("ref") else node

    images = [e for e in tree.iter("binary") if e.get("name") == "aline"]
    require(images and all(e.get("UUID") == uuid and e.get("arch") == "arm64" for e in images),
            "CPU 采样栈 UUID 或架构不同于受测程序")
    for row in tree.iter("row"):
        timestamp, thread, process, _, state, _, stack = map(resolve, row)
        require(process.get("fmt") == f"aline ({pid})" and thread.get("fmt", "").endswith(f"(aline, pid: {pid})"),
                "采样不是目标进程")
        if state.get("fmt") != "Running":
            continue
        main = thread.get("fmt").startswith("Main Thread ")
        names = [resolve(frame).get("name", "") for frame in stack]
        yield int(timestamp.text), main, names


def classify(samples, begin, end):
    result = Counter()
    for timestamp, main, symbols in samples:
        if not begin <= timestamp < end:
            continue
        role = "ui" if main else "other"
        result[role + "_samples"] += 1
        stack = " ".join(symbols)
        if not stack:
            result[role + "_missing_stack"] += 1
        if "NativeInputJob3run" in stack and "InputPatch7prepare" in stack:
            result[role + "_input_prepare"] += 1
            if "parse_with_cancel" in stack:
                result[role + "_markdown_parse"] += 1
                bucket = ("validate" if "validate_change" in stack else
                          "plan" if "plan_single_patch" in stack else "other")
                result[role + "_parse_" + bucket] += 1
        if "ParseRefreshJob" in stack:
            result[role + "_refresh"] += 1
        if "close_block" in stack:
            result[role + "_close"] += 1
    return dict(sorted(result.items()))


def long_doc_profile(record, xml):
    """仅在已验证的追踪中按栈归类；每点只取首个匹配，不把采样间隔当成耗时。"""
    busy_start, busy_end = record["busy_trace_ns"]
    _, publish = record["commit_trace_ns"]
    margin = record["clock_uncertainty_ns"]
    groups = {"busy_ui": Counter(), "before_busy_background": Counter()}
    for timestamp, main, symbols in profile_rows(xml, record["pid"], record["uuid"]):
        if main and busy_start + margin <= timestamp < busy_end - margin:
            result = groups["busy_ui"]
        elif not main and publish + margin <= timestamp < busy_start - margin:
            result = groups["before_busy_background"]
        else:
            continue
        stack = " ".join(symbols)
        bucket = next((key for key, marker in (
            ("index", "ReaderIndex11from_parsed"), ("surface", "ReaderSurface10from_index"),
            ("drop", "drop_glue"), ("accept", "accept_parse_refresh"), ("list", "ListItem"),
            ("refresh", "ParseRefreshJob"), ("parser", "parse_with_cancel"),
        ) if marker in stack), "other")
        result[bucket] += 1
    return {key: dict(sorted(counts.items())) for key, counts in groups.items()}


def diagnose(directory, build_path, build, uuid, out, export):
    launch = json_object(evidence_file(directory, "launch.json"))
    receipt = json_object(evidence_file(directory, "diagnostic.json"))
    pid = launch["pid"]
    require(receipt["pid"] == pid and receipt["app_sha256"] == build["binary"]["sha256"]
            and launch["binary_sha256"] == receipt["app_sha256"] and launch["build_sha256"] == sha256(build_path)
            and receipt["trace_digest"] == trace_digest(directory)
            and receipt["raw_sha256"] == sha256(directory / "raw.tsv"), "目标进程或原始证据不一致")
    rows = parse_tsv(evidence_file(directory, "raw.tsv"))
    require(rows[0]["pid"] == str(pid) and rows[0]["run_id"] == receipt["run_id"] == launch["run_id"],
            "原始记录运行身份不符")
    toc, tables = trace_inputs(directory, pid, int(rows[1]["epoch_ns"]))
    operations = [r for r in rows if r["kind"] == "op"]
    measured = stall(toc, tables, int(operations[0]["trigger_epoch_ns"]),
                     int(operations[-1]["display_cutoff_epoch_ns"]))
    require(measured == receipt["main_thread_stall"], "最长忙段复算不符")
    commits = [r for r in operations if r["op"] == "commit"]
    require(len(commits) == 1 and commits[0]["status"] == "ok", "缺少唯一成功封口")
    op = commits[0]
    start = toc["start_epoch_ns"]
    begin = int(op["stage_block_commit_started_epoch_ns"]) - start
    end = int(op["stage_block_commit_finished_epoch_ns"]) - start
    duration = int(op["stage_block_commit_duration_ns"])
    require(0 < begin <= end and abs(end - begin - duration) <= TRACE_UNCERTAINTY_NS, "封口时钟不符")
    longest = max(measured["segments_trace_ns"], key=lambda pair: pair[1] - pair[0])
    require(longest[1] - longest[0] == measured["duration_ns"], "忙段范围不符")
    overlap = max(0, min(end, longest[1]) - max(begin, longest[0]))
    argv = build_export_argv(directory / "record.trace", "time-profile")
    xml = out.with_suffix(".xml")
    if export:
        run_export(argv, xml, out.with_suffix(".stderr"), out.with_suffix(".command.json"))
    command = json_object(out.with_suffix(".command.json"))
    require(command["exit_code"] == 0 and command["argv"] == normalize_record(argv)
            and command["stdout_sha256"] == sha256(xml), "采样表来源或摘要不符")
    samples = list(profile_rows(xml, pid, uuid))
    margin = TRACE_UNCERTAINTY_NS
    return {"pid": pid, "run": receipt["run_id"], "uuid": uuid, "app_sha256": receipt["app_sha256"],
            "trace_digest": receipt["trace_digest"], "profile_sha256": sha256(xml),
            "commit_duration_ns": duration, "commit_trace_ns": [begin, end], "busy_trace_ns": longest,
            "overlap_nominal_ns": overlap, "clock_uncertainty_ns": margin,
            "commit_nominal": classify(samples, begin, end),
            "commit_interior": classify(samples, begin + margin, end - margin),
            "after_commit_interior": classify(samples, end + margin, int(op["action_end_epoch_ns"]) - start - margin)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("--build", "--batch", "--output-dir"):
        parser.add_argument(name, type=Path, required=True)
    parser.add_argument("--export", action="store_true", help="只对已有追踪包离线导出 CPU 采样表")
    parser.add_argument("--long-doc", action="store_true",
                        help="只抽取三格长文第 1、10、20 次的已完成追踪，另分解发布后间隔和最长忙段")
    args = parser.parse_args()
    path = require_validation_path(args.build)
    build = json_object(path)
    check_build(path.parent, build, {})
    binary = evidence_file(path.parent, build["binary"]["path"])
    result = subprocess.check_output(["xcrun", "dwarfdump", "--uuid", str(binary)], text=True)
    uuids = re.findall(r"UUID: ([A-F0-9-]+) \(arm64\)", result)
    require(len(uuids) == 1, "需要唯一 arm64 UUID")
    batch = require_validation_path(args.batch)
    output = require_validation_path(args.output_dir)
    if args.export:
        output.mkdir(parents=True, exist_ok=False)
    summary = {}
    for arm in sorted(batch.glob("*/*/diagnostic.json")):
        directory = arm.parent
        if args.long_doc and not re.search(r"-(equal4|chinese5|plus4)-(01|10|20)-cold$", directory.parent.name):
            continue
        if not any(op["operation"] == "commit" for op in json_object(arm)["operations"]):
            continue
        key = directory.parent.name
        require(key not in summary and re.fullmatch(r"[A-Za-z0-9_-]+", key), "运行名无效")
        summary[key] = diagnose(directory, path, build, uuids[0], output / key, args.export)
        if args.long_doc:
            summary[key]["long_doc"] = long_doc_profile(summary[key], (output / key).with_suffix(".xml"))
    require(summary, "没有可复核的提交")
    if args.export:
        write_json(output / "summary.json", summary)
    else:
        require(summary == json_object(output / "summary.json"), "CPU 复算不同于已登记结果")
    print(len(summary), "份既有 trace 的 CPU 采样已核对；非独立性能样本")


if __name__ == "__main__":
    main()
