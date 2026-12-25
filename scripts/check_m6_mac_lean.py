"""本机轻量档。无参数只列计划；--base 只读复算，不缺样补跑。"""
import argparse
from collections import Counter
import csv
import json
from pathlib import Path
import sys
import os
import shutil
import subprocess

from check_m6_mac_full28 import UNLAUNCHED, headless, lifecycle
from check_m6_v05_records import evidence_file, json_object, require
from m1_trace_record import sha256
import m6_mac_capture as m
from m6_mac_lean import LEAN, NATIVE_LIMIT, evaluate, plan, select
from validation_output import require_validation_path

# 已独立核完的 280 点。只允许从已接收前缀选样；失败尝试有单独的原始目录。
ARCHIVE = {
    "verify-asset28-08/checkpoint.json": "e82a517603a0dd0b5933fae82e1adbf77624bcd9ecf1340e1c7f81cd6e7f16c7",
    "verify-edit28-03/checkpoint.json": "9945c603ad0275ed91105987595dcc1f146d7bdbbea06f3c27e6f8f688d71ba7",
    "batch-admission.jsonl": "6b8750c104b13c53ee0a341c11cc5ee955b7a8d66fcb20bab316aa5890d99b49",
    "life-admission.jsonl": "4fa7e71817788c2cf4bbf7384417061249c4ce881db26f3f289d8b947612284b",
}


def guards(base, name):
    limit = m.load_limit(base)
    result = {}
    for line in evidence_file(base, name + "-admission.jsonl").read_text().splitlines():
        g = json.loads(line)
        key = g["label"] if name == "life" else (g["part"], g["index"])
        require(key not in result and g["every_load"] and g["admission_ns"] > 0 and
                0 <= g["clock_guard_ns"] < 100_000 and g["load"] < limit and
                60 <= g["idle_seconds"] < 1e9, "准入重复或未通过")
        if limit == 8 or name == "life" or g["waited"] or g["index"] % 3 == 0:
            require(g["cpu_idle_percent"] >= 70, "CPU 准入不符")
        result[key] = g
    return result


def witness(directory, group, guard, digest, build=m.FULL_BUILD):
    app = json_object(evidence_file(directory, "launch.json"))
    start = app["spawn_epoch_ns"]
    with evidence_file(directory, "presentation.tsv").open() as stream:
        end = max(int(row["utc_ns"]) for row in csv.DictReader(stream, delimiter="\t"))
    require(app["build_sha256"] == build and guard["clock_ns"] < start < end,
            "构建或执行时间不符")
    return dict(group=group, spawn=start, end=end, identity=digest, run=app["run_id"])


def native_ready(base):
    """无自动抢焦点或重试。初次采集需要显式空闲窗口和独立归档根。"""
    from m6_daily_pair import check_display
    require(sys.platform == "darwin" and shutil.disk_usage(base).free > 52 * 1024**3,
            "只允许本机 Mac 且预留足够空间")
    power = subprocess.check_output(["pmset", "-g", "batt"], text=True, timeout=5)
    mode = check_display(base / "tools")["mode"]
    host = json_object(evidence_file(base, "frozen-host.json"))
    for key, cmd in (("system", ["sw_vers"]), ("chip", ["sysctl", "-n", "machdep.cpu.brand_string"]),
                     ("ram", ["sysctl", "-n", "hw.memsize"]), ("xcode", ["xcodebuild", "-version"]),
                     ("xctrace", ["xcrun", "xctrace", "version"])):
        require(subprocess.check_output(cmd, text=True, timeout=10).strip() == host[key],
                "设备或采集工具变化：" + key)
    require("AC Power" in power and mode["displays"] == host["display"]["displays"]
            and mode["idle_seconds"] >= 300 and os.getloadavg()[0] < m.load_limit(base), "电源、原双屏或空闲未满足")


def identity(base):
    return (m.LEAN_BUILD, 29) if (base / "candidate-v29").exists() else (m.FULL_BUILD, 28)


def collect(base):
    # 显式采集仅接受另备的空白证据根；不向已持有历史的档案追加任何记录。
    require(not any(base.glob("verify-*")) and not any(base.glob("life-*"))
            and not any(base.glob("*-admission.jsonl")), "采集需要独立空目录，不得重测或混用")
    bp, build, *_ = m.batch(base, "controls28")
    require(m.current_build(bp) == build, "候选源码变化")
    headless(base, *identity(base))
    cells = Counter("/".join(job[:-1]) for family in LEAN for job in m.batch(base, family)[-1])
    require(cells == plan()["cells"], "拒绝启动错误的开发计划")
    native_ready(base)
    lifecycle(base, True, unlaunched={})
    for family in ("controls28", *LEAN):
        jobs = m.batch(base, family)[-1]
        m.run(base, family, True, len(jobs), 7200)


def first_height(ops):
    # v26 首次驻留曾为 0；只认 op 23 的第一帧，不能从 op 24 补齐。
    op = ops[23]
    frame = op["scroll"]["frames"][0]
    position = frame["position"]
    require(op["op_index"] == 23 and op["operation"] == "scroll-start"
            and position["frame_id"] == frame["presented_frame"] and position["surface"] == "content"
            and position["visible_top_px"] > 0, "首次驻留没有真实可见首行")
    return position["visible_top_px"]


def read_family(base, key, archive, admissions, chain):
    source = LEAN.get(key, key) if archive else key
    args = m.batch(base, source)
    _, _, _, _, manifest, jobs = args
    actual = LEAN.get(key, key)
    selected = select(source, jobs) if archive and key in LEAN else jobs
    previous = m.REVIEWED[source]
    if archive and key in LEAN:
        checkpoint = "verify-asset28-08" if actual == "asset28" else "verify-edit28-03"
        saved = json_object(evidence_file(base, checkpoint + "/checkpoint.json"))
        require(all(j in jobs[:saved["accepted"]] for j in selected), "所需样本未在已验前缀内")
    else:
        # 无历史的轻量档、先验行为六项都没有重试段。
        require(not previous and {m.segment(base, source, 0)} == set(base.glob(f"verify-{source}-*")),
                "轻量档不得隐藏重试")
    records = []
    for job in selected:
        index = jobs.index(job)
        part = m.segment(base, source, sum(index >= r[0] for r in previous))
        d = m.directory(part, source, job, index)
        require(not part.is_symlink() and not d.parent.is_symlink() and not d.is_symlink()
                and json_object(evidence_file(part, "plan.json")) == manifest, "计划或目录变化")
        guard = admissions[part.name, index]
        require(guard["job"] == list(job), "准入和任务不符")
        row = m.measure(base, source, args, d, job)
        digest = row["trace_digest" if actual == "edit28" else "trace"]
        proof = witness(d, "/".join(job[:-1]), guard, digest, identity(base)[0])
        if identity(base)[1] == 29:
            proof["metal"] = row["environment"]["metal"] if actual == "edit28" else row["env"][3]
        if archive and key in LEAN:
            if actual == "asset28":
                require(saved["rows"][index] == row, "资源记录偏离原检查点")
            else:
                require(saved["run_ids"][index] == row["run_id"], "编辑身份偏离原检查点")
        if actual == "asset28" and job[1] == "control":
            proof["height"] = first_height(json_object(evidence_file(d.parent, "diagnostic.json"))["operations"])
        chain.append(proof)
        records.append((job, row))
    rows = [row for _, row in records]
    projected = m.batch(base, key)[-2]
    summary = m.checkpoint(key, projected, selected, rows, [])
    if not archive or key not in LEAN:
        require(summary == json_object(evidence_file(part, "checkpoint.json")), "复算汇总变化")
    return records


def audit_chain(chain):
    require(len(chain) == NATIVE_LIMIT and all(len({w[k] for w in chain}) == len(chain)
            for k in ("identity", "spawn", "run")), "重复或缺失进程")
    require(all(a["end"] < b["spawn"] for a, b in zip(chain, chain[1:])), "执行乱序或时间窗重叠")
    totals = Counter()
    for w in chain:
        totals[w["group"]] += w["end"] - w["spawn"]
    return dict(chain=m.hash_value(chain), spawn_to_last_render_ns=dict(totals),
                sum_ns=sum(totals.values()), processes=len(chain))


def replay(base):
    archive = (base / "verify-asset28-01").exists()
    build, version = identity(base)
    if archive:
        require(version == 28, "禁止混用归档与 27.3 新采样")
        require(all(sha256(evidence_file(base, k)) == v for k, v in ARCHIVE.items()), "不是锁定的 280 检查点")
    raw = headless(base, *identity(base))
    lives = lifecycle(base, unlaunched=UNLAUNCHED if archive else {})
    lg, ag = guards(base, "life"), guards(base, "batch")
    if not archive:
        require(len(lg) == 12 and len(ag) == NATIVE_LIMIT - 12, "启动数超过上限或有缺项")
    chain = [witness(base / label / "cold", "lifecycle", lg[label], digest, build) for label, digest in lives.items()]
    read_family(base, "controls28", archive, ag, chain)
    groups = {name: read_family(base, key, archive, ag, chain) for key, name in LEAN.items()}
    if version == 29:
        require(len({w["metal"] for w in chain if "metal" in w}) == 1, "跨进程 Metal 显示不符")
    budget = evidence_file(base, "m6_m5_local_budget.json")
    require(sha256(budget) == m.BUDGET, "预算变化")
    heights = [w["height"] for w in chain if "height" in w]
    require(len(heights) == 40, "短列表首帧检查不完整")
    return dict(short_list_first_heights=dict(Counter(heights)), profile="mac-v29-lean-2731" if m.load_limit(base) == 8 else f"mac-v{version}-lean", source="archive-280" if archive else "fresh-lean",
                build=build, budget=m.BUDGET, release_accepted=False,
                headless=raw, lifecycle=len(lives), **audit_chain(chain),
                **evaluate(json_object(budget)["rules"], groups))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path)
    parser.add_argument("--native-lean", action="store_true")
    cmd = parser.parse_args(argv)
    if not cmd.base:
        if cmd.native_lean:
            parser.error("独立采集需要 --base")
        print(json.dumps(plan(), indent=2))
        return 0
    try:
        base = require_validation_path(cmd.base)
        if cmd.native_lean:
            from preflight_m6_mac import assess, host
            check = assess(host())
            if check["mismatches"]:
                print(json.dumps(check, ensure_ascii=False, indent=2))
                return 1
            require(bool(check["lean_extension"]) == (identity(base)[1] == 29), "系统与精简候选不匹配")
            require((check["observed"]["system"] == "26C91") == (m.load_limit(base) == 8),
                    "系统与本机准入规则不匹配")
            collect(base)
        result = replay(base)
    except (OSError, RuntimeError, ValueError, KeyError, TypeError, IndexError, subprocess.SubprocessError) as exc:
        result = dict(status="blocked", reason=str(exc), release_accepted=False)
    print(json.dumps(result, ensure_ascii=False, indent=2))
    # 这是开发回放程序，退出 0 只表示已复算、无确定超线，不能作为正式发布门禁。
    return int(result["status"] != "under_tested")


if __name__ == "__main__":
    sys.exit(main())
