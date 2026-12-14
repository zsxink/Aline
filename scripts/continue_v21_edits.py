"""同一 v21 的编辑补采；只接受已复核且能逐一复现的拒收。"""
import argparse
import time

from evidence_paths import write_json
from m6_edit_matrix import (capture, checkpoint, evidence_file, json_object, matrix_plan, recompute, require,
                            require_validation_path, save_checkpoint, schedule, sha256, trial_dir)
from m6_resource_candidate import candidate

# 原试次内容不可修改，目录和检查点的精确身份随复核记录。
REVIEWED = [
    (230, 57430, "trace-timeout", "7fc3c35796a6cafa0ccfccdbb2ee81d63ff048a4e0adf51d4065857a41d77a7d", "388923660a9353ae9afb817d1116c77c6b14bf622874b3dfb010060c41157870"),
    (345, 62137, "提交早于应用渲染、乱序或越过操作屏障", "7dc43492fae0d8e2ec16c9d49e5c836986eb34bfe4a805faa8014625ef5344b4", "cb3f269dffb7dcc26022b9704520d97e4809fcf076f5d84bb280b22962089e6e"),
]


def segment(base, i):
    return base / ("v21-edit-matrix" if i == 0 else f"v21-edit-s{i + 1:02d}")


def main(args):
    base = require_validation_path(args.base)
    bp, build = candidate(base, 21)
    paths, plan = matrix_plan(require_validation_path(base/"v21-edit-fixtures/m6-fixtures/scenarios.json"))
    args.scope = "matrix"
    jobs = schedule(plan,args.scope)
    digest = sha256(bp)
    plan.update(scope=args.scope, jobs=[list(job) for job in jobs], build_sha256=digest)
    require(len(jobs)==366, "编辑矩阵缺项")
    rows = {}
    for n in range(len(REVIEWED) + int(args.replay)):
        root = segment(base, n)
        require(not root.is_symlink() and json_object(evidence_file(root,"plan.json")) == plan, "段计划缺失")
        saved = evidence_file(root,"checkpoint.json")
        failed = n < len(REVIEWED)
        end = REVIEWED[n][0] if failed else len(jobs)
        require({path.name for path in root.iterdir()} == {"plan.json","checkpoint.json"} |
                {trial_dir(root,job).parent.name for job in jobs[len(rows):end+int(failed)]}, "试次缺失或多余")
        for job in jobs[len(rows):end]:
            d = trial_dir(root,job)
            require(not d.is_symlink() and not d.parent.is_symlink() and not (d.parent/"rejected.json").exists(), "未登记拒收")
            row = recompute(d, plan["profiles"][job[0]], job[1], bp, build)
            require(row == json_object(evidence_file(d,"diagnostic.json")), "复算失败")
            rows[job] = row
        fail = []
        if failed:
            _, pid, reason, checkpoint_hash, raw_hash = REVIEWED[n]
            job = jobs[end]
            d = trial_dir(root,job)
            launch = json_object(evidence_file(d,"launch.json"))
            record = json_object(evidence_file(d.parent,"rejected.json"))
            require(launch["pid"] == pid and launch["build_sha256"] == digest and
                    sha256(saved) == checkpoint_hash and sha256(evidence_file(d,"raw.tsv")) == raw_hash, "拒收身份不符")
            if reason == "trace-timeout":
                from m1_trace_metrics import parse_tsv
                from m6_daily_evidence import materialize, validate_probe

                profile = plan["profiles"][job[0]]
                validate_probe(parse_tsv(evidence_file(d, "raw.tsv")), launch, profile)
                exited = json_object(evidence_file(d, "exit.json"))
                require(record["job"] == list(job) and record["type"] == "TimeoutExpired"
                        and record["error"].endswith("timed out after 60 seconds")
                        and "m1_trace_record.py" in record["error"]
                        and evidence_file(d, "done").read_text() == "ok"
                        and evidence_file(d, "spec.txt").read_text() == materialize(profile, job[1], d)
                        and sha256(evidence_file(d, "spec.txt")) == launch["spec_sha256"]
                        and json_object(evidence_file(d, "trace.recording.json"))["pid"] == pid
                        and exited["exit_code"] == 0 and exited["pid"] == pid
                        and exited["binary_sha256"] == build["binary"]["sha256"] == launch["binary_sha256"]
                        and sha256(evidence_file(d, "memory/measured.final.bin")) == profile["expected_edit_sha256"]
                        and sha256(evidence_file(d, "fixture.md")) == profile["fixture_sha256"]
                        and "Target app exited" in evidence_file(d, "trace.stdout").read_text()
                        and not (d/"trace.done.json").exists(), "并非已复核的采集器退出超时")
                fail.append(record)
            else:
                require(record == {"job":list(job), "error":reason, "type":"ValueError"}, "错误记录不符")
                try:
                    recompute(d, plan["profiles"][job[0]], job[1], bp, build)
                except ValueError as error:
                    require(str(error) == reason, "原拒收无法复现")
                    fail.append(record)
                else:
                    raise ValueError("原拒收意外通过")
        require(checkpoint(plan,args.scope,jobs,rows,fail,digest)==json_object(saved), "分段数据不一致")
        print("verified",n+1,len(rows),len(fail),flush=True)
    if args.replay:
        require(len(rows) == 366,"未完成")
        return
    args.max_launches = len(jobs) - len(rows)
    root = segment(base,len(REVIEWED))
    root.mkdir()
    write_json(root/"plan.json", plan)
    save_checkpoint(root, checkpoint(plan,args.scope,jobs,rows,[],digest))
    capture(args,root,plan,jobs,paths,bp,build,time.monotonic()+10800,rows)
    require(len(rows)==366,"时间不足，保持未完成")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--replay",action="store_true")
    mode.add_argument("--native-idle",action="store_true")
    main(parser.parse_args())
