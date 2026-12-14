"""只读复算 2026-12-12 开始的 M6 3.1 macOS 基线；不采样、不修改、不追认无效试次。"""
from __future__ import annotations

from m1_trace_metrics import parse_tsv
from m6_daily_evidence import validate_probe
from m6_edit_matrix import (check_build, checkpoint, evidence_file, json_object, matrix_plan,
                            recompute, require, require_validation_path, schedule, sha256, trial_dir)


# (已通过数, 被拒 PID, 精确原因)。每个中断段必须在同一位置复现原拒收。
INTERRUPTED = "桌面未空闲 20 秒或无有效读数，停止采集"
REVIEWED = {
    1: (30, 12621, "提交早于应用渲染、乱序或越过操作屏障"),
    2: (53, 13608, INTERRUPTED),
    3: (102, 16514, "显示超出考虑时钟误差的操作边界"),
}
BINARY = "393fb48d8bcc508284ccd92c6ba184cba96a5baa7b0daebcf0df0ccff108acbb"
COMMIT = "e8d81d904d932f41518096c9d8775346f048f0e1"
CHECKPOINT = "890ce6ae0ed93d08da60cd1738b869a26944dbd128d835c3b9a5eb0eb138cf63"


def review_rejection(directory, job, reviewed, profile, build_path, build):
    _, pid, reason = reviewed
    failure = json_object(evidence_file(directory.parent, "rejected.json"))
    require(failure == {"job": list(job), "type": "ValueError", "error": reason}, "拒收原因不符")
    launch = json_object(evidence_file(directory, "launch.json"))
    require(launch["pid"] == pid and launch["binary_sha256"] == BINARY
            and launch["build_sha256"] == sha256(build_path)
            and sha256(evidence_file(directory, "spec.txt")) == launch["spec_sha256"], "拒收身份不符")
    validate_probe(parse_tsv(evidence_file(directory, "raw.tsv")), launch, profile)
    if reason == INTERRUPTED:
        # 干扰在应用退出后、导出轨迹前出现。不能补造事后的空闲读数。
        require(not any((directory / name).exists() for name in ("display-after.json", "exit.json", "trace"))
                and evidence_file(directory, "done").read_text() == "ok"
                and json_object(evidence_file(directory, "display-active.json"))["mode"]["pid"] == pid,
                "受干扰试次边界不符")
    else:
        try:
            recompute(directory, profile, job[1], build_path, build)
        except ValueError as error:
            require(str(error) == reason, "拒收原因未能复现")
        else:
            raise ValueError("已拒收记录不可追认")
    return failure


def replay():
    root = require_validation_path("logs/validation/m6-v05-performance-release-gate/task-3.1")
    build_path = require_validation_path(root / "isolated-release-v19/build-identity.json")
    build = json_object(build_path)
    check_build(build_path.parent, build, {})
    require(build["commit"] == COMMIT and build["binary"]["sha256"] == BINARY, "基线候选不符")
    _, plan = matrix_plan(require_validation_path(root / "fresh-fixtures/m6-fixtures/scenarios.json"))
    jobs = schedule(plan, "matrix")
    digest = sha256(build_path)
    plan.update(scope="matrix", jobs=[list(job) for job in jobs], build_sha256=digest)
    require(len(jobs) == 366, "计划不符")
    rows = {}
    for i in range(1, len(REVIEWED) + 2):
        segment = root / ("native-matrix-v19" if i == 1 else f"native-matrix-v19-s{i:02}")
        require(not segment.is_symlink() and json_object(evidence_file(segment, "plan.json")) == plan,
                "段计划不符")
        summary_path = evidence_file(segment, "checkpoint.json")
        end = REVIEWED[i][0] + 1 if i in REVIEWED else len(jobs)
        expected = {trial_dir(segment, job).parent.name for job in jobs[len(rows):end]}
        require({path.name for path in segment.iterdir()} == {"plan.json", "checkpoint.json"} | expected,
                "试次目录缺失或出现未登记尝试")
        failures = []
        for job in jobs[len(rows):end]:
            directory = trial_dir(segment, job)
            require(not directory.is_symlink() and not directory.parent.is_symlink(), "试次路径不符")
            profile = plan["profiles"][job[0]]
            if i in REVIEWED and job == jobs[end - 1]:
                failures.append(review_rejection(directory, job, REVIEWED[i], profile, build_path, build))
                continue
            require(not (directory.parent / "rejected.json").exists(), "未登记的拒收")
            row = recompute(directory, profile, job[1], build_path, build)
            require(row == json_object(evidence_file(directory, "diagnostic.json")), "逐操作复算不符")
            rows[job] = row
        result = checkpoint(plan, "matrix", jobs, rows, failures, digest)
        require(result == json_object(summary_path), "独立性、样本、分位或分段边界不符")
        print(f"第 {i} 段累计 {len(rows)}/{len(jobs)}，本段保留拒收 {len(failures)}", flush=True)
    require(sha256(summary_path) == CHECKPOINT and result["scheduled_subset_complete"]
            and list(rows) == jobs, "终态不完整或指纹不符")


if __name__ == "__main__":
    replay()
