"""V-05 3.1：只扩展已登记的编辑、长文与结构场景，不生成资源组合。"""
from __future__ import annotations

import hashlib

from check_m6_v05_records import checked_file, json_object, require
from m1_trace_record import sha256
from m6_async_seal import METHOD, FIND_METHOD
from m6_scroll_evidence import LIMITS
from m6_daily_evidence import plan as daily_plan
from validation_output import require_validation_path

# 两次按生成器文档的固定目录名生成所得。清单变更应先逐格复核，而非动态信任输入。
MANIFEST_SHA256 = "d1134e8bfc2badf16a5ff5d597bc75425d737b0c90ed69c235e125ec37ab2747"
N = 20
# 各性能格独立进程数；重复帧以及预热一律不算独立样本。
SCENARIOS = {
    "daily-edit-32k-cold-hot": "daily32", "daily-edit-128k-cold-hot": "daily128",
    "large-document-1m-cold-hot": "long", "large-document-5m-chinese-source": "chinese5",
    "structural-pressure-m1-profiles": "structure", "dense-entities-5m-mapping-budget": "budget",
    "source-threshold-default-equal": "equal4", "source-threshold-default-plus-one": "plus4",
    "source-threshold-configured-equal": "equal1", "source-threshold-configured-plus-one": "plus1",
    "cjk-edit-and-mapping": "unicode", "v06-valid-signature-prefix": "signature",
    "invalid-utf8-rejection": "invalid",
}
BEHAVIOR = {"budget", "invalid", "signature", "equal1", "plus1"}
SMOKE = (("equal4", "cold"), ("plus4", "cold"), ("structure-many-short-blocks", "cold"),
         ("long-visual", "cold"), ("long-source", "cold"), ("daily128", "cold"), ("unicode", "cold"))


def fixtures(manifest):
    root = require_validation_path(manifest.parent.parent)
    require(sha256(manifest) == MANIFEST_SHA256, "夹具清单偏离固定 3.1 计划")
    data = json_object(manifest)
    paths, cases = {}, []
    for row in data["scenarios"]:
        if row["id"] not in SCENARIOS:
            continue
        family = SCENARIOS[row["id"]]
        for name in ([row["sample"]] if isinstance(row["sample"], str) else row["sample"]):
            info = data["samples"][name]
            path = checked_file(root, info, name, {})
            require(path.stat().st_size == info["size_bytes"], "夹具大小不符")
            paths[name] = path
            cases.append((family, name, row))
    require(len(paths) == 17 and len(cases) == 18, "3.1 夹具覆盖不完整")
    return paths, cases


def edit_plan(family, key, name, scenario, original, scope):
    source = family in {"chinese5", "plus4", "plus1"}
    initial = "source" if source else "visual"
    mode, revision, final, content = initial, 0, 0, original
    threshold = (1 if family in {"equal1", "plus1"} else 4) * 1024 * 1024
    expected = "source-reason" if source else "visual"
    tokens, steps, hits, hit_text, edits = [], [], {}, {}, {}

    def step(token, label, stage, visible=True):
        tokens.append(token)
        steps.append([label, mode if visible else None, revision, stage])

    def switch():
        nonlocal mode
        mode = "source" if mode == "visual" else "visual"
        step("switch:" + mode, "switch-" + mode, "mode_switch")

    def find(query):
        pattern = query.encode()
        start = content.index(pattern)
        hit_text[str(len(steps))] = query
        hits[str(len(steps))] = [content.count(pattern), start, start + len(pattern)]
        step("find:" + query, "find", "find_processing")

    def scroll(where):
        step("scroll:3" if where == "scroll" else where, where, "scroll_dispatch")

    def edit(at, insert="X", old="", stale=False):
        nonlocal content, revision, final
        before = old.encode()
        require(content[at:at + len(before)] == before, "补丁目标不一致")
        content = content[:at] + insert.encode() * (2 if stale else 1) + content[at + len(before):]
        if mode == "source":
            step(f"position-source:{at}", "position-source", "source_position")
        edits[str(len(steps))] = [at, insert * (2 if stale else 1)]
        op = "replace" if old else "stale" if stale else "input"
        size = f"{len(before)}:" if old else ""
        step(f"{op}:{at}:{size}{insert}", "stale-result" if stale else op, "text_processing")
        # 两种模式的普通输入都只形成草稿，显式提交后版本才从 0 到 1。
        revision = 1
        if family in ("daily32", "daily128"):
            require(content[3:10] == b"Section" and at == 12, "跨块定位前置条件改变")
            step("cross-block:3", "cross-block", "block_commit")
        else:
            step("commit", "commit", "block_commit", False)
        final = 2

    change_threshold = family in {"equal1", "plus1"}
    if change_threshold:
        mode = "visual"
        step("open", "open", "queue_wait")
        step("set-threshold", "set-threshold", "settings_apply")
        mode = initial
        step("reopen", "reopen", "queue_wait")
    else:
        step("open", "open", "queue_wait")
    if family in ("daily32", "daily128", "unicode"):
        if family == "unicode":
            anchor = "ALINE_EDIT_TARGET：".encode()
            edit(content.index(anchor) + len(anchor), "新文", "原文")
            query = "ALINE_CJK_END"
        else:
            edit(12)
            query = "Section"
        find(query)
        switch()
        find(query)
        switch()
    elif family == "long":
        if key.endswith("-source"):
            switch()
        scroll("scroll")
        scroll("scroll-end")
        find("ALINE_V05_END")
        # 在编辑之前真正返回首屏，不能在末屏把文档头的内存变化当作输入呈现。
        scroll("scroll-start")
        edit(content.index("常规文档".encode()), stale=mode == "visual")
        find("ALINE_V05_START")
    elif family == "signature":
        switch()
    elif family == "equal4":
        switch()
        edit(12)
    elif family in {"plus4", "chinese5"}:
        edit(content.index(("中文性能" if family == "chinese5" else "常规文档").encode()))
        if family == "chinese5":
            scroll("scroll")
            scroll("scroll-end")
    elif family == "structure":
        for turn in range(2):
            if turn:
                switch()
            scroll("scroll")
            scroll("scroll-end")
            scroll("scroll-start")
    elif family not in ("equal1", "plus1"):
        raise ValueError("未知原生场景")
    condition = "m6-" + key
    ops = ";".join(tokens + ["undo-all"])
    warm = f"warm|{condition}|hot|0|fixture.md|warmup|{ops}|{expected}\n"
    cases = {t: (warm if t == "hot" else "")
             + f"measured|{condition}|{t}|1|fixture.md|perf|{ops}|{expected}\n"
             for t in scenario["temperature"]}
    settings = "[general]\nautosave = false\n"
    return {"sample": name, "scenario": scenario["id"], "condition": condition, "seal_method": METHOD, "find_method": FIND_METHOD,
            "fixture_sha256": hashlib.sha256(original).hexdigest(),
            "expected_edit_sha256": hashlib.sha256(content).hexdigest(),
            "temperature_scope": scope, "cases": cases, "steps": steps, "hits": hits, "hit_text": hit_text, "edits": edits,
            "scroll_surfaces": {"visual": LIMITS.get(name, "content"), "source": "content"},
            "threshold_bytes": threshold, "settings": settings, "change_threshold": change_threshold, "final_revision": final,
            "open_mode": initial.title(), "final_mode": mode.title(),
            "expect": "SourceReason" if source else "Visual",
            "open_behavior": "applied mode=source large-source" if source
                             else "applied mode=visual feedback=none",
            "performance": family not in BEHAVIOR}


def rejection_plan(family, name, scenario, prior, original, scope):
    # 先显示另一个已知文档，再用正常打开链请求错误输入；第一步不进入性能统计。
    reason = {"budget": "mapping-budget feedback=open_error.internal",
              "invalid": "invalid-utf8 feedback=open_error.decode"}[family]
    require(scenario["temperature"] == ["cold"], "拒绝对照必须是新进程、未打开过目标文档")
    condition = "m6-" + family
    case = (f"prior|{condition}|cold|0|prior.md|warmup|open|visual\n"
            f"measured|{condition}|cold|1|fixture.md|perf|open|reject-keep\n")
    return {"sample": name, "scenario": scenario["id"], "condition": condition,
            "fixture_sha256": hashlib.sha256(original).hexdigest(),
            "prior_sha256": hashlib.sha256(prior).hexdigest(),
            "expected_edit_sha256": hashlib.sha256(prior).hexdigest(),
            "temperature_scope": {**scope, "setup": "known-32KiB-prior-visual-document"},
            "cases": {"cold": case}, "steps": [["open", "visual", 0, "queue_wait"]],
            "hits": {}, "threshold_bytes": 4 * 1024 * 1024,
            "settings": "[general]\nautosave = false\n",
            "final_revision": 0, "open_mode": "Visual", "final_mode": "Visual",
            "expect": "RejectKeep", "open_behavior": f"rejected {reason} prior-intact",
            "performance": False}


def matrix_plan(manifest):
    paths, cases = fixtures(manifest)
    prior, base = daily_plan(manifest, "32KiB")
    profiles = {}
    for family, name, scenario in cases:
        if family in {"invalid", "budget"}:
            profiles[family] = rejection_plan(family, name, scenario, prior, paths[name].read_bytes(),
                                               base["temperature_scope"])
            continue
        keys = [family]
        if family == "signature":
            keys = [name]
        if family == "structure":
            keys = ["structure-" + name.split("-", 1)[1]]
        if family == "long":
            keys = ["long-visual", "long-source"]
        for key in keys:
            require(key not in profiles, "场景别名重复")
            profiles[key] = edit_plan(family, key, name, scenario, paths[name].read_bytes(),
                                      base["temperature_scope"])
    return paths, {"schema": "aline-m6-edit-matrix/v10", "fixture_manifest_sha256": MANIFEST_SHA256,
                   "minimum_independent_trials": N, "profiles": profiles, "pending_native": [],
                   "release_matrix_complete": False, "diagnostic_only": True}
