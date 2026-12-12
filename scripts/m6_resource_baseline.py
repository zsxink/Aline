#!/usr/bin/env python3
"""3.2 原构建的原生对照。只测输入呈现；不从应用帧猜资源完成时间。

--native-idle 仅适用于获准的空闲桌面。每次只采集一个新进程，失败不重试。
--replay 只重算本次原始证据。--smoke 不采 Metal，只用于校验操作及独立预期。
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from check_m6_v05_records import check_build, evidence_file, json_object, require
from evidence_paths import write_json
from m1_trace_metrics import parse_tsv
from m1_trace_record import sha256
from m6_daily_evidence import finish
from m6_daily_pair import collect
from m6_edit_matrix_plan import MANIFEST_SHA256
from validation_output import ROOT, require_validation_path

COMMIT = "e8d81d904d932f41518096c9d8775346f048f0e1"
BINARY = "393fb48d8bcc508284ccd92c6ba184cba96a5baa7b0daebcf0df0ccff108acbb"
SAMPLES = ("multi-image", "multi-image-at-pixel-limit", "multi-image-over-pixel-limit",
           "multi-image-corrupt", "valid-formula", "valid-mermaid", "error-formula", "error-mermaid",
           "unknown-formula", "heavy-formula", "heavy-mermaid", "dense-formula")


def digest(content):
    return hashlib.sha256(content).hexdigest()


def fixture_files(root, sample):
    manifest = evidence_file(root, "scenarios.json")
    require(sha256(manifest) == MANIFEST_SHA256, "固定的 3.1 夹具清单发生变化")
    records = json_object(manifest)["samples"]

    def read(name, path):
        item = records[name]
        data = evidence_file(root, path).read_bytes()
        require(item["path"] == "m6-fixtures/" + path and digest(data) == item["sha256"]
                and len(data) == item["size_bytes"], "样本或资源身份不符")
        return data

    require(sample in SAMPLES, "未登记的样本")
    original = "error-formula" if sample == "unknown-formula" else sample
    original = original.replace("heavy-", "valid-").replace("dense-", "valid-")
    raw = read(original, original + ".md")
    if sample in ("heavy-formula", "dense-formula"):
        body = b" + ".join([br"\frac{x^2+1}{\sqrt{y}}"] * (1000 if sample == "dense-formula" else 512))
        raw = raw.replace(br"\frac{1}{2}", body)
    if sample == "heavy-mermaid":
        lines = [f"  n{i}[步骤 {i}] --> n{i + 1}" for i in range(128)]
        raw = raw.replace("  A[开始] --> B[结束]".encode(), "\n".join(lines).encode())
    if sample == "unknown-formula":
        # 未配对花括号阻止 Markdown 数学分隔符闭合。另测语法已识别、后端拒绝的公式。
        require(raw.count(br"\frac{1}{") == 1, "公式对照锚点发生变化")
        raw = raw.replace(br"\frac{1}{", br"\AlineUnknownCommand{x}")
    names = [part.decode() for part in re.findall(rb"\(resources/([a-z-]+[.]png)\)", raw)]
    require(len(set(names)) == len(names) == (3 if sample.startswith("multi-image") else 0),
            "图片引用数量不符")
    return raw, {name: read(name, "resources/" + name) for name in names}


def edit_profile(sample, original, phase):
    marker = b"ALINE_IMAGE_EDIT" if sample.startswith("multi-image") else b"ALINE_ASSET_EDIT"
    require(original.count(marker) == 1 and phase in ("early", "settled", "overlap", "active", "control"), "编辑锚点或时序不符")
    at = original.index(marker) + len(marker)
    # 这只是首屏停留，既不是在途证明，也不进入滚动性能分母。
    before = {"early": 0, "settled": 12, "overlap": 4, "active": 5, "control": 20}[phase]
    after = 20 if phase in ("active", "control") else 12
    tokens = ["open"] + ["scroll-start"] * before + [f"input:{at}:IN", "commit"]
    tokens += ["scroll-start"] * after + ["undo-all"]
    steps = [["open", "visual", 0, "queue_wait"]]
    steps += [["scroll-start", "visual", 0, "scroll_dispatch"]] * before
    steps += [["input", "visual", 0, "text_processing"], ["commit", None, 1, "block_commit"]]
    steps += [["scroll-start", "visual", 1, "scroll_dispatch"]] * after
    condition = "resource-" + phase
    spec = "|".join(["measured", condition, "cold", "1", "fixture.md", "perf", ";".join(tokens), "visual"])
    return {"sample": sample, "condition": condition, "fixture_sha256": digest(original),
            "expected_edit_sha256": digest(original[:at] + b"IN" + original[at:]),
            "temperature_scope": "新进程，无同文档预热；不控制系统缓存",
            "scroll_surfaces": {"visual": "content"}, "steps": steps, "edits": {str(1 + before): [at, "IN"]},
            "cases": {"cold": spec + "\n"}, "open_behavior": "applied mode=visual feedback=none",
            "settings": "[general]\nautosave = false\n", "final_revision": 2, "threshold_bytes": 4194304}


def clock_bounds():
    before = time.time_ns()
    uptime = time.clock_gettime_ns(time.CLOCK_UPTIME_RAW)
    return [before - uptime, time.time_ns() - uptime]


def observe(directory, tools, fast):
    deadline = time.monotonic() + 10
    ready = directory / "display-active.json"
    while not ready.exists() and time.monotonic() < deadline:
        time.sleep(.01)
    launch = json_object(evidence_file(directory, "launch.json"))
    require(ready.is_file(), "等待独立窗口超时")
    first = clock_bounds()
    with (directory / "rss.json").open("xb") as dst:
        subprocess.run([tools / "rss", str(launch["pid"]), "40", directory / "done"] + (["--fast"] if fast else []),
                       check=True, stdout=dst, timeout=45)
    write_json(directory / "clock.json", [first, clock_bounds()])


def json_object_or_bounds(directory):
    import json
    pairs = json.loads(evidence_file(directory, "clock.json").read_text())
    require(len(pairs) == 2 and all(len(pair) == 2 and 0 < pair[0] <= pair[1] for pair in pairs),
            "时钟夹点不完整")
    return [value for pair in pairs for value in pair]


def worker_report(directory, pid):
    data = json_object(evidence_file(directory, "rss.json"))
    require(data["schema"] == "aline-m6-sampled-rss/v1" and not data["failures"] and data["samples"],
            "进程采样不完整")
    workers = {}
    previous = 0
    for row in data["samples"]:
        require(row["application"]["process"]["pid"] == pid and previous < row["start_ns"] <= row["end_ns"],
                "采样时序或应用身份不符")
        previous = row["end_ns"]
        for child in row["matching_children"]:
            worker = child["process"]
            require(worker["parent_pid"] == pid and child["resident_bytes"] > 0, "子进程身份无效")
            key = f'{worker["pid"]}:{worker["started_unix_us"]}'
            workers[key] = max(workers.get(key, 0), child["resident_bytes"])
    overlap = []
    clock = directory / "clock.json"
    if clock.exists():
        stamps = json_object_or_bounds(directory)
        earliest, latest = min(stamps), max(stamps)
        require(latest - earliest < 1000000, "时钟校准漂移过大")
        ops = [row for row in parse_tsv(evidence_file(directory, "raw.tsv")) if row["kind"] == "op"]
        [trigger] = [int(row["trigger_epoch_ns"]) for row in ops if row["op"] == "input"]
        for key in workers:
            events = [sample for sample in data["samples"] for child in sample["matching_children"]
                      if key == f'{child["process"]["pid"]}:{child["process"]["started_unix_us"]}']
            if events[0]["end_ns"] + latest + 1000000 < trigger < events[-1]["start_ns"] + earliest - 1000000:
                overlap.append(key)
    witness = {"worker_straddles_trigger": overlap} if clock.exists() else {}
    return {**witness, "interval_ns": data["requested_interval_ns"], "samples": len(data["samples"]),
            "worker_sampled_max_bytes": workers, "unavailable": sum(x["unavailable_children"] for x in data["samples"]),
            "last_sample_children": len(data["samples"][-1]["matching_children"])}


def run(args):
    base = require_validation_path(args.base)
    build_path = evidence_file(base, "build/build-identity.json")
    build = json_object(build_path)
    check_build(build_path.parent, build, {})
    require(build["commit"] == COMMIT and build["binary"] == {"path": "aline", "sha256": BINARY},
            "只允许 3.1 相同锁定构建")
    original, assets = fixture_files(base / "fixtures", args.sample)
    data = edit_profile(args.sample, original, args.phase)
    require(re.fullmatch(r"[a-z0-9-]{1,48}", args.name), "无效的试次名")
    root = require_validation_path(base / args.name)
    directory = root / "cold"
    if args.native_idle:
        require(sys.platform == "darwin" and os.uname().machine == "arm64", "需要 macOS arm64")
        root.mkdir()
        write_json(root / "profile.json", data)
        with tempfile.TemporaryDirectory(prefix="m6-resource-") as scratch:
            tools = Path(scratch)
            for tool, source in (("state", "m1_display_state"), ("mode", "m6_display_mode"),
                                 ("rss", "m6_process_rss")):
                subprocess.run(["swiftc", "-O", ROOT / "scripts" / (source + ".swift"), "-o", tools / tool],
                               check=True, timeout=45)
            with ThreadPoolExecutor(max_workers=1) as pool:
                observer = pool.submit(observe, directory, tools, args.phase in ("active", "control"))
                collect(original, data, "cold", directory, tools, build_path, build, args.smoke,
                        resources=assets)
                observer.result()
    require(json_object(evidence_file(root, "profile.json")) == data, "用例规格改变")
    for name, content in assets.items():
        require(evidence_file(directory, "resources/" + name).read_bytes() == content, "图片资源改变")
    result = finish(directory, data, "cold", build_path, build, smoke=args.smoke)
    result["worker_observation"] = worker_report(directory, result["pid"])
    if args.native_idle:
        write_json(root / "diagnostic.json", result)
    elif (root / "diagnostic.json").exists():
        require(json_object(evidence_file(root, "diagnostic.json")) == result, "结果与原始记录不符")
    print(args.name, result["pid"], result["worker_observation"], flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    parser.add_argument("--sample", required=True, choices=SAMPLES)
    parser.add_argument("--phase", required=True, choices=("early", "settled", "overlap", "active", "control"))
    parser.add_argument("--name", required=True)
    parser.add_argument("--smoke", action="store_true")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--native-idle", action="store_true")
    mode.add_argument("--replay", action="store_true")
    run(parser.parse_args())
