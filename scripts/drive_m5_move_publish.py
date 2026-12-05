#!/usr/bin/env python3
"""M5 任务 6.2 真窗驱动：无覆盖移动发布的竞争、权限与源替换。

在隔离 HOME 下启动真实窗口，打开一个临时工作区，经树行右键「重命名」
进入与拖动/键盘共用的 ``confirm_sidebar_move`` 确认弹窗，在弹窗打开后从
外部改写磁盘，再点「移动」核对实际发布结果。逐项取证：

1. 移动确认弹窗显示影响文案与「取消 / 移动」按钮；
2. 目标竞争：确认前创建同名目标（字节与身份均不同），发布被拒为
   「同名条目已存在，未覆盖。」，源与既有目标字节/身份不变；
3. 重试前复核（目标仍占用）：再次重命名到同名，仍被拒绝且双方不变，
   证明每次重试都重新预检而不是复用旧计划；
4. 删除外部目标后再次重试：成功移动，目标字节与身份等于原源文件，
   源消失、无覆盖；
5. 源替换：确认前把原源移走并写入新源（新身份），发布被拒为
   「文件或目标在确认前已变化，请重新检查。」，原源备份、新源与目标
   三方均保持各自字节/身份，目标未创建；
6. 源替换后的重试：重新预检观察当前源身份后成功移动当前源，目标身份
   等于新源，原源备份仍未受影响；
7. 只读父目录：确认前把源目录改为 0555，发布被拒为
   「没有权限完成文件操作。」，源文件字节/身份不变、目标不存在。

「发布后确认失败」（``ExclusiveMoveOutcome::PublishedUnverified``）由平台
层真实文件用例 ``reports_unverified_publication_when_the_target_is_replaced_after_rename``
注入并证明；原生 UI 的 rename 与发布后身份观察在同一次同步调用内完成，
外部进程无法确定性抢入，产品也不含故障注入开关，因此本驱动不伪造该
场景，只记录平台证据与 UI 分支映射（见 evidence 下的
``post-publish-unverified.md``）。

事实取自真实窗口的无障碍节点（按钮、树条目、弹窗）、截图文字识别与磁盘
字节/文件身份（dev, ino）。动作只经过 cua-driver 与真实文件系统操作。
运行产物写入 ``logs/validation/m5-application-shell/run-XXXX/``（不提交），
退出码 0 表示全部可执行检查通过。
"""

from __future__ import annotations

import os
import shutil
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from drive_m5_multiwindow import (  # noqa: E402
    CHECK_NAME,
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
    FILE_MENU,
    Driver as FilesDriver,
    ocr_has,
)
from drive_m5_workspace_sidebar import compile_scroll_injector  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

# 与父驱动共用 cua 会话标签，避免同一窗口的快照在不同会话间失效。
SESSION = "m5files"
SOCKET_ENV = "ALINE_CUA_SOCKET"


def now():
    return time.time()


def identity(path):
    """返回 (dev, ino)；与产品 FileIdentity 的观察口径一致。"""
    metadata = path.stat()
    return [metadata.st_dev, metadata.st_ino]


def snapshot(path):
    """磁盘事实快照：字节哈希、大小与文件身份。"""
    metadata = path.stat()
    return {
        "bytes_sha256": sha256(path),
        "size": metadata.st_size,
        "identity": [metadata.st_dev, metadata.st_ino],
    }


class MoveDriver(FilesDriver):
    """在文件树驱动上增加重命名弹窗、移动确认与磁盘快照核对。"""

    def wait_move_prompt(self, window_id, note, timeout=12.0):
        deadline = now() + timeout
        state = None
        labels = []
        while now() < deadline:
            state = self.elements(window_id, note)
            labels = self.button_labels(state)
            if "取消" in labels and "移动" in labels:
                return state
            time.sleep(0.3)
        raise DriverError(
            f"{note} 超时：移动确认没有出现；按钮 "
            + repr(labels))

    def wait_move_prompt_closed(self, window_id, note, timeout=10.0):
        deadline = now() + timeout
        labels = []
        while now() < deadline:
            labels = self.button_labels(self.elements(window_id, note))
            if "移动" not in labels:
                return
            time.sleep(0.3)
        raise DriverError(f"{note} 超时：移动确认仍未收起；按钮 {labels!r}")

    def click_move_button(self, window_id, note):
        state = self.elements(window_id, note)
        button = self.find_label(state, "移动", "AXButton")
        self.click_token(window_id, button["element_token"], note)
        time.sleep(0.3)

    def replace_dialog_text(self, window_id, text, note):
        """把重命名弹窗的预填名称整体替换为 ``text`` 并核对值。

        先真实点击输入框建立指针焦点，再 Cmd+A 全选后输入；若 GPUI 的
        文本字段没有响应全选，退回逐字删除预置名称再输入。
        """
        state = self.elements(window_id, "读取命名输入框")
        field = self.dialog_field(state)
        initial = field.get("value") or ""
        self.click_element(window_id, field, "聚焦名称输入框", pixel=True)
        self.hotkey(window_id, ["cmd", "a"], "全选名称")
        self.type_text(text, note)
        deadline = now() + 3.0
        state = None
        value = ""
        while now() < deadline:
            state = self.elements(window_id, "确认名称已输入")
            value = self.dialog_field(state).get("value") or ""
            if value == text:
                return state
            time.sleep(0.2)
        # 回退路径：全选未生效时逐字删除原名称再输入一次。
        self.click_element(window_id, field, "重新聚焦名称输入框", pixel=True)
        for _ in range(max(len(initial), 8)):
            self.press(window_id, "delete", "删除名称字符")
        self.type_text(text, note)
        deadline = now() + 3.0
        while now() < deadline:
            state = self.elements(window_id, "再次确认名称已输入")
            value = self.dialog_field(state).get("value") or ""
            if value == text:
                return state
            time.sleep(0.2)
        raise DriverError(f"{note}：名称输入框值应为 {text!r}，实际 {value!r}")

    def prepare_rename(self, window_id, filename, new_name, note):
        """打开右键「重命名」、替换名称并回车。"""
        self.wait_tree_item(window_id, filename, note + "：等待树行")
        self.open_row_menu(window_id, filename, note + "：右键文件行",
                           FILE_MENU + ENTRY_EXTRA_MENU)
        self.click_menu_item(window_id, "重命名", note + "：点击重命名")
        self.wait_dialog(window_id, note + "：等待命名弹窗")
        self.replace_dialog_text(window_id, new_name, note + "：输入新名称")
        self.press(window_id, "return", note + "：回车确认名称")

    def rename_and_wait_prompt(self, window_id, filename, new_name, note):
        """经右键「重命名」打开命名弹窗、输入新名并回车到移动确认。"""
        self.prepare_rename(window_id, filename, new_name, note)
        return self.wait_move_prompt(window_id, note + "：等待移动确认")

    def rename_and_wait_feedback(self, window_id, filename, new_name, phrase,
                                 name, note):
        """重命名在预检即失败时直接读反馈，不应出现移动确认弹窗。"""
        self.prepare_rename(window_id, filename, new_name, note)
        lines = self.wait_ocr_text(window_id, phrase, name, note + "：等待反馈")
        labels = self.button_labels(self.elements(window_id, note + "：核对无确认弹窗"))
        if "移动" in labels:
            raise DriverError(f"{note}：预检失败却出现了移动确认")
        return lines

    def wait_path_state(self, path, exists, note, timeout=10.0):
        """等待某个路径的存在状态达到预期。"""
        deadline = now() + timeout
        while now() < deadline:
            if path.exists() == exists:
                return
            time.sleep(0.2)
        raise DriverError(f"{note} 超时：{display_path(path)} 存在={path.exists()}")


def fixture_files(root):
    root.mkdir(parents=True, exist_ok=True)
    (root / "race.md").write_bytes("# 目标竞争原文件\n".encode("utf-8"))
    (root / "source.md").write_bytes("# 源替换原文件\n".encode("utf-8"))
    (root / "readonly").mkdir()
    (root / "readonly" / "readonly.md").write_bytes(
        "# 只读目录文件\n".encode("utf-8"))


def main():
    evidence = output_directory(CHECK_NAME)
    # 临时 HOME 必须在 /tmp 且解析真实路径：主题安装根逐级 O_NOFOLLOW 打开，
    # /tmp → private/tmp 的符号链接会让扫描失败；实例套接字路径须少于 100 字节。
    base = Path(tempfile.mkdtemp(prefix="aline-m5p-", dir="/tmp")).resolve()
    home = base / "home"
    workspace = base / "workspace"
    work_dir = Path(tempfile.mkdtemp(prefix="aline-m5p-bin-"))
    readonly_mode = None
    app = None
    try:
        prepare_home(home)
        fixture_files(workspace)
        socket = real_cua_socket()
        os.environ[SOCKET_ENV] = socket
        ocr = compile_ocr(work_dir)
        clicker = compile_clicker(work_dir)
        wheel = compile_scroll_injector(work_dir)
        driver = MoveDriver(evidence, ocr, clicker, wheel)

        write_json(evidence / "launch.json", {
            "home": display_path(home),
            "workspace": display_path(workspace),
            "cua_socket": display_path(socket),
            "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
        })
        app = AppProcess(evidence, home, "move", []).launch()
        driver.pid = app.pid
        driver.cua = Cua(evidence)

        deadline = now() + STARTUP_TIMEOUT
        first = None
        while now() < deadline and first is None:
            candidates = [
                window for window in windows(driver.cua, app.pid)
                if window.get("is_on_screen")
                and (window.get("bounds") or {}).get("width", 0) > 400
            ]
            if candidates:
                first = candidates[0]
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
            lambda values: all(label in values
                               for label in ("race.md", "source.md", "readonly")),
            "等待工作区树出现", timeout=20.0)

        checks = []

        def record(name, passed, detail):
            checks.append({"name": name, "passed": bool(passed), "detail": detail})
            write_json(evidence / "checks.json", checks)
            if not passed:
                raise DriverError(f"{name}: {detail}")

        race_source = workspace / "race.md"
        race_dest = workspace / "race-dest.md"
        race_original = snapshot(race_source)

        # 1. 移动确认弹窗：影响文案与「取消 / 移动」按钮。
        state = driver.rename_and_wait_prompt(
            main_id, "race.md", "race-dest.md", "目标竞争：开始重命名")
        prompt_buttons = driver.button_labels(state)
        prompt_lines, _ = driver.capture_ocr(main_id, "prompt-target-race")
        record("move_prompt_shows_impact_and_buttons",
               "取消" in prompt_buttons and "移动" in prompt_buttons
               and ocr_has(prompt_lines, "移动会影响已打开的文档"),
               "按钮=" + repr(prompt_buttons)
               + "；文字=" + repr(prompt_lines))

        # 2. 目标竞争：确认前外部创建同名目标，发布必须拒绝且双方不变。
        race_dest.write_bytes("# 外部抢入的目标\n".encode("utf-8"))
        intruder = snapshot(race_dest)
        driver.click_move_button(main_id, "目标竞争：点击移动")
        lines = driver.wait_ocr_text(main_id, "同名条目已存在",
                                     "error-target-race", "等待目标竞争拒绝")
        driver.wait_move_prompt_closed(main_id, "等待目标竞争弹窗收起")
        source_now = snapshot(race_source)
        target_now = snapshot(race_dest)
        tree_now = driver.tree_labels(driver.elements(main_id, "读取目标竞争后的树"))
        record("target_race_refused_and_both_sides_preserved",
               ocr_has(lines, "同名条目已存在")
               and source_now == race_original
               and target_now == intruder
               and "race.md" in tree_now and "race-dest.md" not in tree_now,
               "反馈=" + repr(lines)
               + "；源=" + repr(source_now)
               + "；既有目标=" + repr(target_now)
               + "；树=" + repr(tree_now))

        # 3. 重试前复核：目标仍占用时再次提交重命名，预检阶段即拒绝且
        #    不显示移动确认，双方保持。
        lines = driver.rename_and_wait_feedback(
            main_id, "race.md", "race-dest.md", "同名条目已存在",
            "error-target-race-retry", "目标仍占用：再次重命名")
        record("retry_while_target_occupied_still_refuses",
               ocr_has(lines, "同名条目已存在")
               and snapshot(race_source) == race_original
               and snapshot(race_dest) == intruder,
               "反馈=" + repr(lines)
               + "；源=" + repr(snapshot(race_source))
               + "；既有目标=" + repr(snapshot(race_dest)))

        # 4. 删除外部目标后重试：重新预检通过并成功移动原文件身份。
        race_dest.unlink()
        state = driver.rename_and_wait_prompt(
            main_id, "race.md", "race-dest.md", "目标已清空：第三次重命名")
        driver.click_move_button(main_id, "目标已清空：点击移动")
        lines = driver.wait_ocr_text(main_id, "已移动", "feedback-move-done",
                                     "等待移动成功反馈")
        driver.wait_path_state(race_source, False, "等待源文件消失")
        driver.wait_path_state(race_dest, True, "等待目标出现")
        moved = snapshot(race_dest)
        tree_now = driver.tree_labels(driver.elements(main_id, "读取移动成功后的树"))
        record("retry_after_target_removed_moves_original_identity",
               ocr_has(lines, "已移动")
               and moved["identity"] == race_original["identity"]
               and moved["bytes_sha256"] == race_original["bytes_sha256"]
               and "race-dest.md" in tree_now and "race.md" not in tree_now,
               "反馈=" + repr(lines)
               + "；目标=" + repr(moved)
               + "；原源=" + repr(race_original)
               + "；树=" + repr(tree_now))

        # 5. 源替换：确认前移走原源并写入新文件，发布拒绝且三方保持。
        source_original = snapshot(workspace / "source.md")
        backup = workspace / "source-original-backup.md"
        source_dest = workspace / "source-renamed.md"
        state = driver.rename_and_wait_prompt(
            main_id, "source.md", "source-renamed.md", "源替换：开始重命名")
        os.rename(workspace / "source.md", backup)
        (workspace / "source.md").write_bytes("# 替换后的新源\n".encode("utf-8"))
        replacement = snapshot(workspace / "source.md")
        driver.click_move_button(main_id, "源替换：点击移动")
        lines = driver.wait_ocr_text(main_id, "文件或目标在确认前已变化",
                                     "error-source-replaced", "等待源替换拒绝")
        driver.wait_move_prompt_closed(main_id, "等待源替换弹窗收起")
        record("source_replacement_refused_and_all_sides_preserved",
               ocr_has(lines, "文件或目标在确认前已变化")
               and snapshot(backup) == source_original
               and snapshot(workspace / "source.md") == replacement
               and not source_dest.exists(),
               "反馈=" + repr(lines)
               + "；原源备份=" + repr(snapshot(backup))
               + "；新源=" + repr(snapshot(workspace / "source.md"))
               + "；目标存在=" + str(source_dest.exists()))

        # 6. 源替换后的重试：重新预检后移动当前源（新身份）。
        state = driver.rename_and_wait_prompt(
            main_id, "source.md", "source-renamed.md", "源替换后重试：重命名")
        driver.click_move_button(main_id, "源替换后重试：点击移动")
        lines = driver.wait_ocr_text(main_id, "已移动", "feedback-source-retry",
                                     "等待源替换重试成功")
        driver.wait_path_state(workspace / "source.md", False, "等待新源消失")
        driver.wait_path_state(source_dest, True, "等待新目标出现")
        moved = snapshot(source_dest)
        record("retry_after_source_replacement_moves_current_identity",
               ocr_has(lines, "已移动")
               and moved["identity"] == replacement["identity"]
               and moved["bytes_sha256"] == replacement["bytes_sha256"]
               and snapshot(backup) == source_original,
               "反馈=" + repr(lines)
               + "；目标=" + repr(moved)
               + "；移动前新源=" + repr(replacement)
               + "；原源备份=" + repr(snapshot(backup)))

        # 7. 只读父目录：确认前改为 0555，发布以权限失败拒绝且源保持。
        driver.click_tree_item(main_id, "readonly", "展开 readonly 目录")
        driver.wait_tree_labels(main_id, lambda values: "readonly.md" in values,
                                "等待 readonly.md 树行", timeout=15.0)
        readonly_dir = workspace / "readonly"
        readonly_source = readonly_dir / "readonly.md"
        readonly_original = snapshot(readonly_source)
        state = driver.rename_and_wait_prompt(
            main_id, "readonly.md", "readonly-new.md", "只读目录：开始重命名")
        os.chmod(readonly_dir, 0o555)
        readonly_mode = 0o555
        driver.click_move_button(main_id, "只读目录：点击移动")
        lines = driver.wait_ocr_text(main_id, "没有权限完成文件操作",
                                     "error-permission-denied", "等待权限拒绝")
        driver.wait_move_prompt_closed(main_id, "等待只读目录弹窗收起")
        record("readonly_parent_refuses_move_without_touching_source",
               ocr_has(lines, "没有权限完成文件操作")
               and snapshot(readonly_source) == readonly_original
               and not (readonly_dir / "readonly-new.md").exists(),
               "反馈=" + repr(lines)
               + "；源=" + repr(snapshot(readonly_source))
               + "；新目标存在=" + str((readonly_dir / "readonly-new.md").exists()))

        # 发布后确认失败：平台用例与 UI 分支说明（非可执行检查）。
        write_text(evidence / "post-publish-unverified.md", "\n".join([
            "# 发布后确认失败（PublishedUnverified）",
            "",
            "本场景无法从原生界面外部确定性注入：原生「重命名」的预检、",
            "`renameatx_np(RENAME_EXCL)` 发布与发布后目标身份观察在",
            "`publish_sidebar_move` 的同一次同步 UI 调度内完成，外部进程",
            "只有在微秒级窗口内替换目标才可能命中；产品也没有故障注入开关，",
            "因此本驱动不伪造该结果。",
            "",
            "平台层证据：",
            "- `crates/aline-source/src/atomic/move_publish.rs` 的真实文件用例",
            "  `reports_unverified_publication_when_the_target_is_replaced_after_rename`",
            "  通过私有测试钩子在 rename 后替换目标，断言返回",
            "  `ExclusiveMoveOutcome::PublishedUnverified` 且观察值为",
            "  `MoveObservation::TargetIdentityChanged`、源消失、目标为入侵字节。",
            "",
            "原生 UI 分支映射：",
            "- `crates/aline-ui/src/native_window/workspace_sidebar/path_actions.rs`",
            "  的 `publish_sidebar_move` 对 `PublishedUnverified` 调用",
            "  `recheck_moved_source`（标记路径不确定并重查外改、刷新树）并反馈",
            "  `sidebar.move_unconfirmed` = 「移动已发布但未能确认所有窗口，请检查实际位置。」",
            "  同一文案也覆盖成功后跨窗口路径应用失败的分支。",
            "",
            "残余缺口：没有真实窗口级的 `PublishedUnverified` 注入证据；若后续",
            "需要补足，应在测试构建中提供受控钩子，而不是向生产路径加入故障开关。",
        ]))

        write_json(evidence / "checks.json", checks)
        print("ALL CHECKS PASSED: " + str(len(checks)), flush=True)
    finally:
        if readonly_mode is not None:
            try:
                os.chmod(base / "workspace" / "readonly", 0o755)
            except OSError:
                pass
        if app is not None:
            app.dispose()
        shutil.rmtree(work_dir, ignore_errors=True)
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
