#!/usr/bin/env python3
"""验证 Finder 关联驱动在记录失败后仍撤回测试注册，不接触系统关联。"""

from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import drive_m5_association as driver


class RegistrationCleanupTest(unittest.TestCase):
    def test_registered_bundle_is_unregistered_if_evidence_write_fails(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            work = root / "work"
            bundle = work / "Aline.app"
            contents = bundle / "Contents"
            executable = contents / "MacOS" / "aline"
            executable.parent.mkdir(parents=True)
            executable.touch(mode=0o700)
            icon = contents / "Resources" / "aline.icns"
            icon.parent.mkdir()
            icon.touch()
            (contents / "PkgInfo").write_bytes(b"APPL????")
            (contents / "Info.plist").write_bytes(driver.MANIFEST.read_bytes())

            def save_evidence(path, _payload):
                if path.name == "lsregister-register.json":
                    raise OSError("证据目录无法写入")

            observation = {"uti": driver.MARKDOWN_UTI, "default_bundle_id": "fixture.editor",
                           "default_url": "fixture-editor.app"}
            commands = []

            def run_process(args, **_options):
                if args[0] == str(driver.LSREGISTER):
                    commands.append(args[1:])
                return subprocess.CompletedProcess(args, 0, "", "")

            with (
                patch.object(driver, "compile_probe", return_value=root / "probe"),
                patch.object(driver, "package_bundle",
                             return_value=(bundle, {"files": {"plist": {"sha256": "same"}}})),
                patch.object(driver, "sha256", return_value="same"),
                patch.object(driver.subprocess, "run", side_effect=run_process),
                patch.object(driver, "probe", return_value=observation),
                patch.object(driver, "wait_candidate", return_value=observation),
                patch.object(driver, "write_json", side_effect=save_evidence),
            ):
                with self.assertRaisesRegex(OSError, "证据目录无法写入"):
                    driver.run_registration(root, work, root, lambda *_: None)

            self.assertEqual(commands, [["-f", str(bundle)], ["-u", str(bundle)]])


if __name__ == "__main__":
    unittest.main()
