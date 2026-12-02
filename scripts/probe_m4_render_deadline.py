#!/usr/bin/env python3
"""M4 4.2 派生预览进程取证。使用 V-03 的 Release 内容探针。"""

import argparse
import json
import os
from pathlib import Path
import selectors
import subprocess
import time

from evidence_paths import write_json
from m4_v03_rules import MATH_ERROR_CASES, MATH_SYNTAX_CASES, MERMAID_DIAGRAM_TYPES
from validation_output import require_validation_path


def render(binary, backend, count, limit, timeout):
    start = time.monotonic()
    deadline = start + timeout
    status = "completed"
    output = bytearray()
    with subprocess.Popen(
        [str(binary), "scale", backend, str(count), "--svg"],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    ) as child, selectors.DefaultSelector() as reader:
        try:
            reader.register(child.stdout, selectors.EVENT_READ)
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not reader.select(remaining):
                    status = "deadline"
                    break
                chunk = os.read(child.stdout.fileno(), min(4096, limit - len(output) + 1))
                if not chunk:
                    break
                output.extend(chunk)
                if len(output) > limit:
                    status = "output-limit"
                    break
            if status == "completed":
                try:
                    if child.wait(timeout=max(0.0, deadline - time.monotonic())) != 0:
                        status = "backend-error"
                except subprocess.TimeoutExpired:
                    status = "deadline"
        finally:
            if child.poll() is None:
                child.kill()
            returncode = child.wait()

    if status == "completed" and (b"<svg" not in output[:256] or not output.rstrip().endswith(b"</svg>")):
        status = "invalid-svg"
    return {
        "status": status,
        "backend": backend,
        "items": count,
        "limit_bytes": limit,
        "deadline_seconds": timeout,
        "received_bytes": len(output),
        "published_bytes": len(output) if status == "completed" else 0,
        "child_returncode": returncode,
        "elapsed_ms": round((time.monotonic() - start) * 1000, 2),
    }


def application_matrix(application, fixture, evidence):
    rows = []

    def run(name, kind, source, expected):
        start = time.monotonic()
        result = subprocess.run(
            [str(application), "--internal-render-asset", kind, "65536", "1048576", "8000000"],
            input=source, capture_output=True, timeout=5,
        )
        svg = result.returncode == 0 and b"<svg" in result.stdout
        rows.append({
            "sample": name, "renderer": kind, "expected_svg": expected,
            "exit": result.returncode, "svg_bytes": len(result.stdout),
            "elapsed_ms": round((time.monotonic() - start) * 1000, 2),
            "passed": svg == expected and (expected or not result.stdout) and not result.stderr,
        })

    for name, source, expected in MATH_SYNTAX_CASES:
        run(name, "formula", source.encode(), expected)
    for name, source in MATH_ERROR_CASES:
        run(name, "formula", source.encode(), False)
    for name in MERMAID_DIAGRAM_TYPES:
        source = subprocess.check_output([str(fixture), "sample", name], timeout=2)
        for kind in ("mermaid-light", "mermaid-dark"):
            run(name, kind, source, True)
    write_json(evidence / "matrix.json", rows)
    passed = sum(row["passed"] for row in rows)
    print(f"应用渲染矩阵：{passed}/{len(rows)}")
    return 0 if passed == len(rows) else 1


def application_stress(application, evidence):
    """重跑生产默认预算的规模样本；边界测量只记录首轮及热启动结果。"""
    def diagram(size):
        return ("flowchart TD\n" + "".join(
            f"A{node}[节点{node}] --> A{node + 1}\n" for node in range(size)
        )).encode()

    def formula(size):
        return (r"\frac{1}{2}" * size).encode()

    cases = [
        ("mermaid-8", "mermaid-light", diagram(8), 0),
        ("mermaid-128", "mermaid-dark", diagram(128), 0),
        ("mermaid-512", "mermaid-light", diagram(512), 6),
        ("mermaid-2048", "mermaid-light", diagram(2048), "deadline"),
        ("formula-128", "formula", formula(128), 0),
        ("formula-512", "formula", formula(512), 0),
        ("formula-6400", "formula", formula(6400), 3),
    ]
    rows = []
    for sample, renderer, source, expected in cases:
        for iteration in range(3):
            start = time.monotonic()
            try:
                result = subprocess.run(
                    [str(application), "--internal-render-asset", renderer, "65536", "1048576", "8000000"],
                    input=source, capture_output=True, timeout=2,
                )
                status, output, diagnostic = result.returncode, result.stdout, result.stderr
            except subprocess.TimeoutExpired as error:
                status, output, diagnostic = "deadline", error.stdout or b"", error.stderr or b""
            passed = status == expected and not diagnostic and (
                b"<svg" in output if expected == 0 else not output
            )
            rows.append({
                "sample": sample, "iteration": iteration + 1, "input_bytes": len(source),
                "svg_bytes": len(output), "expected": expected, "status": status,
                "elapsed_ms": round((time.monotonic() - start) * 1000, 2), "passed": passed,
            })
            if iteration == 0 and expected == 0 and passed:
                (evidence / f"{sample}.svg").write_bytes(output)
    write_json(evidence / "stress.json", rows)
    passed = sum(row["passed"] for row in rows)
    print(f"应用默认限额规模复测：{passed}/{len(rows)}")
    return 0 if passed == len(rows) else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--application", type=Path)
    parser.add_argument("--application-stress", action="store_true",
                        help="与 --application 配合重跑 21 项生产限额规模样本")
    args = parser.parse_args()
    evidence = args.evidence.resolve()
    require_validation_path(evidence)
    evidence.mkdir(parents=True, exist_ok=True)
    if args.application_stress:
        if args.application is None:
            parser.error("--application-stress 需要 --application")
        return application_stress(args.application, evidence)
    if args.application:
        return application_matrix(args.application, args.binary, evidence)

    results = []
    sample = "flowchart TD\n  a[开始] --> b[结束]\n".encode()
    for source, limit, expected in (
        (sample, len(sample), 0),
        (sample, len(sample) - 1, 3),
        (b"\xff", 1, 4),
    ):
        child = subprocess.run(
            [str(args.binary), "render-stdin", "mermaid", str(limit)],
            input=source, capture_output=True, timeout=5,
        )
        results.append({
            "backend": "mermaid",
            "expected": expected,
            "status": child.returncode,
            "source_bytes": len(source),
            "limit_bytes": limit,
            "published_bytes": len(child.stdout),
            "passed": child.returncode == expected and (
                b"<svg" in child.stdout[:256] if expected == 0 else not child.stdout
            ),
        })
    for backend in ("math", "mermaid"):
        output = subprocess.check_output(
            [str(args.binary), "scale", backend, "8"], timeout=5, text=True
        )
        size = json.loads(output)["svg_bytes"]
        for limit, expected in ((size, "completed"), (size - 1, "output-limit")):
            result = render(args.binary, backend, 8, limit, 5)
            results.append({**result, "expected": expected, "passed": (
                result["status"] == expected
                and result["published_bytes"] == (size if expected == "completed" else 0)
                and result["received_bytes"] <= limit + 1
            )})

    result = render(args.binary, "mermaid", 1024, 1024 * 1024, 0.1)
    results.append({**result, "expected": "deadline", "passed": (
        result["status"] == "deadline"
        and result["child_returncode"] < 0
        and result["published_bytes"] == 0
    )})
    passed = all(row["passed"] for row in results)
    write_json(evidence / "summary.json", {"passed": passed, "results": results})
    for row in results:
        print(row["backend"], row["expected"], row["status"], row.get("elapsed_ms", ""))
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
