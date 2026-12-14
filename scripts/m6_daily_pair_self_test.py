#!/usr/bin/env python3
"""合成反例只检验 V-05 采集器契约；不启动应用、不写发布记录。"""
from __future__ import annotations

import hashlib
from pathlib import Path
import tempfile
import unittest
import xml.etree.ElementTree as ET

from evidence_paths import write_json
from m1_trace_record import MARKER, TABLES, build_export_argv, build_record_argv, sha256
from m6_daily_evidence import finish, materialize, plan
from m6_daily_pair import evaluate_pair
from m6_mode_switch_trace import PRESENTATION_FIELDS
from sample_m1_performance import ACTIVATION_SCHEMA, DISPLAY_STATE_SCHEMA, TRACE_TIME_LIMIT, fixed_utf8
from validation_output import require_validation_path

EPOCH = 1704067200000000000
MS = 1000000
# 独立列出每一步预期，不直接复用生产代码中的 EXPECTED。
STEPS = (
    ("open", 0, "visual", "queue_wait", "applied mode=visual feedback=none"),
    ("input", 0, "visual", "text_processing", "mode=visual revision=0"),
    ("commit", 1, None, "block_commit", "outcome=Committed { revision: DocumentRevision(1) } revision=1"),
    ("find", 1, "visual", "find_processing", "matches=728 mode=visual"),
    ("switch-source", 1, "source", "mode_switch", "mode=source"),
    ("find", 1, "source", "find_processing", "matches=728 mode=source"),
    ("switch-visual", 1, "visual", "mode_switch", "mode=visual"),
)


def table_xml(rows):
    root = ET.Element("table")
    schema = ET.SubElement(root, "schema")
    for key in rows[0]:
        ET.SubElement(ET.SubElement(schema, "col"), "mnemonic").text = key
    for item in rows:
        row = ET.SubElement(root, "row")
        for value in item.values():
            ET.SubElement(row, "value", fmt=str(value)).text = str(value)
    return ET.tostring(root)


def synthetic(directory, kind, data, build_path, build):
    directory.mkdir()
    (directory / "trace").mkdir()
    (directory / "memory").mkdir()
    original = (directory.parent / "seed.md").read_bytes()
    (directory / "fixture.md").write_bytes(original)
    (directory / "memory/measured.final.bin").write_bytes(original[:12] + b"X" + original[12:])
    (directory / "spec.txt").write_text(materialize(data, kind, directory))
    (directory / "done").write_text("ok")
    pid = 42 if kind == "cold" else 43
    run = directory.parent.name + "-" + kind
    spec_hash = sha256(directory / "spec.txt")
    binary = build["binary"]["sha256"]
    write_json(directory / "launch.json", {"temperature": kind, "pid": pid, "run_id": run,
               "spec_sha256": spec_hash, "binary_sha256": binary, "smoke": False,
               "spawn_epoch_ns": EPOCH - 200 * MS, "gate_ready_epoch_ns": EPOCH - 100 * MS,
               "spawn_to_probe_ready_ns": 100 * MS,
               "fixture_sha256": data["fixture_sha256"], "build_sha256": sha256(build_path)})
    write_json(directory / "exit.json", {"exit_code": 0, "pid": pid, "smoke": False,
               "binary_sha256": binary, "app_rss": {"pid": pid, "method": "darwin-wait4-ru_maxrss",
               "window": "process-including-warmup", "peak_rss_bytes": 4096}})
    write_json(directory / "window-activation.json", {"schema": ACTIVATION_SCHEMA, "pid": pid,
               "found": True, "frontmost": True, "layer0_windows": 1, "has_nonzero_bounds": True})
    for phase in ("before", "active", "after"):
        write_json(directory / f"display-{phase}.json", {
            "session": {"schema": DISPLAY_STATE_SCHEMA, "screen_locked": False, "display_asleep": False,
                        "display_active": True, "on_console": True, "login_done": True, "frontmost_pid": pid},
            "mode": {"schema": "aline-m6-display-mode/v1", "pid": pid, "window": {"window_id": 7},
                     "displays": [{"display_id": 1}], "window_display_id": 1, "idle_seconds": 42}})
    trace = directory / "record.trace"
    record = {"argv": build_record_argv(pid, trace, TRACE_TIME_LIMIT), "pid": pid, "marker": MARKER}
    for key in ("stdout", "stderr"):
        (directory / f"trace.{key}").write_text(MARKER if key == "stdout" else "")
    write_json(directory / "trace.recording.json", {**record, "schema": "aline-m1-trace-recording/v1",
               "epoch_ns": EPOCH + MS})
    write_json(directory / "trace.done.json", {**record, "schema": "aline-m1-trace-record/v1",
               "started_epoch_ns": EPOCH, "finished_epoch_ns": EPOCH + 1000 * MS, "exit_code": 0,
               "output": str(trace), "stdout_sha256": sha256(directory / "trace.stdout"),
               "stderr_sha256": sha256(directory / "trace.stderr"), "error": None, "recording_started": True})
    (directory / "gate").write_text(str(EPOCH + 2 * MS))
    raw = [f"kind=run\trun_id={run}\tapp_sha256={binary}\tspec_sha256={spec_hash}\tpid={pid}",
           f"kind=gate\trun_id={run}\tpid={pid}\tepoch_ns={EPOCH + 3 * MS}",
           f"kind=empty-calibration\trun_id={run}\tpid={pid}\twindow_id=99\tframe_id=2"
           f"\tstarted_epoch_ns={EPOCH + 4 * MS}\tcutoff_epoch_ns={EPOCH + 30 * MS}\tdisplay_turns=6"]
    identity = f"run_id={run}\tcase=measured\tcondition=32KiB\ttemperature={kind}\tsample_id=1"
    frames = ["\t".join(PRESENTATION_FIELDS)]
    frames.append(f"2\t{6 * MS}\t{EPOCH + 6 * MS}\t0\t0\tnone\t960\t672\t99")
    if kind == "hot":
        frames.append(f"3\t{35 * MS}\t{EPOCH + 35 * MS}\t1\t0\tvisual\t960\t672\t99")
    tables = {key: [] for key in TABLES}
    for kind_name, identifier, begin, end in (("individual_iteration", "r1_i1", 60, 80),
                                              ("waiting_for_events", "r1_i1_w1", 63, 78)):
        for event, stamp in (("START", begin), ("END", end)):
            tables["runloop"].append({"interval-type": kind_name, "interval-identifier": identifier,
                                      "event-type": event, "timestamp": stamp * MS, "is-main": "Yes",
                                      "thread": f"Main (aline, pid: {pid})", "timestamp-accuracy": "recorded"})
    for i, (name, revision, mode, stage, behavior) in enumerate(STEPS):
        t = 50 * (i + 1) * MS
        start = EPOCH + t
        frame = str(i + 10) if mode else ""
        if mode:
            raw.append(f"kind=stage\t{identity}\tstage=first_layout\tstarted_epoch_ns={start + 4 * MS}"
                       f"\tepoch_ns={start + 5 * MS}\tduration_ns={MS}\ttiming_origin=measured-boundaries"
                       f"\ttiming_clock=instant-monotonic\tstarted_monotonic_ns={t}\tfinished_monotonic_ns={t + MS}")
        raw.append(f"kind=op\t{identity}\top_index={i}\top={name}\tstatus=ok\tbehavior={behavior}"
                   f"\twindow_id=99\ttrigger_epoch_ns={start}\taction_end_epoch_ns={start + 30 * MS}"
                   f"\trevision={revision}\tframes={frame}\tcandidate_frames={frame}"
                   f"\tdisplay_turns={6 if mode else 0}\tdisplay_cutoff_epoch_ns={start + (45 if mode else 30) * MS}"
                   f"\tstage_{stage}_started_epoch_ns={start + MS}"
                   f"\tstage_{stage}_finished_epoch_ns={start + 2 * MS}\tstage_{stage}_duration_ns={MS}")
        if not mode:
            continue
        frames.append(f"{frame}\t{t + 4 * MS}\t{start + 4 * MS}\t5\t{revision}\t{mode}\t960\t672\t99")
        buffer = {"cmdbuffer-id": i + 101}
        process = f"aline ({pid})"
        tables["submissions"].append({**buffer, "process": process, "start": t + 5 * MS, "duration": MS,
                                      "event-label": f'Committed "aline-frame-{frame}" with 1 encoder'})
        tables["assignment"].append({**buffer, "pid": pid, "has-present": 1, "commit-time": t + 6 * MS,
                                     "frame-number": i + 1, "present-surface-id": 9})
        tables["request"].append({**buffer, "surface-id": 9, "process": process, "thread": f"pid: {pid}",
                                  "timestamp": t + 7 * MS})
        tables["display"].append({"start": t + 12 * MS, "duration": 16 * MS, "display-name": "test",
                                  "event-label": f"{process}:Frame {i+1}:Surface 9",
                                  "cpu-to-display-latency": 6 * MS})
    # 空窗口对照使用独立缓冲，故意保留实测首条 assignment 的矛盾，不计样本。
    tables["submissions"].append({"cmdbuffer-id": 99, "process": process, "start": 7 * MS,
                                  "duration": MS, "event-label": 'Committed "aline-frame-2" with 1 encoder'})
    tables["assignment"].append({"cmdbuffer-id": 99, "pid": pid, "has-present": 0, "commit-time": 8 * MS,
                                 "frame-number": 100, "present-surface-id": 0})
    tables["request"].append({"cmdbuffer-id": 99, "surface-id": 19, "process": process,
                              "thread": f"pid: {pid}", "timestamp": 9 * MS})
    tables["display"].append({"start": 18 * MS, "duration": 10 * MS, "display-name": "test",
                              "event-label": f"{process}:Frame 100:Surface 19",
                              "cpu-to-display-latency": 10 * MS})
    raw.extend([f"kind=case\t{identity}\texpect=Visual\topen_mode=Visual\topen_behavior={STEPS[0][-1]}"
                "\tfinal_file=measured.final.bin\tfinal_revision=2\tfinal_mode=Visual\tfinal_captured=true",
                "kind=method", "kind=done"])
    (directory / "raw.tsv").write_text("\n".join(raw) + "\n")
    (directory / "presentation.tsv").write_text("\n".join(frames) + "\n")
    toc = ('<toc><start-date>2024-01-01T00:00:00Z</start-date><end-date>2024-01-01T00:00:01Z</end-date>'
           f'<template-name>Metal System Trace</template-name><process name="aline" pid="{pid}"/></toc>')
    for key, schema in {"toc": None, **TABLES}.items():
        path = directory / f"trace/{key}.xml"
        path.write_bytes(toc.encode() if not schema else table_xml(tables[key]))
        write_json(path.with_suffix(".command.json"), {"argv": build_export_argv(trace, schema),
                   "exit_code": 0, "stdout_sha256": sha256(path)})
    return tables


class DailyTests(unittest.TestCase):
    def setUp(self):
        parent = require_validation_path("logs/validation")
        parent.mkdir(exist_ok=True, parents=True)
        tmp = tempfile.TemporaryDirectory(prefix="m6-synthetic-", dir=parent)
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        seed = self.root / "seed.md"
        seed.write_bytes(fixed_utf8(b"## Section\n\nalpha beta gamma delta epsilon.\n\n", 32768))
        self.manifest = self.root / "fixtures/scenarios.json"
        self.manifest.parent.mkdir()
        write_json(self.manifest, {"schema": "aline-m6-v05-fixtures/v1", "path_base": "evidence-root",
                   "scenarios": [{"id": "daily-edit-32k-cold-hot", "sample": "m1-performance-32KiB",
                                  "temperature": ["cold", "hot"], "mode": "visual"}],
                   "samples": {"m1-performance-32KiB": {"path": seed.name, "sha256": sha256(seed),
                                                       "size_bytes": 32768}}})
        self.data = plan(self.manifest, "32KiB")[1]
        self.build = {"binary": {"sha256": hashlib.sha256(b"synthetic").hexdigest()}}
        self.path = self.root / "synthetic.json"
        write_json(self.path, self.build)
        self.directory = self.root / "cold"
        self.tables = synthetic(self.directory, "cold", self.data, self.path, self.build)

    def replay(self):
        return finish(self.directory, self.data, "cold", self.path, self.build)

    def test_cold_hot_diagnostic_only(self):
        self.assertEqual(self.data, plan(self.manifest, "32KiB")[1])
        self.assertEqual(self.data["cases"]["cold"].count("warmup"), 0)
        self.assertEqual(self.data["cases"]["hot"].count("warmup"), 1)
        hot = self.root / "hot"
        synthetic(hot, "hot", self.data, self.path, self.build)
        for result in (self.replay(), finish(hot, self.data, "hot", self.path, self.build)):
            self.assertTrue(result["diagnostic_only"])
            self.assertFalse(result["empty_control"]["counted_as_sample"])
            self.assertTrue(result["empty_control"]["assignment_ca_conflict"])
            self.assertEqual(result["startup"]["spawn_to_probe_ready_ns"], 100 * MS)
            self.assertEqual(result["main_thread_stall"]["duration_ns"], 3 * MS)
            self.assertEqual(result["app_rss"]["peak_rss_bytes"], 4096)
            self.assertFalse(result["release_matrix_complete"])
            self.assertEqual([r.get("present_ns") for r in result["operations"]],
                             [12 * MS, 12 * MS, None, 12 * MS, 12 * MS, 12 * MS, 12 * MS])
        with self.assertRaises(ValueError):
            finish(hot, self.data, "cold", self.path, self.build)

    def write_table(self, key, rows):
        path = self.directory / f"trace/{key}.xml"
        path.write_bytes(table_xml(rows))
        write_json(path.with_suffix(".command.json"), {
            "argv": build_export_argv(self.directory / "record.trace", TABLES[key]),
            "exit_code": 0, "stdout_sha256": sha256(path)})

    def cold_redraw(self):
        # 冷态首提交无 surface；第二个帧是同一操作所有的真实重绘，不篡改首提交号。
        raw_path = self.directory / "raw.tsv"
        raw_path.write_text(raw_path.read_text().replace(
            "frames=10\tcandidate_frames=10", "frames=9\tcandidate_frames=9,10", 1))
        path = self.directory / "presentation.tsv"
        lines = path.read_text().splitlines()
        lines.insert(2, f"9\t{53*MS}\t{EPOCH + 53*MS}\t5\t0\tvisual\t960\t672\t99")
        path.write_text("\n".join(lines) + "\n")
        self.tables["submissions"].insert(0, {"cmdbuffer-id": 100, "process": "aline (42)",
            "start": 53 * MS, "duration": MS, "event-label": 'Committed "aline-frame-9" with 1 encoder'})
        self.tables["assignment"].insert(0, {"cmdbuffer-id": 100, "pid": 42, "has-present": 0,
            "commit-time": 54 * MS, "frame-number": 0, "present-surface-id": 0})
        for key in ("submissions", "assignment"):
            self.write_table(key, self.tables[key])

    def test_cold_redraw_only_after_explicit_no_present(self):
        self.cold_redraw()
        op = self.replay()["operations"][0]
        self.assertEqual((op["submitted_frame_id"], op["frame"]["frame_id"]), (9, 10))
        self.assertEqual(op["not_presented"], [{"frame_id": 9, "command_buffer": "100", "has_present": False}])
        self.assertEqual(op["present_ns"], 12 * MS)
        rows = self.tables["assignment"]
        for change in ({"pid": 421}, {"has-present": 1}, {"present-surface-id": 8}, None):
            with self.subTest(change=change):
                self.write_table("assignment", ([{**rows[0], **change}] if change else []) + rows[1:])
                with self.assertRaises(ValueError):
                    self.replay()

    def test_cold_no_present_contradicted_by_ca_must_not_skip_to_redraw(self):
        # 旧实测有 has-present=0 / surface=0，但同一命令缓冲仍有 CA 请求。
        # 即使后续重绘自身完全可验证，也不能跳过证据矛盾取更好看的结果。
        self.cold_redraw()
        self.write_table("request", [{"cmdbuffer-id": 100, "surface-id": 113, "process": "aline (42)",
                                     "thread": "pid: 42", "timestamp": 55 * MS}] + self.tables["request"])
        with self.assertRaisesRegex(ValueError, "CA 请求矛盾"):
            self.replay()

    def test_reject_stale_or_borrowed_redraw(self):
        self.cold_redraw()
        for file, old, new in [
            ("raw.tsv", "candidate_frames=9,10", "candidate_frames=9"),
            ("raw.tsv", "candidate_frames=9,10", "candidate_frames=9,10,11"),
            ("raw.tsv", "candidate_frames=9,10", "candidate_frames=9,10,10"),
            ("raw.tsv", "display_turns=6", "display_turns=5"),
            ("presentation.tsv", str(EPOCH + 53 * MS), str(EPOCH + 51 * MS)),
            ("presentation.tsv", "10\t54000000\t" + str(EPOCH + 54 * MS) + "\t5",
             "10\t54000000\t" + str(EPOCH + 54 * MS) + "\t7")]:
            with self.subTest(old=old):
                path = self.directory / file
                original = path.read_text()
                self.assertIn(old, original)
                path.write_text(original.replace(old, new, 1))
                with self.assertRaises(ValueError):
                    self.replay()
                path.write_text(original)

    def test_late_scanout_before_barrier_is_not_stage_latency(self):
        display = self.tables["display"]
        # 动作在 80 ms 完成，首呈现 88 ms，真实屏障 95 ms，下一触发 100 ms。
        self.write_table("display", [{**display[0], "start": 88 * MS}] + display[1:])
        op = self.replay()["operations"][0]
        self.assertEqual(op["present_ns"], 38 * MS)
        self.assertEqual(op["stage_duration_ns"], MS)
        for t in (94, 96, 103):
            self.write_table("display", [{**display[0], "start": t * MS}] + display[1:])
            with self.assertRaisesRegex(ValueError, "时钟误差"):
                self.replay()

    def test_replay_each_arm_but_never_accept_partial_pair(self):
        synthetic(self.root / "hot", "hot", self.data, self.path, self.build)
        raw = self.directory / "raw.tsv"
        raw.write_text(raw.read_text().replace("candidate_frames=10\tdisplay_turns=6", "candidate_frames=10\tdisplay_turns=0", 1))
        for replay in (False, True):
            with self.assertRaisesRegex(ValueError, "cold.*帧屏障"):
                evaluate_pair(self.root, self.data, self.path, self.build, replay=replay)
        self.assertTrue((self.root / "hot/diagnostic.json").exists())
        self.assertTrue((self.root / "cold/rejected.json").exists())
        self.assertFalse((self.root / "cold/diagnostic.json").exists())

    def test_empty_control_cannot_be_missing_duplicated_or_borrowed(self):
        for key in ("assignment", "request", "display", "submissions"):
            rows = self.tables[key]
            for invalid in (rows[:-1], rows + [rows[-1]]):
                with self.subTest(key=key, count=len(invalid)):
                    self.write_table(key, invalid)
                    with self.assertRaises(ValueError):
                        self.replay()
                    self.write_table(key, rows)
        for key, field, value in [
            ("request", "thread", "pid: 421"), ("assignment", "pid", 421),
            ("submissions", "process", "aline (421)"), ("display", "start", 52 * MS),
            ("request", "timestamp", 5 * MS), ("display", "event-label", "aline (42):Frame 101:Surface 19")]:
            with self.subTest(key=key, field=field):
                rows = self.tables[key]
                self.write_table(key, rows[:-1] + [{**rows[-1], field: value}])
                with self.assertRaises(ValueError):
                    self.replay()
                self.write_table(key, rows)
        for file, old, new in [
            ("raw.tsv", "window_id=99", "window_id=98"),
            ("raw.tsv", "frame_id=2", "frame_id=10"),
            ("raw.tsv", "kind=empty-calibration", "kind=missing"),
            ("raw.tsv", f"cutoff_epoch_ns={EPOCH + 30 * MS}", f"cutoff_epoch_ns={EPOCH + 51 * MS}"),
            ("raw.tsv", "frames=10\tcandidate_frames=10", "frames=2\tcandidate_frames=2"),
            ("presentation.tsv", "\t0\t0\tnone", "\t1\t0\tvisual"),
            ("launch.json", '"spawn_to_probe_ready_ns": 100000000', '"spawn_to_probe_ready_ns": 1')]:
            with self.subTest(old=old):
                path = self.directory / file
                original = path.read_text()
                self.assertIn(old, original)
                path.write_text(original.replace(old, new, 1))
                with self.assertRaises(ValueError):
                    self.replay()
                path.write_text(original)

    def test_control_does_not_reclassify_first_workload_frame(self):
        # 若工作负载尚未触发，不能把提前出现的正文当作冷开后的内容帧。
        path = self.directory / "presentation.tsv"
        lines = path.read_text().splitlines()
        lines.insert(2, f"3\t{35*MS}\t{EPOCH+35*MS}\t1\t0\tvisual\t960\t672\t99")
        path.write_text("\n".join(lines) + "\n")
        with self.assertRaisesRegex(ValueError, "预热身份"):
            self.replay()

    def test_reject_bad_raw_and_identities(self):
        for file, old, new in [
            ("raw.tsv", "pid=42", "pid=421"), ("raw.tsv", "run_id=", "run_id=other"),
            ("raw.tsv", "app_sha256=", "app_sha256=other"), ("raw.tsv", "op_index=0", "op_index=1"),
            ("raw.tsv", "matches=728", "matches=0"), ("raw.tsv", "status=ok", "status=error"),
            ("raw.tsv", "frames=11", "frames=10"), ("raw.tsv", "sample_id=1", "sample_id=0"),
            ("raw.tsv", "kind=stage", "kind=unknown"), ("raw.tsv", "kind=done", "kind=error"), ("spec.txt", "perf", "warmup"),
            ("raw.tsv", "duration_ns=1000000", "duration_ns=3000000"),
            ("presentation.tsv", "\t1\tsource", "\t1\tvisual"),
            ("presentation.tsv", "\t5\t1", "\t6\t1"), ("presentation.tsv", "\t960\t", "\t888\t"),
            ("display-active.json", '"frontmost_pid": 42', '"frontmost_pid": 0'),
            ("exit.json", '"smoke": false', '"smoke": true'),
            ("exit.json", '"peak_rss_bytes": 4096', '"peak_rss_bytes": 0'),
            ("trace/toc.xml", "Metal", "Time"), ("trace.done.json", '"pid": 42', '"pid": 421'),
            ("launch.json", '"build_sha256": "', '"build_sha256": "ff'),
            ("memory/measured.final.bin", "Xalpha", "alpha"), ("done", "ok", "fail")]:
            with self.subTest(file=file, old=old):
                path = self.directory / file
                original = path.read_text()
                self.assertIn(old, original)
                path.write_text(original.replace(old, new, 1))
                with self.assertRaises(ValueError):
                    self.replay()
                path.write_text(original)

    def test_reject_false_metal_even_with_fresh_hash(self):
        for key, field, value in [
            ("runloop", "thread", "Main (aline, pid: 421)"),
            ("display", None, None), ("submissions", None, None), ("assignment", "pid", 421),
            ("request", "thread", "pid: 421"), ("request", "timestamp", 0),
            ("submissions", "process", "aline (421)"), ("display", "start", 101 * MS),
            ("display", "event-label", "aline (42):Frame 9:Surface 9"),
            ("assignment", "has-present", 0), ("submissions", "event-label", "missing")]:
            with self.subTest(key=key, field=field):
                rows = self.tables[key]
                changed = [{**rows[0], field: value}] + rows[1:] if field else rows + [rows[0]]
                path = self.directory / f"trace/{key}.xml"
                receipt = path.with_suffix(".command.json")
                original = receipt.read_bytes()
                path.write_bytes(table_xml(changed))
                write_json(receipt, {"argv": build_export_argv(self.directory / "record.trace", TABLES[key]),
                                     "exit_code": 0, "stdout_sha256": sha256(path)})
                with self.assertRaises(ValueError):
                    self.replay()
                path.write_bytes(table_xml(rows))
                receipt.write_bytes(original)


if __name__ == "__main__":
    unittest.main(verbosity=2)
