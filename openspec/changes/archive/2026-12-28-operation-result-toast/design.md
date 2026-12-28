# Design

## 1. 裁决与依据

- 用户裁决（2026-12-28）：先把**操作结果类**提示收口为一个统一的 toast 浮层；失败类**单独列出**，交互另行设计。
- 位置裁决：底部居中，浮在内容区底部、状态栏之上。
- 规范依据：《UI 规范》§12.2（提示分级）、§3.3（数值账本）、§5.4（状态栏）、§4.1（区域对照）、§13（可达性）；《架构指引》§3 状态所有权、R-8-05（浮层焦点与键盘语义）、R-16-02（错误跨层保留类别与归属）；《Rust 规范》S-7-07（下层返回结构化错误，宿主负责最终提示，避免每层各提示一次）、S-4（不变量优先补 `debug_assert!` 而不是注释）；决定 §53（主窗口区域对照新版原稿）。
- 规范未冻结项：§3.3 明确"窗口最小尺寸、侧栏范围、字号/行高/间距、**菜单/弹层尺寸**、命中区域、焦点线、对比度阈值、**动效时长**"均未冻结，归 V-09 用方案、测量及平台/语言样本形成基准。因此本设计给出的浮层尺寸与时长是**测量起点**，写入实现但**不写入现行规范**，只在决定与验证计划登记为 V-09 待冻结候选。
- §12.2 明确"代码复制采用就地勾号而非 toast"，故复制勾号**不改**。

## 2. 承载分类表（唯一判据）

新增 `crates/aline-ui/src/native_window/toast.rs`：

```rust
/// 提示承载面。
pub(super) enum Carrier {
    /// 顶部通知横幅：粘性，承载失败、进行中、拒绝与需要用户操作的提示。
    Banner,
    /// 操作结果浮层：自动消失，承载操作完成结果。
    Toast,
}

/// 提示键 → 承载面。表内键为操作结果类；表外键一律 `Banner`。
pub(super) fn carrier(key: &str) -> Carrier
```

表内 19 键（操作结果类）：

| 命名空间 | 键 |
|---|---|
| 文档 | `document.save_saved`、`document.external_reloaded`、`document.format_unchanged` |
| 图片 | `image.copy_done`、`image.save_done`、`image.copy_path_done` |
| 图表 | `diagram.imported`、`diagram.deleted`、`diagram.copy_done`、`diagram.save_done` |
| 主题 | `theme.imported`、`theme.refreshed` |
| 导出 | `export.done`、`export.done_earlier` |
| 侧栏 | `sidebar.create_done`、`sidebar.duplicate_done`、`sidebar.copy_path_done`、`sidebar.move_done`、`sidebar.trash_done` |

**`document.recovery_restored` 不在表内。** 它是状态告示而非瞬时结果："已恢复到内存，尚未保存"说明文档尚未落盘，需要用户持续知道；而且恢复面板已经在面板内显示同一反馈（`recovery_panel.rs` 的面板内联行），窗口侧还会把面板反馈镜像进提示条。若再入浮层，同一句话会在面板、横幅、浮层三处出现。面板内反馈留在面板内（§8），该键维持现状承载。

`export.earlier_document_feedback` 不是独立提示键，而是"原文档已关闭"时导出结果的组合前缀（`document_export.rs` 的 `detached_publication`），与 `export.done` 同批入队（§4.3）。

分类表是**数据驱动**的：承载面由键查表决定，调用点不写 `if key == ...` 判断。表外键默认 `Banner`，新增结果类键只需登记一行。

**为什么不用字符串前缀**：提示键跨 `document`/`image`/`diagram`/`theme`/`export`/`sidebar` 六个命名空间，前缀不能表达"结果 vs 失败"；`sidebar.create_done` 与 `sidebar.error_io` 同前缀，靠前缀判断必然错。

### 2.1 三处由实现代为决定的边界

以下三处规范未直接规定，按现状承载能力判定，用户可推翻：

1. **`document.format_unchanged`（"Markdown 格式已有序，无需修改。"）进浮层。** 它是"格式化"命令的结算结果——命令执行了、文档未变。命令有回执就应给出回执，否则用户无法区分"格式化成功但无需改动"与"命令没反应"。
2. **`image.copy_path_done` 与 `sidebar.copy_path_done` 进浮层，不做就地勾号。** UI §7.2 的就地勾号规则针对代码块复制**按钮**；路径复制来自右键菜单与侧栏菜单项，菜单随即关闭，没有可承载勾号的控件。若后续给这两个入口加按钮，再按 §7.2 改回勾号。
3. **`document.recovery_restored` 不进浮层**（见上）。

## 3. 状态所有权与唯一写入口

两个承载面各有一个状态所有者，各有一个写入口：

| 承载面 | 状态所有者 | 写入口 | 生命周期 |
|---|---|---|---|
| 顶部通知横幅 | `NativeOpenCoordinator.feedback`（既有槽） | `NativeOpenCoordinator::set_feedback` | 粘性，被下一次横幅类提示替换 |
| 操作结果浮层 | `NativeDocumentWindow.toasts`（新队列） | `NativeDocumentWindow::publish_feedback` | 定时到期自行消失 |

### 3.1 窗口侧写入口

```rust
impl NativeDocumentWindow {
    /// 窗口侧提示写入口：按承载分类表分流，结果类进浮层，其余进提示条。
    fn publish_feedback(&mut self, key: &'static str, cx: &mut Context<Self>) {
        match toast::carrier(key) {
            Carrier::Toast => self.toasts.push(self.resolve_feedback_text(key), toast::duration(key)),
            Carrier::Banner => self.state.set_feedback(key),
        }
        cx.notify();
    }
}
```

窗口层既有约 33 处 `this.state.feedback = Some(..)` 全部改走 `publish_feedback(..)`（机械替换，编译器与测试把关）。

### 3.2 协调器侧写入口

```rust
impl NativeOpenCoordinator {
    /// 提示条写入口：只承载横幅类提示。
    pub(super) fn set_feedback(&mut self, key: &'static str) {
        debug_assert_eq!(
            toast::carrier(key),
            toast::Carrier::Banner,
            "结果类提示必须走窗口侧 publish_feedback"
        );
        self.feedback = Some(key);
    }
}
```

协调器内部约 60 处 `self.feedback = Some(..)` 改走 `set_feedback(..)`。这一改动只为让**不变量可被机器检查**：调试构建下，若协调器内部误写了结果类键，会当场断言失败，而不是留下一条无人认领的提示。

`feedback = None` 的既有语义是"清掉提示条"，保持不变，**不**清浮层——浮层按到期时间自行消失。

**为什么浮层队列归窗口而不是协调器**：浮层条目必须携带**入队时刻**已解析的文案（§4.1）。解析需要窗口的文案表与导出版本，协调器两者都没有。

### 3.3 独立生命周期

提示条槽与浮层队列互不影响：

- 结果类提示**不占用**提示条槽 → 既有失败提示不会被"已保存"顶掉。
- 结果类提示**不写入**提示条槽 → 横幅不再出现"已保存"，只由浮层承载。
- 失败类提示**不进入**浮层 → 错误不会以短暂图标形式出现（§12.2）。

代价与收益：与现状相比，"新提示顶掉旧提示"这一行为在**跨承载面**时不再发生（同为 Banner 类的提示仍按原规则互相替换）。这是有意收紧，记入决定。

### 3.4 自动保存静默

既有规则（`native_window.rs` 结算处）：自动保存成功时反馈键为 `None`。该规则**先于**承载分类执行，`document.save_saved` 因此不会为自动保存产生浮层。手动保存与显式另存为仍产生浮层。

## 4. 浮层队列语义

### 4.1 条目携带入队时刻的文案

```rust
/// 一条操作结果浮层。
pub(super) struct ToastEntry {
    /// 入队时已解析的文案；已含版本、草稿代次等归属信息。
    text: SharedString,
    /// 到期时刻。
    expires: Instant,
}

/// 操作结果浮层队列；纯逻辑，不依赖 GPUI。
pub(super) struct ToastQueue {
    entries: Vec<ToastEntry>,
}
```

**为什么快照文案而不是存键、渲染期再解析**：导出结果的归属信息（文档版本、草稿代次）只存在于 `DocumentExport` 的单槽字段 `completed_version`，它在每次结算时被覆盖（`document_export.rs`），并在**切换标签**（`native_window.rs` 的 `show_active_tab` → `invalidate_document_export`）与替换文档时被清空。若在渲染期解析，一条跨越标签切换仍在屏的浮层会丢失版本归属；两条导出提示先后入队时，先前那条会显示后一次导出的版本号。快照入队把归属固定在事件发生的那一刻。

解析入口统一为窗口侧的 `resolve_feedback_text(key)`：先查 `copy.errors`，再查 `copy.sidebar.message`，导出类再按 `export_feedback` 组合版本与"先前文档"前缀。

### 4.2 队列规则

- **入队**：新条追加到队尾（最靠近状态栏）。
- **可见**：渲染时过滤掉 `expires <= now` 的条目。
- **上限**：同时可见不超过 4 条；超出时丢弃最旧的一条。
- **到期**：由窗口侧一次性定时器驱动（见 §5），到期后重绘并丢弃。
- **不变量**：同一提示键重复出现时各自成条（例如连续两次"已保存"），不合并、不去重。
- **停留时长按提示键取值**：默认 2.5 秒；带版本归属的导出类提示（`export.done`、`export.done_earlier`）取 4 秒，因为"版本 / 草稿代次 / 之后文档已有修改"需要读完整句才有意义。取值集中在队列模块内，不散落在调用点。

**为什么堆叠而不是单槽**：现状是单槽，`export.done` 带"版本 / 草稿代次"，`export.done_earlier` 带"之后文档已有修改"。单槽下后一条提示会把前一条顶掉，导出结果的版本归属随之丢失，违反 §12.2"目标/版本明确，不能与新任务混淆"。堆叠让两条并存，各自带自己的归属信息。

**为什么保留旧的单槽语义给提示条**：失败提示需要粘性可读，替换规则沿用现状，不在本次改动。

### 4.3 "原文档已关闭"的导出结果

现状：`DocumentExport::settle` 在原文档已关闭时**不返回任何键**，而把结果存进 `detached_publication`，由横幅每帧渲染成一行粘性提示（`native_window.rs` 的横幅装配处）。

改为浮层后，该结果必须在结算现场入队：

- 结算点（窗口层）读到 `detached_publication` 后，用 `versioned_export_message` 组合"先前文档的导出结果 · …"文案入队；
- 入队后清空 `detached_publication`，横幅不再重复显示同一条结果。

清空是必要的：`detached_publication` 只在下一次导出开始时清（`document_export.rs`），不在 `invalidate_document_export` 中清；若保留，横幅会在此后每次渲染中继续显示旧结果。

## 5. 到期驱动

浮层到期需要一次重绘。窗口在渲染末尾安排一次性定时器：

- 取队列中最早的 `expires`；若已存在覆盖该时刻的定时器则不重复安排。
- 定时器到期后 `cx.notify()` → 重绘 → 过期条目被过滤并丢弃 → 再安排下一次。

定时器用 `cx.background_executor().timer(duration)` + `cx.spawn(...)`，与既有代码复制回执的到期机制同源（`code_controls.rs`）。定时器只负责唤醒重绘，过期判定由队列按 `Instant` 完成，**不依赖**定时器回调携带的键，因此迟到的回调不会误删新条目。

## 6. 渲染与取色

浮层是**窗口根**上的绝对定位覆盖层，**不含遮罩、不调用 `occlude()`、不可聚焦**，因此不拦点击、不抢焦点（§13"动态反馈不持续抢焦点"，R-8-05）。

覆盖层必须挂在窗口根而不是内容列内，原因有三：内容列带 `rounded(12)` 与 `overflow_hidden`，绝对定位的子元素会被裁掉；正文区在 `!preview_active` 时才渲染，浮层若嵌在其中会在图片预览标签与空窗状态下消失；浮层是窗口级反馈，不应随标签种类变化。挂到窗口根后，浮层在文档、图片预览与空窗三种状态下都可见。

**设置页是独立分支**：`NativeDocumentWindow::render` 在设置页打开时**提前返回**并自建根容器。`theme.imported`、`theme.refreshed`、`diagram.imported`、`diagram.deleted`、`diagram.copy_done`、`diagram.save_done` 全部产生于设置页上下文，因此浮层覆盖层与到期定时器**必须同时挂到设置分支**，否则这些结果无处可显。

几何（测量起点，待 V-09 冻结）：

| 项 | 取值 | 依据 |
|---|---|---|
| 水平 | **窗口**水平居中 | 覆盖层挂在窗口根，水平基准即窗口宽度；不随侧栏显隐改变位置，避免侧栏开合时浮层跳动 |
| 垂直 | 距窗口底边 = 状态栏高 28 + 12 = 40 px | 旧原型 `bottom:42px`；浮层须在状态栏之上 |
| 表面色 | `theme.chrome("surface", tokens::SURFACE)` | 主题语义色，不用硬编码 |
| 边框 | 1px `theme.chrome("border", ...)` | 同上 |
| 圆角 | 8 px | 与既有 12 px 大圆角语汇区分，取小卡片语汇 |
| 阴影 | `shadow_md` | 浮层需要与下层内容分离 |
| 文字 | `theme.chrome("text", tokens::TEXT)`，13 px | 与状态栏 11.5 px、正文 14 px 的层级区分 |
| 最大宽度 | 420 px，最多 3 行 | 导出类提示带版本与草稿代次，需要能完整显示而不截断 |
| 内边距 | 9 px × 14 px | 旧原型 `padding:9px 15px` |
| 停留时长 | 默认 2.5 秒；导出类 4 秒 | 与已确认的"代码复制勾号约 2 秒"同量级；未冻结 |

侧栏展开时窗口居中与画布居中相差约半个侧栏宽（原型侧栏 250 px，该值本身也是"不沿用为规范，待 V-09"）。本次取**窗口居中**：浮层是窗口级反馈，位置不随侧栏开合跳动；画布居中会让浮层在侧栏开合时左右移动。

旧原型的 `#242424` / `white` 是硬编码色，与主题包语义色要求冲突，**不沿用**；只沿用位置与内边距作为测量起点。

## 7. 可达性

- 每条浮层带 `role(Role::Status)` 与 `aria_label(文案)`，语义为"状态消息"，不打断当前朗读。
- 浮层**不可聚焦**：它是输出而非控件，不进入 Tab 序列。
- 锁定版 GPUI 无 live region 语义（`gpui-pre` 未暴露 `aria-live`），屏幕阅读器不会自动播报新出现的浮层。这是平台能力缺口，记入验证计划的 V-09 观察项，不在本次补造。
- 中文界面取证按现行约定只做中文。

## 8. 与既有通道的关系

| 通道 | 本次 | 说明 |
|---|---|---|
| 顶部通知横幅 | 保留，只承载横幅类 | 仍聚合读取阶段、解析降级、启动提示，并继续挂"定位受保护源码""取消导航"按钮 |
| 底部状态栏 | 不变 | 现状只在图片预览分支承载反馈；文档分支承载统计与模式。状态栏不承载文档区反馈这一现状**不变** |
| 侧栏反馈行 | 保留，只承载失败类 | 结果类移入浮层 |
| 设置页顶部条 | 保留，只承载横幅类 | 现状按 `settings.save_` / `diagram.` / `theme.requested_unavailable` 前缀过滤显示；`diagram.imported`、`diagram.deleted` 属结果类，移入浮层后不再出现在该条，其余设置写入反馈与失败类仍在原位 |
| 恢复面板内联行 | 不变 | 面板内反馈留在面板内 |
| 主题提示行 | 不变 | `theme.importing` 是进行中类，仍留在主题分区 |
| 插入对话框错误行 | 不变 | 对话框内错误留在对话框内 |
| 代码复制勾号 | 不变 | §7.2 要求就地勾号，NOT toast |
| 查找栏状态 / 预览状态 / 统计 / 模式标签 | 不变 | 活标签，不是提示 |

## 9. 失败类提示清单（待裁决，不在本次范围）

用户在 2026-12-28 指示：失败类**单独列出**，交互另行设计。下表按语义分组列出全部失败类提示键及其现状承载，供后续裁决使用。本表只是清单，不改变现状。

### 9.1 操作失败（操作未达成）

`document.save_failed`、`document.save_conflict`、`document.save_uncertain`、`document.save_target_failed`、`document.save_target_taken`、`document.save_resources_failed`、`document.save_migration_retry`、`document.save_unavailable`、`document.close_save_failed`、`document.close_save_conflict`、`document.close_save_uncertain`、`document.recovery_failed`、`document.recovery_incomplete`、`document.recovery_disabled`、`document.recovery_scan_failed`、`document.recovery_restore_failed`、`document.recovery_discard_failed`、`document.recovery_claimed`、`document.resource_insert_failed`、`document.image_insert_failed`、`document.image_unsupported`、`document.image_too_large`、`document.edit_refused`、`document.edit_protected`、`document.input_dropped`、`document.input_applied_after_failure`、`document.refresh_failed`、`document.external_conflict`、`document.external_missing`、`document.external_unreadable`、`document.external_unsupported`、`document.external_failed`、`document.reload_undo_paused`、`image.copy_failed`、`image.save_failed`、`image.unavailable.remote`、`image.unavailable.missing`、`image.unavailable.inline`、`image.unavailable.unsupported`、`image.unavailable.too_large`、`image.unavailable.platform`、`diagram.read_failed`、`diagram.invalid`、`diagram.too_large`、`diagram.duplicate`、`diagram.copy_failed`、`diagram.save_failed`、`diagram.no_asset`、`theme.import_failed`、`theme.import_invalid`、`theme.import_font_unavailable`、`theme.import_conflict`、`theme.import_uncertain`、`theme.refresh_partial`、`theme.refresh_failed`、`theme.directory_unavailable`、`theme.requested_unavailable`、`export.failed`、`export.cancel_failed`、`export.target_conflict`、`export.image_unavailable`、`export.budget`、`export.publication_uncertain`、`export.no_document`、`font.register_failed`、`font.family_missing`、`link.rejected.empty`、`link.rejected.scheme`、`link.rejected.unsupported`、`insert.rejected.empty`、`insert.rejected.scheme`、`insert.rejected.line_break`、`open_error.*`（16 键）、`preview.error.*`（5 键）、`reading.asset_failed`、`reading.inline_asset_capacity`、`reading.parse_budget_fallback`、`reading.parse_raw_fallback`、`reading.layout_budget`、`settings.save_failed`、`settings.save_conflict`、`settings.save_uncertain`、`settings.save_refused`、`settings.save_invalid`、`settings.save_too_large`、`settings.save_path`、`settings.issue.unreadable`、`settings.issue.invalid_value`、`workspace.preference.unreadable`、`workspace.preference.invalid_value`、`workspace.preference.unsupported_version`、`workspace.preference.root_unavailable`、`workspace.preference.write_failed`、`startup.window_failed`、`startup.no_display`、`startup.language_fallback`、`sidebar.error_*`（12 键）、`sidebar.move_invalid`、`sidebar.move_busy`、`sidebar.move_changed`、`sidebar.move_unconfirmed`、`sidebar.move_cross_volume`、`sidebar.trash_failed`、`sidebar.trash_unavailable`、`sidebar.trash_dirty`、`sidebar.trash_busy`、`sidebar.trash_changed`。

### 9.2 取消

`document.save_cancelled`、`export.cancelled`、`theme.diagnostic.category_cancelled`。

### 9.3 进行中 / 等待 / 拒绝 / 过期

`document.save_busy`、`document.save_waiting`、`document.composition_pending`、`document.tab_busy`、`document.source_input_waiting`、`document.format_preview_expired`、`preview.disabled`、`preview.zoom_limit`、`preview.loading`、`export.waiting`、`export.preparing`、`theme.importing`、`reading.asset_pending`。

### 9.4 后续裁决要回答的问题

1. 失败提示是**粘性提示条**（现状）、**需手动关闭的浮层**、还是**行内**？
2. 需要恢复入口的失败（保存失败、冲突、拒绝）是否带动作按钮？按钮在浮层里是否可达？
3. 冲突类（外部冲突、首次保存关联）是否仍按 §12.1 走模态三方对比？
4. 取消与失败如何在视觉上区分（§12.2 要求可区分）？
5. 同一失败重复发生时是否合并或计数？

## 10. 验证

- **单元（无头）**：`ToastQueue` 的入队顺序、可见过滤、上限淘汰、到期丢弃、重复键各自成条、文案快照不被后续结算改写；`carrier()` 覆盖表内 19 键与表外默认 `Banner`；既有 `feedback_key()` 断言随语义更新为对应承载面。
- **门禁**：`cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`。
- **中文实窗取证**：当前 macOS arm64、简体中文、已测 scale 2 范围，验证浮层出现位置、文案、主题取色、自动消失、不抢焦点与不拦点击；另在设置页验证主题与图表结果浮层可见。产物写 `logs/validation/2026-12-28-operation-result-toast/<运行编号>/`，结论回填 `docs/v1-validation-plan.md`。
- **未取证项**：其它平台、不同缩放、屏幕阅读器播报（锁定版 GPUI 无 live region）、减弱动效偏好。
- **尺寸与时长**：本设计取值只是测量起点，**不**据本次实现宣称 V-09 通过。

## 11. 不做的事

- 不改失败类提示的承载与交互。
- 不改代码复制勾号、查找栏状态、预览状态、统计与模式标签。
- 不改模态询问、恢复面板、主题诊断列表、设置页结构。
- 不新增依赖，不引入动画，不引入第二套提示文案目录。
- 不宣称 V-09 通过，不宣称其它平台已验证。
