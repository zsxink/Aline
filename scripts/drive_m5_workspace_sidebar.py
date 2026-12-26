#!/usr/bin/env python3
"""M5 任务 5.2 真窗驱动：文件/大纲侧栏、拖宽、固定树头与底部打开文件夹。

在隔离 HOME 下启动一个真实窗口，逐项核对：

1. 空窗侧栏默认可见：文件/大纲两个视图页签、底部「打开文件夹…」与工具栏
   「切换侧栏」都在；没有工作区根时树里没有条目；
2. 无文档时切到大纲：显示「没有打开的文档」，不出现大纲条目；
3. 底部「打开文件夹…」经系统面板选择夹具根：树显示目录、Markdown、图片
   与大小写扩展名条目，目录排在文件之前；
4. 树头固定四项：新建文件、新建文件夹、刷新、批量展开/收起；四项在同一
   行且位于首条树行上方；树列表滚动后树头位置不变；
5. 批量展开/收起：按钮名称随当前状态翻转，展开后深层条目出现、收起后
   只剩顶层条目；
6. 键盘焦点可达：点击首条目录行取得焦点后 Shift+Tab 回到批量按钮，回车
   触发收起，证明四个树头操作在焦点链上；
7. 树打开与定位：点击树行打开文档并让该行 `aria_selected`；切换标签后
   树选中跟随活动标签；再次点击已打开文件的树行只定位原标签不重复打开；
8. 大纲：带标题文档显示标题条目，点击后正文导航日志出现 `m1-navigate`；
   无标题文档显示「当前文档没有标题」；
9. 图片标签的大纲显示「图片预览没有大纲」；
10. 拖动右缘 5px 手柄后侧栏宽度增加，树行宽度同步变化。

事实取自真实窗口的无障碍节点（角色、名称、选中态、几何帧）、截图文字
识别与进程 stderr 导航日志；动作只经过 cua-driver 与合成点击/滚轮。运行
产物写入 ``logs/validation/m5-application-shell/run-XXXX/``（不提交），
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
    PANEL_TITLES,
    matches_phrase,
    normalize_ocr,
    real_cua_socket,
    sha256,
    wait_process,
)
from drive_m5_shell_gating import Driver as ShellDriver  # noqa: E402
from drive_m5_shell_gating import compile_ocr  # noqa: E402
from drive_m5_tab_strip import compile_clicker, screen_click  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import (  # noqa: E402
    OK_BUTTON,
    Cua,
    DriverError as CuaError,
    find_path_field,
    wait_window,
    window_state,
    windows,
)
from validation_output import output_directory  # noqa: E402

SESSION = "m5sidebar"
SOCKET_ENV = "ALINE_CUA_SOCKET"
SCROLL_INJECTOR = Path(__file__).resolve().parent / "inject_scroll_wheel.swift"
BULK_FILES = 30
SIDEBAR_DEFAULT_WIDTH = 250.0
RESIZE_DELTA = 64.0


def now():
    return time.time()


def element_center(element):
    frame = element["frame"]
    return (frame["x"] + frame["w"] / 2.0, frame["y"] + frame["h"] / 2.0)


class Driver(ShellDriver):
    """在 shell 驱动之上增加树条目、视图页签与拖宽/滚轮能力。"""

    def __init__(self, evidence, ocr, clicker, wheel):
        super().__init__(evidence, ocr)
        self.clicker = clicker
        self.wheel = wheel
        self.wheel_serial = 0

    def tree_items(self, state):
        # accesskit 把 TreeItem 映为 macOS 的 AXRow（子角色 AXOutlineRow）；
        # 不同 cua-driver 版本也可能直接给 AXTreeItem，二者都接受。
        roles = ("AXTreeItem", "AXRow", "AXListItem")
        return [element for element in state.get("elements") or []
                if element.get("role") in roles]

    def tree_labels(self, state):
        return [element.get("label") or "" for element in self.tree_items(state)]

    def tree_item(self, state, label):
        for element in self.tree_items(state):
            if element.get("label") == label:
                return element
        raise DriverError(
            f"树里没有 {label!r}：{json.dumps(self.tree_labels(state), ensure_ascii=False)}")

    def find_label(self, state, label, role=None):
        # 纯几何元素（如 AXSplitter）只出现在 observations 里，没有元素令牌；
        # 查找时合并两类节点，点击仍走像素坐标。
        nodes = (list(state.get("elements") or [])
                 + list(state.get("observations") or []))
        for element in nodes:
            if element.get("label") != label:
                continue
            if role is not None and element.get("role") != role:
                continue
            return element
        labels = [element.get("label") or "" for element in nodes]
        raise DriverError(f"找不到 {label!r}（角色 {role}）："
                          + json.dumps(labels, ensure_ascii=False))

    def click_element(self, window_id, element, note, pixel=False):
        actions = element.get("actions") or []
        pressable = any("press" in (action or "").lower() for action in actions)
        if pressable and not pixel:
            self.click_token(window_id, element["element_token"], note)
        else:
            self.focus_window(window_id)
            x, y = element_center(element)
            screen_click(self.clicker, self.evidence, x, y, note)

    def click_label(self, window_id, label, note, role=None, pixel=False):
        state = self.elements(window_id, f"查找 {label}")
        self.click_element(window_id, self.find_label(state, label, role), note,
                           pixel=pixel)

    def ensure_tree_row_visible(self, window_id, label, attempts=12):
        """滚到目标行进入列表可视区；像素点击只对屏幕上可见的行有效。

        树行无障碍帧是屏幕坐标，长列表里首屏外的行帧会落到窗口下方，
        直接按帧点击会打到窗口外。可视上界取固定树头下方，下界取底部
        「打开文件夹…」按钮上方。
        """
        for _ in range(attempts):
            state = self.elements(window_id, f"确认树行 {label} 可见")
            row = self.tree_item(state, label)
            # 文件树有固定操作行，大纲则从视图切换栏下方直接开始。
            outline = self.find_label(state, "大纲视图", "AXRadioButton")
            header = (outline if outline.get("selected") else
                      self.find_label(state, "刷新", "AXButton"))["frame"]
            top = header["y"] + header["h"]
            footer = self.find_label(state, "打开文件夹…", "AXButton")["frame"]
            # 底栏 30、按钮 24，按实际按钮高度扣除居中留白。
            bottom = footer["y"] - (30.0 - footer["h"]) / 2.0
            frame = row["frame"]
            if top <= frame["y"] and frame["y"] + frame["h"] <= bottom:
                return state
            anchor_y = (top + bottom) / 2.0
            # 向下滚 delta_y 为负，向上滚为正（与第 4 步的滚轮方向一致）。
            delta = -300.0 if frame["y"] + frame["h"] > bottom else 300.0
            self.scroll_at(window_id, frame["x"] + 20.0, anchor_y, 0, delta,
                           f"滚动列表露出 {label}")
        raise DriverError(f"滚动后仍看不到树行 {label!r}")

    def click_tree_item(self, window_id, label, note):
        """树行按像素点击：鼠标按下要经过真实命中测试才会转移焦点。"""
        state = self.ensure_tree_row_visible(window_id, label)
        self.click_element(window_id, self.tree_item(state, label), note, pixel=True)

    def press_shift_tab(self, window_id, note):
        # 组合键走 hotkey；press_key 只适合单键（与其余 M5 驱动一致）。
        self.cua.call("hotkey", {
            "pid": self.pid, "window_id": window_id, "session": SESSION,
            "keys": ["shift", "tab"],
            "delivery_mode": "foreground"}, note)
        time.sleep(0.4)

    def wait_labels(self, window_id, predicate, note, timeout=15.0):
        deadline = now() + timeout
        state = None
        labels = []
        while now() < deadline:
            state = self.elements(window_id, note)
            labels = [element.get("label") or ""
                      for element in state.get("elements") or []]
            if predicate(labels):
                return state
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：{json.dumps(labels, ensure_ascii=False)}")

    def wait_tree_labels(self, window_id, predicate, note, timeout=15.0):
        deadline = now() + timeout
        state = None
        labels = []
        while now() < deadline:
            state = self.elements(window_id, note)
            labels = self.tree_labels(state)
            if predicate(labels):
                return state
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：树条目 "
                          + json.dumps(labels, ensure_ascii=False))

    def wait_tree_item(self, window_id, label, note, timeout=15.0):
        deadline = now() + timeout
        state = None
        while now() < deadline:
            state = self.elements(window_id, note)
            if any(item.get("label") == label for item in self.tree_items(state)):
                return state
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：树里没有 {label!r}；现有 "
                          + json.dumps(self.tree_labels(state), ensure_ascii=False))

    def open_folder(self, window_id, folder):
        """点击底部「打开文件夹…」并在系统面板中选择目录；面板关闭后返回。"""
        before = {window["window_id"] for window in windows(self.cua, self.pid)}
        panel = None
        for attempt in range(4):
            main_space = self.window_by_id(window_id).get("current_space_id")
            self.focus_window(window_id)
            self.click_label(window_id, "打开文件夹…", "点击底部打开文件夹")
            try:
                found = wait_window(
                    self.cua, self.pid,
                    lambda window: window["window_id"] not in before
                    and (window.get("title") or "") in PANEL_TITLES, 8.0)
            except CuaError:
                found = None
                self.step("打开文件夹面板重试", {"attempt": attempt + 1})
            if found is not None:
                panel_space = found.get("current_space_id")
                if (panel_space is not None and main_space is not None
                        and panel_space != main_space):
                    self.step("文件夹面板落在别的空间", {
                        "attempt": attempt + 1,
                        "panel_window": found["window_id"],
                    })
                    self.cancel_panel(found["window_id"])
                    self.focus_window(window_id)
                else:
                    panel = found
                    break
            time.sleep(0.8)
        if panel is None:
            lines = self.capture_text(window_id, "folder-panel-missing")
            raise DriverError(
                "打开文件夹面板未出现；窗口文字："
                + json.dumps(lines, ensure_ascii=False))
        panel_id = panel["window_id"]
        self.cua.call("hotkey", {"pid": self.pid, "window_id": panel_id,
                                 "keys": ["cmd", "shift", "g"],
                                 "delivery_mode": "foreground"}, "前往文件夹")
        time.sleep(1.0)
        found = find_path_field(self.cua, self.pid, [panel_id])
        if found is None:
            deadline = now() + 8.0
            while now() < deadline and found is None:
                candidates = [window["window_id"] for window in windows(self.cua, self.pid)
                              if window["window_id"] not in before
                              and window["window_id"] not in (panel_id, window_id)]
                found = find_path_field(self.cua, self.pid, candidates)
                if found is None:
                    time.sleep(0.3)
        if found is None:
            raise DriverError("未找到前往文件夹的路径输入框")
        field_window_id, state, field = found
        self.cua.call("set_value", {
            "pid": self.pid, "window_id": field_window_id, "session": SESSION,
            "element_token": f"{state['snapshot_id']}:{field.group(1)}",
            "value": str(folder)}, "写入工作区根路径")
        time.sleep(0.4)
        deadline = now() + 14.0
        while now() < deadline:
            state = window_state(self.cua, self.pid, panel_id, "读取面板与路径框")
            if "GoToWindow" not in (state.get("tree_markdown") or ""):
                break
            sheet = self.focused_window(panel_id)
            if sheet is None:
                time.sleep(0.4)
                continue
            self.cua.call("press_key", {
                "pid": self.pid, "window_id": sheet, "session": SESSION,
                "key": "return", "delivery_mode": "foreground"},
                "向前往文件夹弹层回车确认")
            time.sleep(1.2)
        time.sleep(0.6)
        for attempt in range(3):
            deadline = now() + 8.0
            ok = None
            while now() < deadline:
                state = window_state(self.cua, self.pid, panel_id, "等待面板就绪")
                for line in (state.get("tree_markdown") or "").splitlines():
                    if "[id=OKButton" in line and "enabled=false" not in line:
                        match = OK_BUTTON.search(line)
                        if match:
                            ok = (state["snapshot_id"], match.group(1))
                            break
                if ok:
                    break
                time.sleep(0.4)
            if ok:
                self.cua.call("click", {
                    "pid": self.pid, "window_id": panel_id, "session": SESSION,
                    "element_token": f"{ok[0]}:{ok[1]}",
                    "delivery_mode": "foreground"}, "点击打开工作区")
            else:
                self.cua.call("press_key", {"pid": self.pid, "window_id": panel_id,
                                            "session": SESSION, "key": "return",
                                            "delivery_mode": "foreground"},
                              "回车打开工作区")
            deadline = now() + 6.0
            while now() < deadline:
                if not any(window["window_id"] == panel_id
                           and window.get("is_on_screen")
                           for window in windows(self.cua, self.pid)):
                    return
                time.sleep(0.3)
            self.step("打开工作区确认重试", {"attempt": attempt + 1})
        raise DriverError("打开文件夹面板未关闭")

    def scroll_at(self, window_id, screen_x, screen_y, delta_x, delta_y, note):
        self.wheel_serial += 1
        result = subprocess.run(
            [str(self.wheel), str(round(screen_x, 1)), str(round(screen_y, 1)),
             str(delta_x), str(delta_y)],
            capture_output=True, text=True, timeout=30)
        write_json(self.evidence / f"wheel-{self.wheel_serial:02d}.json", {
            "note": note,
            "screen_point": [round(screen_x, 1), round(screen_y, 1)],
            "delta": [delta_x, delta_y],
            "exit_code": result.returncode,
        })
        if result.returncode:
            raise DriverError(f"滚轮注入失败：{result.stderr[-400:]}")
        time.sleep(0.8)

    def drag_resize_handle(self, window_id, state, note):
        """从侧栏右缘手柄向右拖动。

        drag 的坐标空间是窗口截图像素，而 AX 帧是屏幕点；每轮用刚截下的
        窗口图宽度除以窗口点宽度得到本轮的像素缩放，不能拿 Retina 的
        backing scale 代替（截图会被 max_image_dimension 缩小）。
        """
        window = self.window_by_id(window_id)
        bounds = window["bounds"]
        splitter = self.find_label(state, "调整侧栏宽度")
        x, y = element_center(splitter)
        local_x = x - bounds["x"]
        local_y = y - bounds["y"]
        self.focus_window(window_id)
        attempts = []
        for mode in ("foreground", "background"):
            # 拖拽要求先在同一会话里读过该窗口的截图。
            screenshot = self.evidence / f"resize-before-{mode}.png"
            self.cua.call("get_window_state", {
                "pid": self.pid, "window_id": window_id, "session": SESSION,
                "include_accessibility_tree": False,
                "include_screenshot": True,
                "screenshot_out_file": str(screenshot),
            }, "拖拽前建立截图上下文")
            from PIL import Image
            with Image.open(screenshot) as image:
                scale = image.width / float(bounds["width"])
            from_x = local_x * scale
            from_y = local_y * scale
            to_x = (local_x + RESIZE_DELTA) * scale
            to_y = local_y * scale
            self.cua.call("drag", {
                "pid": self.pid, "window_id": window_id, "session": SESSION,
                "from_x": from_x, "from_y": from_y,
                "to_x": to_x, "to_y": to_y,
                "duration_ms": 900, "delivery_mode": mode,
            }, f"{note}（{mode}）")
            time.sleep(0.8)
            after = self.elements(window_id, f"读取拖宽结果（{mode}）")
            row = next((item for item in self.tree_items(after)
                        if item.get("label") == "docs"), None)
            width = None if row is None else row["frame"]["w"]
            attempts.append({"mode": mode, "row_width": width,
                             "from": [from_x, from_y], "to": [to_x, to_y],
                             "scale": scale})
            if width is not None and width > SIDEBAR_DEFAULT_WIDTH + RESIZE_DELTA / 2.0:
                write_json(self.evidence / "resize-attempts.json", attempts)
                return after
        write_json(self.evidence / "resize-attempts.json", attempts)
        raise DriverError("拖宽未生效：" + json.dumps(attempts, ensure_ascii=False))


def fixture_files(directory):
    from PIL import Image

    root = directory / "workspace"
    (root / "docs" / "nested").mkdir(parents=True)
    (root / "empty").mkdir()
    (root / "docs" / "guide.md").write_text(
        "# 指南\n\n正文第一段。\n\n## 小节\n\n更多内容。\n", encoding="utf-8")
    (root / "docs" / "nested" / "deep.md").write_text("# 深层\n", encoding="utf-8")
    (root / "notes.md").write_text(
        "# 笔记\n\n开头段落。\n\n## 第二节\n\n结尾段落。\n", encoding="utf-8")
    (root / "plain.md").write_text("没有标题的正文。\n", encoding="utf-8")
    (root / "UPPER.MD").write_text("# 大写扩展名\n", encoding="utf-8")
    for index in range(BULK_FILES):
        (root / f"bulk-{index:02d}.md").write_text(
            f"# 批量 {index:02d}\n", encoding="utf-8")
    Image.new("RGB", (96, 64), (70, 130, 180)).save(
        root / "picture.png", format="PNG")
    return root


def compile_scroll_injector(directory):
    binary = directory / "inject_scroll_wheel"
    result = subprocess.run(
        ["swiftc", str(SCROLL_INJECTOR), "-o", str(binary)],
        capture_output=True, text=True, timeout=120)
    if result.returncode:
        raise DriverError(f"编译滚轮注入器失败：{result.stderr[:400]}")
    return binary


def stderr_text(evidence):
    path = evidence / "app.stderr.log"
    return path.read_text(encoding="utf-8", errors="replace") if path.exists() else ""


def main():
    evidence = output_directory(CHECK_NAME)
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5-sidebar-bin-"))
    # 单实例套接字位于 HOME/Library/Application Support；macOS sun_path 上限
    # 100 字节，/var/folders 下的临时 HOME 会超过，必须放短路径 /tmp。
    # 主题安装逐段拒绝符号链接，隔离 HOME 使用真实目录。
    home = Path(tempfile.mkdtemp(prefix="aline-m5-sidebar-home-", dir="/tmp")).resolve()
    (home / "Library" / "Application Support").mkdir(parents=True, exist_ok=True)
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-sidebar-fixture-"))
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

        # 1. 空窗侧栏默认状态。
        try:
            state = driver.wait_buttons(
                main_id, ["切换侧栏", "打开文件夹…"], timeout=15.0)
        except DriverError as error:
            record("empty_window_sidebar_defaults", False, str(error))
        labels = [element.get("label") or ""
                  for element in state.get("elements") or []]
        write_json(evidence / "empty-sidebar.json", state.get("elements"))
        lines, text = driver.capture_ocr(main_id, "sidebar-no-root")
        record("empty_window_sidebar_defaults",
               "文件视图" in labels and "大纲视图" in labels
               and "切换侧栏" in labels and "打开文件夹…" in labels
               and not driver.tree_items(state)
               and normalize_ocr("未打开文件夹") in text,
               "控件：" + json.dumps(labels, ensure_ascii=False)
               + "；文字：" + json.dumps(lines, ensure_ascii=False))

        # 2. 无文档的大纲状态。
        driver.click_label(main_id, "大纲视图", "切换到大纲视图")
        state = driver.elements(main_id, "读取无文档大纲")
        lines, text = driver.capture_ocr(main_id, "outline-no-document")
        record("empty_outline_reports_no_document",
               not driver.tree_items(state)
               and matches_phrase(text, "没有打开的文档"),
               "文字：" + json.dumps(lines, ensure_ascii=False))
        driver.click_label(main_id, "文件视图", "切回文件视图")

        # 3. 底部按钮打开工作区。
        driver.open_folder(main_id, workspace_root)
        required = ("docs", "empty", "notes.md", "plain.md", "UPPER.MD", "picture.png")
        state = driver.wait_tree_labels(
            main_id, lambda values: all(label in values for label in required),
            "等待工作区树出现", timeout=20.0)
        labels = driver.tree_labels(state)
        write_json(evidence / "tree-after-open.json", labels)
        record("open_folder_footer_loads_tree",
               all(label in labels for label in
                   ("docs", "empty", "notes.md", "plain.md", "UPPER.MD", "picture.png"))
               and labels.index("docs") < labels.index("notes.md")
               and labels.index("empty") < labels.index("notes.md"),
               "树条目：" + json.dumps(labels, ensure_ascii=False))

        # 4. 固定树头四项与滚动后的固定位置。树头操作只在指针进入文件区
        #    或键盘焦点进入时可见可点，先用真实鼠标移动显形。
        state = driver.elements(main_id, "读取树行以确定悬停点")
        first_row = driver.tree_item(state, "docs")
        driver.scroll_at(
            main_id,
            first_row["frame"]["x"] + 20.0,
            first_row["frame"]["y"] + 12.0,
            0, 0, "悬停文件区以显形树头")
        state = driver.elements(main_id, "读取树头四项")
        header_labels = ("新建文件", "新建文件夹", "刷新", "展开所有子文件夹")
        buttons = [driver.find_label(state, label, "AXButton")
                   for label in header_labels]
        write_json(evidence / "tree-header.json", buttons)
        rows = driver.tree_items(state)
        ys = [element["frame"]["y"] for element in buttons]
        xs = [element["frame"]["x"] for element in buttons]
        record("tree_header_four_actions_are_fixed_above_the_tree",
               len(buttons) == 4
               and all(abs(y - ys[0]) < 1.0 for y in ys)
               and xs == sorted(xs)
               and max(frame["y"] for frame in (button["frame"] for button in buttons))
               + max(button["frame"]["h"] for button in buttons)
               <= first_row["frame"]["y"],
               "树头：" + json.dumps(
                   [{"label": button.get("label"), "frame": button["frame"]}
                    for button in buttons], ensure_ascii=False)
               + "；首行 y=" + str(first_row["frame"]["y"])
               + "；总行数=" + str(len(rows)))

        anchor_x = first_row["frame"]["x"] + 20.0
        anchor_y = first_row["frame"]["y"] + 12.0
        driver.focus_window(main_id)
        driver.scroll_at(main_id, anchor_x, anchor_y, 0, -480, "在树列表内向下滚动")
        state = driver.elements(main_id, "读取滚动后的树头")
        scrolled_buttons = [driver.find_label(state, label, "AXButton")
                            for label in header_labels]
        scrolled_rows = driver.tree_items(state)
        scrolled_ys = [element["frame"]["y"] for element in scrolled_buttons]
        record("tree_header_stays_fixed_while_tree_scrolls",
               all(abs(before - after) < 1.0
                   for before, after in zip(ys, scrolled_ys))
               and any(abs(before["frame"]["y"] - after["frame"]["y"]) > 1.0
                       for before, after in zip(rows, scrolled_rows)),
               "滚动前树头 y=" + json.dumps(ys)
               + "；滚动后 y=" + json.dumps(scrolled_ys))

        # 5. 批量展开/收起：名称翻转，深层条目出现/消失。
        state = driver.elements(main_id, "读取批量按钮")
        driver.click_label(main_id, "展开所有子文件夹", "点按批量展开")
        state = driver.wait_tree_labels(
            main_id, lambda values: "guide.md" in values and "deep.md" in values,
            "等待批量展开完成", timeout=15.0)
        expanded_labels = driver.tree_labels(state)
        # 翻转的是树头按钮文案，不在树行列表里；分别读取按钮与行。
        expanded_buttons = driver.button_labels(state)
        driver.click_label(main_id, "收起所有子文件夹", "点按批量收起")
        state = driver.wait_tree_labels(
            main_id, lambda values: "guide.md" not in values and "deep.md" not in values,
            "等待批量收起完成")
        collapsed_buttons = driver.button_labels(state)
        record("batch_expand_and_collapse_flip_and_hide_rows",
               "收起所有子文件夹" in expanded_buttons
               and "guide.md" in expanded_labels and "deep.md" in expanded_labels
               and "展开所有子文件夹" in collapsed_buttons,
               "展开后条目数=" + str(len(expanded_labels))
               + "；展开后按钮=" + json.dumps(expanded_buttons, ensure_ascii=False)
               + "；收起后按钮=" + json.dumps(collapsed_buttons, ensure_ascii=False)
               + "；收起后条目：" + json.dumps(driver.tree_labels(state),
                                              ensure_ascii=False))

        # 6. 键盘焦点可达：点击 docs 行后 Shift+Tab 回到批量按钮并回车收起。
        #    第 4 步为了验证树头固定把列表滚下去了，docs 行已在视口上方
        #    （帧 y 为负），像素点击前先滚回树顶。
        driver.scroll_at(main_id, anchor_x, anchor_y, 0, 480, "滚回树顶")
        driver.click_tree_item(main_id, "docs", "点击 docs 行展开并取得焦点")
        driver.state(main_id, "截取点击 docs 后的焦点", screenshot="focus-after-docs.png")
        driver.wait_tree_labels(main_id,
                                lambda values: "guide.md" in values,
                                "等待 docs 展开")
        driver.press_shift_tab(main_id, "Shift+Tab 回到树头批量按钮")
        driver.state(main_id, "截取 Shift+Tab 后的焦点", screenshot="focus-after-shift-tab.png")
        driver.press(main_id, "return", "回车触发批量收起")
        driver.state(main_id, "截取回车后的界面", screenshot="focus-after-return.png")
        state = driver.wait_tree_labels(
            main_id, lambda values: "guide.md" not in values,
            "等待键盘批量收起生效")
        record("tree_header_actions_are_keyboard_reachable",
               "guide.md" not in driver.tree_labels(state),
               "键盘收起后条目：" + json.dumps(driver.tree_labels(state),
                                             ensure_ascii=False))

        # 7. 树打开/定位与活动标签选中。
        driver.click_tree_item(main_id, "notes.md", "点击树行打开 notes.md")
        driver.wait_title(main_id, "notes.md", "等待 notes.md 打开")
        state = driver.elements(main_id, "读取打开后的树选中")
        notes_row = driver.tree_item(state, "notes.md")
        tabs = driver.tab_labels(state)
        record("tree_open_marks_row_and_opens_tab",
               notes_row.get("selected") is True
               and len(tabs) == 1 and tabs[0].startswith("notes.md — "),
               "notes 行选中=" + str(notes_row.get("selected"))
               + "；标签：" + json.dumps(tabs, ensure_ascii=False))

        driver.click_tree_item(main_id, "docs", "展开 docs")
        driver.wait_tree_labels(main_id, lambda values: "guide.md" in values,
                                "等待 docs 展开以打开 guide")
        driver.click_tree_item(main_id, "guide.md", "点击树行打开 guide.md")
        driver.wait_title(main_id, "guide.md", "等待 guide.md 打开")
        state = driver.elements(main_id, "读取双标签选中")
        guide_row = driver.tree_item(state, "guide.md")
        notes_row = driver.tree_item(state, "notes.md")
        tabs = driver.tab_labels(state)
        record("tree_selection_follows_new_active_document",
               guide_row.get("selected") is True and notes_row.get("selected") is not True
               and len(tabs) == 2,
               "guide 选中=" + str(guide_row.get("selected"))
               + "；notes 选中=" + str(notes_row.get("selected"))
               + "；标签：" + json.dumps(tabs, ensure_ascii=False))

        state = driver.elements(main_id, "读取标签")
        tab = next(element for element in state.get("elements") or []
                   if element.get("role") == "AXRadioButton"
                   and (element.get("label") or "").startswith("notes.md — "))
        driver.click_element(main_id, tab, "点击 notes.md 标签")
        driver.wait_title(main_id, "notes.md", "等待切回 notes.md")
        state = driver.elements(main_id, "读取切回后的树选中")
        record("tree_selection_follows_active_tab",
               driver.tree_item(state, "notes.md").get("selected") is True
               and driver.tree_item(state, "guide.md").get("selected") is not True,
               "树选中 notes="
               + str(driver.tree_item(state, "notes.md").get("selected"))
               + "，guide="
               + str(driver.tree_item(state, "guide.md").get("selected")))

        tabs_before = len(driver.tab_labels(state))
        driver.click_tree_item(main_id, "notes.md", "再次点击 notes.md 树行")
        time.sleep(0.8)
        state = driver.elements(main_id, "确认未重复打开")
        record("tree_click_locates_existing_tab",
               len(driver.tab_labels(state)) == tabs_before
               and "notes.md" in (driver.window_by_id(main_id).get("title") or ""),
               "标签数=" + str(len(driver.tab_labels(state)))
               + "；标题=" + str(driver.window_by_id(main_id).get("title")))

        # 8. 大纲：标题条目与点击导航。
        driver.click_label(main_id, "大纲视图", "切换到大纲视图")
        state = driver.wait_tree_labels(
            main_id, lambda values: "笔记" in values and "第二节" in values,
            "等待大纲条目")
        outline_rows = driver.tree_items(state)
        write_json(evidence / "outline-rows.json", outline_rows)
        before_log = stderr_text(evidence)
        driver.click_tree_item(main_id, "第二节", "点击大纲第二节")
        time.sleep(1.0)
        after_log = stderr_text(evidence)
        new_lines = after_log[len(before_log):]
        write_text(evidence / "outline-navigation.log", new_lines)
        driver.state(main_id, "截取大纲跳转", screenshot="outline-navigate.png")
        record("outline_click_navigates_with_source_offset",
               len(outline_rows) >= 2
               and any("m1-navigate source=" in line for line in new_lines.splitlines()),
               "大纲条目：" + json.dumps(
                   [element.get("label") for element in outline_rows],
                   ensure_ascii=False)
               + "；导航日志：" + json.dumps(new_lines, ensure_ascii=False))

        # 9. 无标题文档的大纲状态。
        driver.click_label(main_id, "文件视图", "切回文件视图")
        driver.click_tree_item(main_id, "plain.md", "点击树行打开 plain.md")
        driver.wait_title(main_id, "plain.md", "等待 plain.md 打开")
        driver.click_label(main_id, "大纲视图", "无标题文档切到大纲")
        state = driver.elements(main_id, "读取无标题大纲")
        lines, text = driver.capture_ocr(main_id, "outline-no-headings")
        record("outline_reports_document_without_headings",
               not driver.tree_items(state)
               and "当前文档没有标题" in text.replace(" ", ""),
               "文字：" + json.dumps(lines, ensure_ascii=False))

        # 10. 图片标签的大纲状态。
        driver.click_label(main_id, "文件视图", "切回文件视图")
        driver.click_tree_item(main_id, "picture.png", "点击树行打开图片")
        driver.wait_title(main_id, "picture.png", "等待图片标签打开")
        driver.click_label(main_id, "大纲视图", "图片标签切到大纲")
        state = driver.elements(main_id, "读取图片大纲")
        lines, text = driver.capture_ocr(main_id, "outline-image")
        record("outline_reports_image_preview",
               not driver.tree_items(state)
               and "图片预览没有大纲" in text.replace(" ", ""),
               "文字：" + json.dumps(lines, ensure_ascii=False))

        # 11. 拖宽。
        driver.click_label(main_id, "文件视图", "切回文件视图")
        state = driver.elements(main_id, "读取拖宽前树行宽度")
        before_row = driver.tree_item(state, "docs")
        before_width = before_row["frame"]["w"]
        state = driver.drag_resize_handle(main_id, state, "拖动侧栏右缘")
        after_row = driver.tree_item(state, "docs")
        after_width = after_row["frame"]["w"]
        write_json(evidence / "resize.json", {
            "before": before_width, "after": after_width,
            "delta": after_width - before_width,
        })
        record("sidebar_resize_drag_changes_width",
               after_width >= before_width + RESIZE_DELTA / 2.0,
               f"树行宽度 {before_width} → {after_width}")

        summary = ["M5 任务 5.2 真窗取证：全部检查通过", ""]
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
