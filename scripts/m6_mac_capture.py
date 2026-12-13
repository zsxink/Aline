"""4.2 本机独立复采。只读回放默认；显式空闲采集才会启动测试窗。
版本、计划、预算不随重试改变。每段无损保留；未复核拒收一律阻塞。
"""
from m6_resource_candidate import candidate, one

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import time

from check_m6_v05_records import evidence_file, json_object, require
from evidence_paths import normalize_record, write_json
from m1_trace_record import sha256
from m6_daily_pair import check_display, collect
from m6_resource_baseline import clock_bounds
from m6_edit_matrix import current_build, matrix_plan, save_checkpoint, trial_dir
import m6_edit_matrix_rollup as edit
import m6_resource_matrix as asset
from validation_output import require_validation_path

BUDGET = "e13dd2046bad26fb977b750ac291c048a86586ef318a0ecb21b05b9ed5013bba"
BUILD = "9fa6522f47aae079ed29ae6a1d0d6b34428e9fcf7d706d6843f5c6b62b801311"
# 只接纳逐条复核过的取证失败，不能跳过真实超限或产品失败。
REVIEWED = {
    "asset": [
        [17,"空窗口没有同进程 Metal 提交","5b4c897f95957ee6afe9175dcb816b36c8d292f2387fe9474f38f3ff5d79d31a","d7f5b11196e851f57a38806c153d5e5d16857f0d96f2839255659b710b8660f5"],
        [19,"提交早于应用渲染、乱序或越过操作屏障","a08b970769a36b9bce7b56580b8b5ed3cf0379d6b4a36dc34d2adc6cbe55a812","e31a9222133500db0776f2d7f5c20f50797d1aadeef07df513e5e706caaa18ee"],
        [25,"空窗口没有同进程 Metal 提交","d99c7ea045ef280dc9ffbcd5e50cfb162f129e8c1549fc45f31f085b6b28acca","10053eed0a64036369ee3c89845f687b765f5ed7bb67ebf834a26a5004c1f74d"],
        [26,"帧 46 没有唯一真实 Metal 显示区间","6d5a33115bca898cc680eca4af66622e5242737075116b04d4d713853e3d212a","da7e9e301e135d76210549e1d7514954a2be83f69378855dd8a36fa6bf08ed5e"],
        [63,"空窗口对照越界、延迟不符或与工作负载重叠","3ae14a32c179a380737ddff29af86e2b528e7bc223960ff2aea13eeede209885","513113446cd44a7a243d499c9f73f893f77709ec6b2d6eb5f563a018042e47a9"],
    ],
    "edit": [

    ],
}


def hash_value(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def batch(base, family):
    bp, build = candidate(base, 24)
    snapshot = evidence_file(base, "frozen-host.json")
    require(sha256(snapshot) == "05cfea4ad62d9b5edc0eda4f7466ee04754d982827bf4642063bc723d30f3061",
            "本次登记的实机或显示条件变化")
    host = json_object(snapshot)
    require(sha256(bp) == host["build"] == BUILD
            and sha256(evidence_file(base, "m6_m5_local_budget.json")) == BUDGET, "候选或预算变化")
    paths, plan = matrix_plan(evidence_file(base, "m6-fixtures/scenarios.json"))
    jobs = edit.schedule(plan, "matrix")
    plan.update(scope="matrix", jobs=[list(j) for j in jobs])
    recorded = evidence_file(base, "edit-plan/plan.json")
    require(sha256(recorded) == "a4ad793d58accc6adf40ce08919954df6b48b444492c32bc9a3d770edf6dbf3e"
            and plan == json_object(recorded) and len(jobs) == 366,
            "编辑计划变化")
    plan["build_sha256"] = BUILD
    if family == "asset":
        jobs = asset.planned("matrix")
        require(len(jobs) == 160, "资源计划变化")
        plan = dict(scope="matrix", build=BUILD, jobs=[list(j) for j in jobs])
    require(family in REVIEWED, "未知批次")
    return bp, build, host, paths, plan, jobs


def wait_ready(base, expected, deadline, sample_cpu):
    """每次开窗前都核实桌面和显示；每组三个进程另查 CPU，等待不剔除任何实测。"""
    tools = base / "tools"
    passes = 0
    waiting = False
    while True:
        require(time.monotonic() + 80 < deadline and shutil.disk_usage(base).free > 12 * 1024**3,
                "剩余时间或磁盘不足，原地保留检查点")
        mode = json.loads(subprocess.check_output([tools / "mode"], timeout=5))
        require(mode["displays"] == expected, "显示拓扑改变")
        first = clock_bounds()
        cpu = None
        if sample_cpu or waiting:
            raw = subprocess.check_output(["top", "-l", "2", "-s", "1", "-n", "0"], text=True, timeout=12)
            cpu = float(re.findall(r"([\d.]+)% idle", raw)[-1])
        else:
            time.sleep(1)
        # 仅作启动准入，未改变采集本身的时钟、时延或 1 ms 拒收线。
        stamps = first + clock_bounds()
        drift = max(stamps) - min(stamps)
        load = os.getloadavg()[0]
        ok = drift < 100_000 and 60 <= mode["idle_seconds"] < 1e9 and (cpu is None or (cpu >= 70 and load < 5))
        if ok:
            passes += 1
            if not waiting or passes >= 3:
                require("AC Power" in subprocess.check_output(["pmset", "-g", "batt"], text=True, timeout=6),
                        "供电变化")
                active = check_display(tools)["mode"]
                require(active["displays"] == expected and active["idle_seconds"] >= 60, "启动前条件变化")
                return dict(clock_ns=time.time_ns(), idle_seconds=active["idle_seconds"],
                            load=load, cpu_idle_percent=cpu, waited=waiting, clock_guard_ns=drift)
        else:
            passes = 0
            if not waiting:
                print("等待键鼠、CPU 空闲，未启动下一进程", flush=True)
            waiting = True
        time.sleep(9)


def segment(base, family, index):
    return base / f"verify-{family}-{index + 1:02d}"


def directory(root, family, job, index):
    if family == "asset":
        return root / f"{root.name}-{index + 1:03d}" / job[2]
    return trial_dir(root, job)


def checkpoint(family, plan, jobs, rows, errors):
    if family == "asset":
        return asset.checkpoint(plan, rows, errors)
    return edit.checkpoint(plan, "matrix", jobs, dict(zip(jobs, rows)), errors, BUILD)


def measure(base, family, args, d, job, native=False, deadline=None):
    bp, build, host, paths, plan, _ = args
    tools = base / "tools"
    if family == "asset":
        row = one(base, d.parent, 24, *job[:3], tools=tools if native else None, deadline=deadline)
        screen, width, height, display = row["env"]
        env = dict(display=screen, viewport=[width, height], metal=display)
    else:
        key, kind, _ = job
        profile = plan["profiles"][key]
        if native:
            fixture = paths[profile["sample"]]
            require(sha256(fixture) == profile["fixture_sha256"], "编辑夹具变化")
            d.parent.mkdir()
            collect(fixture.read_bytes(), profile, kind, d, tools, bp, build, False, until=deadline)
        row = edit.recompute(d, profile, kind, bp, build)
        env = row["environment"]
        if native:
            write_json(d / "diagnostic.json", row)
        else:
            require(row == json_object(evidence_file(d, "diagnostic.json")), "编辑原始与复算不同")
    require(env == host["target"] and all(
        json_object(evidence_file(d, f"display-{step}.json"))["mode"]["displays"] == host["display"]["displays"]
        for step in ("before", "active", "after")), "目标屏幕、模式或视口变化")
    return row


def evidence_digest(root):
    records = []
    for path in sorted(root.rglob("*")):
        require(not path.is_symlink(), "拒收证据含链接")
        if path.is_file():
            records.append((path.relative_to(root).as_posix(), sha256(path)))
    return hash_value(records)


def recover(base, family, args):
    _, _, _, _, plan, jobs = args
    rows = []
    receipt = REVIEWED[family]
    root = segment(base, family, len(receipt))
    count = len(receipt) + int(root.exists())
    require(set(base.glob(f"verify-{family}-*")) == {segment(base, family, n) for n in range(count)},
            "存在未登记分段或缺项")
    for n in range(count):
        part = segment(base, family, n)
        require(not part.is_symlink() and json_object(evidence_file(part, "plan.json")) == plan, "计划不符")
        saved = evidence_file(part, "checkpoint.json")
        data = json_object(saved)
        end = data["accepted"]
        failed = n < len(receipt)
        require(type(end) is int and len(rows) <= end <= len(jobs)-int(failed)
                and len(data["failures"]) == int(failed), "检查点无效或有待复核拒收")
        expected = {directory(part, family, jobs[i], i).parent.name for i in range(len(rows), end + int(failed))}
        require({p.name for p in part.iterdir()} == {"plan.json", "checkpoint.json"} | expected, "未登记尝试")
        for i in range(len(rows), end):
            d = directory(part, family, jobs[i], i)
            require(not d.parent.is_symlink() and not d.is_symlink(), "样本不可为链接")
            rows.append(measure(base, family, args, d, jobs[i]))
        if failed:
            index, reason, check_hash, rejected_hash = receipt[n]
            d = directory(part, family, jobs[end], end)
            failure, = data["failures"]
            require(index == end and sha256(saved) == check_hash and not d.parent.is_symlink()
                    and evidence_digest(d.parent) == rejected_hash and failure["job"] == list(jobs[end])
                    and failure["reason"] == reason, "拒收原因或指纹变化")
            try:
                measure(base, family, args, d, jobs[end])
            except (ValueError, FileNotFoundError) as error:
                require(str(error) == reason, "复算未重现拒收")
            else:
                raise ValueError("原拒收改判，需重新审阅")
        require(data == checkpoint(family, plan, jobs, rows, data["failures"]), "独立复算不符")
    return root, rows


def run(base, family, native=False, launches=0, seconds=0):
    args = batch(base, family)
    bp, build, host, _, plan, jobs = args
    root, rows = recover(base, family, args)
    if not native:
        require(not launches and not seconds and len(rows) == len(jobs), "离线重放须完整")
        return rows
    require(0 < launches <= len(jobs) and 90 <= seconds <= 14400, "须限制最大运行时间和次数")
    require(not root.is_symlink() and current_build(bp) == build, "构建或目录变化")
    if not root.exists():
        root.mkdir()
        write_json(root / "plan.json", plan)
        save_checkpoint(root, checkpoint(family, plan, jobs, rows, []))
    deadline = time.monotonic() + seconds
    for i in range(len(rows), min(len(rows) + launches, len(jobs))):
        job = jobs[i]
        guard = wait_ready(base, host["display"]["displays"], deadline, i % 3 == 0)
        guard.update(index=i, job=job, part=root.name)
        with (base / "batch-admission.jsonl").open("a") as f:
            f.write(json.dumps(guard) + "\n")
        require(sha256(bp) == BUILD and sha256(base / "m6_m5_local_budget.json") == BUDGET,
                "候选或冻结预算变化")
        d = directory(root, family, job, i)
        require(not d.parent.exists() and not d.parent.is_symlink(), "目录已存在")
        print("start", family, i+1, job, flush=True)
        try:
            row = measure(base, family, args, d, job, True, min(deadline, time.monotonic()+75))
            record = checkpoint(family, plan, jobs, [*rows, row], [])
        except Exception as error:
            failure = normalize_record(dict(job=list(job), type=type(error).__name__, reason=str(error)))
            save_checkpoint(root, checkpoint(family, plan, jobs, rows, [failure]))
            raise
        rows.append(row)
        save_checkpoint(root, record)
        print("accepted", family, len(rows), "/", len(jobs), flush=True)
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, required=True)
    parser.add_argument("--family", choices=("edit", "asset"), required=True)
    parser.add_argument("--native-idle", action="store_true")
    parser.add_argument("--max-launches", type=int, default=0)
    parser.add_argument("--seconds", type=int, default=0)
    cmd = parser.parse_args()
    result = run(require_validation_path(cmd.base), cmd.family, cmd.native_idle, cmd.max_launches, cmd.seconds)
    print(cmd.family, len(result), "独立样本；这里只做证据验证，不作达标判定")
