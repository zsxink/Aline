#!/usr/bin/env python3
"""M5 任务 4.3 真窗驱动：关闭三选一、中途失败、最后标签与平台生命周期。

在隔离 HOME 下启动真实窗口，逐项核对：

1. 冷启动一个空窗口；
2. 脏文档经 Cmd+W 打开关闭询问：保存、放弃更改、取消三项齐全，标题带
   文件名；
3. 选「取消」：标签、窗口与磁盘字节都不变；
4. 再经 Cmd+W 选「放弃更改」：标签关闭，磁盘字节仍不变；
5. 另一份脏文档选「保存」：写入插入的标记后关闭标签；
6. 标签列表「全部关闭」遇到第二个文档保存失败：先关闭的标签不回来，失败
   文档与之后文档保持原样，磁盘字节不变，状态区出现「保存失败」；
7. 最后一个标签关闭后窗口仍在，点击「新建标签」并重新打开文档成功；
8. 文件菜单「关闭文档」关闭活动干净标签；
9. 关闭一个已自动保存的文档后，恢复目录只移除该文档的谱系；仍在编辑的
   文档谱系与代次文件保持同一路径与同一内容哈希；
10. 原生窗口关闭按钮遇到脏文档先否决：窗口与进程仍在，询问出现；选
    「取消」保持一切；再关闭并选「放弃更改」后移除最后一个窗口，进程按
    ``QuitMode::LastWindowClosed`` 真实退出；
11. Aline 菜单「退出 Aline」先打开同一套三选一询问：进程、窗口、磁盘与
    恢复谱系都不变；
12. 询问选「取消」：标签、窗口、进程、磁盘与恢复谱系逐字节保持；
13. 再经 Cmd+Q 选「放弃更改」：进程按真实平台生命周期退出（退出码 0），
    磁盘不写入，退出过程不新增恢复材料。

系统发起的终止（Dock 退出、注销）无法先询问；该路径只做收尾并保留脏文档
的恢复谱系，已由 V-01 探针与 ``finalize_release`` 的无头用例覆盖。

事实取自真实窗口的无障碍节点（角色、名称、按钮）、窗口标题、窗口列表、
截图文字识别、磁盘内容与恢复目录快照；动作只经过 cua-driver 与合成点击
器。运行产物写入 ``logs/validation/m5-application-shell/run-XXXX/``
（不提交），退出码 0 表示全部检查通过。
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
)
from drive_m5_shell_gating import Driver as ShellDriver, compile_ocr  # noqa: E402
from drive_m5_tab_strip import compile_clicker, screen_click  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, DriverError as CuaError, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5close"
SOCKET_ENV = "ALINE_CUA_SOCKET"
STORE_RELATIVE = Path("Library") / "Application Support" / "Aline" / "recovery" / "v1"
PROMPT_BUTTONS = ("保存", "放弃更改", "取消")
PROMPT_WAIT = 15.0
SAVE_FAILURE_TEXT = normalize_ocr("保存失败")
AUTOSAVE_SETTLE = 2.4
RECOVERY_SETTLE = 14.0
TAB_CLOSE_WAIT = 12.0


def now():
    return time.time()


class Driver(ShellDriver):
    """在菜单/OCR 驱动之上增加关闭询问与窗口生命周期读法。"""

    clicker = None

    def wait_prompt(self, window_id, timeout=PROMPT_WAIT):
        deadline = now() + timeout
        labels = []
        while now() < deadline:
            state = self.elements(window_id, "等待关闭询问")
            labels = self.button_labels(state)
            if all(label in labels for label in PROMPT_BUTTONS):
                return state
            time.sleep(0.3)
        raise DriverError(
            "关闭询问没有出现：按钮 "
            + json.dumps(labels, ensure_ascii=False))

    def prompt_with_text(self, window_id, note):
        """先取询问文本再重读按钮：任何一次树读取都会作废旧元素令牌。"""
        self.wait_prompt(window_id)
        tree = self.state(window_id, note + "：读取询问文本").get("tree_markdown") or ""
        state = self.elements(window_id, note + "：重读询问按钮")
        return state, tree

    def wait_prompt_gone(self, window_id, timeout=10.0):
        deadline = now() + timeout
        labels = []
        while now() < deadline:
            labels = self.button_labels(self.elements(window_id, "等待询问收起"))
            if "放弃更改" not in labels:
                return
            time.sleep(0.3)
        raise DriverError(
            "关闭询问没有收起：按钮 "
            + json.dumps(labels, ensure_ascii=False))

    def wait_dirty(self, window_id, filename, timeout=8.0):
        """等待标签行出现「未保存」描述；自动保存失败时它会一直保留。"""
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

    def wait_files_hidden(self, window_id, filenames, timeout=TAB_CLOSE_WAIT):
        """等待指定文件名的标签全部从标签栏消失。"""
        deadline = now() + timeout
        labels = []
        while now() < deadline:
            labels = self.tab_labels(self.elements(window_id, "等待标签关闭"))
            if not any(name in label for label in labels for name in filenames):
                return labels
            time.sleep(0.3)
        raise DriverError(
            "标签仍在：" + json.dumps(labels, ensure_ascii=False))

    def wait_ocr(self, window_id, needle, prefix, timeout=12.0):
        """轮询截图文字直到出现目标说明；保存失败可能晚于询问收起。"""
        deadline = now() + timeout
        lines, text, attempt = [], "", 0
        while now() < deadline:
            attempt += 1
            lines, text = self.capture_ocr(window_id, f"{prefix}-{attempt:02d}")
            if needle in text:
                return lines, text, attempt
            time.sleep(0.4)
        raise DriverError(
            f"{prefix} 未出现 {needle!r}：文字 "
            + json.dumps(lines, ensure_ascii=False))

    def close_window(self, window_id, note):
        """从原生窗口关闭按钮发起关闭；AX 优先，随后 System Events、像素。"""
        state = self.elements(window_id, note + "：读取关闭按钮")
        for element in state.get("elements") or []:
            role = element.get("role") or ""
            label = (element.get("label") or "").strip()
            if role == "AXCloseButton" or (
                    role == "AXButton"
                    and label.lower() in ("close", "close button", "关闭", "关闭窗口")):
                self.click_token(window_id, element["element_token"], note + "：AX 关闭")
                return "ax", label
        script = (
            'tell application "System Events"\n'
            f'  set target to first process whose unix id is {self.pid}\n'
            '  set frontmost of target to true\n'
            '  tell target to click button 1 of window 1\n'
            'end tell')
        result = subprocess.run(["osascript", "-e", script],
                                capture_output=True, text=True, timeout=20)
        write_text(self.evidence / "last-window-close.txt",
                   f"# {note}：System Events\n{result.stdout}{result.stderr}")
        if result.returncode == 0:
            time.sleep(0.7)
            return "osascript", "button 1 of window 1"
        bounds = self.window_by_id(window_id)["bounds"]
        self.focus_window(window_id)
        screen_click(self.clicker, self.evidence,
                     bounds["x"] + 14.0, bounds["y"] + 14.0,
                     note + "：标题栏红绿灯像素")
        return "pixel", "(x+14, y+14)"


def wait_exit(process, timeout):
    """轮询并回收子进程；返回真实退出码，超时返回 None。"""
    deadline = now() + timeout
    while now() < deadline:
        code = process.poll()
        if code is not None:
            return code
        time.sleep(0.2)
    return None


def recovery_snapshot(store_root):
    """恢复目录快照：全部文件哈希，以及每次都带源文本的代次记录。"""
    if not store_root.is_dir():
        return {"files": [], "generations": []}
    files = []
    for path in sorted(store_root.rglob("*")):
        if path.is_file():
            files.append({
                "path": str(path.relative_to(store_root)),
                "bytes": path.stat().st_size,
                "sha256": sha256(path),
            })
    generations = []
    active = store_root / "active"
    if active.is_dir():
        for lineage in sorted(active.iterdir()):
            generations_root = lineage / "g"
            if not generations_root.is_dir():
                continue
            for generation in sorted(generations_root.iterdir()):
                source = generation / "source.utf8"
                text = source.read_text(encoding="utf-8", errors="replace") \
                    if source.is_file() else ""
                generations.append({
                    "lineage": lineage.name,
                    "generation": generation.name,
                    "manifest": (generation / "manifest").is_file(),
                    "source_bytes": len(text.encode("utf-8")),
                    "source_sha256": sha256(source) if source.is_file() else None,
                    "source_text": text,
                })
    return {"files": files, "generations": generations}


def fixtures(directory):
    """每个用例独占一个目录；需要制造保存失败时只锁该目录本身。"""
    def write(relative, text):
        path = directory / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    return {
        "cancel": write("cancel/cancel.md", "# 取消\n\nbase-cancel\n"),
        "save": write("save/save.md", "# 保存\n\nbase-save\n"),
        "first": write("mid/first.md", "# 第一\n\nbase-first\n"),
        "blocked": write("mid/blocked/blocked.md", "# 受阻\n\nbase-blocked\n"),
        "later": write("mid/later.md", "# 之后\n\nbase-later\n"),
        "fresh": write("fresh/fresh.md", "# 新开\n\nbase-fresh\n"),
        "live": write("recovery/live.md", "# 仍在编辑\n\nbase-live\n"),
        "closed": write("recovery/closed.md", "# 即将关闭\n\nbase-closed\n"),
        "quit": write("quit/quit.md", "# 平台退出\n\nbase-quit\n"),
    }


def lock(directory):
    os.chmod(directory, 0o500)


def unlock(directory):
    os.chmod(directory, 0o700)


class Phase:
    """一段真实进程生命周期：启动、动作、退出与证据文件。"""

    def __init__(self, evidence, fixture, socket, ocr, clicker, home, tag):
        self.evidence = evidence
        self.fixture = fixture
        self.socket = socket
        self.ocr = ocr
        self.clicker = clicker
        self.home = home
        self.tag = tag
        self.process = None
        self.stdout = None
        self.stderr = None
        self.driver = None
        self.main_id = None
        self.exit_code = None
        self.window_down = False

    def launch(self):
        self.home.mkdir(parents=True, exist_ok=True)
        (self.home / "Library" / "Application Support").mkdir(
            parents=True, exist_ok=True)
        env = os.environ.copy()
        env["HOME"] = str(self.home)
        env[SOCKET_ENV] = self.socket
        stdout_path = self.evidence / "app.stdout.log"
        stderr_path = self.evidence / "app.stderr.log"
        self.stdout = open(stdout_path, "w", encoding="utf-8")
        self.stderr = open(stderr_path, "w", encoding="utf-8")
        self.process = subprocess.Popen(
            [str(BINARY)], env=env, stdout=self.stdout, stderr=self.stderr)
        self.driver = Driver(self.evidence, self.ocr)
        self.driver.clicker = self.clicker
        self.driver.pid = self.process.pid
        self.driver.cua = Cua(self.evidence)
        deadline = now() + STARTUP_TIMEOUT
        first = None
        while now() < deadline and first is None:
            candidates = [window for window in windows(self.driver.cua, self.process.pid)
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
        return first

    def close(self, timeout=20.0):
        """等待真实退出；finally 中仅在仍存活时终止。"""
        if self.process is None:
            return None
        self.exit_code = wait_exit(self.process, timeout)
        self.window_down = self.exit_code is not None
        return self.exit_code

    def shutdown(self):
        if self.process is not None and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)
        if self.process is not None:
            self.exit_code = self.process.poll()
        for handle in (self.stdout, self.stderr):
            if handle is not None:
                handle.close()
        write_json(self.evidence / "process.json", {
            "tag": self.tag,
            "pid": None if self.process is None else self.process.pid,
            "exit_code": self.exit_code,
            "window_gone": self.window_down,
            "home": display_path(self.home),
            "stdout": display_path(self.evidence / "app.stdout.log"),
            "stderr": display_path(self.evidence / "app.stderr.log"),
        })
        shutil.rmtree(self.home, ignore_errors=True)


def main():
    evidence = output_directory(CHECK_NAME)
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5-close-bin-"))
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-close-fixture-"))
    paths = fixtures(fixture)
    socket = real_cua_socket()
    os.environ[SOCKET_ENV] = socket
    ocr_binary = compile_ocr(work_dir)
    clicker = compile_clicker(work_dir)
    if not BINARY.is_file():
        raise DriverError("缺少 target/debug/aline；先运行 cargo build --bin aline")
    write_json(evidence / "launch.json", {
        "binary": display_path(BINARY),
        "binary_bytes": BINARY.stat().st_size,
        "binary_sha256": sha256(BINARY),
        "fixture": display_path(fixture),
        "cua_socket": display_path(socket),
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
    })
    checks = []
    locked = []

    def record(name, passed, detail):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(evidence / "checks.json", checks)
        if not passed:
            raise DriverError(f"{name}: {detail}")

    def summary():
        lines = ["M5 任务 4.3 真窗取证：全部检查通过", ""]
        lines += [f"- {check['name']}: {check['detail']}" for check in checks]
        write_text(evidence / "summary.txt", "\n".join(lines) + "\n")
        print("\n".join(lines))

    phase1 = Phase(evidence, fixture, socket, ocr_binary, clicker,
                   Path(tempfile.mkdtemp(prefix="aline-m5-close-home-")),
                   "phase1-window-lifecycle")
    phase2_evidence = evidence / "phase2-platform-quit"
    phase2_evidence.mkdir()
    phase2 = Phase(phase2_evidence, fixture, socket, ocr_binary, clicker,
                   Path(tempfile.mkdtemp(prefix="aline-m5-quit-home-")),
                   "phase2-platform-quit")
    try:
        # ---- 阶段一：三选一、中途失败、最后标签、恢复清理、原生关窗 ----
        first = phase1.launch()
        driver = phase1.driver
        process = phase1.process
        main_id = phase1.main_id
        state = driver.elements(main_id, "读取首窗标签")
        record("cold_start_single_empty_window",
               first.get("title") == "Aline" and not driver.tab_labels(state),
               f"首窗标题 {first.get('title')!r}，标签数 {len(driver.tab_labels(state))}")

        # 2–4. 脏文档：三选一、取消、放弃更改。
        cancel_dir = paths["cancel"].parent
        cancel_before = sha256(paths["cancel"])
        driver.open_and_wait(main_id, paths["cancel"], "打开取消用例")
        lock(cancel_dir)
        locked.append(cancel_dir)
        bounds = driver.window_by_id(main_id)["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45, "点击取消用例正文")
        driver.cua.call("type_text", {
            "pid": process.pid, "text": "cancel-marker-3f9",
            "delivery_mode": "foreground"}, "插入取消用例标记")
        time.sleep(AUTOSAVE_SETTLE)
        driver.wait_dirty(main_id, "cancel.md")
        driver.hotkey(main_id, ["cmd", "w"], "Cmd+W 关闭脏文档")
        state, tree = driver.prompt_with_text(main_id, "三选一询问")
        write_text(evidence / "prompt-tree.txt", tree)
        record("three_choice_prompt_names_the_document",
               all(label in driver.button_labels(state) for label in PROMPT_BUTTONS)
               and "cancel.md" in tree,
               "询问按钮 " + json.dumps(driver.button_labels(state), ensure_ascii=False)
               + f"；树含文件名={'cancel.md' in tree}")
        driver.click_token(main_id, driver.button(state, "取消")["element_token"],
                           "询问选取消")
        driver.wait_prompt_gone(main_id)
        state = driver.elements(main_id, "取消后读取标签")
        cancel_after = sha256(paths["cancel"])
        record("cancel_keeps_tab_window_and_disk_unchanged",
               len(driver.tab_labels(state)) == 1
               and driver.window_by_id(main_id).get("title") == "cancel.md"
               and process.poll() is None
               and cancel_before == cancel_after,
               f"标签 {driver.tab_labels(state)}；磁盘哈希不变="
               f"{cancel_before == cancel_after}")

        driver.hotkey(main_id, ["cmd", "w"], "第二次 Cmd+W")
        state = driver.wait_prompt(main_id)
        driver.click_token(main_id, driver.button(state, "放弃更改")["element_token"],
                           "询问选放弃更改")
        driver.wait_files_hidden(main_id, ["cancel.md"])
        time.sleep(0.6)
        cancel_after = sha256(paths["cancel"])
        record("discard_closes_tab_without_writing_edits",
               driver.window_by_id(main_id).get("title") == "Aline"
               and process.poll() is None
               and cancel_before == cancel_after,
               f"标题 {driver.window_by_id(main_id).get('title')!r}；磁盘哈希不变="
               f"{cancel_before == cancel_after}")
        unlock(cancel_dir)
        locked.remove(cancel_dir)

        # 5. 保存后关闭：解除只读后选保存，磁盘写入标记且标签关闭。
        save_dir = paths["save"].parent
        save_before = sha256(paths["save"])
        driver.open_and_wait(main_id, paths["save"], "打开保存用例")
        lock(save_dir)
        locked.append(save_dir)
        bounds = driver.window_by_id(main_id)["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45, "点击保存用例正文")
        driver.cua.call("type_text", {
            "pid": process.pid, "text": "save-marker-8c2",
            "delivery_mode": "foreground"}, "插入保存用例标记")
        time.sleep(AUTOSAVE_SETTLE)
        driver.wait_dirty(main_id, "save.md")
        driver.hotkey(main_id, ["cmd", "w"], "Cmd+W 关闭保存用例")
        state = driver.wait_prompt(main_id)
        unlock(save_dir)
        locked.remove(save_dir)
        driver.click_token(main_id, driver.button(state, "保存")["element_token"],
                           "询问选保存")
        driver.wait_files_hidden(main_id, ["save.md"])
        time.sleep(0.8)
        save_text = paths["save"].read_text(encoding="utf-8")
        save_after = sha256(paths["save"])
        record("save_then_close_writes_marker_and_closes_tab",
               "save-marker-8c2" in save_text
               and save_after != save_before
               and driver.window_by_id(main_id).get("title") == "Aline",
               f"磁盘含标记={'save-marker-8c2' in save_text}；哈希变化="
               f"{save_after != save_before}；正文 {save_text!r}")

        # 6. 全部关闭中途遇到保存失败：先关闭的标签不回来，其余保持。
        first_before = sha256(paths["first"])
        blocked_before = sha256(paths["blocked"])
        later_before = sha256(paths["later"])
        driver.open_and_wait(main_id, paths["first"], "打开第一份干净文档")
        driver.open_and_wait(main_id, paths["blocked"], "打开受阻文档")
        blocked_dir = paths["blocked"].parent
        lock(blocked_dir)
        locked.append(blocked_dir)
        bounds = driver.window_by_id(main_id)["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45, "点击受阻文档正文")
        driver.cua.call("type_text", {
            "pid": process.pid, "text": "blocked-marker-1d7",
            "delivery_mode": "foreground"}, "插入受阻文档标记")
        time.sleep(AUTOSAVE_SETTLE)
        driver.wait_dirty(main_id, "blocked.md")
        driver.open_and_wait(main_id, paths["later"], "打开之后的文档")
        state = driver.elements(main_id, "读取三标签")
        driver.click_token(main_id, driver.button(state, "已打开的标签")["element_token"],
                           "打开标签列表")
        state = driver.elements(main_id, "读取全部关闭")
        close_all = [element for element in state.get("elements") or []
                     if element.get("label") == "全部关闭"]
        if not close_all:
            raise DriverError("标签列表里没有全部关闭")
        driver.click_token(main_id, close_all[0]["element_token"], "点击全部关闭")
        state, prompt_tree = driver.prompt_with_text(main_id, "中途失败询问")
        write_text(evidence / "midway-prompt-tree.txt", prompt_tree)
        driver.click_token(main_id, driver.button(state, "保存")["element_token"],
                           "中途失败：询问选保存")
        driver.wait_prompt_gone(main_id)
        labels = driver.tab_labels(driver.elements(main_id, "失败后读取标签"))
        lines, text, attempts = driver.wait_ocr(
            main_id, SAVE_FAILURE_TEXT, "midway-save-failed")
        first_after = sha256(paths["first"])
        blocked_after = sha256(paths["blocked"])
        later_after = sha256(paths["later"])
        record("close_all_stops_at_save_failure_keeping_remaining_tabs",
               "blocked.md" in prompt_tree
               and len(labels) == 2
               and any("blocked.md" in label for label in labels)
               and any("later.md" in label for label in labels)
               and not any("first.md" in label for label in labels)
               and SAVE_FAILURE_TEXT in text
               and blocked_before == blocked_after
               and later_before == later_after
               and first_before == first_after,
               "剩余标签 " + json.dumps(labels, ensure_ascii=False)
               + f"；询问树含 blocked.md={'blocked.md' in prompt_tree}"
               + f"；状态文字 {json.dumps(lines, ensure_ascii=False)}"
               + f"；三份磁盘均未变="
               f"{blocked_before == blocked_after and later_before == later_after and first_before == first_after}")

        # 失败后仍可放弃关闭受阻文档；随后经文件菜单关闭干净标签。
        state = driver.elements(main_id, "读取受阻标签关闭控件")
        driver.click_token(main_id,
                           driver.close_button(state, "blocked.md")["element_token"],
                           "关闭受阻标签")
        state = driver.wait_prompt(main_id)
        driver.click_token(main_id, driver.button(state, "放弃更改")["element_token"],
                           "受阻标签放弃更改")
        driver.wait_files_hidden(main_id, ["blocked.md"])
        unlock(blocked_dir)
        locked.remove(blocked_dir)
        driver.invoke(main_id, ["文件", "关闭文档"], "文件菜单关闭文档")
        driver.wait_files_hidden(main_id, ["later.md", "first.md"])
        time.sleep(0.6)
        record("menu_close_document_closes_the_active_clean_tab",
               driver.window_by_id(main_id).get("title") == "Aline"
               and not driver.tab_labels(driver.elements(main_id, "菜单关闭后读取标签")),
               f"标题 {driver.window_by_id(main_id).get('title')!r}；标签已清空")

        # 7. 最后一个标签关闭后窗口仍在；新建标签能重新打开文档。
        state = driver.elements(main_id, "读取新建标签按钮")
        driver.click_token(main_id, driver.button(state, "新建标签")["element_token"],
                           "空窗点击新建标签")
        time.sleep(0.6)
        driver.open_and_wait(main_id, paths["fresh"], "空窗后打开新文档")
        state = driver.elements(main_id, "读取新开文档标签")
        record("last_tab_close_keeps_window_and_allows_new_tab",
               process.poll() is None
               and len(driver.doc_windows()) == 1
               and driver.window_by_id(main_id).get("title") == "fresh.md"
               and len(driver.tab_labels(state)) == 1,
               f"进程仍在={process.poll() is None}；窗口数 {len(driver.doc_windows())}；"
               f"标题 {driver.window_by_id(main_id).get('title')!r}")

        # 菜单关闭这份干净标签，回到空窗，为恢复测试准备干净基线。
        driver.invoke(main_id, ["文件", "关闭文档"], "关闭 fresh.md")
        driver.wait_files_hidden(main_id, ["fresh.md"])
        time.sleep(1.0)

        store_root = phase1.home / STORE_RELATIVE
        deadline = now() + 20.0
        baseline = recovery_snapshot(store_root)
        while now() < deadline and baseline["generations"]:
            time.sleep(0.5)
            baseline = recovery_snapshot(store_root)
        write_json(evidence / "recovery-baseline.json", baseline)
        record("closed_documents_recovery_material_is_retired",
               not baseline["generations"],
               f"基线代次 {len(baseline['generations'])}，文件 {len(baseline['files'])}")

        # 9. 恢复谱系只清理已关闭且无引用的那一份。
        # 锁住文档目录令自动保存失败，两份文档保持未保存；恢复周期才会为
        # 它们发布谱系（干净且无谱系的文档会被恢复会话跳过）。
        recovery_dir = paths["live"].parent
        lock(recovery_dir)
        locked.append(recovery_dir)
        driver.open_and_wait(main_id, paths["live"], "打开仍在编辑的文档")
        bounds = driver.window_by_id(main_id)["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45, "点击仍在编辑的正文")
        driver.cua.call("type_text", {
            "pid": process.pid, "text": "M5LIVERECOVERY9B1",
            "delivery_mode": "foreground"}, "输入仍在编辑的标记")
        time.sleep(AUTOSAVE_SETTLE)
        driver.wait_dirty(main_id, "live.md")
        driver.open_and_wait(main_id, paths["closed"], "打开即将关闭的文档")
        bounds = driver.window_by_id(main_id)["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45, "点击即将关闭的正文")
        driver.cua.call("type_text", {
            "pid": process.pid, "text": "M5CLOSEDRECOVERY4E7",
            "delivery_mode": "foreground"}, "输入即将关闭的标记")
        time.sleep(AUTOSAVE_SETTLE)
        driver.wait_dirty(main_id, "closed.md")
        time.sleep(RECOVERY_SETTLE)
        before = recovery_snapshot(store_root)
        write_json(evidence / "recovery-before.json", before)
        live_lineages = {generation["lineage"] for generation in before["generations"]
                         if "M5LIVERECOVERY9B1" in generation["source_text"]}
        closed_lineages = {generation["lineage"] for generation in before["generations"]
                           if "M5CLOSEDRECOVERY4E7" in generation["source_text"]}
        if len(live_lineages) != 1 or len(closed_lineages) != 1 \
                or live_lineages & closed_lineages:
            raise DriverError(
                "恢复谱系分类失败："
                + json.dumps({"live": sorted(live_lineages),
                              "closed": sorted(closed_lineages)}, ensure_ascii=False))
        live_lineage = next(iter(live_lineages))
        closed_lineage = next(iter(closed_lineages))
        live_paths = {entry["path"]: entry for entry in before["files"]
                      if entry["path"].startswith(f"active/{live_lineage}/")}
        # 解锁后关闭先保存，closed.md 以已保存状态退役，其恢复谱系应被清理；
        # live.md 仍打开并持有自己的谱系，不得受影响。
        unlock(recovery_dir)
        locked.remove(recovery_dir)
        state = driver.elements(main_id, "读取即将关闭标签的关闭控件")
        driver.click_token(main_id,
                           driver.close_button(state, "closed.md")["element_token"],
                           "关闭 modified closed.md")
        state = driver.wait_prompt(main_id)
        driver.click_token(main_id, driver.button(state, "保存")["element_token"],
                           "关闭前保存 closed.md")
        driver.wait_files_hidden(main_id, ["closed.md"])
        deadline = now() + 25.0
        after = recovery_snapshot(store_root)
        while now() < deadline:
            remaining = {generation["lineage"] for generation in after["generations"]}
            if closed_lineage not in remaining:
                break
            time.sleep(0.5)
            after = recovery_snapshot(store_root)
        write_json(evidence / "recovery-after.json", after)
        before_paths = {entry["path"] for entry in before["files"]}
        after_paths = {entry["path"] for entry in after["files"]}
        removed = sorted(before_paths - after_paths)
        closed_prefix = f"active/{closed_lineage}/"
        live_after = [entry for entry in after["files"]
                      if entry["path"] in live_paths]
        record("recovery_cleanup_removes_only_the_closed_lineage",
               bool(removed)
               and all(path.startswith(closed_prefix) for path in removed)
               and len(live_after) == len(live_paths)
               and all(entry["sha256"] == live_paths[entry["path"]]["sha256"]
                       for entry in live_after)
               and any("M5LIVERECOVERY9B1" in generation["source_text"]
                       and generation["lineage"] == live_lineage
                       for generation in after["generations"])
               and closed_lineage not in
               {generation["lineage"] for generation in after["generations"]},
               f"已关闭谱系 {closed_lineage[:8]}…；删除 {len(removed)} 个路径，全部在其下="
               f"{all(path.startswith(closed_prefix) for path in removed)}；"
               f"仍存谱系 {live_lineage[:8]}… 文件保持哈希="
               f"{len(live_after) == len(live_paths)}")

        # 10. 原生关窗：脏文档先否决；取消保持；放弃后最后窗口退出进程。
        live_dir = paths["live"].parent
        live_before = sha256(paths["live"])
        lock(live_dir)
        locked.append(live_dir)
        bounds = driver.window_by_id(main_id)["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45, "点击窗口关闭用例正文")
        driver.cua.call("type_text", {
            "pid": process.pid, "text": "M5WINDOWEXIT7A4",
            "delivery_mode": "foreground"}, "输入窗口关闭用例标记")
        time.sleep(AUTOSAVE_SETTLE)
        driver.wait_dirty(main_id, "live.md")
        route, target = driver.close_window(main_id, "第一次原生关窗")
        state = driver.wait_prompt(main_id)
        write_text(evidence / "window-close-route.txt",
                   f"route={route}\ntarget={target}\n")
        record("native_close_is_vetoed_while_a_document_is_dirty",
               process.poll() is None
               and len(driver.doc_windows()) == 1
               and driver.window_by_id(main_id).get("title") == "live.md",
               f"关窗路径 {route}（{target}）；进程仍在={process.poll() is None}；"
               f"窗口数 {len(driver.doc_windows())}；询问按钮 "
               + json.dumps(driver.button_labels(state), ensure_ascii=False))
        driver.click_token(main_id, driver.button(state, "取消")["element_token"],
                           "原生关窗询问选取消")
        driver.wait_prompt_gone(main_id)
        time.sleep(0.6)
        state = driver.elements(main_id, "取消后读取标签")
        record("cancel_after_native_close_keeps_window_tab_and_process",
               process.poll() is None
               and len(driver.tab_labels(state)) == 1
               and driver.window_by_id(main_id).get("title") == "live.md",
               f"标签 {driver.tab_labels(state)}；进程仍在={process.poll() is None}")

        route, target = driver.close_window(main_id, "第二次原生关窗")
        state = driver.wait_prompt(main_id)
        driver.click_token(main_id, driver.button(state, "放弃更改")["element_token"],
                           "原生关窗询问选放弃更改")
        exit_code = phase1.close(20.0)
        live_after = sha256(paths["live"])
        record("discarding_the_last_window_exits_the_process",
               exit_code is not None
               and live_before == live_after,
               f"关窗路径 {route}（{target}）；真实退出码 {exit_code}；"
               f"磁盘哈希不变={live_before == live_after}")
        unlock(live_dir)
        locked.remove(live_dir)
        phase1.driver = None

        # ---- 阶段二：菜单/Cmd+Q 退出先询问，再按真实平台生命周期结算 ----
        second = phase2.launch()
        driver = phase2.driver
        process = phase2.process
        main_id = phase2.main_id
        state = driver.elements(main_id, "平台退出阶段读取首窗标签")
        record("platform_quit_phase_starts_with_a_single_empty_window",
               second.get("title") == "Aline" and not driver.tab_labels(state),
               f"首窗标题 {second.get('title')!r}")
        quit_dir = paths["quit"].parent
        quit_before = sha256(paths["quit"])
        driver.open_and_wait(main_id, paths["quit"], "打开平台退出用例")
        lock(quit_dir)
        locked.append(quit_dir)
        bounds = driver.window_by_id(main_id)["bounds"]
        driver.focus_window(main_id)
        screen_click(clicker, phase2.evidence,
                     bounds["x"] + bounds["width"] / 2,
                     bounds["y"] + bounds["height"] * 0.45,
                     "点击平台退出用例正文")
        driver.cua.call("type_text", {
            "pid": process.pid, "text": "M5PLATFORMQUIT5A2",
            "delivery_mode": "foreground"}, "输入平台退出用例标记")
        time.sleep(AUTOSAVE_SETTLE)
        driver.wait_dirty(main_id, "quit.md")
        time.sleep(RECOVERY_SETTLE)
        store_root = phase2.home / STORE_RELATIVE
        before = recovery_snapshot(store_root)
        write_json(phase2.evidence / "recovery-before-quit.json", before)
        lineages = {generation["lineage"] for generation in before["generations"]
                    if "M5PLATFORMQUIT5A2" in generation["source_text"]}
        if len(lineages) != 1:
            raise DriverError(
                "平台退出前未找到唯一恢复谱系："
                + json.dumps(sorted(lineages), ensure_ascii=False))
        quit_lineage = next(iter(lineages))
        lineage_prefix = f"active/{quit_lineage}/"
        before_lineage = {entry["path"]: entry["sha256"] for entry in before["files"]
                          if entry["path"].startswith(lineage_prefix)}

        # 11. Aline 菜单「退出 Aline」：先询问，不绕过保护。
        driver.focus_window(main_id)
        driver.invoke(main_id, ["Aline", "退出 Aline"], "Aline 菜单退出")
        state, tree = driver.prompt_with_text(main_id, "菜单退出询问")
        write_text(phase2.evidence / "menu-quit-prompt-tree.txt", tree)
        record("menu_quit_asks_before_closing_anything",
               all(label in driver.button_labels(state) for label in PROMPT_BUTTONS)
               and "quit.md" in tree
               and process.poll() is None
               and len(driver.doc_windows()) == 1
               and driver.window_by_id(main_id).get("title") == "quit.md"
               and quit_before == sha256(paths["quit"]),
               "询问按钮 " + json.dumps(driver.button_labels(state), ensure_ascii=False)
               + f"；树含文件名={'quit.md' in tree}；进程仍在={process.poll() is None}；"
               f"磁盘哈希不变={quit_before == sha256(paths['quit'])}")

        # 12. 询问选取消：标签、窗口、进程、磁盘与恢复谱系逐字节保持。
        driver.click_token(main_id, driver.button(state, "取消")["element_token"],
                           "菜单退出询问选取消")
        driver.wait_prompt_gone(main_id)
        time.sleep(0.6)
        state = driver.elements(main_id, "取消后读取标签")
        after_cancel = recovery_snapshot(store_root)
        write_json(phase2.evidence / "recovery-after-cancel.json", after_cancel)
        kept_files = {entry["path"]: entry for entry in after_cancel["files"]}
        record("cancel_after_quit_prompt_keeps_window_document_and_recovery",
               process.poll() is None
               and len(driver.tab_labels(state)) == 1
               and driver.window_by_id(main_id).get("title") == "quit.md"
               and quit_before == sha256(paths["quit"])
               and bool(before_lineage)
               and all(path in kept_files
                       and kept_files[path]["sha256"] == digest
                       for path, digest in before_lineage.items())
               and any(generation["lineage"] == quit_lineage
                       and generation["manifest"]
                       and "M5PLATFORMQUIT5A2" in generation["source_text"]
                       for generation in after_cancel["generations"]),
               f"标签 {driver.tab_labels(state)}；进程仍在={process.poll() is None}；"
               f"谱系 {quit_lineage[:8]}… 保留文件 {len(before_lineage)} 个且哈希不变="
               f"{all(path in kept_files and kept_files[path]['sha256'] == digest for path, digest in before_lineage.items())}")

        # 13. Cmd+Q 选放弃更改：真实平台退出，磁盘不写入，不新增恢复材料。
        driver.focus_window(main_id)
        driver.hotkey(main_id, ["cmd", "q"], "Cmd+Q 平台退出")
        state = driver.wait_prompt(main_id)
        driver.click_token(main_id, driver.button(state, "放弃更改")["element_token"],
                           "平台退出询问选放弃更改")
        exit_code = phase2.close(25.0)
        after = recovery_snapshot(store_root)
        write_json(phase2.evidence / "recovery-after-quit.json", after)
        base_paths = {entry["path"] for entry in after_cancel["files"]}
        after_paths = {entry["path"] for entry in after["files"]}
        new_paths = sorted(after_paths - base_paths)
        # 放弃更改会退役该谱系：代次文件先移入 active/…/trash/ 再清理，
        # 并留下 ids/…/retired 标记；退出不得新增任何 g/ 下的代次材料。
        new_generation_paths = [path for path in new_paths
                                if path.startswith("active/") and "/g/" in path]
        base_generations = {(generation["lineage"], generation["generation"])
                            for generation in after_cancel["generations"]}
        new_generations = sorted(
            (generation["lineage"], generation["generation"])
            for generation in after["generations"]
            if (generation["lineage"], generation["generation"]) not in base_generations)
        record("cmd_q_discard_exits_with_the_real_platform_lifecycle",
               exit_code == 0
               and quit_before == sha256(paths["quit"])
               and not new_generation_paths
               and not new_generations,
               f"真实退出码 {exit_code}；磁盘哈希不变={quit_before == sha256(paths['quit'])}；"
               f"新增代次路径 {len(new_generation_paths)}，新增代次 {len(new_generations)}，"
               f"退役痕迹 {[path for path in new_paths if '/trash/' in path or path.startswith('ids/')]}")
        unlock(quit_dir)
        locked.remove(quit_dir)
        phase2.driver = None

        summary()
        return 0
    except (DriverError, CuaError) as error:
        write_text(evidence / "failure.txt", str(error))
        write_json(evidence / "checks.json", checks)
        print(f"失败：{error}", file=sys.stderr)
        return 1
    finally:
        for directory in list(locked):
            try:
                unlock(directory)
            except OSError:
                pass
        phase1.shutdown()
        phase2.shutdown()
        shutil.rmtree(fixture, ignore_errors=True)
        shutil.rmtree(work_dir, ignore_errors=True)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (DriverError, CuaError) as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)