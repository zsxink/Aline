#!/usr/bin/env python3
"""M5 任务 1.2 真窗生命周期探针驱动。

用锁定版本的 gpui-pre 构建最小探针应用（``scripts/fixtures/m5-window-probe``），
在真实 macOS 窗口上核对：冷/热文件 URL、重新激活、原生文件拖入、关窗取消
与放行、菜单退出、Cmd+Q 与 Dock 退出。输入一律经 cua-driver 的无障碍/窗口
通道投递；证据由探针自身回调逐行写入 JSONL，本驱动只负责动作、时序与
归一化汇总，产物写入 ``logs/validation/m5-application-shell/run-XXXX/``
（运行产物不提交）。

必需检查全部通过时退出 0；任一必需检查失败时退出 1，台账按 partial 记录。
"""

from __future__ import annotations

import json
import os
import platform
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.parse
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from evidence_paths import display_path, write_json, write_text  # noqa: E402
from validation_output import output_directory  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "scripts" / "fixtures" / "m5-window-probe" / "Cargo.toml"
BINARY = ROOT / "target" / "debug" / "m5-window-probe"
CHECK_NAME = "m5-application-shell"
BUNDLE_ID = "com.aline.m5-window-probe"
APP_NAME = "Aline M5 Window Probe"
QUIT_MENU_PATH = [APP_NAME, f"退出 {APP_NAME}"]
SESSION = "m5lifecycle"
# 锁定 gpui-pre 的 SHUTDOWN_TIMEOUT：退出处理协程最多获得 200ms，且退出不可取消。
SHUTDOWN_TIMEOUT_MS = 200
EVENT_TIMEOUT = 20.0
EXIT_TIMEOUT = 8.0
CUA = shutil.which("cua-driver")


class DriverError(RuntimeError):
    """真实输入未能按预期送达，或平台事实与锁定实现不符。"""


def run(command, timeout=300.0, env=None):
    return subprocess.run(command, capture_output=True, text=True,
                          timeout=timeout, env=env)


def now_ms():
    return time.time_ns() // 1_000_000


def pid_alive(pid):
    """进程是否仍存活；僵尸进程按已退出处理。"""
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    result = run(["ps", "-p", str(pid), "-o", "stat="], timeout=10)
    return result.returncode == 0 and "Z" not in result.stdout


def wait_exit(pid, timeout=EXIT_TIMEOUT):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if not pid_alive(pid):
            return True
        time.sleep(0.05)
    return not pid_alive(pid)


def url_to_path(url):
    """把 openURLs 收到的 file:// URL 还原为路径；非 file URL 返回 None。"""
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme != "file":
        return None
    return urllib.parse.unquote(parsed.path)


def kill_probe_instances():
    """清理上次失败运行遗留的同 bundle 探针；属于清理，不作为场景证据。"""
    pattern = "AlineM5WindowProbe.app/Contents/MacOS/m5-window-probe"
    run(["pkill", "-f", pattern], timeout=10)
    deadline = time.monotonic() + 2.0
    while time.monotonic() < deadline:
        remaining = run(["pgrep", "-f", pattern], timeout=10)
        if not remaining.stdout.strip():
            return
        time.sleep(0.05)


class Cua:
    """cua-driver 调用器；每次调用原文落在证据目录的 calls/ 下。"""

    def __init__(self, evidence):
        self.evidence = evidence
        self.serial = 0
        (evidence / "calls").mkdir(parents=True, exist_ok=True)

    def call(self, tool, args, note=""):
        self.serial += 1
        try:
            result = subprocess.run([CUA, "call", tool, json.dumps(args)],
                                    text=True, capture_output=True, timeout=180)
        except subprocess.TimeoutExpired as error:
            raise DriverError(f"cua-driver {tool} 超时：{error}") from error
        text = result.stdout + result.stderr
        write_text(self.evidence / "calls" / f"{self.serial:03d}-{tool}.txt",
                   f"# {note}\n# args: {json.dumps(args, ensure_ascii=False)}\n{text}")
        if result.returncode != 0:
            raise DriverError(f"cua-driver {tool} 失败：{text[:400]}")
        return text

    def json(self, tool, args, note=""):
        text = self.call(tool, args, note)
        start = text.find("{")
        try:
            return json.loads(text[start:])
        except (ValueError, json.JSONDecodeError):
            raise DriverError(f"无法解析 {tool} 返回：{text[:400]}")


def app_entry(cua, bundle_id):
    apps = cua.json("list_apps", {}, "列出应用").get("apps") or []
    for app in apps:
        if app.get("bundle_id") == bundle_id:
            return app
    return None


def app_windows(cua, pid):
    return cua.json("list_windows", {"pid": pid}, "列出窗口").get("windows") or []


def main_window(cua, pid, timeout=EVENT_TIMEOUT):
    """探针主窗口：层 0、在屏、标题为探针名。"""
    deadline = time.monotonic() + timeout
    seen = []
    while time.monotonic() < deadline:
        seen = [window for window in app_windows(cua, pid)
                if window.get("layer") == 0 and window.get("is_on_screen")
                and window.get("title") == APP_NAME]
        if seen:
            return seen[0]
        time.sleep(0.1)
    raise DriverError(f"等待探针窗口超时：{[w.get('title') for w in app_windows(cua, pid)]}")


class ProbeCase:
    """一次探针进程及其证据文件；每次启动前清空证据。"""

    def __init__(self, name, bundle, temp_root, allow_close, quit_delay_ms):
        self.name = name
        self.bundle = bundle
        self.directory = temp_root / name
        self.directory.mkdir(parents=True)
        self.evidence_path = self.directory / "evidence.jsonl"
        self.config_path = self.directory / "probe.conf"
        self.allow_close = allow_close
        self.quit_delay_ms = quit_delay_ms
        self.pid = None
        self.window_id = None
        self.actions = []
        self._write_config()

    def _write_config(self):
        self.config_path.write_text(
            f"evidence={self.evidence_path}\n"
            f"allow_close={1 if self.allow_close else 0}\n"
            f"quit_delay_ms={self.quit_delay_ms}\n",
            encoding="utf-8")

    def note(self, action, **fields):
        self.actions.append({"action": action, "at_ms": now_ms(), **fields})

    def start(self, cua, files=()):
        # 同一 bundle 只允许一个实例；上一次失败运行可能留下仍存活的探针。
        kill_probe_instances()
        self.evidence_path.write_text("", encoding="utf-8")
        self.open_app(cua, files=files)
        started = self.wait_event(lambda event: event.get("event") == "started")
        self.pid = started["pid"]
        self.window_id = main_window(cua, self.pid)["window_id"]
        return self

    def open_app(self, cua, files=()):
        # `open` 经 LaunchServices 启动，不继承本进程环境；用 --env 把本次
        # 用例的证据配置交给新实例。应用已在运行时该参数被忽略。
        argv = ["open", "-a", str(self.bundle),
                "--env", f"ALINE_M5_WINDOW_PROBE_CONFIG={self.config_path}",
                *[str(path) for path in files]]
        self.note("open", argv=argv)
        result = run(argv, timeout=60)
        if result.returncode != 0:
            raise DriverError(f"open 失败：{result.stderr.strip()}")

    def events(self):
        if not self.evidence_path.exists():
            return []
        events = []
        for line in self.evidence_path.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                events.append(json.loads(line))
            except json.JSONDecodeError:
                # 探针逐行 flush，极少数情况下会读到半行；下一轮再读。
                continue
        return events

    def wait_event(self, predicate, timeout=EVENT_TIMEOUT, after=0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            events = self.events()
            for index in range(after, len(events)):
                if predicate(events[index]):
                    return events[index]
            time.sleep(0.05)
        raise DriverError(
            f"等待事件超时：{[e.get('event') for e in self.events()]}")

    def terminate(self, cua):
        """清理：SIGTERM，超时再 SIGKILL；不作为退出路径证据。"""
        if self.pid is None or not pid_alive(self.pid):
            return
        self.note("terminate", pid=self.pid)
        try:
            os.kill(self.pid, signal.SIGTERM)
        except ProcessLookupError:
            return
        if not wait_exit(self.pid, 2.0):
            try:
                os.kill(self.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            wait_exit(self.pid, 2.0)


def click_close_button(cua, case):
    # 关闭按钮没有 label/description，按 `query` 过滤会把整棵树滤空；读完整
    # 元素树并按 `AXCloseButton` 子角色匹配。
    state = cua.json(
        "get_window_state",
        {"pid": case.pid, "window_id": case.window_id, "session": SESSION,
         "include_screenshot": False, "tree_format": "elements",
         "max_elements": 200},
        "读取关闭按钮")
    button = next(
        (element for element in (state.get("elements") or [])
         if element.get("subrole") == "AXCloseButton"),
        None,
    )
    if button is None:
        raise DriverError("未找到关闭按钮：" + json.dumps(
            (state.get("elements") or [])[:6], ensure_ascii=False)[:600])
    token = button["element_token"]
    case.note("click_close", token=token)
    cua.call("click", {"pid": case.pid, "window_id": case.window_id,
                       "session": SESSION, "element_token": token},
             "点击窗口关闭按钮")


def press_keys(cua, case, keys):
    for key in keys:
        case.note("press_key", key=key)
        cua.call("press_key", {"pid": case.pid, "window_id": case.window_id,
                               "session": SESSION, "key": key},
                 f"取消关窗后输入 {key}")


def quit_via_menu(cua, case):
    args = {"pid": case.pid, "window_id": case.window_id, "session": SESSION,
            "path": QUIT_MENU_PATH}
    case.note("invoke_menu", path=QUIT_MENU_PATH)
    try:
        cua.call("invoke_menu", {**args, "delivery_mode": "background"},
                 "经应用菜单退出")
    except DriverError:
        case.note("invoke_menu_retry", path=QUIT_MENU_PATH)
        cua.call("invoke_menu", {**args, "delivery_mode": "foreground"},
                 "经应用菜单退出（前台重试）")


def quit_via_cmd_q(cua, case):
    args = {"pid": case.pid, "window_id": case.window_id, "session": SESSION,
            "keys": ["cmd", "q"]}
    case.note("hotkey", keys=["cmd", "q"])
    try:
        cua.call("hotkey", {**args, "delivery_mode": "background"}, "按 Cmd+Q")
    except DriverError:
        case.note("hotkey_retry", keys=["cmd", "q"])
        cua.call("hotkey", {**args, "delivery_mode": "foreground"},
                 "按 Cmd+Q（前台重试）")


def dock_quit_via_system_events(dock_name):
    """经 Dock 图标的右键菜单退出；返回 (是否已投递, 记录)。

    走 System Events 的 AXShowMenu，与 M2 驱动同一无障碍通道。Dock 项目的
    ``description`` 是通用文案（如「应用程序的程序坞项目」），按 ``name``
    （即 .app 包名去扩展名）匹配；菜单项名按中文「退出」与英文「Quit」匹配。
    菜单不可用、点击失败等一律作为记录返回，不在这里静默改走别的通道。
    """
    script = f'''
tell application "System Events"
    tell process "Dock"
        repeat with dockItem in (UI elements of list 1)
            set itemName to ""
            try
                set itemName to name of dockItem as text
            end try
            if itemName contains "{dock_name}" then
                try
                    perform action "AXShowMenu" of dockItem
                on error errMsg
                    return "show-menu-failed: " & errMsg
                end try
                delay 0.8
                try
                    set dockMenu to menu 1 of dockItem
                on error errMsg
                    return "menu-unavailable: " & errMsg
                end try
                repeat with menuItem in (menu items of dockMenu)
                    set menuName to ""
                    try
                        set menuName to name of menuItem as text
                    end try
                    if menuName is "退出" or menuName is "Quit" then
                        try
                            click menuItem
                            return "quit"
                        on error errMsg
                            return "click-failed: " & errMsg
                        end try
                    end if
                end repeat
                return "no-quit-item"
            end if
        end repeat
        return "not-found"
    end tell
end tell
'''
    try:
        result = run(["osascript", "-e", script], timeout=30)
    except subprocess.TimeoutExpired:
        return False, {"timeout": True}
    record = {"returncode": result.returncode, "stdout": result.stdout.strip(),
              "stderr": result.stderr.strip()}
    return result.returncode == 0 and result.stdout.strip() == "quit", record


def quit_via_apple_event(bundle_id):
    script = f'tell application id "{bundle_id}" to quit'
    try:
        return run(["osascript", "-e", script], timeout=30)
    except subprocess.TimeoutExpired:
        return subprocess.CompletedProcess(
            ["osascript", "-e", script], 124, "", "osascript 超时")


def build_probe(evidence):
    """按工作区锁定的 gpui-pre 构建探针；失败直接终止。"""
    command = ["cargo", "build", "--manifest-path", str(MANIFEST)]
    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = str(ROOT / "target")
    result = run(command, timeout=1800, env=env)
    write_text(evidence / "probe-build.log",
               "$ " + " ".join(command) + "\n" + result.stdout + result.stderr)
    if result.returncode != 0 or not BINARY.is_file():
        raise DriverError(f"探针构建失败（退出码 {result.returncode}）")


def make_bundle(temp_root):
    bundle = temp_root / "AlineM5WindowProbe.app"
    macos = bundle / "Contents" / "MacOS"
    macos.mkdir(parents=True)
    shutil.copy2(BINARY, macos / "m5-window-probe")
    (bundle / "Contents" / "Info.plist").write_text(
        """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>m5-window-probe</string>
  <key>CFBundleIdentifier</key><string>com.aline.m5-window-probe</string>
  <key>CFBundleName</key><string>Aline M5 Window Probe</string>
  <key>CFBundleDisplayName</key><string>Aline M5 Window Probe</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
""", encoding="utf-8")
    return bundle


def make_fixtures(temp_root):
    fixtures = temp_root / "fixtures"
    fixtures.mkdir()
    cold = fixtures / "冷 打开.md"
    cold.write_text("# 冷打开\n", encoding="utf-8")
    hot = fixtures / "hot-open.md"
    hot.write_text("# 热打开\n", encoding="utf-8")
    drag_folder = temp_root / "拖入夹具"
    drag_folder.mkdir()
    drag = drag_folder / "拖入 目标.md"
    drag.write_text("# 拖入\n", encoding="utf-8")
    return {"cold": cold, "hot": hot, "drag_folder": drag_folder, "drag": drag}


def check(checks, check_id, ok, detail, facts=None, required=True):
    checks.append({"id": check_id, "required": required,
                   "status": "pass" if ok else "fail",
                   "detail": detail, "facts": facts or {}})


def scenario_record(case, facts):
    return {"id": case.name, "allow_close": case.allow_close,
            "quit_delay_ms": case.quit_delay_ms, "pid": case.pid,
            "actions": case.actions, "events": case.events(), "facts": facts}


def close_button_scenario(cua, case, checks, facts, allow):
    """点关闭按钮；allow=false 时验证取消与继续编辑，allow=true 时验证关窗。"""
    before = len(case.events())
    click_close_button(cua, case)
    closed = case.wait_event(
        lambda event: event.get("event") == "should_close", after=before)
    facts["should_close"] = closed
    if not allow:
        time.sleep(0.3)
        windows = [window for window in app_windows(cua, case.pid)
                   if window.get("layer") == 0 and window.get("is_on_screen")
                   and window.get("title") == APP_NAME]
        facts["windows_after_cancel"] = [w.get("window_id") for w in windows]
        press_keys(cua, case, ["a", "b", "c"])
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            keystrokes = [event for event in case.events()
                          if event.get("event") == "keystroke"
                          and event.get("ts_ms", 0) >= closed.get("ts_ms", 0)]
            if len(keystrokes) >= 3:
                break
            time.sleep(0.05)
        keystrokes = [event for event in case.events()
                      if event.get("event") == "keystroke"
                      and event.get("ts_ms", 0) >= closed.get("ts_ms", 0)]
        facts["keystrokes_after_cancel"] = keystrokes
        counts = [event.get("keys") for event in keystrokes]
        check(checks, "close_cancel_keeps_window",
              closed.get("allow") is False and bool(windows),
              f"windowShouldClose 返回 allow={closed.get('allow')}，"
              f"窗口 {'仍在' if windows else '消失'}")
        check(checks, "editing_after_close_cancel",
              len(keystrokes) >= 3
              and all(isinstance(count, int) for count in counts)
              and counts == sorted(counts),
              f"取消后收到 {len(keystrokes)} 次按键，视图计数 {counts}")
    else:
        window_closed = case.wait_event(
            lambda event: event.get("event") == "window_closed", after=before)
        facts["window_closed"] = window_closed
        time.sleep(0.3)
        windows = [window for window in app_windows(cua, case.pid)
                   if window.get("layer") == 0 and window.get("is_on_screen")]
        facts["windows_after_close"] = [w.get("window_id") for w in windows]
        check(checks, "close_allowed_closes_window",
              closed.get("allow") is True and not windows
              and pid_alive(case.pid),
              f"windowShouldClose 返回 allow={closed.get('allow')}，"
              f"window_closed 已回调，剩余窗口 {len(windows)}，进程仍存活")


def quit_scenario(cua, case, facts, sender):
    """等待退出回调、处理协程与进程退出；记录时序。"""
    quit_action = None
    if sender in ("menu", "cmd_q"):
        action_name = "quit_action"
        quit_action = case.wait_event(
            lambda event: event.get("event") == action_name)
        facts["quit_action"] = quit_action
    app_quit = case.wait_event(lambda event: event.get("event") == "app_quit")
    facts["app_quit"] = app_quit
    exited = wait_exit(case.pid)
    facts["exited"] = exited
    facts["exit_at_ms"] = now_ms()
    done = [event for event in case.events()
            if event.get("event") == "app_quit_handler_done"]
    facts["handler_done"] = done
    if quit_action is not None:
        facts["quit_action_to_app_quit_ms"] = (
            app_quit.get("ts_ms", 0) - quit_action.get("ts_ms", 0))
    facts["app_quit_to_exit_ms"] = facts["exit_at_ms"] - app_quit.get("ts_ms", 0)
    return quit_action, app_quit, exited, done


def scenario_main(cua, bundle, temp_root, fixtures, checks):
    case = ProbeCase("main", bundle, temp_root, allow_close=False, quit_delay_ms=0)
    facts = {}
    try:
        case.start(cua, files=[fixtures["cold"]])
        started = next(event for event in case.events()
                       if event.get("event") == "started")
        cold = case.wait_event(
            lambda event: event.get("event") == "open_urls"
            and any(url_to_path(url) == str(fixtures["cold"].resolve())
                    for url in event.get("urls", [])))
        opened = case.wait_event(lambda event: event.get("event") == "window_opened")
        facts["cold"] = {"started": started, "open_urls": cold, "window_opened": opened}
        check(checks, "cold_open_urls",
              cold["urls"] and url_to_path(cold["urls"][0]) == str(fixtures["cold"].resolve()),
              f"冷启动收到 {cold['urls']}，解码后与夹具路径一致",
              {"started_to_open_urls_ms": cold["ts_ms"] - started["ts_ms"],
               "open_urls_to_window_opened_ms": opened["ts_ms"] - cold["ts_ms"]})

        before = len(case.events())
        case.open_app(cua, files=[fixtures["hot"]])
        hot = case.wait_event(
            lambda event: event.get("event") == "open_urls"
            and any(url_to_path(url) == str(fixtures["hot"].resolve())
                    for url in event.get("urls", [])), after=before)
        facts["hot"] = hot
        check(checks, "hot_open_urls",
              url_to_path(hot["urls"][0]) == str(fixtures["hot"].resolve()),
              f"运行中再次打开收到 {hot['urls']}")

        before = len(case.events())
        case.open_app(cua)
        time.sleep(1.2)
        reopens = [event for event in case.events()[before:]
                   if event.get("event") == "reopen"]
        app = app_entry(cua, BUNDLE_ID)
        facts["reopen_with_visible_window"] = reopens
        facts["active_after_open"] = app.get("active") if app else None
        check(checks, "reactivation_activates_without_reopen",
              not reopens and bool(app and app.get("active")),
              f"有可见窗口时 open -a 不回调 reopen（{len(reopens)} 次），"
              f"应用 active={app.get('active') if app else None}")

        close_button_scenario(cua, case, checks, facts, allow=False)

        quit_via_menu(cua, case)
        quit_action, _app_quit, exited, _done = quit_scenario(
            cua, case, facts, sender="menu")
        check(checks, "menu_quit_notifies_and_exits",
              quit_action is not None and exited,
              f"菜单项触发 quit_action，app_quit 已回调，进程退出={exited}",
              {"quit_action_to_app_quit_ms": facts.get("quit_action_to_app_quit_ms"),
               "app_quit_to_exit_ms": facts.get("app_quit_to_exit_ms")})
        return scenario_record(case, facts)
    finally:
        case.terminate(cua)


def scenario_close_reopen(cua, bundle, temp_root, fixtures, checks):
    case = ProbeCase("close-reopen", bundle, temp_root, allow_close=True, quit_delay_ms=0)
    facts = {}
    try:
        case.start(cua, files=[fixtures["hot"]])
        close_button_scenario(cua, case, checks, facts, allow=True)

        before = len(case.events())
        case.open_app(cua)
        reopen = case.wait_event(
            lambda event: event.get("event") == "reopen", after=before)
        app = app_entry(cua, BUNDLE_ID)
        facts["reopen"] = reopen
        facts["active_after_reopen"] = app.get("active") if app else None
        check(checks, "reopen_without_visible_window",
              reopen is not None,
              f"无可见窗口时 open -a 回调 reopen，应用 active="
              f"{app.get('active') if app else None}")
        return scenario_record(case, facts)
    finally:
        case.terminate(cua)


def scenario_cmd_q(cua, bundle, temp_root, fixtures, checks, name, delay_ms,
                   require_handler_done, check_id):
    case = ProbeCase(name, bundle, temp_root, allow_close=False,
                     quit_delay_ms=delay_ms)
    facts = {}
    try:
        case.start(cua, files=[fixtures["hot"]])
        quit_via_cmd_q(cua, case)
        quit_action, app_quit, exited, done = quit_scenario(
            cua, case, facts, sender="cmd_q")
        facts["delay_ms"] = delay_ms
        check(checks, check_id,
              quit_action is not None and exited,
              f"Cmd+Q 触发 quit_action，app_quit 已回调，进程退出={exited}",
              {"app_quit_to_exit_ms": facts.get("app_quit_to_exit_ms")})
        if require_handler_done:
            check(checks, "quit_handler_short_delay_completes",
                  bool(done),
                  f"退出处理协程等待 {delay_ms}ms 后完成"
                  if done else f"退出处理协程等待 {delay_ms}ms 未完成",
                  {"app_quit_to_exit_ms": facts.get("app_quit_to_exit_ms")})
        else:
            capped = (not done
                      and facts.get("app_quit_to_exit_ms", 0) >= SHUTDOWN_TIMEOUT_MS - 20
                      and facts.get("app_quit_to_exit_ms", 0) < delay_ms)
            check(checks, "quit_delay_capped_at_shutdown_timeout",
                  capped,
                  f"处理协程要求 {delay_ms}ms，未完成={not done}，"
                  f"app_quit 到退出 {facts.get('app_quit_to_exit_ms')}ms"
                  f"（SHUTDOWN_TIMEOUT={SHUTDOWN_TIMEOUT_MS}ms，退出不可取消）",
                  {"app_quit_to_exit_ms": facts.get("app_quit_to_exit_ms"),
                   "handler_done": bool(done)})
        return scenario_record(case, facts)
    finally:
        case.terminate(cua)


def scenario_dock_quit(cua, bundle, temp_root, fixtures, checks):
    case = ProbeCase("dock-quit", bundle, temp_root, allow_close=False, quit_delay_ms=0)
    facts = {}
    try:
        case.start(cua, files=[fixtures["hot"]])
        # Dock 项目的 name 是包名去扩展名（如 AlineM5WindowProbe），不是显示名。
        used_dock_ui, dock_record = dock_quit_via_system_events(bundle.stem)
        facts["dock_ui"] = dock_record
        app_quit = None
        if used_dock_ui:
            try:
                app_quit = case.wait_event(
                    lambda event: event.get("event") == "app_quit")
            except DriverError:
                app_quit = None
            facts["app_quit"] = app_quit
            facts["exited"] = wait_exit(case.pid)
            facts["exit_at_ms"] = now_ms()
        else:
            # Dock 菜单路由失败即 Dock 退出检查失败；这里只把同一
            # kAEQuitApplication 通道的结果记为非必需诊断，不用它顶替结论。
            result = quit_via_apple_event(BUNDLE_ID)
            facts["apple_event"] = {"returncode": result.returncode,
                                    "stdout": result.stdout, "stderr": result.stderr}
            try:
                diagnostic_quit = case.wait_event(
                    lambda event: event.get("event") == "app_quit", timeout=5)
            except DriverError:
                diagnostic_quit = None
            diagnostic_exited = wait_exit(case.pid, 5)
            facts["apple_event_app_quit"] = diagnostic_quit is not None
            facts["apple_event_exited"] = diagnostic_exited
            check(checks, "dock_quit_apple_event_diagnostic",
                  diagnostic_quit is not None and diagnostic_exited,
                  f"Dock 菜单路由未投递（{dock_record.get('stdout') or dock_record.get('stderr')}）；"
                  f"同一 kAEQuitApplication 通道 app_quit="
                  f"{diagnostic_quit is not None}，进程退出={diagnostic_exited}",
                  required=False)
        check(checks, "dock_quit_notifies_and_exits",
              used_dock_ui and app_quit is not None and bool(facts.get("exited")),
              f"Dock 菜单路由投递={used_dock_ui}，app_quit="
              f"{app_quit is not None}，进程退出={facts.get('exited')}")
        return scenario_record(case, facts)
    finally:
        case.terminate(cua)


def find_finder_window(cua, folder):
    finder = app_entry(cua, "com.apple.finder")
    if not finder or not finder.get("pid"):
        raise DriverError("Finder 进程不可寻址")
    deadline = time.monotonic() + EVENT_TIMEOUT
    seen = []
    while time.monotonic() < deadline:
        seen = [window for window in app_windows(cua, finder["pid"])
                if window.get("layer") == 0 and window.get("is_on_screen")
                and folder.name in (window.get("title") or "")]
        if seen:
            return finder["pid"], seen[0]
        time.sleep(0.1)
    raise DriverError(f"等待 Finder 窗口超时：{[w.get('title') for w in seen]}")


def element_center(state, needle):
    """在结构化元素里找含 needle 的行，返回 token 与屏幕坐标中心（点）。

    ``frame`` 是屏幕坐标（点），与 ``list_windows`` 的窗口 bounds 同一空间；
    ``screenshot_frame`` 只在请求窗口截图时出现，不能作为拖放的前提。
    调用方按 ``scale_factor`` 换算成桌面像素。
    """
    elements = state.get("elements") or []
    for element in elements:
        if needle not in json.dumps(element, ensure_ascii=False):
            continue
        frame = element.get("frame") or {}
        x = frame.get("x")
        y = frame.get("y")
        width = frame.get("w")
        height = frame.get("h")
        if None in (x, y, width, height):
            continue
        return element.get("element_token"), (x + width / 2, y + height / 2)
    raise DriverError(f"元素 {needle!r} 没有屏幕坐标："
                      f"{json.dumps(elements[:4], ensure_ascii=False)[:600]}")


def scenario_file_drop(cua, bundle, temp_root, fixtures, checks):
    case = ProbeCase("file-drop", bundle, temp_root, allow_close=False, quit_delay_ms=0)
    facts = {}
    try:
        case.start(cua)
        run(["open", str(fixtures["drag_folder"])], timeout=60)
        finder_pid, finder_window = find_finder_window(cua, fixtures["drag_folder"])
        # cua 的 AX 设框对访达窗口返回 unverifiable（实测窗口未移动），改用
        # Finder 自身的 AppleScript bounds，再用窗口列表读回实际位置。
        folder_name = fixtures["drag_folder"].name
        expected = (80, 160, 720, 580)
        script = (f'tell application "Finder" to set bounds of window '
                  f'"{folder_name}" to '
                  f'{{{expected[0]}, {expected[1]}, {expected[2]}, {expected[3]}}}')
        result = run(["osascript", "-e", script], timeout=30)
        if result.returncode != 0:
            raise DriverError("无法摆放 Finder 窗口：" + result.stderr.strip()[:300])
        finder_window = next(
            window for window in app_windows(cua, finder_pid)
            if window.get("window_id") == finder_window["window_id"])
        finder_bounds = finder_window.get("bounds") or {}
        if (round(finder_bounds.get("x", 0)), round(finder_bounds.get("y", 0))) != (
                expected[0], expected[1]):
            raise DriverError(f"Finder 窗口未按预期摆放：{finder_bounds}")
        probe_window = main_window(cua, case.pid)
        probe_x = round(finder_bounds["x"] + finder_bounds["width"] + 40)
        cua.call("set_window_frame",
                 {"pid": case.pid, "window_id": probe_window["window_id"],
                  "x": probe_x, "y": 160, "width": 520, "height": 352},
                 "把探针窗口移到 Finder 右侧")
        probe_bounds = main_window(cua, case.pid).get("bounds") or {}
        if probe_bounds.get("x", 0) < finder_bounds["x"] + finder_bounds["width"]:
            raise DriverError(
                f"拖入场景窗口重叠：Finder {finder_bounds}，探针 {probe_bounds}")
        state = cua.json(
            "get_window_state",
            {"pid": finder_pid, "window_id": finder_window["window_id"],
             "session": SESSION, "query": fixtures["drag"].name,
             "include_screenshot": False, "tree_format": "elements",
             "max_elements": 400},
            "读取 Finder 夹具图标")
        token, (screen_x, screen_y) = element_center(state, fixtures["drag"].name)
        facts["finder"] = {"pid": finder_pid, "window_id": finder_window["window_id"],
                           "token": token, "screen_point": [screen_x, screen_y]}
        desktop = cua.json(
            "get_desktop_state",
            {"screenshot_out_file": str(case.directory / "desktop.png"),
             "max_image_dimension": 200},
            "读取桌面坐标空间")
        scale = desktop.get("scale_factor") or 2.0
        from_x = screen_x * scale
        from_y = screen_y * scale
        to_x = (probe_bounds["x"] + probe_bounds["width"] / 2) * scale
        to_y = (probe_bounds["y"] + probe_bounds["height"] / 2) * scale
        facts["drag"] = {"scale": scale, "from": [from_x, from_y],
                         "to": [to_x, to_y]}
        before = len(case.events())
        case.note("drag", **facts["drag"])
        drag_args = {"scope": "desktop", "from_x": from_x, "from_y": from_y,
                     "to_x": to_x, "to_y": to_y, "duration_ms": 1200}
        try:
            cua.call("drag", {**drag_args, "delivery_mode": "background"},
                     "从 Finder 拖入探针窗口")
        except DriverError:
            # 拖放起点位于后台的访达窗口，桌面通道拒绝以免移动用户指针；
            # 与菜单/快捷键路径一致，改用前台通道重试。
            case.note("drag_retry", **facts["drag"])
            cua.call("drag", {**drag_args, "delivery_mode": "foreground"},
                     "从 Finder 拖入探针窗口（前台重试）")
        drop = case.wait_event(lambda event: event.get("event") == "drop",
                               after=before, timeout=15)
        facts["drop"] = drop
        paths = drop.get("paths") or []
        check(checks, "native_file_drop",
              any(Path(path).resolve() == fixtures["drag"].resolve()
                  for path in paths),
              f"拖入后收到 drop，路径 {paths}")
        return scenario_record(case, facts)
    finally:
        case.terminate(cua)


def summary_text(report):
    lines = [
        "# M5 任务 1.2 真窗生命周期探针",
        "",
        f"- 运行时间：{report['started_at']}",
        f"- 系统：macOS {report['os_version']}",
        f"- 探针构建：{report['probe_build']}",
        f"- 临时根：{report['fixtures']['temp_root']}",
        f"- 应用包：{report['fixtures']['bundle']}",
        "",
        "| 场景 | 观察到的回调 | 关键时序 |",
        "| --- | --- | --- |",
    ]
    for scenario in report["scenarios"]:
        callbacks = []
        for event in scenario["events"]:
            name = event.get("event")
            if name not in callbacks:
                callbacks.append(name)
        timing = []
        for key, value in (scenario.get("facts") or {}).items():
            if key.endswith("_ms") and isinstance(value, (int, float)):
                timing.append(f"{key}={value}ms")
        lines.append(f"| {scenario['id']} | {'、'.join(callbacks)} | "
                     f"{'；'.join(timing) or '—'} |")
    lines += [
        "",
        "| 检查 | 必需 | 结果 | 说明 |",
        "| --- | --- | --- | --- |",
    ]
    for check_item in report["checks"]:
        required = "是" if check_item.get("required", True) else "否"
        lines.append(f"| {check_item['id']} | {required} | "
                     f"{check_item['status']} | {check_item['detail']} |")
    summary = report["summary"]
    lines += [
        "",
        f"结论：必需检查 {summary['passed']}/{summary['required']} 通过"
        + ("。" if summary["ok"] else "；存在失败项，任务按 partial 记录。"),
    ]
    if summary.get("filtered"):
        filter_text = report.get("filter") or {}
        lines += [
            "",
            f"注意：本次为场景子集运行（only={filter_text.get('only')}，"
            f"skip={filter_text.get('skip')}），不作为任务 1.2 的完整结论。",
        ]
    lines.append("")
    return "\n".join(lines)


def parse_scenario_filter(argv):
    """解析 --only/--skip；便于屏幕锁定或单场景排障时只跑可用子集。"""
    only = None
    skip = set()
    index = 0
    while index < len(argv):
        option = argv[index]
        if option in ("--only", "--skip") and index + 1 < len(argv):
            names = {name.strip() for name in argv[index + 1].split(",") if name.strip()}
            if option == "--only":
                only = names
            else:
                skip |= names
            index += 2
            continue
        raise SystemExit(f"用法：{argv[0] if argv else 'probe'} [--only 名称,名称] "
                         "[--skip 名称,名称]")
    return only, skip


def main():
    only, skip = parse_scenario_filter(sys.argv[1:])
    if platform.system() != "Darwin":
        print("本探针仅支持 macOS", file=sys.stderr)
        return 2
    if CUA is None:
        print("缺少 cua-driver，无法投递真实输入", file=sys.stderr)
        return 2
    if shutil.which("cargo") is None:
        print("缺少 cargo，无法构建探针", file=sys.stderr)
        return 2
    if shutil.which("osascript") is None:
        print("缺少 osascript，无法走 AppleEvent 退出", file=sys.stderr)
        return 2

    started_at = datetime.now().astimezone().isoformat(timespec="seconds")
    directory = output_directory(CHECK_NAME)
    temp_root = Path(tempfile.mkdtemp(prefix="aline-m5-window-"))
    cua = Cua(directory)
    try:
        build_probe(directory)
        bundle = make_bundle(temp_root)
        fixtures = make_fixtures(temp_root)
        checks = []
        scenarios = []

        scenario_functions = [
            ("main", lambda: scenario_main(cua, bundle, temp_root, fixtures, checks)),
            ("close-reopen",
             lambda: scenario_close_reopen(cua, bundle, temp_root, fixtures, checks)),
            ("cmd-q-quick",
             lambda: scenario_cmd_q(cua, bundle, temp_root, fixtures, checks,
                                    "cmd-q-quick", 100, True, "cmd_q_quit")),
            ("cmd-q-timeout",
             lambda: scenario_cmd_q(cua, bundle, temp_root, fixtures, checks,
                                    "cmd-q-timeout", 600, False,
                                    "cmd_q_quit_delay_capped")),
            ("dock-quit",
             lambda: scenario_dock_quit(cua, bundle, temp_root, fixtures, checks)),
            ("file-drop",
             lambda: scenario_file_drop(cua, bundle, temp_root, fixtures, checks)),
        ]
        known = {name for name, _ in scenario_functions}
        unknown = (only or set()) - known
        if unknown:
            raise SystemExit(f"未知场景：{sorted(unknown)}；可用：{sorted(known)}")
        for name, scenario_function in scenario_functions:
            if (only is not None and name not in only) or name in skip:
                continue
            try:
                scenarios.append(scenario_function())
            except DriverError as error:
                checks.append({"id": f"scenario_{name}",
                               "required": True, "status": "fail",
                               "detail": str(error), "facts": {}})

        required = [check_item for check_item in checks
                    if check_item.get("required", True)]
        failed = [check_item for check_item in required
                  if check_item.get("status") != "pass"]
        filtered = only is not None or bool(skip)
        report = {
            "probe": "m5-window-lifecycle",
            "task": "m5-application-shell/1.2",
            "platform": "macos",
            "os_version": platform.mac_ver()[0],
            "started_at": started_at,
            "probe_build": "cargo build --manifest-path scripts/fixtures/m5-window-probe/Cargo.toml",
            "fixtures": {
                "temp_root": str(temp_root),
                "bundle": str(bundle),
                "cold": str(fixtures["cold"]),
                "hot": str(fixtures["hot"]),
                "drag": str(fixtures["drag"]),
            },
            "scenarios": scenarios,
            "checks": checks,
            "filter": {"only": sorted(only) if only else None,
                       "skip": sorted(skip)},
            "summary": {
                "required": len(required),
                "passed": len(required) - len(failed),
                "failed": len(failed),
                "ok": not failed,
                "filtered": filtered,
            },
        }
        write_json(directory / "probe.json", report)
        write_text(directory / "summary.md", summary_text(report))
        for check_item in checks:
            print(f"[{check_item['status']}] {check_item['id']}: {check_item['detail']}")
        print(f"证据目录: {display_path(directory)}")
        # 子集运行即使所选检查全过也不能作为任务完成证据。
        return 0 if not failed and not filtered else 1
    except DriverError as error:
        write_text(directory / "failure.txt", str(error))
        print(f"探针驱动失败: {error}", file=sys.stderr)
        return 1
    finally:
        kill_probe_instances()
        shutil.rmtree(temp_root, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
