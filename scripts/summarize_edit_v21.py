"""只读复算 v21 编辑各格分布，交叉排除与资源矩阵重复的采集。先独立回放两组原始记录。"""
import argparse
from collections import defaultdict

import continue_v21_assets as assets
import continue_v21_edits as edits
from check_m6_v05_records import evidence_file, json_object, require
from m1_trace_record import sha256
from m6_resource_candidate import candidate
from validation_output import require_validation_path


def verify(label, expected, values):
    ordered = sorted(values)
    n = len(ordered)
    require(n in {1, 20} and ordered[0] >= 0, "缺轮次或出现负值")
    result = {"n": n, "max": ordered[-1]}
    if n == 20:
        result.update(p50=ordered[9], p95=ordered[18])
    require(result == expected, f"{label} 的统计量不符")
    print(label, result)


def audit_cell(name, cell, rows):
    require(len(rows) == cell["n"] == cell["target"] == (20 if cell["performance"] else 1), name)
    for group, raw_key, metric in [
        ("main_thread_stall", "duration_ns", "main_thread_busy_ns"),
        ("app_rss", "peak_rss_bytes", "process_peak_rss_bytes_including_warmup"),
    ]:
        verify(name + "/" + metric, cell[metric], [r[group][raw_key] for r in rows])
    for i, op in enumerate(cell["operations"]):
        events = [r["operations"][i] for r in rows]
        label = f"{name}/{i}/{op['operation']}"
        require(all(e["operation"] == op["operation"] and e["op_index"] == i for e in events), label)
        verify(label + "/service", op["stage_ns"], [e["stage_duration_ns"] for e in events])
        if op["mode"]:
            verify(label + "/present", op["present_ns"],
                   [e["display_epoch_ns"] - e["trigger_epoch_ns"] for e in events])
        for section in ("seal", "find"):
            for metric, result in op.get(section, {}).items():
                verify(label + "/" + metric, result, [e[section][metric] for e in events])
        if "effective_fps" in op:
            for j in range(2):
                verify(label + f"/interval_{j}", op["frame_interval_ns_by_ordinal"][j],
                       [e["scroll"]["intervals_ns"][j] for e in events])
            for metric in ("effective_fps", "longest_interval_ns"):
                verify(label + "/" + metric, op[metric], [e["scroll"][metric] for e in events])


def audit(base):
    bp, build = candidate(base, 21)
    build_id = sha256(bp)
    resources = json_object(evidence_file(assets.segment(base, len(assets.REVIEWED)), "checkpoint.json"))
    require(resources["complete"] and not resources["failures"] and len(resources["rows"]) == 160, "资源缺项")
    first = resources["rows"][0]
    identities = set()
    previous = 0
    for entry in resources["rows"]:
        require(entry["build"] == build_id and entry["env"] == first["env"]
                and previous < entry["start"] < entry["end"], "资源构建、显示或顺序不符")
        identities.add(entry["trace"])
        previous = entry["end"]
    root = edits.segment(base, len(edits.REVIEWED))
    result = json_object(evidence_file(root, "checkpoint.json"))
    plan = json_object(evidence_file(root, "plan.json"))
    require(result["scheduled_subset_complete"] and not result["failures"] and not result["release_matrix_complete"]
            and result["accepted"] == len(plan["jobs"]) == 366 and plan["build_sha256"] == result["build_sha256"]
            == build_id and len(result["cells"]) == 24, "编辑缺项或构建不符")
    groups = defaultdict(list)
    for i, job in enumerate(plan["jobs"]):
        parent = edits.segment(base, sum(i >= rejected[0] for rejected in edits.REVIEWED))
        path = edits.trial_dir(parent, job)
        row = json_object(evidence_file(path, "diagnostic.json"))
        env = row["environment"]
        require([env["display"], *env["viewport"], env["metal"]] == first["env"]
                and row["app_sha256"] == build["binary"]["sha256"]
                and row["run_id"] == result["run_ids"][i] and row["spawn_epoch_ns"] > previous
                and row["temperature"] == job[1], "编辑构建、环境或次序不符")
        previous = max(o.get("display_cutoff_epoch_ns", o["trigger_epoch_ns"]) for o in row["operations"])
        identities.add(row["trace_digest"])
        groups["/".join(job[:2])].append(row)
    require(len(identities) == 526 and groups.keys() == result["cells"].keys(), "轨迹重复或有遗漏")
    for name, rows in groups.items():
        audit_cell(name, result["cells"][name], rows)
    print("trace", len(identities), "edit_operations", sum(len(r["operations"]) for v in groups.values() for r in v))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    audit(require_validation_path(parser.parse_args().base))
