#!/usr/bin/env python3
"""M5 任务 2.5 真窗驱动：设置发布与恢复扫描的应用级所有权。

两段隔离 HOME 生命周期，事实全部取自真实窗口的无障碍树、截图文字识别、
磁盘设置文件与恢复目录：

设置阶段（旧配置、双窗发布、过期与失败）：

1. 预置旧版部分配置 ``[appearance] mode = "dark"``：启动后首窗为暗色，
   磁盘字节原样保留（读入不回写）；
2. 两窗分别打开 ``a.md`` 与 ``b.md``；窗口 A 关闭代码语言高亮、窗口 B
   关闭正文自动换行：两个键与旧配置的 ``mode = "dark"`` 同时留在设置
   文件里，两窗正文都重绘；
3. 外部程序改写设置文件后窗口 A 再改设置：出现「设置文件已被其他程序
   改动」，外部字节未被覆盖；恢复原字节后重试成功；
4. 设置目录不可写时窗口 A 再改设置：出现「无法保存设置」，磁盘不变；
   恢复可写后重试成功，旧配置键全部保留。

恢复阶段（既有记录、重复认领）：

5. 锁定文档目录让自动保存失败，键入标记后恢复发布器写出含标记的代次，
   随后强制终止进程以保留活动谱系；
6. 同一 HOME 重启：恢复面板列出既有记录；新开第二窗；
7. 窗口 A 进入丢弃确认态（持有认领）后窗口 B 点恢复：出现「该恢复记录
   正在另一个窗口处理」，B 不打开文档且条目保留；
8. 窗口 A 取消确认后窗口 B 重试恢复成功：打开 ``seed.md`` 且正文含恢复
   标记，磁盘文档保持基线字节。

运行产物写入 ``logs/validation/m5-application-shell/run-XXXX/``（不提交），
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

from drive_m5_close_quit import lock, recovery_snapshot, unlock  # noqa: E402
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
from drive_m5_settings import (  # noqa: E402
    DARK_MEAN,
    Driver as SettingsDriver,
    click_section,
    click_until,
    close_settings,
    mean_luminance,
    pixel_diff,
    settings_file,
    settings_open,
    type_text,
)
from drive_m5_shell_gating import compile_ocr  # noqa: E402
from drive_m5_tab_strip import compile_clicker, screen_click  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5owner"
SOCKET_ENV = "ALINE_CUA_SOCKET"
WINDOW_WIDTH = 690.0
WINDOW_HEIGHT = 560.0
REWRITE_PIXEL_LIMIT = 300
AUTOSAVE_SETTLE = 2.4
RECOVERY_WAIT = 30.0
PANEL_WAIT = 25.0
# 纯数字标记：OCR 对中文与数字的识别稳定，拉丁字母曾出现 f→t 的误读。
MARKER = "7395"
LEGACY_SETTINGS = '[appearance]\nmode = "dark"\n'
CONFLICT_NEEDLE = normalize_ocr("设置文件已被其他程序改动")
FAILED_NEEDLE = normalize_ocr("无法保存设置")
CLAIMED_NEEDLE = normalize_ocr("该恢复记录正在另一个窗口处理")


def now():
    return time.time()


def within_edits(actual, expected, limit):
    """OCR 噪声容忍：两串编辑距离不超过 limit 时视为同一文字。"""
    if abs(len(actual) - len(expected)) > limit:
        return False
    previous = list(range(len(expected) + 1))
    for i, a in enumerate(actual, 1):
        current = [i]
        for j, b in enumerate(expected, 1):
            current.append(min(previous[j] + 1,
                               current[j - 1] + 1,
                               previous[j - 1] + (a != b)))
        previous = current
    return previous[-1] <= limit


def contains_near(text, needle, limit):
    """文本中是否存在与 needle 编辑距离不超过 limit 的等长片段。"""
    return any(within_edits(text[start:start + len(needle)], needle, limit)
               for start in range(len(text) - len(needle) + 1))


class Driver(SettingsDriver):
    """在设置/标签驱动之上增加未保存标识与截图文字轮询。"""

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

    def wait_text(self, window_id, needle, prefix, timeout=12.0):
        """轮询截图文字直到出现目标说明。"""
        deadline = now() + timeout
        lines, attempt = [], 0
        while now() < deadline:
            attempt += 1
            lines = self.capture_text(window_id, f"{prefix}-{attempt:02d}")
            if needle in normalize_ocr("".join(lines)):
                return lines, attempt
            time.sleep(0.4)
        raise DriverError(
            f"{prefix} 未出现 {needle!r}：文字 "
            + json.dumps(lines, ensure_ascii=False))

    def wait_labels(self, window_id, required, note, timeout=12.0):
        """等待无障碍树出现指定按钮；启动/采纳扫描可能晚于窗口外壳。"""
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            seen = self.labels(window_id)
            if all(label in seen for label in required):
                return seen
            time.sleep(0.3)
        raise DriverError(f"{note}：按钮仍是 {seen[:30]!r}")


class App:
    """一段真实进程生命周期；只管理日志句柄，HOME 由调用方保留。"""

    def __init__(self, evidence, home, socket, ocr):
        self.evidence = evidence
        self.home = home
        self.socket = socket
        self.ocr = ocr
        self.process = None
        self.stdout = None
        self.stderr = None
        self.driver = None

    def launch(self, tag):
        self.home.mkdir(parents=True, exist_ok=True)
        (self.home / "Library" / "Application Support").mkdir(
            parents=True, exist_ok=True)
        env = os.environ.copy()
        env["HOME"] = str(self.home)
        env[SOCKET_ENV] = self.socket
        self.stdout = open(self.evidence / f"app-{tag}.stdout.log",
                           "w", encoding="utf-8")
        self.stderr = open(self.evidence / f"app-{tag}.stderr.log",
                           "w", encoding="utf-8")
        self.process = subprocess.Popen(
            [str(BINARY)], env=env, stdout=self.stdout, stderr=self.stderr)
        self.driver = Driver(self.evidence, self.ocr)
        self.driver.pid = self.process.pid
        self.driver.cua = Cua(self.evidence)
        deadline = now() + STARTUP_TIMEOUT
        first = None
        while now() < deadline and first is None:
            candidates = [window for window in windows(self.driver.cua,
                                                       self.process.pid)
                          if window.get("is_on_screen")
                          and (window.get("bounds") or {}).get("width", 0) > 400]
            if candidates:
                first = candidates[0]
            else:
                time.sleep(0.3)
        if first is None:
            raise DriverError(f"{tag}：启动后没有出现主窗口")
        time.sleep(0.8)
        return self.driver, first["window_id"]

    def kill(self):
        """强制终止：绕过优雅退出，保留恢复谱系为活动状态。"""
        if self.process is not None and self.process.poll() is None:
            self.process.kill()
        self.process.wait(timeout=10)
        return self.process.returncode

    def dispose(self):
        if self.process is not None and self.process.poll() is None:
            self.process.terminate()
            if not wait_process(self.process.pid, 8.0):
                self.process.kill()
                wait_process(self.process.pid, 5.0)
        for handle in (self.stdout, self.stderr):
            if handle is not None:
                handle.close()


def wait_needle(path, needle, note, timeout=10.0):
    """轮询磁盘文件直到出现目标键；失败时带当前内容。"""
    deadline = now() + timeout
    seen = ""
    while now() < deadline:
        if path.is_file():
            seen = path.read_text(encoding="utf-8")
            if needle in seen:
                return seen
        time.sleep(0.2)
    raise DriverError(f"{note}：未写入 {needle!r}；当前 {seen[:400]!r}")


def find_generation(snapshot, needle):
    """在恢复目录快照里找源文本含标记的代次。"""
    for generation in snapshot.get("generations") or []:
        if needle in (generation.get("source_text") or ""):
            return {
                "lineage": generation.get("lineage"),
                "generation": generation.get("generation"),
                "source_bytes": generation.get("source_bytes"),
            }
    return None


def settings_fixtures(directory):
    long_line = "长行内容" * 40
    (directory / "a.md").write_text(
        "# 甲一\n\n[toc]\n\n甲一正文 alpha。\n\n"
        "```rust\nfn main() {\n    let value = 42;\n}\n```\n\n"
        f"{long_line}\n\n## 甲二\n\n甲二正文。\n", encoding="utf-8")
    (directory / "b.md").write_text(
        "# 乙一\n\n[toc]\n\n乙一正文 beta。\n\n"
        "```rust\nfn main() {\n    let value = 42;\n}\n```\n\n"
        f"{long_line}\n\n## 乙二\n\n乙二正文。\n", encoding="utf-8")


def settings_phase(evidence, socket, ocr, clicker, record):
    """旧配置读取、双窗发布、磁盘过期与写入失败。"""
    home = Path(tempfile.mkdtemp(prefix="aline-m5-owner-settings-home-"))
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-owner-settings-fixture-"))
    settings = settings_file(home)
    settings.parent.mkdir(parents=True, exist_ok=True)
    settings.write_text(LEGACY_SETTINGS, encoding="utf-8")
    settings_fixtures(fixture)
    originals = {name: (fixture / name).read_bytes() for name in ("a.md", "b.md")}
    app = App(evidence, home, socket, ocr)
    locked = []
    try:
        driver, first_id = app.launch("settings")
        time.sleep(0.5)

        # 1. 旧版部分配置：生效且不被回写。
        dark_shot = driver.shot(first_id, "legacy-dark")
        dark_mean = mean_luminance(dark_shot)
        legacy_text = settings.read_text(encoding="utf-8")
        record("legacy_partial_config_takes_effect_and_is_not_rewritten",
               dark_mean < DARK_MEAN and legacy_text == LEGACY_SETTINGS,
               f"首窗亮度 {dark_mean:.1f}（暗色门限 {DARK_MEAN:.0f}）；"
               f"磁盘旧配置未变={legacy_text == LEGACY_SETTINGS}")

        # 2. 两窗分别改不同设置：两个键与旧配置同时留在同一文件。
        driver.open_document(first_id, fixture / "a.md")
        driver.wait_title(first_id, "a.md", "第一窗打开 a.md")
        before = {window["window_id"] for window in driver.doc_windows()}
        driver.focus_window(first_id)
        driver.hotkey(first_id, ["cmd", "shift", "n"], "新建第二窗")
        driver.wait_window_count(2)
        second = next(window for window in driver.doc_windows()
                      if window["window_id"] not in before)
        second_id = second["window_id"]
        driver.open_document(second_id, fixture / "b.md")
        driver.wait_title(second_id, "b.md", "第二窗打开 b.md")
        driver.set_frame(second_id, {"x": 10, "y": 120,
                                     "width": WINDOW_WIDTH, "height": WINDOW_HEIGHT})
        driver.set_frame(first_id, {"x": 730, "y": 120,
                                    "width": WINDOW_WIDTH, "height": WINDOW_HEIGHT})
        baseline = {
            first_id: driver.shot(first_id, "baseline-a"),
            second_id: driver.shot(second_id, "baseline-b"),
        }
        settings_open(driver, first_id)
        click_section(driver, first_id, "插件")
        click_until(driver, first_id, "代码语言高亮", settings,
                    "highlight = false\n", "窗口 A 关闭代码语言高亮")
        time.sleep(1.0)
        close_settings(driver, first_id)
        settings_open(driver, second_id)
        click_section(driver, second_id, "编辑器")
        click_until(driver, second_id, "正文自动换行", settings,
                    "body_wrap = false\n", "窗口 B 关闭正文自动换行")
        time.sleep(1.0)
        close_settings(driver, second_id)
        time.sleep(0.9)
        after = {
            first_id: driver.shot(first_id, "after-a"),
            second_id: driver.shot(second_id, "after-b"),
        }
        diffs = {key: pixel_diff(baseline[key], after[key]) for key in baseline}
        published_text = settings.read_text(encoding="utf-8")
        both_keys = all(needle in published_text for needle in (
            'mode = "dark"', "highlight = false", "body_wrap = false"))
        record("two_windows_publish_different_settings_without_loss",
               both_keys and all((value or 0) > REWRITE_PIXEL_LIMIT
                                 for value in diffs.values()),
               f"设置键齐全={both_keys}；两窗重绘像素 {diffs}；"
               f"文件片段 {published_text[:400]!r}")

        # 3. 磁盘设置过期：外部改写后写入被拒，外部字节保留；重试成功。
        published = settings.read_bytes()
        external = published + "# 外部改动 2f7q\n".encode("utf-8")
        settings.write_bytes(external)
        settings_open(driver, first_id)
        click_section(driver, first_id, "插件")
        driver.click_button(first_id, "代码语言高亮", "冲突前再次点击代码语言高亮")
        lines, attempt = driver.wait_text(first_id, CONFLICT_NEEDLE, "conflict")
        kept = settings.read_bytes() == external
        record("stale_disk_settings_refuse_write_and_keep_external_bytes",
               kept,
               f"冲突提示第 {attempt} 次识别；外部字节保留={kept}；"
               f"文字 {lines[:6]}")
        settings.write_bytes(published)
        driver.click_button(first_id, "代码语言高亮", "冲突解除后重试")
        wait_needle(settings, "highlight = true\n", "冲突解除后重试写入")
        close_settings(driver, first_id)

        # 4. 设置目录不可写：报告失败且磁盘不变；恢复可写后重试成功。
        retried = settings.read_bytes()
        lock(settings.parent)
        locked.append(settings.parent)
        settings_open(driver, first_id)
        click_section(driver, first_id, "编辑器")
        driver.click_button(first_id, "正文自动换行", "不可写时点击正文自动换行")
        lines, attempt = driver.wait_text(first_id, FAILED_NEEDLE, "write-failure")
        unchanged = settings.read_bytes() == retried
        record("unwritable_settings_dir_reports_failure_and_keeps_disk",
               unchanged,
               f"失败提示第 {attempt} 次识别；磁盘未变={unchanged}；"
               f"文字 {lines[:6]}")
        unlock(settings.parent)
        locked.remove(settings.parent)
        driver.click_button(first_id, "正文自动换行", "恢复可写后重试")
        final_text = wait_needle(settings, "body_wrap = true\n", "恢复可写后重试写入")
        close_settings(driver, first_id)
        write_text(evidence / "settings-final.toml", final_text)
        docs_equal = {name: (fixture / name).read_bytes() == originals[name]
                      for name in originals}
        legacy_kept = all(needle in final_text for needle in (
            'mode = "dark"', "highlight = true", "body_wrap = true"))
        record("settings_retry_after_failure_preserves_old_config",
               legacy_kept and all(docs_equal.values()),
               f"最终设置键齐全={legacy_kept}；磁盘文档未变={docs_equal}")
    finally:
        for directory in locked:
            unlock(directory)
        app.dispose()
        shutil.rmtree(home, ignore_errors=True)
        shutil.rmtree(fixture, ignore_errors=True)


def recovery_phases(evidence, socket, ocr, clicker, record):
    """既有恢复记录的读取，以及两个窗口对同一条记录的认领仲裁。"""
    seed_evidence = evidence / "recovery-seed"
    seed_evidence.mkdir()
    arb_evidence = evidence / "recovery-arbitration"
    arb_evidence.mkdir()
    home = Path(tempfile.mkdtemp(prefix="aline-m5-owner-recovery-home-"))
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-owner-recovery-fixture-"))
    (home / "Library" / "Application Support").mkdir(parents=True, exist_ok=True)
    seed_dir = fixture / "seed"
    seed_dir.mkdir()
    document = seed_dir / "seed.md"
    baseline_text = "# 恢复仲裁\n\n基线正文，未保存的修改稍后键入。\n"
    document.write_text(baseline_text, encoding="utf-8")
    baseline_bytes = document.read_bytes()
    store_root = home / "Library" / "Application Support" / "Aline" / "recovery" / "v1"
    try:
        # 5. 制造既有恢复记录：自动保存失败保持脏，恢复发布器写出标记代次。
        app = App(seed_evidence, home, socket, ocr)
        try:
            driver, first_id = app.launch("seed")
            driver.open_document(first_id, document)
            driver.wait_title(first_id, "seed.md", "打开恢复用例")
            lock(seed_dir)
            bounds = driver.window_by_id(first_id)["bounds"]
            driver.focus_window(first_id)
            screen_click(clicker, seed_evidence,
                         bounds["x"] + bounds["width"] / 2,
                         bounds["y"] + bounds["height"] * 0.45,
                         "点击恢复用例正文")
            type_text(driver, app.process.pid, MARKER)
            time.sleep(AUTOSAVE_SETTLE)
            driver.wait_dirty(first_id, "seed.md")
            deadline = now() + RECOVERY_WAIT
            snapshot = recovery_snapshot(store_root)
            marker_generation = find_generation(snapshot, MARKER)
            while now() < deadline and marker_generation is None:
                time.sleep(1.0)
                snapshot = recovery_snapshot(store_root)
                marker_generation = find_generation(snapshot, MARKER)
            write_json(seed_evidence / "recovery-snapshot.json", snapshot)
            unchanged = document.read_bytes() == baseline_bytes
            record("dirty_document_publishes_existing_recovery_generation",
                   marker_generation is not None and unchanged,
                   f"含标记代次={marker_generation}；"
                   f"磁盘文档未被自动保存={unchanged}")
            exit_code = app.kill()
            write_json(seed_evidence / "process.json", {
                "pid": app.process.pid,
                "exit_code": exit_code,
                "killed": True,
                "home": display_path(home),
            })
        finally:
            unlock(seed_dir)
            app.dispose()

        # 6. 同一 HOME 重启：面板列出既有记录，再开第二窗。
        app = App(arb_evidence, home, socket, ocr)
        try:
            driver, first_id = app.launch("arbitration")
            labels = driver.wait_labels(first_id, ("恢复", "丢弃"),
                                        "等待恢复面板", PANEL_WAIT)
            tree = driver.tree(first_id)
            write_text(arb_evidence / "panel-tree.txt", tree)
            # GPUI 不把静态文字放进无障碍树：标题与记录条目由截图文字识别，
            # 逐条目按钮（恢复/丢弃）由无障碍树证明。
            panel_lines = driver.capture_text(first_id, "panel-text")
            # OCR 偶发形近字误读（曾把「的」读成「钓」）：标题按编辑距离 1
            # 容忍，原始识别行一并写入证据供复核。
            title_seen = any(within_edits(normalize_ocr(line),
                                          "未保存的恢复记录", 1)
                             for line in panel_lines)
            record_seen = any("恢复记录" in line for line in panel_lines)
            write_json(arb_evidence / "recovery-snapshot.json",
                       recovery_snapshot(store_root))
            record("existing_recovery_record_listed_after_restart",
                   title_seen and record_seen
                   and "恢复" in labels and "丢弃" in labels,
                   f"面板标题可见={title_seen}；记录条目可见={record_seen}；"
                   f"逐条目按钮 {labels[:8]}；文字 {panel_lines[:8]}")
            before = {window["window_id"] for window in driver.doc_windows()}
            driver.focus_window(first_id)
            driver.hotkey(first_id, ["cmd", "shift", "n"], "新建第二窗")
            driver.wait_window_count(2)
            second = next(window for window in driver.doc_windows()
                          if window["window_id"] not in before)
            second_id = second["window_id"]
            driver.wait_labels(second_id, ("恢复", "丢弃"),
                               "等待第二窗采纳已安装扫描", 15.0)

            # 7. A 进入丢弃确认态后 B 的恢复被拒。
            driver.click_button(first_id, "丢弃", "窗口 A 请求丢弃")
            driver.wait_label(first_id, "确认丢弃", "窗口 A 出现丢弃确认")
            driver.click_button(second_id, "恢复", "窗口 B 尝试恢复")
            lines, attempt = driver.wait_text(second_id, CLAIMED_NEEDLE,
                                              "claim-refused")
            titles = driver.titles()
            b_labels = driver.labels(second_id)
            record("second_window_cannot_claim_record_in_confirmation",
                   titles.get(second_id) == "Aline"
                   and "恢复" in b_labels and "丢弃" in b_labels,
                   f"B 窗口标题 {titles.get(second_id)!r}（未打开文档）；"
                   f"按钮 {b_labels[:8]}；提示第 {attempt} 次识别；"
                   f"文字 {lines[:6]}")

            # 8. A 取消后 B 重试恢复成功，正文含恢复标记。
            driver.click_button(first_id, "取消", "窗口 A 取消丢弃确认")
            driver.wait_label(first_id, "恢复", "窗口 A 回到可用状态")
            driver.click_button(second_id, "恢复", "窗口 B 重试恢复")
            driver.wait_title(second_id, "seed.md", "窗口 B 恢复出文档")
            lines = driver.capture_text(second_id, "restored-document")
            # 同一识别行必须含恢复后的基线句，且标记允许 1 个字符的 OCR 误读。
            restored = any(
                "基线正文，未保存的修改稍后键入" in normalize_ocr(line)
                and contains_near(normalize_ocr(line), MARKER, 1)
                for line in lines)
            disk_kept = document.read_bytes() == baseline_bytes
            record("claim_released_on_cancel_lets_second_window_restore",
                   restored and disk_kept,
                   f"恢复后正文含标记={restored}；磁盘文档保持基线={disk_kept}；"
                   f"文字 {lines[:8]}")
        finally:
            app.dispose()
    finally:
        unlock(seed_dir)
        shutil.rmtree(home, ignore_errors=True)
        shutil.rmtree(fixture, ignore_errors=True)


def main():
    evidence = output_directory(CHECK_NAME)
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5-owner-bin-"))
    socket = real_cua_socket()
    os.environ[SOCKET_ENV] = socket
    ocr = compile_ocr(work_dir)
    clicker = compile_clicker(work_dir)
    if not BINARY.is_file():
        raise DriverError("缺少 target/debug/aline；先运行 cargo build --bin aline")
    write_json(evidence / "launch.json", {
        "binary": display_path(BINARY),
        "binary_bytes": BINARY.stat().st_size,
        "binary_sha256": sha256(BINARY),
        "cua_socket": display_path(socket),
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
    })
    checks = []

    def record(name, passed, detail):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(evidence / "checks.json", checks)
        if not passed:
            raise DriverError(f"{name}: {detail}")

    try:
        settings_phase(evidence, socket, ocr, clicker, record)
        recovery_phases(evidence, socket, ocr, clicker, record)
        summary = ["M5 任务 2.5 真窗取证：全部检查通过", ""]
        summary += [f"- {check['name']}: {check['detail']}" for check in checks]
        write_text(evidence / "summary.txt", "\n".join(summary) + "\n")
        print("\n".join(summary))
        return 0
    except DriverError as error:
        write_text(evidence / "failure.txt", str(error))
        write_json(evidence / "checks.json", checks)
        print(f"失败：{error}", file=sys.stderr)
        return 1
    finally:
        shutil.rmtree(work_dir, ignore_errors=True)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except DriverError as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)
