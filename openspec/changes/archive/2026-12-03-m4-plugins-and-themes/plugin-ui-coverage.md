# 插件 UI 门控与采纳覆盖记录（任务 2.3）

本记录对应任务 2.3，冻结 `aline-ui` 侧插件门控与任务采纳的当前边界。实现位于
`crates/aline-ui/src/plugins.rs`，用例位于 `crates/aline-ui/tests/plugin_gate.rs`。
设置服务、具体插件视图与真实入口尚未实现，本记录只声明模型层与采纳层已覆盖的
部分，不把后续任务的入口写成已核对。

## 六入口与设置一致性

`BUILT_IN_CAPABILITIES` 与 `BUILT_IN_SETTINGS` 固定六组双向映射；用例证明双向、
穷尽且互不重复，`EffectivePlugins` 的六个布尔值逐项转换为启用集合。入口本身按
所属任务交付，交付时必须复用同一映射与 `PluginGate::check_capability`。

| 插件 | 能力 | 设置字段 | 当前入口状态 | 入口所属任务 |
|---|---|---|---|---|
| Mermaid | `mermaid` | `MermaidEnabled` | 未实现 | 预览/渲染 4.2；独立图像命令 4.3 |
| 表格增强 | `table` | `TableEnabled` | 核心表格菜单存在，未接开关 | 4.1 |
| 导出 | `export` | `ExportEnabled` | 未实现 | 4.4 |
| 公式 | `math` | `MathEnabled` | 未实现 | 4.2 |
| 代码高亮 | `highlight` | `HighlightEnabled` | 未实现 | 4.1 |
| 图片预览 | `image_preview` | `ImagePreviewEnabled` | 已实现：主窗独立预览视口（3.3）；标签栏/文件树集成归 M5 | 3.3 |
| 设置页开关 | 六项 | `Section::Plugins` | 未实现 | 5.4 |

## 规范覆盖

| 规范条款 | 2.3 覆盖 | 顺延 |
|---|---|---|
| §5.2(1) 发布有效配置与插件代次，区分配置开启与初始化失败 | `publish_enabled` 推进代次；`check_capability` 区分 `UnknownCapability` 与 `Disabled` | 设置服务与持久化反馈 5.4；初始化诊断呈现 4.x/5.5 |
| §5.2(2) 关闭作废在途结果，不删除源文/选区/历史 | `adopt` 在插件代次或能力变化时拒绝；用例断言拒绝前后 `capture` 完全一致 | 具体插件订阅撤销随 3.x/4.x |
| §5.2(3) off→on 推进代次，旧任务不复活 | `off_on_cycle_rejects_old_task_without_document_change` | 无 |
| §7 失效旧菜单在**执行处**拒绝，不能只靠隐藏 | `check_capability` 供入口可用性与执行共用；用例逐项关闭六开关并验证仅目标能力被拒 | 真实菜单/工具栏隐藏与执行接线随各入口任务 |
| §8.2 插件关闭/文档关闭作废相关任务采纳资格 | `adopt` 的 `StalePluginGeneration`、`ClosedTarget`；拒绝不调用提供者 | 导出目标授权与冻结快照 4.4 |
| §9.2 解析扩展：文档/工作版本及解析配置代次 | 文档身份、存活、工作版本已覆盖 | 解析配置代次随解析扩展任务 |
| §9.2 公式/Mermaid/高亮：目标存活、内容/语言、主题、插件代次 | 目标存活、工作版本、主题代次、插件代次已覆盖 | 内容/语言键随 4.1/4.2 |
| §9.2 图片 tab：资源身份、文件版本、路径、tab 存活、预览能力代次 | 资源来源代次、文档存活、能力代次已覆盖 | 文件版本/路径已随 3.3 覆盖；tab 身份与共用标签栏集成归 M5 |
| §9.2 导出/图表复制：request_id、冻结输入/配置/资源、能力、目标授权 | request_id、插件代次、资源代次、能力已覆盖 | 冻结配置与目标授权随 4.3/4.4 |
| §9.3 主题与资源来源键变化后旧结果不得回填 | `advance_theme_generation` / `advance_resource_generation` 单调推进；用例断言旧任务被拒 | 真实主题/资源服务在 5.x/3.x 调用推进 |
| 全局插件代次 | 任一能力集合变化使所有在途任务失效；用例显式断言，避免后续误当缺陷 | 无 |

## 验证边界

- 门控只比较 `DocumentId` 与 `WorkingVersion`；完整 `InputIdentity`（快照、解析配置、
  派生请求）未强加给所有插件任务，按 §9.2 各行依赖在所属任务增量校验。
- 主题/资源代次是不透明单调令牌，不代表主题包或资源身份已实现；真实服务接线时
  每次来源变化必须推进对应令牌。
- 本任务不创建菜单、工具栏、设置页或任何插件视图，也不证明原生交互、主题视觉或
  资源迁移；这些分别由 3.x、4.x、5.x 及其 V 项取证。

## M5 标签/文件树回归登记（任务 3.3）

M4 的图片预览按 spec delta 以主窗口内的独立视口承载；与 Markdown 共用标签栏、
文件树和路径联动归 M5。以下用例在 M5 接入标签/文件树时必须复跑并取证：

| 回归项 | 验收点 |
|---|---|
| 图片作为 tab | 与 Markdown 共用标签栏，标题/路径一致，同一路径不重复开 tab |
| 路径复用 | 同路径再次打开复用已加载图与视口（百分比、平移、模式） |
| 多 tab 并存 | 切换 tab 保留各自视口；关闭一个图片 tab 不影响其它 tab 与正文图片 |
| 文件树选中 | 文件树打开图片与入口打开同一路径等价，选中态跟随当前 tab |
| 关闭与恢复 | 关闭 tab 不复活；常规重启不恢复图片 tab（PL-03） |
| 插件关闭 | 保留仍打开 tab 的路径/模式/视口，再启用按 PL-03 恢复；新预览请求被拦截 |

## 2026-12-03 覆盖状态更正

上文表格与「规范覆盖」表按本条追加更正，不改写原文。

- **设置页开关已实现。** 表格「设置页开关」行记「未实现」，现更正为：设置页插件分区已渲染六项开关
  （`crates/aline-ui/src/native_window/preferences.rs:827-871`，`Section::Plugins`），逐项经
  `setting_switch` 读写 `MermaidEnabled`／`TableEnabled`／`ExportEnabled`／`MathEnabled`／
  `HighlightEnabled`／`ImagePreviewEnabled`，分区重置入口同页。入口所属任务仍记 5.4。
- **面板主题化逐处复核（更正验证计划同日「面板主题化缺口登记」）。** `find_panel.rs` 与
  `insert_dialog.rs` 无 `tokens::` 直接引用，底色、文字、强调与悬停色经 `ChromeColors` 随主题下发；
  `preferences.rs` 的面板底色、文字与边框走 `appearance.chrome(...)`，`tokens::` 只作回退值；
  `readonly_reader.rs` 的写死 token 除 `==mark==` 背景（`readonly_reader.rs:241` 直接取
  `tokens::MARK_SURFACE`，不经主题查询）外，均为 `theme.content(...)`／`theme.chrome(...)` 的回退值。
  `inline.mark` 不在封闭字段集内（`crates/aline-app-core/src/theme/schema.rs` 的 `inline` 只有
  `strong`／`emphasis`／`strike`／`link`／`codeSpan`），补该字段要改封闭字段集、内置主题资源与受保护根
  完整性核对，属产品决定，未自行改动，登记为待裁决项。
