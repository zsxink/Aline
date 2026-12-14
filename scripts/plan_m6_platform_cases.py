#!/usr/bin/env python3
"""为目标设备准备与 3.1/3.2 同口径的输入和操作。不启动 Aline，也不读取任何运行结果。"""
import argparse

from check_m6_v05_records import evidence_file, require
from evidence_paths import write_json
from m6_edit_matrix_plan import matrix_plan
from m6_edit_matrix_rollup import schedule
from m6_resource_candidate import digest, inputs, profile_for
from m6_resource_lifecycle import prepared
from m6_resource_matrix import planned
from validation_output import require_validation_path


def prepare(root, output):
    _, plan = matrix_plan(evidence_file(root, "scenarios.json"))
    edit = schedule(plan, "matrix")
    perf = planned("matrix")
    controls = planned("controls")
    require((len(edit), len(perf), len(controls)) == (366, 160, 6), "已登记的采集范围变化，请重新审定")
    samples, profiles, lifetime = {}, {}, []
    for sample, phase, mode, trial in perf + controls:
        if trial != 1:
            continue
        data, assets = inputs(root, sample)
        samples[sample] = {"sha256": digest(data), "size_bytes": len(data),
                           "images": {name: digest(raw) for name, raw in assets.items()}}
        profiles["/".join((sample, phase, mode))] = profile_for(sample, data, phase, mode)
    for sample in ("multi-image-pressure", "scaled-formula", "heavy-mermaid"):
        data, assets = inputs(root, sample)
        samples[sample] = {"sha256": digest(data), "size_bytes": len(data),
                           "images": {name: digest(raw) for name, raw in assets.items()}}
        for phase in ("replace", "close"):
            for capture in (False, True):
                profile, _ = prepared(data, sample, phase, capture)
                lifetime.append({"sample": sample, "phase": phase, "snapshot": capture, "profile": profile})
    require(len(profiles) == 14 and len(lifetime) == 12, "资源对照不完整")
    output.mkdir(parents=True, exist_ok=False)
    write_json(output / "cases.json", {
        "schema": "aline-m6-platform-cases/v1", "plan_only": True, "native_samples": 0,
        "release_accepted": False, "fixture_manifest_sha256": plan["fixture_manifest_sha256"],
        "edit": {"jobs": edit, "profiles": plan["profiles"]},
        "resources": {"performance": perf, "controls": controls, "profiles": profiles,
                      "samples": samples, "lifecycle": lifetime}})
    print("仅计划：366 个编辑、160 个资源性能、6 个结果对照、12 个生命周期进程。未采集。")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixtures", required=True, help="m6-fixtures 目录")
    parser.add_argument("--output-dir", required=True)
    args = parser.parse_args()
    prepare(require_validation_path(args.fixtures), require_validation_path(args.output_dir))
