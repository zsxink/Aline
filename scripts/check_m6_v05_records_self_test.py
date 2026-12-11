#!/usr/bin/env python3
"""用合成证据走 CLI 正例及最小违规反例，不启动应用。"""

from __future__ import annotations

from copy import deepcopy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from check_m6_v05_records import PLAN_SCHEMA, RECORD_SCHEMA, SAMPLED_RSS_METHOD, TRACE_METHOD
from collect_m1_readonly import sha256
from evidence_paths import write_json
from validation_output import output_directory


class RecordsTests(unittest.TestCase):
    def setUp(self):
        base = output_directory("m6-v05-records-self-test", "logs/validation/m6-v05-records-self-test")
        scratch = TemporaryDirectory(dir=base)
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        (self.root / "aline").write_bytes(b"synthetic release binary")
        (self.root / "Cargo.lock").write_text("# synthetic lock\n", encoding="utf-8")
        (self.root / "sample.md").write_bytes(b"sample\n")
        (self.root / "events.trace").write_bytes(b"synthetic display trace\n")
        write_json(self.root / "command.json", {
            "argv": ["cargo", "build", "-p", "aline", "--release", "--locked"], "exit_code": 0,
        })
        write_json(self.root / "artifact.json", {
            "reason": "compiler-artifact", "target": {"name": "aline"},
            "profile": {"debug_assertions": False}, "features": [],
            "executable": "<repo>/target/release/aline",
        })
        write_json(self.root / "fixtures.json", {
            "schema": "aline-m6-v05-fixtures/v1", "path_base": "evidence-root",
            "samples": {"sample": {**self.ref("sample.md"), "size_bytes": 7}},
            "scenarios": [{"id": "regular", "sample": "sample", "temperature": ["cold"]}],
        })
        files = {"Cargo.lock": sha256(self.root / "Cargo.lock")}
        manifest_hash = hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        write_json(self.root / "source.json", {
            "commit": "1" * 40, "manifest_sha256": manifest_hash, "files": files,
        })
        self.plan = {
            "schema": PLAN_SCHEMA,
            "build": {
                "commit": "1" * 40, "source_manifest_sha256": manifest_hash, "profile": "release",
                "target": "aarch64-apple-darwin", "toolchain": "synthetic Rust", "features": [],
                "binary": self.ref("aline"), "lockfile": self.ref("Cargo.lock"),
                "command": self.ref("command.json"), "artifact": self.ref("artifact.json"),
                "source_manifest": self.ref("source.json"),
            },
            "fixtures": self.ref("fixtures.json"),
            "cells": [{
                "id": "regular-cold-open", "scenario": "regular", "sample": "sample", "mode": "visual",
                "temperature": "cold", "operation": "open", "min_samples": 2,
                "metrics": ["first_present_ns", "app_peak_rss_bytes"],
            }],
        }
        self.run = {
            "schema": RECORD_SCHEMA, "kind": "run", "run_id": "run-1", "pid": 42,
            "app_sha256": sha256(self.root / "aline"), "clock": "synthetic monotonic",
            "environment": {"os": "macOS", "arch": "arm64", "cpu": "test", "display": "test", "tracker": "test"},
            "start_ns": 1, "end_ns": 200,
        }
        self.rows = [self.attempt("open-1", 10, 10, 256), self.attempt("open-2", 50, 30, 512)]

    def ref(self, filename):
        return {"path": filename, "sha256": sha256(self.root / filename)}

    def attempt(self, identity, start, duration, rss):
        presented = start + duration
        raw = self.ref("events.trace")
        return {
            "schema": RECORD_SCHEMA, "kind": "operation", "run_id": "run-1",
            "window_id": "window-1", "document_revision": 1, "cell_id": "regular-cold-open",
            "operation_id": identity, "fixture_sha256": sha256(self.root / "sample.md"),
            "trigger_ns": start, "end_ns": presented + 1, "status": "ok",
            "behavior": "预期正文可见", "evidence": raw,
            "metrics": {
                "first_present_ns": {
                    "method": TRACE_METHOD, "start_ns": start, "end_ns": presented,
                    "raw": raw, "frames": [{
                        "id": identity + "-frame", "window_id": "window-1",
                        "document_revision": 1, "display_ns": presented,
                    }],
                },
                "app_peak_rss_bytes": {
                    "method": "process-rss-high-water", "start_ns": start, "end_ns": presented,
                    "raw": raw, "pid": 42, "sampling": "进程生命周期", "value_bytes": rss,
                },
            },
        }

    def invoke(self):
        plan = self.root / "plan.json"
        write_json(plan, self.plan)
        self.run["plan_sha256"] = sha256(plan)
        write_json(self.root / "launch.json", {
            **{key: self.run[key] for key in (
                "run_id", "pid", "app_sha256", "plan_sha256", "clock", "start_ns", "end_ns",
            )},
            "app_sha256_after": self.run["app_sha256"],
        })
        self.run["launch"] = self.ref("launch.json")
        records = self.root / "records.jsonl"
        records.write_text("".join(json.dumps(row) + "\n" for row in [self.run, *self.rows]),
                           encoding="utf-8")
        output = self.root / "checked"
        result = subprocess.run(
            [sys.executable, str(Path(__file__).with_name("check_m6_v05_records.py")),
             "--plan", str(plan), "--records", str(records), "--output-dir", str(output)],
            capture_output=True, text=True, check=False,
        )
        summary = json.loads((output / "summary.json").read_text(encoding="utf-8"))
        return result, summary

    def reject(self, diagnosis):
        command, summary = self.invoke()
        self.assertEqual(command.returncode, 1, command.stderr)
        self.assertFalse(summary["evidence_complete"])
        self.assertIn(diagnosis, command.stderr)
        self.assertTrue(any(diagnosis in failure for failure in summary["failures"]))

    def test_valid_rows_recompute_quantiles(self):
        command, summary = self.invoke()
        self.assertEqual(command.returncode, 0, command.stderr)
        self.assertTrue(summary["evidence_complete"])
        cell = summary["cells"]["regular-cold-open"]
        self.assertEqual(cell["samples"], 2)
        present = cell["metrics"]["first_present_ns"]
        self.assertEqual((present["p50"], present["p95"], present["max"]), (10, 30, 30))
        rss = cell["metrics"]["app_peak_rss_bytes"]
        self.assertEqual((rss["p50"], rss["p95"], rss["max"]), (256, 512, 512))

    def sampled_worker(self):
        self.run["clock"] = "CLOCK_UPTIME_RAW"
        name = "worker_peak_rss_bytes"
        cell = self.plan["cells"][0]
        cell["metrics"].append(name)
        cell["metric_methods"] = {name: SAMPLED_RSS_METHOD}
        samples = []
        for row in self.rows:
            start = row["trigger_ns"]
            for offset, resident in ((1, 90), (3, 120)):
                samples.append({
                    "start_ns": start + offset, "end_ns": start + offset + 1,
                    "application": {"process": {"pid": 42}, "resident_bytes": 256},
                    "matching_children": [{
                        "process": {"pid": 43, "parent_pid": 42, "started_unix_us": 8},
                        "resident_bytes": resident,
                    }],
                    "unavailable_children": 0,
                })
        write_json(self.root / "rss.json", {
            "schema": "aline-m6-sampled-rss/v1", "clock": self.run["clock"],
            "requested_interval_ns": 2, "failures": [], "samples": samples,
        })
        for row in self.rows:
            row["metrics"][name] = {
                "method": SAMPLED_RSS_METHOD, "start_ns": row["trigger_ns"], "end_ns": row["end_ns"],
                "raw": self.ref("rss.json"), "pid": 43, "sampling": "同钟区间内采样", "value_bytes": 120,
            }
        return name

    def test_sampled_worker_peak_is_recomputed(self):
        name = self.sampled_worker()
        command, summary = self.invoke()
        self.assertEqual(command.returncode, 0, command.stderr)
        metric = summary["cells"]["regular-cold-open"]["metrics"][name]
        self.assertEqual((metric["max"], metric["method"]), (120, SAMPLED_RSS_METHOD))
        self.assertEqual(summary["attempts"][0][name]["longest_sample_gap_ns"], 2)

    def test_unsubstantiated_sampled_worker_peak_fails(self):
        name = self.sampled_worker()
        self.rows[0]["metrics"][name]["value_bytes"] = 121
        self.reject("RSS 采样峰值与原始观察不符")

    def test_sampled_worker_cannot_replace_high_water(self):
        self.sampled_worker()
        del self.plan["cells"][0]["metric_methods"]
        self.reject("禁止替代指标")

    def test_wrong_build_fingerprint(self):
        self.plan["build"]["binary"]["sha256"] = "0" * 64
        self.reject("构建二进制 SHA-256 不匹配")

    def test_source_identity_matches_canonical_hash(self):
        path = self.root / "source.json"
        manifest = json.loads(path.read_text(encoding="utf-8"))
        manifest["files"]["Cargo.lock"] = "0" * 64
        write_json(path, manifest)
        self.plan["build"]["source_manifest"] = self.ref("source.json")
        self.reject("源码清单 commit 或 SHA-256 不匹配")

    def test_alias_cannot_repeat_a_cell_under_another_scenario(self):
        path = self.root / "fixtures.json"
        fixtures = json.loads(path.read_text(encoding="utf-8"))
        fixtures["samples"]["alias"] = fixtures["samples"]["sample"]
        fixtures["scenarios"].append({"id": "alias-scenario", "sample": "alias", "temperature": ["cold"]})
        write_json(path, fixtures)
        self.plan["fixtures"] = self.ref("fixtures.json")
        original = self.plan["cells"][0]
        self.plan["cells"].append({**original, "id": "alias-cell", "scenario": "alias-scenario", "sample": "alias"})
        self.reject("计划格重复")

    def test_wrong_run_fingerprint(self):
        self.run["app_sha256"] = "0" * 64
        self.reject("运行二进制 SHA-256 不匹配")

    def test_wrong_sample_fingerprint(self):
        self.rows[0]["fixture_sha256"] = "0" * 64
        self.reject("操作夹具 SHA-256 不匹配")

    def test_fixture_bytes_drift(self):
        (self.root / "sample.md").write_bytes(b"drift!\n")
        self.reject("夹具 SHA-256 不匹配")

    def test_reversed_operation_clock(self):
        self.rows[0]["end_ns"] = self.rows[0]["trigger_ns"] - 1
        self.reject("操作 时钟逆序")

    def test_missing_samples(self):
        self.rows.pop()
        self.reject("缺采样：1/2")

    def test_missing_metric(self):
        del self.rows[0]["metrics"]["first_present_ns"]
        self.reject("缺少必需指标 first_present_ns")

    def test_duplicate_operation(self):
        self.rows.append(deepcopy(self.rows[0]))
        self.reject("操作身份重复")

    def test_draw_submission_cannot_replace_display(self):
        self.rows[0]["metrics"]["first_present_ns"]["method"] = "draw-submission"
        self.reject("禁止替代指标")

    def test_display_frame_for_old_revision(self):
        self.rows[0]["metrics"]["first_present_ns"]["frames"][0]["document_revision"] -= 1
        self.reject("显示帧窗口或版本不匹配")

    def test_parent_path_escape(self):
        self.rows[0]["evidence"] = {"path": "../events.trace", "sha256": "0" * 64}
        self.reject("证据路径逃逸")

    def test_symlink_escape(self):
        link = self.root / "outside"
        link.symlink_to(__file__)
        self.rows[0]["evidence"] = self.ref(link.name)
        self.reject("证据路径逃逸")

    def test_timed_out_attempt_is_preserved(self):
        self.rows[0]["status"] = "timeout"
        self.rows[0]["metrics"] = {}
        self.reject("操作 open-1 timeout")


if __name__ == "__main__":
    unittest.main()
