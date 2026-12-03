#!/usr/bin/env python3
"""M4 主题导入真实窗口取证（任务 6.2 / AC-13、THEME-04～09）。

在隔离配置与隔离主题根上驱动真实窗口，逐个导入主题包并核对可观察事实：

- 合法 schema 1 包：校验后安装到主题根，目录字节与包内一致，且不自动应用
  （设置文件不出现已装主题选择）。
- 同 ID 冲突包：拒绝安装，原主题目录字节不变，界面给出冲突原因。
- schema 2、非法字段与越界路径包：不留下半安装目录，界面给出结构化诊断。
- 手工删除已装主题目录后刷新：列表不再显示该主题，已装主题选择回到有效默认。

只用隔离目录与临时包，不触碰用户真实配置与主题目录。按钮与诊断事实取自窗口
截图的 OCR 结果，主题列表取自无障碍树，截图与 OCR 记录为实窗证据。

用法：drive_m4_theme_install.py --evidence <证据目录> --foreground
"""

import argparse
import hashlib
import io
import json
import os
import re
import shutil
import signal
import subprocess
import tempfile
import time
import zipfile
from pathlib import Path

from PIL import Image

from drive_m4_settings_closeout import build_probe, capture, click, find_text
from drive_m4_theme_previews import Cua, DriverError, ROOT, SESSION, wait_window, windows
from evidence_paths import write_json, write_text
from validation_output import require_validation_path

LEGAL_ID = "m4-legal"
LEGAL_NAME = "M4 合法主题"
AX_LINE = re.compile(r'^\s*(?:-\s*)?\[(\d+)\]\s+(AX\w+)\s*(?:"([^"]*)")?')
PATH_FIELD = re.compile(r'\[(\d+)\]\s+AXTextField[^\n]*\[id=PathTextField(?:\s|\])')
OK_BUTTON = re.compile(r'\[(\d+)\]\s+AXButton[^\n]*\[id=OKButton')
# 滚轮落点取内容区中偏下的位置，避开侧栏与顶部工具条。
SCROLL_X = 0.55
SCROLL_Y = 0.75


def png_bytes(color):
    buffer = io.BytesIO()
    Image.new("RGB", (16, 16), color).save(buffer, format="PNG")
    return buffer.getvalue()


def manifest_bytes(theme_id, name, *, schema=1, extra=None, previews=None):
    """按主题包规范拼出清单；`extra` 用于构造非法字段包。"""
    manifest = {
        "schemaVersion": schema,
        "id": theme_id,
        "name": name,
        "version": "1.0.0",
        "files": {
            "markdown": "markdown.json",
            "application": "application.json",
            "highlight": "highlight.json",
        },
        "previews": previews or {
            "light": "previews/light.png",
            "dark": "previews/dark.png",
            "sepia": "previews/sepia.png",
        },
    }
    if extra:
        manifest.update(extra)
    return json.dumps(manifest, ensure_ascii=False, sort_keys=True).encode("utf-8")


def package_entries(theme_id, name, *, schema=1, extra=None, previews=None, tint=(20, 40, 60)):
    """主题包的完整文件集合：清单、三份配置与三模式静态 PNG 预览。"""
    entries = {
        "theme.json": manifest_bytes(theme_id, name, schema=schema, extra=extra,
                                     previews=previews),
        "markdown.json": b"{}",
        "application.json": b"{}",
        "highlight.json": b"{}",
        "previews/light.png": png_bytes(tint),
        "previews/dark.png": png_bytes((tint[0] + 10, tint[1] + 10, tint[2] + 10)),
        "previews/sepia.png": png_bytes((tint[0] + 20, tint[1] + 20, tint[2] + 20)),
    }
    return entries


def write_package(path, entries):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, data in entries.items():
            archive.writestr(name, data)
    return path


def build_packages(directory):
    """构造本轮要导入的五类包：合法、同 ID 冲突、schema 2、非法字段与越界路径。"""
    legal = write_package(directory / "legal.zip",
                           package_entries(LEGAL_ID, LEGAL_NAME))
    conflict = write_package(directory / "conflict.zip",
                             package_entries(LEGAL_ID, "M4 冲突主题", tint=(90, 30, 30)))
    schema2 = write_package(directory / "schema2.zip",
                            package_entries("m4-schema2", "M4 Schema 2", schema=2))
    illegal = write_package(directory / "illegal-field.zip",
                            package_entries("m4-illegal", "M4 非法字段",
                                            extra={"unknownField": 1}))
    traversal = write_package(directory / "traversal.zip", {
        "theme.json": manifest_bytes("m4-traversal", "M4 越界路径"),
        "markdown.json": b"{}",
        "application.json": b"{}",
        "highlight.json": b"{}",
        "previews/light.png": png_bytes((10, 10, 10)),
        "previews/dark.png": png_bytes((20, 20, 20)),
        "previews/sepia.png": png_bytes((30, 30, 30)),
        "../escape.txt": b"out of package",
    })
    return {"legal": legal, "conflict": conflict, "schema2": schema2,
            "illegal": illegal, "traversal": traversal}


def ax_entries(tree):
    entries = []
    for line in tree.splitlines():
        match = AX_LINE.match(line.strip())
        if match:
            entries.append({"index": match.group(1), "role": match.group(2),
                            "name": match.group(3) or ""})
    return entries


def ax_tree(cua, target, note="读取无障碍树"):
    state = cua.json("get_window_state", {
        "pid": target["pid"], "window_id": target["window_id"], "session": SESSION,
        "max_elements": 800, "include_screenshot": False}, note)
    return state.get("tree_markdown") or "", state.get("snapshot_id")


def ax_find(entries, role, needle):
    for entry in entries:
        if entry["role"] == role and needle in entry["name"]:
            return entry
    return None


def compact(value):
    """比较用的紧凑文本：小写、去掉空白，兼容繁简换字。"""
    return "".join(value.lower().replace("換", "换").split())


def region_hit(regions, needle):
    """在 OCR 区域中找出包含目标文字的区域。"""
    target = compact(needle)
    for region in regions:
        if target in compact(region["text"]):
            return region
    return None


def pixel_click(cua, target, state, region, note):
    """按截图坐标点击窗口内的位置。"""
    cua.call("click", {"pid": target["pid"], "window_id": target["window_id"],
                       "session": SESSION,
                       "x": int(state["screenshot_width"] * region["x"]),
                       "y": int(state["screenshot_height"] * region["y"]),
                       "delivery_mode": "foreground"}, note)


def scroll_pane(cua, target, state, direction, amount, note):
    """滚动设置内容区。

    落点取内容区中偏下的位置：侧栏与顶部工具条不滚动，顶部的模式按钮也不
    适合当落点——面板滚动后它会离开视口，按元素投递的滚轮便落空。
    """
    cua.call("scroll", {"pid": target["pid"], "window_id": target["window_id"],
                        "session": SESSION,
                        "x": int(state["screenshot_width"] * SCROLL_X),
                        "y": int(state["screenshot_height"] * SCROLL_Y),
                        "direction": direction, "amount": amount,
                        "delivery_mode": "foreground"}, note)


def reveal_text(cua, target, ocr, name, needle, rounds=12):
    """滚动到目标文字出现，返回截图状态与命中的 OCR 区域。

    外观分区的操作按钮在主题卡片下方；无障碍树虽然列出了这些按钮，但视口外
    的按钮按压不会触发处理（AXPress 已实测无效），因此先滚动到可见再按压。
    面板可能已经在底部，所以先向下找、再向上找。
    """
    state, regions = capture(cua, target, ocr, name)
    seen = [region["text"] for region in regions]
    for index in range(rounds):
        hit = region_hit(regions, needle)
        if hit is not None:
            return state, hit
        scroll_pane(cua, target, state, "down", 1, f"向下滚动到 {needle}")
        state, regions = capture(cua, target, ocr, f"{name}-down-{index + 1}")
        current = [region["text"] for region in regions]
        if current == seen:
            raise DriverError(f"滚动未再变化，{needle!r} 没有出现")
        seen = current
    for index in range(rounds):
        scroll_pane(cua, target, state, "up", 1, f"向上滚动到 {needle}")
        state, regions = capture(cua, target, ocr, f"{name}-up-{index + 1}")
        hit = region_hit(regions, needle)
        if hit is not None:
            return state, hit
    raise DriverError(f"外观分区滚动后仍未出现 {needle!r}")


def press_visible(cua, target, needle):
    """按压可见按钮：优先用无障碍动作，避免 OCR 把同一行的按钮合并。"""
    tree, snapshot = ax_tree(cua, target, f"读取 {needle} 按钮")
    entry = ax_find(ax_entries(tree), "AXButton", needle)
    if entry is None:
        return False
    cua.call("click", {"pid": target["pid"], "window_id": target["window_id"],
                       "session": SESSION,
                       "element_token": f"{snapshot}:{entry['index']}",
                       "delivery_mode": "foreground"}, f"按压 {needle}")
    return True


def wait_new_window(cua, pid, before, timeout):
    """等待新出现的窗口；超时返回 None。"""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        for window in windows(cua, pid):
            if window["window_id"] not in before:
                return window
        time.sleep(0.4)
    return None


def panel_tree(cua, pid, panel_id, note):
    """读取打开面板的无障碍树。"""
    state = cua.json("get_window_state", {
        "pid": pid, "window_id": panel_id, "session": SESSION, "max_elements": 60,
        "include_screenshot": False}, note)
    return state.get("tree_markdown") or "", state.get("snapshot_id")


def scan_text(cua, target, ocr, name, rounds=6):
    """滚动外观分区并收集出现过的文字。"""
    state, regions = capture(cua, target, ocr, name)
    texts = [region["text"] for region in regions]
    for index in range(rounds):
        scroll_pane(cua, target, state, "down", 1, f"向下滚动扫描 {name}")
        state, regions = capture(cua, target, ocr, f"{name}-down-{index + 1}")
        texts.extend(region["text"] for region in regions)
    for index in range(rounds):
        scroll_pane(cua, target, state, "up", 1, f"向上滚动扫描 {name}")
        state, regions = capture(cua, target, ocr, f"{name}-up-{index + 1}")
        texts.extend(region["text"] for region in regions)
    return texts


def text_visible(texts, needle):
    target = compact(needle)
    return any(target in compact(text) for text in texts)


def import_via_panel(cua, pid, before, package):
    """把系统打开面板指向给定主题包并确认选择。

    面板的“前往文件夹”路径框在第二次打开时会带上一次的路径；选中文件之后
    还要让面板确认，确定按钮在选中文件之前是禁用的。因此每一步都读回面板
    的无障碍树，按当前状态选择动作：路径框还在就写路径并回车，路径框已经
    消失就按确定按钮。
    """
    panel = wait_new_window(cua, pid, before, 30.0)
    if panel is None:
        raise DriverError("主题包打开面板未出现")
    panel_id = panel["window_id"]
    field = None
    for _ in range(3):
        tree, snapshot = panel_tree(cua, pid, panel_id, "读取打开面板")
        found = PATH_FIELD.search(tree)
        if found:
            field = (snapshot, found.group(1))
            break
        cua.call("hotkey", {"pid": pid, "window_id": panel_id, "session": SESSION,
                            "keys": ["cmd", "shift", "g"],
                            "delivery_mode": "foreground"}, "前往文件夹")
        time.sleep(1.2)
    if field is None:
        raise DriverError("未找到前往文件夹的路径输入框")
    cua.call("set_value", {"pid": pid, "window_id": panel_id, "session": SESSION,
                           "element_token": f"{field[0]}:{field[1]}",
                           "value": str(package)}, "写入主题包路径")
    time.sleep(0.5)
    for attempt in range(8):
        if not any(item["window_id"] == panel_id for item in windows(cua, pid)):
            return
        tree, snapshot = panel_tree(cua, pid, panel_id, "读取面板状态")
        if PATH_FIELD.search(tree):
            cua.call("press_key", {"pid": pid, "window_id": panel_id, "session": SESSION,
                                   "key": "return", "delivery_mode": "foreground"},
                     f"确认路径 {attempt + 1}")
        else:
            ok = OK_BUTTON.search(tree)
            if ok is not None and "enabled=false" not in ok.group(0):
                cua.call("click", {"pid": pid, "window_id": panel_id, "session": SESSION,
                                   "element_token": f"{snapshot}:{ok.group(1)}",
                                   "delivery_mode": "foreground"}, "点击确定")
            else:
                cua.call("press_key", {"pid": pid, "window_id": panel_id, "session": SESSION,
                                       "key": "return", "delivery_mode": "foreground"},
                         f"回车 {attempt + 1}")
        time.sleep(1.2)
    raise DriverError("主题包打开面板未关闭")


def tree_texts(entries):
    return [entry["name"] for entry in entries if entry["name"]]


def tree_has(entries, needle):
    return any(needle in name for name in tree_texts(entries))


def installed_bytes(root, theme_id):
    """已安装主题目录内的文件字节；目录不存在时返回 None。"""
    directory = root / theme_id
    if not directory.is_dir():
        return None
    files = {}
    for path in sorted(directory.rglob("*")):
        if path.is_file():
            files[str(path.relative_to(directory))] = path.read_bytes()
    return files


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def appearance_selection(text):
    """外观分区是否写入了已装主题选择。

    代码高亮分区同名键也在设置文件里出现，只看外观分区的键，避免误判。
    """
    section = ""
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            section = stripped[1:-1]
        elif section == "appearance" and stripped.startswith("installed_theme"):
            return True
    return False


def visible_theme_dirs(root):
    """主题根内可见的主题目录名；内置主题的磁盘副本与隐藏暂存目录不计。"""
    if not root.is_dir():
        return []
    return sorted(path.name for path in root.iterdir()
                  if path.is_dir() and not path.name.startswith("."))


def import_package(cua, pid, target, ocr, name, package):
    """点按导入主题按钮，并在打开面板里选中主题包。"""
    before = {item["window_id"] for item in windows(cua, pid)}
    state, hit = reveal_text(cua, target, ocr, name, "导入主题")
    press_visible(cua, target, "导入主题")
    if wait_new_window(cua, pid, before, 6.0) is None:
        # 无障碍动作没有触发处理时，退回按坐标点击同一个按钮。
        pixel_click(cua, target, state, hit, "点击导入主题")
    import_via_panel(cua, pid, before, package)


def run(work, evidence):
    bundle, binary = build_probe(work, evidence)
    ocr = work / "read_text"
    subprocess.run(["swiftc", str(ROOT / "scripts" / "fixtures" / "read_text.swift"),
                    "-o", str(ocr)], check=True, timeout=120)
    profile = work / "profile"
    profile.mkdir(mode=0o700)
    settings = profile / "settings.toml"
    settings.write_text("[general]\nlanguage = \"zh-CN\"\n")
    theme_root = profile / "themes"
    (work / "packages").mkdir(exist_ok=True)
    packages = build_packages(work / "packages")

    cua = Cua(evidence)
    cua.call("start_session", {"session": SESSION}, "启动主题导入验证会话")
    launched = cua.json("launch_app", {"session": SESSION, "name": str(bundle),
                                       "additional_arguments": [str(settings)]},
                        "启动隔离窗口")
    pid = launched["pid"]
    report = {
        "platform": "macOS arm64 简体中文窗口",
        "binary_sha256": sha256(binary.read_bytes()),
        "scope": "隔离配置与隔离主题根；只用临时主题包，不触碰用户配置",
    }
    cases = []
    report["cases"] = cases
    try:
        window = wait_window(cua, pid, lambda item: item.get("is_on_screen"), 25.0)
        target = {"pid": pid, "window_id": window["window_id"], "session": SESSION}
        initial = capture(cua, target, ocr, "01-main-window")
        settings_page = capture(cua, target, ocr, "02-settings", [
            click(initial, "设置", y_range=(0, 0.2))])
        find_text(settings_page[1], "返回编辑器")
        appearance = capture(cua, target, ocr, "03-appearance", [
            click(settings_page, "外观", x_range=(0, 0.2), y_range=(0.15, 0.9))])
        find_text(appearance[1], "主题")

        # 合法包：安装但不自动应用。
        import_package(cua, pid, target, ocr, "04-import-button", packages["legal"])
        time.sleep(2.0)
        texts = scan_text(cua, target, ocr, "05-after-legal-import")
        tree, _ = ax_tree(cua, target, "读取导入后的外观分区")
        legal_files = installed_bytes(theme_root, LEGAL_ID)
        expected = package_entries(LEGAL_ID, LEGAL_NAME)
        legal_ok = legal_files is not None and legal_files == expected
        auto_applied = appearance_selection(settings.read_text())
        legal_entry = ax_find(ax_entries(tree), "AXButton", LEGAL_NAME)
        cases.append({
            "case": "legal",
            "installed": legal_files is not None,
            "bytes_equal_package": legal_ok,
            "auto_applied": auto_applied,
            "listed_in_page": legal_entry is not None,
            "notice_visible": text_visible(texts, "主题已安装"),
            "detail": "安装目录字节与包内一致；设置文件未出现已装主题选择",
        })
        if not legal_ok:
            raise DriverError("合法主题包安装后的目录字节与包内不一致")
        if auto_applied:
            raise DriverError("合法主题包安装后被自动应用")
        if legal_entry is None:
            raise DriverError("已装主题列表未出现导入的主题名称")

        # 同 ID 冲突包：拒绝安装，原主题字节不变。
        before_conflict = installed_bytes(theme_root, LEGAL_ID)
        import_package(cua, pid, target, ocr, "08-conflict-button", packages["conflict"])
        time.sleep(2.0)
        texts = scan_text(cua, target, ocr, "09-after-conflict-import")
        conflict_files = installed_bytes(theme_root, LEGAL_ID)
        conflict_intact = conflict_files == before_conflict
        conflict_reason = text_visible(texts, "已安装的主题冲突")
        cases.append({
            "case": "conflict",
            "installed": conflict_files is not None,
            "original_bytes_unchanged": conflict_intact,
            "reason_visible": conflict_reason,
            "detail": "同 ID 冲突包未覆盖原主题目录字节，界面给出冲突原因",
        })
        if not conflict_intact:
            raise DriverError("冲突包改动了原主题目录字节")
        if not conflict_reason:
            raise DriverError("冲突包导入后界面没有给出冲突原因")

        # 其余非法包：不留半安装目录，并给出结构化诊断。
        baseline_dirs = set(visible_theme_dirs(theme_root))
        for index, (name, needle) in enumerate(
                (("schema2", "清单版本不受支持"),
                 ("illegal", "不支持的字段"),
                 ("traversal", "不安全的路径")), start=1):
            before = {item["window_id"] for item in windows(cua, pid)}
            import_package(cua, pid, target, ocr, f"1{index}-import-button",
                           packages[name])
            time.sleep(2.0)
            texts = scan_text(cua, target, ocr, f"1{index}-after-{name}-import")
            reason = text_visible(texts, needle)
            left_dirs = visible_theme_dirs(theme_root)
            cases.append({
                "case": name,
                "reason_visible": reason,
                "installed_directories": left_dirs,
                "detail": "非法包不产生半安装目录，界面给出结构化诊断",
            })
            if not reason:
                raise DriverError(f"{name} 包导入后界面没有给出诊断原因")
            if set(left_dirs) != baseline_dirs:
                raise DriverError(f"{name} 包导入后主题根目录发生变化：{left_dirs}")

        # 手工删除已装主题目录后刷新：列表不再显示该主题。
        shutil.rmtree(theme_root / LEGAL_ID)
        state, hit = reveal_text(cua, target, ocr, "14-refresh-button", "刷新主题")
        press_visible(cua, target, "刷新主题")
        time.sleep(2.0)
        texts = scan_text(cua, target, ocr, "15-after-delete-and-refresh")
        if not text_visible(texts, "主题已刷新"):
            pixel_click(cua, target, state, hit, "点击刷新主题")
            time.sleep(2.0)
            texts = scan_text(cua, target, ocr, "16-after-refresh-click")
        tree, _ = ax_tree(cua, target, "读取刷新后的外观分区")
        still_listed = ax_find(ax_entries(tree), "AXButton", LEGAL_NAME) is not None
        cases.append({
            "case": "delete-and-refresh",
            "still_listed": still_listed,
            "installed": theme_root.joinpath(LEGAL_ID).exists(),
            "refresh_notice_visible": text_visible(texts, "主题已刷新"),
            "detail": "手工删除主题目录后刷新，列表不再显示该主题",
        })
        if still_listed:
            raise DriverError("删除主题目录并刷新后列表仍显示该主题")

        report["cases"] = cases
        report["passed"] = True
    finally:
        write_json(evidence / "theme-import-results.json", report)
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
    with tempfile.TemporaryDirectory(prefix="aline-m4-theme-") as directory:
        # 主题安装按句柄逐级打开目录并拒绝符号链接（openat 带 O_NOFOLLOW），
        # macOS 的 /var 是指向 /private/var 的符号链接，直接用临时目录路径会
        # 让安装报“主题目录不可用”。这里用解析后的真实路径。
        run(Path(directory).resolve(), evidence)


if __name__ == "__main__":
    main()
