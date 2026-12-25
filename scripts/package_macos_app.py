#!/usr/bin/env python3
"""把已构建的 Aline 二进制装配为 macOS 应用包。

本脚本只做开发与验证用的装配，不安装到系统目录，也不调用 ``lsregister``：

1. 读取仓库内清单 ``app/resources/macos/Info.plist``，校验它与应用 crate
   版本一致；
2. 建立 ``Contents/{Info.plist,MacOS,Resources,PkgInfo}``；
3. 复制 ``target/debug/aline`` 与 ``docs/assets/app-icon/aline.icns``，
   保持源字节不变；
4. 用 ``plutil -lint`` 校验清单，并在 stdout 输出各文件的字节数与
   SHA-256，供驱动核对。

目标路径已存在时拒绝覆盖；调用方负责使用一次性临时目录。
"""

from __future__ import annotations

import argparse
import hashlib
import json
import plistlib
import re
import shutil
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
DEFAULT_BINARY = REPO / "target" / "debug" / "aline"
DEFAULT_MANIFEST = REPO / "app" / "resources" / "macos" / "Info.plist"
DEFAULT_ICON = REPO / "docs" / "assets" / "app-icon" / "aline.icns"


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def crate_version():
    """从 workspace 继承的 app 版本；格式不受支持时明确拒绝。"""
    app = (REPO / "app" / "Cargo.toml").read_text(encoding="utf-8")
    if not re.search(r"^version\.workspace\s*=\s*true\s*$", app, re.MULTILINE):
        fail("app/Cargo.toml 的版本不再是 workspace 继承，装配脚本需要更新")
    workspace = (REPO / "Cargo.toml").read_text(encoding="utf-8")
    section = workspace.split("[workspace.package]", 1)
    if len(section) != 2:
        fail("Cargo.toml 缺少 [workspace.package]")
    match = re.search(r'^version\s*=\s*"([^"]+)"\s*$', section[1], re.MULTILINE)
    if match is None:
        fail("Cargo.toml 的 [workspace.package] 缺少 version")
    return match.group(1)


def validate_manifest(manifest):
    """先固定包内路径和候选关联，避免从清单拼接任意目标。"""
    expected = {
        "CFBundleExecutable": "aline", "CFBundleIconFile": "aline.icns",
        "CFBundleIdentifier": "com.aline.editor", "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": crate_version(),
    }
    if not isinstance(manifest, dict) or any(manifest.get(k) != v for k, v in expected.items()):
        fail("应用身份、文件名或版本不符")
    types = manifest.get("CFBundleDocumentTypes")
    if not isinstance(types, list) or len(types) != 1 or not isinstance(types[0], dict):
        fail("缺少唯一 Markdown 候选声明")
    document = types[0]
    if (document.get("CFBundleTypeRole") != "Editor"
            or document.get("LSHandlerRank") != "Alternate"
            or document.get("CFBundleTypeExtensions") != ["md", "markdown"]
            or document.get("LSItemContentTypes") != ["net.daringfireball.markdown"]):
        fail("Markdown 候选关联不符")


def package(binary, manifest_path, icon, out):
    for path, label in (
        (binary, "二进制"),
        (manifest_path, "应用包清单"),
        (icon, "应用图标"),
    ):
        if not path.is_file():
            fail(f"缺少{label}：{path}")
    if out.exists() or out.is_symlink():
        fail(f"目标已存在，拒绝覆盖：{out}")

    manifest_bytes = manifest_path.read_bytes()
    manifest = plistlib.loads(manifest_bytes)
    validate_manifest(manifest)
    executable = manifest.get("CFBundleExecutable")
    icon_name = manifest.get("CFBundleIconFile")
    bundle_id = manifest.get("CFBundleIdentifier")
    version = manifest.get("CFBundleShortVersionString")
    if icon.name != icon_name:
        fail(f"清单图标名 {icon_name!r} 与源文件 {icon.name!r} 不一致")
    out.mkdir(parents=True)

    contents = out / "Contents"
    macos = contents / "MacOS"
    resources = contents / "Resources"
    macos.mkdir(parents=True)
    resources.mkdir()
    staged = macos / executable
    shutil.copyfile(binary, staged)
    staged.chmod(0o755)
    (contents / "Info.plist").write_bytes(manifest_bytes)
    shutil.copyfile(icon, resources / icon_name)
    (contents / "PkgInfo").write_bytes(b"APPL????")

    lint = subprocess.run(
        ["plutil", "-lint", str(contents / "Info.plist")],
        capture_output=True, text=True, timeout=30)
    if lint.returncode:
        fail(f"应用包清单校验失败：{(lint.stdout or lint.stderr).strip()}")

    files = {}
    for path in sorted(contents.rglob("*")):
        if not path.is_file():
            continue
        files[str(path.relative_to(out))] = {
            "bytes": path.stat().st_size,
            "sha256": sha256(path),
        }
    return {
        "bundle": str(out),
        "bundle_id": bundle_id,
        "executable": executable,
        "icon": icon_name,
        "short_version": version,
        "files": files,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default=str(DEFAULT_BINARY),
                        help="已构建的 aline 二进制")
    parser.add_argument("--manifest", default=str(DEFAULT_MANIFEST),
                        help="仓库内 Info.plist")
    parser.add_argument("--icon", default=str(DEFAULT_ICON),
                        help="aline.icns")
    parser.add_argument("--out", required=True, help="目标 .app 路径（必须不存在）")
    args = parser.parse_args(argv)
    result = package(Path(args.binary), Path(args.manifest), Path(args.icon),
                     Path(args.out))
    print(json.dumps(result, ensure_ascii=False, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())