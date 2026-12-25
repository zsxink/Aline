"""装配拒绝路径，无需挂载或调用系统签名工具。"""
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
import plistlib
from tempfile import TemporaryDirectory
import unittest

import package_macos_app as app


class PackageTests(unittest.TestCase):
    def test_manifest_rejected_before_writing(self):
        for key, value in (("CFBundleExecutable", "../../escape"),
                           ("CFBundleIdentifier", "other"),
                           ("CFBundleShortVersionString", "999"),
                           ("CFBundleDocumentTypes", [])):
            with self.subTest(key=key), TemporaryDirectory() as directory:
                root = Path(directory)
                manifest = plistlib.loads(app.DEFAULT_MANIFEST.read_bytes())
                manifest[key] = value
                path = root / "Info.plist"
                path.write_bytes(plistlib.dumps(manifest))
                with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                    app.package(path, path, app.DEFAULT_ICON, root / "Aline.app")
                self.assertFalse((root / "Aline.app").exists())

    def test_occupied_target_preserved(self):
        with TemporaryDirectory() as directory:
            out = Path(directory) / "Aline.app"
            out.symlink_to("missing")
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                app.package(app.DEFAULT_MANIFEST, app.DEFAULT_MANIFEST, app.DEFAULT_ICON, out)
            self.assertTrue(out.is_symlink())
            self.assertFalse(out.exists())
