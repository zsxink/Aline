"""复验 v23 长文分段，保留所有拒收；明确 --native-idle 才能在获准空闲桌面续采。"""
import argparse
from pathlib import Path
import time

from check_m6_v05_records import evidence_file, json_object, require
from evidence_paths import write_json
from m1_trace_metrics import parse_tsv
from m1_trace_record import sha256
from m6_daily_evidence import materialize, validate_probe
from m6_edit_matrix import capture, save_checkpoint, trial_dir
from m6_edit_matrix_engine import current_build
from m6_edit_matrix_plan import matrix_plan
from m6_edit_matrix_rollup import checkpoint, recompute, schedule
from validation_output import require_validation_path


BUILD = "dec7a07dee1ad7d716cb626dc97a30bab9ddf372e7211275dc61a4ba9451042c"
PLAN = "0ae40b451042a5608a74ccdc16e14e2fea1ec321614b894688297ef170166b28"
REVIEWED = [
    (28, 92313, "295cf68a939e2251285f4b5b6a6c207cd5c232b3605404aa9e4d46a57a850b25",
     "64e402ed518a707a186abf1563fc188c70187b0775d7c53ec4b2a5fd6dbbde3d"),
]


def segment(base, i):
    return base / ("v23-matrix" if i == 0 else f"v23-matrix-s{i + 1:02d}")


def reject(root, job, profile, cp, build, reviewed):
    _, pid, cp_hash, raw_hash = reviewed
    d = trial_dir(root, job)
    reject = json_object(evidence_file(d.parent, "rejected.json"))
    require(sha256(cp) == cp_hash and reject == {
        "job": list(job), "type": "ValueError",
        "error": "桌面未空闲 20 秒或无有效读数，停止采集",
    }, "未复核的拒收")
    launch = json_object(evidence_file(d, "launch.json"))
    require(launch["pid"] == pid == json_object(evidence_file(d, "trace.recording.json"))["pid"]
            and launch["build_sha256"] == BUILD and launch["binary_sha256"] == build["binary"]["sha256"]
            and launch["spec_sha256"] == sha256(evidence_file(d, "spec.txt"))
            and (d / "spec.txt").read_text() == materialize(profile, job[1], d), "拒收运行身份错误")
    require(sha256(evidence_file(d, "raw.tsv")) == raw_hash
            and sha256(evidence_file(d, "fixture.md")) == profile["fixture_sha256"]
            and sha256(evidence_file(d, "memory/measured.final.bin")) == profile["expected_edit_sha256"]
            and evidence_file(d, "done").read_text() == "ok"
            and "Target app exited" in evidence_file(d, "trace.stdout").read_text()
            and not any((d / name).exists() for name in ("display-after.json", "exit.json", "diagnostic.json")),
            "并非离开应用后的桌面状态缺失")
    validate_probe(parse_tsv(d / "raw.tsv"), launch, profile)
    return reject


def main(args):
    base = require_validation_path(args.base)
    bp = evidence_file(base, "candidate-v23/build-identity.json")
    require(sha256(bp) == BUILD, "非原候选")
    build = current_build(bp)
    args.scope = "long-doc"
    paths, plan = matrix_plan(evidence_file(base, "m6-fixtures/scenarios.json"))
    jobs = schedule(plan, args.scope)
    require(len(jobs) == 60, "长文矩阵不完整")
    plan.update(scope=args.scope, jobs=[list(j) for j in jobs], build_sha256=BUILD)
    expected = json_object(evidence_file(base, "v23-pilot-comparison.json"))
    rows = {}
    for i in range(len(REVIEWED) + int(args.replay)):
        root = segment(base, i)
        require(not root.is_symlink() and sha256(evidence_file(root, "plan.json")) == PLAN
                and json_object(root / "plan.json") == plan, "原计划变化")
        failed = i < len(REVIEWED)
        end = REVIEWED[i][0] if failed else len(jobs)
        require({p.name for p in root.iterdir()} == {"plan.json", "checkpoint.json"} |
                {trial_dir(root, job).parent.name for job in jobs[len(rows):end + int(failed)]},
                "段内尝试数目或身份不符")
        saved = evidence_file(root, "checkpoint.json")
        for job in jobs[len(rows):end]:
            d = trial_dir(root, job)
            require(not d.is_symlink() and not d.parent.is_symlink() and not (d.parent / "rejected.json").exists(),
                    "未登记拒收或不允许的引用")
            row = recompute(d, plan["profiles"][job[0]], job[1], bp, build)
            require(row == json_object(evidence_file(d, "diagnostic.json"))
                    and row["environment"] == expected["target"]
                    and json_object(evidence_file(d, "display-active.json"))["mode"]["displays"] == expected["topology"],
                    "复算失败或显示变化")
            rows[job] = row
        failures = []
        if failed:
            job = jobs[end]
            failures.append(reject(root, job, plan["profiles"][job[0]], saved, build, REVIEWED[i]))
        require(checkpoint(plan, args.scope, jobs, rows, failures, BUILD) == json_object(saved), "检查点不符")
        print("分段", i + 1, "累计有效", len(rows), "本段拒收", len(failures), flush=True)
    if args.replay or args.review:
        return
    args.max_launches = len(jobs) - len(rows)
    root = segment(base, len(REVIEWED))
    root.mkdir()
    write_json(root / "plan.json", plan)
    save_checkpoint(root, checkpoint(plan, args.scope, jobs, rows, [], BUILD))
    capture(args, root, plan, jobs, paths, bp, build, time.monotonic() + 1800, rows)
    require(len(rows) == len(jobs), "剩余窗口不足，未完成")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--review", action="store_true")
    mode.add_argument("--replay", action="store_true")
    mode.add_argument("--native-idle", action="store_true")
    main(parser.parse_args())
