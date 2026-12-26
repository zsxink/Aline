#!/usr/bin/env python3
"""在隔离配置与文档上取证 M4 设置页。仅在明确允许前台操作时传 --foreground。"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import signal
import subprocess
import tempfile
import time

from PIL import Image, ImageOps, ImageStat

from drive_m4_theme_previews import Cua, DriverError, ROOT, SESSION, open_fixture, wait_window
from evidence_paths import resolve_path, write_json, write_text
from validation_output import require_validation_path

BUNDLE_ID = "local.aline.settings-validation"
PROFILE = "[general]\nlanguage = \"invalid\"\n\n[appearance]\nmode = \"dark\"\n"
FIXTURE = ("# 设置验收\n\n"
           "WrapProbeToken 先编辑这段内容，然后在设置里切换换行并回到正文。\n\n"
           + "LongSourceLine" * 24 + "\n\n"
           + "```text\n" + "LongCodeLine" * 24 + "\n```\n").encode()


def build_probe(work, evidence):
    spec = ROOT / "scripts" / "fixtures" / "isolation.json"
    cargo_home = Path(resolve_path(json.loads(spec.read_text())["cargo_home"]))
    if not cargo_home.is_dir():
        raise DriverError("缺少登记的隔离 Cargo 缓存")
    env = dict(os.environ, CARGO_HOME=str(cargo_home), CARGO_NET_OFFLINE="true")
    result = subprocess.run(
        ["cargo", "build", "--locked", "-p", "aline", "--message-format=json"],
        cwd=ROOT, env=env, capture_output=True, text=True, timeout=600,
    )
    write_text(evidence / "build.stderr", result.stderr)
    if result.returncode:
        write_text(evidence / "build.stdout", result.stdout)
        raise DriverError("构建原生验证宿主依赖失败")
    artifacts = {}
    for line in result.stdout.splitlines():
        row = json.loads(line)
        if row["reason"] == "compiler-artifact":
            for filename in row["filenames"]:
                if filename.endswith(".rlib"):
                    artifacts[row["target"]["name"]] = Path(filename)
    ui = artifacts["aline_ui"]
    core = artifacts["aline_app_core"]
    bundle = work / "AlineSettingsValidation.app"
    contents = bundle / "Contents"
    binary = contents / "MacOS" / "AlineSettingsValidation"
    binary.parent.mkdir(parents=True)
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": BUNDLE_ID,
        "CFBundleExecutable": binary.name,
        "CFBundleName": binary.name,
        "CFBundlePackageType": "APPL",
        "CFBundleVersion": "1",
    }))
    result = subprocess.run(
        ["rustc", "--edition", "2024", "-L", f"dependency={ui.parent}",
         "--extern", f"aline_ui={ui}", "--extern", f"aline_app_core={core}",
         str(ROOT / "scripts/fixtures/m4-settings/launch.rs"), "-o", str(binary)],
        cwd=ROOT, env=env, capture_output=True, text=True, timeout=120,
    )
    write_text(evidence / "link.stderr", result.stderr)
    if result.returncode:
        raise DriverError("链接原生验证宿主失败")
    return bundle, binary


def capture(cua, target, fixture, name, actions=()):
    path = cua.evidence / f"{name}.png"
    options = {"include_screenshot": True, "screenshot_out_file": str(path)}
    if actions:
        reply = cua.json("run_steps", {
            **target, "steps": list(actions), "observe": options,
            "delivery_mode": "foreground", "delay_ms": 220,
        }, name)
        if reply.get("ok") is False or reply.get("failed_step") is not None:
            raise DriverError(f"{name} 的窗口操作失败")
        state = (reply.get("observation") or {}).get("state", {})
    else:
        state = cua.json("get_window_state", {**target, **options}, name)
    if not path.is_file():
        raise DriverError(f"{name} 未生成窗口截图")
    with tempfile.TemporaryDirectory(prefix="aline-m4-settings-ocr-") as directory:
        ocr_path = path
        with Image.open(path) as screenshot:
            gray = screenshot.convert("L")
            if ImageStat.Stat(gray).mean[0] < 128:
                # 保留原始截图。仅调整识别副本的亮暗，坐标保持一致。
                ocr_path = Path(directory) / "light-for-ocr.png"
                ImageOps.invert(gray).save(ocr_path)
        read = subprocess.run(
            [str(fixture), str(ocr_path), "zh-Hans", "en-US"], capture_output=True,
            text=True, check=True, timeout=20,
        )
    observed = json.loads(read.stdout)
    write_json(cua.evidence / f"{name}.ocr.json", observed)
    return state, observed["regions"]


def find_text(regions, content, *, x_range=(0, 1), y_range=(0, 1)):
    compact = lambda value: "".join(value.lower().replace("換", "换").split())
    hits = [region for region in regions
            if compact(content) in compact(region["text"])
            and x_range[0] <= region["x"] <= x_range[1]
            and y_range[0] <= region["y"] <= y_range[1]]
    if not hits:
        raise DriverError(f"窗口未识别到 {content!r}")
    return hits[0]


def click(snapshot, content, **bounds):
    state, regions = snapshot
    hit = find_text(regions, content, **bounds)
    return {
        "tool": "click",
        "args": {
            "x": int(state["screenshot_width"] * hit["x"]),
            "y": int(state["screenshot_height"] * hit["y"]),
        },
    }


def key(*keys):
    if len(keys) == 1:
        return {"tool": "press_key", "args": {"key": keys[0]}}
    return {"tool": "hotkey", "args": {"keys": list(keys)}}


def open_settings(cua, target, ocr, name):
    """从主窗口用系统快捷键进入设置，以通用分区内容验证页面切换。"""
    general = capture(cua, target, ocr, name, [key("cmd", ",")])
    find_text(general[1], "自动保存")
    find_text(general[1], "重置通用设置")
    return general


def document_settings(cua, target, ocr, document, settings):
    opened = capture(cua, target, ocr, "07-document-open")
    edited = capture(cua, target, ocr, "08-draft", [
        click(opened, "WrapProbeToken"), key("end"),
        {"tool": "type_text", "args": {"text": "M4SettingsDraft "}},
    ])
    find_text(edited[1], "M4SettingsDraft")
    general = open_settings(cua, target, ocr, "09-settings-during-edit")
    editor = capture(cua, target, ocr, "10-editor-section", [
        click(general, "编辑器", x_range=(0, 0.2), y_range=(0.15, 0.9)),
    ])
    state, regions = editor
    for field in ("正文自动换行", "源码自动换行", "代码块自动换行"):
        find_text(regions, field)
    switches = [row for row in regions if row["x"] > 0.2
                and any(word in row["text"] for word in ("开启", "关闭"))]
    if len(switches) < 3:
        raise DriverError("编辑器分区中缺少三个换行设置的当前状态")
    # 由左侧导航锚点定位分区，设置项按 UI 顺序从上到下点击。
    toggled = []
    for index, field in enumerate(("body_wrap", "source_wrap", "code_wrap")):
        candidate = sorted(switches, key=lambda row: row["y"])[index]
        switched = capture(cua, target, ocr, f"11-toggle-{field}", [{
            "tool": "click", "args": {
                "x": int(state["screenshot_width"] * candidate["x"]),
                "y": int(state["screenshot_height"] * candidate["y"]),
            },
        }])
        state, regions = switched
        switches = [row for row in regions if row["x"] > 0.2
                    and any(word in row["text"] for word in ("开启", "关闭"))]
        if len(switches) < 3 or f"{field} =" not in settings.read_text():
            raise DriverError(f"{field} 切换未持久化")
        toggled.append(field)
    returned = capture(cua, target, ocr, "12-return-to-draft", [key("escape")])
    find_text(returned[1], "M4SettingsDraft")
    if document.read_bytes() != FIXTURE:
        raise DriverError("设置操作前后的夹具磁盘字节发生变化")
    return {"draft_visible_after_return": True, "disk_bytes_equal": True, "toggles": toggled}


def run(work, evidence):
    bundle, binary = build_probe(work, evidence)
    ocr = work / "read_text"
    subprocess.run(
        ["swiftc", str(ROOT / "scripts/fixtures/read_text.swift"), "-o", str(ocr)],
        check=True, timeout=90,
    )
    profile = work / "profile"
    profile.mkdir(mode=0o700)
    settings = profile / "settings.toml"
    settings.write_text(PROFILE)
    document = work / "设置验收.md"
    document.write_bytes(FIXTURE)
    cua = Cua(evidence)
    cua.call("start_session", {"session": SESSION}, "启动设置验证会话")
    launched = cua.json("launch_app", {"session": SESSION, "name": str(bundle),
                                        "additional_arguments": [str(settings)]}, "启动隔离窗口")
    pid = launched["pid"]
    report = {
        "platform": "macOS arm64 简体中文窗口",
        "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        "scope": "隔离配置；仅使用临时文档；截图和 OCR 记录为实窗证据",
    }
    try:
        window = wait_window(cua, pid, lambda item: item.get("is_on_screen"), 20.0)
        target = {"pid": pid, "window_id": window["window_id"], "session": SESSION}
        initial = capture(cua, target, ocr, "01-config-fallback")
        find_text(initial[1], "设置值无效")
        general = open_settings(cua, target, ocr, "02-settings")
        # 通用重置的候选与内存回退值相等，仍要修复已观察的坏配置。
        repaired = capture(cua, target, ocr, "03-reset-general", [click(general, "重置通用设置")])
        if "language" in settings.read_text() or 'mode = "dark"' not in settings.read_text():
            raise DriverError("无效语言未修复，或重置误清外观设置")
        disabled = capture(cua, target, ocr, "04-apply-autosave-off", [
            click(repaired, "开启", x_range=(0.2, 1)),
        ])
        if "autosave = false" not in settings.read_text():
            raise DriverError("关闭自动保存的设置未持久化")
        find_text(disabled[1], "关闭", x_range=(0.2, 1))
        before = capture(cua, target, ocr, "05-leave-settings", [key("escape")])
        if any("重置通用设置" in row["text"] for row in before[1]):
            raise DriverError("按下 Escape 后仍停留在设置页")
        if any("设置值无效" in row["text"] for row in before[1]):
            raise DriverError("成功修复后仍显示启动期错误")
        open_fixture(cua, pid, target["window_id"], document)
        window = wait_window(cua, pid, lambda item: item.get("title") == document.name)
        target["window_id"] = window["window_id"]
        report["app"] = document_settings(cua, target, ocr, document, settings)
        report["config_repair"] = True
        report["passed"] = True
    finally:
        write_json(evidence / "settings-results.json", report)
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        cua.call("end_session", {"session": SESSION}, "结束验证会话")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", required=True, type=Path)
    parser.add_argument("--foreground", action="store_true")
    args = parser.parse_args()
    if not args.foreground:
        parser.error("此用例包含前台操作，需要 --foreground")
    evidence = require_validation_path(args.evidence)
    evidence.mkdir(parents=True, exist_ok=False)
    (evidence / "calls").mkdir()
    with tempfile.TemporaryDirectory(prefix="aline-m4-settings-") as directory:
        run(Path(directory), evidence)


if __name__ == "__main__":
    main()
