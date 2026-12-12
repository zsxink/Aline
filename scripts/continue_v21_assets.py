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
    (30, 41825, '提交早于应用渲染、乱序或越过操作屏障', 'c478e52c81f4b1a9f915ccc5d65b3258841af90b6e124620f8a0f6ad018b6528', '276e9dde5fe8b72e14f11261e05983a6e86b4acda00318dd236be20d4c880998'),
    (39, 42344, "trace-timeout", "e98102431cefd3959c78f44c1f5a6d0793a3d24d0a0ec6ef5b8090d4aa78efc4", "9633b38693b552f10fd470ab95a2436241773a1f9eae411a4c1882cfa77be298"),
    (42, 42625, "行未与视口相交或提示与预期不同", "311d30e17f5e1bda98fc72686b0a2690f9abc23b74976bad4c3c14e7a6f6acb9", "343c30e8563fdbb4abf624e96277ca08ccb2f80653cae9b24cd25512b63c116b"),
    (59, 43539, '提交早于应用渲染、乱序或越过操作屏障', 'ebf171a3ce5d9e8f63b8713e80ad4794fd33f63b926dc945640339042ceb8a48', 'be6f116d7d2135a7be4988d6a1edfbd5eed80ddf9b77f9e8751b57b144ead07e'),
    (92, 45058, "未观测到同一子进程", "f2aec8dab959a22ca4c3d510a79fa2153fbf313f2811bc953c63b4e0e163da35", "19460c8dbbc8fa54acf5a2117867de7f5e5b270bdaef9abe7c2df82105d9c1df"),
    (93, 45271, "时钟校准漂移过大", "6af15df7a7cfefaf5c9dc0096180a1d2bdc15e169182e1833676cdd0dce98d78", "edcc8fb965814af5e9c95cb3ec1f8a7a188298d4cbb53c9c1fd12c5e43fe8ab0"),
    (130, 46952, "时钟校准漂移过大", "1f031b3fbbedf5445683bebfd7383f53827b7009b6f390695faebbc2cae8ec77", "3e6df1881719f9125fe8c3cbf443aa2b1b198826cf826a81c1f7ecb475bafb3e"),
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
            if reason == "trace-timeout":
                from m1_trace_metrics import parse_tsv
                from m6_daily_evidence import validate_probe
                from m6_resource_candidate import inputs, profile_for
                sample, phase, temp, _ = jobs[end]
                body, _ = inputs(base / "fixtures", sample)
                profile = profile_for(sample, body, phase, temp)
                launch = json_object(evidence_file(evidence, "launch.json"))
                validate_probe(parse_tsv(evidence_file(evidence, "raw.tsv")), launch, profile)
                record, = json_object(saved)["failures"]
                require(record["job"] == list(jobs[end]) and record["type"] == "TimeoutExpired"
                        and record["reason"].endswith("timed out after 60 seconds")
                        and launch["build_sha256"] == plan["build"]
                        and json_object(evidence_file(evidence,"exit.json"))["exit_code"] == 0
                        and sha256(evidence_file(evidence,"memory/measured.final.bin")) == profile["expected_edit_sha256"]
                        and sha256(evidence_file(evidence,"fixture.md")) == profile["fixture_sha256"]
                        and "Target app exited" in evidence_file(evidence,"trace.stdout").read_text()
                        and not (evidence/"trace.done.json").exists(), "并非已复核的采集器退出超时")
                fail.append(record)
            else:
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
