"""仅限 v21 的预算草案，验证数值边界、统计单位与拒收行为。"""
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from draft_m6_mac_budget import MS, PINS, comparison, draft, resource_rows


class DraftTests(unittest.TestCase):
    def test_strict_prd_vs_inclusive_proposal(self):
        stats = dict(n=20, max=10 * MS, p95=9 * MS)
        self.assertTrue(comparison("daily32/cold", "processing", stats, 10 * MS,
                                   field="max", op="<")["outside_proposal"])
        self.assertFalse(comparison("daily32/cold", "presentation", stats, 9 * MS)["outside_proposal"])
        self.assertTrue(comparison("scroll", "rate", {"n": 20, "p50": 59}, 60,
                                   field="p50", op=">=", unit="fps")["outside_proposal"])

    def test_do_not_pool_partial_or_short_cells(self):
        for n in (1, 19, 40):
            with self.assertRaises(ValueError):
                comparison("sample", "metric", dict(n=n, p95=1), 10)

    def test_unpaired_comparison_needs_same_temperature(self):
        fields = {key: {"n": 20, "max": 30, "p95": 20}
                  for key in ("edit_present_ns", "resource_present_ns", "stall", "app_bytes")}
        cells = {"multi-image-pressure/early/hot": fields, "multi-image-pressure/settled/cold": fields}
        with self.assertRaises(KeyError):
            list(resource_rows(cells))
        control = {**fields, "edit_present_ns": {"n": 20, "p95": 10}}
        cells["multi-image-pressure/settled/hot"] = control
        delta, = [r for r in resource_rows(cells) if r["metric"] == "busy_minus_idle"]
        self.assertEqual(10, delta["stats"]["difference_of_p95"])

    def test_different_candidate_is_not_a_retest(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in PINS:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("{}")
            with self.assertRaisesRegex(ValueError, "v21"):
                draft(root)


if __name__ == "__main__":
    unittest.main()
