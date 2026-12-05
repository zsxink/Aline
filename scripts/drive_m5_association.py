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
   其父目录；打开已打开文件的链接别名只聚焦原窗原标签，未保存输入仍在；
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
import re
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
    real_cua_socket,
    sha256,
)
from drive_m5_open_routing import screen_locked  # noqa: E402
from evidence_paths import display_path, write_json, write_text  # noqa: E402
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


def run_registration(base, work, evidence, record):
    """无需窗口：装配、注册、候选与默认应用比较，并在 finally 注销。"""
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

    import plistlib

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
        and {"md", "markdown"} <= extensions,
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

    registered = False
    try:
        result = subprocess.run(
            [str(LSREGISTER), "-f", str(bundle)],
            capture_output=True, text=True, timeout=60)
        write_json(evidence / "lsregister-register.json", {
            "argv": [str(LSREGISTER), "-f", "<tmp>/Aline.app"],
            "returncode": result.returncode,
            "stdout": result.stdout,
            "stderr": result.stderr,
        })
        registered = result.returncode == 0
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
    args = parser.parse_args(argv)
    if args.list:
        for name, description in SCENARIOS.items():
            print(f"{name}: {description}")
        return 0

    selected = list(SCENARIOS) if args.scenario == "all" else [args.scenario]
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
    base = Path(tempfile.mkdtemp(prefix="aline-m5-association-"))
    work = SCRATCH / f"run-{os.getpid()}-{int(now())}"
    checks = []

    def record(name, passed, detail):
        checks.append({"name": name, "passed": bool(passed), "detail": detail})
        write_json(evidence / "checks.json", checks)
        print(f"[{'通过' if passed else '失败'}] {name}: {detail}")

    write_json(evidence / "launch.json", {
        "binary": display_path(BINARY),
        "binary_bytes": BINARY.stat().st_size,
        "binary_sha256": sha256(BINARY),
        "scenario": args.scenario,
        "started": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "cua_socket": display_path(real_cua_socket()),
    })
    try:
        for name in selected:
            if name == REGISTRATION:
                try:
                    run_registration(base, work, evidence, record)
                except DriverError as error:
                    write_text(evidence / "registration-failure.txt", str(error))
            else:
                record(f"scenario_{name}_not_implemented", False,
                       "Finder 与指引场景在注册场景通过后接入")
    finally:
        shutil.rmtree(base, ignore_errors=True)
        shutil.rmtree(work, ignore_errors=True)

    ok = summary_text(evidence, checks, selected)
    print(f"证据目录: {display_path(evidence)}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())