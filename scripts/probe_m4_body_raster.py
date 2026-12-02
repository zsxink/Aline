#!/usr/bin/env python3
"""生成 V-06 正文图片阶梯，复测锁定 GPUI 的 RGBA/BGRA 开销。"""
import argparse
from pathlib import Path
import random
import subprocess
import tempfile

from PIL import Image

from validation_output import require_validation_path

ROOT = Path(__file__).resolve().parent.parent


def fixtures(directory):
    rng = random.Random(64)
    for size in (1024, 2048, 4096, 8192):
        if size < 8192:
            noise = Image.frombytes("L", (size, size), rng.randbytes(size * size))
            source = noise.convert("RGB")
            formats = ("png", "jpg", "bmp")
        else:
            source = Image.new("RGB", (size, size), "white")
            formats = ("png",)
        for extension in formats:
            path = directory / f"{size}.{extension}"
            source.save(path)
            yield path
    frames = [Image.new("RGB", (512, 512), (frame * 3, 128, 128))
              for frame in range(65)]
    for count in (60, 64, 65):
        path = directory / f"frames-{count}.gif"
        frames[0].save(path, save_all=True, append_images=frames[1:count],
                       duration=50, optimize=False)
        yield path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpui", type=Path, required=True,
                        help="与当前 rustc 匹配的 Release libgpui-*.rlib")
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    evidence = require_validation_path(args.evidence)
    evidence.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="aline-body-raster-") as scratch:
        directory = Path(scratch)
        probe = directory / "probe"
        subprocess.run(
            ["rustc", "--edition", "2024", "-O", "-L", f"dependency={args.gpui.parent}",
             "--extern", f"gpui={args.gpui}", "-o", probe,
             ROOT / "scripts/fixtures/m4-v03/body-raster-boundary.rs"],
            check=True,
        )
        with (evidence / "raster.tsv").open("w", encoding="utf8") as report:
            report.write("name\tencoded\twidth\theight\tframes\tdecoded\tmicroseconds\n")
            report.flush()
            for image in fixtures(directory):
                with (evidence / f"{image.name}.time").open("w", encoding="utf8") as timing:
                    subprocess.run(["/usr/bin/time", "-l", probe, image], check=True,
                                   stdout=report, stderr=timing)


if __name__ == "__main__":
    main()
