#!/usr/bin/env python3
"""M5 任务 3.4/8.1 真窗驱动：逐标签图片视口（两图一文）。

在隔离 HOME 下启动一个真实窗口，按顺序核对：

1. 打开一个 Markdown 文档，再从文件树打开甲图：图片成为独立标签，标题取文件名；
2. 甲图切到 1:1 再放大到 125%，拖拽改变平移；
3. 乙图先以损坏字节打开：标签进入可重试失败态并保留路径；修复文件后
   重试成功，按适应模式显示；
4. 在甲、乙、文档三个标签间切换：各自百分比与画面独立，互不重置；
5. 从文档标签重复打开甲图：复用原标签，125% 与平移保留；
6. 关闭图片预览插件：两个图片标签都显示暂停说明并保留路径；此时经文件
   面板选择新图片被拦截并给出说明，不新增标签、不替换当前图片；
7. 插件关闭期间正文内嵌图片仍绘制；
8. 插件关闭期间把窗口改高，再重新启用：甲图恢复手动 125% 与平移，乙图
   按新视口重新计算适应百分比；
9. 文件树打开图片等价于文件面板打开，树选中跟随当前标签；关闭甲图后
   乙图和正文仍可读，正常重启不恢复图片标签。

默认用真实设置页启停插件，无加载延迟。使用 `--late-results` 可单跑
Debug 加载延迟反例，观察切换、关闭后的迟到图像是否复活。

事实来自窗口标题、无障碍节点（标签角色/名称/几何、按钮名称）、系统文字
识别与截图颜色统计；动作只经 cua-driver 投递。运行产物写入
``logs/validation/m5-application-shell/run-XXXX/``（不提交），退出码 0
表示全部检查通过。
"""

from __future__ import annotations

import argparse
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

from PIL import Image, ImageChops  # noqa: E402

from drive_m5_multiwindow import (  # noqa: E402
    BINARY,
    CHECK_NAME,
    SESSION as CAPTURE_SESSION,
    STARTUP_TIMEOUT,
    DriverError,
    real_cua_socket,
    sha256,
    wait_process,
)
from drive_m5_settings import (  # noqa: E402
    Driver as SettingsDriver,
    click_section,
    click_until,
    close_settings,
    settings_file,
    settings_open,
)
from drive_m5_tab_strip import compile_clicker  # noqa: E402
from drive_m5_workspace_sidebar import Driver  # noqa: E402
from m4_open_cua import Cua, DriverError as CuaError, windows  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from validation_output import output_directory  # noqa: E402

# 与 3.2 相同的 CUA 会话标签；驱动仅复用既有封装。
IMAGE_TAB_TIMEOUT = 20.0
QUADRANT_SIZE = (1600, 1200)
BLOCK_SIZE = (120, 80)
INITIAL_FRAME = {"x": 120, "y": 80, "width": 1000, "height": 560}
TALLER_FRAME = {"x": 120, "y": 80, "width": 1000, "height": 760}
MIN_SATURATION = 102
TOLERANCE = 100

# 夹具色避开界面语义色；绿色只属于乙图，红色只属于正文内嵌图。
COLORS = {
    "magenta": (200, 30, 200),
    "cyan": (0, 180, 220),
    "indigo": (30, 70, 150),
    "yellow": (240, 200, 20),
    "green": (0, 200, 0),
    "red": (200, 20, 20),
}
QUADRANTS = (
    ("magenta", 0, 0),
    ("cyan", 1, 0),
    ("indigo", 0, 1),
    ("yellow", 1, 1),
)

UNSUPPORTED_PHRASE = "不是受支持的图片格式"
DISABLED_PHRASE = "预览已暂停"
BLOCKED_PHRASE = "无法打开新的预览"
LOADING_PHRASE = "正在加载图片"
DELAY_ENV = "ALINE_M4_PREVIEW_DELAY_MS"
DELAY_MS = 10000


def now():
    return time.time()


def matches_phrase(text, phrase):
    """OCR 容错包含：Vision 偶尔漏读结构助词「的」。"""
    return phrase.replace("的", "") in text.replace("的", "")


def build_fixture(directory):
    """确定性生成四象限甲图、损坏的乙图、正文块图与带图文档。"""
    directory.mkdir(parents=True, exist_ok=True)
    width, height = QUADRANT_SIZE
    quadrants = Image.new("RGB", QUADRANT_SIZE)
    for name, column, row in QUADRANTS:
        box = (
            column * width // 2,
            row * height // 2,
            (column + 1) * width // 2,
            (row + 1) * height // 2,
        )
        quadrants.paste(
            Image.new("RGB", (box[2] - box[0], box[3] - box[1]), COLORS[name]), box)
    quadrants.save(directory / "alpha.png", format="PNG")
    # 乙图先写非图片字节，修复见 repair_beta()。
    (directory / "beta.png").write_bytes(b"not an image\n")
    Image.new("RGB", BLOCK_SIZE, COLORS["red"]).save(directory / "block.png", format="PNG")
    Image.new("RGB", (64, 32), (255, 105, 180)).save(
        directory / "gamma.png", format="PNG")
    (directory / "doc.md").write_text(
        "# 正文图片\n\n内嵌图片仍应可读。\n\n![块](block.png)\n", encoding="utf-8")


def repair_beta(fixture):
    """把损坏的乙图替换为可解码的大图，供重试用例使用。"""
    Image.new("RGB", QUADRANT_SIZE, COLORS["green"]).save(
        fixture / "beta.png", format="PNG")


def color_mask(image, color, tolerance=TOLERANCE, min_saturation=MIN_SATURATION):
    difference = ImageChops.difference(image, Image.new("RGB", image.size, color))
    red, green, blue = difference.split()
    worst = ImageChops.lighter(ImageChops.lighter(red, green), blue)
    mask = worst.point(lambda value: 255 if value <= tolerance else 0)
    saturation = image.convert("HSV").split()[1]
    gate = saturation.point(lambda value: 255 if value >= min_saturation else 0)
    return ImageChops.multiply(mask, gate)


def measure(shot, window, content):
    """按颜色统计内容区内的像素数与包围盒（窗口逻辑点）。"""
    with Image.open(shot) as screenshot:
        image = screenshot.convert("RGB")
    width, height = image.size
    scale = width / float(window["width"])
    left, top, right, bottom = content
    left = max(0, round(left * scale))
    top = max(0, round(top * scale))
    right = min(width, round(right * scale))
    bottom = min(height, round(bottom * scale))
    image = image.crop((left, top, right, bottom))
    report = {"scale": round(scale, 4), "shot": Path(shot).name}
    for name, color in COLORS.items():
        region = color_mask(image, color)
        box = region.getbbox()
        report[name] = {
            "pixels": region.histogram()[255],
            "bbox": None
            if box is None
            else [
                round((box[0] + left) / scale, 2),
                round((box[1] + top) / scale, 2),
                round((box[2] + left) / scale, 2),
                round((box[3] + top) / scale, 2),
            ],
        }
    return report


def percent_in(text):
    matches = re.findall(r"(\d{1,3})\s*%", text)
    if not matches:
        return None
    values = {int(match) for match in matches}
    if len(values) != 1:
        raise DriverError("同屏出现多个百分比：" + ",".join(str(value) for value in sorted(values)))
    return values.pop()


def capture(driver, window_id, name, note=""):
    """截图 + 系统文字识别 + 颜色统计 + 标签列表，组成一次观察。"""
    lines = driver.capture_text(window_id, name, max_image_dimension=0)
    text = "\n".join(lines)
    window = driver.window_by_id(window_id)["bounds"]
    tabs_state = driver.elements(window_id, note or f"读取标签：{name}")
    splitter = driver.find_label(tabs_state, "调整侧栏宽度", "AXSplitter")["frame"]
    top = splitter["y"] - window["y"]
    content = (splitter["x"] + splitter["w"] - window["x"], top,
               window["width"], top + splitter["h"])
    colors = measure(driver.evidence / f"{name}.png", window, content)
    return {
        "note": note or name,
        "text": text,
        "flat": re.sub(r"\s+", "", text),
        "percent": percent_in(text),
        "window": window,
        "content": content,
        "tabs": driver.tab_labels(tabs_state),
        "colors": colors,
        "shot": f"{name}.png",
    }


def summary(state):
    return {
        "note": state.get("note"),
        "percent": state.get("percent"),
        "text": state.get("text"),
        "window": state.get("window"),
        "scale": state["colors"]["scale"],
        "tabs": state.get("tabs"),
        "pixels": {name: state["colors"][name]["pixels"] for name in COLORS},
    }


def wait_for(driver, window_id, predicate, note, timeout=30.0, interval=0.7, *, shot="wait"):
    deadline = now() + timeout
    state = None
    while now() < deadline:
        state = capture(driver, window_id, shot)
        if predicate(state):
            return state
        time.sleep(interval)
    write_json(driver.evidence / "wait-failure.json",
               {"note": note, "last": summary(state) if state else None})
    raise DriverError("等待超时：" + note)


def alpha_visible(state):
    return any(state["colors"][name]["pixels"] > 100
               for name in ("magenta", "cyan", "indigo", "yellow"))


def column_edge(state):
    """甲图左右分界的横坐标。

    平移只改变它，窗口改高不影响它；即使竖向平移把某一行象限推出
    画面，另一行仍给出同一条分界。四象限都不可见时返回 None。
    """
    colors = state["colors"]
    left = [colors[name]["bbox"][2] for name in ("magenta", "indigo")
            if colors[name]["pixels"] > 100 and colors[name]["bbox"]]
    if left:
        return max(left)
    right = [colors[name]["bbox"][0] for name in ("cyan", "yellow")
             if colors[name]["pixels"] > 100 and colors[name]["bbox"]]
    return min(right) if right else None


def beta_visible(state):
    return state["colors"]["green"]["pixels"] > 100


def tab_named(state, name):
    prefix = name + " — "
    return next((label for label in state["tabs"] if label.startswith(prefix)), None)


def click_button(driver, window_id, label, note):
    state = driver.elements(window_id, "读取按钮：" + label)
    element = driver.button(state, label)
    driver.click_token(window_id, element["element_token"], note)


def open_and_wait(driver, window_id, document, note, attempts=3):
    """打开文件并等标题生效；面板偶发未送达时整轮重来。"""
    last = None
    for attempt in range(attempts):
        try:
            driver.open_tab(window_id, document)
            return driver.wait_title(window_id, document.name, note, timeout=8.0)
        except (DriverError, CuaError) as error:
            last = error
            driver.step("打开未生效，整轮重试", {
                "attempt": attempt + 1,
                "title": driver.window_by_id(window_id).get("title"),
            })
            driver.dismiss_extra_windows(window_id)
            time.sleep(1.0)
    raise last


def activate_tab(driver, window_id, name, note):
    state = driver.elements(window_id, "读取标签：" + name)
    labels = driver.tab_labels(state)
    label = next((label for label in labels if label.startswith(name + " — ")), None)
    if label is None:
        raise DriverError(f"标签栏没有 {name}：{labels}")
    element = next(element for element in driver.tab_elements(state)
                   if element.get("label") == label)
    driver.click_token(window_id, element["element_token"], note)
    driver.wait_title(window_id, name, note)


def open_tree_image(driver, window_id, name, note):
    state = driver.wait_tree_item(window_id, name, note)
    row = driver.tree_item(state, name)
    driver.click_token(window_id, row["element_token"], note)
    driver.wait_title(window_id, name, note)


def set_preview_enabled(driver, window_id, home, enabled):
    settings = SettingsDriver(driver.evidence, driver.ocr)
    settings.pid = driver.pid
    settings.cua = driver.cua
    settings_open(settings, window_id)
    click_section(settings, window_id, "插件")
    value = "true" if enabled else "false"
    click_until(settings, window_id, "图片预览", settings_file(home),
                f"image_preview = {value}", f"图片预览设置为 {value}")
    close_settings(settings, window_id)


def wait_main_window(driver):
    deadline = now() + STARTUP_TIMEOUT
    while now() < deadline:
        candidates = [window for window in windows(driver.cua, driver.pid)
                      if window.get("is_on_screen")
                      and (window.get("bounds") or {}).get("width", 0) > 400]
        if candidates:
            return candidates[0]
        time.sleep(0.3)
    raise DriverError("启动后没有出现主窗口")


def wait_tree_selection(driver, window_id, expected):
    state = driver.wait_tree_item(window_id, expected, "等待活动文件对应树行")
    deadline = now() + IMAGE_TAB_TIMEOUT
    while now() < deadline:
        selected = [row["label"] for row in driver.tree_items(state)
                    if row.get("selected") is True or row.get("value") == "1"]
        if selected == [expected]:
            return selected
        time.sleep(0.3)
        state = driver.elements(window_id, "读取真实树选中态")
    raise DriverError(f"树选中 {selected}，预期仅 {expected}")


def check_late_results(driver, window_id, fixture, record):
    open_and_wait(driver, window_id, fixture / "doc.md", "打开文档")
    open_and_wait(driver, window_id, fixture / "alpha.png", "打开延迟读取的甲图")
    loading = capture(driver, window_id, "injected-loading")
    record("delay_injection_reaches_loading",
           LOADING_PHRASE in loading["flat"] and loading["percent"] is None
           and not alpha_visible(loading) and tab_named(loading, "alpha.png") is not None,
           summary(loading))
    activate_tab(driver, window_id, "doc.md", "加载期间切回文档")
    state = driver.elements(window_id, "读取甲图关闭钮")
    close = driver.close_button(state, "alpha.png")
    driver.click_token(window_id, close["element_token"], "关闭仍在加载的甲图")
    driver.wait_tab_count(window_id, 1)
    hold = DELAY_MS / 1000 + 1.0
    start = time.monotonic()
    time.sleep(hold)
    after = capture(driver, window_id, "injected-after-close")
    record("closed_tab_does_not_adopt_its_late_image_result",
           len(after["tabs"]) == 1 and tab_named(after, "doc.md") is not None
           and not alpha_visible(after) and after["colors"]["red"]["pixels"] > 100,
           {"seconds_after_close": round(time.monotonic() - start, 3), **summary(after)})


def compile_injector(directory):
    """编译仓库内的滚轮注入器；它走系统事件流，坐标是屏幕点。"""
    binary = directory / "inject_scroll_wheel"
    source = Path(__file__).resolve().parent / "inject_scroll_wheel.swift"
    build = subprocess.run(
        ["swiftc", "-O", str(source), "-o", str(binary)],
        capture_output=True, text=True, timeout=120)
    if build.returncode:
        raise DriverError(f"编译滚轮注入器失败：{build.stderr[:400]}")
    return binary


def inject_wheel(driver, screen_x, screen_y, delta_x, delta_y, note):
    driver.wheel_serial += 1
    result = subprocess.run(
        [str(driver.wheel_injector), str(round(screen_x, 1)),
         str(round(screen_y, 1)), str(delta_x), str(delta_y)],
        capture_output=True, text=True, timeout=30)
    write_json(driver.evidence / f"wheel-{driver.wheel_serial:02d}.json", {
        "note": note,
        "screen_point": [round(screen_x, 1), round(screen_y, 1)],
        "delta": [delta_x, delta_y],
        "exit_code": result.returncode,
    })
    if result.returncode:
        raise DriverError(f"滚轮注入失败：{result.stderr[-400:]}")


def drag_pan(driver, window_id, state, note):
    """从内容区中心向右下拖拽 (+120,+80)；未生效时退回系统滚轮注入。

    向右下平移让左上象限留在画面里，竖向偏移再大也不会把衡量平移的
    左右分界推出可见区；环境的杂散滚动只会改变纵向，分界横坐标不变。
    """
    window = state["window"]
    scale = state["colors"]["scale"]
    left, top, right, bottom = state["content"]
    center_x = (left + right) / 2.0
    center_y = (top + bottom) / 2.0
    from_x = center_x * scale
    from_y = center_y * scale
    to_x = (center_x + 120.0) * scale
    to_y = (center_y + 80.0) * scale
    # 拖拽要求同一会话里刚读过该窗口；无障碍读取走另一会话，这里补一次。
    driver.cua.call("get_window_state", {
        "pid": driver.pid,
        "window_id": window_id,
        "session": CAPTURE_SESSION,
        "include_accessibility_tree": False,
        "include_screenshot": True,
        "max_image_dimension": 0,
        "screenshot_out_file": str(driver.evidence / "drag-frame.png"),
    }, "拖拽前建立截图上下文")
    attempts = []
    before = column_edge(state)
    for mode in ("foreground", "background"):
        driver.cua.call("drag", {
            "pid": driver.pid,
            "window_id": window_id,
            "session": CAPTURE_SESSION,
            "from_x": from_x, "from_y": from_y,
            "to_x": to_x, "to_y": to_y,
            "delivery_mode": mode,
        }, f"{note}（{mode}）")
        time.sleep(0.8)
        after = capture(driver, window_id, f"drag-{mode}")
        attempts.append({"mode": mode, "percent": after["percent"],
                         "column_edge": column_edge(after)})
        if column_edge(after) != before:
            return after, attempts
    # 拖拽均未生效：在内容区中心注入真实滚轮事件（屏幕坐标，不经截图换算）。
    inject_wheel(driver, window["x"] + center_x, window["y"] + center_y,
                 120, 0, f"{note}（滚轮兜底）")
    time.sleep(0.8)
    after = capture(driver, window_id, "drag-wheel")
    attempts.append({"mode": "wheel", "percent": after["percent"],
                     "column_edge": column_edge(after)})
    return after, attempts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--late-results", action="store_true", help="仅运行延迟回执反例")
    parser.add_argument("--binary", type=Path, default=BINARY, help="待验证的构建产物")
    args = parser.parse_args()
    binary = args.binary.resolve()
    evidence = output_directory(CHECK_NAME)
    print(f"证据 {display_path(evidence)}", flush=True)
    home = Path(tempfile.mkdtemp(prefix="aline-img-", dir="/tmp"))
    config = settings_file(home)
    config.parent.mkdir(parents=True, mode=0o700)
    config.write_text('[general]\nlanguage = "zh-CN"\n', encoding="utf-8")
    fixture = Path(tempfile.mkdtemp(prefix="aline-img-", dir="/tmp"))
    ocr_dir = Path(tempfile.mkdtemp(prefix="aline-m5-image-tabs-ocr-"))
    socket = real_cua_socket()
    os.environ["ALINE_CUA_SOCKET"] = socket
    build_fixture(fixture)
    ocr = ocr_dir / "read_text"
    compile_ocr = subprocess.run(
        ["swiftc", str(Path(__file__).resolve().parent / "fixtures" / "read_text.swift"),
         "-o", str(ocr)],
        capture_output=True, text=True, timeout=120)
    if compile_ocr.returncode:
        raise DriverError(f"编译文字识别夹具失败：{compile_ocr.stderr[:400]}")
    wheel = compile_injector(ocr_dir)
    driver = Driver(evidence, ocr, compile_clicker(ocr_dir), wheel)
    driver.wheel_injector = wheel
    env = os.environ.copy()
    env["HOME"] = str(home)
    env["ALINE_CUA_SOCKET"] = socket
    env.pop(DELAY_ENV, None)
    env.pop("ALINE_M4_MEDIA_BUDGET", None)
    if args.late_results:
        env[DELAY_ENV] = str(DELAY_MS)
    stdout_path = evidence / "app.stdout.log"
    stderr_path = evidence / "app.stderr.log"
    if not binary.is_file():
        raise DriverError("缺少待核对的 aline；先运行 cargo build --bin aline")
    write_json(evidence / "launch.json", {
        "binary": display_path(binary),
        "binary_bytes": binary.stat().st_size,
        "binary_sha256": sha256(binary),
        "host": subprocess.check_output(["sw_vers"], text=True).strip(),
        "architecture": subprocess.check_output(["uname", "-m"], text=True).strip(),
        "media_budget_override": False,
        "preview_delay_ms": DELAY_MS if args.late_results else None,
        "home": display_path(home),
        "fixture": display_path(fixture),
        "cua_socket": display_path(socket),
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "initial_frame": INITIAL_FRAME,
        "taller_frame": TALLER_FRAME,
    })
    stdout = open(stdout_path, "w", encoding="utf-8")
    stderr = open(stderr_path, "w", encoding="utf-8")
    process = subprocess.Popen([str(binary)], env=env, stdout=stdout, stderr=stderr)
    checks = []

    def record(name, passed, detail):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(evidence / "checks.json", checks)
        if not passed:
            raise DriverError(f"{name}: {detail}")
        print(f"PASS {name}", flush=True)

    try:
        driver.pid = process.pid
        driver.cua = Cua(evidence)
        first = wait_main_window(driver)
        main_id = first["window_id"]
        time.sleep(0.8)
        state = driver.elements(main_id, "读取首窗标签")
        record("cold_start_single_empty_window",
               first.get("title") == "Aline" and not driver.tab_labels(state),
               f"首窗标题为 {first.get('title')!r}，标签数为 {len(driver.tab_labels(state))}")

        driver.set_frame(main_id, INITIAL_FRAME)
        window = driver.window_by_id(main_id)["bounds"]
        write_json(evidence / "initial-window.json", {"bounds": window})
        record("window_frame_is_usable",
               window["width"] >= 900 and window["height"] >= 520,
               f"初始窗口 {window}")
        if args.late_results:
            check_late_results(driver, main_id, fixture, record)
            print(f"延迟回执检查全部通过，证据 {display_path(evidence)}")
            return 0

        # 1. 打开文档，再从文件树实际新开甲图。
        open_and_wait(driver, main_id, fixture / "doc.md", "打开文档")
        driver.wait_tab_count(main_id, 1)
        driver.open_folder(main_id, fixture)
        open_tree_image(driver, main_id, "alpha.png", "从文件树打开甲图")
        wait_tree_selection(driver, main_id, "alpha.png")
        base = wait_for(driver, main_id, alpha_visible, "等待甲图适应视图",
                        shot="case-alpha-fit")
        fit_alpha = base["percent"]
        write_json(evidence / "case-alpha-fit.json", {
            **summary(base),
            "note": "甲图以独立标签打开：标题取文件名，默认适应且不放大",
        })
        record("alpha_opens_in_its_own_tab_at_fit",
               len(base["tabs"]) == 2
               and tab_named(base, "doc.md") is not None
               and tab_named(base, "alpha.png") == f"alpha.png — {(fixture / 'alpha.png').resolve()}"
               and driver.window_by_id(main_id).get("title") == "alpha.png"
               and fit_alpha is not None and fit_alpha < 100,
               f"标签 {json.dumps([label.split(' — ')[0] for label in base['tabs']], ensure_ascii=False)}；"
               f"百分比 {fit_alpha}")

        # 2. 甲图 1:1 → 125%，拖拽平移。
        click_button(driver, main_id, "原始尺寸", "甲图切到 1:1")
        state = wait_for(driver, main_id, lambda s: s["percent"] == 100,
                         "等待甲图 1:1")
        click_button(driver, main_id, "放大", "甲图放大一档")
        state = wait_for(driver, main_id, lambda s: s["percent"] == 125,
                         "等待甲图 125%")
        before = column_edge(state)
        state, attempts = drag_pan(driver, main_id, state, "甲图拖拽平移")
        after = column_edge(state)
        shift = None if before is None or after is None else round(after - before, 2)
        write_json(evidence / "case-alpha-zoom-pan.json", {
            **summary(state),
            "fit_percent": fit_alpha,
            "percent_after_zoom": state["percent"],
            "edge_before": before,
            "edge_after": after,
            "shift": shift,
            "attempts": attempts,
            "note": "甲图 100%→125%；拖拽（或滚轮兜底）改变左右分界且不改变缩放",
        })
        moved = shift is not None and abs(shift) >= 8
        record("alpha_manual_zoom_and_pan_apply",
               state["percent"] == 125 and moved,
               f"百分比 {state['percent']}；左右分界 {before}→{after}；"
               f"尝试 {[a['mode'] for a in attempts]}")
        alpha_percent = state["percent"]
        alpha_edge = after

        # 3. 乙图损坏 → 重试。
        open_and_wait(driver, main_id, fixture / "beta.png", "打开损坏的乙图")
        state = wait_for(driver, main_id,
                         lambda s: matches_phrase(s["flat"], UNSUPPORTED_PHRASE),
                         "等待乙图失败说明", shot="case-beta-error")
        write_json(evidence / "case-beta-error.json", {
            **summary(state),
            "has_retry": "重试" in state["flat"],
            "has_path": "beta.png" in state["flat"],
            "green_pixels": state["colors"]["green"]["pixels"],
            "note": "损坏的乙图标签保留路径并提供重试，不绘制图像",
        })
        record("broken_image_shows_retry_and_keeps_its_tab",
               len(state["tabs"]) == 3
               and "重试" in state["flat"]
               and "beta.png" in state["flat"]
               and state["colors"]["green"]["pixels"] == 0,
               f"标签数 {len(state['tabs'])}；重试={'重试' in state['flat']}；"
               f"路径={'beta.png' in state['flat']}")

        repair_beta(fixture)
        click_button(driver, main_id, "重试", "修复后重试乙图")
        state = wait_for(driver, main_id,
                         lambda s: s["percent"] is not None and beta_visible(s),
                         "等待乙图重试成功", shot="case-beta-retry")
        beta_fit = state["percent"]
        write_json(evidence / "case-beta-retry.json", {
            **summary(state),
            "percent": beta_fit,
            "green_pixels": state["colors"]["green"]["pixels"],
            "note": "修复文件后重试成功，乙图按适应模式显示",
        })
        record("retry_after_repair_loads_the_image_at_fit",
               beta_fit is not None and beta_fit < 100 and beta_visible(state),
               f"百分比 {beta_fit}；绿色像素 {state['colors']['green']['pixels']}")

        # 4. 三标签切换：各自百分比与画面独立。
        activate_tab(driver, main_id, "alpha.png", "切回甲图")
        alpha_state = wait_for(driver, main_id,
                               lambda s: s["percent"] == alpha_percent
                               and alpha_visible(s) and not beta_visible(s),
                               "等待甲图恢复自己的视口")
        activate_tab(driver, main_id, "beta.png", "切到乙图")
        beta_state = wait_for(driver, main_id,
                              lambda s: s["percent"] == beta_fit
                              and beta_visible(s) and not alpha_visible(s),
                              "等待乙图自己的视口")
        activate_tab(driver, main_id, "doc.md", "切到文档")
        doc_state = wait_for(driver, main_id,
                             lambda s: s["percent"] is None
                             and s["colors"]["red"]["pixels"] > 100,
                             "等待文档与内嵌图片")
        write_json(evidence / "case-per-tab-viewports.json", {
            "alpha": {"percent": alpha_state["percent"],
                      "boundary": alpha_state["colors"]["magenta"]["bbox"],
                      "tabs": alpha_state["tabs"]},
            "beta": {"percent": beta_state["percent"],
                     "green_bbox": beta_state["colors"]["green"]["bbox"],
                     "tabs": beta_state["tabs"]},
            "document": {"percent": doc_state["percent"],
                         "red_pixels": doc_state["colors"]["red"]["pixels"],
                         "tabs": doc_state["tabs"]},
            "note": "三个标签各自保留缩放与画面；文档标签没有预览百分比",
        })
        record("each_tab_keeps_its_own_viewport_and_content",
               alpha_state["percent"] == alpha_percent
               and beta_state["percent"] == beta_fit
               and doc_state["percent"] is None
               and doc_state["colors"]["red"]["pixels"] > 100,
               f"甲 {alpha_state['percent']}%、乙 {beta_state['percent']}%、"
               f"文档百分比 {doc_state['percent']}，正文红块 "
               f"{doc_state['colors']['red']['pixels']} 像素")

        # 5. 从文档标签重复打开甲图：复用原标签且视口保留。
        open_and_wait(driver, main_id, fixture / "alpha.png", "重复打开甲图")
        state = wait_for(driver, main_id,
                         lambda s: s["percent"] == alpha_percent and alpha_visible(s),
                         "等待复用甲图视口", shot="case-same-path-reuse")
        edge = column_edge(state)
        write_json(evidence / "case-same-path-reuse.json", {
            **summary(state),
            "percent_before": alpha_percent,
            "percent_after": state["percent"],
            "edge_before": alpha_edge,
            "edge_after": edge,
            "note": "同路径再次打开只激活原标签，保留 125% 与平移",
        })
        record("same_path_reopens_the_existing_tab_with_its_view",
               len(state["tabs"]) == 3
               and state["percent"] == alpha_percent
               and edge is not None
               and alpha_edge is not None
               and abs(edge - alpha_edge) <= 4,
               f"标签数 {len(state['tabs'])}；百分比 {state['percent']}；"
               f"左右分界 {alpha_edge}→{edge}")

        # 6. 关闭插件：两个图片标签暂停，新图片被拦截。
        set_preview_enabled(driver, main_id, home, False)
        state = wait_for(driver, main_id,
                         lambda s: matches_phrase(s["flat"], DISABLED_PHRASE),
                         "等待甲图暂停说明", shot="case-preview-disabled-alpha")
        activate_tab(driver, main_id, "beta.png", "切到已暂停的乙图")
        paused_beta = wait_for(driver, main_id,
                               lambda s: matches_phrase(s["flat"], DISABLED_PHRASE),
                               "等待乙图暂停说明", shot="case-preview-disabled-beta")
        write_json(evidence / "case-preview-disabled.json", {
            "alpha": summary(state),
            "beta": summary(paused_beta),
            "note": "插件关闭后两个图片标签均显示暂停说明并保留路径",
        })
        record("disabling_preview_pauses_every_image_tab",
               len(state["tabs"]) == 3 and state["tabs"] == paused_beta["tabs"]
               and all(tab_named(view, name) == f"{name} — {(fixture / name).resolve()}"
                       and view["percent"] is None
                       and not alpha_visible(view) and not beta_visible(view)
                       for name, view in (("alpha.png", state), ("beta.png", paused_beta))),
               f"两个标签均暂停且保留路径；标签数 {len(state['tabs'])}")
        activate_tab(driver, main_id, "alpha.png", "回到甲图后尝试打开其它图片")

        # 面板确认偶尔丢失（面板已关但选择未送达）：以拦截说明是否出现
        # 判定送达，未出现时清理遗留窗口后整轮重开，避免把投递失败当作产品缺陷。
        blocked = None
        blocked_attempts = []
        for attempt in range(3):
            try:
                driver.open_tab(main_id, fixture / "gamma.png")
            except (DriverError, CuaError) as error:
                blocked_attempts.append(
                    {"attempt": attempt + 1, "error": str(error)})
                driver.dismiss_extra_windows(main_id)
                driver.focus_window(main_id)
                time.sleep(1.0)
                continue
            deadline = now() + 15.0
            while now() < deadline:
                blocked = capture(driver, main_id, f"blocked-open-{attempt + 1}")
                if matches_phrase(blocked["flat"], BLOCKED_PHRASE):
                    break
                time.sleep(0.7)
            if blocked is not None and matches_phrase(blocked["flat"], BLOCKED_PHRASE):
                blocked_attempts.append({"attempt": attempt + 1, "feedback": True})
                break
            blocked_attempts.append({
                "attempt": attempt + 1,
                "feedback": False,
                "tabs": blocked["tabs"] if blocked else None,
                "title": driver.window_by_id(main_id).get("title"),
            })
            driver.dismiss_extra_windows(main_id)
            driver.focus_window(main_id)
            time.sleep(1.0)
        if blocked is None:
            raise DriverError(f"插件关闭时的图片打开未送达面板确认：{blocked_attempts}")
        write_json(evidence / "case-blocked-open.json", {
            **summary(blocked),
            "has_feedback": matches_phrase(blocked["flat"], BLOCKED_PHRASE),
            "title": driver.window_by_id(main_id).get("title"),
            "gamma_tab": tab_named(blocked, "gamma.png"),
            "attempts": blocked_attempts,
            "note": "插件关闭时选择新图片：说明被拦截，标题与标签集合不变",
        })
        record("disabled_preview_blocks_new_image_opens_with_feedback",
               blocked is not None
               and matches_phrase(blocked["flat"], BLOCKED_PHRASE)
               and len(blocked["tabs"]) == 3
               and tab_named(blocked, "gamma.png") is None
               and driver.window_by_id(main_id).get("title") == "alpha.png",
               f"说明={blocked and matches_phrase(blocked['flat'], BLOCKED_PHRASE)}；"
               f"标签数 {len(blocked['tabs']) if blocked else None}；"
               f"标题 {driver.window_by_id(main_id).get('title')!r}")

        # 7. 插件关闭期间正文内嵌图片仍可读。
        activate_tab(driver, main_id, "doc.md", "暂停期间切到文档")
        body = wait_for(driver, main_id,
                        lambda s: s["percent"] is None
                        and s["colors"]["red"]["pixels"] > 100,
                        "等待暂停期间的正文图片", shot="case-inline-image-while-disabled")
        write_json(evidence / "case-inline-image-while-disabled.json", {
            **summary(body),
            "red_pixels": body["colors"]["red"]["pixels"],
            "title": driver.window_by_id(main_id).get("title"),
            "note": "插件关闭时文档正文的内嵌图片仍正常绘制，且没有预览百分比",
        })
        record("inline_body_image_stays_readable_while_preview_is_disabled",
               body["colors"]["red"]["pixels"] > 100 and body["percent"] is None,
               f"红色像素 {body['colors']['red']['pixels']}；百分比 {body['percent']}")

        # 8. 暂停期间把窗口改高，再启用：手动恢复 125%，适应按新视口重算。
        activate_tab(driver, main_id, "alpha.png", "改尺寸前切回甲图")
        height_before = driver.window_by_id(main_id)["bounds"]["height"]
        driver.set_frame(main_id, TALLER_FRAME)
        window_after = driver.window_by_id(main_id)["bounds"]
        write_json(evidence / "case-resize-while-disabled.json", {
            "height_before": height_before,
            "window_after": window_after,
            "note": "插件暂停期间把窗口改高，内容区随之变高",
        })
        record("window_grows_while_preview_is_disabled",
               window_after["height"] >= height_before + 80,
               f"窗口高 {height_before}→{window_after['height']}")

        set_preview_enabled(driver, main_id, home, True)
        state = wait_for(driver, main_id,
                         lambda s: s["percent"] == alpha_percent and alpha_visible(s),
                         "等待甲图恢复手动视口", timeout=40.0, shot="case-reenabled-manual")
        edge = column_edge(state)
        write_json(evidence / "case-reenabled-manual.json", {
            **summary(state),
            "percent_before": alpha_percent,
            "percent_after": state["percent"],
            "edge_before": alpha_edge,
            "edge_after": edge,
            "note": "重新启用后甲图恢复手动 125%，平移仍被约束在图像内",
        })
        record("re_enabling_restores_the_manual_zoom_per_tab",
               state["percent"] == alpha_percent
               and edge is not None
               and alpha_edge is not None
               and abs(edge - alpha_edge) <= 4,
               f"百分比 {state['percent']}；左右分界 {alpha_edge}→{edge}")

        activate_tab(driver, main_id, "beta.png", "启用后切到乙图")
        beta_after = wait_for(driver, main_id,
                              lambda s: s["percent"] is not None and beta_visible(s),
                              "等待乙图按新视口重新适应", shot="case-reenabled-fit")
        write_json(evidence / "case-reenabled-fit.json", {
            **summary(beta_after),
            "fit_before": beta_fit,
            "fit_after": beta_after["percent"],
            "green_pixels": beta_after["colors"]["green"]["pixels"],
            "note": "重新启用后乙图仍为适应模式，并按改高后的视口重算百分比",
        })
        record("re_enabling_recomputes_fit_for_the_taller_viewport",
               beta_after["percent"] is not None
               and beta_after["percent"] > beta_fit
               and beta_visible(beta_after),
               f"适应百分比 {beta_fit}→{beta_after['percent']}；"
               f"绿色像素 {beta_after['colors']['green']['pixels']}")

        selected = wait_tree_selection(driver, main_id, "beta.png")
        open_tree_image(driver, main_id, "alpha.png", "从文件树定位原有甲图")
        selected += wait_tree_selection(driver, main_id, "alpha.png")
        tree_preview = wait_for(
            driver, main_id, lambda s: s["percent"] == alpha_percent and alpha_visible(s),
            "等待从文件树定位的图片保留原视口", shot="case-tree-preview")
        activate_tab(driver, main_id, "doc.md", "从标签栏切回文档")
        selected += wait_tree_selection(driver, main_id, "doc.md")
        record("tree_selection_follows_image_tabs_and_tree_open_reuses_viewport",
               len(tree_preview["tabs"]) == 3 and column_edge(tree_preview) == edge,
               f"树选中顺序 {selected}，标签数 {len(tree_preview['tabs'])}，"
               f"图片边界 {edge}→{column_edge(tree_preview)}")

        state = driver.elements(main_id, "读取甲图关闭钮")
        close = driver.close_button(state, "alpha.png")
        driver.click_token(main_id, close["element_token"], "从正文关闭甲图标签")
        driver.wait_tab_count(main_id, 2)
        doc = capture(driver, main_id, "document-after-image-closed")
        activate_tab(driver, main_id, "beta.png", "关闭甲图后切到乙图")
        other = capture(driver, main_id, "other-image-after-close")
        record("closing_one_image_keeps_other_tabs_and_body_image",
               tab_named(doc, "alpha.png") is None and doc["colors"]["red"]["pixels"] > 100
               and tab_named(other, "beta.png") is not None and beta_visible(other),
               f"关闭后标签 {other['tabs']}，正文红色像素 {doc['colors']['red']['pixels']}")
        driver.hotkey(main_id, ["cmd", "q"], "正常退出")
        exit_code = process.wait(timeout=20)
        if exit_code != 0:
            raise DriverError(f"正常退出状态为 {exit_code}")
        process = subprocess.Popen([str(binary)], env=env, stdout=stdout, stderr=stderr)
        driver.pid = process.pid
        restarted = wait_main_window(driver)["window_id"]
        driver.wait_title(restarted, "Aline", "等待重启空窗")
        time.sleep(1.0)
        state = driver.elements(restarted, "核对重启后无旧标签")
        labels = driver.tab_labels(state)
        record("normal_restart_does_not_resurrect_image_tabs",
               labels == [] and len(driver.doc_windows()) == 1,
               f"重启后窗口数 {len(driver.doc_windows())}，标签 {labels}")

        summary_lines = ["M5 任务 3.4/8.1 真窗取证：全部检查通过", ""]
        summary_lines += [
            f"- {check['name']}: {check['detail']}" for check in checks]
        summary_path = evidence / "summary.txt"
        write_text(summary_path, "\n".join(summary_lines) + "\n")
        print(summary_path.read_text(encoding="utf-8"), end="")
        return 0
    except (DriverError, CuaError, subprocess.TimeoutExpired) as error:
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
    except (DriverError, CuaError) as error:
        print(f"失败：{error}", file=sys.stderr)
        sys.exit(1)
