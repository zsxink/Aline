#!/usr/bin/env python3
"""采集隔离的单次正文→源码操作，或离线尝试关联其 WindowServer 与 Metal 帧。

capture 只启动已校验的 Release 副本。按 960×672 窗体中已检查的源码按钮坐标
向前台测试 PID 定向投递点击。--via-cua 则由 CUA 驱动点击和短滚轮，原生
监听器只读取该测试 PID 的事件时间。match 使用核对过的前后内容区 SHA；
只报告该帧已匹配与否，首帧、帧率和发布性能需完整采集证明。
--display-backed 仅从夹具所在显示器采集该窗口，并裁至窗口范围。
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
import threading
import time

from check_m6_v05_records import check_build, evidence_file
from evidence_paths import write_json, write_text
from m1_trace_metrics import TRACE_UNCERTAINTY_NS, _request_belongs_to, load_tables, parse_toc
from m1_trace_record import export_trace, record, sha256
from validation_output import ROOT, output_directory, require_validation_path


def uptime():
    return time.clock_gettime_ns(time.CLOCK_UPTIME_RAW)


def calibrate():
    rows = []
    for _ in range(16):
        before = uptime()
        utc = time.time_ns()
        after = uptime()
        rows.append({"utc_ns": utc, "uptime_before_ns": before, "uptime_after_ns": after})
    return rows


def wait_for_activation(tool, process, output):
    deadline = time.monotonic() + 5
    while True:
        result = subprocess.run([str(tool), "activate", str(process.pid), "150"],
                                capture_output=True, timeout=2, check=False)
        write_text(output / "window-activation.json", result.stdout.decode())
        if result.returncode == 0:
            return
        if process.poll() is not None or time.monotonic() >= deadline:
            raise ValueError("测试进程未取得前台唯一窗口")
        time.sleep(0.15)


def capture(build_receipt, fixture, x, y, output, via_cua, display_backed):
    build_receipt = require_validation_path(build_receipt)
    fixture = require_validation_path(fixture)
    build = json.loads(build_receipt.read_text())
    check_build(build_receipt.parent, build, {})
    app = build_receipt.parent / build["binary"]["path"]
    title = "m6-sck-smoke-alignment.md"
    document = output / title
    document.write_bytes(fixture.read_bytes())
    with tempfile.TemporaryDirectory(prefix="alinemeasure-", dir="/tmp") as temp:
        scratch = Path(temp)
        display = scratch / "m1-display-state"
        driver = scratch / "m6-window-frames"
        for filename, binary, options in (
            ("m1_display_state.swift", display, []),
            ("m6_window_frames.swift", driver, ["-parse-as-library"]),
        ):
            subprocess.run(["swiftc", "-O", *options, f"scripts/{filename}", "-o", str(binary)],
                           check=True, timeout=20)
        access = json.loads(subprocess.check_output([str(driver), "--preflight"], timeout=3))
        write_json(output / "host-event-access.json", access)
        access_key = "event_listen_access" if via_cua else "event_post_access"
        if not access["screen_capture_access"] or not access[access_key]:
            raise ValueError(f"需要 macOS 屏幕录制与对应事件权限：{access_key}")
        env = {key: value for key, value in os.environ.items() if not key.startswith("ALINE_")}
        profile = scratch / "h"
        profile.mkdir()
        for key in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
            env[key] = str(profile)
        env["ALINE_M2_EVIDENCE_DIR"] = str(output)
        with (output / "native.stdout").open("wb") as stdout, (output / "native.stderr").open("wb") as stderr:
            start = uptime()
            process = subprocess.Popen([str(app), str(document)], env=env, stdout=stdout, stderr=stderr)
            try:
                write_json(output / "launch.json", {
                    "pid": process.pid, "started_uptime_ns": start, "build": build,
                    "fixture_sha256": sha256(document), "fixture_file": document.name,
                })
                wait_for_activation(display, process, output)
                run_capture(process.pid, driver, title, x, y, output, via_cua, display_backed)
            finally:
                if process.poll() is None:
                    process.terminate()
                    process.wait(5)
                write_json(output / "finish.json", {
                    "pid": process.pid, "exit_code": process.returncode,
                    "finished_uptime_ns": uptime(), "fixture_sha256_after": sha256(document),
                    "build_sha256_after": sha256(app),
                })


def cua_call(tool, args, output, filename, extra=()):
    result = subprocess.run(["cua-driver", "call", *extra, tool, json.dumps(args)],
                            capture_output=True, timeout=8, check=False)
    write_text(output / (filename + ".json"), result.stdout.decode(errors="replace"))
    write_text(output / (filename + ".stderr"), result.stderr.decode(errors="replace"))
    if result.returncode:
        raise ValueError(f"CUA 操作失败：{tool}")
    return json.loads(result.stdout)


def cua_target(pid, title, session, output):
    windows = cua_call("list_windows", {"pid": pid, "session": session}, output, "cua-windows")["windows"]
    candidates = [window for window in windows if window["pid"] == pid and window["layer"] == 0
                  and window["is_on_screen"] and window["title"] == title
                  and window.get("kind") != "window_sharing_indicator"]
    if len(candidates) != 1:
        raise ValueError("CUA 未找到唯一在屏夹具窗口")
    target = {"pid": pid, "window_id": candidates[0]["window_id"], "session": session}
    view = cua_call("get_window_state", {**target, "query": "源码|可视化", "max_elements": 10,
                                       "include_screenshot": True}, output, "cua-baseline",
                    ("--screenshot-out-file", str(output / "cua-baseline.png")))
    bounds = view["window_bounds"]
    if (view["window_title"] != title or not view["screenshot_frame_valid"]
            or (bounds["width"], bounds["height"]) != (960, 672)
            or (view["screenshot_width"], view["screenshot_height"]) != (1366, 956)):
        raise ValueError("当前窗口的身份或截图几何与既有点击标定有差异")
    return target


def observed_capture(command, target, x, y, output):
    with (output / "capture.stdout").open("wb") as stdout, (output / "capture.stderr").open("wb") as stderr:
        probe = subprocess.Popen(command, stdout=stdout, stderr=stderr)
        try:
            ready = output / "frames/ready.json"
            deadline = time.monotonic() + 4
            while not ready.is_file() and probe.poll() is None and time.monotonic() < deadline:
                time.sleep(0.04)
            state = json.loads(ready.read_text()) if ready.is_file() else {}
            if (state.get("window_id"), state.get("pid")) != (target["window_id"], target["pid"]):
                raise ValueError("SCK 未开始采集已声明 CUA 窗口")
            time.sleep(0.25)
            sx, sy = round(x * 1366 / 960), round(y * 956 / 672)
            operation = {**target, "steps": [
                {"click": {"x": sx, "y": sy}},
                {"scroll": {"x": 840, "y": 550, "direction": "down", "amount": 2}},
            ], "delay_ms": 450, "observe": {"query": "源码|可视化", "max_elements": 10}}
            write_json(output / "cua-actions.command.json", operation)
            start = uptime()
            cua_call("run_steps", operation, output, "cua-actions")
            write_json(output / "cua-client-window.json", {"begin_ns": start, "end_ns": uptime()})
            return probe.wait(8)
        finally:
            if probe.poll() is None:
                probe.terminate()
                probe.wait(3)


def run_capture(pid, driver, title, x, y, output, via_cua, display_backed):
    session = f"aline-m6-{output.name}"
    target = cua_target(pid, title, session, output) if via_cua else None
    trace = output / "trace.trace"
    recording = output / "trace.recording.json"
    args = (pid, trace, 12, recording, output / "trace.done.json",
            output / "trace.stdout", output / "trace.stderr")
    before = calibrate()
    trace_thread = threading.Thread(target=record, args=args)
    trace_thread.start()
    try:
        deadline = time.monotonic() + 7
        while not recording.exists() and trace_thread.is_alive() and time.monotonic() < deadline:
            time.sleep(0.03)
        if not recording.exists():
            raise ValueError("Metal System Trace 未开始录制")
        base = [str(driver), str(pid)]
        if target is None:
            command = [*base, "0", title, "2", str(output / "frames"), "--switch-source", str(x), str(y)]
        else:
            scope = "--observe-display" if display_backed else "--observe-pid"
            command = [*base, str(target["window_id"]), title, "6", str(output / "frames"), scope]
        write_json(output / "capture.command.json", {
            "argv": command, "tool_sha256": sha256(driver),
            "source_sha256": sha256(ROOT / "scripts/m6_window_frames.swift"),
        })
        if target is None:
            capture_result = subprocess.run(command, capture_output=True, timeout=7, check=False)
            write_text(output / "capture.stdout", capture_result.stdout.decode(errors="replace"))
            write_text(output / "capture.stderr", capture_result.stderr.decode(errors="replace"))
            result_code = capture_result.returncode
        else:
            result_code = observed_capture(command, target, x, y, output)
        write_json(output / "capture.exit.json", {"exit_code": result_code})
    finally:
        trace_thread.join(22)
        if trace_thread.is_alive():
            raise ValueError("Metal System Trace 未按时结束")
        write_json(output / "clocks.json", {"pid": pid, "clock": "CLOCK_UPTIME_RAW",
                                             "before": before, "after": calibrate()})
        if target is not None:
            cua_call("end_session", {"session": session}, output, "cua-end-session")
    export_trace(trace, output / "trace")
    if result_code:
        raise ValueError("窗口帧采集失败，见 capture.stderr")


def raw(row, key):
    return row[key]["raw"]


def metal_candidates(tables, pid, process_name, interval):
    assignments = tables["assignment"]["rows"]
    commits = {int(raw(row, "commit-time")) for row in assignments if raw(row, "commit-time")}
    presented = [row for row in assignments if raw(row, "pid") == str(pid)
                 and raw(row, "has-present") == "1"]
    for scan in tables["display"]["rows"]:
        at = int(raw(scan, "start"))
        if not interval[0] <= at <= interval[1]:
            continue
        latency = raw(scan, "cpu-to-display-latency")
        if not latency or (primary_commit := at - int(latency)) not in commits:
            continue
        label = scan["event-label"]["fmt"].replace(",", "")
        for frame in presented:
            commit = int(raw(frame, "commit-time"))
            frame_no = int(raw(frame, "frame-number"))
            surface = int(raw(frame, "present-surface-id"))
            identity = f"{process_name} ({pid}):Frame {frame_no}:Surface {surface}"
            if commit != primary_commit and not re.search(re.escape(identity) + r"(?![0-9])", label):
                continue
            buffer_id = raw(frame, "cmdbuffer-id")
            requests = [int(raw(request, "timestamp")) for request in tables["request"]["rows"]
                        if raw(request, "cmdbuffer-id") == buffer_id
                        and raw(request, "surface-id") == str(surface)
                        and _request_belongs_to(request, pid)]
            if len(requests) != 1 or not commit < requests[0] < at:
                raise ValueError("对应 Metal 帧没有唯一且有序的 CA 请求")
            yield {"scan_trace_ns": at, "commit_trace_ns": commit, "request_trace_ns": requests[0],
                   "frame_number": frame_no, "surface_id": surface, "command_buffer": buffer_id,
                   "display": raw(scan, "display-name")}


def clock_offsets(record):
    before, after = record["before"], record["after"]
    if record["clock"] != "CLOCK_UPTIME_RAW" or not before or not after:
        raise ValueError("缺少有效的双端时钟校准")
    if max(row["uptime_after_ns"] for row in before) >= min(row["uptime_before_ns"] for row in after):
        raise ValueError("前后时钟校准次序有误")
    lower = min(row["utc_ns"] - row["uptime_after_ns"] for row in before + after)
    upper = max(row["utc_ns"] - row["uptime_before_ns"] for row in before + after)
    if not 0 <= upper - lower <= TRACE_UNCERTAINTY_NS:
        raise ValueError("UTC/uptime 换算漂移超过 trace 时间精度")
    return lower, upper


def event_window(output, read, frames, name):
    if (output / "frames/events.json").is_file():
        observation = read("frames/events.json")
        if (observation["schema"] != "aline-m6-pid-event-observation/v1" or observation["failed"]
                or observation["pid"] != frames["pid"] or observation["window_id"] != frames["window_id"]
                or observation["clock"] != "CLOCK_UPTIME_RAW"):
            raise ValueError("测试窗口的只读事件监听证据无效")
        client = read("cua-client-window.json")
        command = read("cua-actions.command.json")
        events = observation["events"]
        kinds = [event["event_type"] for event in events]
        wheel = kinds.index(22) if 22 in kinds else len(kinds)
        pairs = kinds[:wheel]
        if ([list(step) for step in command["steps"]] != [["click"], ["scroll"]]
                or command["pid"] != frames["pid"] or command["window_id"] != frames["window_id"]
                or pairs not in ([1, 2], [1, 2, 1, 2]) or any(kind != 22 for kind in kinds[wheel:])):
            raise ValueError(f"目标进程未收到预期点击和可选滚轮事件序列：{kinds}")
        times = [event["observed_uptime_ns"] for event in events]
        if (any(not frames["capture_ready_ns"] <= when <= frames["capture_stopped_ns"]
                or not client["begin_ns"] <= when <= client["end_ns"] for when in times)
                or any(a >= b for a, b in zip(times, times[1:]))):
            raise ValueError("目标事件时钟乱序或落在已登记驱动区间外")
        if name == "switch-source":
            end = times[wheel] if len(times) > wheel else frames["capture_stopped_ns"]
            # CUA 可为同一个逻辑点击合成多对事件。取第一条目标进程观测时间，
            # 保留全部事件，不将来源不明的 CGEvent timestamp 当成系统单调时间。
            return times[0], end, events[:wheel], "cua-pid-event-tap"
        if len(times) > wheel:
            return times[wheel], frames["capture_stopped_ns"], events[wheel:], "cua-pid-event-tap"
        raise ValueError("目标进程没有收到滚轮事件")

    operation = read("frames/operation.json")
    if (operation["operation"] != name or operation["delivery"] != "CGEvent.postToPid"
            or operation["pid"] != frames["pid"] or operation["window_id"] != frames["window_id"]):
        raise ValueError("定向投递与窗口身份或已登记操作不一致")
    events = operation["events"]
    if [event["event_type"] for event in events] != [5, 1, 2]:
        raise ValueError("事件序列不是一次完整的鼠标点击")
    if operation["clock"] != frames["clock"] or operation["clock"] != "CLOCK_UPTIME_RAW":
        raise ValueError("窗口帧与事件时钟不一致")
    for event in events:
        if not frames["capture_ready_ns"] <= event["post_before_ns"] == event["timestamp_ns"] <= (
            event["post_after_ns"]) <= frames["capture_stopped_ns"]:
            raise ValueError("鼠标事件落在采集窗口外")
    if any(first["post_after_ns"] >= second["post_before_ns"]
           for first, second in zip(events, events[1:])):
        raise ValueError("鼠标事件时间乱序")
    return events[1]["post_after_ns"], frames["capture_stopped_ns"], events, operation["delivery"]


def match(output, baseline, result, name):
    def read(path):
        return json.loads(evidence_file(output, path).read_text())

    launch = read("launch.json")
    finish = read("finish.json")
    frames = read("frames/frames.json")
    clocks = read("clocks.json")
    trace_done = read("trace.done.json")
    toc_path = evidence_file(output, "trace/toc.xml")
    toc = parse_toc(toc_path)
    pid = launch["pid"]
    if any(item["pid"] != pid for item in (finish, frames, clocks, trace_done, toc)):
        raise ValueError("原始记录 PID 不一致")
    if launch["fixture_sha256"] != finish["fixture_sha256_after"] or sha256(
        evidence_file(output, launch["fixture_file"])
    ) != launch["fixture_sha256"]:
        raise ValueError("模式切换前后夹具字节不一致")
    if launch["build"]["binary"]["sha256"] != finish["build_sha256_after"]:
        raise ValueError("候选构建指纹改变")
    if (frames["failures"] or frames["clock"] != "CLOCK_UPTIME_RAW" or read("capture.exit.json")["exit_code"]
            or trace_done["exit_code"] or "Metal" not in toc["template"]):
        raise ValueError("采集有失败记录或窗口身份不一致")
    trigger_ns, end_ns, events, delivery = event_window(output, read, frames, name)
    content = frames["complete_frames"]
    captimes = [frame["display_ns"] for frame in content]
    if not captimes or any(a >= b for a, b in zip(captimes, captimes[1:])):
        raise ValueError("WindowServer 完整帧时钟不严格递增")
    for label in (baseline, result):
        if not re.fullmatch(r"[a-f0-9]{64}", label):
            raise ValueError("窗口内容 SHA-256 格式错误")
    if baseline == result:
        raise ValueError("切换前后的内容必须有不同身份")
    before = [frame for frame in content if frame["content_sha256"] == baseline
              and frame["display_ns"] < trigger_ns]
    after = [frame for frame in content if frame["content_sha256"] == result]
    if not before or not after or not trigger_ns < after[0]["display_ns"] < end_ns:
        raise ValueError("未取得与已登记操作有因果顺序的前后语义帧")
    hashes = {label: sha256(evidence_file(output, f"frames/content-{label}.png"))
              for label in (baseline, result)}
    offset_min, offset_max = clock_offsets(clocks)
    display = after[0]["display_ns"]
    trace_start = toc["start_epoch_ns"]
    bracket = (display + offset_min - trace_start - TRACE_UNCERTAINTY_NS,
               display + offset_max - trace_start)
    tables = load_tables({name: evidence_file(output, f"trace/{name}.xml")
                          for name in ("assignment", "request", "display")})
    candidates = list(metal_candidates(tables, pid, toc["process_name"], bracket))
    summary = {
        "schema": "aline-m6-mode-switch-trace/v1", "pid": pid, "window_id": frames["window_id"],
        "measurement_scope": "diagnostic-only",
        "capture_scope": frames.get("capture_scope", "desktop-independent-window"),
        "event_clock_boundary": ("target-pid-listen-only-tap-observed"
                                 if delivery == "cua-pid-event-tap" else "pid-directed-post-return"),
        "content_png_sha256": hashes, "windowserver_before": before[-1], "windowserver_after": after[0],
        "metal_trace_match_interval_ns": bracket, "metal_toc_uncertainty_ns": TRACE_UNCERTAINTY_NS,
        "utc_minus_uptime_interval_ns": [offset_min, offset_max], "events": events,
        "event_delivery": delivery, "operation": name, "trigger_uptime_ns": trigger_ns,
        "trace_sha256": {name: table["sha256"] for name, table in tables.items()},
        "trace_toc_sha256": sha256(toc_path),
        "candidates": candidates, "evidence_linked": len(candidates) == 1,
    }
    output_file = output / f"alignment-{name}.json"
    with output_file.open("x", encoding="utf-8") as handle:
        json.dump(summary, handle, ensure_ascii=False, indent=2)
        handle.write("\n")
    if len(candidates) != 1:
        raise ValueError(f"已确认的窗口内容帧对应 {len(candidates)} 个 Metal 候选，不能归属")
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="command", required=True)
    collect = subcommands.add_parser("capture")
    collect.add_argument("--build", type=Path, required=True)
    collect.add_argument("--fixture", type=Path, required=True)
    collect.add_argument("--xy", type=float, nargs=2, required=True)
    collect.add_argument("--via-cua", action="store_true")
    collect.add_argument("--display-backed", action="store_true")
    align = subcommands.add_parser("match")
    align.add_argument("output", type=Path)
    align.add_argument("--before-content", required=True)
    align.add_argument("--after-content", required=True)
    align.add_argument("--operation", choices=("switch-source", "scroll"), default="switch-source")
    args = parser.parse_args()
    try:
        if args.command == "capture":
            if sys.platform != "darwin":
                raise ValueError("窗口帧采集仅支持 macOS")
            if args.display_backed and not args.via_cua:
                raise ValueError("显示器流只支持 --via-cua 的指定窗口操作")
            output = output_directory("m6-v05-native")
            print(output.relative_to(ROOT), flush=True)
            capture(args.build, args.fixture, *args.xy, output, args.via_cua, args.display_backed)
        else:
            match(require_validation_path(args.output), args.before_content, args.after_content, args.operation)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        print(f"模式切换帧归属失败：{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
