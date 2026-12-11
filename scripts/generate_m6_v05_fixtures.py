#!/usr/bin/env python3
"""生成 M6 V-05 补充样本及采集器可读场景清单。

大文件只写入 logs/validation 下的本地证据目录。M1 体量/结构样本继续由
scripts/generate_m1_fixtures.py 产生；本脚本补充日常文档、编辑和资源场景。
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import struct
import zlib
from pathlib import Path

from evidence_paths import write_json
from generate_m1_fixtures import SEED
from sample_m1_performance import fixtures as generate_m1_performance_fixtures
from validation_output import require_validation_path


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def fixed_utf8(pattern: str, size: int) -> bytes:
    encoded = pattern.encode("utf-8")
    data = (encoded * (size // len(encoded) + 1))[:size]
    while True:
        try:
            data.decode("utf-8")
            return data + b" " * (size - len(data))
        except UnicodeDecodeError:
            data = data[:-1]


def write_sample(output: Path, name: str, data: bytes, purpose: str) -> dict[str, object]:
    path = output / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return {
        "path": path.relative_to(output.parent).as_posix(),
        "size_bytes": len(data),
        "sha256": digest(data),
        "purpose": purpose,
    }


def png_chunk(name: bytes, content: bytes) -> bytes:
    payload = name + content
    checksum = zlib.crc32(payload) & 0xFFFFFFFF
    return struct.pack(">I", len(content)) + payload + struct.pack(">I", checksum)


def solid_png(width: int, height: int) -> bytes:
    signature = b"\x89PNG\r\n\x1a\n"
    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    scanline = b"\x00" + b"\xff\x00\x00\xff" * width
    compressor = zlib.compressobj()
    pixels = b"".join(compressor.compress(scanline) for _ in range(height))
    pixels += compressor.flush()
    return (
        signature
        + png_chunk(b"IHDR", header)
        + png_chunk(b"IDAT", pixels)
        + png_chunk(b"IEND", b"")
    )


def scenarios(m1_manifest_path: Path, output: Path) -> dict[str, object]:
    m1_manifest_path = require_validation_path(m1_manifest_path)
    output = require_validation_path(output)
    if (m1_manifest_path != output.parent / "fixtures-generated" / "expected.json"
            or output == m1_manifest_path.parent):
        raise ValueError("M1 与 M6 夹具须使用同一证据根下的独立子目录")
    m1_manifest = json.loads(m1_manifest_path.read_text(encoding="utf-8"))
    samples = {}
    for item in m1_manifest:
        name = item["name"]
        if not re.fullmatch(r"[A-Za-z0-9-]+", name) or name in samples:
            raise ValueError("M1 夹具名称无效或重复")
        relative = f"fixtures-generated/{name}.md"
        path = output.parent / relative
        if path.resolve() != path:
            raise ValueError("M1 夹具路径含符号链接")
        data = path.read_bytes()
        if len(data) != item["size_bytes"] or digest(data) != item["sha256"]:
            raise ValueError(f"M1 夹具字节数或 SHA-256 不匹配：{name}")
        samples[name] = {
            "path": relative,
            "size_bytes": len(data),
            "sha256": item["sha256"],
            "purpose": "M1 尺寸或结构夹具；同哈希别名只计为一个内容样本",
        }
    output.mkdir(exist_ok=False)
    m1_performance = generate_m1_performance_fixtures(output / "m1-performance-fixtures")
    for condition, item in m1_performance.items():
        sample_name = "5MiB-chinese" if condition == ">4MiB" else condition
        samples[f"m1-performance-{sample_name}"] = {
            "path": f"{output.name}/m1-performance-fixtures/{Path(item['path']).name}",
            "size_bytes": item["bytes"],
            "sha256": item["sha256"],
            "purpose": "M1 Release 实测输入复用；场景按内容哈希去重",
        }

    ordinary = "常规文档段落 alpha beta gamma。\n\n"
    sizes = {
        "ordinary-1MiB": 1024 * 1024,
        "ordinary-1MiB-plus-one": 1024 * 1024 + 1,
        "ordinary-4MiB-plus-one": 4 * 1024 * 1024 + 1,
    }
    for name, size in sizes.items():
        header = "## ALINE_V05_START\n\n".encode("utf-8")
        footer = "\n\nALINE_V05_END\n".encode("utf-8")
        samples[name] = write_sample(
            output,
            f"{name}.md",
            header + fixed_utf8(ordinary, size - len(header) - len(footer)) + footer,
            "常规多块有效 UTF-8 文档，精确体量边界由 size_bytes 校验",
        )

    cjk_edit = (
        "# 中文编辑与映射\n\n"
        "组合符 e\u0301、emoji 👩‍💻、实体 &amp; 与转义 \\* 保持不变。\n\n"
        "ALINE_EDIT_TARGET：原文。\n\nALINE_CJK_END。\n"
    ).encode("utf-8")
    samples["unicode-edit"] = write_sample(
        output, "unicode-edit.md", cjk_edit,
        "已知编辑锚点；将锚点后的原文替换为新文，其余字节保持不变",
    )
    samples["valid-magic-pdf"] = write_sample(
        output, "valid-magic-pdf.md", "%PDF-1.7\n\n有效 UTF-8 Markdown 正文。\n".encode(),
        "有效 UTF-8 Markdown 以 %PDF 开头，按 Markdown 打开",
    )
    samples["valid-magic-zip"] = write_sample(
        output, "valid-magic-zip.md", b"PK\x03\x04\n\n" + "有效 UTF-8 Markdown 正文。\n".encode(),
        "有效 UTF-8 Markdown 以 PK 开头，按 Markdown 打开",
    )
    samples["invalid-utf8"] = write_sample(
        output, "invalid-utf8.bin", b"# invalid UTF-8\n\xff\xfe\x80",
        "非法 UTF-8；打开拒绝时既有活动文档与版本保持不变",
    )
    samples["error-formula"] = write_sample(
        output, "error-formula.md", "# 公式错误\n\n$$\n".encode() + b"\\frac{1}{\n$$\n",
        "未闭合分母的错误公式；记录诊断并核对源码保真",
    )
    samples["valid-formula"] = write_sample(
        output, "valid-formula.md", "# 公式\n\n$$\n\\frac{1}{2}\n$$\n".encode(),
        "有效分式；使用 M4 已确认的生产公式入口",
    )
    samples["error-mermaid"] = write_sample(
        output, "error-mermaid.md", "# 图表错误\n\n```mermaid\nflowchart TD\n  A -->\n```\n".encode(),
        "不完整 Mermaid 连线；记录诊断并核对源码保真",
    )
    samples["valid-mermaid"] = write_sample(
        output, "valid-mermaid.md", "# 图表\n\n```mermaid\nflowchart TD\n  A[开始] --> B[结束]\n```\n".encode(),
        "有效中文 Mermaid 图；使用 M4 已确认的生产图表入口",
    )

    image = solid_png(1, 1)
    multi_image = (
        "# 多图资源\n\nALINE_IMAGE_EDIT\n\n"
        "![一](resources/image-a.png)\n\n"
        "![二](resources/image-b.png)\n\n"
        "![三](resources/image-c.png)\n"
    ).encode()
    samples["multi-image"] = write_sample(
        output, "multi-image.md", multi_image, "同屏独立正文图片",
    )
    for filename in ("image-a.png", "image-b.png", "image-c.png"):
        samples[filename] = write_sample(
            output, f"resources/{filename}", image, "确定性且可解码的 1×1 RGBA PNG",
        )
    for variant, filename, data, expectation in (
        ("corrupt", "image-corrupt.png", image[:16], "截断 PNG，预期解码失败"),
        ("at-pixel-limit", "image-at-limit.png", solid_png(4096, 4096),
         "16,777,216 像素，预期可解码"),
        ("over-pixel-limit", "image-over-limit.png", solid_png(4097, 4096),
         "16,781,312 像素，预期在解码前被限制"),
    ):
        samples[filename] = write_sample(output, f"resources/{filename}", data, expectation)
        sample = f"multi-image-{variant}"
        markdown = multi_image.replace(b"image-a.png", filename.encode())
        samples[sample] = write_sample(output, f"{sample}.md", markdown, expectation)
    for case, heading in (
        ("valid-formula", "# 公式"),
        ("error-formula", "# 公式错误"),
        ("valid-mermaid", "# 图表"),
        ("error-mermaid", "# 图表错误"),
    ):
        path = output / f"{case}.md"
        marker = f"{heading}\n\nALINE_ASSET_EDIT\n\n".encode()
        data = path.read_bytes().replace(f"{heading}\n\n".encode(), marker, 1)
        samples[case] = write_sample(output, path.name, data, samples[case]["purpose"])

    cold_hot = ["cold", "hot"]
    cases = [
        {
            "id": "daily-edit-32k-cold-hot",
            "sample": "m1-performance-32KiB",
            "mode": "visual",
            "temperature": cold_hot,
            "operations": ["open", "在源字节偏移 12 插入 X", "提交块", "查找 Section 并定位第一个命中", "切源码再切正文"],
            "expected": "仅首个常规段落插入 1 字节 X；查找命中和两个视图定位一致",
        },
        {
            "id": "daily-edit-128k-cold-hot",
            "sample": "m1-performance-128KiB",
            "mode": "visual",
            "temperature": cold_hot,
            "operations": ["open", "在源字节偏移 12 插入 X", "提交块", "查找 Section 并定位第一个命中", "切源码再切正文"],
            "expected": "仅登记位置插入 1 字节 X；源码及 revision 与独立预期相符",
        },
        {
            "id": "large-document-1m-cold-hot",
            "sample": "ordinary-1MiB",
            "mode": "visual-and-source",
            "temperature": cold_hot,
            "operations": ["open", "滚动到文末 ALINE_V05_END", "修改正文段落", "提交旧派生结果后继续输入", "滚回文首"],
            "expected": "两端锚点仍可见，编辑版本保留，旧派生结果不覆盖新输入",
        },
        {
            "id": "large-document-5m-chinese-source",
            "sample": "m1-performance-5MiB-chinese",
            "mode": "default-source",
            "temperature": ["cold"],
            "operations": ["打开", "在源码视图输入并滚动到末尾"],
            "expected": "有效中文文档可打开；源码编辑保留，默认显示大文档原因提示",
        },
        {
            "id": "structural-pressure-m1-profiles",
            "sample": [
                "complexity-many-short-blocks",
                "complexity-single-giant-paragraph",
                "complexity-long-line",
                "complexity-giant-table",
                "complexity-dense-entities",
            ],
            "mode": "visual-and-source",
            "temperature": ["cold"],
            "operations": ["逐个打开", "检查首尾内容", "滚动", "切换视图"],
            "expected": "按解析/布局契约逐样本记录正常呈现或明确拒绝；拒绝时核对原活动文档、源码和版本",
        },
        {
            "id": "dense-entities-5m-mapping-budget",
            "sample": "size-5MiB-dense-entities",
            "mode": "open",
            "temperature": ["cold"],
            "operations": ["在已有文档活动时打开", "读取拒绝或回退诊断"],
            "expected": "密集实体映射预算路径按当前产品行为记录；拒绝不得替换既有活动文档",
        },
        {
            "id": "source-threshold-default-equal",
            "sample": "m1-performance-4MiB",
            "mode": "default-visual-then-source",
            "temperature": ["cold"],
            "operations": ["打开", "切源码", "在源字节偏移 12 插入单字节 X"],
            "expected": "恰好默认 4 MiB 沿用常规默认正文模式；源码编辑仅插入 X",
        },
        {
            "id": "source-threshold-default-plus-one",
            "sample": "ordinary-4MiB-plus-one",
            "mode": "default-source",
            "temperature": ["cold"],
            "operations": ["打开", "插入单字节 X"],
            "expected": "超过默认阈值 1 字节时默认源码模式并显示原因；编辑内容保留",
        },
        {
            "id": "source-threshold-configured-equal",
            "sample": "ordinary-1MiB",
            "mode": "custom-threshold-equal",
            "temperature": ["cold"],
            "operations": ["设置合法阈值为 1 MiB", "关闭并重开文档"],
            "expected": "恰好配置阈值时仍沿用常规默认正文模式",
        },
        {
            "id": "source-threshold-configured-plus-one",
            "sample": "ordinary-1MiB-plus-one",
            "mode": "custom-threshold-plus-one",
            "temperature": ["cold"],
            "operations": ["设置合法阈值为 1 MiB", "打开 1 MiB + 1 字节夹具"],
            "expected": "超过配置阈值 1 字节时默认源码模式并显示原因",
        },
        {
            "id": "cjk-edit-and-mapping",
            "sample": "unicode-edit",
            "mode": "visual-and-source",
            "temperature": cold_hot,
            "operations": ["将 ALINE_EDIT_TARGET 后的原文替换为新文", "提交", "查找 ALINE_CJK_END", "切换视图"],
            "expected": "仅原文替换为新文；组合符、emoji ZWJ、实体和转义完整保留",
        },
        {
            "id": "multi-image-input-while-loading",
            "sample": "multi-image",
            "mode": "visual",
            "temperature": cold_hot,
            "operations": ["打开文档", "资源在途时在 ALINE_IMAGE_EDIT 锚点插入字节串 IN", "资源空闲时重复同一操作", "滚动并等待完成"],
            "expected": "忙/闲两次从基线独立开始；每次仅预期插入 ASCII IN，源码版本和磁盘字节分别核对",
        },
        {
            "id": "multi-image-error-and-late-result",
            "sample": ["multi-image-corrupt", "multi-image-at-pixel-limit", "multi-image-over-pixel-limit"],
            "mode": "visual",
            "temperature": ["cold"],
            "operations": ["分别打开坏图、像素上限和超限文档", "上限图在途时修改编辑锚点", "切换文档并关闭原文档", "等待旧资源任务结束"],
            "expected": "坏图和超限图提示对应诊断，上限图可呈现；取消或过期任务释放并保留较新输入与磁盘字节",
        },
        {
            "id": "valid-formula",
            "sample": "valid-formula",
            "mode": "visual",
            "temperature": ["cold"],
            "operations": ["打开", "在途及空闲分别于 ALINE_ASSET_EDIT 后输入 IN", "观察分式", "修改资源后切文档并关闭"],
            "expected": "显示分式预览，源码仅含预期编辑；过期结果不影响较新输入",
        },
        {
            "id": "error-formula",
            "sample": "error-formula",
            "mode": "visual",
            "temperature": ["cold"],
            "operations": ["打开并等待公式预览结果"],
            "expected": "出现错误诊断；文档源码不变",
        },
        {
            "id": "valid-mermaid",
            "sample": "valid-mermaid",
            "mode": "visual",
            "temperature": ["cold"],
            "operations": ["打开", "在途及空闲分别于 ALINE_ASSET_EDIT 后输入 IN", "观察图表", "修改资源后切文档并关闭"],
            "expected": "显示中文节点图表，源码仅含预期编辑；过期结果不影响较新输入",
        },
        {
            "id": "error-mermaid",
            "sample": "error-mermaid",
            "mode": "visual",
            "temperature": ["cold"],
            "operations": ["打开并等待图表预览结果"],
            "expected": "出现错误诊断；文档源码不变",
        },
        {
            "id": "v06-valid-signature-prefix",
            "sample": ["valid-magic-pdf", "valid-magic-zip"],
            "mode": "source",
            "temperature": ["cold"],
            "operations": ["分别按 Markdown 打开两个夹具"],
            "expected": "有效 UTF-8 Markdown 按 Markdown 打开，不因 %PDF/PK 前缀拒绝",
        },
        {
            "id": "invalid-utf8-rejection",
            "sample": "invalid-utf8",
            "mode": "open",
            "temperature": ["cold"],
            "operations": ["在已打开基准文档时尝试打开该样本"],
            "expected": "打开被拒绝，活动文档源码、revision 和磁盘字节保持不变",
        },
    ]
    return {
        "schema": "aline-m6-v05-fixtures/v1",
        "seed": SEED,
        "path_base": "evidence-root",
        "generation": [
            "python3 scripts/generate_m1_fixtures.py --output-dir <evidence>/fixtures-generated",
            "python3 scripts/generate_m6_v05_fixtures.py --m1-manifest "
            "<evidence>/fixtures-generated/expected.json --output-dir <evidence>/m6-fixtures",
        ],
        "samples": samples,
        "scenarios": cases,
        "boundary_references": {
            "visual_default_bytes": "4 MiB，见 docs/v1-validation-plan.md V-05 与 readonly_layout.rs",
            "configured_threshold": "1 MiB 合法值，见 crates/aline-ui/src/native_window/tests.rs threshold cases",
            "image_source_bytes": "64 MiB 与 +1，复用 scripts/probe_m4_body_raster.py / V-06 2026-12-03",
            "resource_count": "MAX_RESOURCE_COUNT 与 +1，复用 crates/aline-ui/src/document/resources/tests.rs",
            "formula_mermaid": "有效/错误与规模边界复用 scripts/probe_m4_render_deadline.py 及 V-06 2026-11-30",
        },
        "expected_edits": {
            "multi-image": {"anchor": "ALINE_IMAGE_EDIT", "insert_after": "IN"},
            "valid-formula": {"anchor": "ALINE_ASSET_EDIT", "insert_after": "IN"},
            "valid-mermaid": {"anchor": "ALINE_ASSET_EDIT", "insert_after": "IN"},
            "unicode-edit": {"anchor": "ALINE_EDIT_TARGET：", "old": "原文", "new": "新文"},
        },
        "notes": [
            "M1 size-5MiB-dense-entities 是映射预算压力样本；m1-performance->4MiB 是可打开中文长文，两者用途不同。",
            "M1 的 size-128KiB-single-giant-paragraph 与 complexity-single-giant-paragraph 同哈希，只按一个内容样本统计。",
            "M1 Release 输入 m1-performance-128KiB 与 m1-performance-many-short-blocks 同哈希，只按一个内容样本统计。",
            "忙/闲资源输入序列必须从同一原始夹具副本开始，分别记录补丁与磁盘预期。",
            "冷为新进程且无同文档预热；热为同进程完整预热后重放，不代表 OS 文件缓存冷/热。",
        ],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--m1-manifest", required=True, type=Path)
    parser.add_argument("--output-dir", required=True, type=Path)
    args = parser.parse_args()
    try:
        payload = scenarios(args.m1_manifest, args.output_dir)
    except (OSError, ValueError, KeyError, TypeError) as error:
        parser.exit(1, f"夹具生成失败：{error}\n")
    write_json(require_validation_path(args.output_dir) / "scenarios.json", payload)
    sample_count = len(payload["samples"])
    case_count = len(payload["scenarios"])
    print(f"generated {sample_count} samples and {case_count} scenarios (seed={SEED})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
