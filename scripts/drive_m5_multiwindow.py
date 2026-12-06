#!/usr/bin/env python3
"""M5 任务 3.1 真窗驱动：多窗口、标签路由与打开失败保护。

在同一进程里建立两个真实窗口，逐项核对：

1. 冷启动一个空窗口（标题为应用名）；
2. 第一窗打开 ``a.md``，第二窗由 ``Cmd+Shift+N`` 建立并打开 ``b.md``，
   两窗各自显示自己的文档；
3. 两窗的窗口框（位置与尺寸）可独立调整，互不影响；
4. 第一窗新建空标签后重复打开 ``a.md``：打开意图落到原标签（标题回到
   ``a.md``），随后循环切换只经过一个文档标签与一个空标签；
5. 第二窗选择非 ``.md`` 文件：提示扩展名错误，活跃文档 ``b.md`` 不替换；
6. 关闭第二窗文档不影响第一窗；最后回收进程。

输入经 cua-driver 的无障碍窗口通道投递（打开面板沿用 ``m4_open_cua`` 的
共享流程）；驱动只负责动作与时序，事实核对全部来自窗口标题、窗口列表与
无障碍树。运行产物写入 ``logs/validation/m5-application-shell/run-XXXX/``
（不提交），退出码 0 表示全部检查通过。
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from PIL import Image, ImageOps, ImageStat  # noqa: E402

from evidence_paths import display_path, normalize_text, write_json, write_text  # noqa: E402
from validation_output import output_directory  # noqa: E402
from m4_open_cua import (  # noqa: E402
    SESSION,
    Cua,
    DriverError as CuaError,
    OK_BUTTON,
    find_path_field,
    wait_window,
    windows,
    window_state,
)

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / "target" / "debug" / "aline"
CHECK_NAME = "m5-application-shell"
SOCKET_ENV = "ALINE_CUA_SOCKET"
PANEL_TITLES = {"Open", "打开", "Go to the Folder", "前往文件夹"}
EXTENSION_NOTICE = "请选择扩展名为 .md 的文件。"
OCR_FIXTURE = ROOT / "scripts" / "fixtures" / "read_text.swift"
STARTUP_TIMEOUT = 30.0
TITLE_TIMEOUT = 15.0
CANCEL_BUTTON = re.compile(r'\[(\d+)\]\s+AXButton[^\n]*\[id=CancelButton(?:\s|\])')


class DriverError(RuntimeError):
    """真实输入未按预期送达，或窗口事实与实现不符。"""


def now():
    return time.time()


def normalize_ocr(value):
    """去掉空白与点号：识别结果常把半角句点读成全角句号。"""
    return "".join(ch for ch in value if not ch.isspace() and ch not in ".。·")


def matches_phrase(text, phrase):
    """OCR 容错包含：Vision 偶尔漏读结构助词「的」（与 M4 驱动同一处理）。"""
    return (normalize_ocr(phrase).replace("的", "")
            in normalize_ocr(text).replace("的", ""))


def real_cua_socket():
    """隔离 HOME 后仍指向真实守护进程套接字。"""
    explicit = os.environ.get(SOCKET_ENV)
    if explicit:
        return explicit
    home = Path.home()
    return str(home / "Library" / "Caches" / "cua-driver" / "cua-driver.sock")


class Driver:
    def __init__(self, evidence, ocr):
        self.evidence = evidence
        self.ocr = ocr
        self.cua = None
        self.pid = None
        self.checks = []
        self.steps = 0

    def record_check(self, name, passed, detail):
        self.checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(self.evidence / "checks.json", self.checks)
        if not passed:
            raise DriverError(f"{name}: {detail}")

    def step(self, note, payload):
        self.steps += 1
        write_json(self.evidence / f"step-{self.steps:03d}.json",
                   {"note": note, **payload})

    def doc_windows(self):
        result = []
        for window in windows(self.cua, self.pid):
            bounds = window.get("bounds") or {}
            if not window.get("is_on_screen") or bounds.get("width", 0) <= 400:
                continue
            if (window.get("title") or "").strip() in PANEL_TITLES:
                continue
            result.append(window)
        return result

    def titles(self):
        return {window["window_id"]: window.get("title")
                for window in self.doc_windows()}

    def wait_title(self, window_id, expected, note, timeout=TITLE_TIMEOUT):
        deadline = now() + timeout
        seen = None
        while now() < deadline:
            for window in self.doc_windows():
                if window["window_id"] == window_id:
                    seen = window.get("title")
                if (window["window_id"] == window_id
                        and expected in (window.get("title") or "")):
                    return window
            time.sleep(0.25)
        raise DriverError(f"{note}：窗口 {window_id} 标题仍为 {seen!r}，期望 {expected!r}")

    def wait_window_count(self, count, timeout=15.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            seen = self.doc_windows()
            if len(seen) == count:
                return seen
            time.sleep(0.25)
        raise DriverError(
            f"窗口数仍为 {len(seen)}，期望 {count}："
            + json.dumps(self.titles(), ensure_ascii=False))

    def focus_window(self, window_id):
        self.cua.call("bring_to_front", {"pid": self.pid, "window_id": window_id},
                      "前置目标窗口")
        time.sleep(0.3)

    def hotkey(self, window_id, keys, note):
        self.cua.call("hotkey", {"pid": self.pid, "window_id": window_id,
                                 "keys": keys, "delivery_mode": "foreground"}, note)
        time.sleep(0.5)

    def tree(self, window_id):
        state = window_state(self.cua, self.pid, window_id, "读取窗口无障碍树")
        return state.get("tree_markdown") or ""

    def capture_text(self, window_id, name, *, max_image_dimension=None):
        """截图并用系统视觉识别窗口文字；正文由 GPUI 自绘，不进无障碍树。"""
        path = self.evidence / f"{name}.png"
        args = {
            "pid": self.pid, "window_id": window_id, "session": SESSION,
            "include_screenshot": True, "screenshot_out_file": str(path),
        }
        if max_image_dimension is not None:
            args["max_image_dimension"] = max_image_dimension
        self.cua.json("get_window_state", args, f"截图 {name}")
        with tempfile.TemporaryDirectory(prefix="aline-m5-ocr-") as directory:
            ocr_path = path
            with Image.open(path) as screenshot:
                gray = screenshot.convert("L")
                if ImageStat.Stat(gray).mean[0] < 128:
                    ocr_path = Path(directory) / "light-for-ocr.png"
                    ImageOps.invert(gray).save(ocr_path)
            read = subprocess.run(
                [str(self.ocr), str(ocr_path), "zh-Hans", "en-US"],
                capture_output=True, text=True, check=True, timeout=30)
        observed = json.loads(read.stdout)
        write_json(self.evidence / f"{name}.ocr.json", observed)
        return observed["lines"]

    def set_frame(self, window_id, frame):
        self.cua.call("set_window_frame", {
            "pid": self.pid, "window_id": window_id,
            "x": frame["x"], "y": frame["y"],
            "width": frame["width"], "height": frame["height"],
        }, "调整第二窗窗口框")
        time.sleep(0.6)

    def window_by_id(self, window_id):
        for window in windows(self.cua, self.pid):
            if window["window_id"] == window_id:
                return window
        raise DriverError(f"窗口列表中不再有 {window_id}")

    def focused_window(self, window_id):
        """返回紧随该窗口的模态弹层窗口号；没有弹层时返回 None。

        “前往文件夹”不进入 ``list_windows``，只有前置请求的部分成功结果
        会报出被聚焦的弹层窗口号。
        """
        argv = ["cua-driver", "call"]
        socket = os.environ.get(SOCKET_ENV)
        if socket:
            argv += ["--socket", socket]
        argv += ["bring_to_front", json.dumps({"pid": self.pid, "window_id": window_id})]
        result = subprocess.run(argv, capture_output=True, text=True, timeout=60)
        text = (result.stdout or "") + (result.stderr or "")
        start = text.find("{")
        try:
            value, _ = json.JSONDecoder().raw_decode(text[start:])
        except (ValueError, json.JSONDecodeError):
            return None
        focused = (value.get("observed") or {}).get("focused_window_id")
        return focused if focused and focused != window_id else None

    def cancel_panel(self, panel_id):
        """取消一个未送达本窗口的面板：先 Escape，必要时点取消按钮。"""
        try:
            self.cua.call("press_key", {
                "pid": self.pid, "window_id": panel_id, "session": SESSION,
                "key": "escape", "delivery_mode": "foreground"}, "取消错位面板")
        except CuaError:
            pass
        deadline = now() + 6.0
        while now() < deadline:
            if not any(window["window_id"] == panel_id
                       and window.get("is_on_screen")
                       for window in windows(self.cua, self.pid)):
                return
            state = window_state(self.cua, self.pid, panel_id, "读取待取消面板")
            match = CANCEL_BUTTON.search(state.get("tree_markdown") or "")
            if match:
                try:
                    self.cua.call("click", {
                        "pid": self.pid, "window_id": panel_id,
                        "session": SESSION,
                        "element_token": f"{state['snapshot_id']}:{match.group(1)}",
                        "delivery_mode": "foreground"}, "点击取消")
                except CuaError:
                    pass
            time.sleep(0.6)
        self.step("取消面板未确认", {"panel_window": panel_id})

    def open_document(self, window_id, document):
        """在指定窗口经系统面板打开文件；面板关闭后才返回。"""
        before = {window["window_id"] for window in windows(self.cua, self.pid)}
        self.focus_window(window_id)
        panel = None
        for attempt in range(4):
            main_space = self.window_by_id(window_id).get("current_space_id")
            self.hotkey(window_id, ["cmd", "o"], "打开文件面板")
            try:
                found = wait_window(
                    self.cua, self.pid,
                    lambda window: window["window_id"] not in before
                    and (window.get("title") or "") in ("Open", "打开"), 8.0)
            except CuaError:
                found = None
                self.step("打开面板重试", {"attempt": attempt + 1})
            if found is not None:
                panel_space = found.get("current_space_id")
                if (panel_space is not None and main_space is not None
                        and panel_space != main_space):
                    # 面板落在了别的空间：系统的前台焦点在另一块屏/空间，
                    # 该面板的确认不会回到本窗口，只能取消后整轮重来。
                    self.step("面板落在别的空间", {
                        "attempt": attempt + 1,
                        "panel_window": found["window_id"],
                        "panel_space": panel_space,
                        "main_space": main_space,
                    })
                    self.cancel_panel(found["window_id"])
                    self.focus_window(window_id)
                else:
                    panel = found
                    break
            time.sleep(0.8)
        if panel is None:
            lines = self.capture_text(window_id, "panel-missing")
            raise DriverError(
                "打开文件面板未出现；窗口文字：" + json.dumps(lines, ensure_ascii=False))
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
            "value": str(document)}, "写入夹具路径")
        time.sleep(0.4)
        # 前往文件夹是附着的 AXSheet 窗口，回车必须发给弹层自身的窗口号。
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
        # 弹层关闭且“打开”按钮可用后再确认；确认未生效时重试，避免点击
        # 落进弹层收起动画里被丢弃。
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
                    "delivery_mode": "foreground"}, "点击打开")
            else:
                self.cua.call("press_key", {"pid": self.pid, "window_id": panel_id,
                                            "session": SESSION, "key": "return",
                                            "delivery_mode": "foreground"}, "回车打开")
            deadline = now() + 6.0
            while now() < deadline:
                # 面板确认后偶尔变成不在屏上的幽灵窗口：它仍在窗口列表里，
                # 但不再接受焦点。视同已关闭，避免对它重复投递回车。
                if not any(window["window_id"] == panel_id
                           and window.get("is_on_screen")
                           for window in windows(self.cua, self.pid)):
                    return
                time.sleep(0.3)
            self.step("打开面板确认重试", {"attempt": attempt + 1})
        raise DriverError("文件面板未关闭")


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_fixture(directory):
    (directory / "a.md").write_text("# 甲\n\nalpha\n", encoding="utf-8")
    (directory / "b.md").write_text("# 乙\n\nbeta\n", encoding="utf-8")
    (directory / "c.txt").write_text("not markdown\n", encoding="utf-8")


def wait_process(pid, timeout=20.0):
    deadline = now() + timeout
    while now() < deadline:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return True
        time.sleep(0.2)
    return False


def main():
    evidence = output_directory(CHECK_NAME)
    ocr_dir = Path(tempfile.mkdtemp(prefix="aline-m5-ocr-bin-"))
    ocr = ocr_dir / "read_text"
    compile_ocr = subprocess.run(
        ["swiftc", str(OCR_FIXTURE), "-o", str(ocr)],
        capture_output=True, text=True, timeout=120)
    if compile_ocr.returncode:
        raise DriverError(f"编译文字识别夹具失败：{compile_ocr.stderr[:400]}")
    driver = Driver(evidence, ocr)
    home = Path(tempfile.mkdtemp(prefix="aline-m5-multiwindow-home-"))
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-multiwindow-fixture-"))
    socket = real_cua_socket()
    os.environ[SOCKET_ENV] = socket
    write_fixture(fixture)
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
    driver.pid = process.pid
    try:
        driver.cua = Cua(evidence)
        # 1. 冷启动：一个空窗口。
        wait_window(driver.cua, driver.pid,
                    lambda window: window.get("is_on_screen")
                    and (window.get("bounds") or {}).get("width", 0) > 400,
                    STARTUP_TIMEOUT)
        driver.wait_window_count(1)
        first = driver.doc_windows()[0]
        driver.record_check(
            "cold_start_single_empty_window",
            first.get("title") == "Aline",
            f"首窗标题为 {first.get('title')!r}")

        # 2. 第一窗打开 a.md。
        driver.open_document(first["window_id"], fixture / "a.md")
        driver.wait_title(first["window_id"], "a.md", "第一窗打开 a.md")

        # 3. 第一窗建立第二窗。
        driver.focus_window(first["window_id"])
        before = driver.titles()
        driver.hotkey(first["window_id"], ["cmd", "shift", "n"], "新建窗口")
        driver.wait_window_count(2)
        second = next(window for window in driver.doc_windows()
                      if window["window_id"] not in before)
        driver.wait_title(second["window_id"], "Aline", "第二窗为空文档态")
        driver.record_check("second_window_is_empty", True,
                            f"第二窗 {second['window_id']} 标题为 Aline")

        # 4. 第二窗打开 b.md；两窗各自持有文档。
        driver.open_document(second["window_id"], fixture / "b.md")
        driver.wait_title(second["window_id"], "b.md", "第二窗打开 b.md")
        titles = driver.titles()
        driver.step("两窗各自文档", {"windows": [
            {"window_id": key, "title": value} for key, value in titles.items()]})
        driver.record_check(
            "windows_hold_independent_documents",
            titles.get(first["window_id"]) == "a.md"
            and titles.get(second["window_id"]) == "b.md",
            f"窗口标题为 {json.dumps(titles, ensure_ascii=False)}")

        # 5. 第二窗独立调整窗口框，第一窗几何不变。
        first_before = driver.window_by_id(first["window_id"])["bounds"]
        target = {"x": 40, "y": 80, "width": 820, "height": 560}
        driver.set_frame(second["window_id"], target)
        first_after = driver.window_by_id(first["window_id"])["bounds"]
        second_after = driver.window_by_id(second["window_id"])["bounds"]
        driver.step("窗口几何", {"first_before": first_before, "first_after": first_after,
                                 "second_after": second_after})
        driver.record_check(
            "windows_move_and_resize_independently",
            abs(first_after.get("width", 0) - first_before.get("width", 0)) < 2
            and abs(second_after.get("width", 0) - target["width"]) < 4,
            f"第一窗 {first_before} → {first_after}；第二窗 {second_after}")

        # 6. 第一窗新建空标签后重复打开 a.md：应回到原标签，而不是载入空标签。
        driver.focus_window(first["window_id"])
        driver.hotkey(first["window_id"], ["cmd", "t"], "新建标签")
        driver.wait_title(first["window_id"], "Aline", "新建标签后的空文档态")
        driver.open_document(first["window_id"], fixture / "a.md")
        driver.wait_title(first["window_id"], "a.md", "重复打开 a.md 后回到文档标签")
        # 两个标签（a.md、空标签）之间循环：前进落到空标签，返回回到 a.md。
        driver.hotkey(first["window_id"], ["cmd", "shift", "]"], "切换到下一标签")
        driver.wait_title(first["window_id"], "Aline", "下一标签为空标签")
        driver.hotkey(first["window_id"], ["cmd", "shift", "["], "切换到上一标签")
        driver.wait_title(first["window_id"], "a.md", "上一标签为 a.md")
        driver.record_check(
            "duplicate_open_focuses_original_tab", True,
            "重复打开 a.md 后只在 a.md 与空标签之间循环，未产生第二个 a.md 标签")

        # 7. 第二窗选择非 .md 文件：提示扩展名错误，活跃文档不替换。
        driver.focus_window(second["window_id"])
        driver.open_document(second["window_id"], fixture / "c.txt")
        time.sleep(2.0)
        titles = driver.titles()
        tree = driver.tree(second["window_id"])
        lines = driver.capture_text(second["window_id"], "rejected-open")
        write_text(evidence / "rejected-open-tree.txt", tree)
        notice = any(normalize_ocr(EXTENSION_NOTICE) in normalize_ocr(line)
                     for line in lines)
        content = any(normalize_ocr("beta") in normalize_ocr(line) for line in lines)
        driver.step("拒绝打开后的窗口", {"windows": [
            {"window_id": key, "title": value} for key, value in titles.items()],
            "ocr": lines})
        driver.record_check(
            "rejected_open_keeps_active_document",
            titles.get(second["window_id"]) == "b.md"
            and notice
            and content
            and len(driver.doc_windows()) == 2,
            f"标题 {titles.get(second['window_id'])!r}；"
            f"扩展名提示={notice}；正文仍在={content}")

        # 8. 关闭第二窗文档不影响第一窗。
        driver.hotkey(second["window_id"], ["cmd", "w"], "关闭第二窗文档")
        driver.wait_title(second["window_id"], "Aline", "关闭后回到无文档态")
        titles = driver.titles()
        driver.record_check(
            "closing_one_window_document_keeps_the_other",
            titles.get(first["window_id"]) == "a.md",
            f"窗口标题为 {json.dumps(titles, ensure_ascii=False)}")

        summary = ["M5 任务 3.1 真窗取证：全部检查通过", ""]
        summary += [f"- {check['name']}: {check['detail']}" for check in driver.checks]
        write_text(evidence / "summary.txt", "\n".join(summary) + "\n")
        print("\n".join(summary))
        return 0
    except (DriverError, CuaError) as error:
        write_text(evidence / "failure.txt", normalize_text(str(error)))
        write_json(evidence / "checks.json", driver.checks)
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
            shutil.rmtree(ocr_dir, ignore_errors=True)
            write_json(evidence / "process.json", {
                "pid": process.pid,
                "exit_code": process.poll(),
                "stdout": display_path(stdout_path),
                "stderr": display_path(stderr_path),
            })


if __name__ == "__main__":
    try:
        sys.exit(main())
    except DriverError as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)
