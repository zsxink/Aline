#!/usr/bin/env python3
"""在 3.1 的同一原生可执行文件回归公式/图表 worker 协议。不是 UI、排队或超时证据。"""
import argparse
import os
import subprocess
import time
from xml.etree import ElementTree

from check_m6_v05_records import check_build, evidence_file, json_object, require
from evidence_paths import write_json
from m1_trace_record import sha256
from m6_resource_baseline import BINARY, COMMIT, digest
from validation_output import require_validation_path

SOURCE = 65536
SVG = 1048576
PIXELS = 8000000
FIXTURES = (
    ("formula", br"\frac{1}{2}", br"\AlineUnknownCommand{x}"),
    ("mermaid-light", "flowchart TD\n  A[开始] --> B[结束]".encode(), b"flowchart TD\n  A -->"),
)


def one(binary, output, kind, name, body, expected, limit=SVG, *, identity=BINARY):
    command = [binary, "--internal-render-asset", kind, str(SOURCE), str(limit), str(PIXELS)]
    require(sha256(binary) == identity, "原生二进制变化")
    started = time.monotonic_ns()
    env = {k: v for k, v in os.environ.items() if not k.startswith("ALINE_")}
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, env=env) as worker:
        try:
            result, error = worker.communicate(input=body, timeout=3)
        except subprocess.TimeoutExpired:
            worker.kill()
            worker.communicate()
            raise
        elapsed = time.monotonic_ns() - started
        code = worker.returncode
    prefix = f"{kind}-{name}"
    record = {"case": prefix, "worker_pid": worker.pid, "exit_code": code, "expected": expected,
              "wait_ns": elapsed, "source_bytes": len(body), "source_sha256": digest(body),
              "source_budget": SOURCE, "svg_budget": limit, "pixel_budget": PIXELS,
              "result_bytes": len(result), "result_sha256": digest(result), "stderr_bytes": len(error)}
    write_json(output / (prefix + ".json"), record)
    if result:
        (output / (prefix + ".svg")).write_bytes(result)
    require(code == expected and bool(result) == (expected == 0), "渲染结果或拒绝码不符合独立预期")
    if result:
        require(len(result) <= limit and ElementTree.fromstring(result).tag == "{http://www.w3.org/2000/svg}svg",
                "渲染输出不是有效 SVG")
    return result


def run(base, output, *, version=19):
    if version in (21, 24, 27, 28):
        from m6_resource_candidate import candidate
        bp, build = candidate(base, version)
    else:
        bp = evidence_file(base, "build/build-identity.json")
        build = json_object(bp)
        check_build(bp.parent, build, {})
        require(build["commit"] == COMMIT and build["binary"] == {"path": "aline", "sha256": BINARY},
                "非 3.1 的登记候选")
    check_worker(bp, build, output)


def check_worker(bp, build, output):
    output.mkdir()
    binary = evidence_file(bp.parent, "aline")
    def check(*args):
        return one(binary, *args, identity=build["binary"]["sha256"])
    for kind, valid, invalid in FIXTURES:
        # 空格只用于测 worker 原始管道字节边界；窗口会 trim，不把它当正文上限。
        svg = check(output, kind, "ok", valid, 0)
        equal = check(output, kind, "at-source", valid.ljust(SOURCE), 0)
        require(equal == svg, "尾空格改变生成资产")
        check(output, kind, "over-source", valid.ljust(SOURCE + 1), 3)
        check(output, kind, "invalid-utf8", b"\xff", 4)
        check(output, kind, "error", invalid, 5)
        # 预算同时限制净化前后字节。先在固定候选/夹具单独二分，再用新进程复验。
        boundary = {"formula": 1017, "mermaid-light": 5478}[kind]
        equal = check(output, kind, "at-svg", valid, 0, boundary)
        require(equal == svg, "相等预算未得到完整输出")
        check(output, kind, "over-svg", valid, 6, boundary - 1)
    check(output, "formula", "unclosed", br"\frac{1}{", 5)
    write_json(output / "result.json", {"sha256": build["binary"]["sha256"], "commit": build["commit"], "checks": 15,
                                        "window_measured": False, "limits_frozen": False})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", type=int, choices=(19, 21, 24, 27, 28), default=19)
    parser.add_argument("--base", required=True)
    parser.add_argument("--output-dir", required=True)
    args = parser.parse_args()
    run(require_validation_path(args.base), require_validation_path(args.output_dir), version=args.version)
