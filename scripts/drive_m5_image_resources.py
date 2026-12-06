#!/usr/bin/env python3
"""M5 6.6 原生资源链：系统粘贴、取消、首存、部分复制失败、另存和历史。

需 macOS 辅助功能与屏幕录制权限、运行中的 cua-driver、Pillow 和已构建的
target/debug/aline。测试使用隔离 HOME 和全新夹具。文档写入失败通过占用
新文档的全部 staging 候选注入，资源目标目录仍可写入。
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
from drive_m5_multiwindow import (
    BINARY, CHECK_NAME, SESSION as CAPTURE_SESSION, DriverError, real_cua_socket,
)
from drive_m5_move_publish import MoveDriver
from drive_m5_settings import settings_file
from drive_m5_shell_gating import compile_ocr
from drive_m5_single_instance import AppProcess, prepare_home
from drive_m5_tab_strip import compile_clicker
from evidence_paths import display_path, write_json
from m4_open_cua import (
    Cua, DriverError as CuaError, OK_BUTTON, SESSION as PANEL_SESSION,
    find_path_field, main_window, window_state, windows,
)
from validation_output import output_directory

SAVE_TITLES = {"Save", "Save As", "存储", "保存", "另存为"}
TEMP_LOCATOR = re.compile(rb"aline-temp:([0-9a-f]{16})/([0-9a-f]{16}\.png)")
SAVED_REFERENCE = re.compile(rb"!\[pasted\]\(\./(assets/[^)]+\.png)\)")
SAVE_NAME = re.compile(
    r"\[(\d+)\]\s+AXTextField[^\n]*\[id=(?:NameField|SaveAsNameField|saveAsNameTextField)\b")
PNG_FIXTURES = (
    ("a-one.png", (23, 17), (211, 42, 30)),
    ("a-two.png", (29, 11), (45, 128, 208)),
    ("b-only.png", (15, 25), (65, 178, 91)),
)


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


def matching_recovery(root, image_bytes, exclude=()):
    """读取完整代的文本、引用和资源，拒绝只有 staging 或另一文档的结果。"""
    for source in sorted(root.glob("active/*/g/*/source.utf8")):
        group = source.parent
        if source in exclude or not (group / "manifest").is_file():
            continue
        text = source.read_bytes()
        if len(TEMP_LOCATOR.findall(text)) != len(image_bytes):
            continue
        resources = sorted(file.read_bytes() for file in group.glob("r/*/bytes"))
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


class Driver(MoveDriver):
    def tab_elements(self, state):
        return [item for item in state.get("elements") or []
                if item.get("role") == "AXRadioButton"
                and (" — " in (item.get("label") or "")
                     or "未命名文档" in (item.get("label") or ""))]

    def record_check(self, name, passed, detail):
        super().record_check(name, passed, detail)
        print(f"PASS {name}", flush=True)

    def activate_source(self, window):
        state = self.wait_buttons(window, ["源码", "可视化"])
        self.click_token(window, self.button(state, "源码")["element_token"], "切换到源码")
        self.focus_window(window)
        frame = self.window_by_id(window)["bounds"]
        state = self.elements(window, "定位正文区域")
        splitter = self.find_label(state, "调整侧栏宽度", "AXSplitter")["frame"]
        right = frame["x"] + frame["width"]
        left = splitter["x"] + splitter["w"]
        screenshot = self.evidence / "editor-focus.png"
        self.cua.call("get_window_state", {
            "pid": self.pid, "window_id": window, "session": CAPTURE_SESSION,
            "include_accessibility_tree": False, "include_screenshot": True,
            "screenshot_out_file": str(screenshot),
        }, "截图确认正文区域")
        with Image.open(screenshot) as image:
            x = ((left + right) / 2 - frame["x"]) * image.width / frame["width"]
            y = (splitter["y"] + 42 - frame["y"]) * image.height / frame["height"]
        self.cua.call("click", {
            "pid": self.pid, "window_id": window, "session": CAPTURE_SESSION,
            "x": x, "y": y, "delivery_mode": "foreground",
        }, "点击正文内首个源码行")

    def paste_png(self, window, png):
        set_clipboard_png(png)
        expected = png.read_bytes()
        observed, error = clipboard_png_readback(self.evidence)
        self.record_check(f"{png.stem}_clipboard_png", observed == expected,
                          error or digest(expected))
        self.hotkey(window, ["cmd", "v"], "粘贴实际 PNG")

    def visible_a_images(self, window, name):
        state = self.wait_buttons(window, ["源码", "可视化"])
        visual = self.button(state, "可视化")
        self.click_token(window, visual["element_token"], "查看 A 的正文图片")
        # 从源码携带的选区会打开可视编辑块。先收块，才能观察图片渲染。
        self.press(window, "escape", "收起可视编辑块")
        path = self.evidence / (name + ".png")
        colors = [color for _name, _size, color in PNG_FIXTURES[:2]]

        def observe():
            info = self.cua.json("get_window_state", {
                "pid": self.pid, "window_id": window, "session": CAPTURE_SESSION,
                "include_accessibility_tree": False, "include_screenshot": True,
                "screenshot_out_file": str(path),
            }, "截图核对正文两张夹具图")
            with Image.open(path) as screenshot:
                rgb = screenshot.convert("RGB")
                palette = rgb.getcolors(rgb.width * rgb.height)
            found = [
                sum(count for count, pixel in palette
                    if all(abs(ach - bch) <= 12 for ach, bch in zip(pixel, color)))
                for color in colors
            ]
            if all(count >= 100 for count in found):
                return {"pixels": found, "scale": info["screenshot_scale"],
                        "window": info["window_bounds"]}

        fact = wait_for(observe, "正文没有显示 A 的两张有色 PNG", timeout=12)
        self.record_check(name, True, fact)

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

    def confirm_rename(self, window, source, target):
        self.rename_and_wait_prompt(window, source.name, target.name, "重命名另存后的 A")
        for attempt in range(3):
            self.click_move_button(window, "确认重命名")
            state = self.elements(window, "检查重命名确认是否结算")
            if target.is_file() or "移动" not in self.button_labels(state):
                break
            # 提示仍为同一对路径且磁盘未发布时，才可重新发送确认。
            detail = [item.get("label", "") for item in state.get("elements") or []]
            if not source.is_file() or not any(
                    f"{source} → {target}" in label for label in detail):
                break
            if attempt == 1:
                button = self.find_label(state, "移动", "AXButton")
                self.click_element(window, button, "点击仍可见的重命名确认", pixel=True)
                break
        lines, _ = self.capture_ocr(window, "rename-result")
        self.record_check("rename_published", target.is_file() and not source.exists(), lines)


def acquire_pngs(folder):
    return [image_fixture(folder / name, size, color) for name, size, color in PNG_FIXTURES]


def run(driver, window, home, folder):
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
    b_asset = b_dir / "assets" / "pasted.png"
    for attempt in range(3):
        driver.activate_source(window)
        driver.hotkey(window, ["cmd", "a"], "选择 B 的夹具文本")
        driver.paste_png(window, png_paths[2])
        try:
            wait_for(lambda: read_document(b_asset) == b_png, "B 的粘贴资产未写入", timeout=5)
            break
        except DriverError:
            # 继续前必须从原窗口证明输入未改变正文、磁盘未发布任何图片。
            lines = driver.wait_ocr_text(window, "# B", f"b-paste-attempt-{attempt + 1}",
                                         "核对未命中后的 B 正文")
            if b_asset.exists() or any("pasted" in line for line in lines) or attempt == 2:
                raise
    driver.hotkey(window, ["cmd", "s"], "保存 B")
    wait_for(lambda: b"./assets/pasted.png" in (read_document(b_document) or b""),
             "B 的资源引用未写入")
    b_source, _ = saved_assets(b_document, [b_png])

    driver.hotkey(window, ["cmd", "n"], "生产新建未命名文档 A")
    tabs = driver.wait_tab_count(window, 2)
    driver.record_check("new_untitled_keeps_b",
                        any(item.get("selected") and item.get("label") == "未命名文档"
                            for item in driver.tab_elements(tabs))
                        and any(str(b_document) in label for label in driver.tab_labels(tabs)),
                        driver.tab_labels(tabs))
    driver.activate_source(window)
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
                        len({path.parent for path in temporary_files}) == 1
                        and len(set(temporary_files)) == 2
                        and [file.read_bytes() for file in temporary_files] == a_png,
                        {"source": digest(original_source),
                         "png": [digest(data) for data in a_png]})
    write_json(driver.evidence / "recovery.json", {
        "generation": display_path(recovered.parent),
        "references": [f"{group.decode()}/{name.decode()}" for group, name in locators],
    })
    driver.visible_a_images(window, "untitled_images_rendered")
    driver.activate_source(window)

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

    # 占用 Markdown staging 候选，精确隔离资源复制成功、文档写入失败。
    staged = {first_dir / f".aline-save.{i:02}.staging": f"existing {i}".encode()
              for i in range(64)}
    for path, data in staged.items():
        path.write_bytes(data)
    driver.finish_save_panel(driver.new_save_panel(window, ["cmd", "s"]), first)
    driver.wait_ocr_text(window, "保存失败", "write-failed", "首存文档写入失败反馈")
    driver.record_check(
        "document_write_failure",
        not first.exists() and all(path.read_bytes() == data for path, data in staged.items())
        and sorted(path.read_bytes() for path in (first_dir / "assets").glob("*.png")) == sorted(a_png)
        and recovered.read_bytes() == original_source
        and [path.read_bytes() for path in temporary_files] == a_png
        and b_document.read_bytes() == b_source and b_asset.read_bytes() == b_png,
        "两张图已复制，Markdown 未发布，staging 原件、恢复代、临时图与 B 均保全",
    )
    for path in staged:
        path.unlink()

    driver.hotkey(window, ["cmd", "s"], "重试首存文档写入")
    driver.wait_title(window, first.name, "首存更新活动文档")
    a_source, first_assets = saved_assets(first, a_png)
    driver.record_check("first_save", not TEMP_LOCATOR.search(a_source),
                        {"source": digest(a_source), "assets": [path.name for path in first_assets]})

    # 第二个目标已存在且异内容，确保另存为走到第一张资产发布后再拒绝。
    other, blocker = sorted(second_dir / path.relative_to(first_dir) for path in first_assets)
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
        and [path.read_bytes() for path in first_assets] == a_png
        and all(not original.samefile(copy) for original, copy in zip(first_assets, copied_assets)),
        "跨目录另存为保持引用，目标与原资产物理独立",
    )

    driver.open_folder(window, folder)
    driver.wait_tree_item(window, second_dir.name, "读取另存目录")
    state = driver.elements(window, "定位另存目录")
    if second.name not in driver.tree_labels(state):
        row = driver.tree_item(state, second_dir.name)
        driver.click_token(window, row["element_token"], "展开另存目录")
    renamed = second.with_name("a-renamed.md")
    original_identity = second.stat().st_ino
    driver.confirm_rename(window, second, renamed)
    driver.wait_title(window, renamed.name, "标签跟随重命名")
    renamed_source, renamed_assets = saved_assets(renamed, a_png)
    tabs = driver.elements(window, "读取重命名后标签")
    driver.record_check(
        "workspace_rename",
        renamed_source == copied_source and renamed_assets == copied_assets
        and not second.exists() and renamed.stat().st_ino == original_identity
        and any(str(renamed) in label for label in driver.tab_labels(tabs))
        and b_document.read_bytes() == b_source and b_asset.read_bytes() == b_png,
        "同目录重命名更新活动标签与文件身份，资源和独立 B 仍可读",
    )

    # 恢复源是撤销后当前历史快照写出的生产完整代，另存为的磁盘字节不应改变。
    driver.activate_source(window)
    older = set(recovery.glob("active/*/g/*/source.utf8"))
    driver.hotkey(window, ["cmd", "z"], "撤销首次保存的引用改写")
    undo_record, undo_source = wait_for(lambda: matching_recovery(recovery, a_png, older),
                              "撤销后临时引用不能生成完整恢复代", timeout=30)
    driver.record_check(
        "undo_saves_readable_history",
        undo_source == original_source and renamed.read_bytes() == copied_source
        and os.fsencode(renamed) in (undo_record.parent / "manifest").read_bytes()
        and [path.read_bytes() for path in temporary_files] == a_png,
        "撤销返回最初两条临时引用，恢复包可读，另存为磁盘文档不变",
    )
    write_json(driver.evidence / "undo-recovery.json", {
        "generation": display_path(undo_record.parent),
        "rebound_to": display_path(renamed),
        "source_sha256": digest(undo_source),
        "assets_sha256": [digest(data) for data in a_png],
    })
    driver.visible_a_images(window, "undo_images_rendered")
    driver.activate_source(window)
    driver.hotkey(window, ["cmd", "shift", "z"], "重做引用改写")
    driver.wait_ocr_text(window, "./assets/", "redo-relative-reference", "重做恢复磁盘相对引用")
    driver.hotkey(window, ["cmd", "s"], "保存重做后的已关联文档")
    driver.record_check(
        "redo_keeps_originals_and_b",
        renamed.read_bytes() == copied_source and [path.read_bytes() for path in copied_assets] == a_png
        and first.read_bytes() == a_source and b_document.read_bytes() == b_source
        and b_asset.read_bytes() == b_png,
        "重做后双方文档与三处图片字节一致",
    )

    state = driver.elements(window, "定位后台 B 的关闭控件")
    driver.click_token(window, driver.close_button(state, b_document.name)["element_token"],
                       "关闭后台 B")
    state = driver.wait_tab_count(window, 1)
    driver.record_check(
        "closing_b_keeps_a_resources",
        any(str(renamed) in label for label in driver.tab_labels(state))
        and [path.read_bytes() for path in temporary_files] == a_png
        and saved_assets(renamed, a_png)[0] == copied_source
        and saved_assets(b_document, [b_png])[0] == b_source,
        "关闭 B 后 A 的历史、当前资源及双方磁盘字节仍可读",
    )


def main():
    evidence = output_directory(CHECK_NAME)
    if not BINARY.is_file():
        raise DriverError("先运行 cargo build --bin aline")
    os.environ["ALINE_CUA_SOCKET"] = real_cua_socket()
    print(display_path(evidence), flush=True)
    # 实例端点需要受限目录和符合 Unix 域套接字长度上限的路径。
    with tempfile.TemporaryDirectory(prefix="aline-m5r-", dir="/tmp") as directory:
        root = Path(directory).resolve()
        home = root / "home"
        folder = root / "workspace"
        folder.mkdir()
        settings = settings_file(home)
        prepare_home(home)
        settings.write_text('version = 1\n[general]\nautosave = false\n', encoding="utf-8")
        (home / "Documents").mkdir()
        ocr = compile_ocr(root)
        clicker = compile_clicker(root)
        original = subprocess.run(["pbpaste"], capture_output=True, check=True).stdout
        app = AppProcess(evidence, home, "resources").launch()
        try:
            driver = Driver(evidence, ocr, clicker, None)
            driver.pid = app.pid
            driver.cua = Cua(evidence)
            window = main_window(driver.cua, app.pid)["window_id"]
            run(driver, window, home, folder)
            write_json(evidence / "result.json", {"status": "通过", "checks": len(driver.checks)})
        finally:
            app.dispose()
            subprocess.run(["pbcopy"], input=original, check=True)


if __name__ == "__main__":
    try:
        main()
    except (DriverError, CuaError) as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)
