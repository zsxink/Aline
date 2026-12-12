#!/usr/bin/env python3
"""3.1 计划、时序、几何与低样本守卫；所有合成数据仅进临时目录。"""
from __future__ import annotations

from copy import deepcopy
from pathlib import Path
import tempfile
import unittest

from check_m6_v05_records import json_object
from evidence_paths import write_json
from generate_m1_fixtures import generate
from generate_m6_v05_fixtures import scenarios
from m1_trace_metrics import parse_tsv
from m6_daily_evidence import validate_probe
from m6_async_seal import STAGES, validate_seal
import m6_daily_pair_self_test as daily
from m6_edit_matrix import restore
from m6_edit_matrix_plan import matrix_plan
from m6_edit_matrix_rollup import checkpoint, distribution, schedule, summarize, trace_digest, validate_independence
from m6_scroll_evidence import geometry, scroll_displays
from validation_output import require_validation_path


def async_commit(row):
    row["behavior"] = "native-seal distinct-worker revision=1"
    base = int(row["stage_block_commit_started_epoch_ns"])
    for name, a, b in [("block_commit", 0, 1_000_000)] + [
            (n, i * 200_000 + 50, (i + 1) * 200_000 - 50) for i, n in enumerate(STAGES)]:
        prefix = f"stage_{name}_"
        row.update({prefix + "mono_start_ns": a + 1, prefix + "mono_finish_ns": b + 1,
                    prefix + "started_epoch_ns": base + a, prefix + "finished_epoch_ns": base + b,
                    prefix + "duration_ns": b - a})


class MatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        base = require_validation_path("logs/validation")
        base.mkdir(parents=True, exist_ok=True)
        tmp = tempfile.TemporaryDirectory(prefix="m6-matrix-self-", dir=base)
        cls.addClassCleanup(tmp.cleanup)
        cls.root = Path(tmp.name)
        generate(cls.root / "fixtures-generated")
        output = cls.root / "m6-fixtures"
        cls.manifest = output / "scenarios.json"
        write_json(cls.manifest, scenarios(cls.root / "fixtures-generated/expected.json", output))
        cls.paths, cls.plan = matrix_plan(cls.manifest)

    def test_pinned_coverage(self):
        self.assertEqual(matrix_plan(self.manifest)[1], self.plan)
        profiles = self.plan["profiles"]
        jobs = schedule(self.plan, "matrix")
        self.assertEqual((len(self.paths), len(profiles), len(set(jobs))), (17, 17, 364))
        self.assertEqual(len(self.plan["pending_native"]), 2)
        self.assertEqual(len(schedule(self.plan, "smoke")), 7)
        for key, profile in profiles.items():
            for temp, spec in profile["cases"].items():
                self.assertEqual(spec.count("warmup"), int(temp == "hot"))
                self.assertEqual(sum(j[:2] == (key, temp) for j in jobs), 20 if profile["performance"] else 1)
        self.assertIn("replace:124:6:新文", profiles["unicode"]["cases"]["cold"])
        self.assertIn("stale:20:X", profiles["long-visual"]["cases"]["hot"])
        self.assertEqual(profiles["equal4"]["steps"][2:4], [
            ["input", "source", 0, "text_processing"], ["commit", None, 1, "block_commit"]])
        for size in (1, 4):
            eq, above = (profiles[f"{suffix}{size}"] for suffix in ("equal", "plus"))
            self.assertEqual(eq["expect"], "Visual")
            self.assertEqual(above["expect"], "SourceReason")
            for offset, data in enumerate((eq, above)):
                self.assertEqual(self.paths[data["sample"]].stat().st_size, data["threshold_bytes"] + offset)
                self.assertEqual("large_document_source_threshold_bytes" in data["settings"], size == 1)

    def test_reject_changed_fixture(self):
        path = self.paths["unicode-edit"]
        original = path.read_bytes()
        try:
            path.write_bytes(original[:-1] + b"Q")
            with self.assertRaises(ValueError):
                matrix_plan(self.manifest)
        finally:
            path.write_bytes(original)

    def test_reject_wrong_hit_or_effective_threshold_and_synthetic_trace(self):
        case = daily.DailyTests()
        case.setUp()
        self.addCleanup(case.doCleanups)
        data = self.plan["profiles"]["daily32"]
        rows = parse_tsv(case.directory / "raw.tsv")
        launch = json_object(case.directory / "launch.json")
        for r in rows:
            if "condition" in r:
                r["condition"] = data["condition"]
            if r.get("op") == "commit":
                async_commit(r)
            if r.get("op") == "find":
                r["behavior"] += " hit=3:10 selection=3:10"
            if r["kind"] == "case":
                r["threshold_bytes"] = "4194304"
        validate_probe(rows, launch, data)
        for key, field, value in [("case", "threshold_bytes", "1048576"),
                                  ("find", "behavior", "matches=728 mode=visual hit=3:10 selection=4:11")]:
            changed = deepcopy(rows)
            next(r for r in changed if r.get("op", r["kind"]) == key)[field] = value
            with self.assertRaises(ValueError):
                validate_probe(changed, launch, data)
        with self.assertRaises(ValueError):
            trace_digest(case.directory)

    def test_seal_is_not_a_synchronous_or_overlapping_commit(self):
        row = {"op": "commit", "revision": "1", "stage_block_commit_started_epoch_ns": 10**16}
        async_commit(row)
        self.assertEqual(validate_seal(row)["unassigned_ns"], 500)
        for key, bad in [("stage_seal_freeze_duration_ns", 0), ("stage_seal_engine_duration_ns", 9),
                         ("stage_seal_publish_mono_finish_ns", 2_000_001),
                         ("behavior", "outcome=Committed { revision: DocumentRevision(1) } revision=1"),
                         ("revision", "2")]:
            with self.assertRaises(ValueError):
                validate_seal({**row, key: bad})
        shifted = dict(row)
        for k in ("mono_start_ns", "mono_finish_ns"):
            shifted["stage_seal_delivery_" + k] -= 1000
        with self.assertRaises(ValueError):
            validate_seal(shifted)
        for stage in STAGES:
            missing = dict(row)
            del missing[f"stage_{stage}_started_epoch_ns"]
            with self.assertRaises(KeyError):
                validate_seal(missing)

    def test_no_percentiles_for_short_or_smoke(self):
        self.assertEqual(distribution(list(range(1, 21)), True), {"n": 20, "p50": 10, "p95": 19, "max": 20})
        self.assertNotIn("p95", distribution(list(range(19)), True))
        self.assertNotIn("p95", distribution(list(range(25)), False))
        data = self.plan["profiles"]["daily32"]
        summary = summarize(data, [], "matrix")
        self.assertEqual([op["mode"] for op in summary["operations"] if op["operation"] == "find"],
                         ["visual", "source"])
        self.assertNotIn("present_ns", summary["operations"][2])

    def test_duplicate_runs_or_environment_mixing(self):
        def row(i):
            return {"spawn_epoch_ns": i * 4, "operations": [{"trigger_epoch_ns": i * 4 + 1,
                    "display_cutoff_epoch_ns": i * 4 + 3}], "app_sha256": "one", "environment": "display",
                    **{key: str(i) for key in ("run_id", "raw_sha256", "presentation_sha256",
                                                "trace_digest", "spec_sha256")}}
        validate_independence([row(1), row(2)])
        for field in ("run_id", "raw_sha256", "presentation_sha256", "trace_digest", "spec_sha256", "spawn_epoch_ns"):
            with self.assertRaises(ValueError):
                validate_independence([row(1), {**row(2), field: row(1)[field]}])
        for field in ("environment", "app_sha256"):
            with self.assertRaises(ValueError):
                validate_independence([row(1), {**row(2), field: "other"}])

    def test_no_silent_resume_over_partial_or_changed_checkpoint(self):
        directory = self.root / "resume"
        directory.mkdir()
        jobs = schedule(self.plan, "smoke")
        value = checkpoint(self.plan, "smoke", jobs, {}, [], "unknown")
        self.assertFalse(value["scheduled_subset_complete"])
        write_json(directory / "plan.json", self.plan)
        write_json(directory / "checkpoint.json", value)
        with self.assertRaises(ValueError):
            restore(directory, self.plan, "smoke", jobs, self.manifest, {})
        (directory / "orphan").mkdir()
        with self.assertRaises(ValueError):
            restore(directory, self.plan, "smoke", jobs, self.manifest, {})

    def test_scroll_positions_and_display_intervals(self):
        row = {"op": "scroll", "frames": "5,7,8", "candidate_frames": "5,6,7,8",
               "behavior": "5:1:99:100:900:8,7:2:99:200:900:8,8:3:99:300:900:8",
               "display_cutoff_epoch_ns": "100000000"}
        frames = {i: {"frame_id": i, "utc_ns": i * daily.MS} for i in (5, 6, 7, 8)}
        def shown(toc, tables, frames, packet, buffers):
            first = int(packet["candidate_frames"].split(",")[0])
            return frames[first], {"display_start_trace_ns": first * 10 * daily.MS,
                                   "commit_trace_ns": first * 5 * daily.MS, "display": "test"}, []
        _, evidence = scroll_displays({"start_epoch_ns": 0}, {}, frames, row, set(), shown)
        self.assertEqual(evidence["intervals_ns"], [20_000_000, 10_000_000])
        for before, after in (("200", "100"), ("300", "nan"), ("8:3:", "7:3:"), ("900:8", "900:0")):
            with self.assertRaises(ValueError):
                geometry({**row, "behavior": row["behavior"].replace(before, after)})
        with self.assertRaises(ValueError):
            scroll_displays({"start_epoch_ns": 0}, {}, frames, {**row, "display_cutoff_epoch_ns": "80000000"},
                            set(), shown)
        with self.assertRaises(ValueError):
            geometry({"op": "scroll-end", "frames": "8", "behavior": "8:3:99:300:900:8"})


if __name__ == "__main__":
    unittest.main(verbosity=2)
