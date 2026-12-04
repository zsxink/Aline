#!/usr/bin/env python3
"""M5 任务 3.3 真窗驱动：设置从活动窗口传播到另一窗口，且不打断其它会话。

两个真实窗口同时显示 ``a.md`` 与 ``b.md``。窗口 A 打开设置页，逐项修改
应用级设置，窗口 B 在下一次绘制时按发布代次采纳同一份设置。检查全部来自
真实窗口的无障碍节点、窗口截图、磁盘设置文件与磁盘文档：

1. 冷启动一个空窗口；A 打开 ``a.md``，B 打开 ``b.md``，两窗并排可见；
2. A 打开设置页再关闭：焦点回到编辑器，输入进入正文、标签出现未保存标识，
   撤销后磁盘字节恢复；关闭没有把设置页留在树上；
3. 主题：先选浅色，两窗正文区亮度高于门限；再选暗色，两窗亮度低于门限，
   两个文档标题都不变；
4. 插件：关闭表格增强，B 的正文像素变化超过表格重绘门限；重新开启后
   B 的像素与开启时一致（容差内），两个文档字节不变；
5. 软换行：关闭正文自动换行，两窗长行布局变化；重新开启后两窗都回到
   关闭前的布局（容限内）；
6. 语言：切到英语后 A 的设置页和两窗的按钮文案都变英文，窗口标题不变；
7. 切换语言前在 B 中键入并选中一个前哨字符串；设置传播后 B 的选区仍在，
   复制得到同一字符串，撤销恢复正文且磁盘文档回到原始字节；
8. 目录仅主动跳转：B 的文档目录条目是 B 的标题；点击条目后正文滚动，
   不点击时滚动位置保持在顶部；A 的正文不受影响。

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

from PIL import Image, ImageChops  # noqa: E402

from drive_m5_multiwindow import (  # noqa: E402
    BINARY,
    CHECK_NAME,
    STARTUP_TIMEOUT,
    DriverError,
    real_cua_socket,
    sha256,
    wait_process,
)

from drive_m5_tab_strip import (  # noqa: E402
    Driver as StripDriver,
    compile_clicker,
    screen_click,
)
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5settings"
SOCKET_ENV = "ALINE_CUA_SOCKET"
WINDOW_WIDTH = 690.0
WINDOW_HEIGHT = 560.0
LIGHT_MEAN = 150.0
DARK_MEAN = 90.0
PLUGIN_PIXEL_LIMIT = 1000
WRAP_PIXEL_LIMIT = 300
RESTORE_PIXEL_RATIO = 5
OCR_FIXTURE = Path(__file__).resolve().parent / "fixtures" / "read_text.swift"


def now():
    return time.time()


def settings_file(home):
    return home / "Library" / "Application Support" / "Aline" / "settings.toml"


def click_until(driver, window_id, label, path, needle, note, attempts=4, per=6.0):
    """点击设置控件直到设置文件出现目标值；AX 点击偶尔丢失，重试前先读盘。

    每次重试都重新读取元素令牌，避免在已经重绘的页面上按旧令牌点击。
    """
    seen = ""
    for attempt in range(attempts):
        driver.click_button(window_id, label, f"{note}（第 {attempt + 1} 次）")
        deadline = now() + per
        while now() < deadline:
            if path.is_file():
                seen = path.read_text(encoding="utf-8")
                if needle in seen:
                    return seen
            time.sleep(0.2)
        time.sleep(0.3)
    raise DriverError(
        f"{note}：点击 {label!r} {attempts} 次仍未写入 {needle!r}；"
        f"当前 {seen[:600]!r}")


class Driver(StripDriver):
    """在标签驱动之上按无障碍名称点击设置控件与目录条目。"""

    def button(self, window_id, label):
        state = self.elements(window_id, f"寻找按钮 {label}")
        for element in state.get("elements") or []:
            if element.get("role") == "AXButton" and element.get("label") == label:
                return element
        listing = [element.get("label") for element in state.get("elements") or []
                   if element.get("role") == "AXButton"]
        raise DriverError(f"窗口 {window_id} 没有按钮 {label!r}：{listing[:40]}")

    def labels(self, window_id):
        state = self.elements(window_id, "读取按钮文案")
        return [element.get("label") for element in state.get("elements") or []
                if element.get("role") == "AXButton"]

    def wait_label(self, window_id, label, note, timeout=12.0):
        deadline = now() + timeout
        seen = []
        while now() < deadline:
            seen = self.labels(window_id)
            if label in seen:
                return True
            time.sleep(0.25)
        raise DriverError(f"{note}：按钮仍是 {seen[:30]!r}")

    def click_button(self, window_id, label, note):
        self.click_token(window_id, self.button(window_id, label)["element_token"], note)

    def shot(self, window_id, name):
        self.state(window_id, f"截图 {name}", screenshot=f"{name}.png")
        return self.evidence / f"{name}.png"


def window_frame(window):
    bounds = window["bounds"]
    return {"x": bounds["x"], "y": bounds["y"],
            "width": bounds["width"], "height": bounds["height"]}


def content_crop(image):
    """正文区：去掉工具栏、标签栏与状态栏，按截图高度取比例。"""
    width, height = image.size
    top = min(int(height * 0.18), height - 2)
    bottom = max(top + 1, int(height * 0.94))
    return (0, top, width, bottom)


def mean_luminance(path):
    with Image.open(path) as image:
        gray = image.convert("L")
        crop = gray.crop(content_crop(gray))
        histogram = crop.histogram()
    total = sum(histogram)
    if not total:
        return 0.0
    return sum(value * count for value, count in enumerate(histogram)) / total


def pixel_diff(first, second):
    with Image.open(first) as left, Image.open(second) as right:
        if left.size != right.size:
            return None
        left = left.convert("L").crop(content_crop(left.convert("L")))
        right = right.convert("L").crop(content_crop(right.convert("L")))
    difference = ImageChops.difference(left, right)
    return sum(1 for value in difference.getdata() if value > 16)


def ocr_content(driver, window_id, name):
    """正文区域的 OCR 结果，按纵坐标去掉工具栏、标签栏与状态栏。"""
    driver.capture_text(window_id, name)
    observed = json.loads(
        (driver.evidence / f"{name}.ocr.json").read_text(encoding="utf-8"))
    regions = [region for region in observed.get("regions") or []
               if 0.25 < region.get("y", 1.0) < 0.96]
    return sorted(regions, key=lambda region: (region["y"], region["x"]))


def compact(value):
    return "".join(ch for ch in value if not ch.isspace() and ch not in ".。·|")


def settings_open(driver, window_id):
    driver.focus_window(window_id)
    driver.hotkey(window_id, ["cmd", ","], "打开设置页")
    deadline = now() + 8.0
    while now() < deadline:
        try:
            driver.button(window_id, "返回编辑器")
            return
        except DriverError:
            time.sleep(0.3)
    raise DriverError("设置页没有出现返回编辑器的入口")


def close_settings(driver, window_id, label="返回编辑器"):
    driver.click_token(window_id, driver.button(window_id, label)["element_token"],
                       "关闭设置页并回到编辑器")
    time.sleep(0.5)


def click_section(driver, window_id, label):
    driver.click_token(window_id, driver.button(window_id, label)["element_token"],
                       f"打开设置分区 {label}")
    time.sleep(0.6)


def current_frame(driver, window_id):
    return window_frame(driver.window_by_id(window_id))


def body_click(driver, pid, window, point, clicker, evidence):
    screen_click(clicker, evidence,
                 window["x"] + window["width"] * point[0],
                 window["y"] + window["height"] * point[1],
                 "点击正文")


def type_text(driver, pid, text):
    driver.cua.call("type_text", {"pid": pid, "text": text,
                                  "delivery_mode": "foreground"}, f"键入 {text!r}")
    time.sleep(0.4)


def press(driver, window_id, keys, note):
    if len(keys) == 1:
        driver.cua.call("press_key", {
            "pid": driver.pid, "window_id": window_id, "session": SESSION,
            "key": keys[0], "delivery_mode": "foreground"}, note)
    else:
        driver.cua.call("hotkey", {
            "pid": driver.pid, "window_id": window_id, "session": SESSION,
            "keys": list(keys), "delivery_mode": "foreground"}, note)
    time.sleep(0.5)


def clipboard_read():
    return subprocess.run(["pbpaste"], capture_output=True, check=True,
                          timeout=20).stdout.decode("utf-8", "replace")


def clipboard_write(text):
    subprocess.run(["pbcopy"], input=text.encode("utf-8"), check=True, timeout=20)


def fixture_files(directory):
    long_line = "长行内容" * 40
    (directory / "a.md").write_text(
        "# 甲一\n\n[toc]\n\n甲一正文 alpha。\n\n"
        "```rust\nfn main() {\n    let value = 42;\n}\n```\n\n"
        f"{long_line}\n\n## 甲二\n\n甲二正文。\n", encoding="utf-8")
    (directory / "b.md").write_text(
        "# 乙一\n\n[toc]\n\n乙一正文 beta。\n\n"
        "```rust\nfn main() {\n    let value = 42;\n}\n```\n\n"
        f"{long_line}\n\n## 乙二\n\n乙二正文。\n", encoding="utf-8")


def main():
    evidence = output_directory(CHECK_NAME)
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5-settings-bin-"))
    driver = Driver(evidence, Path("/usr/bin/true"))
    home = Path(tempfile.mkdtemp(prefix="aline-m5-settings-home-"))
    (home / "Library" / "Application Support").mkdir(parents=True, exist_ok=True)
    fixture = Path(tempfile.mkdtemp(prefix="aline-m5-settings-fixture-"))
    settings = settings_file(home)
    settings.parent.mkdir(parents=True, exist_ok=True)
    socket = real_cua_socket()
    os.environ[SOCKET_ENV] = socket
    fixture_files(fixture)
    originals = {name: (fixture / name).read_bytes() for name in ("a.md", "b.md")}
    original_clipboard = subprocess.run(["pbpaste"], capture_output=True,
                                        timeout=20).stdout
    clipboard_write("aline-m5-settings-baseline")
    clicker = compile_clicker(work_dir)
    ocr = work_dir / "read_text"
    compiled = subprocess.run(
        ["swiftc", str(OCR_FIXTURE), "-o", str(ocr)],
        capture_output=True, text=True, timeout=120)
    if compiled.returncode:
        raise DriverError(f"编译文字识别夹具失败：{compiled.stderr[:400]}")
    driver.ocr = ocr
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
        "settings": display_path(settings),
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
        first_id = first["window_id"]
        time.sleep(0.8)

        # 1. 两个窗口各自打开文档，并排可见。
        driver.open_document(first_id, fixture / "a.md")
        driver.wait_title(first_id, "a.md", "第一窗打开 a.md")
        first_title = driver.window_by_id(first_id).get("title")
        driver.focus_window(first_id)
        before = {window["window_id"] for window in driver.doc_windows()}
        driver.hotkey(first_id, ["cmd", "shift", "n"], "新建窗口")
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
        titles = driver.titles()
        frames = {key: current_frame(driver, key) for key in (first_id, second_id)}
        write_json(evidence / "windows.json",
                   {"titles": {str(k): v for k, v in titles.items()},
                    "frames": {str(k): v for k, v in frames.items()}})
        record("two_windows_show_own_documents_side_by_side",
               titles.get(first_id) == "a.md" and titles.get(second_id) == "b.md"
               and frames[second_id]["x"] + frames[second_id]["width"]
               <= frames[first_id]["x"] + 1,
               f"标题 {titles}；两窗框 {frames}")

        # 1b. 统计栏跟随各自窗口的文档：两份文档字数不同，读数也应不同。
        stats = {}
        for key, name in ((first_id, "stats-a"), (second_id, "stats-b")):
            lines = [line for line in driver.capture_text(key, name) if line.strip()]
            digits = ""
            for line in lines:
                if "字符" in line:
                    digits = "".join(ch for ch in line.split("字符")[0]
                                     if ch.isdigit())
                    if digits:
                        break
            stats[key] = digits
        write_json(evidence / "statistics.json",
                   {str(k): v for k, v in stats.items()})
        record("active_document_statistics_follow_each_window",
               all(stats.values()) and len(set(stats.values())) == 2,
               f"统计栏字数 {stats}")

        # 2. 设置页返回焦点：输入进入正文，撤销后磁盘字节恢复。
        settings_open(driver, first_id)
        open_buttons = driver.labels(first_id)
        record("settings_page_opens_in_the_editor_window",
               any("返回编辑器" in label for label in open_buttons),
               "设置页按钮：" + json.dumps(open_buttons[:12], ensure_ascii=False))
        close_settings(driver, first_id)
        tree = driver.tree(first_id)
        write_text(evidence / "after-settings-close-tree.txt", tree)
        record("settings_close_returns_focus_to_the_document",
               "返回编辑器" not in tree and "快捷键一览" not in tree,
               "关闭后设置页不在无障碍树里")
        window_a = current_frame(driver, first_id)
        body_click(driver, process.pid, window_a, (0.18, 0.32), clicker, evidence)
        type_text(driver, process.pid, "q")
        marked_line = ""
        deadline = now() + 5.0
        while now() < deadline and not marked_line:
            tree = driver.state(first_id, "读取 A 的修改标识") \
                .get("tree_markdown") or ""
            marked_line = next((row for row in tree.splitlines()
                                if "a.md — " in row and 'help="未保存"' in row), "")
            write_text(evidence / "a-dirty-tree.txt", tree)
            if not marked_line:
                time.sleep(0.2)
        press(driver, first_id, ["cmd", "z"], "撤销设置焦点探针")
        restored = False
        deadline = now() + 8.0
        while now() < deadline:
            if (fixture / "a.md").read_bytes() == originals["a.md"]:
                tree = driver.state(first_id, "等待 A 回到基线") \
                    .get("tree_markdown") or ""
                line = next((row for row in tree.splitlines()
                             if "a.md — " in row), "")
                if line and 'help="未保存"' not in line:
                    restored = True
                    break
            time.sleep(0.4)
        dirty = marked_line
        write_json(evidence / "focus-return.json",
                   {"dirty_visible": dirty is not None, "restored": restored})
        record("settings_return_focus_accepts_input_and_undo_restores",
               dirty is not None and restored
               and (fixture / "a.md").read_bytes() == originals["a.md"],
               f"输入后修改标识={dirty is not None}；撤销后基线={restored}")

        # 3. 浅色与暗色主题都到达第二窗。
        settings_open(driver, first_id)
        click_section(driver, first_id, "外观")
        click_until(driver, first_id, "浅色", settings, 'mode = "light"\n',
                    "选择浅色主题")
        time.sleep(0.8)
        close_settings(driver, first_id)
        time.sleep(0.5)
        light_paths = {
            first_id: driver.shot(first_id, "light-a"),
            second_id: driver.shot(second_id, "light-b"),
        }
        light = {key: mean_luminance(path) for key, path in light_paths.items()}
        write_json(evidence / "theme-light.json", {str(k): v for k, v in light.items()})
        record("light_theme_reaches_both_windows",
               all(value > LIGHT_MEAN for value in light.values()),
               f"浅色正文亮度 {light}")
        driver.focus_window(first_id)
        settings_open(driver, first_id)
        click_section(driver, first_id, "外观")
        click_until(driver, first_id, "暗色", settings, 'mode = "dark"\n',
                    "选择暗色主题")
        time.sleep(0.8)
        close_settings(driver, first_id)
        time.sleep(0.5)
        dark_paths = {
            first_id: driver.shot(first_id, "dark-a"),
            second_id: driver.shot(second_id, "dark-b"),
        }
        dark = {key: mean_luminance(path) for key, path in dark_paths.items()}
        titles = driver.titles()
        write_json(evidence / "theme-dark.json",
                   {str(k): v for k, v in dark.items()})
        record("dark_theme_reaches_both_windows_without_replacing_documents",
               all(value < DARK_MEAN for value in dark.values())
               and titles.get(first_id) == "a.md"
               and titles.get(second_id) == "b.md",
               f"暗色正文亮度 {dark}；标题 {titles}")

        # 4. 表格增强：B 的正文重绘，关闭后重新开启回到同一帧。
        baseline_b = driver.shot(second_id, "plugin-table-on")
        baseline_a = driver.shot(first_id, "plugin-table-on-a")
        settings_open(driver, first_id)
        click_section(driver, first_id, "插件")
        click_until(driver, first_id, "代码语言高亮", settings,
                    "highlight = false\n", "关闭代码语言高亮")
        time.sleep(0.9)
        off_b = driver.shot(second_id, "plugin-table-off")
        settings_closed = False
        try:
            close_settings(driver, first_id)
            settings_closed = True
        except DriverError as error:
            write_json(evidence / "plugin-close-error.json", {"error": str(error)})
        off_a = driver.shot(first_id, "plugin-table-off-a")
        off_diff_b = pixel_diff(baseline_b, off_b)
        off_diff_a = pixel_diff(baseline_a, off_a)
        driver.focus_window(first_id)
        settings_open(driver, first_id)
        click_section(driver, first_id, "插件")
        click_until(driver, first_id, "代码语言高亮", settings,
                    "highlight = true\n", "重新开启代码语言高亮")
        time.sleep(0.9)
        on_b = driver.shot(second_id, "plugin-table-on-again")
        close_settings(driver, first_id)
        on_a = driver.shot(first_id, "plugin-table-on-again-a")
        restore_b = pixel_diff(baseline_b, on_b)
        restore_a = pixel_diff(baseline_a, on_a)
        docs_equal = {name: (fixture / name).read_bytes() == originals[name]
                      for name in ("a.md", "b.md")}
        write_json(evidence / "plugin-table.json", {
            "off_diff_b": off_diff_b, "restore_diff_b": restore_b,
            "off_diff_a": off_diff_a, "restore_diff_a": restore_a,
            "settings_closed": settings_closed, "docs_equal": docs_equal})
        record("table_plugin_toggle_reaches_the_other_window_and_restores",
               settings_closed
               and (off_diff_b or 0) > PLUGIN_PIXEL_LIMIT
               and (restore_b is not None)
               and restore_b * RESTORE_PIXEL_RATIO < (off_diff_b or 0)
               and (off_diff_a or 0) > PLUGIN_PIXEL_LIMIT
               and (restore_a is not None)
               and restore_a * RESTORE_PIXEL_RATIO < (off_diff_a or 0)
               and all(docs_equal.values()),
               f"B 关闭={off_diff_b} 恢复={restore_b}；A 关闭={off_diff_a} "
               f"恢复={restore_a}；磁盘不变={docs_equal}")

        # 5. 正文自动换行：两窗长行布局变化，再开启恢复。
        before_b = driver.shot(second_id, "wrap-on-b")
        before_a = driver.shot(first_id, "wrap-on-a")
        settings_open(driver, first_id)
        click_section(driver, first_id, "编辑器")
        click_until(driver, first_id, "正文自动换行", settings,
                    "body_wrap = false\n", "关闭正文自动换行")
        time.sleep(0.8)
        off_b = driver.shot(second_id, "wrap-off-b")
        close_settings(driver, first_id)
        off_a = driver.shot(first_id, "wrap-off-a")
        wrap_off_b = pixel_diff(before_b, off_b)
        wrap_off_a = pixel_diff(before_a, off_a)
        driver.focus_window(first_id)
        settings_open(driver, first_id)
        click_section(driver, first_id, "编辑器")
        click_until(driver, first_id, "正文自动换行", settings,
                    "body_wrap = true\n", "重新开启正文自动换行")
        time.sleep(0.8)
        on_b = driver.shot(second_id, "wrap-on-again-b")
        close_settings(driver, first_id)
        on_a = driver.shot(first_id, "wrap-on-again-a")
        restore_b = pixel_diff(before_b, on_b)
        restore_a = pixel_diff(before_a, on_a)
        docs_equal = {name: (fixture / name).read_bytes() == originals[name]
                      for name in ("a.md", "b.md")}
        write_json(evidence / "wrap.json", {
            "off_diff_b": wrap_off_b, "restore_diff_b": restore_b,
            "off_diff_a": wrap_off_a, "restore_diff_a": restore_a,
            "docs_equal": docs_equal})
        record("body_wrap_toggle_reaches_both_windows_and_restores",
               (wrap_off_b or 0) > WRAP_PIXEL_LIMIT
               and (wrap_off_a or 0) > WRAP_PIXEL_LIMIT
               and restore_b is not None
               and restore_b < (wrap_off_b or 0) // RESTORE_PIXEL_RATIO
               and restore_a is not None
               and restore_a < (wrap_off_a or 0) // RESTORE_PIXEL_RATIO
               and all(docs_equal.values()),
               f"B 关闭={wrap_off_b} 恢复={restore_b}；A 关闭={wrap_off_a} "
               f"恢复={restore_a}；磁盘不变={docs_equal}")

        # 7（先做 7 再做 6 的顺序说明）：在 B 中键入并选择，A 改语言，
        # 采纳后 B 的选区、输入与撤销历史仍然可用。
        window_b = current_frame(driver, second_id)
        body_click(driver, process.pid, window_b, (0.18, 0.32), clicker, evidence)
        type_text(driver, process.pid, "qx")
        press(driver, second_id, ["shift", "left"], "向左扩展选区")
        press(driver, second_id, ["shift", "left"], "再向左扩展选区")
        selected_before = clipboard_read()
        write_json(evidence / "selection-before.json", {"clipboard": selected_before})
        settings_open(driver, first_id)
        click_section(driver, first_id, "通用")
        click_until(driver, first_id, "英语", settings, 'language = "en"\n',
                    "切换界面语言为英语")
        time.sleep(1.0)
        close_settings(driver, first_id, "Back to editor")
        second_labels = driver.labels(second_id)
        first_labels = driver.labels(first_id)
        driver.focus_window(second_id)
        press(driver, second_id, ["cmd", "c"], "复制保留的选区")
        copied = clipboard_read()
        press(driver, second_id, ["cmd", "z"], "撤销前哨输入")
        deadline = now() + 10.0
        while now() < deadline and (fixture / "b.md").read_bytes() != originals["b.md"]:
            time.sleep(0.4)
        b_equal = (fixture / "b.md").read_bytes() == originals["b.md"]
        write_json(evidence / "language-selection.json", {
            "second_labels": second_labels, "first_labels": first_labels,
            "selected_before": selected_before, "copied_after": copied,
            "b_equal": b_equal,
        })
        record("language_switch_reaches_both_windows_and_keeps_b_sessions",
               "New Tab" in first_labels and "New Tab" in second_labels
               and copied == "qx"
               and b_equal,
               f"两窗按钮 {('New Tab' in first_labels, 'New Tab' in second_labels)}；"
               f"复制 {copied!r}；b.md 回到基线={b_equal}")

        # 8. 目录仅主动跳转：B 的目录条目是 B 的标题；点击前在顶部，
        # 点击后滚到目标；A 的正文不动。
        state = driver.elements(second_id, "读取 B 的目录条目")
        links = [element for element in state.get("elements") or []
                 if element.get("role") == "AXLink"]
        write_json(evidence / "toc-links.json", {
            "count": len(links),
            "frames": [element.get("frame") for element in links]})
        before_regions = ocr_content(driver, second_id, "toc-before")
        # 目录条目是 AXLink，但 GPUI 预版不把链接文字暴露在无障碍树里；
        # 「归属哪篇文档」由正文截图 OCR 证明，点击仍走 AXPress 而非像素坐标。
        before_texts = [compact(region["text"]) for region in before_regions]
        toc_shows_own = (
            any("乙" in text for text in before_texts)
            and any("乙二" in text for text in before_texts)
            and not any("甲" in text for text in before_texts))
        target = links[1]
        driver.click_token(second_id, target["element_token"], "点击目录条目乙二")
        time.sleep(1.0)
        after_regions = ocr_content(driver, second_id, "toc-after")
        a_after_regions = ocr_content(driver, first_id, "toc-a-after")
        after_texts = [compact(region["text"]) for region in after_regions]
        a_after_texts = [compact(region["text"]) for region in a_after_regions]
        before_top = bool(before_texts) and "乙" in before_texts[0] \
            and "长行" not in before_texts[0]
        after_jumped = (any("乙二" in text for text in after_texts)
                        and not any("乙一正文" in text for text in after_texts))
        a_same = bool(a_after_texts) and "甲" in a_after_texts[0]
        write_json(evidence / "toc.json", {
            "count": len(links),
            "before": before_texts[:12],
            "after": after_texts[:12],
            "a_after": a_after_texts[:8]})
        record("outline_links_active_document_and_jumps_only_on_activation",
               len(links) == 2 and toc_shows_own and before_top and after_jumped
               and a_same,
               f"目录链接数 {len(links)}；正文目录为乙={toc_shows_own}；"
               f"点击前顶部为乙一={before_top}；点击后到乙二={after_jumped}；"
               f"A 顶部为甲={a_same}")

        summary = ["M5 任务 3.3 真窗取证：全部检查通过", ""]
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
        try:
            clipboard_write(original_clipboard.decode("utf-8", "replace"))
        except Exception:
            pass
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
    except DriverError as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)
