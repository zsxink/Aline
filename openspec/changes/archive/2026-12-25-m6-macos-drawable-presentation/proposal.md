# Proposal

## Why

M6 的 V-05 采集已经核对窗口内容与系统事件。独立窗口流及限定夹具的显示器流均无法把选定内容帧唯一归属到 Metal 的实际呈现。2026-12-11 用户批准在锁定的 macOS GPUI 后端增加最小呈现取点，单独审查后继续 M6 2.2。

## What Changes

- 在锁定的 GPUI 渲染链内传递一次内容帧的诊断身份，用同帧 Metal command buffer 到屏幕呈现的系统追踪关联采集呈现时间。采样针对隔离夹具和显式诊断运行。
- 更新直接受影响的 vendored 字节身份及准入记录。由独立审查核对回调生命周期、正常路径、可追溯证据和锁定来源，然后在当前 macOS 做一次必要的原生闭环。

## Capabilities

本变更沿用 `workspace/engineering-gates` 的来源准入规则和 M6 V-05 的现有验收口径。呈现取点用于取证工具，产品行为、性能限值及判定规则沿用现行规格。

## Impact

- 影响锁定 `gpui-pre` 的场景帧交接、已 vendor 的 `gpui-pre-apple` Metal 绘制边界、`aline-ui` 的诊断采样与 `scripts/` 证据处理。以 [M6 design §2](../2026-12-25-m6-v05-performance-release-gate/design.md)、[PRD §7.2](../../../../docs/v1-prd.md#72-性能目标)、[架构规范 R-11](../../../../docs/architecture-guide.md#11-性能规则与反面实证) 和 [工程执行规范](../../../CODE_STANDARDS.md) 为准。
- 本轮只验当前 macOS arm64、简体中文、2× 和单测试窗口。其他平台、性能基线及阈值复验保留在原 M6 矩阵。
