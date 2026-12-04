#!/usr/bin/env python3
"""M5 任务 1.3 文件能力探针驱动。

建立两个临时目录、一个临时 APFS 磁盘映像与一个位于用户主目录的回收站
夹具，调用同目录下的 Swift 探针，把归一化结果写入
``logs/validation/m5-application-shell/run-XXXX/``（运行产物不提交）。

必需检查全部通过时退出 0；任一必需检查失败时退出 1，台账按 partial 记录。
"""

from __future__ import annotations

import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from evidence_paths import display_path, write_json, write_text  # noqa: E402
from validation_output import output_directory  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
PROBE = ROOT / "scripts" / "m5_file_capabilities_probe.swift"
CHECK_NAME = "m5-application-shell"


def run(command: list[str], timeout: float = 300.0) -> subprocess.CompletedProcess[str]:
    return subprocess.run(command, capture_output=True, text=True, timeout=timeout)


def swift_version() -> str:
    try:
        result = run(["swift", "--version"], timeout=60.0)
    except OSError:
        return "不可用"
    lines = (result.stdout or result.stderr).strip().splitlines()
    return lines[0] if lines else "不可用"


def detach(mount: Path) -> None:
    try:
        run(["hdiutil", "detach", "-force", str(mount)], timeout=120.0)
    except OSError:
        pass


def attach_cross_volume(temp_root: Path) -> tuple[Path | None, list[str]]:
    """创建并挂载 16 MB APFS 映像；失败时返回 None 与诊断。"""
    image = temp_root / "cross.dmg"
    mount = temp_root / "mnt"
    mount.mkdir()
    created = run(
        [
            "hdiutil", "create", "-size", "16m", "-fs", "APFS",
            "-volname", "AlineM5Probe", "-quiet", str(image),
        ]
    )
    if created.returncode != 0:
        return None, [f"hdiutil create 失败: {created.stderr.strip()}"]
    attached = run(
        [
            "hdiutil", "attach", "-nobrowse", "-noverify",
            "-mountpoint", str(mount), str(image),
        ]
    )
    if attached.returncode != 0:
        return None, [f"hdiutil attach 失败: {attached.stderr.strip()}"]
    try:
        same_device = os.stat(mount).st_dev == os.stat(temp_root).st_dev
    except OSError as error:
        detach(mount)
        return None, [f"无法比较设备号: {error}"]
    if same_device:
        detach(mount)
        return None, ["挂载点与临时根在同一设备，跨卷夹具无效"]
    return mount, []


def summary_text(report: dict) -> str:
    lines = [
        "# M5 任务 1.3 文件能力探针",
        "",
        f"- 运行时间：{report['started_at']}",
        f"- 系统：macOS {report['os_version']}",
        f"- Swift：{report['swift_version']}",
        f"- 临时根：{report['fixture']['temp_root']}",
        f"- 回收站夹具：{report['fixture']['trash_root']}",
        f"- 跨卷挂载：{report['fixture']['cross_volume_mount'] or '不可用'}",
        f"- 大小写不敏感卷：{'是' if report['case_insensitive'] else '否'}",
        "",
        "| 检查 | 必需 | 结果 | 说明 |",
        "| --- | --- | --- | --- |",
    ]
    for check in report["checks"]:
        required = "是" if check.get("required", True) else "否"
        lines.append(
            f"| {check['id']} | {required} | {check['status']} | {check['detail']} |"
        )
    summary = report["summary"]
    lines += [
        "",
        f"结论：必需检查 {summary['passed']}/{summary['required']} 通过"
        + ("。" if summary["ok"] else "；存在失败项，任务按 partial 记录。"),
        "",
    ]
    return "\n".join(lines)


def main() -> int:
    if platform.system() != "Darwin":
        print("本探针仅支持 macOS", file=sys.stderr)
        return 2
    if not PROBE.is_file():
        print(f"缺少探针: {display_path(PROBE)}", file=sys.stderr)
        return 2

    started_at = datetime.now().astimezone().isoformat(timespec="seconds")
    directory = output_directory(CHECK_NAME)
    temp_root = Path(tempfile.mkdtemp(prefix="aline-m5-files-"))
    trash_root = Path(tempfile.mkdtemp(prefix=".aline-m5-trash-", dir=str(Path.home())))
    mount: Path | None = None
    try:
        mount, diagnostics = attach_cross_volume(temp_root)
        for line in diagnostics:
            print(f"夹具提示: {line}", file=sys.stderr)

        command = [
            "swift", str(PROBE),
            "--root", str(temp_root),
            "--trash-root", str(trash_root),
        ]
        if mount is not None:
            command += ["--cross-volume", str(mount)]
        try:
            result = run(command)
        except subprocess.TimeoutExpired:
            print("Swift 探针执行超时", file=sys.stderr)
            return 1
        except OSError as error:
            print(f"无法启动 Swift 探针: {error}", file=sys.stderr)
            return 1

        if result.returncode not in (0, 1) or not result.stdout.strip():
            write_text(directory / "probe-stderr.txt", result.stderr)
            write_text(directory / "probe-stdout.txt", result.stdout)
            print(f"Swift 探针执行失败（退出码 {result.returncode}）", file=sys.stderr)
            print(result.stderr[-4000:], file=sys.stderr)
            return 1

        try:
            probe = json.loads(result.stdout)
        except json.JSONDecodeError as error:
            write_text(directory / "probe-stdout.txt", result.stdout)
            write_text(directory / "probe-stderr.txt", result.stderr)
            print(f"无法解析探针输出: {error}", file=sys.stderr)
            return 1

        checks = list(probe.get("checks", []))
        checks.append(
            {
                "id": "cross_volume_fixture",
                "required": True,
                "status": "pass" if mount is not None else "fail",
                "detail": (
                    "16 MB APFS 磁盘映像已挂载，且设备号与临时根不同"
                    if mount is not None
                    else ("；".join(diagnostics) or "未知原因")
                ),
                "facts": {},
            }
        )
        if mount is None:
            checks.append(
                {
                    "id": "cross_volume_rename_is_refused",
                    "required": True,
                    "status": "fail",
                    "detail": "跨卷夹具不可用，未能验证 EXDEV 拒绝条件",
                    "facts": {},
                }
            )

        required = [check for check in checks if check.get("required", True)]
        failed = [check for check in required if check.get("status") != "pass"]
        ok = not failed
        report = {
            "probe": "m5-file-capabilities",
            "task": "m5-application-shell/1.3",
            "platform": "macos",
            "os_version": platform.mac_ver()[0],
            "swift_version": swift_version(),
            "started_at": started_at,
            "fixture": {
                "temp_root": str(temp_root),
                "trash_root": str(trash_root),
                "cross_volume_mount": str(mount) if mount is not None else None,
            },
            "case_insensitive": probe.get("case_insensitive"),
            "checks": checks,
            "summary": {
                "required": len(required),
                "passed": len(required) - len(failed),
                "failed": len(failed),
                "ok": ok,
            },
        }
        write_json(directory / "probe.json", report)
        write_text(directory / "summary.md", summary_text(report))

        for check in checks:
            print(f"[{check['status']}] {check['id']}: {check['detail']}")
        print(f"证据目录: {display_path(directory)}")
        return 0 if ok else 1
    finally:
        if mount is not None:
            detach(mount)
        shutil.rmtree(temp_root, ignore_errors=True)
        shutil.rmtree(trash_root, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
