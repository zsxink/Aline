"""本机复验的独立先导及行为对照；只读回放为默认，不进入分位。"""
import argparse
from pathlib import Path
import time

from m6_mac_capture import (asset, batch, current_build, directory, edit, evidence_file,
                            json_object, measure, require, require_validation_path, wait_ready)
from evidence_paths import write_json


def pilot(base, name, family, scope, start, native):
    args = batch(base, family)
    bp, build, host, _, plan, _ = args
    if family == "asset":
        jobs = asset.planned(scope)
    else:
        require(scope == "smoke", "只采编辑先导")
        jobs = edit.schedule(plan, scope)
    require(0 <= start < len(jobs) <= 8 and name.replace("-", "").isalnum(), "先导范围错误")
    root = base / name
    spec = dict(scope=scope, jobs=[list(j) for j in jobs], start=start, build=host["build"])
    if native:
        require(current_build(bp) == build, "锁定构建变化")
        root.mkdir()
        write_json(root / "plan.json", spec)
    require(json_object(evidence_file(root, "plan.json")) == spec, "先导计划发生变化")
    deadline = time.monotonic() + 500
    for i in range(start, len(jobs)):
        job = jobs[i]
        d = directory(root, family, job, i)
        if native:
            wait_ready(base, host["display"]["displays"], deadline, False)
        print(name, i + 1, job, flush=True)
        row = measure(base, family, args, d, job, native, deadline)
        if native:
            write_json(root / f"receipt-{i}.json", row)
        require(json_object(evidence_file(root, f"receipt-{i}.json")) == row, "复算不同")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, type=Path)
    parser.add_argument("--name", required=True)
    parser.add_argument("--family", required=True, choices=("asset", "edit"))
    parser.add_argument("--scope", choices=("smoke", "controls"), required=True)
    parser.add_argument("--start", type=int, default=0)
    parser.add_argument("--native-idle", action="store_true")
    cmd = parser.parse_args()
    pilot(require_validation_path(cmd.base), cmd.name, cmd.family, cmd.scope, cmd.start, cmd.native_idle)
