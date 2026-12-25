"""本机预检只标记环境差异，禁止把无窗口检查换算成发布通过。"""
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import json
import unittest
from unittest.mock import patch

import preflight_m6_mac as preflight


class MacPreflightTests(unittest.TestCase):
    def setUp(self):
        self.screen = dict(is_main=True, width=1512, height=982, pixel_width=3024,
                           pixel_height=1964, refresh_hz=120)
        self.host = dict(chip="Apple M5", ram=32 * 1024**3, arch="arm64", system="26B131",
                         xctrace="xctrace version 27.2 (27B52)", displays=[self.screen],
                         languages='(\n    "zh-Hans-CN"\n)')

    def test_matching_host_is_only_a_preflight(self):
        report = preflight.assess(self.host)
        self.assertEqual(report["status"], "preflight_only")
        self.assertFalse(report["native_started"])
        self.assertFalse(report["release_accepted"])

    def test_273_approval_does_not_extend_to_other_builds_or_release(self):
        current = dict(self.host, system="26C62", version="27.3")
        report = preflight.assess(current)
        self.assertEqual(report["status"], "preflight_only")
        self.assertEqual(report["budget"], preflight.BUDGET)
        self.assertEqual(report["lean_extension"], "27.3 (26C62)")
        self.assertFalse(report["release_accepted"])
        for change in (dict(system="26C63"), dict(version="27.4"), dict(chip="Apple M4")):
            self.assertEqual(preflight.assess(dict(current, **change))["status"], "blocked")

    def test_drift_is_reported_before_any_evidence_is_needed(self):
        for key, value in dict(system="26C62", chip="Apple M4", ram=16 * 1024**3, arch="x86_64",
                               languages='("en", "zh-Hans")', xctrace="xctrace version 27.20").items():
            with self.subTest(key=key):
                report = preflight.assess(dict(self.host, **{key: value}))
                self.assertEqual(report["status"], "blocked")
                self.assertEqual(report["mismatches"], [key])
        for screen in (dict(is_main=False), dict(refresh_hz=60), dict(pixel_width=1512)):
            actual = dict(self.host, displays=[dict(self.screen, **screen)])
            self.assertEqual(preflight.assess(actual)["mismatches"], ["display"])

    def test_default_does_not_prepare_or_launch(self):
        with patch.object(preflight, "host", return_value=dict(self.host, system="26C62")), \
                patch.object(preflight, "prepare") as prepare, redirect_stdout(StringIO()) as stream:
            self.assertEqual(preflight.main([]), 1)
            self.assertEqual(json.loads(stream.getvalue())["mismatches"], ["system"])
            prepare.assert_not_called()

    def test_native_lean_refuses_drift_before_old_candidate_lookup(self):
        import check_m6_mac_lean as runner
        with patch.object(preflight, "host", return_value=dict(self.host, system="26C62")), \
                patch.object(runner, "collect") as collect, redirect_stdout(StringIO()) as stream:
            self.assertEqual(runner.main(["--base", "logs/validation/missing", "--native-lean"]), 1)
            self.assertEqual(json.loads(stream.getvalue())["mismatches"], ["system"])
            collect.assert_not_called()

    def test_273_cannot_run_full_matrix_or_reuse_archive(self):
        import check_m6_mac_lean as runner
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "candidate-v29").mkdir()
            self.assertEqual(runner.identity(root), (runner.m.LEAN_BUILD, 29))
            for family in ("asset28", "edit28", "smoke28", "pilot28"):
                with self.assertRaisesRegex(ValueError, "只批准精简档"):
                    runner.m.batch(root, family)
            (root / "verify-asset28-01").mkdir()
            with self.assertRaisesRegex(ValueError, "禁止混用"):
                runner.replay(root)

    def test_273_requires_new_candidate_before_opening(self):
        import check_m6_mac_lean as runner
        actual = dict(self.host, system="26C62", version="27.3")
        with patch.object(preflight, "host", return_value=actual), \
                patch.object(runner, "collect") as collect, redirect_stdout(StringIO()) as stream:
            self.assertEqual(runner.main(["--base", "logs/validation/missing", "--native-lean"]), 1)
            self.assertIn("候选不匹配", json.loads(stream.getvalue())["reason"])
            collect.assert_not_called()

    def test_2731_load_exception_is_limited_to_the_registered_host(self):
        import m6_mac_capture as capture
        actual = dict(self.host, system="26C91", version="27.3.1")
        self.assertEqual(preflight.assess(actual)["lean_extension"], "27.3.1 (26C91)")
        self.assertEqual(preflight.assess(dict(actual, version="27.3"))["status"], "blocked")
        with TemporaryDirectory() as tmp:
            base = Path(tmp).resolve()
            self.assertEqual(capture.load_limit(base), 5)
            (base / "candidate-v29").mkdir()
            (base / "frozen-host.json").write_text("{}")
            self.assertEqual(capture.load_limit(base), 5)
            with patch.object(capture, "sha256", return_value=capture.HOST_2731):
                limit = capture.load_limit(base)
        self.assertEqual(limit, 8)
        self.assertFalse(capture.admitted(10, 60, 70, 6, True))
        self.assertTrue(capture.admitted(10, 60, 70, 7.99, True, limit))
        self.assertFalse(capture.admitted(10, 60, 70, 8, True, limit))
        self.assertFalse(capture.admitted(10, 60, 69, 6, True, limit))

    def test_changed_budget_rejected(self):
        with patch.object(preflight, "BUDGET", "wrong"), self.assertRaises(ValueError):
            preflight.assess(self.host)
