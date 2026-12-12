#!/usr/bin/env python3
"""对固定的 3.1 夹具做真实无窗口行为检查；绝不接入原生计时分母。"""
from __future__ import annotations

import argparse
from pathlib import Path
import subprocess
import sys

from build_m6_release import source_identity
from check_m6_v05_records import check_build, json_object, require
from evidence_paths import write_json
from m1_trace_record import sha256
from m6_edit_matrix_plan import fixtures, MANIFEST_SHA256
from validation_output import ROOT, require_validation_path


def current_build(path):
    build = json_object(path)
    check_build(path.parent, build, {})
    require(build["target"] == "aarch64-apple-darwin" and build["binary"]["path"] == "aline",
            "需要锁定的 macOS arm64 Release")
    source = source_identity()
    require(source["commit"] == build["commit"] and source["manifest_sha256"] == build["source_manifest_sha256"],
            "当前源码与锁定构建不符")
    return build


def compile_engine(output, build, *, resource=False):
    deps = ROOT / "target/release/deps"
    src = ROOT / "scripts" / ("m6_resource_contract.rs" if resource else "m6_edit_matrix_engine.rs")
    exe = output / "engine"
    require(subprocess.check_output(["rustc", "--version"], text=True).strip() == build["toolchain"],
            "工具链变化")
    require(sha256(ROOT / "target/release/aline") == build["binary"]["sha256"], "Release 目录与登记构建不符")
    command = ["rustc", "--edition=2024", "-C", "opt-level=2", "-L", f"dependency={deps}"]
    libraries = {}
    libs = ("aline_buffer", "aline_markdown", "aline_ui", "aline_source")
    for name in libs + (("aline_plugin",) if resource else ()):
        choices = list(deps.glob(f"lib{name}-*.rlib"))
        require(len(choices) == 1, f"{name} Release 工件缺失或不唯一")
        lib = choices[0]
        command.extend(["--extern", f"{name}={lib}"])
        libraries[lib.name] = sha256(lib)
    for native in sorted((ROOT / "target/release/build").glob("*/out")):
        command.extend(["-L", f"native={native}"])
    command.extend([str(src), "-o", str(exe)])
    subprocess.run(command, check=True, cwd=ROOT, timeout=120)
    require(all(sha256(deps / lib) == digest for lib, digest in libraries.items()), "编译时依赖改变")
    return exe, {"argv": command, "libraries": libraries, "sha256": sha256(exe), "source": sha256(src)}


def execute(args):
    paths, _ = fixtures(require_validation_path(args.fixtures))
    build_path = require_validation_path(args.build)
    build = current_build(build_path)
    output = require_validation_path(args.output_dir)
    output.mkdir(parents=True, exist_ok=False)
    exe, compiler = compile_engine(output, build)
    rows = []
    for name, original in paths.items():
        # 使用 .md 而非 .bin；确认非法 UTF-8 进入解码器而非被扩展名预先拒绝。
        path = output / (name + ".md")
        path.write_bytes(original.read_bytes())
        digest = sha256(original)
        result = subprocess.run([str(exe), name, str(path), str(paths["m1-performance-32KiB"])],
                                capture_output=True, text=True, timeout=45, cwd=ROOT)
        require(digest == sha256(original) == sha256(path), "副本或原夹具发生改变")
        rows.append({"sample": name, "fixture_sha256": digest, "exit_code": result.returncode,
                     "stdout": result.stdout, "stderr": result.stderr})
    fixtures(require_validation_path(args.fixtures))
    require(sha256(exe) == compiler["sha256"] and current_build(build_path) == build, "执行期间构建变化")
    write_json(output / "summary.json", {"schema": "aline-m6-edit-engine/v1", "headless": True,
               "measurement": False, "compiler": compiler, "fixture_manifest_sha256": MANIFEST_SHA256,
               "build_sha256": sha256(build_path), "rows": rows})
    require(all(row["exit_code"] == 0 for row in rows), "无窗口行为失败，见 summary.json")
    return f"{len(rows)} 个无窗口行为对照通过，原生样本数不变"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("--fixtures", "--build", "--output-dir"):
        parser.add_argument(flag, type=Path, required=True)
    try:
        print(execute(parser.parse_args()))
    except (ValueError, KeyError, OSError, TypeError, subprocess.SubprocessError) as error:
        parser.exit(1, f"m6-edit-engine: {error}\n")


if __name__ == "__main__":
    sys.exit(main())
