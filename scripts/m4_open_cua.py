#!/usr/bin/env python3
"""M4 原生取证：经 cua-driver 打开真实窗口的夹具文件（共享打开流程）。

系统的打开面板是应用自身的前面板服务窗口，不是应用的 key window：
- Orca 的前台投递只覆盖应用主窗口（`--restore-window` 与 `--window-id`
  同时给出必然被判「目标窗口未聚焦」，只给其一按键又会落到主窗口而不是
  面板）；
- System Events 的按键只发给 key window：面板不提前（AXRaise）时「前往
  文件夹」弹层不会打开，弹层出现后回车也未必被面板接收。

cua-driver 能按面板自身的窗口号投递按键，同一流程已在任务 5.1 的主题预览
取证中稳定通过，因此 M4 的夹具打开统一走它。当前系统上「前往文件夹」是独立
的 AXSheet 窗口（`[id=GoToWindow]`），路径框不在面板窗口的树里，需要按该
窗口号写入；导航后点面板的打开按钮确认。面板标题不含夹具名时判失败。
"""

import json
import os
import re
import subprocess
import time

from evidence_paths import write_text

SESSION = "m4open"
# 隔离 HOME 运行时（如恢复取证）cua-driver 找不到默认守护进程套接字，
# 由调用方显式给出真实套接字路径。
SOCKET_ENV = "ALINE_CUA_SOCKET"
PATH_FIELD = re.compile(r'\[(\d+)\]\s+AXTextField[^\n]*\[id=PathTextField(?:\s|\])')
OK_BUTTON = re.compile(r'\[(\d+)\]\s+AXButton[^\n]*\[id=OKButton(?:\s|\])')


class DriverError(RuntimeError):
    """cua-driver 调用失败或面板流程未达成。"""


class Cua:
    """cua-driver 调用器；调用记录写入证据目录的 calls 子目录。"""

    def __init__(self, evidence):
        self.evidence = evidence
        self.serial = 0
        (evidence / "calls").mkdir(parents=True, exist_ok=True)

    def call(self, tool, args, note=""):
        self.serial += 1
        argv = ["cua-driver", "call"]
        socket = os.environ.get(SOCKET_ENV)
        if socket:
            argv += ["--socket", socket]
        argv += [tool, json.dumps(args)]
        result = subprocess.run(argv,
                                text=True, capture_output=True, timeout=120)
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
            value, _ = json.JSONDecoder().raw_decode(text[start:])
        except (ValueError, json.JSONDecodeError):
            raise DriverError(f"无法解析 {tool} 返回：{text[:400]}")
        return value


def windows(cua, pid):
    return cua.json("list_windows", {"pid": pid}, "列出窗口").get("windows") or []


def cua_for(driver):
    """按驱动实例缓存 cua-driver 调用器，调用记录落在同一证据目录。"""
    cua = getattr(driver, "_m4_cua", None)
    if cua is None:
        cua = Cua(driver.evidence)
        setattr(driver, "_m4_cua", cua)
    return cua


def wait_window(cua, pid, accept, timeout=20.0):
    deadline = time.monotonic() + timeout
    seen = []
    while time.monotonic() < deadline:
        seen = windows(cua, pid)
        for window in seen:
            if accept(window):
                return window
        time.sleep(0.3)
    raise DriverError(f"等待窗口超时：{[w.get('title') for w in seen]}")


def main_window(cua, pid):
    """应用主窗口：在屏且宽度足够大的那个窗口。"""
    return wait_window(cua, pid, lambda w: w.get("is_on_screen")
                       and (w.get("bounds") or {}).get("width", 0) > 400, 25.0)


def window_state(cua, pid, window_id, note):
    return cua.json("get_window_state", {
        "pid": pid, "window_id": window_id, "session": SESSION, "max_elements": 300,
        "include_screenshot": False}, note)


def find_path_field(cua, pid, window_ids):
    """在给定窗口里找前往文件夹的路径框；返回（窗口号, 状态, 匹配）。"""
    for window_id in window_ids:
        state = window_state(cua, pid, window_id, f"读取窗口 {window_id}")
        field = PATH_FIELD.search(state.get("tree_markdown") or "")
        if field:
            return window_id, state, field
    return None


def open_document(cua, pid, document):
    """经系统打开面板打开夹具；面板标题不含夹具名时判失败。

    面板标题为 Open（中文系统为「打开」），同进程还有无标题的菜单栏辅助
    窗口，不能当作面板。「前往文件夹」在独立 AXSheet 窗口里，先查面板树，
    查不到再按新出现的窗口逐个找路径框。
    """
    before = {window["window_id"] for window in windows(cua, pid)}
    main = main_window(cua, pid)
    cua.call("bring_to_front", {"pid": pid, "window_id": main["window_id"]}, "前置主窗口")
    cua.call("hotkey", {"pid": pid, "window_id": main["window_id"], "keys": ["cmd", "o"],
                        "delivery_mode": "foreground"}, "打开文件面板")
    panel = wait_window(cua, pid, lambda window: window["window_id"] not in before
                        and (window.get("title") or "") in ("Open", "打开"), 25.0)
    panel_id = panel["window_id"]
    cua.call("hotkey", {"pid": pid, "window_id": panel_id, "keys": ["cmd", "shift", "g"],
                        "delivery_mode": "foreground"}, "前往文件夹")
    time.sleep(1.0)
    found = find_path_field(cua, pid, [panel_id])
    if found is None:
        deadline = time.monotonic() + 8.0
        while time.monotonic() < deadline and found is None:
            candidates = [window["window_id"] for window in windows(cua, pid)
                          if window["window_id"] not in before
                          and window["window_id"] not in (panel_id, main["window_id"])]
            found = find_path_field(cua, pid, candidates)
            if found is None:
                time.sleep(0.3)
    if found is None:
        raise DriverError("未找到前往文件夹的路径输入框")
    field_window_id, state, field = found
    cua.call("set_value", {"pid": pid, "window_id": field_window_id, "session": SESSION,
                           "element_token": f"{state['snapshot_id']}:{field.group(1)}",
                           "value": str(document)}, "写入夹具路径")
    time.sleep(0.4)
    cua.call("press_key", {"pid": pid, "window_id": field_window_id, "session": SESSION,
                           "key": "return", "delivery_mode": "foreground"}, "回车导航")
    time.sleep(1.5)
    state = window_state(cua, pid, panel_id, "读取面板")
    ok = OK_BUTTON.search(state.get("tree_markdown") or "")
    if ok:
        cua.call("click", {"pid": pid, "window_id": panel_id, "session": SESSION,
                           "element_token": f"{state['snapshot_id']}:{ok.group(1)}"},
                 "点击打开")
    else:
        cua.call("press_key", {"pid": pid, "window_id": panel_id, "session": SESSION,
                               "key": "return", "delivery_mode": "foreground"}, "回车打开")
    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline:
        if not any(window["window_id"] == panel_id for window in windows(cua, pid)):
            break
        time.sleep(0.3)
    else:
        raise DriverError("文件面板未关闭")
    if document.name not in {window.get("title") for window in windows(cua, pid)}:
        raise DriverError("窗口标题与夹具文件名不符")
