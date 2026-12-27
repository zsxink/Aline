#!/usr/bin/env python3
"""M4 代码高亮与表格增强真实窗口取证（任务 4.1）。

被测事实（PL-02、PLUGIN-05、PLUGIN-08）：
- 高亮开启时，代码块按独立代码主题/模式取表面、语法色与行号色；语言识别
  来自围栏 info，未知语言回退普通代码（有代码表面与行号，无语法色）。
- 关闭高亮后代码表面、文字与行号回到当前内容主题普通代码样式，行号与换行
  保留；独立代码主题/模式保留暂停，重新启用按原配置恢复。
- 固定/跟随矩阵：两维跟随则随应用外观变化，任一维固定则固定维不被应用
  外观覆盖；逐次读取应用 stderr 的 `m4-app-appearance` 记录核对 15 种组合。
- 表格增强开启时行下边界与表头列右边界出现可聚焦的“+”插入按钮；关闭后
  按钮消失。按钮复用 M3 表格核心命令，插入结果与 `plan_table_command`
  的期望文本逐字节一致。

截图里的代码表面色、语法色与行号色按调色板常量判定；插入结果以保存后的
磁盘字节比对。应用侧只经 `ALINE_M2_EVIDENCE_DIR`/`ALINE_M1_READONLY_EVIDENCE_DIR`
采样器记录关闭状态。

运行会短暂切换到前台 Aline 实例，以测得真实鼠标悬停。
用法：drive_m4_highlight_table.py --evidence <证据目录>
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))

from drive_m2_editable_window import DriverError, ROOT, WindowDriver  # noqa: E402
from drive_m2_external_conflict import check_single_instance  # noqa: E402
from drive_m4_body_media import capture, latest_shot, near, window_scale  # noqa: E402
from m4_open_cua import cua_for, open_document  # noqa: E402
from evidence_paths import write_json, write_text  # noqa: E402
from validation_output import require_validation_path  # noqa: E402

APP_BINARY = ROOT / "target" / "debug" / "aline"

CONTENT_TOP = 70.0
CONTENT_BOTTOM = 630.0

# 调色板常量来自 crates/aline-ui/src/native_window/code_palette.rs（原型
# docs/prototype/legacy/themes/*/highlight.json）；这里是独立抄录的期望值。
PALETTES = {
    ("Aline", "Light"): {"background": (0xF4, 0xF7, 0xF5),
                         "line_number": (0x68, 0x72, 0x6E),
                         "keyword": (0x26, 0x75, 0x61)},
    ("Aline", "Dark"): {"background": (0x2D, 0x32, 0x32),
                        "line_number": (0xA4, 0xAB, 0xA8),
                        "keyword": (0x8B, 0xD4, 0xBD)},
    ("Aline", "Sepia"): {"background": (0xF2, 0xED, 0xDF),
                         "line_number": (0x72, 0x69, 0x58),
                         "keyword": (0x46, 0x6D, 0x53)},
    ("GitHub", "Light"): {"background": (0xF6, 0xF8, 0xFA),
                          "line_number": (0x59, 0x63, 0x6E),
                          "keyword": (0xCF, 0x22, 0x2E)},
    ("GitHub", "Dark"): {"background": (0x16, 0x1B, 0x22),
                         "line_number": (0x91, 0x98, 0xA1),
                         "keyword": (0xFF, 0x7B, 0x72)},
    ("GitHub", "Sepia"): {"background": (0xEE, 0xE8, 0xDA),
                          "line_number": (0x6B, 0x66, 0x5B),
                          "keyword": (0xCF, 0x22, 0x2E)},
    ("Notion", "Light"): {"background": (0xF1, 0xF1, 0xEF),
                          "line_number": (0x77, 0x78, 0x73),
                          "keyword": (0xAD, 0x4E, 0x00)},
    ("Notion", "Dark"): {"background": (0x29, 0x29, 0x27),
                         "line_number": (0xA0, 0xA0, 0x9D),
                         "keyword": (0xFF, 0x9B, 0x73)},
    ("Notion", "Sepia"): {"background": (0xEF, 0xEB, 0xE1),
                          "line_number": (0x77, 0x71, 0x66),
                          "keyword": (0xAD, 0x4E, 0x00)},
    ("Vue", "Light"): {"background": (0xF6, 0xF8, 0xF7),
                       "line_number": (0x62, 0x71, 0x7F),
                       "keyword": (0x42, 0xB8, 0x83)},
    ("Vue", "Dark"): {"background": (0x18, 0x18, 0x1C),
                      "line_number": (0x98, 0x98, 0x9F),
                      "keyword": (0x42, 0xD3, 0x92)},
    ("Vue", "Sepia"): {"background": (0xF0, 0xEF, 0xE6),
                       "line_number": (0x6E, 0x79, 0x74),
                       "keyword": (0x42, 0xB8, 0x83)},
    ("Feishu", "Light"): {"background": (0xF5, 0xF7, 0xFA),
                          "line_number": (0x64, 0x6A, 0x73),
                          "keyword": (0x33, 0x70, 0xFF)},
    ("Feishu", "Dark"): {"background": (0x20, 0x25, 0x2B),
                         "line_number": (0xA0, 0xA8, 0xB2),
                         "keyword": (0x8B, 0xB4, 0xFF)},
    ("Feishu", "Sepia"): {"background": (0xEE, 0xE9, 0xDD),
                          "line_number": (0x70, 0x69, 0x5D),
                          "keyword": (0x33, 0x70, 0xFF)},
}

# 应用外观推进顺序（五家族 × 亮/暗/护眼），与 cycle_appearance 一致。
APPEARANCES = [
    (family, mode)
    for family in ("Aline", "GitHub", "Notion", "Vue", "Feishu")
    for mode in ("Light", "Dark", "Sepia")
]

CONTENT_SURFACE = (0xF4, 0xF7, 0xF5)  # Aline 浅色正文的普通代码表面
TABLE_BORDER = (0xE2, 0xE8, 0xE4)     # Aline 浅色表格边框
BACKGROUND_TOLERANCE = 6
TEXT_TOLERANCE = 40  # 字形核心会被显示层色彩管理轻微偏移

CODE_FIXTURE = """# 高亮取证

```rust
fn main() {
    let s = "hi";
    let n = 42;
    // note
}
```

```nosuchlang
+++[->+<]
```
"""

TABLE_FIXTURE = (
    "# 表格取证\n\n"
    "| 名称 | 数量 |\n"
    "| --- | --- |\n"
    "| 苹果 | 3 |\n"
    "| 香蕉 | 5 |"
)

ROW_APPENDED = TABLE_FIXTURE + "\n|  |  |"
COLUMN_INSERTED = (
    "# 表格取证\n\n"
    "| 名称 |  | 数量 |\n"
    "| --- | --- | --- |\n"
    "| 苹果 |  | 3 |\n"
    "| 香蕉 |  | 5 |\n"
    "|  |  |  |"
)

BUTTON_NAMES = ("+", "")
# 行号区域只计正文逻辑行。
EXPECTED_INK_LINES = [5, 1]


class Evidence:
    """逐项记录断言；任何失败在收尾时返回非零。"""

    def __init__(self, directory):
        self.directory = directory
        self.checks = []

    def check(self, name, ok, detail):
        self.checks.append({"check": name, "ok": bool(ok), "detail": detail})
        print(f"[{'通过' if ok else '失败'}] {name}")
        return ok

    def write(self):
        failed = [item for item in self.checks if not item["ok"]]
        write_json(self.directory / "report.json", {
            "checks": self.checks,
            "failed": len(failed),
            "total": len(self.checks),
        })
        return not failed


class ForegroundWindowDriver(WindowDriver):
    """在取得前台操作许可后，使用 Orca 给打开面板投递按键。"""

    def activate(self):
        self.foreground_key("press-key", "escape", "激活测试窗口")

    def focus_process(self, note="置前本实例"):
        """按 pid 把本实例置为前台应用。

        同机的其它前台应用会在输出更新时重新抢回前台，一次激活不足以支撑
        后续按键：投递按键前先按 pid 置前，再由前台核对确认落点。
        """
        script = ('tell application "System Events" to set frontmost of '
                  f'(first process whose unix id is {self.pid}) to true')
        result = subprocess.run(["osascript", "-e", script], text=True,
                                capture_output=True, timeout=20.0)
        write_json(self.evidence / "focus-attempts.json", {
            "pid": self.pid,
            "last_exit_code": result.returncode,
            "last_note": note,
            "note": "System Events 按 pid 置前；退出码非 0 表示置前未生效",
        })
        return result.returncode == 0

    def foreground_key(self, action, key, note):
        """把按键交给当前聚焦的应用窗口。

        Orca 的 `--restore-window` 与 `--window-id` 同时给出时，会按目标窗口
        自身的聚焦状态自检；正文窗口之外的打开面板拿不到这个状态，Orca 于是
        判定窗口未聚焦而拒绝投递（本机实测：只给 `--restore-window` 或只给
        `--window-id` 都能投递，两者同时给出必然失败）。因此只让 Orca 置前
        应用，由应用自身把按键交给当前聚焦的窗口。
        """
        self.focus_process(note)
        return self.call([action, "--key", key, "--restore-window"], note)

    def osascript(self, script, note):
        """面板按键：先把面板提为 key window，再由 System Events 投递。

        打开面板是系统面板服务的前面板窗口，不是应用的 key window，System
        Events 的按键只发给 key window：不提前面板时「前往文件夹」等按键
        落到主窗口，面板弹层不会出现。提前用 AXRaise 动作，面板关闭后
        该动作会失败，属预期。
        """
        keys = {
            'keystroke "g" using {command down, shift down}':
                'keystroke "g" using {command down, shift down}',
            "key code 36": "key code 36",
            "key code 53": "key code 53",
        }
        if script not in keys:
            raise DriverError("测试未登记此面板按键")
        self.raise_panel(note)
        self.serial += 1
        started = time.time_ns()
        result = subprocess.run(
            ["osascript", "-e", 'tell application "System Events" to ' + keys[script]],
            text=True, capture_output=True, timeout=60.0)
        write_json(self.evidence / f"step-{self.serial:03d}.command.json", {
            "argv": ["osascript", "-e", "<System Events: " + note + ">"],
            "note": note, "exit_code": result.returncode,
            "started_epoch_ns": started, "finished_epoch_ns": time.time_ns()})
        if result.returncode != 0:
            raise DriverError(note + "失败：" + result.stderr[-600:])
        return result

    def raise_panel(self, note="把文件面板提为 key window"):
        """用 AXRaise 把名为 Open 的面板窗口提为 key window。"""
        self.serial += 1
        started = time.time_ns()
        script = ('tell application "System Events" to tell process "aline" '
                  'to perform action "AXRaise" of window "Open"')
        result = subprocess.run(["osascript", "-e", script], text=True,
                                capture_output=True, timeout=30.0)
        write_json(self.evidence / f"step-{self.serial:03d}.command.json", {
            "argv": ["osascript", "-e", "<System Events: AXRaise Open>"],
            "note": note, "exit_code": result.returncode,
            "started_epoch_ns": started, "finished_epoch_ns": time.time_ns()})
        time.sleep(0.3)
        return result.returncode == 0


class App:
    """真实 aline 进程与日志；stderr 供逐次读取 debug 记录。"""

    def __init__(self, evidence):
        self.directory = Path(tempfile.mkdtemp(prefix="aline-code-", dir="/tmp"))
        stdout_path = self.directory / "app.stdout"
        stderr_path = self.directory / "app.stderr"
        self._stdout = open(stdout_path, "wb")
        self._stderr = open(stderr_path, "wb")
        config = self.directory / "Library/Application Support/Aline"
        config.mkdir(parents=True)
        (config / "settings.toml").write_text('[general]\nlanguage = "zh-CN"\n[appearance]\nmode = "light"\n')
        (config / "workspace-preferences.toml").write_text('version = 1\nsidebar_visible = false\n')
        env = dict(os.environ, HOME=str(self.directory))
        env["ALINE_M2_EVIDENCE_DIR"] = str(evidence)
        env["ALINE_M1_READONLY_EVIDENCE_DIR"] = str(evidence)
        self.process = subprocess.Popen(
            [str(APP_BINARY)], cwd=str(ROOT), env=env,
            stdout=self._stdout, stderr=self._stderr, start_new_session=True)
        write_text(evidence / "app.pid", str(self.process.pid) + "\n")
        write_json(evidence / "launch.json", {
            "pid": self.process.pid,
            "started_epoch_ns": time.time_ns(),
            "binary": APP_BINARY.name,
            "cwd": str(ROOT),
            "env": {"ALINE_M2_EVIDENCE_DIR": "<evidence>",
                    "ALINE_M1_READONLY_EVIDENCE_DIR": "<evidence>"},
            "note": "脚本直接启动真实 aline 进程；debug 快捷键只存在于 debug 构建",
        })

    def stderr_lines(self):
        self._stderr.flush()
        try:
            text = (self.directory / "app.stderr").read_text(errors="replace")
        except OSError:
            return []
        return [line for line in text.splitlines() if line.startswith("m4-")]

    def settle(self, evidence):
        for stream in (self._stdout, self._stderr):
            try:
                stream.flush()
                stream.close()
            except ValueError:
                pass
        for name in ("app.stdout", "app.stderr"):
            source = self.directory / name
            if source.is_file() and source.stat().st_size:
                write_text(evidence / name, source.read_text(errors="replace"))
            else:
                write_text(evidence / name, "")
        shutil.rmtree(self.directory, ignore_errors=True)
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()


def hotkey(driver, key, note):
    driver.call(["hotkey", "--key", key.replace("-", "+")], note)
    time.sleep(0.6)


def parse_appearance(line):
    match = re.search(
        r"m4-app-appearance theme=(\w+) mode=(\w+) theme_generation=\d+ "
        r"theme_choice=([\w-]+) mode_choice=([\w-]+) palette_bg=([0-9A-F]{6})", line)
    if not match:
        return None
    return {
        "theme": match.group(1),
        "mode": match.group(2),
        "theme_choice": match.group(3),
        "mode_choice": match.group(4),
        "palette_bg": int(match.group(5), 16),
    }


def rgb_of_packed(value):
    return ((value >> 16) & 0xFF, (value >> 8) & 0xFF, value & 0xFF)


def shot_image(shot):
    return Image.open(shot).convert("RGB")


def content_span(image, scale=1.0):
    return int(CONTENT_TOP * scale), min(image.size[1], int(CONTENT_BOTTOM * scale))


def color_pixels(image, color, top, bottom, left=0, right=None,
                 tolerance=BACKGROUND_TOLERANCE, step=2):
    width, height = image.size
    right = width if right is None else min(width, right)
    pixels = image.load()
    count = 0
    box = None
    for y in range(max(0, top), min(height, bottom), step):
        for x in range(max(0, left), right, step):
            if near(pixels[x, y], color, tolerance):
                count += 1
                box = [x, y, x, y] if box is None else [
                    min(box[0], x), min(box[1], y),
                    max(box[2], x), max(box[3], y)]
    return count, box


def group_rows(rows, gap=3):
    bands = []
    for y in rows:
        if bands and y - bands[-1][1] <= gap:
            bands[-1][1] = y
        else:
            bands.append([y, y])
    return bands


def surface_rows(image, color, scale, tolerance=BACKGROUND_TOLERANCE):
    """按给定表面色找覆盖至少两成宽度的行；页面底色是白色。"""
    width, height = image.size
    top, bottom = content_span(image, scale)
    pixels = image.load()
    minimum = int(width * 0.2)
    rows = []
    for y in range(top, bottom):
        count = sum(1 for x in range(0, width, 2)
                    if near(pixels[x, y], color, tolerance))
        if count >= minimum:
            rows.append(y)
    return rows


def surface_rects(image, color, scale, tolerance=BACKGROUND_TOLERANCE,
                  minimum_height=10):
    """按表面色找矩形（截图坐标）：(top, bottom, left, right)。"""
    bands = [band for band in group_rows(surface_rows(image, color, scale, tolerance))
             if band[1] - band[0] >= minimum_height * scale]
    pixels = image.load()
    rects = []
    for top, bottom in bands:
        xs = [x for y in range(top, bottom + 1, 2)
              for x in range(0, image.size[0], 2)
              if near(pixels[x, y], color, tolerance)]
        if xs:
            rects.append((top, bottom, min(xs), max(xs)))
    return rects


def gutter_bands(image, rect, color, scale):
    """统计行号墨迹所在的横行，避免边框与代码字形连接多个行带。"""
    top, bottom, left, right = rect
    pixels = image.load()
    rows = [
        y for y in range(top, bottom + 1)
        if sum(near(pixels[x, y], color, TEXT_TOLERANCE)
               for x in range(left + int(4 * scale), min(right, left + int(48 * scale)))) >= 2
    ]
    return group_rows(rows, gap=round(2.5 * scale))


def code_report(shot, scale, palette):
    """代码块报告：矩形、墨迹行带、行号色与关键字色像素。"""
    image = shot_image(shot)
    rects = surface_rects(image, palette["background"], scale)
    top, bottom = content_span(image, scale)
    report = {
        "rects": [list(rect) for rect in rects],
        "lines": [len(gutter_bands(image, rect, palette["line_number"], scale))
                  for rect in rects],
        "gutter": [],
        "keyword": [],
    }
    for rect_top, rect_bottom, left, right in rects:
        gutter = color_pixels(image, palette["line_number"], rect_top, rect_bottom,
                              left, left + int(48 * scale), tolerance=TEXT_TOLERANCE)
        report["gutter"].append(gutter[0])
        keyword = color_pixels(image, palette["keyword"], rect_top, rect_bottom,
                               left, right, tolerance=TEXT_TOLERANCE)
        report["keyword"].append(keyword[0])
    report["keyword_pixels_any"] = color_pixels(
        image, palette["keyword"], top, bottom, tolerance=TEXT_TOLERANCE)[0]
    report["surface_pixels"] = color_pixels(image, palette["background"], top, bottom)[0]
    return report


def count_color(shot, color, scale, tolerance=TEXT_TOLERANCE):
    image = shot_image(shot)
    top, bottom = content_span(image, scale)
    return color_pixels(image, color, top, bottom, tolerance=tolerance)[0]


def diff_boxes(first, second, scale):
    """两帧截图像素差（>24）的行带；返回包围盒（含 CSS 坐标）。"""
    left = shot_image(first)
    right = shot_image(second)
    if left.size != right.size:
        return None
    width, height = left.size
    lp, rp = left.load(), right.load()
    rows = []
    for y in range(height):
        xs = [x for x in range(0, width, 1)
              if max(abs(lp[x, y][0] - rp[x, y][0]),
                     abs(lp[x, y][1] - rp[x, y][1]),
                     abs(lp[x, y][2] - rp[x, y][2])) > 24]
        if xs:
            rows.append((y, min(xs), max(xs), len(xs)))
    bands = []
    for y, lo, hi, count in rows:
        if bands and y - bands[-1]["bottom"] <= 2:
            band = bands[-1]
            band["bottom"] = y
            band["left"] = min(band["left"], lo)
            band["right"] = max(band["right"], hi)
            band["pixels"] += count
        else:
            bands.append({"top": y, "bottom": y, "left": lo, "right": hi,
                          "pixels": count})
    for band in bands:
        band["css"] = [band["left"] / scale, band["top"] / scale,
                       band["right"] / scale, band["bottom"] / scale]
    return bands


def wait_disk(path, expected):
    deadline = time.monotonic() + 8.0
    while time.monotonic() < deadline:
        try:
            if path.read_text(encoding="utf-8") == expected:
                return True
        except OSError:
            pass
        time.sleep(0.2)
    return False


def ax_buttons(driver):
    snapshot = driver.snapshot()
    tree = snapshot.get("treeText", "")
    buttons = []
    for line in tree.splitlines():
        match = re.match(r"^\s*(\d+) button\s*(.*)$", line)
        if match:
            buttons.append({"index": int(match.group(1)),
                            "name": match.group(2).strip()})
    return tree, buttons


def plus_buttons(buttons):
    return [button for button in buttons if button["name"] in BUTTON_NAMES]


def table_rect(image, scale):
    """表格容器边框矩形；返回 (top, bottom, left, right)。"""
    bands = [band for band in group_rows(
        surface_rows(image, TABLE_BORDER, scale, tolerance=4))
        if band[1] - band[0] <= int(3 * scale)]
    if len(bands) < 4:
        return None
    # 夹具末尾三行表格共有四条横边，标题下划线与工具栏分隔线在其上方。
    top = bands[-4][0]
    bottom = bands[-1][1]
    pixels = image.load()
    xs = [x for y in range(bands[-1][0], bottom + 1)
          for x in range(0, image.size[0])
          if near(pixels[x, y], TABLE_BORDER, 4)]
    if not xs:
        return None
    return (top, bottom, min(xs), max(xs))


def open_fixture(driver, document, note):
    """经系统打开面板打开夹具文档。

    面板是系统面板服务的前面板窗口，不是应用的 key window：Orca 的前台
    投递只覆盖应用主窗口，System Events 的按键只发给 key window，两者都
    无法稳定地操作面板（实测：前往文件夹弹层要么不出现，要么回车不生效）。
    cua-driver 能按面板自身的窗口号投递按键，同一流程已在任务 5.1 的主题
    预览取证中稳定通过，因此夹具打开统一走它，其余取证仍由 Orca 完成。
    """
    open_document(cua_for(driver), driver.pid, document)
    snapshot = driver.snapshot()
    write_json(driver.evidence / "opened.json",
               {"note": note, "window": snapshot.get("window") or {}})
    time.sleep(1.0)


def run_code_phase(driver, evidence, report, app):
    scale, _ = window_scale(driver, capture(driver, "打开代码夹具"))

    # 1) 默认：两维跟随，应用 Aline/Light。
    shot = latest_shot(driver)
    base = code_report(shot, scale, PALETTES[("Aline", "Light")])
    write_json(evidence / "report-follow-light.json", base)
    report.check("跟随/Aline 亮：两个代码块表面存在",
                 len(base["rects"]) == 2, base["rects"])
    report.check("跟随/Aline 亮：rust 5 行、未知语言 1 行（换行保留）",
                 base["lines"] == EXPECTED_INK_LINES, base["lines"])
    report.check("跟随/Aline 亮：行号色与关键字色出现",
                 min(base["gutter"], default=0) > 0
                 and next(iter(base["keyword"]), 0) > 20, base)
    report.check("跟随/Aline 亮：未知语言块无语法色（普通代码回退）",
                 bool(base["keyword"]) and base["keyword"][-1] == 0,
                 base["keyword"])

    # 2) 固定 Vue/Dark。
    for step in range(4):
        hotkey(driver, "cmd-alt-y", f"代码主题推进 {step + 1}/4（→Vue）")
    for step in range(2):
        hotkey(driver, "cmd-alt-u", f"代码模式推进 {step + 1}/2（→暗）")
    shot = capture(driver, "固定 Vue/Dark")
    vue = code_report(shot, scale, PALETTES[("Vue", "Dark")])
    write_json(evidence / "report-fixed-vue-dark.json", vue)
    # 界面强调色与亮色关键字相同，只检查实际代码区域。
    image = shot_image(shot)
    light_keyword = sum(
        color_pixels(image, PALETTES[("Aline", "Light")]["keyword"], top, bottom,
                     left, right, tolerance=TEXT_TOLERANCE)[0]
        for top, bottom, left, right in vue["rects"])
    report.check("固定 Vue/Dark：两个代码块表面存在",
                 len(vue["rects"]) == 2, vue["rects"])
    report.check("固定 Vue/Dark：行号与换行保留（5/1 行）",
                 vue["lines"] == EXPECTED_INK_LINES, vue["lines"])
    report.check("固定 Vue/Dark：行号色与语法色出现",
                 min(vue["gutter"], default=0) > 0
                 and next(iter(vue["keyword"]), 0) > 20, vue)
    report.check("固定 Vue/Dark：Aline 亮关键字色消失", light_keyword == 0,
                 light_keyword)

    # 3) 关闭高亮：PL-02 回退内容主题普通代码。
    seen = len(app.stderr_lines())
    hotkey(driver, "cmd-alt-h", "关闭代码高亮")
    off_shot = capture(driver, "关闭高亮")
    off = code_report(off_shot, scale, {
        "background": CONTENT_SURFACE,
        "line_number": PALETTES[("Aline", "Light")]["line_number"],
        "keyword": PALETTES[("Vue", "Dark")]["keyword"],
    })
    write_json(evidence / "report-highlight-off.json", off)
    dark_surface = count_color(off_shot, PALETTES[("Vue", "Dark")]["background"],
                               scale, tolerance=BACKGROUND_TOLERANCE)
    fresh = app.stderr_lines()[seen:]
    report.check("关闭高亮：stderr 记录关闭且保留固定配置",
                 any("enabled=false" in line and "theme=vue" in line
                     and "mode=dark" in line for line in fresh), fresh)
    report.check("关闭高亮：独立代码表面消失、回退内容主题表面",
                 dark_surface == 0 and len(off["rects"]) == 2, {
                     "dark_surface": dark_surface, "rects": off["rects"]})
    report.check("关闭高亮：行号与换行保留、语法色消失",
                 off["lines"] == EXPECTED_INK_LINES
                 and min(off["gutter"], default=0) > 0
                 and off["keyword_pixels_any"] == 0, off)

    # 4) 重新启用：独立配置原样恢复。
    hotkey(driver, "cmd-alt-h", "重新启用代码高亮")
    on_shot = capture(driver, "重新启用高亮")
    restored = code_report(on_shot, scale, PALETTES[("Vue", "Dark")])
    write_json(evidence / "report-highlight-restored.json", restored)
    report.check("重新启用：Vue/Dark 表面与语法色恢复",
                 len(restored["rects"]) == 2
                 and next(iter(restored["keyword"]), 0) > 20
                 and restored["lines"] == EXPECTED_INK_LINES, restored)

    # 5) 固定/跟随矩阵：固定两维时应用外观变化不改代码底色。
    seen = len(app.stderr_lines())
    for step in range(15):
        hotkey(driver, "cmd-alt-a", f"固定两维下推进应用外观 {step + 1}/15")
    parsed = [item for item in map(parse_appearance, app.stderr_lines()[seen:])
              if item]
    fixed_bg = sorted(f"{item['palette_bg']:06X}" for item in parsed)
    visited = {(item["theme"], item["mode"]) for item in parsed}
    report.check("固定两维：15 次应用外观变化都记到日志", len(parsed) == 15,
                 len(parsed))
    report.check("固定两维：15 种应用组合全部覆盖",
                 visited == set(APPEARANCES), sorted(visited))
    report.check("固定两维：代码底色恒为 Vue/Dark（18181C）",
                 set(fixed_bg) == {"18181C"}, fixed_bg)
    shot = capture(driver, "固定两维下应用外观已循环一周")
    report.check("固定两维：截图仍是 Vue/Dark 表面",
                 len(surface_rects(shot_image(shot),
                                   PALETTES[("Vue", "Dark")]["background"], scale)) == 2,
                 latest_shot(driver).name)

    # 两维跟随：Vue/Dark 的固定位逐个回到随应用。
    hotkey(driver, "cmd-alt-y", "代码主题回退一步（Vue→Feishu）")
    hotkey(driver, "cmd-alt-y", "代码主题回到随应用（Feishu→随应用）")
    hotkey(driver, "cmd-alt-u", "代码模式回退一步（暗→护眼）")
    hotkey(driver, "cmd-alt-u", "代码模式回到随应用（护眼→随应用）")
    seen = len(app.stderr_lines())
    for step in range(15):
        hotkey(driver, "cmd-alt-a", f"两维跟随时推进应用外观 {step + 1}/15")
    parsed = [item for item in map(parse_appearance, app.stderr_lines()[seen:])
              if item]
    mismatched = []
    for item in parsed:
        expected = PALETTES.get((item["theme"], item["mode"]))
        if expected is None or rgb_of_packed(item["palette_bg"]) != expected["background"]:
            mismatched.append(item)
    report.check("两维跟随：15 次应用外观都记到日志", len(parsed) == 15, len(parsed))
    report.check("两维跟随：代码底色逐项跟随应用家族/模式", not mismatched, mismatched)

    # 跟随时推进到可判定的深色状态（应用外观当前回到 Aline/Light，
    # 再推进 10 次到 Vue/Dark）。
    for step in range(10):
        hotkey(driver, "cmd-alt-a", f"跟随时推进到 Vue/Dark {step + 1}/10")
    shot = capture(driver, "两维跟随时应用外观 Vue/Dark")
    follow = code_report(shot, scale, PALETTES[("Vue", "Dark")])
    write_json(evidence / "report-follow-vue-dark.json", follow)
    report.check("两维跟随：截图代码表面为 Vue/Dark",
                 len(follow["rects"]) == 2
                 and next(iter(follow["keyword"]), 0) > 20, follow)

    # 混合：固定家族 + 跟随模式（应用当前 Vue/Dark，家族设为 GitHub）。
    hotkey(driver, "cmd-alt-y", "固定代码主题到 Aline")
    hotkey(driver, "cmd-alt-y", "固定代码主题到 GitHub")
    seen = len(app.stderr_lines())
    for step in range(3):
        hotkey(driver, "cmd-alt-a", f"固定家族下推进模式/家族 {step + 1}/3")
    parsed = [item for item in map(parse_appearance, app.stderr_lines()[seen:])
              if item]
    mixed_theme = [
        {"theme": item["theme"], "mode": item["mode"],
         "palette_bg": f"{item['palette_bg']:06X}"} for item in parsed]
    report.check(
        "混合（固定家族/跟随模式）：底色家族恒为 GitHub、模式随应用",
        len(parsed) == 3 and all(
            rgb_of_packed(item["palette_bg"]) == PALETTES[("GitHub", item["mode"])]["background"]
            for item in parsed), mixed_theme)

    # 混合：跟随家族 + 固定模式（模式设为暗，家族回到随应用）。
    hotkey(driver, "cmd-alt-u", "代码模式从随应用改为亮")
    hotkey(driver, "cmd-alt-u", "代码模式固定为暗")
    for step in range(4):
        hotkey(driver, "cmd-alt-y", f"代码家族回到随应用 {step + 1}/4")
    seen = len(app.stderr_lines())
    hotkey(driver, "cmd-alt-a", "跟随家族时推进应用家族/模式")
    parsed = [item for item in map(parse_appearance, app.stderr_lines()[seen:])
              if item]
    report.check(
        "混合（跟随家族/固定模式）：底色模式恒为暗、家族随应用",
        bool(parsed) and all(
            rgb_of_packed(item["palette_bg"]) == PALETTES[(item["theme"], "Dark")]["background"]
            for item in parsed),
        [{"theme": item["theme"], "mode": item["mode"],
          "palette_bg": f"{item['palette_bg']:06X}"} for item in parsed])
    shot = capture(driver, "跟随家族/固定模式")
    expected_bg = rgb_of_packed(parsed[-1]["palette_bg"]) if parsed else None
    report.check(
        "混合（跟随家族/固定模式）：截图代码表面等于日志记录的跟随家族暗色",
        expected_bg is not None
        and len(surface_rects(shot_image(shot), expected_bg, scale)) == 2,
        {"palette_bg": f"{parsed[-1]['palette_bg']:06X}" if parsed else None})
    hotkey(driver, "cmd-alt-a", "恢复 Aline 浅色以验证表格")
    return scale


def run_table_phase(driver, evidence, report, table_path):
    open_fixture(driver, table_path, "打开表格夹具")
    scale, _ = window_scale(driver, capture(driver, "表格基线"))

    base_shot = latest_shot(driver)
    tree, buttons = ax_buttons(driver)
    write_text(evidence / "tree-table-base.txt", tree)
    report.check("表格基线：增强开启时存在 5 个“+”按钮（3 行 + 2 表头列）",
                 len(plus_buttons(buttons)) == 5, buttons)

    rect = table_rect(shot_image(base_shot), scale)
    write_json(evidence / "table-rect.json", {"rect": rect, "scale": scale})
    if rect is None:
        report.check("表格矩形可定位", False, "未找到表格边框")
        return
    top, bottom, left, right = rect
    hover_point = ((left * 0.75 + right * 0.25) / scale, (top + bottom) / 2.0 / scale)
    driver.call(["click", "--x", str(round(hover_point[0], 1)),
                 "--y", str(round(hover_point[1], 1)), "--restore-window"],
                "点击表格中部让指针驻留")
    time.sleep(1.0)
    hover_shot = capture(driver, "悬停表格（增强开启）")
    tree_on, buttons_on = ax_buttons(driver)
    write_text(evidence / "tree-table-hover-on.txt", tree_on)
    report.check("悬停/增强开启：按钮仍在无障碍树中",
                 len(plus_buttons(buttons_on)) == 5, buttons_on)

    hotkey(driver, "cmd-alt-t", "关闭表格增强")
    off_shot = capture(driver, "悬停表格（增强关闭）")
    tree_off, buttons_off = ax_buttons(driver)
    write_text(evidence / "tree-table-hover-off.txt", tree_off)
    report.check("增强关闭：无障碍树中没有“+”按钮",
                 len(plus_buttons(buttons_off)) == 0, buttons_off)
    bands = diff_boxes(hover_shot, off_shot, scale)
    write_json(evidence / "hover-diff.json", bands)
    report.check(
        "增强关闭：悬停截图差异只来自按钮消失",
        bands is not None and len(bands) >= 3
        and all((band["css"][3] - band["css"][1]) <= 40
                and band["top"] >= top - 24 * scale
                and band["bottom"] <= bottom + 24 * scale for band in bands),
        bands)

    hotkey(driver, "cmd-alt-t", "重新启用表格增强")
    time.sleep(0.8)
    tree_on, buttons_on = ax_buttons(driver)
    plus = plus_buttons(buttons_on)
    write_text(evidence / "tree-table-reenabled.txt", tree_on)
    if not report.check("重新启用：5 个按钮恢复", len(plus) == 5, plus):
        return
    driver.call(["click", "--element-index", str(plus[-1]["index"])],
                "点击最后一行行尾“+”插入行")
    time.sleep(1.0)
    capture(driver, "插入行后")
    hotkey(driver, "cmd+s", "保存插入行后的文档")
    appended = wait_disk(table_path, ROW_APPENDED)
    actual = table_path.read_text(encoding="utf-8")
    write_text(evidence / "table-after-row.md", actual)
    report.check("行尾“+”插入一行：磁盘字节等于期望", appended, {
        "expected": ROW_APPENDED, "actual": actual})

    tree_on, buttons_on = ax_buttons(driver)
    plus = plus_buttons(buttons_on)
    write_text(evidence / "tree-table-before-column.txt", tree_on)
    if not report.check("插入行后按钮变为 6 个（4 行 + 2 表头列）", len(plus) == 6, plus):
        return
    driver.call(["click", "--element-index", str(plus[0]["index"])],
                "点击表头第一列右侧“+”插入列")
    time.sleep(1.0)
    capture(driver, "插入列后")
    hotkey(driver, "cmd+s", "保存插入列后的文档")
    inserted = wait_disk(table_path, COLUMN_INSERTED)
    actual = table_path.read_text(encoding="utf-8")
    write_text(evidence / "table-final.md", actual)
    report.check("表头列尾“+”插入一列：磁盘字节等于期望", inserted, {
        "expected": COLUMN_INSERTED, "actual": actual})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", required=True)
    parser.add_argument("--only", choices=("code", "table"))
    arguments = parser.parse_args()
    evidence = Path(arguments.evidence).resolve()
    require_validation_path(evidence)
    evidence.mkdir(parents=True, exist_ok=True)

    work = Path(tempfile.mkdtemp(prefix="aline-highlight-fixtures-"))
    code_path = work / "code.md"
    table_path = work / "table.md"
    code_path.write_text(CODE_FIXTURE, encoding="utf-8")
    table_path.write_text(TABLE_FIXTURE, encoding="utf-8")
    shutil.copyfile(code_path, evidence / "code-initial.md")
    shutil.copyfile(table_path, evidence / "table-initial.md")
    write_text(evidence / "fixtures.md", CODE_FIXTURE + "\n---\n" + TABLE_FIXTURE)

    report = Evidence(evidence)
    app = App(evidence)
    driver = ForegroundWindowDriver(app.process.pid, evidence)
    try:
        check_single_instance(driver)
        driver.wait_until_ready()
        driver.activate()
        time.sleep(0.8)
        if arguments.only != "table":
            open_fixture(driver, code_path, "打开代码夹具")
            run_code_phase(driver, evidence, report, app)
            report.write()
            hotkey(driver, "cmd+w", "关闭代码夹具并写应用侧证据")
        if arguments.only != "code":
            run_table_phase(driver, evidence, report, table_path)
            hotkey(driver, "cmd+w", "关闭表格夹具并写应用侧证据")
        time.sleep(1.0)
    finally:
        try:
            driver.close_window()
        except DriverError:
            pass
        time.sleep(0.5)
        app.settle(evidence)
    ok = report.write()
    failed = sum(1 for item in report.checks if not item["ok"])
    print(f"检查 {len(report.checks)} 项，失败 {failed} 项")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
