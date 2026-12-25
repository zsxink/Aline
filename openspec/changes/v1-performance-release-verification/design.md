## Context

沿用[工程门禁主规格](../../specs/workspace/engineering-gates/spec.md)和 [M6 测量设计](../archive/2026-12-25-m6-v05-performance-release-gate/design.md)。当前 Mac 冻结表为 187 条硬比较与 4 条观察规则，其他设备缺少冻结依据。

## Decisions

依次执行 3.3、5.1、5.2。按 V-01 核对设备和原生入口，复用 3.1、3.2 的脚本与身份协议。逐平台确认适用预算后使用独立发布候选采样，原始记录按开发流程 §5 保存，结论回填验证计划。不得混用开发数据或外推本机预算。

## Risks / Trade-offs

缺设备、预算未冻结、身份不一致、缺样或超标时保留分项状态并阻止发布。Mermaid 错误块须进入视口，绑定同一请求、窗口和文档版本的 visible-fallback 与原生呈现，核对源码、磁盘和后续输入。只生成回退元素不能证明可见。
