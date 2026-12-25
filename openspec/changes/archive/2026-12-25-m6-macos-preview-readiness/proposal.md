## Why

M6 本机开发收尾。按 PRD APP-03、FILE-03、§6.1/9、UI §11、架构 §4.5/13 和 V-01/04/09，修复已导入主题卡依赖大图及外观顺序偏差，并提供可直接试装的本机预览产物。

## What Changes

- 已导入主题当前模式的预览独立显示，排版控件位于主题配置上方。
- 在已有应用包装配基础上生成 macOS arm64 开发用磁盘映像，核实应用身份、图标、候选关联和拖放安装入口。
- 不冻结发行格式，不安装或改默认打开方式，不引入产品运行时依赖。正式签名、公证、跨平台发布验收另办。

## Capabilities

### New Capabilities

### Modified Capabilities

- `ui/appearance-and-settings`：外观顺序和导入卡片预览。
- `workspace/engineering-gates`：本机预览包产物边界。

## Impact

涉及 aline-ui 设置和主题宿主、scripts 装配工具。按执行规范 §2～6、R-10/11、S-14、AC-07/12/13/15 核对迟到结果、资源占用、装配失败及无覆盖。用本机定向测试和只读挂载取证。
