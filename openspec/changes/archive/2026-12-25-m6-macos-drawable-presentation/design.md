# Design

## Context

当前 `Window::present` 将 `rendered_frame.scene` 交给 macOS `PlatformWindow::draw`，后者以同一 `Scene` 调用已 vendor 的 `gpui-pre-apple@0.3.9`。锁定 Metal 的 command buffer 可设置标签，既有 `metal-application-command-buffer-submissions` 追踪表暴露进程、command buffer ID 和提交标签。现行取证边界见 [M6 design §2](../2026-12-25-m6-v05-performance-release-gate/design.md) 与 [V-05](../../../../docs/v1-validation-plan.md#v-05--性能设备测量和发布门禁)。

## Goals / Non-Goals

**Goals:** 给一帧内容和真正呈现它的 Metal 帧建立可复核关联，使已有首屏、编辑、切换、滚动小样可沿相同边界采集。

**Non-Goals:** 框架升级、输入/渲染行为调整、添加生产依赖、引入新 unsafe、改变预算和发布验收口径。

## Decisions

### 1. 令标记随一次场景交接

`aline-ui` 持有运行、窗口、文档版本和操作的取证数据，按窗口渲染边界记录小型结构化字段。现有会话仍管理源码、输入与发布。通过 vendored GPUI 的 macOS 诊断接点，将一个非零数值帧身份写入当次 `Scene`，与绘制数据一起交换。`Scene::clear` 清除旧身份，`Window::present` 只消费一次。未启用的窗口不分配记录、写盘或修改 Metal 标签。跨 crate 只传数值身份，任何路径或正文都不传给渲染器。

`gpui-pre-apple` 在 `MetalRenderer::draw` 已取得 drawable 且完成命令编码后，用锁定 `metal` 的 `set_label` 为该次 command buffer 设置明确帧号。两种 present 分支共享该点，headless 无渲染标签。直接标签可用已有安全 API，保留依赖图和平台分支。`Drawable::add_presented_handler` 的 block ABI 需要额外边界，暂不引入。取点不保存回调、window 或 drawable，也不改变提交顺序。

### 2. 从原始表读回身份

脚本以帧编号在同 PID 的 Metal submission 找唯一 command buffer，再匹配 assignment、Core Animation request 及 displayed surface 区间。屏幕时刻来自系统显示区间。由应用帧记录绑定操作、文档版本和视口，`present`、CPU 提交、截图及临近时刻只作诊断。标签缺失、数据重复、缺 CA/显示身份、帧未显示、时钟不成立或操作失败的格保持不可采信。运行驱动与 Metal 之间登记单调时钟转换和误差。应用侧采样有容量，写盘离开绘制热路径。

## Risks / Trade-offs

- Metal 追踪版本可能不导出标签。先在一个锁定 Release 窗口验证确切名称与原生关系。日志不足时按 V-05 明确缺口。
- 标记与全量追踪可能引入开销。未启用的路径保持原有提交行为，采样开销在 M6 2.3 对照。
- 按开发流程 §2/§5 回填 `vendor/PROVENANCE.json`、两份准入策略的逐文件与全树 SHA。发布包版本、来源锚点和依赖图保持锁定。回滚时同时还原标题、诊断代码和对应身份登记。
