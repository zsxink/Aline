## Context

`NativeOpenCoordinator::new` 为窗口预建首个空 Markdown 标签（`WindowTabs::with_first_markdown`），其 `ReadonlySession` 没有文档。`document_open` 因而为 false，渲染走 `!document_open` 的“打开一个 Markdown 文档开始阅读。”空状态页；同日之前的截图即此状态。`new_document` 动作已有 `request_open` → `accept_untitled` → `start_read` 的未命名文档生产路径（空字节、可编辑、无路径），只是启动时没有调用它；空状态页也只有“打开 Markdown 文档…”一个按钮。

## Goals / Non-Goals

**Goals**

- 常规启动没有显式文件输入时，首个“未命名文档”标签打开可编辑空文档并显示编辑器。
- 新建文档（工具栏/菜单/空状态页）与启动复用同一路径，直接进入编辑器。
- 空状态页只在窗口没有任何标签时显示，且同时有“打开 Markdown 文档…”与“新建文档”两个按钮。

**Non-Goals**

- 不恢复上次打开的标签或标签会话（FILE-07 的既有边界）；启动只新建一个未命名空白文档。
- 不改变未命名文档的暂存、自动保存、恢复快照、首次保存路径选择或图片临时资源规则。
- 不新增命令、快捷键、依赖、状态所有者或文案键（复用 `action.new_document` 与既有 `copy.new_document`）。

## Decisions

- **启动复用 `new_document` 动作。** 在 `NativeDocumentWindow::new` 的窗口状态装配完成后，`initial_open.paths()` 为空时调用 `state.new_document(&NewDocument, window, cx)`。它依次走既有 `prepare_open_target` → `request_open` → `accept_untitled` → `start_read`，得到写入预算、解析、模式切换与布局都一致的 `ReadonlyDocument`，不另造构造器。显式文件输入（命令行路径、系统打开、`open_in_new_window` 的 path）保持原流程，不额外创建未命名标签。
- **空状态页条件取窗口标签数。** 新增私有纯函数 `start_page_visible(tab_count) -> bool`（`tab_count == 0`），渲染从 `when(!document_open, ...)` 改为 `when(start_page_visible(self.state.tab_count()), ...)`。有标签而没有文档的加载过渡期不再露出空状态文案（顶部仍有既有加载提示）。空状态页加入第二个“新建文档”按钮，复用 `new_document` 动作与 `copy.new_document` 文案，键盘 Enter/Space 与 `open-document` 同构。
- **恢复面板不再以 `document_open` 为门槛。** 启动未命名文档使常驻 `document_open == true`，原 `recovery_panel_visible(document_open, panel_visible)` 会把异常恢复入口藏掉。删除该判断后 `state.panel.is_visible()` 为唯一显示条件；有文档时在读者上方插入面板。`open_recovered_document` 先走 `prepare_open_target()`（已有文档时另建临时标签，失败回退），成功后清 `open_return_tab`、失败时 `abandon_open_target`，不丢原文档。
- **不改状态所有权。** 文档、会话与标签仍分别归 `ReadonlySession`、`MarkdownSessions`、`WindowTabs`；窗口仅新增无状态纯判断与既有动作调用。无新 trait/服务层/依赖。

## Risks / Trade-offs

- 启动后立即读取并布局空文档会占一个 `ReadTask`/少量状态；读取空字节走同一条有界路径，无额外线程或文件句柄。
- 启动曾依赖 `document_open == false` 的恢复面板改为常显条件后，恢复动作需走普通打开目标规则；失败仍回退原标签，原恢复记录保留。无恢复记录时无可见差异。
- 其他平台、不同缩放、屏幕阅读器与真实 IME 未测，V-09 结论不变。

## Verification

- 单测：`start_page_visible(0)` 为真，有标签为假；未命名文档经 `request_open`/`accept_untitled`/`read_finished` 后为可编辑空文档、Visual 模式、无路径、标签名占位且未修改。
- 门禁：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`，以及相关 UI 目录/颜色门禁。
- 实窗：当前 macOS arm64、简体中文、960×640 隔离 HOME 启动核对“未命名文档”标签、空编辑器和“0 字符 1 行”真实统计；关闭最后标签后的空状态页另作核对（若可）。
