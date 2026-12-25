#!/usr/bin/env python3
"""V-05 3.1 日常编辑冷/热诊断。默认只生成计划；不生成发布样本。

提供 --build 后，--smoke-idle 仅单次热态无 trace，--native-idle 在
获准的空闲桌面逐一采集冷/热 trace，--replay 从相同目录独立复算。
所有输出必须位于 logs/validation 下。仅对受控工作树中的自建程序使用。
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import threading

from build_m6_release import source_identity
from check_m6_v05_records import check_build, evidence_file, json_object, require
from evidence_paths import write_json, write_text
from m1_trace_record import export_trace, sha256
from m6_daily_evidence import SIZES, finish, materialize, plan
from m6_daily_metrics import wait_native
from sample_m1_performance import (
    TRACE_TIME_LIMIT, _display_check, _kill_process_group, _release_gate,
    _require_activation, _require_display_ready, _wait_text, _window_activation,
)
from validation_output import ROOT, require_validation_path


def check_display(tools, pid=None, *, require_idle=True):
    session = _display_check(tools / "state")
    _require_display_ready(session)
    argv = [str(tools / "mode")] + ([str(pid)] if pid else [])
    mode = json.loads(subprocess.check_output(argv, timeout=3))
    require(mode["schema"] == "aline-m6-display-mode/v1" and mode["displays"],
            "无法取得显示器状态")
    if require_idle:
        require(20 <= mode["idle_seconds"] < 1e9, "桌面未空闲 20 秒或无有效读数，停止采集")
    if pid:
        require(mode["pid"] == session["frontmost_pid"] == pid, "目标文档窗口未在前台")
        require(mode.get("window_display_id", 0) > 0, "目标窗口无法归属到唯一显示器")
    return {"session": session, "mode": mode}


def trace_command(directory, pid):
    return [sys.executable, str(ROOT / "scripts/m1_trace_record.py"), "--record",
            "--pid", str(pid), "--output", str(directory / "record.trace"),
            "--time-limit", str(TRACE_TIME_LIMIT), "--marker", str(directory / "trace.recording.json"),
            "--done", str(directory / "trace.done.json"), "--stdout", str(directory / "trace.stdout"),
            "--stderr", str(directory / "trace.stderr")]


def launch_probe(app, env, directory, launch, tools, smoke, *, until=None):
    """gate 就绪后只激活本次新进程；失败时仅清理自建进程，不注入键鼠。"""
    trace = None
    require_idle = not (smoke and launch.get("core_smoke"))
    before = check_display(tools, require_idle=require_idle)
    time.sleep(0.3)
    require(check_display(tools, require_idle=require_idle)["mode"]["displays"] == before["mode"]["displays"],
            "启动前显示模式不稳定")
    write_json(directory / "display-before.json", before)
    with (directory / "native.stdout").open("xb") as stdout, (directory / "native.stderr").open("xb") as stderr:
        deadline = time.monotonic() + 8 if until is None else until
        if until is not None:
            require(time.monotonic() + 20 < until, "剩余窗口不足，不启动应用")
        spawn_epoch = time.time_ns()
        spawn_clock = time.monotonic_ns()
        process = subprocess.Popen([str(app)], env=env, cwd=ROOT, stdout=stdout, stderr=stderr)
        watchdog = threading.Timer(max(0, deadline - time.monotonic()), process.kill)
        if smoke or until is not None:
            watchdog.start()
        try:
            pid = process.pid
            launch.update({"pid": pid, "smoke": smoke})
            ready = _wait_text(directory / "gate.ready", 3 if smoke else 15, "gate.ready", r"pid=(\d+)")
            launch.update({"spawn_epoch_ns": spawn_epoch, "gate_ready_epoch_ns": time.time_ns(),
                           "spawn_to_probe_ready_ns": time.monotonic_ns() - spawn_clock})
            write_json(directory / "launch.json", launch)
            require(int(ready.group(1)) == pid and process.poll() is None, "gate 准备记录 PID 不符")
            check_display(tools, require_idle=require_idle)
            activation = _window_activation(tools / "state", pid, 1200 if smoke else 5000)
            _require_activation(activation)
            require(activation["pid"] == pid and activation["layer0_windows"] == 1, "非单个测试窗口")
            write_json(directory / "window-activation.json", activation)
            active = check_display(tools, pid, require_idle=require_idle)
            require(before["mode"]["displays"] == active["mode"]["displays"], "显示模式变化")
            write_json(directory / "display-active.json", active)
            if smoke:
                write_text(directory / "gate", str(time.time_ns()))
            else:
                trace = _release_gate(directory, pid, trace_command(directory, pid))
            app_rss = None
            if smoke:
                process.wait(timeout=max(0, deadline - time.monotonic()))
            else:
                app_rss = wait_native(process, 20)
            require(process.returncode == 0, "原生探针进程失败")
            write_json(directory / "display-after.json", check_display(tools, require_idle=require_idle))
            write_json(directory / "exit.json", {"pid": pid, "exit_code": process.returncode,
                       "binary_sha256": sha256(app), "smoke": smoke, "app_rss": app_rss})
            if trace is not None:
                require(trace.wait(timeout=TRACE_TIME_LIMIT + 30) == 0, "录制进程失败")
        finally:
            watchdog.cancel()
            if process.poll() is None:
                process.kill()
                process.wait()
            _kill_process_group(trace)


def collect(fixture, data, kind, directory, tools, build_path, build, smoke, *, until=None, resources=None, resource_events=False, core_smoke=False):
    directory.mkdir()
    (directory / "memory").mkdir()
    (directory / "fixture.md").write_bytes(fixture)
    if resources:
        (directory / "resources").mkdir()
        for filename, payload in resources.items():
            require(re.fullmatch(r"[a-z0-9-]+[.](png|gif)", filename), "无效资源夹具名")
            with (directory / "resources" / filename).open("xb") as sink:
                sink.write(payload)
    spec_path = directory / "spec.txt"
    spec_path.write_text(materialize(data, kind, directory), encoding="utf-8")
    app = evidence_file(build_path.parent, build["binary"]["path"])
    run_id = f"{directory.parent.name}-{kind}"
    digest = sha256(app)
    require(digest == build["binary"]["sha256"], "启动时二进制不符")
    launch = {"temperature": kind, "run_id": run_id, "binary_sha256": digest,
              "spec_sha256": sha256(spec_path), "fixture_sha256": data["fixture_sha256"],
              "build_sha256": sha256(build_path)}
    if core_smoke:
        require(smoke, "仅核心行为冒烟可跳过空闲检查")
        launch["core_smoke"] = True
    if "prior_sha256" in data:
        from sample_m1_performance import fixed_utf8
        prior = directory / "prior.md"
        prior.write_bytes(fixed_utf8(b"## Section\n\nalpha beta gamma delta epsilon.\n\n", 32 * 1024))
        launch["prior_sha256"] = sha256(prior)
        require(launch["prior_sha256"] == data["prior_sha256"], "拒绝用例基准文档与清单不符")
    env = {key: value for key, value in os.environ.items() if not key.startswith("ALINE_")}
    # macOS 默认 TMPDIR 很长，可能超过 InstancePaths 的 100 字节套接字上限。
    with tempfile.TemporaryDirectory(prefix="aline-v05-", dir="/tmp") as home:
        settings = Path(home) / "Library/Application Support/Aline/settings.toml"
        settings.parent.mkdir(parents=True)
        settings.write_text(data.get("settings", "[general]\nautosave = false\n"), encoding="utf-8")
        launch["settings_sha256"] = sha256(settings)
        env.update({key: home for key in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME")})
        values = {"SPEC": spec_path, "OUT": directory / "raw.tsv", "DONE": directory / "done",
                  "MEMORY_DIR": directory / "memory", "GATE": directory / "gate",
                  "GATE_READY": directory / "gate.ready", "RUN_ID": run_id,
                  "APP_SHA256": digest, "SPEC_SHA256": launch["spec_sha256"]}
        env.update({f"ALINE_M1_PROBE_{key}": str(value) for key, value in values.items()})
        env["ALINE_M6_PRESENTATION_EVIDENCE_DIR"] = str(directory)
        env["ALINE_M6_PROBE_CALIBRATE"] = "empty-window"
        if data.get("lifecycle_close_frame"):
            require(smoke and resource_events, "关闭空态帧屏障仅用于生命周期单次对照")
            env["ALINE_M6_LIFECYCLE_CLOSE_FRAME"] = "1"
            launch["lifecycle_close_frame"] = True
        if resource_events:
            env["ALINE_M6_RESOURCE_EVENTS"] = "1"
            launch["resource_events"] = True
        if data.get("change_threshold"):
            env["ALINE_M6_ISOLATED_SETTINGS"] = str(settings)
        launch_probe(app, env, directory, launch, tools, smoke, until=until)
        if data.get("change_threshold"):
            require(not settings.is_symlink() and settings.is_file() and settings.stat().st_size < 65536,
                    "独立设置文件缺失或不安全")
            (directory / "published-settings.toml").write_bytes(settings.read_bytes())
    if not smoke:
        export_trace(directory / "record.trace", directory / "trace")



def evaluate_pair(output, data, build_path, build, *, replay, smoke=False):
    """采集两个独立进程后分别判定；一臂证据无效不可掩盖另一臂，也不得冒充一对。"""
    failures = []
    receipts = []
    for kind in (("hot",) if smoke else ("cold", "hot")):
        directory = output / kind
        require(not directory.is_symlink(), "禁止跨运行目录")
        try:
            result = finish(directory, data, kind, build_path, build, smoke=smoke)
            if replay:
                require(result == json_object(evidence_file(directory, "diagnostic.json")), "复算结果不一致")
            else:
                write_json(directory / "diagnostic.json", result)
            receipts.append(result)
        except (ValueError, KeyError, OSError, TypeError) as error:
            failures.append(f"{kind}: {error}")
            if not replay:
                write_json(directory / "rejected.json", {"diagnostic_only": True, "release_matrix_complete": False,
                           "temperature": kind, "error": str(error)})
    require(not failures, "；".join(failures))
    if not smoke:
        require(receipts[0]["pid"] != receipts[1]["pid"], "冷热两次启动不能共用一个进程")


def execute(args):
    manifest = require_validation_path(args.fixtures)
    require_validation_path(manifest.parent.parent)
    fixture, data = plan(manifest, args.condition)
    output = require_validation_path(args.output_dir)
    require(re.fullmatch("[A-Za-z0-9_.-]+", output.name), "运行名只允许英文、数字、点、下划线和连字符")
    if args.replay or args.native_idle or args.smoke_idle:
        require(args.build, "需要提供 --build")
        build_path = require_validation_path(args.build)
        build = json_object(build_path)
        check_build(build_path.parent, build, {})
        require(build["target"] == "aarch64-apple-darwin" and build["binary"]["path"] == "aline",
                "需要 macOS arm64 锁定 Release")
    else:
        require(args.build is None, "默认只输出计划，不接受 --build")
    if args.replay:
        require(json_object(evidence_file(output, "plan.json")) == data, "计划与夹具不符")
        evaluate_pair(output, data, build_path, build, replay=True)
        return "冷/热 trace 复算一致，仅诊断，不是发布矩阵"
    output.mkdir(parents=True, exist_ok=False)
    write_json(output / "plan.json", data)
    if not args.native_idle and not args.smoke_idle:
        return "已输出确定性计划，未执行或采集"
    require(sys.platform == "darwin" and os.uname().machine == "arm64", "实机模式仅支持 macOS arm64")
    source = source_identity()
    require(source["commit"] == build["commit"] and source["manifest_sha256"] == build["source_manifest_sha256"],
            "当前源码与锁定构建不符，需先重建")
    with tempfile.TemporaryDirectory(prefix="m6-pair-tools-") as tmp:
        tools = Path(tmp)
        for target, script in (("state", "m1_display_state.swift"), ("mode", "m6_display_mode.swift")):
            subprocess.run(["swiftc", "-O", str(ROOT / "scripts" / script), "-o", str(tools / target)],
                           check=True, timeout=45)
        for kind in (("hot",) if args.smoke_idle else ("cold", "hot")):
            collect(fixture, data, kind, output / kind, tools, build_path, build, args.smoke_idle)
    evaluate_pair(output, data, build_path, build, replay=False, smoke=args.smoke_idle)
    return "仅热态冒烟，无 trace" if args.smoke_idle else "已采集一对冷热诊断，不是发布矩阵"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixtures", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--condition", choices=SIZES, default="32KiB")
    parser.add_argument("--build", type=Path)
    group = parser.add_mutually_exclusive_group()
    for flag in ("--native-idle", "--smoke-idle", "--replay"):
        group.add_argument(flag, action="store_true")
    try:
        print(execute(parser.parse_args()))
    except (OSError, KeyError, ValueError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
        parser.exit(1, f"m6-daily-pair: {error}\n")


if __name__ == "__main__":
    main()
