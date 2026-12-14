"""从原始诊断重放 v25 / v26 菜单实验及 v27 先导；不混入验收。"""
import argparse
from pathlib import Path
import re

from m6_mac_capture import FOCUS_BUILD, evidence_file, json_object, require, require_validation_path, sha256
from m6_resource_candidate import candidate, one, IDENTITIES
from m6_scroll_evidence import geometry

DIAGNOSTICS = {
    25: ("39f08c2f8d9498aba41375ea3dbda021d86fc3b8", "0adf279b33d0eb4cc2b6097d3917c6abdfd94eefcb98dced794c4992de0d69cd"),
    26: ("cb9efb69d36f9754e8844ca97eea2e1ed5c4daf3", "39e56dddb482ac9456b81088962ebcafe2085008e6f3534aed19f845e33c9732"),
}
BUILDS = {
    25: "393bde433789c3878e83c21c8a845a621594113a105aa5aa7a8ab55da1800106",
    26: "98bc16894d9d6d714d3504239ed7b2c5e1a068143e030cf9e2a6448d060eddf4",
    27: FOCUS_BUILD,
}


def rejected(root):
    raw = evidence_file(root, "cold/raw.tsv").read_text()
    items = [dict(pair.split("=", 1) for pair in line.split("\t"))
             for line in raw.splitlines() if line.startswith("kind=op\t")]
    a, b = [r for r in items if r["op_index"] in ("23", "24")]
    require(a["behavior"].endswith(":0:content") and b["behavior"].endswith(":95:content"),
            "原始两次驻留高度不符")
    geometry(b, "content")
    try:
        geometry(a, "content")
    except ValueError as error:
        require(str(error) == "行未与视口相交或提示与预期不同", "拒收原因不符")
        print(root.name, "rejected", a["behavior"], b["behavior"])
        return
    raise ValueError("拒收未复现")


def replay(base, version):
    IDENTITIES.update(DIAGNOSTICS)
    bp, _ = candidate(base, version)
    require(sha256(bp) == BUILDS[version], "先导构建变化")
    suffixes = ["01", "02", "03", "03-b", "04"] if version == 26 else [f"{i:02d}" for i in range(1, 7)]
    for label in suffixes:
        root = base / f"pilot-v{version}-{label}"
        i = int(label[:2])
        sample = "valid-formula" if i % 2 else "valid-mermaid"
        phase = "control" if i < 5 else "render"
        if version == 26 and label in ("03", "04"):
            rejected(root)
            continue
        row = one(base, root, version, sample, phase, "cold")
        require(row == json_object(evidence_file(root, "receipt.json")), "先导复算与原始记录不符")
        data = json_object(evidence_file(root, "diagnostic.json"))
        op, = [op for op in data["operations"] if op["operation"] == "input"]
        t, r, d = op["trigger_epoch_ns"], op["frame"]["utc_ns"], op["display_epoch_ns"]
        timings = []
        for line in evidence_file(root, "cold/native.stderr").read_text().splitlines():
            if line.startswith("m6-accept"):
                a, b, c, e = map(int, re.findall(r"=(\d+)", line))
                if t <= a <= b <= c <= e <= r:
                    timings.append(c-b)
        require(len(timings) == int(version != 27), "输入和渲染间埋点不唯一或生产版混入诊断")
        print(root.name, sample, phase, "ns", timings, r-t, d-t)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, type=Path)
    parser.add_argument("--version", required=True, choices=tuple(BUILDS), type=int)
    cmd = parser.parse_args()
    replay(require_validation_path(cmd.base), cmd.version)
