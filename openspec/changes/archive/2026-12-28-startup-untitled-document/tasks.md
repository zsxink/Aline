## 1. 启动与新建文档

- [x] 1.1 常规启动无显式输入时，首标签调用既有 `new_document` 路径打开未命名可编辑空文档
- [x] 1.2 空状态页仅在 `tab_count == 0` 时显示，并加入“新建文档”按钮（复用既有动作/文案）
- [x] 1.3 恢复面板不再受 `document_open` 压制，恢复文档按普通打开目标规则另建临时标签并在失败时回退

## 2. 测试

- [x] 2.1 增加 `start_page_visible` 的 0/有标签边界单测
- [x] 2.2 增加未命名文档起始的可编辑、空文本、路径为空、未修改标签单测

## 3. 规范与决定

- [x] 3.1 更新 `docs/ui-spec.md`、`docs/v1-prd.md`、`openspec/specs/ui/main-window-layout/spec.md`
- [x] 3.2 记录决定 §58 并补齐本变更的 proposal/design/spec delta

## 4. 验证

- [x] 4.1 运行 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`
- [x] 4.2 运行 UI 目录与颜色门禁
- [x] 4.3 当前 macOS arm64 简体中文实窗核对启动编辑器并回填验证记录
