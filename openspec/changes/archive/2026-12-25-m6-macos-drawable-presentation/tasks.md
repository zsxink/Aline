# Tasks

实施顺序：先固定锁定 GPUI 的帧身份交接（第 1 组），再接 `aline-ui` 诊断帧记录（第 2 组），随后补脚本读取与唯一匹配（第 3 组），最后更新来源身份、独立审查并在当前 macOS 做一次原生闭环（第 4 组）。原始证据放 `logs/validation/m6-macos-drawable-presentation/`，仓库只保留可复跑资产与回填摘要。本轮只验证当前 macOS arm64、简体中文、已测 2× 与单测试窗口；其它平台不验证并保持未测。以下证据路径均相对该证据根。

## 1. 锁定 GPUI 的帧身份交接

- [x] 1.1 在 `vendor/gpui-pre-0.3.9/src/scene.rs` 增加非零 `u64` 诊断帧身份字段及受检读写方法，`Scene::clear` 必须清除；在窗口层增加只写下一帧的入口，`Window::present` 在一次 `platform_window.draw` 后消费并清除该身份。验证：新增单元测试覆盖设置/读取、`Scene::clear` 清空、重复读取不再返回；未启用路径的现有窗口测试与 `cargo test --workspace` 不回归。（证据：`crates/aline-ui/tests/scene_diagnostic_frame_id.rs`；`logs/validation/m6-macos-drawable-presentation/task-4.1/run-20261212-002518/workspace/test.stdout.log` 中 `diagnostic_frame_id_is_nonzero_single_use_and_cleared_with_scene` 与 `diagnostic_frame_label_has_stable_format` 通过。）
- [x] 1.2 在 `vendor/gpui-pre-apple-0.3.9/src/metal_renderer.rs` 的 `MetalRenderer::draw` 取得 drawable 且完成命令编码后，用锁定 `metal` 的 `set_label` 为该次 command buffer 设置 `aline-frame-<帧号>`；两条 present 分支共用该点，`render_to_image` 与 headless 分支不设标签。验证：标签格式纯函数单测与 `cargo check`；原生闭环（4.3）在 `metal-application-command-buffer-submissions` 的 `event-label` 实际读回该标签。（证据：`diagnostic_frame_label_has_stable_format` 通过；4.3 `alignment-switch-source.json` 与 `alignment-scroll.json` 分别从 Metal submission 唯一读回 `aline-frame-6`、`aline-frame-8`。）

## 2. aline-ui 诊断帧记录

- [x] 2.1 新增 `presentation_evidence` 模块，仅在 `ALINE_M6_PRESENTATION_EVIDENCE_DIR` 指向 `logs/validation` 内已存在目录时启用；按窗口记录 `frame_id`、单调耗时、UTC 采样、文档序号、版本、模式与视口，容量有上限，写盘离开绘制热路径并使用 create-new。验证：模块单测覆盖目录拒绝、容量截断、编号单调与输出行格式；正常启动不创建文件。（证据：`task-4.1/run-20261212-002518/workspace/test.stdout.log` 中 `presentation_evidence` 4 项通过；`task-2.2/run-20261212-001855/normal-startup/` 未生成 `presentation.tsv`。）
- [x] 2.2 在窗口渲染边界分配非零帧号并调用 GPUI 诊断入口；关闭或定时 flush 时只写新文件，未启用时不分配记录。验证：`cargo test -p aline-ui` 相关单测通过，`cargo clippy -p aline-ui --all-targets -- -D warnings` 无告警，真实窗口（4.3）产出的 `presentation.tsv` 帧号与 Metal 标签一一对应。（证据：`task-2.2/run-20261212-001855/cargo-test-aline-ui.log` 与 `cargo-clippy-aline-ui.log`；4.3 两个 alignment 记录的应用帧 6/8 与 Metal 标签 `aline-frame-6`/`aline-frame-8` 对应。）

## 3. 证据读取与唯一匹配

- [x] 3.1 在 `scripts/m1_trace_record.py` 的 `TABLES` 增加 `submissions: metal-application-command-buffer-submissions`，导出路径与既有表一致。验证：脚本自测覆盖新表映射与导出参数；`python3 scripts/m1_trace_record.py --self-test` 通过。（证据：`task-3.1/run-20261212-002127/m1-trace-record-self-test.log` 6/6 通过；最新自测 `task-3.3/run-20261212-012000/m1-trace-record-self-test.log` 6/6 通过。）
- [x] 3.2 在 `scripts/m6_mode_switch_trace.py` 增加 `presentation.tsv` 读取与“帧号 → 同 PID 唯一 submission → assignment/request/display”匹配；标签缺失、重复、错 PID、错 process 或无显示区间必须拒绝。验证：用既有真实 trace 表（`logs/validation/m6-v05-native/run-48nzy594/trace/`）离线重算与合成正反例自测通过，负例均返回非零。（证据：`task-3.2/run-20261212-002127/old-trace-export/` 四表导出；最新 `task-3.3/run-20261212-012000/m6-mode-switch-trace-self-test.log` 18/18 通过；`old-switch.stderr`/`old-scroll.stderr` 对旧记录均明确报“旧记录缺少 presentation.tsv”。）
- [x] 3.3 `match` 摘要加入应用帧记录的 `frame_id`、版本、模式与视口，并要求窗口内容帧的显示时刻与标签帧的显示区间一致；不一致或超过已登记误差时保持不可采信。验证：合成数据覆盖 switch-source 与 scroll 的接受/拒绝，旧无标签记录给出明确失败。（证据：`task-3.3/run-20261212-012000/m6-mode-switch-trace-self-test.log` 18/18 通过；4.3 `alignment-switch-source.json`/`alignment-scroll.json` 记录应用帧身份、视口、`metal_trace_match_interval_ns` 与 UTC/uptime 误差区间。）

## 4. 来源身份、独立审查与原生闭环

- [x] 4.1 修改 vendored 文件后重新计算逐文件与全树 SHA，同步更新 `vendor/PROVENANCE.json`、`scripts/engineering_policy.json` 与 `scripts/dependency_admission_policy.json` 的全部相关条目；验证：`python3 scripts/check_engineering.py` 与 `python3 scripts/check_workspace.py --output-dir <evidence>/workspace` 通过，vendor diff 仅包含本 change 登记的文件。（证据：`task-4.1/run-20261212-012500/check-engineering.stdout` 状态“依赖门禁通过”；同目录 `workspace/summary.json`；早期失败尝试保留于 `run-20261212-002518/check-engineering.log`，已由本轮成功重跑覆盖。）
- [x] 4.2 由独立审查核对回调生命周期、正常路径行为、证据可追溯性与锁定来源；验证：审查记录列出范围、结论与未决 finding，未决项为零后才继续。若发现必须修复项，先修复并复跑适用门禁。（证据：`task-4.2/run-20261212-011500/independent-review.md`，结论通过，未决 finding 0；3 项非阻塞限定/建议保留。）
- [x] 4.3 在当前 macOS arm64 用 `cargo build -p aline --release --locked` 锁定构建并登记二进制身份，按 design §2 重放一次首屏、切换与滚动；要求 `presentation.tsv` 的帧号在 Metal submission 中唯一出现，且 assignment、Core Animation 请求与显示器区间闭合。验证：`m6_mode_switch_trace.py match` 对已登记操作返回唯一匹配并记录时钟误差；不达标保持未完成并登记缺口。（证据：构建 `task-4.3/run-20261212-003859/build-identity.json`（commit `e104a23a90c31d1b47e3c9ab0807f0f70ba087be`，binary `65b8fcb6232fc665d56efe64b9346a160d367cd8617d9a6a8df2048da320e973`）；首屏/切换 `task-4.3/run-20261212-010550/alignment-switch-source.json`（app frame 6，source）；滚动 `task-4.3/run-20261212-010828/alignment-scroll.json`（app frame 8，visual）；两者 `match` exit 0、`evidence_linked=true`，并记录 UTC/uptime 误差区间与 1 ms TOC 不确定度；`task-4.3/run-20261212-003859/build-input-match.json` 复核 597 个 `.rs` 与 Cargo 清单均与构建源码清单一致（构建后的取证脚本修改不参与二进制）；两个采集目录的 `packaged-copy.json` 登记原始采集运行与副本边界。）
- [x] 4.4 回填 `docs/v1-validation-plan.md` 的 M6 分项与本 change 的任务状态，说明当前 macOS 适用范围、证据入口与未测平台；验证：`openspec validate --all --strict` 通过，文档不把单次闭环写成性能达标或其它平台证据。（证据：`docs/v1-validation-plan.md` 的 2026-12-12 M6 macOS 诊断帧闭环条目；`task-4.4/run-20261212-012800/openspec-validate.stdout` 显示 22 项通过、0 失败。）

## Workflow follow-up

- 先完成本 change 的原生闭环，再把结果接入 M6 V-05 任务 2.2；归档仍按开发流程 §2 执行，且不改变 V-05 预算冻结与三平台发布矩阵。
