"""按锁定候选的真实任务日志归属资源呈现帧；不合并 3.1 原版数据。"""
import csv
from collections import defaultdict
from m1_trace_metrics import TRACE_UNCERTAINTY_NS
from m6_daily_evidence import first_display, trace_inputs
from m6_mode_switch_trace import load_presentation
from m6_resource_baseline import require, evidence_file, parse_tsv, sha256


def events_in(directory, frames):
    records = defaultdict(list)
    with evidence_file(directory, "resources.tsv").open() as stream:
        for raw in csv.DictReader(stream, delimiter="\t"):
            job = int(raw["request"])
            row = {name: (v if name in ("stage", "kind") else int(v)) for name, v in raw.items()}
            require(0 < job < 4096 and row["origin_frame"] in frames, "无效请求或帧")
            origin = frames[row["origin_frame"]]
            require(origin["mode"] == "visual" and origin["document_seq"] in (1, 2)
                    and row["epoch_ns"] >= origin["utc_ns"] and row["elapsed_ns"] > 0,
                    "非文档帧或请求时序错误")
            if row["frame"]:
                frame = frames[row["frame"]]
                require(row["frame"] >= row["origin_frame"] and frame["utc_ns"] <= row["epoch_ns"]
                        and all(frame[k] == origin[k] for k in ("mode", "revision", "document_seq", "window_id")),
                        "跨窗口、文档或版本显示")
            records[job].append(row)
    require(sorted(records) == list(range(1, len(records) + 1)) and records, "请求号缺失")
    for rows in records.values():
        rows.sort(key=lambda r: r["elapsed_ns"])
        require(rows[0]["stage"] == "request" and rows[0]["frame"] == rows[0]["origin_frame"]
                and len({(r["kind"],r["origin_frame"]) for r in rows}) == 1, "请求身份不一致")
        require(all(abs((r["epoch_ns"] - rows[0]["epoch_ns"]) - (r["elapsed_ns"] - rows[0]["elapsed_ns"]))
                    < TRACE_UNCERTAINTY_NS for r in rows), "资源事件时钟跳变")
        terminal = [i for i, r in enumerate(rows) if r["stage"] in ("adopt","diagnose","dropped","reject")]
        require(len(terminal) <= 1 and sum(r["stage"] == "request" for r in rows) == 1,
                "任务重复发起或多次采纳")
        for i,r in enumerate(rows):
            if r["stage"] in ("visible-ready", "visible-fallback"):
                require(any(old["stage"] == r["stage"][8:] and old["frame"] == r["frame"]
                            for old in rows[:i]), "可见元素与构造帧不一致")
            if r["stage"] in ("ready", "fallback"):
                require(len(terminal) == 1 and i > terminal[0] and
                        rows[terminal[0]]["stage"] == ("adopt" if r["stage"] == "ready" else "diagnose")
                        and r["frame"] > 0, "过期结果上屏或先显示后采纳")
    return records


def display(toc, tables, frames, row, cutoff):
    # 只接受具体目标结果行的同一帧，不以之后重绘或新任务弥补。
    frame_id = row["frame"]
    matched, link, _ = first_display(toc, tables, frames,
        {"display_cutoff_epoch_ns": str(cutoff), "candidate_frames": str(frame_id)}, set())
    shown = toc["start_epoch_ns"] + link["display_start_trace_ns"]
    require(matched["frame_id"] == frame_id and shown > row["epoch_ns"] + TRACE_UNCERTAINTY_NS,
            "目标资源事件未先于显示")
    return {"frame": frame_id, "epoch_ns": shown, "link": link}


def summarize(directory, sample, phase, result, *, viewport):
    raw = parse_tsv(evidence_file(directory, "raw.tsv"))
    launch = result["pid"]
    require(int(raw[0]["pid"]) == launch, "运行身份不符")
    gate = next(r for r in raw if r["kind"] == "gate")
    toc, tables = trace_inputs(directory, launch, int(gate["epoch_ns"]))
    presentation = load_presentation(evidence_file(directory, "presentation.tsv"))
    frames = {f["frame_id"]: f for f in presentation}
    jobs = events_in(directory, frames)
    operation, = [r for r in result["operations"] if r["operation"] == "input"]
    trigger = operation["trigger_epoch_ns"]
    cutoff = result["operations"][-1]["display_cutoff_epoch_ns"]
    doc = 2 if result["temperature"] == "hot" else 1
    def owner(rows):
        return frames[rows[0]["origin_frame"]]["document_seq"]
    warm = [rows for rows in jobs.values() if owner(rows) == 1]
    require(operation["frame"]["document_seq"] == doc and max(map(owner, jobs.values())) == doc,
            "预热、重开或测量文档序号错误")
    if doc == 2:
        require(any(r["stage"] == "visible-ready" and frames[r["frame"]]["revision"] == 1
                    and r["epoch_ns"] < result["operations"][0]["trigger_epoch_ns"]
                    for rows in warm for r in rows), "同文档完整预热缺少可见结果")
    jobs = {n: rows for n, rows in jobs.items() if owner(rows) == doc}
    origin = next(iter(jobs.values()))
    require(frames[origin[0]["origin_frame"]]["revision"] == 0
            and result["operations"][0]["trigger_epoch_ns"] < origin[0]["epoch_ns"] < trigger,
            "首次请求与本轮打开/输入不相交")
    prefix = "visible-" if viewport else ""
    stages = {r["stage"]: r["epoch_ns"] for r in origin}
    kind = origin[0]["kind"]
    require(kind == ("image" if sample.startswith("multi-image") else sample.split("-")[-1]),
            "资源类型与夹具不符")
    expected = "fallback" if sample in ("unknown-formula","error-mermaid","multi-image-corrupt",
                                       "multi-image-over-pixel-limit","dense-formula") else "ready"
    first, last = ("decode-start", "decode-ok") if kind == "image" else ("render-start", "render-ok")
    end = stages.get(last, stages.get("render-failed", 0))
    active = stages.get(first, trigger) + TRACE_UNCERTAINTY_NS < trigger < end - TRACE_UNCERTAINTY_NS
    # 首个资源是图片压力目标，其他两张小图不能代替它。
    target = next(rows for rows in jobs.values() if frames[rows[0]["origin_frame"]]["revision"] == 1)
    events = {}
    for row in target:
        events.setdefault(row["stage"], row)
    require(expected in events and target[0]["epoch_ns"] > trigger, "新版本缺失独立目标结果")
    if phase == "render" or (sample == "multi-image-pressure" and phase == "early"):
        require(active, "输入未落在真实任务中")
    if viewport:
        require(result["worker_observation"]["last_sample_children"] == 0, "退出前仍有子进程")
        require(all(any(r["stage"] == stage for r in target)
                    for stage in (("read-start", "decode-start", "decode-ok", "adopt")
                    if kind == "image" and expected == "ready" else
                    ("read-start", "diagnose") if kind == "image" else
                    ("render-start", "render-ok", "raster-ok", "adopt") if expected == "ready" else
                    ("render-start", "render-failed", "diagnose"))), "缺失实际生产阶段")
    if active:
        require(("dropped" in stages or "reject" in stages) and not {"adopt", "diagnose"} & set(stages),
                "在途旧任务没有终结或被错误采纳")
        if kind != "image":
            require(len(result["worker_observation"]["worker_straddles_trigger"]) == 1, "未观测到同一子进程")
    before = None
    if phase in ("settled","control"):
        before = display(toc, tables, frames, next(r for r in origin if r["stage"] == prefix + expected), trigger)
        require(before["epoch_ns"] < trigger - TRACE_UNCERTAINTY_NS, "空闲对照在输入时仍未呈现")
    require(prefix + expected in events, "预览或回退不在视口内")
    visible = display(toc, tables, frames, events[prefix + expected], cutoff)
    pending = display(toc, tables, frames, events[prefix + "pending"], cutoff) if prefix + "pending" in events else None
    if pending:
        require(pending["epoch_ns"] < visible["epoch_ns"], "占位晚于结果")
    return {"pid": launch, "request_count": len(jobs), "phase": phase, "sample": sample,
            "events_sha256": sha256(directory / "resources.tsv"), "in_flight": active,
            "first_request_relative_ns": {k: v - trigger for k,v in stages.items() if k not in ("pending","ready","fallback")},
            "edit_present_ns": operation["present_ns"], "before": before, "pending": pending,
            "result": visible, "target": target[0]["request"], "outcome": expected,
            "resource_present_ns": visible["epoch_ns"] - target[0]["epoch_ns"],
            "stage_relative_ns": {k: v["elapsed_ns"] - target[0]["elapsed_ns"] for k,v in events.items()}}
