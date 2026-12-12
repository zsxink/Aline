#!/usr/bin/env python3
"""3.2 跨文档/关闭的原生行为对照；只观测测试进程，不向其他程序输入。"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import subprocess
import tempfile

from check_m6_v05_records import check_build, evidence_file, json_object, require
from evidence_paths import write_json
from m1_trace_metrics import parse_tsv
from m1_trace_record import sha256
from m6_daily_pair import collect, materialize
from m6_mode_switch_trace import load_presentation
from m6_resource_baseline import BINARY, COMMIT, digest, fixture_files, json_object_or_bounds, observe
from sample_m1_performance import fixed_utf8
from validation_output import ROOT, require_validation_path


def prepared(raw, sample, phase, capture):
    other = fixed_utf8(b"## Section\n\nalpha beta gamma delta epsilon.\n\n", 32 * 1024)
    times = 0 if sample.startswith("multi-image") else 5
    # undo-all 在捕获正文后会刷新窗口。直接交错臂不做此步骤，不把它冒充内存证据。
    tail = "undo-all" if capture else ""
    spec = "asset|resource|cold|1|fixture.md|perf|open;" + "scroll-start;" * times + tail + "|visual\n"
    if phase == "replace":
        spec += "other|resource|cold|2|prior.md|perf|open;input:12:IN;commit;" + "scroll-start;" * 11 + "undo-all|visual\n"
    return {"cases": {"cold": spec}, "fixture_sha256": digest(raw), "prior_sha256": digest(other)}, other


def check(d, profile, raw, other, assets, phase, capture):
    rows = parse_tsv(evidence_file(d, "raw.tsv"))
    ops = [r for r in rows if r["kind"] == "op"]
    cases = [r for r in rows if r["kind"] == "case"]
    frames = load_presentation(evidence_file(d, "presentation.tsv"))
    pid = int(rows[0]["pid"])
    launch = json_object(evidence_file(d, "launch.json"))
    receipt = json_object(evidence_file(d, "exit.json"))
    require(launch["pid"] == receipt["pid"] == pid and receipt["exit_code"] == 0
            and rows[0]["app_sha256"] == receipt["binary_sha256"] == launch["binary_sha256"] == BINARY,
            "应用身份或退出状态不匹配")
    require(rows[0]["spec_sha256"] == launch["spec_sha256"] == sha256(evidence_file(d, "spec.txt"))
            and (d / "spec.txt").read_text() == materialize(profile, "cold", d), "操作脚本变化")
    require(evidence_file(d, "done").read_text() == "ok" and len(cases) == (2 if phase == "replace" else 1)
            and all(r["status"] == "ok" and r["run_id"] == launch["run_id"] for r in ops),
            "原生操作失败")
    require(evidence_file(d, "fixture.md").read_bytes() == raw and evidence_file(d, "prior.md").read_bytes() == other
            and all(evidence_file(d, "resources/" + key).read_bytes() == value for key, value in assets.items()),
            "原始盘上字节变化")
    require(cases[0]["final_revision"] == "0" and cases[0]["final_captured"] == str(capture).lower()
            and (not capture or evidence_file(d, "memory/asset.final.bin").read_bytes() == raw),
            "原文档版本或内存结果错误")
    require(frames[-1]["mode"] == "none" and any(f["mode"] == "visual" and f["document_seq"] == 1 for f in frames),
            "首个文档或关闭后状态缺失")
    if phase == "replace":
        require(cases[1]["final_revision"] == "2" and cases[1]["final_captured"] == "true"
                and evidence_file(d, "memory/other.final.bin").read_bytes() == other[:12] + b"IN" + other[12:]
                and any(f["document_seq"] == 2 and f["revision"] == 1 and f["mode"] == "visual" for f in frames),
                "新文档的版本、编辑或帧缺失")
    offsets = json_object_or_bounds(d)
    rss = json_object(evidence_file(d, "rss.json"))
    require(not rss["failures"] and max(offsets) - min(offsets) < 1000000, "采样缺失或时钟漂移")
    workers = {}
    for row in rss["samples"]:
        require(row["application"]["process"]["pid"] == pid, "采样 PID 变化")
        for child in row["matching_children"]:
            process = child["process"]
            require(process["parent_pid"] == pid, "子进程身份不一致")
            workers.setdefault(str(process["pid"]), []).append(row["start_ns"] + min(offsets))
    boundary = next((int(r["trigger_epoch_ns"]) for r in ops if r["case"] == "other"), frames[-1]["utc_ns"])
    return {"pid": pid, "children": {key: [min(v), max(v)] for key, v in workers.items()},
            "document_switch_or_empty": boundary, "last_original_cutoff": int([r for r in ops if r["case"] == "asset"][-1]["display_cutoff_epoch_ns"]),
            "last_sample_children": len(rss["samples"][-1]["matching_children"]),
            "final_mode": frames[-1]["mode"], "first_seen": int(ops[0]["trigger_epoch_ns"]),
            "app_sha256": BINARY, "spec_sha256": launch["spec_sha256"], "clock_width_ns": max(offsets) - min(offsets)}


def run(args):
    base = require_validation_path(args.base)
    bp = evidence_file(base, "build/build-identity.json")
    build = json_object(bp)
    check_build(bp.parent, build, {})
    require(build["commit"] == COMMIT and build["binary"]["sha256"] == BINARY, "非 3.1 候选")
    raw, assets = fixture_files(base / "fixtures", args.sample)
    require(re.fullmatch("[a-z0-9-]{1,64}", args.name), "无效运行名")
    d = require_validation_path(base / args.name / "cold")
    profile, other = prepared(raw, args.sample, args.phase, args.capture_original)
    if args.native_idle:
        d.parent.mkdir()
        with tempfile.TemporaryDirectory(prefix="m6-transition-") as tmp, ThreadPoolExecutor(max_workers=1) as pool:
            tools = Path(tmp)
            for tool, source in (("state", "m1_display_state"), ("mode", "m6_display_mode"), ("rss", "m6_process_rss")):
                subprocess.run(["swiftc", "-O", ROOT / "scripts" / (source + ".swift"), "-o", tools / tool],
                               check=True, timeout=45)
            observer = pool.submit(observe, d, tools, True)
            collect(raw, profile, "cold", d, tools, bp, build, True, resources=assets)
            observer.result()
    result = check(d, profile, raw, other, assets, args.phase, args.capture_original)
    result.update(id=args.name, sample=args.sample, phase=args.phase)
    if args.native_idle:
        write_json(d / "lifecycle.json", result)
    else:
        require(result == json_object(evidence_file(d, "lifecycle.json")), "复算结果与记录不符")
    print(args.name, result["pid"], result["last_sample_children"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    parser.add_argument("--sample", choices=("dense-formula", "heavy-mermaid", "multi-image-at-pixel-limit"), required=True)
    parser.add_argument("--phase", choices=("replace", "close"), required=True)
    parser.add_argument("--name", required=True)
    parser.add_argument("--capture-original", action="store_true")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--native-idle", action="store_true")
    mode.add_argument("--replay", action="store_true")
    run(parser.parse_args())
