#!/usr/bin/env python3
"""M5 6.6 原生资源链：系统粘贴、取消、首存、部分复制失败、另存和历史。

需 macOS 辅助功能与屏幕录制权限、运行中的 cua-driver、Pillow 和已构建的
target/debug/aline。测试使用隔离 HOME 和全新夹具，不写用户文件。文档写入
失败在复制与写盘阶段之间用现有 Rust 回归精确注入，不依赖真窗的进程竞速。
"""
from __future__ import annotations

import hashlib
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from PIL import Image

from drive_m4_image_insert import clipboard_png_readback, set_clipboard_png
from drive_m5_multiwindow import BINARY, CHECK_NAME, DriverError, real_cua_socket
from drive_m5_settings import settings_file
from drive_m5_shell_gating import compile_ocr
from drive_m5_tab_strip import compile_clicker, screen_click
from drive_m5_workspace_files import Driver as FilesDriver
from evidence_paths import display_path, write_json, write_text
from m4_open_cua import (
    Cua, DriverError as CuaError, OK_BUTTON, SESSION as PANEL_SESSION,
    find_path_field, main_window, window_state, windows,
)
from validation_output import output_directory

SAVE_TITLES = {"Save", "Save As", "存储", "保存", "另存为"}
TEMP_LOCATOR = re.compile(rb"aline-temp:([0-9a-f]{16})/([0-9a-f]{16}\.png)")
SAVED_REFERENCE = re.compile(rb"!\[pasted\]\(\./(assets/[^)]+\.png)\)")
SAVE_NAME = re.compile(r"\[(\d+)\]\s+AXTextField[^\n]*\[id=(?:NameField|SaveAsNameField)\b")


def wait_for(probe, note, timeout=20.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = probe()
        if result:
            return result
        time.sleep(0.3)
    raise DriverError(note)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def image_fixture(path, size, rgb):
    Image.new("RGB", size, rgb).save(path, format="PNG")
    return path


def read_document(path):
    return path.read_bytes() if path.is_file() else None


def matching_recovery(root, image_bytes):
    """读取完整代的文本、引用和资源，拒绝只有 staging 或另一文档的结果。"""
    for source in sorted(root.glob("active/*/g/*/source.utf8")):
        group = source.parent
        if not (group / "manifest").is_file():
            continue
        text = source.read_bytes()
        if len(TEMP_LOCATOR.findall(text)) != len(image_bytes):
            continue
        resources = sorted(file.read_bytes() for file in (group / "r").iterdir()
                           if file.is_file())
        if resources == sorted(image_bytes):
            return source, text
    return None


def saved_assets(document, expected):
    text = document.read_bytes()
    paths = [document.parent / name.decode() for name in SAVED_REFERENCE.findall(text)]
    observed = [path.read_bytes() for path in paths]
    if observed != expected:
        raise DriverError(f"{document.name} 的引用与图片字节不符")
    return text, paths


class Driver(FilesDriver):
    def activate_source(self, window, clicker):
        state = self.wait_buttons(window, ["源码", "可视化"])
        self.click_token(window, self.button(state, "源码")["element_token"], "切换到源码")
        frame = self.window_by_id(window)["bounds"]
        screen_click(clicker, self.evidence, frame["x"] + frame["width"] / 2,
                     frame["y"] + frame["height"] * 0.30, "聚焦生产编辑器")

    def paste_png(self, window, png):
        set_clipboard_png(png)
        expected = png.read_bytes()
        observed, error = clipboard_png_readback(self.evidence)
        self.record_check(f"{png.stem}_clipboard_png", observed == expected,
                          error or digest(expected))
        self.hotkey(window, ["cmd", "v"], "粘贴实际 PNG")

    def new_save_panel(self, window, keys):
        before = {item["window_id"] for item in windows(self.cua, self.pid)}
        self.focus_window(window)
        self.hotkey(window, keys, "打开系统存储面板")
        return wait_for(
            lambda: next((item["window_id"] for item in windows(self.cua, self.pid)
                          if item["window_id"] not in before
                          and (item.get("title") or "") in SAVE_TITLES), None),
            "系统存储面板未出现",
        )

    def panel_call(self, tool, panel, note, **kwargs):
        return self.cua.call(tool, {
            "pid": self.pid, "window_id": panel, "session": PANEL_SESSION, **kwargs,
        }, note)

    def finish_save_panel(self, panel, target):
        self.hotkey(panel, ["cmd", "shift", "g"], "在存储面板前往目标目录")

        def locate_field():
            ids = [item["window_id"] for item in windows(self.cua, self.pid)
                   if item.get("is_on_screen") and item["window_id"] != panel]
            return find_path_field(self.cua, self.pid, [panel] + ids)

        field_window, state, field = wait_for(locate_field, "前往文件夹的路径框未出现")
        self.panel_call("set_value", field_window, "输入隔离目标目录",
                        element_token=f"{state['snapshot_id']}:{field.group(1)}",
                        value=str(target.parent))
        self.press(field_window, "return", "确认前往目标目录")

        def name_field():
            state = window_state(self.cua, self.pid, panel, "读取存储名称")
            tree = state.get("tree_markdown") or ""
            match = SAVE_NAME.search(tree)
            if match:
                return state, match
            # AppKit 的不同版本会省略标识符；只有唯一可编辑文本字段时才适用。
            editable = re.findall(r"\[(\d+)\]\s+AXTextField[^\n]*\bsettable\b", tree)
            return (state, editable[0]) if len(editable) == 1 else None

        state, field = wait_for(name_field, "存储面板未找到文件名字段")
        field_index = field if isinstance(field, str) else field.group(1)
        self.panel_call("set_value", panel, "填入目标文件名",
                        element_token=f"{state['snapshot_id']}:{field_index}", value=target.name)
        state = window_state(self.cua, self.pid, panel, "确认存储按钮与目标名")
        button = OK_BUTTON.search(state.get("tree_markdown") or "")
        if button:
            self.panel_call("click", panel, "确认存储",
                            element_token=f"{state['snapshot_id']}:{button.group(1)}",
                            delivery_mode="foreground")
        else:
            self.press(panel, "return", "回车确认存储")
        self.wait_panel_closed(panel)

    def wait_panel_closed(self, panel):
        wait_for(lambda: not any(item["window_id"] == panel and item.get("is_on_screen")
                                 for item in windows(self.cua, self.pid)),
                 "存储面板未关闭")


def acquire_pngs(folder):
    return [image_fixture(folder / name, size, color) for name, size, color in (
        ("a-one.png", (23, 17), (211, 42, 30)),
        ("a-two.png", (29, 11), (45, 128, 208)),
        ("b-only.png", (15, 25), (65, 178, 91)),
    )]


def run(driver, window, clicker, home, folder):
    first_dir, second_dir, b_dir = (folder / name for name in ("first", "second", "b"))
    for directory in (first_dir, second_dir, b_dir):
        directory.mkdir()
    first = first_dir / "a-first.md"
    second = second_dir / "a-copy.md"
    b_document = b_dir / "b.md"
    b_document.write_bytes(b"# B\n")
    png_paths = acquire_pngs(folder)
    a_png = [path.read_bytes() for path in png_paths[:2]]
    b_png = png_paths[2].read_bytes()
    temporary = settings_file(home).parent / "temporary"
    recovery = settings_file(home).parent / "recovery" / "v1"

    driver.open_and_wait(window, b_document, "打开文档 B")
    driver.activate_source(window, clicker)
    driver.hotkey(window, ["cmd", "a"], "选择 B 的夹具文本")
    driver.paste_png(window, png_paths[2])
    b_asset = b_dir / "assets" / "pasted.png"
    wait_for(lambda: read_document(b_asset) == b_png, "B 的粘贴资产未写入")
    driver.hotkey(window, ["cmd", "s"], "保存 B")
    wait_for(lambda: b"./assets/pasted.png" in (read_document(b_document) or b""),
             "B 的资源引用未写入")
    b_source, _ = saved_assets(b_document, [b_png])

    driver.hotkey(window, ["cmd", "n"], "生产新建未命名文档 A")
    driver.wait_tab_count(window, 2)
    driver.activate_source(window, clicker)
    driver.paste_png(window, png_paths[0])
    wait_for(lambda: len(list(temporary.glob("*/*.png"))) == 1,
             "A 的首张临时图片未写入")
    driver.press(window, "end", "跳到插入引用之后")
    driver.press(window, "return", "换行分隔 A 的图片")
    driver.paste_png(window, png_paths[1])

    recovered, original_source = wait_for(
        lambda: matching_recovery(recovery, a_png), "A 无可读的两图完整恢复代", timeout=30)
    locators = TEMP_LOCATOR.findall(original_source)
    temporary_files = [temporary / group.decode() / name.decode() for group, name in locators]
    driver.record_check("clipboard_to_recovery",
                        [file.read_bytes() for file in temporary_files] == a_png,
                        {"source": digest(original_source),
                         "png": [digest(data) for data in a_png]})
    write_json(driver.evidence / "recovery.json", {
        "generation": display_path(recovered.parent),
        "references": [f"{group.decode()}/{name.decode()}" for group, name in locators],
    })

    panel = driver.new_save_panel(window, ["cmd", "s"])
    driver.cancel_panel(panel)
    driver.wait_panel_closed(panel)
    driver.record_check(
        "cancel_preserves_a_and_b",
        not first.exists() and recovered.read_bytes() == original_source
        and [file.read_bytes() for file in temporary_files] == a_png
        and b_document.read_bytes() == b_source and b_asset.read_bytes() == b_png,
        "取消位置选择后恢复代、临时图和后台 B 的磁盘字节一致",
    )

    driver.finish_save_panel(driver.new_save_panel(window, ["cmd", "s"]), first)
    driver.wait_title(window, first.name, "首存更新活动文档")
    a_source, first_assets = saved_assets(first, a_png)
    driver.record_check("first_save", not TEMP_LOCATOR.search(a_source),
                        {"source": digest(a_source), "assets": [path.name for path in first_assets]})

    # 第二个目标已存在且异内容，确保另存为走到第一张资产发布后再拒绝。
    blocker = second_dir / first_assets[1].relative_to(first_dir)
    other = second_dir / first_assets[0].relative_to(first_dir)
    blocker.parent.mkdir()
    sentinel = b"existing incompatible asset"
    blocker.write_bytes(sentinel)
    driver.finish_save_panel(driver.new_save_panel(window, ["cmd", "shift", "s"]), second)
    driver.wait_ocr_text(window, "图片资源复制失败", "partial-copy-failed",
                         "另存为的第二张资产冲突反馈")
    driver.record_check(
        "partial_copy_rollback",
        not other.exists() and not second.exists() and blocker.read_bytes() == sentinel
        and first.read_bytes() == a_source and [path.read_bytes() for path in first_assets] == a_png
        and [path.read_bytes() for path in temporary_files] == a_png
        and b_document.read_bytes() == b_source and b_asset.read_bytes() == b_png,
        "部分复制撤回新资产，保留冲突资产、源文档、临时图和后台 B",
    )

    blocker.unlink()  # 只修改本次创建的故障夹具。
    driver.finish_save_panel(driver.new_save_panel(window, ["cmd", "shift", "s"]), second)
    driver.wait_title(window, second.name, "另存为更新活动文档")
    copied_source, copied_assets = saved_assets(second, a_png)
    driver.record_check(
        "save_as",
        copied_source == a_source == first.read_bytes()
        and [path.read_bytes() for path in first_assets] == a_png,
        "跨目录另存为保持引用，目标与原资产物理独立",
    )

    # 恢复源是撤销后当前历史快照写出的生产完整代，另存为的磁盘字节不应改变。
    driver.hotkey(window, ["cmd", "z"], "撤销首次保存的引用改写")
    _, undo_source = wait_for(lambda: matching_recovery(recovery, a_png),
                              "撤销后临时引用不能生成完整恢复代", timeout=30)
    driver.record_check(
        "undo_saves_readable_history",
        undo_source == original_source and second.read_bytes() == copied_source
        and [path.read_bytes() for path in temporary_files] == a_png,
        "撤销返回最初两条临时引用，恢复包可读，另存为磁盘文档不变",
    )
    driver.hotkey(window, ["cmd", "shift", "z"], "重做引用改写")
    driver.hotkey(window, ["cmd", "s"], "保存重做后的已关联文档")
    driver.record_check(
        "redo_keeps_originals_and_b",
        second.read_bytes() == copied_source and [path.read_bytes() for path in copied_assets] == a_png
        and first.read_bytes() == a_source and b_document.read_bytes() == b_source
        and b_asset.read_bytes() == b_png,
        "重做后双方文档与三处图片字节一致",
    )


def main():
    evidence = output_directory(CHECK_NAME)
    if not BINARY.is_file():
        raise DriverError("先运行 cargo build --bin aline")
    os.environ["ALINE_CUA_SOCKET"] = real_cua_socket()
    print(display_path(evidence), flush=True)
    with tempfile.TemporaryDirectory(prefix="aline-m5-resources-") as directory:
        root = Path(directory).resolve()
        home = root / "home"
        folder = root / "workspace"
        folder.mkdir()
        settings = settings_file(home)
        settings.parent.mkdir(parents=True)
        settings.write_text('version = 1\n[general]\nautosave = false\n', encoding="utf-8")
        (home / "Documents").mkdir()
        ocr = compile_ocr(root)
        clicker = compile_clicker(root)
        original = subprocess.run(["pbpaste"], capture_output=True, check=True).stdout
        with (evidence / "app.stdout.log").open("w") as stdout, \
                (evidence / "app.stderr.log").open("w") as stderr:
            process = subprocess.Popen(
                [str(BINARY)], env={**os.environ, "HOME": str(home)}, stdout=stdout, stderr=stderr)
            try:
                driver = Driver(evidence, ocr, clicker, None)
                driver.pid = process.pid
                driver.cua = Cua(evidence)
                window = main_window(driver.cua, process.pid)["window_id"]
                run(driver, window, clicker, home, folder)
                write_json(evidence / "result.json",
                           {"status": "通过", "checks": len(driver.checks)})
            finally:
                subprocess.run(["pbcopy"], input=original, check=True)
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=8)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait(timeout=8)


if __name__ == "__main__":
    try:
        main()
    except (DriverError, CuaError) as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)
