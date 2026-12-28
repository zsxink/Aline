## Why

用户 2026-12-28 反馈当前主窗口把编辑模式切换放在顶部工具栏（“可视化/源码”两个图标按钮），右下状态栏又用文字显示当前模式与“随系统”外观标签，入口重复且底部信息杂乱。要求去掉顶部工具栏的源码/所见所得按钮；把右下角“可视化/源码”的显示改为按钮，按一下切换模式；“随系统”不需要显示。

## What Changes

- 顶部工具栏移除可视化/源码两个模式按钮；模式切换继续保留在“视图”菜单与既有快捷键中。
- 状态栏右侧当前模式文字改为可点击的模式切换按钮：显示当前模式，点击后在可视化与源码之间切换，沿用既有模式切换的输入、焦点与历史语义。
- 状态栏不再显示外观模式文字标签（包括默认的“随系统”）；快速主题按钮与面板保留，外观模式仍由快速主题面板与设置页表达。
- 同步更新 UI 规范、现代原型、OpenSpec 主规格与相关测试。

## Capabilities

### Modified Capabilities

- `ui/main-window-layout`
- `ui/appearance-and-settings`

## Impact

影响 `aline-ui` 的 `native_window/toolbar.rs`、`native_window.rs` 与 `native_window/preferences/appearance.rs`，以及 `docs/ui-spec.md`、`docs/prototype/modern/index.html` 与相关测试。不新增依赖、crate、状态所有者或文案键；不改变文档字节、历史、撤销或模式切换协议。目标为 M6 后的当前 macOS 开发范围；验证为无头门禁与本机中文实窗核对，不扩大其他平台、不同缩放或 V-09 结论。
