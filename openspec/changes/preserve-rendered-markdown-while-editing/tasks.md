# Tasks

## 1. 对齐可视化编辑范围（EDIT-03、IMAGE-06、MD-05、CODE_STANDARDS §1/6）

- [ ] 1.1 按用户确认的范围将设计中的现行差异逐项回写 `docs/decisions.md`、`docs/v1-prd.md` §2/3/5/8、`docs/ui-spec.md` §6～8、`docs/engine-design.md` §2/7/10/11 与 `docs/v1-architecture.md` §5/13/15。核对普通点击、专用对象、显式原文入口和发布门禁，保留历史证据原意。
- [ ] 1.2 固化标题、引用列表、强调、链接、未闭合标记和混排对象的独立源码预期及点击前后可见结果，对照 `ui/editable-document` 各场景确认样例可区分整块显露、仅改颜色和真正保留排版。

## 2. 建立受检的可编辑边界（engine/markdown、R-3～5/12、S-5/7/12）

- [ ] 2.1 先在 `aline-markdown` 补语法边界两侧、链接标签和隐藏地址、实体、转义、合成片段、ZWJ、反向选区、旧身份及预算不足的失败样例。用手写源范围分别断言点击、移动、选择和实际覆盖，不用待测映射生成预期。
- [ ] 2.2 实现绑定当前快照的局部编辑投影与最小边界查询，记录身份、字素上下文和错误语义。运行 `cargo test -p aline-markdown`，复核阅读与恒等投影契约不变，跨 crate 导出均有实际消费方。
- [ ] 2.3 在 `aline-edit` 与 DocCore 验证文字替换、隐藏源码保全、格式切换、跨块选择及保护区拒绝。用 `cargo test -p aline-edit` 和 `cargo test -p aline-ui --test document_editable` 比较单区间提交、撤销重做、方向选区、草稿和保存字节。

## 3. 接入可视化正文和平台输入（ui/editable-document、ui/native-input、R-6～8/10/13）

- [ ] 3.1 先扩展 `native_input_coordinates` 测试，区分阅读、可编辑和源码投影。接入平台范围、文字查询、移动、删除及组合替换，验证跨投影同数值、半代理对、旧草稿和过期回调均拒绝且无副作用，保留原有拒绝测试。
- [ ] 3.2 接通段落、标题、强调、链接的排版和可见选区，再接引用、列表及任务项。对比点击、续输、封口和离块各帧的文字、缩进、样式与折行。复测标题回车、容器首字、静态光标和激活恢复。
- [ ] 3.3 验证链接弹窗及修饰键、图片与公式专用入口、表格、代码、HTML 原文、脚注、隐藏命中和 Source 切换。运行 `cargo test -p aline-ui`，检查被替代的整块原文绘制分支及调用方，仅保留确有消费者的源码与专用路径。
- [ ] 3.4 对输入中的重解析、主题切换、滚动和关闭注入延迟，断言最新内容可见且旧回调无法写入。按 V-05 在长文档核对输入与重排开销，记录复现条件和未测项至 `docs/v1-validation-plan.md`，检查高频路径无全文解析。

## 4. 集成验收（AC-01～05/08～10、CODE_STANDARDS §6）

- [ ] 4.1 在 macOS arm64 简体中文 2× 原生窗口核对点击前后排版、候选定位、组合确认与取消、失焦回窗、保存重开及未编辑字节。按实际结果回填 `docs/v1-validation-plan.md` V-01/04/07/09，列出其他平台和缩放缺口，原始证据仅留 `logs/validation/`。
- [ ] 4.2 独立审查输入映射、公开接口、拒绝与历史兼容性，核对双语 catalog 和主题约束，记录 `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 与 `openspec validate --all --strict --no-interactive` 的实际结果。
