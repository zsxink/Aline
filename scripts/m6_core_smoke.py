"""本机六场景行为检查。每个场景只启动一次，失败保留现场，不生成性能样本。"""
import argparse
from pathlib import Path
import sys
import time

from check_m6_v05_records import evidence_file, require
from evidence_paths import normalize_record, write_json
from m1_trace_metrics import parse_tsv
from m1_trace_record import sha256
from m6_daily_evidence import finish
from m6_daily_pair import collect
from m6_edit_matrix_plan import matrix_plan
from m6_mac_capture import BUDGET, LEAN_BUILD
from m6_mode_switch_trace import load_presentation
from m6_resource_baseline import edit_profile
from m6_resource_candidate import candidate, inputs
from m6_resource_frames import events_in
from validation_output import require_validation_path

CASES = ("daily128", "long-visual", "chinese5", "multi-image-pressure", "formula", "mermaid")


def resource_case(root, name):
    if name == "multi-image-pressure":
        data, assets = inputs(root, name)
        return data, assets, edit_profile(name, data, "early")
    valid, _ = inputs(root, "valid-" + name)
    broken, _ = inputs(root, "unknown-formula" if name == "formula" else "error-mermaid")
    # 两个独立块共享一个编辑锚点，在同一视口确认正常预览与错误回退。
    data = valid + b"\n" + broken.split(b"ALINE_ASSET_EDIT", 1)[1].lstrip()
    return data, {}, edit_profile("valid-" + name, data, "settled")


def verify_resource(directory, name):
    frames = {f["frame_id"]: f for f in load_presentation(directory / "presentation.tsv")}
    jobs = events_in(directory, frames)
    if name == "multi-image-pressure":
        trigger, = [int(r["trigger_epoch_ns"]) for r in parse_tsv(directory / "raw.tsv")
                    if r["kind"] == "op" and r["op"] == "input"]
        first = {r["stage"]: r["epoch_ns"] for r in jobs[1]}
        require(first["decode-start"] < trigger < first["decode-ok"], "未观察到解码与输入重叠")
        require(("dropped" in first or "reject" in first) and "adopt" not in first, "旧任务未丢弃")
        require(any(r["stage"] == "visible-ready" and frames[r["frame"]]["revision"] == 1
                    for rows in jobs.values() for r in rows), "新版本无可见图片")
        return dict(overlap=True, stale_dropped=True, visible_image=True)
    outcomes = set()
    for rows in jobs.values():
        if rows[0]["kind"] != name:
            continue
        stages = {r["stage"] for r in rows}
        if {"render-ok", "adopt", "visible-ready"} <= stages:
            outcomes.add("ready")
        if {"render-failed", "diagnose", "visible-fallback"} <= stages:
            outcomes.add("fallback")
    require(outcomes == {"ready", "fallback"}, f"可见结果不全：{sorted(outcomes)}")
    return dict(visible=sorted(outcomes))


def run(base, output):
    bp, build = candidate(base, 29)
    require(sha256(bp) == LEAN_BUILD and sha256(evidence_file(base, "m6_m5_local_budget.json")) == BUDGET,
            "候选或预算变化")
    paths, plan = matrix_plan(evidence_file(base, "m6-fixtures/scenarios.json"))
    output.mkdir(parents=True, exist_ok=False)
    report = dict(build=LEAN_BUILD, budget=BUDGET, release_accepted=False, measurement=False, cases={})
    for name in CASES:
        print("开始", name, flush=True)
        root = output / name
        root.mkdir()
        directory = root / "cold"
        resource = name not in plan["profiles"]
        result = {}
        try:
            if resource:
                data, assets, profile = resource_case(base / "fixtures", name)
            else:
                profile = plan["profiles"][name]
                data, assets = paths[profile["sample"]].read_bytes(), {}
            write_json(root / "profile.json", profile)
            collect(data, profile, "cold", directory, base / "tools", bp, build, True,
                    until=time.monotonic()+30, resources=assets, resource_events=resource, core_smoke=True)
            result = finish(directory, profile, "cold", bp, build, smoke=True)
            if resource:
                result.update(verify_resource(directory, name))
            result["passed"] = True
        except Exception as error:
            result.update(passed=False, error=type(error).__name__, reason=str(error))
        report["cases"][name] = result
        write_json(output / "summary.json", report)
        print(name, normalize_record(result), flush=True)
    return all(row["passed"] for row in report["cases"].values())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    args = parser.parse_args()
    sys.exit(int(not run(require_validation_path(args.base), require_validation_path(args.output_dir))))
