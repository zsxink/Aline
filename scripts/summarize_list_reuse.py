"""v24 本机长文复验，只读逐操作重排；不替代独立进程的原始 trace 回放。"""
import argparse
from collections import defaultdict
from contextlib import redirect_stdout
import io
import json
from pathlib import Path

from check_m6_v05_records import evidence_file, require
from continue_v21_edits import REVIEWED, segment
from draft_m6_mac_budget import BUSY, EDIT, PINS, PLAN, edit_rows
from m1_trace_metrics import parse_tsv
from m6_edit_matrix import trial_dir
from m6_edit_matrix_engine import current_build
from m6_edit_matrix_rollup import distribution, validate_independence
from summarize_edit_v21 import audit_cell
from summarize_long_doc import BASE, NEW, PIN, read
from validation_output import require_validation_path


BUILD = "9fa6522f47aae079ed29ae6a1d0d6b34428e9fcf7d706d6843f5c6b62b801311"
PILOT = "4649756349fea6c1ee1c2543367716f7f39b77c0c8b6f326f547bfec48b9c0cb"
CHECKPOINT = "8f8140df4c19156e64c80358f784adeffcc07908632a0e478b10f256b81bb9c5"
PRIOR = "e9a83da9913123af758130b5cbfb746283ab37e16d9efc80f521e16348ead796"


def onset(root, *, original):
    """只读辅助分解；分位数不能相加，采样期间显示器拓扑及系统负载可能不同。"""
    cells = defaultdict(list)
    if original:
        plan = read(root, PLAN, PINS[PLAN])
        receipt = read(root, EDIT, PINS[EDIT])
    else:
        plan = read(root, "v24-matrix/plan.json")
        receipt = read(root, "v24-matrix/checkpoint.json", CHECKPOINT)
    for i, job in enumerate(plan["jobs"]):
        if job[0] not in ("chinese5", "equal4"):
            continue
        parent = segment(root, sum(i >= r[0] for r in REVIEWED)) if original else root / "v24-matrix"
        row = read(trial_dir(parent, job), "diagnostic.json")
        require(row["run_id"] == receipt["run_ids"][i], "辅助追踪身份不符")
        name = "scroll" if job[0] == "chinese5" else "switch-source"
        record, = [op for op in row["operations"] if op["operation"] == name]
        metal = record["metal"]
        tail = metal["scan_trace_ns"] - metal["commit_trace_ns"]
        total = record["display_epoch_ns"] - record["trigger_epoch_ns"]
        require(0 < tail < total == record["present_ns"], "首显分段时序异常")
        cells[name].append((total - tail, tail, total))
    require(len(cells) == 2 and all(len(v) == 20 for v in cells.values()), "首显观测缺项")
    return {k: dict(zip(("trigger_to_metal_commit_ns", "commit_to_display_ns", "total_ns"),
                        (distribution(x, True) for x in zip(*v)))) for k, v in cells.items()}


def report(previous, original):
    name = BASE + "/task-4.1-long-doc"
    base = require_validation_path(name, root=previous.resolve())
    root = require_validation_path(name)
    reference = read(base, "v23-summary.json", PRIOR)
    old = read(base, NEW, PIN[NEW])
    ref = read(base, "v23-matrix/plan.json")
    build = current_build(evidence_file(root, "candidate-v24/build-identity.json"))
    for field in ("profile", "target", "toolchain", "features", "lockfile"):
        require(old[field] == build[field], "构建条件发生变化")
    groups = defaultdict(list)
    barriers = defaultdict(list)
    all_rows = []
    for label, expected, digest in [("v24-pilot", 3, PILOT), ("v24-matrix", 60, CHECKPOINT)]:
        directory = root / label
        plan = read(directory, "plan.json")
        receipt = read(directory, "checkpoint.json", digest)
        require(plan["build_sha256"] == receipt["build_sha256"] == BUILD
                and plan["profiles"] == ref["profiles"]
                and plan["fixture_manifest_sha256"] == ref["fixture_manifest_sha256"]
                and len(plan["jobs"]) == receipt["accepted"] == expected
                and receipt["scheduled_subset_complete"] and not receipt["release_matrix_complete"]
                and not receipt["failures"], "计划、构建或总数不符")
        if expected == 60:
            require(plan["jobs"] == ref["jobs"] and label == "v24-matrix", "矩阵顺序变化")
        for i, job in enumerate(plan["jobs"]):
            d = trial_dir(directory, job)
            r = read(d, "diagnostic.json")
            require(r["run_id"] == receipt["run_ids"][i] and r["environment"] == reference["target"]
                    and r["app_sha256"] == build["binary"]["sha256"] and r["temperature"] == job[1] == "cold"
                    and read(d, "display-active.json")["mode"]["displays"] == reference["topology"]["candidate"],
                    "目标窗口、拓扑或进程不符")
            all_rows.append(r)
            if expected == 60:
                cell = "/".join(job[:2])
                groups[cell].append(r)
                op, = [x for x in parse_tsv(d / "raw.tsv") if x["kind"] == "op"
                       and x.get("op") == "commit" and x["case"] == "measured"]
                barriers[cell].append(int(op["action_end_epoch_ns"]) - int(op["trigger_epoch_ns"]))
    validate_independence(all_rows)
    result = dict(release=False, previous=PRIOR, build=BUILD, checkpoint=CHECKPOINT, cells={})
    require(set(groups) == set(receipt["cells"]) == set(reference["comparisons"]), "三格不全")
    for name, rows in sorted(groups.items()):
        cell = receipt["cells"][name]
        with redirect_stdout(io.StringIO()):
            audit_cell(name, cell, rows)
        result["cells"][name] = dict(
            cell=cell, barrier_ns=distribution(barriers[name], True),
            over_50ms=sum(r["main_thread_stall"]["duration_ns"] > BUSY for r in rows),
            draft=list(edit_rows({name: cell})))
    result["onset"] = dict(v21=onset(require_validation_path(BASE + "/task-3.2", root=original.resolve()),
                                       original=True), v24=onset(root, original=False))
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--v23-tree", required=True, type=Path)
    parser.add_argument("--v21-tree", required=True, type=Path)
    args = parser.parse_args()
    print(json.dumps(report(args.v23_tree, args.v21_tree), ensure_ascii=False, indent=2))
