#!/usr/bin/env python3
"""M5 任务 7.3 驱动：Markdown 候选关联、系统选择指引与 Finder 打开定位。

逐项核对：

1. 装配：``scripts/package_macos_app.py`` 用仓库清单、应用图标和
   ``target/debug/aline`` 生成 ``Aline.app``；结构、清单版本、校验和与
   ``plutil -lint`` 均与源一致；
2. 关联声明：包装后的清单只把 Markdown 声明为 ``Alternate`` 候选，
   包含 ``net.daringfireball.markdown`` 与 ``md``/``markdown`` 扩展名；
3. 默认应用：注册前后与注销前后分别记录 Markdown 文件与内容类型的
   系统默认处理程序，比较路径与 bundle id 均未变化；
4. 候选：注册后产品包出现在 ``LSCopyApplicationURLsForURL`` 的候选
   列表，注销后消失；
5. Finder 打开（需解锁）：带偏好冷启动并打开新文件只有一个窗口，根
   定位到文件父目录；再从 Finder 打开另一目录的新文件建立新窗口并定位
   其父目录；打开真实 Finder 替身只聚焦原窗原标签，未保存输入仍可见并可
   继续编辑。替身沿用隔离夹具原件的单文件打开方式，系统默认由独立探针比较；
6. 系统选择指引（需解锁）：设置页高级分区显示 Finder「显示简介 → 打开
   方式 → 全部更改」指引，且不存在「设为默认」按钮。

事实取自 LaunchServices 查询、真实窗口的无障碍节点与截图文字识别、
窗口列表、隔离 HOME 内的偏好文件与磁盘内容。``registration`` 场景不需要
窗口；``finder`` 与 ``guidance`` 场景在屏幕锁定时拒绝运行。运行产物写入
``logs/validation/m5-application-shell/run-XXXX/``（不提交）。退出码 0
表示本次选中的场景全部检查通过。
"""

from __future__ import annotations

import argparse
import json
import os
import plistlib
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from drive_m5_multiwindow import (  # noqa: E402
    BINARY,
    CHECK_NAME,
    DriverError,
    normalize_ocr,
    real_cua_socket,
    sha256,
    wait_process,
)
from drive_m5_open_routing import screen_locked  # noqa: E402
from drive_m5_shell_gating import compile_ocr  # noqa: E402
from drive_m5_single_instance import prepare_home  # noqa: E402
from drive_m5_workspace_sidebar import Driver as SidebarDriver  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
from m4_open_cua import Cua, DriverError as CuaError, wait_window, windows  # noqa: E402
from validation_output import output_directory  # noqa: E402

SESSION = "m5association"
SOCKET_ENV = "ALINE_CUA_SOCKET"
REGISTRATION = "registration"
FINDER = "finder"
GUIDANCE = "guidance"
SCENARIOS = {
    REGISTRATION: "应用包装配、候选注册与系统默认应用比较（无需窗口）",
    FINDER: "Finder 打开新文件/别名定位与带偏好启动",
    GUIDANCE: "设置页系统选择指引与无设默认按钮",
}

REPO = Path(__file__).resolve().parent.parent
PACKAGE_SCRIPT = REPO / "scripts" / "package_macos_app.py"
PROBE_SOURCE = REPO / "scripts" / "m5_association_probe.swift"
MANIFEST = REPO / "app" / "resources" / "macos" / "Info.plist"
ICON = REPO / "docs" / "assets" / "app-icon" / "aline.icns"
LSREGISTER = Path(
    "/System/Library/Frameworks/CoreServices.framework/Frameworks/"
    "LaunchServices.framework/Support/lsregister")
MARKDOWN_UTI = "net.daringfireball.markdown"
BUNDLE_ID = "com.aline.editor"
FINDER_ID = "com.apple.finder"
MARKER = "731973"
FOCUS_MARKER = "4"
# LaunchServices 把位于临时目录的应用标记为 launch-disabled 并从候选列表
# 排除；装配必须落在仓库 target/ 下一次性的目录，注销后再删除。
SCRATCH = REPO / "target" / "m5-association"


def now():
    return time.time()


def compile_probe(base):
    """编译 LaunchServices 查询夹具；注册场景不依赖文字识别。"""
    binary = base / "association_probe"
    result = subprocess.run(
        ["swiftc", str(PROBE_SOURCE), "-o", str(binary)],
        capture_output=True, text=True, timeout=180)
    if result.returncode:
        raise DriverError(f"编译 LaunchServices 夹具失败：{result.stderr[:400]}")
    return binary


def probe(probe_binary, document, evidence=None, label=None):
    result = subprocess.run(
        [str(probe_binary), "--path", str(document)],
        capture_output=True, text=True, timeout=60)
    if result.returncode:
        raise DriverError(
            f"LaunchServices 查询失败：{result.returncode} {result.stderr[:400]}")
    if evidence is not None and label is not None:
        write_json(evidence / f"{label}.json", {
            "argv": [str(probe_binary), "--path", str(document)],
            "stdout": result.stdout,
            "stderr": result.stderr,
        })
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise DriverError(f"无法解析 LaunchServices 查询结果：{error}") from error


def candidate_paths(observation):
    paths = set()
    for candidate in observation.get("candidates") or []:
        raw = candidate.get("path")
        if raw:
            paths.add(str(Path(raw).resolve()))
    return paths


def bundle_in_candidates(observation, bundle):
    return str(bundle.resolve()) in candidate_paths(observation)


def wait_candidate(probe_binary, document, bundle, present, timeout=25.0):
    """轮询 LaunchServices 候选列表；返回最后一次观察。"""
    deadline = now() + timeout
    seen = probe(probe_binary, document)
    while now() < deadline:
        if bundle_in_candidates(seen, bundle) == present:
            return seen
        time.sleep(0.5)
        seen = probe(probe_binary, document)
    return seen


def default_identity(observation):
    return {
        "url": observation.get("default_url"),
        "bundle_id": observation.get("default_bundle_id"),
        "content_type_url": observation.get("content_type_default_url"),
        "content_type_bundle_id": observation.get("content_type_default_bundle_id"),
    }


def package_bundle(work, evidence):
    """调用仓库脚本装配应用包；返回 (bundle, 脚本 JSON)。"""
    work.mkdir(parents=True)
    bundle = work / "Aline.app"
    result = subprocess.run(
        [sys.executable, str(PACKAGE_SCRIPT),
         "--binary", str(BINARY), "--out", str(bundle)],
        capture_output=True, text=True, timeout=600)
    write_json(evidence / "package.json", {
        "argv": [sys.executable, str(PACKAGE_SCRIPT),
                 "--binary", display_path(BINARY), "--out", "<tmp>/Aline.app"],
        "returncode": result.returncode,
        "stdout": result.stdout,
        "stderr": result.stderr,
    })
    if result.returncode:
        raise DriverError(f"装配应用包失败：{result.stderr.strip()[:500]}")
    try:
        payload = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise DriverError(f"无法解析装配输出：{error}") from error
    return bundle, payload


def run_registration(base, work, evidence, record, exercise=None, source_delay_ms=0):
    """装配、注册、执行可选实窗场景，在 finally 注销候选。"""
    probe_binary = compile_probe(base)

    def check(name, passed, detail):
        record(name, passed, detail)
        if not passed:
            raise DriverError(f"{name}: {detail}")

    bundle, package = package_bundle(work, evidence)
    files = package.get("files") or {}

    executable = bundle / "Contents/MacOS/aline"
    plist = bundle / "Contents/Info.plist"
    icon = bundle / "Contents/Resources/aline.icns"
    pkginfo = bundle / "Contents/PkgInfo"
    layout = (
        executable.is_file()
        and os.access(executable, os.X_OK)
        and plist.is_file()
        and icon.is_file()
        and pkginfo.is_file()
    )
    check("package_layout_matches_manifest", layout,
          f"二进制={executable.is_file()} 可执行="
          f"{os.access(executable, os.X_OK)} 清单={plist.is_file()} "
          f"图标={icon.is_file()} PkgInfo={pkginfo.is_file()}")

    checksums = {
        "Contents/Info.plist": sha256(plist) == sha256(MANIFEST),
        "Contents/Resources/aline.icns": sha256(icon) == sha256(ICON),
        "Contents/MacOS/aline": sha256(executable) == sha256(BINARY),
        "PkgInfo": pkginfo.read_bytes() == b"APPL????",
    }
    check("package_checksums_match_sources", all(checksums.values()),
          json.dumps(checksums, ensure_ascii=False))
    check("package_reports_checksums", bool(files) and all(
        isinstance(entry, dict) and entry.get("sha256")
        for entry in files.values()), f"脚本报告 {len(files)} 个文件")

    lint = subprocess.run(["plutil", "-lint", str(plist)],
                          capture_output=True, text=True, timeout=30)
    check("package_manifest_lints", lint.returncode == 0,
          (lint.stdout or lint.stderr).strip()[:300])

    packaged = plistlib.loads(plist.read_bytes())
    types = packaged.get("CFBundleDocumentTypes") or []
    markdown = next(
        (item for item in types
         if MARKDOWN_UTI in (item.get("LSItemContentTypes") or [])), None)
    extensions = set(markdown.get("CFBundleTypeExtensions") or []) if markdown else set()
    check(
        "package_declares_alternate_markdown_candidate",
        markdown is not None
        and markdown.get("LSHandlerRank") == "Alternate"
        and markdown.get("CFBundleTypeRole") == "Editor"
        and len(types) == 1 and extensions == {"md", "markdown"},
        f"rank={markdown.get('LSHandlerRank') if markdown else None} "
        f"role={markdown.get('CFBundleTypeRole') if markdown else None} "
        f"extensions={sorted(extensions)}")

    docs = work / "docs"
    docs.mkdir()
    document = docs / "note.md"
    document.write_text("# 关联\n\n候选测试。\n", encoding="utf-8")

    before = probe(probe_binary, document, evidence, "probe-before-registration")
    before_default = default_identity(before)
    check("default_before_registration_is_recorded",
          bool(before_default["url"] or before_default["content_type_url"]),
          json.dumps(before_default, ensure_ascii=False))
    check("product_bundle_is_not_a_candidate_before_registration",
          not bundle_in_candidates(before, bundle),
          f"候选 {len(before.get('candidates') or [])} 个，未含产品包")
    check("markdown_uti_matches_manifest", before.get("uti") == MARKDOWN_UTI,
          f"系统识别 {document.name} 为 {before.get('uti')!r}")

    if exercise is not None:
        # Finder 从真实的关联清单启动本轮包。包装器只接入隔离 HOME，再在
        # 同一进程执行已核对字节的 Aline，继续由 AppKit 接收文件打开事件。
        production = executable.with_name("aline-production")
        executable.rename(production)
        executable.write_text(
            "#!/bin/sh\n"
            f"export HOME={shlex.quote(str(base / 'home'))}\n"
            f"export ALINE_M5_SOURCE_RESUME_DELAY_MS={source_delay_ms}\n"
            f"printf '%s\\n' \"$$\" > {shlex.quote(str(base / 'bundle.pid'))}\n"
            f"exec {shlex.quote(str(production))} \"$@\""
            f" 2>{shlex.quote(str(base / 'app.stderr'))}\n", encoding="utf-8")
        executable.chmod(0o755)

    registered = False
    try:
        result = subprocess.run(
            [str(LSREGISTER), "-f", str(bundle)],
            capture_output=True, text=True, timeout=60)
        registered = result.returncode == 0
        write_json(evidence / "lsregister-register.json", {
            "argv": [str(LSREGISTER), "-f", "<tmp>/Aline.app"],
            "returncode": result.returncode,
            "stdout": result.stdout,
            "stderr": result.stderr,
        })
        check("lsregister_registers_package", registered,
              f"退出 {result.returncode}：{(result.stderr or '').strip()[:300]}")

        after = wait_candidate(probe_binary, document, bundle, True)
        write_json(evidence / "probe-after-registration.json", after)
        check("product_bundle_appears_as_markdown_candidate",
              bundle_in_candidates(after, bundle),
              f"候选：{json.dumps(after.get('candidates') or [], ensure_ascii=False)[:800]}")
        after_default = default_identity(after)
        check("default_handler_unchanged_after_registration",
              after_default == before_default,
              f"注册前 {json.dumps(before_default, ensure_ascii=False)}；"
              f"注册后 {json.dumps(after_default, ensure_ascii=False)}")
        if exercise is not None:
            exercise(bundle, base / "home", probe_binary)
            after_gui = probe(probe_binary, document, evidence, "probe-after-gui")
            check("default_handler_unchanged_after_finder_use",
                  default_identity(after_gui) == before_default, default_identity(after_gui))
    finally:
        if registered:
            result = subprocess.run(
                [str(LSREGISTER), "-u", str(bundle)],
                capture_output=True, text=True, timeout=60)
            write_json(evidence / "lsregister-unregister.json", {
                "argv": [str(LSREGISTER), "-u", "<tmp>/Aline.app"],
                "returncode": result.returncode,
                "stdout": result.stdout,
                "stderr": result.stderr,
            })
            record("lsregister_unregisters_package", result.returncode == 0,
                   f"退出 {result.returncode}")
            gone = wait_candidate(probe_binary, document, bundle, False)
            write_json(evidence / "probe-after-unregistration.json", gone)
            record("unregister_removes_product_candidate",
                   not bundle_in_candidates(gone, bundle),
                   f"候选：{json.dumps(gone.get('candidates') or [], ensure_ascii=False)[:800]}")
            final_default = default_identity(gone)
            record("default_handler_unchanged_after_unregistration",
                   final_default == before_default,
                   f"注销后 {json.dumps(final_default, ensure_ascii=False)}")


def await_fact(read, note, timeout=18):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = read()
        if value:
            return value
        time.sleep(0.25)
    raise DriverError(note)


def window_elements(cua, pid, window, note, query=None):
    args = {"pid": pid, "window_id": window, "session": SESSION,
            "tree_format": "elements", "include_screenshot": False,
            "max_elements": 1000}
    if query:
        args["query"] = query
    state = cua.json("get_window_state", args, note)
    return state.get("elements") or []


def finder_context(cua, document, opened, menu_label):
    """打开夹具文件的上下文菜单，区分它与访达的全局文件菜单。"""
    launched = cua.json("launch_app", {"bundle_id": FINDER_ID,
                         "urls": [str(document.parent)], "session": SESSION},
                        "在访达打开夹具所在目录")
    pid = launched["pid"]
    window = wait_window(cua, pid, lambda item: item.get("is_on_screen")
                         and item.get("title") == document.parent.name)["window_id"]
    opened.add((pid, window))
    target = {"pid": pid, "window_id": window, "session": SESSION}
    cua.call("bring_to_front", target, "前置访达夹具窗口以操作系统菜单")
    def file_icon():
        nodes = window_elements(cua, pid, window, "定位访达文档", document.name)
        return next((node for node in nodes if node.get("label") == document.name
                     and "AXShowMenu" in node.get("actions", [])), None)

    icon = await_fact(file_icon, f"访达未显示夹具 {document.name}")
    query = f"{menu_label}|Aline"
    result = cua.json("run_steps", {**target, "steps": [
        {"right_click": {"element_token": icon["element_token"],
                         "delivery_mode": "foreground"}},
    ], "observe": {"since": None, "query": query, "tree_format": "elements"}},
        f"打开 {document.name} 的访达上下文菜单")
    nodes = (result.get("observation") or {}).get("state", {}).get("elements") or []
    # Finder 的文件菜单和上下文菜单均有「打开方式」；只有后者在屏幕上有帧。
    def visible_item(items):
        return next((node for node in items if node.get("role") == "AXMenuItem"
                     and node.get("label") == menu_label and node.get("frame")), None)

    item = visible_item(nodes)
    if not item:
        def opened_menu():
            fresh = window_elements(cua, pid, window, "等待访达上下文菜单", query)
            item = visible_item(fresh)
            return (fresh, item) if item else None
        nodes, item = await_fact(opened_menu, f"访达未显示夹具的「{menu_label}」上下文菜单", 6)
    return target, nodes, item


def click_finder_item(cua, target, node, note, query):
    result = cua.json("run_steps", {**target, "steps": [
        {"click": {"element_token": node["element_token"]}},
    ], "observe": {"since": None, "query": query, "tree_format": "elements"}}, note)
    if not result.get("ok"):
        raise DriverError(f"{note}失败：{result.get('steps')}")
    return (result.get("observation") or {}).get("state", {}).get("elements") or []


def open_from_finder(cua, document, opened):
    """从夹具窗口的「打开方式」子菜单选择 Aline，一次性发送系统打开事件。"""
    target, nodes, open_with = finder_context(cua, document, opened, "打开方式")
    submenu_ids = {node["element_index"] for node in nodes if node.get("role") == "AXMenu"
                   and node.get("parent_index") == open_with["element_index"]}
    candidates = [node for node in nodes if node.get("role") == "AXMenuItem"
                  and node.get("parent_index") in submenu_ids
                  and node.get("label") in {"Aline", "Aline（默认）"} and node.get("enabled")]
    if len(candidates) != 1:
        raise DriverError(f"访达打开方式的 Aline 候选数为 {len(candidates)}")
    click_finder_item(cua, target, candidates[0], f"选择 Aline 打开 {document.name}", document.name)


def open_finder_item(cua, document, opened):
    target, _, item = finder_context(cua, document, opened, "打开")
    started = time.monotonic()
    # 打开后由系统决定前台应用。只做 AXPress，不把焦点再交回 Finder 观察。
    result = cua.json("click", {**target, "element_token": item["element_token"],
                      "delivery_mode": "background", "post_action_wait": "none"},
                      f"经访达打开 {document.name}")
    # 后置观察禁用时只认操作已发出；后续独立核对真实窗口及前台。
    if (result.get("route") != "accessibility"
            or "Performed AXPress" not in result.get("summary", "")):
        raise DriverError(f"经访达打开 {document.name} 失败：{result}")
    return started


def choose_fixture_handler(cua, document, opened, bundle, probe_binary, evidence):
    """真实替身双击跟随原件的打开方式；只更改本轮夹具原件，不点「全部更改」。"""
    target, _, item = finder_context(cua, document, opened, "显示简介")
    click_finder_item(cua, target, item, "打开夹具原件的简介", document.name)
    pid = target["pid"]
    info = wait_window(cua, pid, lambda win: win.get("is_on_screen")
                       and document.name in win.get("title", "")
                       and "简介" in win.get("title", ""))["window_id"]
    opened.add((pid, info))
    info_target = {**target, "window_id": info}

    def file_open_popup():
        nodes = window_elements(cua, pid, info, "定位单文件打开方式")
        return next((node for node in nodes if node.get("role") == "AXPopUpButton"
                     and node.get("frame")), None)

    popup = file_open_popup()
    if popup is None:
        nodes = window_elements(cua, pid, info, "定位打开方式分区", "打开方式")
        disclosure = next((node for node in nodes if node.get("role") == "AXDisclosureTriangle"
                           and "打开方式" in node.get("label", "")), None)
        if disclosure is None:
            raise DriverError("简介未显示原件的「打开方式」分区")
        click_finder_item(cua, info_target, disclosure, "展开打开方式分区", "打开方式")
        popup = await_fact(file_open_popup, "简介未显示单文件应用选择")
    nodes = click_finder_item(cua, info_target, popup, "打开本文件的应用列表", "Aline")

    def visible_candidate(items):
        return next((node for node in items if node.get("role") == "AXMenuItem"
                     and node.get("label") == "Aline" and node.get("frame")), None)

    choice = visible_candidate(nodes)
    if choice is None:
        choice = await_fact(lambda: visible_candidate(window_elements(
            cua, pid, info, "读取本文件的打开方式候选", "Aline")), "简介未列出 Aline 候选")
    click_finder_item(cua, info_target, choice, "仅为夹具原件选择 Aline", "Aline|全部更改")

    def file_handler():
        fact = default_identity(probe(probe_binary, document))
        return fact if fact["url"] == str(bundle) and fact["bundle_id"] == BUNDLE_ID else None

    fact = await_fact(file_handler, "夹具原件未采用单文件打开方式")
    write_json(evidence / "fixture-file-handler.json", fact)
    cua.call("hotkey", {**info_target, "keys": ["cmd", "w"], "delivery_mode": "foreground"},
             "关闭本轮夹具的简介窗口")
    return fact


def bundle_process(cua, bundle):
    apps = cua.json("list_apps", {}, "定位本轮测试包进程").get("apps", [])
    for app in apps:
        if (app.get("bundle_id") == BUNDLE_ID and app.get("pid")
                and str(bundle) == app.get("launch_path")):
            return app["pid"]
    return None


def all_document_tabs(state):
    # 共享标签驱动默认只统计有路径的标签，这里还要排除多出的未命名标签。
    return [node.get("label", "") for node in state.get("elements") or []
            if node.get("role") == "AXRadioButton"
            and (" — " in node.get("label", "") or node.get("label") == "未命名文档")]


def verify_open_window(driver, document, sibling):
    window = wait_window(driver.cua, driver.pid, lambda item: item.get("is_on_screen")
                         and item.get("title") == document.name)["window_id"]
    def visible_root():
        state = driver.elements(window, "读取新窗口工作区和活动标签")
        labels = driver.tree_labels(state)
        tabs = all_document_tabs(state)
        if (sibling.name in labels and document.name in labels and len(tabs) == 1
                and str(document) in tabs[0]):
            return {"window": window, "tabs": tabs, "tree": labels}
        return None

    fact = await_fact(visible_root, f"新窗口未按 {document.parent.name} 定位工作区")
    lines, _ = driver.capture_ocr(window, f"opened-{document.parent.name}")
    fact["ocr"] = lines
    return window, fact


def verify_guidance(driver, window, record):
    for label in ("设置", "高级"):
        state = driver.elements(window, f"定位{label}入口")
        node = driver.find_label(state, label)
        driver.click_token(window, node["element_token"], f"打开{label}")

    def guidance():
        lines, _ = driver.capture_ocr(window, "association-guidance")
        compact = normalize_ocr("".join(lines))
        names = ("Markdown文件关联", "显示简介", "打开方式", "全部更改")
        if all(normalize_ocr(name) in compact for name in names):
            return lines
        return None

    lines = await_fact(guidance, "高级设置未显示完整的 Finder 系统选择指引")
    state = driver.elements(window, "核对高级设置交互控件")
    buttons = [node.get("label", "") for node in state.get("elements") or []
               if node.get("role") in {"AXButton", "AXLink", "AXRadioButton"}]
    record("system_choice_guidance_without_default_action",
           not any("设为默认" in label or "全部更改" in label for label in buttons),
           {"ocr": lines, "controls": buttons})


def run_gui(bundle, home, probe_binary, work, evidence, record, selected, source_delay_ms):
    cua = Cua(evidence)
    driver = SidebarDriver(evidence, compile_ocr(home.parent), None, None)
    driver.cua = cua
    opened_finder_windows = set()
    folder_a = work / "冷启动 工作区"
    folder_b = work / "热打开 工作区"
    previous_root = work / "旧偏好 工作区"
    for folder in (folder_a, folder_b, previous_root):
        folder.mkdir()
    first = folder_a / "首次 打开.MD"
    first_sibling = folder_a / "甲目录见证.md"
    second = folder_b / "另一个文档.md"
    second_sibling = folder_b / "乙目录见证.md"
    previous = previous_root / "旧根见证.md"
    for document in (first, first_sibling, second, second_sibling, previous):
        document.write_text("# 系统关联\n\n正文夹具。\n", encoding="utf-8")
    alias = folder_b / "原文档替身.MD"
    original = first.read_bytes()
    support = prepare_home(home)
    (support / "settings.toml").write_text(
        '[general]\nlanguage = "zh-CN"\nautosave = false\n', encoding="utf-8")
    (support / "workspace-preferences.toml").write_text(
        f"version = 1\nlast_root = {json.dumps(str(previous_root), ensure_ascii=False)}\n"
        'sidebar_visible = true\nsidebar_width = 295.0\nsidebar_view = "files"\n',
        encoding="utf-8")
    pidfile = home.parent / "bundle.pid"
    if bundle_process(cua, bundle):
        raise DriverError("测试包必须从未运行状态启动")
    cua.call("start_session", {"session": SESSION}, "开始 Finder 关联取证")
    try:
        if FINDER in selected:
            fixture = subprocess.run(
                [str(probe_binary), "--alias", str(alias), "--target", str(first)],
                capture_output=True, text=True, check=True, timeout=15)
            alias_target = Path(json.loads(fixture.stdout)["resolved_target"])
            if alias_target != first or first.samefile(alias):
                raise DriverError("Finder 替身未独立解析到原夹具")
            write_json(evidence / "finder-alias-fixture.json",
                       {"alias": str(alias), "target": str(alias_target)})
            choose_fixture_handler(cua, first, opened_finder_windows, bundle, probe_binary, evidence)
            open_finder_item(cua, first, opened_finder_windows)
        else:
            open_from_finder(cua, first, opened_finder_windows)
        driver.pid = await_fact(lambda: int(pidfile.read_text()) if pidfile.is_file() else None,
                                "访达未启动本轮测试包")
        await_fact(lambda: (support / "instance.sock").exists(), "测试包未采用隔离 HOME")
        first_window, first_fact = verify_open_window(driver, first, first_sibling)
        # 确认冷启动窗口集，旧偏好根不会另开空窗。
        time.sleep(1)
        record("finder_cold_open_with_preference",
               set(driver.titles()) == {first_window}
               and previous.name not in first_fact["tree"], first_fact)

        if FINDER in selected:
            state = driver.elements(first_window, "定位源码切换")
            driver.click_token(first_window, driver.find_label(state, "源码")["element_token"],
                               "切换为源码以写入未保存标记")
            driver.cua.call("type_text", {"pid": driver.pid, "window_id": first_window,
                            "text": MARKER, "delivery_mode": "foreground"}, "写入未保存标记")
            await_fact(lambda: any(MARKER in line for line in
                                   driver.capture_ocr(first_window, "finder-dirty")[0]),
                       "源码未显示未保存的标记")
            driver.hotkey(first_window, ["cmd", "n"], "让原文档退到同窗口后台")
            driver.wait_title(first_window, "未命名文档", "等待新标签成为活动项")
            open_from_finder(cua, second, opened_finder_windows)
            second_window, second_fact = verify_open_window(driver, second, second_sibling)
            record("finder_hot_open_locates_new_parent",
                   set(driver.titles()) == {first_window, second_window}, second_fact)

            alias_started = open_finder_item(cua, alias, opened_finder_windows)
            driver.wait_title(first_window, first.name, "链接未激活原文档标签")

            def focused_original():
                observed = subprocess.run(
                    [str(probe_binary), "--window-order", str(driver.pid)],
                    capture_output=True, text=True, check=True, timeout=5)
                fact = json.loads(observed.stdout)
                write_json(evidence / "finder-alias-window-order.json", fact)
                if (fact["front_pid"] == driver.pid
                        and fact["front_to_back"][:1] == [first_window]):
                    return fact
                return None

            order = await_fact(focused_original, "打开链接后未聚焦原窗口")
            # 原生标题可能先于首帧变化。等无障碍树发布活动标签后马上键入，
            # 不等正文 OCR 或后台解析，也不点击正文改变焦点和选区。
            def active_tab_rendered():
                current = driver.elements(first_window, "核对首帧的原窗口活动标签")
                return current if driver.tab_by_path(current, first).get("selected") else None

            state = await_fact(active_tab_rendered, "原标签未发布选中状态")
            driver.cua.call("type_text", {"pid": driver.pid, "window_id": first_window,
                            "text": FOCUS_MARKER, "delivery_mode": "foreground",
                            "post_action_wait": "none"},
                            "在原标签首帧就绪后立即继续编辑")
            input_elapsed_ms = (time.monotonic() - alias_started) * 1000
            write_json(evidence / "finder-input-timing.json",
                       {"input_ms": round(input_elapsed_ms), "parse_delay_ms": source_delay_ms})
            first_tabs = all_document_tabs(state)
            first_tab = driver.tab_by_path(state, first)
            second_tabs = all_document_tabs(driver.elements(second_window, "核对第二个窗口标签"))

            def edited_text(name, *markers):
                current, _ = driver.capture_ocr(first_window, name)
                body = "".join(current)
                return current if all(body.count(marker) == 1 for marker in markers) else None

            combined = MARKER + FOCUS_MARKER
            lines = await_fact(lambda: edited_text("finder-alias", combined),
                               "原标签未显示草稿和新输入的连续标记")
            capture_elapsed_ms = (time.monotonic() - alias_started) * 1000
            record("finder_alias_refocuses_dirty_session",
                   set(driver.titles()) == {first_window, second_window}
                   and len(first_tabs) == 2 and "未命名文档" in first_tabs
                   and len(second_tabs) == 1
                   and first_tab.get("selected")
                   and str(first) in first_tabs[0] and str(second) in second_tabs[0]
                   and first.read_bytes() == original,
                   {"first": first_tabs, "second": second_tabs, "ocr": lines, **order})
            record("finder_alias_receives_keyboard_input",
                   first.read_bytes() == original
                   and (not source_delay_ms or capture_elapsed_ms < source_delay_ms),
                   {"ocr": lines, "input_ms": round(input_elapsed_ms),
                    "capture_ms": round(capture_elapsed_ms), "parse_delay_ms": source_delay_ms})
            if source_delay_ms:
                # 由宿主的调试回执证明晚到结果已结算，再从真实视图读取。
                def settled_parse():
                    log = home.parent / "app.stderr"
                    return next((line for line in log.read_text().splitlines()
                                 if line.startswith("m5-source-resume-parse ")), None)

                receipt = await_fact(settled_parse, "宿主未结算延迟的源码解析",
                                     source_delay_ms / 1000 + 5)
                lines = await_fact(lambda: edited_text("finder-alias-late-parse", combined),
                                   "迟到解析覆盖或重复键入")
                record("finder_alias_ignores_late_parse_after_input",
                       first.read_bytes() == original
                       and receipt == "m5-source-resume-parse published=false",
                       {"ocr": lines, "receipt": receipt,
                        "observed_ms": round((time.monotonic() - alias_started) * 1000)})
            open_finder_item(cua, alias, opened_finder_windows)
            order = await_fact(focused_original, "重复打开替身未聚焦已活动原标签")
            lines = await_fact(lambda: edited_text("finder-alias-repeat", combined),
                               "重复打开替身后源码输入不可见")
            record("finder_alias_keeps_active_source_input",
                   set(driver.titles()) == {first_window, second_window}
                   and first.read_bytes() == original, {"ocr": lines, **order})

        if GUIDANCE in selected:
            verify_guidance(driver, first_window, record)
    finally:
        pid = driver.pid or (int(pidfile.read_text()) if pidfile.is_file() else None)
        if pid is not None:
            try:
                os.kill(pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            if not wait_process(pid, 8):
                raise DriverError("隔离 Aline 进程未退出")
        log = home.parent / "app.stderr"
        if log.is_file():
            write_text(evidence / "app.stderr.log", log.read_text(encoding="utf-8", errors="replace"))
        for pid, window in opened_finder_windows:
            if any(item["window_id"] == window for item in windows(cua, pid)):
                try:
                    cua.call("hotkey", {"pid": pid, "window_id": window, "session": SESSION,
                             "keys": ["cmd", "w"], "delivery_mode": "foreground"},
                             "关闭本轮 Finder 夹具窗口")
                except CuaError as error:
                    write_text(evidence / f"finder-close-{window}.txt", str(error))
        cua.call("end_session", {"session": SESSION}, "结束 Finder 关联取证")


def summary_text(evidence, checks, selected):
    lines = [
        "# M5 7.3 关联驱动结果",
        "",
        f"- 场景：{', '.join(selected)}",
        f"- 时间：{time.strftime('%Y-%m-%dT%H:%M:%S')}",
        "",
        "| 检查 | 结果 | 细节 |",
        "| --- | --- | --- |",
    ]
    for check in checks:
        status = "通过" if check["passed"] else "失败"
        lines.append(f"| {check['name']} | {status} | {check['detail']} |")
    failed = [check for check in checks if not check["passed"]]
    lines += [
        "",
        f"结论：检查 {len(checks) - len(failed)}/{len(checks)} 通过"
        + ("。" if not failed else "；存在失败项，7.3 仍按部分完成记录。"),
        "",
    ]
    write_text(evidence / "summary.md", "\n".join(lines))
    return not failed


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scenario", choices=["all", *SCENARIOS],
                        default="all", help="只运行一个场景或全部场景")
    parser.add_argument("--list", action="store_true", help="列出场景后退出")
    parser.add_argument("--output-dir", default=None,
                        help="证据目录；必须在仓库 logs/validation 内")
    parser.add_argument("--source-resume-delay-ms", type=int, default=0,
                        help="debug 取证：延迟切回源码时的后台解析，范围 0～30000 毫秒")
    args = parser.parse_args(argv)
    if args.list:
        for name, description in SCENARIOS.items():
            print(f"{name}: {description}")
        return 0

    selected = list(SCENARIOS) if args.scenario == "all" else [args.scenario]
    if not 0 <= args.source_resume_delay_ms <= 30_000 or (
            args.source_resume_delay_ms and FINDER not in selected):
        parser.error("--source-resume-delay-ms 仅用于 Finder 场景，范围 0～30000")
    if any(name != REGISTRATION for name in selected) and screen_locked():
        print("屏幕已锁定（IOConsoleLocked=Yes），拒绝运行 GUI 场景；"
              "解锁后重试。", file=sys.stderr)
        return 2
    if not BINARY.is_file():
        print("缺少 target/debug/aline；先运行 cargo build --bin aline",
              file=sys.stderr)
        return 2
    if not LSREGISTER.is_file():
        print(f"缺少 LaunchServices 注册工具：{LSREGISTER}", file=sys.stderr)
        return 2

    evidence = output_directory(CHECK_NAME, args.output_dir)
    os.environ[SOCKET_ENV] = real_cua_socket()
    base = Path(tempfile.mkdtemp(prefix="aline-m5a-", dir="/tmp")).resolve()
    work = SCRATCH / f"run-{os.getpid()}-{int(now())}"
    checks = []

    def record(name, passed, detail):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(evidence / "checks.json", checks)
        print(f"[{'通过' if passed else '失败'}] {name}: {detail}", flush=True)

    write_json(evidence / "launch.json", {
        "binary": display_path(BINARY),
        "binary_bytes": BINARY.stat().st_size,
        "binary_sha256": sha256(BINARY),
        "scenario": args.scenario,
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "cua_socket": display_path(real_cua_socket()),
    })
    try:
        if selected == [REGISTRATION]:
            run_registration(base, work, evidence, record)
        else:
            run_registration(base, work, evidence, record, lambda bundle, home, helper:
                             run_gui(bundle, home, helper, work, evidence, record, selected,
                                     args.source_resume_delay_ms),
                             source_delay_ms=args.source_resume_delay_ms)
    except (DriverError, CuaError) as error:
        record("scenario_failed", False, str(error))
    finally:
        shutil.rmtree(base, ignore_errors=True)
        shutil.rmtree(work, ignore_errors=True)

    ok = summary_text(evidence, checks, selected)
    print(f"证据目录: {display_path(evidence)}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
