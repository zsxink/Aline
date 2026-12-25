#!/usr/bin/env python3
"""装配本机 arm64 开发预览。仅本地临时签名，不注册、不安装、不公证。"""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import plistlib
import subprocess
from tempfile import TemporaryDirectory

from ds_store import DSStore
from mac_alias import Alias

from evidence_paths import display_path
from package_macos_app import (DEFAULT_ICON, DEFAULT_MANIFEST, REPO, crate_version,
                               fail, package, sha256, validate_manifest)

BINARY = REPO / "target/release/aline"
BACKGROUND = ".background/aline.png"
POSITIONS = {"Aline.app": (156, 170), "Applications": (484, 170)}
WINDOW = {"WindowBounds": "{{200, 150}, {640, 380}}", "ShowToolbar": False,
          "ShowSidebar": False, "ShowStatusBar": False, "ShowPathbar": False}
VIEW = {"arrangeBy": "none", "iconSize": 104.0, "textSize": 14.0,
        "backgroundType": 2, "labelOnBottom": True, "viewOptionsVersion": 1}


def run(*args):
    return subprocess.check_output(args, timeout=120)


@contextmanager
def mounted(image, mode):
    data = run("hdiutil", "attach", image, mode, "-nobrowse", "-noautoopen", "-plist")
    entities = plistlib.loads(data)["system-entities"]
    try:
        volume, = [Path(e["mount-point"]) for e in entities if "mount-point" in e]
        yield volume
    finally:
        run("hdiutil", "detach", entities[0]["dev-entry"])


def configure(volume, background):
    target = volume / BACKGROUND
    target.parent.mkdir()
    target.write_bytes(background)
    alias = Alias.for_file(str(target)).to_bytes()
    with DSStore.open(str(volume / ".DS_Store"), "w+") as store:
        store["."]["vSrn"] = ("long", 1)
        store["."]["bwsp"] = WINDOW
        store["."]["icvp"] = dict(VIEW, backgroundImageAlias=alias)
        for name, point in POSITIONS.items():
            store[name]["Iloc"] = point


def verify(volume, background, binary_hash):
    if not os.statvfs(volume).f_flag & os.ST_RDONLY:
        fail("最终映像未只读挂载")
    if os.readlink(volume / "Applications") != "/Applications":
        fail("安装入口不符")
    app = volume / "Aline.app"
    contents = app / "Contents"
    validate_manifest(plistlib.loads((contents / "Info.plist").read_bytes()))
    if (sha256(contents / "Resources/aline.icns") != sha256(DEFAULT_ICON)
            or sha256(contents / "MacOS/aline") != binary_hash):
        fail("挂载后的图标或程序与装配结果不符")
    run("codesign", "--verify", "--strict", app)
    if (volume / BACKGROUND).read_bytes() != background:
        fail("安装背景内容不符")
    with DSStore.open(str(volume / ".DS_Store"), "r") as store:
        view = store["."]["icvp"]
        alias = Alias.from_bytes(view.pop("backgroundImageAlias"))
        if (alias.volume.name != "Aline" or alias.target.posix_path != "/" + BACKGROUND
                or view != VIEW or store["."]["bwsp"] != WINDOW
                or any(store[name]["Iloc"] != point for name, point in POSITIONS.items())):
            fail("安装窗口布局或背景引用不符")


def build(out):
    if out.exists() or out.is_symlink():
        fail("输出路径已占用，拒绝覆盖")
    if run("lipo", "-archs", BINARY).split() != [b"arm64"]:
        fail("预览要求 arm64 程序")
    out.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=out.parent) as directory:
        work = Path(directory).resolve()
        app = work / "Aline.app"
        package(BINARY, DEFAULT_MANIFEST, DEFAULT_ICON, app)
        run("codesign", "--force", "--sign", "-", "--timestamp=none", app)
        binary_hash = sha256(app / "Contents/MacOS/aline")
        run("sips", "-s", "format", "png", DEFAULT_MANIFEST.with_name("dmg-background.svg"),
            "--out", work / "background.png")
        background = (work / "background.png").read_bytes()
        scratch, final = work / "scratch.dmg", work / "preview.dmg"
        run("hdiutil", "create", "-fs", "HFS+", "-volname", "Aline",
            "-size", "100m", scratch)
        with mounted(scratch, "-readwrite") as volume:
            run("ditto", app, volume / "Aline.app")
            (volume / "Applications").symlink_to("/Applications")
            configure(volume, background)
        run("hdiutil", "convert", scratch, "-format", "UDZO", "-o", final)
        with mounted(final, "-readonly") as volume:
            verify(volume, background, binary_hash)
        os.link(final, out)
    return {"image": display_path(out), "sha256": sha256(out), "arch": "arm64",
            "signature": "ad-hoc", "release_accepted": False}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=REPO / "target" /
                        f"Aline-{crate_version()}-arm64-preview.dmg")
    print(json.dumps(build(parser.parse_args().out), ensure_ascii=False))
