"""4.2 本机开发预检。默认仅读设备，显式指定构建才执行无窗口对照。"""
import argparse
import json
import platform
import re
import shutil
import subprocess
import sys
from pathlib import Path

from check_m6_v05_records import json_object, require
from check_m6_mac_gate import check_headless
from evidence_paths import normalize_record, write_json
from generate_m1_fixtures import generate
from generate_m6_v05_fixtures import scenarios
from m1_trace_record import sha256
from m6_edit_matrix_engine import current_build, execute
from m6_edit_matrix_plan import matrix_plan
from m6_edit_matrix_rollup import schedule
from m6_mac_capture import BUDGET, EDIT_PLAN_SHA256
from m6_resource_contract import check_contract
from m6_resource_worker import check_worker
from validation_output import ROOT, require_validation_path


def host():
    def read(*command):
        return subprocess.check_output(command, text=True, timeout=20).strip()

    require(sys.platform == "darwin", "仅支持 macOS")
    displays = json.loads(read("swift", ROOT / "scripts/m6_display_mode.swift"))["displays"]
    return dict(chip=read("sysctl", "-n", "machdep.cpu.brand_string"),
                ram=int(read("sysctl", "-n", "hw.memsize")), arch=platform.machine(),
                system=read("sw_vers", "-buildVersion"), version=read("sw_vers", "-productVersion"),
                languages=read("defaults", "read", "-g", "AppleLanguages"),
                xctrace=read("xcrun", "xctrace", "version"), displays=displays)


def assess(actual):
    budget = ROOT / "scripts/m6_m5_local_budget.json"
    require(sha256(budget) == BUDGET, "本机冻结规则变化")
    rules = json_object(budget)
    require(rules["frozen"] and rules["scope"] == "local-mac-only", "本机预算未冻结")
    expected = dict(chip="Apple M5", ram=32 * 1024**3, arch="arm64")
    mismatches = [key for key, value in expected.items() if actual[key] != value]
    # 仅本机精简档沿用冻结预算；其他构建号须单独确认。
    local = (actual["system"], actual.get("version")) in {("26C62", "27.3"), ("26C91", "27.3.1")}
    if actual["system"] != "26B131" and not local:
        mismatches.append("system")
    if not re.match(r'xctrace version 27\.2(?:\s|$)', actual["xctrace"]):
        mismatches.append("xctrace")
    if not re.match(r'\(\s*"?zh-Hans(?:-|["\s,])', actual["languages"]):
        mismatches.append("languages")
    if not any(d["is_main"] and (d["width"], d["height"], d["pixel_width"],
               d["pixel_height"], d["refresh_hz"]) == (1512, 982, 3024, 1964, 120)
               for d in actual["displays"]):
        mismatches.append("display")
    return dict(status="blocked" if mismatches else "preflight_only", mismatches=mismatches,
                expected=rules["platform"], observed=actual, budget=BUDGET,
                lean_extension=f"{actual['version']} ({actual['system']})" if local else None,
                native_started=False, release_accepted=False)


def prepare(bp, output):
    """从干净源码的 Release 收据重建对照，独立于历史候选的原生记录。"""
    build = current_build(bp)
    identity = sha256(bp)
    output.mkdir(parents=True, exist_ok=False)
    generated = output / "fixtures-generated"
    generate(generated)
    fixtures = output / "m6-fixtures"
    manifest = fixtures / "scenarios.json"
    write_json(manifest, scenarios(generated / "expected.json", fixtures))
    _, plan = matrix_plan(manifest)
    plan.update(scope="matrix", jobs=[list(j) for j in schedule(plan, "matrix")])
    (output / "edit-plan").mkdir()
    recorded = output / "edit-plan/plan.json"
    write_json(recorded, plan)
    require(sha256(recorded) == EDIT_PLAN_SHA256,
            "编辑计划与冻结矩阵不一致")
    shutil.copyfile(ROOT / "scripts/m6_m5_local_budget.json", output / "m6_m5_local_budget.json")
    execute(argparse.Namespace(fixtures=manifest, build=bp, output_dir=output / "engine"))
    check_worker(bp, build, output / "worker")
    check_contract(fixtures, output / "contract", build)
    require(current_build(bp) == build and sha256(bp) == identity, "检查期间构建变化")
    binary = build["binary"]["sha256"]
    checks = check_headless(output, identity, (build["commit"], binary))
    return dict(commit=build["commit"], build=identity, binary=binary, measurement=False, **checks)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", type=Path)
    parser.add_argument("--output-dir", type=Path)
    args = parser.parse_args(argv)
    if bool(args.build) != bool(args.output_dir):
        parser.error("--build 和 --output-dir 必须一起提供")
    try:
        report = assess(host())
        if args.build:
            output = require_validation_path(args.output_dir)
            bp = require_validation_path(args.build)
            report["headless"] = prepare(bp, output)
            write_json(output / "preflight.json", report)
    except (ValueError, KeyError, OSError, TypeError, subprocess.SubprocessError) as error:
        report = dict(status="blocked", reason=str(error), native_started=False, release_accepted=False)
    print(json.dumps(normalize_record(report), ensure_ascii=False, indent=2))
    return int(report["status"] == "blocked")


if __name__ == "__main__":
    sys.exit(main())
