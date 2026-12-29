# Design

## Context

`aline-ui/src/native_window/editable_input.rs` 的 `document_key` 先区分结构命令，普通 Enter 经 `InputIntent::LineBreak` 和 `InputView::step` 写入换行。已有 `line_break_and_following_input_share_the_source_site_until_commit` 使用 Source 模式，无法回答 Visual 下标题分块之后的续输问题。

`document/doc_core/checked_commit.rs` 的 `prepare_validated` 用 `rebound_extent` 从候选块匹配目标，未找到时可能关闭输入目标或拒绝下一目标。标题后的空行可能只在 Gap 中。`InputSite::rebound` 的普通 Visual 路径又检查块起点连续性。需区分「空行不属于任何块」和「正文已形成但起点变化」，并复现是否还有输入帧、焦点或时序问题。静态阅读尚不能确定实窗故障发生在哪一步。

quiet-md（`c0f13946`，源码直接观察）由 `src/editor/view.rs::on_enter` 进入 `crates/core/src/editor/core.rs::enter_here`，普通未折叠标题在末尾拆出 Text 并将选区指向新块起点。借鉴明确设置续写位置的行为。Aline 以源码选区定位，既不引入折叠标题分支，也不新建可写块树（决定 §25）。

`aline-ui/tests/document_editable.rs::editable_visual_input_rollover_in_gap_leaves_pending_group_intact` 已明确覆盖普通段落后输入两个 CRLF、跨组续输被拒且待定组完整的情形。它不是标题末尾一次 Enter 的样例。保留这个反例，只有可追溯到当前标题末尾换行、且新选区确实落在合法正文起点时才接续；不能把所有 Gap 都当成可写块。

## Goals / Non-Goals

换行后的目标可能是草稿内部、合法空行或新正文，三者对用户都要能直接续写。按引擎 §8.2 保留原分组及单区间补丁。不按字符串前缀模拟 Markdown 解析，不把所有 Enter 改成独立结构命令。

## Decisions

1. **以变更后的源选区为准。** DocCore 维护唯一草稿和历史。输入组未提交时允许新行留在同一草稿内，布局给尾部空行实际行高和光标位置。提交时以候选快照、受检选区和权限重验新目标，优先使用唯一合法正文块。若落在块外，复用 `aline-edit::is_blank_input_anchor` 验证零宽空行，不把分隔符算入原标题范围。用 `#`、`# `、`# 标题` 及 `#非标题` 分别校验输入，不依赖先前大纲已刷新。
2. **复用空行与输入接续机制。** 对照 `native_window/edit_actions.rs::VisualInputRestore` 和 `ReaderIndex::ensure_blank_input_row`。DocCore 在受检提交时给出可追溯的续写目标，窗口仅负责行可见、平台输入绑定与焦点。允许同一输入序列从标题转到已验证的新起点，禁止全局放宽原有起点检查。先检查现有候选是否能提供空行所需事实，必要时在 `aline-edit` 对候选解析做最小只读查询，独立复核消费方和失败语义。无反向依赖。
3. **保护首个按键。** 接续期间保留有效草稿输入路径，复用现有调度器按序交付可重验的输入意图。旧平台范围、旧文档或旧代次不能直接重放。提交或验证失败保全原草稿与源选区，重定位后再接续，不能靠固定延时、焦点重抢或强制提交化解竞争。组合确认只结算一次，取消不触发换行。

## Risks / Trade-offs

- 与仅插入换行相比，重绑需要验证快照、选区、行归属。用确定性时序覆盖提交前、提交中和刷新后，避免按键路径新增全文解析。保留 `aline-ui → aline-edit → aline-markdown → aline-buffer`，纯目标判断和平台绑定按原生命周期分别测试，无需第二套队列或新服务。
- 既有后文、CRLF 和文末空行容易混淆。以手写预期比较完整源码及保存字节，覆盖列表退出、源码换行、表格导航等对照。macOS 中文真机需单独验证候选与实际插入点，其他平台不推断。

## Migration Plan

无数据迁移。按输入目标判断、原生绑定的顺序接入，回退时一起撤回相互依赖的分支，保留回归样例。
