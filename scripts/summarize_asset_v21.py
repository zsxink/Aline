"""只读核对原始样本派生的资源分段。无发布阈值，不能替代原生追踪完整回放。"""
import argparse
from collections import defaultdict

from check_m6_v05_records import evidence_file, json_object, require
from m1_trace_record import sha256
from m6_resource_candidate import candidate
from m6_resource_matrix import planned
from validation_output import require_validation_path


def ranks(values):
    require(all(x >= 0 for x in values), "分段耗时为负")
    if len(values) == 1:
        return {"n":1, "actual":values[0]}
    require(len(values) == 20, "不可提前计算分位")
    ordered = sorted(values)
    return {"n":len(values), "p50":ordered[9], "p95":ordered[18], "max":ordered[-1]}


def audit(base, name, scope):
    if scope == "matrix":
        from continue_v21_assets import REVIEWED, segment
        path = segment(base, len(REVIEWED))
    else:
        path = base / name
    bp, _ = candidate(base, 21)
    plan = json_object(evidence_file(path, "plan.json"))
    expected = planned(scope)
    require(plan == {"jobs":[list(j) for j in expected], "scope":scope, "build":sha256(bp)}, "计划不符")
    checkpoint = json_object(evidence_file(path, "checkpoint.json"))
    require(checkpoint["complete"] and not checkpoint["release_accepted"] and not checkpoint["failures"]
            and checkpoint["accepted"] == len(expected) == len(checkpoint["rows"]), "没有完整独立矩阵")
    fields = defaultdict(lambda: defaultdict(list))
    for index, (job, row) in enumerate(zip(expected, checkpoint["rows"]), 1):
        sample, phase, kind, trial = job
        key = "/".join(job[:3])
        root = path if scope == "smoke" else segment(base, sum(index > r[0] for r in REVIEWED))
        original = root / f"{root.name}-{index:03d}"
        diagnostic = evidence_file(original, "diagnostic.json")
        raw = evidence_file(original / kind, "resources.tsv")
        require(row["events_sha256"] == sha256(raw) and row["diagnostic"] == sha256(diagnostic),
                "原始记录被改动")
        source = json_object(diagnostic)
        op, = [o for o in source["operations"] if o["operation"] == "input"]
        commit, = [o for o in source["operations"] if o["operation"] == "commit"]
        require(row["pid"] == source["pid"] and row["build"] == sha256(bp) and row["viewport_required"]
                and row["in_flight"] == (phase in ("render", "early")), "PID、温度或忙闲身份错误")
        stage = row["stage_relative_ns"]
        started = "decode-start" if sample.startswith("multi-image") else "render-start"
        ended = "decode-ok" if started == "decode-start" else "render-ok"
        record = {"edit_present_ns":op["present_ns"], "engine_ns":op["stage_duration_ns"],
                  "block_ns":commit["stage_duration_ns"], "resource_present_ns":row["resource_present_ns"],
                  "request_to_start_ns":stage[started], "execution_ns":stage[ended] - stage[started],
                  "end_to_adopt_ns":stage["adopt"] - stage[ended],
                  "adopt_to_display_ns":row["resource_present_ns"] - stage["adopt"],
                  "stall":source["main_thread_stall"]["duration_ns"], "app_bytes":source["app_rss"]["peak_rss_bytes"]}
        require(row["result"]["epoch_ns"] > row["pending"]["epoch_ns"]
                and stage["visible-ready"] >= stage["adopt"] > 0,
                "缺少真实占位或上屏未绑定采纳")
        if started == "render-start":
            record.update(worker_sampled_max_bytes=max(row["worker"]["worker_sampled_max_bytes"].values()),
                          debounce_to_render_ns=stage[started] - stage["debounce"],
                          raster_ns=stage["raster-ok"] - stage[ended])
        else:
            record.update(io_ns=stage["read-ok"] - stage["read-start"],
                          queue_ns=stage[started] - stage["decode-queue"])
        for label,value in record.items():
            fields[key][label].append(value)
    for key, values in fields.items():
        stats = {k:ranks(v) for k,v in values.items()}
        for k in ("edit_present_ns", "resource_present_ns", "stall", "app_bytes"):
            if scope == "matrix":
                require(checkpoint["cells"][key][k] == stats[k], "重算分位或极值不符")
        print(key, stats)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    parser.add_argument("--scope", choices=("smoke","matrix"), required=True)
    args = parser.parse_args()
    audit(require_validation_path(args.base), "v21-smoke-a" if args.scope=="smoke" else "v21-res-matrix", args.scope)
