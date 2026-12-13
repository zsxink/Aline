"""只在完整样本落盘后，按 20 次固定最近秩的最乐观界限判断能否继续。"""
from collections import defaultdict

from check_m6_v05_records import require


def certain(rule, values):
    if rule["observe_only"] or not values:
        return False
    require(len(values) <= 20, "超过冻结样本数")
    limit = rule["limit"]
    key = rule["field"], rule["op"]
    if key == ("max", "<"):
        return max(values) >= limit
    if key == ("max", "<="):
        return max(values) > limit
    if key == ("p95", "<="):
        return sum(v > limit for v in values) >= 2
    if key == ("p50", ">="):
        return sum(v < limit for v in values) >= 10
    raise ValueError("未登记的提前停止判据")


def difference(busy, idle, limit):
    # 忙臂其余全取最小，空闲臂其余全取最大，仍不可能过线才停。
    return len(busy) >= 2 and len(idle) >= 19 and sorted(busy)[-2] - sorted(idle)[18] > limit


def value(row, metric, resource):
    if resource:
        return row[{"busy": "stall", "app": "app_bytes", "edit": "edit_present_ns",
                    "request": "resource_present_ns"}[metric]]
    if metric == "busy":
        return row["main_thread_stall"]["duration_ns"]
    if metric == "app":
        return row["app_rss"]["peak_rss_bytes"]
    label, suffix = metric.split("/")
    i, name = label.split(":")
    operation = row["operations"][int(i)]
    require(operation["operation"] == name, "冻结操作次序改变")
    if suffix in ("processing", "seal"):
        return operation["stage_duration_ns"]
    if suffix == "present":
        return operation["present_ns"]
    if suffix == "interval":
        return max(operation["scroll"]["intervals_ns"])
    require(suffix == "fps", "未登记操作")
    return operation["scroll"]["effective_fps"]


def decisive(budget, family, jobs, rows):
    resource = family == "asset28"
    groups = defaultdict(list)
    for job, row in zip(jobs, rows):
        groups["/".join(job[:3 if resource else 2])].append(row)
    outside = []
    for rule in budget["rules"]:
        cell, name = rule["cell"], rule["metric"]
        if cell not in groups or rule["observe_only"]:
            continue
        if name == "busy_minus_idle":
            idle = cell.replace("/early/", "/settled/").replace("/render/", "/control/")
            over = difference([r["edit_present_ns"] for r in groups[cell]],
                              [r["edit_present_ns"] for r in groups[idle]], rule["limit"])
        else:
            over = certain(rule, [value(r, name, resource) for r in groups[cell]])
        if over:
            outside.append((cell, name))
    return outside
