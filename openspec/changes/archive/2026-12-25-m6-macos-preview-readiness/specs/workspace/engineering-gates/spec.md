## ADDED Requirements

### Requirement: macOS 开发预览包可独立核查

本机开发预览包 MUST 包含应用、既定图标和 Markdown 候选声明，提供拖放安装入口，保持 FILE-03 和 PRD §9 的发布边界。

#### Scenario: 本机预览装配成功

- **WHEN** 开发者用当前 macOS Release 工件生成磁盘映像
- **THEN** 只读挂载能核对应用身份、架构、图标及安装目标，不更改系统默认程序

#### Scenario: 输入无效或目标已存在

- **WHEN** 必需输入不符或输出路径已被占用
- **THEN** 拒绝发布，不覆盖既有文件
