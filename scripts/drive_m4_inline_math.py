#!/usr/bin/env python3
"""用真实 macOS 窗口复验行内公式、命中与源码保真。"""

import argparse
from pathlib import Path
import tempfile
import time

from drive_m2_editable_window import DriverError, session_table
from drive_m2_external_conflict import check_single_instance
from drive_m4_body_media import capture, window_scale
from drive_m4_highlight_table import App, Evidence, ForegroundWindowDriver, open_fixture
from drive_m4_image_preview import READ_TEXT_SOURCE, compile_swift, ocr_lines
from validation_output import require_validation_path


RED = r"$\color{red}{x}$"
BLUE = r"$\color{blue}{y}$"
FIXTURE = (
    f"前文 {RED} 中间 {BLUE} 后文\n\n"
    r"错误表达 $\notacommand{x}$ 保留文字" "\n"
)
CONTENT_TOP = 100
CONTENT_BOTTOM = 450


def colored_origin(driver, screenshot, channel):
    scale, image = window_scale(driver, screenshot)
    pixels = image.convert("RGB").load()
    width, height = image.size
    points = []
    for y in range(round(CONTENT_TOP * scale), min(height, round(CONTENT_BOTTOM * scale))):
        for x in range(width):
            values = pixels[x, y]
            if values[channel] > 150 and all(
                values[other] < 80 for other in range(3) if other != channel
            ):
                points.append((x, y))
    if not points:
        return None
    return (
        round(sum(x for x, _ in points) / len(points) / scale, 1),
        round(sum(y for _, y in points) / len(points) / scale, 1),
        len(points),
    )


def run(evidence):
    report = Evidence(evidence)
    with tempfile.TemporaryDirectory(prefix="aline-inline-math-") as temporary:
        folder = Path(temporary)
        document = folder / "inline-math.md"
        raw = FIXTURE.encode("utf-8")
        document.write_bytes(raw)
        ocr = compile_swift(READ_TEXT_SOURCE, folder, "read_text")
        app = App(evidence)
        driver = ForegroundWindowDriver(app.process.pid, evidence)
        try:
            check_single_instance(driver)
            driver.wait_until_ready()
            driver.activate()
            open_fixture(driver, document, "打开含多个行内公式的夹具")
            deadline = time.monotonic() + 12
            while True:
                closed = capture(driver, "关闭块时显示两份行内公式")
                red = colored_origin(driver, closed, 0)
                blue = colored_origin(driver, closed, 2)
                lines = ocr_lines(ocr, closed)
                feedback = "".join(lines).replace(" ", "")
                rejected = "无法生成预览" in feedback and "保留源码" in feedback
                if (red is not None and blue is not None and rejected) or time.monotonic() >= deadline:
                    break
            report.check("红色与蓝色公式各自同一行绘制",
                         red is not None and blue is not None and abs(red[1] - blue[1]) < 12,
                         {"red": red, "blue": blue})
            report.check("不支持的公式有退回源码反馈", rejected, lines)
            if red is None:
                raise DriverError("找不到红色公式以验证命中")
            driver.call(["click", "--x", str(red[0]), "--y", str(red[1])], "点击红色公式进入源码编辑")
            deadline = time.monotonic() + 8
            while True:
                opened = capture(driver, "公式所在段落打开后显示原始公式")
                opened_lines = ocr_lines(ocr, opened)
                source_visible = (colored_origin(driver, opened, 0) is None
                                  and "color" in "".join(opened_lines).lower())
                if source_visible or time.monotonic() >= deadline:
                    break
            report.check("打开后渲染资产隐藏且源码定界符可见", source_visible, opened_lines)
            driver.close_window()
            rows = session_table(evidence)
            start = raw.index(RED.encode("utf-8"))
            end = start + len(RED.encode("utf-8"))
            matching = [row for row in rows if row["open_block"] == "true"]
            report.check("公式命中回到原 Markdown 字节范围",
                         any(start <= int(row["selection_head"]) < end for row in matching),
                         {"source_range": [start, end], "opened": matching})
            report.check("关闭后文件字节一致", document.read_bytes() == raw,
                         {"source_bytes": len(raw)})
        finally:
            try:
                if app.process.poll() is None:
                    driver.close_window()
            except DriverError:
                pass
            app.settle(evidence)
            result = report.write()
    return 0 if result else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", required=True, type=Path)
    args = parser.parse_args()
    evidence = require_validation_path(args.evidence.resolve())
    evidence.mkdir(parents=True, exist_ok=False)
    raise SystemExit(run(evidence))
