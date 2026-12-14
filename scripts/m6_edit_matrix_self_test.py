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
from m6_daily_evidence import validate_probe, verify_published_settings
from m6_async_seal import STAGES, FIND_STAGES, FIND_METHOD, validate_seal, validate_segments
import m6_daily_pair_self_test as daily
from m6_edit_matrix import restore
from m6_edit_matrix_plan import matrix_plan
from m6_edit_matrix_rollup import checkpoint, distribution, schedule, summarize, trace_digest, validate_independence
from m6_scroll_evidence import geometry, scroll_displays
from m6_visible_evidence import MESSAGES, validate_visible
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
        self.assertEqual((len(self.paths), len(profiles), len(set(jobs))), (17, 19, 366))
        self.assertEqual(self.plan["pending_native"], [])
        self.assertEqual(len(schedule(self.plan, "smoke")), 7)
        self.assertEqual(schedule(self.plan, "threshold"), schedule(self.plan, "boundary")[2:4])
        scouts = [job for scope in ("smoke", "boundary", "structure", "temperatures")
                  for job in schedule(self.plan, scope)]
        self.assertEqual(len(scouts), len(set(scouts)))
        self.assertEqual(set(scouts), {j for j in jobs if j[2] == 1})
        for key, profile in profiles.items():
            for temp, spec in profile["cases"].items():
                self.assertEqual(spec.count("warmup"), int(temp == "hot" or "prior_sha256" in profile))
                self.assertEqual(sum(j[:2] == (key, temp) for j in jobs), 20 if profile["performance"] else 1)
        self.assertIn("replace:124:6:新文", profiles["unicode"]["cases"]["cold"])
        self.assertIn("stale:20:X", profiles["long-visual"]["cases"]["hot"])
        self.assertIn("position-source:12;input:12:X;commit", profiles["equal4"]["cases"]["cold"])
        self.assertEqual(profiles["equal4"]["steps"][2:5], [
            ["position-source", "source", 0, "source_position"],
            ["input", "source", 0, "text_processing"], ["commit", None, 1, "block_commit"]])
        for size in (1, 4):
            eq, above = (profiles[f"{suffix}{size}"] for suffix in ("equal", "plus"))
            self.assertEqual(eq["expect"], "Visual")
            self.assertEqual(above["expect"], "SourceReason")
            for offset, data in enumerate((eq, above)):
                self.assertEqual(self.paths[data["sample"]].stat().st_size, data["threshold_bytes"] + offset)
                self.assertNotIn("large_document_source_threshold_bytes", data["settings"])
                self.assertEqual(data["change_threshold"], size == 1)
                if size == 1:
                    self.assertIn("open;set-threshold;reopen;undo-all", data["cases"]["cold"])
                    self.assertEqual([s[1] for s in data["steps"]], ["visual", "visual", "source" if offset else "visual"])

    def test_long_doc_is_exact_subsequence_and_smoke_is_separate(self):
        jobs = [j for j in schedule(self.plan, "matrix") if j[0] in {"equal4", "plus4", "chinese5"}]
        self.assertEqual(schedule(self.plan, "long-doc"), jobs)
        self.assertEqual(schedule(self.plan, "long-doc-smoke"), jobs[:3])
        self.assertEqual(len(set(jobs)), 60)
        for scope, target in [("long-doc-smoke", 1), ("long-doc", 20)]:
            trial = checkpoint(self.plan, scope, schedule(self.plan, scope), {}, [], "example")
            self.assertFalse(trial["scheduled_subset_complete"])
            self.assertFalse(trial["release_matrix_complete"])
            self.assertEqual({c["target"] for c in trial["cells"].values()}, {target})
        profiles = dict(self.plan["profiles"])
        del profiles["plus4"]
        with self.assertRaisesRegex(ValueError, "长文原矩阵"):
            schedule({"profiles": profiles}, "long-doc")

    def test_threshold_persistence_is_not_the_seed_or_an_unrelated_key(self):
        seed = "[general]\nautosave = false\n"
        published = seed + "[editor]\nlarge_document_source_threshold_bytes = 1048576\n"
        verify_published_settings(published)
        for invalid in (seed, published.replace("1048576", "4194304"), published + "[editor]\n",
                        published.replace("[editor]", "[other]"), published + "other = true\n"):
            with self.assertRaises(ValueError):
                verify_published_settings(invalid)

    def test_rejection_uses_new_process_and_different_known_document(self):
        from m6_daily_evidence import materialize
        from m1_trace_record import sha256
        self.assertEqual(schedule(self.plan, "boundary")[:2], [("invalid", "cold", 1), ("budget", "cold", 1)])
        for key, reason in [("invalid", "invalid-utf8"), ("budget", "mapping-budget")]:
            case = self.plan["profiles"][key]
            self.assertFalse(case["performance"])
            self.assertIn(reason, case["open_behavior"])
            self.assertEqual(case["prior_sha256"], sha256(self.paths["m1-performance-32KiB"]))
            self.assertNotEqual(case["prior_sha256"], case["fixture_sha256"])
            self.assertEqual(case["prior_sha256"], case["expected_edit_sha256"])
            spec = materialize(case, "cold", self.manifest.parent)
            setup, measured = spec.splitlines()
            self.assertIn("/prior.md|warmup|open|visual", setup)
            self.assertIn("/fixture.md|perf|open|reject-keep", measured)

    def test_only_rejection_control_accepts_same_preexisting_document(self):
        from m6_daily_calibration import check_empty_control
        control = {"started_epoch_ns": 2, "cutoff_epoch_ns": 4, "frame_id": 1,
                   "window_id": "9", "run_id": "x", "pid": "42", "display_turns": "6"}
        launch = {"pid": 42, "run_id": "x", "temperature": "cold"}
        ops = [{"trigger_epoch_ns": 6, "window_id": "9", "frames": "3", "candidate_frames": "3"}]
        blank = {"window_id": 9, "frame_id": 1, "utc_ns": 3, "document_seq": 0, "revision": 0,
                 "viewport_width": 960, "viewport_height": 640, "mode": "none"}
        before = dict(blank, frame_id=2, utc_ns=5, document_seq=1, mode="visual")
        after = dict(before, frame_id=3, utc_ns=7)
        args = (control, launch, 1, ops)
        check_empty_control(*args, [blank, before, after], reject_keep=True)
        with self.assertRaises(ValueError):
            check_empty_control(*args, [blank, before, after])
        for mismatch in ([], [dict(before, revision=1)], [dict(before, document_seq=2)],
                         [dict(before, mode="source")], [dict(before, window_id=8)]):
            with self.assertRaises(ValueError):
                check_empty_control(*args, [blank, *mismatch, after], reject_keep=True)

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
        # 既有同步查找夹具只用于历史命中和阈值反例，绝不进入新矩阵。
        data = deepcopy(self.plan["profiles"]["daily32"])
        data["steps"][2] = ["commit", None, 1, "block_commit"]
        data.pop("find_method")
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

    def test_long_doc_cpu_buckets_separate_worker_and_clip_uncertain_edges(self):
        from unittest.mock import patch
        from m6_commit_cpu import long_doc_profile
        record = {"busy_trace_ns": (90, 150), "commit_trace_ns": (0, 30),
                  "clock_uncertainty_ns": 5, "pid": 1, "uuid": "test"}
        samples = [(31, False, ["ParseRefreshJob"]), (53, False, ["ReaderIndex11from_parsed", "ParseRefreshJob"]),
                   (75, False, ["ParseRefreshJob"]), (88, True, ["drop_glue"]), (91, True, ["drop_glue"]),
                   (99, False, ["ignored"]), (99, True, ["drop_glue"]), (130, True, ["unknown"]),
                   (145, True, ["ReaderSurface10from_index"])]
        with patch("m6_commit_cpu.profile_rows", return_value=samples):
            self.assertEqual(long_doc_profile(record, "fixture"), {
                "before_busy_background": {"refresh": 1, "index": 1}, "busy_ui": {"drop": 1, "other": 1}})

    def test_no_percentiles_for_short_or_smoke(self):
        self.assertEqual(distribution(list(range(1, 21)), True), {"n": 20, "p50": 10, "p95": 19, "max": 20})
        self.assertNotIn("p95", distribution(list(range(19)), True))
        self.assertNotIn("p95", distribution(list(range(25)), False))
        data = self.plan["profiles"]["daily32"]
        summary = summarize(data, [], "matrix")
        self.assertEqual([op["mode"] for op in summary["operations"] if op["operation"] == "find"],
                         ["visual", "source"])
        self.assertIn("present_ns", summary["operations"][2])
        for family in ("daily32", "daily128"):
            profile=self.plan["profiles"][family]
            self.assertEqual(profile["find_method"], FIND_METHOD)
            self.assertEqual(profile["steps"][2], ["cross-block", "visual", 1, "block_commit"])
            self.assertIn("input:12:X;cross-block:3;find:Section", profile["cases"]["hot"])

    def test_panel_search_requires_ordered_worker_and_delivery(self):
        row={}
        for name,a,b in [("find_processing", 5, 130),("find_queue", 10,20),
                         ("find_worker", 30,90), ("find_delivery", 100,110)]:
            prefix=f"stage_{name}_"
            row.update({prefix+"mono_start_ns": a, prefix+"mono_finish_ns": b,
                        prefix+"started_epoch_ns": a+1000, prefix+"finished_epoch_ns": b+1000,
                        prefix+"duration_ns": b-a})
        def verify(record):
            return validate_segments(record, FIND_METHOD, "find_processing", FIND_STAGES)
        self.assertEqual(verify(row)["find_worker_ns"],60)
        for stage in FIND_STAGES:
            with self.assertRaises(KeyError):
                verify({key:v for key,v in row.items() if not key.startswith(f"stage_{stage}_")})
        for field, value in [("worker_mono_start_ns", 17), ("worker_duration_ns", 0),
                             ("delivery_finished_epoch_ns", 1150), ("queue_mono_finish_ns", 38)]:
            with self.assertRaises(ValueError):
                verify({**row, "stage_find_"+field: value})

    def test_visible_frame_cannot_borrow_label_or_search_hit(self):
        frame = {"frame_id": 8, "mode": "source", "viewport_width": 960, "viewport_height": 640}
        pos = "0:127:0:777:4:2:0:content:0:420:18"
        notice = MESSAGES["large-source"].encode().hex()
        label = f"{notice}:20:30:310:33"
        earlier = f"7/{pos}/{label}/none"
        row = {"op": "reopen", "behavior": "applied mode=source large-source", "candidate_frames": "7,8",
               "visible_frames": f"{earlier},8/{pos}/{label}/none"}
        self.assertEqual(validate_visible(row, frame, {})["message"], MESSAGES["large-source"])
        for bad in ("none", "missing", "ff:2:2:1:1", f"{notice}:950:20:310:33", f"{notice}:20:30:0:33"):
            with self.assertRaises(ValueError):
                validate_visible(dict(row, visible_frames=f"{earlier},8/{pos}/{bad}/none"), frame, {})
        data = self.plan["profiles"]["daily32"]
        hit = "3:10:" + "Section".encode().hex() + ":26:87:83:87"
        row = {"op": "find", "op_index": "5", "behavior": "matches=728", "candidate_frames": "8",
               "visible_frames": f"8/{pos}/none/{hit}"}
        self.assertEqual(validate_visible(row, frame, data)["query"], "Section")
        for bad in ("missing", hit.replace("3:10", "4:11"), hit.replace("26:", "-1:"),
                    hit.replace("83:87", "83:640"), hit.replace("53", "54")):
            with self.assertRaises(ValueError):
                validate_visible(dict(row, visible_frames=f"8/{pos}/none/{bad}"), frame, data)
        for bad in (row["visible_frames"].replace("8/", "9/"), row["visible_frames"].replace(":18/", ":0/")):
            with self.assertRaises(ValueError):
                validate_visible(dict(row, visible_frames=bad), frame, data)

    def test_displayed_draft_is_not_a_memory_only_patch(self):
        frame = {"frame_id": 4, "mode": "visual", "viewport_width": 960, "viewport_height": 640}
        data = self.plan["profiles"]["unicode"]
        glyphs = "124:130:" + "新文".encode().hex() + ":50:227:86:227"
        row = {"op": "replace", "op_index": "1", "behavior": "mode=visual revision=0",
               "candidate_frames": "4", "visible_frames": "4/0:100:0:400:5:1:0:content:0:698:70/none/" + glyphs}
        self.assertEqual(validate_visible(row, frame, data)["edit"], "新文")
        for bad in ("none", "missing", glyphs.replace("124:", "125:"), glyphs.replace("86:", "1860:"),
                    glyphs.replace("新文".encode().hex(), "原文".encode().hex())):
            with self.assertRaises(ValueError):
                validate_visible(dict(row, visible_frames=row["visible_frames"].replace(glyphs, bad)), frame, data)
        for key in ("long-visual", "long-source"):
            self.assertIn("find:ALINE_V05_END;scroll-start;", self.plan["profiles"][key]["cases"]["cold"])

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

    def test_budget_causes_are_pinned_per_fixture_and_never_apply_to_source(self):
        from m6_scroll_evidence import LIMITS
        profiles = self.plan["profiles"]
        self.assertEqual(len(LIMITS), 4)
        for name, reason in LIMITS.items():
            data = profiles[name.replace("complexity-", "structure-")]
            self.assertEqual(data["scroll_surfaces"], {"visual": reason, "source": "content"})
            row = {"op": "scroll-end", "frames": "3", "behavior": f"3:0:1:0:0:1:0:100:{reason}"}
            geometry(row, reason)
            for wrong in (set(LIMITS.values()) | {"content"}) - {reason}:
                with self.assertRaises(ValueError):
                    geometry(row, wrong)
        self.assertEqual(profiles["structure-many-short-blocks"]["scroll_surfaces"]["visual"], "content")

    def test_only_known_surface_can_prove_explicit_budget_notice(self):
        from m6_scroll_evidence import NOTICE
        limited = [(name, mode) for name, data in self.plan["profiles"].items()
                   for mode, surface in data.get("scroll_surfaces", {}).items() if surface == NOTICE]
        self.assertEqual(limited, [("structure-single-giant-paragraph", "visual"),
                                   ("structure-long-line", "visual")])
        row = {"op": "scroll", "frames": "5,6,7", "candidate_frames": "5,6,7",
               "behavior": ",".join(f"{i}:0:1:0:0:1:0:29:{NOTICE}" for i in (5, 6, 7)),
               "display_cutoff_epoch_ns": "100000000"}
        frames = {i: {"frame_id": i, "utc_ns": i * daily.MS} for i in (5, 6, 7)}
        def shown(toc, tables, frames, packet, buffers):
            i = int(packet["candidate_frames"])
            return frames[i], {"display_start_trace_ns": i * 10 * daily.MS,
                               "commit_trace_ns": i * 5 * daily.MS, "display": "test"}, []
        _, notice = scroll_displays({"start_epoch_ns": 0}, {}, frames, row, set(), shown, NOTICE)
        self.assertIs(notice["motion"], False)
        self.assertEqual(len(notice["frames"]), 3)
        self.assertNotIn("effective_fps", notice)
        for before, after in ((NOTICE, "content"), (":29:", ":0:"), (":29:", ":nan:"),
                              (":0:1:0:0:", ":0:1:1:1:"), ("131072", "131071")):
            with self.assertRaises(ValueError):
                geometry({**row, "behavior": row["behavior"].replace(before, after)}, NOTICE)
        with self.assertRaises(ValueError):
            geometry(row, "content")
        source = {"op": "scroll", "frames": "5,6,7",
                  "behavior": ",".join(f"{i}:0:32:{i*100}:3000:0:1:400:content" for i in (5,6,7))}
        self.assertEqual(geometry(source, "content")[0]["input_rows"], 1)
        with self.assertRaises(ValueError):
            geometry({**source, "behavior": source["behavior"].replace(":1:400:", ":0:400:")}, "content")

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
