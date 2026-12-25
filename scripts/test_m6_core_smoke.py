"""六场景摘要的失败保留检查，不启动窗口。"""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import m6_core_smoke as smoke


class CoreSmokeTests(unittest.TestCase):
    def test_resource_failure_keeps_verified_probe_summary(self):
        with TemporaryDirectory() as temp:
            output = Path(temp) / "output"
            verified = dict(pid=123, operations=7, application_frames=20)
            with patch.object(smoke, "candidate", return_value=(Path("build"), {})), \
                    patch.object(smoke, "sha256", return_value=smoke.LEAN_BUILD), \
                    patch.object(smoke, "evidence_file", return_value=Path("budget")), \
                    patch.object(smoke, "BUDGET", smoke.LEAN_BUILD), \
                    patch.object(smoke, "matrix_plan", return_value=({}, {"profiles": {}})), \
                    patch.object(smoke, "CASES", ("mermaid",)), \
                    patch.object(smoke, "resource_case", return_value=(b"", {}, {})), \
                    patch.object(smoke, "collect"), \
                    patch.object(smoke, "finish", return_value=verified.copy()), \
                    patch.object(smoke, "verify_resource", side_effect=ValueError("缺少可见帧")):
                self.assertFalse(smoke.run(Path(temp), output))
            result = json.loads((output / "summary.json").read_text())["cases"]["mermaid"]
            self.assertEqual(result, dict(verified, passed=False, error="ValueError", reason="缺少可见帧"))


if __name__ == "__main__":
    unittest.main()
