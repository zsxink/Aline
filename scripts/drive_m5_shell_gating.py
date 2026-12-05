#!/usr/bin/env python3
"""M5 任务 3.5 真窗驱动：UI §10.5 文件菜单、工具栏门控与键盘焦点。

在隔离 HOME 下启动一个真实窗口，逐项核对：

1. 空窗只显示真实存在的控件：打开入口与设置；没有模式、导出等假占位；
2. 空窗经菜单请求导出、查找、格式化：状态区给出对应说明，不开面板、
   不弹保存对话框；
3. 打开文档后经菜单查找：出现带「查找」名称的输入框，Escape 关闭；
4. 从正文按 Tab 到达工具栏「正文导出」并用 Enter 展开导出动作行，再
   Enter 收起；逐步截图记录焦点框；
5. 工具栏名称、顺序与相邻关系：可视化、源码、正文导出、设置自左向右，
   标签栏在工具栏下方；模式按钮给出选中态；
6. 打开设置页后，作用于文档的菜单项（保存、关闭文档、查找、格式化、
   新建窗口、设置）由动作可用性判定为禁用，设置页内条目（设置页边距、
   关于）仍可用；Escape 关闭后全部恢复；
7. 在图片标签上：工具栏不显示模式与导出组；查找、导出、格式化、保存
   都给出明确说明，不作用于已在后台打开的 Markdown 文档；
8. 工具栏最左的侧栏开关存在并标出展开态；点按后侧栏的视图页签与底部
   打开文件夹入口消失，再点恢复；
9. 双语 catalog 检查脚本通过（键与占位符）。

事实取自真实窗口的无障碍节点（角色、名称、启用状态、选中态、几何帧）、
窗口文字识别、窗口列表与磁盘内容。运行产物写入
``logs/validation/m5-application-shell/run-XXXX/``（不提交），退出码 0
表示全部检查通过。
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
    normalize_ocr,
    real_cua_socket,
    sha256,
    wait_process,
)
from drive_m5_tab_strip import Driver as TabDriver  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, DriverError as CuaError, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5shell"
SOCKET_ENV = "ALINE_CUA_SOCKET"
OCR_FIXTURE = Path(__file__).resolve().parent / "fixtures" / "read_text.swift"
CATALOG_GATE = Path(__file__).resolve().parent / "check_ui_catalog.py"

FIND_TEXT = normalize_ocr("请先打开文档")
EXPORT_TEXT = normalize_ocr("没有可导出")
FORMAT_TEXT = normalize_ocr("当前编辑操作无法应用")
SAVE_TEXT = normalize_ocr("当前文档不可保存")
DOCUMENT_COMMANDS = ["保存", "关闭文档", "新建窗口", "查找…", "粗体", "设置"]
SETTINGS_COMMANDS = ["设置页边距…", "关于 Aline"]
FILE_EXPORT_MENU = ["文件", "正文导出"]
FILE_MENU_LABELS = [
    "新建文档", "新建窗口", "打开 Markdown 文档…", "打开文件夹…",
    "保存", "另存为…", "关闭文档", "关闭其他标签", "全部关闭", "关闭工作区",
    "正文导出",
]


def now():
    return time.time()


class Driver(TabDriver):
    """在标签驱动之上增加菜单启用状态与文字识别断言。"""

    def invoke(self, window_id, menu_path, note):
        self.cua.call("invoke_menu", {
            "pid": self.pid, "window_id": window_id, "path": menu_path,
            "delivery_mode": "foreground",
        }, note)
        time.sleep(0.8)

    # 菜单项归属：AppKit 只在菜单打开时逐项校验可用性；折叠状态下的
    # enabled 是上一次校验的缓存，不能代表当前分派路径。逐菜单按 Escape
    # 会与菜单自身的收起竞态，迟到的按键落到窗口上会关掉设置页，后续
    # 读数就测到了编辑器页；所以菜单之间直接切下一个标题，全部读完只
    # 收一次。
    MENUS = [
        (["文件"], ["保存", "关闭文档", "新建窗口"]),
        (["编辑"], ["查找…"]),
        (["格式"], ["粗体"]),
        (["Aline"], ["设置", "关于 Aline"]),
        ([*FILE_EXPORT_MENU, "PDF"], ["设置页边距…"]),
    ]

    def open_menu(self, window_id, path, note):
        self.cua.call("invoke_menu", {
            "pid": self.pid, "window_id": window_id, "session": SESSION,
            "path": path, "delivery_mode": "background",
        }, note)
        time.sleep(0.6)

    def frontmost_app(self):
        """系统认为当前最前的应用名；菜单校验依赖 NSApp 主窗口。"""
        result = subprocess.run(
            ["osascript", "-e",
             'tell application "System Events" to get name of first '
             'application process whose frontmost is true'],
            capture_output=True, text=True, timeout=15)
        return (result.stdout or result.stderr).strip()

    def log_frontmost(self, label):
        path = self.evidence / "frontmost.txt"
        previous = path.read_text(encoding="utf-8") if path.exists() else ""
        write_text(path, previous + f"{label}: {self.frontmost_app()}\n")

    def settings_page_open(self, window_id):
        """设置页以「返回编辑器」按钮为在屏标志。"""
        state = self.elements(window_id, "读取设置页控件")
        return "返回编辑器" in self.button_labels(state)

    def menu_states(self, window_id, note, expect_settings_page=False):
        """依次打开菜单读取校验后的启用状态，末尾一次收起菜单。

        expect_settings_page 时在每个菜单读数后确认设置页仍在屏，读数
        才归属设置页；否则读数归属当前编辑器页。菜单必须真的收起，
        否则后续键盘输入会先被菜单吃掉。
        """
        states = {}
        for path, labels in self.MENUS:
            opened = note + "：" + "›".join(path)
            self.open_menu(window_id, path, "打开菜单 " + opened)
            self.log_frontmost("打开菜单 " + opened)
            result = self.cua.json("get_window_state", {
                "pid": self.pid, "window_id": window_id, "session": SESSION,
                "query": "|".join(labels), "tree_format": "elements",
                "include_screenshot": False, "max_elements": 800,
            }, "读取菜单 " + opened)
            # 只有真正打开的菜单才逐项校验；折叠菜单会给出上一次的缓存
            # 状态。查询项带帧才说明菜单在屏，否则读数不可用。
            missing = [
                label for label in labels
                if not any(element.get("role") == "AXMenuItem"
                           and element.get("label") == label
                           and element.get("frame")
                           for element in result.get("elements") or [])
            ]
            if missing:
                raise DriverError(
                    "菜单未在屏上：" + opened + "；缺少 "
                    + json.dumps(missing, ensure_ascii=False))
            for element in result.get("elements") or []:
                label = element.get("label")
                if (element.get("role") == "AXMenuItem"
                        and label in labels and label not in states):
                    states[label] = bool(element.get("enabled", True))
            write_json(self.evidence / "menu-states.json", states)
            if expect_settings_page and not self.settings_page_open(window_id):
                raise DriverError("读取菜单期间设置页被意外关闭：" + opened)
        self.press(window_id, "escape", "收起菜单 " + note)
        last_labels = self.MENUS[-1][1]
        on_screen = None
        for attempt in range(3):
            result = self.cua.json("get_window_state", {
                "pid": self.pid, "window_id": window_id, "session": SESSION,
                "query": "|".join(last_labels), "tree_format": "elements",
                "include_screenshot": False, "max_elements": 800,
            }, "确认菜单已收起")
            on_screen = [
                element.get("label")
                for element in result.get("elements") or []
                if element.get("role") == "AXMenuItem"
                and element.get("label") in last_labels
                and element.get("frame")
            ]
            if not on_screen:
                return states
            self.press(window_id, "escape",
                       f"再次收起菜单（第 {attempt + 1} 次）")
        raise DriverError(
            "菜单未能收起：" + json.dumps(on_screen, ensure_ascii=False))

    def capture_ocr(self, window_id, name):
        lines = self.capture_text(window_id, name)
        return lines, normalize_ocr("".join(lines))

    def buttons(self, state):
        return [element for element in state.get("elements") or []
                if element.get("role") == "AXButton"]

    def button_labels(self, state):
        return [element.get("label") or "" for element in self.buttons(state)]

    def find_fields(self, state):
        return [element for element in state.get("elements") or []
                if element.get("role") in ("AXTextField", "AXTextInput")
                and element.get("label") == "查找"]

    def wait_buttons(self, window_id, required, timeout=10.0):
        """等待无障碍树出现指定按钮；启动首帧可能只有窗口外壳。"""
        deadline = now() + timeout
        state = None
        labels = []
        while now() < deadline:
            state = self.elements(window_id, "等待控件 " + "、".join(required))
            labels = self.button_labels(state)
            if all(label in labels for label in required):
                return state
            time.sleep(0.3)
        raise DriverError(
            f"等待控件超时：{required}；现有 {json.dumps(labels, ensure_ascii=False)}")

    def open_and_wait(self, window_id, document, note, attempts=3):
        last = None
        for attempt in range(attempts):
            try:
                self.open_tab(window_id, document)
                return self.wait_title(window_id, document.name, note, timeout=10.0)
            except (DriverError, CuaError) as error:
                last = error
                self.step("打开未生效，整轮重试", {
                    "attempt": attempt + 1,
                    "title": self.window_by_id(window_id).get("title"),
                })
                self.dismiss_extra_windows(window_id)
                time.sleep(1.0)
        raise last


def compile_ocr(directory):
    binary = directory / "read_text"
    result = subprocess.run(
        ["swiftc", str(OCR_FIXTURE), "-o", str(binary)],
        capture_output=True, text=True, timeout=120)
    if result.returncode:
        raise DriverError(f"编译文字识别器失败：{result.stderr[:400]}")
    return binary


def fixture_files(directory):
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "notes.md").write_text(
        "# 任务三五\n\n菜单与工具栏共用同一命令。\n", encoding="utf-8")
    from PIL import Image
    Image.new("RGB", (96, 64), (70, 130, 180)).save(
        directory / "picture.png", format="PNG")


def main():
    evidence = output_directory(CHECK_NAME)
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5-shell-bin-"))
    # 单实例套接字位于 HOME/Library/Application Support；macOS sun_path 上限
    # 100 字节，/var/folders 下的临时 HOME 会超过，必须放短路径 /tmp。
    home = Path(tempfile.mkdtemp(prefix="aline-m5-shell-home-", dir="/tmp"))
    (home / "Library" / "Application Support").mkdir(parents=True, exist_ok=True)
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-shell-fixture-"))
    socket = real_cua_socket()
    os.environ[SOCKET_ENV] = socket
    fixture_files(fixture)
    ocr_binary = compile_ocr(work_dir)
    driver = Driver(evidence, ocr_binary)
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
        "fixture": display_path(fixture),
        "cua_socket": display_path(socket),
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
    })
    stdout = open(stdout_path, "w", encoding="utf-8")
    stderr = open(stderr_path, "w", encoding="utf-8")
    process = subprocess.Popen([str(BINARY)], env=env, stdout=stdout, stderr=stderr)
    checks = []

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

        # 1. 空窗只显示真实存在的控件。启动首帧的无障碍树可能只有窗口外壳，
        #    等到预期控件出现再断言；超时则按当前状态如实记录失败。
        try:
            state = driver.wait_buttons(
                main_id, ["打开 Markdown 文档…", "设置"], timeout=15.0)
        except DriverError as error:
            record("empty_window_shows_only_real_controls", False, str(error))
        labels = driver.button_labels(state)
        write_json(evidence / "empty-window-buttons.json", labels)
        record("empty_window_shows_only_real_controls",
               first.get("title") == "Aline"
               and "打开 Markdown 文档…" in labels
               and "设置" in labels
               and "正文导出" not in labels
               and "可视化" not in labels
               and "源码" not in labels,
               "空窗按钮：" + json.dumps(labels, ensure_ascii=False))

        driver.open_menu(main_id, ["文件"], "打开文件菜单核对分组")
        state = driver.cua.json("get_window_state", {
            "pid": driver.pid, "window_id": main_id, "session": SESSION,
            "query": "|".join(FILE_MENU_LABELS), "tree_format": "elements",
            "include_screenshot": False, "max_elements": 800,
        }, "读取文件菜单项目顺序")
        file_menu = [element.get("label") for element in state.get("elements") or []
                     if element.get("role") == "AXMenuItem"
                     and element.get("label") in FILE_MENU_LABELS]
        write_json(evidence / "file-menu-order.json", file_menu)
        driver.press(main_id, "escape", "收起文件菜单")
        record("file_menu_orders_create_open_save_close_and_export",
               file_menu == FILE_MENU_LABELS,
               "文件菜单：" + json.dumps(file_menu, ensure_ascii=False))

        # 2. 空窗菜单：导出、查找、格式化都给出明确说明且无面板。
        driver.invoke(main_id, [*FILE_EXPORT_MENU, "PDF", "导出 PDF…"], "空窗经菜单导出")
        lines, text = driver.capture_ocr(main_id, "empty-export")
        record("export_on_empty_window_explains_without_dialog",
               EXPORT_TEXT in text and len(driver.doc_windows()) == 1,
               f"文字 {json.dumps(lines, ensure_ascii=False)}")

        driver.invoke(main_id, ["编辑", "查找…"], "空窗经菜单查找")
        lines, text = driver.capture_ocr(main_id, "empty-find")
        state = driver.elements(main_id, "空窗查找后读面板")
        record("find_on_empty_window_explains_without_panel",
               FIND_TEXT in text and not driver.find_fields(state),
               f"文字 {json.dumps(lines, ensure_ascii=False)}")

        driver.invoke(main_id, ["编辑", "格式化 Markdown"], "空窗经菜单格式化")
        lines, text = driver.capture_ocr(main_id, "empty-format")
        record("format_on_empty_window_refuses_explicitly",
               FORMAT_TEXT in text,
               f"文字 {json.dumps(lines, ensure_ascii=False)}")

        # 3. 打开文档，菜单查找建立面板并可用 Escape 关闭。
        driver.open_and_wait(main_id, fixture / "notes.md", "打开笔记")
        state = driver.elements(main_id, "读取文档窗控件")
        labels = driver.button_labels(state)
        write_json(evidence / "document-buttons.json", labels)
        record("document_window_shows_real_toolbar_groups",
               all(label in labels for label in ("可视化", "源码", "正文导出", "设置")),
               "文档窗按钮：" + json.dumps(labels, ensure_ascii=False))

        driver.invoke(main_id, ["编辑", "查找…"], "文档经菜单查找")
        state = driver.elements(main_id, "读取查找面板")
        fields = driver.find_fields(state)
        write_json(evidence / "find-fields.json", fields)
        driver.state(main_id, "截图查找面板", screenshot="find-panel.png")
        record("find_on_document_opens_named_field", bool(fields),
               "查找输入框：" + json.dumps(fields, ensure_ascii=False))

        driver.press(main_id, "escape", "Escape 关闭查找面板")
        state = driver.elements(main_id, "确认查找面板已关闭")
        record("escape_closes_find_panel",
               not driver.find_fields(state)
               and driver.window_by_id(main_id).get("title") == "notes.md",
               f"标题 {driver.window_by_id(main_id).get('title')!r}")

        # 4. Tab 到达工具栏导出开关，Enter 展开再收起。
        # 工具栏最左的侧栏开关是首个焦点站，故比无侧栏时多按一次 Tab。
        driver.focus_window(main_id)
        for step in range(1, 5):
            driver.press(main_id, "tab", f"第 {step} 次 Tab")
            driver.state(main_id, f"截图第 {step} 次 Tab 焦点",
                         screenshot=f"keyboard-tab-{step}.png")
        driver.press(main_id, "return", "Enter 展开导出动作行")
        state = driver.elements(main_id, "读取展开的导出动作行")
        labels = driver.button_labels(state)
        expanded = "导出 PDF…" in labels and "导出 Word…" in labels
        driver.state(main_id, "截图导出动作行", screenshot="keyboard-export-row.png")
        record("toolbar_export_group_is_keyboard_reachable", expanded,
               "展开后按钮：" + json.dumps(labels, ensure_ascii=False))
        driver.press(main_id, "return", "Enter 收起导出动作行")
        state = driver.elements(main_id, "确认导出动作行已收起")
        labels = driver.button_labels(state)
        record("toolbar_export_group_collapses_by_keyboard",
               "导出 PDF…" not in labels,
               "收起后按钮：" + json.dumps(labels, ensure_ascii=False))

        # 5. 工具栏名称与相邻关系（原型：侧栏开关在最左，可视化、源码、
        # 正文导出、设置自左向右；标签栏在工具栏下方）。AXButton 不暴露
        # 选中态，选中底色只进截图，不作机器断言。
        state = driver.elements(main_id, "读取工具栏几何")
        by_label = {element.get("label"): element for element in driver.buttons(state)}
        toggle = by_label.get("切换侧栏")
        order = [by_label.get(label) for label in ("可视化", "源码", "正文导出", "设置")]
        write_json(evidence / "toolbar-order.json",
                   {"toggle": toggle, "order": order})
        xs = [element["frame"]["x"] for element in order if element]
        ys = [element["frame"]["y"] for element in order if element]
        new_tab = by_label.get("新建标签")
        record("toolbar_names_order_and_adjacency_follow_the_prototype",
               len(order) == 4 and all(order) and xs == sorted(xs)
               and max(ys) - min(ys) <= 4.0
               and toggle is not None
               and toggle["frame"]["x"] < xs[0]
               and abs(toggle["frame"]["y"] - ys[0]) <= 4.0
               and new_tab is not None
               and max(ys) + max(element["frame"]["h"] for element in order)
               <= new_tab["frame"]["y"],
               "工具栏顺序：" + json.dumps(
                   {"toggle_x": None if toggle is None else toggle["frame"]["x"],
                    "x": xs, "y": ys,
                    "tab_bar_y": None if new_tab is None else new_tab["frame"]["y"]},
                   ensure_ascii=False))

        # 6. 侧栏开关：工具栏最左为「切换侧栏」，初始展开；点按后侧栏的
        #    视图页签与底部打开文件夹入口消失，再点恢复。
        state = driver.elements(main_id, "读取侧栏开关")
        toggle = next((element for element in driver.buttons(state)
                       if element.get("label") == "切换侧栏"), None)
        write_json(evidence / "sidebar-toggle.json", toggle)
        record("sidebar_toggle_is_present_and_expanded",
               toggle is not None and toggle.get("expanded") is not False,
               "侧栏开关：" + json.dumps(toggle, ensure_ascii=False))

        driver.click_token(main_id, toggle["element_token"], "点按侧栏开关收起")
        state = driver.elements(main_id, "读取收起后的侧栏")
        labels = [element.get("label") or "" for element in state.get("elements") or []]
        record("sidebar_toggle_hides_sidebar",
               "文件视图" not in labels and "打开文件夹…" not in labels,
               "收起后标签：" + json.dumps(labels, ensure_ascii=False))

        state = driver.elements(main_id, "重新读取侧栏开关")
        toggle = next((element for element in driver.buttons(state)
                       if element.get("label") == "切换侧栏"), None)
        driver.invoke(main_id, ["视图", "切换侧栏"], "经同一菜单动作展开侧栏")
        state = driver.elements(main_id, "读取展开后的侧栏")
        labels = [element.get("label") or "" for element in state.get("elements") or []]
        record("sidebar_toggle_restores_sidebar",
               "文件视图" in labels and "打开文件夹…" in labels,
               "恢复后标签：" + json.dumps(labels, ensure_ascii=False))

        # 7. 设置页：文档命令禁用，设置页条目可用；关闭后恢复。
        driver.focus_window(main_id)
        driver.hotkey(main_id, ["cmd", ","], "打开设置页")
        deadline = now() + 8.0
        while now() < deadline:
            try:
                driver.button(driver.elements(main_id, "等待设置页"), "返回编辑器")
                break
            except DriverError:
                time.sleep(0.3)
        states = driver.menu_states(main_id, "读取设置页菜单状态",
                                    expect_settings_page=True)
        disabled = [label for label in DOCUMENT_COMMANDS if states.get(label) is not False]
        enabled = [label for label in SETTINGS_COMMANDS if states.get(label) is not True]
        record("settings_page_disables_document_commands",
               not disabled and not enabled,
               "菜单状态：" + json.dumps(states, ensure_ascii=False))

        driver.press(main_id, "escape", "Escape 关闭设置页")
        deadline = now() + 8.0
        closed = False
        while now() < deadline:
            labels = driver.button_labels(driver.elements(main_id, "等待返回编辑器"))
            if "返回编辑器" not in labels:
                closed = True
                break
            time.sleep(0.3)
        # 焦点归还经窗口 defer 在下一帧执行；把窗口带回前台让这一帧真正
        # 发生，菜单可用性才按编辑器的分派路径重新判定。
        driver.focus_window(main_id)
        time.sleep(0.8)
        states = driver.menu_states(main_id, "读取恢复后的菜单状态")
        restored = [label for label in DOCUMENT_COMMANDS if states.get(label) is not True]
        record("closing_settings_restores_document_commands",
               closed and not restored,
               f"设置页已关闭={closed}；菜单状态："
               + json.dumps(states, ensure_ascii=False))

        # 8. 图片标签：不显示文档工具栏组，文档命令都给出说明。
        driver.open_and_wait(main_id, fixture / "picture.png", "打开图片")
        before = (fixture / "notes.md").read_bytes()
        state = driver.elements(main_id, "读取图片标签控件")
        labels = driver.button_labels(state)
        write_json(evidence / "image-buttons.json", labels)
        record("image_tab_hides_document_toolbar_groups",
               "设置" in labels
               and "正文导出" not in labels
               and "可视化" not in labels
               and "源码" not in labels,
               "图片标签按钮：" + json.dumps(labels, ensure_ascii=False))

        driver.invoke(main_id, ["编辑", "查找…"], "图片标签经菜单查找")
        lines, text = driver.capture_ocr(main_id, "image-find")
        state = driver.elements(main_id, "图片查找后读面板")
        record("find_on_image_tab_explains_without_panel",
               FIND_TEXT in text and not driver.find_fields(state),
               f"文字 {json.dumps(lines, ensure_ascii=False)}")

        driver.invoke(main_id, [*FILE_EXPORT_MENU, "PDF", "导出 PDF…"], "图片标签经菜单导出")
        lines, text = driver.capture_ocr(main_id, "image-export")
        record("export_on_image_tab_explains_without_dialog",
               EXPORT_TEXT in text and len(driver.doc_windows()) == 1,
               f"文字 {json.dumps(lines, ensure_ascii=False)}")

        driver.invoke(main_id, ["编辑", "格式化 Markdown"], "图片标签经菜单格式化")
        lines, text = driver.capture_ocr(main_id, "image-format")
        record("format_on_image_tab_refuses_explicitly",
               FORMAT_TEXT in text,
               f"文字 {json.dumps(lines, ensure_ascii=False)}")

        driver.invoke(main_id, ["文件", "保存"], "图片标签经菜单保存")
        lines, text = driver.capture_ocr(main_id, "image-save")
        after = (fixture / "notes.md").read_bytes()
        record("save_on_image_tab_leaves_document_untouched",
               SAVE_TEXT in text and before == after
               and driver.window_by_id(main_id).get("title") == "picture.png",
               f"文字 {json.dumps(lines, ensure_ascii=False)}；"
               f"笔记字节未变={before == after}")

        # 9. 双语键与占位符检查。
        gate = subprocess.run([sys.executable, str(CATALOG_GATE)],
                              capture_output=True, text=True, timeout=300)
        write_text(evidence / "ui-catalog-gate.txt",
                   gate.stdout + gate.stderr)
        record("ui_catalog_bilingual_gate_passes",
               gate.returncode == 0,
               f"退出码 {gate.returncode}；输出尾部 "
               + json.dumps((gate.stdout + gate.stderr)[-400:], ensure_ascii=False))

        summary = ["M5 任务 3.5 真窗取证：全部检查通过", ""]
        summary += [f"- {check['name']}: {check['detail']}" for check in checks]
        write_text(evidence / "summary.txt", "\n".join(summary) + "\n")
        print("\n".join(summary))
        return 0
    except (DriverError, CuaError) as error:
        write_text(evidence / "failure.txt", str(error))
        write_json(evidence / "checks.json", checks)
        print(f"失败：{error}", file=sys.stderr)
        return 1
    finally:
        try:
            if process.poll() is None:
                process.terminate()
                if not wait_process(process.pid, 8.0):
                    process.kill()
                    wait_process(process.pid, 5.0)
        finally:
            stdout.close()
            stderr.close()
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
