#!/usr/bin/env python3
"""M5 任务 5.3 真窗驱动：新建文件/目录、复制副本、复制路径与文件管理器定位。

在隔离 HOME 下启动真实窗口，打开一个临时工作区，逐项核对：

1. 文件、文件夹与根空白区三种右键菜单的命令集合和顺序；
2. 菜单键盘：Down 从「复制（副本）」移到「复制文件路径」，Enter 执行；
3. 复制路径：文件相对路径、绝对路径、文件夹相对路径与根路径 "."；
4. 新建弹窗：取消（Escape）不产生条目；新建文件写出零字节文件；
5. 新建文件夹：Tab 移到「创建」后回车，磁盘与树同时出现目录；
6. 文件夹目标新建文件：条目写进目标文件夹并在树中逐层显示；
7. 重名：弹窗内显示「同名条目已存在，未覆盖。」，源文件字节不变；
8. 无效名：显示「名称无效…」，磁盘不出现路径分隔符产生的目录；
9. 无权限：只读目录内新建失败并显示「没有权限完成文件操作。」；
10. 复制副本：生成「notes 副本.md」，再次生成「notes 副本 2.md」且字节一致；
11. 源文件外部删除后：复制副本与定位都报告「源文件不存在。」；
12. 刷新：删除后的 plain.md 从树中消失，不生成虚假条目；
13. 定位：Finder 出现工作区同名窗口；
14. 菜单 Escape 关闭且不改写剪贴板。

事实取自真实窗口的无障碍节点（角色、名称、选中态、几何帧）、截图文字
识别、剪贴板、磁盘与 Finder 窗口；动作只经过 cua-driver 与合成点击/滚轮。
运行产物写入 ``logs/validation/m5-application-shell/run-XXXX/``（不提交），
退出码 0 表示全部检查通过。
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from drive_m5_multiwindow import (  # noqa: E402
    BINARY,
    CHECK_NAME,
    STARTUP_TIMEOUT,
    DriverError,
    real_cua_socket,
    sha256,
    wait_process,
)
from drive_m5_shell_gating import compile_ocr  # noqa: E402
from drive_m5_tab_strip import compile_clicker  # noqa: E402
from drive_m5_workspace_sidebar import Driver as SidebarDriver  # noqa: E402
from drive_m5_workspace_sidebar import compile_scroll_injector  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, DriverError as CuaError, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5files"
SOCKET_ENV = "ALINE_CUA_SOCKET"
CLIPBOARD_SENTINEL = "__aline_m5_files_clipboard_sentinel__"
MENU_TIMEOUT = 10.0
DIALOG_TIMEOUT = 12.0

FOLDER_MENU = ["新建文件", "新建文件夹", "复制文件夹路径", "在文件资源管理器中显示"]
FILE_MENU = ["复制（副本）", "复制文件路径", "复制绝对路径", "在文件资源管理器中显示"]


def now():
    return time.time()


def element_center(element):
    frame = element["frame"]
    return (frame["x"] + frame["w"] / 2.0, frame["y"] + frame["h"] / 2.0)


def ocr_matches(text, phrase):
    """OCR 容错包含：忽略空白、常见标点与结构助词「的」。"""
    ignored = set("，。、：；！？,.;:!?·")

    def clean(value):
        return "".join(ch for ch in value
                       if not ch.isspace() and ch not in ignored)

    return clean(phrase).replace("的", "").lower() in clean(text).replace("的", "").lower()


def ocr_has(lines, phrase):
    """按与等待相同的归一化规则判断一段 OCR 结果是否包含短语。"""
    return ocr_matches("".join(lines), phrase)


def clipboard_read():
    result = subprocess.run(["pbpaste"], capture_output=True, timeout=20)
    return result.stdout.decode("utf-8", "replace")


def clipboard_write(text):
    subprocess.run(["pbcopy"], input=text.encode("utf-8"),
                   check=True, timeout=20)


def finder_window_names():
    result = subprocess.run(
        ["osascript", "-e", 'tell application "Finder" to get name of every window'],
        capture_output=True, text=True, timeout=20)
    if result.returncode != 0:
        raise DriverError(
            "读取 Finder 窗口失败：" + (result.stderr or result.stdout).strip())
    return [name.strip() for name in result.stdout.split(",") if name.strip()]


def close_finder_window(name):
    subprocess.run(
        ["osascript", "-e",
         'tell application "Finder" to close '
         '(every window whose name contains "%s")' % name],
        capture_output=True, text=True, timeout=20)


class Driver(SidebarDriver):
    """在侧栏驱动之上增加右键菜单、命名弹窗与文件检查能力。"""

    def __init__(self, evidence, ocr, clicker, wheel):
        super().__init__(evidence, ocr, clicker, wheel)
        self.scale = None

    # ------------------------------------------------------------ 坐标与输入

    def window_scale(self):
        if self.scale is None:
            desktop = self.cua.json("get_desktop_state", {
                "screenshot_out_file": str(self.evidence / "desktop-scale.png"),
                "max_image_dimension": 200,
            }, "读取屏幕缩放")
            self.scale = desktop.get("scale_factor") or 2.0
        return self.scale

    def right_click(self, window_id, screen_x, screen_y, note):
        """按全局点换算成窗口局部截图像素后发送真实右键。"""
        window = self.window_by_id(window_id)
        bounds = window["bounds"]
        scale = self.window_scale()
        self.cua.call("get_window_state", {
            "pid": self.pid, "window_id": window_id, "session": SESSION,
            "include_accessibility_tree": False,
            "include_screenshot": True,
            "screenshot_out_file": str(self.evidence / "before-right-click.png"),
        }, "右键前建立截图上下文")
        self.focus_window(window_id)
        self.cua.call("click", {
            "pid": self.pid, "window_id": window_id, "session": SESSION,
            "x": (screen_x - bounds["x"]) * scale,
            "y": (screen_y - bounds["y"]) * scale,
            "button": "right",
            "delivery_mode": "foreground",
        }, note)
        time.sleep(0.8)

    def type_text(self, text, note):
        self.cua.call("type_text", {
            "pid": self.pid, "text": text,
            "delivery_mode": "foreground"}, note)
        time.sleep(0.5)

    def hover(self, window_id, screen_x, screen_y, note):
        self.scroll_at(window_id, screen_x, screen_y, 0, 0, note)

    # ------------------------------------------------------------ 菜单

    def menu_items(self, state):
        return [element for element in state.get("elements") or []
                if element.get("role") == "AXMenuItem"]

    def menu_labels(self, state):
        return [element.get("label") or "" for element in self.menu_items(state)]

    def wait_menu(self, window_id, expected, note, timeout=MENU_TIMEOUT):
        deadline = now() + timeout
        state = None
        labels = []
        while now() < deadline:
            state = self.elements(window_id, note)
            labels = self.menu_labels(state)
            if all(label in labels for label in expected):
                return state
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：菜单项 "
                          + json.dumps(labels, ensure_ascii=False))

    def wait_menu_closed(self, window_id, note, timeout=8.0):
        deadline = now() + timeout
        labels = []
        while now() < deadline:
            state = self.elements(window_id, note)
            labels = self.menu_labels(state)
            if not labels:
                return state
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：菜单仍为 "
                          + json.dumps(labels, ensure_ascii=False))

    def open_row_menu(self, window_id, label, note, expected):
        state = self.elements(window_id, f"查找树行 {label}")
        row = self.tree_item(state, label)
        x, y = element_center(row)
        self.right_click(window_id, x, y, note)
        return self.wait_menu(window_id, expected, note + "：等待菜单")

    def root_menu_point(self, window_id):
        state = self.elements(window_id, "定位树空白区")
        rows = self.tree_items(state)
        if not rows:
            raise DriverError("树为空，无法定位根菜单空白区")
        footer = self.find_label(state, "打开文件夹…", "AXButton")
        last_bottom = max(row["frame"]["y"] + row["frame"]["h"] for row in rows)
        upper = last_bottom + 8.0
        lower = footer["frame"]["y"] - 10.0
        if lower - upper < 4.0:
            raise DriverError(
                f"树列表没有足够空白区：末行底部 {last_bottom}，"
                f"底部按钮顶部 {footer['frame']['y']}")
        y = min(last_bottom + 30.0, lower)
        x = rows[0]["frame"]["x"] + 20.0
        return x, y, last_bottom, footer["frame"]["y"]

    def open_root_menu(self, window_id, note, expected=FOLDER_MENU):
        x, y, last_bottom, footer_top = self.root_menu_point(window_id)
        self.right_click(window_id, x, y, note)
        state = self.wait_menu(window_id, expected, note + "：等待菜单")
        return state, {
            "point": (x, y),
            "last_row_bottom": last_bottom,
            "footer_top": footer_top,
        }

    def click_menu_item(self, window_id, label, note):
        state = self.elements(window_id, f"读取菜单项 {label}")
        item = self.find_label(state, label, "AXMenuItem")
        self.click_element(window_id, item, note)
        time.sleep(0.7)

    def close_menu(self, window_id, note):
        self.press(window_id, "escape", note)
        self.wait_menu_closed(window_id, note + "：等待关闭")

    # ------------------------------------------------------------ 命名弹窗

    def dialog_fields(self, state):
        return [element for element in state.get("elements") or []
                if element.get("role") in ("AXTextField", "AXTextInput", "AXTextArea")]

    def dialog_field(self, state):
        fields = self.dialog_fields(state)
        if not fields:
            labels = [element.get("label") or ""
                      for element in state.get("elements") or []]
            raise DriverError("命名弹窗里没有文本输入框："
                              + json.dumps(labels, ensure_ascii=False))
        return fields[0]

    def dialog_open(self, state):
        labels = [element.get("label") or ""
                  for element in state.get("elements") or []]
        return bool(self.dialog_fields(state)) and "创建" in labels and "取消" in labels

    def wait_dialog(self, window_id, note, timeout=DIALOG_TIMEOUT):
        deadline = now() + timeout
        state = None
        while now() < deadline:
            state = self.elements(window_id, note)
            if self.dialog_open(state):
                return state
            time.sleep(0.3)
        labels = [element.get("label") or ""
                  for element in (state.get("elements") or [])]
        raise DriverError(f"{note} 超时：没有命名弹窗；现有 "
                          + json.dumps(labels, ensure_ascii=False))

    def wait_dialog_closed(self, window_id, note, timeout=DIALOG_TIMEOUT):
        deadline = now() + timeout
        state = None
        while now() < deadline:
            state = self.elements(window_id, note)
            if not self.dialog_open(state):
                return state
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：命名弹窗没有关闭")

    def hover_header_and_open(self, window_id, label, note):
        state = self.elements(window_id, "读取树头按钮")
        button = self.find_label(state, label, "AXButton")
        x, y = element_center(button)
        self.focus_window(window_id)
        self.hover(window_id, x, y, "悬停文件区以显形树头")
        self.click_label(window_id, label, note, role="AXButton")
        return self.wait_dialog(window_id, note + "：等待命名弹窗")

    def open_dialog_from_menu(self, window_id, label, note):
        self.click_menu_item(window_id, label, note)
        return self.wait_dialog(window_id, note + "：等待命名弹窗")

    def fill_dialog(self, window_id, text, note):
        state = self.elements(window_id, "读取命名输入框")
        field = self.dialog_field(state)
        self.click_element(window_id, field, "聚焦名称输入框", pixel=True)
        self.type_text(text, note)
        deadline = now() + 3.0
        state = None
        value = ""
        while now() < deadline:
            state = self.elements(window_id, "确认名称已输入")
            value = self.dialog_field(state).get("value") or ""
            if value == text:
                return state
            time.sleep(0.2)
        raise DriverError(
            f"{note}：名称输入框值应为 {text!r}，实际 {value!r}")

    # ------------------------------------------------------------ 文本与文件

    def wait_ocr_text(self, window_id, phrase, name, note, timeout=10.0):
        deadline = now() + timeout
        lines = []
        while now() < deadline:
            lines, text = self.capture_ocr(window_id, name)
            if ocr_matches(text, phrase):
                return lines
            time.sleep(0.5)
        raise DriverError(f"{note} 超时：没有出现「{phrase}」；文字 "
                          + json.dumps(lines, ensure_ascii=False))

    def dialog_error(self, window_id, phrase, name, note):
        lines = self.wait_ocr_text(window_id, phrase, name, note)
        state = self.elements(window_id, "确认错误仍在弹窗内")
        return state, lines

    def wait_file(self, path, note, timeout=10.0):
        deadline = now() + timeout
        while now() < deadline:
            if path.is_file():
                return path
            time.sleep(0.2)
        raise DriverError(f"{note} 超时：磁盘没有 {path.name}")

    def wait_directory(self, path, note, timeout=10.0):
        deadline = now() + timeout
        while now() < deadline:
            if path.is_dir():
                return path
            time.sleep(0.2)
        raise DriverError(f"{note} 超时：磁盘没有目录 {path.name}")


def fixture_files(directory):
    from PIL import Image

    root = directory / "aline-m5-files-workspace"
    (root / "docs" / "nested").mkdir(parents=True)
    (root / "empty").mkdir()
    (root / "locked").mkdir()
    (root / "docs" / "guide.md").write_text(
        "# 指南\n\n正文第一段。\n", encoding="utf-8")
    (root / "docs" / "nested" / "deep.md").write_text("# 深层\n", encoding="utf-8")
    (root / "notes.md").write_text(
        "# 笔记\n\n开头段落。\n\n## 第二节\n\n结尾段落。\n", encoding="utf-8")
    (root / "plain.md").write_text("没有标题的正文。\n", encoding="utf-8")
    (root / "UPPER.MD").write_text("# 大写扩展名\n", encoding="utf-8")
    Image.new("RGB", (96, 64), (70, 130, 180)).save(
        root / "picture.png", format="PNG")
    (root / "locked").chmod(0o500)
    return root


def main():
    evidence = output_directory(CHECK_NAME)
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5-files-bin-"))
    # 单实例套接字位于 HOME/Library/Application Support；macOS sun_path 上限
    # 100 字节，/var/folders 下的临时 HOME 会超过，必须放短路径 /tmp。
    home = Path(tempfile.mkdtemp(prefix="aline-m5-files-home-", dir="/tmp"))
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-files-fixture-"))
    stdout = None
    stderr = None
    try:
        (home / "Library" / "Application Support").mkdir(parents=True, exist_ok=True)
        workspace_root = fixture_files(fixture)
        socket = real_cua_socket()
        os.environ[SOCKET_ENV] = socket
        ocr = compile_ocr(work_dir)
        clicker = compile_clicker(work_dir)
        wheel = compile_scroll_injector(work_dir)
        driver = Driver(evidence, ocr, clicker, wheel)
        env = os.environ.copy()
        env["HOME"] = str(home)
        env[SOCKET_ENV] = socket
        stdout_path = evidence / "app.stdout.log"
        stderr_path = evidence / "app.stderr.log"
        if not BINARY.is_file():
            raise DriverError("缺少 target/debug/aline；先运行 cargo build --bin aline")
        write_json(evidence / "launch.json", {
            "binary": display_path(BINARY),
            "binary_bytes": BINARY.stat().st_size,
            "binary_sha256": sha256(BINARY),
            "home": display_path(home),
            "fixture": display_path(workspace_root),
            "cua_socket": display_path(socket),
            "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
        })
        stdout = open(stdout_path, "w", encoding="utf-8")
        stderr = open(stderr_path, "w", encoding="utf-8")
        process = subprocess.Popen([str(BINARY)], env=env, stdout=stdout, stderr=stderr)
        original_clipboard = clipboard_read()
    except BaseException:
        if stdout is not None:
            stdout.close()
        if stderr is not None:
            stderr.close()
        shutil.rmtree(home, ignore_errors=True)
        shutil.rmtree(fixture, ignore_errors=True)
        shutil.rmtree(work_dir, ignore_errors=True)
        raise
    checks = []
    finder_name = None

    def record(name, passed, detail):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(evidence / "checks.json", checks)
        if not passed:
            raise DriverError(f"{name}: {detail}")

    try:
        driver.pid = process.pid
        driver.cua = Cua(evidence)
        deadline = now() + STARTUP_TIMEOUT
        first = None
        while now() < deadline and first is None:
            candidates = [window for window in windows(driver.cua, process.pid)
                          if window.get("is_on_screen")
                          and (window.get("bounds") or {}).get("width", 0) > 400]
            if candidates:
                first = candidates[0]
            else:
                time.sleep(0.3)
        if first is None:
            raise DriverError("启动后没有出现主窗口")
        main_id = first["window_id"]
        time.sleep(0.8)

        # 打开工作区并等树稳定。
        driver.wait_buttons(main_id, ["切换侧栏", "打开文件夹…"], timeout=15.0)
        driver.open_folder(main_id, workspace_root)
        required = ("docs", "empty", "locked", "notes.md", "plain.md",
                    "UPPER.MD", "picture.png")
        state = driver.wait_tree_labels(
            main_id, lambda values: all(label in values for label in required),
            "等待工作区树出现", timeout=20.0)
        write_json(evidence / "tree-after-open.json", driver.tree_labels(state))

        # 1. 文件夹菜单：docs 行的四项与顺序。
        state = driver.open_row_menu(main_id, "docs", "右键 docs 文件夹",
                                     FOLDER_MENU)
        folder_labels = driver.menu_labels(state)
        driver.close_menu(main_id, "关闭文件夹菜单")
        write_json(evidence / "folder-menu.json", folder_labels)
        record("folder_menu_actions_and_order",
               folder_labels == FOLDER_MENU and len(driver.menu_items(state)) == 4,
               "菜单：" + json.dumps(folder_labels, ensure_ascii=False))

        # 2. 文件菜单：notes.md 的复制副本与路径命令。
        state = driver.open_row_menu(main_id, "notes.md", "右键 notes.md 文件",
                                     FILE_MENU)
        file_labels = driver.menu_labels(state)
        driver.close_menu(main_id, "关闭文件菜单")
        write_json(evidence / "file-menu.json", file_labels)
        record("file_menu_actions_and_order",
               file_labels == FILE_MENU and len(driver.menu_items(state)) == 4,
               "菜单：" + json.dumps(file_labels, ensure_ascii=False))

        # 3. 根空白区菜单与文件夹菜单一致；落点在全部树行之下、底部按钮之上。
        state, point = driver.open_root_menu(main_id, "右键树空白区")
        root_labels = driver.menu_labels(state)
        last_bottom = point["last_row_bottom"]
        footer_top = point["footer_top"]
        blank_point = (point["point"][1] >= last_bottom + 8.0
                       and point["point"][1] <= footer_top - 10.0)
        driver.close_menu(main_id, "关闭根菜单")
        write_json(evidence / "root-menu.json",
                   {"labels": root_labels,
                    "point": list(point["point"]),
                    "last_row_bottom": last_bottom,
                    "footer_top": footer_top})
        record("root_menu_actions_match_folder_menu",
               root_labels == FOLDER_MENU and blank_point,
               "根菜单：" + json.dumps(root_labels, ensure_ascii=False)
               + "；落点 y=" + str(point["point"][1])
               + "；末行底部=" + str(last_bottom)
               + "；底部按钮顶部=" + str(footer_top))

        # 4. 菜单键盘：Down 从复制副本移到复制文件路径，Enter 执行。
        clipboard_write(CLIPBOARD_SENTINEL)
        state = driver.open_row_menu(main_id, "notes.md", "右键 notes.md 以键盘操作",
                                     FILE_MENU)
        driver.press(main_id, "down", "菜单内按下箭头")
        driver.press(main_id, "return", "菜单内回车执行")
        deadline = now() + 8.0
        copied = clipboard_read()
        while now() < deadline and copied != "notes.md":
            copied = clipboard_read()
            time.sleep(0.2)
        state = driver.elements(main_id, "读取键盘执行后的界面")
        record("menu_keyboard_down_enter_copies_path",
               copied == "notes.md" and not driver.menu_items(state),
               "剪贴板=" + json.dumps(copied, ensure_ascii=False)
               + "；菜单数=" + str(len(driver.menu_items(state))))

        # 5. 复制路径：文件相对、文件绝对、文件夹相对、根 "."。
        clipboard_write(CLIPBOARD_SENTINEL)
        state = driver.open_row_menu(main_id, "notes.md", "右键 notes.md 复制路径",
                                     FILE_MENU)
        driver.click_menu_item(main_id, "复制文件路径", "点击复制文件路径")
        deadline = now() + 8.0
        copied = clipboard_read()
        while now() < deadline and copied != "notes.md":
            copied = clipboard_read()
            time.sleep(0.2)
        lines = driver.wait_ocr_text(main_id, "路径已复制", "feedback-copy-path",
                                     "等待复制路径反馈")
        record("copy_file_path_is_workspace_relative",
               copied == "notes.md" and ocr_has(lines, "路径已复制"),
               "剪贴板=" + json.dumps(copied, ensure_ascii=False)
               + "；文字=" + json.dumps(lines, ensure_ascii=False))

        driver.click_tree_item(main_id, "docs", "展开 docs 以定位 guide.md")
        driver.wait_tree_labels(main_id, lambda values: "guide.md" in values,
                                "等待 docs 展开")
        clipboard_write(CLIPBOARD_SENTINEL)
        driver.open_row_menu(main_id, "guide.md", "右键 guide.md 复制绝对路径",
                             FILE_MENU)
        driver.click_menu_item(main_id, "复制绝对路径", "点击复制绝对路径")
        deadline = now() + 8.0
        copied = clipboard_read()
        expected_file = (workspace_root / "docs" / "guide.md").resolve()
        while now() < deadline:
            copied = clipboard_read()
            if Path(copied).is_absolute() and Path(copied).resolve() == expected_file:
                break
            time.sleep(0.2)
        copied_is_absolute = Path(copied).is_absolute()
        copied_resolves = copied_is_absolute and Path(copied).resolve() == expected_file
        record("copy_absolute_path_resolves_to_fixture_file",
               copied_is_absolute and copied_resolves,
               "剪贴板=" + json.dumps(copied, ensure_ascii=False)
               + "；绝对=" + str(copied_is_absolute)
               + "；解析一致=" + str(copied_resolves)
               + "；期望=" + json.dumps(str(expected_file), ensure_ascii=False))

        clipboard_write(CLIPBOARD_SENTINEL)
        driver.open_row_menu(main_id, "docs", "右键 docs 复制文件夹路径",
                             FOLDER_MENU)
        driver.click_menu_item(main_id, "复制文件夹路径", "点击复制文件夹路径")
        deadline = now() + 8.0
        copied = clipboard_read()
        while now() < deadline and copied != "docs":
            copied = clipboard_read()
            time.sleep(0.2)
        record("copy_folder_path_is_workspace_relative", copied == "docs",
               "剪贴板=" + json.dumps(copied, ensure_ascii=False))

        clipboard_write(CLIPBOARD_SENTINEL)
        driver.open_root_menu(main_id, "右键树空白区复制根路径")
        driver.click_menu_item(main_id, "复制文件夹路径", "点击复制根文件夹路径")
        deadline = now() + 8.0
        copied = clipboard_read()
        while now() < deadline and copied != ".":
            copied = clipboard_read()
            time.sleep(0.2)
        record("copy_root_path_is_dot", copied == ".",
               "剪贴板=" + json.dumps(copied, ensure_ascii=False))

        # 6. 新建弹窗 Escape 取消：不产生文件、不出现树行。
        state = driver.hover_header_and_open(main_id, "新建文件", "点击树头新建文件")
        driver.fill_dialog(main_id, "cancel.md", "键入 cancel.md")
        driver.press(main_id, "escape", "Escape 取消命名弹窗")
        driver.wait_dialog_closed(main_id, "等待取消后的弹窗关闭")
        time.sleep(1.0)
        state = driver.elements(main_id, "读取取消后的树")
        record("create_dialog_cancel_creates_nothing",
               not (workspace_root / "cancel.md").exists()
               and "cancel.md" not in driver.tree_labels(state),
               "磁盘存在=" + str((workspace_root / "cancel.md").exists())
               + "；树条目=" + json.dumps(driver.tree_labels(state),
                                          ensure_ascii=False))

        # 7. 树头新建文件：回车提交，写出零字节文件并刷新树。
        state = driver.hover_header_and_open(main_id, "新建文件", "再次点击树头新建文件")
        driver.fill_dialog(main_id, "created.md", "键入 created.md")
        driver.press(main_id, "return", "回车提交新建文件")
        created = driver.wait_file(workspace_root / "created.md", "等待 created.md 落盘")
        driver.wait_dialog_closed(main_id, "等待新建文件弹窗关闭")
        state = driver.wait_tree_item(main_id, "created.md", "等待 created.md 树行")
        lines = driver.wait_ocr_text(main_id, "已新建", "feedback-created",
                                     "等待新建成功反馈")
        record("create_file_writes_empty_file_and_tree_row",
               created.stat().st_size == 0 and "created.md" in driver.tree_labels(state)
               and ocr_has(lines, "已新建"),
               "字节=" + str(created.stat().st_size)
               + "；树条目=" + json.dumps(driver.tree_labels(state), ensure_ascii=False)
               + "；文字=" + json.dumps(lines, ensure_ascii=False))

        # 8. 根菜单新建文件夹：Tab 到「创建」后回车，目录与树行出现。
        driver.open_root_menu(main_id, "根菜单新建文件夹")
        driver.click_menu_item(main_id, "新建文件夹", "点击新建文件夹")
        driver.wait_dialog(main_id, "等待新建文件夹弹窗")
        driver.fill_dialog(main_id, "newdir", "键入 newdir")
        driver.press(main_id, "tab", "Tab 移到创建按钮")
        state = driver.elements(main_id, "读取 Tab 后的命名弹窗")
        field_value = driver.dialog_field(state).get("value") or ""
        # Tab 应把焦点移出名称框。若名称框仍聚焦，随后的字符会被追加；
        # 这里用一次性按键验证名称未被改写，再以 Return 走按钮路径。
        driver.press(main_id, "x", "键入字符验证名称框已失焦")
        state = driver.elements(main_id, "确认名称框未接收字符")
        value_after = driver.dialog_field(state).get("value") or ""
        tab_moved = field_value == "newdir" and value_after == "newdir"
        record("create_dialog_tab_moves_focus_off_name_field", tab_moved,
               "Tab 前值=" + json.dumps(field_value, ensure_ascii=False)
               + "；输入后值=" + json.dumps(value_after, ensure_ascii=False))
        driver.press(main_id, "return", "回车创建文件夹")
        newdir = driver.wait_directory(workspace_root / "newdir", "等待 newdir 落盘")
        driver.wait_dialog_closed(main_id, "等待新建文件夹弹窗关闭")
        state = driver.wait_tree_item(main_id, "newdir", "等待 newdir 树行")
        record("create_folder_writes_directory_and_tree_row",
               newdir.is_dir() and "newdir" in driver.tree_labels(state),
               "树条目=" + json.dumps(driver.tree_labels(state), ensure_ascii=False))

        # 9. 文件夹目标新建文件：empty 菜单新建 inside.md，写进 empty/。
        state = driver.open_row_menu(main_id, "empty", "右键 empty 文件夹",
                                     FOLDER_MENU)
        driver.click_menu_item(main_id, "新建文件", "在 empty 中新建文件")
        driver.wait_dialog(main_id, "等待 empty 新建弹窗")
        driver.fill_dialog(main_id, "inside.md", "键入 inside.md")
        driver.click_label(main_id, "创建", "点击创建 empty/inside.md",
                           role="AXButton")
        inside = driver.wait_file(workspace_root / "empty" / "inside.md",
                                  "等待 empty/inside.md 落盘")
        driver.wait_dialog_closed(main_id, "等待 empty 新建弹窗关闭")
        state = driver.wait_tree_item(main_id, "inside.md", "等待 inside.md 树行")
        record("create_file_in_folder_targets_that_folder",
               inside.is_file() and inside.parent == workspace_root / "empty"
               and "inside.md" in driver.tree_labels(state),
               "落盘=" + display_path(inside)
               + "；树条目=" + json.dumps(driver.tree_labels(state), ensure_ascii=False))

        # 10. 重名：弹窗内报错，源字节不变，树不增行。
        original_notes = (workspace_root / "notes.md").read_bytes()
        driver.open_root_menu(main_id, "根菜单新建 notes.md")
        driver.click_menu_item(main_id, "新建文件", "点击新建同名文件")
        driver.wait_dialog(main_id, "等待重名弹窗")
        driver.fill_dialog(main_id, "notes.md", "键入 notes.md")
        driver.click_label(main_id, "创建", "点击创建同名文件", role="AXButton")
        state, lines = driver.dialog_error(
            main_id, "同名条目已存在", "error-already-exists",
            "等待重名错误")
        tree_after = driver.tree_labels(driver.elements(main_id, "读取重名后树"))
        record("create_file_conflict_reports_without_overwriting",
               driver.dialog_open(state)
               and (workspace_root / "notes.md").read_bytes() == original_notes
               and tree_after.count("notes.md") == 1,
               "弹窗错误=" + json.dumps(lines, ensure_ascii=False)
               + "；源字节一致=" + str((workspace_root / "notes.md").read_bytes()
                                        == original_notes)
               + "；notes 行数=" + str(tree_after.count("notes.md")))
        driver.click_label(main_id, "取消", "取消重名弹窗", role="AXButton")
        driver.wait_dialog_closed(main_id, "等待重名弹窗关闭")

        # 11. 无效名：报名称无效，不产生 bad 目录。
        driver.open_root_menu(main_id, "根菜单新建无效名")
        driver.click_menu_item(main_id, "新建文件", "点击新建无效名文件")
        driver.wait_dialog(main_id, "等待无效名弹窗")
        driver.fill_dialog(main_id, "bad/name", "键入 bad/name")
        driver.click_label(main_id, "创建", "点击创建无效名文件", role="AXButton")
        state, lines = driver.dialog_error(
            main_id, "名称无效", "error-invalid-name",
            "等待无效名错误")
        record("create_file_invalid_name_reports_without_entry",
               driver.dialog_open(state) and not (workspace_root / "bad").exists(),
               "弹窗错误=" + json.dumps(lines, ensure_ascii=False)
               + "；bad 存在=" + str((workspace_root / "bad").exists()))
        driver.click_label(main_id, "取消", "取消无效名弹窗", role="AXButton")
        driver.wait_dialog_closed(main_id, "等待无效名弹窗关闭")

        # 12. 无权限：只读 locked 目录内新建失败。
        driver.open_row_menu(main_id, "locked", "右键 locked 文件夹", FOLDER_MENU)
        driver.click_menu_item(main_id, "新建文件", "在 locked 中新建文件")
        driver.wait_dialog(main_id, "等待 locked 新建弹窗")
        driver.fill_dialog(main_id, "inside.md", "键入 locked/inside.md")
        driver.click_label(main_id, "创建", "点击创建 locked/inside.md",
                           role="AXButton")
        state, lines = driver.dialog_error(
            main_id, "没有权限完成文件操作", "error-permission-denied",
            "等待无权限错误")
        record("create_file_permission_denied_reports_without_entry",
               driver.dialog_open(state)
               and not (workspace_root / "locked" / "inside.md").exists(),
               "弹窗错误=" + json.dumps(lines, ensure_ascii=False)
               + "；文件存在="
               + str((workspace_root / "locked" / "inside.md").exists()))
        driver.click_label(main_id, "取消", "取消无权限弹窗", role="AXButton")
        driver.wait_dialog_closed(main_id, "等待无权限弹窗关闭")

        # 13. 复制副本：首次与第二次名称递增且字节一致。
        notes_bytes = (workspace_root / "notes.md").read_bytes()
        driver.open_row_menu(main_id, "notes.md", "右键 notes.md 复制副本",
                             FILE_MENU)
        driver.click_menu_item(main_id, "复制（副本）", "点击复制副本")
        first_copy = driver.wait_file(workspace_root / "notes 副本.md",
                                      "等待 notes 副本.md")
        driver.wait_dialog_closed(main_id, "确认复制不需要弹窗")
        driver.wait_tree_item(main_id, "notes 副本.md", "等待首份副本树行")
        driver.open_row_menu(main_id, "notes.md", "再次右键 notes.md 复制副本",
                             FILE_MENU)
        driver.click_menu_item(main_id, "复制（副本）", "再次点击复制副本")
        second_copy = driver.wait_file(workspace_root / "notes 副本 2.md",
                                       "等待 notes 副本 2.md")
        state = driver.wait_tree_item(main_id, "notes 副本 2.md",
                                      "等待第二份副本树行")
        record("duplicate_creates_suffix_and_increments",
               first_copy.read_bytes() == notes_bytes
               and second_copy.read_bytes() == notes_bytes
               and "notes 副本.md" in driver.tree_labels(state)
               and "notes 副本 2.md" in driver.tree_labels(state),
               "首份字节一致=" + str(first_copy.read_bytes() == notes_bytes)
               + "；次份字节一致=" + str(second_copy.read_bytes() == notes_bytes)
               + "；树条目=" + json.dumps(driver.tree_labels(state), ensure_ascii=False))

        # 14. 源文件外部删除：复制副本与定位都报源缺失；刷新移除 stale 行。
        (workspace_root / "plain.md").unlink()
        driver.open_row_menu(main_id, "plain.md", "右键已删除的 plain.md 复制副本",
                             FILE_MENU)
        driver.click_menu_item(main_id, "复制（副本）", "对 stale 行点击复制副本")
        lines = driver.wait_ocr_text(main_id, "源文件不存在", "feedback-source-missing",
                                     "等待源缺失反馈")
        state = driver.elements(main_id, "读取 stale 操作后的树")
        stale_present = "plain.md" in driver.tree_labels(state)
        driver.open_row_menu(main_id, "plain.md", "右键已删除的 plain.md 定位",
                             FILE_MENU)
        driver.click_menu_item(main_id, "在文件资源管理器中显示", "对 stale 行点击定位")
        lines_reveal = driver.wait_ocr_text(
            main_id, "源文件不存在", "feedback-reveal-source-missing",
            "等待定位源缺失反馈")
        state = driver.elements(main_id, "读取刷新前树行")
        header_state = driver.elements(main_id, "读取树头刷新按钮")
        button = driver.find_label(header_state, "刷新", "AXButton")
        x, y = element_center(button)
        driver.hover(main_id, x, y, "悬停文件区以显形刷新")
        driver.click_label(main_id, "刷新", "点击刷新树", role="AXButton")
        state = driver.wait_tree_labels(
            main_id,
            lambda values: ("plain.md" not in values
                            and "notes.md" in values and "docs" in values),
            "等待刷新移除 plain.md", timeout=15.0)
        record("stale_row_reports_source_missing_and_refresh_removes_it",
               stale_present and "plain.md" not in driver.tree_labels(state)
               and ocr_has(lines, "源文件不存在")
               and ocr_has(lines_reveal, "源文件不存在")
               and not (workspace_root / "plain.md").exists(),
               "刷新前仍有 stale 行=" + str(stale_present)
               + "；刷新后条目=" + json.dumps(driver.tree_labels(state),
                                              ensure_ascii=False)
               + "；反馈=" + json.dumps(lines + lines_reveal, ensure_ascii=False))

        # 15. 定位：Finder 出现工作区同名窗口。
        finder_name = workspace_root.name
        close_finder_window(finder_name)
        time.sleep(0.5)
        driver.open_row_menu(main_id, "notes.md", "右键 notes.md 在文件管理器中显示",
                             FILE_MENU)
        driver.click_menu_item(main_id, "在文件资源管理器中显示", "点击定位文件")
        deadline = now() + 12.0
        found = False
        while now() < deadline:
            if any(finder_name in name for name in finder_window_names()):
                found = True
                break
            time.sleep(0.5)
        write_json(evidence / "reveal.json", {
            "finder_window_found": found,
            "finder_window_name": finder_name,
            "note": "reveal 无返回值；以 Finder 是否出现工作区同名窗口作为可见结果",
        })
        if found:
            close_finder_window(finder_name)
        driver.focus_window(main_id)
        record("reveal_opens_finder_window", found,
               "Finder 工作区窗口=" + str(found))

        # 16. 菜单 Escape：关闭且不改写剪贴板。
        clipboard_write(CLIPBOARD_SENTINEL)
        driver.open_row_menu(main_id, "notes.md", "右键 notes.md 后 Escape",
                             FILE_MENU)
        driver.press(main_id, "escape", "Escape 关闭文件菜单")
        state = driver.wait_menu_closed(main_id, "等待 Escape 关闭菜单")
        record("menu_escape_closes_without_action",
               clipboard_read() == CLIPBOARD_SENTINEL
               and not driver.menu_items(state),
               "剪贴板=" + json.dumps(clipboard_read(), ensure_ascii=False))

        limits = [
            "无路径反馈在真实窗口不可达：没有工作区根时树头不渲染动作、"
            "右键不产生菜单；由 file_action_errors_each_have_a_feedback_key "
            "单元测试覆盖 error_no_path 映射。",
            "reveal 的平台失败不可观测：gpui_pre::App::reveal_path 无返回值；"
            "本驱动只验证平台成功打开 Finder，源缺失的预检反馈另行验证。",
            "工作区没有磁盘监听：外部删除在点击刷新或动作执行前不会自动"
            "更新树；本驱动据此验证 stale 行的失败反馈与刷新后的真实重扫。",
        ]
        write_json(evidence / "limits.json", limits)
        summary = ["M5 任务 5.3 真窗取证：全部检查通过", ""]
        summary += [f"- {check['name']}: {check['detail']}" for check in checks]
        summary += ["", "限制："] + [f"- {line}" for line in limits]
        write_text(evidence / "summary.txt", "\n".join(summary) + "\n")
        print("\n".join(summary))
        return 0
    except (DriverError, CuaError) as error:
        write_text(evidence / "failure.txt", str(error))
        write_json(evidence / "checks.json", checks)
        print(f"失败：{error}", file=sys.stderr)
        return 1
    finally:
        clipboard_write(original_clipboard)
        if finder_name is not None:
            close_finder_window(finder_name)
        try:
            if process.poll() is None:
                process.terminate()
                if not wait_process(process.pid, 8.0):
                    process.kill()
                    wait_process(process.pid, 5.0)
        finally:
            stdout.close()
            stderr.close()
            try:
                (workspace_root / "locked").chmod(0o700)
            except OSError:
                pass
            shutil.rmtree(home, ignore_errors=True)
            shutil.rmtree(fixture, ignore_errors=True)
            shutil.rmtree(work_dir, ignore_errors=True)
            write_json(evidence / "process.json", {
                "pid": process.pid,
                "exit_code": process.poll(),
                "stdout": display_path(stdout_path),
                "stderr": display_path(stderr_path),
            })


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (DriverError, CuaError) as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)
