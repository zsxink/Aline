#!/usr/bin/env python3
"""验证原生列表开块只呈现一次。运行时会短暂切换到 Aline 前台。"""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time

from drive_m4_body_media import latest_shot
from drive_m2_external_conflict import check_single_instance
from drive_m4_highlight_table import App, ForegroundWindowDriver, open_fixture
from drive_m4_image_preview import READ_TEXT_SOURCE
from evidence_paths import write_json
from validation_output import require_validation_path

FIXTURE = "BeforeListAnchor\n\n- FirstListMember\n  - NestedListMember\n- SecondListMember\n\nAfterListAnchor\n"
LABELS = ["BeforeListAnchor", "FirstListMember", "NestedListMember",
          "SecondListMember", "AfterListAnchor"]

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", required=True)
    output = Path(parser.parse_args().evidence).resolve()
    require_validation_path(output)
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="aline-m4-list-") as work:
        root = Path(work)
        path = root / "m4-list-regression.md"
        path.write_text(FIXTURE, encoding="utf-8")
        reader = root / "read_regions"
        subprocess.run(["swiftc", str(READ_TEXT_SOURCE), "-o", str(reader)], check=True)
        app = App(output)
        driver = ForegroundWindowDriver(app.process.pid, output)
        reports = {}
        try:
            check_single_instance(driver)
            driver.wait_until_ready()
            driver.activate()
            open_fixture(driver, path, "打开列表夹具")

            def sample(name):
                window = driver.snapshot()["window"]
                result = subprocess.check_output([str(reader), str(latest_shot(driver)), "en-US"])
                report = json.loads(result)
                text = "".join(report["lines"]).replace(" ", "")
                report["counts"] = {label: text.count(label) for label in LABELS}
                reports[name] = report
                write_json(output / "list-results.json", reports)
                if set(report["counts"].values()) != {1}:
                    raise RuntimeError(f"列表或相邻正文出现次数异常：{name} {report['counts']}")
                target = next(item for item in report["regions"] if "SecondListMember" in item["text"].replace(" ", ""))
                return window["width"] * target["x"], window["height"] * target["y"]

            x, y = sample("closed")
            driver.call(["click", "--x", str(round(x, 1)), "--y", str(round(y, 1)),
                         "--restore-window"], "点击第二项")
            time.sleep(0.6)
            sample("editing")
            hit_log = (app.directory / "app.stderr").read_text()
            if not any("m1-hit accepted" in line and "open=true" in line
                       for line in hit_log.splitlines()):
                raise RuntimeError("点击未进入列表编辑")
            reports["opened"] = True
            driver.call(["press-key", "--key", "esc", "--restore-window"], "结束开块")
            time.sleep(0.6)
            sample("restored")
            reports["source_unchanged"] = path.read_bytes() == FIXTURE.encode()
            write_json(output / "list-results.json", reports)
            if not reports["source_unchanged"]:
                raise RuntimeError("文件字节发生变化")
        finally:
            try:
                driver.close_window()
            finally:
                app.settle(output)


if __name__ == "__main__":
    main()
