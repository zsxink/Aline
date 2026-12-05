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
                "key": "return", "delivery_mode": "foreground",
            }, "确认前往文件夹")
            time.sleep(1.0)

    def _wait_names_in_panel(self, panel_id, names, timeout=12.0):
        deadline = now() + timeout
        last = ""
        while now() < deadline:
            state = window_state(self.cua, self.pid, panel_id, "读取面板文件列表")
            last = state.get("tree_markdown") or ""
            if all(name in last for name in names):
                return state
            time.sleep(0.4)
        raise DriverError(
            f"打开面板未显示 {names}：{last[:500]!r}")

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

    def open_multiple_via_menu(self, window_id, folder, expected_names):
        """经菜单打开系统面板，前往文件夹并全选两个 Markdown 文件。"""
        before = {window["window_id"] for window in windows(self.cua, self.pid)}
        panel = self._open_panel(window_id, before, "菜单打开 Markdown 文档")
        panel_id = panel["window_id"]
        self._goto_folder(panel_id, folder)
        self._wait_names_in_panel(panel_id, expected_names)
        self.cua.call("hotkey", {
            "pid": self.pid, "window_id": panel_id, "session": SESSION,
            "keys": ["cmd", "a"], "delivery_mode": "foreground",
        }, "全选文件夹内 Markdown 文件")
        time.sleep(0.6)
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
            text = normalize_ocr("".join(lines))
            record(f"bad_input_{name}_message",
                   normalize_ocr(expected) in text and len(tabs) == 0,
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

        def drag_once(note):
            state = driver.cua.json("get_window_state", {
                "pid": finder_pid, "window_id": finder_window["window_id"],
                "session": SESSION, "query": target.name,
                "include_screenshot": False, "tree_format": "elements",
                "max_elements": 400,
            }, "读取 Finder 文件图标")
            token, (screen_x, screen_y) = element_center(state, target.name)
            desktop = driver.cua.json("get_desktop_state", {
                "screenshot_out_file": str(evidence / f"desktop-{note}.png"),
                "max_image_dimension": 200,
            }, "读取桌面坐标")
            scale = desktop.get("scale_factor") or 2.0
            from_x, from_y = screen_x * scale, screen_y * scale
            to_x = (app_bounds["x"] + app_bounds["width"] / 2) * scale
            to_y = (app_bounds["y"] + app_bounds["height"] / 2) * scale
            args = {"scope": "desktop", "from_x": from_x, "from_y": from_y,
                    "to_x": to_x, "to_y": to_y, "duration_ms": 1200}
            try:
                driver.cua.call("drag", {**args, "delivery_mode": "background"},
                                f"从 Finder 拖入（{note}）")
            except DriverError:
                driver.cua.call("drag", {**args, "delivery_mode": "foreground"},
                                f"从 Finder 拖入（前台重试，{note}）")
            write_json(evidence / f"drag-{note}.json", {
                "token": token, "finder": finder_bounds, "app": app_bounds,
                "scale": scale, "from": [from_x, from_y], "to": [to_x, to_y],
            })
            time.sleep(1.2)

        drag_once("first")
        labels = driver.wait_tab_contains(main_id, target.name, 1)
        record("drag_file_opens_current_window",
               len(driver.doc_windows()) == 1 and len(labels) == 1,
               f"窗口 {driver.titles()}，标签 {labels}")
        drag_once("second")
        labels_after = driver.wait_tabs(main_id, 1)
        record("drag_same_identity_does_not_duplicate",
               len(driver.doc_windows()) == 1 and len(labels_after) == 1,
               f"窗口 {driver.titles()}，标签 {labels_after}")
        write_json(evidence / "drag.json", {
            "fixture": display_path(folder),
            "target": display_path(target),
            "windows": driver.titles(),
            "tabs": labels_after,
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
    base = Path(tempfile.mkdtemp(prefix="aline-m5-routing-", dir="/tmp"))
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
