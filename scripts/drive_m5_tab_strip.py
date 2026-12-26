#!/usr/bin/env python3
"""M5 任务 3.2 真窗驱动：标签区滚动、右侧固定动作与标签列表。

在隔离 HOME 下启动一个真实窗口，逐项核对：

1. 冷启动一个空窗口；
2. 打开两个不同目录的同名 ``report.md``：标签主体分别带最短唯一父目录
   前缀，关闭按钮的无障碍名称随主体变化；
3. 打开超长文件名：标签宽度不超过上限，完整名称仍在可访问名称里；
4. 打开第四个文档后逐标签核对宽度（140–220）与高度（36）；
5. 在正文插入字符后，活动标签的无障碍描述出现「未保存」；等待自动保存
   后描述消失且磁盘内容包含插入字符；
6. 用真实鼠标点击未激活标签的关闭控件：只移除该标签，活动文档不变；
7. 点击列表按钮：面板顶部是「全部关闭」，条目在其下方，条目可访问名称
   带完整路径；按 Escape 收起；
8. 从列表激活长名标签；
9. 把窗口缩窄到 380 宽：动作按钮保持在右侧；键盘切到最后标签后该标签
   完整落在标签区可见范围内；再切一次回绕到第一个标签，第一个标签回到
   左边缘；
10. 列表顶部「全部关闭」关闭全部文档：窗口回到空文档态。

事实全部取自真实窗口的无障碍节点（角色、名称、描述、屏幕几何帧）、
窗口标题与磁盘内容；动作只经过 cua-driver 与合成点击器。运行产物写入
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
    Driver as WindowDriver,
    DriverError,
    real_cua_socket,
    sha256,
    wait_process,
)
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import (
    Cua,
    SESSION as OPEN_SESSION,
    DriverError as CuaError,
    windows,
)  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5tabs"
SOCKET_ENV = "ALINE_CUA_SOCKET"
LONG_NAME = (
    "a-very-long-document-name-that-keeps-going-and-going-to-probe-"
    "the-strip-width-limit.md"
)
TAB_MIN_WIDTH = 140.0
TAB_MAX_WIDTH = 220.0
TAB_BAR_HEIGHT = 36.0
NARROW_WIDTH = 380.0
NARROW_HEIGHT = 600.0
CLICK_INJECTOR = Path(__file__).resolve().parent / "inject_click.swift"


def now():
    return time.time()


class Driver(WindowDriver):
    """在多窗口驱动之上增加按名称/几何读取标签的能力。"""

    def state(self, window_id, note, *, screenshot=None, elements=False):
        args = {
            "pid": self.pid,
            "window_id": window_id,
            "session": SESSION,
            "max_elements": 600,
            "include_screenshot": screenshot is not None,
        }
        if elements:
            args["tree_format"] = "elements"
        if screenshot is not None:
            args["screenshot_out_file"] = str(self.evidence / screenshot)
        result = self.cua.json("get_window_state", args, note)
        payload = {
            "note": note,
            "snapshot_id": result.get("snapshot_id"),
            "window_title": result.get("window_title"),
        }
        if elements:
            payload["elements"] = result.get("elements")
        else:
            payload["tree_markdown"] = result.get("tree_markdown")
        write_json(self.evidence / "last-read.json", payload)
        return result

    def elements(self, window_id, note):
        return self.state(window_id, note, elements=True)

    def click_token(self, window_id, token, note):
        self.cua.call("click", {
            "pid": self.pid, "window_id": window_id, "session": SESSION,
            "element_token": token, "delivery_mode": "foreground",
        }, note)
        time.sleep(0.6)

    def press(self, window_id, key, note):
        self.cua.call("press_key", {
            "pid": self.pid, "window_id": window_id, "session": SESSION,
            "key": key, "delivery_mode": "foreground",
        }, note)
        time.sleep(0.4)

    def dismiss_extra_windows(self, main_id):
        for window in windows(self.cua, self.pid):
            if window["window_id"] == main_id or not window.get("is_on_screen"):
                # 不在屏上的幽灵面板拿不到焦点，强行投递只会失败。
                continue
            try:
                self.cua.call("press_key", {
                    "pid": self.pid, "window_id": window["window_id"],
                    "session": OPEN_SESSION, "key": "escape",
                    "delivery_mode": "foreground",
                }, "关闭遗留面板")
            except (DriverError, CuaError):
                pass
        time.sleep(0.5)

    def open_tab(self, window_id, document):
        """打开一个标签；面板流程偶发卡住时清理一次再重试。"""
        try:
            self.open_document(window_id, document)
        except (DriverError, CuaError) as first:
            self.step("打开流程重试", {"error": str(first)})
            self.dismiss_extra_windows(window_id)
            self.open_document(window_id, document)
        time.sleep(0.8)

    def tab_elements(self, state):
        return [element for element in state.get("elements") or []
                if element.get("role") == "AXRadioButton"
                and " — " in (element.get("label") or "")]

    def tab_labels(self, state):
        return [element.get("label") or "" for element in self.tab_elements(state)]

    def tab_by_path(self, state, path):
        for element in self.tab_elements(state):
            if str(path) in element.get("label", ""):
                return element
        listing = [element.get("label") for element in self.tab_elements(state)]
        raise DriverError(f"标签列表里没有 {path}：{listing}")

    def button(self, state, label):
        for element in state.get("elements") or []:
            if element.get("label") == label:
                return element
        raise DriverError(f"窗口里没有按钮 {label}")

    def close_button(self, state, title):
        label = "关闭 " + title
        for element in state.get("elements") or []:
            if element.get("label") == label:
                return element
        raise DriverError(f"窗口里没有关闭控件 {label}")

    def wait_tab_count(self, window_id, count, timeout=12.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            state = self.elements(window_id, f"等待标签数 {count}")
            seen = self.tab_labels(state)
            if len(seen) == count:
                return state
            time.sleep(0.3)
        raise DriverError(f"标签数仍为 {len(seen)}，期望 {count}："
                          + json.dumps([label.split(' — ')[0] for label in seen],
                                       ensure_ascii=False))


def compile_clicker(directory):
    binary = directory / "inject_click"
    result = subprocess.run(
        ["swiftc", str(CLICK_INJECTOR), "-o", str(binary)],
        capture_output=True, text=True, timeout=120)
    if result.returncode:
        raise DriverError(f"编译点击注入器失败：{result.stderr[:400]}")
    return binary


def sha256_file(_):
    return sha256(BINARY)


def fixture_files(directory):
    one = directory / "panel-one"
    two = directory / "panel-two"
    one.mkdir(parents=True)
    two.mkdir(parents=True)
    (one / "report.md").write_text("# 一\n\nfirst report\n", encoding="utf-8")
    (two / "report.md").write_text("# 二\n\nsecond report\n", encoding="utf-8")
    (one / LONG_NAME).write_text("# 长名\n\nlong name\n", encoding="utf-8")
    (directory / "notes.md").write_text("# 笔记\n\nnotes body\n", encoding="utf-8")


def screen_click(clicker, evidence, x, y, note):
    result = subprocess.run([str(clicker), str(round(x, 1)), str(round(y, 1))],
                            capture_output=True, text=True, timeout=20)
    write_text(evidence / "last-click.txt",
               f"# {note}\n({x:.1f}, {y:.1f})\n{result.stdout}{result.stderr}")
    if result.returncode:
        raise DriverError(f"点击注入失败：{result.stderr[:200]}")
    time.sleep(0.7)


def main():
    evidence = output_directory(CHECK_NAME)
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5-tabstrip-bin-"))
    driver = Driver(evidence, Path("/usr/bin/true"))
    # 主题安装逐段拒绝符号链接，隔离 HOME 使用真实目录。
    home = Path(tempfile.mkdtemp(prefix="aline-m5-tabstrip-home-")).resolve()
    (home / "Library" / "Application Support").mkdir(parents=True, exist_ok=True)
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-tabstrip-fixture-"))
    socket = real_cua_socket()
    os.environ[SOCKET_ENV] = socket
    fixture_files(fixture)
    clicker = compile_clicker(work_dir)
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
        "binary_sha256": sha256_file(BINARY),
        "home": display_path(home),
        "fixture": display_path(fixture),
        "cua_socket": display_path(socket),
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "long_name": LONG_NAME,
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
        state = driver.elements(main_id, "读取首窗标签")
        record("cold_start_single_empty_window",
               first.get("title") == "Aline" and not driver.tab_labels(state),
               f"首窗标题为 {first.get('title')!r}，标签数为 {len(driver.tab_labels(state))}")

        # 2. 两个不同目录的同名文档。
        driver.open_tab(main_id, fixture / "panel-one" / "report.md")
        state = driver.wait_tab_count(main_id, 1)
        first_tab = driver.tab_elements(state)[0]["frame"]
        switch = driver.button(state, "文件视图")["frame"]
        outline = driver.button(state, "大纲视图")["frame"]
        record("tabs_start_beside_sidebar_switch",
               abs(first_tab["y"] - switch["y"]) <= 1.0
               and abs(first_tab["x"] - outline["x"] - outline["w"]) <= 1.0,
               f"标签 {first_tab}，侧栏 {switch}，大纲 {outline}")
        driver.open_tab(main_id, fixture / "panel-two" / "report.md")
        state = driver.wait_tab_count(main_id, 2)
        labels = driver.tab_labels(state)
        record("same_name_labels_use_shortest_parent_prefix",
               labels[0].startswith("panel-one/report.md — ")
               and labels[1].startswith("panel-two/report.md — ")
               and str(fixture / "panel-one") in labels[0]
               and str(fixture / "panel-two") in labels[1],
               "标签名称：" + json.dumps(labels, ensure_ascii=False))
        close_labels = [element.get("label") for element in state["elements"]
                        if (element.get("label") or "").startswith("关闭 ")]
        record("close_controls_name_their_own_tab",
               "关闭 panel-one/report.md" in close_labels
               and "关闭 panel-two/report.md" in close_labels,
               "关闭控件：" + json.dumps(close_labels, ensure_ascii=False))

        # 3. 超长文件名。
        driver.open_tab(main_id, fixture / "panel-one" / LONG_NAME)
        state = driver.wait_tab_count(main_id, 3)
        long_tab = driver.tab_by_path(state, fixture / "panel-one" / LONG_NAME)
        width = long_tab["frame"]["w"]
        record("long_name_stays_one_bounded_tab",
               (long_tab.get("label") or "").startswith(LONG_NAME + " — ")
               and TAB_MIN_WIDTH <= width <= TAB_MAX_WIDTH,
               f"长名标签宽度 {width}，名称 {long_tab.get('label')!r}")

        # 4. 第四个文档并逐标签核对几何。
        driver.open_tab(main_id, fixture / "notes.md")
        state = driver.wait_tab_count(main_id, 4)
        tabs = driver.tab_elements(state)
        widths = [element["frame"]["w"] for element in tabs]
        heights = [element["frame"]["h"] for element in tabs]
        labels = driver.tab_labels(state)
        record("four_tabs_keep_bounds_and_notes_last",
               all(TAB_MIN_WIDTH <= value <= TAB_MAX_WIDTH for value in widths)
               and all(abs(value - TAB_BAR_HEIGHT) < 0.5 for value in heights)
               and labels[3].startswith("notes.md — ")
               and tabs[3]["frame"]["x"] > tabs[0]["frame"]["x"],
               "几何：" + json.dumps({"widths": widths, "heights": heights,
                                     "labels": labels}, ensure_ascii=False))

        # 5. 正文插入字符：标签出现未保存描述，自动保存后消失。
        window = driver.window_by_id(main_id)
        bounds = window["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45,
                     "点击正文")
        dirty = None
        attempts = 0
        for attempts in range(1, 4):
            driver.cua.call("type_text", {
                "pid": process.pid, "text": "z", "delivery_mode": "foreground",
            }, f"第 {attempts} 次插入字符")
            tree_state = driver.state(main_id, "读取修改标识", screenshot="dirty.png")
            tree = tree_state.get("tree_markdown") or ""
            write_text(evidence / "dirty-tree.txt", tree)
            line = next((row for row in tree.splitlines()
                         if "notes.md — " in row), None)
            if line and 'help="未保存"' in line:
                dirty = line
                break
        write_text(evidence / "dirty-line.txt", dirty or "")
        record("modified_marker_appears_immediately", dirty is not None,
               f"第 {attempts} 次尝试：{dirty}")

        cleared = False
        deadline = now() + 8.0
        while now() < deadline:
            tree = driver.state(main_id, "等待自动保存").get("tree_markdown") or ""
            line = next((row for row in tree.splitlines()
                         if "notes.md — " in row), "")
            if "未保存" not in line:
                cleared = True
                break
            time.sleep(0.4)
        notes_text = (fixture / "notes.md").read_text(encoding="utf-8")
        record("modified_marker_clears_after_autosave",
               cleared and "z" in notes_text,
               f"标识消失={cleared}，磁盘正文={notes_text!r}")

        # 6. 真实鼠标点击未激活标签的关闭控件。
        state = driver.elements(main_id, "读取首个标签的关闭控件")
        close = driver.close_button(state, "panel-one/report.md")
        frame = close["frame"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     frame["x"] + frame["w"] / 2,
                     frame["y"] + frame["h"] / 2,
                     "点击未激活标签的关闭控件")
        state = driver.wait_tab_count(main_id, 3)
        remaining = driver.tab_labels(state)
        title = driver.window_by_id(main_id).get("title")
        record("inactive_tab_close_hits_only_its_own_tab",
               not any("panel-one/report.md" in label for label in remaining)
               and any(label.startswith("report.md — ")
                       and str(fixture / "panel-two" / "report.md") in label
                       for label in remaining)
               and any(label.startswith("notes.md") for label in remaining)
               and title == "notes.md",
               f"标签 {json.dumps([label.split(' — ')[0] for label in remaining], ensure_ascii=False)}；标题 {title!r}")

        # 7. 列表：顶部全部关闭、条目在下方、无障碍名称带完整路径。
        state = driver.elements(main_id, "读取标签列表按钮")
        driver.click_token(main_id, driver.button(state, "已打开的标签")["element_token"],
                           "打开标签列表")
        state = driver.elements(main_id, "读取标签列表")
        write_text(evidence / "tab-list-tree.json",
                   json.dumps(state.get("elements"), ensure_ascii=False, indent=2))
        close_all = [element for element in state["elements"]
                     if element.get("label") == "全部关闭"]
        items = [element for element in state["elements"]
                 if element.get("role") == "AXMenuItem"]
        record("tab_list_starts_with_close_all_then_items",
               len(close_all) == 1 and len(items) == 3
               and all(str(fixture) in (item.get("label") or "") for item in items)
               and items[0]["frame"]["y"] > close_all[0]["frame"]["y"]
               + close_all[0]["frame"]["h"],
               "列表节点：全部关闭 y="
               + (f"{close_all[0]['frame']['y']}" if close_all else "缺失")
               + "；条目 " + json.dumps([item.get("label") for item in items],
                                         ensure_ascii=False))
        driver.state(main_id, "截图标签列表", screenshot="tab-list.png")
        driver.press(main_id, "escape", "Escape 收起标签列表")
        state = driver.elements(main_id, "确认列表已收起")
        record("escape_dismisses_the_tab_list",
               not any(element.get("label") == "全部关闭"
                       for element in state["elements"]),
               "收起后树里不再有全部关闭")

        # 8. 从列表激活长名标签。
        state = driver.elements(main_id, "准备激活长名标签")
        driver.click_token(main_id, driver.button(state, "已打开的标签")["element_token"],
                           "打开标签列表")
        state = driver.elements(main_id, "读取列表条目")
        long_item = next(element for element in state["elements"]
                         if element.get("role") == "AXMenuItem"
                         and LONG_NAME in (element.get("label") or ""))
        driver.click_token(main_id, long_item["element_token"], "从列表激活长名标签")
        time.sleep(0.8)
        state = driver.elements(main_id, "确认激活结果")
        active_title = driver.window_by_id(main_id).get("title")
        record("tab_list_activates_its_entry",
               active_title == LONG_NAME
               and not any(element.get("label") == "全部关闭"
                           for element in state["elements"]),
               f"窗口标题 {active_title!r}，列表已收起")

        # 9. 窄窗滚动与键盘揭示。
        driver.cua.call("set_window_frame", {
            "pid": process.pid, "window_id": main_id,
            "x": 300, "y": 160,
            "width": NARROW_WIDTH, "height": NARROW_HEIGHT,
        }, "缩窄窗口")
        time.sleep(1.0)
        driver.focus_window(main_id)
        state = driver.elements(main_id, "窄窗读取按钮位置")
        buttons = [driver.button(state, label) for label in ("新建标签", "已打开的标签")]
        window = driver.window_by_id(main_id)["bounds"]
        outline = driver.button(state, "大纲视图")["frame"]
        column_left = outline["x"] + outline["w"] + 1.0  # 侧栏右侧边框
        write_json(evidence / "narrow.json", {
            "window": window, "buttons": [button["frame"] for button in buttons],
        })
        record("narrow_window_keeps_actions_fixed",
               window["width"] <= 400
               and all(button["frame"]["x"] + button["frame"]["w"]
                       <= window["x"] + window["width"] + 0.5
                       and button["frame"]["x"]
                       > window["x"] + window["width"] - 120
                       for button in buttons),
               f"窗口 {window}，按钮 {[button['frame'] for button in buttons]}")

        driver.hotkey(main_id, ["cmd", "shift", "]"], "切到下一个标签")
        deadline = now() + 10.0
        while now() < deadline and driver.window_by_id(main_id).get("title") != "notes.md":
            time.sleep(0.3)
        time.sleep(0.5)
        state = driver.elements(main_id, "切换后几何")
        notes_tab = driver.tab_by_path(state, fixture / "notes.md")
        new_button = driver.button(state, "新建标签")
        write_json(evidence / "narrow-switched.json", {
            "active": notes_tab["label"], "frame": notes_tab["frame"],
            "new_button": new_button["frame"],
        })
        record("keyboard_switch_scrolls_active_tab_into_view",
               driver.window_by_id(main_id).get("title") == "notes.md"
               and notes_tab["frame"]["x"] >= column_left - 1.0
               and notes_tab["frame"]["x"] + notes_tab["frame"]["w"]
               <= new_button["frame"]["x"] + 0.5,
               "切换后活动标签帧 " + json.dumps(notes_tab["frame"], ensure_ascii=False)
               + f"，动作区左界 {new_button['frame']['x']}")

        driver.hotkey(main_id, ["cmd", "shift", "]"], "回绕到第一个标签")
        deadline = now() + 10.0
        while now() < deadline and driver.window_by_id(main_id).get("title") != "report.md":
            time.sleep(0.3)
        time.sleep(0.5)
        state = driver.elements(main_id, "回绕后几何")
        first_tab = driver.tab_by_path(state, fixture / "panel-two" / "report.md")
        record("keyboard_wrap_reveals_the_first_tab_at_the_left_edge",
               driver.window_by_id(main_id).get("title") == "report.md"
               and abs(first_tab["frame"]["x"] - column_left) <= 1.0,
               "回绕后首标签帧 " + json.dumps(first_tab["frame"], ensure_ascii=False)
               + f"，文档列左界 {column_left}")

        # 10. 全部关闭：列表顶部按钮。
        state = driver.elements(main_id, "准备点击全部关闭")
        driver.click_token(main_id, driver.button(state, "已打开的标签")["element_token"],
                           "再打开标签列表")
        state = driver.elements(main_id, "读取全部关闭")
        close_all = [element for element in state["elements"]
                     if element.get("label") == "全部关闭"]
        if not close_all:
            raise DriverError("标签列表里没有全部关闭")
        driver.click_token(main_id, close_all[0]["element_token"], "点击全部关闭")
        deadline = now() + 10.0
        title = None
        while now() < deadline:
            title = driver.window_by_id(main_id).get("title")
            if title == "Aline":
                break
            time.sleep(0.3)
        state = driver.elements(main_id, "关闭后读取标签")
        record("close_all_closes_every_tab",
               title == "Aline" and not driver.tab_labels(state),
               f"标题 {title!r}，剩余标签 {driver.tab_labels(state)}")

        summary = ["M5 任务 3.2 真窗取证：全部检查通过", ""]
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
