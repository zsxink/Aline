"""对照 v21 与 v23 的三格长文本机开发复验。先独立回放原始采集，本脚本不替代回放。"""
import argparse
from collections import defaultdict
from contextlib import redirect_stdout
import io
import json
from pathlib import Path

from check_m6_v05_records import evidence_file, json_object, require
import continue_m6_long_doc as replay
from continue_v21_edits import REVIEWED, segment
from draft_m6_mac_budget import PINS, PLAN, EDIT, BUILD, BUSY, edit_rows
from m1_trace_metrics import parse_tsv
from m1_trace_record import sha256
from m6_edit_matrix import trial_dir
from m6_edit_matrix_engine import current_build
from m6_edit_matrix_rollup import distribution, schedule, validate_independence
from summarize_edit_v21 import audit_cell
from validation_output import require_validation_path


BASE = "logs/validation/m6-v05-performance-release-gate"
NEW = "candidate-v23/build-identity.json"
PIN = {
    NEW: "dec7a07dee1ad7d716cb626dc97a30bab9ddf372e7211275dc61a4ba9451042c",
    "v23-pilot/checkpoint.json": "5b990df965613a4f1a4ad6443f7d5e3f02d89307756e4d6715fb9710c9ea786e",
    "v23-quiet/checkpoint.json": "103a8959bf8f32f69d6b6dc692d2fac71bec87339422410a3da6e02610d1ae48",
    "v23-matrix-s02/checkpoint.json": "b19258eedea84bbc3a077a235b1bac636a53ffea1f08031e3f73a436077f4f06",
}


def read(root, path, digest=None):
    f = evidence_file(root, path)
    if digest:
        require(sha256(f) == digest, "证据指纹变化：" + path)
    return json_object(f)


def compare(original):
    other = Path(original).resolve()
    base = require_validation_path(BASE + "/task-3.2", root=other)
    root = require_validation_path(BASE + "/task-4.1-long-doc")
    old = read(base, EDIT, PINS[EDIT])
    prior = read(base, PLAN, PINS[PLAN])
    ref = read(base, BUILD, PINS[BUILD])
    candidate = current_build(evidence_file(root, NEW))
    require(candidate == read(root, NEW, PIN[NEW]), "候选变化")
    for key in ("profile", "target", "features", "lockfile", "toolchain"):
        require(candidate[key] == ref[key], key + " 不可比")
    jobs = schedule(prior, "long-doc")
    smoke = schedule(prior, "long-doc-smoke")
    require(len(jobs) == 60 and len(smoke) == 3, "原矩阵投影变化")
    seen = set()
    targets = []
    topologies = defaultdict(list)

    def sample(group, parent, job, receipt, idx, build):
        d = trial_dir(parent, job)
        row = read(d, "diagnostic.json")
        require(row["run_id"] == receipt["run_ids"][idx]
                and row["app_sha256"] == build["binary"]["sha256"]
                and row["raw_sha256"] == sha256(evidence_file(d, "raw.tsv"))
                and row["temperature"] == job[1] and job[1] == "cold", "进程身份不符")
        for key in ("trace_digest", "raw_sha256", "run_id", "spawn_epoch_ns", "presentation_sha256"):
            item = (key, row[key])
            require(item not in seen, "跨集合重复：" + key)
            seen.add(item)
        targets.append(row["environment"])
        topologies[group].append(read(d, "display-active.json")["mode"]["displays"])
        return d, row

    def projected(parent, planned, digest, build_id):
        plan = read(parent, "plan.json")
        receipt = read(parent, "checkpoint.json", digest)
        require(plan["profiles"] == prior["profiles"] and plan["jobs"] == [list(j) for j in planned]
                and plan["fixture_manifest_sha256"] == prior["fixture_manifest_sha256"]
                and receipt["build_sha256"] == plan["build_sha256"] == build_id
                and receipt["accepted"] == len(planned) and receipt["scheduled_subset_complete"]
                and not receipt["release_matrix_complete"] and not receipt["failures"], "不完整或非同口径")
        return receipt

    pilot = projected(root / "v23-pilot", smoke, PIN["v23-pilot/checkpoint.json"], PIN[NEW])
    new = projected(replay.segment(root, len(replay.REVIEWED)), jobs, PIN["v23-matrix-s02/checkpoint.json"], PIN[NEW])
    for i, job in enumerate(smoke):
        sample("candidate", root / "v23-pilot", job, pilot, i, candidate)
    result = dict(release=False, baseline=PINS[EDIT], candidate=PIN, comparisons={})
    for label, parent, digest, ident, model in [
        ("dual_control", require_validation_path(BASE + "/task-4.1-long-doc-control", root=other)
         / "v21-control", "37e378d6f8d3e226f3b3a4f6fad014cc4c2955bb1e9404b9c7074e8900d32a25", PINS[BUILD], ref),
        ("quiet", root / "v23-quiet", PIN["v23-quiet/checkpoint.json"], PIN[NEW], candidate),
    ]:
        receipt = projected(parent, smoke, digest, ident)
        for i, job in enumerate(smoke):
            sample("candidate", parent, job, receipt, i, model)
        result[label] = {"sha256": digest, "diagnostic_only": True, "cells": receipt["cells"]}
    result["pilot"] = {"diagnostic_only": True, "cells": pilot["cells"]}
    for label, cp, model in [("baseline", old, ref), ("candidate", new, candidate)]:
        all_rows = []
        groups = defaultdict(list)
        barriers = defaultdict(list)
        for i, job in enumerate(jobs):
            if label == "baseline":
                i = prior["jobs"].index(list(job))
                parent = segment(base, sum(i >= r[0] for r in REVIEWED))
            else:
                parent = replay.segment(root, sum(i >= r[0] for r in replay.REVIEWED))
            d, row = sample(label, parent, job, cp, i, model)
            all_rows.append(row)
            cell = "/".join(job[:2])
            groups[cell].append(row)
            op, = [x for x in parse_tsv(d / "raw.tsv") if x["kind"] == "op"
                   and x.get("op") == "commit" and x["case"] == "measured"]
            barriers[cell].append(int(op["action_end_epoch_ns"]) - int(op["trigger_epoch_ns"]))
        validate_independence(all_rows)
        for name, rows in groups.items():
            cell = cp["cells"][name]
            with redirect_stdout(io.StringIO()):
                audit_cell(name, cell, rows)
            result["comparisons"].setdefault(name, {})[label] = {
                "cell": cell,
                "barrier_ns": distribution(barriers[name], True),
                "over_50ms": sum(r["main_thread_stall"]["duration_ns"] > BUSY for r in rows),
                "draft": list(edit_rows({name: cell})),
            }
    require(all(x == targets[0] for x in targets), "目标屏幕、刷新率或视口变化")
    require(all(all(d == entries[0] for d in entries) for entries in topologies.values()), "组内拓扑变化")
    result["target"] = targets[0]
    result["topology"] = {label: devices[0] for label, devices in topologies.items()}
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline-tree", required=True, type=Path)
    print(json.dumps(compare(parser.parse_args().baseline_tree), indent=2, ensure_ascii=False))
