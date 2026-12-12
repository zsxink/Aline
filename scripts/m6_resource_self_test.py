"""3.2 显示身份与统计拒收自检，无需桌面。"""
from pathlib import Path
import tempfile
import unittest

from m6_resource_candidate import profile_for
from m6_resource_frames import events_in
from m6_resource_matrix import planned
from m6_edit_matrix_rollup import distribution


class ResourceTests(unittest.TestCase):
    def check_rows(self, events):
        frames = {n: dict(mode="visual", revision=int(n == 9), window_id=42,
                          utc_ns=1000 + n, document_seq=1) for n in (4, 6, 8, 9)}
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp).resolve()
            with (d / "resources.tsv").open("w") as f:
                print("request\torigin_frame\tframe\tkind\tstage\telapsed_ns\tepoch_ns", file=f)
                for i, (frame, stage) in enumerate(events, 100):
                    print(1, 4, frame, "image", stage, i, 1000 + i, sep="\t", file=f)
            return events_in(d, frames)

    def test_bound_same_frame(self):
        self.assertEqual(4, len(self.check_rows([(4, "request"), (0, "adopt"), (6, "ready"),
                                                (6, "visible-ready")])[1]))

    def test_reject_mismatch(self):
        for bad in ([(4, "request")], [(0, "adopt"), (0, "adopt")],
                    [(0, "dropped"), (6, "ready")], [(0, "adopt"), (9, "ready")],
                    [(0, "adopt"), (6, "ready"), (8, "visible-ready")],
                    [(0, "diagnose"), (6, "ready")]):
            with self.subTest(rows=bad), self.assertRaises(ValueError):
                self.check_rows([(4, "request"), *bad])

    def test_warmup_and_scope(self):
        for phase in ("early", "settled"):
            profile = profile_for("multi-image-pressure", b"ALINE_IMAGE_EDIT", phase, "hot")
            warm, actual = profile["cases"]["hot"].splitlines()
            self.assertIn("|hot|0|fixture.md|warmup|", warm)
            self.assertEqual(warm.split("|")[6:], actual.split("|")[6:])
            self.assertEqual(warm.count("input:16:IN"), 1)
        self.assertEqual(8, len(planned("smoke")))
        self.assertEqual(160, len(set(planned("matrix"))))
        self.assertNotIn("p95", distribution(list(range(19)), True))
        self.assertEqual(19, distribution(list(range(1, 21)), True)["p95"])


if __name__ == "__main__":
    unittest.main()
