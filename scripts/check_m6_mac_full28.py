"""v28 本机全新独立矩阵。默认离线；仅显式 --native-life 会启动切换和关闭对照。"""
import argparse
from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
import sys
import time

import m6_mac_capture as m
# 候选原工作树不改源码；其余两个适配器也从同一个证据目录加载。
sys.path.insert(0, str(Path(__file__).resolve().parent))
import m6_resource_lifecycle as life
from check_m6_mac_gate import compare, family_result, headless
from draft_m6_mac_budget import edit_rows, resource_rows
from m6_mac_capture import (BUDGET, FULL_BUILD, FULL, REVIEWED, batch, current_build,
                            evidence_file, json_object, require, segment, sha256)


# 首次准入后、启动前用户恢复操作。目录只含夹具、脚本，无进程或 gate。
UNLAUNCHED = {
    "life-heavy-mermaid-replace-snapshot": "255b07de554672a607131dc52f2f355ab41abee5a9f99fa1b925fbac42ed7e71",
}


def lifecycle(base, native=False, *, unlaunched=UNLAUNCHED):
    for name, digest in unlaunched.items():
        root = base / name
        require(root.is_dir() and not root.is_symlink() and m.evidence_digest(root) == digest
                and not (root / "cold/launch.json").exists(), "未启动的原始目录变化")
    bp, build, host, *_ = batch(base, "controls28")
    deadline = time.monotonic() + 540
    if native:
        require(current_build(bp) == build, "生命周期构建变化")
    checks = {}
    for sample in ("multi-image-pressure", "scaled-formula", "heavy-mermaid"):
        for phase in ("replace", "close"):
            for capture in (False, True):
                label = f"life-{sample}-{phase}-" + ("snapshot" if capture else "direct")
                if label in unlaunched:
                    label += "-b"
                root = base / label
                d = root / "cold"
                args = argparse.Namespace(base=base, sample=sample, phase=phase, name=label,
                                          capture_original=capture, version=29 if host["build"] == m.LEAN_BUILD else 28,
                                          native_idle=False)
                require(not root.is_symlink() and not d.is_symlink(), "生命周期目录不得为链接")
                if native and not root.exists():
                    guard = m.wait_ready(base, host["display"]["displays"], deadline, True, every_load=True)
                    guard.update(label=label)
                    with (base / "life-admission.jsonl").open("a") as f:
                        f.write(json.dumps(guard) + "\n")
                    print("start", label, flush=True)
                    args.native_idle = True
                    life.run(args)
                    args.native_idle = False
                with redirect_stdout(StringIO()):
                    life.run(args)
                result = json_object(evidence_file(d, "lifecycle.json"))
                checks[label] = result["events_sha256"]
    require(len(checks) == 12 and set(base.glob("life-*/cold")) ==
            {base / name / "cold" for name in [*checks, *unlaunched]}, "存在额外或缺少的生命周期尝试")
    return checks


def preliminary(base):
    checks = headless(base, FULL_BUILD, 28)
    checks["lifecycle"] = lifecycle(base)
    for family, n in zip(FULL[:3], (6, 8, 7)):
        rows = m.run(base, family)
        require(len(rows) == n, "先导不完整")
        checks[family] = [r["trace_digest" if family == "pilot28" else "trace"] for r in rows]
    return checks


def admissions(base):
    host = json_object(evidence_file(base, "frozen-host.json"))
    log = evidence_file(base, "batch-admission.jsonl")
    guards = [json.loads(line) for line in log.read_text().splitlines()]
    launches = []
    waited = []
    index = 0
    for family in FULL:
        jobs = batch(base, family)[-1]
        start = 0
        for n in range(len(REVIEWED[family]) + 1):
            failed = n < len(REVIEWED[family])
            end = REVIEWED[family][n][0] if failed else len(jobs)
            part = segment(base, family, n)
            for i in range(start, end + int(failed)):
                guard = guards[index]
                index += 1
                require(guard["index"] == i and guard["part"] == part.name
                        and guard["job"] == list(jobs[i]) and guard["every_load"] is True
                        and 0 <= guard["clock_guard_ns"] < 100_000 and guard["idle_seconds"] >= 60
                        and guard["load"] < 5 and guard["admission_ns"] > 0, "采集准入不符")
                if guard["waited"] or i % 3 == 0:
                    require(guard["cpu_idle_percent"] >= 70, "CPU 准入不符")
                if guard["waited"]:
                    waited.append(guard["admission_ns"])
                if i < end:
                    d = m.directory(part, family, jobs[i], i)
                    launch = json_object(evidence_file(d, "launch.json"))
                    require(host["clock_ns"] < guard["clock_ns"] < launch["spawn_epoch_ns"], "启动顺序失配")
                    launches.append((guard["clock_ns"], launch["spawn_epoch_ns"]))
            start = end
    require(index == len(guards) and len(launches) == 547, "先导、正式或拒收的准入条目数不符")
    life_log = evidence_file(base, "life-admission.jsonl")
    life_guards = [json.loads(line) for line in life_log.read_text().splitlines()]
    require(len(life_guards) == len({g["label"] for g in life_guards}) == 12 + len(UNLAUNCHED), "生命周期准入数不符")
    for guard in life_guards:
        require(guard["every_load"] and guard["load"] < 5 and guard["cpu_idle_percent"] >= 70
                and guard["idle_seconds"] >= 60 and guard["clock_guard_ns"] < 100_000,
                "生命周期准入不符")
        if guard["label"] in UNLAUNCHED:
            continue
        launch = json_object(evidence_file(base, guard["label"] + "/cold/launch.json"))
        require(host["clock_ns"] < guard["clock_ns"] < launch["spawn_epoch_ns"] < launches[21][0],
                "生命周期混入正式样本")
        if guard["waited"]:
            waited.append(guard["admission_ns"])
    return launches, dict(guard_sha256=sha256(log), lifecycle_guard_sha256=sha256(life_log),
                          wait_count=len(waited), waiting_admission_ns=sum(waited),
                          admission_ns=sum(g["admission_ns"] for g in guards + life_guards))


def full(base):
    checks = preliminary(base)
    assets, resource = family_result(base, "asset28")
    edits, editor = family_result(base, "edit28")
    launches, timing = admissions(base)
    receipts = [(r["start"], r["end"], r["trace"]) for r in assets]
    receipts.extend((r["spawn_epoch_ns"], max(o.get("display_cutoff_epoch_ns", o["trigger_epoch_ns"])
                    for o in r["operations"]), r["trace_digest"]) for r in edits)
    traces = {x for family in FULL[:3] for x in checks[family]}
    require(len(traces) == 21 and len(receipts) == 526, "正式或先导样本数不足")
    previous = launches[20][1]
    for (guard, spawn), (start, end, trace) in zip(launches[21:], receipts):
        require(previous < guard < spawn == start < end and trace not in traces, "复用或批次重叠")
        traces.add(trace)
        previous = end
    registry = evidence_file(base, "m6_m5_local_budget.json")
    budget = json_object(registry)
    require(sha256(registry) == BUDGET and budget["frozen"] and budget["scope"] == "local-mac-only",
            "预算未冻结或发生变化")
    measurements = [*resource_rows(resource["cells"]), *edit_rows(editor["cells"])]
    result = compare(budget["rules"], measurements)
    require(len(measurements) == 191 and result["counts"].get("observation_only") == 4, "规则数不符")
    return dict(schema="aline-local-v28/v1", v1_release="blocked", other_platforms="not_tested",
                other_platform_budget="budget_not_frozen", budget=BUDGET, build=FULL_BUILD,
                preliminary=checks, resource=resource, edit=editor, timing=timing,
                chain=m.hash_value(receipts), **result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--native-life", action="store_true")
    mode.add_argument("--preliminary", action="store_true")
    mode.add_argument("--preflight", action="store_true")
    cmd = parser.parse_args()
    base = m.require_validation_path(cmd.base)
    if cmd.native_life:
        print(json.dumps(lifecycle(base, True)))
    elif cmd.preflight:
        for family in FULL:
            bp, build, _, _, plan, jobs = batch(base, family)
            require(current_build(bp) == build, "源码或构建不符")
            print(family, len(jobs), m.hash_value(plan))
        print(headless(base, FULL_BUILD, 28))
    elif cmd.preliminary:
        print(json.dumps(preliminary(base), indent=2))
    else:
        try:
            report = full(base)
        except (OSError, KeyError, TypeError, IndexError, ValueError, RuntimeError) as exc:
            missing = not (base / "m6_m5_local_budget.json").is_file()
            untested = not segment(base, "asset28", 0).exists() and not segment(base, "edit28", 0).exists()
            report = dict(status="budget_not_frozen" if missing else "not_tested" if untested else "blocked",
                          reason=str(exc), v1_release="blocked")
        print(json.dumps(report, ensure_ascii=False, indent=2))
        if report["status"] != "passed":
            raise SystemExit(1)
