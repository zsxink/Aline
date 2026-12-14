#!/usr/bin/env python3
"""3.2 开发基线，串行独立进程，错误停在原处。--replay 不启动应用。"""
import argparse
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

from check_m6_v05_records import evidence_file, json_object, require
from evidence_paths import write_json
from m1_trace_record import sha256
from m6_edit_matrix import save_checkpoint
from m6_edit_matrix_engine import current_build
from m6_edit_matrix_rollup import distribution
from m6_resource_candidate import candidate, one
from validation_output import ROOT, require_validation_path

PERFORMANCE = (
    ("multi-image-pressure", "early", "cold"), ("multi-image-pressure", "settled", "cold"),
    ("multi-image-pressure", "early", "hot"), ("multi-image-pressure", "settled", "hot"),
    ("valid-formula", "render", "cold"), ("valid-formula", "control", "cold"),
    ("valid-mermaid", "render", "cold"), ("valid-mermaid", "control", "cold"),
)
CONTROLS = tuple((sample, "settled", "cold") for sample in (
    "multi-image", "multi-image-corrupt", "multi-image-at-pixel-limit",
    "multi-image-over-pixel-limit", "unknown-formula", "error-mermaid"))


def planned(scope):
    cells = CONTROLS if scope == "controls" else PERFORMANCE
    return [(s, p, t, i) for i in range(1, 21 if scope == "matrix" else 2) for s, p, t in cells]


def compile_tools(tools):
    for tool, source in (("state", "m1_display_state"), ("mode", "m6_display_mode"),
                         ("rss", "m6_process_rss")):
        subprocess.run(["swiftc", "-O", ROOT / "scripts" / (source + ".swift"), "-o", tools / tool],
                       check=True, timeout=45)


def checkpoint(plan, rows, failures):
    cells = {}
    for n, row in enumerate(rows):
        sample, phase, temp, _ = plan["jobs"][n]
        require((row["sample"], row["phase"], row["temperature"]) == (sample, phase, temp)
                and row["build"] == plan["build"] and row["env"] == rows[0]["env"]
                and row["viewport_required"] and (not n or rows[n-1]["end"] < row["start"]),
                "场景、候选、窗口、温度或时序不一致")
        if plan["scope"] != "controls":
            require(row["in_flight"] == (phase in ("render", "early")) and row["outcome"] == "ready",
                    "忙闲证据或成功预期不符")
        cells.setdefault("/".join((sample, phase, temp)), []).append(row)
    for field in ("trace", "diagnostic", "start", "events_sha256", "pid"):
        require(len({r[field] for r in rows}) == len(rows), "独立运行身份重复：" + field)
    stats = {}
    for key, values in cells.items():
        metrics = {k: [r[k] for r in values] for k in ("edit_present_ns","resource_present_ns","stall","app_bytes")}
        metrics["worker_sampled_max_bytes"] = [max(r["worker"]["worker_sampled_max_bytes"].values(), default=0)
                                                for r in values]
        for stage in ("read-start", "decode-start", "decode-ok", "render-start", "render-ok", "raster-ok", "adopt"):
            vals = [r["stage_relative_ns"][stage] for r in values if stage in r["stage_relative_ns"]]
            if vals:
                metrics["from_request_ns/" + stage] = vals
        stats[key] = {k: distribution(v, plan["scope"] == "matrix") for k,v in metrics.items()}
    return {"schema": "aline-resource-checkpoint/v1", "accepted": len(rows),
            "planned": len(plan["jobs"]), "failures": failures, "cells": stats, "rows": rows,
            "complete": len(rows) == len(plan["jobs"]) and not failures, "release_accepted": False}


def run(args):
    base = require_validation_path(args.base)
    bp, build = candidate(base, args.version)
    require(re.fullmatch("[a-z0-9-]{1,32}", args.name), "非法批次名")
    output = base / args.name
    require(not output.is_symlink(), "批次目录不能为链接")
    jobs = planned(args.scope)
    plan = {"jobs": [list(j) for j in jobs], "scope": args.scope, "build": sha256(bp)}
    rows = []
    def path(index):
        return output / f"{args.name}-{index + 1:03d}"
    if args.resume or args.replay:
        require(json_object(evidence_file(output, "plan.json")) == plan, "计划或构建变更")
        saved = json_object(evidence_file(output, "checkpoint.json"))
        n = saved["accepted"]
        require(type(n) is int and 0 <= n <= len(jobs) and not saved["failures"], "存在待审阅的拒收")
        require({p.name for p in output.iterdir()} == {"plan.json","checkpoint.json"} |
                {path(i).name for i in range(n)}, "未登记尝试或缺项")
        for i in range(n):
            require(not path(i).is_symlink(), "不允许复用目录")
            rows.append(one(base, path(i), args.version, *jobs[i][:3]))
        require(checkpoint(plan, rows, []) == saved, "独立复核与检查点不符")
    elif args.native_idle:
        output.mkdir()
        write_json(output / "plan.json", plan)
        save_checkpoint(output, checkpoint(plan, [], []))
    if args.native_idle:
        require(1 <= args.max_launches <= len(jobs) and 60 <= args.seconds <= 14400, "须限制执行时间和启动次数")
        deadline = time.monotonic() + args.seconds
        require(current_build(bp) == build, "源码与候选不同")
        with tempfile.TemporaryDirectory(prefix="m6-resources-") as tmp:
            compile_tools(Path(tmp))
            for i in range(len(rows), min(len(rows) + args.max_launches, len(jobs))):
                if time.monotonic() + 52 > deadline:
                    break
                require(shutil.disk_usage(base).free > 4*1024**3, "余量不足 4 GiB")
                print("start", jobs[i], flush=True)
                try:
                    row = one(base, path(i), args.version, *jobs[i][:3], tools=Path(tmp), deadline=deadline)
                    data = checkpoint(plan, [*rows,row], [])
                except Exception as error:
                    failure = {"job": list(jobs[i]), "type": type(error).__name__, "reason": str(error)}
                    save_checkpoint(output, checkpoint(plan, rows, [failure]))
                    raise
                rows.append(row)
                save_checkpoint(output, data)
                print("accepted", len(rows), row["pid"], row["edit_present_ns"], flush=True)
    print(args.scope, len(rows), "/", len(jobs), "非发布候选判定")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    parser.add_argument("--version", type=int, choices=(21, 24), default=21)
    parser.add_argument("--name", required=True)
    parser.add_argument("--scope", choices=("smoke", "controls", "matrix"), required=True)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--seconds", type=int, default=0)
    parser.add_argument("--max-launches", type=int, default=0)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--native-idle", action="store_true")
    mode.add_argument("--replay", action="store_true")
    run(parser.parse_args())
