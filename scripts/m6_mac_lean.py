"""固定开发档；只依赖场景、温度和序号，不看结果选样。"""
from collections import Counter, defaultdict
import json
from pathlib import Path

from check_m6_v05_records import require
from m1_trace_record import sha256
from m6_mac_stop import certain, value
from run_m1_readonly import nearest_rank

LEAN = {"lean-asset28": "asset28", "lean-edit28": "edit28"}
LONG = {"chinese5", "equal4", "plus4"}
DAILY = {"daily32", "daily128"}
NATIVE_LIMIT = 115


def repeats(family, job):
    if family == "asset28":
        return {"control": 20, "render": 3, "early": 2, "settled": 2}[job[1]]
    require(family == "edit28", "未知原矩阵")
    return 6 if job[0] in LONG else 2 if job[0] in DAILY else 1


def select(family, jobs):
    """保留组内前 N，保留组间原交错顺序。强制锁住矩阵规模和投影。"""
    require(len(set(jobs)) == len(jobs) == {"asset28": 160, "edit28": 366}[family],
            "原矩阵不完整或有重复")
    chosen = [job for job in jobs if job[-1] <= repeats(family, job)]
    counts = Counter(job[:-1] for job in chosen)
    require(len(chosen) == {"asset28": 54, "edit28": 43}[family]
            and len(counts) == (8 if family == "asset28" else 24)
            and all([j[-1] for j in jobs if j[:-1] == cell] == list(range(1, total+1))
                    for cell, total in Counter(j[:-1] for j in jobs).items()),
            "开发档顺序或格数不完整")
    return chosen


def plan():
    from m6_mac_capture import BUDGET
    from m6_resource_matrix import CONTROLS, PERFORMANCE, planned
    budget = Path(__file__).with_name("m6_m5_local_budget.json")
    require(sha256(budget) == BUDGET, "预算身份变化")
    keys = dict.fromkeys(tuple(r["cell"].split("/")) for r in json.loads(budget.read_text())["rules"])
    controls = ("budget", "invalid", "equal1", "plus1", "valid-magic-pdf", "valid-magic-zip")
    jobs = [(*k, i) for i in range(1, 21) for k in keys if len(k) == 2]
    edits = select("edit28", jobs + [(k, "cold", 1) for k in controls])
    assets = select("asset28", planned("matrix"))
    cells = Counter("/".join(j[:-1]) for j in edits + assets)
    n = sum(cells.values()) + len(CONTROLS) + 12
    require(len(PERFORMANCE) == 8 and n == NATIVE_LIMIT <= 526 // 4, "超过本机档上限")
    return dict(profile="mac-v28-lean", native_processes=n, full_reference=526,
                controls=len(CONTROLS), lifecycle=12, cells=dict(cells),
                native_started=False, release_accepted=False)


def metric(rule, samples):
    """未满 20 只报观测极值；硬上限一旦超出仍失败。"""
    field, op, limit = rule["field"], rule["op"], rule["limit"]
    require(0 < len(samples) <= 20, "样本数不符")
    worst = min(samples) if op == ">=" else max(samples)
    outside = sum(1 for x in samples if {"<": x >= limit, "<=": x > limit, ">=": x < limit}[op])
    row = dict(n=len(samples), extreme=worst, outside=outside)
    if rule["observe_only"]:
        return dict(row, status="observation_only")
    fail = certain(rule, samples)
    if len(samples) < 20:
        return dict(row, status="over_budget" if fail else "under_tested")
    stat = worst if field == "max" else nearest_rank(samples, int(field[1:]))
    return dict(row, status="over_budget" if fail else "passed", **{field: stat})


def evaluate(rules, families):
    by_cell = defaultdict(list)
    for family, records in families.items():
        require(all(j[-1] <= repeats(family, j) for j, _ in records),
                "超出开发档计划")
        for job, row in records:
            by_cell["/".join(job[:-1])].append(row)
    require({k: len(v) for k, v in by_cell.items()} == plan()["cells"], "启动格与固定开发计划不符")
    result = []
    for rule in rules:
        cell, name = rule["cell"], rule["metric"]
        rows = by_cell[cell]
        require(rows, "预算格缺失：" + cell)
        if name == "busy_minus_idle":
            # 忙臂至多 3 次，不将极值相减当作两组分位差。
            stats = dict(n=len(rows), status="under_tested")
        elif name == "worker_observed":
            observed = [max(r["worker"]["worker_sampled_max_bytes"].values(), default=0) for r in rows]
            stats = metric(rule, observed)
        else:
            stats = metric(rule, [value(r, name, cell.count("/") == 2) for r in rows])
        result.append(dict(rule=rule, **stats))
    counts = Counter(x["status"] for x in result)
    require(len(result) == 191 and counts["observation_only"] == 4, "冻结规则数不符")
    return dict(status="over_budget" if counts["over_budget"] else "under_tested",
                counts=dict(counts), evidence=result)
