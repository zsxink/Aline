#!/usr/bin/env python3
"""3.2 同版 Release 库单独链接的无窗口回归；不作为正式呈现证据。"""
import argparse
import struct
import subprocess
import zlib

from check_m6_v05_records import check_build, evidence_file, json_object, require
from evidence_paths import write_json, write_text
from m1_trace_record import sha256
from m6_edit_matrix_engine import compile_engine
from m6_resource_baseline import BINARY, COMMIT, fixture_files
from validation_output import require_validation_path


def fill_png(original, length):
    # 在 IEND 前放置合法的私有辅助块；不修改像素，也不靠任意尾随字节冒充可解码输入。
    require(original[-8:-4] == b"IEND" and len(original) + 12 < length, "PNG 基线不符")
    payload = bytes(length - len(original) - 12)
    checksum = zlib.crc32(payload, zlib.crc32(b"alNe"))
    return original[:-12] + struct.pack(">I4s", len(payload), b"alNe") + payload + struct.pack(">I", checksum) + original[-12:]


def prepare(root, out):
    from PIL import Image
    for name in ("valid-formula", "valid-mermaid", "error-formula", "unknown-formula", "multi-image",
                 "multi-image-corrupt", "multi-image-at-pixel-limit", "multi-image-over-pixel-limit"):
        source, assets = fixture_files(root, name)
        (out / (name + ".md")).write_bytes(source)
        for filename, value in assets.items():
            path = out / filename
            if path.exists():
                require(path.read_bytes() == value, "重复引用的图片冲突")
            else:
                path.write_bytes(value)
    for name, extra in (("at-source", 0), ("over-source", 1)):
        image = fill_png((out / "image-a.png").read_bytes(), 64 * 1024 * 1024 + extra)
        path = out / (name + ".png")
        path.write_bytes(image)
        with Image.open(path) as decoded:
            decoded.load()
            require(decoded.size == (1, 1), "辅助块改变可解码性")
    for name, width, n in (("at-frames", 512, 64), ("over-frames", 512, 65), ("over-decoded", 513, 64)):
        frames = [Image.new("RGB", (width, 512), (i * 3, 128, 128)) for i in range(n)]
        frames[0].save(out / (name + ".gif"), save_all=True, append_images=frames[1:], duration=50, optimize=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", type=int, choices=(19, 21, 24, 27, 28), default=19)
    parser.add_argument("--base", required=True)
    parser.add_argument("--output-dir", required=True)
    args = parser.parse_args()
    base = require_validation_path(args.base)
    output = require_validation_path(args.output_dir)
    version = args.version
    if version in (21, 24, 27, 28):
        from m6_resource_candidate import candidate
        bp, build = candidate(base, version)
    else:
        bp = evidence_file(base, "build/build-identity.json")
        build = json_object(bp)
        check_build(bp.parent, build, {})
        require(build["commit"] == COMMIT and build["binary"] == {"path": "aline", "sha256": BINARY},
                "非 3.1 的登记候选")
    print(check_contract(base / "fixtures", output, build))


def check_contract(fixtures, output, build):
    output.mkdir()
    samples = output / "samples"
    samples.mkdir()
    prepare(fixtures, samples)
    hashes = {f.name: sha256(f) for f in samples.iterdir()}
    write_json(output / "inputs.json", hashes)
    program, receipt = compile_engine(output, build, resource=True)
    write_json(output / "compile.json", receipt)
    result = subprocess.run([program, samples], timeout=30, capture_output=True, text=True)
    write_text(output / "stdout.log", result.stdout)
    write_text(output / "stderr.log", result.stderr)
    require(result.returncode == 0 and {f.name: sha256(f) for f in samples.iterdir()} == hashes,
            "资源或拒绝契约未通过，读取原始 stdout/stderr")
    return result.stdout


if __name__ == "__main__":
    main()
