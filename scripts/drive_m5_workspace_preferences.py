#!/usr/bin/env python3
"""M5 任务 5.4 真窗驱动：版本化工作区偏好、关闭工作区与重启恢复。

在隔离 HOME 下用同一二进制做多段真实进程生命周期，逐项核对：

1. 普通重启：首次打开工作区、切到大纲视图并拖宽侧栏，正常退出；
   同 HOME 重启后只有一个窗口、零标签，根、侧栏显隐/宽度/视图全部恢复；
2. 关闭工作区：打开两个标签并键入标记后，文件菜单「关闭工作区」只退出
   文件夹上下文——标签数不变、正文标记仍在、侧栏三项保留、磁盘根清空；
   再次重启只有一个空窗口、零标签，不再恢复旧根；
3. 根失效：预置指向不存在目录的偏好，启动只有一个空窗口、零标签，
   可见「上次使用的工作区文件夹不可用，已保留空窗口。」；切到文件视图
   后树无条目，随后的侧栏写盘不把失效根写回，再重启仍为空窗；
4. 异常恢复记录：锁目录制造未保存修改并写出恢复代次后强制终止进程；
   同 HOME 重启只有一个窗口、零标签，恢复面板列出既有记录，根仍恢复；
5. 显式打开：写入有效的旧工作区偏好，命令行打开工作区外的文件，
   确认一个窗口与唯一标签；
6. 双窗交错：先后选择不同根，关闭首窗工作区只清空首窗和待恢复根，
   第二窗的侧栏活动不会把仍在使用的根重新写为待恢复根。

事实取自真实窗口的无障碍节点（角色、名称、选中态、几何帧）、截图文字
识别、磁盘偏好文件与恢复目录快照；动作只经过 cua-driver 与合成点击。
运行产物写入 ``logs/validation/m5-application-shell/run-XXXX/``（不提交），
退出码 0 表示所有检查通过。
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from drive_m5_close_quit import (  # noqa: E402
    lock,
    recovery_snapshot,
    unlock,
    wait_exit,
)
from drive_m5_multiwindow import (  # noqa: E402
    BINARY,
    CHECK_NAME,
    STARTUP_TIMEOUT,
    DriverError,
    matches_phrase,
    normalize_ocr,
    real_cua_socket,
    sha256,
)
from drive_m5_settings import type_text  # noqa: E402
from drive_m5_settings_recovery import contains_near, within_edits  # noqa: E402
from drive_m5_shell_gating import compile_ocr  # noqa: E402
from drive_m5_single_instance import prepare_home  # noqa: E402
from drive_m5_tab_strip import compile_clicker, screen_click  # noqa: E402
from drive_m5_workspace_sidebar import Driver as SidebarDriver  # noqa: E402
from drive_m5_workspace_sidebar import compile_scroll_injector  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, DriverError as CuaError, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5prefs"
SOCKET_ENV = "ALINE_CUA_SOCKET"
STORE_RELATIVE = Path("Library") / "Application Support" / "Aline"
PREFERENCES_FILE = "workspace-preferences.toml"
DEFAULT_SIDEBAR_WIDTH = 250.0
RESIZE_MIN_DELTA = 30.0
RESTART_WIDTH_TOLERANCE = 4.0
AUTOSAVE_SETTLE = 2.6
RECOVERY_WAIT = 30.0
PANEL_WAIT = 25.0
MARKER = "8642"
ROOT_UNAVAILABLE_NEEDLE = normalize_ocr(
    "上次使用的工作区文件夹不可用，已保留空窗口。")
RECOVERY_TITLE = "未保存的恢复记录"


def now():
    return time.time()


def isolated_home(*, autosave=True):
    # macOS 域套接字有路径长度上限，显式使用短的隔离配置目录。
    # 必须解析 /tmp 符号链接：主题安装根用 O_NOFOLLOW 逐级打开目录，
    # /tmp → private/tmp 的链接会让启动主题扫描以磁盘错误告终，
    # 由此产生的「无法刷新主题。」会覆盖本任务要验证的工作区提示。
    directory = Path(tempfile.mkdtemp(prefix="aline-prefs-", dir="/tmp")).resolve()
    (prepare_home(directory) / "settings.toml").write_text(
        '[general]\nlanguage = "zh-CN"\n'
        f'autosave = {str(autosave).lower()}\n', encoding="utf-8")
    return directory


def preferences_path(home):
    return home / STORE_RELATIVE / PREFERENCES_FILE


def read_preferences(home):
    """读取磁盘偏好；文件缺失返回 None。

    驱动运行在系统 Python 3.9，没有 tomllib；偏好文件字段固定，逐行解析即可。
    字符串按 TOML 基本字符串处理，转义语法与 JSON 足够接近，交给 json.loads。
    """
    path = preferences_path(home)
    if not path.is_file():
        return None
    result = {}
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        key, separator, value = line.partition("=")
        if not separator:
            raise DriverError(f"偏好行缺少等号：{raw!r}")
        key = key.strip()
        value = value.strip()
        if key == "last_root":
            result[key] = json.loads(value)
        elif key == "sidebar_visible":
            result[key] = value == "true"
        elif key == "sidebar_width":
            result[key] = float(value)
        elif key == "sidebar_view":
            result[key] = json.loads(value)
        elif key == "version":
            result[key] = int(value)
        else:
            result[key] = value
    return result


def write_preferences(home, text):
    path = preferences_path(home)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def has_root(preferences, root):
    stored = (preferences or {}).get("last_root")
    return stored is not None and Path(stored).resolve() == root.resolve()


class Driver(SidebarDriver):
    """侧栏驱动与偏好重启所需的读法。"""

    def open_folder(self, window_id, folder):
        # 新窗口首帧可能还没有侧栏按钮；等到「打开文件夹…」可见后再交给
        # 侧栏驱动，避免把渲染竞态误报成找不到入口。
        self.wait_labels(
            window_id, lambda labels: "打开文件夹…" in labels,
            "等待侧栏打开文件夹入口", timeout=20.0)
        return super().open_folder(window_id, folder)

    def view_tab(self, state, label):
        for element in state.get("elements") or []:
            if element.get("label") == label and element.get("role") in (
                    "AXRadioButton", "AXTab", "AXButton"):
                return element
        labels = [element.get("label") or ""
                  for element in state.get("elements") or []]
        raise DriverError(f"找不到视图页签 {label!r}：{labels[:40]}")

    def wait_view_selected(self, window_id, label, note, timeout=12.0):
        deadline = now() + timeout
        seen = None
        while now() < deadline:
            state = self.elements(window_id, note)
            try:
                seen = self.view_tab(state, label).get("selected")
            except DriverError:
                seen = None
            if seen is True:
                return state
            time.sleep(0.3)
        raise DriverError(f"{note}：{label} 选中态仍为 {seen!r}")

    def wait_tree_empty(self, window_id, note, timeout=15.0):
        deadline = now() + timeout
        labels = None
        while now() < deadline:
            state = self.elements(window_id, note)
            labels = self.tree_labels(state)
            if not labels:
                return state
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：树仍有 {labels!r}")

    def wait_tab_count(self, window_id, count, timeout=15.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            state = self.elements(window_id, f"等待标签数 {count}")
            seen = self.tab_labels(state)
            if len(seen) == count:
                return state
            time.sleep(0.3)
        raise DriverError(
            f"标签数仍为 {len(seen)}，期望 {count}："
            + json.dumps([label.split(" — ")[0] for label in seen],
                         ensure_ascii=False))

    def wait_dirty(self, window_id, filename, timeout=8.0):
        deadline = now() + timeout
        excerpt = ""
        while now() < deadline:
            tree = self.state(window_id, "读取未保存标识").get("tree_markdown") or ""
            line = next((row for row in tree.splitlines()
                         if "AXRadioButton" in row and filename in row), "")
            excerpt = line[:300]
            if "未保存" in line:
                return line
            time.sleep(0.3)
        raise DriverError(f"{filename} 未出现未保存标识：{excerpt!r}")

    def wait_clean(self, window_id, filename, timeout=12.0):
        deadline = now() + timeout
        excerpt = ""
        while now() < deadline:
            tree = self.state(window_id, "等待自动保存完成").get("tree_markdown") or ""
            line = next((row for row in tree.splitlines()
                         if "AXRadioButton" in row and filename in row), "")
            excerpt = line[:300]
            if line and "未保存" not in line:
                return
            time.sleep(0.3)
        raise DriverError(f"{filename} 仍未保存完成：{excerpt!r}")

    def wait_ocr_contains(self, window_id, needle, prefix, timeout=15.0,
                          distance=1):
        deadline = now() + timeout
        lines, text, attempt = [], "", 0
        while now() < deadline:
            attempt += 1
            lines, text = self.capture_ocr(
                window_id, f"{prefix}-{attempt:02d}")
            # Vision 偶尔漏读结构助词「的」，与 M4 驱动同样按去「的」比对。
            if (needle in text or contains_near(text, needle, distance)
                    or matches_phrase(text, needle)):
                return lines, text, attempt
            time.sleep(0.4)
        raise DriverError(
            f"{prefix} 未出现 {needle!r}：文字 "
            + json.dumps(lines, ensure_ascii=False))


class App:
    """一段真实进程生命周期；HOME 由调用方保留或清理。"""

    def __init__(self, evidence, home, socket, ocr, clicker, wheel, tag):
        self.evidence = evidence
        self.home = home
        self.socket = socket
        self.ocr = ocr
        self.clicker = clicker
        self.wheel = wheel
        self.tag = tag
        self.process = None
        self.stdout = None
        self.stderr = None
        self.driver = None
        self.main_id = None

    def launch(self, args=()):
        self.evidence.mkdir(parents=True, exist_ok=True)
        self.home.mkdir(parents=True, exist_ok=True)
        (self.home / STORE_RELATIVE).mkdir(parents=True, exist_ok=True)
        env = os.environ.copy()
        env["HOME"] = str(self.home)
        env[SOCKET_ENV] = self.socket
        self.stdout = open(self.evidence / f"app-{self.tag}.stdout.log",
                           "w", encoding="utf-8")
        self.stderr = open(self.evidence / f"app-{self.tag}.stderr.log",
                           "w", encoding="utf-8")
        self.process = subprocess.Popen(
            [str(BINARY), *map(str, args)], env=env, stdout=self.stdout,
            stderr=self.stderr)
        self.driver = Driver(self.evidence, self.ocr,
                             self.clicker, self.wheel)
        self.driver.pid = self.process.pid
        self.driver.cua = Cua(self.evidence)
        deadline = now() + STARTUP_TIMEOUT
        first = None
        while now() < deadline and first is None:
            if self.process.poll() is not None:
                raise DriverError(f"{self.tag}：进程提前退出，退出码 {self.process.returncode}")
            candidates = [window for window in windows(self.driver.cua,
                                                       self.process.pid)
                          if window.get("is_on_screen")
                          and (window.get("bounds") or {}).get("width", 0) > 400]
            if candidates:
                first = candidates[0]
            else:
                time.sleep(0.3)
        if first is None:
            raise DriverError(f"{self.tag}：启动后没有出现主窗口")
        self.main_id = first["window_id"]
        time.sleep(0.8)
        return self.driver, self.main_id

    def quit(self, timeout=20.0):
        self.driver.hotkey(self.main_id, ["cmd", "q"], "退出 Aline")
        # 必须轮询并回收子进程：wait_process 用 os.kill(pid, 0) 判定存活，
        # 看不到尚未 wait 的僵尸子进程，会在应用已退出时误报「进程仍在」。
        code = wait_exit(self.process, timeout)
        if code is None:
            raise DriverError(f"{self.tag}：Cmd+Q 后进程仍在")
        return code

    def kill(self):
        if self.process is not None and self.process.poll() is None:
            self.process.kill()
        self.process.wait(timeout=10)
        return self.process.returncode

    def dispose(self):
        if self.process is not None and self.process.poll() is None:
            self.process.terminate()
            if wait_exit(self.process, 8.0) is None:
                self.process.kill()
                wait_exit(self.process, 5.0)
        for handle in (self.stdout, self.stderr):
            if handle is not None:
                handle.close()
        write_json(self.evidence / f"process-{self.tag}.json", {
            "pid": None if self.process is None else self.process.pid,
            "exit_code": None if self.process is None else self.process.poll(),
            "home": display_path(self.home),
            "stdout": display_path(self.evidence / f"app-{self.tag}.stdout.log"),
            "stderr": display_path(self.evidence / f"app-{self.tag}.stderr.log"),
        })


def fixture_root(directory):
    root = directory / "workspace"
    (root / "docs").mkdir(parents=True)
    (root / "docs" / "guide.md").write_text(
        "# 指南\n\n工作区指南正文。\n", encoding="utf-8")
    (root / "notes.md").write_text(
        "# 笔记\n\n重启链正文。\n", encoding="utf-8")
    (root / "plain.md").write_text(
        "# 无扩展内容\n\n普通 Markdown。\n", encoding="utf-8")
    # 1×1 透明 PNG：用于验证关闭工作区时图片标签同样保留。
    (root / "preview.png").write_bytes(base64.b64decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk"
        "+A8AAQUBAScY42YAAAAASUVORK5CYII="))
    return root


def window_count(driver):
    return len(driver.doc_windows())


def record_window_and_tabs(driver, main_id, note):
    state = driver.elements(main_id, note)
    return window_count(driver), len(driver.tab_labels(state))


def normal_and_close_workspace_phase(evidence, socket, ocr, clicker, wheel,
                                     record):
    """普通恢复 + 关闭工作区 + 关闭后重启。"""
    home = isolated_home(autosave=False)
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-prefs-normal-fixture-")).resolve()
    root = fixture_root(fixture)
    first_app = None
    second_app = None
    third_app = None
    try:
        # 1. 首次打开根、拖宽并切到大纲。
        first_app = App(evidence / "normal-first", home, socket, ocr,
                        clicker, wheel, "normal-first")
        driver, main_id = first_app.launch()
        count, tabs = record_window_and_tabs(driver, main_id, "首启窗口与标签")
        record("normal_first_launch_single_empty_window",
               count == 1 and tabs == 0,
               f"窗数={count}；标签数={tabs}")
        driver.open_folder(main_id, root)
        required = ("docs", "notes.md", "plain.md", "preview.png")
        state = driver.wait_tree_labels(
            main_id, lambda labels: all(label in labels for label in required),
            "等待工作区树", timeout=20.0)
        before_width = driver.tree_item(state, "notes.md")["frame"]["w"]
        state = driver.drag_resize_handle(main_id, state, "拖宽侧栏")
        after_width = driver.tree_item(state, "notes.md")["frame"]["w"]
        driver.click_label(main_id, "大纲视图", "切换到大纲视图")
        driver.wait_view_selected(main_id, "大纲视图", "等待大纲选中")
        driver.click_label(main_id, "切换侧栏", "关闭侧栏以验证显隐恢复")
        disk = read_preferences(home)
        write_json(evidence / "normal-first" / "preferences.json", disk)
        write_json(evidence / "normal-first" / "width.json", {
            "before": before_width, "after": after_width,
        })
        record("normal_first_launch_persists_root_and_sidebar",
               disk is not None
               and has_root(disk, root)
               and disk.get("sidebar_visible") is False
               and disk.get("sidebar_view") == "outline"
               and isinstance(disk.get("sidebar_width"), (int, float))
               and disk["sidebar_width"] >= DEFAULT_SIDEBAR_WIDTH + RESIZE_MIN_DELTA,
               f"磁盘偏好={disk}；树行宽度 {before_width} → {after_width}")
        exit_code = first_app.quit()
        record("normal_first_launch_quits_zero",
               exit_code == 0, f"退出码={exit_code}")

        # 2. 同 HOME 重启：单窗零标签，三项侧栏与根恢复。
        second_app = App(evidence / "normal-second", home, socket, ocr,
                         clicker, wheel, "normal-second")
        driver, main_id = second_app.launch()
        count, tabs = record_window_and_tabs(driver, main_id, "重启窗口与标签")
        state = driver.elements(main_id, "重启后读取侧栏显隐")
        labels = [element.get("label") for element in state.get("elements") or []]
        hidden = ("切换侧栏" in labels and "文件视图" not in labels
                  and "打开文件夹…" not in labels)
        driver.click_label(main_id, "切换侧栏", "重新显示恢复的侧栏")
        driver.wait_view_selected(main_id, "大纲视图", "重启后大纲视图选中")
        driver.click_label(main_id, "文件视图", "切回文件视图以读取树")
        state = driver.wait_tree_labels(
            main_id, lambda labels: all(label in labels for label in required),
            "重启后等待根恢复", timeout=20.0)
        restored_width = driver.tree_item(state, "notes.md")["frame"]["w"]
        disk = read_preferences(home)
        record("normal_restart_restores_root_and_sidebar_without_tabs",
               count == 1 and tabs == 0 and hidden
               and abs(restored_width - after_width) <= RESTART_WIDTH_TOLERANCE
               and disk is not None
               and has_root(disk, root)
               and disk.get("sidebar_view") == "files",
               f"窗数={count}；标签数={tabs}；侧栏初始隐藏={hidden}；"
               f"树行宽度 {after_width} → {restored_width}；磁盘偏好={disk}")

        # 3. 关闭工作区：一个图片标签与一个 Markdown 标签及正文标记保留，
        #    根清空，侧栏三项保留。
        driver.click_tree_item(main_id, "preview.png", "打开 preview.png")
        driver.wait_title(main_id, "preview.png", "等待 preview.png")
        driver.click_tree_item(main_id, "notes.md", "打开 notes.md")
        driver.wait_title(main_id, "notes.md", "等待 notes.md")
        driver.wait_tab_count(main_id, 2)
        original = (root / "notes.md").read_bytes()
        bounds = driver.window_by_id(main_id)["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45,
                     "点击正文准备键入")
        type_text(driver, second_app.process.pid, MARKER)
        driver.wait_dirty(main_id, "notes.md")
        lines_before, text_before = driver.capture_ocr(
            main_id, "before-close-workspace")
        disk_before = read_preferences(home)
        if disk_before is None:
            raise DriverError("关闭工作区前偏好文件不存在")
        width_before_close = disk_before.get("sidebar_width")
        driver.invoke(main_id, ["文件", "关闭工作区"], "关闭工作区")
        state = driver.wait_tree_empty(main_id, "关闭工作区后树为空")
        tab_labels = driver.tab_labels(state)
        tabs_after = len(tab_labels)
        driver.wait_dirty(main_id, "notes.md")
        lines_after, text_after = driver.capture_ocr(
            main_id, "after-close-workspace")
        disk_after = read_preferences(home)
        record("close_workspace_keeps_tabs_and_input_and_clears_root",
               tabs_after == 2
               and any("notes.md" in label for label in tab_labels)
               and any("preview.png" in label for label in tab_labels)
               and MARKER in text_before and MARKER in text_after
               and (root / "notes.md").read_bytes() == original
               and disk_after is not None
               and "last_root" not in disk_after
               and disk_after.get("sidebar_visible") is True
               and disk_after.get("sidebar_view") == "files"
               and abs(disk_after.get("sidebar_width", 0.0)
                       - width_before_close) <= 0.1,
               f"标签={tab_labels}；关闭前文字含标记="
               f"{MARKER in text_before}；关闭后含标记="
               f"{MARKER in text_after}；磁盘偏好={disk_after}")
        driver.hotkey(main_id, ["cmd", "z"], "关闭工作区后撤销输入")
        driver.wait_clean(main_id, "notes.md")
        lines, text = driver.capture_ocr(main_id, "undo-after-close-workspace")
        record("close_workspace_keeps_undo_history",
               MARKER not in text and (root / "notes.md").read_bytes() == original,
               f"撤销后正文={lines[:6]}；磁盘原件保持")
        exit_code = second_app.quit()
        record("close_workspace_launch_quits_zero",
               exit_code == 0, f"退出码={exit_code}")

        # 4. 关闭工作区后的重启：单窗零标签、无根。
        third_app = App(evidence / "normal-third", home, socket, ocr,
                        clicker, wheel, "normal-third")
        driver, main_id = third_app.launch()
        count, tabs = record_window_and_tabs(driver, main_id, "关闭后重启")
        state = driver.elements(main_id, "读取关闭后重启的树")
        disk = read_preferences(home)
        record("restart_after_close_workspace_has_no_root_or_tabs",
               count == 1 and tabs == 0
               and not driver.tree_labels(state)
               and disk is not None and "last_root" not in disk,
               f"窗数={count}；标签数={tabs}；"
               f"树={driver.tree_labels(state)}；磁盘偏好={disk}")
        exit_code = third_app.quit()
        record("closed_workspace_relaunch_quits_zero",
               exit_code == 0, f"退出码={exit_code}")
    finally:
        for app in (first_app, second_app, third_app):
            if app is not None:
                app.dispose()
        shutil.rmtree(home, ignore_errors=True)
        shutil.rmtree(fixture, ignore_errors=True)


def invalid_root_phase(evidence, socket, ocr, clicker, wheel, record):
    """根失效：反馈可见、空窗、侧栏写盘不写回，再重启仍无根。"""
    home = isolated_home()
    missing = home / "missing-workspace"
    first_app = None
    second_app = None
    try:
        write_preferences(
            home,
            "version = 1\n"
            f'last_root = "{missing}"\n'
            "sidebar_visible = true\n"
            "sidebar_width = 330.0\n"
            'sidebar_view = "outline"\n')
        first_app = App(evidence / "invalid-first", home, socket, ocr,
                        clicker, wheel, "invalid-first")
        driver, main_id = first_app.launch()
        count, tabs = record_window_and_tabs(driver, main_id, "根失效启动")
        driver.wait_view_selected(main_id, "大纲视图", "根失效侧栏视图")
        lines, text, attempt = driver.wait_ocr_contains(
            main_id, ROOT_UNAVAILABLE_NEEDLE, "root-unavailable", timeout=15.0)
        driver.click_label(main_id, "文件视图", "根失效切到文件视图")
        state = driver.wait_tree_empty(main_id, "根失效树为空")
        disk = read_preferences(home)
        record("invalid_root_shows_feedback_and_keeps_empty_window",
               count == 1 and tabs == 0
               and not driver.tree_labels(state)
               and disk is not None and "last_root" not in disk,
               f"窗数={count}；标签数={tabs}；"
               f"提示第 {attempt} 次识别；文字={lines[:6]}；"
               f"侧栏写盘后磁盘偏好={disk}")
        exit_code = first_app.quit()
        record("invalid_root_launch_quits_zero",
               exit_code == 0, f"退出码={exit_code}")

        second_app = App(evidence / "invalid-second", home, socket, ocr,
                         clicker, wheel, "invalid-second")
        driver, main_id = second_app.launch()
        count, tabs = record_window_and_tabs(driver, main_id, "根失效再重启")
        state = driver.elements(main_id, "读取根失效再重启的树")
        disk = read_preferences(home)
        record("invalid_root_is_not_revived_on_restart",
               count == 1 and tabs == 0
               and not driver.tree_labels(state)
               and disk is not None and "last_root" not in disk,
               f"窗数={count}；标签数={tabs}；"
               f"树={driver.tree_labels(state)}；磁盘偏好={disk}")
        exit_code = second_app.quit()
        record("invalid_root_relaunch_quits_zero",
               exit_code == 0, f"退出码={exit_code}")
    finally:
        for app in (first_app, second_app):
            if app is not None:
                app.dispose()
        shutil.rmtree(home, ignore_errors=True)


def recovery_phase(evidence, socket, ocr, clicker, wheel, record):
    """异常恢复记录：单窗零标签，面板列出既有记录。"""
    home = isolated_home()
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-prefs-recovery-fixture-")).resolve()
    seed_dir = fixture / "seed"
    seed_dir.mkdir()
    document = seed_dir / "seed.md"
    document.write_text("# 恢复\n\n基线正文。\n", encoding="utf-8")
    store_root = home / STORE_RELATIVE / "recovery" / "v1"
    seed_app = None
    restart_app = None
    try:
        write_preferences(home, f"version = 1\nlast_root = {json.dumps(str(seed_dir))}\n")
        # 1. 锁目录制造自动保存失败，键入标记并等恢复代次。
        seed_app = App(evidence / "recovery-seed", home, socket, ocr,
                       clicker, wheel, "recovery-seed")
        driver, main_id = seed_app.launch()
        driver.open_document(main_id, document)
        driver.wait_title(main_id, "seed.md", "打开恢复用例")
        lock(seed_dir)
        bounds = driver.window_by_id(main_id)["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45,
                     "点击恢复用例正文")
        type_text(driver, seed_app.process.pid, MARKER)
        driver.wait_dirty(main_id, "seed.md")
        time.sleep(AUTOSAVE_SETTLE)
        deadline = now() + RECOVERY_WAIT
        snapshot = recovery_snapshot(store_root)
        generation = next(
            (item for item in snapshot.get("generations") or []
             if MARKER in (item.get("source_text") or "")), None)
        while now() < deadline and generation is None:
            time.sleep(1.0)
            snapshot = recovery_snapshot(store_root)
            generation = next(
                (item for item in snapshot.get("generations") or []
                 if MARKER in (item.get("source_text") or "")), None)
        write_json(evidence / "recovery-seed" / "recovery-snapshot.json",
                   snapshot)
        record("recovery_seed_generation_contains_marker",
               generation is not None,
               f"含标记代次={generation}")
        seed_app.kill()

        # 2. 同 HOME 重启：单窗零标签、面板可见。
        restart_app = App(evidence / "recovery-restart", home, socket, ocr,
                          clicker, wheel, "recovery-restart")
        driver, main_id = restart_app.launch()
        driver.wait_tree_item(main_id, document.name, "异常恢复时恢复工作区根")
        count, tabs = record_window_and_tabs(driver, main_id, "恢复重启")
        state = driver.wait_labels(
            main_id,
            lambda labels: "恢复" in labels and "丢弃" in labels,
            "等待恢复面板", PANEL_WAIT)
        labels = driver.button_labels(state)
        panel_lines = driver.capture_text(main_id, "recovery-panel-text")
        title_seen = any(
            within_edits(normalize_ocr(line), normalize_ocr(RECOVERY_TITLE), 1)
            for line in panel_lines)
        write_json(evidence / "recovery-restart" / "panel-labels.json", labels)
        record("recovery_restart_single_window_zero_tabs_with_panel",
               count == 1 and tabs == 0
               and title_seen and "恢复" in labels and "丢弃" in labels,
               f"窗数={count}；标签数={tabs}；"
               f"面板标题={title_seen}；按钮={labels[:8]}；"
               f"文字={panel_lines[:8]}")
        exit_code = restart_app.quit()
        record("recovery_relaunch_quits_zero",
               exit_code == 0, f"退出码={exit_code}")
    finally:
        unlock(seed_dir)
        for app in (seed_app, restart_app):
            if app is not None:
                app.dispose()
        shutil.rmtree(home, ignore_errors=True)
        shutil.rmtree(fixture, ignore_errors=True)


def explicit_open_phase(evidence, socket, ocr, clicker, wheel, record):
    """含有效偏好且显式打开时只出现目标文件所在的一个窗口。"""
    home = isolated_home()
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-prefs-explicit-fixture-"))
    root = fixture_root(fixture)
    document = fixture / "显式打开.md"
    document.write_text("# 显式打开\n", encoding="utf-8")
    app = App(evidence / "explicit-open", home, socket, ocr, clicker, wheel, "explicit-open")
    try:
        write_preferences(home, f"version = 1\nlast_root = {json.dumps(str(root))}\n")
        driver, window_id = app.launch([document])
        driver.wait_title(window_id, document.name, "命令行打开工作区外的文档")
        state = driver.wait_tab_count(window_id, 1)
        labels = driver.tab_labels(state)
        count = window_count(driver)
        record("explicit_open_has_one_window_and_one_document_tab",
               count == 1 and len(labels) == 1 and document.name in labels[0],
               f"窗数={count}；标签={labels}")
        exit_code = app.quit()
        record("explicit_open_quits_zero", exit_code == 0, f"退出码={exit_code}")
    finally:
        app.dispose()
        shutil.rmtree(home, ignore_errors=True)
        shutil.rmtree(fixture, ignore_errors=True)


def interleaved_windows_phase(evidence, socket, ocr, clicker, wheel, record):
    """跨窗根事件与侧栏写入分别合并，关闭工作区不会改变另一窗。"""
    home = isolated_home()
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-prefs-two-fixture-")).resolve()
    first_root = fixture_root(fixture)
    second_root = fixture / "workspace-b"
    (second_root / "docs").mkdir(parents=True)
    (second_root / "secondary.md").write_text("# 第二窗\n", encoding="utf-8")
    app = App(evidence / "interleaved", home, socket, ocr, clicker, wheel, "interleaved")
    try:
        driver, first_id = app.launch()
        driver.open_folder(first_id, first_root)
        driver.wait_tree_item(first_id, "notes.md", "第一窗打开工作区")
        first_disk = read_preferences(home)
        driver.hotkey(first_id, ["cmd", "shift", "n"], "新建第二窗")
        second_id = next(window["window_id"] for window in driver.wait_window_count(2)
                         if window["window_id"] != first_id)
        driver.open_folder(second_id, second_root)
        driver.wait_tree_item(second_id, "secondary.md", "第二窗打开工作区")
        second_disk = read_preferences(home)
        record("two_windows_latest_root_is_written",
               has_root(first_disk, first_root) and has_root(second_disk, second_root),
               f"第一窗偏好={first_disk}；第二窗偏好={second_disk}")

        driver.focus_window(first_id)
        driver.invoke(first_id, ["文件", "关闭工作区"], "第一窗关闭工作区")
        driver.wait_tree_empty(first_id, "第一窗的树为空")
        driver.focus_window(second_id)
        second_state = driver.wait_tree_item(
            second_id, "secondary.md", "第二窗仍可读原工作区")
        driver.drag_resize_handle(second_id, second_state, "第二窗拖宽侧栏")
        final_disk = read_preferences(home)
        count = window_count(driver)
        record("two_windows_sidebar_write_does_not_revive_root",
               count == 2 and final_disk is not None and "last_root" not in final_disk
               and final_disk.get("sidebar_width", 0) >=
                   DEFAULT_SIDEBAR_WIDTH + RESIZE_MIN_DELTA,
               f"窗数={count}；第二窗仍可读原工作区；最终偏好={final_disk}")
        exit_code = app.quit()
        record("interleaved_windows_quits_zero", exit_code == 0, f"退出码={exit_code}")
    finally:
        app.dispose()
        shutil.rmtree(home, ignore_errors=True)
        shutil.rmtree(fixture, ignore_errors=True)


def main():
    phases = {
        "normal": normal_and_close_workspace_phase,
        "invalid": invalid_root_phase,
        "recovery": recovery_phase,
        "explicit": explicit_open_phase,
        "two-windows": interleaved_windows_phase,
    }
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--phase", choices=tuple(phases), action="append")
    args = parser.parse_args()
    evidence = output_directory(CHECK_NAME)
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5-prefs-bin-"))
    socket = real_cua_socket()
    os.environ[SOCKET_ENV] = socket
    ocr = compile_ocr(work_dir)
    clicker = compile_clicker(work_dir)
    wheel = compile_scroll_injector(work_dir)
    if not BINARY.is_file():
        raise DriverError("缺少 target/debug/aline；先运行 cargo build --bin aline")
    write_json(evidence / "launch.json", {
        "binary": display_path(BINARY),
        "binary_bytes": BINARY.stat().st_size,
        "binary_sha256": sha256(BINARY),
        "cua_socket": display_path(socket),
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
    })
    checks = []

    def record(name, passed, detail):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(evidence / "checks.json", checks)
        if not passed:
            raise DriverError(f"{name}: {detail}")

    try:
        failures = {}
        print(f"证据目录 {display_path(evidence)}", flush=True)
        for name in args.phase or phases:
            try:
                phases[name](evidence, socket, ocr, clicker, wheel, record)
            except (DriverError, CuaError) as error:
                failures[name] = str(error)
                print(f"失败 {name}：{error}", file=sys.stderr)
        summary = ["M5 任务 5.4 真窗取证", ""]
        summary += [f"- {check['name']} {'通过' if check['passed'] else '失败'}"
                    f"：{check['detail']}" for check in checks]
        summary += [f"- {name} 失败：{error}" for name, error in failures.items()]
        write_text(evidence / "summary.txt", "\n".join(summary) + "\n")
        print("\n".join(summary))
        return 1 if failures else 0
    finally:
        shutil.rmtree(work_dir, ignore_errors=True)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (DriverError, CuaError) as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)
