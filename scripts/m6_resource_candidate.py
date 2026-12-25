#!/usr/bin/env python3
"""3.2 锁定候选、独立输入补丁与原始证据复算。v20 不证明资源可见性。"""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import struct
import zlib

from generate_m6_v05_fixtures import png_chunk
from m6_daily_evidence import finish
from m6_daily_pair import collect
from m6_edit_matrix_rollup import trace_digest
from m6_resource_baseline import (check_build, digest, edit_profile, evidence_file, fixture_files,
                                  json_object, observe, require, sha256, worker_report, write_json)
from m6_resource_frames import summarize

IDENTITIES = {
    29: ("617dd4052151c7a504f07ac824018f4d6b410405", "118a0993fff7e21eee8d1c61714c90a3deec62cf5df8e9d75420f6ffb55e96ed"),
    28: ("a6d4404d1e6ead54488a054512e26afffab1d16d", "64a37c40f7d4c4ff2c3e958ebc8552e6510d518b7ce33c65b1b3e70475fc9e78"),
    27: ("0ece4d3f253ca649221404bcf804dd827089938e", "fc8c943f1c8a1cec24e5d779f15b3f697d2f03ddce42258a615a745f85443d12"),
    24: ("75ef6b65ca86cb96320140d678a00c1e0cf2df42", "68ad1815905a18ee2d95da4d5563afcb6e191d740ba0a10cf4acd48c7e1db5b6"),
    20: ("26ef4bb772e1871ddfcd504282cf9390f83c6f06", "15eaefcd3e51c009b0a9cf6ae40d39e94967a56eae9cb204e563610e7d3e6bfd"),
    21: ("18eb76a0d6c2644bec905ca53b45d2d0c49cc37e", "7019123c2e50220370b55c0ea485cbc8f9ae62da8f9fc9d56fd72d0a67ca9760"),
}


def candidate(base, version):
    bp = evidence_file(base, f"candidate-v{version}/build-identity.json")
    build = json_object(bp)
    check_build(bp.parent, build, {})
    if version == 24:
        require(sha256(bp) == "9fa6522f47aae079ed29ae6a1d0d6b34428e9fcf7d706d6843f5c6b62b801311",
                "非 4.2 登记构建")
    commit, binary = IDENTITIES[version]
    require(build["commit"] == commit and build["binary"] == {"path": "aline", "sha256": binary}
            and build["target"] == "aarch64-apple-darwin", "非登记构建")
    return bp, build


def inputs(root, sample):
    original = {"multi-image-pressure": "multi-image", "scaled-formula": "valid-formula"}.get(sample, sample)
    data, assets = fixture_files(root, original)
    if sample == "scaled-formula":
        data = data.replace(br"\frac{1}{2}", b" + ".join([br"\frac{x^2+1}{\sqrt{y}}"] * 300))
    if sample == "multi-image-pressure":
        # 真解码压力：4096² RGB、Paeth 行过滤、固定种子。不向进程注入延迟。
        raw = hashlib.shake_256(b"aline-m6-v05-3.2-paeth").digest(4096 * 3)
        assets["image-a.png"] = (b"\x89PNG\r\n\x1a\n" +
            png_chunk(b"IHDR", struct.pack(">IIBBBBB", 4096, 4096, 8, 2, 0, 0, 0)) +
            png_chunk(b"IDAT", zlib.compress((b"\x04" + raw) * 4096, 1)) + png_chunk(b"IEND", b""))
    return data, assets


def profile_for(sample, data, phase, kind):
    profile = edit_profile(sample, data, "early" if phase == "render" else phase)
    if phase == "render":
        profile["condition"] = "resource-render"
        profile["cases"]["cold"] = profile["cases"]["cold"].replace("resource-early", "resource-render")
    if kind == "hot":
        require(sample == "multi-image-pressure", "未登记的热态夹具")
        measured = profile["cases"]["cold"].replace("|cold|", "|hot|")
        warm = measured.replace("measured|", "warm|").replace("|1|fixture.md|perf|", "|0|fixture.md|warmup|")
        profile["cases"] = {"hot": warm + measured}
        profile["temperature_scope"] = "同一新进程完整预热同文档后重放，未控系统缓存"
    return profile


def one(base, root, version, sample, phase, kind, *, tools=None, deadline=None):
    bp, build = candidate(base, version)
    data, assets = inputs(base / "fixtures", sample)
    profile = profile_for(sample, data, phase, kind)
    hashes = {key: digest(value) for key, value in assets.items()}
    d = root / kind
    if tools:
        root.mkdir()
        write_json(root / "profile.json", profile)
        write_json(root / "assets.json", hashes)
        with ThreadPoolExecutor(max_workers=1) as pool:
            observer = pool.submit(observe, d, tools, True)
            collect(data, profile, kind, d, tools, bp, build, False, resources=assets,
                    resource_events=True, until=deadline)
            observer.result()
    require(json_object(evidence_file(root, "profile.json")) == profile
            and json_object(evidence_file(root, "assets.json")) == hashes, "规格或资源表发生变化")
    for key, value in assets.items():
        require(evidence_file(d, "resources/" + key).read_bytes() == value, "资源文件发生变化")
    require(json_object(evidence_file(d, "launch.json")).get("resource_events") is True,
            "未开启原生资源证据")
    result = finish(d, profile, kind, bp, build, smoke=False)
    result["worker_observation"] = worker_report(d, result["pid"])
    if tools:
        write_json(root / "diagnostic.json", result)
    else:
        require(json_object(evidence_file(root, "diagnostic.json")) == result, "诊断复算不一致")
    proof = summarize(d, sample, phase, result, viewport=version >= 21)
    proof.update(trace=trace_digest(d), diagnostic=sha256(root / "diagnostic.json"),
                 worker=result["worker_observation"], stall=result["main_thread_stall"]["duration_ns"],
                 app_bytes=json_object(evidence_file(d, "exit.json"))["app_rss"]["peak_rss_bytes"],
                 temperature=kind, build=sha256(bp), viewport_required=version >= 21)
    screen = json_object(evidence_file(d, "display-active.json"))["mode"]
    display, = [item for item in screen["displays"] if item["display_id"] == screen["window_display_id"]]
    frame = result["operations"][0]["frame"]
    require(display["refresh_hz"] > 0 and display["pixel_width"] == 2*display["width"]
            and display["pixel_height"] == 2*display["height"], "非原生 2× 目标屏幕")
    proof.update(env=[display, frame["viewport_width"], frame["viewport_height"],
                      result["operations"][0]["metal"]["display"]],
                 start=json_object(evidence_file(d, "launch.json"))["spawn_epoch_ns"],
                 end=result["operations"][-1]["display_cutoff_epoch_ns"])
    return proof


def replay_v20(base):
    """保留旧候选原始失败，不把构造元素的时刻认作可见。"""
    pairs = (("multi-image-pressure", ("early", "settled")), ("scaled-formula", ("active", "control")),
             ("dense-formula", ("active", "control")), ("heavy-mermaid", ("active", "control")))
    jobs = [(sample, phase) for sample, phases in pairs for phase in phases] + [
        (sample, "early") for sample in ("multi-image", "multi-image-at-pixel-limit",
            "multi-image-over-pixel-limit", "multi-image-corrupt", "unknown-formula", "error-mermaid")]
    require(len(jobs) == 14, "v20 的先导组数不符")
    for sample, phase in jobs:
        d = base / f"v20-metal-{sample}-{phase}"
        proof = one(base, d, 20, sample, phase, "cold")
        print(sample, phase, proof["pid"], proof["edit_present_ns"], proof["in_flight"], proof["outcome"])
    try:
        one(base, base / "v20-metal-valid-formula-early", 20, "valid-formula", "early", "cold")
    except ValueError as error:
        require(str(error) == "行未与视口相交或提示与预期不同", "拒收原因改变")
    else:
        raise ValueError("意外追认原始拒收")


if __name__ == "__main__":
    import argparse
    from validation_output import require_validation_path
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--replay-v20", required=True)
    replay_v20(require_validation_path(parser.parse_args().replay_v20))
