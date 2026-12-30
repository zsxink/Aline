# Tasks

## 1. 命中与插入点一致（EDIT-03/04、R-4/7/10、S-5/7/12）

- [x] 1.1 在 `readonly_hit` 和 `editable_input` 既有测试旁先补精确命中、行端候选、越界、空行及软折行接缝样例。用手写的合法源码锚点对比阅读态与编辑态，加入中文、实体、转义、组合重音和 ZWJ 反例。
- [x] 1.2 实现受限于当前行和控件的边界选择，保留折行方向并统一插入点、点击和候选窗几何。通过 `cargo test -p aline-ui --lib` 核对滚动、裁剪、表格、过期投影及重排后拒绝，移除被替代的候选过滤路径并检查调用方，补入 `docs/ui-spec.md` §6 样例。

## 2. 窗口失活与恢复（EDIT-02/05/06、R-3/5/6/8/13）

- [x] 2.1 先用状态转移测试区分正文、借焦点控件、窗口失活、待结算组合和已关闭目标。断言重复通知不重复封口，旧回调不复活，反向选区与撤销历史保持。
- [x] 2.2 接入窗口激活通知、静态位置提示与输入恢复，区分待结算组合和新输入。验证回窗首帧、首字、菜单和查找返回、外改重载、切标签与双窗口不串写，运行 `cargo test -p aline-ui` 与 `python3 scripts/check_ui_tokens.py`，同步 `docs/ui-spec.md` §6/13 的焦点规则。

## 3. 集成验证（AC-03/04/07、CODE_STANDARDS §6）

- [x] 3.1 在 macOS arm64 中文 2× 真机复测 Visual 和 Source，记录点击前后位置、短行右侧、窄列折行、滚动、窗口切换、明暗主题、中文候选确认与取消。回填 `docs/v1-validation-plan.md` V-01/04/07/09 的实测环境、结果及平台缺口，截图和原始日志留 `logs/validation/`。
- [x] 3.2 独立复核焦点归属、原生输入注册和组合过期路径，记录 `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 及 `openspec validate --all --strict --no-interactive` 结果。

## 4. 后台提交时稳定视口（EDIT-02/03/06、R-10）

- [x] 4.1 先补双模式、局部滚动、主动导航和解析排队回归，再修复普通封口和组合确认触发重解析时编辑行被置顶的问题。
- [x] 4.2 真机核对失活前后和返回时的视口，复核过期回执及主动导航，重跑全量门禁并回填验证记录。

## 2026-12-30 验证记录

- 按任务顺序实施。独立审查覆盖焦点归属、输入注册、组合结算和过期回调。审查发现的跨块回执抢焦点、续行首方向丢失和脚注误跳均已修复并复核。实现取舍见 [design.md](design.md)，本机样本及限制见 [验证计划](../../../../docs/v1-validation-plan.md) V-01/04/07/09。
- macOS arm64 上执行 `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`，格式和 Clippy 通过，最终测试 1,975 通过、0 失败、4 忽略（两项父进程调用的子夹具、恢复证据播种、字体渲染矩阵）。Cargo 对既有依赖 `block 0.1.6` 提示未来版本兼容性警告。
- `cargo test -p aline-ui --lib`、`cargo test -p aline-ui`、`cargo test -p aline-markdown --test grapheme`、`python3 scripts/check_ui_tokens.py` 均通过。使用本机 Cargo 缓存离线运行 `python3 scripts/check_public_api.py`，12 个编译样例符合预期。
- `openspec validate --all --strict --no-interactive` 通过 25 项。原始证据保留在 `logs/validation/stabilize-editor-caret-and-focus/`。未扩大平台验收或发布范围。
- 后台视口修复先用 `cargo test -p aline-ui --lib background_refresh` 和 `cargo test -p aline-ui --lib parse_refresh_bounds_concurrency` 核对，独立复核指出滚离草稿后跨块会用错选区。新增回归复现并修复，复核通过。最终构建真机核对 Visual、Source 及微信输入法自然结算，三组切窗前后截图行位置一致，详见 V-09。
