#!/usr/bin/env python3
"""M5 8.2：以 macOS 中文真实窗口核对键盘、焦点借还和文档保全。

需已构建的 Aline、运行中的 cua-driver、Accessibility / Screen Recording
权限及 Pillow。系统菜单、键盘和截图均操作隔离 HOME 下的生产窗口。
"""
from __future__ import annotations

import json
import os
import subprocess
import tempfile
import time
from pathlib import Path

from PIL import Image

from drive_m5_close_quit import Driver as CloseDriver
from drive_m5_multiwindow import CHECK_NAME, SESSION as CAPTURE_SESSION, DriverError, real_cua_socket
from drive_m5_move_entry import MoveEntryDriver
from drive_m5_move_publish import snapshot
from drive_m5_settings import settings_file
from drive_m5_shell_gating import compile_ocr
from drive_m5_single_instance import AppProcess, prepare_home
from evidence_paths import display_path, write_json
from m4_open_cua import Cua, main_window, wait_window, windows
from validation_output import output_directory

SESSION = "m5keyboard"
NAMES = ("left.md", "middle.md", "right.md", "长标题用来核对窄窗口键盘切换.md")
CONTENTS = ("181813", "289723", "327436", "474283")
DRAFT = "612782"
QUERY = "913417"
AFTER_FIND = "348213"
AFTER_LANGUAGE = "258421"
AFTER_CANCEL = "273125"
NEIGHBOR_INPUT = "541729"


def after(probe, note, timeout=12):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = probe()
        if result:
            return result
        time.sleep(0.2)
    raise DriverError(note)


class Driver(MoveEntryDriver):
    """使用既有窗口、文件树和移动驱动，只补键盘取证观测。"""

    def record_check(self, name, passed, detail):
        super().record_check(name, passed, detail)
        print(f"PASS {name}", flush=True)

    def exact(self, window, note, *, screenshot=None, session=SESSION):
        args = dict(pid=self.pid, window_id=window, session=session,
                    tree_format="elements", max_elements=600)
        if screenshot:
            args.update(include_screenshot=True, max_image_dimension=3000,
                        screenshot_out_file=str(self.evidence / f"{screenshot}.png"))
        return self.cua.json("get_window_state", args, note)

    def has_button(self, window, label):
        state = self.exact(window, f"读取 {label}")
        return state if label in self.button_labels(state) else None

    def activate(self, window, label):
        state = after(lambda: self.has_button(window, label), f"没有找到按钮 {label}")
        self.cua.call("click", dict(pid=self.pid, window_id=window, session=SESSION,
                                    element_token=self.button(state, label)["element_token"],
                                    delivery_mode="foreground"),
                      f"激活 {label}")

    def type_text(self, window, marker):
        self.cua.call("type_text", dict(pid=self.pid, window_id=window, session=SESSION,
                                        text=marker, delivery_mode="foreground"), "键入夹具标记")

    def source_text(self, window, name):
        # 取原截图；Vision 有时对半角数字间补空格。
        lines = self.capture_text(window, name)
        return "".join("".join(lines).split())

    def wait_source(self, window, marker, name):
        def probe():
            text = self.source_text(window, name)
            return text if marker in text else None

        return after(probe, f"{name}：正文未显示 {marker}")

    def focus_at_text(self, window, marker):
        name = "source-focus-target"
        self.wait_source(window, marker, name)
        regions = json.loads((self.evidence / f"{name}.ocr.json").read_text())["regions"]
        region = next(row for row in regions if marker in row["text"].replace(" ", ""))
        with Image.open(self.evidence / f"{name}.png") as screenshot:
            x, y = region["x"] * screenshot.width, region["y"] * screenshot.height
        self.cua.call("click", dict(pid=self.pid, window_id=window, session=CAPTURE_SESSION,
                                    x=x, y=y, delivery_mode="foreground"), "点按已识别源码正文")

    def shot(self, window, name):
        state = self.exact(window, f"记录 {name}", screenshot=name)
        scale, bounds = state["screenshot_scale"], state["window_bounds"]
        with Image.open(self.evidence / f"{name}.png") as screenshot:
            actual = screenshot.size
        if max(abs(actual[0] / bounds["width"] - scale),
               abs(actual[1] / bounds["height"] - scale)) > 0.01:
            raise DriverError("截图像素与实窗缩放不一致")
        return state

    def click_element(self, window, element, note, pixel=False):
        if not pixel:
            return super().click_element(window, element, note)
        # 只有实际指针投递才让文件树改变键盘焦点。坐标来自同窗新截图。
        state = self.shot(window, "tree-pointer-target")
        node = self.find_label(state, element["label"], element["role"])
        frame, bounds, scale = node["frame"], state["window_bounds"], state["screenshot_scale"]
        x = (frame["x"] + frame["w"] / 2 - bounds["x"]) * scale
        y = (frame["y"] + frame["h"] / 2 - bounds["y"]) * scale
        self.cua.call("click", dict(pid=self.pid, window_id=window, session=SESSION,
                                    x=x, y=y, delivery_mode="foreground"), note)
        time.sleep(0.4)

    def escape_native_panel(self, panel, note):
        # 部分 NSAlert / NSOpenPanel 的截图窗号与实际键窗不同。
        # 只在测试进程前台且具体面板仍可见时向当前原生键窗发送。
        def front_window():
            return json.loads(subprocess.check_output(
                [str(self.platform_probe), "--window-order", str(self.pid)], text=True, timeout=8))

        visible = any(window["window_id"] == panel and window.get("is_on_screen")
                      for window in windows(self.cua, self.pid))
        front = front_window()
        if visible and front["front_pid"] != self.pid:
            self.cua.call("bring_to_front", {"pid": self.pid, "window_id": panel, "session": SESSION},
                          "恢复测试进程当前的原生面板")
            front = front_window()
        if not visible or front["front_pid"] != self.pid or panel not in front["front_to_back"]:
            raise DriverError(f"前台测试面板未确认：{front}")
        self.cua.call("press_key", {"scope": "desktop", "key": "escape", "session": SESSION}, note)
        after(lambda: not any(window["window_id"] == panel and window.get("is_on_screen")
                              for window in windows(self.cua, self.pid)), "原生面板未关闭")

    def settings_focus_border(self, window, label, name, *, last=False):
        state = self.shot(window, name)
        bounds, scale = state["window_bounds"], state["screenshot_scale"]
        nodes = (state.get("elements") or []) + (state.get("observations") or [])
        matches = [element for element in nodes
                   if element.get("role") == "AXButton" and element.get("label") == label]
        frame = matches[-1 if last else 0]["frame"]
        left, top = ((frame[k] - bounds[k]) * scale for k in ("x", "y"))
        right, bottom = left + frame["w"] * scale, top + frame["h"] * scale
        with Image.open(self.evidence / f"{name}.png") as screenshot:
            rgb = screenshot.convert("RGB")
            if not (0 <= left < right <= rgb.width and -scale <= top < bottom <= rgb.height + scale):
                return 0
            top, bottom = max(0, top), min(rgb.height, bottom)
            # 焦点线只采按键上/下边界，排除按钮标题、选中色和鼠标。
            points = [
                rgb.getpixel((x, y))
                for x in range(round(left + 10 * scale), round(right - 10 * scale))
                for y in (*range(round(top), round(top + 2 * scale)),
                          *range(round(bottom - 2 * scale), round(bottom)))
            ]
        return sum(blue > 170 and blue - red > 80 and green - red > 35
                   for red, green, blue in points)

    def settings_section(self, window, name, expected, unselected):
        state = self.shot(window, name)
        bounds, scale = state["window_bounds"], state["screenshot_scale"]
        back = self.button(state, "返回编辑器")["screenshot_frame"]
        with Image.open(self.evidence / f"{name}.png") as screenshot:
            image = screenshot.convert("RGB")
            samples = []
            for label in (expected, unselected):
                button = self.button(state, label)["screenshot_frame"]
                samples.append(image.getpixel((button["x"] + button["w"] - round(10 * scale),
                                               button["y"] + button["h"] // 2)))
            # Breadcrumb 没有 AX 节点。由同窗截图裁剪返回键右侧的标题。
            with tempfile.TemporaryDirectory(prefix="aline-m5-breadcrumb-") as directory:
                path = Path(directory) / "breadcrumb.png"
                left = back["x"] + back["w"]
                image.crop((left, back["y"], left + round(130 * scale),
                            back["y"] + back["h"])).save(path)
                result = subprocess.run([str(self.ocr), str(path), "zh-Hans", "en-US"],
                                        capture_output=True, text=True, check=True, timeout=30)
        title = "".join("".join(json.loads(result.stdout)["lines"]).split())
        selected, other = samples
        return {"breadcrumb": title, "expected": expected, "navigation_pixels": samples,
                "window_y": bounds["y"],
                "matches": title == expected and selected[2] - selected[0] > other[2] - other[0] + 8}

    def scroll_settings_to_top(self, window):
        state = self.shot(window, "settings-wheel-target")
        bounds, scale = state["window_bounds"], state["screenshot_scale"]
        self.cua.call("scroll", dict(pid=self.pid, window_id=window, session=SESSION,
                                     x=round(bounds["width"] * 0.80 * scale),
                                     y=round(bounds["height"] * 0.45 * scale),
                                     direction="up", amount=50, delivery_mode="foreground"),
                      "滚动设置正文向上，保留内联输入焦点")

    def settings_button_below_window(self, window, label):
        state = self.exact(window, "核对内联控件滚出视口")
        bounds = state["window_bounds"]
        button = self.find_label(state, label, "AXButton")["frame"]
        return button if button["y"] >= bounds["y"] + bounds["height"] else None


def check_overflow(driver, window, files, frame):
    narrow = {**frame, "width": 420, "height": 580}
    driver.set_frame(window, narrow)
    driver.hotkey(window, ["cmd", "shift", "]"], "由末标签回绕到首标签")
    driver.wait_title(window, files[0].name, "等待首标签揭示")
    front = driver.shot(window, "narrow-first-tab")
    driver.hotkey(window, ["cmd", "shift", "["], "逆向回绕到末标签")
    driver.wait_title(window, files[-1].name, "等待末标签揭示")
    back = driver.shot(window, "narrow-last-tab")
    details = []
    for state, path in ((front, files[0]), (back, files[-1])):
        tab = driver.tab_by_path(state, path)
        add = driver.button(state, "新建标签")["frame"]
        listing = driver.button(state, "已打开的标签")["frame"]
        bounds = state["window_bounds"]
        span = tab["frame"]
        details.append({
            "window": bounds, "scale": state["screenshot_scale"],
            "tab": tab["label"], "tab_frame": span, "new_button": add, "list_button": listing,
            "visible": tab.get("selected", False)
            and bounds["x"] - 1 <= span["x"] <= span["x"] + span["w"] <= add["x"] + 1
            and listing["x"] + listing["w"] <= bounds["x"] + bounds["width"] + 1,
        })
    driver.record_check("keyboard_reveals_overflowed_tabs_both_ways",
                        all(row["visible"] for row in details)
                        and front["window_bounds"]["width"] < sum(
                            tab["frame"]["w"] for tab in driver.tab_elements(front)), details)
    driver.set_frame(window, frame)


def check_settings(driver, window, config):
    driver.hotkey(window, ["cmd", ","], "快捷键打开设置")
    after(lambda: driver.has_button(window, "返回编辑器"), "设置页未打开")
    border = [driver.settings_focus_border(window, "返回编辑器", "settings-first")]
    driver.press(window, "tab", "Tab 聚焦快捷键一览")
    border.append(driver.settings_focus_border(window, "快捷键一览", "settings-next"))
    driver.press_shift_tab(window, "Shift-Tab 返回")
    border.append(driver.settings_focus_border(window, "返回编辑器", "settings-previous"))
    driver.press_shift_tab(window, "从首项向后回绕")
    # 返回按钮应该失去焦点，下一次正向 Tab 回到首项。
    border.append(driver.settings_focus_border(window, "重置此分区", "settings-wrap-backward", last=True))
    end = driver.settings_section(window, "settings-keyboard-section-end", "代码高亮", "通用")
    driver.press(window, "tab", "从末项正向回到首项")
    border.append(driver.settings_focus_border(window, "返回编辑器", "settings-wrap-forward"))
    driver.record_check("settings_tab_and_shift_tab_cycle",
                        all(count > 30 for count in border),
                        {"focus_border_pixels": border})
    driver.press(window, "tab", "重新聚焦快捷键一览")
    before = {w["window_id"] for w in windows(driver.cua, driver.pid)}
    driver.press(window, "return", "Enter 打开快捷键一览")
    dialog = wait_window(driver.cua, driver.pid, lambda w: w["window_id"] not in before
                         and w.get("is_on_screen"), timeout=8)["window_id"]
    state = driver.shot(dialog, "shortcuts-dialog")
    lines = driver.capture_text(dialog, "shortcuts-dialog-text")
    labels = ("关闭设置面板", "聚焦下一个控件", "聚焦上一个控件")
    normalized = ["".join(line.split()) for line in lines]
    driver.record_check("settings_shortcuts_match_keyboard_actions",
                        all(any(label in line for line in normalized) for label in labels),
                        {"text": lines, "scale": state["screenshot_scale"],
                         "bounds": state["window_bounds"]})
    driver.escape_native_panel(dialog, "Escape 关闭前台测试应用的原生快捷键弹窗")
    after(lambda: driver.has_button(window, "返回编辑器"), "快捷键返回设置失败")
    back = driver.settings_focus_border(window, "快捷键一览", "shortcuts-return")
    driver.record_check("shortcut_dialog_returns_focus", back > 30, {"focus_border_pixels": back})
    # 反向环回已让正文滚到底部。从快捷键按键依次跨过「关于」和导航，
    # 正向进入原先在视口外的第一个语言控件。
    labels = ("通用", "外观", "编辑器", "图片", "高级", "插件", "图表", "正文导出", "公式", "代码高亮")
    driver.cua.call("run_steps", {
        "pid": driver.pid, "window_id": window, "session": SESSION,
        "delivery_mode": "foreground", "delay_ms": 100,
        "steps": [{"press_key": {"key": "tab"}} for _ in range(len(labels) + 2)],
        "observe": {},
    }, "由顶部快捷键经导航 Tab 到语言设置")
    first_body = driver.settings_focus_border(window, "跟随系统语言", "settings-forward-reveal")
    driver.record_check("settings_tab_reveals_offscreen_control", first_body > 30,
                        {"focus_border_pixels": first_body})
    start = driver.settings_section(window, "settings-keyboard-section-start", "通用", "代码高亮")
    driver.record_check("settings_keyboard_scroll_keeps_section_in_sync",
                        end["matches"] and start["matches"], {"last": end, "first": start})
    check_inline_formula(driver, window, config)
    driver.press(window, "escape", "Escape 关闭设置页")
    after(lambda: driver.has_button(window, "源码"), "Escape 未关闭设置页")


def check_inline_formula(driver, window, config):
    trigger = "自定义背景颜色…"

    def editor_open():
        state = driver.exact(window, "核对公式颜色输入框")
        return any(element.get("label") == "#RRGGBB" for element in state["elements"])

    def edit_color(value):
        driver.activate(window, "公式")
        state = after(lambda: driver.has_button(window, trigger), "公式颜色按钮未出现")
        driver.click_element(window, driver.button(state, trigger), "打开公式颜色输入", pixel=True)
        after(editor_open, "公式颜色输入未打开")
        driver.hotkey(window, ["cmd", "a"], "选中公式背景色")
        driver.type_text(window, value)

    def offscreen_confirm():
        driver.scroll_settings_to_top(window)
        return after(lambda: driver.settings_button_below_window(window, "确认"),
                     "确认控件仍在窗口内")

    def background():
        formula = config.read_text().partition("\n[formula]\n")[2].partition("\n[")[0]
        return next((line.removeprefix('background = "').removesuffix('"')
                     for line in formula.splitlines() if line.startswith('background = "')), None)

    edit_color("#19A8D1")
    offscreen_forward = offscreen_confirm()
    driver.press(window, "tab", "向前 Tab 聚焦屏外确认")
    forward = driver.settings_focus_border(window, "确认", "settings-inline-tab")
    driver.press(window, "tab", "聚焦取消")
    offscreen_backward = offscreen_confirm()
    driver.press_shift_tab(window, "反向 Shift-Tab 聚焦屏外确认")
    backward = driver.settings_focus_border(window, "确认", "settings-inline-shift-tab")
    driver.press(window, "return", "Enter 保存公式背景色")
    saved = after(lambda: background() == "#19a8d1" and not editor_open(),
                  "确认后背景色未保存或内联面板仍打开")

    edit_color("#33A921")
    driver.press(window, "tab", "聚焦确认")
    driver.press(window, "tab", "聚焦取消")
    cancel = driver.settings_focus_border(window, "取消", "settings-inline-cancel")
    driver.press(window, "return", "Enter 取消公式背景色修改")
    after(lambda: not editor_open(), "取消后内联面板仍打开")
    driver.record_check("settings_inline_tab_reveal_preserves_confirm_and_cancel",
                        min(forward, backward, cancel) > 30 and saved and background() == "#19a8d1",
                        {"offscreen_forward": offscreen_forward, "offscreen_backward": offscreen_backward,
                         "focus_border_pixels": [forward, backward, cancel], "persisted": background()})


def check_document(driver, window, files, originals):
    driver.hotkey(window, ["cmd", "shift", "]"], "向后切换标签并回绕")
    driver.wait_title(window, NAMES[0], "检查回绕后活动标签")
    driver.hotkey(window, ["cmd", "shift", "]"], "切到中间标签")
    driver.wait_title(window, NAMES[1], "检查中间标签")
    driver.activate(window, "源码")
    driver.focus_at_text(window, CONTENTS[1])
    driver.hotkey(window, ["cmd", "a"], "选择源码")
    driver.type_text(window, DRAFT)
    driver.wait_source(window, DRAFT, "draft-before-find")
    driver.hotkey(window, ["cmd", "a"], "查找前选择原草稿")
    driver.hotkey(window, ["cmd", "f"], "通过快捷键打开查找")
    after(lambda: driver.find_fields(driver.exact(window, "查找输入框")), "查找面板缺失")
    driver.type_text(window, QUERY)

    def query_field():
        return next((field for field in driver.find_fields(driver.exact(window, "核对查找值"))
                     if field.get("value") == QUERY), None)

    field = after(query_field, "命令查找没有把焦点交给搜索框")
    driver.shot(window, "find-focus")
    driver.press(window, "escape", "Escape 归还查找焦点")
    after(lambda: not driver.find_fields(driver.exact(window, "检查查找已关闭")), "查找未关闭")
    driver.type_text(window, AFTER_FIND)
    text = driver.wait_source(window, AFTER_FIND, "find-focus-return")
    driver.record_check("find_focus_returns_to_selected_document_input",
                        field.get("value") == QUERY and DRAFT not in text and QUERY not in text
                        and files[1].read_bytes() == originals[1],
                        {"search_value": QUERY, "document_text": text})
    driver.hotkey(window, ["cmd", "z"], "撤销归还焦点后输入")
    driver.wait_source(window, DRAFT, "find-undo")

    driver.hotkey(window, ["cmd", "a"], "保留草稿上的选择范围")
    driver.hotkey(window, ["cmd", ","], "打开语言设置")
    driver.activate(window, "英语")
    after(lambda: driver.has_button(window, "Back to editor"), "界面语言没有切换")
    driver.activate(window, "Simplified Chinese")
    after(lambda: driver.has_button(window, "返回编辑器"), "界面语言没有恢复简体中文")
    driver.press(window, "escape", "返回当前源码标签")
    driver.wait_source(window, DRAFT, "language-draft-return")
    driver.type_text(window, AFTER_LANGUAGE)
    text = driver.wait_source(window, AFTER_LANGUAGE, "language-selection-return")
    driver.hotkey(window, ["cmd", "z"], "撤销语言切换后的输入")
    undo = driver.wait_source(window, DRAFT, "language-undo")
    driver.record_check("language_switch_preserves_draft_selection_and_undo",
                        DRAFT not in text and AFTER_LANGUAGE not in undo
                        and all(path.read_bytes() == raw for path, raw in zip(files, originals)),
                        {"before_undo": text, "after_undo": undo})

    driver.hotkey(window, ["cmd", "w"], "键盘关闭脏的中间标签")
    CloseDriver.wait_prompt(driver, window)
    driver.shot(window, "dirty-close-prompt")
    driver.press(window, "escape", "Escape 取消关闭")
    CloseDriver.wait_prompt_gone(driver, window)
    restored = driver.wait_source(window, DRAFT, "close-cancel-draft")
    driver.type_text(window, AFTER_CANCEL)
    text = driver.wait_source(window, AFTER_CANCEL, "close-cancel-input")
    state = driver.wait_tab_count(window, len(files))
    driver.record_check("dirty_close_keyboard_cancel_restores_input",
                        DRAFT in restored and DRAFT not in text
                        and files[1].read_bytes() == originals[1]
                        and driver.tab_by_path(state, files[1]).get("selected"),
                        {"document_text": text, "tabs": driver.tab_labels(state)})

    driver.hotkey(window, ["cmd", "w"], "再次关闭中间标签")
    CloseDriver.wait_prompt(driver, window)
    driver.press(window, "tab", "从保存移动到放弃更改")
    driver.shot(window, "dirty-close-discard-focus")
    driver.press(window, "return", "执行聚焦的放弃更改")
    state = driver.wait_tab_count(window, len(files) - 1)
    survivors = [i for i, path in enumerate(files) if any(str(path) in label
                                                         for label in driver.tab_labels(state))]
    selected = [i for i in survivors if driver.tab_by_path(state, files[i]).get("selected")]
    if len(selected) != 1 or selected[0] not in (0, 2):
        raise DriverError(f"关闭中间标签后的选中项不是存活邻居：{selected}")
    idx = selected[0]
    # 活动邻项已经在源码模式。没有点击正文，直接键入证明焦点落点。
    driver.type_text(window, NEIGHBOR_INPUT)
    text = driver.wait_source(window, NEIGHBOR_INPUT, "focus-after-adjacent-close")
    driver.record_check("closing_middle_tab_focuses_live_neighbor",
                        CONTENTS[idx] in text and survivors == [0, 2, 3]
                        and all(path.read_bytes() == raw for path, raw in zip(files, originals)),
                        {"neighbors": [files[i].name for i in (0, 2)], "focused": files[idx].name,
                         "document_text": text})


def check_tree_and_move(driver, window, folder):
    source, target = folder / "source", folder / "target"
    source.mkdir()
    target.mkdir()
    sample = source / "sample.md"
    sample.write_text("611394\n")
    before = snapshot(sample)
    driver.workspace = folder
    driver.open_folder(window, folder)
    driver.focus_window(window)
    driver.wait_tree_item(window, "source", "等待工作区树")
    driver.click_tree_item(window, "source", "展开源目录并定位树焦点")
    driver.wait_tree_item(window, sample.name, "等候目录下的文档")
    driver.press_shift_tab(window, "Shift-Tab 从目录返回树头")
    driver.shot(window, "tree-head-focus")
    driver.press(window, "return", "键盘触发批量收起")
    state = driver.wait_tree_labels(window, lambda names: sample.name not in names, "观察批量收起")
    driver.record_check("keyboard_activates_tree_header",
                        "source" in driver.tree_labels(state), driver.tree_labels(state))
    panel = driver.open_keyboard_move(window, "source", "Shift-F10 与方向键进入移动到")
    panel_id = panel["window_id"]
    _, buttons = driver.panel_button_labels(panel_id, "读取目录选择")
    driver.shot(panel_id, "keyboard-move-picker")
    driver.escape_native_panel(panel_id, "Escape 取消移动选择")
    driver.hotkey(window, ["shift", "f10"], "取消后从恢复的焦点重新打开目标菜单")
    menu = driver.wait_menu(window, ["移动到…"], "复读返回原目录后的菜单")
    driver.shot(window, "keyboard-tree-menu-restored")
    driver.press(window, "escape", "Escape 关闭树菜单")
    driver.wait_menu_closed(window, "观察树菜单关闭")
    driver.record_check("keyboard_menu_opens_move_and_escape_preserves_disk",
                        "移动到…" in buttons and snapshot(sample) == before
                        and not (target / "source").exists(),
                        {"buttons": buttons, "returned_menu": driver.menu_labels(menu),
                         "source": before})


def main():
    evidence = output_directory(CHECK_NAME)
    print(display_path(evidence), flush=True)
    os.environ["ALINE_CUA_SOCKET"] = real_cua_socket()
    with tempfile.TemporaryDirectory(prefix="aline-m5k-", dir="/tmp") as temporary:
        root = Path(temporary).resolve()
        home, folder = root / "home", root / "work"
        prepare_home(home)
        folder.mkdir()
        settings_file(home).write_text('version = 1\n[general]\nlanguage = "zh-CN"\nautosave = false\n')
        files = [folder / name for name in NAMES]
        originals = [value.encode() for value in CONTENTS]
        for path, raw in zip(files, originals):
            path.write_bytes(raw)
        ocr = compile_ocr(root)
        platform_probe = root / "foreground"
        subprocess.run(["swiftc", str(Path(__file__).with_name("m5_association_probe.swift")),
                        "-o", str(platform_probe)], check=True, timeout=90)
        app = AppProcess(evidence, home, "keyboard", files).launch()
        try:
            driver = Driver(evidence, ocr, None, None)
            driver.pid, driver.cua = app.pid, Cua(evidence)
            driver.platform_probe = platform_probe
            window = main_window(driver.cua, app.pid)["window_id"]
            state = driver.wait_tab_count(window, len(files))
            for path in (files[0], files[2], files[3]):
                token = driver.tab_by_path(state, path)["element_token"]
                driver.click_token(window, token, "准备其他文档的源码表面")
                driver.wait_title(window, path.name, "等待切换")
                driver.activate(window, "源码")
                state = driver.wait_tab_count(window, len(files))
            driver.focus_window(window)
            sample = driver.shot(window, "normal-window")
            write_json(evidence / "environment.json", {
                "os": subprocess.check_output(["sw_vers"], text=True).strip(),
                "arch": subprocess.check_output(["uname", "-m"], text=True).strip(),
                "window_bounds": sample["window_bounds"], "scale": sample["screenshot_scale"],
                "locale": "zh-CN",
            })
            check_overflow(driver, window, files, sample["window_bounds"])
            check_settings(driver, window, settings_file(home))
            check_document(driver, window, files, originals)
            check_tree_and_move(driver, window, folder)
        finally:
            app.dispose()


if __name__ == "__main__":
    main()
