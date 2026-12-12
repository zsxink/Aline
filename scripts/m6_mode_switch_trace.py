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
import math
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

PRESENTATION_FIELDS = (
    "frame_id", "elapsed_ns", "utc_ns", "document_seq", "revision", "mode",
    "viewport_width", "viewport_height", "window_id",
)
CAPTURE_SECONDS = 12
TRACE_SECONDS = 12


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


def capture(build_receipt, fixture, x, y, output, via_cua, display_backed, operation="switch-scroll"):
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
        env["ALINE_M6_PRESENTATION_EVIDENCE_DIR"] = str(output)
        with (output / "native.stdout").open("wb") as stdout, (output / "native.stderr").open("wb") as stderr:
            start = uptime()
            process = subprocess.Popen([str(app), str(document)], env=env, stdout=stdout, stderr=stderr)
            try:
                write_json(output / "launch.json", {
                    "pid": process.pid, "started_uptime_ns": start, "build": build,
                    "fixture_sha256": sha256(document), "fixture_file": document.name,
                })
                wait_for_activation(display, process, output)
                run_capture(process.pid, driver, title, x, y, output, via_cua, display_backed, operation)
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


def observed_capture(command, target, x, y, output, operation):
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
            time.sleep(float(os.environ.get("ALINE_M6_CUA_PRE_DELAY_MS", "250")) / 1000)
            sx, sy = round(x * 1366 / 960), round(y * 956 / 672)
            if operation == "input":
                # 已知可复现的输入序列：点击首段落打开块，前台键入大写 X 形成
                # 组合草稿，点击源码让窗口提交草稿并切到源码，再切回可视化；
                # --xy 为首段落点击点，模式按钮沿用已标定的 960×672 坐标。
                source_x, source_y = round(224 * 1366 / 960), round(53 * 956 / 672)
                visual_x, visual_y = round(162 * 1366 / 960), round(53 * 956 / 672)
                steps = [
                    {"click": {"x": sx, "y": sy}},
                    {"type_text": {"text": "X", "delivery_mode": "foreground"}},
                    {"click": {"x": source_x, "y": source_y}},
                    {"click": {"x": visual_x, "y": visual_y}},
                ]
            elif operation == "switch-source":
                steps = [{"click": {"x": sx, "y": sy}}]
            elif operation == "scroll":
                steps = [{"scroll": {"x": 840, "y": 550, "direction": "down", "amount": 2}}]
            else:
                steps = [
                    {"click": {"x": sx, "y": sy}},
                    {"scroll": {"x": 840, "y": 550, "direction": "down", "amount": 2}},
                ]
            operation_payload = {**target, "steps": steps,
                "delay_ms": int(os.environ.get("ALINE_M6_CUA_STEP_DELAY_MS", "450")),
                "observe": {"query": "源码|可视化", "max_elements": 10}}
            write_json(output / "cua-actions.command.json", operation_payload)
            start = uptime()
            cua_call("run_steps", operation_payload, output, "cua-actions")
            write_json(output / "cua-client-window.json", {"begin_ns": start, "end_ns": uptime()})
            return probe.wait(CAPTURE_SECONDS + 8)
        finally:
            if probe.poll() is None:
                probe.terminate()
                probe.wait(3)


def run_capture(pid, driver, title, x, y, output, via_cua, display_backed, operation):
    session = f"aline-m6-{output.name}"
    target = cua_target(pid, title, session, output) if via_cua else None
    if operation == "input" and target is None:
        raise ValueError("输入重放只支持已登记的 CUA 目标窗口")
    trace = output / "trace.trace"
    recording = output / "trace.recording.json"
    args = (pid, trace, TRACE_SECONDS, recording, output / "trace.done.json",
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
            command = [*base, str(target["window_id"]), title, str(CAPTURE_SECONDS),
                       str(output / "frames"), scope]
        write_json(output / "capture.command.json", {
            "argv": command, "tool_sha256": sha256(driver),
            "source_sha256": sha256(ROOT / "scripts/m6_window_frames.swift"),
            "cua_pre_delay_ms": int(os.environ.get("ALINE_M6_CUA_PRE_DELAY_MS", "250")),
            "cua_step_delay_ms": int(os.environ.get("ALINE_M6_CUA_STEP_DELAY_MS", "450")),
        })
        if target is None:
            capture_result = subprocess.run(command, capture_output=True, timeout=7, check=False)
            write_text(output / "capture.stdout", capture_result.stdout.decode(errors="replace"))
            write_text(output / "capture.stderr", capture_result.stderr.decode(errors="replace"))
            result_code = capture_result.returncode
        else:
            result_code = observed_capture(command, target, x, y, output, operation)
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


def load_presentation(path):
    """读取应用侧帧记录；表头、字段类型、帧号唯一与截断标记都严格校验。"""
    lines = path.read_text(encoding="utf-8").splitlines()
    if not lines or tuple(lines[0].split("\t")) != PRESENTATION_FIELDS:
        raise ValueError("presentation.tsv 表头无效")
    rows = []
    seen = set()
    for line_no, line in enumerate(lines[1:], 2):
        if line == "truncated=true":
            raise ValueError("presentation.tsv 已截断，不能作为完整证据")
        fields = line.split("\t")
        if len(fields) != len(PRESENTATION_FIELDS):
            raise ValueError("presentation.tsv 第 %d 行列数无效" % line_no)
        try:
            row = {
                "frame_id": int(fields[0]),
                "elapsed_ns": int(fields[1]),
                "utc_ns": int(fields[2]),
                "document_seq": int(fields[3]),
                "revision": int(fields[4]),
                "mode": fields[5],
                "viewport_width": float(fields[6]),
                "viewport_height": float(fields[7]),
                "window_id": int(fields[8]),
            }
        except ValueError as error:
            raise ValueError("presentation.tsv 第 %d 行字段类型无效" % line_no) from error
        frame_id = row["frame_id"]
        if frame_id <= 0 or frame_id in seen:
            raise ValueError("presentation.tsv 帧号必须为唯一非零整数")
        if row["mode"] not in ("visual", "source", "none"):
            raise ValueError("presentation.tsv 模式未知")
        if not (math.isfinite(row["viewport_width"]) and math.isfinite(row["viewport_height"])
                and row["viewport_width"] > 0 and row["viewport_height"] > 0):
            raise ValueError("presentation.tsv 视口无效")
        seen.add(frame_id)
        rows.append(row)
    if not rows:
        raise ValueError("presentation.tsv 没有帧记录")
    return rows


def submission_for_frame(tables, pid, frame_id):
    """按 `aline-frame-<帧号>` 在同 PID submission 中找唯一 command buffer。"""
    label = "aline-frame-%d" % frame_id
    matches = []
    for row in tables["submissions"]["rows"]:
        parsed = re.fullmatch(r'Committed "(.*)" with ([0-9]+) encoders?',
                              row["event-label"]["fmt"])
        if parsed is None or parsed.group(1) != label:
            continue
        process = re.search(r"\(([0-9]+)\)$", row["process"]["fmt"])
        if process is None:
            raise ValueError("Metal submission 缺少进程身份")
        if int(process.group(1)) != pid:
            continue
        matches.append(row)
    if len(matches) > 1:
        raise ValueError("帧 %d 的 Metal submission 重复" % frame_id)
    return matches[0] if matches else None


def assignment_for_buffer(tables, pid, buffer_id):
    """按 command buffer 找唯一 present assignment；未显示返回 None。"""
    rows = [row for row in tables["assignment"]["rows"]
            if raw(row, "cmdbuffer-id") == buffer_id]
    if not rows:
        return None
    if len(rows) != 1:
        raise ValueError("command buffer 的 Metal assignment 重复")
    row = rows[0]
    if raw(row, "pid") != str(pid):
        raise ValueError("Metal assignment 进程不一致")
    if raw(row, "has-present") != "1":
        return None
    return row


def display_rows_for_identity(tables, pid, process_name, commit, frame_no, surface):
    """限定 commit 或精确帧身份出现的显示区间；不使用模糊邻近。

    同一显示器扫描行若已带应用帧身份，则以该身份为唯一判据；只有行内没有
    应用帧身份时才允许用 commit 与延迟回退，避免另一帧的 commit 借同一次
    扫描掩盖身份不符。
    """
    identity = "%s (%d):Frame %d:Surface %d" % (process_name, pid, frame_no, surface)
    any_identity = re.compile(r"\b\w+ \(\d+\):Frame \d+:Surface \d+\b")
    for scan in tables["display"]["rows"]:
        latency = raw(scan, "cpu-to-display-latency")
        if not latency:
            continue
        start = int(raw(scan, "start"))
        label = scan["event-label"]["fmt"].replace(",", "")
        has_identity = re.search(any_identity, label) is not None
        if has_identity:
            if re.search(re.escape(identity) + r"(?![0-9])", label):
                yield scan
            continue
        if start - int(latency) == commit:
            yield scan


def frame_links(tables, pid, process_name, frame_id):
    """返回应用帧号对应的所有候选显示区间；缺标签/未显示返回空。"""
    submission = submission_for_frame(tables, pid, frame_id)
    if submission is None:
        return []
    buffer_id = raw(submission, "cmdbuffer-id")
    if not buffer_id.isdecimal():
        raise ValueError("Metal submission 的 command buffer 身份无效")
    assignment = assignment_for_buffer(tables, pid, buffer_id)
    if assignment is None:
        return []
    commit = int(raw(assignment, "commit-time"))
    frame_no = int(raw(assignment, "frame-number"))
    surface = int(raw(assignment, "present-surface-id"))
    links = []
    for scan in display_rows_for_identity(tables, pid, process_name, commit, frame_no, surface):
        start = int(raw(scan, "start"))
        duration = int(raw(scan, "duration"))
        requests = [int(raw(request, "timestamp")) for request in tables["request"]["rows"]
                    if raw(request, "cmdbuffer-id") == buffer_id
                    and raw(request, "surface-id") == str(surface)
                    and _request_belongs_to(request, pid)]
        if len(requests) != 1 or not commit < requests[0] < start:
            raise ValueError("对应 Metal 帧没有唯一且有序的 CA 请求")
        links.append({
            "scan_trace_ns": start,
            "display_start_trace_ns": start,
            "display_duration_trace_ns": duration,
            "commit_trace_ns": commit,
            "request_trace_ns": requests[0],
            "frame_number": frame_no,
            "surface_id": surface,
            "command_buffer": buffer_id,
            "display": raw(scan, "display-name"),
            "submission_start_trace_ns": int(raw(submission, "start")),
            "submission_duration_ns": int(raw(submission, "duration")),
        })
    return links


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
        if name == "input":
            steps = command["steps"]
            expected_tools = [["click"], ["type_text"], ["click"], ["click"]]
            if (len(steps) != len(expected_tools)
                    or [list(step) for step in steps] != expected_tools
                    or steps[1]["type_text"].get("text") != "X"
                    or steps[1]["type_text"].get("delivery_mode") != "foreground"
                    or command["pid"] != frames["pid"]
                    or command["window_id"] != frames["window_id"]):
                raise ValueError("输入操作步骤不是已登记的首段输入与模式切换序列")
            key_positions = [index for index, kind in enumerate(kinds) if kind in (10, 11)]
            if (len(key_positions) != 2 or key_positions[1] != key_positions[0] + 1
                    or kinds[key_positions[0]] != 10 or kinds[key_positions[1]] != 11):
                raise ValueError(f"目标进程未收到预期文本按键事件序列：{kinds}")
            click_kinds = kinds[:key_positions[0]] + kinds[key_positions[1] + 1:]
            if (len(click_kinds) != 14
                    or any(click_kinds[index:index + 2] != [1, 2]
                           for index in range(0, len(click_kinds), 2))):
                raise ValueError(f"目标进程的输入序列含非预期事件：{kinds}")
            times = [event["observed_uptime_ns"] for event in events]
            if (any(not frames["capture_ready_ns"] <= when <= frames["capture_stopped_ns"]
                    or not client["begin_ns"] <= when <= client["end_ns"] for when in times)
                    or any(a >= b for a, b in zip(times, times[1:]))):
                raise ValueError("目标事件时钟乱序或落在已登记驱动区间外")
            return times[key_positions[0]], frames["capture_stopped_ns"], events, "cua-pid-event-tap"
        if name == "scroll" and len(command["steps"]) == 1:
            if (list(command["steps"][0]) != ["scroll"] or command["pid"] != frames["pid"]
                    or command["window_id"] != frames["window_id"]
                    or not kinds or any(kind != 22 for kind in kinds)):
                raise ValueError(f"目标进程未收到预期滚轮事件序列：{kinds}")
            times = [event["observed_uptime_ns"] for event in events]
            if (any(not frames["capture_ready_ns"] <= when <= frames["capture_stopped_ns"]
                    or not client["begin_ns"] <= when <= client["end_ns"] for when in times)
                    or any(a >= b for a, b in zip(times, times[1:]))):
                raise ValueError("目标事件时钟乱序或落在已登记驱动区间外")
            return times[0], frames["capture_stopped_ns"], events, "cua-pid-event-tap"
        if name == "switch-source" and len(command["steps"]) == 1:
            if (list(command["steps"][0]) != ["click"] or command["pid"] != frames["pid"]
                    or command["window_id"] != frames["window_id"]
                    or kinds not in ([1, 2], [1, 2, 1, 2])):
                raise ValueError(f"目标进程未收到预期点击事件序列：{kinds}")
            times = [event["observed_uptime_ns"] for event in events]
            if (any(not frames["capture_ready_ns"] <= when <= frames["capture_stopped_ns"]
                    or not client["begin_ns"] <= when <= client["end_ns"] for when in times)
                    or any(a >= b for a, b in zip(times, times[1:]))):
                raise ValueError("目标事件时钟乱序或落在已登记驱动区间外")
            return times[0], frames["capture_stopped_ns"], events, "cua-pid-event-tap"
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


def select_operation_frame(presentation, tables, pid, process_name, bracket, operation):
    """在显示区间内选唯一应用帧，并校验操作模式与文档版本身份。

    WindowServer 的显示时间落在 displayed-surfaces-interval 的
    [start, start + duration] 内，而不是恰好等于扫描起点；因此用应用帧
    的 display interval 与内容帧的显示时刻区间求交，而不是拿起点做点匹配。
    """
    matches = []
    for row in presentation:
        for link in frame_links(tables, pid, process_name, row["frame_id"]):
            display_end = link["display_start_trace_ns"] + link["display_duration_trace_ns"]
            if link["display_start_trace_ns"] <= bracket[1] and display_end >= bracket[0]:
                matches.append((row, link))
    candidates = [link for _, link in matches]
    if len(matches) != 1:
        return None, candidates
    app_frame = matches[0][0]
    expected_mode = "source" if operation == "switch-source" else "visual"
    if app_frame["mode"] != expected_mode:
        raise ValueError("应用帧记录的模式与已登记操作不一致")
    if app_frame["document_seq"] < 1:
        raise ValueError("应用帧记录缺少文档身份")
    if operation == "input" and app_frame["revision"] < 1:
        raise ValueError("输入操作的应用帧未记录文档修订变化")
    return app_frame, candidates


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
    fixture_changed = launch["fixture_sha256"] != finish["fixture_sha256_after"]
    if (fixture_changed != (name == "input")
            or sha256(evidence_file(output, launch["fixture_file"])) != finish["fixture_sha256_after"]):
        raise ValueError("夹具字节变化与已登记操作不一致")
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
    after = [frame for frame in content if frame["content_sha256"] == result
             and trigger_ns < frame["display_ns"] < end_ns]
    if not before or not after:
        raise ValueError("未取得与已登记操作有因果顺序的前后语义帧")
    hashes = {label: sha256(evidence_file(output, f"frames/content-{label}.png"))
              for label in (baseline, result)}
    offset_min, offset_max = clock_offsets(clocks)
    trace_start = toc["start_epoch_ns"]
    presentation_path = evidence_file(output, "presentation.tsv") if (output / "presentation.tsv").is_file() else None
    if presentation_path is None:
        raise ValueError("旧记录缺少 presentation.tsv，无法进行应用帧归属")
    presentation = load_presentation(presentation_path)
    table_paths = {name: output / f"trace/{name}.xml"
                   for name in ("assignment", "request", "display", "submissions")}
    missing = sorted(path.name for path in table_paths.values() if not path.is_file())
    if missing:
        raise ValueError("旧记录缺少 Metal 表，无法进行应用帧归属：" + ", ".join(missing))
    tables = load_tables({name: evidence_file(output, f"trace/{name}.xml")
                          for name in table_paths})

    def bracket_for(frame):
        return (frame["display_ns"] + offset_min - trace_start - TRACE_UNCERTAINTY_NS,
                frame["display_ns"] + offset_max - trace_start)

    # 同一后态可能连续出现在多个 WindowServer 内容帧。按时间顺序取第一个
    # 能与唯一应用帧/Metal 区间闭合的帧；前后语义仍以内容哈希和事件区间判定。
    result_frame = after[0]
    bracket = bracket_for(result_frame)
    app_frame, candidates = select_operation_frame(
        presentation, tables, pid, toc["process_name"], bracket, name)
    for candidate_frame in after:
        candidate_bracket = bracket_for(candidate_frame)
        candidate_app, candidate_links = select_operation_frame(
            presentation, tables, pid, toc["process_name"], candidate_bracket, name)
        if len(candidate_links) == 1:
            result_frame, bracket = candidate_frame, candidate_bracket
            app_frame, candidates = candidate_app, candidate_links
            break
    summary = {
        "schema": "aline-m6-mode-switch-trace/v1", "pid": pid, "window_id": frames["window_id"],
        "measurement_scope": "diagnostic-only",
        "capture_scope": frames.get("capture_scope", "desktop-independent-window"),
        "event_clock_boundary": ("target-pid-listen-only-tap-observed"
                                 if delivery == "cua-pid-event-tap" else "pid-directed-post-return"),
        "content_png_sha256": hashes, "windowserver_before": before[-1],
        "windowserver_after": result_frame, "result_content_frames": len(after),
        "metal_trace_match_interval_ns": bracket, "metal_toc_uncertainty_ns": TRACE_UNCERTAINTY_NS,
        "utc_minus_uptime_interval_ns": [offset_min, offset_max], "events": events,
        "event_delivery": delivery, "operation": name, "trigger_uptime_ns": trigger_ns,
        "trace_sha256": {name: table["sha256"] for name, table in tables.items()},
        "trace_toc_sha256": sha256(toc_path),
        "presentation_sha256": sha256(presentation_path),
        "app_frame": ({field: app_frame[field] for field in PRESENTATION_FIELDS}
                      if app_frame is not None else None),
        "candidates": candidates, "evidence_linked": len(candidates) == 1,
    }
    output_file = output / f"alignment-{name}.json"
    with output_file.open("x", encoding="utf-8") as handle:
        json.dump(summary, handle, ensure_ascii=False, indent=2)
        handle.write("\n")
    if len(candidates) != 1:
        raise ValueError(f"已确认的窗口内容帧对应 {len(candidates)} 个应用帧/Metal 候选，不能归属")
    return summary


def self_test():
    """合成表验证标签唯一匹配与拒绝路径；不声称取得真实呈现证据。"""
    cases = []

    def record_case(name, kind, function):
        try:
            function()
        except Exception as error:  # 自测收集全部失败，不中断后续用例
            cases.append({"name": name, "kind": kind, "passed": False,
                          "error": type(error).__name__ + ": " + str(error)})
        else:
            cases.append({"name": name, "kind": kind, "passed": True})

    def cell(value):
        return {"raw": str(value), "fmt": str(value)}

    def text(value):
        return {"raw": "", "fmt": value}

    def tables():
        return {
            "submissions": {"rows": [{
                "start": cell(900_000), "duration": cell(50_000),
                "process": text("aline (4242)"),
                "event-label": text('Committed "aline-frame-7" with 1 encoders'),
                "cmdbuffer-id": cell(9001),
            }]},
            "assignment": {"rows": [{
                "cmdbuffer-id": cell(9001), "commit-time": cell(1_000_000),
                "frame-number": cell(12), "present-surface-id": cell(33),
                "pid": cell(4242), "has-present": cell(1),
            }]},
            "request": {"rows": [{
                "cmdbuffer-id": cell(9001), "surface-id": cell(33),
                "timestamp": cell(1_000_500), "process": text("aline (4242)"),
                "thread": text("Main Thread"),
            }]},
            "display": {"rows": [{
                "start": cell(1_100_000), "duration": cell(50_000),
                "cpu-to-display-latency": cell(100_000),
                "event-label": text(""), "display-name": cell("Built-in"),
            }]},
        }

    def presentation_rows(mode="source", document_seq=1):
        return [{
            "frame_id": 7, "elapsed_ns": 120, "utc_ns": 1_700_000_000_000,
            "document_seq": document_seq, "revision": 0, "mode": mode,
            "viewport_width": 960.0, "viewport_height": 672.0, "window_id": 9,
        }]

    def selection_accept(operation, mode):
        row, candidates = select_operation_frame(
            presentation_rows(mode), tables(), 4242, "aline", (880_000, 1_200_000), operation)
        assert row is not None and row["frame_id"] == 7 and len(candidates) == 1

    def selection_rejects_mode(operation, mode):
        try:
            select_operation_frame(
                presentation_rows(mode), tables(), 4242, "aline", (880_000, 1_200_000), operation)
        except ValueError:
            return
        raise AssertionError("操作模式不匹配被接受")

    def selection_rejects_outside_bracket():
        row, candidates = select_operation_frame(
            presentation_rows("source"), tables(), 4242, "aline", (1_200_001, 1_300_000), "switch-source")
        assert row is None and candidates == []

    def selection_rejects_missing_document():
        try:
            select_operation_frame(
                presentation_rows("source", document_seq=0), tables(), 4242, "aline",
                (880_000, 1_200_000), "switch-source")
        except ValueError:
            return
        raise AssertionError("缺少文档身份的应用帧被接受")

    def selection_requires_input_revision():
        try:
            select_operation_frame(
                presentation_rows("visual", document_seq=1), tables(), 4242, "aline",
                (880_000, 1_200_000), "input")
        except ValueError:
            return
        raise AssertionError("输入操作未校验文档版本")

    def event_window_input_accept():
        root = Path(tempfile.mkdtemp(prefix="aline-m6-input-event-test-"))
        (root / "frames").mkdir()
        steps = [
            {"click": {"x": 600, "y": 346}},
            {"type_text": {"text": "X", "delivery_mode": "foreground"}},
            {"click": {"x": 319, "y": 75}},
            {"click": {"x": 230, "y": 75}},
        ]
        kinds = [1, 2, 1, 2, 1, 2, 10, 11] + [1, 2] * 4
        times = [1_000_000 + index * 1_000 for index in range(len(kinds))]
        write_json(root / "frames/events.json", {
            "schema": "aline-m6-pid-event-observation/v1", "failed": False,
            "pid": 4242, "window_id": 9, "clock": "CLOCK_UPTIME_RAW",
            "events": [{"event_type": kind, "observed_uptime_ns": when}
                       for kind, when in zip(kinds, times)],
        })
        write_json(root / "cua-client-window.json", {"begin_ns": 900_000, "end_ns": 1_100_000})
        write_json(root / "cua-actions.command.json",
                   {"pid": 4242, "window_id": 9, "steps": steps})
        frames = {"pid": 4242, "window_id": 9, "capture_ready_ns": 800_000,
                  "capture_stopped_ns": 1_200_000}
        trigger, end, events, delivery = event_window(
            root, lambda path: json.loads((root / path).read_text()), frames, "input")
        assert trigger == times[6] and end == 1_200_000 and len(events) == len(kinds)
        assert delivery == "cua-pid-event-tap"

    def event_window_input_rejects_wrong_steps():
        root = Path(tempfile.mkdtemp(prefix="aline-m6-input-event-test-"))
        (root / "frames").mkdir()
        kinds = [1, 2, 1, 2, 1, 2, 10, 11] + [1, 2] * 4
        times = [1_000_000 + index * 1_000 for index in range(len(kinds))]
        write_json(root / "frames/events.json", {
            "schema": "aline-m6-pid-event-observation/v1", "failed": False,
            "pid": 4242, "window_id": 9, "clock": "CLOCK_UPTIME_RAW",
            "events": [{"event_type": kind, "observed_uptime_ns": when}
                       for kind, when in zip(kinds, times)],
        })
        write_json(root / "cua-client-window.json", {"begin_ns": 900_000, "end_ns": 1_100_000})
        write_json(root / "cua-actions.command.json",
                   {"pid": 4242, "window_id": 9, "steps": [{"click": {"x": 1, "y": 2}}]})
        frames = {"pid": 4242, "window_id": 9, "capture_ready_ns": 800_000,
                  "capture_stopped_ns": 1_200_000}
        try:
            event_window(root, lambda path: json.loads((root / path).read_text()), frames, "input")
        except ValueError:
            return
        raise AssertionError("输入操作混入非按键步骤被接受")

    def event_window_input_rejects_extra_click():
        root = Path(tempfile.mkdtemp(prefix="aline-m6-input-event-test-"))
        (root / "frames").mkdir()
        steps = [
            {"click": {"x": 600, "y": 346}},
            {"type_text": {"text": "X", "delivery_mode": "foreground"}},
            {"click": {"x": 319, "y": 75}},
            {"click": {"x": 230, "y": 75}},
        ]
        kinds = [1, 2, 1, 2, 1, 2, 10, 11] + [1, 2] * 5
        times = [1_000_000 + index * 1_000 for index in range(len(kinds))]
        write_json(root / "frames/events.json", {
            "schema": "aline-m6-pid-event-observation/v1", "failed": False,
            "pid": 4242, "window_id": 9, "clock": "CLOCK_UPTIME_RAW",
            "events": [{"event_type": kind, "observed_uptime_ns": when}
                       for kind, when in zip(kinds, times)],
        })
        write_json(root / "cua-client-window.json", {"begin_ns": 900_000, "end_ns": 1_100_000})
        write_json(root / "cua-actions.command.json",
                   {"pid": 4242, "window_id": 9, "steps": steps})
        frames = {"pid": 4242, "window_id": 9, "capture_ready_ns": 800_000,
                  "capture_stopped_ns": 1_200_000}
        try:
            event_window(root, lambda path: json.loads((root / path).read_text()), frames, "input")
        except ValueError:
            return
        raise AssertionError("输入操作多出未登记点击被接受")

    def event_window_single_operation(operation, steps, kinds):
        root = Path(tempfile.mkdtemp(prefix="aline-m6-single-event-test-"))
        (root / "frames").mkdir()
        times = [1_000_000 + index * 1_000 for index in range(len(kinds))]
        write_json(root / "frames/events.json", {
            "schema": "aline-m6-pid-event-observation/v1", "failed": False,
            "pid": 4242, "window_id": 9, "clock": "CLOCK_UPTIME_RAW",
            "events": [{"event_type": kind, "observed_uptime_ns": when}
                       for kind, when in zip(kinds, times)],
        })
        write_json(root / "cua-client-window.json", {"begin_ns": 900_000, "end_ns": 1_100_000})
        write_json(root / "cua-actions.command.json",
                   {"pid": 4242, "window_id": 9, "steps": steps})
        frames = {"pid": 4242, "window_id": 9, "capture_ready_ns": 800_000,
                  "capture_stopped_ns": 1_200_000}
        trigger, end, events, delivery = event_window(
            root, lambda path: json.loads((root / path).read_text()), frames, operation)
        assert trigger == times[0] and end == 1_200_000 and len(events) == len(kinds)
        assert delivery == "cua-pid-event-tap"

    def event_window_scroll_only_accept():
        event_window_single_operation(
            "scroll", [{"scroll": {"x": 840, "y": 550, "direction": "down", "amount": 2}}],
            [22, 22, 22])

    def event_window_switch_only_accept():
        event_window_single_operation(
            "switch-source", [{"click": {"x": 319, "y": 75}}], [1, 2])

    def presentation_file(lines):
        root = Path(tempfile.mkdtemp(prefix="aline-m6-presentation-test-"))
        path = root / "presentation.tsv"
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")
        return path

    def presentation_accept():
        path = presentation_file([
            "\t".join(PRESENTATION_FIELDS),
            "7\t120\t1700000000000\t1\t5\tsource\t960\t672\t9",
        ])
        rows = load_presentation(path)
        assert rows[0]["frame_id"] == 7 and rows[0]["mode"] == "source"

    def presentation_reject_duplicate():
        path = presentation_file([
            "\t".join(PRESENTATION_FIELDS),
            "7\t1\t2\t1\t5\tvisual\t960\t672\t9",
            "7\t1\t2\t1\t5\tvisual\t960\t672\t9",
        ])
        try:
            load_presentation(path)
        except ValueError:
            return
        raise AssertionError("重复帧号被接受")

    def presentation_reject_truncated():
        path = presentation_file([
            "\t".join(PRESENTATION_FIELDS),
            "7\t1\t2\t1\t5\tvisual\t960\t672\t9",
            "truncated=true",
        ])
        try:
            load_presentation(path)
        except ValueError:
            return
        raise AssertionError("截断记录被接受")

    def link_accept():
        links = frame_links(tables(), 4242, "aline", 7)
        assert len(links) == 1
        assert links[0]["command_buffer"] == "9001"
        assert links[0]["frame_number"] == 12 and links[0]["surface_id"] == 33
        assert links[0]["scan_trace_ns"] == 1_100_000

    def link_missing_label_rejected():
        data = tables()
        data["submissions"]["rows"][0]["event-label"] = text('Committed "Command Buffer 0" with 1 encoders')
        assert frame_links(data, 4242, "aline", 7) == []

    def link_duplicate_label_rejected():
        data = tables()
        duplicate = dict(data["submissions"]["rows"][0])
        duplicate["cmdbuffer-id"] = cell(9002)
        data["submissions"]["rows"].append(duplicate)
        try:
            frame_links(data, 4242, "aline", 7)
        except ValueError:
            return
        raise AssertionError("重复标签被接受")

    def link_wrong_pid_rejected():
        data = tables()
        data["submissions"]["rows"][0]["process"] = text("other (9000)")
        assert frame_links(data, 4242, "aline", 7) == []

    def link_not_presented_rejected():
        data = tables()
        data["assignment"]["rows"][0]["has-present"] = cell(0)
        assert frame_links(data, 4242, "aline", 7) == []

    def link_duplicate_request_rejected():
        data = tables()
        duplicate = dict(data["request"]["rows"][0])
        duplicate["timestamp"] = cell(1_000_600)
        data["request"]["rows"].append(duplicate)
        try:
            frame_links(data, 4242, "aline", 7)
        except ValueError:
            return
        raise AssertionError("重复 CA 请求被接受")

    def link_conflicting_identity_label_rejected():
        data = tables()
        data["display"]["rows"][0]["event-label"] = text(
            "Surface 97 (aline (4242):Frame 11:Surface 33)")
        assert frame_links(data, 4242, "aline", 7) == []

    def link_prefix_identity_rejected():
        data = tables()
        data["display"]["rows"] = [{
            "start": cell(1_100_000), "duration": cell(50_000),
            "cpu-to-display-latency": cell(99_999),
            "event-label": text("aline (4242):Frame 12:Surface 330"),
            "display-name": cell("Built-in"),
        }]
        assert frame_links(data, 4242, "aline", 7) == []

    def selection_accepts_display_interval_overlap():
        # 内容帧显示时刻可落在 displayed-surfaces-interval 的扫描起点之后，
        # 只要时间落在 [start, start + duration] 内，就不该用点匹配拒绝。
        row, candidates = select_operation_frame(
            presentation_rows("source"), tables(), 4242, "aline",
            (1_101_000, 1_102_000), "switch-source")
        assert row is not None and len(candidates) == 1

    record_case("presentation.tsv 正例可读取", "accept", presentation_accept)
    record_case("重复帧号必须拒绝", "reject", presentation_reject_duplicate)
    record_case("截断行必须拒绝", "reject", presentation_reject_truncated)
    record_case("标签唯一帧闭合 assignment/request/display", "accept", link_accept)
    record_case("缺标签帧不得归属", "reject", link_missing_label_rejected)
    record_case("重复标签必须拒绝", "reject", link_duplicate_label_rejected)
    record_case("错 PID 标签不得归属", "reject", link_wrong_pid_rejected)
    record_case("未显示 assignment 不得归属", "reject", link_not_presented_rejected)
    record_case("重复 CA 请求必须拒绝", "reject", link_duplicate_request_rejected)
    record_case("冲突身份标签不得用 commit 回退", "reject",
                link_conflicting_identity_label_rejected)
    record_case("Surface 前缀不得误匹配", "reject", link_prefix_identity_rejected)
    record_case("显示扫描区间内而非起点才能匹配", "accept",
                selection_accepts_display_interval_overlap)
    record_case("switch-source 应用帧唯一匹配", "accept",
                lambda: selection_accept("switch-source", "source"))
    record_case("scroll 应用帧唯一匹配", "accept",
                lambda: selection_accept("scroll", "visual"))
    record_case("switch-source 模式不符必须拒绝", "reject",
                lambda: selection_rejects_mode("switch-source", "visual"))
    record_case("scroll 模式不符必须拒绝", "reject",
                lambda: selection_rejects_mode("scroll", "source"))
    record_case("显示区间外应用帧不得归属", "reject", selection_rejects_outside_bracket)
    record_case("无文档身份应用帧必须拒绝", "reject", selection_rejects_missing_document)
    record_case("输入操作必须校验文档版本", "reject", selection_requires_input_revision)
    record_case("输入按键序列可建立触发区间", "accept", event_window_input_accept)
    record_case("输入操作混入非按键步骤必须拒绝", "reject", event_window_input_rejects_wrong_steps)
    record_case("输入操作多出未登记点击必须拒绝", "reject", event_window_input_rejects_extra_click)
    record_case("纯滚轮操作可建立触发区间", "accept", event_window_scroll_only_accept)
    record_case("纯切换点击可建立触发区间", "accept", event_window_switch_only_accept)

    failed = [case for case in cases if not case["passed"]]
    print("m6-mode-switch-trace self-test: %d/%d 通过" % (len(cases) - len(failed), len(cases)))
    for case in failed:
        print("  - " + case["name"] + ": " + case.get("error", ""))
    return 0 if not failed else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="command", required=True)
    collect = subcommands.add_parser("capture")
    collect.add_argument("--build", type=Path, required=True)
    collect.add_argument("--fixture", type=Path, required=True)
    collect.add_argument("--xy", type=float, nargs=2, required=True)
    collect.add_argument("--via-cua", action="store_true")
    collect.add_argument("--display-backed", action="store_true")
    collect.add_argument("--operation", choices=("switch-source", "scroll", "input", "switch-scroll"), default="switch-source")
    collect.add_argument("--output-dir", type=Path)
    align = subcommands.add_parser("match")
    align.add_argument("output", type=Path)
    align.add_argument("--before-content", required=True)
    align.add_argument("--after-content", required=True)
    align.add_argument("--operation", choices=("switch-source", "scroll", "input"), default="switch-source")
    subcommands.add_parser("self-test")
    args = parser.parse_args()
    try:
        if args.command == "capture":
            if sys.platform != "darwin":
                raise ValueError("窗口帧采集仅支持 macOS")
            if args.display_backed and not args.via_cua:
                raise ValueError("显示器流只支持 --via-cua 的指定窗口操作")
            output = output_directory("m6-v05-native", args.output_dir)
            print(output.relative_to(ROOT), flush=True)
            capture(args.build, args.fixture, *args.xy, output, args.via_cua, args.display_backed,
                    args.operation)
        elif args.command == "self-test":
            return self_test()
        else:
            match(require_validation_path(args.output), args.before_content, args.after_content, args.operation)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        print(f"模式切换帧归属失败：{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
