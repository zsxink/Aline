#!/usr/bin/env python3
"""3.2 跨文档/关闭的原生行为对照；只观测测试进程，不向其他程序输入。"""
import argparse
import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import subprocess
import tempfile
import time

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


def close_witness(rows, frames, ops):
    """核对真实渲染序列，不用旧空帧、迟到帧或退出成功码代替关闭证据。"""
    proof = [row for row in rows if row["kind"] == "closed-frame"]
    require(len(proof) == 1 and proof[0]["session_empty"] == "true"
            and proof[0]["mode"] == "none", "关闭空态回执缺失或冲突")
    after = int(proof[0]["after"])
    frame_id = int(proof[0]["frame_id"])
    old = [frame for frame in frames if frame["frame_id"] == after]
    new = [frame for frame in frames if frame["frame_id"] == frame_id]
    require(0 < after < frame_id and len(old) == len(new) == 1, "非本次关闭后的唯一帧")
    prior, closed = old[0], new[0]
    require(prior["mode"] == "visual" and prior["document_seq"] > 0
            and prior["document_seq"] == closed["document_seq"]
            and prior["window_id"] == closed["window_id"] == int(ops[-1]["window_id"])
            and prior["utc_ns"] < closed["utc_ns"] and closed["utc_ns"] > int(ops[-1]["display_cutoff_epoch_ns"])
            and closed["mode"] == "none" and closed["revision"] == 0
            and all(frame["mode"] == "none" for frame in frames if frame["frame_id"] >= frame_id),
            "关闭帧、文档、窗口或会话状态不符")
    return frame_id


def check(d, profile, raw, other, assets, phase, capture, binary=BINARY):
    rows = parse_tsv(evidence_file(d, "raw.tsv"))
    ops = [r for r in rows if r["kind"] == "op"]
    cases = [r for r in rows if r["kind"] == "case"]
    frames = load_presentation(evidence_file(d, "presentation.tsv"))
    pid = int(rows[0]["pid"])
    launch = json_object(evidence_file(d, "launch.json"))
    receipt = json_object(evidence_file(d, "exit.json"))
    require(launch["pid"] == receipt["pid"] == pid and receipt["exit_code"] == 0
            and rows[0]["app_sha256"] == receipt["binary_sha256"] == launch["binary_sha256"] == binary,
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
    if profile.get("lifecycle_close_frame"):
        require(launch.get("lifecycle_close_frame") is True, "关闭屏障未启用")
        close_witness(rows, frames, ops)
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
            "app_sha256": binary, "spec_sha256": launch["spec_sha256"], "clock_width_ns": max(offsets) - min(offsets)}


def audit(d, result, capture, native):
    """只记录测试进程的派生任务；退出后的存在性抽查不冒充正常退出码。"""
    from m6_resource_frames import events_in
    frames = load_presentation(evidence_file(d, "presentation.tsv"))
    jobs = events_in(d, {row["frame_id"]: row for row in frames})
    origin = jobs[1]
    stages = {r["stage"]: r["epoch_ns"] for r in origin}
    require(all(r["epoch_ns"] < frames[-1]["utc_ns"] for rows in jobs.values() for r in rows
                if r["stage"].startswith("visible-")), "关闭后出现结果")
    receipt = d / "after-exit.json"
    if native:
        terminated = []
        for pid in result["children"]:
            try:
                os.kill(int(pid), 0)
            except ProcessLookupError:
                terminated.append(pid)
        write_json(receipt, {"pid":result["pid"], "absent":sorted(terminated)})
    require(json_object(evidence_file(d, "after-exit.json")) ==
            {"pid":result["pid"], "absent":sorted(result["children"])}, "退出后仍有测试子进程")
    if not capture:
        require("adopt" not in stages and "diagnose" not in stages and
                {"dropped", "reject", "cancel"}.intersection(stages), "原任务完成过早或未看到舍弃")
        if origin[0]["kind"] == "image":
            require("decode-start" in stages, "未启动图片解码")
        else:
            require("render-start" in stages and result["children"], "未观察到渲染子进程")
    result.update(events_sha256=sha256(d / "resources.tsv"), first_stages=stages,
                  sampled_workers_absent=True, original_captured=capture)


def observe_short(d, tools, fast):
    # 极短的关闭臂在原生窗口激活后不足 100 ms 就可能退出。提前在 gate
    # 关闭时绑定本次 PID；不启动额外窗口，不影响启动器自己的焦点验证。
    from m6_resource_baseline import clock_bounds
    deadline = time.monotonic() + 10
    while not (d / "launch.json").is_file() and time.monotonic() < deadline:
        time.sleep(.005)
    pid = json_object(evidence_file(d, "launch.json"))["pid"]
    require(evidence_file(d, "gate.ready").read_text().strip() == f"pid={pid}", "启动 PID 不匹配")
    stamp = clock_bounds()
    with (d / "rss.json").open("xb") as sink:
        subprocess.run([tools / "rss", str(pid), "40", d / "done", "--fast"],
                       check=True, stdout=sink, timeout=45)
    write_json(d / "clock.json", [stamp, clock_bounds()])


def run(args):
    base = require_validation_path(args.base)
    if args.version in (21, 24, 27, 28):
        from m6_resource_candidate import candidate, inputs
        bp, build = candidate(base, args.version)
        raw, assets = inputs(base / "fixtures", args.sample)
    else:
        bp = evidence_file(base, "build/build-identity.json")
        build = json_object(bp)
        check_build(bp.parent, build, {})
        require(build["commit"] == COMMIT and build["binary"]["sha256"] == BINARY, "非 3.1 候选")
        raw, assets = fixture_files(base / "fixtures", args.sample)
    require(re.fullmatch("[a-z0-9-]{1,64}", args.name), "无效运行名")
    d = require_validation_path(base / args.name / "cold")
    profile, other = prepared(raw, args.sample, args.phase, args.capture_original)
    if args.version == 28:
        profile["lifecycle_close_frame"] = True
    if args.native_idle:
        d.parent.mkdir()
        with tempfile.TemporaryDirectory(prefix="m6-transition-") as tmp, ThreadPoolExecutor(max_workers=1) as pool:
            tools = Path(tmp)
            for tool, source in (("state", "m1_display_state"), ("mode", "m6_display_mode"), ("rss", "m6_process_rss")):
                subprocess.run(["swiftc", "-O", ROOT / "scripts" / (source + ".swift"), "-o", tools / tool],
                               check=True, timeout=45)
            if args.version in (21, 24, 27, 28):
                # 对新编译的观察器做无 PID 的参数自检，移出首次启动成本。
                ready = subprocess.run([tools / "rss"], capture_output=True, timeout=5)
                require(ready.returncode == 1 and "需要 Aline PID" in ready.stderr.decode(),
                        "采样器参数检查不符")
            observer = pool.submit(observe_short if args.version in (21, 24, 27, 28) else observe, d, tools, True)
            collect(raw, profile, "cold", d, tools, bp, build, True, resources=assets, resource_events=args.version in (21, 24, 27, 28))
            observer.result()
    result = check(d, profile, raw, other, assets, args.phase, args.capture_original, build["binary"]["sha256"])
    result.update(id=args.name, sample=args.sample, phase=args.phase)
    if args.version in (21, 24, 27, 28):
        audit(d, result, args.capture_original, args.native_idle)
    if args.native_idle:
        write_json(d / "lifecycle.json", result)
    else:
        require(result == json_object(evidence_file(d, "lifecycle.json")), "复算结果与记录不符")
    print(args.name, result["pid"], result["last_sample_children"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", type=int, choices=(19, 21, 24, 27, 28), default=19)
    parser.add_argument("--base", required=True)
    parser.add_argument("--sample", choices=("dense-formula", "heavy-mermaid", "multi-image-at-pixel-limit", "scaled-formula", "multi-image-pressure", "valid-formula", "valid-mermaid"), required=True)
    parser.add_argument("--phase", choices=("replace", "close"), required=True)
    parser.add_argument("--name", required=True)
    parser.add_argument("--capture-original", action="store_true")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--native-idle", action="store_true")
    mode.add_argument("--replay", action="store_true")
    run(parser.parse_args())
