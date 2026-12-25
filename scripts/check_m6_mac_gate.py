"""M6 V-05 4.2 仅限当前 Mac 的只读判定。输入为原始记录，不接受外部成绩单。"""
import argparse
from collections import Counter
import json
from pathlib import Path

from m6_mac_capture import (BUILD, BUDGET, REVIEWED, asset, batch, checkpoint, edit, evidence_file,
                            hash_value, json_object, measure, evidence_digest, require, require_validation_path, run, segment, sha256)
from draft_m6_mac_budget import edit_rows, resource_rows
from evidence_paths import normalize_record

FIELDS = ("cell", "metric", "field", "op", "limit", "unit")


def classify(rule, evidence):
    if rule is None:
        return "budget_not_frozen"
    if evidence is None:
        return "not_tested"
    if (any(evidence.get(field) != rule[field] for field in FIELDS) or
            rule["observe_only"] != (evidence.get("basis") == "observation-only")):
        return "blocked"
    values = evidence["stats"]
    if values["n"] != 20 or rule["field"] not in values:
        return "blocked"
    value = values[rule["field"]]
    limit = rule["limit"]
    outside = {"<": value >= limit, "<=": value > limit, ">=": value < limit}[rule["op"]]
    if outside != evidence["outside_proposal"]:
        return "blocked"
    if rule["observe_only"]:
        return "observation_only"
    return "over_budget" if outside else "passed"


def compare(rules, measurements):
    index = {(r["cell"], r["metric"]): r for r in measurements}
    require(len(index) == len(measurements), "重复实测指标")
    expected = {(r["cell"], r["metric"]): r for r in rules}
    require(len(expected) == len(rules), "重复预算")
    rows = []
    for key in list(expected) + sorted(index.keys() - expected.keys()):
        rule = expected.get(key)
        value = index.get(key)
        rows.append(dict(rule=rule, measured=value, status=classify(rule, value)))
    counts = Counter(r["status"] for r in rows)
    if any(counts[k] for k in ("budget_not_frozen", "blocked", "not_tested")):
        status = "blocked"
    elif counts["over_budget"]:
        status = "over_budget"
    else:
        status = "passed"
    return dict(status=status, counts=dict(counts), evidence=rows)


def independent(base, assets, edits):
    # 新批次必须发生在现场预检和所有先导完成后；另核实跨组时序与内容指纹。
    host = json_object(evidence_file(base, "frozen-host.json"))
    receipts = [(r["start"], r["end"], r["trace"]) for r in assets]
    receipts.extend((r["spawn_epoch_ns"], max(o.get("display_cutoff_epoch_ns", o["trigger_epoch_ns"]) for o in r["operations"]), r["trace_digest"]) for r in edits)
    log = evidence_file(base, "batch-admission.jsonl")
    guards = [json.loads(line) for line in log.read_text().splitlines()]
    accepted = []
    require(len(guards) == len(receipts) + sum(len(REVIEWED[k]) for k in ("asset", "edit")), "缺失启动记录")
    offset = 0
    for family in ("asset", "edit"):
        plan = batch(base, family)[-1]
        lo = 0
        for n in range(len(REVIEWED[family])+1):
            failed = n < len(REVIEWED[family])
            end = REVIEWED[family][n][0] if failed else len(plan)
            for i in range(lo, end+int(failed)):
                guard = guards[offset]
                offset += 1
                require(guard["index"] == i and guard["part"] == segment(base, family, n).name
                        and guard["job"] == list(plan[i]) and guard["idle_seconds"] >= 60
                        and 0 < guard["clock_guard_ns"] < 100_000, "启动准入记录异常")
                if guard["waited"] or i % 3 == 0:
                    require(guard["cpu_idle_percent"] >= 70 and guard["load"] < 5, "CPU 准入异常")
                if i < end:
                    accepted.append(guard["clock_ns"])
            lo = end
    previous = host["clock_ns"]
    traces = set()
    for guard, (start, end, trace) in zip(accepted, receipts):
        require(previous < guard < start < end and trace not in traces, "批次重叠或复用")
        traces.add(trace)
        previous = end
    prior = []
    for root in [*base.glob("life-*"), *base.glob("asset-*"), *base.glob("edit-pilot*")]:
        for path in sorted(root.rglob("launch.json")):
            stamp = json_object(path)["spawn_epoch_ns"]
            require(stamp < receipts[0][0], "先导/控制与新批次混用")
            prior.append(stamp)
    require(len(prior) >= (8 + 6 + 12 + 7) and len(receipts) == 526, "先导或正式批次数不足")
    return dict(first=receipts[0][0], last=previous, processes=len(receipts),
                excluded_preliminary=len(prior), trace_chain=hash_value(receipts), admission_sha256=sha256(log))


def headless(base, build, version):
    from m6_resource_candidate import IDENTITIES
    return check_headless(base, build, IDENTITIES[version])


def check_headless(base, build, identity):
    engine = json_object(evidence_file(base, "engine/summary.json"))
    require(engine["build_sha256"] == build and len(engine["rows"]) == 17
            and all(row["exit_code"] == 0 for row in engine["rows"])
            and sha256(evidence_file(base, "engine/engine")) == engine["compiler"]["sha256"],
            "编辑行为或构建不符")
    worker = json_object(evidence_file(base, "worker/result.json"))
    require(worker["checks"] == 15 and (worker["commit"], worker["sha256"]) == identity,
            "IPC 对照异常")
    contract = json_object(evidence_file(base, "contract/compile.json"))
    require(sha256(evidence_file(base, "contract/engine")) == contract["sha256"], "资源对照程序变化")
    checks = {"engine": 17, "ipc": 15, "contract_log": sha256(evidence_file(base, "contract/stdout.log"))}
    require(checks["contract_log"] == "a8a9561b8828d86e3aa4d2a17e22c433963dc84ee17485bd236132c4783cb234", "契约原始输出变化")
    return checks


def behavior(base):
    from m6_resource_candidate import inputs, IDENTITIES
    from m6_resource_lifecycle import prepared, check, audit
    from m6_edit_matrix import restore
    digest = IDENTITIES[24][1]
    checks = headless(base, BUILD, 24)
    for scope, name in [("controls", "asset-controls-b"), ("smoke", "asset-smoke")]:
        root = base / name
        args = batch(base, "asset")
        jobs = asset.planned(scope)
        plan = dict(scope=scope, jobs=[list(j) for j in jobs], build=BUILD)
        require(json_object(evidence_file(root, "plan.json")) == plan, "资源对照计划变化")
        saved = json_object(evidence_file(root, "checkpoint.json"))
        count = 3 if scope == "smoke" else 1
        rows = [measure(base, "asset", args, root / f"{name}-{i:03d}" / job[2], job)
                for i, job in enumerate(jobs[:count], 1)]
        require(asset.checkpoint(plan, rows, saved["failures"]) == saved, "资源对照复算不符")
        if scope == "smoke":
            rejected = root / f"{name}-004"
            require(sha256(root / "checkpoint.json") == "5385990b17df327af0754b50c89d0128ab81a29b5be43ddd6e2a83a49aab2f8f"
                    and evidence_digest(rejected) == "33f994e704b4bf9f6ce87efb11a26e0ab28d7e09f13e2f1362aea76672118752",
                    "先导时钟边界拒收指纹变化")
            try:
                measure(base, "asset", args, rejected / "hot", jobs[3])
            except ValueError as error:
                require(str(error) == "显示超出考虑时钟误差的操作边界", "先导拒收原因变化")
            else:
                raise ValueError("先导拒收不能复现")
            for i in range(count, len(jobs)):
                residue = base / ("asset-smoke-b" if i < 5 else "asset-smoke-c")
                d = residue / f"{residue.name}-{i+1:03d}" / jobs[i][2]
                row = measure(base, "asset", args, d, jobs[i])
                require(row == json_object(evidence_file(residue, f"receipt-{i}.json")), "先导补采不符")
                rows.append(row)
        else:
            require(sha256(root / "checkpoint.json") == "5a41cad3a331ac8979742e0d3dc5b1af674cf3cb75b23c8d335ced381ce3919c"
                    and evidence_digest(root / "asset-controls-b-002") == "2045a14f91bb39ba65437ac72e0a2c61c5dd1b67b2c62102560187ee264b3b8c",
                    "先导键鼠中断指纹变化")
            for i in range(count, len(jobs)):
                residue = base / ("asset-controls-c" if i == 1 else "asset-controls-d")
                d = residue / f"{residue.name}-{i+1:03d}" / jobs[i][2]
                row = measure(base, "asset", args, d, jobs[i])
                require(row == json_object(evidence_file(residue, f"receipt-{i}.json")), "对照补采不符")
                rows.append(row)
        require(asset.checkpoint(plan, rows, [])["complete"],
                "资源先导或对照不足")
        checks[name] = [{"sample": r["sample"], "result": r["outcome"], "trace": r["trace"]} for r in rows]
    bp, build, _, _, plan, _ = batch(base, "edit")
    jobs = edit.schedule(plan, "smoke")
    plan.update(scope="smoke", jobs=[list(j) for j in jobs])
    root = base / "edit-pilot"
    require(json_object(evidence_file(root, "plan.json")) == plan, "编辑先导计划变化")
    rows = restore(root, plan, "smoke", jobs, bp, build)
    require(len(rows) == len(jobs) == 7, "编辑先导未完成")
    checks["edit-pilot"] = [r["trace_digest"] for r in rows.values()]
    for sample in ("multi-image-pressure", "scaled-formula", "heavy-mermaid"):
        raw, assets = inputs(base / "fixtures", sample)
        for phase in ("replace", "close"):
            for capture in (False, True):
                label = f"life-{sample}-{phase}-" + ("snapshot" if capture else "direct")
                if label == "life-multi-image-pressure-close-direct":
                    label += "-b"
                d = base / label / "cold"
                profile, other = prepared(raw, sample, phase, capture)
                result = check(d, profile, raw, other, assets, phase, capture, digest)
                result.update(id=label, sample=sample, phase=phase)
                audit(d, result, capture, False)
                require(result == json_object(evidence_file(d, "lifecycle.json")), "生命周期对照不符")
                checks[label] = result["events_sha256"]
    return checks


def family_result(base, family):
    rows = run(base, family)
    _, _, _, _, plan, jobs = batch(base, family)
    summary = checkpoint(family, plan, jobs, rows, [])
    from collections import defaultdict
    from contextlib import redirect_stdout
    from io import StringIO
    from summarize_edit_v21 import audit_cell
    from summarize_asset_v21 import ranks
    groups = defaultdict(list)
    details = {}
    for index, (job, row) in enumerate(zip(jobs, rows)):
        if family in ("edit", "edit28"):
            groups["/".join(job[:2])].append(row)
        else:
            part = segment(base, family, sum(index >= record[0] for record in REVIEWED[family]))
            raw = json_object(evidence_file(part, f"{part.name}-{index+1:03d}/diagnostic.json"))
            require(raw["pid"] == row["pid"], "原始记录 PID 变化")
            operation, = [o for o in raw["operations"] if o["operation"] == "input"]
            commit, = [o for o in raw["operations"] if o["operation"] == "commit"]
            stages = row["stage_relative_ns"]
            engine = "decode" if job[0].startswith("multi-image") else "render"
            start, end = stages[engine+"-start"], stages[engine+"-ok"]
            groups["/".join(job[:3])].append(dict(
                edit_present_ns=operation["display_epoch_ns"]-operation["trigger_epoch_ns"],
                engine_ns=operation["stage_duration_ns"], block_ns=commit["stage_duration_ns"],
                resource_present_ns=row["resource_present_ns"], execution_ns=end-start,
                request_to_start_ns=start, end_to_adopt_ns=stages["adopt"]-end,
                adopt_to_display_ns=row["resource_present_ns"]-stages["adopt"],
                stall=raw["main_thread_stall"]["duration_ns"], app_bytes=raw["app_rss"]["peak_rss_bytes"],
                worker_sampled_max_bytes=max(row["worker"]["worker_sampled_max_bytes"].values(), default=0)))
    require(groups.keys() == summary["cells"].keys(), "样本格不符")
    for label, values in groups.items():
        cell = summary["cells"][label]
        if family in ("edit", "edit28"):
            with redirect_stdout(StringIO()):
                audit_cell(label, cell, values)
        else:
            details[label] = {k: ranks([v[k] for v in values]) for k in values[0]}
            require(all(details[label][k] == cell[k] for k in details[label].keys() & cell.keys()), "资源统计不符")
    folder = segment(base, family, len(REVIEWED[family]))
    return rows, dict(cells=summary["cells"], audited_segments=details, accepted=summary["accepted"],
                      plan_sha256=sha256(folder / "plan.json"), final_sha256=sha256(folder / "checkpoint.json"),
                      reviewed=REVIEWED[family])


def local_gate(base):
    registry = evidence_file(base, "m6_m5_local_budget.json")
    require(sha256(registry) == BUDGET, "冻结预算指纹不符")
    budget = json_object(registry)
    require(budget["frozen"] and budget["scope"] == "local-mac-only", "本机预算未冻结")
    checks = behavior(base)
    assets, resource = family_result(base, "asset")
    edits, editor = family_result(base, "edit")
    proof = independent(base, assets, edits)
    rows = [*edit_rows(editor["cells"]), *resource_rows(resource["cells"])]
    comparison = compare(budget["rules"], rows)
    require(len(rows) == 191 and comparison["counts"].get("observation_only") == 4, "范围不符")
    return dict(version=budget["version"], budget=BUDGET, build=BUILD, independent=proof,
                behavior=checks, resource=resource, edit=editor, **comparison)


def evaluate(base):
    result = {"schema": "aline-v05-local-mac-4.2/v1", "v1_release": "blocked",
              "required_platforms": {"windows": "not_tested", "linux": "not_tested"},
              "other_platform_budget": "budget_not_frozen"}
    if not (base / "m6_m5_local_budget.json").exists():
        return dict(result, status="budget_not_frozen")
    if not (base / "verify-asset-01").exists() or not (base / "verify-edit-01").exists():
        return dict(result, status="not_tested")
    try:
        return dict(result, **local_gate(base))
    except (ValueError, OSError, KeyError, TypeError, IndexError) as error:
        return dict(result, status="blocked", reason=str(error))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, type=Path)
    report = evaluate(require_validation_path(parser.parse_args().base))
    print(json.dumps(normalize_record(report), ensure_ascii=False, indent=2))
    raise SystemExit({"passed": 0, "over_budget": 2}.get(report["status"], 1))
