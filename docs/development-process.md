# 开发流程

本文规定从现行产品/架构规范进入实现后的协作流程。产品范围以 [PRD](./v1-prd.md) 为准，技术约束以 [架构指引](./v1-architecture.md)、[引擎设计](./engine-design.md)、[架构规范](./architecture-guide.md) 及专项规范为准，验证证据以 [验证计划](./v1-validation-plan.md) 为准；本流程不替代这些规范，也不把计划当作已验证事实。

## 1. 开发阶段

按架构指引 §13 的 `M0 → M1 → M2 → M3 → M4 → M5 → M6` 顺序推进。M1 于 2026-11-13 按决定 §43 在 macOS arm64 范围收口；M2 于 2026-11-23 按[决定 §46](./decisions.md#46-2026-11-23-m2-阶段出口验收macos-arm64-范围)在当前 macOS arm64 范围通过最小出口，[`m2-editable-core`](../openspec/changes/archive/2026-11-23-m2-editable-core/tasks.md)、W4/W5 已完成验证、同步主规格并归档，M3 随后于 2026-11-24 完成当前 macOS arm64、中文 2× 范围的出口核对，[变更](../openspec/changes/archive/2026-11-24-m3-commands-and-tables/tasks.md) 已同步并归档。M4 又于 2026-12-03 按[决定 §47](./decisions.md#47-2026-12-03-m4-阶段出口验收macos-arm64-范围)在当前 macOS arm64、中文界面、已测 scale 2 范围通过出口，[变更](../openspec/changes/archive/2026-12-03-m4-plugins-and-themes/tasks.md) 已同步主规格并归档，M5 入口解锁。V-08 身份/事务方案的独立审查前置已通过，不再处于等待状态。2026-12-06，M5 按决定 §45 在当前 macOS arm64、简体中文、已测 2× 范围完成出口核对，[变更](../openspec/changes/archive/2026-12-06-m5-application-shell/tasks.md) 36/36，同步主规格并归档。M6 的 M5 开发阶段前置已满足，发布仍按三平台和 V 项矩阵验收。阶段出口仍按架构指引 §13 与验证计划逐项核对；OpenSpec 任务完成或归档不使 V 项、完整 AC、其他平台或发布门禁自动通过。

2026-12-25 按[决定 §52](./decisions.md#52-2026-12-25-m6-本机开发收尾与发布验证移交)完成 M6 当前 macOS arm64 开发收尾。[V1 发布验证](../openspec/changes/v1-performance-release-verification/tasks.md)继续跟踪性能门禁，正式阶段出口保留。

| 阶段 | 范围 | 交接要求 |
|---|---|---|
| M0 引擎地基 | 八 crate 骨架、工具/依赖门禁、catalog、无头引擎核心与基础映射/补丁/历史 | 架构 §13 M0 出口逐项有可复查证据；单独登记 V-01 目标、V-06/V-07 基础结果和未完成项 |
| M1 单文档只读 | 原生单窗只读渲染、点击映射、虚拟化、源码视图及相关平台/字体/性能验证 | M0 通过后开始；记录 macOS 实测和未覆盖平台，不扩大 AC 通过声明 |
| M2 可编辑核心 | 编辑、IME、撤销/重做、搜索、保存/自动保存、外改冲突与恢复的最小安全闭环 | M1 通过；开始前完成 V-08 身份/事务方案，出口覆盖 PRD 对应完整操作链 |
| M3 命令与表格 | 编辑命令、表格操作、HTML 原文编辑与格式化 | M2 通过；先冻结 V-07 样例，结构命令具有单步撤销或明确拒绝 |
| M4 插件与主题 | 插件公共契约、内置提供者、预览/导出、主题/设置 | M3 通过；验证插件启停回退、真实导出产物和完整主题行为 |
| M5 应用壳 | 标签、多窗、工作区、文件树、平台集成和逐 tab 生命周期 | M4 通过；按 V-01/V-08/V-09 逐平台验证 |
| M6 收尾 | 全量验收、性能/资源、打包与发布门禁 | 所有阶段出口及 V-01～V-09 发布阻塞产物完成，三平台门禁均有证据 |

后续阶段可以准备样本和调查风险，但不可绕过前置阶段的安全出口接入依赖功能。阶段完成需回填架构阶段状态和验证计划证据，明确通过项、失败项、未执行项、平台与环境。

## 2. OpenSpec 变更流程

OpenSpec 使用仓库根目录 `openspec/` 下的 `spec-driven` schema，所有新工件使用简体中文。`openspec/changes/` 管理**拟议变更**及其实现任务；`openspec/specs/` 保存主规格。[代码与架构执行规范](../openspec/CODE_STANDARDS.md)和[工程治理主规格](../openspec/specs/engineering-governance/spec.md)是后续实现必须遵循的工程基线，约束模块划分、抽象/模式和交付；现行产品、引擎与专项契约仍由对应 `docs/` 负责。工程主规格不是未确认提案，也不代替已有契约或验证证据。

1. **建立变更。**新增/改变用户可见行为、PRD/AC、跨模块契约、依赖/架构边界、阶段范围或验收方式时，先创建 OpenSpec change。说明背景、目标、非目标、影响阶段/文档、风险与可验收结果；对应需求按 capability 编写增量 spec，架构方案和任务拆解分别写入 design/tasks。
2. **核对基线。**提案必须引用现行规范的具体章节及决定记录。OpenSpec 与 `docs/` 有冲突时，暂停受影响实现，把冲突列为待裁决；OpenSpec 草案本身不能修改已确认契约。只需澄清的实现细节可以在变更设计中说明，不得借机扩大产品范围。
3. **评审后实施。**任务拆成可独立审查的步骤，先做纯逻辑机制，再做 UI；依赖准入、坐标、保真、错误/拒绝、文案和安全边界依对应规范验收。design 按执行规范 §3～4 写清模块/状态所有者、依赖方向、抽象及设计模式解决的问题、最简单方案、代价与验证；简单实现可明确沿用具体类型/函数。模块拆分按职责和生命周期，行数只作复核信号。若实施中需求或契约发生变化，先更新提案/spec/design/tasks 并重新评审，再继续依赖该变化的代码。
4. **验证并回填。**按 Rust 规范及变更任务执行适用检查，记录命令、结果和环境。将已确认/实现的规范正文回写到对应 `docs/`；将实验结果回填 `docs/v1-validation-plan.md`。不能用生成代码、测试通过或 OpenSpec archive 替代平台实验或阶段出口。
5. **归档。**只有实现及适用验证完成、delta 同步至主规格并校验、文档回填一致后才 archive OpenSpec change。归档记录是变更历史，不是现行规范的第二份权威副本。工程规则变更同步 CODE_STANDARDS、工程治理主规格和相关现行文档；主规格不把未实施门禁写成已启用。

不改变产品行为/规范的局部实现修复，可使用短任务直接实施，但仍需关联阶段、需求/缺陷和验证结果；若发现规范缺口或行为分歧，应先转为 OpenSpec change。

## 3. 单项实现的执行顺序

1. 阅读 AGENTS.md 的文档地图、OpenSpec 代码与架构执行规范及工程治理主规格；依据工作范围再读 PRD、架构、引擎、架构/Rust 及相关 UI/插件/主题规范。直接实施的局部修复同样适用这些工程约束。
2. 定位所属 M 阶段、PRD AC、架构模块和验证计划 V 项；未能定位时先澄清规范归属，不自行创造验收口径。
3. 写清输入、输出、状态所有者、拒绝/失败/取消语义、兼容边界和应覆盖的样例。新增依赖先过依赖准入；新引擎机制先用纯逻辑测试表达不变量，再接 UI。
4. 实现最小闭环，维护者边界和源码真源约束优先；同步更新 OpenSpec 工件及权威规范/验证记录。
5. 运行适用的检查并记录证据。M0 workspace 建成后，采用 AGENTS.md 列出的 fmt、clippy、test 命令；在 Cargo workspace 尚未建立前，不声称这些命令已通过。
6. 复核工程治理场景、架构规范检查组、Rust 规则矩阵、PRD AC 和阶段出口；新增/修改自动守卫须以正例和最小违规反例证明有效，重要架构/API/安全/并发/重构按 AGENTS 路由独立审查。记录人工检查与自动化盲区，确认无越界行为、未记录的平台缺口或未回填文档后，才完成该变更。

提交使用 Conventional Commits 和 AGENTS.md 的 scope 规则。CodeGraph 用于代码存在后的符号/调用关系探索；重构或新增代码后运行 `codegraph sync`，并在提交前确认 `codegraph status` 无陈旧索引。CodeGraph 索引数据库为本机生成物，不提交。

### 3.1 研究采纳与工程实践落点（2026-11-05）

[决定 QMD-01](./decisions.md#25-2026-11-05-quiet-md-工程实践采纳qmd-01) 已把 [quiet-md 调研](./quiet-md-study.md) 中不改变产品契约的工程/验证方法回写现行规范；治理 delta 已并入已归档（2026-11-13）的 OpenSpec change [`m1-single-window-readonly`](../openspec/changes/archive/2026-11-13-m1-single-window-readonly/proposal.md)，该部分只记录方法与边界，不批准任何 W 项。下列 W0～W7 在研究时是**工作分解与建议顺序**；2026-11-08 用户要求继续 W1～W7 实施，W1/W2/W3/W6/W7 已完成并归档，W4/W5 已于 2026-11-23 随 M2 macOS 范围收口并归档。该实施授权不批准新增依赖、vendor 或降低验收标准；W4/W5 的 M2 身份/事务独立审查前置已满足；本轮平台范围及剩余完整验收缺口见决定 §45/46 和验证计划。

| 工作流 | 落点与阶段 | 前置/边界 |
|---|---|---|
| W0 治理门 | 每个工作流拆成可独立验收的 OpenSpec change，先写范围、非目标、证据表 | 用户批准对应 change；研究文档不是第二权威 |
| W1 离屏视觉证据 | M1 补充证据；先做依赖准入与能力 spike | 锁定 GPUI 的 `test-support` feature、`gpui_macos` 平台实现与 `image` 未准入不引入；不替代真实窗口/IME/平台证据 |
| W2 中文排版与字体 | M1 字体实验与 V-04；先测量后决定是否 vendor | 不直接移植 quiet-md 的 GPUI 0.2.2 补丁，不先 fork 三个 gpui-pre 包 |
| W3 引擎随机不变量 | M1 可并行；M2/M3 扩展 | 只加测试与确定性 RNG，不加生产依赖；默认 seed/步数按 CI 时间立项 |
| W4 保存/恢复/外改 | M2；对应 SAFE-04/05/07/08、V-08 | 1 秒自动保存与 10 秒恢复分开；不在 M1 提前实现半套 |
| W5 IME 与输入 | M2；TA-01/ED-01、V-07 | 真实中文输入法证据不能被纯状态机或模拟替代 |
| W6 语义 token | M1 小步；M4 完整 | 不改视觉与主题包 schema；不挤占 M1 关键路径 |
| W7 工程门禁/性能/文档 | 持续；服务 M1 任务 7.1 与 V-05 | 不另建第二套门禁；性能报告字段按 R-11-01/S-14-03 |

当前独立 change 索引（归档不表示完整平台或 V 项通过）；W1/W2/W3/W6/W7 于 2026-11-13 归档，W4/W5 于 2026-11-23 按当前 macOS 范围完成并归档：

| 工作流 | Change |
|---|---|
| W1 | [`m1-visual-evidence-spike`](../openspec/changes/archive/2026-11-13-m1-visual-evidence-spike/tasks.md) |
| W2 | [`m1-cjk-typography-font-evidence`](../openspec/changes/archive/2026-11-13-m1-cjk-typography-font-evidence/tasks.md) |
| W3 | [`engine-fuzz-invariants`](../openspec/changes/archive/2026-11-13-engine-fuzz-invariants/tasks.md) |
| W4 | [`qmd-w4-persistence-recovery`](../openspec/changes/archive/2026-11-23-qmd-w4-persistence-recovery/tasks.md) |
| W5 | [`qmd-w5-native-ime-input`](../openspec/changes/archive/2026-11-23-qmd-w5-native-ime-input/tasks.md) |
| W6 | [`m1-ui-semantic-tokens`](../openspec/changes/archive/2026-11-13-m1-ui-semantic-tokens/tasks.md) |
| W7 | [`m1-engineering-evidence-gates`](../openspec/changes/archive/2026-11-13-m1-engineering-evidence-gates/tasks.md) |

- 随机测试失败必须留下可复跑的 seed、步号、操作日志和最小输入；最小输入整理成正式夹具后提交，原始日志只留 `logs/validation/`。不得用测试辅助函数把已知语义丢失规范化后当作通过。
- W1/W2/W3/W6/W7 已在 M1 范围完成并归档（2026-11-13）；W4/W5 已在 M2 当前 macOS 范围完成并归档（2026-11-23），其 V-08 身份/事务方案前置已通过独立审查。M4 已于 2026-12-03 按[决定 §47](./decisions.md#47-2026-12-03-m4-阶段出口验收macos-arm64-范围)在当前 macOS arm64 范围通过出口并归档：完整主题行为按本版范围交付，本版不发布自带字体导入（后续若发布须另立依赖准入裁决），vendor 与新依赖未在 M4 引入；其他平台和完整 V 项继续按验证计划取证。
- W2 实测后的最小修复准备另由 [`m1-cjk-linebreak-core-fix`](../openspec/changes/archive/2026-11-13-m1-cjk-linebreak-core-fix/tasks.md) 承接；用户方向决定见[决定 §28](./decisions.md#28-2026-11-09-w2-中文断行最小修复准备)，具体来源准入与修复实测尚未完成。
- 2026-11-12：[决定 §35](./decisions.md#35-2026-11-12-m1-剩余七项裁决与受控失败实验) 对 W2 的「先测量后决定是否 vendor」给出结论——M1 接受中文避头尾已知限制、vendor 推到 M2 出现 caret/IME 后重新评估，`m1-cjk-linebreak-core-fix` 以 evidence-only 收尾。上表 W2 行的「先测量后决定」与「不先 fork 三个 gpui-pre 包」仍然成立；M2 若决定 vendor，仍须重走依赖准入与具体裁决。

- 2026-11-12 追加更正（决定 §36）：上条「`m1-cjk-linebreak-core-fix` 以 evidence-only 收尾、vendor 推到 M2」的执行边界已被决定 §36 推翻——生产树已接入 `vendor/gpui-pre-0.3.9` 与 `[patch.crates-io]`，来源、全树摘要与 8 文件身份由策略资产登记并在每次门禁重算。W2 行的其它原则，以及「变更来源仍须重走依赖准入与具体裁决」不变。
- 2026-11-19 状态更新：V-08 身份/事务方案独立审查已通过，W4/W5 已进入实现（不再是「等待 M2 前置」）。W4 当前 12/14，未完成 2.2 平台故障注入与其他平台、5.2 真实 macOS 中文 UI 操作链；W5 当前 6/13，真实窗口已取得组合期拒绝、平台自然提交、查找面板逐项/替换分项，但菜单借焦、窗口失活、IME 取消、候选窗几何、跨虚拟滚动与三平台未测。任务勾选或分项证据不使 V-07/V-08 整项通过，阶段出口仍按架构 §13 与验证计划判定。
- quiet-md 的数值、平台能力、vendor 补丁和测试覆盖只能作为待核对线索，不能直接写成 Aline 设计值或验收证据；引用时标明“参考/待验证”。
- 工作流若改变验收方式、依赖图、跨模块契约或阶段范围，先更新 OpenSpec change 与相应现行规范，再写依赖该变化的代码；研究文档中的建议 change 名称不自动生效。

## 4. 当前启动清单

- [x] 初始化 OpenSpec `spec-driven`，工件语言 zh-CN，配置 Codex 工作流技能。
- [x] 初始化代码与架构执行规范及工程治理主规格，接入 AGENTS、OpenSpec 工件规则与 apply/archive 指引；本地自动工程门禁已建立，完整出口仍待复核。
- [x] 初始化 CodeGraph，建立文档/原型现状的初始索引；代码开始后增量同步。
- [ ] 完成 M0 出口：已有八 crate、门禁与 catalog；按[原任务表（已归档）](../openspec/changes/archive/2026-11-02-m0-engine-foundation/tasks.md)继续复核，不能以实现勾选替代验收。实施依赖顺序为工具/准入 → workspace/守卫/catalog → 坐标/身份 → source保真 → buffer补丁/历史 → 解析/映射 → edit拒绝/事务 → DocCore输入组 → 全量出口，不重新执行已核实工作。
- [ ] 证实 M0 门禁、引擎核心与基础样例后，逐项更新验证计划和架构 M0 出口。
- [ ] M1 前完成原生 macOS 首轮验证；Windows/Linux 按验证计划后续取证，不以 macOS 结果代替。

本清单是执行入口，不代表任何未勾选工作已完成，也不改变架构 §13 和原任务表的准入要求。

2026-11-02 用户验收裁决：M0 任务与 E1–E7 记为验收通过；本清单未勾选项保留为证据缺口，不因裁决写成已验证。

## 5. 仓库产物与提交边界

仓库优先保存代码、可复现验证资产和维护所需的当前知识。2026-11-01 收紧原“可提交 `.md` 报告”的约定：文件扩展名不决定保留价值，Agent 每轮运行不产生一套入库文档。本节规范存放与交接，不降低测试、独立审查或阶段出口要求。

| 内容 | 保留与提交规则 |
|---|---|
| 代码、构建配置、依赖锁、CI | 提交至对应源码与工程目录 |
| 单元/集成测试、门禁与复现脚本 | 提交至 crate 测试目录及 `scripts/`；给出前提、命令和预期，失败返回非零 |
| 独立金样、最小失败输入、固定 seed、必要测试资源 | 提交至对应测试目录、`crates/*/tests/fixtures` 或 `scripts/fixtures`；人工审查预期，不把实现输出直接确认为金样 |
| 现行规范、必要决定、OpenSpec 工件 | 更新既有入口；proposal/spec/design/tasks 按流程保留，不另复制一套实现报告 |
| 阶段/平台/手工验证结论 | 必要环境、步骤、观察、结果与缺口的简短摘要回填验证计划；日常测试结果写 PR/提交说明或交付消息 |
| Agent 过程与原始运行输出 | 不提交；即使是 Markdown、CSV、JSON、截图或压缩包也相同 |

### 5.1 本地运行产物

- stdout/stderr、command JSON、环境快照、metadata/tree dump、扫描清单、覆盖率/性能原始数据、截图、执行时生成的夹具副本、临时探针及 Agent brief/分析/逐轮 report/review，统一写 `logs/validation/<任务>/<运行编号>/`。验证脚本默认创建唯一运行目录，显式输出目录也必须位于 `logs/validation/`；CI 同样遵守。测试自身的隔离文件工作区可用系统临时目录，构建缓存留 `target/` 或系统临时目录且不得写进 `logs/validation/`；当前交接另按 §5.2 放 `tmp/`。
- 通用门禁统一由 `scripts/check_workspace.py --output-dir logs/validation/<任务>/<轮次>` 进入，子检查写入同一轮次目录；不裸跑 `check_lints.py` / `check_engineering.py` 等子脚本生成散落的默认 `run-*`。
- 每类通用门禁原始输出最多保留最近一次成功运行；结论回填后，旧 `run-*`、空目录、0 字节 stdout/stderr 与遗留构建缓存由 `scripts/prune_validation_logs.py` 回收。脚本默认 dry-run，`--apply` 才删除；被 tracked 文档/OpenSpec 引用、近 7 天运行及当前任务目录默认保留。
- 调试与审查期间保留所需输出，结束后可清理，不永久保留每次成功运行。仍在调查的失败或争议、阶段验收依赖的原始证据，完成核对与摘要迁移前保留。CI 产物采用有限保留期，不回灌 Git。
- 本地记录经 `scripts/evidence_paths.py` 归一化；文档使用仓库相对路径或占位符，不记录本机绝对路径、正文或敏感信息。
- 本地日志不能成为他人复跑的必要输入。有回归价值的探针先整理成正式测试/脚本，提交最小输入与独立预期；不可自动复现的实验保留必要摘要。缺失旧证据就注明不足，不补造历史。

### 5.2 当前交接只留一份

需要换会话时，在不追踪的 `tmp/<任务>-resume.md` 维护一份当前交接，小修复无需专门创建。只写目标与当前状态、代码/任务入口、必要决定、最新适用验证命令/前提/结果、未解决问题、明确下一步；不按 Agent、日期或轮次新增副本。

注明 HEAD 与实际 diff 范围，区分历史报告和当前事实；独立审查保留范围、结论及未解决 finding。任务勾选继续维护原 OpenSpec tasks，永久规则与已确认决定回写规范，交接不成为第二份权威文档。新任务只需交接、原 tasks 和相关规范；历史细节按需从 Git 读取，不恢复整套报告目录。

### 5.3 存量整理与提交检查

2026-11-01 按用户要求清理 `docs/validation/`、`docs/maintenance/` 的过程材料：持久决定迁入 `docs/decisions.md`，实际验收状态留在验证计划，进行中 M0 工作合并到本地临时交接；已迁入测试/脚本目录的可复现资产继续保留。旧报告按需从 Git 历史查阅，不改写历史，不为清理再生产逐文件审计报告。

`.gitignore` 默认忽略上述旧过程目录、`logs/` 与本地临时目录，阻止重新生成并提交；不使用 `git add -f` 绕过。文档放入现有职责入口，不因需要交接就新建跟踪文档。

提交前检查 `git status --short`、`git diff --stat` 和暂存差异：新增文件必须属于代码、可复现验证资产、现行规范/决定或必要 OpenSpec 工件。忽略规则只按路径防护，文件内容与重复文档仍须人工审查。纯文档/忽略规则调整执行文档和引用检查；Rust 变更仍执行原有完整门禁。
