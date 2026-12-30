# Tasks

## 1. 确定换行后的目标（引擎 §8.2、EDIT-02/04/06、R-4/5、S-5/12）

- [x] 1.1 先补 Visual 无头失败用例，从未命名空文档逐字输入和从已解析标题打开两条路径，分别在换行后立即、超过 900ms 和重解析后键入。检查变更前后源码、草稿、块及 Gap、选区、输入目标和历史，定位第一个断点。
- [x] 1.2 修复候选正文与合法空行的受检续接。覆盖 H1～H6、裸 `#`、`# `、普通 `#非标题`、已有尾换行、已有空行、后续正文及 CRLF。用 `cargo test -p aline-edit` 和 `cargo test -p aline-ui --lib` 验证合法性、拒绝不变性、单区间提交和重做分支，补齐目标判定的契约说明。
- [x] 1.3 以 `cargo test -p aline-ui --test document_editable` 对照标题后一次 Enter 的合法目标、普通段落双 CRLF 跨组拒绝和已形成正文的重绑，验证既有拒绝用例的待定组、选区和历史仍完整。

## 2. 让原生输入连续（EDIT-03/05、R-3/6/8/10）

- [x] 2.1 接通尾部空行布局、输入绑定和按序续输。用受控延迟覆盖按键与提交交错、重解析晚到、撤销及换标签，断言首字不丢、不重、不串文档，确认无按键全量解析或无条件放宽起点校验。
- [x] 2.2 验证候选确认与普通回车分开处理，组合取消可继续输入。运行 `cargo test -p aline-ui` 覆盖列表、表格、代码和 Source 回归，核查失效分支及调用方，补入 `docs/ui-spec.md` §6～7 的标题续输样例。

## 3. 集成验证（AC-02～05、CODE_STANDARDS §6）

- [x] 3.1 在 macOS arm64 简体中文 2× 实窗执行「输入标题 → 回车 → 直接续输或停顿后续输 → 撤销重做 → 保存重开」，对照大纲、插入点和磁盘字节。回填 `docs/v1-validation-plan.md` V-01/07/09 与未测平台，原始输出留在 `logs/validation/`。
- [x] 3.2 独立审查提交、重绑、过期回调和涉及的公开边界。记录 `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 与 `openspec validate --all --strict --no-interactive` 的实际结果。

## 2026-12-30 验证记录

- 独立审查指出两处遗漏。替换标题末尾选区后同组回车，跨组输入先复现 `InvalidVisualBlock`，修复后同步和原生路径均保留两步历史及反向选区。后台封口期间连续到达的组合更新先复现第二条候选丢失，修复后按序更新、确认或取消，仍拒绝旧帧和显式旧范围。这两项均以无头回归复验。
- `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 通过，1967 通过、0 失败、4 忽略。依赖 `block 0.1.6` 有未来兼容性提示。公共 API 守卫的登记临时缓存已失效，改用本机 Cargo 缓存离线复跑，12 项符合预期。新增只读候选查询不授予写权限。
- `openspec validate --all --strict --no-interactive` 通过 26/26。实窗范围和未测项见 `docs/v1-validation-plan.md`，过程证据留在 `logs/validation/heading-enter/`。
