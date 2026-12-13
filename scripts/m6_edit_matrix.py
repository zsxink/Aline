#!/usr/bin/env python3
"""V-05 3.1 串行原生矩阵。默认仅计划；--native-idle 仅供获准的空闲桌面。

--scope smoke 仅探索扩展流程，不计入 matrix。--resume 先验旧样本，再从下一格续采；
任何失败保留且停止，绝不自动补跑。--replay 仅离线，不覆盖证据。
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from check_m6_v05_records import check_build, evidence_file, json_object, require
from evidence_paths import normalize_record, write_json
from m1_trace_record import sha256
from m6_daily_pair import collect
from m6_edit_matrix_engine import current_build
from m6_edit_matrix_plan import matrix_plan
from m6_edit_matrix_rollup import checkpoint, recompute, schedule, validate_independence
from validation_output import ROOT, require_validation_path


def save_checkpoint(output, value):
    temporary = output / ".next-checkpoint"
    target = output / "checkpoint.json"
    require(not temporary.is_symlink() and not target.is_symlink(), "检查点不能是链接")
    write_json(temporary, value)
    temporary.replace(target)


def trial_dir(output, job):
    key, kind, number = job
    return output / f"{output.name}-{key}-{number:02d}-{kind}" / kind


def restore(output, plan, scope, jobs, build_path, build):
    """只信原始证据。缺项、调包、中断或不完整的旧尝试全部阻塞续采。"""
    rows = {}
    checkpoint_data = json_object(evidence_file(output, "checkpoint.json"))
    attempted = checkpoint_data["attempted"]
    require(type(attempted) is int and 0 <= attempted <= len(jobs), "检查点进度无效")
    require({path.name for path in output.iterdir()} == {"plan.json", "checkpoint.json"} |
            {trial_dir(output, j).parent.name for j in jobs[:attempted]}, "目录有未登记的尝试，禁止覆盖")
    failures = []
    for job in jobs[:attempted]:
        key, kind, _ = job
        directory = trial_dir(output, job)
        require(not directory.parent.is_symlink() and not directory.is_symlink(), "禁止复用运行目录")
        if (directory.parent / "rejected.json").exists():
            failures.append(json_object(evidence_file(directory.parent, "rejected.json")))
            continue
        row = recompute(directory, plan["profiles"][key], kind, build_path, build)
        require(row == json_object(evidence_file(directory, "diagnostic.json")), "复算与原始检查点不同")
        rows[job] = row
    require(checkpoint(plan, scope, jobs, rows, failures, sha256(build_path)) == checkpoint_data,
            "检查点与独立复算不符")
    require(not failures, "已有失败/无效尝试，须先审阅拒绝原因")
    return rows


def capture(args, output, plan, jobs, paths, build_path, build, deadline, rows):
    scope = args.scope
    digest = sha256(build_path)
    require(sys.platform == "darwin" and os.uname().machine == "arm64", "需要 macOS arm64")
    require(current_build(build_path) == build, "构建目录发生变化")
    with tempfile.TemporaryDirectory(prefix="m6-matrix-tools-") as tmp:
        tools = Path(tmp)
        for name, source in (("state", "m1_display_state.swift"), ("mode", "m6_display_mode.swift")):
            subprocess.run(["swiftc", "-O", str(ROOT / "scripts" / source), "-o", str(tools / name)],
                           check=True, timeout=45)
        for job in jobs[len(rows):len(rows) + args.max_launches]:
            # 预留启动、trace 附加与应用退出时间；导出和复算在测试窗口退出后进行。
            if time.monotonic() + 50 > deadline:
                break
            require(shutil.disk_usage(output).free > 4 * 1024 ** 3, "余量不足 4 GiB，停止采集")
            require(sha256(build_path) == digest, "构建身份变化")
            key, kind, index = job
            data = plan["profiles"][key]
            fixture = paths[data["sample"]]
            require(sha256(fixture) == data["fixture_sha256"], "夹具变化")
            directory = trial_dir(output, job)
            directory.parent.mkdir()
            print(f"start {key} {kind} #{index}", flush=True)
            try:
                collect(fixture.read_bytes(), data, kind, directory, tools, build_path, build, False, until=deadline)
                row = recompute(directory, data, kind, build_path, build)
                validate_independence([*rows.values(), row])
                write_json(directory / "diagnostic.json", row)
            except Exception as error:
                failure = normalize_record({"job": list(job), "type": type(error).__name__, "error": str(error)})
                write_json(directory.parent / "rejected.json", failure)
                save_checkpoint(output, checkpoint(plan, scope, jobs, rows, [failure], digest))
                raise
            rows[job] = row
            save_checkpoint(output, checkpoint(plan, scope, jobs, rows, [], digest))
            print(f"validated {len(rows)}/{len(jobs)}", flush=True)


def execute(args):
    started = time.monotonic()
    require(not args.resume or args.native_idle, "--resume 只可配合 --native-idle 使用")
    if args.native_idle:
        require(args.max_launches is not None and 1 <= args.max_launches <= 500
                and args.seconds is not None and 60 <= args.seconds <= 14400,
                "原生采集必须明确 --max-launches 与 --seconds（60～14400）")
    else:
        require(args.max_launches is None and args.seconds is None, "离线模式不接受前台参数")
    output = require_validation_path(args.output_dir)
    require(re.fullmatch("[A-Za-z0-9_.-]{1,64}", output.name), "运行名无效")
    paths, plan = matrix_plan(require_validation_path(args.fixtures))
    jobs = schedule(plan, args.scope)
    plan["scope"] = args.scope
    plan["jobs"] = [list(job) for job in jobs]
    if not args.native_idle and not args.replay:
        require(not args.build, "默认仅生成计划，不加载构建")
        output.mkdir(parents=True, exist_ok=False)
        write_json(output / "plan.json", plan)
        return f"仅计划：{len(jobs)} 次串行启动，未采集"
    build_path = require_validation_path(args.build)
    build = json_object(build_path)
    check_build(build_path.parent, build, {})
    require(build["target"] == "aarch64-apple-darwin" and build["binary"]["path"] == "aline",
            "需要锁定的 macOS arm64 Release")
    plan["build_sha256"] = sha256(build_path)
    if args.resume or args.replay:
        require(json_object(evidence_file(output, "plan.json")) == plan, "计划、构建或范围不符")
        rows = restore(output, plan, args.scope, jobs, build_path, build)
    else:
        rows = {}
        output.mkdir(parents=True, exist_ok=False)
        write_json(output / "plan.json", plan)
        save_checkpoint(output, checkpoint(plan, args.scope, jobs, rows, [], sha256(build_path)))
    if args.native_idle and len(rows) < len(jobs):
        before = len(rows)
        capture(args, output, plan, jobs, paths, build_path, build, started + args.seconds, rows)
        require(len(rows) > before, "剩余时间不足，未启动新进程")
    require(rows, "没有通过原始证据复核的进程")
    return f"{args.scope} 已核验 {len(rows)}/{len(jobs)} 次；仅诊断，非整项通过"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("--fixtures", "--output-dir"):
        parser.add_argument(flag, type=Path, required=True)
    parser.add_argument("--build", type=Path)
    parser.add_argument("--scope", choices=("smoke", "threshold", "boundary", "structure", "temperatures", "matrix",
                                                  "long-doc-smoke", "long-doc"), default="smoke")
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--max-launches", type=int)
    parser.add_argument("--seconds", type=int)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--native-idle", action="store_true")
    group.add_argument("--replay", action="store_true")
    try:
        print(execute(parser.parse_args()))
    except (OSError, KeyError, ValueError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
        parser.exit(1, f"m6-edit-matrix: {error}\n")


if __name__ == "__main__":
    main()
