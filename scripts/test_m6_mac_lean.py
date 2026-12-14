"""默认不打开窗口；不把未足额分位、额外启动或后续帧冒充达标。"""
from collections import Counter
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import check_m6_mac_lean as runner
from m6_mac_lean import metric, plan, select
from m6_resource_matrix import planned


class LeanTest(unittest.TestCase):
    def test_no_args_is_plan_and_missing_evidence_does_not_collect(self):
        stream = io.StringIO()
        with patch.object(runner, "collect") as native, patch.object(runner, "lifecycle") as life:
            with redirect_stdout(stream):
                self.assertEqual(runner.main([]), 0)
            self.assertEqual(json.loads(stream.getvalue()), plan())
            with redirect_stdout(io.StringIO()):
                self.assertEqual(runner.main(["--base", "logs/validation/nonexistent-lean-fixture"]), 1)
            native.assert_not_called()
            life.assert_not_called()

    def test_fixed_plan_includes_all_behavior_and_high_risk(self):
        result = plan()
        self.assertEqual(result["native_processes"], 115)
        self.assertLessEqual(result["native_processes"] * 4, 526)
        self.assertEqual(sum(result["cells"].values()) + 6 + 12, 115)
        self.assertEqual(Counter(result["cells"].values()), {1: 17, 2: 8, 3: 2, 6: 3, 20: 2})
        for cell in ("chinese5", "equal4", "plus4"):
            self.assertEqual(result["cells"][cell + "/cold"], 6)
        for cell in ("valid-mermaid", "valid-formula"):
            self.assertEqual(result["cells"][cell + "/control/cold"], 20)
        self.assertFalse(result["release_accepted"])

    def test_first_n_not_fastest(self):
        jobs = planned("matrix")
        small = select("asset28", jobs)
        self.assertEqual(len(small), 54)
        self.assertEqual(small, [j for j in jobs if j in small])
        self.assertEqual([j[-1] for j in small if j[:2] == ("valid-formula", "render")], [1, 2, 3])
        with self.assertRaises(ValueError):
            select("asset28", jobs[1:] + jobs[-1:])
        with self.assertRaises(ValueError):
            select("asset28", jobs[::-1])

    def test_no_automatic_retries_or_overwriting_archives(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "verify-asset28-01").mkdir()
            with patch.object(runner, "lifecycle") as life, self.assertRaises(ValueError):
                runner.collect(root)
            life.assert_not_called()

    def test_native_plan_only_launches_lean_families(self):
        sizes = {"controls28": 6, "lean-asset28": 54, "lean-edit28": 43}
        def args(base, family):
            n = sizes[family]
            if family == "controls28":
                return None, {}, [None] * n
            fields = 2 if family == "lean-edit28" else 3
            jobs = [(*k.split("/"), i) for k, count in plan()["cells"].items()
                    if len(k.split("/")) == fields for i in range(1, count+1)]
            return None, {}, jobs
        with TemporaryDirectory() as tmp, patch.object(runner.m, "batch", args), \
                patch.object(runner.m, "current_build", return_value={}), \
                patch.object(runner, "headless"), patch.object(runner, "native_ready"), \
                patch.object(runner, "lifecycle") as life, \
                patch.object(runner.m, "run") as run:
            runner.collect(Path(tmp))
            life.assert_called_once_with(Path(tmp), True, unlaunched={})
            self.assertEqual([(c.args[1], c.args[3]) for c in run.call_args_list], list(sizes.items()))

    def test_wrong_schedule_fails_before_any_window(self):
        with TemporaryDirectory() as tmp, patch.object(runner.m, "batch", return_value=(None, {}, [])), \
                patch.object(runner.m, "current_build", return_value={}), patch.object(runner, "headless"), \
                patch.object(runner, "lifecycle") as life, self.assertRaises(ValueError):
            runner.collect(Path(tmp))
        life.assert_not_called()

    def test_full_matrix_native_needs_explicit_switch(self):
        path = Path(__file__).with_name("m6_mac_capture.py")
        for family in ("asset28", "edit28", "asset", "edit"):
            done = subprocess.run([sys.executable, str(path), "--family", family, "--native-idle",
                                   "--base", "logs/validation/nonexistent-lean-fixture"],
                                  capture_output=True, text=True, timeout=10)
            self.assertEqual(done.returncode, 2)
            self.assertIn("--manual-full", done.stderr)

    def test_partial_is_not_p95_and_definite_failure_is_not_hidden(self):
        rule = dict(field="p95", limit=50, op="<=", observe_only=False)
        for n in (1, 6, 19):
            row = metric(rule, [25] * n)
            self.assertEqual(row["status"], "under_tested")
            self.assertNotIn("p95", row)
        self.assertEqual(metric(rule, [51, 52])["status"], "over_budget")
        self.assertEqual(metric(rule, [50]*19 + [55])["p95"], 50)
        self.assertEqual(metric(rule, [50]*18 + [51]*2)["status"], "over_budget")
        self.assertEqual(metric(dict(rule, field="max"), [51])["status"], "over_budget")
        self.assertEqual(metric(dict(rule, field="max", op="<"), [50])["status"], "over_budget")
        self.assertEqual(metric(dict(rule, observe_only=True), [99])["status"], "observation_only")

    def test_zero_height_cannot_be_replaced_by_later_frame(self):
        def scroll(index, height):
            position = dict(frame_id=index, surface="content", visible_top_px=height)
            frames = [dict(presented_frame=index, position=position)]
            return dict(op_index=index, operation="scroll-start", scroll=dict(frames=frames))
        ops = [None]*23 + [scroll(23, 0), scroll(24, 95)]
        with self.assertRaises(ValueError):
            runner.first_height(ops)
        ops[23] = scroll(23, 95)
        self.assertEqual(runner.first_height(ops), 95)

    def test_duplicate_or_missing_process_blocks(self):
        rows = [dict(group="a", spawn=2*i, end=2*i+1, identity=i, run=str(i)) for i in range(115)]
        self.assertEqual(runner.audit_chain(rows)["processes"], 115)
        with self.assertRaises(ValueError):
            runner.audit_chain(rows[:114])
        rows[1]["identity"] = rows[0]["identity"]
        with self.assertRaises(ValueError):
            runner.audit_chain(rows)


if __name__ == "__main__":
    unittest.main()
