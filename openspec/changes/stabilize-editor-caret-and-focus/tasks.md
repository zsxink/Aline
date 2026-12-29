# Tasks

## 1. 命中与插入点一致（EDIT-03/04、R-4/7/10、S-5/7/12）

- [ ] 1.1 在 `readonly_hit` 和 `editable_input` 既有测试旁先补精确命中、行端候选、越界、空行及软折行接缝样例。用手写的合法源码锚点对比阅读态与编辑态，加入中文、实体、转义、组合重音和 ZWJ 反例。
- [ ] 1.2 实现受限于当前行和控件的边界选择，保留折行方向并统一插入点、点击和候选窗几何。通过 `cargo test -p aline-ui --lib` 核对滚动、裁剪、表格、过期投影及重排后拒绝，移除被替代的候选过滤路径并检查调用方，补入 `docs/ui-spec.md` §6 样例。

## 2. 窗口失活与恢复（EDIT-02/05/06、R-3/5/6/8/13）

- [ ] 2.1 先用状态转移测试区分正文、借焦点控件、窗口失活、待结算组合和已关闭目标。断言重复通知不重复封口，旧回调不复活，反向选区与撤销历史保持。
- [ ] 2.2 接入窗口激活通知、静态位置提示与输入恢复，区分待结算组合和新输入。验证回窗首帧、首字、菜单和查找返回、外改重载、切标签与双窗口不串写，运行 `cargo test -p aline-ui` 与 `python3 scripts/check_ui_tokens.py`，同步 `docs/ui-spec.md` §6/13 的焦点规则。

## 3. 集成验证（AC-03/04/07、CODE_STANDARDS §6）

- [ ] 3.1 在 macOS arm64 中文 2× 真机复测 Visual 和 Source，记录点击前后位置、短行右侧、窄列折行、滚动、窗口切换、明暗主题、中文候选确认与取消。回填 `docs/v1-validation-plan.md` V-01/04/07/09 的实测环境、结果及平台缺口，截图和原始日志留 `logs/validation/`。
- [ ] 3.2 独立复核焦点归属、原生输入注册和组合过期路径，记录 `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 及 `openspec validate --all --strict --no-interactive` 结果。
