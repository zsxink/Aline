"""仅复核 v27 两个空闲格；不是任务 4.2 全量判定或 V1 放行。"""
import argparse
import json
from pathlib import Path

from check_m6_mac_gate import compare, family_result
from draft_m6_mac_budget import resource_rows
from m6_mac_capture import (FOCUS_BUILD, BUDGET, evidence_file, focus_jobs,
                            json_object, require, require_validation_path, sha256)


def evaluate_focus(base):
    registry = evidence_file(base, "m6_m5_local_budget.json")
    require(sha256(registry) == BUDGET, "预算变化")
    budget = json_object(registry)
    require(budget["frozen"] and budget["scope"] == "local-mac-only", "本机预算未冻结")
    rows, result = family_result(base, "focus")
    keys = {"/".join(job[:3]) for job in focus_jobs()}
    require(len(rows) == 40 and keys == result["cells"].keys(), "定向复验不完整")
    rules = [r for r in budget["rules"] if r["cell"] in keys]
    measurements = list(resource_rows(result["cells"]))
    require(len(rules) == len(measurements) == 10 and sum(r["observe_only"] for r in rules) == 2,
            "定向规则不完整")
    return dict(scope="v27-control-only", budget=BUDGET, build=FOCUS_BUILD,
                full_gate=False, release_accepted=False, resource=result, **compare(rules, measurements))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, type=Path)
    args = parser.parse_args()
    report = evaluate_focus(require_validation_path(args.base))
    print(json.dumps(report, ensure_ascii=False, indent=2))
    if report["status"] != "passed":
        raise SystemExit(1)
