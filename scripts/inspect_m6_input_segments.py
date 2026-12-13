"""4.2 首次暂停后的只读定位，保留全部输入首显时延；非重新选择样本。"""
from m6_mac_capture import (segment, REVIEWED, json_object, sha256, require, evidence_file,
                            batch, require_validation_path, recover, hash_value)
from m1_trace_metrics import parse_tsv, _pairs, _thread_belongs_to, _longest_busy, MAIN_IDENT, WAIT_IDENT
from m6_daily_evidence import validate_probe, trace_inputs
from statistics import median
from pathlib import Path
import csv
import sys
import json


def intervals(toc, tables, lo, hi):
    pid = toc["pid"]
    def selection(name, pattern):
        completed, omitted = _pairs(tables["runloop"]["rows"], name, pattern)
        def owner(r):
            return r["is-main"]["fmt"] == "Yes" and _thread_belongs_to(r["thread"]["fmt"], pid)
        require(not any(owner(row) and lo < int(row["timestamp"]["raw"]) < hi for row in omitted), "主循环记录缺口")
        return [(r["start"],r["end"]) for r in completed if owner(r["start_row"]) and owner(r["end_row"])
                and lo < r["end"] and hi > r["start"]]
    waiting = selection("waiting_for_events", WAIT_IDENT)
    pieces = []
    for a, b in selection("individual_iteration", MAIN_IDENT):
        _, spans, _ = _longest_busy(a, b, [(u,v) for u,v in waiting if u < b and v > a])
        pieces.extend((max(lo,x),min(hi,y)) for x,y in spans if x < hi and y > lo)
    return sorted(pieces)


def split(base, i, row, guard):
    part = segment(base, "asset", sum(i >= rec[0] for rec in REVIEWED["asset"]))
    root = part / f"{part.name}-{i+1:03d}"
    raw = json_object(evidence_file(root, "diagnostic.json"))
    require(row["diagnostic"] == sha256(root / "diagnostic.json") and guard["part"] == part.name, "原始身份不符")
    d = root / row["temperature"]
    op, = [v for v in raw["operations"] if v["operation"]=="input"]
    before = raw["operations"][op["op_index"]-1]
    launch = json_object(d / "launch.json")
    require(guard["clock_ns"] < launch["spawn_epoch_ns"] == row["start"], "准入顺序不符")
    gate, events, _ = validate_probe(parse_tsv(d / "raw.tsv"), launch, json_object(root / "profile.json"))
    event, = [r for r in events if r["op"]=="input"]
    toc, tables = trace_inputs(d, launch["pid"], gate)
    origin = toc["start_epoch_ns"]
    t = op["trigger_epoch_ns"]
    frame = op["frame"]["utc_ns"]
    m = op["metal"]
    commit = origin + m["commit_trace_ns"]
    request = origin + m["request_trace_ns"]
    show = op["display_epoch_ns"]
    require(t < frame < commit < request < show and show-t == row["edit_present_ns"], "可见帧时序异常")
    parts = intervals(toc, tables, t-origin, show-origin)
    busy = sum(max(0,min(b,frame-origin)-a) for a,b in parts)
    longest = max((max(0,min(b,frame-origin)-a) for a,b in parts),default=0)
    with (d / "resources.tsv").open() as f:
        previews = list(csv.DictReader(f, delimiter="\t"))
    epochs = {v["stage"]:int(v["epoch_ns"]) for v in previews if v["request"]=="1"}
    require(epochs["adopt"]<t and before["operation"]=="scroll-start", "并非空闲对照")
    return dict(number=i+1, pid=row["pid"], sample=row["sample"], input_ns=show-t,
                engine_ns=op["stage_duration_ns"], to_root_ns=frame-t,
                engine_end_to_root_ns=frame-int(event["stage_text_processing_finished_epoch_ns"]),
                pre_root_busy_ns=busy, pre_root_longest_ns=longest, root_to_commit_ns=commit-frame,
                commit_to_request_ns=request-commit, request_to_display_ns=show-request,
                previous_to_trigger_ns=t-before["display_epoch_ns"], prior_adopt_ns=t-epochs["adopt"],
                frame=op["frame"]["frame_id"], candidates=op["candidate_frames"], dropped=op["not_presented"],
                preflight=guard, diagnostic_sha256=row["diagnostic"], trace_sha256=row["trace"])


def main(base):
    args = batch(base, "asset")
    _, rows = recover(base, "asset", args)
    require(len(rows)==63, "只核验首次暂停检查点")
    guards = [json.loads(line) for line in (base / "batch-admission.jsonl").read_text().splitlines()]
    index = {(g["part"],g["index"]):g for g in guards}
    result = []
    for i,row in enumerate(rows):
        if row["phase"] == "control":
            part = segment(base,"asset",sum(i>=r[0] for r in REVIEWED["asset"]))
            result.append(split(base,i,row,index[part.name,i]))
    for r in result:
        print(r["number"],r["sample"],*[round(v/1e6,3) for k,v in r.items() if k.endswith("_ns")],
              round(r["preflight"]["load"],2),r["preflight"]["cpu_idle_percent"],len(r["dropped"]), file=sys.stderr)
    print(json.dumps(dict(status="partial",accepted=63,counts_excluded=len(REVIEWED["asset"]),
                          reviewed=REVIEWED,rows=result,hash=hash_value(result)),indent=2,ensure_ascii=False))


if __name__ == "__main__":
    main(require_validation_path(Path(sys.argv[1])))
