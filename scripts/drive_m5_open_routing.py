#!/usr/bin/env python3
"""M5 任务 7.1 真窗驱动：四类外部打开输入汇入同一身份路由。

逐项核对：

1. 命令行：调用方目录下的相对参数（含空格与中文）按顺序落成标签，
   同一批硬链接别名只保留首个身份；标签名称使用解析后的绝对路径；
2. 异常路径：不存在、目录、非本机 URL、空参数各自显示对应中文提示，
   不生成文档标签，也不替换既有文档；
3. 菜单：系统打开面板多选两个 Markdown 文件，两个文件进入当前窗口；
4. 系统本地文件 URL：空窗启动后通过 ``open -a`` 打开文件落在当前窗口；
   已有文档时打开未打开文件建立新窗口；再次打开已打开文件只定位原窗口；
5. 窗口拖放：从 Finder 拖入文件落到当前窗口，重复拖入同一身份不新增标签；
6. 内部命令：真实二进制的 ``--third-party-notices`` 与
   ``--internal-render-asset`` 仍独立运行，参数缺失退出 2。

事实取自真实窗口的无障碍节点（标签、窗口标题与帧）、窗口列表、磁盘文件、
进程退出码与 stderr。输入只经过真实二进制参数、菜单、系统打开请求或
cua-driver 的桌面拖放通道。运行产物写入
``logs/validation/m5-application-shell/run-XXXX/``（不提交）。

脚本按场景拆分，``--scenario`` 可单跑一个场景；``--list`` 只列出场景。
屏幕锁定（``IOConsoleLocked=Yes``）时拒绝任何 GUI 场景，避免对锁屏会话
投递输入。退出码 0 表示本次选中的场景全部检查通过。
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import shutil
import signal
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
)
from drive_m5_shell_gating import Driver as ShellDriver, compile_ocr  # noqa: E402
from drive_m5_single_instance import AppProcess, prepare_home  # noqa: E402
from m4_open_cua import (  # noqa: E402
    DriverError as CuaError,
    find_path_field,
    wait_window,
    windows,
    window_state,
)
from probe_m5_window_lifecycle import (  # noqa: E402
    DriverError as ProbeError,
    app_windows,
    element_center,
    find_finder_window,
    pid_alive,
    wait_exit,
)
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5routing"
SOCKET_ENV = "ALINE_CUA_SOCKET"
MENU_OPEN = ["文件", "打开 Markdown 文档…"]
PANEL_TITLES = {"Open", "打开"}
OK_BUTTON = re.compile(r'\[(\d+)\]\s+AXButton[^\n]*\[id=OKButton(?:\s|\])')
NOTICES_SIZE_FLOOR = 30000
RENDER_SVG_SOURCE = "x^2 + y^2\n"
HEADLESS = "headless"
CLI = "cli"
BAD_INPUTS = "bad-inputs"
MENU = "menu"
SYSTEM_URL = "system-url"
DRAG = "drag"
SCENARIOS = {
    HEADLESS: "内部命令（无需窗口）",
    CLI: "命令行相对目录、空格/中文、多文件与硬链接别名",
    BAD_INPUTS: "异常路径提示",
    MENU: "菜单多选打开",
    SYSTEM_URL: "系统本地文件 URL 路由",
    DRAG: "窗口拖放",
}


def now():
    return time.time()


def screen_locked():
    """系统锁屏或显示器休眠时返回 True；GUI 输入必须拒绝。"""
    result = subprocess.run(
        ["/usr/sbin/ioreg", "-n", "Root", "-d1"],
        capture_output=True, text=True, timeout=20)
    text = result.stdout or ""
    if '"IOConsoleLocked" = Yes' in text:
        return True
    return False


class RoutingDriver(ShellDriver):
    """真实窗口上按无障碍名称读取标签、等待窗口与执行菜单打开。"""

    def __init__(self, evidence, ocr):
        super().__init__(evidence, ocr)

    def attach(self, pid):
        from m4_open_cua import Cua

        self.pid = pid
        self.cua = Cua(self.evidence)

    def main_window(self, timeout=STARTUP_TIMEOUT):
        return wait_window(
            self.cua,
            self.pid,
            lambda window: window.get("is_on_screen")
            and (window.get("bounds") or {}).get("width", 0) > 400
            and (window.get("title") or "") not in PANEL_TITLES,
            timeout,
        )

    def read_tabs(self, window_id, note="读取标签"):
        state = self.elements(window_id, note)
        return self.tab_labels(state)

    def wait_tabs(self, window_id, count, timeout=15.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            seen = self.read_tabs(window_id, f"等待标签数 {count}")
            if len(seen) == count:
                return seen
            time.sleep(0.3)
        raise DriverError(
            f"窗口 {window_id} 标签数仍为 {len(seen)}，期望 {count}："
            + json.dumps(seen, ensure_ascii=False))

    def wait_tab_contains(self, window_id, needle, count, timeout=15.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            seen = self.read_tabs(window_id, f"等待标签包含 {needle}")
            if len(seen) == count and sum(needle in label for label in seen) == 1:
                return seen
            time.sleep(0.3)
        raise DriverError(
            f"窗口 {window_id} 未达到包含 {needle!r} 的 {count} 个标签："
            + json.dumps(seen, ensure_ascii=False))

    def window_with_tab(self, needle, timeout=15.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            seen = self.doc_windows()
            for window in seen:
                if any(needle in label for label in self.read_tabs(
                        window["window_id"], f"查找标签 {needle}")):
                    return window
            time.sleep(0.3)
        raise DriverError(
            f"没有窗口包含 {needle!r}："
            + json.dumps(self.titles(), ensure_ascii=False))

    def tabs_by_window(self):
        result = {}
        for window in self.doc_windows():
            result[window["window_id"]] = self.read_tabs(
                window["window_id"], "读取全部窗口标签")
        return result

    def _open_panel(self, window_id, before, note):
        self.focus_window(window_id)
        self.invoke(window_id, MENU_OPEN, note)
        try:
            return wait_window(
                self.cua, self.pid,
                lambda window: window["window_id"] not in before
                and (window.get("title") or "") in PANEL_TITLES,
                12.0,
            )
        except Exception as error:
            raise DriverError(f"菜单打开面板未出现：{error}") from error

    def _goto_folder(self, panel_id, folder):
        self.cua.call("hotkey", {
            "pid": self.pid, "window_id": panel_id,
            "keys": ["cmd", "shift", "g"], "delivery_mode": "foreground",
        }, "前往文件夹")
        time.sleep(1.0)
        found = find_path_field(self.cua, self.pid, [panel_id])
        if found is None:
            deadline = now() + 8.0
            while now() < deadline and found is None:
                candidates = [window["window_id"] for window in windows(self.cua, self.pid)
                              if window["window_id"] != panel_id]
                found = find_path_field(self.cua, self.pid, candidates)
                if found is None:
                    time.sleep(0.3)
        if found is None:
            raise DriverError("未找到前往文件夹的路径输入框")
        field_window_id, state, field = found
        self.cua.call("set_value", {
            "pid": self.pid, "window_id": field_window_id, "session": SESSION,
            "element_token": f"{state['snapshot_id']}:{field.group(1)}",
            "value": str(folder),
        }, "写入目标文件夹")
        time.sleep(0.4)
        # 与 m4_open_cua.open_document 相同的已验证序列：路径框里回车收起
        # sheet 并把面板导航到该目录；不按 sheet 标题轮询，路径框在面板树
        # 里时 sheet 可能是面板的 AXSheet 子节点而非独立窗口。
        self.cua.call("press_key", {
            "pid": self.pid, "window_id": field_window_id, "session": SESSION,
            "key": "return", "delivery_mode": "foreground",
        }, "确认前往文件夹")
        time.sleep(1.5)

    def _wait_names_in_panel(self, panel_id, names, timeout=12.0):
        # 文件名在文件列表的深层行里，整树读取会被节点预算截断；按名称
        # 查询只取命中行与祖先，避免把「面板已导航但读不到名称」误判成
        # 导航失败。
        deadline = now() + timeout
        last = []
        while now() < deadline:
            # 查询只返回命中行，但遍历仍要走到文件列表深层行；默认 1 秒
            # 的遍历预算在 500 余节点处截断，实测 0 命中。
            state = self.cua.json("get_window_state", {
                "pid": self.pid, "window_id": panel_id, "session": SESSION,
                "query": "|".join(names), "tree_format": "elements",
                "include_screenshot": False, "max_elements": 2000,
                "timeout_ms": 8000,
            }, "读取面板文件列表")
            last = [element.get("label") for element in state.get("elements") or []
                    if element.get("label")]
            if all(any(name in label for label in last) for name in names):
                return state
            time.sleep(0.4)
        raise DriverError(
            f"打开面板未显示 {names}：{last[:20]!r}")

    def _confirm_panel(self, panel_id, attempts=3):
        for attempt in range(attempts):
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
                    "delivery_mode": "foreground",
                }, "点击打开")
            else:
                self.cua.call("press_key", {
                    "pid": self.pid, "window_id": panel_id, "session": SESSION,
                    "key": "return", "delivery_mode": "foreground",
                }, "回车打开")
            deadline = now() + 6.0
            while now() < deadline:
                if not any(window["window_id"] == panel_id
                           and window.get("is_on_screen")
                           for window in windows(self.cua, self.pid)):
                    return
                time.sleep(0.3)
            self.step("打开面板确认重试", {"attempt": attempt + 1})
        raise DriverError("文件面板未关闭")

    def _select_files_in_panel(self, panel_id, names):
        """在列表视图里用真实鼠标点击建立多选，并核对选中态。

        AXPress 能选中单元格，却不会把键盘焦点交给文件列表，Cmd+A 因而
        无效；改按单元格帧换算窗口像素坐标点击第一项，后续项加 Cmd 修饰。
        截图会被长边上限缩放，坐标比例取返回截图宽度与窗口点数宽度之比，
        不能直接用 2 倍屏比例。
        """
        for index, name in enumerate(names):
            state = self.cua.json("get_window_state", {
                "pid": self.pid, "window_id": panel_id, "session": SESSION,
                "tree_format": "elements", "include_screenshot": True,
                "max_image_dimension": 600, "max_elements": 2000,
                "timeout_ms": 8000,
            }, f"定位面板文件 {name}")
            cells = {element.get("label"): element
                     for element in state.get("elements") or []
                     if element.get("role") == "AXCell" and element.get("label")}
            element = cells.get(name)
            if element is None:
                raise DriverError(f"面板列表未出现 {name}")
            bounds = state["window_bounds"]
            frame = element["frame"]
            width = state.get("screenshot_width") or (
                bounds["width"] * state.get("screenshot_scale", 2.0))
            ratio = width / bounds["width"]
            args = {
                "pid": self.pid, "window_id": panel_id, "session": SESSION,
                "x": (frame["x"] + frame["w"] / 2 - bounds["x"]) * ratio,
                "y": (frame["y"] + frame["h"] / 2 - bounds["y"]) * ratio,
                "delivery_mode": "foreground",
            }
            if state.get("capture_id"):
                args["capture_id"] = state["capture_id"]
            if index:
                args["modifier"] = ["cmd"]
            self.cua.call("click", args, f"选择文件 {name}")
            time.sleep(0.4)
        # Cmd+点击在系统里可能被合并成单选，必须核对每个目标都已选中，
        # 否则确认后只会打开一个文件。
        deadline = now() + 5.0
        selected = {}
        while now() < deadline:
            state = self.cua.json("get_window_state", {
                "pid": self.pid, "window_id": panel_id, "session": SESSION,
                "tree_format": "elements", "include_screenshot": False,
                "max_elements": 2000, "timeout_ms": 8000,
            }, "核对面板选择")
            selected = {element.get("label"): element.get("selected")
                        for element in state.get("elements") or []
                        if element.get("role") == "AXCell"}
            if all(selected.get(name) for name in names):
                return
            time.sleep(0.5)
        raise DriverError(f"面板未能同时选中 {names}：{selected!r}")

    def open_multiple_via_menu(self, window_id, folder, expected_names):
        """经菜单打开系统面板，前往文件夹并全选两个 Markdown 文件。"""
        before = {window["window_id"] for window in windows(self.cua, self.pid)}
        panel = self._open_panel(window_id, before, "菜单打开 Markdown 文档")
        panel_id = panel["window_id"]
        # 列视图把当前文件夹的文件列排到面板可视区右侧外，文件行帧退化
        # 成 2x2，选择建立不了，OK 始终禁用。标准打开面板支持 Cmd+2
        # 切列表视图，文件行以正常帧出现，选择与确认才可靠。
        self.hotkey(panel_id, ["cmd", "2"], "切换列表视图")
        self._goto_folder(panel_id, folder)
        self._wait_names_in_panel(panel_id, expected_names)
        self._select_files_in_panel(panel_id, expected_names)
        self._confirm_panel(panel_id)


class TempBundle:
    """为 LaunchServices 文件 URL 场景建立的一次性 .app 包装。

    ``open -a`` 不继承当前进程环境；包装脚本显式写入隔离 HOME 与 cua 套接字
    路径，再把参数原样交给真实二进制。每次运行使用全新路径与 bundle id，
    避免 LaunchServices 复用上一次注册的包。
    """

    def __init__(self, base, home, evidence, tag):
        self.base = base
        self.home = home
        self.evidence = evidence
        self.tag = tag
        self.bundle = base / f"AlineM5Routing-{tag}-{os.getpid()}.app"
        self.pidfile = base / f"bundle-{tag}.pid"
        self.bundle_id = f"com.aline.m5-routing.{os.getpid()}.{tag}"
        self.pid = None

    def create(self):
        macos = self.bundle / "Contents" / "MacOS"
        macos.mkdir(parents=True)
        launcher = macos / "launcher"
        launcher.write_text(
            "#!/bin/sh\n"
            f"export HOME={shlex.quote(str(self.home))}\n"
            f"export {SOCKET_ENV}={shlex.quote(os.environ.get(SOCKET_ENV, ''))}\n"
            f"echo $$ > {shlex.quote(str(self.pidfile))}\n"
            f"exec {shlex.quote(str(BINARY))} \"$@\"\n",
            encoding="utf-8")
        launcher.chmod(0o755)
        (self.bundle / "Contents" / "Info.plist").write_text(
            """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
  <key>CFBundleExecutable</key><string>launcher</string>
  <key>CFBundleIdentifier</key><string>%s</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Aline M5 Routing</string>
  <key>CFBundleDisplayName</key><string>Aline M5 Routing</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
""" % self.bundle_id,
            encoding="utf-8")
        return self

    def launch(self, files=()):
        self.pidfile.unlink(missing_ok=True)
        argv = ["open", "-a", str(self.bundle), *[str(path) for path in files]]
        result = subprocess.run(argv, capture_output=True, text=True, timeout=60)
        write_json(self.evidence / f"bundle-{self.tag}-open.json", {
            "argv": argv, "returncode": result.returncode,
            "stdout": result.stdout, "stderr": result.stderr,
        })
        if result.returncode != 0:
            raise DriverError(f"open -a 失败：{result.stderr.strip()[:300]}")
        if self.pid is None:
            deadline = now() + 40.0
            while now() < deadline:
                if self.pidfile.exists():
                    text = self.pidfile.read_text(encoding="utf-8").strip()
                    if text.isdigit():
                        self.pid = int(text)
                        return self
                time.sleep(0.2)
            raise DriverError("包装应用未写出 pid 文件")
        return self

    def stop(self):
        if self.pid is None:
            return
        if pid_alive(self.pid):
            try:
                os.kill(self.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            if not wait_exit(self.pid, 8.0):
                try:
                    os.kill(self.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                wait_exit(self.pid, 5.0)
        write_json(self.evidence / f"bundle-{self.tag}-process.json", {
            "pid": self.pid, "alive": pid_alive(self.pid),
        })
        shutil.rmtree(self.bundle, ignore_errors=True)


def run_headless(evidence, record):
    """真实二进制内部命令检查；不创建窗口，不需要屏幕。"""
    work = Path(tempfile.mkdtemp(prefix="aline-m5-routing-headless-"))
    home = work / "home"
    prepare_home(home)
    env = os.environ.copy()
    env["HOME"] = str(home)
    try:
        notices = subprocess.run(
            [str(BINARY), "--third-party-notices"],
            capture_output=True, timeout=60, env=env)
        record("headless_notices_exit_zero",
               notices.returncode == 0 and notices.stderr == b""
               and len(notices.stdout) >= NOTICES_SIZE_FLOOR,
               f"退出 {notices.returncode}，stdout {len(notices.stdout)} 字节，"
               f"stderr {len(notices.stderr)} 字节")
        formula = subprocess.run(
            [str(BINARY), "--internal-render-asset", "formula",
             "1048576", "8388608", "16000000"],
            input=RENDER_SVG_SOURCE.encode("utf-8"),
            capture_output=True, timeout=60, env=env)
        record("headless_render_worker_exit_zero",
               formula.returncode == 0 and formula.stderr == b""
               and formula.stdout.startswith(b"<svg")
               and b"</svg>" in formula.stdout,
               f"退出 {formula.returncode}，SVG {len(formula.stdout)} 字节，"
               f"stderr {len(formula.stderr)} 字节")
        missing = subprocess.run(
            [str(BINARY), "--internal-render-asset", "formula"],
            capture_output=True, timeout=60, env=env)
        record("headless_worker_missing_parameters_exit_two",
               missing.returncode == 2 and missing.stdout == b"",
               f"退出 {missing.returncode}，stdout {len(missing.stdout)} 字节")
        write_json(evidence / "headless.json", {
            "binary": display_path(BINARY),
            "binary_bytes": BINARY.stat().st_size,
            "binary_sha256": sha256(BINARY),
            "notices_bytes": len(notices.stdout),
            "formula_svg_bytes": len(formula.stdout),
        })
    finally:
        shutil.rmtree(work, ignore_errors=True)


def make_fixture(base, name):
    fixture = base / name
    fixture.mkdir(parents=True)
    return fixture


def ocr_contains(lines, phrase):
    """OCR 容错包含：去空白/句点与「的」后，允许一处同长字符误读。

    Vision 本轮把「普通」读成「晋通」，此前也漏读过「的」；原始识别行
    仍写入 checks.json，文案精确值由 catalog 测试守护。短于 6 字的短语
    不容错，避免宽松窗口掩盖真错误。
    """
    text = normalize_ocr("".join(lines)).replace("的", "")
    wanted = normalize_ocr(phrase).replace("的", "")
    if wanted in text:
        return True
    if len(wanted) < 6:
        return False
    return any(
        sum(a != b for a, b in zip(text[start:start + len(wanted)], wanted)) <= 1
        for start in range(len(text) - len(wanted) + 1)
    )


def run_cli(base, evidence, record, ocr):
    home = base / "home-cli"
    prepare_home(home)
    fixture = make_fixture(base, "fixture-cli")
    folder = fixture / "子 目录"
    folder.mkdir()
    first = folder / "我的 笔记.md"
    second = folder / "plain.md"
    alias = folder / "alias.md"
    first.write_text("# 中文\n\n空格与中文路径。\n", encoding="utf-8")
    second.write_text("# plain\n\nsecond.\n", encoding="utf-8")
    os.link(first, alias)

    app = AppProcess(
        evidence, home, "cli-relative",
        ["子 目录/我的 笔记.md", "子 目录/plain.md", "子 目录/alias.md"],
        cwd=fixture).launch()
    driver = RoutingDriver(evidence, ocr)
    try:
        driver.attach(app.pid)
        main = driver.main_window()
        main_id = main["window_id"]
        driver.wait_window_count(1)
        labels = driver.wait_tabs(main_id, 2)
        record("cli_relative_multi_file_two_tabs",
               len(driver.doc_windows()) == 1
               and len(labels) == 2
               and not any("alias.md" in label for label in labels),
               f"窗口 {driver.titles()}，标签 {labels}")
        first_abs = str(first.resolve())
        second_abs = str(second.resolve())
        record("cli_tab_labels_use_absolute_paths",
               any(first_abs in label for label in labels)
               and any(second_abs in label for label in labels),
               f"期望绝对路径 {first_abs!r} 与 {second_abs!r}，标签 {labels}")
        record("cli_process_stays_primary",
               app.alive() and app.process.poll() is None,
               f"进程 {app.pid} 存活={app.alive()}")
        write_json(evidence / "cli.json", {
            "fixture": display_path(fixture),
            "tabs": labels,
            "windows": driver.titles(),
            "hardlink": display_path(alias),
        })
    finally:
        app.dispose()


def run_bad_inputs(base, evidence, record, ocr):
    """异常路径：每条都独立 HOME 启动，检查窗口内中文提示与无文档标签。"""
    fixture = make_fixture(base, "fixture-bad")
    folder = fixture / "目录夹具"
    folder.mkdir()
    cases = [
        ("missing", ["missing.md"], fixture, "文件不存在或无法访问。"),
        ("directory", [str(folder)], None, "所选路径不是普通文件。"),
        ("url", ["https://example.com/note.md"], None, "仅支持指向本机文件的 URL。"),
        ("empty", [""], None, "打开路径为空。"),
    ]
    for name, args, cwd, expected in cases:
        home = base / f"home-bad-{name}"
        prepare_home(home)
        app = AppProcess(evidence, home, f"bad-{name}", args, cwd=cwd).launch()
        driver = RoutingDriver(evidence, ocr)
        try:
            driver.attach(app.pid)
            main = driver.main_window()
            main_id = main["window_id"]
            driver.wait_window_count(1)
            tabs = driver.read_tabs(main_id, f"读取异常路径标签 {name}")
            lines = driver.capture_text(main_id, f"bad-{name}")
            record(f"bad_input_{name}_message",
                   ocr_contains(lines, expected) and len(tabs) == 0,
                   f"期望提示={expected!r}，OCR={lines!r}，标签={tabs!r}")
            write_json(evidence / f"bad-{name}.json", {
                "args": args, "cwd": None if cwd is None else display_path(cwd),
                "tabs": tabs, "ocr": lines,
                "window_title": main.get("title"),
            })
        finally:
            app.dispose()


def run_menu(base, evidence, record, ocr):
    home = base / "home-menu"
    prepare_home(home)
    fixture = make_fixture(base, "fixture-menu")
    first = fixture / "菜单 甲.md"
    second = fixture / "菜单 乙.md"
    first.write_text("# 甲\n\n菜单多选一。\n", encoding="utf-8")
    second.write_text("# 乙\n\n菜单多选二。\n", encoding="utf-8")
    app = AppProcess(evidence, home, "menu", []).launch()
    driver = RoutingDriver(evidence, ocr)
    try:
        driver.attach(app.pid)
        main = driver.main_window()
        main_id = main["window_id"]
        driver.wait_window_count(1)
        before = driver.read_tabs(main_id, "菜单前标签")
        record("menu_starts_with_empty_window", len(before) == 0,
               f"启动标签 {before!r}")
        driver.open_multiple_via_menu(
            main_id, fixture, [first.name, second.name])
        labels = driver.wait_tabs(main_id, 2)
        record("menu_multi_select_two_tabs",
               len(driver.doc_windows()) == 1
               and len(labels) == 2
               and any(first.name in label for label in labels)
               and any(second.name in label for label in labels),
               f"窗口 {driver.titles()}，标签 {labels}")
        write_json(evidence / "menu.json", {
            "fixture": display_path(fixture),
            "tabs": labels,
            "windows": driver.titles(),
        })
    finally:
        app.dispose()


def run_system_url(base, evidence, record, ocr):
    home = base / "home-system"
    prepare_home(home)
    fixture = make_fixture(base, "fixture-system")
    first = fixture / "系统 打开.md"
    second = fixture / "第二 文件.md"
    first.write_text("# 系统\n\n空窗定位。\n", encoding="utf-8")
    second.write_text("# 第二\n\n新窗定位。\n", encoding="utf-8")
    bundle = TempBundle(base, home, evidence, "system")
    driver = RoutingDriver(evidence, ocr)
    try:
        bundle.create().launch([])
        driver.attach(bundle.pid)
        main = driver.main_window()
        main_id = main["window_id"]
        driver.wait_window_count(1)
        record("system_url_starts_with_empty_window",
               len(driver.read_tabs(main_id, "系统 URL 初始标签")) == 0,
               f"标签 {driver.read_tabs(main_id, '系统 URL 初始标签')!r}")
        bundle.launch([first])
        labels = driver.wait_tab_contains(main_id, first.name, 1)
        record("system_url_empty_window_opens_in_place",
               len(driver.doc_windows()) == 1 and len(labels) == 1,
               f"窗口 {driver.titles()}，标签 {labels}")
        # SystemUrl 空窗分支只在窗口内设置侧栏根，不写偏好；这里不把
        # workspace-preferences.toml 当成唯一观察点，避免把实现细节当契约。

        bundle.launch([second])
        second_window = driver.window_with_tab(second.name)
        labels_second = driver.read_tabs(second_window["window_id"],
                                         "读取第二窗标签")
        record("system_url_new_file_opens_new_window",
               len(driver.doc_windows()) == 2
               and len(labels_second) == 1,
               f"窗口 {driver.titles()}，第二窗标签 {labels_second!r}")

        bundle.launch([first])
        time.sleep(1.2)
        first_window = driver.window_with_tab(first.name)
        tabs_after = driver.tabs_by_window()
        record("system_url_existing_file_focuses_original_window",
               len(driver.doc_windows()) == 2
               and len(tabs_after.get(first_window["window_id"], [])) == 1
               and len(tabs_after.get(second_window["window_id"], [])) == 1,
               f"窗口 {driver.titles()}，标签 {tabs_after}")
        write_json(evidence / "system-url.json", {
            "fixture": display_path(fixture),
            "windows": driver.titles(),
            "tabs": tabs_after,
            "home": display_path(home),
        })
    finally:
        bundle.stop()


def run_drag(base, evidence, record, ocr):
    home = base / "home-drag"
    prepare_home(home)
    folder = make_fixture(base, "拖入 夹具")
    target = folder / "拖入 目标.md"
    target.write_text("# 拖入\n\n从 Finder 拖入。\n", encoding="utf-8")
    other = folder / "拖入 另一个.md"
    other.write_text("# 另一个\n\n拖入第二份。\n", encoding="utf-8")
    app = AppProcess(evidence, home, "drag", []).launch()
    driver = RoutingDriver(evidence, ocr)
    try:
        driver.attach(app.pid)
        main = driver.main_window()
        main_id = main["window_id"]
        driver.wait_window_count(1)
        subprocess.run(["open", str(folder)], capture_output=True, text=True,
                       timeout=60)
        finder_pid, finder_window = find_finder_window(driver.cua, folder)
        expected = (80, 160, 720, 580)
        script = (f'tell application "Finder" to set bounds of window '
                  f'"{folder.name}" to '
                  f'{{{expected[0]}, {expected[1]}, {expected[2]}, {expected[3]}}}')
        result = subprocess.run(["osascript", "-e", script],
                                capture_output=True, text=True, timeout=30)
        if result.returncode != 0:
            raise DriverError("无法摆放 Finder 窗口：" + result.stderr.strip()[:300])
        finder_window = next(
            window for window in app_windows(driver.cua, finder_pid)
            if window["window_id"] == finder_window["window_id"])
        finder_bounds = finder_window.get("bounds") or {}
        app_x = round(finder_bounds["x"] + finder_bounds["width"] + 40)
        driver.set_frame(main_id, {
            "x": app_x, "y": 160, "width": 520, "height": 352})
        app_bounds = driver.window_by_id(main_id)["bounds"]
        if app_bounds.get("x", 0) < finder_bounds["x"] + finder_bounds["width"]:
            raise DriverError(
                f"拖入窗口重叠：Finder {finder_bounds}，应用 {app_bounds}")

        def drag_once(note, name, mode="foreground"):
            driver.cua.call("bring_to_front", {
                "pid": finder_pid, "window_id": finder_window["window_id"],
            }, "前置 Finder 窗口")
            state = driver.cua.json("get_window_state", {
                "pid": finder_pid, "window_id": finder_window["window_id"],
                "session": SESSION, "query": name,
                "include_screenshot": False, "tree_format": "elements",
                "max_elements": 400,
            }, "读取 Finder 文件图标")
            token, (screen_x, screen_y) = element_center(state, name)
            desktop = driver.cua.json("get_desktop_state", {
                "screenshot_out_file": str(evidence / f"desktop-{note}.png"),
                "max_image_dimension": 200,
            }, "读取桌面坐标")
            scale = desktop.get("scale_factor") or 2.0
            from_x, from_y = screen_x * scale, screen_y * scale
            to_x = (app_bounds["x"] + app_bounds["width"] / 2) * scale
            to_y = (app_bounds["y"] + app_bounds["height"] / 2) * scale
            driver.cua.call("drag", {
                "scope": "desktop", "from_x": from_x, "from_y": from_y,
                "to_x": to_x, "to_y": to_y, "duration_ms": 1200,
                "delivery_mode": mode,
            }, f"从 Finder 拖入（{note}）")
            write_json(evidence / f"drag-{note}.json", {
                "token": token, "finder": finder_bounds, "app": app_bounds,
                "scale": scale, "from": [from_x, from_y], "to": [to_x, to_y],
                "delivery_mode": mode,
            })
            time.sleep(1.2)

        def wait_label(needle, count, timeout):
            """等待标签数达到 count 且 needle 恰好出现一次；超时返回 None。"""
            deadline = now() + timeout
            seen = []
            while now() < deadline:
                seen = driver.read_tabs(main_id, f"等待标签 {needle}")
                if (len(seen) == count
                        and sum(needle in label for label in seen) == 1):
                    return seen
                time.sleep(0.3)
            return None

        def selected_tab():
            state = driver.elements(main_id, "读取活动标签")
            for element in state.get("elements") or []:
                if (element.get("role") == "AXRadioButton"
                        and " — " in (element.get("label") or "")
                        and element.get("selected")):
                    return element.get("label")
            return None

        # 桌面拖放的落点在本应用窗口上，工具判定为「后台应用之上的桌面
        # 坐标」，后台投递会被拒绝；只有前台通道可用。落点是否真的产生
        # 打开效果，仍以标签与活动标签为准，不以工具回执为准。
        drag_once("first", target.name)
        labels = wait_label(target.name, 1, 8.0)
        if labels is None:
            raise DriverError(f"拖入后未出现目标标签：{driver.read_tabs(main_id, '拖入检查')!r}")
        record("drag_file_opens_current_window",
               len(driver.doc_windows()) == 1 and len(labels) == 1,
               f"窗口 {driver.titles()}，标签 {labels}")

        drag_once("second-file", other.name, mode="foreground")
        labels_two = driver.wait_tab_contains(main_id, other.name, 2)
        record("drag_second_file_opens_second_tab",
               len(driver.doc_windows()) == 1 and len(labels_two) == 2,
               f"窗口 {driver.titles()}，标签 {labels_two}")

        # 先让目标标签失去选中，再拖入同一身份：去重本身不改变标签集合，
        # 只有活动标签回到目标标签才能证明这次投放确实到达。
        state = driver.elements(main_id, "读取标签选中态")
        other_tab = next(
            (element for element in state.get("elements") or []
             if element.get("role") == "AXRadioButton"
             and other.name in (element.get("label") or "")), None)
        if other_tab is None or not other_tab.get("element_token"):
            raise DriverError("没有第二标签的可点击元素")
        driver.click_token(main_id, other_tab["element_token"], "选中第二标签")
        deadline = now() + 6.0
        while now() < deadline and other.name not in (selected_tab() or ""):
            time.sleep(0.3)
        if other.name not in (selected_tab() or ""):
            raise DriverError("点击后第二标签未成为活动标签")
        drag_once("same-identity", target.name, mode="foreground")
        deadline = now() + 8.0
        while now() < deadline and target.name not in (selected_tab() or ""):
            time.sleep(0.3)
        labels_after = driver.read_tabs(main_id, "重复拖入后标签")
        record("drag_same_identity_focuses_without_duplicate",
               len(driver.doc_windows()) == 1
               and len(labels_after) == 2
               and sum(target.name in label for label in labels_after) == 1
               and target.name in (selected_tab() or ""),
               f"窗口 {driver.titles()}，标签 {labels_after}，"
               f"活动标签 {selected_tab()!r}")
        write_json(evidence / "drag.json", {
            "fixture": display_path(folder),
            "target": display_path(target),
            "other": display_path(other),
            "windows": driver.titles(),
            "tabs": labels_after,
            "selected_tab": selected_tab(),
        })
    finally:
        app.dispose()


SCENARIO_RUNNERS = {
    CLI: run_cli,
    BAD_INPUTS: run_bad_inputs,
    MENU: run_menu,
    SYSTEM_URL: run_system_url,
    DRAG: run_drag,
}


def summary_text(evidence, checks, scenarios):
    lines = [
        "# M5 任务 7.1 真窗驱动：外部打开路由",
        "",
        f"- 运行时间：{time.strftime('%Y-%m-%dT%H:%M:%S')}",
        f"- 二进制：{display_path(BINARY)}（{BINARY.stat().st_size} 字节，"
        f"sha256 {sha256(BINARY)[:16]}…）",
        f"- 场景：{'、'.join(scenarios)}",
        "",
        "| 检查 | 结果 | 说明 |",
        "| --- | --- | --- |",
    ]
    for check in checks:
        status = "通过" if check["passed"] else "失败"
        lines.append(f"| {check['name']} | {status} | {check['detail']} |")
    failed = [check for check in checks if not check["passed"]]
    lines += [
        "",
        f"结论：检查 {len(checks) - len(failed)}/{len(checks)} 通过"
        + ("。" if not failed else "；存在失败项，7.1 仍按部分完成记录。"),
        "",
    ]
    write_text(evidence / "summary.md", "\n".join(lines))
    return not failed


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scenario", choices=["all", *SCENARIOS],
                        default="all", help="只运行一个场景或全部场景")
    parser.add_argument("--list", action="store_true", help="列出场景后退出")
    parser.add_argument("--output-dir", default=None,
                        help="证据目录；必须在仓库 logs/validation 内")
    args = parser.parse_args(argv)
    if args.list:
        for name, description in SCENARIOS.items():
            print(f"{name}: {description}")
        return 0

    selected = list(SCENARIOS) if args.scenario == "all" else [args.scenario]
    if any(name != HEADLESS for name in selected) and screen_locked():
        print("屏幕已锁定（IOConsoleLocked=Yes），拒绝运行 GUI 场景；"
              "解锁后重试。", file=sys.stderr)
        return 2
    if not BINARY.is_file():
        print("缺少 target/debug/aline；先运行 cargo build --bin aline",
              file=sys.stderr)
        return 2

    evidence = output_directory(CHECK_NAME, args.output_dir)
    os.environ[SOCKET_ENV] = real_cua_socket()
    # 隔离 HOME 必须用解析后的真实路径：主题安装根逐级 O_NOFOLLOW 打开，
    # /tmp → private/tmp 的符号链接会让主题扫描失败，晚到的「无法刷新主题。」
    # 覆盖本场景要验证的打开拒绝提示（同 5.4 驱动裁决）。前缀相应缩短，
    # 解析出 private 后实例套接字仍低于 100 字节上限。
    base = Path(tempfile.mkdtemp(prefix="aline-m5r-", dir="/tmp")).resolve()
    needs_ocr = any(name in selected for name in (BAD_INPUTS, MENU, SYSTEM_URL, DRAG))
    if needs_ocr:
        (base / "bin").mkdir()
        ocr = compile_ocr(base / "bin")
    else:
        ocr = None
    checks = []

    def record(name, passed, detail):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(evidence / "checks.json", checks)
        print(f"[{'通过' if passed else '失败'}] {name}: {detail}")

    write_json(evidence / "launch.json", {
        "binary": display_path(BINARY),
        "binary_bytes": BINARY.stat().st_size,
        "binary_sha256": sha256(BINARY),
        "scenario": args.scenario,
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "cua_socket": display_path(real_cua_socket()),
    })
    try:
        for name in selected:
            if name == HEADLESS:
                run_headless(evidence, record)
                continue
            runner = SCENARIO_RUNNERS[name]
            try:
                runner(base, evidence, record, ocr)
            except (DriverError, CuaError, ProbeError) as error:
                record(f"scenario_{name}_error", False, str(error))
                write_text(evidence / f"{name}-failure.txt", str(error))
    finally:
        shutil.rmtree(base, ignore_errors=True)

    ok = summary_text(evidence, checks, selected)
    print(f"证据目录: {display_path(evidence)}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
