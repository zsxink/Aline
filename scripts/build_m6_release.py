#!/usr/bin/env python3
"""构建并登记 M6 校验器接受的锁定 Release 二进制身份。

工具只做构建与身份记录：要求工作树干净、构建前后源码清单一致、只接受
唯一真实 Release 可执行工件，随后按 ``check_m6_v05_records.check_build``
的字段复制二进制、锁、源码清单、构建命令与 Cargo 工件 JSON，并立即回读。
证据目录必须位于仓库 ``logs/validation`` 内。
"""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys

from check_m6_v05_records import check_build
from evidence_paths import display_path, write_json, write_text
from validation_output import output_directory

ROOT = Path(__file__).resolve().parent.parent


def now():
    return dt.datetime.now(dt.timezone.utc).isoformat()


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def source_identity():
    """与 M1 采样器相同的源码清单：已跟踪及非忽略的新文件。"""
    paths = subprocess.check_output(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard"],
        cwd=ROOT, text=True,
    ).splitlines()
    manifest = {}
    for name in sorted(set(paths)):
        path = ROOT / name
        if path.is_file() and not path.is_symlink():
            manifest[name] = sha256(path)
    encoded = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()
    return {
        "commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
        "manifest_sha256": hashlib.sha256(encoded).hexdigest(),
        "files": manifest,
    }


def select_artifact(stdout, binary_name="aline"):
    """从 cargo 的 JSON 诊断中选择唯一 Release 可执行工件。"""
    artifacts = []
    for line in stdout.splitlines():
        if not line.startswith("{"):
            continue
        row = json.loads(line)
        target = row.get("target") or {}
        if (row.get("reason") == "compiler-artifact"
                and target.get("name") == binary_name
                and row.get("executable")
                and (row.get("profile") or {}).get("debug_assertions") is False):
            artifacts.append(row)
    if len(artifacts) != 1:
        raise ValueError("缺少唯一真实 Release 可执行工件：%d" % len(artifacts))
    return artifacts[0]


def build(output, offline=True):
    status = subprocess.check_output(
        ["git", "status", "--porcelain=v1", "--untracked-files=all"], cwd=ROOT, text=True
    )
    if status.strip():
        raise ValueError("构建前工作树不干净，拒绝登记不唯一的源码身份")
    before = source_identity()
    write_json(output / "source-identity.json", before)
    write_json(output / "source-identity-after.json", before)
    argv = ["cargo", "build", "-p", "aline", "--release", "--locked"]
    if offline:
        argv.append("--offline")
    argv.append("--message-format=json-render-diagnostics")
    started = now()
    result = subprocess.run(argv, cwd=ROOT, capture_output=True, text=True, check=False)
    write_text(output / "build.stdout", result.stdout)
    write_text(output / "build.stderr", result.stderr)
    write_json(output / "build.command.json", {
        "argv": argv, "cwd": str(ROOT), "started_utc": started,
        "finished_utc": now(), "exit_code": result.returncode,
    })
    if result.returncode:
        raise ValueError("Release 构建失败，见 build.stderr")
    after = source_identity()
    write_json(output / "source-identity-after.json", after)
    if before != after:
        raise ValueError("构建期间源码身份变化，拒绝把新源码与旧二进制混合登记")
    artifact = select_artifact(result.stdout)
    app = Path(artifact["executable"]).resolve()
    app.relative_to(ROOT)
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise ValueError("本轮只登记 macOS arm64")
    arch = subprocess.run(["lipo", "-archs", str(app)], capture_output=True, text=True, check=False)
    write_json(output / "binary-architecture.json", {
        "argv": ["lipo", "-archs", "<binary>"], "exit_code": arch.returncode,
        "stdout": arch.stdout.strip(), "stderr": arch.stderr.strip(),
    })
    if arch.returncode != 0 or arch.stdout.strip() != "arm64":
        raise ValueError("原生工件不是本轮要求的 macOS arm64 单架构")
    binary = output / "aline"
    shutil.copy2(app, binary)
    shutil.copy2(ROOT / "Cargo.lock", output / "Cargo.lock")
    write_json(output / "aline-artifact.json", artifact)
    rustc = subprocess.check_output(["rustc", "--version"], cwd=ROOT, text=True).strip()
    host = None
    for line in subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True).splitlines():
        if line.startswith("host: "):
            host = line.split(": ", 1)[1]
    if host is None:
        raise ValueError("rustc -vV 缺少 host")
    identity = {
        "commit": before["commit"],
        "source_manifest_sha256": before["manifest_sha256"],
        "profile": "release",
        "target": host,
        "toolchain": rustc,
        "features": artifact.get("features") or [],
        "binary": {"path": "aline", "sha256": sha256(binary)},
        "lockfile": {"path": "Cargo.lock", "sha256": sha256(output / "Cargo.lock")},
        "source_manifest": {"path": "source-identity.json",
                            "sha256": sha256(output / "source-identity.json")},
        "command": {"path": "build.command.json",
                    "sha256": sha256(output / "build.command.json")},
        "artifact": {"path": "aline-artifact.json",
                     "sha256": sha256(output / "aline-artifact.json")},
    }
    write_json(output / "build-identity.json", identity)
    check_build(output, identity, {})
    write_json(output / "build-check.json", {"schema": "aline-m6-build-check/v1",
                                             "passed": True, "binary_sha256": identity["binary"]["sha256"]})
    print(display_path(output / "build-identity.json"))
    return identity


def self_test(output):
    """验证工件筛选的正反例；不执行真实构建。"""
    def line(name, debug_assertions, reason="compiler-artifact"):
        return json.dumps({"reason": reason,
                           "target": {"name": name},
                           "profile": {"debug_assertions": debug_assertions},
                           "executable": "/tmp/aline" if name == "aline" else None,
                           "features": []})
    good = line("aline", False)
    checks = []
    checks.append(("接受唯一Release工件", select_artifact(good)["target"]["name"] == "aline"))
    for name, payload, label in (
        ("拒绝debug工件", line("aline", True), "debug"),
        ("拒绝非工件行", "warning: something", "raw"),
        ("拒绝非aline目标", line("other", False), "other"),
    ):
        try:
            if label == "raw":
                select_artifact(payload)
            else:
                select_artifact(payload)
            checks.append((name, False))
        except ValueError:
            checks.append((name, True))
    try:
        select_artifact(good + "\n" + good)
        checks.append(("拒绝重复工件", False))
    except ValueError:
        checks.append(("拒绝重复工件", True))
    payload = {"schema": "aline-m6-build-self-test/v1",
               "checks": [{"name": name, "passed": passed} for name, passed in checks]}
    write_json(output / "self-test.json", payload)
    if not all(passed for _, passed in checks):
        raise SystemExit("build_m6_release self-test failed")
    print("build_m6_release self-test passed: %d" % len(checks))
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path)
    parser.add_argument("--online", action="store_true", help="允许 cargo 访问网络")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        target = output_directory("m6-build", args.output_dir)
        return self_test(target)
    if args.output_dir is None:
        parser.error("需要 --output-dir")
    target = output_directory("m6-build", args.output_dir)
    try:
        build(target, offline=not args.online)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print("build_m6_release: " + str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
