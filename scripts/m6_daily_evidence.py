"""复核 V-05 日常编辑单次采集；重读原始探针、构建与 Metal 表，不调用应用。

只返回独立的诊断记录，不生成可混入发布汇总的样本。单次进程内预热与
撤销不进入操作统计；任一失败由探针整体报错，外部也必须检查 done。
"""
from __future__ import annotations

import hashlib
import re

from check_m6_v05_records import checked_file, evidence_file, json_object, require
from evidence_paths import normalize_record
from m1_trace_metrics import TRACE_UNCERTAINTY_NS, load_tables, parse_toc, parse_tsv
from m1_trace_record import MARKER, TABLES, build_export_argv, build_record_argv, sha256
from m6_mode_switch_trace import frame_links, load_presentation, raw, submission_for_frame
from m6_daily_metrics import process_peak, stall
from m6_visible_evidence import validate_visible
from m6_scroll_evidence import geometry, scroll_displays
from m6_async_seal import METHOD, FIND_METHOD, FIND_STAGES, validate_seal, validate_segments
from m6_daily_calibration import check_empty_control, startup_receipt, trace_control
from sample_m1_performance import TRACE_TIME_LIMIT, _require_activation, _require_display_ready, fixed_utf8
from validation_output import ROOT

SCHEMA = "aline-m6-daily-pair/v3"
SIZES = {"32KiB": 32768, "128KiB": 131072}
DAILY_OPS = ("open", "input:12:X", "commit", "find:Section", "switch:source",
             "find:Section", "switch:visual", "undo-all")
# 名称、可观察模式（提交只测引擎处理）、版本、原始分段。
EXPECTED = (
    ("open", "visual", 0, "queue_wait"),
    ("input", "visual", 0, "text_processing"),
    ("commit", None, 1, "block_commit"),
    ("find", "visual", 1, "find_processing"),
    ("switch-source", "source", 1, "mode_switch"),
    ("find", "source", 1, "find_processing"),
    ("switch-visual", "visual", 1, "mode_switch"),
)


def spec(kind, condition):
    """计划保留占位符；运行时只替换为相对仓库路径。"""
    require(kind in ("cold", "hot") and condition in SIZES, "条件或温度无效")
    ops = ";".join(DAILY_OPS)
    warmup = f"warm|{condition}|hot|0|fixture.md|warmup|{ops}|visual\n" if kind == "hot" else ""
    return warmup + f"measured|{condition}|{kind}|1|fixture.md|perf|{ops}|visual\n"


def materialize(plan_data, kind, directory):
    path = (directory / "fixture.md").relative_to(ROOT).as_posix()
    require(not any(c in path for c in "|\n\r\t"), "规格路径含分隔符")
    spec = plan_data["cases"][kind].replace("|fixture.md|", f"|{path}|")
    if "prior_sha256" in plan_data:
        prior = (directory / "prior.md").relative_to(ROOT).as_posix()
        spec = spec.replace("|prior.md|", f"|{prior}|")
    return spec


def plan(manifest_path, condition):
    manifest = json_object(manifest_path)
    require(manifest["schema"] == "aline-m6-v05-fixtures/v1"
            and manifest["path_base"] == "evidence-root", "M6 夹具清单格式不符")
    sample = "m1-performance-" + condition
    scenario = f"daily-edit-{SIZES[condition] // 1024}k-cold-hot"
    entries = [r for r in manifest["scenarios"] if r["id"] == scenario]
    require(len(entries) == 1 and entries[0]["sample"] == sample
            and entries[0]["temperature"] == ["cold", "hot"]
            and entries[0]["mode"] == "visual", "夹具未按日常冷热场景登记")
    item = manifest["samples"][sample]
    data = checked_file(manifest_path.parent.parent, item, sample, {}).read_bytes()
    require(len(data) == item["size_bytes"] == SIZES[condition]
            and data == fixed_utf8(b"## Section\n\nalpha beta gamma delta epsilon.\n\n", len(data)),
            "日常编辑夹具与固定样本不符")
    changed = data[:12] + b"X" + data[12:]
    return data, {
        "schema": SCHEMA, "scenario": scenario, "condition": condition,
        "temperature_scope": {"cold": "fresh-process-no-prior-document-open",
                              "hot": "same-process-complete-document-warmup",
                              "render_control": "empty-window-after-trace-attach",
                              "application_startup": "separate-spawn-to-probe-ready-not-first-present",
                              "filesystem_cache": "uncontrolled-fixture-read-and-copied-by-host"},
        "fixture_sha256": item["sha256"], "manifest_sha256": sha256(manifest_path),
        "expected_edit_sha256": hashlib.sha256(changed).hexdigest(),
        "expected_matches": changed.count(b"Section"),
        "cases": {kind: spec(kind, condition) for kind in ("cold", "hot")},
        "release_matrix_complete": False, "diagnostic_only": True,
    }


def validate_probe(rows, launch, plan_data):
    pid, kind, run_id = launch["pid"], launch["temperature"], launch["run_id"]
    require(type(pid) is int and pid > 0 and run_id and rows and rows[0] == {
        "kind": "run", "run_id": run_id, "app_sha256": launch["binary_sha256"],
        "spec_sha256": launch["spec_sha256"], "pid": str(pid)}, "探针运行/进程/构建/规格身份不符")
    steps = plan_data.get("steps", EXPECTED)
    layouts = [row for row in rows if row["kind"] == "stage"]
    rows = [row for row in rows if row["kind"] != "stage"]
    kinds = [row["kind"] for row in rows]
    require(kinds == ["run", "gate", "empty-calibration"] + ["op"] * len(steps) + ["case", "method", "done"],
            "探针记录缺失、重复、乱序或存在预热/操作错误")
    gate = rows[1]
    require(gate["kind"] == "gate" and gate["pid"] == str(pid) and gate["run_id"] == run_id,
            "gate 未绑定目标运行与 PID")
    case = rows[-3]
    require(case["final_captured"] == "true" and case["final_revision"] == str(plan_data.get("final_revision", 2))
            and case["expect"] == plan_data.get("expect", "Visual")
            and case["open_mode"] == plan_data.get("open_mode", "Visual")
            and case["final_mode"] == plan_data.get("final_mode", "Visual")
            and case["final_file"] == "measured.final.bin", "预期版本、模式或内存文件不符")
    operations = [r for r in rows if r["kind"] == "op"]
    require(all((r["run_id"], r["case"], r["condition"], r["temperature"], r["sample_id"])
                == (run_id, "measured", plan_data["condition"], kind, "1")
                for r in [case] + operations + layouts), "探针用例身份不符（禁止纳入预热）")
    require(case["open_behavior"] == plan_data.get("open_behavior", "applied mode=visual feedback=none"),
            "打开结果不符")
    if "threshold_bytes" in plan_data:
        require(case["threshold_bytes"] == str(plan_data["threshold_bytes"]), "生效阈值与隔离配置不符")
    require(rows[-1] == {"kind": "done"}, "完成标记无效")
    require(len(layouts) == sum(3 if name == "scroll" else int(mode is not None) for name, mode, _, _ in steps),
            "显示操作缺少独立布局分段或混入预热")
    layouts = iter(layouts)
    previous_end = int(gate["epoch_ns"])
    require(previous_end > 0, "gate 未激活")
    for index, (row, (name, mode, revision, stage)) in enumerate(zip(operations, steps)):
        require((int(row["op_index"]), row["op"], row["status"], int(row["revision"]))
                == (index, name, "ok", revision), "探针操作或版本不符")
        start, end = int(row["trigger_epoch_ns"]), int(row["action_end_epoch_ns"])
        require(previous_end < start < end and int(row["window_id"]) > 0, "探针时钟或窗口不符")
        cutoff = int(row["display_cutoff_epoch_ns"])
        if mode is None:
            require(cutoff == end and row["display_turns"] == "0" and not row["candidate_frames"],
                    "非显示操作不能冒充显示屏障")
        else:
            require(end < cutoff and row["display_turns"] == "6", "提交不是呈现，缺少完整帧屏障")
        previous_end = cutoff
        prefix = "stage_" + stage + "_"
        a, b, duration = (int(row[prefix + key]) for key in
                          ("started_epoch_ns", "finished_epoch_ns", "duration_ns"))
        require(start <= a <= b <= end and duration > 0
                and abs(b - a - duration) <= TRACE_UNCERTAINTY_NS, "原始计时分段越界或时长不符")
        if name == "open":
            expected_open = "applied mode=visual feedback=none" if plan_data.get("change_threshold") else case["open_behavior"]
            require(row["behavior"] == expected_open, "打开模式不符")
        elif name == "set-threshold":
            require(plan_data["change_threshold"] and not plan_data["performance"] and index == 1
                    and row["behavior"] == "settings-published old=4194304 new=1048576 current=visual unchanged",
                    "设置更改未通过发布或错误改变了当前文档")
        elif name == "reopen":
            require(plan_data["change_threshold"] and index == 2 and row["behavior"] == case["open_behavior"],
                    "设置更改后重开模式或提示不匹配")
        elif name == "position-source":
            at, _ = plan_data["edits"][str(index + 1)]
            require(mode == "source" and row["behavior"] == f"source-position at={at}", "源码输入前定位不符")
        elif name in ("input", "replace"):
            require(row["behavior"] == f"mode={mode} revision={revision}", "输入模式不符")
        elif name == "stale-result":
            require(row["behavior"] == f"stale-rejected old-search=1 revision={revision}", "旧查找结果未拒绝")
        elif name.startswith("scroll"):
            geometry(row, plan_data.get("scroll_surfaces", {}).get(mode))
        elif name == "cross-block":
            require(mode == "visual" and revision == 1 and row["behavior"] == "visual-retarget target=3 revision=1",
                    "未证实切到段落外的标题并提交原草稿")
        elif name == "commit":
            if "seal_method" in plan_data or row["behavior"].startswith("native-seal"):
                require(plan_data.get("seal_method", METHOD) == METHOD, "封口方法不匹配")
                validate_seal(row)
            else:
                # v8/v9 的旧版单独复算：只认可同步探针事实，不合并入新版矩阵。
                require(row["behavior"] == "outcome=Committed { revision: DocumentRevision(1) } revision=1",
                        "块未提交")
        elif name.startswith("switch-"):
            require(row["behavior"] == f"mode={mode}", "切换模式不符")
        elif name == "find":
            if "find_method" in plan_data:
                require(plan_data["find_method"] == FIND_METHOD, "查找必须通过原生面板")
                validate_segments(row, FIND_METHOD, "find_processing", FIND_STAGES)
            if "hits" in plan_data:
                count, left, right = plan_data["hits"][str(index)]
                expected = f"matches={count} mode={mode} hit={left}:{right} selection={left}:{right}"
            else:
                expected = f'matches={plan_data["expected_matches"]} mode={mode}'
            require(row["behavior"] == expected, "查找命中数、原文选区或模式不符")
        if mode is None:
            require(row["frames"] == "", "块提交不能冒充显示操作")
        else:
            anchors = row["frames"].split(",")
            candidates = row["candidate_frames"].split(",")
            require(len(anchors) == (3 if name == "scroll" else 1)
                    and all(re.fullmatch(r"[1-9][0-9]*", value) for value in anchors + candidates)
                    and candidates[0] == anchors[0] and all(anchor in candidates for anchor in anchors),
                    "应用帧号无效或重绘替换了提交锚点")
            previous_layout = start
            for _ in anchors:
                layout = next(layouts)
                require(layout["stage"] == "first_layout" and layout["timing_clock"] == "instant-monotonic"
                        and layout["timing_origin"] == "measured-boundaries"
                        and previous_layout <= int(layout["started_epoch_ns"]) <= int(layout["epoch_ns"]) <= end
                        and int(layout["finished_monotonic_ns"]) - int(layout["started_monotonic_ns"])
                        == int(layout["duration_ns"]) > 0, "布局分段未绑定到操作")
                previous_layout = int(layout["epoch_ns"])
    require(len({r["window_id"] for r in operations}) == 1, "操作跨越多个窗口")
    return int(gate["epoch_ns"]), operations, rows[2]


def trace_inputs(directory, pid, gate_ns):
    done = json_object(evidence_file(directory, "trace.done.json"))
    marker = json_object(evidence_file(directory, "trace.recording.json"))
    trace = directory / "record.trace"
    record = normalize_record(build_record_argv(pid, trace, TRACE_TIME_LIMIT))
    require(done["schema"] == "aline-m1-trace-record/v1" and done["recording_started"] is True
            and done["exit_code"] == 0 and done["error"] is None
            and done["pid"] == pid and done["argv"] == record and done["marker"] == MARKER,
            "trace 收据或录制命令不符")
    require(done["output"] == normalize_record(str(trace)), "trace 录制目标不符")
    for name in ("stdout", "stderr"):
        checked_file(directory, {"path": f"trace.{name}", "sha256": done[name + "_sha256"]}, name, {})
    release_ns = int(evidence_file(directory, "gate").read_text())
    require(marker["schema"] == "aline-m1-trace-recording/v1" and marker["pid"] == pid
            and marker["argv"] == record and marker["marker"] == MARKER
            and done["started_epoch_ns"] <= marker["epoch_ns"] <= release_ns
            <= gate_ns <= done["finished_epoch_ns"], "trace 开始记录或 gate 时序不符")
    paths = {}
    for name, schema in {"toc": None, **TABLES}.items():
        receipt = json_object(evidence_file(directory, f"trace/{name}.command.json"))
        require(receipt["exit_code"] == 0
                and receipt["argv"] == normalize_record(build_export_argv(trace, schema)),
                f"{name} 导出命令或 trace 身份不符")
        paths[name] = checked_file(directory, {"path": f"trace/{name}.xml",
                                   "sha256": receipt["stdout_sha256"]}, name, {})
    toc = parse_toc(paths.pop("toc"))
    require(toc["pid"] == pid and toc["template"] == "Metal System Trace"
            and toc["process_name"] == "aline" and toc["start_epoch_ns"] < gate_ns,
            "trace TOC 目标、录制模板或起点不符")
    return toc, load_tables(paths)


def application_frames(presentation, operations, steps=EXPECTED):
    """应用帧可用于冒烟检验，不等同于 Metal 呈现。"""
    require(len(operations) == len(steps), "操作记录不完整")
    frames = {row["frame_id"]: row for row in presentation}
    require(len(frames) == len(presentation), "帧重复")
    seen, identity = set(), None
    for row, (_, mode, _, stage) in zip(operations, steps):
        if mode is None:
            continue
        start, end = int(row["trigger_epoch_ns"]), int(row["action_end_epoch_ns"])
        cutoff = int(row["display_cutoff_epoch_ns"])
        candidates = candidate_ids(row)
        anchor = candidates[0]
        ready = int(row[f"stage_{stage}_finished_epoch_ns"])
        require(anchor in frames and start <= ready <= frames[anchor]["utc_ns"] <= end,
                "提交锚点早于动作后态或晚于动作结束")
        require(all(ready <= frames[int(a)]["utc_ns"] <= end for a in row["frames"].split(",")),
                "帧锚点超出动作边界")
        # 不凭版本或相邻时间猜帧。只接受应用为该操作明确标记的连续自然重绘，
        # 不允许略过有歧义的中间帧、换文档、换窗口或借用下个操作的帧号。
        expected = [r["frame_id"] for r in presentation
                    if r["window_id"] == int(row["window_id"]) and r["frame_id"] >= anchor
                    and frames[anchor]["utc_ns"] <= r["utc_ns"] < cutoff]
        require(candidates == expected and candidates == sorted(set(candidates)), "操作候选帧有缺口、重复或乱序")
        previous = start
        for frame_id in candidates:
            require(frame_id not in seen and frame_id in frames, "帧身份重复或原始记录缺失")
            seen.add(frame_id)
            frame = frames[frame_id]
            key = (frame["document_seq"], frame["viewport_width"], frame["viewport_height"])
            if row["op"] == "reopen" and frame_id == anchor:
                require(identity is not None and key == (identity[0] + 1, *identity[1:]),
                        "重开没有产生同窗同视口的新文档")
                identity = key
            elif identity is None:
                identity = key
            require(frame["window_id"] == int(row["window_id"]) and key == identity
                    and frame["document_seq"] > 0 and frame["revision"] == int(row["revision"])
                    and frame["mode"] == mode and previous <= frame["utc_ns"] < cutoff,
                    "应用帧不是对应窗口/文档/版本/模式/视口的操作后态")
            previous = frame["utc_ns"]
    return frames


def candidate_ids(row):
    return [int(value) for value in row["candidate_frames"].split(",")]


def first_display(toc, tables, frames, row, buffers):
    """只跳过与本 PID 一一绑定、原始 Metal 明示未呈现的候选，不跳过证据缺失。"""
    pid = toc["pid"]
    origin = toc["start_epoch_ns"]
    cutoff = int(row["display_cutoff_epoch_ns"])
    previous = 0
    skipped = []
    selected = None
    previous_display = 0
    for frame_id in candidate_ids(row):
        frame = frames[frame_id]
        submission = submission_for_frame(tables, pid, frame_id)
        require(submission is not None, f"帧 {frame_id} 缺少同进程提交")
        buffer = raw(submission, "cmdbuffer-id")
        require(buffer.isdecimal() and buffer not in buffers, "缓冲身份无效或复用")
        buffers.add(buffer)
        assignments = [a for a in tables["assignment"]["rows"] if raw(a, "cmdbuffer-id") == buffer]
        require(len(assignments) == 1 and raw(assignments[0], "pid") == str(pid),
                f"帧 {frame_id} 缺少唯一同 PID assignment")
        assignment = assignments[0]
        commit = int(raw(assignment, "commit-time"))
        require(previous < commit and frame["utc_ns"] - TRACE_UNCERTAINTY_NS <= origin + commit < cutoff,
                "提交早于应用渲染、乱序或越过操作屏障")
        previous = commit
        if raw(assignment, "has-present") == "0":
            require(raw(assignment, "present-surface-id") == "0"
                    and not any(raw(r, "cmdbuffer-id") == buffer for r in tables["request"]["rows"]),
                    "未呈现标志与 surface 或 CA 请求矛盾")
            if selected is None:
                skipped.append({"frame_id": frame_id, "command_buffer": buffer, "has_present": False})
            continue
        links = frame_links(tables, pid, toc["process_name"], frame_id)
        require(len(links) == 1, f"帧 {frame_id} 没有唯一真实 Metal 显示区间")
        link = links[0]
        require(link["display_duration_trace_ns"] > 0 and link["display"], "显示器或显示时长无效")
        display = link["display_start_trace_ns"]
        require(origin + display < cutoff - TRACE_UNCERTAINTY_NS, "显示超出考虑时钟误差的操作边界")
        require(display > previous_display and (selected is None or link["display"] == selected[1]["display"]),
                "同一操作存在多义呈现、显示乱序或切换屏幕")
        previous_display = display
        if selected is None:
            selected = frame, link, skipped
    require(selected is not None, "已绑定的候选帧均未实际呈现")
    return selected


def link_operations(toc, tables, frames, operations, control_buffer, steps=EXPECTED, surfaces=None):
    # M1 的线程格式允许子串匹配；这里 42 不能匹配 421，显式进程与线程也不得互相矛盾。
    def belongs(row):
        pids = re.findall(r"\((\d+)\)", row["process"]["fmt"])
        pids += re.findall(r"pid:\s*(\d+)", row["thread"]["fmt"])
        return set(pids) == {str(toc["pid"])}
    tables = {**tables, "request": {"rows": [r for r in tables["request"]["rows"] if belongs(r)]}}
    buffers, result = {control_buffer}, []
    previous_display = 0
    for index, (row, (_, mode, _, stage)) in enumerate(zip(operations, steps)):
        start, end = int(row["trigger_epoch_ns"]), int(row["action_end_epoch_ns"])
        cutoff = int(row["display_cutoff_epoch_ns"])
        require(toc["start_epoch_ns"] <= start < end <= cutoff <= toc["end_epoch_ns"],
                "操作或显示屏障不在 trace 时间窗")
        item = {"op_index": index, "operation": row["op"], "trigger_epoch_ns": start,
                "stage": stage, "stage_duration_ns": int(row[f"stage_{stage}_duration_ns"])}
        if row["op"] == "commit" and row["behavior"].startswith("native-seal"):
            item["seal"] = validate_seal(row)
        if row["op"] == "find" and "stage_find_worker_duration_ns" in row:
            item["find"] = validate_segments(row, FIND_METHOD, "find_processing", FIND_STAGES)
        result.append(item)
        if mode is None:
            continue
        if row["op"].startswith("scroll"):
            surface = surfaces[mode] if surfaces is not None else None
            (frame, link, skipped), item["scroll"] = scroll_displays(
                toc, tables, frames, row, buffers, first_display, surface)
        else:
            frame, link, skipped = first_display(toc, tables, frames, row, buffers)
        display_ns = toc["start_epoch_ns"] + link["display_start_trace_ns"]
        require(max(previous_display, start + TRACE_UNCERTAINTY_NS) < display_ns
                < cutoff - TRACE_UNCERTAINTY_NS, "显示帧经过时钟误差后不能唯一归属到操作")
        item.update({"submitted_frame_id": int(row["frames"].split(",")[0]), "candidate_frames": candidate_ids(row),
                     "not_presented": skipped, "action_end_epoch_ns": end,
                     "display_cutoff_epoch_ns": cutoff, "display_turns": int(row["display_turns"])})
        previous_display = item["scroll"]["frames"][-1]["display_epoch_ns"] if "scroll" in item else display_ns
        item.update({"frame": frame, "display_epoch_ns": display_ns,
                     "present_ns": display_ns - start, "uncertainty_ns": TRACE_UNCERTAINTY_NS,
                     "metal": link})
    require(len({r["metal"]["display"] for r in result if "metal" in r}) == 1, "操作跨越多个显示器")
    return result


def verify_published_settings(text):
    # 不依赖 tomllib；只允许隔离启动值及唯一的编辑器阈值，拒绝重复或额外项。
    fields, section = {}, None
    for line in map(str.strip, text.splitlines()):
        if not line:
            continue
        if line in ("[general]", "[editor]"):
            require(line not in fields, "设置表重复")
            section = line
            fields[section] = {}
        else:
            key, eq, value = map(str.strip, line.partition("="))
            require(section and eq and key not in fields[section], "设置记录无所属表或键重复")
            fields[section][key] = value
    require(fields == {"[general]": {"autosave": "false"},
                       "[editor]": {"large_document_source_threshold_bytes": "1048576"}},
            "磁盘设置与提交值不符")


def finish(directory, plan_data, kind, build_path, build, *, smoke=False):
    """只接受启动器已写出的独立运行身份；重算规格、内存补丁、操作、显示帧。"""
    launch = json_object(evidence_file(directory, "launch.json"))
    pid = launch["pid"]
    require(launch["temperature"] == kind and launch["run_id"] == f"{directory.parent.name}-{kind}"
            and launch["fixture_sha256"] == plan_data["fixture_sha256"]
            and launch["build_sha256"] == sha256(build_path)
            and launch["binary_sha256"] == build["binary"]["sha256"], "启动收据与构建/夹具不符")
    if "settings" in plan_data:
        require(launch["settings_sha256"] == hashlib.sha256(plan_data["settings"].encode()).hexdigest(),
                "独立配置与阈值不符")
    if plan_data.get("change_threshold"):
        verify_published_settings(evidence_file(directory, "published-settings.toml").read_text())
    specification = evidence_file(directory, "spec.txt")
    require(specification.read_bytes() == materialize(plan_data, kind, directory).encode()
            and sha256(specification) == launch["spec_sha256"], "规格或预热序列不符")
    require(evidence_file(directory, "done").read_text() == "ok", "原生探针未成功结束")
    gate, operations, control = validate_probe(parse_tsv(evidence_file(directory, "raw.tsv")), launch, plan_data)
    require(sha256(evidence_file(directory, "fixture.md")) == plan_data["fixture_sha256"]
            and sha256(evidence_file(directory, "memory/measured.final.bin"))
            == plan_data["expected_edit_sha256"], "盘上夹具或提交后的内存补丁不符")
    reject_keep = plan_data.get("expect") == "RejectKeep"
    require(reject_keep == ("prior_sha256" in plan_data) == ("prior_sha256" in launch), "拒绝对照身份不符")
    if reject_keep:
        require(not plan_data["performance"] and launch["fixture_sha256"] != plan_data["prior_sha256"]
                and sha256(evidence_file(directory, "prior.md")) == plan_data["prior_sha256"]
                == launch["prior_sha256"] == plan_data["expected_edit_sha256"], "拒绝前后基准文档不符")
    activation = json_object(evidence_file(directory, "window-activation.json"))
    _require_activation(activation)
    require(activation["pid"] == pid and activation["layer0_windows"] == 1, "非目标 PID 单窗口")
    receipt = json_object(evidence_file(directory, "exit.json"))
    require(receipt["pid"] == pid and receipt["exit_code"] == 0
            and receipt["binary_sha256"] == launch["binary_sha256"]
            and receipt["smoke"] is smoke and launch["smoke"] is smoke,
            "运行失败、二进制改变或误用冒烟结果")
    states = [json_object(evidence_file(directory, f"display-{phase}.json"))
              for phase in ("before", "active", "after")]
    for state in states:
        _require_display_ready(state["session"])
        require(state["mode"]["schema"] == "aline-m6-display-mode/v1"
                and state["mode"]["displays"] and state["mode"]["displays"] == states[0]["mode"]["displays"]
                and ((smoke and launch.get("core_smoke")) or 20 <= state["mode"]["idle_seconds"] < 1e9), "显示模式不稳定或采集中有输入")
    active = states[1]
    require(active["session"]["frontmost_pid"] == active["mode"]["pid"] == pid
            and active["mode"]["window"]["window_id"] > 0
            and active["mode"]["window_display_id"] in [d["display_id"] for d in active["mode"]["displays"]],
            "测试窗口不在前台显示器")
    presentation = load_presentation(evidence_file(directory, "presentation.tsv"))
    steps = plan_data.get("steps", EXPECTED)
    frames = application_frames(presentation, operations, steps)
    empty = check_empty_control(control, launch, gate, operations, presentation, reject_keep=reject_keep)
    startup = startup_receipt(launch, gate)
    if smoke:
        return {"diagnostic_only": True, "release_matrix_complete": False, "trace_collected": False,
                "run_id": launch["run_id"], "pid": pid, "operations": len(operations),
                "application_frames": len(presentation)}
    toc, tables = trace_inputs(directory, pid, gate)
    calibration = trace_control(toc, tables, control, empty)
    linked = link_operations(toc, tables, frames, operations, calibration["command_buffer"], steps,
                             plan_data.get("scroll_surfaces"))
    if "steps" in plan_data:
        for row, item in zip(operations, linked):
            if item["operation"] in ("open", "reopen", "set-threshold", "find", "input", "replace",
                                     "stale-result", "switch-source", "switch-visual", "cross-block", "position-source"):
                item["visible"] = validate_visible(row, item["frame"], plan_data)
    return {"startup": startup, "empty_control": calibration, "temperature_scope": plan_data["temperature_scope"],
            "temperature": kind, "pid": pid, "run_id": launch["run_id"],
            "app_sha256": launch["binary_sha256"], "spec_sha256": launch["spec_sha256"],
            "raw_sha256": sha256(directory / "raw.tsv"),
            "presentation_sha256": sha256(directory / "presentation.tsv"),
            "operations": linked,
            "app_rss": process_peak(receipt, pid),
            "main_thread_stall": stall(toc, tables, int(operations[0]["trigger_epoch_ns"]),
                                       int(operations[-1]["display_cutoff_epoch_ns"])),
            "release_matrix_complete": False, "diagnostic_only": True}
