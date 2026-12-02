#!/usr/bin/env python3
"""回读 document_export_matrix 生成的 V-02 生产后端产物。"""

import argparse
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from probe_m4_export import (
    ProbeError,
    check_html_syntax,
    docx_probe_input,
    parse_pdf_probe,
    read_docx,
    rules,
)

SCRIPTS = Path(__file__).resolve().parent


def require(condition, message):
    if not condition:
        raise ProbeError(message)


def check_pdf(path, reader, dimensions):
    reading = parse_pdf_probe(subprocess.check_output([reader, path], text=True))
    expected = rules.syntax_pdf_expected()
    text = "\n".join(page["text"] for page in reading["page_data"])
    require(all(fragment in text for fragment in expected["must_contain"]),
            f"{path.name} 缺少语法文本")
    require(all(fragment not in text for fragment in expected["must_not_contain"]),
            f"{path.name} 出现了不应导出的语法文本")
    top, right, bottom, left = (rules.mm_to_pt(mm) for mm in (16, 23, 30, 39))
    for page in reading["page_data"]:
        width, height = page["media"]
        require(all(abs(actual - wanted) < 0.01
                    for actual, wanted in zip((width, height), dimensions)),
                f"{path.name} 页面尺寸不符")
        if page["ink"] is not None:
            x, y, ink_width, ink_height = page["ink"]
            require(min(x - left, y - bottom, width - x - ink_width - right,
                        height - y - ink_height - top) >= -0.5,
                    f"{path.name} 墨迹越出边距")
    return {"pages": reading["pages"], "media": dimensions, "syntax_and_ink": True}


def verify(directory, pdf_reader, docx_reader):
    results = {}
    papers = {"A3": (841.89, 1190.551), "A4": (595.276, 841.89),
              "Letter": (612, 792), "Legal": (612, 1008)}
    for paper, dimensions in papers.items():
        for orientation, size in (("Portrait", dimensions), ("Landscape", dimensions[::-1])):
            filename = f"{paper}-{orientation}.pdf"
            results[filename] = check_pdf(directory / filename, pdf_reader, size)
    for typography in ("Compact", "Document", "Standard"):
        for code_style in ("Dark", "Light", "Plain", "Theme"):
            appearances = ("false", "true") if code_style == "Theme" else ("false",)
            for dark in appearances:
                filename = f"{typography}-{code_style}-{dark}.docx"
                path = directory / filename
                plan = docx_probe_input(typography.lower(), code_style.lower(),
                                        "dark" if dark == "true" else "light")
                result = read_docx(path, plan, source_fixture=True)
                require(result["ppr_order_violations"] == 0, f"{filename} 段落属性顺序无效")
                subprocess.run([docx_reader, path, path.with_suffix(".png")],
                               check=True, capture_output=True)
                results[filename] = result | {"quick_look": True}
    for styled in ("false", "true"):
        filename = f"styled-{styled}.html"
        result = check_html_syntax(directory / filename)
        require(("style" in result["tags"]) == (styled == "true"),
                f"{filename} 样式开关和输出不一致")
        results[filename] = result
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory(prefix="aline-m4-export-") as scratch:
        pdf_reader = Path(scratch) / "pdf"
        docx_reader = Path(scratch) / "docx"
        for script, reader in (("m4_export_pdf_probe.swift", pdf_reader),
                               ("m4_export_docx_render.swift", docx_reader)):
            subprocess.run(["swiftc", SCRIPTS / script, "-o", reader], check=True)
        results = verify(args.directory, pdf_reader, docx_reader)
    (args.directory / "report.json").write_text(
        json.dumps(results, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"{len(results)} 个生产导出组合通过回读。")


if __name__ == "__main__":
    main()
