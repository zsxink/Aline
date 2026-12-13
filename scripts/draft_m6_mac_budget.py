#!/usr/bin/env python3
"""4.1 只读试算 mac-m5-draft-1。严格限 v21 开发数据，不能作为冻结或独立验收入口。"""
import argparse
import hashlib
import json

from check_m6_v05_records import evidence_file, json_object, require
from continue_v21_edits import REVIEWED, segment
from evidence_paths import normalize_record
from m1_trace_metrics import TRACE_UNCERTAINTY_NS, parse_tsv
from m1_trace_record import sha256
from m6_edit_matrix import trial_dir
from validation_output import require_validation_path

EDIT = "v21-edit-s03/checkpoint.json"
RESOURCE = "v21-res-s09/checkpoint.json"
BUILD = "candidate-v21/build-identity.json"
PLAN = "v21-edit-matrix/plan.json"
LONG_DOC_DIGEST = "0fe98087dbf011cacfb201be4d337d7da391b4aaa5adc6de43b0787d09a1c2a1"
PINS = {
    PLAN: "4b8de4a700163e63d6284de92e9f8daaba85b4dc8d9a6ca1315e86962e2dcc51",
    BUILD: "41a4cd2d6a617f4c9c2e2f0bc7a1c4cde8c041c84098ffa9f82f7db5c2054a5e",
    EDIT: "6f4393d2ff00603a5fe1bd13c96f543a90a3af3ff1175ba919ca31d2714400bf",
    RESOURCE: "18737098cf4701431c7db285657463fa7b4b3aec38f80b1ce688644bdec0042f",
}
MS, MIB = 1_000_000, 1_048_576
BUSY = 50 * MS


def comparison(cell, name, stats, limit, *, field="p95", op="<=", unit="ns", basis="draft"):
    require(stats["n"] == 20 and op in ("<", "<=", ">="), "样本不足或比较符异常")
    x = stats[field]
    exceeds = {"<": x >= limit, "<=": x > limit, ">=": x < limit}[op]
    return dict(cell=cell, metric=name, stats=stats, field=field, op=op, limit=limit,
                unit=unit, basis=basis, outside_proposal=exceeds)


def edit_rows(cells):
    for cell, data in cells.items():
        key = cell.split("/")[0]
        if not data["performance"]:
            require(data["n"] == 1, "单次行为对照数变化")
            continue
        large = key in ("equal4", "plus4", "chinese5")
        mb = 2048 if large else 512 if key.startswith("long-") else 256
        yield comparison(cell, "busy", data["main_thread_busy_ns"], BUSY, field="max")
        yield comparison(cell, "app", data["process_peak_rss_bytes_including_warmup"],
                         mb * MIB, field="max", unit="bytes")
        for item in data["operations"]:
            name = item["operation"]
            label = f"{item['index']}:{name}"
            if name == "cross-block" or (name == "input" and key in ("daily32", "daily128", "equal4")):
                if name == "cross-block":
                    limit = {"daily32": 10, "daily128": 50}[key]
                else:
                    limit = 4 if key == "equal4" else 1
                yield comparison(cell, label + "/processing", item["stage_ns"], limit * MS,
                                 field="max", op="<", basis="PRD-7.2-target/max-proposed")
            if name == "commit":
                limit = 300 if large else 10 if key == "unicode" else 75
                yield comparison(cell, label + "/seal", item["stage_ns"], limit * MS)
            if name in ("open", "input", "replace", "stale-result", "find", "cross-block",
                        "switch-source", "switch-visual"):
                limit = 50
                if name == "open":
                    limit = 300 if large else 125 if key.startswith("long-") else 100
                if name.startswith("switch-"):
                    limit = 75
                yield comparison(cell, label + "/present", item["present_ns"], limit * MS)
            if "effective_fps" in item:
                yield comparison(cell, label + "/interval", item["longest_interval_ns"], 17 * MS)
                yield comparison(cell, label + "/fps", item["effective_fps"], 60,
                                 field="p50", op=">=", unit="fps")


def resource_rows(cells):
    for cell, data in cells.items():
        sample, phase, temp = cell.split("/")
        image = sample == "multi-image-pressure"
        yield comparison(cell, "edit", data["edit_present_ns"], 50 * MS)
        yield comparison(cell, "request", data["resource_present_ns"], (150 if image else 500) * MS)
        yield comparison(cell, "busy", data["stall"], BUSY, field="max")
        yield comparison(cell, "app", data["app_bytes"], (768 if image else 256) * MIB,
                         field="max", unit="bytes")
        if not image:
            yield comparison(cell, "worker_observed", data["worker_sampled_max_bytes"],
                             32 * MIB, field="max", unit="bytes", basis="observation-only")
        if phase in ("early", "render"):
            control = sample + ("/settled/" if image else "/control/") + temp
            difference = data["edit_present_ns"]["p95"] - cells[control]["edit_present_ns"]["p95"]
            yield comparison(cell, "busy_minus_idle", {"n": 20, "difference_of_p95": difference},
                             8_333_334, field="difference_of_p95", basis="unpaired-draft")


def long_doc_details(base, edit):
    """用完整回放已核实的时钟与事件，定位长忙段；不据时间相邻判断调用栈。"""
    plan = json_object(evidence_file(base, PLAN))
    fingerprint = hashlib.sha256()
    for i, job in enumerate(plan["jobs"]):
        if job[0] not in ("equal4", "plus4", "chinese5"):
            continue
        root = trial_dir(segment(base, sum(i >= r[0] for r in REVIEWED)), job)
        diagnostic = evidence_file(root, "diagnostic.json")
        record = json_object(diagnostic)
        raw = evidence_file(root, "raw.tsv")
        for path in (raw, diagnostic):
            fingerprint.update(bytes.fromhex(sha256(path)))
        require(record["run_id"] == edit["run_ids"][i] and record["raw_sha256"] == sha256(raw),
                "操作身份变化")
        op, = [o for o in parse_tsv(raw) if o.get("op") == "commit"
               and o["kind"] == "op" and o["case"] == "measured"]
        stall = record["main_thread_stall"]
        origin = record["operations"][0]["trigger_epoch_ns"] + TRACE_UNCERTAINTY_NS - stall["window_trace_ns"][0]
        a, b = max(stall["segments_trace_ns"], key=lambda pair: pair[1] - pair[0])
        require(b - a == stall["duration_ns"], "主线程忙段与原始分段不一致")
        yield dict(cell=job[0], run_id=record["run_id"], busy_ns=b-a, over_50ms=b-a > BUSY,
                   busy_start_minus_publish_ns=origin + a - int(op["stage_block_commit_finished_epoch_ns"]),
                   barrier_minus_busy_end_ns=int(op["action_end_epoch_ns"]) - origin - b,
                   worker_ns=int(op["stage_seal_engine_duration_ns"]),
                   seal_ns=int(op["stage_block_commit_duration_ns"]),
                   barrier_ns=int(op["action_end_epoch_ns"]) - int(op["trigger_epoch_ns"]))
    require(fingerprint.hexdigest() == LONG_DOC_DIGEST, "长文原始事件或追踪摘要变化")


def draft(base):
    for name, digest in PINS.items():
        require(sha256(evidence_file(base, name)) == digest, "只接受已复核的 v21 开发基线")
    edit = json_object(evidence_file(base, EDIT))
    res = json_object(evidence_file(base, RESOURCE))
    require(edit["build_sha256"] == PINS[BUILD] and all(r["build"] == PINS[BUILD] for r in res["rows"])
            and edit["scheduled_subset_complete"] and res["complete"] and not res["release_accepted"]
            and edit["accepted"] == 366 and res["accepted"] == 160, "构建或基线范围有误")
    rows = [*edit_rows(edit["cells"]), *resource_rows(res["cells"])]
    details = list(long_doc_details(base, edit))
    require(len(details) == 60 and len(rows) == len({(r["cell"], r["metric"]) for r in rows}) == 191,
            "试算行重复或缺失")
    return {"proposal": "mac-m5-draft-1", "frozen": False, "release_accepted": False,
            "independent_retest": False, "sources": PINS, "long_doc_digest": LONG_DOC_DIGEST, "comparisons": rows, "long_docs": details}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    print(json.dumps(draft(require_validation_path(parser.parse_args().base)), indent=2))
