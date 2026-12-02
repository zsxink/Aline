#!/usr/bin/env python3
"""验证原生代码菜单的取消、搜索、保存与撤销。运行会切换到 Aline 前台。"""

import argparse
import re
from pathlib import Path
import tempfile

from drive_m2_external_conflict import check_single_instance
from drive_m4_highlight_table import (
    App, ForegroundWindowDriver, hotkey, open_fixture, wait_disk,
)
from evidence_paths import write_json
from validation_output import require_validation_path

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", required=True)
    parser.add_argument("--source-indented", action="store_true")
    args = parser.parse_args()
    output = Path(args.evidence).resolve()
    require_validation_path(output)
    output.mkdir(parents=True, exist_ok=True)
    if args.source_indented:
        fixture = "# 代码控件\n\n    Hello code\n"
        target = "# 代码控件\n\n```Python\nHello code\n```\n"
    else:
        fixture = "# 代码控件\n\n```custom-lang\nHello code\n```\n"
        target = fixture.replace("custom-lang", "Python")
    with tempfile.TemporaryDirectory(prefix="aline-code-controls-") as directory:
        path = Path(directory) / "controls.md"
        path.write_text(fixture, encoding="utf-8")
        app = App(output)
        driver = ForegroundWindowDriver(app.process.pid, output)
        try:
            check_single_instance(driver)
            driver.wait_until_ready()
            driver.activate()
            open_fixture(driver, path, "打开代码工具测试夹具")
            if args.source_indented:
                tree = driver.tree_text(driver.snapshot())
                source = re.search(r"^\s*(\d+) button.*源码", tree, re.M)
                if not source:
                    raise RuntimeError("源码入口不可用")
                driver.call(["click", "--element-index", source.group(1)], "切到源码")
                hotkey(driver, "cmd-alt-h", "关闭高亮")
                if not any("enabled=false" in line for line in app.stderr_lines()):
                    raise RuntimeError("未关闭高亮")

            def open_picker():
                tree = driver.tree_text(driver.snapshot())
                hits = re.findall(r"^\s*(\d+) button.*代码语言", tree, re.M)
                if len(hits) != 1:
                    raise RuntimeError("未找到单一代码语言入口")
                driver.call(["click", "--element-index", hits[0], "--restore-window"], "打开代码语言菜单")
                if "搜索语言" not in driver.tree_text(driver.snapshot()):
                    raise RuntimeError("代码语言菜单未聚焦搜索")
            open_picker()
            driver.call(["press-key", "--key", "escape", "--restore-window"], "取消语言选择")
            if path.read_bytes() != fixture.encode():
                raise RuntimeError("取消后字节变动")
            open_picker()
            driver.call(["type-text", "--text", "Python", "--restore-window"], "搜索 Python")
            driver.call(["press-key", "--key", "enter", "--restore-window"], "选择 Python")
            hotkey(driver, "cmd+s", "保存代码语言变化")
            if not wait_disk(path, target):
                raise RuntimeError("保存结果不符")
            hotkey(driver, "cmd+z", "一步撤销语言变化")
            hotkey(driver, "cmd+s", "保存撤销结果")
            if not wait_disk(path, fixture):
                raise RuntimeError("撤销后的结果不符")
            write_json(output / "result.json", {
                "cancel_kept_source": True, "changed_only_language": True, "undo_one_step": True,
            })
        finally:
            try:
                driver.close_window()
            finally:
                app.settle(output)


if __name__ == "__main__":
    main()
