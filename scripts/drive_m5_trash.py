#!/usr/bin/env python3
"""M5 任务 6.5 真窗驱动：影响确认、平台回收站与跨文档保全。

在隔离 HOME 下启动真实窗口，工作区放在一个临时 APFS 镜像上。系统回收站
按卷结算，因此条目会落到该卷的 ``.Trashes/<uid>/``；驱动在结束后只删除
本次运行产生的那一个回收站条目，再卸载并删除镜像，不触碰用户真实回收站。
逐项取证：

1. 同一目录内打开两个 Markdown 文档；目录内一个文档存在未保存修改时，
   右键「移到回收站」在弹窗前被拒，提示「文档有未保存修改，保存后才能
   移到回收站。」，目录与两份文档的字节/身份保持不变；
2. 两个文档都保持未保存修改并写出恢复代次后保存，恢复材料包含两份内存
   标记；随后右键该目录，确认弹窗显示影响文案、源路径和两个受影响的已
   打开文档，按钮为「取消 / 移到回收站」；
3. 点「取消」后目录、两份文档、标签与树均不变，回收站没有新条目；
4. 只读父目录中的文档经确认后由平台拒绝，提示「无法移到回收站。」，
   原文件字节/身份不变、回收站无条目，证明失败不会退化为永久删除；
5. 再次确认后目录整体移入平台回收站：原路径消失，回收站条目可读且目录
   与每个文件的字节/身份和移动前一致；
6. 两个文档标签保留并显示「磁盘上的文件已被删除；内存中的内容仍保留，
   可重试检查或另存为。」，各自的内存标记仍出现在正文中；
7. 删除前后恢复存储的全部文件保持不变，两份标记的恢复代次与 manifest
   仍可读；清理阶段只删除本次产生的回收站条目。

事实取自真实窗口的无障碍节点、截图文字识别与磁盘字节/文件身份。运行产物
写入 ``logs/validation/m5-application-shell/run-XXXX/``（不提交），退出码 0
表示全部可执行检查通过。
"""

from __future__ import annotations

import json
import os
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from drive_m5_close_quit import (  # noqa: E402
    AUTOSAVE_SETTLE,
    RECOVERY_SETTLE,
    STORE_RELATIVE,
    recovery_snapshot,
)
from drive_m5_multiwindow import (  # noqa: E402
    CHECK_NAME,
    SESSION as SCREENSHOT_SESSION,
    STARTUP_TIMEOUT,
    DriverError,
    real_cua_socket,
    sha256,
)
from drive_m5_single_instance import AppProcess, prepare_home  # noqa: E402
from drive_m5_shell_gating import compile_ocr  # noqa: E402
from drive_m5_tab_strip import compile_clicker  # noqa: E402
from drive_m5_workspace_files import (  # noqa: E402
    ENTRY_EXTRA_MENU,
    Driver as FilesDriver,
    ocr_has,
)
from drive_m5_workspace_sidebar import compile_scroll_injector  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5files"
SOCKET_ENV = "ALINE_CUA_SOCKET"
TRASH_BUTTON = "移到回收站"
CANCEL_BUTTON = "取消"
IMPACT_TEXT = "所选条目及其内容将移到回收站。"
IMPACT_OPEN_TEXT = "受影响的已打开文档："
DIRTY_TEXT = "文档有未保存修改，保存后才能移到回收站。"
FAILED_TEXT = "无法移到回收站。"
DONE_TEXT = "已移到回收站。"
MISSING_TEXT = "磁盘上的文件已被删除"
MEMORY_TEXT = "内存中的内容仍保留"
MARKER_A = "M5TRASHMEMA7F3"
MARKER_B = "M5TRASHMEMB8E1"
BODY_A = "甲文档基线正文"
BODY_B = "乙文档基线正文"


def now():
    return time.time()


def identity(path):
    """返回 (dev, ino)，与产品 FileIdentity 的观察口径一致。"""
    metadata = path.stat()
    return [metadata.st_dev, metadata.st_ino]


def snapshot(path):
    """单个文件的磁盘事实：字节哈希、大小与文件身份。"""
    metadata = path.stat()
    return {
        "bytes_sha256": sha256(path),
        "size": metadata.st_size,
        "identity": [metadata.st_dev, metadata.st_ino],
    }


def tree_snapshot(path):
    """目录或文件的完整快照；目录含根身份与逐相对路径文件快照。"""
    metadata = path.stat()
    result = {
        "kind": "dir" if path.is_dir() else "file",
        "identity": [metadata.st_dev, metadata.st_ino],
        "files": {},
    }
    if path.is_dir():
        for child in sorted(path.rglob("*")):
            if child.is_file() and not child.is_symlink():
                result["files"][str(child.relative_to(path))] = snapshot(child)
    else:
        result["files"][path.name] = snapshot(path)
    return result


def volume_trash_root(volume):
    return volume / ".Trashes" / str(os.getuid())


def trash_candidates(volume, name):
    """本次唯一名称对应的回收站可能落点；macOS 冲突时追加「 2」。"""
    root = volume_trash_root(volume)
    return [root / name] + [root / f"{name} {index}" for index in range(2, 6)]


def create_volume(base):
    """建立并挂载临时 APFS 卷；返回 (镜像路径, 挂载点)。"""
    image = base / "volume.dmg"
    volume = base / "volume"
    volume.mkdir()
    created = subprocess.run(
        ["hdiutil", "create", "-size", "32m", "-fs", "APFS",
         "-volname", "AlineM5Trash", str(image)],
        capture_output=True, text=True, timeout=120)
    if created.returncode != 0:
        raise DriverError("创建临时 APFS 卷失败：" + created.stdout + created.stderr)
    attached = subprocess.run(
        ["hdiutil", "attach", "-nobrowse", "-mountpoint", str(volume), str(image)],
        capture_output=True, text=True, timeout=120)
    if attached.returncode != 0:
        raise DriverError("挂载临时 APFS 卷失败：" + attached.stdout + attached.stderr)
    return image, volume


def detach_volume(volume):
    """卸载临时卷；正常卸载失败时强制卸载。"""
    for args in (["hdiutil", "detach", str(volume)],
                 ["hdiutil", "detach", "-force", str(volume)]):
        result = subprocess.run(args, capture_output=True, text=True, timeout=120)
        if result.returncode == 0:
            return True
    return False


class TrashDriver(FilesDriver):
    """在文件树驱动上增加回收站弹窗、脏标签等待与恢复轮询。"""

    def click_tree_item(self, window_id, label, note):
        state = self.elements(window_id, "读取树行 " + label)
        row = self.tree_item(state, label)
        self.click_token(window_id, row["element_token"], note)

    def expand_group(self, window_id, label):
        self.click_tree_item(window_id, label, "展开回收站目录")
        self.wait_tree_labels(
            window_id, lambda values: "a.md" in values and "b.md" in values,
            "等待目录内的两个文档", timeout=15.0)

    def click_tab(self, window_id, path, note):
        state = self.elements(window_id, note + "：读取标签")
        tab = self.tab_by_path(state, path)
        self.click_token(window_id, tab["element_token"], note)
        time.sleep(0.4)

    def missing_document_view(self, window_id, path, marker, timeout=8.0):
        self.wait_title(window_id, path.name, "等待缺失文档成为活动标签")
        deadline = now() + timeout
        while True:
            lines, _ = self.capture_ocr(window_id, "missing-" + path.stem)
            result = {
                "missing": ocr_has(lines, MISSING_TEXT),
                "memory_banner": ocr_has(lines, MEMORY_TEXT),
                "marker": ocr_has(lines, marker),
                "lines": lines,
            }
            if all(result[key] for key in ("missing", "memory_banner", "marker")):
                return result
            if now() >= deadline:
                return result
            time.sleep(0.25)

    def focus_editor(self, window_id, filename, body):
        """按同一窗口截图的文字定位自绘正文，避免点到空白或上一标签。"""
        from PIL import Image

        self.focus_window(window_id)
        self.wait_title(window_id, filename, "等待要编辑的文档成为活动标签")
        name = "editor-" + Path(filename).stem
        self.wait_ocr_text(window_id, body, name, "定位当前标签的正文")
        recognized = json.loads((self.evidence / f"{name}.ocr.json").read_text())
        region = next(region for region in recognized["regions"]
                      if ocr_has([region["text"]], body))
        with Image.open(self.evidence / f"{name}.png") as image:
            x, y = region["x"] * image.width, region["y"] * image.height
        self.cua.call("click", {
            "pid": self.pid, "window_id": window_id,
            "session": SCREENSHOT_SESSION,
            "x": x, "y": y, "delivery_mode": "foreground",
        }, "点击 " + filename + " 正文")
        time.sleep(0.3)

    def wait_trash_prompt(self, window_id, note, timeout=12.0):
        deadline = now() + timeout
        labels = []
        state = None
        while now() < deadline:
            state = self.elements(window_id, note)
            labels = self.button_labels(state)
            if CANCEL_BUTTON in labels and TRASH_BUTTON in labels:
                return state
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：回收站确认没有出现；按钮 {labels!r}")

    def wait_trash_prompt_closed(self, window_id, note, timeout=10.0):
        deadline = now() + timeout
        labels = []
        while now() < deadline:
            labels = self.button_labels(self.elements(window_id, note))
            if TRASH_BUTTON not in labels:
                return
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：回收站确认仍未收起；按钮 {labels!r}")

    def click_trash_confirm(self, window_id, note):
        state = self.elements(window_id, note + "：读取确认按钮")
        button = self.find_label(state, TRASH_BUTTON, "AXButton")
        self.click_token(window_id, button["element_token"], note)
        time.sleep(0.3)

    def wait_dirty(self, window_id, filename, timeout=8.0):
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

    def wait_clean(self, window_id, filename, timeout=12.0):
        deadline = now() + timeout
        excerpt = ""
        while now() < deadline:
            tree = self.state(window_id, "等待保存完成").get("tree_markdown") or ""
            line = next((row for row in tree.splitlines()
                         if "AXRadioButton" in row and filename in row), "")
            excerpt = line[:300]
            if line and "未保存" not in line:
                return
            time.sleep(0.3)
        raise DriverError(f"{filename} 仍未保存完成：{excerpt!r}")

    def wait_path_state(self, path, exists, note, timeout=10.0):
        deadline = now() + timeout
        while now() < deadline:
            if path.exists() == exists:
                return
            time.sleep(0.2)
        raise DriverError(f"{note} 超时：{display_path(path)} 存在={path.exists()}")

    def wait_trash_item(self, volume, name, note, timeout=10.0):
        deadline = now() + timeout
        candidates = trash_candidates(volume, name)
        while now() < deadline:
            for candidate in candidates:
                if candidate.exists():
                    return candidate
            time.sleep(0.2)
        raise DriverError(f"{note} 超时：回收站没有 {name!r}；候选 "
                          + repr([str(path) for path in candidates]))

    def wait_recovery_markers(self, store_root, markers, note, timeout=35.0):
        deadline = now() + timeout
        snapshot_now = recovery_snapshot(store_root)
        while now() < deadline:
            snapshot_now = recovery_snapshot(store_root)
            text = "\n".join(generation["source_text"]
                             for generation in snapshot_now["generations"])
            if all(marker in text for marker in markers):
                return snapshot_now
            time.sleep(1.0)
        raise DriverError(f"{note} 超时：恢复代次没有全部标记；现有代次 "
                          + repr([(generation["lineage"],
                                   generation["generation"])
                                  for generation in snapshot_now["generations"]]))


def fixture_files(volume, suffix):
    workspace = volume / "workspace"
    workspace.mkdir()
    group = workspace / f"trash-{suffix}"
    group.mkdir()
    (group / "a.md").write_text(
        "# 回收站甲\n\n甲文档基线正文。\n", encoding="utf-8")
    (group / "b.md").write_text(
        "# 回收站乙\n\n乙文档基线正文。\n", encoding="utf-8")
    reject = workspace / f"reject-{suffix}"
    reject.mkdir()
    (reject / "reject.md").write_text(
        "# 回收站拒绝\n\n拒绝用例正文。\n", encoding="utf-8")
    return workspace, group, reject


def main():
    evidence = output_directory(CHECK_NAME)
    # 隔离 HOME 必须在 /tmp 且解析真实路径：主题安装根逐级 O_NOFOLLOW 打开，
    # /tmp → private/tmp 的符号链接会让扫描失败；实例套接字路径须少于 100 字节。
    base = Path(tempfile.mkdtemp(prefix="aline-m5t-", dir="/tmp")).resolve()
    home = base / "home"
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5t-bin-"))
    locked = []
    app = None
    volume = None
    candidates = []
    try:
        prepare_home(home)
        image, volume = create_volume(base)
        suffix = secrets.token_hex(3)
        workspace, group, reject_dir = fixture_files(volume, suffix)
        while any(path.exists() for path in trash_candidates(volume, group.name)):
            suffix = secrets.token_hex(3)
            shutil.rmtree(group)
            shutil.rmtree(reject_dir)
            workspace, group, reject_dir = fixture_files(volume, suffix)
        candidates = trash_candidates(volume, group.name)
        assert not any(path.exists() for path in candidates)

        socket = real_cua_socket()
        os.environ[SOCKET_ENV] = socket
        ocr = compile_ocr(work_dir)
        clicker = compile_clicker(work_dir)
        wheel = compile_scroll_injector(work_dir)
        driver = TrashDriver(evidence, ocr, clicker, wheel)
        store_root = home / STORE_RELATIVE

        write_json(evidence / "launch.json", {
            "home": display_path(home),
            "workspace": display_path(workspace),
            "volume": display_path(volume),
            "image": display_path(image),
            "trash_root": display_path(volume_trash_root(volume)),
            "cua_socket": display_path(socket),
            "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
        })
        app = AppProcess(evidence, home, "trash", []).launch()
        driver.pid = app.pid
        driver.cua = Cua(evidence)

        deadline = now() + STARTUP_TIMEOUT
        first = None
        while now() < deadline and first is None:
            found = [
                window for window in windows(driver.cua, app.pid)
                if window.get("is_on_screen")
                and (window.get("bounds") or {}).get("width", 0) > 400
            ]
            if found:
                first = found[0]
            else:
                time.sleep(0.3)
        if first is None:
            raise DriverError("启动后没有出现主窗口")
        main_id = first["window_id"]
        time.sleep(0.8)

        driver.wait_buttons(main_id, ["切换侧栏", "打开文件夹…"], timeout=15.0)
        driver.open_folder(main_id, workspace)
        driver.wait_tree_labels(
            main_id,
            lambda values: group.name in values and reject_dir.name in values,
            "等待工作区树出现", timeout=20.0)

        checks = []

        def record(name, passed, detail):
            checks.append({"name": name, "passed": bool(passed), "detail": detail})
            write_json(evidence / "checks.json", checks)
            if not passed:
                raise DriverError(f"{name}: {detail}")
            print(f"PASS {name}", flush=True)

        # 1. 同一目录内打开两个文档。
        driver.expand_group(main_id, group.name)
        a_path = group / "a.md"
        b_path = group / "b.md"
        driver.click_tree_item(main_id, "a.md", "打开 a.md")
        driver.wait_title(main_id, "a.md", "等待 a.md 打开")
        driver.click_tree_item(main_id, "b.md", "打开 b.md")
        driver.wait_title(main_id, "b.md", "等待 b.md 打开")
        state = driver.elements(main_id, "读取双文档标签")
        tabs = driver.tab_labels(state)
        record("group_directory_has_two_open_documents",
               ("a.md" in (driver.window_by_id(main_id).get("title") or "")
                or "b.md" in (driver.window_by_id(main_id).get("title") or ""))
               and any(str(a_path) in label for label in tabs)
               and any(str(b_path) in label for label in tabs),
               "标签=" + repr(tabs))

        # 2. 目录内一个文档脏：删除必须在弹窗之前被拒，磁盘与目录不变。
        group_before_dirty = tree_snapshot(group)
        os.chmod(group, 0o500)
        locked.append(group)
        driver.click_tab(main_id, a_path, "切到 a.md")
        driver.focus_editor(main_id, a_path.name, BODY_A)
        driver.type_text(MARKER_A, "在 a.md 键入未保存标记")
        time.sleep(AUTOSAVE_SETTLE)
        driver.wait_dirty(main_id, "a.md")
        driver.open_row_menu(main_id, group.name, "右键回收站目录",
                             ENTRY_EXTRA_MENU)
        driver.click_menu_item(main_id, TRASH_BUTTON, "点击移到回收站")
        lines = driver.wait_ocr_text(main_id, "文档有未保存修改",
                                     "dirty-blocked", "等待脏文档拒绝")
        labels = driver.button_labels(
            driver.elements(main_id, "确认脏文档没有弹窗"))
        record("dirty_document_blocks_trash_before_confirmation",
               ocr_has(lines, DIRTY_TEXT)
               and TRASH_BUTTON not in labels
               and tree_snapshot(group) == group_before_dirty
               and not any(path.exists() for path in candidates),
               "反馈=" + repr(lines)
               + "；按钮=" + repr(labels)
               + "；目录=" + repr(tree_snapshot(group)))

        # 3. 第二个文档也键入未保存标记，等待恢复代次写出后再保存。
        driver.click_tab(main_id, b_path, "切到 b.md")
        driver.focus_editor(main_id, b_path.name, BODY_B)
        driver.type_text(MARKER_B, "在 b.md 键入未保存标记")
        time.sleep(AUTOSAVE_SETTLE)
        driver.wait_dirty(main_id, "b.md")
        time.sleep(RECOVERY_SETTLE)
        recovery_before = driver.wait_recovery_markers(
            store_root, [MARKER_A, MARKER_B], "等待恢复代次包含两份标记")
        record("recovery_generations_capture_both_dirty_documents",
               any(MARKER_A in generation["source_text"]
                   for generation in recovery_before["generations"])
               and any(MARKER_B in generation["source_text"]
                       for generation in recovery_before["generations"])
               and all(generation["manifest"]
                       for generation in recovery_before["generations"]),
               "代次数=" + str(len(recovery_before["generations"]))
               + "；谱系=" + repr(sorted({generation["lineage"]
                                         for generation in recovery_before["generations"]})))

        os.chmod(group, 0o755)
        locked.remove(group)
        for path in (a_path, b_path):
            driver.click_tab(main_id, path, "保存 " + path.name)
            driver.wait_title(main_id, path.name, "等待要保存的文档成为活动标签")
            driver.hotkey(main_id, ["cmd", "s"], "保存 " + path.name)
            driver.wait_clean(main_id, path.name)
        group_before_cancel = tree_snapshot(group)
        record("saved_markers_are_on_disk_before_trash",
               MARKER_A in a_path.read_text(encoding="utf-8")
               and MARKER_B in b_path.read_text(encoding="utf-8"),
               "a=" + repr(snapshot(a_path)) + "；b=" + repr(snapshot(b_path)))

        # 4. 只读父目录：平台回收站拒绝，原文件保持不变。
        driver.click_tree_item(main_id, reject_dir.name, "展开拒绝用例目录")
        driver.wait_tree_labels(main_id, lambda values: "reject.md" in values,
                                "等待 reject.md", timeout=15.0)
        reject_path = reject_dir / "reject.md"
        rejected_trash_paths = trash_candidates(volume, reject_path.name)
        assert not any(path.exists() for path in rejected_trash_paths)
        driver.click_tree_item(main_id, "reject.md", "打开 reject.md")
        driver.wait_title(main_id, "reject.md", "等待 reject.md 打开")
        reject_before = snapshot(reject_path)
        os.chmod(reject_dir, 0o500)
        locked.append(reject_dir)
        driver.open_row_menu(main_id, "reject.md", "右键 reject.md",
                             ENTRY_EXTRA_MENU)
        driver.click_menu_item(main_id, TRASH_BUTTON, "点击移到回收站")
        driver.wait_trash_prompt(main_id, "等待拒绝用例确认")
        driver.click_trash_confirm(main_id, "确认移动到回收站")
        lines = driver.wait_ocr_text(main_id, "无法移到回收站",
                                     "trash-rejected", "等待回收站拒绝")
        driver.wait_trash_prompt_closed(main_id, "等待拒绝提示收起")
        record("trash_rejection_keeps_original_file",
               ocr_has(lines, FAILED_TEXT)
               and snapshot(reject_path) == reject_before
               and not any(path.exists() for path in rejected_trash_paths),
               "反馈=" + repr(lines)
               + "；文件=" + repr(snapshot(reject_path))
               + "；回收站候选=" + repr([p.exists() for p in rejected_trash_paths]))

        os.chmod(reject_dir, 0o755)
        locked.remove(reject_dir)

        # 5. 取消：影响弹窗列出两个已打开文档，取消后目录与标签不变。
        driver.open_row_menu(main_id, group.name, "右键回收站目录",
                             ENTRY_EXTRA_MENU)
        driver.click_menu_item(main_id, TRASH_BUTTON, "点击移到回收站")
        state = driver.wait_trash_prompt(main_id, "等待回收站影响确认")
        buttons = driver.button_labels(state)
        lines, _ = driver.capture_ocr(main_id, "trash-impact-prompt")
        record("trash_prompt_lists_impact_and_open_documents",
               CANCEL_BUTTON in buttons and TRASH_BUTTON in buttons
               and ocr_has(lines, IMPACT_TEXT)
               and ocr_has(lines, IMPACT_OPEN_TEXT)
               and any("a.md" in line for line in lines)
               and any("b.md" in line for line in lines),
               "按钮=" + repr(buttons) + "；文字=" + repr(lines))
        state = driver.elements(main_id, "重新读取取消按钮")
        driver.click_token(main_id, driver.button(state, CANCEL_BUTTON)["element_token"],
                           "取消移到回收站")
        driver.wait_trash_prompt_closed(main_id, "等待取消后弹窗收起")
        state = driver.elements(main_id, "读取取消后的标签")
        tab_values = driver.tab_labels(state)
        record("cancel_keeps_directory_and_documents",
               tree_snapshot(group) == group_before_cancel
               and any(str(a_path) in label for label in tab_values)
               and any(str(b_path) in label for label in tab_values)
               and group.name in driver.tree_labels(
                   driver.elements(main_id, "读取取消后的树"))
               and not any(path.exists() for path in candidates),
               "目录=" + repr(tree_snapshot(group))
               + "；标签=" + repr(tab_values))

        # 6. 确认删除：目录整体进入平台回收站，字节与身份保持。
        group_before_trash = tree_snapshot(group)
        driver.open_row_menu(main_id, group.name, "右键回收站目录",
                             ENTRY_EXTRA_MENU)
        driver.click_menu_item(main_id, TRASH_BUTTON, "点击移到回收站")
        driver.wait_trash_prompt(main_id, "等待最终回收站确认")
        driver.click_trash_confirm(main_id, "确认最终移动到回收站")
        lines = driver.wait_ocr_text(main_id, "已移到回收站",
                                     "trash-done", "等待回收站成功")
        driver.wait_path_state(group, False, "等待目录离开原位置")
        trash_item = driver.wait_trash_item(volume, group.name, "等待回收站条目")
        trash_snapshot = tree_snapshot(trash_item)
        tree_now = driver.tree_labels(driver.elements(main_id, "读取删除后的树"))
        record("directory_moves_to_platform_trash_with_identity",
               ocr_has(lines, DONE_TEXT)
               and trash_snapshot == group_before_trash
               and group.name not in tree_now,
               "反馈=" + repr(lines)
               + "；回收站路径=" + display_path(trash_item)
               + "；回收站快照=" + repr(trash_snapshot)
               + "；删除前=" + repr(group_before_trash)
               + "；树=" + repr(tree_now))

        # 7. 两个标签保留缺失呈现，内存中的标记仍在正文。
        state = driver.elements(main_id, "读取删除后的标签")
        tab_values = driver.tab_labels(state)
        seen = {}
        for path, marker in ((a_path, MARKER_A), (b_path, MARKER_B)):
            driver.click_tab(main_id, path, "切到缺失文档 " + path.name)
            seen[path.name] = driver.missing_document_view(main_id, path, marker)
        record("documents_keep_memory_and_show_missing_state",
               any(str(a_path) in label for label in tab_values)
               and any(str(b_path) in label for label in tab_values)
               and all(entry["missing"] and entry["memory_banner"]
                       and entry["marker"] for entry in seen.values()),
               "标签=" + repr(tab_values) + "；逐标签=" + repr(seen))

        # 8. 恢复材料仍可读，删除只影响回收站位置。
        recovery_after = recovery_snapshot(store_root)
        before_files = {entry["path"]: entry["sha256"]
                        for entry in recovery_before["files"]}
        after_files = {entry["path"]: entry["sha256"]
                       for entry in recovery_after["files"]}
        preserved = all(path in after_files and after_files[path] == digest
                        for path, digest in before_files.items())
        generations = recovery_after["generations"]
        record("recovery_materials_survive_trash",
               preserved
               and any(MARKER_A in generation["source_text"]
                       for generation in generations)
               and any(MARKER_B in generation["source_text"]
                       for generation in generations)
               and all(generation["manifest"] for generation in generations),
               "保留文件=" + str(preserved)
               + "；删除前 " + str(len(before_files)) + " 个文件，删除后 "
               + str(len(after_files)) + " 个；代次数=" + str(len(generations)))

        # 9. 只清理本次产生的回收站条目，并记录位置。
        write_text(evidence / "trash-location.md", "\n".join([
            "# 回收站位置与清理",
            "",
            f"- 临时 APFS 卷：`{display_path(volume)}`",
            f"- 平台回收位置：`{display_path(trash_item)}`",
            "- 该卷只承载本次夹具；系统回收站按卷结算，未触碰用户真实回收站。",
            "- 清理范围：仅上一条本次运行产生的条目。",
        ]))
        shutil.rmtree(trash_item)
        write_json(evidence / "trash-cleanup.json", {
            "path": display_path(trash_item),
            "removed": not trash_item.exists(),
        })
        record("cleanup_removes_only_the_exact_trash_item",
               not trash_item.exists()
               and all(not path.exists() for path in candidates),
               "回收站路径=" + display_path(trash_item)
               + "；候选仍存在=" + repr([p.exists() for p in candidates]))

        write_json(evidence / "checks.json", checks)
        print("ALL CHECKS PASSED: " + str(len(checks)), flush=True)
    finally:
        for directory in locked:
            try:
                os.chmod(directory, 0o755)
            except OSError:
                pass
        if app is not None:
            app.dispose()
        if volume is not None:
            detach_volume(volume)
        for candidate in candidates:
            try:
                if candidate.exists():
                    if candidate.is_dir():
                        shutil.rmtree(candidate)
                    else:
                        candidate.unlink()
            except OSError:
                pass
        shutil.rmtree(work_dir, ignore_errors=True)
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
