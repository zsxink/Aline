"""v21 逐段复验。仅复现已人工审阅的拒收，原地保留且不计数。"""
import argparse
import shutil
import tempfile
import time
from pathlib import Path

from m6_resource_matrix import (candidate, checkpoint, compile_tools, current_build, evidence_file, json_object,
                                one, planned, require, require_validation_path, save_checkpoint, sha256, write_json)
from m6_daily_pair import check_display

# 每次拒收须独立复核，明确写入原始检查点与证据指纹后才允许续段。
REVIEWED = [
    (16, 41095, "跨窗口、文档或版本显示",
     "919818e62920342fdf4d009f417e9de23ad84f53d001789457764082a98e3982",
     "7ca3c051a9403bb6f9653ea9339c4bfcbf5b9e9118530f5be49e5b6f79e227b5"),
]


def segment(base, number):
    return base / ("v21-res-matrix" if number == 0 else f"v21-res-s{number + 1:02}")


def folder(root, index):
    return root / f"{root.name}-{index + 1:03d}"


def recover(base, plan, jobs, *, replay):
    rows = []
    for n in range(len(REVIEWED) + int(replay)):
        root = segment(base, n)
        require(not root.is_symlink() and json_object(evidence_file(root, "plan.json")) == plan, "计划不符")
        saved = evidence_file(root, "checkpoint.json")
        failed = n < len(REVIEWED)
        fail = []
        end = REVIEWED[n][0] if failed else len(jobs)
        require({d.name for d in root.iterdir()} == {"plan.json", "checkpoint.json"} |
                {folder(root, i).name for i in range(len(rows), end + int(failed))}, "存在未登记试次")
        for i in range(len(rows), end):
            d = folder(root, i)
            require(not d.is_symlink(), "样本不可为链接")
            rows.append(one(base, d, 21, *jobs[i][:3]))
        if failed:
            _, pid, reason, checkpoint_hash, event_hash = REVIEWED[n]
            d = folder(root, end)
            evidence = d / jobs[end][2]
            require(sha256(saved) == checkpoint_hash and sha256(evidence_file(evidence, "resources.tsv")) == event_hash
                    and json_object(evidence_file(evidence, "launch.json"))["pid"] == pid, "原拒收指纹不符")
            try:
                one(base, d, 21, *jobs[end][:3])
            except ValueError as error:
                require(str(error) == reason, "拒收无法原样复现")
                fail.append({"job":list(jobs[end]), "type":"ValueError", "reason":reason})
            else:
                raise ValueError("不能追认原拒收")
        require(checkpoint(plan, rows, fail) == json_object(saved), "复算不一致")
        print("verified segment", n+1, "total", len(rows), "rejected", len(fail), flush=True)
    return rows


def main(args):
    base = require_validation_path(args.base)
    bp, build = candidate(base, 21)
    jobs = planned("matrix")
    plan = {"jobs":[list(j) for j in jobs], "scope":"matrix", "build":sha256(bp)}
    launch = json_object(evidence_file(base, "v21-launch.json"))
    require(sha256(bp)==launch["build"] and all(sha256(evidence_file(base,k)) == v for k,v in launch["drivers"].items())
            and sha256(evidence_file(base,"workspace-v21/summary.json")) == launch["workspace"], "启动清单变化")
    rows = recover(base, plan, jobs, replay=args.replay)
    if args.replay:
        require(len(rows) == len(jobs), "未完成")
        return
    require(current_build(bp) == build, "候选变化")
    root = segment(base, len(REVIEWED))
    deadline = time.monotonic() + 5400
    with tempfile.TemporaryDirectory(prefix="m6-resources-") as tmp:
        tools = Path(tmp)
        compile_tools(tools)
        check_display(tools)
        root.mkdir()
        write_json(root / "plan.json", plan)
        save_checkpoint(root, checkpoint(plan, rows, []))
        for i in range(len(rows), len(jobs)):
            require(shutil.disk_usage(base).free > 4*1024**3 and time.monotonic()+52 < deadline, "剩余空间或时间不足")
            check_display(tools)
            print("start", jobs[i], flush=True)
            try:
                row = one(base, folder(root,i), 21, *jobs[i][:3], tools=tools, deadline=deadline)
                result = checkpoint(plan, [*rows,row], [])
            except Exception as error:
                failure = {"job":list(jobs[i]), "type":type(error).__name__, "reason":str(error)}
                save_checkpoint(root, checkpoint(plan, rows, [failure]))
                raise
            rows.append(row)
            save_checkpoint(root, result)
            print("accepted", len(rows), row["pid"], flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--native-idle", action="store_true")
    mode.add_argument("--replay", action="store_true")
    main(parser.parse_args())
