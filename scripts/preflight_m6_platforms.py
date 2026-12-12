#!/usr/bin/env python3
"""3.3 离线目标预检：不启动应用、不安装工具，不产生任何原生样本。"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess

from build_m6_release import source_identity, sha256
from evidence_paths import write_json
from validation_output import ROOT, require_validation_path

TARGETS = ("aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-pc-windows-msvc",
           "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu")
EXTRA = "x86_64-pc-windows-gnu"  # 仅对照，绝不代替 MSVC 目标。


def run(out, label, argv):
    result = subprocess.run(argv, cwd=ROOT, text=True, capture_output=True, timeout=900, check=False)
    record = out / (label + ".json")
    write_json(record, {"argv": argv, "exit": result.returncode, "stdout": result.stdout, "stderr": result.stderr})
    print(label, result.returncode, flush=True)
    return result, {"exit": result.returncode, "record": record.name, "sha256": sha256(record)}


def main(args):
    out = require_validation_path(args.output_dir)
    out.mkdir(parents=True, exist_ok=False)
    if not os.environ.get("CARGO_HOME") or not Path(os.environ["CARGO_HOME"]).is_absolute():
        raise ValueError("请指定绝对路径的隔离 CARGO_HOME")
    source = source_identity()
    cache = ROOT / "target" / "m6-platform-preflight"
    if cache.parent.is_symlink() or cache.is_symlink():
        raise ValueError("不允许构建缓存指向其他目录")
    os.environ.update(CARGO_NET_OFFLINE="true", RUSTUP_AUTO_INSTALL="0", CARGO_TARGET_DIR=str(cache))
    tools = {}
    for name, argv in (("toolchain", ["rustc", "-vV"]), ("cargo", ["cargo", "-V"]),
                       ("targets", ["rustup", "target", "list", "--installed"])):
        result, tools[name] = run(out, name, argv)
        result.check_returncode()
    installed = set(result.stdout.splitlines())
    failed = []
    rows = {}
    for target in (*TARGETS, EXTRA):
        if target == EXTRA and target not in installed:
            continue
        flags = ["--locked", "--offline", "-p", "aline", "--target", target]
        row = {"std_installed": target in installed, "registered": target in TARGETS, "native_samples": 0}
        tree, row["tree"] = run(out, target + "-tree", ["cargo", "tree", *flags, "--prefix", "none"])
        if tree.returncode == 0:
            row["gpui"] = sorted({line.split()[0] for line in tree.stdout.splitlines() if line.startswith("gpui")})
        if args.check and target in installed and target != TARGETS[0] and not tree.returncode:
            _, row["check"] = run(out, target + "-check", ["cargo", "check", *flags, "--release", "-j", "3"])
        if tree.returncode or ("check" in row and row["check"]["exit"]):
            failed.append(target)
        rows[target] = row
        write_json(out / "summary.json", {
            "schema": "aline-m6-platform-preflight/v1", "source": source["commit"],
            "source_sha256": source["manifest_sha256"], "lock_sha256": sha256(ROOT / "Cargo.lock"),
            "driver_sha256": sha256(Path(__file__)), "tools": tools, "targets": rows,
            "native_matrix_complete": False, "release_accepted": False})
    if source_identity() != source:
        raise ValueError("预检期间工作树发生变化")
    if failed:
        raise SystemExit("预检遇到失败：" + ", ".join(failed))
    print("仅采集预检事实；未安装目标仅检查依赖树。未链接、未运行或验收。")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True)
    parser.add_argument("--check", action="store_true", help="另对已安装的非 ARM Mac 目标执行 cargo check")
    main(parser.parse_args())
