## Why

用户 2026-12-28 反馈：启动后只有一个没有文档的“未命名文档”空标签，画布仍显示“打开一个 Markdown 文档开始阅读。”与“打开 Markdown 文档…”按钮，看起来不像编辑器；新建文档也应直接显示编辑器。空状态页的“打开 Markdown 文档…”“新建文档”按钮只在窗口没有任何文档标签时出现。

## What Changes

- 常规启动且没有显式文件输入时，窗口首个“未命名文档”标签走既有“新建文档”路径，打开可编辑的空文档并显示编辑器，不再停在空状态页。
- “新建文档”（工具栏、菜单、空状态页按钮）直接打开未命名文档编辑器；文档暂存与首次保存沿用既有的未命名文档、自动保存/恢复和保存路径选择语义，不新增另一套流程。
- 空状态页只在窗口没有任何标签时显示，并提供“打开 Markdown 文档…”与“新建文档”两个按钮；存在任一文档标签（包括未命名文档）时不显示空状态页。
- 同步 `docs/ui-spec.md`、`docs/v1-prd.md`、`openspec/specs/ui/main-window-layout/spec.md` 与决定 §58。

## Capabilities

### Modified Capabilities

- `ui/main-window-layout`

## Impact

影响 `crates/aline-ui/src/native_window.rs` 的窗口构造、渲染与恢复打开目标处理，以及 `crates/aline-ui/src/native_window/recovery_panel.rs` 的面板可见性判断；不新增依赖、crate、状态所有者或文案键。目标为 M6 后的当前 macOS arm64 开发范围；验证为无头单测、工作区门禁与本机中文实窗核对，不扩大其他平台、不同缩放或 V-09 结论。
