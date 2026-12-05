#!/usr/bin/env python3
"""M5 任务 6.4 真窗驱动：拖动与键盘「移动到…」入口。

在隔离 HOME 下启动真实窗口，打开一个临时工作区，对同一夹具分别走：

1. 拖动目录到有效目标：悬停时目标行出现 2px 外框（颜色以外的可放置提示），
   确认弹窗显示相对引用影响文案，成功后目录树与文件身份原样迁移；
2. Escape：确认弹窗按 Escape 关闭且不移动；随后再次拖动仍能弹出确认，
   证明 ``sidebar.path_prompt`` 已释放；
3. 取消：点「取消」不产生移动；
4. 无效目标：拖到自己所在目录，反馈「目标移动无效。」且不出现确认；
5. 重名：目标目录已有同名条目，预检反馈「同名条目已存在，未覆盖。」，
   源与既有目标字节/身份均不变；
6. 失败：目标父目录只读，确认后发布反馈「没有权限完成文件操作。」，
   源文件保持不变；
7. 键盘「移动到…」：Shift+F10 菜单进入系统目录面板（按钮文字「移动到…」），
   Escape 取消面板不移动；重新进入并选择 archive，确认弹窗与拖动入口一致，
   成功后磁盘结果与拖动入口逐字节一致（相同内容目录，身份各自保留）。

事实取自真实窗口的无障碍节点（树行、菜单、按钮、静态文案）、截图像素
（目标行边框厚度与灰度对比）与磁盘字节/文件身份（dev, ino）。动作只经过
cua-driver 与真实文件系统操作。运行产物写入
``logs/validation/m5-application-shell/run-XXXX/``（不提交），退出码 0 表示
全部可执行检查通过。
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from drive_m5_multiwindow import (  # noqa: E402
    CHECK_NAME,
    STARTUP_TIMEOUT,
    DriverError,
    real_cua_socket,
    sha256,
)
from drive_m5_move_publish import MoveDriver, snapshot  # noqa: E402
from drive_m5_single_instance import AppProcess, prepare_home  # noqa: E402
from drive_m5_shell_gating import compile_ocr  # noqa: E402
from drive_m5_tab_strip import compile_clicker  # noqa: E402
from drive_m5_workspace_sidebar import compile_scroll_injector  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

# 与父驱动共用 cua 会话标签，避免同一窗口的快照在不同会话间失效。
SESSION = "m5files"
SOCKET_ENV = "ALINE_CUA_SOCKET"
PATH_FIELD = re.compile(r'\[(\d+)\]\s+AXTextField[^\n]*\[id=PathTextField(?:\s|\])')
OK_BUTTON = re.compile(r'\[(\d+)\]\s+AXButton[^\n]*\[id=OKButton(?:\s|\])')

# 悬停边框判定：accent 蓝 (0, 98, 217) 在纯白底上的像素条件。
ACCENT_ROW_FRACTION = 0.75
ACCENT_MIN_CHANNEL = 160
ACCENT_MIN_BLUE_MINUS_RED = 50
ACCENT_MIN_BLUE_MINUS_GREEN = 25


def now():
    return time.time()


def raw_cua_call(evidence, tool, args, note, name):
    """独立进程的 cua 调用；供拖动线程使用，避免与主线程共享序号。"""
    argv = ["cua-driver", "call"]
    socket = os.environ.get(SOCKET_ENV)
    if socket:
        argv += ["--socket", socket]
    argv += [tool, json.dumps(args)]
    result = subprocess.run(argv, capture_output=True, text=True, timeout=120)
    text = (result.stdout or "") + (result.stderr or "")
    write_text(evidence / "calls" / f"drag-{name}.txt",
               f"# {note}\n# args: {json.dumps(args, ensure_ascii=False)}\n{text}")
    if result.returncode != 0:
        raise DriverError(f"拖动线程 cua-driver {tool} 失败：{text[:400]}")
    return text


def node_labels(state):
    """无障碍节点与观测节点里的全部文字。"""
    nodes = list(state.get("elements") or []) + list(state.get("observations") or [])
    return [element.get("label") or "" for element in nodes]


def state_text(state):
    return "\n".join(node_labels(state))


def wait_text(driver, window_id, phrase, note, timeout=12.0):
    """等待窗口里出现包含 phrase 的无障碍文字，返回（状态, 命中文本）。"""
    deadline = now() + timeout
    state = None
    for _ in range(int(timeout / 0.25) + 1):
        state = driver.elements(window_id, note)
        for label in node_labels(state):
            if phrase in label:
                return state, label
        if now() >= deadline:
            break
        time.sleep(0.25)
    raise DriverError(f"{note} 超时：没有出现「{phrase}」；现有文字 "
                      + json.dumps([label for label in node_labels(state) if label],
                                   ensure_ascii=False)[:1200])


def tree_file_map(root):
    """目录下全部文件的相对路径 → 字节哈希/大小/身份，用于移动前后对照。"""
    mapping = {}
    for directory, _, filenames in os.walk(root):
        base = Path(directory)
        for name in filenames:
            path = base / name
            mapping[str(path.relative_to(root))] = snapshot(path)
    return mapping


def subtree_bytes(root):
    """目录下全部文件的相对路径 → (字节哈希, 大小)，用于两入口结果比较。"""
    return {name: (fact["bytes_sha256"], fact["size"])
            for name, fact in tree_file_map(root).items()}


class MoveEntryDriver(MoveDriver):
    """在移动发布驱动上增加拖动入口、键盘菜单与目录面板选择。"""

    def scale_for(self, window_id, name):
        window = self.window_by_id(window_id)
        bounds = window["bounds"]
        shot = self.evidence / f"{name}-scale.png"
        self.cua.call("get_window_state", {
            "pid": self.pid, "window_id": window_id, "session": SESSION,
            "include_accessibility_tree": False,
            "include_screenshot": True,
            "screenshot_out_file": str(shot),
        }, f"{name}：建立截图比例")
        from PIL import Image
        with Image.open(shot) as image:
            return image.width / float(bounds["width"]), bounds

    def drag_points(self, window_id, source_label, target_label):
        state = self.elements(window_id, "读取拖拽两端树行")
        source = self.tree_item(state, source_label)
        target = self.tree_item(state, target_label)
        scale, bounds = self.scale_for(window_id, "drag")
        source_x = source["frame"]["x"] + source["frame"]["w"] / 2.0
        source_y = source["frame"]["y"] + source["frame"]["h"] / 2.0
        target_x = target["frame"]["x"] + target["frame"]["w"] / 2.0
        target_y = target["frame"]["y"] + target["frame"]["h"] / 2.0
        args = {
            "pid": self.pid, "window_id": window_id, "session": SESSION,
            "from_x": (source_x - bounds["x"]) * scale,
            "from_y": (source_y - bounds["y"]) * scale,
            "to_x": (target_x - bounds["x"]) * scale,
            "to_y": (target_y - bounds["y"]) * scale,
            "delivery_mode": "foreground",
        }
        return args, target["frame"], bounds, scale

    def drag_row(self, window_id, source_label, target_label, note):
        args, _, _, _ = self.drag_points(window_id, source_label, target_label)
        args["duration_ms"] = 1500
        args["steps"] = 30
        self.cua.call("drag", args, note)
        time.sleep(1.2)

    def drag_with_hover_capture(self, window_id, source_label, target_label,
                                note, duration_ms=9000):
        """长时拖动并在途中截图，返回（拖动线程, 截图列表, 目标行几何）。"""
        args, target_frame, bounds, scale = self.drag_points(
            window_id, source_label, target_label)
        args["duration_ms"] = duration_ms
        args["steps"] = max(120, duration_ms // 60)
        result = {}
        evidence = self.evidence

        def do_drag():
            try:
                result["out"] = raw_cua_call(
                    evidence, "drag", args, note, "hover")
            except Exception as error:  # noqa: BLE001
                result["error"] = repr(error)

        thread = threading.Thread(target=do_drag)
        thread.start()
        shots = []
        # 指针按线性路径移动；在后半段连续取样，确保落在目标行上方。
        for index, delay in enumerate((4.5, 2.0, 1.5, 0.8)):
            time.sleep(delay)
            shot = evidence / f"drag-hover-{index}.png"
            try:
                self.cua.call("get_window_state", {
                    "pid": self.pid, "window_id": window_id, "session": SESSION,
                    "include_accessibility_tree": False,
                    "include_screenshot": True,
                    "screenshot_out_file": str(shot),
                }, f"拖动中截图 {index}")
                shots.append(shot)
            except DriverError:
                pass
        thread.join(timeout=30.0)
        if "error" in result:
            raise DriverError(f"{note}：拖动失败 {result['error']}")
        return result.get("out", ""), shots, target_frame, bounds, scale

    def border_metrics(self, shot, target_frame, bounds, scale):
        """测量目标行边框：accent 行数与灰度对比度。"""
        from PIL import Image
        with Image.open(shot) as image:
            pixels = image.convert("RGB")
            width, height = pixels.size
            left = max(0, int((target_frame["x"] - bounds["x"]) * scale) - 2)
            right = min(width, int((target_frame["x"] + target_frame["w"]
                                    - bounds["x"]) * scale) + 2)
            top = max(0, int((target_frame["y"] - bounds["y"]) * scale) - 2)
            bottom = min(height, int((target_frame["y"] + target_frame["h"]
                                      - bounds["y"]) * scale) + 3)
            accent_rows = []
            for y in range(top, bottom):
                hits = 0
                total = 0
                for x in range(left + 2, max(left + 3, right - 2)):
                    red, green, blue = pixels.getpixel((x, y))
                    total += 1
                    if (blue >= ACCENT_MIN_CHANNEL
                            and blue - red >= ACCENT_MIN_BLUE_MINUS_RED
                            and blue - green >= ACCENT_MIN_BLUE_MINUS_GREEN):
                        hits += 1
                if total and hits / total >= ACCENT_ROW_FRACTION:
                    accent_rows.append(y)
            interior_y = min(bottom - 1, max(top, top + (bottom - top) // 2))
            interior = [pixels.getpixel((x, interior_y))
                        for x in range(left + 4, max(left + 5, right - 4))]
            background_luma = sum(0.2126 * r + 0.7152 * g + 0.0722 * b
                                  for r, g, b in interior) / max(len(interior), 1)
            border_luma = 0.0
            if accent_rows:
                # 第一个命中行可能是抗锯齿边缘；取整段边框里最深的行做对比。
                row_lumas = []
                for y in accent_rows:
                    row = [pixels.getpixel((x, y))
                           for x in range(left + 4, max(left + 5, right - 4))]
                    row_lumas.append(sum(0.2126 * r + 0.7152 * g + 0.0722 * b
                                         for r, g, b in row) / max(len(row), 1))
                border_luma = min(row_lumas)
            return {
                "accent_rows": len(accent_rows),
                "accent_y": accent_rows,
                "border_luma": round(border_luma, 1),
                "background_luma": round(background_luma, 1),
                "gray_contrast": round(abs(background_luma - border_luma), 1),
            }

    def save_border_crops(self, shot, target_frame, bounds, scale, name):
        """保存目标行原始与灰度裁剪，作为颜色以外的边框证据。"""
        from PIL import Image
        with Image.open(shot) as image:
            left = max(0, int((target_frame["x"] - bounds["x"]) * scale) - 2)
            right = min(image.width, int((target_frame["x"] + target_frame["w"]
                                          - bounds["x"]) * scale) + 2)
            top = max(0, int((target_frame["y"] - bounds["y"]) * scale) - 4)
            bottom = min(image.height, int((target_frame["y"] + target_frame["h"]
                                            - bounds["y"]) * scale) + 5)
            crop = image.crop((left, top, right, bottom))
            crop.save(self.evidence / f"{name}.png")
            crop.convert("L").save(self.evidence / f"{name}-gray.png")

    def wait_prompt_detail(self, window_id, note, timeout=15.0):
        """等待移动确认，并返回（按钮列表, 详情文本）。"""
        deadline = now() + timeout
        labels = []
        detail = ""
        while now() < deadline:
            state = self.elements(window_id, note)
            labels = self.button_labels(state)
            for label in node_labels(state):
                if "移动会影响" in label:
                    detail = label
            if "取消" in labels and "移动" in labels and detail:
                return labels, detail
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：没有移动确认；按钮 {labels!r}，详情 {detail!r}")

    def click_cancel(self, window_id, note):
        self.click_label(window_id, "取消", note, role="AXButton")
        time.sleep(0.6)

    def wait_closed(self, window_id, note, timeout=10.0):
        deadline = now() + timeout
        labels = []
        while now() < deadline:
            labels = self.button_labels(self.elements(window_id, note))
            if "移动" not in labels:
                return
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：移动确认仍未收起；按钮 {labels!r}")

    def feedback_text(self, window_id, note):
        return state_text(self.elements(window_id, note))

    def wait_feedback(self, window_id, phrase, note, timeout=12.0):
        deadline = now() + timeout
        text = ""
        while now() < deadline:
            text = self.feedback_text(window_id, note)
            if phrase in text:
                return text
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：没有反馈「{phrase}」；文字 {text[:1200]!r}")

    def open_keyboard_move(self, window_id, row_label, note):
        """聚焦树行，Shift+F10 打开菜单并选择「移动到…」，返回新面板窗口。"""
        self.click_tree_item(window_id, row_label, note + "：点击树行")
        time.sleep(0.8)
        self.hotkey(window_id, ["shift", "f10"], note + "：打开目标菜单")
        time.sleep(0.6)
        state = self.elements(window_id, note + "：读取菜单")
        labels = self.menu_labels(state)
        if "移动到…" not in labels:
            raise DriverError(f"{note}：菜单没有「移动到…」；现有 {labels!r}")
        for _ in range(labels.index("移动到…")):
            self.press(window_id, "down", note + "：菜单下移")
            time.sleep(0.2)
        before = {window["window_id"] for window in windows(self.cua, self.pid)}
        self.press(window_id, "return", note + "：进入移动到…")
        panel = self.wait_new_window(before, note + "：等待目录面板")
        return panel

    def wait_new_window(self, before, note, timeout=12.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            seen = windows(self.cua, self.pid)
            for window in seen:
                if window["window_id"] not in before and window.get("is_on_screen"):
                    return window
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：没有出现新窗口；现有 "
                          + json.dumps([window.get("title") for window in seen],
                                       ensure_ascii=False))

    def panel_elements(self, panel_id, note):
        return self.cua.json("get_window_state", {
            "pid": self.pid, "window_id": panel_id, "session": SESSION,
            "tree_format": "elements", "max_elements": 2000,
            "timeout_ms": 8000,
        }, note)

    def panel_button_labels(self, panel_id, note):
        state = self.panel_elements(panel_id, note)
        labels = [element.get("label") or "" for element in state.get("elements") or []
                  if element.get("role") == "AXButton"]
        return state, labels

    def choose_picker_directory(self, panel_id, directory_name, note):
        """在系统目录面板选择指定子目录并确认，返回面板按钮文字。"""
        deadline = now() + 10.0
        state = None
        cells = []
        while now() < deadline:
            state = self.panel_elements(panel_id, note + "：读取目录列表")
            cells = [element for element in state.get("elements") or []
                     if element.get("role") == "AXCell"
                     and element.get("label") == directory_name]
            if cells:
                break
            time.sleep(0.3)
        _, buttons = self.panel_button_labels(panel_id, note + "：读取面板按钮")
        if not cells:
            # 面板可能停在上次目录；用 Cmd+Shift+G 直接导航到工作区目录。
            workspace = getattr(self, "workspace", None)
            if workspace is None:
                raise DriverError(f"{note}：面板里没有 {directory_name!r}，且未绑定工作区")
            self.goto_folder(panel_id, workspace, note + "：前往文件夹")
            state = self.panel_elements(panel_id, note + "：重新读取目录列表")
            cells = [element for element in state.get("elements") or []
                     if element.get("role") == "AXCell"
                     and element.get("label") == directory_name]
            if not cells:
                raise DriverError(
                    f"{note}：前往工作区后仍没有 {directory_name!r}；"
                    + json.dumps([element.get("label") for element in state.get("elements") or []
                                  if element.get("label")], ensure_ascii=False)[:900])
        self.click_element(panel_id, cells[0], note + "：点选目标目录", pixel=True)
        time.sleep(0.7)
        self.press(panel_id, "return", note + "：回车确认目录")
        time.sleep(1.2)
        if any(window["window_id"] == panel_id and window.get("is_on_screen")
               for window in windows(self.cua, self.pid)):
            # 部分系统在选中行后回车不会关闭面板，改点「移动到…」按钮。
            state, buttons = self.panel_button_labels(panel_id, note + "：读取确认按钮")
            button = None
            for element in state.get("elements") or []:
                if element.get("role") == "AXButton" and element.get("label") in (
                        "移动到…", "Open", "打开") and element.get("enabled", True):
                    button = element
                    break
            if button is not None:
                self.click_element(panel_id, button, note + "：点击确认目录")
                time.sleep(1.2)
        return buttons

    def goto_folder(self, panel_id, folder, note):
        self.cua.call("hotkey", {
            "pid": self.pid, "window_id": panel_id, "session": SESSION,
            "keys": ["cmd", "shift", "g"], "delivery_mode": "foreground",
        }, note)
        time.sleep(1.0)
        found = self.find_path_field(panel_id, note + "：查找路径框")
        if found is None:
            deadline = now() + 8.0
            while now() < deadline and found is None:
                candidates = [window["window_id"] for window in windows(self.cua, self.pid)
                              if window["window_id"] != panel_id]
                for candidate in candidates:
                    found = self.find_path_field(candidate, note + "：查找路径框")
                    if found is not None:
                        break
                if found is None:
                    time.sleep(0.3)
        if found is None:
            raise DriverError(f"{note}：没有找到前往文件夹路径框")
        field_window, state, match = found
        self.cua.call("set_value", {
            "pid": self.pid, "window_id": field_window, "session": SESSION,
            "element_token": f"{state['snapshot_id']}:{match.group(1)}",
            "value": str(folder),
        }, note + "：写入目录")
        time.sleep(0.4)
        self.cua.call("press_key", {
            "pid": self.pid, "window_id": field_window, "session": SESSION,
            "key": "return", "delivery_mode": "foreground",
        }, note + "：回车导航")
        time.sleep(1.5)

    def find_path_field(self, window_id, note):
        try:
            state = self.cua.json("get_window_state", {
                "pid": self.pid, "window_id": window_id, "session": SESSION,
                "max_elements": 800, "include_screenshot": False,
                "timeout_ms": 5000,
            }, note)
        except DriverError:
            return None
        match = PATH_FIELD.search(state.get("tree_markdown") or "")
        if match is None:
            return None
        return window_id, state, match


def fixture_files(root):
    """构造同一夹具：两个同内容待移动目录、相对引用图片与各失败样例。"""
    from PIL import Image

    (root / "docs" / "pics").mkdir(parents=True)
    (root / "notes").mkdir()
    (root / "archive").mkdir()
    (root / "readonly-target").mkdir()
    (root / "docs" / "pics" / "pic.png").write_bytes(
        b"\x89PNG\r\n\x1a\nfixture-pixels")
    bundle_bytes = "# 同源\n\n![图](pics/pic.png)\n".encode("utf-8")
    for bundle in ("bundle-drag", "bundle-keys"):
        (root / bundle / "pics").mkdir(parents=True)
        (root / bundle / "note.md").write_bytes(bundle_bytes)
        (root / bundle / "pics" / "pic.png").write_bytes(
            b"\x89PNG\r\n\x1a\nfixture-pixels")
    (root / "docs" / "beta.md").write_bytes("# 同父无效目标\n".encode("utf-8"))
    (root / "docs" / "taken.md").write_bytes("# 重名源\n".encode("utf-8"))
    (root / "notes" / "taken.md").write_bytes("# 既有目标\n".encode("utf-8"))
    (root / "escape.md").write_bytes("# Escape\n".encode("utf-8"))
    (root / "cancel.md").write_bytes("# 取消\n".encode("utf-8"))
    (root / "deny.md").write_bytes("# 权限失败源\n".encode("utf-8"))
    (root / "readonly-target").chmod(0o555)


def main():
    evidence = output_directory(CHECK_NAME)
    # 临时 HOME 必须在 /tmp 且解析真实路径：主题安装根逐级 O_NOFOLLOW 打开，
    # /tmp → private/tmp 的符号链接会让扫描失败；实例套接字路径须少于 100 字节。
    base = Path(tempfile.mkdtemp(prefix="aline-m5p-", dir="/tmp")).resolve()
    home = base / "home"
    workspace = base / "workspace"
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5p-bin-"))
    readonly_mode = None
    app = None
    try:
        prepare_home(home)
        fixture_files(workspace)
        readonly_mode = 0o555
        socket = real_cua_socket()
        os.environ[SOCKET_ENV] = socket
        ocr = compile_ocr(work_dir)
        clicker = compile_clicker(work_dir)
        wheel = compile_scroll_injector(work_dir)
        driver = MoveEntryDriver(evidence, ocr, clicker, wheel)
        driver.workspace = workspace

        write_json(evidence / "launch.json", {
            "home": display_path(home),
            "workspace": display_path(workspace),
            "cua_socket": display_path(socket),
            "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
        })
        app = AppProcess(evidence, home, "move-entry", []).launch()
        driver.pid = app.pid
        driver.cua = Cua(evidence)

        deadline = now() + STARTUP_TIMEOUT
        first = None
        while now() < deadline and first is None:
            candidates = [
                window for window in windows(driver.cua, app.pid)
                if window.get("is_on_screen")
                and (window.get("bounds") or {}).get("width", 0) > 400
            ]
            if candidates:
                first = candidates[0]
            else:
                time.sleep(0.3)
        if first is None:
            raise DriverError("启动后没有出现主窗口")
        main_id = first["window_id"]
        time.sleep(0.8)

        driver.wait_buttons(main_id, ["切换侧栏", "打开文件夹…"], timeout=15.0)
        driver.open_folder(main_id, workspace)
        driver.wait_tree_labels(
            main_id,
            lambda values: all(label in values for label in
                               ("docs", "notes", "archive", "readonly-target",
                                "bundle-drag", "bundle-keys", "escape.md",
                                "cancel.md", "deny.md")),
            "等待工作区树出现", timeout=20.0)
        driver.click_tree_item(main_id, "docs", "展开 docs")
        driver.wait_tree_labels(main_id,
                                lambda values: all(label in values
                                                   for label in ("beta.md", "taken.md")),
                                "等待 docs 子项", timeout=15.0)

        checks = []

        def record(name, passed, detail):
            checks.append({"name": name, "passed": bool(passed), "detail": detail})
            write_json(evidence / "checks.json", checks)
            if not passed:
                raise DriverError(f"{name}: {detail}")

        # ---------------------------------------------------------------
        # A. 拖动目录到有效目标：悬停边框、影响文案、成功后目录原样迁移。
        drag_source = workspace / "bundle-drag"
        archive = workspace / "archive"
        drag_before = tree_file_map(drag_source)
        base_shot = evidence / "drag-base.png"
        driver.cua.call("get_window_state", {
            "pid": app.pid, "window_id": main_id, "session": SESSION,
            "include_accessibility_tree": False, "include_screenshot": True,
            "screenshot_out_file": str(base_shot),
        }, "拖动前截图")
        args, target_frame, bounds, scale = driver.drag_points(
            main_id, "bundle-drag", "archive")
        base_metrics = driver.border_metrics(base_shot, target_frame, bounds, scale)

        _, hover_shots, target_frame, bounds, scale = driver.drag_with_hover_capture(
            main_id, "bundle-drag", "archive", "拖动 bundle-drag 到 archive",
            duration_ms=9000)
        hover_metrics = []
        for shot in hover_shots:
            hover_metrics.append(driver.border_metrics(shot, target_frame, bounds, scale))
        best = max(range(len(hover_metrics)),
                   key=lambda index: (hover_metrics[index]["accent_rows"],
                                      hover_metrics[index]["gray_contrast"]))
        if hover_shots:
            driver.save_border_crops(hover_shots[best], target_frame, bounds, scale,
                                     "drag-hover-target")

        prompt_labels, prompt_detail = driver.wait_prompt_detail(
            main_id, "拖动成功：等待移动确认")
        record("drag_prompt_shows_relative_reference_impact",
               "取消" in prompt_labels and "移动" in prompt_labels
               and "引用路径" in prompt_detail and str(drag_source) in prompt_detail,
               "按钮=" + repr(prompt_labels) + "；详情=" + repr(prompt_detail))

        driver.click_move_button(main_id, "拖动成功：点击移动")
        text = driver.wait_feedback(main_id, "已移动", "拖动成功：等待成功反馈")
        driver.wait_path_state(drag_source, False, "等待 bundle-drag 源消失")
        driver.wait_path_state(archive / "bundle-drag", True, "等待 archive/bundle-drag 出现")
        drag_after = tree_file_map(archive / "bundle-drag")
        record("drag_success_moves_directory_identity_intact",
               text.count("已移动") >= 1
               and drag_after == drag_before,
               "反馈=" + repr(text[-300:]) + "；前=" + repr(drag_before)
               + "；后=" + repr(drag_after))

        if hover_metrics:
            record("drag_target_has_non_color_outline_hint",
                   base_metrics["accent_rows"] == 0
                   and hover_metrics[best]["accent_rows"] >= 2
                   and hover_metrics[best]["gray_contrast"] >= 100.0,
                   "基线=" + repr(base_metrics)
                   + "；悬停=" + repr(hover_metrics[best]))
        else:
            record("drag_target_has_non_color_outline_hint", False,
                   "没有取得拖动中的截图")

        # ---------------------------------------------------------------
        # B. Escape：确认弹窗关闭且不移动；随后再次拖动仍能弹出确认。
        escape_source = workspace / "escape.md"
        escape_original = snapshot(escape_source)
        driver.drag_row(main_id, "escape.md", "archive", "拖动 escape.md 到 archive")
        driver.wait_prompt_detail(main_id, "Escape：等待移动确认")
        driver.press(main_id, "escape", "Escape：关闭移动确认")
        driver.wait_closed(main_id, "Escape：确认弹窗已关闭")
        escape_after = snapshot(escape_source)
        record("escape_closes_confirmation_without_move",
               escape_after == escape_original
               and not (archive / "escape.md").exists(),
               "源=" + repr(escape_after) + "；目标存在="
               + str((archive / "escape.md").exists()))

        cancel_source = workspace / "cancel.md"
        cancel_original = snapshot(cancel_source)
        driver.drag_row(main_id, "cancel.md", "archive", "再次拖动 cancel.md 到 archive")
        driver.wait_prompt_detail(main_id, "取消：等待移动确认（Escape 后仍可再次出现）")
        driver.click_cancel(main_id, "取消：点击取消")
        driver.wait_closed(main_id, "取消：确认弹窗已关闭")
        record("cancel_leaves_source_and_proves_prompt_reopens",
               snapshot(cancel_source) == cancel_original
               and not (archive / "cancel.md").exists(),
               "源=" + repr(snapshot(cancel_source)) + "；目标存在="
               + str((archive / "cancel.md").exists()))

        # ---------------------------------------------------------------
        # C. 无效目标：拖到源所在目录。
        beta = workspace / "docs" / "beta.md"
        beta_original = snapshot(beta)
        driver.drag_row(main_id, "beta.md", "docs", "拖动 beta.md 到自己的父目录")
        text = driver.wait_feedback(main_id, "目标移动无效。", "无效目标：等待反馈")
        labels = driver.button_labels(driver.elements(main_id, "无效目标：核对没有确认弹窗"))
        record("invalid_same_parent_reports_text_without_prompt",
               "目标移动无效。" in text and "移动" not in labels
               and snapshot(beta) == beta_original,
               "反馈=" + repr(text[-300:]) + "；按钮=" + repr(labels)
               + "；源=" + repr(snapshot(beta)))

        # ---------------------------------------------------------------
        # D. 重名：目标已有同名条目，预检拒绝且双方不变。
        taken = workspace / "docs" / "taken.md"
        existing = workspace / "notes" / "taken.md"
        taken_original = snapshot(taken)
        existing_original = snapshot(existing)
        driver.drag_row(main_id, "taken.md", "notes", "拖动 taken.md 到已有同名条目的 notes")
        text = driver.wait_feedback(main_id, "同名条目已存在，未覆盖。", "重名：等待反馈")
        labels = driver.button_labels(driver.elements(main_id, "重名：核对没有确认弹窗"))
        record("duplicate_target_refused_without_overwrite",
               "同名条目已存在，未覆盖。" in text and "移动" not in labels
               and snapshot(taken) == taken_original
               and snapshot(existing) == existing_original,
               "反馈=" + repr(text[-300:]) + "；按钮=" + repr(labels)
               + "；源=" + repr(snapshot(taken)) + "；既有=" + repr(snapshot(existing)))

        # ---------------------------------------------------------------
        # E. 失败：只读目标父目录，确认后发布权限失败且源保持。
        deny = workspace / "deny.md"
        deny_original = snapshot(deny)
        driver.drag_row(main_id, "deny.md", "readonly-target",
                        "拖动 deny.md 到只读 readonly-target")
        driver.wait_prompt_detail(main_id, "失败：等待移动确认")
        driver.click_move_button(main_id, "失败：点击移动")
        text = driver.wait_feedback(main_id, "没有权限完成文件操作。", "失败：等待权限反馈")
        driver.wait_closed(main_id, "失败：确认弹窗已关闭")
        record("permission_failure_preserves_source",
               snapshot(deny) == deny_original
               and not (workspace / "readonly-target" / "deny.md").exists(),
               "反馈=" + repr(text[-300:]) + "；源=" + repr(snapshot(deny))
               + "；目标存在=" + str((workspace / "readonly-target" / "deny.md").exists()))

        # ---------------------------------------------------------------
        # F. 键盘入口：面板 Escape 取消；重新进入并选择 archive，成功后与
        #    拖动入口的磁盘结果逐字节一致。
        keys_source = workspace / "bundle-keys"
        keys_before = tree_file_map(keys_source)
        panel = driver.open_keyboard_move(main_id, "bundle-keys", "键盘：打开移动到…")
        _, panel_buttons = driver.panel_button_labels(panel["window_id"], "键盘：读取面板按钮")
        record("keyboard_picker_prompts_move_to",
               "移动到…" in panel_buttons,
               "面板按钮=" + repr(panel_buttons))
        driver.press(panel["window_id"], "escape", "键盘：Escape 关闭目录面板")
        time.sleep(1.0)
        panel_still = [window for window in windows(driver.cua, app.pid)
                       if window["window_id"] == panel["window_id"]
                       and window.get("is_on_screen")]
        record("keyboard_picker_escape_cancels_without_move",
               not panel_still and snapshot_root_unchanged(keys_source, keys_before),
               "面板仍在屏=" + str(bool(panel_still))
               + "；源=" + repr(tree_file_map(keys_source)))

        panel = driver.open_keyboard_move(main_id, "bundle-keys", "键盘：再次打开移动到…")
        panel_buttons = driver.choose_picker_directory(
            panel["window_id"], "archive", "键盘：选择 archive")
        prompt_labels, prompt_detail = driver.wait_prompt_detail(
            main_id, "键盘：等待移动确认")
        record("keyboard_prompt_matches_drag_confirmation",
               "取消" in prompt_labels and "移动" in prompt_labels
               and "引用路径" in prompt_detail and str(keys_source) in prompt_detail,
               "按钮=" + repr(prompt_labels) + "；详情=" + repr(prompt_detail)
               + "；面板按钮=" + repr(panel_buttons))
        driver.click_move_button(main_id, "键盘：点击移动")
        text = driver.wait_feedback(main_id, "已移动", "键盘：等待成功反馈")
        driver.wait_path_state(keys_source, False, "等待 bundle-keys 源消失")
        driver.wait_path_state(archive / "bundle-keys", True, "等待 archive/bundle-keys 出现")
        keys_after = tree_file_map(archive / "bundle-keys")
        drag_result = subtree_bytes(archive / "bundle-drag")
        keys_result = subtree_bytes(archive / "bundle-keys")
        record("keyboard_success_matches_drag_disk_result",
               text.count("已移动") >= 1
               and keys_result == drag_result
               and keys_after == keys_before,
               "反馈=" + repr(text[-300:])
               + "；拖动结果=" + repr(drag_result)
               + "；键盘结果=" + repr(keys_result)
               + "；键盘后=" + repr(keys_after))

        write_json(evidence / "checks.json", checks)
        print("ALL CHECKS PASSED: " + str(len(checks)), flush=True)
    finally:
        if readonly_mode is not None:
            try:
                os.chmod(base / "workspace" / "readonly-target", 0o755)
            except OSError:
                pass
        if app is not None:
            app.dispose()
        shutil.rmtree(work_dir, ignore_errors=True)
        shutil.rmtree(base, ignore_errors=True)


def snapshot_root_unchanged(root, before):
    return tree_file_map(root) == before


if __name__ == "__main__":
    main()
