"""本机验收分态；只用小合成数字，不把自测写成设备测量。"""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from m6_mac_capture import BUILD, FOCUS_BUILD, admitted, focus_jobs

from check_m6_mac_gate import compare, evaluate
from draft_m6_mac_budget import comparison


class LocalGateTests(unittest.TestCase):
    def setUp(self):
        self.rule = dict(cell="daily32/cold", metric="busy", field="max", op="<=", limit=50,
                         unit="ns", observe_only=False)
        self.value = comparison("daily32/cold", "busy", dict(max=50, n=20), 50, field="max")

    def test_focus_is_a_separate_fixed_alternating_control_matrix(self):
        self.assertNotEqual(FOCUS_BUILD, BUILD)
        jobs = focus_jobs()
        self.assertEqual(len(set(jobs)), 40)
        for n in range(20):
            self.assertEqual(jobs[2*n:2*n+2], [
                ("valid-formula", "control", "cold", n+1),
                ("valid-mermaid", "control", "cold", n+1)])
        for broken in (jobs[:-1], list(reversed(jobs)), jobs + jobs[:1]):
            with patch("m6_mac_capture.asset.planned", return_value=broken):
                with self.assertRaises(ValueError):
                    focus_jobs()

    def test_extra_load_check_applies_before_launch_only_to_the_new_full_run(self):
        self.assertTrue(admitted(3200, 65, None, 52.02, False))
        self.assertFalse(admitted(3200, 65, None, 52.02, True))
        self.assertTrue(admitted(3200, 65, None, 4.99, True))
        for strict in (True, False):
            self.assertFalse(admitted(3200, 65, 90, 5, strict))
            self.assertFalse(admitted(3200, 65, 69, 4, strict))
            self.assertFalse(admitted(3200, 59, 90, 4, strict))
            self.assertFalse(admitted(100000, 65, 90, 4, strict))

    def test_early_stop_uses_fixed_nearest_rank_and_keeps_observations(self):
        from m6_mac_stop import certain, difference
        rule = dict(self.rule, field="p95")
        self.assertFalse(certain(rule, [50] * 19 + [51]))
        self.assertTrue(certain(rule, [51, 52]))
        self.assertFalse(certain(dict(rule, observe_only=True), [99] * 20))
        fps = dict(rule, field="p50", op=">=", limit=60)
        self.assertFalse(certain(fps, [59] * 9 + [60] * 11))
        self.assertTrue(certain(fps, [59] * 10))
        self.assertFalse(certain(self.rule, [50]))
        self.assertTrue(certain(dict(self.rule, op="<"), [50]))
        self.assertFalse(difference([60, 61], [50] * 18, 8))
        self.assertTrue(difference([60, 61], [50] * 19, 8))
        self.assertFalse(difference([58, 61], [50] * 19, 8))

    def test_missing_and_blocked(self):
        self.assertEqual(compare([], [self.value])["counts"], {"budget_not_frozen": 1})
        self.assertEqual(compare([self.rule], [])["counts"], {"not_tested": 1})
        for wrong in [dict(limit=51), dict(op="<"), dict(unit="ms"), dict(observe_only=True)]:
            self.assertEqual(compare([dict(self.rule, **wrong)], [self.value])["counts"], {"blocked": 1})
        self.value["stats"]["n"] = 19
        self.assertEqual(compare([self.rule], [self.value])["status"], "blocked")

    def test_threshold_and_observation(self):
        self.assertEqual(compare([self.rule], [self.value])["status"], "passed")
        self.rule["op"] = "<"
        self.value.update(op="<", outside_proposal=True)
        self.assertEqual(compare([self.rule], [self.value])["status"], "over_budget")
        self.rule.update(observe_only=True)
        self.value.update(basis="observation-only")
        self.assertEqual(compare([self.rule], [self.value])["counts"], {"observation_only": 1})

    def test_corruption_and_duplication(self):
        self.value["stats"]["max"] = 51
        self.assertEqual(compare([self.rule], [self.value])["status"], "blocked")
        with self.assertRaises(ValueError):
            compare([self.rule], [self.value, self.value])

    def test_no_records(self):
        with TemporaryDirectory() as folder:
            base = Path(folder)
            result = evaluate(base)
            self.assertEqual(result["status"], "budget_not_frozen")
            self.assertEqual(result["v1_release"], "blocked")
            self.assertEqual(set(result["required_platforms"].values()), {"not_tested"})
            (base / "m6_m5_local_budget.json").write_text("{}")
            for family in ("edit", "asset"):
                (base / f"verify-{family}-01").mkdir()
            self.assertEqual(evaluate(base)["status"], "blocked")


if __name__ == "__main__":
    unittest.main()
