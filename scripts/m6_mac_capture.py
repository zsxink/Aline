"""4.2 本机独立复采。只读回放默认；显式空闲采集才会启动测试窗。
版本、计划、预算不随重试改变。每段无损保留；未复核拒收一律阻塞。
"""
from m6_resource_candidate import candidate, one
from m6_mac_lean import LEAN, select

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

EDIT_PLAN_SHA256 = "a4ad793d58accc6adf40ce08919954df6b48b444492c32bc9a3d770edf6dbf3e"
BUDGET = "e13dd2046bad26fb977b750ac291c048a86586ef318a0ecb21b05b9ed5013bba"
BUILD = "9fa6522f47aae079ed29ae6a1d0d6b34428e9fcf7d706d6843f5c6b62b801311"
FOCUS_BUILD = "19ef1a578de36cc2ab1f4d55b6770952e3012de927c4d3cc4a4ec7a452fb0690"
# 只接纳逐条复核过的取证失败，不能跳过真实超限或产品失败。
REVIEWED = {
    "controls28": [], "smoke28": [
        [7, '帧 34 没有唯一真实 Metal 显示区间', '96427c025d02165b959ee2a36141466fe988792c910631999441750884692c37', 'aa88bf9274515a7c3a6ee88847e5143f1dcee3beea344896acad4b77d311fdae'],
    ], "pilot28": [],
    "asset28": [
        [13, '桌面未空闲 20 秒或无有效读数，停止采集', '4a22a4a5a2c94ac57f192804932f943965ba8e93f81bb24e86fe2fecb8820d78', 'c848c10b8b81872c1c6c606194633aee0cbaba680ed557200998d73020cf4cf1'],
        [30, '显示超出考虑时钟误差的操作边界', '51c5e5647d54d0f01a71cf9e402fb01f1fa0e8a99affb351e5ad0dc0cba3fe92', '3227828bf8ec9db4a5e62dfe7f97c3731e0871d7940c6fe7b87971606832de48'],
        [80, '桌面未空闲 20 秒或无有效读数，停止采集', '5f5d5e087063b2a7d693b45ac7d6235f30826ad8d691078f06198067f18c3270', 'da21790dce7a61b1e38eb5d2c4f80eb9aeb4a9f197410847802042cd0e0dc189'],
        [128, 'trace-record-timeout-60s', '7dabafd0339a978b152003a4a063fa03474ec0733c9a375f94c4ee649c3b8c43', '9e70b7f2a626b658eb2860a7d8e3cd9ccb3d6282e4d6e905eaefc70a3a68f3a2'],
        [131, '跨窗口、文档或版本显示', 'b05a40718db05c03620d525e1d1a1ff046cd10c7322ed565186049a433214c99', '54b48d7000dceb88e94a1cc2c85e0e0ce0de354dd443eb8b5f6e03e52c4da01b'],
        [152, '时钟校准漂移过大', 'ad5b8891388c28b1fb9c80e9ed1e15558df4ad9e7df86aa7b7dcc098408dd4b1', '02a946feaaf68c1acc356b2486671a1f8c768cc2a301f6d25d478693dcdca2e5'],
        [154, '桌面未空闲 20 秒或无有效读数，停止采集', 'd8dce10fc841ea931041ba83b96e72ce235c92cce1dd5de1afc417431621e100', 'e1202dcc55e8612dbfa834c749b08225490c8ee313ea9e12fc7c74f4b7c82824'],
    ], "edit28": [
        [7, 'trace-record-timeout-60s', 'fb46b3d9045f661b15725a340f712e2d1805e91f3d131aa206859b4094a5bb18', '217e2b10665c6944cd33635c4c9d88558a00a73a5e1809d0e8daee4293566ce7'],
        [48, '桌面未空闲 20 秒或无有效读数，停止采集', '05face84d84d6d7e1616f5409bea3b1ab10ad59ede2677cd755f2c45bfab305f', '38d376c1e21414b5394a660cd7ebd11d8fb782cca28ca2935ae815204cdf2c63'],
        [120, '桌面未空闲 20 秒或无有效读数，停止采集', '9945c603ad0275ed91105987595dcc1f146d7bdbbea06f3c27e6f8f688d71ba7', '750f6d675651cdd41db66cc3d610ef89af9587629d2ff8336bbdeda5dbe12bab'],
    ],
    "focus": [
        [5,"时钟校准漂移过大","cb31b3871f8023f29ce8f57d7fb3d481cbe1e01ee68e0a7126ca6bac7a91d39a","a28ca6470273e3596d052d919d475ce77b5691b01b95cd7f89f57b86b849f626"],
        [25,"帧 35 没有唯一真实 Metal 显示区间","52ee9ee6083d935afd68775e27052b1450ee273cc9a5c2a2658b9a1bf0dcaefd","c75c234396f7e20a107aa46c409cd39315341dbcb9c2af357e45a4c62536ad5c"],
    ],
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


REVIEWED.update({family: [] for family in LEAN})
FULL = ("controls28", "smoke28", "pilot28", "asset28", "edit28")
ASSETS = ("lean-asset28", "asset", "focus", "smoke28", "controls28", "asset28")
HOST_2731 = "1c0d1f81b8b12c0f1ff32c96b51db45208473387fac65e4aada79c5cd1e965eb"
HOST29 = "4d9db1727ab77eef4f10b30b24dd6bbe1c8bf4e2410f1d0e85f93078bf354aeb"
LEAN_BUILD = "191565ef02ce42d0a60a86bb9cdd9b0dd27c6a1c36626a48a2f49a14a44ead1f"
HOST28 = "1efcf46a708a7098aacee377b3538800311c75acf525b213c1ce15453e32f774"
FULL_BUILD = "0a8ddd72bb0041aa4db998874b360d3c29df852038b7855ae4463a20e1164ee1"


def focus_jobs():
    jobs = [j for j in asset.planned("matrix") if j[1] == "control"]
    require(jobs == [(sample, "control", "cold", n) for n in range(1, 21)
                     for sample in ("valid-formula", "valid-mermaid")], "定向复验计划变化")
    return jobs


def batch(base, family):
    local = (base / "candidate-v29").exists()
    if local:
        require(family in LEAN or family == "controls28", "27.3 只批准精简档")
        bp, build = candidate(base, 29)
        snapshot = evidence_file(base, "frozen-host.json")
        require(sha256(snapshot) in (HOST29, HOST_2731) and sha256(bp) == LEAN_BUILD
                and sha256(evidence_file(base, "m6_m5_local_budget.json")) == BUDGET,
                "27.3 设备、构建或冻结规则变化")
        host = json_object(snapshot)
    else:
        bp, build, host = historical_candidate(base, LEAN.get(family, family))
    original = LEAN.get(family, family)
    paths, plan, jobs = matrix(base, original, host)
    if family in LEAN:
        jobs = select(original, jobs)
        plan = dict(plan, scope="lean", jobs=[list(j) for j in jobs])
    return bp, build, host, paths, plan, jobs


def historical_candidate(base, family):
    bp, build = candidate(base, 28 if family in FULL or family in LEAN else 27 if family == "focus" else 24)
    snapshot = evidence_file(base, "frozen-host.json")
    require(sha256(snapshot) == (HOST28 if family in FULL or family in LEAN else
            "05cfea4ad62d9b5edc0eda4f7466ee04754d982827bf4642063bc723d30f3061"),
            "本次登记的实机或显示条件变化")
    host = json_object(snapshot)
    if family == "focus":
        # 原 v24 实机快照不可变；v27 另登记构建，不复用 v24 的任何试次或拒收记录。
        fresh = json_object(evidence_file(base, "focus-host.json"))
        require(fresh == dict(host, build=FOCUS_BUILD), "定向复验实机契约变化")
        host = fresh
    require(sha256(bp) == host["build"] == (FULL_BUILD if family in FULL else FOCUS_BUILD if family == "focus" else BUILD)
            and sha256(evidence_file(base, "m6_m5_local_budget.json")) == BUDGET, "候选或预算变化")
    return bp, build, host


def matrix(base, family, host):
    paths, plan = matrix_plan(evidence_file(base, "m6-fixtures/scenarios.json"))
    jobs = edit.schedule(plan, "matrix")
    plan.update(scope="matrix", jobs=[list(j) for j in jobs])
    recorded = evidence_file(base, "edit-plan/plan.json")
    require(sha256(recorded) == EDIT_PLAN_SHA256
            and plan == json_object(recorded) and len(jobs) == 366,
            "编辑计划变化")
    plan["build_sha256"] = host["build"]
    if family == "pilot28":
        jobs = edit.schedule(plan, "smoke")
        require(len(jobs) == 7, "编辑先导计划变化")
        plan.update(scope="smoke", jobs=[list(j) for j in jobs])
    if family in ASSETS:
        jobs = asset.planned("matrix")
        require(len(jobs) == 160, "资源计划变化")
        if family == "focus":
            jobs = focus_jobs()
        scope = {"controls28": "controls", "smoke28": "smoke"}.get(family, "matrix")
        if scope != "matrix":
            jobs = asset.planned(scope)
            require(len(jobs) == (6 if scope == "controls" else 8), "资源先导计划变化")
        plan = dict(scope=scope, build=host["build"], jobs=[list(j) for j in jobs])
    require(family in REVIEWED, "未知批次")
    return paths, plan, jobs


def load_limit(base):
    # 仅本机 27.3.1 的独立精简批次改变启动准入，历史回放仍按原值。
    if (base / "candidate-v29").is_dir() and sha256(evidence_file(base, "frozen-host.json")) == HOST_2731:
        return 8
    return 5


def admitted(drift, idle, cpu, load, every_load, limit=5):
    return (drift < 100_000 and 60 <= idle < 1e9
            and (not every_load or load < limit)
            and (cpu is None or (cpu >= 70 and load < limit)))


def wait_ready(base, expected, deadline, sample_cpu, *, every_load=False):
    """每次开窗前都核实桌面和显示；每组三个进程另查 CPU，等待不剔除任何实测。"""
    tools = base / "tools"
    started = time.monotonic_ns()
    limit = load_limit(base)
    passes = 0
    waiting = False
    while True:
        require(time.monotonic() + 80 < deadline and shutil.disk_usage(base).free > 12 * 1024**3,
                "剩余时间或磁盘不足，原地保留检查点")
        mode = json.loads(subprocess.check_output([tools / "mode"], timeout=5))
        require(mode["displays"] == expected, "显示拓扑改变")
        first = clock_bounds()
        cpu = None
        if sample_cpu or waiting or limit == 8:
            raw = subprocess.check_output(["top", "-l", "2", "-s", "1", "-n", "0"], text=True, timeout=12)
            cpu = float(re.findall(r"([\d.]+)% idle", raw)[-1])
        else:
            time.sleep(1)
        # 仅作启动准入，未改变采集本身的时钟、时延或 1 ms 拒收线。
        stamps = first + clock_bounds()
        drift = max(stamps) - min(stamps)
        load = os.getloadavg()[0]
        ok = admitted(drift, mode["idle_seconds"], cpu, load, every_load, limit)
        if limit == 8:
            require(ok, f"单次准入未通过，停止采集：load={load}, idle={mode['idle_seconds']}, cpu={cpu}, drift={drift}")
        if ok:
            passes += 1
            if not waiting or passes >= 3:
                require("AC Power" in subprocess.check_output(["pmset", "-g", "batt"], text=True, timeout=6),
                        "供电变化")
                active = check_display(tools)["mode"]
                require(active["displays"] == expected and active["idle_seconds"] >= 60, "启动前条件变化")
                return dict(clock_ns=time.time_ns(), idle_seconds=active["idle_seconds"],
                            load=load, cpu_idle_percent=cpu, waited=waiting, clock_guard_ns=drift,
                            every_load=every_load, admission_ns=time.monotonic_ns()-started)
        else:
            passes = 0
            if not waiting:
                print("等待键鼠、CPU 空闲，未启动下一进程", flush=True)
            waiting = True
        time.sleep(9)


def segment(base, family, index):
    return base / f"verify-{family}-{index + 1:02d}"


def directory(root, family, job, index):
    if family in ASSETS:
        return root / f"{root.name}-{index + 1:03d}" / job[2]
    return trial_dir(root, job)


def checkpoint(family, plan, jobs, rows, errors):
    if family in ASSETS:
        return asset.checkpoint(plan, rows, errors)
    data = edit.checkpoint(plan, plan["scope"], jobs, dict(zip(jobs, rows)), errors, plan["build_sha256"])
    if family in LEAN:
        from collections import Counter
        for cell, count in Counter("/".join(j[:2]) for j in jobs).items():
            data["cells"][cell]["target"] = count
    return data


def measure(base, family, args, d, job, native=False, deadline=None):
    bp, build, host, paths, plan, _ = args
    tools = base / "tools"
    if family in ASSETS:
        version = 28 if family in FULL or family in LEAN else 27 if family == "focus" else 24
        if host["build"] == LEAN_BUILD:
            version = 29
        row = one(base, d.parent, version, *job[:3],
                  tools=tools if native else None, deadline=deadline)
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
        env = dict(row["environment"])
        if native:
            write_json(d / "diagnostic.json", row)
        else:
            require(row == json_object(evidence_file(d, "diagnostic.json")), "编辑原始与复算不同")
    if host["build"] == LEAN_BUILD:
        # Metal 的显示名称由首份原始轨迹给出，跨进程一致性由回放核对。
        require(env.pop("metal"), "缺 Metal 显示归属")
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


def failure_label(failure):
    reason = failure["reason"]
    if (failure["type"] == "TimeoutExpired" and "m1_trace_record.py" in reason
            and "'--record'" in reason and reason.endswith("timed out after 60 seconds")):
        return "trace-record-timeout-60s"
    return reason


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
                    and failure_label(failure) == reason, "拒收原因或指纹变化")
            try:
                measure(base, family, args, d, jobs[end])
            except (ValueError, FileNotFoundError) as error:
                if reason == "trace-record-timeout-60s":
                    # 资源验证先读结束标记，编辑验证先核对原包；半写下的 run 不能作证。
                    missing_done = (family in ASSETS and isinstance(error, FileNotFoundError)
                                    and Path(error.filename) == d / "trace.done.json")
                    partial_run = (family == "edit28" and str(error) == "没有原始 Instruments 记录包"
                                   and (d / "record.trace/Trace1.run").is_dir()
                                   and not (d / "record.trace/form.template").exists())
                    require(family in FULL and (missing_done or partial_run)
                            and not (d / "trace.done.json").exists() and not (d / "trace").exists()
                            and json_object(evidence_file(d, "exit.json"))["exit_code"] == 0
                            and json_object(evidence_file(d, "launch.json"))["build_sha256"] == FULL_BUILD
                            and evidence_file(d, "done").read_text() == "ok"
                            and evidence_file(d, "trace.recording.json").is_file(), "录制超时缺项不符")
                elif reason == "桌面未空闲 20 秒或无有效读数，停止采集":
                    # 已固定检查点和完整目录摘要；输入活动不能离线重现，只复核缺证。
                    if not (d / "launch.json").exists():
                        # 二次空闲检查在写 display-before 和启动应用之前拒绝，只留夹具。
                        files = {"spec.txt", "fixture.md", "memory"}
                        if family == "asset28":
                            files.add("resources")
                            require(isinstance(error, FileNotFoundError)
                                    and Path(error.filename) == d / "launch.json", "资源缺项错误")
                        else:
                            require(family == "edit28" and str(error) == "没有原始 Instruments 记录包",
                                    "编辑缺项错误")
                        require(failure["type"] == "ValueError" and {entry.name for entry in d.iterdir()} == files
                                and not any((d / "memory").iterdir()), "未启动的目录不符")
                    else:
                        missing_exit = (family in ASSETS and isinstance(error, FileNotFoundError)
                                        and Path(error.filename) == d / "exit.json")
                        interrupted_trace = (family == "edit28" and str(error) == "没有原始 Instruments 记录包"
                                             and (d / "record.trace/Trace1.run").is_dir()
                                             and not (d / "trace.done.json").exists()
                                             and not (d / "trace").exists())
                        require(family in FULL and failure["type"] == "ValueError"
                                and (missing_exit or interrupted_trace) and not (d / "exit.json").exists()
                                and not (d / "display-after.json").exists()
                                and not (d / "diagnostic.json").exists()
                                and not (d.parent / "diagnostic.json").exists()
                                and json_object(evidence_file(d, "launch.json"))["build_sha256"] == FULL_BUILD
                                and evidence_file(d, "done").read_text() == "ok"
                                and evidence_file(d, "display-active.json").is_file(), "桌面中断缺项不符")
                else:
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
    def stop_if_decisive():
        if family in ("asset28", "edit28") or family in LEAN:
            from m6_mac_stop import decisive
            require(sha256(base / "m6_m5_local_budget.json") == BUDGET, "预算变化")
            outside = decisive(json_object(base / "m6_m5_local_budget.json"), LEAN.get(family, family), jobs, rows)
            require(not outside, f"有效样本已确定超预算，保持检查点：{outside}")
    stop_if_decisive()
    for i in range(len(rows), min(len(rows) + launches, len(jobs))):
        job = jobs[i]
        guard = wait_ready(base, host["display"]["displays"], deadline, i % 3 == 0,
                           every_load=family in FULL or family in LEAN)
        guard.update(index=i, job=job, part=root.name)
        with (base / "batch-admission.jsonl").open("a") as f:
            f.write(json.dumps(guard) + "\n")
        require(sha256(bp) == host["build"] and sha256(base / "m6_m5_local_budget.json") == BUDGET,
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
        stop_if_decisive()
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, required=True)
    parser.add_argument("--family", choices=("edit", "asset", "focus", *FULL), required=True)
    parser.add_argument("--native-idle", action="store_true")
    parser.add_argument("--manual-full", action="store_true", help="仅显式手动全量基线/发布采集")
    parser.add_argument("--max-launches", type=int, default=0)
    parser.add_argument("--seconds", type=int, default=0)
    cmd = parser.parse_args()
    if cmd.native_idle and cmd.family in ("asset", "edit", "asset28", "edit28") and not cmd.manual_full:
        parser.error("全量采集需 --manual-full；开发默认使用 check_m6_mac_lean.py")
    result = run(require_validation_path(cmd.base), cmd.family, cmd.native_idle, cmd.max_launches, cmd.seconds)
    print(cmd.family, len(result), "独立样本；这里只做证据验证，不作达标判定")
