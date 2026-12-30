# Aline V1 实现前验证清单

更新日期：2026-12-31
需求依据：[V1 PRD 0.9](./v1-prd.md)  
评审记录：[产品问题批阅归档](./archive/2026-10-28-v1-open-questions.md) · [架构问题确认归档](./archive/2026-10-29-v1-architecture-decisions.md) · [Rust 与引擎问题确认归档](./archive/2026-10-29-rust-style-decisions.md) · [UI 问题确认归档](./archive/2026-10-29-ui-decisions.md) · [插件问题确认归档](./archive/2026-10-29-plugin-decisions.md) · [主题决定归档](./archive/2026-10-29-theme-decisions.md)

本清单承接本轮已同意的验证方案，以及需要在技术设计中细化的行为契约。WC-01～WC-06 已确认并回写产品边界，完整依据见[迁移审计决定归档](./archive/2026-10-30-migration-decisions.md)；此确认不表示任何实验已通过。问题批阅、RS-01～RS-05、ED-01、UI-01～UI-06、PL-01～PL-03 及 TH-01～TH-10 的建议确认已回写归档，当前无待确认产品选择；下列实验、产物和用例尚未完成，不能标成已验证。主题字段与产品选择确认不代表 schema 数值、GPUI/字体/透明度能力或资源限额实验已冻结。无需为已决定的产品方向重复询问，但实验结果若迫使缩减范围，须记录影响并取得新的产品决定。

以下 V 项均**未整项完成**；M0 已执行的工程与无头基础分项在对应条目和结果表中单列，不能由局部结果推断整项通过。涉及格式、默认数值或边界尚未固化的地方，先制作可检查的方案或样本，再回填 PRD 及专门规范。正式 V1 发布前，所有发布阻塞项必须完成。

**当前验证范围**　AC-12 和 TH-T01 覆盖 Aline、GitHub、Notion、Vue、飞书各三种模式。分别验证启动默认值、已有选择、失效回退、独立代码配色及主题切换后的编辑状态。下文 M4 的四套主题和 GitHub 启动默认值仅描述当时的版本。

**2026-12-31 可视化正文编辑复核与门禁**　独立审查指出的隐藏地址插入、提示头换行、弹窗预填损失原标签、跨块引用失效均已修复。复审补充了 Unicode 引用匹配，现按 pulldown-cmark 已确认的引用拼写索引，回归覆盖 `MASSE` 引用 `Maße` 定义。另补空引用、空列表项和末行空引用的阅读与编辑样式对照。上述审查修复经自动化复验，未另开原生窗口重测这些边界。

- `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` 通过。2000 项通过，0 失败，5 项按配置忽略。Cargo 仍提示第三方 `block v0.1.6` 的未来兼容性风险。
- `python3 scripts/check_ui_catalog.py`、`python3 scripts/check_ui_tokens.py` 通过。公共接口检查初次因登记的临时 Cargo 缓存已失效而停止，使用本机现有 `CARGO_HOME` 离线运行 `python3 scripts/check_public_api.py`，12 项符合预期。`openspec validate --all --strict --no-interactive` 通过 24 项。输出位于 `logs/validation/rendered-editing/`。
- 单独运行默认忽略的 Release 长文诊断。加入引用定义支持后的复测见 `cost-final.log`，1 MiB 文档的单键处理、局部重建与十行阅读投影 P95 分别为 1.375、12.042、9.292 微秒。其后空容器样式修复只重跑了自动化门禁。测量边界和限制同下。

**2026-12-30 可视化正文编辑（V-01/04/07/09 原生补记）**　在下述 M5 本机、简体中文、内屏 2×、960×640 点 debug 窗口，以隔离 HOME、cua-driver、微信输入法拼音、应用 M2 采样和系统窗口几何核对。原始样本和截图保留在 `logs/validation/rendered-editing/` 的 `native`、`position`、`anchor`、`reopen` 等目录。

- **排版与焦点**　点击标题、两项引用列表和链接时，标题字号、列表缩进、引用边线、粗体和链接下划线保留。标题末尾输入「甲」，切至另一隔离窗口再返回，空心和实心插入点均在标题末尾。进入混排段落的「公式」文字时预览仍在，点入公式才显示该对象的 `$x$`。缺失图片按替代文字回退。修改别处正文时，公式在原有异步预览刷新期间短暂显示源码，未将该帧计为预览命中。
- **组合与定位**　首次同步查询早于绘制，修复前候选窗落在屏幕 (0, 942)。修复后只在前缀相同且新组合范围匹配时移交插入点，重绘后查询当前几何。`anchor/session.tsv` 第 1～4 步在粗体中输入 ni，候选窗 (656, 400)，Escape 回到字节 27，撤销深度 0。第 5～8 步在链接内输入 ni，候选窗 (578, 500)，空格确认「你」，撤销深度 1。关闭临时诊断后重开，在第二项输入 ni 得到 (658, 436)，取消、切 Source 再回 Visual 后仍为字节 47，无历史变化。三个位置均在各自输入行下方。首轮额外换行已撤销，取消证据采用独立复测。
- **存储**　原文件带 UTF-8 BOM、CRLF、无末尾换行。预期只在标题末尾添加「甲」，第一项「甲乙」变为「甲新乙」，链接标签变为「甲你新乙」。原生菜单保存、退出、重开，再次保存退出。磁盘和应用采样的存储字节均与独立预期 158 字节相同，去 BOM 后与 155 字节源码相同，地址、标题、分隔和其他字节未变。SHA-256 `3adaccb39a321f0b124a4924342fd320aded353f9d5343a0f209b0d26ebd9ea2`。本轮未测跨屏、其他缩放、Intel Mac、Windows 和 Linux，V 项整体验收状态不变。

**2026-12-30 可视化正文编辑（V-05 开发诊断）**　`preserve-rendered-markdown-while-editing` 工作树，基线 `3ca14a9a`，Cargo.lock SHA-256 `83d3579f42e023c8467fc1f3e55ed38391591b17b57a71ef3e8e862dbfbb4e24`。Apple M5、32 GiB、macOS 27.3.1 (26C91) arm64、rustc 1.98.1。运行 `cargo test --release -p aline-ui --lib rendered_edit_long_document_cost -- --ignored --nocapture`，原始输出留在 `logs/validation/rendered-editing/cost.log`。

由测试按字节生成样本，首块为含粗体和链接的引用列表，后接重复中文段落并补齐至目标长度。使用原生窗口的打开预算，完成文件加载和阅读索引后，计一次开块及初次绑定。在「甲乙」间连续输入 25 次「新」，舍弃前 5 次，同一进程每格 20 次按升序第 10、19、20 个值报告 P50 / P95 / 最大值。单位均为微秒。

| 文档 | 开块 | 输入处理 | 局部投影、选区及行计划重建 | 向下移动窗口所需的十行阅读投影 |
|---|---:|---:|---:|---:|
| 32 KiB | 102.666 | 1.375 / 1.625 / 4.083 | 9.500 / 12.833 / 14.208 | 9.833 / 10.292 / 15.833 |
| 128 KiB | 36.375 | 1.209 / 3.167 / 3.750 | 8.417 / 27.500 / 39.500 | 9.333 / 27.875 / 45.167 |
| 1 MiB | 53.334 | 1.000 / 1.083 / 1.166 | 9.834 / 12.083 / 15.750 | 8.417 / 8.916 / 9.042 |

逐键断言可见内容，文档解析计数不增加。可视化投影用原解析器处理当前块，输入上限 64 KiB。延迟用例在连续两次输入之间冻结解析，改变主题字体代次与宽度、取消滚动恢复并延后回送，验证旧高度、旧恢复、旧范围与关闭后的回调均无效。上述计时不含字形塑形、GPU、上屏、真实滚动帧率或后台封口。未覆盖超长单块、跨设备及冻结发布矩阵，不据此判定 V-05 或 AC-16 通过。

**2026-12-30 标题回车后续输（V-01/07/09 补记）**　按 `continue-typing-after-heading-enter`，用 cua-driver 在 macOS 27.3.1 arm64、简体中文、2×、960×640 点的原生 debug 窗口逐步验证，隔离 HOME。截图、会话序列、菜单操作、磁盘字节对照留在 `logs/validation/heading-enter/`。

- **快速输入**　在空文件逐字输入 `# 一号标题`、Enter 和 `abc`，光标在 c 后，源码选区为字节 18。一次撤销回到空文件，重做后正文仅出现一次。未命名文档另由无头用例覆盖。
- **停顿与组合**　打开没有末尾换行的同名标题，在字节 14 按 Enter，空行插入点可见。相隔约 1.47 秒后微信拼音开始组合，输入 z 再按 Escape 回到字节 15。未点击，逐键输入 zhengwen 后以空格确认「正文」，选区到字节 21。撤销只移除「正文」，重做恢复。
- **已有后文**　在 `# 一号标题\n下一段` 的标题末尾按 Enter 并输入「新」，撤销恢复原文，重做后「新」与「下一段」各一份。待定组内新行沿用原编辑块字形，提交后使用正文字形。
- **保存重开**　三例均通过原生菜单保存并退出，重新启动后大纲各只有「一号标题」，磁盘与源码逐字节一致（`fast` 18、`ime` 21、`adjacent` 28 字节，均无末尾换行，重开证据见对应 `-reopen` 目录）。首次复现的重复绘制、取消组合后空行丢失记录在 `quick`、`suffix`、`paused`。H2～H6、CRLF、延迟回调和组合确认与普通回车分离由自动化用例核对。未测 macOS Intel、其他缩放、Windows 和 Linux，不上调 V 项整体验收状态。

**2026-12-29～30 引用块与容器正文编辑（V-01/07/09 补记）**　按 `restore-visual-block-editing`，在 macOS 27.3.1 arm64、简体中文、2×、960×640 点、隔离 HOME 的原生 debug 窗口分步复验。用 cua-driver 前台点击、键入普通文字或逐键输入微信拼音，通过原生菜单执行撤销、重做和保存。截图、点击记录、原始样本、保存文件与逐字节核对结果留在 `logs/validation/restore-visual-block-editing/native-2/`。此前 `native-1/` 记录了阅读态任务框、组合中拒绝撤销及旧版打开态点击失效的情况。

- **输入与离块**　在 `> 甲乙\n\n尾段` 点中源码字节 5，输入 `xin` 再按空格，得到 `> 甲新乙\n\n尾段`。点击尾段离块后一次撤销恢复原文，重做和显式保存后均为预期的 19 字节，没有新增末尾换行。退出重开后再次点击可从「甲」前移到「甲」「新」之间。撤销时的源码选区另由无头测试断言。
- **普通输入后立即换块**　12 月 30 日复验。先在「甲」「乙」间输入「新」，立即点击尾段再输入「末」，以及按相反方向操作，落盘结果均为 `> 甲新乙\n\n尾末段`。向下切块后第一次撤销只去掉「末」，第二次撤销去掉「新」。将驱动步骤间隔缩短至 80 ms 再跑向下切块，结果一致。
- **命中与保真**　多行引用的中间空行可接收首字，连续两个空引用行分别输入得到 `> 甲\n> 乙`。同名列表项、内外层同名引用和打开后重新点击均只改目标处。含隐藏链接定义、裸列表及嵌套提示标记的样本只在相邻真实空行插入，保留隐藏目标及标记。NOTE 正文的中文组合经 Escape 取消后文件不变，再确认「新」只改正文。TIP、IMPORTANT、WARNING、CAUTION 分别普通输入，五类标记均保留。
- **空列表项**　修复前项目符号和外层引用竖线不可见。修复后阅读态显示空项圆点、编号和引用竖线，分别点击无序列表中间项、有序列表第二项和引用内空项，输入「新」仅改变对应位置。
- **切块期间关闭**　在约 1.1 MB 的已命名样本中输入「新」，点击中段后按 `Cmd+W`，驱动步骤间隔 5 ms。修复前标签仍停留，修复后关闭并显示空状态页，落盘完整保留该次输入。无自动保存回执的关闭询问、失败、排队输入及组合等待另有无头回归。
- **连续点击目标**　在约 1.1 MB 样本中普通键入「新」，再按 5 ms 步骤间隔点击中段、点击尾段并输入「末」。日志确认两次命中均早于切块完成。修复前写入中段，修复后只写入尾段，全文符合逐字节预期。已有排队输入时拒绝改投、最新目标受保护时不回退，以及旧任务迟到均由无头回归核对。
- **控件与历史**　含脚注的引用正文一次点击即可键入，点击随输入移位的脚注引用跳至定义。引用内任务列表先编辑第一项，再点击第二项已打开的标记，只切换第二项一次，单独撤销、重做均保留第一项输入。引用内表格只改所点单元格。组合中保护、跨脚注替换和旧回调拒绝时的草稿、选区、历史由无头测试核对。

**复核与门禁**　独立复核发现的关闭等待和连续点击误投均已修复并再次复核。原生样本及中间保存结果共 33 次全文字节核对通过。`cargo test -p aline-ui` 通过 1364 项，工作区测试通过 1951 项，两者均为 0 失败、4 项按既有配置忽略。格式、全工作区全目标 Clippy（`-D warnings`）、UI 文案与样式检查、OpenSpec 全量严格校验（27 项）通过。Cargo 另提示第三方 `block v0.1.6` 未来兼容性风险。输出留在 `logs/validation/restore-visual-block-editing/gates/`。

以上只覆盖当前机器和所列交互。未复验早期记录中的全局滚动、普通标题焦点问题及软折行接缝，未测多字候选翻页、英文界面、其他缩放、Intel Mac、Windows 或 Linux。V-01/07/09 整项状态不变。

**2026-12-28 启动未命名文档与空状态页（V-09 补记）：** 按[决定 §58](./decisions.md#58-2026-12-28-启动与新建文档直接进入未命名文档编辑器)，在 macOS arm64、简体中文、960×640 点 debug 构建与隔离 HOME 下启动：窗口直接显示“未命名文档”标签、可编辑空文档与状态栏“0 字符 1 行”，不再显示“打开一个 Markdown 文档开始阅读。”空状态页。另将同一改动构建的 release 安装到 `/Applications/Aline.app`（ad-hoc 签名）后以同规格隔离 HOME 启动复验，显示相同，截图见 `logs/validation/2026-12-28-startup-untitled-document/install-1/installed-startup.png`。关闭唯一标签后画布回到空状态页，可见“打开 Markdown 文档…”与“新建文档”两个按钮。截图见 `logs/validation/2026-12-28-startup-untitled-document/run-1/startup.png`、`after-close-last.png`。`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`（1911 passed、0 failed、4 ignored，93 个测试二进制）与 `scripts/check_ui_catalog.py`、`scripts/check_ui_tokens.py` 通过。未覆盖 Windows/Linux、其他缩放与屏幕阅读器，不改变 V-09 整项结论。

**2026-12-28 操作结果浮层实窗取证（V-09 补记）：** 按[决定 §54](./decisions.md#54-2026-12-28-操作结果提示收口到底部浮层)，macOS arm64、简体中文、960×640 点、release 构建实窗取证。手动保存后底部居中出现"已保存"浮层，无障碍树轮询实测 +1.367 s 起可见、+3.482 s 仍可见、+4.015 s 已消失（2.5 秒候选），消失后正文插入点不变、未抢焦点；浮层在屏时点击工具栏"粗体"按钮落点生效（正文行首插入 `**`），浮层不拦点击、编辑焦点仍在正文；导出类浮层文案为"正文已导出。版本 0，草稿代次 1。"，导出落盘到浮层消失实测约 4.16 秒（4 秒候选），版本与草稿代次归属在浮层内完整显示；设置页内切主题出现"主题已刷新。"浮层，位置同样在底部居中，未被设置页裁切。设置页图表分区导入图表主题后出现"图表主题已导入，可在图表菜单中选择。"浮层，同在底部居中；无障碍树在导入后即出现同名节点，随后 20 次连续轮询（约 6 秒）均无该节点，画面同步由有到无。暗色外观改用启动前写入 `~/Library/Application Support/Aline/settings.toml` 的 `mode = "dark"` 复跑，避免运行期切换外观，浮层在暗色下出现并按 2.5 秒消失。留存画面与逐张说明见 `logs/validation/2026-12-28-operation-result-toast/run-1/`（该目录不在 `/logs/` 之外随提交入库）。

**2026-12-28 操作结果浮层的缺口：** 侧栏新建/复制/移动/回收站一类的结果浮层未取实窗证据（该组只覆盖提示键文案解析的双语单元测试）；设置页内"删除当前自定义图表主题"的结果浮层未取到实窗证据：删除动作以先选中自定义图表主题为前置，而选中动作要写盘设置文件，写盘结算后窗口即冻结（见下条与[决定 §56](./decisions.md#56-2026-12-28-设置写入后设置页整帧冻结)），删除的结果浮层没有上屏；其它平台与其它显示缩放未验证；锁定版 GPUI 无 live region 语义，屏幕阅读器不会自动播报新出现的浮层，属平台能力缺口，不在本次补造。

**2026-12-28 状态栏模式切换按钮与工具栏收口（V-09 补记）：** 按[决定 §57](./decisions.md#57-2026-12-28-状态栏承接模式切换并移除外观文字标签)，在 macOS arm64、简体中文、960×640 点 debug 构建与隔离 HOME 下打开 `demo.md`，用 cua-driver 无障碍树核对。工具栏只含切换侧栏、新建文档、格式组、导出、设置与明暗切换，不再有可视化/源码模式按钮；状态栏右侧模式按钮初始为 `AXButton "可视化"`（help “源码”），激活后切到源码模式（按钮变为 `AXButton "源码"`、help “可视化”，仅可视化可用的行内格式按钮进入禁用说明），再次激活回到可视化。窗口无障碍树不再出现“随系统”文字节点，快速主题“主题”按钮保留并可展开“随系统/浅色/暗色/护眼”与五家族选项。截屏接口本轮返回 `px_capture_unavailable`，未取得像素截图；原始无障碍树与状态转换记录见 `logs/validation/2026-12-28-status-mode-toggle/run-1/real-window/`。未测其他平台、不同缩放与屏幕阅读器播报，不改变 V-09 整项结论。

**2026-12-28 附带记录的既有缺陷：** 设置写入结算后本窗口不再按 `cx.notify()` 重绘，背景驱动的界面更新不再落屏（§54 的浮层到期即表现为浮层留在屏上）。运行期切换外观后本窗口不再重绘这一形态已按[决定 §55](./decisions.md#55-2026-12-28-设置发布后窗口不再按通知重绘)记录；随后在设置页内改写图表主题选择（写入 `settings.toml` 的 `diagram.color`）时又复现同一形态，且该次连输入事件也没有带来新帧，故按[决定 §56](./decisions.md#56-2026-12-28-设置写入后设置页整帧冻结)补充记录并修正 §55 关于输入事件的表述。两处缺陷与浮层实现无关，本次不修，也不用浮层侧强制刷新掩盖；浮层的自动消失契约只在未触发该缺陷的路径上取证通过。

**2026-12-28 证据清理：** `logs/validation/2026-12-28-operation-result-toast/run-1/` 下的逐帧轮询截图（`dwell-*`、`dwell2-*`、`export-poll-*`、`export2-*`）、中间诊断画面、运行期临时插桩日志与 `fixtures/` 夹具目录已按既定做法清掉；结论已回填本计划与决定 §54～§56，留存画面另附 `README.md` 索引逐张说明所支撑的结论。

**2026-12-27 V-09 原生外观复验**　按[决定 §53](./decisions.md#53-2026-12-27-aline-默认外观与紧凑原生界面)，在 macOS arm64 简体中文隔离配置下检查 480、650、960、1200 点窗口宽度，覆盖工具栏收纳、新建、标题栏拖动、深浅切换、设置分区及缩窄后的插件定位。Aline 切至 GitHub 时，无覆盖的正文字号和行高从 15.5 / 1.85 更新到 16 / 1.75。五套主题各三种模式均从原生窗口重采预览，Vue 暗色和护眼采样各有一个 RGB 通道与配置相差 1，其余一致。截图及采样清单在 `logs/validation/aline-native-appearance/{window,previews}/`。未验证 Windows、Linux 或其他显示缩放，不改变 V 项整体验收状态。

**2026-12-27 标题栏拖动区修复（V-09 补记）：** 74f68d18 让应用接管透明标题栏拖动后，只有工具栏右侧空白和设置页顶条能拖动窗口。本轮按用户选定的方案 B 修改：`shell::window_drag_area` 统一接管工具栏整行（含左侧留白与按钮间隙）、标签栏整行、侧栏品牌行和设置页顶条，左键按下调用 `start_window_move`，双击调用 `titlebar_double_click`；按钮、标签等可交互子元素在按下时 `prevent_default`，拖动接管据此跳过，原 `title_drag_space` 收敛为纯布局的 `title_bar_spacer`；`docs/ui-spec.md` 的顶部、侧栏、画布三条同步。工程门禁 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 通过（1895 passed、0 failed、4 ignored）。隔离 `HOME` 的 debug 实例（960×640，100% 缩放，macOS arm64 简体中文）合成鼠标取证：主检查 18 项，顶栏左留白、按钮上下间隙、分隔线间隙、右侧空白、侧栏品牌行左右、标签栏空白均可拖动并复位，正文区与状态栏不移动；控件 19 项，侧栏开关显隐、新建文档、新建标签、切换标签均生效且不移动窗口，从侧栏开关、新建文档、设置齿轮、标签、新建标签上按下拖动均不移动窗口也不触发点击；设置页 6 项，齿轮打开设置、顶条可拖、内容不可拖、Esc 返回；双击 6 项，品牌行、顶栏空白、标签栏空白双击缩放至完整可见区，再次双击还原。原始输出见 `logs/validation/titlebar-drag-fix/run-1/`。只覆盖 macOS arm64 debug 构建与当前窗口尺寸，不改变 V-09 整项和其他平台结论。

**2026-12-27 本地验证产物清理：** 用户要求清理本机全部构建中间产物与日志。本地忽略目录 `logs/validation/` 下的原始命令输出、截图与机器采样已统一删除，Cargo `target/` 构建缓存、`scripts/__pycache__` 与 `tmp/` 下本地渲染二进制一并清除（均为可重建产物，不入库）。本文及其他规范保留的 `logs/validation/` 路径只作已核查运行的历史定位，不再表示本机仍有可读原始文件；2026-12-27 V-09 原生外观复验的结论、范围与缺口已回填上文条目。后续复查须重新运行对应入口，不补造旧记录，不将清理推定为未测项通过。

**2026-11-03 验证取证语言范围：** 用户裁决以后验证不需要双语验证，只需要验证中文（见[决定 §24](./decisions.md#24-2026-11-03-验证取证只做中文)）。界面语言的人工/原生取证只做中文，不再切换系统首选语言复验英文；catalog 的 zh-CN/en 键与占位符自动校验、缺键/漂移反例继续保留。2026-11-03 已取得的英文启动记录保留为裁决前的事实，后续复跑只核对中文。本条不改变 APP-04 产品范围，也不表示任何 V 项整项通过。


**2026-11-23 归档前工程复核：** 按[决定 §45](./decisions.md#45-2026-11-23-当前开发验收仅限-macos)，本轮仅要求当前 macOS arm64 主机验收，其他平台保持未测。统一入口 `python3 scripts/check_workspace.py --cargo-home <已核对隔离缓存> --output-dir logs/validation/m2-archive/2026-11-23-workspace-retry` 完成 39 项检查，全部 exit 0；workspace 测试 1056 passed、0 failed、3 ignored，fmt、Clippy、依赖/八成员 lint/安全/公共 API/catalog 与守卫自测通过。OpenSpec 全量严格校验 13 项通过，独立复审未发现当前原生窗口修改的未解决重要 finding。上述只证明当前工程状态；混合行尾编辑保存重开、Unicode 相邻组合、同块跨 900ms 逐组撤销仍待本轮真实窗口补证，M2 与 V 项整项状态不据此改变。

**2026-11-23 M2 阶段出口（macOS arm64）：** 按[决定 §46](./decisions.md#46-2026-11-23-m2-阶段出口验收macos-arm64-范围)，M2 最小出口通过，M2 18/18、W4 14/14、W5 13/13 在本轮 macOS 范围收口。真实补测 `logs/validation/m2-archive/2026-11-23-exit-native-run-4/` 覆盖同块跨 900ms 三组输入逐组 Undo/Redo、emoji 选区 IME 确认及组合符取消、实体/转义邻接组合、混合行尾双模式编辑保存重开；完整采样与独立预期重验通过，两进程自然退出 0，输入法恢复。其他平台/不同缩放、完整生产插图/AC-10、clean 自动重载两历史入口同次原生组合链、断电/网络盘及完整 V-07/V-08 保留后续。所有 V 项仍未整项完成，正式三平台同发不变。

**2026-11-23 原始验证记录清理：** 用户在 M2 验收与归档后要求提交、合并至 main，并删除 `logs` 内的验证记录。本轮 `logs/validation/` 原始命令输出、截图与机器采样在合并后统一清理；本文及其他规范保留的这些路径只作已核查运行的历史定位，不再表示本机仍有可读原始文件。必要结果、环境、范围和缺口已回填本文与决定 §46；可复跑脚本、测试、固定输入和独立预期继续入库。后续复查须重新运行对应入口，不补造旧记录，不将清理推定为未测项通过。

## M1 分项状态与复跑入口

**2026-11-02 M1 apply 进度：** OpenSpec `m1-single-window-readonly` 已开始实施。夹具、Markdown 只读语义/映射/脚注目标、DocCore 只读边界与只读文件会话已完成无头分项；映射空窗口/Hidden 边界及 FIFO 阻塞/文本预算顺序修复有独立审查和回归。M0 豁免缺证仍保留。用户已批准原生后端候选 `gpui-pre-macos@0.3.9` + `sys-locale@0.3.2`、`cbindgen@0.28.0`/`option-ext@0.2.0`/`dwrote@0.11.5` 三个精确 MPL 例外、`libloading@0.8.9` 的精确 ISC metadata-only 完整路径例外、`wasi@0.11.1`/`wasip2@1.0.4` 原列及新增9条精确 metadata 边，以及七场景 M1 GPUI 组合图指纹。工程准入 all/all-features、macOS ARM/Intel、Windows x64、Linux x64/ARM 七场景已通过；完整自测117/117、path union14/14、许可证自测13/13通过，五个桌面 target tree 均不选中 dwrote/libloading。当前环境没有 `xcrun metal`，原生依赖编译不能越过 shader build；尚未创建/验证窗口、未执行系统语言 GUI 观测、未做 1 MiB 可视化滚动。Windows 10、Intel Mac、Linux 仍未做真实平台实验，不能声明 AC-16 或 V-01/V-05/V-07/V-09 整项通过。证据见 [M1 原生准入候选方案](../openspec/changes/archive/2026-11-13-m1-single-window-readonly/native-admission-proposal.md)及 `logs/validation/m1-single-window-readonly/2026-11-02-apply/`。

**2026-11-03 M1 原生入口进度：** 4.1 准入门已完成；`app` 现在读取系统首选语言并调用 `aline-ui::run_application`，macOS 原生入口和一个本地化空状态窗口构造已写入源码。锁定 GPUI 的静态复审确认初窗失败立即以状态码 1 退出、最后窗口关闭时退出。catalog 专项测试、Linux 目标 app 检查、`-D warnings` Clippy、UI 测试目标编译和完整 fmt 检查通过；完整准入/lint/safety/public API 守卫通过。完整 workspace Clippy 与测试仍被 `gpui-pre-apple` 的 Metal shader 构建阻断（缺少 `xcrun metal`），因此 macOS 专属源码尚未完成实际 Rust 编译，未运行原生窗口或观测系统语言。4.2/4.3 保持未完成；V-01、V-05、V-07、V-09 仍未整项通过，未取得 1 MiB 可视化滚动证据。原始输出见 `logs/validation/m1-single-window-readonly/2026-11-03-continue/`。

**2026-11-03 Xcode 环境复查：** 用户已安装 Xcode 27.2，但当前全局 developer directory 仍为 Command Line Tools。设置进程级 `DEVELOPER_DIR` 后可读取 Xcode 版本；`xcrun --find metal` 被未接受的 Apple Xcode/SDK license 拦截，Metal Toolchain 状态尚未确认。`xcode-select --switch` 要求 root 权限，本轮未切换全局设置。待用户在本机接受 Apple license 后，再以 `DEVELOPER_DIR` 重试，不把“已安装 Xcode”记为 Metal 编译器可用。检查输出见 `logs/validation/m1-single-window-readonly/2026-11-03-continue/xcode-detection/`。

**2026-11-03 Xcode/原生空窗复核（更新）：** 用户完成 Xcode 首次运行配置并安装 Metal Toolchain；当前 `xcode-select -p` 指向 Xcode 27.2，`xcrun --find metal` 和 `xcrun -sdk macosx metal --version` 均成功。`cargo fmt --all --check` 与 `cargo build -p aline --locked --offline` 通过；完整 `scripts/check_workspace.py` 汇总也通过。启动 `cargo run -p aline --locked --offline` 后，真实 macOS 单窗显示本地化空状态（本次系统首选语言为中文），退出后 Cargo 进程以状态码 0 结束。初次截图发现内容区域未设背景/文字色，已按现行 UI 颜色契约修复，并由后续真实截图复核。截图与原生构建输出见 `logs/validation/m1-single-window-readonly/2026-11-03-continue/native-window/`、`native-build-run-after-metal/`；环境探测历史见 `xcode-detection/`。这只完成原生入口/空窗分项；默认语言随系统的完整验证、打开文档、1 MiB 可视化滚动、V-01/V-09 整项和 AC-16 均未完成，Windows 10、Intel Mac、Linux 与 M0 豁免缺证仍保留。

**2026-11-03 M1 语言、打开与 1 MiB 虚拟阅读实测：** macOS arm64 / 27.2 的系统首选语言从实际全局 `AppleLanguages=zh-Hans-CN` 切为 `en-US` 后，分别全新启动最新离线 app 并截图核对英文、恢复 `zh-Hans-CN` 后核对中文；未使用 `LANG` 或应用测试注入。该英文切换属裁决前记录，按[决定 §24](./decisions.md#24-2026-11-03-验证取证只做中文)后续复跑只核对中文。`aline-app-core`、`aline-ui catalog`、`aline` 三组 Cargo 测试通过，截图、系统语言前后状态和启动输出见 `logs/validation/m1-single-window-readonly/2026-11-03-continue-02/catalog/`。真实原生窗口通过系统文件选择器打开生成器创建的精确 1,048,576 字节多短块夹具，在 Visual 与 Source 分别 Home/End 滚动；Visual 42,800 项、可见渲染项 10～13，Source 42,801 行、可见渲染项 16，高度缓存上限 256，首尾截图及调试度量见 `.../2026-11-03-continue-02/virtualization/`。这是 macOS debug 可视化滚动分项，不是 Release 性能基准，V-05 未通过；V-01/V-07/V-09 仍未整项通过，AC-01/09 仅能报告有证分项，不能宣称完整 AC-16。Windows 10、Intel Mac、Linux 和 M0 豁免缺证继续保留。

**2026-11-03 V-07 用户裁决的解析分项：** SoftBreak `a\nb` 保留带来源可见换行；有限 HTML 子集以外的 void 标签显示原标签；未支持非 void 容器按完整原文显示标签与内部空白。新增反例/绿测与独立 `.drawn` 预期后，`cargo test -p aline-markdown --locked --offline` 全部通过（17 个测试目标）；完整原始输出含早期金样冲突和修正结果见 `.../2026-11-03-continue-02/v07-contract/`。这不代表其他 V-07 语义、像素命中或原生 HTML 视觉样式通过。

2026-11-01 清理过程文档时保留的状态摘要：已有八成员 workspace、无头引擎/宿主与依赖/lint/安全/公共 API 守卫；**M0 出口未闭合，不能进入依赖该出口的 M1**。现有 OpenSpec 勾选不等于重新核实完成，继续以原任务与实际代码/测试逐项核对。旧过程目录已清理，历史报告引用仅说明当时事实。
- **2026-11-02 用户验收裁决：**用户明确指示“全部给通过”。据此，M0 任务 48/48、E1–E7 与 M1 门禁记为**用户验收通过**；1.3/1.4/9.2 的逐包替代/必要性人工复核、E2/E4/E5/E7 的整项验证、E3 的全量夹具、E6 的未测项、V-01～V-09 以及真实 IME/保存/跨平台仍未执行。该裁决是风险接受，不是证据补齐；本文件及历史段落中的“未闭合/未通过”保留为当时证据事实，不得改写成已执行或已验证。M1 未在本轮启动；提交、推送、OpenSpec 归档需另行明确指令。验收裁决回填后已复跑 OpenSpec strict：`run-21-openspec-acceptance/stdout.log` 2/2、exit 0；`git diff --check` exit 0。

- 2026-11-02 R14 前一轮：macOS arm64、登记 Rust 1.98.1。直接 Rust 三门禁及明确 warm-cache 的统一 `check_workspace.py` 曾通过；登记隔离 Cargo cache 缺 registry 源码/包缓存，旧轮结果见忽略路径 `logs/validation/m0-resume/run-1/`。此轮早于最新 6.7 测试改动，不单独作为最终代码状态证据。
- 2026-11-02 R14 最终复跑：macOS 27.2 arm64、登记 Rust/Cargo 1.98.1，`CARGO_NET_OFFLINE=true`。原始登记隔离 Cargo cache 在 run-06 完整入口 exit 1：fmt=0，Clippy/test=101（缺 `rust-embed`），dependency=1，public-api=1（8 个隔离编译夹具依赖无法解析）；工程/lint/safety 正常与自测为 0。随后仅将既有本机 warm cache 中 339 个经 lock checksum 核验的 registry archive 与 index 离线复制到登记隔离 Cargo home，未联网、安装/升级工具或改锁文件/指纹；run-07 对该已播种登记 cache 的统一入口 20 项均 exit 0。显式 warm cache 独立 run-06 入口也 exit 0。两种成功结果都不能改写原始空登记 cache 的失败事实；分别的命令、退出码、Cargo home 与限制见忽略路径 `logs/validation/m0-resume/run-20261102-06/` 与 `run-20261102-07/`。Rust 三门禁通过，workspace 48 个测试 binary 共 365 tests passed。该轮早于导航索引实现，最新代码状态的统一门禁见下文 run-19，不能把本轮的 365 写成最终计数。run-09 GPUI 0.3.9 / edition 2024 隔离候选在当前 macOS arm64 下 metadata/check/build/fmt/Clippy 均通过；不支持版本有 Cargo 解析拒绝诊断。tool 版本、工作目录映射、锁/源码身份见 `logs/validation/m0-resume/run-20261102-09/gpui-candidate/summary-final.json`。候选未声明 MSRV，Intel Mac/Windows/Linux 未构建。八成员 metadata 为 347 个 packages，依赖图包含七个目标解析场景；目标解析不代表跨平台 Cargo 构建。
- R14 原始 46 项（排除 R07 后增 6.9）为 **42 已核实、4 证据不足、0 与事实不符**；本轮新增解析 fixture 全树/Gap 分区、映射绘制文本、脚注回退保护范围/投影映射对照和标题源码锚点差分。成功复用样例不包含保护区间（相关语法会整体拒绝复用）。**2026-11-02 导航索引收口（任务 6.7/6.10）：** `Parsed::navigation()` 返回独立只读 `NavigationIndex`（Heading/Toc/FootnoteReference/FootnoteDefinition），20 例导航测试覆盖顶层标题级别/范围、TOC 来源与全部顶层标题目标、脚注双向目标、大小写差异、重复标签、嵌套边界、同快照、多标签预算、预算恰好等于/边界-1（T×H、R×D）与原文回退；30 例复用测试对真实命中只重定位并比较 `Heading` 条目，旧源码/目标绝对范围直接使用失败，嵌套 Heading 容器复用后无导航条目，嵌套 `[toc]` 容器可随容器复用但无条目，仅 FootnoteReference 与嵌套脚注定义分别拒绝；生产 `same_block` 仍只比较块种类与块文本。因此 6.7/6.10 可勾选，但不表示 V-05 或完整导航复用通过。1.2 当前 macOS GPUI 候选组合已在 run-09 复现并勾选；MSRV 未声明且跨平台构建未执行。1.3 仍缺逐包同类替代论证（现有替代结论为分支/引擎闭包级），1.4 的人工复核也明确未把分支级替代写成逐包结论；9.2/E1 因同一缺口仍不足。用户已裁决 T-8-17：有效非空普通输入草稿开始即清除旧 redo 分支；拒绝输入与 IME 取消分别保留分支，已有回归通过。独立复核发现的旧实现行为已由对应测试修复覆盖。OpenSpec 共 48 项（含 R07 的 6.9），当前 48 项勾选、0 项未完成；其中 1.3/1.4/9.2 为 2026-11-02 用户验收裁决通过，逐包人工复核未执行，保留为验收豁免而非证据性验证。勾选数不表示证据性验证完成。
- 2026-11-02 导航收口最终统一门禁：`logs/validation/m0-closeout-20261102/run-19-workspace-final/` 的 20 项入口均 exit 0（含 fmt、Clippy `--all-targets --locked --offline -D warnings`、test、工程/依赖准入、lint/safety/public API 正反例与输出路径检查）；`cargo test --workspace --locked --offline` 实跑 49 个测试 binary（含 doc-test）共 395 passed。`run-16-engineering-final/` 七场景 exit 0（metadata 347、选包 313），`run-14-admission-self-test/summary.json` 115/115，`run-19.../public-api/summary.json` 12 例通过。环境为 macOS 27.2 arm64、Rust/Cargo 1.98.1、登记隔离 Cargo home 与 `CARGO_NET_OFFLINE=true`；该 cache 已由经 lock checksum 核验的 archive/index 播种，不能写成空缓存或跨平台构建成功。OpenSpec strict 在文档回填后复跑：`run-20-openspec-final/stdout.log` 2/2 通过、exit 0（OpenSpec 1.13.2）；同轮 `git diff --check` exit 0，`Cargo.toml`/`Cargo.lock` 无改动。
- 2026-11-11 M1 7.3 统一门禁事故与修复：登记隔离 Cargo cache 已空（`registry` 仅 `CACHEDIR.TAG`，无 index/archive），`cargo metadata --offline --locked` 报 `no matching package named 'sys-locale' found`（该包由 2026-11-03 的 `328b07ec` 引入，非本轮改动；本轮 diff 不含任何 manifest/锁文件改动）。首次完整入口 `2026-11-11-73-workspace/` 因此 4 项转红：`clippy`/`test` exit=101、`dependency` exit=1、`public-api` exit=1（隔离 lock 生成失败）；`fmt` 与全部自测 exit=0。**该失败在 `git stash` 后的干净树上同样复现，属既有环境缺陷，与本轮改动无关。** 根因定位为两处：登记隔离 cache 无 registry 缓存；且本机 warm cache 中的 `sys-locale-0.3.2.crate` 归档损坏（16910 字节、SHA-256 `b1e99de5…b50d`，与 `Cargo.lock` 的 `8eab9a99…626c4` 不符，而 crates.io 上游归档逐字节匹配锁值）。修复方式沿用 2026-11-02 的既有做法：把本机 warm cache 中经锁 checksum 逐项核验的 427 个 registry archive 与 index 离线复制进登记隔离 Cargo home（426 个直接复制，`sys-locale` 用 checksum 匹配上游的归档），不联网安装/升级工具、不改锁文件或指纹、不预装 `registry/src`；同时以同一校验归档修复 warm cache 中的损坏副本。修复后 `2026-11-11-73-workspace-rerun/` 全部 35 项 exit 0，`cargo test --workspace --locked --offline` 60 套件全 ok、0 failed。原始失败记录与修复后记录分别保留，不以重跑覆盖失败事实。
- 矩阵源规格为六项 capability **16R/45S**，治理 delta **1R/2S**，合计 17R/47S；R07 在原 16R/44S 后增加 S36，6.9/S36 不计入原始 46 项任务。核对口径区分测试断言与 Scenario 全部 WHEN/THEN：S11 已覆盖待定 Undo、组合取消/旧身份失效及用户裁决的 redo 分叉分支；有效新输入截支、无效输入拒绝保支与空字符串无变化保支由不同断言核对，但组合状态仍是模拟状态，不代表原生 IME。S13 的旧解析/投影拒收有测试；写盘回执只在测试中检查 `Written.bytes()` 并调用 `into_baseline`，production host coordinator/实际快照结算未接线，仍为部分覆盖。E1/E2/E4/E5/E7 未闭合；E3 限 basic fixture；E6 仅登记未测项。V-01～V-09 仍无整项通过。 2026-11-02 用户验收裁决：E1–E7 与 M0 出口按现有证据记为验收通过；上述未闭合/限 basic/仅登记及 V-01～V-09 未整项通过的事实保留，不写成已执行或已验证。
- 原始行尾表示、Unicode17 精确准入与 GPUI 指纹批准已迁入[决策记录 §15～17](./decisions.md#15-2026-10-31-原始行尾表示与存储等价确认)，不再依赖临时报告维持契约。
- 单元/集成验证由 `crates/*/tests/` 和源码旁测试执行，固定输入及独立预期在 `tests/fixtures/`；门禁与正反例在 `scripts/`、`scripts/fixtures/`。统一复跑入口为 `python3 scripts/check_workspace.py --cargo-home <已核对的隔离缓存>`，脚本负责将运行输出写入 `logs/validation/`，不自动安装工具或下载依赖。
- 真实 GPUI/IME/焦点与窗口、Intel Mac/Windows10/Linux、远端 CI、已有文件替换/协调/多资源事务等仍未验证；Release 性能已由 2026-11-10 的 360 样本矩阵按分项完成（V-05 首轮，未冻结门槛）。以下 V-01～V-09 继续按各自完整出口执行，不由基础测试或分项记录推定整项通过。

**2026-11-13 M1 交付复核修复（18.1～18.4，非能力通过）：** 独立复核提出的三项缺陷已修复并由无头回归覆盖。其一，`ReaderIndex` 原先让源码分片共享逻辑行上限，最大合法行数的长行文档会被误判 `Budget`；现先按 `LineIndexBudget` 校验逻辑行，再用“行数 + 源码字节 / 4093”作为分片虚拟项上限，每个非末片至少 4093 字节使额外项受实际字节数上界约束，`checked_add` 失败仍返回 `Budget`。其二，文档发布原先把 `ReaderSurface` 建立放在会话替换之后，准备失败会留下“新文档 + 旧阅读面”；现 `ReadonlySession::accept_open_with` 在发布点之前运行宿主准备闭包，初始模式、`ReaderSurface::new` 与 `prepare` 全部成功才同时替换文档与视图，失败保留旧文档/模式/位置并写入反馈，首次打开失败保持无文档。其三，整源解析回退（`BudgetExceeded` / `RawFallback`）原本只在结果树里降级，UI 仍按成功 Visual 打开；现按诊断映射 `reading.parse_budget_fallback` / `reading.parse_raw_fallback` 双语键、强制 Source 只读原文并在通知区持续显示，4 MiB 大小提示保留。`cargo test -p aline-ui --lib` 128 passed/1 ignored（新增分片预算、发布失败保留旧文档、首次打开失败、过期完成不准备、解析回退默认 Source 与诊断映射用例），`cargo test -p aline-app-core` 2 passed，`cargo clippy --workspace --all-targets -- -D warnings` 与 `cargo fmt --all --check` 通过，完整 workspace 测试与 OpenSpec/链接/差异复查见 `logs/validation/m1-single-window-readonly/2026-11-13-18/`。**边界：** 本轮没有新增真实窗口、跨平台或性能证据，V-01/V-04/V-07/V-09 与 AC-15/16 仍未整项通过，M1 阶段出口不因任务勾选而通过；Windows 10、Intel Mac、Linux 与 M0 豁免缺证继续保留。

**2026-11-13 M1 出口裁决（macOS arm64 范围，[决定 §43](./decisions.md#43-2026-11-13-m1-阶段出口裁决macos-arm64-范围)）：** 按 `docs/v1-architecture.md` §13 M1 出口行逐条核对 2026-11-11 的 13 行证据与本轮复读的原始产物，M1 阶段出口在 macOS arm64、scale 2、界面中文范围裁决收口。满足项：原生单窗打开/渲染/点击；变高块与源码行视图；HTML/灰区/大纲/普通代码行号；AC-01 阅读/字节分项（五样本七步，磁盘与内存源码逐字节相等、无草稿、历史为空、revision 0/0）；AC-09 展示/只读分项；1 MiB 真实滚动（比例 0.0／0.0027／0.0018／1.0／0.0，213 次滚轮 + 2 次键盘事件）；V-03/V-04/V-05/V-07/V-09 的 M1 分项；骨架/工具栏/状态栏/列宽/中文界面；macOS 首轮冒烟与 Win10/Intel 目标保留。**M2 入口解锁但未开始**：M2 伞变更尚未建立，V-08 身份/事务方案仍是 M2 实现前置，W4/W5 不得提前接线。**V 项整项状态不变：** V-01 归 M5/M6，V-04 归 M4/M6（中文避头尾/face 身份/平滑已按决定 §35/§41/§42 记为接受已知限制，运行中字体重排归 M4），V-07 归 M2/M3（编辑/IME/跨块/格式化仍在 M2/M3，代码块真实横向滚动交互列为 M2 入口待办），V-09 归 M4～M6（完整设置/菜单/主题矩阵与三平台未测，候选数值未冻结）。**保留项：** M0 2026-11-02 验收豁免缺口、跨平台、真实 IME/焦点/候选窗、辅助功能文本暴露、性能门槛与视觉数值未冻结、真实初窗失败收据结构不可达（决定 §42）。**不声称**任一 V 项或 AC-15/16 整项通过、跨平台或发布门禁通过。核对与回填见 `openspec/changes/archive/2026-11-15-m1-exit-adjudication/`；本轮未新增平台实验。

## M4 入口核对（2026-11-25）

**2026-12-03 M4 设置实窗补证。** macOS arm64、简体中文隔离窗口用损坏的语言配置启动，从设置内重置通用配置后诊断消失，外观暗色保留，关闭自动保存成功写回。在测试文档存在编辑草稿时分别切换正文、源码与代码块换行，三项设置落盘。Escape 返回后仍能看到原草稿，夹具磁盘字节与初始样本一致。回执见 `logs/validation/m4-plugins-and-themes/2026-12-03-m4-exit/settings-native-retry-08/settings-results.json`。本轮只按分项取证。

本轮只在 macOS arm64 取证，原生界面使用简体中文，沿用已测 2× 基线。Windows、Linux、Intel Mac 及其他缩放保留待测。M3 已完成当前范围的出口核对并归档。V-02～V-04 契约、V-06 资源限额和 V-07 统计口径仍由 M4 前置任务处理。

**2026-12-03 M4 出口前复核分项。** 按实窗清单逐项核对应用内嵌的四家族三模式 PNG，12 个文件的尺寸、长度及 SHA-256 均一致。以旧生产导出矩阵产物复跑 PDFKit 页盒与墨迹边距、DOCX 结构与 Quick Look、HTML 样式结构：8 份 PDF、15 份 DOCX、2 份 HTML 均通过回读。原始产物复读报告见 `logs/validation/m4-plugins-and-themes/2026-12-03-m4-exit/export-readback/report.json`。当前主题工作仍需核对字号、行高等字段的视觉可用范围，M4 出口及 V 项保持开放。

**2026-12-03 M4 实窗复验分项。** macOS arm64、简体中文、2× 下图片预览及链接／图片插入对话框驱动通过。正文媒体、代码控件和行内公式的运行因窗口前台或焦点不符未完成。命名图片插入的截图显示已保存，但字节断言发现默认相对路径生成了重复的 `./`。相对引用生成已修正，6 项命名插图定向测试通过；驱动现用临时 HOME。修复后仍需复跑实窗，现有输出见 `logs/validation/m4-plugins-and-themes/2026-12-03-task-6.2-native/`。

**2026-12-03 M4 实窗复验分项（复跑收口）。** 上条的「修复后仍需复跑实窗」已完成：macOS arm64、简体中文、2×，隔离配置与隔离主题根，8 个原生驱动复跑，原始产物在 `logs/validation/m4-plugins-and-themes/2026-12-03-task-6.2-native/`。逐 AC 覆盖（对齐 `docs/v1-prd.md` §7 验收标准表与 `docs/v1-architecture.md` §13 的 M4 出口行）：**AC-12 覆盖**——`highlight_table-round4` 的代码段 22 项全通过，跟随/固定两维各 12 种应用组合全覆盖，两种混合配置成立，关闭高亮回退内容主题普通配色且再启用恢复独立配置；同轮的表格增强项「表格矩形可定位」失败（无障碍树未暴露表格矩形），改由独立进程 `highlight_table-round4-table` 复测 **8/8 通过**，两段合计无遗留失败项。**AC-13 覆盖**——`theme_install-round9` 六例全通过：合法包装入且不自动应用、冲突 ID 拒绝且原主题目录字节未变、schema 2／非法字段／路径穿越三类拒绝且主题根无半安装目录、手工删除后刷新不再列出。**AC-11 部分覆盖**——`code_controls-round2`（关闭高亮、再启用恢复、取消语言选择保留源文、一步撤销）与 `body_media-round2`（插件关闭时正文图片仍绘制、外链交给平台、远程图未取回）。**AC-15 部分覆盖**——`settings_closeout`（设置页返回保编辑上下文、三项换行开关落盘、损坏配置经分区重置后修复）、`inline_math-round2`（5/5：公式源码回退反馈、命中回到原 Markdown 字节范围、关闭后文件字节一致）、`list_rows-round2`（`opened: true`、`source_unchanged: true`）。**AC-20 部分覆盖**——换行与全局设置同 `settings_closeout`，界面语言按[决定 §24](./decisions.md#24-2026-11-03-验证取证只做中文)只做中文取证。**AC-10 实窗未覆盖**（未命名插图、首次保存、另存为与失败路径仍由 3.2 的无头用例与既有取证承担），**AC-14 本轮未重做窗口导出**（沿用 4.4 的 25/25 回读），**AC-19 沿用 3.3 取证**。

**2026-12-03 M4 实窗复验的失败轮与原因。** 15:41—15:59 第一批并行启动的驱动互抢前台，失败属取证环境而非产品：`body_media` 报「激活后前台实例应为 97872，实际 57341」，其余报 `window_not_focused`、`background_unavailable`、`runtime_timeout`；结论是 GUI 取证驱动必须串行执行、每个驱动独占前台，改为串行复跑后全部通过。系统打开面板不是应用的 key window，Orca 的前台投递覆盖不到面板，`highlight_table` 的第二、三轮因此失败，改用 cua-driver 按面板自身窗口号投递按键（`scripts/m4_open_cua.py`）后夹具打开稳定通过。主题安装按句柄逐级以 `O_NOFOLLOW` 打开目录，macOS 的 `/var` 是指向 `/private/var` 的符号链接，临时目录路径需先解析为真实路径，否则界面提示「主题目录不可用。」；该拒绝符号链接祖先是产品的安全约束，本轮作为已知约束记录。另有两条取证脚本问题已修正：AXPress 对屏外元素不派发（按钮须先滚动到可见），系统文件面板的 OK 按钮在选中文件前为 `enabled=false`（改为读状态驱动：写路径→回车→OK 可用即按）。失败轮一律写入新目录保留，不覆盖既有产物。

**2026-12-03 M4 实窗复验的未测环境与 V 项余量。** Windows、Linux、Intel Mac 与非 2× 缩放全部未测（沿用[决定 §45](./decisions.md#45-2026-11-23-当前开发验收仅限-macos)），英文界面未测（决定 §24），多窗口、文件树拖拽与工作区路径联动归 M5。按本文件开头的口径，V-01～V-09 **均未整项完成**；本轮新增分项不改变任一 V 项的整体状态。

**2026-12-03 M4 出口确认与归档。** 按用户裁决，M4 在 macOS arm64、简体中文、已测 2× 范围通过出口并归档，裁决原文与依据见[决定 §47](./decisions.md#47-2026-12-03-m4-阶段出口验收macos-arm64-范围)。出口依据是上段的实窗复验分项记录，未覆盖项不追认为通过：AC-10 实窗未覆盖，AC-14 本轮未重做窗口导出（沿用 4.4 的 25/25 回读），AC-19 沿用 3.3 取证，AC-11／AC-15／AC-20 为部分覆盖。**V-01～V-09 仍均未整项通过**，本段不改变任一 V 项的整体状态。出口前按用户裁决只补齐一项：启动扫描在排他锁证明没有安装事务在途时，先清理保留命名空间（`.aline-theme-`）里的隐藏 staging／隔离目录；删除按目录句柄相对进行，不跟随符号链接、只解除链接自身、删除前复核条目身份，并受条目数与 2 秒预算限制；清理失败登记独立诊断（诊断类别「残留清理」、状态「清理失败」，提示打开主题目录手动删除隐藏临时条目），中英双语目录同步新增 `category_cleanup`／`status_cleanup`／`fact_cleanup`／`fix_cleanup`。无头回归覆盖：保留条目在扫描可见主题前被清理且符号链接目标不受影响、目录不可写时登记独立诊断、别名链接不被清理且仍触发容量错误；隔离区仍永不算主题，原主题与当前文档不受影响。自带字体主题包本版不发布，生产 ZIP 仍在发布前明确失败并保留原主题与当前文档；`==mark==` 背景色按已知限制登记，不补主题字段。保留未测边界：Windows／Linux／Intel Mac 与非 2× 缩放、英文界面、多窗口与文件树路径联动（归 M5）。**出口门禁**：统一入口 `scripts/check_workspace.py` 在登记的隔离 Cargo 缓存上复跑，39 项全部 `exit=0`（`summary.json` 的 `passed` 为 `true`），其中 `cargo test --workspace` 为 1465 passed / 0 failed / 4 ignored；仓库级 `openspec validate --all --strict` 在归档后为 17 passed / 0 failed。首次门禁运行在最后一项 `prune-validation-logs-dry-run` 执行期间被后台时限中断，已完成的 38 项全部 `exit=0` 但未生成 `summary.json`，其产物目录原样保留、不删除不覆盖。

**2026-12-03 M4 出口后补齐两项快捷键与查找面板缺口（[决定 §48](./decisions.md#48-2026-12-03-m4-出口后补齐快捷键上下文与查找面板豁免)）。** §47 登记为开放的两项按用户后续指令闭合：快捷键一览收录 `M4Preferences` 上下文（关闭设置面板 Escape、聚焦下一个控件 Tab、聚焦上一个控件 Shift-Tab，对应本次改动前已存在的 `M4Preferences` 上下文键位绑定），查找面板 `#[expect(dead_code)]` 预留方法 `focused_field` 整体删除（全仓库无引用点，焦点行为不变）。**本轮只做无头门禁，未做实窗取证**：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`（1465 passed / 0 failed / 4 ignored，95 个测试二进制）、`check_ui_catalog` 与 `check_ui_tokens` 通过；快捷键一览的实际呈现、设置页 Tab 循环与查找面板焦点仍属 UI §14 与 V-09 未测项，**不追认为实窗通过**。**V-01～V-09 仍均未整项通过**，本段不改变任一 V 项的整体状态；§47 的出口依据、逐 AC 覆盖与其余登记缺口（侧栏与位置标题只随滚轮事件同步、设置持久化只在 macOS arm64 取证）不变。

**2026-12-04 M4 复核修复回归。** [变更任务](../openspec/changes/archive/2026-12-04-m4-review-fixes/tasks.md)记录七项修复。当前 macOS arm64 的自动回归覆盖图片目录变更后另存与撤销历史、跨目录写入回撤、导出资源冻结与迟到回执、源码高亮投影与缓存、外观选择队列，以及同标识主题包冲突与显式重选。工作区测试 1476 通过、4 忽略。原生验证宿主已启动并取得窗口状态，双视图着色矩阵与跨平台窗口验证未复跑。受管图片身份按打开会话记录。历史文档重新打开时，若旧目录已不在配置且缺少来源记录，不能仅凭 Markdown 判断图片是否由应用管理。

2026-11-25 补记：入口复核发现的出口级缺项已并入 M4 变更——代码块语言/复制控件（任务 4.5）、导出选项矩阵（4.4）、Mermaid 自定义主题导入与管理（4.2）、链接/图片编辑弹窗与图片右键操作（3.4）、状态栏外观模式与快速主题入口（5.4），并新增 `ui/main-window-layout` 与 `ui/editable-document` 的规格 delta。M3 登记的列表呈现缺口（多项列表开块时同一项同时出现在输入区与阅读行，归 V-09／EDIT-02）由任务 4.6 在 M4 修复；修复前仍按已知限制记录，修复后回填本段与 M3 归档引用。

**2026-11-30 M4 4.6 列表呈现回归（V-09／EDIT-02 分项）：** macOS arm64、简体中文、2× 原生窗口打开嵌套列表，点击第二项实际进入编辑（接受命中时 `open=true`、历史深度与修订号均为 0）。打开前、编辑中、Escape 后，逐帧 OCR 均只识别到一次首项、子项、第二项及前后相邻正文，夹具磁盘字节一致。无头测试另覆盖草稿缩短、引用内松散列表、长列表关闭后的源码锚点恢复，以及拒绝旧输入回调。原始证据为 `logs/validation/m4-plugins-and-themes/2026-11-30-task-4.6/run-01/` 的 `list-results.json`、截图和 `app.stderr`。该 M3 遗留缺口在已测范围闭合。V-09 仍未整项通过。

**2026-11-30 M4 4.1 代码高亮与表格增强（PL-02／PLUGIN-05/08 分项）：** `scripts/drive_m4_highlight_table.py` 在同一平台环境记录已知/未知语言块的 5/1 个逻辑行号、启停时语法色的出现/消失与固定选项恢复。两维固定及两维跟随各覆盖 12 个应用组合，另取证两种混合配置。第二轮代码阶段 22 项通过，随后第二个文件面板未获焦，表格改为独立进程复测，8 项均通过。原生表格悬停按钮随开关消失/恢复，插入行、插入列保存字节分别与独立期望一致。原始代码阶段的截图、调色板采样与应用日志在 `logs/validation/m4-plugins-and-themes/2026-11-30-task-4.1/run-02/`，表格结果在同级 `run-table-03/report.json`。取证通过调试入口切换配置，设置页和完整内容主题传播仍归后续 M4 任务。

| 事项 | 输入与预期 | 后续归属 |
|---|---|---|
| V-07 统计 | 现有候选口径按源码统计非空白 Unicode 标量，按 LF 计行。对照 `你好，world!` 得 9 字符 1 行、CRLF 计一个换行、尾 LF 保留空行。组合字符、ZWJ、U+0085/U+FEFF 及 Markdown 标记用于区分候选语义；两视图应一致，选区与光标列不得使用 UTF-8 字节数。 | 统计语义与预期由 M4 前置核对后冻结，现实现和无头样例仅为候选。 |
| V-02 导出 | 用真实 PDF、DOCX、离线 HTML 检验 EXPORT-02～04 的纸型/方向/四边页边距、Word 标题正文与代码样式、HTML 样式开关与图片资源策略；预期产物可在对应阅读器打开且保真矩阵有据。 | M4 任务 1.2 冻结后端与格式细则，4.4 接生产实现并回填矩阵。 |
| V-03 支持矩阵 | 分别取证静态/动画图片、SVG、协议与剪贴板、公式语法、Mermaid 图类型与自定义静态主题格式、复制及拒绝行为；预期每项有支持或拒绝的实测结论。 | M4 任务 1.3 冻结清单，3.1/4.1/4.2/4.3 按其接线。 |
| V-04 主题与字体 | 用合法与越界主题包、授权/未授权字体、静态预览与原生能力样本衡量 schema 数值、包体/解压上限、字体激活与透明背景；预期非法包拒绝且不改当前主题，字体失败有回退，透明不支持时同色不透明。 | M4 任务 1.4 冻结默认配置与上限，5.1/5.2/5.3 按其实现，1.5 完成依赖准入，M6 回归。 |
| V-06 资源 | 对文档、单段、表格、图片像素/解码、公式/图表及主题 ZIP/字体分别试验正常、边界、越界和取消；预期保留源文并给出拒绝或降级，无部分发布。4 MiB 为默认源码视图的切换条件，阈值可配置。 | M4 任务 1.4 用实测确定各预算，任务 5.5 核对会话汇总生命周期，M6 回归。 |

## M5 阶段出口核对

2026-12-06 按[架构 §13](./v1-architecture.md)及[决定 §45](./decisions.md#45-2026-11-23-当前开发验收仅限-macos)，M5 当前开发出口在 macOS 27.2.1 (26B131) arm64、简体中文、已测 2× 与对应文件夹具范围内通过。标签、多窗与关闭、文件树与同卷路径事务、系统打开与单实例、末次工作区偏好均有相应证据。M6 的 M5 开发阶段前置已满足。正式发布仍须核验三平台及各 V 项，Windows、Linux、Intel Mac、其他系统版本和缩放明确未测。现场证据在 `logs/validation/m5-application-shell/`，下表的运行号均相对该目录。

| PRD 验收项 | M5 已核对的证据 | 失败、拒绝及未覆盖边界 |
|---|---|---|
| AC-05 保存与恢复 | `run-20261204-m5-2.4-post-migration/` 的真实窗复验涵盖去抖自动保存、恢复代落盘和恢复只入内存。无头用例涵盖分文档计时、后台文档和迟到写盘回执按所有者结算。 | 批量关闭遇保存失败时停止，剩余标签保留（`run-6947zv1n/`）。组合等待沿用 V-08 既有真实 IME 分项，M5 不把全套输入法与关闭交错推定为通过。 |
| AC-06 外改与可撤销重载 | 无头用例覆盖同尺寸同 mtime 外改、干净重载和冲突后可撤销载入，后台回执只更新原文档。临时 APFS 卷实窗删除后，两个已开文档保持内存内容并显示磁盘缺失（`run-vt_vpxru/`）。 | 回收站拒绝、脏文档拦截及取消均保全原件与恢复材料。两种重载入口与所有外改时序的联合原生矩阵、其他文件系统仍待验证。 |
| AC-07 多标签、多窗口与工作区 | `run-db2fqxsa/` 标签栏 15/15，`run-6947zv1n/` 关闭与退出 17/17，`run-g1qqfim6/` 工作区偏好及恢复 21/21。常规重启单窗无标签，关闭工作区保留输入和撤销，旧根不复活。Finder、命令行及重复启动证据见 V-01。 | 取消原生关窗或退出保持进程可操作，保存失败停止关闭，恢复认领只由一个窗口执行（`run-2djentsp/`）。其他平台的关闭、关联和单实例实现待验。 |
| AC-10 生产图片与事务 | `run-2_6aoir8/` 17/17 补上 M4 未测的未命名插图链，覆盖两文档资源隔离、首存重试、跨目录另存、重命名、撤销后的恢复代及重做。 | 取消选址、部分复制和文档写失败均核对了源字节和仍被引用的材料。早轮重命名后原生标题陈旧，修复后文档复验通过，图片旁证 2/2（`run-jcekb1t4/`）。卷、其他资源策略及掉电矩阵仍开放。 |
| AC-15 界面与键盘 | 文件菜单与门控 22/22（`run-wrxic0dm/`），中文键盘链 13/13（`run-afddzoz3/`）。420×580 点窄窗双向揭示标签，关闭中间标签后可直接在右邻输入，设置焦点描边、查找归还和切语言保选区均有实窗记录。双语 catalog 自动检查通过。 | 早轮复现设置焦点在屏外及分区指示不随键盘滚动，返修后正反向揭示和分区同步复验通过。滚动条拖动及惯性滚动的分区同步沿用 §47/48 登记边界。完整界面与降级反馈矩阵仍开放。 |
| AC-18 文件树移动、删除与路径同步 | 拖动及键盘移动 12/12（`run-ru5ioi6e/`），真实文件竞争 7/7（`run-z6s119b2/`），回收站 11/11（`run-vt_vpxru/`）。无头实文件集成核验脏文档、图片及另一窗根的重绑，恢复记录按新路径重新发布。 | 冲突、权限失败、源身份替换与取消保留原件。已发布未确认的分支在受控故障中停止后续写入并重观测。跨卷探针双向返回 EXDEV，生产移动拒绝该情形。树外拖入可作为打开文件的入口，未作为树内移动或导入开放。 |
| AC-19 图片标签 | 生产配置 17/17（`run-79lu7i0w/`），两图一文、独立视口、同路径复用、树选中、损坏后重试、插件停复及重启均已核对。延迟注入单列 4/4（`run-6zv_06y2/`）。 | 停用拦截新预览且正文图片仍可读。后台图片标签关闭后，10 秒注入的迟到结果未使其复活。完整图片格式、网络资源边界和跨缩放矩阵仍归 V-03。 |
| AC-20 设置、语言与布局 | 两窗设置、换行、主题和插件传播 11/11（`run-8pjhhg1s/`），双窗设置合并、过期或写入失败 9/9（`run-2djentsp/`）。工作区偏好 21/21（`run-g1qqfim6/`），切语言保输入及撤销见 `run-afddzoz3/`。 | 设置写入失败保留磁盘，迟到偏好不复活旧根。按决定 §24 人工界面取证使用中文，语言切换用例验证编辑状态连续性。完整外观、换行与跨平台持久化矩阵待验。 |

| 发布验证 | 当前平台阶段依据 | 仍待完成 |
|---|---|---|
| V-01 | 系统 URL、命令行、原生文件拖入 19/19（`run-5z41hq26/`），实际双进程 19/19（`run-i98rb27w/`），Finder、真实替身与默认处理程序 22/22（`run-57j1dhs3/`）。延迟解析错帧用例单列为无头故障验证。 | 一轮 Finder 前台切换失败已保留，最终轮确认前台、原窗和原草稿。Windows 命名管道、Linux 套接字、其他系统关联和安装形态见 7.4 待补矩阵。 |
| V-03 | M4 图片六项回归已在生产配置重跑，关闭后迟到结果另走注入轮。 | 完整图片、公式、Mermaid、协议及其与 DPI/平台组合待验。 |
| V-08 | 后台保存、外改和恢复，工作区打开/关闭，生产图片迁移，同卷拖动与键盘移动、真实回收站及拒绝均有上表对应证据。 | 未获得跨卷复制、校验、删除的生产证据，未开放树外拖入作为移动。真实系统掉电、网络卷、完整权限与平台事务矩阵待验。 |
| V-09 | 侧栏与标签、设置快捷键一览、正反向焦点揭示与分区同步、查找与切语言、关闭邻接及树键盘链已按本机尺寸取证。 | 非 2×、其他平台及完整视觉/设置矩阵待验。额外的尾随换行多行源码 Cmd+A 探测输入投递未确认，已留 V-07 待定位（`run-mtv93x1k/`）。 |

独立审查按 8.3 核对身份注册、路径发布、设置传播和退出重入。后续 7.3 的旧输入帧与 8.2 的设置焦点返修复核均无剩余阻塞问题（`run-3ywfu6ue/`、`run-wz3f5ftl/`）。8.4 的格式、Clippy、workspace 测试与隔离离线统一入口通过。统一入口 39 项均 exit 0，八成员 lint 继承有效，workspace 测试共 1831 通过、0 失败、4 忽略，其中 `aline-ui` 989 通过、2 忽略。8.2 的一次恢复配额锁竞争在单跑及 8.4 两次 workspace 测试中均未复现，持锁者未确认。旧隔离缓存缺失的一次启动拒绝已保留，离线副本复跑结果见 `run-20261206-8-4/workspace-gates-retry/summary.json`。

## V-01 · 三平台兼容与发布矩阵

**2026-12-30 · 正文失活与回窗（分项）。** macOS 27.3.1（26C91）arm64、简体中文、2×，`cargo build -p aline`，两份隔离 HOME 和本地 Markdown 夹具。用 cua-driver 0.70.6 对两个原生窗口取证，激活目标后先截图再按键。浅色窗口回到“中 12｜文测试”后无需补点，首键 4 保存为“中 124文测试”，深色文档未变。后台替换深色夹具后回窗，系统显示磁盘重载提示，新位置在“外部更新｜内容”，首键写入新文本。仅覆盖当前设备，未测其他缩放、多屏切换、Intel Mac、Windows、Linux。原始日志、截图和夹具在 `logs/validation/stabilize-editor-caret-and-focus/{light,dark,review}/`，以下同组证据共用此目录。

**2026-12-25 · M6 本机开发预览。** macOS 27.3.1（26C91）arm64 生成 `target/Aline-0.1.0-arm64-preview.dmg`。只读挂载核对本地临时签名、程序字节、包标识与版本、图标、Markdown Editor / Alternate 声明、Applications 链接和 Finder 布局记录（含背景别名）。错误清单与已占用目标的拒绝测试 2/2 通过。未实际拖装、注册或改默认程序，未做 Finder 目视验收、开发者签名、公证和正式安装验证。当前系统提示 hdiutil 命令已弃用，本次仍可用。发行格式待定。

复跑时在仓库根目录执行下列命令。两个 Python 包仅用于在隔离环境中写入和核对 Finder 元数据。目标已存在时用 `--out <新路径.dmg>` 指定空闲路径。

```sh
cargo build --release -p aline --locked --offline
python3 -m venv target/dmg-tools
target/dmg-tools/bin/python -m pip install ds-store==1.3.1 mac-alias==2.2.2
target/dmg-tools/bin/python scripts/package_macos_dmg.py
```

2026-10-31 M0 组 9 分项：当前 macOS arm64 的正式 workspace 统一门禁为 19/19 exit 0、312 passed，见[9.1 原始记录（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-9/step-9.1/report.md)。它只覆盖无窗口工程与纯状态基础；`--all-targets` 和目标依赖图解析不代表其他 OS/架构构建。**2026-11-11 现状更正：** M1 原生 macOS 冒烟已执行（真实单窗显示/退出、文件打开/取消/关闭、14 项主窗窗口矩阵，见 V-09 段），后续 Windows/Linux、Intel Mac/低系统版本与安装/真实输入仍未执行，**V-01 仍未整项通过**；完整交接见[E6（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-9/step-9.5/report.md)。

2026-11-03 增补：已在 `aline-ui` 源码中装配锁定 GPUI macOS 后端与单个初始空状态窗口，但 `cargo check -p aline --locked --offline`、workspace Clippy 和 workspace test 均在 `gpui-pre-apple` 的 Metal shader build 失败，错误为 `xcrun` 找不到 `metal`。这只证明宿主实现待平台编译，不是原生应用构建或窗口冒烟；macOS 真机打开/关闭及失败退出码仍待实际取证。

顺序固定：先验证 macOS，完成后再验证 Windows/Linux；正式 V1 三平台一起发布。Windows 10、Intel Mac 必须保留。

M0 兼容目标登记（2026-10-30，目标候选，不代表支持或验证通过）：

| 平台目标 | CPU / 系统候选 | 显示环境候选 | 可用取证设备与缺口 |
|---|---|---|---|
| macOS | Apple Silicon `aarch64`、Intel `x86_64`；最低系统待测候选 macOS 14，当前实际主机 27.0.1；最终下限未冻结 | macOS 原生显示环境 | 当前可用设备：MacBook Pro（Apple M5，macOS 27.0.1，`aarch64`），内建 Liquid Retina XDR 及外接 4096×2304 显示器；Intel Mac 和低系统版本取证环境尚未接入 |
| Windows 10 | `x86_64`，测试版本候选 22H2；最终最低 build 与 ARM64 是否纳入待确定 | Windows 原生显示环境 | 本次未接入 Windows 10 设备；安装、显示、输入法、系统集成均未取证 |
| Linux | `x86_64`、`aarch64`；发行版样本候选 Ubuntu 24.04 LTS、Debian 12，最终最低版本待测 | X11、Wayland 为待验证候选 | 本次未接入 Linux 设备/VM；发行版、显示会话与系统集成均未取证 |

目标与设备证据及命令见 [M0 引擎地基验证记录（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/README.md)。当前仅 macOS `aarch64` 主机环境已实际观察；上述其余 CPU/系统/显示值均为候选或缺口，不能据此推断平台支持。验证顺序为先 macOS，再 Windows/Linux；**V-01 仍未整项通过**（macOS 冒烟已按分项执行，Windows 10、Intel Mac、Linux 无任何运行时证据）。

第 1 组已取得隔离 GPUI 核心库的 macOS aarch64 构建和各目标依赖解析证据，见[候选审计（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/admission-2026-10-30/report.md)。系统版本候选用于安排后续取证，不是兼容测试结果；Intel Mac、Windows/Linux 的原生构建/运行、真实 IME 和安装分发均未执行，不能将 `cargo metadata`/`tree` 的成功称为平台已支持。

产物：最低系统版本、CPU 架构、Linux 发行版与显示环境、安装/卸载/签名或信任提示、系统菜单、文件关联、重复进程转交、文件路径与中文输入矩阵。增加 Windows AltGr/欧洲键盘布局与 Ctrl+Alt 快捷键交错输入样例，核实实际平台事件而不将旧稿的事件描述视作已验证事实（原历史线索见引擎证据 L1427～1435）。先确定实际测试设备和环境，不用尚未验证的系统泛化“支持三平台”。

时点：M0 确定兼容目标，M1 首轮 macOS 冒烟，M5～M6 按既定顺序完成全平台验证。对应 FILE-02～03、第 7.1 节。

应用图标输入按 [PRD §6.1](./v1-prd.md#61-主窗口与导航)、[UI §3.1](./ui-spec.md#31-应用身份与默认色)及[图标资源说明](./assets/app-icon/README.md)固定：macOS 使用 `aline.icns`，Windows 使用 `aline.ico`，应用内品牌展示与 Linux 使用透明 `aline.png`。验证实际应用包 / 可执行文件 / desktop 配置指向这些资源，在 Dock、Finder、Windows 桌面 / 任务栏及 Linux 启动器按实际可见尺寸检查，覆盖深浅背景、高 DPI 与安装 / 升级后的图标刷新。主体外透明，无原图白色画布、白边、二次圆角或重复留白；不打包原图、预览或旧品牌 PNG。现有文件级透明度与尺寸检查仅作为输入证据，不代表上述安装和显示验证已完成；**V-01 仍未整项通过**。

**2026-12-04 M5 任务 7.4 三平台实现与真机取证缺口（未新增平台证据）：** 按[决定 §45](./decisions.md#45-2026-11-23-当前开发验收仅限-macos)作阶段判断：当前开发验收只覆盖 macOS arm64、简体中文、已测 2× 缩放；Windows、Linux、Intel Mac、其他系统版本与缩放仍是明确未测项，不由 macOS 结果推定。正式 V1 三平台同发与 V-01～V-09 发布门禁不变。本节只登记可重放步骤、期望与缺口，不运行 Windows/Linux，也不改变任一 V 项或 AC 状态。

**单实例端点。** 2026-12-04 任务 7.4 记录时：`app/src/platform/single_instance.rs` 已实现锁文件选主与转交套接字（端点目录 0700、套接字 0600、锁文件创建为 0600、套接字路径上限 100 字节；请求体上限 64 KiB、最多 64 个绝对路径、单路径 4096 字节；连接期限 2 s、单连接读写期限 5 s、重试 10 ms；同号请求重放首次回执，去重上限 128）。但 `app/src/lib.rs` 只在 `target_os = "macos"` 暴露该模块，`aline-source/src/fs.rs` 的 `try_lock_exclusive` 在非 macOS 返回 `UnsupportedPlatform`；端点尚未接入 `app/src/main.rs` 与窗口打开路由（当时 7.1/7.2 未完成）。当前 macOS 已接入，实际双进程与窗口结果见 [M5 阶段出口核对](#m5-阶段出口核对)。

macOS 可重放步骤（当前可执行，仅协议与双进程层）：

```sh
cd <repo>
cargo test -p aline --test open_requests
```

期望 2/2 通过：`dual_process_election_handoff_and_takeover` 覆盖冷启动竞选、热转交、强杀后遗留端点接管，以及锁被占用但端点无响应时不接管；`duplicate_delivery_across_processes` 覆盖跨进程同号请求只执行一次并重放回执。该步骤不启动 GUI，也不能替代 7.2 的用户级转交验收。

Linux（待实现后执行；当前无设备/VM，X11、Wayland、x86_64、aarch64 均未运行）：1）在 Ubuntu 24.04 LTS 或 Debian 12 上构建 workspace，期望 `platform` 模块与 `UnixListener` 端点可编译，且选主原语不再返回 `UnsupportedPlatform`；2）从同一端点目录启动两个实例，由第二个转交绝对路径，期望第二个进程退出 0、首实例聚焦或打开对应窗口/标签，磁盘最多一个可写会话；3）用 `stat -c '%a'` 检查目录与套接字为 700/600，套接字路径超 100 字节时启动明确失败而非截断；4）`SIGKILL` 首实例后重启，期望取得锁后清理遗留套接字并成为主实例；`SIGSTOP` 首实例时，第二实例在连接期限内返回无法确认，不接管、不删除现场。

Windows（待实现后执行；当前无设备/VM，命名管道 ACL、UAC 与安全软件提示均未观察）：1）在 Windows 10 22H2 x64 构建；期望命名管道名限定当前用户，不创建全局命名对象；2）双实例转交后第二个进程退出 0、首实例聚焦；`TerminateProcess` 后遗留管道不阻塞下一次启动；3）标准用户不能连接其他用户的实例；超时或权限拒绝只返回无法确认，不得据此删除现场；4）绝对路径、中文与空格路径、64 个路径上限、单路径 4096 字节上限分别取证。命名管道实现与锁原语仍是实现缺口；超时/权限语义沿用设计「超时或权限错误不能证明实例死亡」。

**系统打开与文件关联。** macOS 候选关联与本机实测见下文 M5 7.3。Windows 注册表候选与 Linux `.desktop` 尚未实现。两平台实现后从资源管理器或桌面环境用「打开方式」打开 `.md`，核对候选、初次打开时的父目录和重复打开时的原标签。比较操作前后的系统默认处理程序，并核对应用内无设默认入口。

**2026-12-05 M5 7.3 Finder 关联分项（V-01 仍未整项通过）。** macOS 27.2.1（26B131）arm64、简体中文、2×、960×672 点窗口。运行 `python3 scripts/drive_m5_association.py --source-resume-delay-ms 14000`，22 项断言通过。临时 `.app` 清单以 Alternate 声明 Markdown 候选，包装器以隔离 HOME 执行 Aline。Finder 带旧工作区偏好冷开 .MD，仅有一个窗口和原件标签，树定位原件父目录。运行中从 Finder「打开方式」选择 Aline 打开第二份文件，新窗口定位第二份文件的父目录。真实 Finder 替身通过原件的单文件打开方式交给 Aline，应用聚焦第一个窗口并切回原标签，高级设置显示 Finder「显示简介 → 打开方式 → 全部更改」指引，应用内无设默认入口。仅为临时原件选择单文件打开方式，未点击「全部更改」。独立 Markdown 文件与 UTI 的默认均为 MarkFlow，注册前、使用后、注销后相同。临时文件、测试包及候选注册已清理。证据 `logs/validation/m5-application-shell/run-_qq75ti6/`。

新建文档切走时，旧实现清除了原标签的派生输入站点。切回后虽然保有未封口草稿，首帧仍无法继续输入，见 `logs/validation/m5-application-shell/run-lbnr7ghz/`。换页时现暂存可复验的旧行绑定，切回后按当前草稿快照刷新解析，并在等待期间恢复原选区上的输入。正轮独立确认 Aline 为前台、原窗口排首位，打开替身后 2000 毫秒投递一个字符，2692 毫秒实窗确认仅插入一次。15875 毫秒时已收到晚到解析未发布的回执，实窗和再次打开同一替身均保留新旧未存输入，磁盘字节一致。无头回归核对文档与快照身份、方向选区、版本与历史。另以记录注册成功时的写入错误替身验证旧顺序漏注销、修复后仍执行注销，输出保存在正轮的 `registration-cleanup-self-test.log`。macOS 正式应用包签名、公证及安装，Intel Mac、Windows、Linux 与其他缩放仍待取证。

双源码标签无头回归补测平台旧帧与新标签首帧之间的交错。切回 A 时，B 的旧帧在恢复 A 站点前后均无法提交文字或组合输入。B 的帧清空后再次回调，A 的绑定、草稿、方向选区、工作版本及历史仍保留。A 的有效字符只写入一次，B 的正文与历史保持原样。分别移除入口身份检查或重绑发布检查时，回归捕获旧帧错误重绑与清掉 A 站点。证据见 `logs/validation/m5-application-shell/run-gmx78q1a/`。同目录的 Finder 首次兼容复跑定位了原窗口，但系统前台仍为 Finder，未键入。同一二进制重跑通过 22 项断言，1819 毫秒投递字符，2305 毫秒看到一次插入，15789 毫秒确认晚到解析未发布且正文仍完整。证据见 `logs/validation/m5-application-shell/run-57j1dhs3/`。

**应用菜单。** macOS 主菜单依赖锁定 GPUI 的 `App::set_menus`（未设置前不存在主菜单，设置会替换主菜单，后端不内置退出项）；1.2 探针已在真实窗口记录菜单回调与退出时序，但产品菜单接线（3.5/4.3）未完成，锁屏时菜单路由也无法注入。Windows/Linux 的锁定后端没有可运行窗口（`run_application_with_settings` 在非 macOS 返回未启用文案），菜单无实现可测。实现后的步骤：逐项核对标题、快捷键、禁用态、双语键与占位符、当前文档/空窗/设置页上下文，以及菜单退出与关窗保护；期望与 UI 规范一致，且退出通知只用于收尾、不能取消。未测环境：Windows/Linux 菜单与产品级 macOS 菜单。

**安装形态。** macOS 候选关联使用 `scripts/package_macos_app.py` 装配开发用 `.app`。发行安装形态、Windows 的安装器或 MSIX、Linux 的 AppImage/deb/flatpak 及签名、公证、信任提示待定。发布前安装并启动，在 Dock/Finder、桌面/任务栏、启动器按实际尺寸检查深浅背景与高 DPI 图标。升级后检查图标刷新，卸载后检查用户文档与设置、恢复材料保留策略，记录签名或信任提示。三平台发行安装、升级、卸载均未执行。

**7.4 当日的阶段判断。** 当时 macOS 已取单实例协议层、双进程及菜单平台能力证据，真实应用转交、关联和安装记录仍待补。7.3 后续实际关联结果见上文。Windows 命名管道、Linux 选主、两平台关联与真机验证，以及三平台发行安装保持开放，**V-01 仍未整项通过**。

**2026-12-04 M5 任务 1.2 真窗生命周期取证（macOS，探针非产品窗）：** 用锁定 gpui-pre 0.3.9 的最小探针在 macOS 27.2.1（arm64、2×）真实窗口核对后端回调、时序与可取消性；全场景必需检查 14/14 通过、退出码 0，证据在 `logs/validation/m5-application-shell/run-7c00bzwd/`。复跑：

```sh
cd <repo>
python3 scripts/probe_m5_window_lifecycle.py
```

- **打开与激活。** 冷启动 `open -a … <文件>` 经 `on_open_urls` 收到 `file://` URL（中文与空格的百分号编码可还原为夹具路径）；运行中再次打开收到热 URL。有可见窗口时 `open -a` 只激活应用（`active=True`）且不回调 `on_reopen`（0 次）；关窗后进程仍存活时再次 `open -a` 回调 `on_reopen` 并激活。
- **关窗。** `on_window_should_close` 同步返回布尔值。返回 `false` 可取消，窗口保留，随后 3 次按键全部送达视图（可见计数 `[1, 2, 3]`）；返回 `true` 时窗口关闭并回调 `on_window_closed`，可见窗口 0，进程继续存活。未观察到异步延迟该判定的通道；取消后仍可继续接收输入。
- **原生拖入。** Finder 图标经 `on_drop::<ExternalPaths>` 送达完整文件路径（含中文与空格）。
- **退出。** 应用菜单项与产品侧绑定的 `Cmd+Q` 都先回调 `quit_action` 再到 `on_app_quit` 并退出；Dock 菜单路径直接进入 `on_app_quit`。实测 `quit_action → app_quit` 为 14/4/2 ms，`app_quit → 进程退出` 为 23/176/246 ms（分别对应 0、100、600 ms 处理协程）。
- **延迟与否决。** `on_app_quit` 处理协程最多获得 `SHUTDOWN_TIMEOUT=200 ms`：100 ms 等待正常完成，600 ms 等待未完成即被丢弃，退出仍完成（实测 246 ms），未观察到取消退出的通道。因此系统退出只能用于收尾，不能等待不受限的异步保存；关窗否决只在 `on_window_should_close` 的同步返回值上成立。
- **缺口。** 探针没有文档与产品菜单，不能替代 3.5/4.3 的产品级菜单、关闭三选一与保存等待，也不能替代 7.1 的真实打开路由；Windows/Linux、其他缩放与语言未测。

## V-02 · 导出保真矩阵与真实样本

路线已确定：PDF、`.docx`、HTML；公式/图表允许先用静态图像，须明确可编辑性边界。PDF 使用独立页面样式，HTML 明确离线资源策略，不以丢失复杂内容的纯文本代替导出完成。

产物：“语法 × 格式 × 插件状态”矩阵；标题、列表、代码、表格、图片、公式、Mermaid、HTML、脚注/目录/Front matter 的样本。明确 PDF 页边距默认值与跨页行为、Word 样式、HTML 资源打包/引用、主题与插件关闭后的输出、导出版本及取消/失败处理。真实产物需在对应阅读器打开检查。按 ED-01 增加组合期显式导出：候选更新期间不取对外发布快照，平台自然确认或取消后才取结束后的当前快照；取消等待请求不改输入/历史，不生成产物，结束后的实际产物不含未确认候选。

按已确认 PL-01，增加 Mermaid 开/关 × export 开/关矩阵：独立 SVG/PNG 与图像复制仅由 Mermaid 门控，关闭 export 不隐藏/取消独立图表命令和在途请求，关闭 Mermaid 则撤销相关图像能力。共享产物服务不能只绑定 export 生命周期。仅成功的可执行组合提供真实产物；禁用/拒绝/取消组合记录无新产物、原输出未改和对应状态。按 PL-02 增加关闭高亮使用内容主题普通代码表面及再启用恢复独立配置的样本，Word 已有显式代码样式选项及其他格式样式仍逐项验明，不擅自取消。

时点：M4 实现前冻结契约，M4～M6 验证实际产物。对应 EXPORT-01～06、AC-14。

**2026-11-25 macOS arm64 后端预筛（未完成 V-02）：** 在 macOS 27.2.1（26B131）使用含中英文标题、有序列表、表格、代码和内联 PNG 引用的本地 HTML 样本。系统 `textutil` 生成了可解包的 DOCX，XML 未检测到表格、列表编号、图片或段落样式标记；`cupsfilter` 缺少 HTML 到 PDF 的滤镜；本机 Chrome Headless 生成一页 PDF。Chrome 结果仅用于证明打印候选可生成文件，尚无实际阅读器、纸型、字体、多页或插件矩阵证据。未选定生产后端。原始材料位于 `logs/validation/m4-plugins-and-themes/2026-11-25-export-probe/`。

**2026-11-26 macOS arm64 候选后端实验（任务 1.2；V-02 未通过）：** 在 macOS 27.2.1（26B131）、rustc 1.98.1、Python 3.9.6 上把上段探针整理为可复跑脚本 `scripts/probe_m4_export.py`（契约规则在 `scripts/m4_export_rules.py`，探针 crate 与样本在 `scripts/fixtures/m4-export/`，回读器为 `scripts/m4_export_pdf_probe.swift` 与 `scripts/m4_export_docx_render.swift`）。`--self-test` 82 例不依赖 Rust/Swift 即可运行；真实运行失败关闭。本轮覆盖 PDF/DOCX/HTML 资源策略与语法×格式矩阵，未接生产。

*已实测（本轮可复跑）：*
- **PDF 后端候选 krilla 0.8.2**：8 格纸型×方向矩阵的 MediaBox 与契约值偏差均为 0.000pt（A4 595.28×841.89、A3 841.89×1190.55、Letter 612×792、Legal 612×1008，横向互换长短边）。每格使用**互不相同的四边边距**（10～49mm 递增），用光栅化墨迹包围盒回读四边，全部落在 1pt 容差内，证明四边可独立设置而非统一内缩。CJK 文本经 PDFKit 可提取；字体子集化后 8 页仅 23,407 bytes；内嵌 PNG 正常。
- **DOCX 后端候选 docx-rs 0.4.22**：标题/正文三档 × 代码四档（`theme` 另按浅/深外观各一份）共 15 个组合全部生成并通过结构回读——样式 `Normal/Heading1/Heading2/Heading3/Code/Quote/Rule` 齐全，标题字号 32/28/24（半磅）随档位变化、正文 22/20/24，有序列表 3 项由 OOXML 编号生成（无手写序号），无序列表走独立 bullet 编号定义，表格 2 行 4 格 2 列网格、图片嵌入 `word/media/`、脚注部件含正文且正文有引用标记、超链接关系落在 rels、引用样式带左边框、分隔线样式带下边框，文本顺序与源一致；全部经 Quick Look 渲染成功。
- **HTML 资源策略**：`copy-to-dir` 把图片复制进 `assets/`，`keep-reference` 保留源写法；两策略 × 样式开关四组合均无远程引用、图片可解析。远程链接目标（`<a href>`）不算远程资源，单独取证；远程图片与远程脚本分别被拒绝。此处为**策略夹具**，非生产渲染器。
- **语法 × 格式矩阵**：13 个语法块（标题、正文与行内标记、链接、有序/无序列表、引用块、表格、代码、图片、分隔线、行内公式、块级公式、Mermaid、脚注）按四层词汇 `native`/`flattened`/`source-text`/`absent` 冻结落地层级，`scripts/fixtures/m4-export/sample.md` 由矩阵生成（磁盘副本与规则逐字节比对）。PDF 3 页语法样本逐项核对文本在场、负标记缺席与墨迹不越界；DOCX 核对原生结构计数、文本在场与**文档顺序**；HTML 核对标签齐全、文本在场与负标记缺席。脚注在 PDF/HTML 只落源标记 `[^note]`，脚注正文列为负断言——写成“未测”会随时间漂移成“大概支持”。
- **依赖事实**：探针闭包 99 包，逐包经仓库自己的 `dependency_admission.license_review` 与 `engineering_dependencies.forbidden_name` 核对，无禁库命中、无许可证拒绝。

*本轮实测发现的缺陷（已在本轮修正，非生产代码）：*
- 初版 `dark` 代码样式只调亮文字而底色仍为浅色，Quick Look 渲染几乎不可读；已改为底色/文字色成对定义，并加 WCAG 对比度下限 4.5（实测 13.37）与回读断言。
- 初版 8 格共用同一组边距，无法区分“四边独立”与“统一内缩”；已改为每格四边各不相同。
- 代码块底色原落在 run 属性（`w:rPr/w:shd`），只覆盖字形墨迹，行内空白与行尾不着色，Word 里是断带而非代码块；已改为段落属性（`w:pPr/w:shd`），回读断言底色必须落在段落级。**该缺陷只有看渲染产物才能发现，断言当时全绿。**

*本轮实测发现、但未修的后端缺陷：* docx-rs 0.4.22 把 `w:rPr` 写在 `w:pStyle` 之前，违反 ECMA-376 `CT_PPr` 的 sequence（每份产物 19～20 段）。探针**如实计量并记入证据，不替后端重排**——重排会让“后端有这个缺陷”从证据里消失。Word 是否容忍本机无 Word 可证，列为未测项；按候选后端缺陷对待，任务 4.4 接线前须确认上游修复或自行规避。

*渲染器覆盖（本轮新增可复跑事实）：* Quick Look 的 `Office.qlgenerator` 只渲染 run 级底色与下边框，**不渲染**段落级 `w:shd` 与左/上/右边框。用不经 docx-rs 的最小 DOCX 逐对比较像素取证（`summary.json` 的 `docx.renderer_coverage`）。因此产物图里“引用块没有竖条、代码块没有灰底”是渲染器覆盖问题，不是后端没写；同一份产物在 PDF 侧（krilla）引用条与整段灰底都正常，可作对照。

*本机不可测：* Microsoft Word 真实打开与兼容性（本机无 Word；Quick Look 与 WPS/Pages 只作次要渲染器，**不能**据此声明 Word 兼容）；WPS/Pages 的 DOCX 呈现未作为判据。

*本轮未测：* PDF 长表格/代码跨页、页眉页脚、目录与脚注；krilla 字距调整、复杂脚本整形与两端对齐；公式与 Mermaid 的静态图像边界；HTML 生产渲染器；插件开关矩阵（PL-01/PL-02 依赖生产实现，见任务 4.x）；Windows/Linux/Intel Mac。

*后端结论（候选，待任务 1.5 准入）：* 推荐 **krilla 0.8.2 + docx-rs 0.4.22**。排除 **printpdf 0.12.14**：`text_layout`/`html` 拉入 `azul-simplecss`（MPL-2.0，策略拒绝），其 `images` 分支经 `wasm-bindgen-futures` 引入 `tokio`（禁库），且未子集化时产物 15～24 MB。排除 **printpdf 0.7.0**：`font_subsetting` 在离线环境无法解析。**Chrome Headless 不作生产后端**：`@page` 生效但墨迹边距漂移约 1.5～2.5mm，且需浏览器进程，与架构 §3.2“不借浏览器/WebView 补齐”冲突。

*入口环境缺陷（非本变更引入，须披露）：* `scripts/fixtures/isolation.json` 登记的隔离 Cargo 缓存 `<tmp>/aline-m0-admission-k4_p5j6a/cargo-home` 在本机不存在，本轮以宿主缓存 + `CARGO_NET_OFFLINE=true --locked --offline` 构建；`summary.json` 已如实记录 `registered_cargo_home_exists=false`，证据不能反推实际缓存。

*契约状态：* 纸型、方向、四边边距、DOCX 标题/正文档位、代码配色与**底色落点（段落级）**、HTML 资源策略、语法×格式矩阵已按本轮实测冻结为规则层常量。**旧 UI 的 20mm 四边默认值仍不采用**（`docs/ui-spec.md` §9 已登记），导出默认仍是 A4 纵向、四边默认值待 4.4 接线时按实测确定。krilla 只提供字形绘制与坐标，**不提供换行/段落排版**，生产实现须在 `aline-plugin`/`aline-ui` 侧提供断行与段落服务并在整形后应用中英文断行规则。

*状态：* **V-02 仍未整项通过。** 语法×格式矩阵已取证，但**插件状态矩阵**（PL-01/PL-02）依赖生产实现、真实 Word 检查与跨页行为仍未取证，目录/Front matter 样本未覆盖。证据 `logs/validation/m4-plugins-and-themes/2026-11-26-v02/`（`summary.json`、`matrix.md`、`dependencies.json`、`artifacts/`）。

**2026-12-01 正文 HTML 原生分项（任务 4.4）：** macOS arm64、简体中文、2× 从应用窗口实际导出样式开启＋复制图片、样式关闭＋保留本地引用。用本地 Chrome Headless 打开两份 `file:` 产物，启动时禁用背景网络和外部 DNS，截图包含中文标题、正文与夹具的双色像素，两份图像解码字节吻合，Markdown 文件字节一致。无头覆盖已有目标、丢失引用、跨目录引用核验、取消与晚冲突时资源清理。原生组合输入、临时资源和 PDF/DOCX 正式接线仍未完成。证据 `logs/validation/m4-plugins-and-themes/2026-12-01-task-4.4/native-html/native.json`。V-02 仍未整项通过。

**2026-12-01 正文导出生产分项（4.4）：** macOS arm64 简体中文 2×，从 Aline 原生菜单输出 PDF 与 Word。PDFKit 读回 2 页 A4 纵向（595.276 × 841.890 pt）与中英文标题、正文，样本默认使用 25.4 mm 边距。Word 样本由 Quick Look 渲染，OOXML 含编号、超链接、表格、内嵌图片与 1 条原生脚注，回读正文正确。首次 Word 导出遇到 GCD 工作线程栈溢出，经专用栈修复后重跑，应用保持响应，另有小栈调用回归。HTML 两个产物经禁用背景网络及外部 DNS 的 Chrome Headless 回读，源字节一致。证据位于 logs/validation/m4-plugins-and-themes/2026-12-01-task-4.4/。后续生产矩阵 25/25，PDF 四纸型双方向以 16/23/30/39 mm 核对页面尺寸和墨迹范围，Word 15 档经结构顺序核对与 Quick Look 渲染，HTML 两档经语法回读。Pages 打开 Word 样本，正文替换后成功撤销。原生边距面板提交四个独立值，随后的文件导出没有取得产物；非对称几何证据来自生产后端矩阵。ED-01 原生按键没有形成候选，等待与取消只在无头契约验证，V-02 仍未整项通过。

**2026-12-02 ED-01 正文导出补验收（4.4）：** macOS arm64 简体中文 2×，前台 HID 驱动真实拼音候选。窗口工具栏触发 HTML 导出等待，取消等待保留候选且不出现文件面板；空格确认后产物含最终中文，另一次 Escape 取消候选后的产物与基线一致，源文件在发布前后哈希一致。系统原生菜单经 AX 派发可能提前结束候选，工具栏可保持编辑焦点。证据在 `logs/validation/m4-plugins-and-themes/2026-12-02-task-4.4/toolbar/`。其余平台与 V-02 完整范围仍待验证。

## V-03 · 图片、公式、Mermaid 与协议支持矩阵

图片格式目标：PNG、JPG/JPEG、GIF、WebP、BMP、SVG，大小写不敏感；Markdown 为 `.md`（含 `.MD`）。图片只读 tab 的适配、1:1、缩放和平移语义已写入 PRD。需验证原生解码、GIF/WebP 动画能力和 SVG 安全处理，分别报告，不用“可打开文件”掩盖未支持的显示能力。

Mermaid 护眼模式使用亮色映射；固定主题不跟随应用，主题是受校验静态数据。产物包括首批图类型、公式语法、错误/超限输入夹具、主题导入格式、重名/删除/错误反馈、图像与源码复制契约。支持清单按实际覆盖率确定，失败保留源码。

按已确认 PL-01/PL-03，检验图表图像复制/输出的独立门控；图片预览关闭保留仍打开 tab 的路径、适应/手动模式与视口，再启用自动恢复。适应模式按当前视口重算且不放大小图；手动模式在当前文件/视口约束下恢复原缩放并约束平移。覆盖窗口/视口变化、图片尺寸/内容/路径变化、加载失败及旧任务晚到；资源变化/失败明确说明保留路径，不恢复已关闭或重启前 tabs。

补齐链接协议 allowlist、拒绝/提示行为、本地文件链接和剪贴板纯文本/图片/HTML/富文本行为；不因为剪贴板有 HTML 就引入新的富文本导入范围。

**2026-11-06 M1 内容夹具展示分项（基础夹具，非 V-03 整项通过）：** 在 macOS arm64 真实窗口（debug、中文界面）打开 `content-showcase.md` 与实体对照夹具，Visual 视图实际显示 Front matter 灰色块、两级目录、行内样式（加粗/斜体/删除线/行内代码/链接/有限 HTML/`<mark>`）、嵌套引用、五类 Alerts（中文名称加彩色左边线）、嵌套列表与任务框、三列对齐表格、围栏/缩进代码、公式与 Mermaid 原文回退、图片替代文字与脚注引用/定义；图片未被加载，HTML 未出现脚本行为。无头 `cargo test -p aline-ui --lib native_window::readonly_content` 20 passed。证据 `logs/validation/m1-single-window-readonly/2026-11-06-continue-06/content/`。**未执行：** 图片格式原生解码/动画/SVG 安全、Mermaid/公式渲染后端、链接协议 allowlist 与剪贴板矩阵、Source 视图内容与点击定位、字体/缩放变化。本分项不表示 V-03 整项通过。

时点：M1 建基本夹具，M4 前固化格式与支持契约。对应 MD-05、IMAGE-01～06、PLUGIN-01/04/07/09、PREVIEW-01～04。

**2026-11-26 macOS arm64 生产支持矩阵取证（任务 1.3；V-03 未通过）：** 在 macOS 27.2.1（26B131）、rustc 1.98.1、Python 3.9.6、锁定 `gpui-pre@0.3.9` 上把格式/协议/复制契约整理为可复跑探针 `scripts/probe_m4_v03.py`（契约规则在 `scripts/m4_v03_rules.py`，探针与样本在 `scripts/fixtures/m4-v03/`：`probe-gpui` 起真实 `Application` 量解码/SVG/剪贴板，`probe-content` 量公式/Mermaid/主题）。`--self-test` 55 例不依赖 Rust 即可运行；真实运行契约与实测不符即失败关闭（本轮 `PROBE_OK images=11 svg=11 math=10 mermaid=23 themes=7`）。探针 crate 不是工作区成员，本结果不构成准入。

*已实测（本轮可复跑）：*
- **图片格式 × 路径**：文档路径（`ImageAssetLoader::load`，即 `<img>` 走的入口）对 PNG/JPG/GIF/WebP/BMP/SVG 全部原生解码（大小写不敏感），静态样本均为 1 帧；`anim.gif` 与 `anim.webp` 均为 3 帧且动画生效；`anim.png`（APNG）只解出 1 帧。像素序为 BGRA（`0000ffff`、JPEG `0000feff`）。SVG 按 `SMOOTH_SVG_SCALE_FACTOR=2.0` 放大，2×2 输入渲染为 4×4。
- **剪贴板读取优先级**：`NSFilenamesPboardType` 文件列表 → `public.utf8-plain-text` 纯文本 → 按 `ImageFormat` 顺序（png→jpeg→webp→gif→svg→bmp→tiff→ico→pnm）解码图片。9 个 flavor 用例全部符合契约：HTML+纯文本取纯文本，**仅 HTML 时无任何路由**（不引入富文本导入），RTF 同理；`public.file-url` 被系统合成为 `NSFilenamesPboardType`，命中文件分支并附带纯文本路径；同时有 GIF 与 WebP 时按枚举顺序取 WebP 而非声明顺序。
- **剪贴板写入**：单条纯文本直写、单张图片按原格式读回；多项写入（文本+图片）只拼接 String 项，Image/ExternalPaths 被丢弃。
- **SVG 安全边界**：默认 resolver 会读取**相对当前工作目录、`../` 与绝对路径**的本地文件（绿块 64 px 证明读到），`file:` URI 不被读取，`data:` 被接受；改用只放行 `data:` 的自定义 `ImageHrefResolver`（`resolve_string → None`）后，全部字符串 href 被阻断（`image_nodes=0`），`data:` 仍接受；`<script>`、`<foreignObject>`、实体引用不增加像素，`http(s)` href 不取回任何内容。
- **公式语法**：分数、希腊字母、根式/积分、矩阵、分段、求和、颜色 7 类语法全部产出 SVG；CJK 文本因缺字形失败、括号不配平与未知命令按诊断失败——失败输入**保留源码**、不静默替换。
- **Mermaid 图类型**：23 类（flowchart、sequenceDiagram、classDiagram…treemap）全部渲染出含 `<text>` 的 SVG；护眼到亮色的映射为 eye-care→light、dark→dark。
- **静态主题导入**：本例契约层对未知字段、颜色含脚本/引号属性注入/`url()`、缺字段、数组长度不符全部拒绝；候选后端的 `Theme` 反序列化**不封闭**，接受未知字段且不做语义校验，并把注入串原样写进 SVG 属性（`svg_has_script`/`svg_has_onload`/`svg_has_url` 为真），因此生产必须在导入前用本层契约校验。
- **链接协议 allowlist**：`https://`、`http://`、`mailto:`、`#` 锚点、`/` 根相对放行；`javascript:`、`file:`、裸相对路径、空 href 拒绝。
- **依赖事实**：候选闭包 gpui 侧 409 包（最高 `rust-version` 1.89.0）、content 侧 87 包（1.87.0）；禁库入边为 `gpui-pre@0.3.9 → regex@1.13.2`、`mermaid-rs-renderer@0.3.1 → regex@1.13.2`，以及 `getrandom` 的 target-gated `wasi`/`wasip2`；无许可证拒绝。探针独立解析到 `regex@1.13.2`，工作区为 `regex@1.13.1`（按登记的精确版本例外放行），版本差异不等于新增禁库。

*本轮实测发现、须在生产中修正的事实：*
- **SVG 默认 resolver 可读任意本地文件**：锁定 GPUI 的默认 `usvg::Options` 字符串解析器按进程 cwd 解析，恶意 SVG 能读取进程可读文件。生产渲染必须改用以 `data:` 为界的自定义 resolver，不能依赖默认值。
- **WebP 动画存在路径分裂**：同一 `anim.webp` 在文档路径解出 3 帧、在剪贴板路径（`Image::to_image_data`）只解出 1 帧——两条解码路径能力不同，不能用其中一条的结果代表另一条。
- **候选 Mermaid 后端主题反序列化不封闭**：接受未知字段、无颜色语义校验、注入串直入 SVG；导入校验必须由契约层承担。

*本轮未测：* 链接点击打开与拒绝提示的生产路径（IMAGE-03 未实现，本轮只冻结 allowlist）；Mermaid 与公式候选后端的**准入**（`mermaid-rs-renderer` 依赖禁库 `regex` 并带入 resvg/usvg 0.47，与工作区 0.46 重复；`latex-rust` 带入 RUSTSEC-2026-0192，ttf-parser 0.25.1 unmaintained）由任务 1.5 裁决；图片预览 tab 的适应/1:1/缩放/平移（PL-03，任务 3.3）；Mermaid 独立图像复制与 SVG/PNG 导出（任务 4.3）；公式/Mermaid 的 300ms 防抖与当前资产反馈（任务 4.2）；主题导入的重名/删除/事务式安装（任务 5.2）；护眼模式到亮色的实际渲染外观（只冻结映射契约）；APNG 之外的动图边界；Windows/Linux/Intel Mac 的剪贴板与解码差异。

*入口环境缺陷（非本变更引入，须披露）：* `scripts/fixtures/isolation.json` 登记的隔离 Cargo 缓存 `<tmp>/aline-m0-admission-k4_p5j6a/cargo-home` 在本机不存在，本轮以宿主缓存 + `CARGO_NET_OFFLINE=true --locked --offline` 构建；`summary.json` 已如实记录 `registered_cargo_home_exists=false`，证据不能反推实际缓存。

*契约状态：* 图片格式清单、动画帧数、SVG 安全边界、剪贴板读取/写入优先级、链接 allowlist、公式语法与 Mermaid 图类型、主题导入校验与护眼映射已按本轮实测冻结为规则层常量。支持清单按**实际覆盖**确定，公式/Mermaid/主题结果依赖候选后端，不因“能渲染出文件”即声明为产品能力，后端准入仍待任务 1.5。

*状态：* **V-03 仍未整项通过。** 解码/协议/复制/语法/图类型矩阵已取证，但链接打开与拒绝提示的生产路径、图片预览交互、插件门控下的图像复制/导出、主题安装事务与真实视觉外观仍未取证，跨平台差异未覆盖。证据 `logs/validation/m4-plugins-and-themes/2026-11-26-v03/`（`summary.json`、`matrix.md`、`dependencies.json`、各 `*.log`、`artifacts/`）。

***2026-11-26 任务 1.5 复核更正（只追加，不改上文）：*** 上文“依赖事实”与“本轮未测”中的两处候选后端陈述按**生产 features** 更正。(1) `mermaid-rs-renderer@0.3.1` 在 `default-features=false` 下只新增 `json5@1.3.8`、`ucd-trie@0.1.8` 与自身，**不**带入 resvg/usvg 0.47；0.47 是 V-03 探针默认 features 组合的结果，不是生产选择。(2) `ttf-parser@0.25.1` 已在锁定 GPUI 的 usvg/fontdb 闭包内，`latex-rust@2.1.1` 关闭默认 features 后只新增自身一个包，RUSTSEC-2026-0192 属既有依赖而非本次引入。三项候选的准入已由用户 2026-11-26 裁决，支持契约、精确身份、边与剩余缺口见 `openspec/changes/m4-plugins-and-themes/admission-review.md`。

***2026-11-26 任务 3.1 原生接线取证（只追加，不改上文）：*** 在 macOS arm64、scale 2、中文界面、debug 构建上以 `scripts/drive_m4_body_media.py` 驱动真实窗口（`logs/validation/m4-plugins-and-themes/2026-11-26-task-3.1/run-body-media-8/`，39 步）：正文 PNG 红块、GIF 绿/蓝两帧实际交替（8 次采样、15 对截图差异）、SVG 净化后品红块；缺失图与远程图只显示替代文字（截图裁片；AX 树不含正文文本），远程目标零请求；平台修饰键点击外链由系统打开（本地日志服务器收到 `/open`），拒绝 `javascript:` 链接显示「不支持的链接协议，未打开。」且文本带下移 73 截图像素；关闭后 source/stored/disk 三份采样与磁盘逐字节一致，只读取证 `document_closed=true`。因此上文“链接点击打开与拒绝提示的生产路径未测”已由本分项补上。**仍不声称 V-03 整项通过**：生产窗口不注入正文图片预算（V-06 数值未冻结，正文图片只在 debug 构建经 `ALINE_M4_MEDIA_BUDGET` 注入时渲染），`#`/`/`/`//` 目标在 allowlist 内但尚无站内/本地打开动作，行内混排图片与 `data:` 动画 WebP 为已知缺口，图片预览、插件门控复制/导出、主题安装事务与跨平台仍未取证。

***2026-11-26 任务 3.3 图片预览视口取证（只追加，不改上文）：*** 在 macOS arm64、scale 2、中文界面、debug 构建上以 `scripts/drive_m4_image_preview.py` 驱动真实窗口（`logs/validation/m4-plugins-and-themes/2026-11-26-task-3.3/run-preview-11/`，phase1 148 步 + phase2 103 步）：适应（960×672 窗口 47%，实测矩形与百分比一致、横向留边且不放大）、1:1（100% 时包围盒被视口裁剪）、1.25 步进（100→125→100→80）、百分比经截图 OCR 读取（同屏出现多值即失败）、左键拖拽 (-120,-80) 与滚轮 -120 只平移不改缩放且平移被约束在图像内、同路径复用保留 100% 与平移（铺满扫描带 2156956/2158080）、关闭后工具栏退出预览且标题回到应用名、损坏文件显示读取失败并保留路径且修复后重试成功、插件关闭转「预览已暂停」说明并保留路径且新打开被状态栏提示拦截（原路径不变）、窗口改尺寸后重新启用按新视口重算适应（窗口高 672→764，内容区 562→654 与窗口增幅一致，适应 47%→55%）、插件关闭时打开带图文档正文图片仍绘制（品红 37731 像素）且重新启用不复活预览、旧结果拒绝（`ALINE_M4_PREVIEW_DELAY_MS=20000` 下第二次打开距第一次 8.36 秒，第一次结果到达时仍显示加载且首图零像素，最终只显示第二张；加载中关闭后 22.41 秒的迟到结果不重开预览，禁用期间迟到结果不上屏，重新启用只按当前路径回到适应视图）。预览槽不含文档会话与历史字段，关闭/禁用不触碰文档。因此上文“图片预览 tab 的适应/1:1/缩放/平移（PL-03，任务 3.3）未测”已由本分项补上。**仍不声称 V-03 整项通过**：预览与 Markdown 共用标签栏、文件树与路径联动归 M5（回归项已登记 `plugin-ui-coverage.md`）；预览沿用正文图片入口，生产窗口不注入媒体预算（V-06 未冻结），预览只在 debug 构建经 `ALINE_M4_MEDIA_BUDGET` 注入时解码，生产会显示「未启用预算」说明；插件开关用 debug 专用快捷键、加载延迟用 debug 环境变量，设置页归 5.4。取证工具的失败轮次 1–10 保留在同一目录（面板快照 1200 节点上限、灰文本颜色误判、OCR 漏字、合成滚轮偶发未生效等均为工具问题，不是产品缺陷）。

***2026-11-27 任务 3.4 链接/图片弹窗与图片右键取证（只追加，不改上文）：*** 在 macOS arm64、scale 2、中文界面、debug 构建上以 `scripts/drive_m4_insert_context.py` 驱动真实窗口（`logs/validation/m4-plugins-and-themes/2026-11-27-task-3.4/run-insert-context-4/`，174 步 Orca 调用、11 条会话采样、4 段去重文本）：Ctrl/Cmd+K 与正文右键「新增链接…」打开同一链接弹窗（AX 文本字段「显示文字」「网址或路径」，标题「新增链接」）；输入后取消，正文截图不含输入文字，全程去重文本只有基线↔插入后往返（取消与拒绝都不产生新文本）；重新打开并确认，插入的链接文字与目标正确（`[ZuluLink](https://example.test)` 落在光标处），撤销回到基线、重做恢复同一文本（插入产生 1 步历史）；`javascript:` 目标被拒绝、弹窗保留并显示「不支持的链接协议」，正文不含输入文字。正文右键 AX 菜单恰为「新增链接…」「插入图片…」两项且无多余项，两项分别打开链接/图片弹窗（链接弹窗标题与字段同 Ctrl/Cmd+K）。图片右键 AX 菜单项为「复制图片」「另存为…」「复制路径」「打开所在位置」四项：`data:` 内联图片显示「内嵌图片没有文件路径」，回车执行首项「复制图片」且剪贴板 PNG 与内联字节逐字节一致（160 字节）、状态栏「已复制图片」；本地图片菜单无禁用原因，复制剪贴板与源文件逐字节一致（160 字节）、复制路径写入解析后的绝对路径、另存为经系统存储面板在文档目录写出 `dot-copy.png` 且字节一致并显示「图片已另存为」、打开所在位置在 Finder 打开夹具目录同名窗口（随后只关闭该窗口）；渲染后删除本地文件再打开菜单显示「找不到图片文件」，复制路径仍可用（回车执行、写入绝对路径并显示「已复制图片路径」）；菜单打开后删除源文件再复制显示「复制图片失败」且剪贴板不变。保存后磁盘等于插入后文本；关闭后源码/存储/磁盘三份采样逐字节一致（318 字节、含链接），只读取证 `document_closed=true`。因此上文“链接/图片编辑弹窗与图片右键操作未取证”由本分项补上。**取证方法限制：** Orca 后台模式对右键一律返回 `background_unavailable`（判定会弹菜单并接管键盘），经用户 2026-11-27 同意后右键与菜单项点击以 `--restore-window` 前台发送，窗口短暂置前，运行结束由脚本关闭应用、还原剪贴板并删除临时夹具；另存为面板打开时文件名字段已聚焦，对其做 AX 点击会清空焦点（失败轮 3），改以 AX `set-value` 写名、回车未关闭面板时再点「Save」按钮（失败轮也保留）。**仍不声称 V-03 整项通过：** 未渲染的引用（远程、打开时缺失、`aline-temp:`）没有图片目标可右键，其门控只由纯模型单元测试覆盖；AX 树不暴露菜单项的逐项禁用态，本次以每个不可用项旁的原因行与回车执行首项的实际结果核对；另存为只核对成功写出，磁盘/权限失败反馈、打开所在位置的系统失败、中文输入法与行内混排图片逐张右键未触发；生产窗口仍不注入媒体预算（V-06 未冻结）。取证工具的失败轮次 1–3 保留在同一目录（OCR 大小写误读、右键被后台拦截、另存为字段点击失焦均为工具问题，不是产品缺陷）。

**2026-11-30 公式／Mermaid 生产接线（任务 4.2）：** macOS arm64 简体中文 2×，窗口显示块级公式、Mermaid、中文失败反馈，并在组合期间隐藏派生资产，取消后恢复。行内原生探针 5/5，混排段落同一行的两条公式可见，点击公式映射到当前 Markdown 源字节，非法命令保留可编辑源码且磁盘字节一致；公式横跨软折行时保留源码，表格单元格的原生命中未取证。原生图表菜单取证导入后可选、选用自定义填充色、删除活动主题回退随应用明暗；公式菜单取证自定义 RGB 背景，透明和随内容主题具备独立选项。重名与危险 JSON 拒绝由无头和应用集成测试覆盖。导入目录与选项的重启持久化归 5.4。证据 `logs/validation/m4-plugins-and-themes/2026-11-30-task-4.2/inline-native-01/report.json` 和 `menu-cua/observations.json`。V-03 未整项通过。

**2026-12-01 Mermaid 独立资产（任务 4.3）：** macOS arm64 中文 2× 原生菜单导出可解码 RGBA PNG（501×156）和可解析 SVG，预览右键显示同三种资产命令，剪贴板 PNG 回读确认，切源码视图后拒绝无资产复制。Markdown 字节一致。无头验证 PL-01 四种开关、正文导出关闭时续用独立资产任务、Mermaid 关后再开仍拒旧任务。结果 `logs/validation/m4-plugins-and-themes/2026-12-01-task-4.3/native.json`。正文导出未覆盖，V-02/V-03 仍未整项通过。

**2026-12-01 代码块控件补验收（4.5）：** macOS arm64 简体中文 2×，源码缩进块选择 Python 后保存为围栏，一步撤销保存恢复原字节。复制成功反馈到期后恢复，剪贴板回读与代码正文一致。高亮关闭由原生窗口日志确认，语言和复制控件仍可用。错误回执由无头测试覆盖。证据位于 `logs/validation/m4-plugins-and-themes/2026-12-01-task-4.5/native.json`。

**2026-12-05 M5 8.1 图片标签回归（AC-19 当前平台分项）。** macOS 27.2.1（26B131）arm64、简体中文、原生截图 2×，隔离 HOME，窗口从 1000×560 点改高到 1000×760 点。按 [M4 六项回归登记](../openspec/changes/archive/2026-12-03-m4-plugins-and-themes/plugin-ui-coverage.md#m5-标签文件树回归登记任务-33) 核对两图一文。

| 回归项 | 生产配置实窗结果 |
|---|---|
| 图片作为标签 | 从文件树新开甲图，与 Markdown 共用同一标签栏。原生标题为 `alpha.png`，标签可访问名称含完整路径。用打开面板重开后仍只有一个甲图标签。 |
| 同路径复用 | 甲图默认为适应 35%，切 1:1 再放大至 125%。左键拖拽使左右分界从 625.5 移到 745.5 点。经打开面板和文件树再次定位时，125% 与 745.5 点均保留。 |
| 多标签并存 | 在甲图 125%、乙图适应 35% 和 Markdown 之间切换，各视口与画面独立。损坏乙图保留路径并给出重试，修复后可读。关甲后乙图与正文内嵌图仍可读。 |
| 文件树选中 | 实际从树打开甲图，再通过面板和树复用。活动项切换后，树选中先后跟随乙图、甲图和 Markdown。 |
| 关闭与恢复 | 直接关闭甲图，无保存询问。正常退出并重启后只有一个空窗，无图片标签恢复。 |
| 插件停用与再启用 | 真实设置页停用后，两图分别显示暂停并保留路径，新丙图请求被拦截，正文内嵌图仍绘制。改高窗口后再启用，甲图恢复 125% 和原横向平移，乙图按新视口从 35% 重算至 47%。 |

生产配置实窗由 `python3 scripts/drive_m5_image_tabs.py` 完成 17/17。Debug 二进制使用默认媒体预算，未开启加载延迟，插件开关经真实设置页写入。证据 `logs/validation/m5-application-shell/run-79lu7i0w/`。早期 `run-34qq76ca` 把侧栏蓝字误计为甲图像素，已按无障碍分隔线框限定内容区并保留原尺寸截图。

延迟注入实窗由 `python3 scripts/drive_m5_image_tabs.py --late-results` 完成 4/4。Debug 下启用 10 秒图片加载延迟，甲图先显示加载占位且夹具像素为零。切回正文并关闭后台甲图，11.530 秒后仍只有原 Markdown 标签与内嵌图。证据 `logs/validation/m5-application-shell/run-6zv_06y2/`。另有 `cargo test --locked -p aline-ui --lib image_` 的 89 项通过，包含预览关闭、重新启用与过期结果拒绝的无头用例。

此分项覆盖当前 macOS arm64、简体中文、2× 的 PNG、损坏占位和视口样本。其他平台、缩放和完整格式/协议交叉矩阵保留待测，V-03 整项仍未通过。

## V-04 · 主题包与原生字体能力

**2026-12-30 · 正文位置提示（分项）。** 同 V-01 本机环境，Aline 浅色与深色，960×640 点及 720×640 点。实窗截图核对活动竖线、失活空心位置提示、反向选区下划线与候选标记，见 `light/away.png`、`light/return.png`、`dark/reverse-away.png` 和 `dark/source-mark.png`。首次深色验证发现失活选区下划线较暗。失活时改用主题插入点色，复测“测试”反向选区保留亮色下划线，见 `review/reverse-away.png`。未覆盖全部主题、字体和缩放组合。

**2026-12-26 · M4 内置副本跨重启识别修复。** macOS 重启后会重新分配卷设备号（`st_dev`），旧版 `.aline-builtin-*` 来源记录把挂载期设备号一并持久化，导致四份内置副本在重启后与记录不匹配，被当作冒用保留 ID 的普通导入拒绝，界面提示「部分主题无法载入。」。记录改为只保存 inode 与创建时间（秒、纳秒），同次挂载内另核对候选与主题根设备号一致；比较同时接受旧四段记录并忽略设备号。无头回归 `cargo test -p aline-ui --lib builtin_copies_survive_device_number_change_across_restarts` 与 `identity_record_ignores_legacy_device_number` 通过；本机真实主题目录启动后列出四份内置副本且无诊断提示。此修复不改变主题包格式、导入校验或 V-04 整项状态。

**2026-12-25 · M6 导入主题卡片。** 已导入主题按注册表代次、当前模式与主题 ID 串行读取，保留最多 512 张 192 × 108 以内的缩略图。大图槽独立，失败本轮不重试，换模式、刷新或关闭拒收迟到结果。macOS arm64 定向测试 `cargo test -p aline-ui --lib native_window::theme_host::cards` 对应的 3 项通过，覆盖多卡片隔离、失败、取消、过期和缓存边界。未新增窗口样本。

先验证锁定环境的动态静态字体加载、中文回退、主题切换后缓存/布局刷新，以及三平台背景透明度。透明背景不支持可回退到同色不透明；字体无法激活不能静默忽略，须解决能力阻塞或记录新的产品决定。

产物：对照[主题包规范](./theme-package-spec.md)制作有效与恶意/损坏包样本，验证正式 schema 1、原型 schema 2/3 拒绝、封闭字段及唯一色源、GitHub 同职责同模式 → common → modes 深合并（数组替换、null 拒绝）、静态 PNG 预览、字体角色回退、ZIP 路径校验及授权。验证字体/透明能力与缓存刷新。验证包体/解压/字体限额，但限额数值须由实验确定，不得在本计划中臆造。验证同 ID 冲突拒绝、无应用内覆盖升级/删除、手工备份替换/删除并刷新、成功安装不自动应用、活动主题失效保留选择身份并回退说明、修复/重装/刷新/重启后显式重选、旧身份不得盖回失效期间新选择、固定代码模式保留及有效默认配色；受保护应用内 GitHub 根作为继承及最终安全回退，磁盘副本用户修改升级保留。主题导入失败不得破坏原主题。

按已确认 PL-02，验证高亮开启时两维跟随/固定、关闭时普通代码背景/文字/行号来自当前内容主题，以及关闭期间切换主题后再启用按保留配置解析当前值；固定维度不被覆盖，跟随维度使用当前应用设置，核心 Markdown 标记着色与控件保留。schema 1/字段/合并规则已按 TH-01～TH-10 确认；完整默认值、数值边界/预算及字体能力仍待本项实测。

**2026-11-05 中文排版与字体测量门（方法采纳，未执行）：**增加全角标点行首/行尾避头尾、标点挤压与字体回退、中英文/emoji 混排、合成斜体（粗/斜/粗斜）及 CJK 标点字体回退夹具，在锁定 gpui-pre 上记录实际换行、字形与回退结果。quiet-md 的 14° 等数值只作参考，不预设 Aline 值。若确认锁定 GPUI 缺陷，先记录能力缺口并决定是否 fork/vendor 三个 gpui-pre 包；vendor 方案另走依赖准入与补丁清单，不在本项直接实施。M1 是否允许把该缺口列为已知限制仍待用户裁决。

**2026-11-06 M1 字体分项（部分验证，真实窗口 + 无头）：** `FontEnvironment` 已接最小启动适配与有效字体代次：注册失败/缺字族保留此前字族与代次，失败映射到 `font.register_failed`/`font.family_missing` 界面提示；字族可见后才推进代次，`font_generation` 进入布局键并有无头 1→2 代次失效断言。`cargo test -p aline-ui --lib fonts::` 5 passed、`native_window::readonly_layout` 15 passed、全 lib 103 passed/1 ignored。真实窗口 `fonts.md` 的 Visual/Source 已核对中文标点、英文标点、Emoji（含 ZWJ 家庭/旗帜）、组合字符、韩文/日文与中英混排，状态栏 `186 字符 12 行`，无字节变化，证据 `logs/validation/m1-single-window-readonly/2026-11-06-continue-06/fonts/`。**未执行：** 有授权静态 TTF/OTF 的真实激活/损坏/缺字族实验与字体变化后的锚点/命中——已自制授权实验 TTF 并临时登记 `BUNDLED_FONTS`，应用启动后会话来锁（`CGSSessionScreenIsLocked=true`），AX 读取 `permission_denied`、截图失败，登记已还原并重建；注册失败/缺字族目前只有无头 FakeBackend 用例。未下载任何第三方字体。本分项不表示 V-04 或字体能力整项通过。

**2026-11-07 M1 字体分项补测（真实窗口，解锁后）：** 上一段的“未执行”项已完成。v1 自制字体虽 `add_fonts` 成功但未生效，根因是锁定 GPUI `gpui-pre-apple-0.3.9/src/text_system.rs` 的 `load_family` 跳过缺少 `m` 字形的字体；新增含 `m` 的 v2 夹具（SHA-256 `9ab780b5…e5e1`）后，真实窗口 A/B/C 显示为自制三角/方块/菱形，中文、中英标点、Emoji（含旗帜）与中英混合行逐字回退正常，初始与加载后均无错误提示。字体激活后 Source↔Visual 往返记录 `m1-anchor restored source=0 … glyph_y=122.5 viewport_y=82.5`，真实像素命中 `precision=Exact source_start=57 edge=false layout_text_matches_projection=true history=0 revision=0`，落在 CCCC 行源码范围 54..68 内。损坏字体初始空窗显示「字体数据无法注册；继续使用当前字体，文档与位置未改变。」，缺字族显示「字体已安装但所选字族不可用；继续使用当前字体，未激活新字体。」；打开文档会清空单槽反馈，故以初始空窗截图取证。实验后已还原 `BUNDLED_FONTS` 为空列表并重建（调试二进制 SHA-256 `45e0aaf8…b68b`），夹具 mtime/SHA 未变，`cargo test -p aline-ui --lib` 103 passed/1 ignored，`cargo fmt --check`/`git diff --check` 无输出，证据 `logs/validation/m1-single-window-readonly/2026-11-07-fonts/`。**边界：** M1 无运行中字体切换 UI，只覆盖启动时激活；仅 macOS arm64、自制字体、单一窗口尺寸，运行中字体重排、三平台、主题包字体与透明度矩阵仍未测。本分项不表示 V-04 或字体能力整项通过。

时点：M1 字体实验；M4 实现前冻结格式和实测限额，M6 完成发布矩阵。对应 THEME-04～09、AC-12～13。

**2026-11-08 QMD W1/W2 补充准备（未完成）：** 离屏 change `m1-visual-evidence-spike` 已核对锁定源码接口；候选 `test-support` 特征图在离线解析时缺 `futures-concurrency`，尚未完成依赖准入或真实离屏截图。中文排版 change `m1-cjk-typography-font-evidence` 已准备夹具与观测完整性检查，正文宽 320/480/768 × 两视图的真实测量和决策仍未完成；不据此判定 V-04 通过。

**2026-11-09 W1 精确隔离准入：** 用户批准仅 W1 验证使用 `gpui_macos=[font-kit,test-support]` 的精确候选图，锁 SHA-256 `6bb7d273edc39dc7153faf6417cac2c697364d0273926c198a06f74f0c94cf06`、macOS arm64 GPUI 指纹 `2dd7f852cdec117c5bd768d3eac1572253a0ffb0f12e9a8aca0402ca73f7f32f`。完整 metadata 507 包、本机选中 357 包；相对生产图新增 72 包（本机新增 23）、9 包 feature/边变化与五条新 GPUI 分支。新增归档 checksum、完整身份/入边/许可证及五引擎隔离已独立复核；不新增生产运行 feature、不替换生产锁或全局准入。`option-ext` 口径纠正见决定 §27。申请在 `logs/validation/m1-single-window-readonly/2026-11-08-finish-01/w1/isolated-audit-final/`，复核在同轮 `review/w1-admission-review.md`。获准不等于离屏运行成功，实际 spike 结果另记。

**2026-11-09 W1 真实离屏完成：** `scripts/run_w1_offscreen.py` 在 logs 独立八成员副本和从已核对归档重建的新缓存中，按固定 `scripts/fixtures/w1-offscreen/{Cargo.lock,approval.json}` 核对完整批准图及逐包准入，显式 `aarch64-apple-darwin` 构建并验证唯一 Cargo 工件/profile/lipo/二进制/源码/锁身份。两个独立进程各连续两次从真实 Metal drawable 读取 RGBA，均逻辑 640×400、scale=2、像素 1280×800，每份 4,096,000 bytes，四份 SHA-256 均为 `233c7ef4035f04f3ec495049a8dede6524713eccd2b278c764234df6a2bb2c00`，内容有两个色块与中文/ASCII 字形、非单色/非全透明。原始 RGBA/PPM 与无损预览保留，主 Agent 已视觉核验。fmt/Clippy（含此隔离场景 all-targets）通过；运行器正反例和独立复审完成。

实际成功记录为 `logs/validation/m1-single-window-readonly/2026-11-08-finish-01/w1/runtime/real-03/summary.json`、`binary-receipt.json` 与 `process-*`；前两轮归档原始 checksum/新 lint 失败保留、不覆盖。此为 debug 的最小场景离屏能力，不是 Aline 产品 UI 全覆盖、真实屏幕呈现、点击/焦点/IME、缩放/锁屏或性能成绩。W1 的限定依赖和完整图绑定仅服务该验证；生产清单、锁、features 及全局策略均未改。能力 spike 完成不改变 V-04/V-09 整项未完成状态。

**2026-11-09 W2 六组合实测：** macOS arm64、锁定 GPUI 0.3.9、Release 中文窗口以正文宽 320/480/768 逻辑像素 × Visual/Source 完成六组合；真实窗口宽分别 372/532/960 pt，截图 scale=2，按 geometry 唯一列宽/槽位/内边距与截图边界交叉核对。六组普通正文连续墨迹行带间距均为 56 物理像素，即 28 逻辑像素，ROI/原始坐标在同轮 `w2/pixel-measurements.json`；完整性检查 `evidence_complete: true`、`capability_passed: null`。

截图确见禁行首闭标点（Visual 320 的 `？`、Visual 768 的 `》`/`；`），Visual 中文斜体直立而 English 倾斜；Source 按 Menlo 请求显示标记和普通文字，本来不渲染 Markdown 粗斜体。`scripts/fixtures/m1-cjk-punctuation-minimal.md` 在 320 正文宽真实复现行首 `？` 与中文/英文斜体差异。实际 fallback font run、glyph advance 与平滑开关 A/B 尚未取证，不从墨迹宽冒推这些数值。用户已选择 M1 内最小核心断点修复准备方向（决定 §28），独立 change `m1-cjk-linebreak-core-fix` 的规划工件已齐备；具体补丁/来源准入、实际字体 run 与修复实测未完成，未接受已知限制，不判 V-04 通过。原始六组合与最小样本截图在同轮 `gui/w2-*`，观测为 `w2/observations.json`。

**2026-11-09 CJK 断点准备覆盖（未通过）：** change `m1-cjk-linebreak-core-fix` 在当前 M1 分支准备独立金样 12 个文本 / 22 个用例（320/480/768），现状 oracle 复刻在 6 个禁则用例失败、1 个超宽簇用例拆簇；私有纯规则 13 个测试通过；锁定 `gpui-pre@0.3.9` 归档 checksum 一致，最小 diff 已接入三个真实折行入口且 `rustfmt --check` 通过。候选本地来源的 metadata/tree/入边/features/许可证/五引擎隔离材料已完成，但未获批准，现行 `check_engineering.py` 实际按“原生路径精确身份/来源/校验和漂移: gpui-pre@0.3.9”失败关闭。覆盖范围仅限合成度量下的断点选择、纯规则与隔离 diff；未编译、未激活、未做真实 shaping/像素/命中/截断或三平台测量，不改变 V-04 未通过状态。证据 `logs/validation/m1-single-window-readonly/2026-11-09-cjk-01/cjk-linebreak/`。

**2026-11-09 CJK 断点修复复核轮（未通过）：** `logs/validation/m1-single-window-readonly/2026-11-09-cjk-02/cjk-linebreak/` 复核 1.1 金样（12 文本 / 22 用例）、oracle「目标反例失败、普通正例通过」、2.1 的 13 个同源纯规则测试与 `forbid(unsafe_code)`，并给出 4.1/4.2 的「已证 / 未知」边界：W2 真实 macOS arm64 样本只证明 Visual 中文直立、English 倾斜与 Source 的 Menlo 普通标记显示；四种 requested Font 对应的实际 shaped run opaque `FontId`、可得 face 与真实 advance **未取证**，记录这些值所需的受限 opt-in 平台诊断钩子按指示只列最小接口与准入审阅后停下。独立复核发现候选本地来源的 diff / 文件哈希存在三代互不相同的身份，且文档称「未应用」的接口提案已落在磁盘隔离 diff 上，已列为待确认并暂停依赖该决定的实现。本轮**未构建、未激活、未批准、未编译**候选来源，未取得真实 shaping / 像素 / 命中 / 截断证据，不改变 V-04 未整项通过状态；合成斜体角度、标点挤压与平滑数值仍未冻结。

**2026-11-09 裁决落定（不改变 V-04 未通过状态）：** 用户授权按面向以后功能迭代的最优方案落定两项裁决，见[决定 §29](./decisions.md#29-2026-11-09-按授权落定的接口裁决与来源准入结论)与 `logs/validation/m1-single-window-readonly/2026-11-09-cjk-03/cjk-linebreak/decision/recommended-ruling.md`。接口选 A1+A4 受检组合与最小公开面（`#[non_exhaustive] WrapLimit` + `TextLayout::wrap_limit() -> Option<WrapLimit>`）；受限状态的用户可见提示另立后续 change，本 change 不接线；来源准入结论为**暂不批准**任何一代身份、**暂不允许 3.2 编译**，仍需单一自洽代 + 独立评审 + 具体批准。spec delta 未改、未放宽。本轮仍未构建/激活 patched GPUI、未启用 test-support、未取得任何真实 FontId / face / advance / 像素 / 命中 / 截断证据；4.1/4.2 的平台诊断钩子仍按指示停在最小接口与准入审阅阶段。合成斜体、整元素 skew、整篇字体替换、平滑数值仍未实现；V-04 仍未整项通过。

**2026-11-09-cjk-04 具体批准后的隔离编译（不改变 V-04 未通过状态）：** 用户按 `decision/concrete-approval-gate.md` 默认建议值给出具体批准，授权 3.2 **仅在 logs 隔离副本编译**，生产 `Cargo.toml` / `Cargo.lock` / 策略资产零变更。已收敛出 `single-regenerated-cohort`（归档 `34f61c1c…`、`minimal.diff` `aba1c841…`、全部 8 文件哈希）、重算七场景指纹并全部匹配、修复复跑配方、移除候选测试目标、把两处未登记编译尝试归一化为历史；现行守卫对候选 `[patch]` 图仍按精确身份失败关闭。隔离副本内 `cargo check -p aline-ui` 退出 0、三入口回归 13/13、原 `aline-ui` 映射/命中 111 passed / 1 ignored。**这些是合成度量下的编译与布局回归，不是真实 CoreText shaping / FontId / face / advance / 像素 / 命中证据**；`Some(NoLegalBreak)` / `Some(ClusterWiderThanLine)` 在最小公开面下只存在于 `pub(crate)` 层，外部 crate 不可读，需真实 Window（5.1）。独立评审已由两个独立 `codex` worker 执行，两份 verdict 均 `pass-with-findings`（两项高 finding 未清零，见 `review/independent-review-summary.md`），仍无 Release 六组合重测。证据见 `logs/validation/m1-single-window-readonly/2026-11-09-cjk-04/cjk-linebreak/`；V-04 仍未整项通过。

**2026-11-11-cjk-06 真实窗口字体分项（V-04 仍未整项通过）：** 受限 opt-in 钩子按决定 §31 / §34 接入 logs 隔离副本的 `on_children_prepainted` 与窗口关闭后后台 flush，独立复审 `pass-with-findings`、无阻断项；同一 patched Release（`app_sha256=c87400a9…`，commit `6ed33f08…`）在真实 macOS arm64 窗口取得：六组合普通中文段落的 3 个 run（CJK fallback `requested_family=.SystemUIFont`/`Menlo`，`resolved_family=unknown`、`face_source=Unknown`；首字符 TextSystem advance 15.875/16.000；拉丁 run `.SystemUIFont` 4.188 / `Menlo` 9.633）、真实 `glyph.position.x` 相邻差（visual Han 15.860、全角冒号 16.078；source 16.000）、超宽行真实簇形状（显示行 6/9/12/19/22，含 121 簇/241 glyph 的多 glyph 簇）。四字形样本（normal/bold/italic/bold-italic）显示 CJK fallback advance 与 Han/冒号位置间隔在四种样式下相同，全角标点位置间隔在粗体下变化，拉丁 run 解析 weight/style。字体平滑 A/B 为负结果：进程级 `-AppleFontSmoothing 0` 只改变标题带 1704 像素，正文 y≥140 变化 0；`-AppleAntiAliasingThreshold 100` 与 `-AppleFontSmoothing 3` 无变化。**边界：** `advance_px` 是首字符 TextSystem advance，不是 shaped run advance；`resolved_family` 是 FontId 映射家族，不是完整 fallback face；`ClusterWiderThanLine` 未观测；正文平滑开/关对照需要渲染路径改动，属新 scope 待裁决；生产来源仍未准入。证据 `logs/validation/m1-single-window-readonly/2026-11-11-cjk-06/cjk-linebreak/5_m1_typography/`。本分项不表示 V-04 或字体能力整项通过。

**2026-11-11-cjk-06 补采：受限状态与同进程槽位（V-04 仍未整项通过）：** 同一 patched Release 追加两项真实窗口观测。其一，窗口收窄到正文宽 108 / 68 后取得 `Some(ClusterWiderThanLine)` 3 条（可视化 108/68，行宽 113.644；源码 68，行宽 123.092），补上了上面「未观测」的缺口；该状态由真实簇宽与真实行长共同决定，108 / 68 是补采宽度、不计入六组合。其二，同一进程内 CJK fallback 的 `font_id` 在正常/斜体两行同为 28、粗体/粗斜体两行同为 32，拉丁 run 四种样式各占不同槽位（0 / 12 / 1 / 13）：斜体没有为 CJK fallback 解析出新的字体槽位。**边界不变：** 槽位是进程内注册序号，不是 PostScript face，仍不能说明 fallback face 身份、是否为同一 face 的变体或合成加粗；`advance_px` 仍不是 shaped advance；字体平滑仍是负结果。证据 `logs/validation/m1-single-window-readonly/2026-11-11-cjk-06/cjk-linebreak/3_5_1a/report-cluster-wider.md` 与 `5_m1_typography/report-4_2c.md`。

**2026-11-12 M1 排版已知限制裁决（V-04 仍未整项通过）：** 用户按决定 §35 裁决：**M1 接受中文避头尾已知限制**，不把锁定 GPUI 的 fork 带入生产依赖，vendor 决策推到 M2 出现 caret/IME 后重新评估；`m1-cjk-linebreak-core-fix` 以 evidence-only 收尾，生产清单/锁/策略资产保持零变更，3.2e 生产准入本轮不立项。CJK 回退的 `resolved_family=unknown` / `face_source=Unknown` 记为**显式未知**，不新增平台诊断钩子（改动已批准的 8 文件字节身份与 `minimal.diff` 哈希，代价大于一项只解释、不修复的诊断），留到 M4 字体机制。正文平滑开/关对照**不做**：进程级 AppKit 参数负结果已证明正文 0 变化，开/关对照需改渲染路径，属 M4。**边界：** 上述是范围与方向裁决，不是能力通过；缺陷仍存在于 M1 只读视图，`Some(NoLegalBreak)` / `Some(ClusterWiderThanLine)` 的真实受限状态仍只由 logs 隔离 patched 二进制取证；V-04 未整项通过。

**2026-11-12 追加裁决（决定 §36，不改写上文）：** 用户解除「不写生产清单/锁/策略资产」的限制，生产来源准入已按完整链路落地：`vendor/gpui-pre-0.3.9`（发布包 + 8 文件补丁身份）、根 `Cargo.toml` 的 `[patch.crates-io]`、`Cargo.lock` 仅去 source/checksum、守卫新增 `local-patch` 精确身份（全树 + 逐文件摘要）、准入账本登记 `license.local_paths`、7 个 `gpui_subtree_sha256` 按真实图重导。§35 其一/其七中「3.2e 本轮不立项 / 本轮不做生产接入」的执行边界不再适用；历史记录保留，`policy-draft.json` 的 `applied: false` 仍描述该草稿自身，不表示生产图未接入。4.1c / 5.2d 仍未完成，「候选补丁未准入」不再适用于生产图，能力结论不变。

**2026-11-12 追加更正（撤销 §35 其四/其五；V-04 仍未整项通过）：** 上文本节关于「字体平滑只有负结果」「正文平滑开/关对照不做」「字体失效不可触发」的表述已被[决定 §36](./decisions.md#36-2026-11-12-m1-生产来源准入本地-vendor--守卫扩展) 同日的后续裁决撤销，历史记录保留、不改写。其五：旧负结果的归因有误——`-AppleFontSmoothing 0` 走 argv 参数域，只影响 GPUI 的 `glyph_dilation_for_color`，而正文在 alpha-only 单通道上下文栅格化，dilation 0 与 1 的位图逐字节相同；真正的开关是 CGContext `allowsFontSmoothing`（应用/全局偏好域）。改用 `defaults write aline AppleFontSmoothing 0` 做真实窗口 A/B 后取得：正文 ROI 变化 17,875 像素、最大通道差 170、变化 256 行、墨迹总量 10,105,439 → 11,090,604（+9.75%）。其四：字体失效分项已由验证专用入口取得触发链（代次 0→1、可见重排、仅触发组写标记），详见 V-07 同日的追加更正。**边界：** 平滑开关是系统偏好、字体失效入口是取证入口，均不是 Aline 产品能力——`crates/` 不调用 `set_text_rendering_mode`，`BUNDLED_FONTS` 仍为空；2.1c / 2.2b / 5.1b 的勾选状态未因本更正改变；V-04、V-07、V-09 与 M1 出口仍未整项通过。平滑证据 `logs/validation/m1-single-window-readonly/2026-11-12-smoothing-ab/`。

**2026-11-12 六组合平滑对照（V-04 仍未整项通过）：** 在 320/480/768 × Visual/Source 六组合、同一 Release（HEAD `159725ee`、`app_sha256=56323a4c…`）上，以应用偏好域 `defaults write aline AppleFontSmoothing 0`（关）与未设置（系统默认，本机为开）各启动一次真实窗口并逐像素比较：六组合正文 ROI 变化 31,197–66,735 像素、最大通道差 112–165、变化 314–454 行，墨量 +16.25%～+19.22%；偏好跑完恢复为未设置。这补上了 2.1c 的六组合测量，上面单一 372 × Visual 的对照只作历史。**边界：** 开关仍是系统偏好，不是 Aline 产品设置，`crates/` 不调用 `set_text_rendering_mode`；只测两态、仅 macOS arm64；2.2b 的最小失败输入仍未建立，2.1 伞项的观测集仍是 2026-11-09 的「未执行平滑 A/B」记录，V-04 未整项通过。证据 `logs/validation/m1-single-window-readonly/2026-11-12-smoothing-six-combos/`。

**2026-11-12 2.1 观测集跨轮组合勾选（V-04 仍未整项通过）：** 用户接受用既有 2.1a/2.1b 观测 + 2026-11-12 六组合平滑数据组成新的完整六组合观测集。新集 `logs/validation/m1-single-window-readonly/2026-11-12-2_1-cross-round/observations.json` 经 `scripts/check_m1_cjk_typography.py` 返回 `evidence_complete: true`、`capability_passed: null`、`failures: []`，2.1 伞项据此勾选。字段来源：主截图与换行/行高/斜体取 2026-11-09 finish-01/w2（commit `b7fbafaa…`、app `e88bd6fe…`，换行字段为 3.2e 修复前状态），回退/标点位置取 2026-11-11-cjk-06（commit `6ed33f08…`、app `c87400a9…`，logs 隔离 patched Release；六组合 run 用 `m1-5_1a-breakpoints.md` 第 26 行，四字形用固定夹具 visual 960×640），平滑取 2026-11-12 六组合 A/B（HEAD `159725ee`、app `56323a4c…`）。**边界：** 这是测量完整性，不是能力通过；`line_boundaries` 是修复前记录，当前构建未在该字段重测；`fallback` 的 face 身份仍为 `unknown`/`Unknown`，advance 不是 shaped advance；`punctuation_width` 是 `glyph.position.x` 位置间隔；`smoothing` 是系统偏好两态 A/B；2.2b / 2.2c 仍未勾，V-04 / V-07 / V-09 与 M1 出口未整项通过。报告 `logs/validation/m1-single-window-readonly/2026-11-12-2_1-cross-round/report.md`。

**2026-11-12 2.2c 决策：三项接受已知限制（V-04 仍未整项通过）：** 用户指示「2.2c 三项按接受已知限制处理」，与决定 §35 其一的换行侧裁决合并后，QMD-01.6 四项决策均有具体结论。逐项口径：斜体——Visual 的拉丁 run 正常倾斜，CJK fallback 在 normal/italic 下未解析出新字体槽位、中文保持直立，M1 不实现合成斜体、不走整元素 skew、不换全文字体；CJK 回退——`resolved_family=unknown`、`face_source=Unknown` 的 face 身份显式未知，首字符 TextSystem advance 不是 shaped advance，留待 M4 字体机制；平滑——开关是 macOS 系统偏好，六组合 A/B 只证明像素可观测差异（正文 ROI 变化 31,197–66,735 像素、墨量 +16.25%～+19.22%），没有输入被证明因平滑而错排，产品不提供平滑 UI/环境入口。**边界：** 接受已知限制不等于缺陷已修复或能力通过；2.2b 的最小失败输入/实际结果未因本决策完成，2.2 伞项仍未勾；V-04 / V-07 / V-09 与 M1 出口仍未整项通过。决策记录见 `docs/decisions.md` §41。

**2026-11-12 平滑六组合行带不变性（2.2b 补充实际结果，V-04 仍未整项通过）：** 对 2026-11-12 六组合平滑 A/B 的既有截图按与 2026-11-09 `pixel-measurements.json` 相同的正文阈值（max(RGB)<120、每行至少 4 个暗像素、带内断裂不超过 12 物理像素）重提行带：六组合开/关两侧行带数量全部相同、每带下缘逐值相同；仅上缘有 1 px 前移（768 source 一例 3 px），与平滑增加抗锯齿像素跨过暗阈值一致。**边界：** 该分析只说明平滑是光栅差异、未见行重排，不是最小失败输入——没有输入被证明会因平滑而错排；2.2b 与 2.2 伞项仍未勾，V-04 / V-07 / V-09 与 M1 出口仍未整项通过。证据 `logs/validation/m1-single-window-readonly/2026-11-12-2_2b-layout/report.md`、`result.json`。
**2026-11-26 macOS arm64 主题包/字体/资源限额实测（任务 1.4；V-04 仍未整项通过）：** 在 macOS 27.2.1（26B131）、rustc 1.98.1、Python 3.9.6、锁定 `gpui-pre@0.3.9`（`vendor/gpui-pre-0.3.9`）上把主题包契约与资源预算整理为可复跑探针 `scripts/probe_m4_v04_v06.py`（契约与冻结预算在 `scripts/m4_v04_v06_rules.py`，夹具与三个探针 crate 在 `scripts/fixtures/m4-v04-v06/`：`probe-zip` 量 `zip` 8.6.0 的目录/限流读取/受限解压/JSON 形状，`probe-limits` 量锁定 GPUI 的图片解码与字体注册/激活，`probe-content` 量公式与 Mermaid 的耗时与产物规模）。`--self-test` 57 例不依赖 Rust 即可运行；真实运行契约与实测不符即失败关闭（本轮 `PROBE_OK packages=28 failed=0 json=25 images=13 fonts=13 content=12`）。三个探针 crate 不是工作区成员，本结果不构成准入。

*预算已按本轮实测冻结（24 项，均带 `basis` 与超一单位样本）：* 包体 64 MiB、条目 512、路径 255 字节/16 段、压缩比 100:1、解压总量 128 MiB、单文件 64 MiB、JSON 1 MiB/深度 32/成员 4096/数组 4096/标量 4096/字符串 16 KiB、预览单图 8 MiB、三图 24 MiB、像素 2048²、解码位图 48 MiB、字体 16 个/单个 16 MiB/总量 32 MiB、JSON 解析 500 ms、预览解码 1000 ms、字体准备 2000 ms、整体 5000 ms。每项依据都指向本轮阶梯实测，**没有一项沿用旧稿的 100/120 MB、1 MB 预览、8 字体/20 MB/80 MB、128 字符、10–72/11–20 px**；探针另有 `budget-no-legacy-values` 自测按维度防止旧数字回流。

*已实测（本轮可复跑）：*
- **ZIP 包样本 28 例全部符合期望**（5 接受 / 23 拒绝）。接受：合法包、单层 `id/` 根、含字体包、预览恰在 2048² 端点、强制 ZIP64 包。拒绝：schemaVersion=3、路径穿越/绝对路径/反斜杠/`.` 段/空段/尾随空格/`CON.ttf` 设备名/ADS 冒号、重复条目名、NFC/NFD 碰撞、符号链接、APNG/SVG/JPEG/WebP/截断 PNG、超像素、超字体数、解压炸弹、**声明大小与实际读取不符**、超条目数、非 ZIP。最后两类必须由本层判定：`zip` 8.6.0 会把重复原始名静默合并（中央目录声明 8 条、库暴露 7 条），且 `enclosed_name` 只折叠路径不拒绝；非 ZIP 由 PK 签名自行判定，不转写库的报错文本。
- **阶梯实测**：目录预检 100/1000/5000/20000/50000 条 → 0.38/2.98/16.74/100.20/424.33 ms（条目 ×500、耗时 ×1116，近线性）；受限解压 8/32/64 MiB → 4.70/17.92/35.87 ms。压缩比对照：8 MiB 全零压到 8,157 B（1028.4:1），确定性随机压到 8,391,168 B（1.0:1）。
- **预算在过程中执行**：炸弹包在 8 MiB 界限处**第 0 条目**中止、写满 8,388,608 B 用 1.17 ms；同包放到 128 MiB 界限则完整写出 67,108,864 B 用 9.58 ms。合法包 7 条目 1,277 B 解压 0.45 ms。这是「到界限即停」而非解压后追认。
- **图片解码（锁定 GPUI 文档路径）**：256²/512²/1024²/2048²/4096²/8192² → 0.36/0.29/1.05/3.93/14.52/57.83 ms，位图 0.25/1/4/16/64/256 MiB；不可压缩噪声 2048² 源 16,784,432 B、4096² 源 67,133,428 B。APNG/JPEG/WebP/截断 PNG 全部解码失败，SVG 解成 16×16——**但解码失败不能当作「只接受静态 PNG」的实现**，格式拒绝仍须由签名与 `acTL` 块检查承担。
- **字体注册**：1 KiB 0.09 ms、1.7 MB 0.20 ms、15.3 MB 0.90 ms、23.3 MB 1.30 ms（耗时随字节近线性）；损坏字体 `parse error`、空文件 `failed to fill whole buffer`。**激活以 advance 为证据，字族名不是证据**：包内字体解析到自身时 'm' advance 9.60；缺 'm' 字形的字体注册成功但静默落到 Helvetica（13.33）；声明 `monospace` 的包内字体被注册并生效（9.60，抢占保留角色）；声明 `Helvetica` 的包内字体**遮蔽系统 Helvetica**（9.60 而非系统度量）；同族不同度量的第二个文件注册后 advance 变为 11.20。
- **JSON 前置检查与解析库的 11 处分歧**：`serde_json` 接受深度 33～128、成员 4097、数组 4097、标量 4097、1 MiB+1 字节、重复 key、顶层数组/字符串；契约全部拒绝。解析器自身递归上限本轮实测为**128 层通过、129 层报 recursion limit exceeded**（自测曾假设 127/128 边界，被本轮数据证伪后按实测更正）。BOM/尾逗号/注释/NaN/非法 UTF-8 两侧都拒绝。
- **内容资产规模**：公式 100→6400 项 3.03→66.91 ms 冷、产物 0.2→18.8 MB SVG；Mermaid 10→400 节点 16.52→527.87 ms、产物 8.7→342 KB SVG。两组都随规模超线性，400 节点已接近 0.5 s。

*锁定 GPUI 与候选库的能力缺口（10 项，均写入 `summary.json` 的 `gaps`）：* 包内 face 无释放 API（`add_fonts` 只追加）；缺 'm' 字形静默跳过；保留角色名可被抢占；同名系统族被内存源遮蔽；`serde_json` 不拒重复 key；`image` 无每图像素上限；GPUI 解码器接受 JPEG/WebP/GIF/SVG；`zip` 归一化路径且合并重名；`TextSystem` 不暴露 PostScript face 身份；透明 API 存在但未做真实合成测量。前三项决定生产必须**在注册前**用元数据与清单校验拦截，不能依赖注册入口的返回值。

*当时的默认配置冻结边界（决定 §53 已将启动家族改为 Aline，保留 GitHub 继承根）*　只冻结非视觉默认（家族 github、模式跟随系统、手动切模式清除跟随、家族切换保留模式、高亮两维跟随、`backgroundOpacity` 1.0 与同色不透明回退、预览不应用、安装不应用、保留家族/保留 ID 清单）与 PRD 已确认的六个 GitHub 浅色基准色（`#FFFFFF`/`#1F2328`/`#59636E`/`#D1D9E0`/`#0969DA`/`#F6F8FA`）。**其余叶值与 dark/sepia 数值仍未冻结**，须由 V-09 视觉金样形成，本轮不从原型抄默认表。字号/行高的可用范围（`PX_POSITIVE_RANGE` 等）**不在已冻结预算内**，只是契约占位，规范 §3.2 把它归 V-04/V-09 共同给出，M4 接线前须替换。

*本轮未测：* 真实窗口合成与 `backgroundOpacity` 三平台回退（只有 API 存在这一事实）；主题安装事务、注册表发布与崩溃恢复（TH-06/TH-08 的目录原子发布与失败回收）；字体 face 的 PostScript 身份与 weight/style 匹配结果；文档图片与预览在真实视口里的缩放/平移/1:1 交互（PL-03，任务 3.3）；跨包同族隔离与运行中字体切换（任务 5.3）；Windows/Linux/Intel Mac 的字体与解码差异。

*入口环境缺陷（非本变更引入，须披露）：* `scripts/fixtures/isolation.json` 登记的隔离 Cargo 缓存 `<tmp>/aline-m0-admission-k4_p5j6a/cargo-home` 在本机不存在，本轮以宿主缓存 + `CARGO_NET_OFFLINE=true --offline` 构建；`environment.json` 已如实记录 `registered_cargo_home_exists=false`，证据不能反推实际缓存。

*状态：* **V-04 仍未整项通过。** 包结构/路径/压缩/条目/预览/字体/JSON 的限额与拒绝行为已按本轮实测冻结为规则层常量，字体激活的失效行为已取证；但主题默认视觉值、透明度、安装事务、face 身份与真实视口交互仍未取证，跨平台差异未覆盖。证据 `logs/validation/m4-plugins-and-themes/2026-11-26-v04-v06/`（`summary.json`、`summary.md`、各 `*.json`、三个 `*-build.log`）。

**2026-12-02 主题路径和设置分项：** 主题 ZIP 与已安装目录扫描共用 NFC 后完整大小写折叠，原始名称保留用于清单和磁盘校验。真实 ZIP 中组合/分解重音相撞，校验拒绝。隔离缓存中七场景依赖门禁通过。macOS arm64 2× 原生设置窗口观察到语言即时切换及返回已打开的文档，样本源字节一致；设置存储回归覆盖首次创建、并发拒绝及受检暂存清理。活动选区、草稿、原生输入法、自动保存切换仍待复测，主题安装/应用、十二张真实预览、热切换字体及透明度未完成。证据见 `logs/validation/m4-plugins-and-themes/2026-12-02-task-5.4/` 和同级 `2026-12-02-theme-unicode-admission/`。

**2026-12-03 主题解析与发布分项（V-04 仍未整项通过）。** 纯模型 7 项通过，涵盖四家族三模式、封闭字段、独立继承及代码配色。原生窗口的样式解析接入已装主题，并在扫描确认失效后使用受保护的 GitHub 根。无头回归以内容主题和固定代码主题验证设置写入与移除扫描交错，包恢复后须显式重选。锁定 GPUI 的共享字体追加接口缺少按包绑定、失败回滚及 face 退休能力，且同名遮蔽已有实测。生产安装在注册前拒绝带字体包，字体隔离、透明合成与排版数值仍待验证。证据见 `logs/validation/m4-plugins-and-themes/2026-12-03-resume/`。

**2026-12-03 M4 字体替换与视觉范围冻结分项（V-04 仍未整项通过）。** 锁定 GPUI 与 `gpui-pre-apple` 已改为本地 vendor，新增整体替换内存字体集的 `replace_memory_fonts`：先完整构建新字体源，成功后才换入；失败保留原字体集，`FontId` 只追加，进行中的布局仍有效。宿主层现在在安装前拒绝占用保留角色名（如 `monospace`）与遮蔽系统字族（如 `Helvetica`）的字体包；安装后核对字族可见与 `m` 前进宽度有限且为正，任一步失败回滚到上一份字体集。此前“生产安装在注册前拒绝带字体包”的分支已移除。视觉范围冻结为：字号 8~96 px、行高 1.0~3.0 倍、间距与外距 0~512 px；**冻结值，未经金样**。端点与越界样本只证明校验行为，不证明端点处的视觉可用，仍待 V-04/V-09 金样。证据为 `aline-ui` 字体单测 11 项、`theme_packages` 9 项通过；真实 CoreText 下的字体切换与遮蔽仍待实窗取证。

**2026-12-03 字体发布路径勘误及隔离探针。** 上段「已移除」描述的是字体适配层的试验进展。生产 ZIP 发布入口 `install_theme_package` 仍以 `theme.import_font_unavailable` 拒绝带字体的候选，当前只通过无字体事务发布。独立 macOS 窗口原型对两份同家族、同 PostScript 名的字体给出不同 FontId，12 个字形宽度分别为 230.40 与 268.80 px；系统 Helvetica 与包内同名字体的度量保持独立，混排可观察到中文回退。原型采用独立 face 绑定，未接入正式安装，尚未验证应用全链的失败回滚、布局引用释放与画布透明度。原始输出及窗口截图见 `logs/validation/m4-plugins-and-themes/2026-12-03-font-face-isolation/`。

**2026-12-03 无字体主题原生分项。** macOS arm64、简体中文、2× 隔离窗口在无文档时可从状态栏打开主题面板并选中已安装主题。空白画布取样随选择从 `#FFFFFF` 变为 `#CCDEEE`。打开中英混排夹具后正文画布仍为 `#CCDEEE`，固定暗色代码取样为 `#B6C4A1`。设置页显示所选主题与相应界面色。已安装主题大图以方向键切换到暗色，Esc 后可见焦点回到「查看预览」按钮，Return 可重开。已安装主题卡片初次进入时仍显示文字入口，缩略图待接。系统外观切换及编辑过程中的选区和命中另行取证。截图见 `logs/validation/m4-plugins-and-themes/2026-12-03-resume/installed-appearance/`。

同一窗口经原生主题菜单刷新后，修改的活动主题把画布更新为 `#EFDBC9`，固定代码色保持。移出主题再刷新，画布回到 `#FFFFFF` 并持久化需重选标记，文档源字节一致。恢复目录后的再次菜单调用遇到 AX 禁用状态，恢复后显式重选仍只有无头回归证据。步骤、哈希及像素值见同目录 `native.json`。

**2026-12-03 主题切换语义回归（V-04 仍未整项通过）。** 设置模型新增三个选择入口，把「切换家族不改模式」「手动选模式离开随系统」收敛为唯一实现，外观页与主题宿主改为调用它。新增测试覆盖：家族切换保留模式与覆盖位、随系统在系统明暗两态只解析白天/夜间（模型层与窗口层各一）、GitHub 浅色六色与随应用资源一致。工作区 fmt、clippy、1445 项测试（0 失败、4 忽略）与依赖门禁全部 exit 0。本轮只锁 PRD 已确认的 GitHub 浅色基准色；dark/sepia 生产视觉叶值与字号/行高/间距视觉可用范围仍待 V-09 金样，未写成断言。证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-5.1-semantics/`。

**2026-12-03 视觉默认值暂定基线（用户裁决；V-04 仍未整项通过）。** 用户裁决按暂定基线冻结视觉默认值，dark/sepia 叶值与排版数值现由 `aline-ui` 的 `theme_assets` 测试断言，四家族三模式表面色同轮锁定。基线未经视觉金样，详见 V-09 同日条目；证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-5.1-baseline-freeze/`。

**2026-12-03 自带字体激活的可发布性判定与依赖门禁修复（任务 5.2/5.3，不增加 V/AC 通过结论）：** 按 `docs/theme-package-spec.md:125`（宿主须把逻辑引用绑定到隔离 face，通用角色名保留）、`:127`（不同包同家族名的隔离与引用能力须由 V-04 证明，不得用后注册覆盖前注册冒充按包选择）、:261`（注册失败保留原主题并返回明确失败）、`:265`（动态注册、失败副作用隔离、同名族隔离、中文回退、face 释放与缓存失效属 V-04 未整项通过，证明前不能发布自带字体导入）与 `:293-304`（安装顺序含「字体激活能力准备/可用性确认」，且目录原子发布与字体激活不是一项跨资源原子事务），本轮维持自带字体包在发布前明确失败，不发布该能力。宿主当前字体激活后端为本地 vendored 的 `replace_memory_fonts`（整组替换，失败保留原字体集），只有整组替换而没有按包绑定/撤回/验真的入口，故发布该能力需要后端改动与 V-04 取证，属待用户裁决事项。同轮修复两处出口门禁缺陷：M4 新增 `formula_settings.rs` 的 `0xFFFFFF` 字面量违反 ui-tokens 门禁，改为 `tokens::INK_ON_DARK`/`tokens::INK_ON_LIGHT`（数值不变）；依赖门禁自测因 M4 准入策略新增 `theme-path-unicode` 闭包分组而 16 条失败，最小夹具缺分组根补 `optional: true`，冻结 M0 图的历史反例改读与图同代的准入策略快照 `scripts/fixtures/engineering/live-graphs/admission-policy-baseline.json`（与 2026-11-12 工程策略同一处置）。修复后依赖门禁自测 117/117 通过、正式图门禁 exit 0；本条只记录门禁与判定，不改变 V-04/V-09 的未整项通过状态。

## V-05 · 性能设备、测量和发布门禁

**2026-12-25 · 4.2 开发收尾与 4.3 本机审查。** 用户接受以六场景单次验证结束本机开发阶段。5 项完整通过，Mermaid 保留验证缺口。六个进程的原始收据与 v29 构建、夹具、操作和退出记录一致。按顺序回读 7、8、6、15、27、27 项操作。汇总保留 Mermaid 的 `passed=false`，整批 `measurement=false`、`release_accepted=false`。预算文件及输入副本指纹一致，187 条硬比较与 4 条观察规则未改，未产出预算达标结论。原始记录和临时工作树均在 Git 忽略范围。审查不新增窗口或样本。

**Mermaid 缺口及关闭条件。** 本轮资源核对失败时旧版汇总仅保留错误信息。后续已修复汇总脚本，合成测试确认失败时保留已核验的 PID、操作数和应用帧数，未重跑或追改原始记录。进程身份见本轮证据根下的 `mermaid/cold/launch.json`（PID 22331），操作与资源阶段见同目录 `raw.tsv` 和 `resources.tsv`。正常图表可见，错误请求 2 已触发诊断并生成回退元素。现有帧无法证明该元素进入可见区域，也不足以判定产品未显示。正式复验时将错误块置于视口内或明确滚动到该块，核对同一请求、窗口、文档版本的 `visible-fallback` 与原生呈现，复查源码、磁盘及后续输入保全。不得用正常图表的可见帧代替。

**发布边界。** [M6 开发记录](../openspec/changes/archive/2026-12-25-m6-v05-performance-release-gate/tasks.md)已归档。[V1 发布验证](../openspec/changes/v1-performance-release-verification/tasks.md) 3.3 保留其他设备原生证据，5.1 和 5.2 分别承接正式候选独立复验、逐平台发布审查。工程门禁主规格已同步发布测量、冻结与独立复验、资源压力保全要求。V-05、AC-16、M6 正式出口仍未通过。以下为历次记录。

**2026-12-25 18:15 · 4.2 六场景开发验证。** 用户指定本轮只做六项，各运行一次，不等负载和键鼠空闲。macOS 27.3.1（26C91），v29 同一锁定 Release，6 个独立原生进程串行结束，无重试。5 项完整通过，1 项部分验证。全部通过原生操作、模式、版本、提交内存和未写盘夹具核对。仅检查应用帧和资源事件，不取 Metal 显示时延，不修改性能预算，不合并原精简档，不判正式发布。

| 场景 | 本轮结果 |
|---|---|
| 128 KiB 日常编辑 | 通过。输入、跨块提交、查找、切换模式与撤销 |
| 1 MiB 长文 | 通过。首尾滚动、编辑、过期结果丢弃与查找 |
| 5 MiB 中文 | 通过。默认源码模式、原因提示、输入和滚动 |
| 多图 | 通过。解码期间发生输入，旧任务丢弃，新版本有可见图片 |
| 公式 | 通过。同文档正常渲染和错误回退均有可见帧 |
| Mermaid | 部分验证。正常图表可见。请求 2 记录 render-failed、diagnose 和第 21、22 帧 fallback，缺 visible-fallback，无法确认回退内容在视口内 |

本轮证据在 `logs/validation/m6-v05-performance-release-gate/task-4.2-core-six/` 的 `summary.json` 与 `mermaid/cold/resources.tsv`。使用 `python3 scripts/m6_core_smoke.py --base <同级的 task-4.2-core-six-input> --output-dir <新证据目录>`，实际输入复制自隔离工作树的 27.3.1 批次，仅复用候选、工具、预算、固定夹具及清单。拒绝覆盖已存在的输出目录。正式 4.2 保持未完成。

**2026-12-25 18:10 · 4.2 单次开发诊断，完成 2/115。** 当前 Mac 已升级到 macOS 27.3.1（26C91），外屏编号从 2 变为 3，几何、缩放和刷新率不变。沿用 v29，独立快照 SHA-256 `1c0d1f81b8b12c0f1ff32c96b51db45208473387fac65e4aada79c5cd1e965eb`。按用户要求仅放宽本批启动负载，1 分钟负载 <8，每次启动均要求 CPU 空闲率 ≥70%。冻结的 191 项规则不变。首次键鼠空闲满 300 秒后启动一次，多图压力下切换文档的直接与快照对照均通过并回读。第三项（多图关闭直接对照）启动前负载 2.13、CPU 空闲率 88.4%，时钟校准跨度 163792 ns 未满足 <100000 ns，随即停止。另 113 项未启动，未补跑。没有性能样本，不能判定性能预算、完整 4.2 或发布达标。

本地隔离工作树 `tmp/m6-273-source/` 内见 `logs/validation/m6-v05-performance-release-gate/task-4.2-2731/` 的 `one-run.log`、`life-admission.jsonl` 和两份 `life-*/cold/lifecycle.json`。沿用下文驱动入口及独立证据目录，已运行的根不得重复采集。

**2026-12-25 · 4.2 本机精简档已接入 27.3，等待空闲桌面。** 用户批准当前 M5 在 macOS 27.3（26C62）沿用 `mac-m5-draft-1`。原预算文件 SHA-256 仍为 `e13dd2046bad26fb977b750ac291c048a86586ef318a0ecb21b05b9ed5013bba`。仅扩展本机精简验证。单独登记 v29（下述 617dd405 Release，构建收据 SHA-256 `191565ef02ce42d0a60a86bb9cdd9b0dd27c6a1c36626a48a2f49a14a44ead1f`，双屏快照 SHA-256 `4d9db1727ab77eef4f10b30b24dd6bbe1c8bf4e2410f1d0e85f93078bf354aeb`）。预检无差异，独立干净工作树的源码与收据匹配，复用前日同构建 17 项编辑、15 项 IPC 和资源契约。已核对 12 项生命周期、6 项错误和边界、54 项资源、43 项编辑的精简计划。脚本回归 `python3 -m unittest discover -s scripts -p 'test_m6*.py'` 27/27。

本轮首次开窗前最多等 6 分钟。间隔约 15 秒读取 6 次，75.36 秒时剩余时间不足以满足连续空闲 300 秒的条件，停止等待。空闲 0.55～2.23 秒，1 分钟负载 11.48～20.59（要求 <5）。实窗 **0/115**，无拒收样本，无新性能数据，不判超标或达标。下述 12 月 24 日的系统适用性问题已解决。3.3、完整 4.2、正式 4.3 仍未完成。

本地隔离工作树 `tmp/m6-273-source/` 的证据根为 `logs/validation/m6-v05-performance-release-gate/task-4.2-273/`，保留 `approved-host.json`、`startup-readiness.json`、候选和无窗口收据。新脚本置于证据根的 `driver/`，原工作树保持 617dd405。准备好的根可在空闲时显式启动一次，已有启动记录后禁止补跑。以下命令在该工作树执行，去掉 `--native-lean` 仅供完整批次回放。

```sh
R=logs/validation/m6-v05-performance-release-gate/task-4.2-273
PYTHONPATH=scripts python3 -c 'import sys,collect_m1_readonly; sys.path.insert(0,sys.argv.pop(1)); import check_m6_mac_lean as lean; sys.exit(lean.main())' "$R/driver" --base "$R" --native-lean
```

**2026-12-24 · 4.2 本机预检，原生复验阻塞。** Apple M5、32 GiB、arm64、简中、主屏 1512×982 点、2×、120 Hz，xctrace 27.2。当前 macOS 27.3（26C62）与冻结预算 `mac-m5-draft-1` 的 26B131 不同。预检报告 `blocked`（退出 1，差异项 `system`）。未调整预算，未启动实窗，未采集时延或内存。须先确认新系统上的预算适用性并独立登记原生候选。3.3 本轮按范围跳过，正式 4.2、4.3、V-05 和 AC-16 保持未通过。

本次以干净源码 `617dd405` 构建并在忽略目录加载本轮检查脚本。Release 二进制 SHA-256 为 `118a0993fff7e21eee8d1c61714c90a3deec62cf5df8e9d75420f6ffb55e96ed`。从头生成 40 个样本、19 个场景，编辑计划与原矩阵指纹相同。无窗口编辑 17/17、worker 协议 15/15 通过。图片像素、源文件大小、帧数和解码上限，以及公式、图表、图片的过期结果拒绝和补丁、磁盘保全符合既有契约。证据根为 `logs/validation/m6-v05-performance-release-gate/task-4.2-local-20261224-221624/`，见 `current/build-identity.json`、`checks/preflight.json` 和 `checks/contract/stdout.log`。旧 v28 数据仍已清理。

仅查环境运行 `python3 scripts/preflight_m6_mac.py`。重新核对新构建时，在包含本轮脚本的干净工作树中使用新的证据目录执行以下命令。预检即使返回环境不符也会保留成功的无窗口结果。原生轻量档仍要求独立的 v28 资产，不能直接使用该输出。

```sh
F=$(mktemp -d logs/validation/m6-local.XXXXXX)
python3 scripts/build_m6_release.py --output-dir "$F/current" &&
python3 scripts/preflight_m6_mac.py --build "$F/current/build-identity.json" --output-dir "$F/checks"
```

**本机开发默认档 `mac-v28-lean`（2026-12-14）。** 按用户要求停止自动全量续跑。开发档把 526 个独立窗口进程缩到 **115 个（少 411，减 78.14%）**。其中直接保留原 366 个编辑进程中的 43 个、160 个资源进程中的 54 个，另把原分母外的 18 个行为对照也算进 115。裁掉的是重复轮次，未把同一进程内的预热、操作、帧、子进程拆作多个独立试次。保留各格最早的有效序号（按原交错顺序），不按耗时挑选。原全量仅用于手动基线或发布，不再默认开窗或追加先导，拒收即停。

| 本机开发场景 | 重复规则 | 进程数 | 已有记录从进程启动到最后渲染帧合计（秒） |
| --- | --- | ---: | ---: |
| 公式、Mermaid 空闲输入（原失败格） | 2 × 20 | 40 | 325.08 |
| 公式、Mermaid 在途输入 | 2 × 3 | 6 | 40.47 |
| 多图冷/热 × 在途/空闲 | 4 × 2 | 8 | 59.92 |
| 4 MiB、4 MiB + 1 字节、5 MiB 中文 | 3 × 6 | 18 | 115.26 |
| 32/128 KiB 冷热 | 4 × 2 | 8 | 50.45 |
| 长文 Visual/Source 冷热、5 类结构、Unicode 冷热 | 11 × 1 | 11 | 68.66 |
| 预算、1 MiB 等值与越界、非法文件及 PDF/ZIP 签名 | 6 × 1 | 6 | 34.65 |
| 图片基准、损坏、上下限，错误公式/图表 | 6 × 1 | 6 | 43.20 |
| 图片、公式、图表 × 切换/关闭 × 直接/快照 | 12 × 1 | 12 | 15.20 |

既有实窗片段合计 752.90 秒，不含跟踪导出、校验、空闲守候等，不能当整批耗时。用相邻同分段准入时刻差扣除下一次准入开销，各族取中位数（生命周期 5.32、错误 24.31、资源 26.47、编辑 23.61 秒）乘上表数量，估计重新采集约 **44 分钟**，同法原 526 约 215 分钟；不是重新开窗实测。此次用同一 v28 原始证据回放，**新增实窗 0**。先导离线复算 83.87 秒；增加首帧和原检查点核对后两次离线复算为 84.01 和 68.11 秒，结果 SHA-256 均为 `141faf62aa9d3ade3322a5e667588b813f2443d585a6e28e8b8df5253dbf0c1d`（`task-4.2-v28/lean-115/result-1797211694.json`）。离线重复核对不重计样本。

**结果与剩余风险。** 115 次均完成原始核对。公式和 Mermaid 空闲输入 P95 为 33.264、33.167 ms，40 次原首段驻留 op 23 的第一帧首行均可见 95 px，未取后帧替换；12 个切换与关闭对照均要求同窗口新帧会话为空、mode=none。三格长文各 6 次，观测最大输入首显 33.618 ms、主线程最长忙段 45.282 ms、后台异步封口最大 259.472 ms，后者不是输入时间。冻结的 191 条规则中本档仅 8 条足额通过，179 条 `under_tested`（含 4 条忙闲分位差），4 条仅观察，无确定超标。不能把本档当作 20 次长文 P95、全量 4.2、V-05 发布验收或跨设备结论。

**历史账本。** 原 v28 正式批次仍为 280/526（另 10 次拒收，其中 2 次启动前），取消余下 246 次。原 280 中 97 个用于本档、183 个未重复计入；早先资源 160 份和编辑 120 份的核验结论及慢样本不作废。v28 整个历史现场另有 18 个本档对照、15 次额外先导、1 次先导拒收、5 次早期定位（4 通过、1 拒收），共计 327 个实窗启动记录（280 + 8 + 18 + 15 + 1 + 5）。另有生命周期 1 次准入后未启动。本档是从既有取证中复用，不声称历史只跑过 115 次。

**复跑。** 在证据分支执行 `python3 scripts/check_m6_mac_lean.py` 默认仅打印计划；`python3 -m unittest discover -s scripts -p 'test_m6*.py'` 验证默认路径和拒收边界。回放须在原 v28 锁定工作树中运行，令 `SRC` 为证据分支的绝对目录，沿用忽略目录下的原始记录，不改锁定源码：

```sh
F="$PWD/logs/validation/m6-v05-performance-release-gate/task-4.2-v28"
L=$(mktemp -d "$F/lean-replay.XXXXXX")
for name in check_m6_mac_lean check_m6_mac_full28 check_m6_mac_gate m6_mac_capture m6_mac_stop m6_mac_lean m6_resource_candidate m6_resource_contract m6_resource_lifecycle m6_resource_worker; do
  cp "$SRC/scripts/$name.py" "$L/"
done
cp "$SRC/scripts/m6_m5_local_budget.json" "$L/"
PYTHONPATH="$L:scripts" python3 "$L/check_m6_mac_lean.py" --base "$F" > "$L/result.json"
```

`--base` 不开窗、不自动补缺。初次显式采集才加 `--native-lean`，要求已独立准备同一候选、夹具、规则、设备和无头证据的全新无取证记录根；原档案拒绝采集。本次验证了真实回放及模拟开窗清单，未重新发起新档采集。缺证报 `blocked`，确定超线报 `over_budget`；开发回放成功退出只说明核验完且没有确定超线，`release_accepted` 恒为 false。全量采集入口 `m6_mac_capture.py` 在原显式 `--native-idle` 外另需 `--manual-full`。

**4.3 本机开发收尾复核（2026-12-14）。** 本轮只离线复核 v28（候选 `a6d4404d`）及其既有取证。候选之后没有改动产品源码、Cargo 锁文件或冻结预算。菜单优化比较 GPUI 当前的应用级菜单，由活动窗口发布；短列表仅在行边界已齐全时跳过重复提示，长列表沿用原路径；关闭后等待新空态帧只在诊断启用时生效。未用探针结果替代常规入口或发布平台证明。原始采集及拒收仍留 `logs/validation/`，Git 只存可复跑脚本、测试和规范摘要。通用记录校验器本身不从原始 Metal 轨迹独立重建帧归属；本机回放依赖专项采集/对账链，不能外推为通用发布取证能力。

本次回放 115/115，结果 SHA-256 与上述两次一致，8 条足额通过、179 条样本不足、4 条仅观察，未新增开窗。M6 脚本测试 19/19、V-05 记录校验器自测 19/19、`openspec validate --all --strict` 22/22（本次命令禁用遥测）。

清理临时工作树后，已登记的各阶段原始证据移至本地忽略目录 `logs/validation/m6-retained/`，不纳入 Git。该目录按原工作树名称分隔；如需复算，在对应的锁定候选工作树中将相应证据根还原到下文所列的 `logs/validation/` 相对位置，再使用既有回放命令。2026-12-14 按用户清理要求删除该本地目录；本机不再保留 M6 原始证据，复算需在锁定候选工作树中重新采集。

本机开发工作在此收尾，不再续跑。发布待办仍是 3.3 的非本机原生取证、4.2 的冻结全量复验及其完成后的 4.3 正式审查。V-05 / AC-16 不放行，不归档本变更，正式 M6 / V1 出口未通过。开发档只服务日常回归，既不降低阈值，也不替代上述步骤。

**4.1 本机预算 `mac-m5-draft-1`（2026-12-13，已按原版本冻结，仅此 Mac）。** 用户在 v24 优化复验后批准「按这版本机预算跑 4.2」，以 `77d2d9ed226fa10aeb3c4663bf0585045baec98c` 本表为准。保留原版本名、表中每一限值、比较符、观测范围及下方 v21 历史数据，不改 PRD、V-06 或发布范围。将原始试算表 191 行去掉基线成绩后锁定为[机器可读规则](../scripts/m6_m5_local_budget.json)，SHA-256 `e13dd2046bad26fb977b750ac291c048a86586ef318a0ecb21b05b9ed5013bba`。187 项按原始单位硬比较，4 项 worker 采样内存仅观察，不认作真实峰值。适用设备、输入、计时边界、统计和行为要求沿用本表；额外显示器单列记录，不在其它屏幕取样。下文「提案」和「未冻结」均指当时的历史基线与优化复验，不是本次批准后的状态。

**4.2 取证约束。** 本机独立批次在上述冻结之后启动，目标是 `75ef6b65` 的同一锁定 v24 二进制，按原编辑 366 和资源 160 计划全部重新启动。v21/v23/v24 旧样本及本次新先导、额外行为检查均不得计入。逐格保留真实超标与行为失败，缺证不能算通过；检查不能将未冻结、未测、阻塞、超预算与达标混为一类。非本机按用户要求跳过，3.3、其它平台预算与 V1 仍阻塞，不能据此宣称 V-05 全平台或 AC-16 达标。

**4.2 本机 v24 独立复采，2026-12-13 暂停：两格输入已确定超预算，其余未完成。** 预算、版本及设备同上，外接 4096×2304 75 Hz 显示器在场，窗口仍严格位于内屏；不将旧批成绩用于判定。先导资源 8 项、编辑 7 项、异常与边界 6 项、替换及关闭 12 项均完成独立回放；引擎 17 项、worker IPC 15 项及资源契约另验，不入分位。正式 63/160 个资源进程有效，编辑 0/366。5 条取证拒收独立保留（2 次空窗缺 Metal 提交、1 次操作时间关联异常伴时钟漂移、1 次静态停留缺唯一显示区间、1 次空窗时间界限不符），按原计划接续，不删除有效慢值。无真实应用超时或行为失败的豁免。

- 公式空闲 `valid-formula/control/cold` 已有 3/8 次首显 >50 ms（55.849、57.247、58.002）；Mermaid 空闲 `valid-mermaid/control/cold` 2/7 次（50.267、50.967）。每格目标固定 20 次取第 19 个，即便余下全部快于 50 ms，仍至少两次超线；这是超预算的下界证明，不是用 7 或 8 次提前报 P95。其余格不判达标。
- 同格拆分仅作诊断：旧预览已于输入前 869–936 ms 采纳；15 个输入的文字处理最长 0.003459 ms。触发至根渲染入口在公式快组（<40 ms，3 次）和慢组（>50 ms，3 次）中位分别 8.93、24.32 ms，其中主循环扣除事件等待后的区间合计中位 8.87、24.12 ms；CA 请求至真实显示中位 22.54、30.72 ms。图表同项（快 1 慢 2）分别为 6.37/23.83、6.34/23.46、24.34/24.11 ms。6 条 40–50 ms 记录同样保留，不跨格合算；每段中位不可相加当整轮中位。慢组含 1 次准入负载 2.42、CPU 空闲 90.8%，其余 4 次未单独采 CPU，不据此判断系统活动或函数归因。
- 原始 `logs/validation/m6-v05-performance-release-gate/task-4.2` 记作 P。冻结机器快照、编辑计划及 Release 构建身份已由脚本固定。原候选 `75ef6b65` 工作树保持干净，复算脚本在独立证据树。在原候选树内置 `PYTHONPATH="$P/adapter:scripts"`，其中 P/adapter 是证据树 `scripts/` 中的 `m6_resource_{candidate,matrix,worker,lifecycle,contract}.py`、`m6_mac_{capture,pilot}.py`、`check_m6_mac_gate.py`、`inspect_m6_input_segments.py` 副本。执行 `python3 "$P/adapter/inspect_m6_input_segments.py" "$P"` 将复核逐段原始记录、63 个有效样本、5 条拒收指纹和原因，再拆分 15 条输入。原输出 first-63.json SHA-256 `f3f6b45348cf09ab73ea480704bd5befe052a6591001a9d11c86dd6241a8f05d`。按 `python3 "$P/adapter/check_m6_mac_gate.py" --base "$P"` 检查全量缺项，不将未测编辑判作达标。不冻结其他平台、不启 4.3。

**4.2 两格首显的隔离诊断与定向复验（2026-12-13，不能替代完整矩阵）。**

- v25 `39f08c2f` 仅在原生产链里加诊断时间戳，v26 `cb9efb69` 保留相同打点并仅跳过整棵菜单完全一致的重复安装。v25 四次空闲对照的同步菜单段为 5.979、7.702、8.052、7.732 ms，触发至根渲染入口为 23.47～23.76 ms，触发至显示为 48.416、50.315、58.526、50.218 ms。v26 三次可复算对照的对应菜单段为 0.166、0.120、0.053 ms，到根渲染 3.07～4.36 ms，到显示 32.245、30.532、30.572 ms。支持减少该处原生重建，但不能把全段时差都归给这个同步调用，也不把两版先导当成分位或隔离主机负载后的严格因果估计。
- v26 另两次（`pilot-v26-03`、`pilot-v26-04`）第一段驻留 op 23 首行可见高度 0，op 24 为 95 px，前者仍拒收，未换后帧。GPUI 统一估高会把已量过的行也标成未测；滚动条绘制或帧末设置提示后，`bounds_for_item` 读不到原边界，不等于已经证明用户看到白屏。v27 保留相同操作和严格首帧要求。
- 生产改动相对 v24：`60bd4da9` 比对 GPUI 当前应用菜单（包括命令负载、顺序、子菜单、勾选与可用性），macOS 主窗口激活时同步状态，忽略已知非主窗口迟到更新。多窗口切换和命令变化用状态与动作单元测试验证，不宣称手工多窗验收。`0ece4d3f` 仅当 ≤256 行且每行均有真实边界时省略统一估高；未量、部分未量、视口首行非零均走原路径，大列表不扫描。可见项每次布局仍由 GPUI 重新量，宽度及行集变化保留原失效机制，不保存历史行高、不改探针。
- 锁定 v27 `0ece4d3f253ca649221404bcf804dd827089938e`，arm64 Release SHA-256 `fc8c943f1c8a1cec24e5d779f15b3f697d2f03ddce42258a615a745f85443d12`，构建登记 `19ef1a578de36cc2ab1f4d55b6770952e3012de927c4d3cc4a4ec7a452fb0690`。仅沿用 v24 冻结的机器、显示、夹具、预算与计划规则；构建记录、样本、拒收及检查点完全隔离。
- v27 先导重放：工作区 39/39（Rust 1868 通过，4 忽略）、OpenSpec 严格 22/22、验收脚本自测 5/5。另有四个资源空闲和两个在途先导，输入首显分别 31.403～33.613、31.019～34.527 ms。独立长文先导 `long-doc-smoke` 各一轮：4 MiB / 加 1 字节 / 5 MiB 中文，输入首显 33.03 / 34.28 / 30.62 ms，后台封口 193.35 / 113.71 / 225.90 ms，主线程最长忙段 28.18 / 26.43 / 39.32 ms。中文三帧实际位移较长间隔 8.333 ms，约 120 fps；其它两格没有该动作。均非正式分位。
- **v27 仅两格定向复验完成**，不是 4.2 出口。冷启动公式、Mermaid 空闲交替各 20 次，40 个独立 PID 与原始轨迹；使用冻结规则逐格比对，8 项通过、2 项仅观察，未运行的在途差值、完整编辑、其它资源、行为及平台项不在结论内，也不得拼接 v24、先导或本定向结果作全量。每次发起前核对显示、供电、空闲和时间，原守卫每三次核对 CPU 和负载。第 39 次非 CPU 检查点，记录 1 分钟负载 52.02，保留有效样本，不猜测来源；第 40 次按守卫等至 4.19、CPU 空闲 96.47% 后启动。两次拒收均保留，重放同样拒收后才续采：首段已收 5 次后，校准跨度 2.403541 ms 超线；第二段累计 25 次后，帧 35 无唯一真实 Metal 显示区间。全部 42 次的 op 23 首行均为 95 px。

| 定向格 | 输入至首显 P50 / P95 / 最大 ms | 请求至结果首显 P95 / 最大 ms | 主线程最长忙段 ms | 应用峰值 MiB | worker 采样最大 MiB（仅观察） |
|---|---:|---:|---:|---:|---:|
| valid-formula/control/cold | 31.759 / 34.408 / 34.504 | 377.551 / 377.928 | 26.429 | 139.53 | 10.95 |
| valid-mermaid/control/cold | 32.302 / 33.492 / 33.574 | 378.633 / 385.055 | 36.179 | 142.02 | 15.23 |

复算时在对应原始候选树中运行，`D=logs/validation/m6-v05-performance-release-gate/task-4.2-menu`；把证据分支包含的 `m6_mac_capture.py`、`m6_resource_candidate.py`、`check_m6_mac_focus.py`、`replay_m6_menu_pilots.py` 放在其 `$D/adapter` 中（不覆盖候选源码），`PYTHONPATH="$D/adapter:scripts"`。三版菜单先导分别用 `python3 "$D/adapter/replay_m6_menu_pilots.py" --base "$D" --version N`（N = 25 / 26 / 27）。v27 长文按下文命令用 `$D/m6-fixtures/scenarios.json`、`$D/candidate-v27/build-identity.json`、`--scope long-doc-smoke --output-dir "$D/long-pilot" --replay`。两格回放用 `python3 "$D/adapter/check_m6_mac_focus.py" --base "$D"`，逐次验证原始记录并独立重算分布；第 3 段 `checkpoint.json` SHA-256 `28472d05ca9f30c6af964efec85e8c7f78366126769348663d3289d3922a09f5`，标准输出 SHA-256 `b92437d04f0f2c83e9722e066493bee25ac3fae66344b5d7dcbeb9ba6ec18756`。原始目录只读留存；新测须新建记录集并按实际拒收独立登记，不能挪用本轮拒收序列。

**4.2 v27 本机全新复采约定（启动前，2026-12-13）。** 另用 `task-4.2-v27`，锁定上列同一 v27 构建和原冻结预算，设备登记 SHA-256 为 `b4562fecc17d480315612195a6e39a4c3ab0850e90afbfa6911635ff748165b5`。先导、12 次切换/关闭及 6 次边界行为不进分位；另起 160 个资源和 366 个编辑独立进程，不复用定向复验。仅就新批次，在每一次启动前应用原先已读取的 1 分钟负载 <5；原 CPU 采样守卫（每三次及等待期间空闲至少 70%）、键鼠 60 秒、供电、显示和时间守卫不变。无负载时不增加探测；超线只延后启动，连续三次恢复再开。记录准入时间、是否等待及负载，不回溯淘汰已开始的试次、不改变任何有效证据要求、性能判定线或先前结论。

**v27 全量未进入正式采集。** M5 本机锁定二进制在 17 项引擎、15 项 IPC 和资源契约后进行独立生命周期对照。图片替换直接/快照与关闭直接三项成功；关闭快照两次均缺关闭后的空态记录，末帧仍为 visual，未再开窗。两次原文档磁盘和内存一致、退出 0，但均不算通过，不拿其它对照代替；目录为 `task-4.2-v27/life-multi-image-pressure-close-snapshot` 及同名 `-b`，目录摘要分别 `119e928919d602f63880d726ed4d26522e0d6ca1995e03030aafeaa3da6fd6cd`、`dbe3e7d828c034ad16c86c226690e1011aa663be38577819afe0d651f547a3c5`。末帧分别早于 done 文件写入 5.79、4.46 ms，未能据此判断界面关闭后的状态。原探针调用关闭后立即写 done，下一次 2 ms 定时推进即可退出，未等新一帧；不能把抢在退出前绘制的一次挑作成功。因此 v27 只有上述定向 40 次，独立全量 0/526。本轮按冻结最近秩预判既定超标的停止检查用旧 v24 样本重新定位原两格，未改变判定口径。

**4.2 v28 本机重启约定（2026-12-13）。** 不再用 v27 关闭命令后的探针退出时点推定空态。仅在生命周期单次对照中显式启用 `ALINE_M6_LIFECYCLE_CLOSE_FRAME=1`，真实调用关闭后记下帧号下界；仅真实渲染到无会话、标签数为零且模式为 none 的新一帧才可结束，最久等 1 秒，超时或会话回跳即失败，不强制绘制、不睡眠。复算时关联相同帧号、窗口、文档序号、版本、时序及原始内存与资源状态；这里的渲染帧不冒充 Metal 实际上屏。常规交互和性能探针不启用这道屏障，性能时延仍要求真实 Metal 显示链。

候选 `a6d4404d1e6ead54488a054512e26afffab1d16d`，Release SHA-256 `64a37c40f7d4c4ff2c3e958ebc8552e6510d518b7ce33c65b1b3e70475fc9e78`，构建登记 `0a8ddd72bb0041aa4db998874b360d3c29df852038b7855ae4463a20e1164ee1`，设备快照 `1efcf46a708a7098aacee377b3538800311c75acf525b213c1ce15453e32f774`。另存 `task-4.2-v28`，全程与 v24、v27、定向先导分离。沿用 v27 启动前约定（每次启动前键鼠空闲至少 60 秒、负载 <5，CPU 每三次或等待时检查）；原 191 项规则及证据线不变。有效样本写入检查点后，若最大值或固定 20 次最近秩的最乐观界限都已确定超标，停止新开窗；不删除有效记录，不在未足额格伪造分位。

**4.2 v28 本机资源复算（2026-12-13，不能代替完整验收）。** 新候选独立先导：关闭/切换 12、错误与边界 6、资源 8、编辑 7，回放 `behavior-result.json` SHA-256 `c08e140e6918fbb1b3c419cd1dc43a0ad939d1d9c67a3ea2766d518c079601ed`。另保留一次生命周期启动前中断和一次资源帧归属拒收。正式 160 次，8 格各 20 次，不借用先导或 v27。按 `check_m6_mac_gate.family_result(base, "asset28")` 从原始记录重算，再将 `list(resource_rows(summary["cells"]))` 只与冻结清单中对应的 40 条规则核对：36 项通过，4 项 worker 采样只观察、不推断真实峰值。局部复算 `resource-replay-1797173944447941000.json` SHA-256 `e3bd92325753eaaafc8bd82d703d55cba2395b113b6e23318b1ed24d0b1d16cf`。下列时延单位 ms，忙闲差为两格输入 P95 之差，不是逐次相减。

| 格 | 输入首显 P95 | 资源请求至显示 P95 | 主线程最长 | 应用峰值 MiB | 忙减闲 |
| --- | ---: | ---: | ---: | ---: | ---: |
| multi-image-pressure/early/cold | 33.399 | 110.255 | 16.484 | 429.3 | -0.909 |
| multi-image-pressure/settled/cold | 34.309 | 119.167 | 16.496 | 509.7 | — |
| multi-image-pressure/early/hot | 32.110 | 111.787 | 6.937 | 622.8 | -1.102 |
| multi-image-pressure/settled/hot | 33.212 | 119.953 | 13.744 | 703.4 | — |
| valid-formula/render/cold | 33.474 | 459.498 | 27.270 | 139.5 | 0.210 |
| valid-formula/control/cold | 33.264 | 377.345 | 26.827 | 139.7 | — |
| valid-mermaid/render/cold | 36.179 | 401.355 | 28.876 | 142.1 | 3.012 |
| valid-mermaid/control/cold | 33.167 | 384.519 | 35.083 | 142.4 | — |

7 次拒收均保留：空闲不足或无有效读数 3 次（含 1 次启动前）、显示越出操作取证边界 1 次、录制超时 1 次、时钟跨距 3.335 ms 1 次、撤销后跨版本帧复用 1 次。最后一种发生在计时动作结束后：图片引用未改，已采纳的请求 18 在相同窗口和文档的修订 1 帧 70、71 显示，后又在修订 2 帧 72 出现。不是修订 2 新采纳了请求 18；仍按原规则整次拒收。每次复采锁定拒收前检查点、尝试目录摘要和失败原因，复验原缺项或错误，不把未完成记录补写成通过。

**4.2 v28 编辑中途快照（2026-12-14 00:13，尚不能判定整批通过或失败）。** 保留资源 160、编辑 120（6 个行为对照、18 个性能格各 6–7 个有效进程）。编辑另有 3 次拒收：录制超时、退出前空闲检查未通过、启动前空闲检查未通过，各 1 次；原始证据和已接收顺序未变。00:11 恢复采集时只见内屏，缺少原右侧外屏（4096×2304、75 Hz，2048×1152 点，原点 1512,−112），故停止开窗。不得把不同拓扑的数据合并到原矩阵。

编辑局部复算 `edit-partial-1797178383654147000.json` SHA-256 `19b526d49855336ca9efdcaf94626a4d99f3b560ee76af01fe0bd0e62e1ef764`。由 `m6_mac_capture.recover` 对照原始记录、拒收指纹和分段检查点，取前 120 条，按计划格分组，再以 `m6_mac_stop.value` 从每次独立记录取值。151 项硬规则均未见单值越界。已测性能格输入首显最大 34.209 ms，主线程最长忙段 45.282 ms；5 MiB 中文后台异步封口最大 259.472 ms，与输入首显分开。尚差 246 个独立进程，不代填 P95、不混屏、不降低阈值，原身份和拓扑恢复后须继续核对全部数据。

历史基线每行共用同一条件：Apple M5、32 GiB、内置 926 GiB 卷、macOS 27.2.1 (26B131) arm64、简中、内屏 2× 120 Hz、内容区 960×640、Xcode/xctrace 27.2、v21 Release `18eb76a0`，二进制 SHA-256 `7019123c2e50220370b55c0ea485cbc8f9ae62da8f9fc9d56fd72d0a67ca9760`。仅使用下方 v21 的 366+160 个有效独立进程。具体夹具、SHA、锚点、模式、预热和顺序见 v21 计划与下方两张实测表。每个性能格 20 个进程，冷/热、正文/源码、操作序号、忙/闲分别算，不跨格合样；单次行为、预热、先导和 v19 不进分位。P50/P95 取升序第 10/19 个，max 取最大值；下方“实测”是同组中最不利的逐格统计量，比较用原始 ns/字节，不比较四舍五入值。

| 适用场景和边界 | 拟议统计量、比较符、限值 | v21 本机实测 |
|---|---|---|
| 32 / 128 KiB 日常，跨块提交处理阶段 | max 分别 **<10 / <50 ms** | 4.855 / 16.158 ms |
| 32、128 KiB 正文普通单键 / 恰好 4 MiB 源码单键，文本处理阶段 | max 分别 **<1 / <4 ms** | 0.010708 / 0.020541 ms |
| 打开触发至首个正确内容显示（不含进程启动），日常、Unicode、结构 / 1 MiB / 4 MiB、加 1 字节及 5 MiB 中文 | P95 ≤100 / 125 / 300 ms | 66.97 / 91.04 / 273.34 ms |
| 编辑触发至预期字形首显（含替换、旧查找失效场景） / 跨块至首显 / 每次查找至首显 | 各格 P95 ≤50 ms | 41.67 / 41.89 / 48.38 ms |
| 模式切换触发至目标模式正确内容首显 | P95 ≤75 ms | 67.34 ms |
| 已有实位移的三帧滚动，取每轮两次间隔中较长者、同轮有效帧率 | 间隔 P95 ≤17 ms，帧率 P50 ≥60 fps | 16.67 ms，约 120 fps；无位移的预期布局降级不适用 |
| 异步封口，从冻结起到发布（含排队、后台及回送），Unicode / 1 MiB 两模式 / 4 MiB、加 1 字节及 5 MiB | P95 ≤10 / 75 / 300 ms | 0.22 / 65.46 / **383.94 ms**；仅 5 MiB 中文超提案 |
| 资源在途与空闲，输入 IN 至字形首显 | 每格 P95 ≤50 ms；同夹具同温度在途 P95 减空闲 P95 ≤8,333,334 ns | 41.67 ms；最大差 −0.406 ms，差值不是配对分位或因果加速 |
| 输入提交后的新版本资源请求至预期结果首显，正文图 / 公式、Mermaid | P95 ≤150 / 500 ms，含等待、解码或渲染、采纳、显示 | 110.19 / 401.32 ms |
| 编辑及资源每格，从打开至末屏障，完整主循环扣除事件等待后的最长连续忙段 | max ≤50 ms | **4 MiB 59.34，5 MiB 72.60 ms**；其余均不超过提案 |
| 应用 wait4 全程峰值 RSS（含预热），日常、Unicode、结构、公式与图表 / 1 MiB / 正文图 / 4 MiB 及以上 | max ≤256 / 512 / 768 / 2048 MiB | 184.8 / 455.0 / 701.2 / 1738.9 MiB |
| 公式与图表独立 worker，0.5 ms 目标采样间隔，按进程观测最大 RSS | **仅观察** max ≤32 MiB，不能作真实峰值硬门槛 | 15.20 MiB；739 次子项读取不可用，不与应用 RSS 相加 |

**取舍。** 前两行沿用 PRD 原值和严格小于号；逐次取最大值是建议统计口径，不把 IN、替换或连续输入折算成单键。其余是面向本机的工程建议：输入及忙段先按 120 Hz 六个刷新周期，忙闲差按一个周期；短滚动以至少 60 fps 的体验目标约束；开文与异步工作按规模分档。长文封口保留 300 ms 目标，不因样本慢而上调；内存按整个进程的规模设档，不是输入大小上限。可量化预算以外，1 MiB 真实编辑滚动、旧结果拒绝、模式阈值与提示、降级不丢字节、窗口生命周期与任务回收仍按原契约逐次成立，任一真实产品失败不可剔除或以平均值抵消。触发至首显以同窗口、操作、版本的首个有效 Metal 实际显示为终点，计入排队和合成。沿用 1 ms 归属误差检查，不从时延中扣去该误差。

**诊断优先级。** 191 个数值比较中 3 项超过提案，不是 3 次验收失败。4 MiB、5 MiB 中文输入显示 P95 各为 33.37、33.03 ms；封口 P95 为 278.06、383.94 ms；含探针等待解析就绪的整个 commit 操作窗 P95 为 430.28、575.95 ms，三者不可混用。4 MiB 有 16/20 次、5 MiB 有 20/20 次最长忙段超 50 ms。将 trace 原点和操作事件对齐，这 36 段全部在版本发布**之后**开始，分别晚约 69–77、99–105 ms。4 MiB+1 对照为 0/20。三档 60 次封口中，独立后台执行都占该阶段时长的 99.95% 以上。建议分别检查发布后的刷新/解析采纳与后台封口成本；仅凭时序不归因到某函数。未证实物理键盘或 IME、持续滚动时延、无探针开销、真实 worker 峰值、同一时刻主子进程总内存或错误资源的性能分位数。错误、超限和关闭仅有行为对照。

**复算。** 先按下文 v21 两套回放命令核对原生追踪、各段检查点及 10 条拒收。锁定源码树内 R 为下文 task-3.2，另建 B 为 `logs/validation/m6-v05-performance-release-gate/task-4.1`。保留本变更脚本在另一工作树，用如下命令读取原证据。脚本固定构建、计划和终态摘要，核对长文事件文件与逐次诊断指纹；不替代原始回放，不接受其他候选。

```sh
# 从锁定 v21 工作树运行；budget_tree 是含本次脚本的工作树绝对路径
R=logs/validation/m6-v05-performance-release-gate/task-3.2
B="$budget_tree/logs/validation/m6-v05-performance-release-gate/task-4.1"
mkdir -p "$B"
PYTHONPATH="scripts:$budget_tree/scripts" python3 -m draft_m6_mac_budget --base "$R" > "$B/new-draft.json"
```

本地 `B/mac-m5-draft-1.json` SHA-256 `76a086f05d4e9e93409d64ab6078744290a4385c2377fd007b8ca2baf98bfa71`，含每个操作格的原始单位、统计、比较符与边界及 60 份长文时序。这是冻结前的原版输入。批准只改变本机预算的适用状态，不把历史基线直接标为独立复验。

**本机长文优化复验（2026-12-13，独立于预算审定）。** 用户选择保留「单个主线程连续忙段 max ≤50 ms、长文异步封口 P95 ≤300 ms」再优化。这里不调整上述提案数字，不勾选 4.1，不是 4.2 或 V1 结论。仅量化同一 Mac 的三格冷进程；未回归 v23 其它编辑和资源性能格，不把 v21 的其余 466 份已通过开发采样拼入新构建。

- 归因：对 v21 三格原 trace 第 1、10、20 轮另导出 CPU 栈。在 5 MiB 中文三次封口内，后台有 122–125 个非计划、非再验证的基线解析采样点；计划 107–109、验证 94–95 点。发布后的最长主线程段另有索引 25–27、旧数据析构 17–25、列表与视图 15–16 点。已核对应用进程、arm64 UUID、trace 摘要和原始记录；每端保留 1 ms 归属余量，采样点不是毫秒或精确函数耗时。
- 改动：仅 Source 普通键入封口在已提交快照、请求身份、投影、配置代次和解析预算一致时复用不可变解析。草稿或身份失配走原全量路径；计划、独立验证、发布资格和撤销语义不变。v22 将刷新索引放到同一后台请求，5 MiB 先导仍有打开 56.21 ms、提交后 50.32 ms 忙段，因此未开大批次。v23 也在读取任务中建索引；主线程验证投影、决定模式并构造 GPUI 列表，成功替换后立即使旧视图失效。每窗一个回收槽只负责析构旧不可变数据，槽忙就地释放，不排队。探针额外等回收完成才结束解析就绪屏障，未把工作挪出观察窗口。
- 锁定：`a6e84316f9ff1bcc3c47c14d8c61a9fdb20c112a`，Release 二进制 SHA-256 `b89657aa8387db5779e04d0af148dcb13528ad75d361be6ef31b77eb6f4416fb`，构建登记 `dec7a07dee1ad7d716cb626dc97a30bab9ddf372e7211275dc61a4ba9451042c`。与 v21 相同工具链、锁文件、夹具、操作及目标内屏；本次另接 4096×2304 75 Hz 外屏，未在外屏采集。不是同一拓扑的随机配对实验。另用原 v21 精确二进制在双屏条件各做一次，仍复现 4 MiB / 5 MiB 忙段 53.18 / 60.40 ms、5 MiB 封口 397.05 ms。v23 高负载及平静先导各三次，最慢忙段 49.66 / 34.23 ms，均保留，不作正式样本或用于替换慢值。
- 方法：从原 366 次计划按原顺序筛出三格各 20 个独立进程，不更改输入或预热；三格检验起点、终点、排序法同上。主线程指标取打开至末屏障的全段最大值，不只看键入。输入是到正确内容首次真实呈现，封口是冻结到发布，屏障是从 commit 触发至解析与回收就绪，不能相互替代。每段保存原始拒收，不承认其为产品成功，也不混算；不按成绩过滤样本。

| 夹具（冷） | 打开 P95 | 输入首显 P95 | 封口 P95 / 其中后台 P95 | 至就绪屏障 P95 | 最长忙段 max / 超 50 ms 次数 | 应用峰值 RSS max（MiB） |
|---|---:|---:|---:|---:|---:|---:|
| 4 MiB | 223.20 | 34.01 | 211.67 / 211.61 | 358.95 | 40.69 / 0 | 1231.84 |
| 4 MiB+1 | 174.74 | 33.12 | 136.00 / 135.96 | 232.58 | 35.12 / 0 | 774.34 |
| 5 MiB 中文 | 281.41 | 33.68 | 258.09 / 258.04 | 469.44 | **53.66 / 2** | 1444.45 |

时长单位 ms，各阶段独立排序，不相加。5 MiB 三帧滚动最长间隔 P95 8.33 ms。4 MiB 切模式 P95 49.99 ms。相对 v21，三格打开 P95 上升约 23、8、8 ms，前后拓扑和背景负载不同，不能归因为单项代码；4 MiB、5 MiB 输入显示 P95 均增加不到 0.7 ms。5 MiB 第 14、17 次的 51.08、53.66 ms 为真实超标，**不按系统负载排除**；33 和 35 个主线程采样点中分别有 17 和 21 个在 `apply_uniform_item_height`，同时出现滚动条绘制和延后调用两条栈。先复核同帧重复整表设置提示再复测。

独立有效 60 次，另有 4 MiB 第 10 次在应用退出、写入结束状态前桌面空闲条件失效；校验原始字节、进程身份、已有事件与检查点后原样保留，未作有效样本，空闲后补采。分段 28+32。原生采集与复核都在本机，工作区 39/39、Rust 1861 通过 4 忽略、OpenSpec 严格 22/22、采集脚本自测 18、Release 无窗口对照 17。以下在 v23 锁定源码树下只读回放，`old_tree` 指 v21 工作树，`proof_tree` 指含复核脚本的证据工作树。另按下文复核 v21 原始证据。

```sh
L=logs/validation/m6-v05-performance-release-gate/task-4.1-long-doc
for arm in pilot quiet; do
  python3 scripts/m6_edit_matrix.py --fixtures "$L/m6-fixtures/scenarios.json" --build "$L/candidate-v23/build-identity.json" --scope long-doc-smoke --output-dir "$L/v23-$arm" --replay
done
PYTHONPATH="scripts:$proof_tree/scripts" python3 -m continue_m6_long_doc --base "$L" --replay
PYTHONPATH="scripts:$proof_tree/scripts" python3 -m summarize_long_doc --baseline-tree "$old_tree" | shasum -a 256
```

两段终态 `v23-matrix-s02/checkpoint.json` SHA-256 `b19258eedea84bbc3a077a235b1bac636a53ffea1f08031e3f73a436077f4f06`。逐项复算 `v23-summary.json` SHA-256 `e9a83da9913123af758130b5cbfb746283ab37e16d9efc80f521e16348ead796`（含冻结、排队、后台、交付、发布、未归属段及各操作全部提案比较）。短对照位于旧源码树相邻独立 `task-4.1-long-doc-control/v21-control`；仅将 v23 调度器与汇总器副本放在该验证目录读取旧版原生路径，SHA 校验老构建和原矩阵投影；不改旧版代码、夹具或旧证据。

**v24 长文开发复验（2026-12-13，仍非 4.2）。** 在 v23 基础上只改阅读器：滚动条绘制和延后回调共用同一次行高提示；按 GPUI 列表的实际宽度判断，宽度变化、零宽再恢复、布局重置和折叠/展开后重建，不改探针时序、输入、预算及夹具。增加同宽与零宽、侧栏变化、行集变更的回归。候选 `75ef6b65ca86cb96320140d678a00c1e0cf2df42`，锁定 macOS arm64 Release SHA-256 `68ad1815905a18ee2d95da4d5563afcb6e191d740ba0a10cf4acd48c7e1db5b6`，构建登记 `9fa6522f47aae079ed29ae6a1d0d6b34428e9fcf7d706d6843f5c6b62b801311`。本机与 v23 同一双屏拓扑，测量仍在内屏。先导三次单列；正式开发复验只投影原计划的三格冷进程，共 60 次有效、无拒收。每组三次，组前确认桌面空闲 ≥60 秒、CPU 空闲 ≥70%、1 分钟负载 <5、供电与屏幕不变；超负载先等、不删除已跑样本。每次续采复算前缀，最终回放 60 份追踪并独立重排。

| 夹具（各 20） | 打开 P95 | 输入首显 P95 | 封口 P95 / 其中后台 P95 | 至就绪屏障 P95 | 最长忙段 max | 应用峰值 RSS max（MiB） |
|---|---:|---:|---:|---:|---:|---:|
| 4 MiB | 198.14 | 33.28 | 199.38 / 199.33 | 330.91 | 28.72 | 1242.89 |
| 4 MiB+1 | 164.43 | 33.53 | 121.91 / 121.86 | 196.20 | 32.40 | 750.03 |
| 5 MiB 中文 | 257.07 | 33.05 | 245.12 / 245.07 | 417.61 | 42.57 | 1391.53 |

时长单位 ms。三格 **0/60 忙段超 50 ms、封口各格 P95 ≤300 ms**，适用的 19 个提案比较均在范围内；4 MiB 单键处理 max 0.009875 ms。5 MiB 封口中冻结、排队、回送、发布各段 P95 0.00767、0.02888、0.01137、0.00375 ms，完整分布见下述 JSON。5 MiB 至就绪屏障仍为 417.61 ms，不能当成键入延迟，也不是 300 ms 封口的判据。

**保留的取舍。** 相对 v21，4 MiB+1 长忙段 max 从 28.37 增至 32.40 ms。4 MiB 切源码首显 P95 从 50.80 增至 58.57 ms（提案 ≤75 ms），触发到 Metal 提交中位 24.46→30.68 ms；抽查第 1、10、20 轮栈，重置行集后在绘制内补提示，与原来帧末处理的时序不同。5 MiB 启动滚动至首个有效位移显示 P95 从 30.60 增至 41.31 ms（独立观察，无新增门槛），其中 Metal 提交至显示中位 24.94→32.02 ms；连续三帧的两次间隔取较大者，P95 仍为 8.33 ms，帧率中位约 120 fps。这不是持续滚动或硬件输入验收。拓扑、背景负载与组间空闲控制不同，不将全部差异归因为代码。

**复算。** 工作区 39/39、Rust 1862 通过 4 忽略、严格 OpenSpec 22/22、采集自测 18、无头对照 17。先按上述流程核验 v21、v23。以下从 v24 锁定树执行，`v23_tree` 指原 v23 树，`proof_tree` 指含此脚本的证据树，`old_tree` 同上。重新测量用新目录，先跑 `long-doc-smoke`，再用 `long-doc --native-idle --max-launches 3 --seconds 480` 分组启动，后 19 组加 `--resume`，按上文在启动前检查状态。

```sh
L=logs/validation/m6-v05-performance-release-gate/task-4.1-long-doc
for arm in pilot matrix; do
  scope=long-doc; if [ "$arm" = pilot ]; then scope=long-doc-smoke; fi
  python3 scripts/m6_edit_matrix.py --fixtures "$L/m6-fixtures/scenarios.json" --build "$L/candidate-v24/build-identity.json" --scope "$scope" --output-dir "$L/v24-$arm" --replay
done
python3 scripts/m6_commit_cpu.py --long-doc --build "$L/candidate-v24/build-identity.json" --batch "$L/v24-matrix" --output-dir "$L/v24-matrix-cpu"
PYTHONPATH="scripts:$proof_tree/scripts" python3 -m summarize_list_reuse --v23-tree "$v23_tree" --v21-tree "$old_tree" | shasum -a 256
```

`v24-matrix/checkpoint.json` SHA-256 `8f8140df4c19156e64c80358f784adeffcc07908632a0e478b10f256b81bb9c5`；`v24-latencies.json` SHA-256 `d42ad661f6341dfc2d47370033ae0e0787bb241af0ba4eccd6fcbaa646f9fc63`。保留原提案历史，不混用多个构建，不以这 60 次代替冻结后整套独立采集。V-06 和其它 V 项不在本次验证范围。

**3.3 其余发布平台（2026-12-13，本轮按用户指示跳过，非通过）。** 以下是指示前完成的预检，保留用于今后正式 V1 取证；不新增非本机验证。 当前 macOS arm64 简中 2× 开发证据见下文。依 V-01 先 macOS，再 Windows/Linux；下面是设备清点、离线交叉检查和用例比对，**未在其他目标设备上运行 Aline**。各目标有效原生样本均为 0，未取得 P50/P95、帧间隔、主线程忙段、应用/子进程峰值或行为判定；不是零耗时、超预算、产品失败或无条件通过。未启动相应采集，无可纳入或拒收的原生试次，未冻结预算，也未改动 V-01 的候选范围。

| 目标 | 预检事实与阻塞 | 继续取证条件 |
|---|---|---|
| Intel Mac、macOS 低版本候选 14 | 本机 M5 对 x86_64 Darwin 交叉检查通过；另交叉链接得到 x86_64 单架构 Release，未运行。无 Intel 设备，未测低版本。构建登记和编辑/资源采集器限定 Apple Silicon | 接入可用原生桌面和 Metal System Trace 的 Intel Mac；补齐候选系统版本，分别登记实际版本。扩展构建、架构、设备和呈现身份检查并验证，不能用转译进程代替 |
| Windows 10 x64（22H2 候选） | 无设备；注册的 MSVC 目标只解析依赖树，未装该标准库。额外 GNU x64 交叉检查不能替代 MSVC | 原生 Windows 桌面、匹配的编译工具链、可关联窗口和实际显示的原生追踪，并接入下面的产品后端 |
| Linux x64/arm64（Ubuntu 24.04 LTS / Debian 12、X11 / Wayland 为候选） | x64 GNU 交叉检查通过，arm64 只解析依赖树，未装该标准库。另查到 Debian 13 x64 云环境：未见 rustc/cargo、DISPLAY、WAYLAND_DISPLAY 或 /dev/dri，xrandr --query 返回 1，无法连接显示 | 接入相应架构的代表性图形桌面和可观测实际呈现的合成器；记录发行版、会话与显示环境。无显示的容器不能代替 |

**Intel 单独预检。** 使用 `cargo build -p aline --target x86_64-apple-darwin --release --locked --offline -j 3`，`lipo -archs` 为 x86_64，SHA-256 `a7eb22e8efe0198287ea11db548f62d42765f7a6621aa47ad94ae46a5fc066c0`。这是交叉链接的开发工件，不是已登记的 V-05 原生候选；加载命令中的系统版本字段不证明最低系统支持。未运行转译桌面，也未复制到用户应用目录。

**设备之外的前置条件。** `app/src/main.rs` 的非 macOS 分支调用 `crates/aline-ui/src/lib.rs::run_application_internal`，后者明确返回 `app.platform_unavailable`；`crates/aline-ui/Cargo.toml` 仅在 macOS 接入原生后端，`crates/aline-source/src/fs.rs` 的多项文件原语在其他平台返回 `UnsupportedPlatform`。故即使拿到 Windows/Linux 设备也须先接入相应生产窗口和文件路径。现有 `scripts/build_m6_release.py`、`m6_edit_matrix.py`、`m6_resource_candidate.py` 与 Swift/Metal 取证链不可通过更改目标名直接复用。各平台须单独锁定二进制和工具链，先用可拒绝旧帧的最小对照验证操作、窗口、版本到真实呈现的唯一关联及计时误差、主线程等待与资源回收/内存观测，再重放各格；截图、提交时间与交叉编译均不能代替。仓库单个工作流 `.github/workflows/m0.yml` 指向自托管 macOS ARM64 工程检查；只读查询 `gh api repos/zsxink/Aline/actions/runners --jq .total_count` 当时返回 0，未触发远程任务。

**本地证据与复现。** 根目录 P = `logs/validation/m6-v05-performance-release-gate/task-3.3/`。基于 `6481b41b62b478cd0458e8d9e8629f278eb4c2d9`，与 v21 的 `18eb76a0` 相比只增改脚本与文档。Rust/Cargo 1.98.1，锁文件 SHA-256 `83d3579f42e023c8467fc1f3e55ed38391591b17b57a71ef3e8e862dbfbb4e24`。离线检查有警告，不是 Clippy 或完整工程门禁。设备/工具收据 `P/cloud-log.json`、`P/runners.json`、`P/intel-link.json`、`P/offline-02/summary.json`（各命令含参数、实际退出码与输出指纹）。离线汇总 SHA-256 `80d190564c202192068fb819964cae2c906122c7d987e02149bab62b2150811c`。以下在干净工作树使用已核对的隔离 CARGO_HOME，选择未用过的证据目录；默认不安装目标、不开窗口，离线预检只在已装标准库的额外目标上跑 `cargo check`。

```sh
p=logs/validation/m6-v05-performance-release-gate/task-3.3/new
python3 scripts/preflight_m6_platforms.py --output-dir "$p/offline" --check
python3 scripts/generate_m1_fixtures.py --output-dir "$p/fixtures-generated"
python3 scripts/generate_m6_v05_fixtures.py --m1-manifest "$p/fixtures-generated/expected.json" --output-dir "$p/m6-fixtures"
python3 scripts/plan_m6_platform_cases.py --fixtures "$p/m6-fixtures" --output-dir "$p/targets"
```

`P/plan-01`、`P/plan-02` 独立生成 `targets/cases.json` 字节一致（SHA-256 `7548a754a53a3b61bd90de48961c060d1aab9fc34e1de4623af37f947c8bdba6`）。与 v21 已采调度及参数比对：366 个编辑、160 个资源忙闲、6 个正常/错误结果对照，以及 12 个切换/关闭的操作和资源身份相符（`P/match-v21.json`）。三项反例（越界目录、试图覆盖原记录、图片字节变化）均拒绝。清单仅描述待跑场景，不包含发布结果，也不替代 worker 协议及库级边界对照。

**3.2 正式开发基线（macOS 单配置，2026-12-13）。** 下述为独立于先导与 v19 的 v21 锁定候选采集，构建、设备、窗口、操作和预期与后面的 v21 先导相同。证据根 R = `logs/validation/m6-v05-performance-release-gate/task-3.2/`。160 个有效独立进程，8 格各 20，nearest-rank。时间列为 ms，斜线前后为 P50/P95，忙段与 RSS 为格内最大值；无预算判定。“结果”起于**输入提交后的新版本资源请求**，含排队、防抖、渲染、采纳及呈现，不是首次打开或输入触发到预览。执行指真实首图解码、公式或图表 worker 调用本身。

| 条件 | 输入→显示 | 执行 | 请求→结果显示 | 最长忙段 | 应用峰值 B | 子进程采样最大 B |
|---|---:|---:|---:|---:|---:|---:|
| 图片冷 · 在途 | 24.907 / 30.681 | 68.250 / 69.225 | 102.113 / 103.130 | 9.865 | 447561728 | 进程内 |
| 图片冷 · 空闲 | 38.186 / 40.958 | 69.193 / 71.885 | 102.003 / 102.673 | 11.420 | 531644416 | 进程内 |
| 图片热 · 在途 | 24.596 / 30.194 | 68.362 / 69.268 | 101.632 / 110.195 | 7.588 | 650002432 | 进程内 |
| 图片热 · 空闲 | 33.168 / 39.342 | 68.886 / 70.113 | 101.738 / 103.191 | 8.336 | 735215616 | 进程内 |
| 公式冷 · 在途 | 34.752 / 38.064 | 50.550 / 60.279 | 384.492 / 400.723 | 32.587 | 144343040 | 11501568 |
| 公式冷 · 空闲 | 38.920 / 41.667 | 41.422 / 47.828 | 376.104 / 384.739 | 32.548 | 144441344 | 11517952 |
| Mermaid 冷 · 在途 | 34.190 / 39.785 | 58.362 / 62.212 | 386.428 / 401.324 | 37.563 | 146849792 | 15925248 |
| Mermaid 冷 · 空闲 | 33.516 / 40.191 | 43.228 / 50.184 | 375.660 / 385.138 | 36.914 | 146702336 | 15941632 |

40 次图片在途输入均落在首图解码区间，旧采纳任务全部丢弃。40 次公式/图表在途输入均检测到同一子进程跨越输入，旧结果全部拒收。80 个空闲对照均先有原结果呈现。160 次均独立核对新版本占位、资源结果呈现、输入字形、内存补丁和磁盘字节，末次采样无存活 worker。采样窗口内共 739 次子项读取不可用，不能保证实际峰值；不累计共享页。忙闲臂触发相位不同，不据小样本差值宣称加速。热态预热包括撤销，文档重开不保证像素缓存命中或预热产生的排队解码已完成；只认新文档的请求与结果。

原始证据 `R/v21-res-matrix` 和 `v21-res-s02` 至 `v21-res-s09`。8 次原始拒收保留，不计入上表，按同一夹具、条件和口径在新进程重测：
- 第 17 次，PID 41095，在末个计时动作后撤销，已采纳的同一张图被新版本帧重用；身份不符，整次留作诊断。第 31、60 次（41825、43539）Metal 的提交记录早于应用帧超过 1 ms 容差。
- 第 40 次（42344）应用成功退出且原文、补丁核对成功，xctrace 停在收尾且 60 秒无录制完成收据，并非产品超时。第 43 次（42625）第一个停留帧报告高度 0。
- 第 93 次（45058）旧 worker 末次可观测时刻距输入仅约 0.972 ms，未达 1 ms 余量。第 94、131 次（45271、46952）观测器时钟夹点跨度 2.467、1.396 ms，超过 1 ms。

复算方式：在 v21 锁定工作树把本变更的资源脚本、`continue_v21_assets.py`、`summarize_asset_v21.py` 放在忽略的 R 下。执行 `PYTHONPATH=scripts python3 <R>/continue_v21_assets.py --base <R> --replay` 重读各段原始记录、拒收与检查点，再用 `PYTHONPATH=scripts python3 <R>/summarize_asset_v21.py --base <R> --scope matrix` 单独核算服务时间、排队、提交、采纳和统计。末段 checkpoint SHA-256 `18737098cf4701431c7db285657463fa7b4b3aec38f80b1ce688644bdec0042f`，独立汇总 `R/asset-terminal.log` SHA-256 `9512605231ec9256de4be1cabf82165bdb62c1f5b8e6b87bfd8d355e97b621cd`。同锁定源码工作区 `R/workspace-v21/summary.json` 39 项退出码均为 0，Rust 1855 通过、0 失败、4 忽略；检查结束后外层 zsh 给只读 status 赋值失败，已单独复查全部收据。同版编辑复测见下。

**3.2 同一候选的编辑复测（2026-12-13）。** v21 的 366 个编辑进程与上述 160 个资源进程全部来自同一份 Release（下述 `18eb76a0`），不合用 v19。构建清单 SHA-256 `41a4cd2d6a617f4c9c2e2f0bc7a1c4cde8c041c84098ffa9f82f7db5c2054a5e`。两组 526 份有效原生追踪指纹互异，时窗不交叠，显示器、刷新率和视口一致。除下列原始拒收外，未按测量结果筛样。Apple M5，32 GiB，数据卷 926 GiB，系统 27.2.1 (26B131)，Xcode/xctrace 27.2 (27B52)。编辑第三段起始复算时抽查为交流供电，1/5/15 分钟平均负载 1.77/4.49/5.30（`R/v21-host-s03*.log`）。未隔离其他后台活动或清理系统文件缓存；生成夹具副本会预读。

编辑共 2,672 条操作；下表每行 20 个独立进程，各列 P50/P95（ms），末两列为最大值。沿用下文 3.1 场景和计时边界：冷/热均为新进程，热组在同进程完成预演并撤销。打开不含进程启动，输入列为触发至实际呈现，1 MiB 正文为连续输入及拒绝旧结果，Unicode 为替换。提交是跨块处理或异步封口至版本发布，不是按键时延。分号按操作顺序；滚动列为每进程两次间隔中的最长值，短块先正文后源码，其他结构压力样本正文命中布局限制、仅源码有位移。— 为不适用。

| 编辑条件 | 打开 | 输入呈现 | 提交处理 | 查找呈现 | 切换呈现 | 滚动最长间隔 | 忙段 max | RSS max（MiB） |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 32 KiB 冷 | 56.21/58.50 | 32.86/40.00 | 4.09/4.81 | 32.94/33.67；31.47/40.04 | 57.33/58.45；31.95/33.61 | — | 34.00 | 147.9 |
| 32 KiB 热 | 38.61/44.63 | 32.90/39.30 | 3.85/4.20 | 32.83/40.09；32.95/39.04 | 31.39/33.30；31.30/33.03 | — | 7.58 | 150.8 |
| 128 KiB 冷 | 50.07/65.09 | 31.32/41.67 | 13.14/14.29 | 31.65/34.07；32.09/33.36 | 47.95/57.71；31.33/33.19 | — | 28.37 | 182.9 |
| 128 KiB 热 | 37.27/40.69 | 31.62/40.48 | 11.69/12.51 | 31.29/33.31；32.11/39.34 | 31.49/33.59；31.29/33.70 | — | 12.65 | 184.8 |
| 1 MiB 正文 冷 | 76.12/91.04 | 31.46/33.39 | 41.05/42.26 | 41.61/48.38；35.09/46.41 | — | 8.33/16.67 | 18.48 | 352.0 |
| 1 MiB 正文 热 | 42.85/43.66 | 31.62/33.58 | 41.73/42.70 | 31.61/33.62；37.44/45.88 | — | 8.33/16.67 | 16.70 | 455.0 |
| 1 MiB 源码 冷 | 89.07/90.88 | 31.56/33.58 | 64.16/65.46 | 41.25/43.56；34.49/41.60 | 48.29/50.35 | 8.33/16.67 | 22.96 | 309.4 |
| 1 MiB 源码 热 | 49.33/49.99 | 31.08/33.28 | 61.12/62.29 | 39.33/46.83；37.36/45.67 | 31.27/33.60 | 8.33/16.67 | 9.09 | 400.6 |
| 5 MiB 中文 冷 | 263.40/273.34 | 31.28/33.03 | 380.56/383.94 | — | — | 8.33/8.33 | 72.60 | 1738.9 |
| 多短块 冷 | 65.47/66.97 | — | — | — | 56.66/67.34 | 8.33/16.67；8.33/16.67 | 35.29 | 174.0 |
| 单巨段 冷 | 56.31/58.20 | — | — | — | 57.77/59.57 | 8.33/16.67 | 34.41 | 143.6 |
| 长行 冷 | 56.44/58.12 | — | — | — | 58.34/65.82 | 8.33/16.67 | 36.44 | 145.1 |
| 巨表 冷 | 49.89/65.09 | — | — | — | 56.95/60.04 | 8.33/16.67 | 34.55 | 160.4 |
| 密集实体 冷 | 64.55/66.83 | — | — | — | 58.33/66.80 | 8.33/16.67 | 35.54 | 159.9 |
| 4 MiB 冷 | 199.42/200.48 | 31.17/33.37 | 269.70/278.06 | — | 48.07/50.80 | — | 59.34 | 1409.9 |
| 4 MiB+1 冷 | 156.96/166.78 | 31.04/33.53 | 165.13/168.96 | — | — | — | 28.37 | 848.6 |
| Unicode 冷 | 54.37/57.02 | 31.66/33.34 | 0.16/0.22 | 34.91/43.00；30.85/33.23 | 56.44/65.05；31.27/33.88 | — | 37.35 | 140.7 |
| Unicode 热 | 31.19/42.38 | 32.34/33.69 | 0.13/0.16 | 35.14/38.23；32.91/38.95 | 31.48/33.41；31.44/33.11 | — | 7.93 | 140.8 |

- 两种 1 MiB 模式均有真实编辑与滚动，正文旧结果拒收。短序列内最长帧间隔 16.667 ms，不代表持续帧率。另 6 个单次对照（1 MiB 设置阈值相等/加一、合法 PDF/ZIP 前缀、无效 UTF-8、预算拒绝）核对预期模式或原文保全，不报告分位数。4 MiB 等值默认正文、切源码后可输入，多一字节及 5 MiB 中文默认源码，有原因提示。
- 32/128 KiB 跨块处理最慢 4.855/16.158 ms（PRD 目标 <10/<50 ms），普通单键正文处理最慢 0.011 ms 以内（目标 <1 ms），4 MiB 源码单键最慢 0.021 ms 以内（目标 <4 ms）。5 MiB 中文输入呈现 P95 33.03 ms，但封口 P95 383.94 ms，最大主线程忙段 72.60 ms，峰值 RSS 1,738.9 MiB；后两项为各自最大值，不能把封口时长视为连续阻塞时长。
- `R/v21-edit-matrix`、`v21-edit-s02`、`v21-edit-s03` 分段累计有效 230/345/366。拒收两次，原始证据不移动、同条件另启新进程补采。PID 57430 的 5 MiB 中文冷第 13 轮正常退出且补丁与原文正确，录制工具收尾超时 60 s；PID 62137 的 4 MiB+1 冷第 19 轮，源码定位帧 7 的 Metal 提交早于应用帧 1.208625 ms，超 1 ms 容差。末段检查点只记录累计有效结果，不代表无拒收。另有同版无窗口对照 `R/v21-edit-engine/summary.json` 17/17，不计入原生分母。
- 仅本机原始记录齐全时，在上述 v21 工作树另放 `continue_v21_edits.py`、`summarize_edit_v21.py` 至 R。用 `PYTHONPATH=scripts python3 <R>/continue_v21_edits.py --base <R> --replay` 从原始应用事件、Instruments 包及显示链重算三段，再以 `PYTHONPATH=scripts python3 <R>/summarize_edit_v21.py --base <R>` 从逐次诊断重新排序，复核 536 组统计、终态和两套轨迹的独立性。编辑终段 checkpoint SHA-256 `6f4393d2ff00603a5fe1bd13c96f543a90a3af3ff1175ba919ca31d2714400bf`，`R/edit-terminal.log` SHA-256 `1a8d1f10df1bc421fa9ae9337e4044ad9e1893655e74b3cb9287bf38656246db`。重新采集请按下文 3.1 命令换新空目录及 v21 的夹具和构建清单；不能覆盖证据。
- 以上仅为该机的开发基线，不替代物理按键、IME、像素识别、无追踪时延、其他平台或预算冻结后的独立复验。V-05、V-06 整项均未通过。

**M6 3.2 · 历史先导，不计入上述正式开发基线。** 以下 R 为 `logs/validation/m6-v05-performance-release-gate/task-3.2/`。原版 v19 对图片解码在途不可判；v20（`26ef4bb772e1871ddfcd504282cf9390f83c6f06`，SHA-256 `15eaefcd3e51c009b0a9cf6ae40d39e94967a56eae9cb204e563610e7d3e6bfd`）观察到解码、真实子进程执行、采纳和舍弃，但元素构造不表示视口相交，故仅保留 14 个输入诊断和一次被拒收的有效分式早输（首个停留帧估算可见高度为零；未再启动原计划的下一条）。复算 `python3 scripts/m6_resource_candidate.py --replay-v20 <R>`。

v21 锁定 `18eb76a0d6c2644bec905ca53b45d2d0c49cc37e`，SHA-256 `7019123c2e50220370b55c0ea485cbc8f9ae62da8f9fc9d56fd72d0a67ca9760`，`R/candidate-v21/build-identity.json`。同 M5、macOS 27.2.1 arm64、简中、2×、120 Hz、内容视口 960×640。仅在隔离探针下，以裁剪后面积为正的子元素帧匹配 Metal 实际呈现。占位、结果和可见输入独立核对。图片替换原多图首图为固定种子 4096² RGB Paeth PNG，另两图不能代替首图。公式与图表复用原始短夹具。所有输入均在各自锚点后插入同一串 IN、提交后截取内存、撤销，独立核对版本 0→1→2、原文加 IN 及磁盘原件。停留不算滚动性能。以下每臂仅 1 个进程，前者在途、后者空闲，不计算分位或回归幅度。

| R/v21-smoke-a | PID | 输入→显示 ms | 新版本资源请求→结果显示 ms | 最长忙段 ms | 应用峰值 B | 采样最大子进程 B |
|---|---|---|---|---|---|---|
| 001 / 002 图片冷 | 37085 / 37145 | 24.879 / 38.728 | 101.865 / 101.015 | 8.919 / 9.007 | 447512576 / 531185664 | 进程内 |
| 003 / 004 图片热 | 37210 / 37287 | 22.514 / 33.891 | 102.309 / 102.428 | 6.477 / 7.740 | 649625600 / 667729920 | 进程内 |
| 005 / 006 公式冷 | 37344 / 37416 | 29.456 / 32.763 | 384.636 / 368.519 | 28.745 / 28.304 | 143736832 / 144015360 | 11452416 / 11485184 |
| 007 / 008 Mermaid 冷 | 37472 / 37538 | 33.340 / 31.966 | 384.549 / 376.090 | 32.783 / 31.356 | 146587648 / 146456576 | 15859712 / 15843328 |

- 热态指同一进程完整预热后重新打开，资源仍有实际解码，**不是**像素缓存命中、磁盘热态或预热任务已全部退出；后者可能与重开重叠。只计文档序号 2 新请求。应用峰值含预热；子进程采样请求间隔 0.5 ms，有未读项，非真实峰值。忙臂取渲染开始后发输入，仍须实际输入落在后台起止之内，并观察到同一子进程 PID 及启动时刻跨越触发点，两侧均留 1 ms 余量。旧结果必须取消或丢弃，不能用新预览反推旧任务正确。
- 同版 3.1 先导 `R/v21-edit-smoke` 2+5 个进程，3.2 先导 3+5 个进程，均从原始记录恢复及整组复核。采集用构建源码干净工作树；把本变更提供的 `m6_resource*.py` 放在忽略的 R 下，`PYTHONPATH=scripts python3 <R>/m6_resource_matrix.py --base <R> --scope smoke --name v21-smoke-a --replay`；编辑用 `python3 scripts/m6_edit_matrix.py --fixtures <R>/v21-edit-fixtures/m6-fixtures/scenarios.json --build <R>/candidate-v21/build-identity.json --scope smoke --output-dir <R>/v21-edit-smoke --replay`。新采必须更换批次名，用 `--native-idle --seconds <秒> --max-launches <次数>` 代替 `--replay`；原批次加 `--resume` 从原始数据复核后继续，拒收则停。选择 `matrix` 才进入开发基线；每个性能格至少 20 次。旧候选、先导、单次行为对照都不计入。预算冻结及发布后续独立复验尚未进行。

**M6 3.2 · 2026-12-13 · 历史 v19 第一组原生对照（不计入 v21）。** macOS arm64 简中 2×，1512×982 逻辑点、120 Hz、窗口 960×672；复用 3.1 的锁定 Release `e8d81d904d932f41518096c9d8775346f048f0e1`、二进制 SHA-256 `393fb48d8bcc508284ccd92c6ba184cba96a5baa7b0daebcf0df0ccff108acbb`。证据根下称 R：`logs/validation/m6-v05-performance-release-gate/task-3.2/`；`build/`、`fixtures/` 分别为 3.1 的 `isolated-release-v19/` 和 `fresh-fixtures/m6-fixtures/` 的独立副本。每个冷进程只测一次，未控系统缓存。两臂从相同基线在锚点后输入 ASCII IN、提交、撤销；校验视口可见字形、操作→同 PID Metal 首个实际呈现、revision 0→1→2、提交后独立内存补丁、原文与图片磁盘字节。停留用的 scroll-start 不作滚动样本。**下表是输入到显示，不是资源耗时。** 主线程最长忙段取打开到末屏障的完整循环扣除等待；进程峰值为 Darwin wait4，Worker 单列 libproc 采样最大值，不作并发总量。

| R 中的配对记录（前 / 后） | PID | 输入到显示 ms | 最长忙段 ms | 应用峰值 B | worker 观测最大值 B |
| --- | --- | --- | --- | --- | --- |
| metal-01 / 02，valid-formula | 29873 / 29971 | 33.485 / 41.125 | 30.372 / 30.673 | 143687680 / 143425536 | 11550720 / 11501568 |
| metal-03 / 04，valid-mermaid | 30039 / 30177 | 31.497 / 33.645 | 35.309 / 31.698 | 145620992 / 145719296 | 14221312 / 15646720 |
| metal-05 / 06，multi-image-at-pixel-limit | 30312 / 30407 | 31.523 / 33.191 | 8.824 / 8.740 | 479772672 / 479723520 | 进程内 |
| metal-busy-04-dense-formula-{active,control}，1000 项分式（worker 超预算拒绝，非成功预览） | 30817 / 30866 | 32.912 / 33.271 | 32.440 / 23.256 | 147996672 / 148324352 | 43171840 / 43843584 |
| metal-busy-04-heavy-mermaid-{active,control}，128 边 | 30929 / 31017 | 31.252 / 39.867 | 36.861 / 35.585 | 156827648 / 156876800 | 19202048 / 19759104 |

前三对为 early / settled，10ms 采样；公式/图表早输入仍在 300ms 防抖，不能证明正在渲染。后两对用 0.5ms 请求间隔，分别在输入触发两侧（留 1ms 裕量）观察到同一测试子进程 PID 30832、30945 与相同启动时间，对照臂前一 worker 已结束。采样含 4／19、9／13 次不可读子项，无法保证捕获真实峰值或退出码。busy-01、02 未捕到双侧同进程，busy-03 为行为对照。图片在同一进程，file-01～04 另行匹配测试文件读取偏移仍不足以证明输入时正在解码。以上每格 n=1，非分位、性能预算或发布判定。

`life-02-{dense-formula,heavy-mermaid,multi-image-at-pixel-limit}-{replace,close}` 6 例保存原文内存快照后替换或关闭，终态无文档；替换臂第二文档另验 IN 和独立内存字节。另有 `life-04-{dense-formula,heavy-mermaid}-{replace,close}` 4 例不预先撤销，未取原文内存；两例子进程在替换触发后仍可观察到约 5.47 / 3.49 ms，关闭臂仅知最后一帧为空且末次采样无子进程。仅此不能证明迟到结果从未被错误采纳。life-01 采样器启动过迟、life-03 第二文档漏快照、pilot-01 显示器归属失败及 smoke-01 诊断字段不符均不计入。

复算：`python3 scripts/m6_resource_baseline.py --base <R> --sample dense-formula --phase active --name metal-busy-04-dense-formula-active --replay`；按表替换样本、阶段和目录名。metal-01 首次汇总读错 Swift 字段，现从原始表复算，未补造原收据。`python3 scripts/m6_resource_lifecycle.py --base <R> --sample heavy-mermaid --phase replace --name life-02-heavy-mermaid-replace --capture-original --replay`；life-04 去掉 --capture-original。新采改用全新名及 --native-idle。仅限隔离空闲桌面。原候选无资源请求/采纳/舍弃和预览结果逐帧绑定，因此当时不能直接扩成 20 轮；补证见上方 v21。


按 V-01 顺序选择各发布平台代表设备，使用 Release 构建。准备 32/128 KiB、1/4 MiB 及巨型段落/表格、资源密集和错误输入夹具，分别记录冷/热缓存情况。

**2026-12-12 任务 3.1 诊断切片，非整项通过。** 32 KiB 日常编辑，Apple M5 / 32 GiB / macOS arm64 / 内建 2× 120 Hz，锁定 Release 提交 `7aa45dbb9206c2ea4ce212201f8802269beb6c4d`，二进制 SHA-256 `355adc905fd12b694925fd80ef14900693d9f98fd8b9e8f3b29373f24b3c2273`。两臂各一个独立进程。附加 Metal System Trace 后先记录无文档空窗对照；两次对照的 assignment 均称未呈现而 CA 有 surface，保留矛盾且不计入测量。冷指新进程首次开文档，不是冷启动或冷磁盘；热为同一进程完整预热并撤销后重开。宿主读写过夹具，OS 缓存不受控。进程创建至探针就绪另记为冷 783.348 / 热 317.560 ms，不是首屏。

| 温度 / PID | 打开 | 输入 | 块提交（引擎） | 正文查找 | 切源码 | 源码查找 | 切正文 | 最长主线程忙段 | 进程峰值 RSS（字节） |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 冷 / 80701 | 66.070 | 31.263 | 2.667 | 24.337 | 41.136 | 21.889 | 32.784 | 18.439 | 156516352 |
| 热 / 80848 | 40.497 | 33.181 | 1.592 | 29.680 | 31.835 | 24.857 | 24.860 | 5.057 | 155582464 |

计时单位 ms。除引擎提交外，操作从触发至本进程、窗口、文档、版本、模式、帧号对应的首个真实显示区间；不把自然重绘另计样本。忙段仅取操作窗内完整主线程循环扣除事件等待；Darwin wait4 峰值含预热。已核对字节补丁和命中数，尚非两视图定位证明。每格 n=1，不报 P50/P95。早期重叠或 assignment 矛盾的尝试全部保留，不跨构建合并。原始证据位于 `logs/validation/m6-v05-performance-release-gate/task-3.1`（以下记为 `$p`）。用对应版本执行 `python3 scripts/m6_daily_pair.py --fixtures "$p/fresh-fixtures/m6-fixtures/scenarios.json" --build "$p/isolated-release-v8/build-identity.json" --output-dir "$p/calibration-32-20261212-214229" --replay`。另有 `engine-v8/summary.json` 中 17 个无窗口行为对照，非法 UTF-8 保持原字节换用 .md 扩展名以实际进入解码，5 MiB 密集实体命中映射预算，两者均未改变活动文档身份、版本与源码；这不是原生显示样本。

**2026-12-12 任务 3.1 扩展试跑与同步探针误差（不纳入基线）。** 同一内屏、960×640 逻辑视口、120 Hz，锁定提交 `09ef052a11e5f4b3892b37d258fb4be03b4ec848`，Release SHA-256 `18a36d287292cddfd7f720a4318d3dfef985ab2d39561f0327c25bffc3ec16c4`。按该版本 `--scope smoke --native-idle --max-launches 7 --seconds 240`，达到预留时限后不再启动，5 次启动均可从原始证据重算；4 MiB 加一与短块压力未启动。仅冷文档单次诊断，启动、缓存、预热、校准及峰值口径同上，不与单对结果、修正后的采集器或正式矩阵合并。

| 输入 / PID | 本轮行为 | 提交处理 / 最长主线程忙段（ms） |
|---|---|---:|
| 128 KiB / 88788 | 输入呈现 34.593 ms，两模式均命中 2913 个，首命中和选区均为字节 3..10 | 9.074 / 17.917 |
| Unicode / 88883 | 字节 124..130 替换为「新文」，两模式命中和选区均为 135..148 | 0.062 / 24.166 |
| 1 MiB 正文 / 88929 | 旧快照查找结果拒绝后继续输入；三页呈现间隔为 8.333、16.666 ms | 39.709 / 39.773 |
| 1 MiB 源码 / 88996 | 两端位置、命中与补丁验证；两次呈现间隔均约 8.333 ms | 43.818 / 43.872 |
| 4 MiB / 89107 | 默认正文，切源码输入呈现 24.866 ms；进程峰值 1,684,258,816 字节 | 265.256 / 265.310 |

最后一格提交与最长忙段名义重叠 265.198 ms。按 TOC 时钟两端各剔除 1 ms 后，主线程 263 个运行采样中 252 个包含输入准备，11 个无栈；231 个含 Markdown 解析，其中规划 78、校验 79、其它 74。采样点不是独占 CPU 毫秒。旧探针调用同步 `commit_open_block`，使 `commit_typing_group` 在主线程执行 `NativeInputJob::run`。这不是关闭块，后续刷新解析另有 73 个后台样点，主线程仍负责采纳及列表准备。生产原生输入封口原本使用后台任务，因此不能由此推断产品输入卡顿 265 ms。旧版各格的提交、主线程忙段和相关时序只留作诊断；字节补丁、视图、选区、拒绝与端点证据仍按实际覆盖保留，不将旧版计入新版性能样本。

在上述提交用 `python3 scripts/m6_edit_matrix.py --scope smoke --fixtures "$p/fresh-fixtures/m6-fixtures/scenarios.json" --build "$p/isolated-release-v9/build-identity.json" --output-dir "$p/native-smoke-v9" --replay`。在新版用 `python3 scripts/m6_commit_cpu.py --build "$p/isolated-release-v9/build-identity.json" --batch "$p/native-smoke-v9" --output-dir "$p/cpu-v9-replayed"` 从已导出 time-profile 复算；需要从原始追踪导出时另指定空目录并加 `--export`。无窗口 17 个行为对照结果见 `$p/engine-v9/summary.json`。

**异步封口采集修正。** 新计划先测恰好 4 MiB、+1 及短块，再测两种 1 MiB、日常与中文。只共享生产原生封口的冻结、后台执行和回送任务槽、受检发布与刷新，不伪造下一次按键或真实 IME。端到端封口为冻结前至主线程发布后，不含后续刷新；单独记录冻结、调度、后台引擎、回送、发布和未归属开销，不能拿后台服务时间或动作总耗时替代 UI 停顿。迟到、重复、非独立后台线程、阶段重叠或证据缺失均拒绝。新版原始测量和全部性能格未完成。

**2026-12-12 同步探针误差复核与后续重绘竞争（仅诊断）。** 锁定提交 `c987698538c53230e09a7088dac2cc8ac0817c59`，Release SHA-256 `271b489272403a39c909dc912a5e4d54b2972e9f25cdb4950875cf0d341ee388`，同一设备，冷文档。原始采集 `$p/native-smoke-v10` 的 4 MiB（PID 94453）从原记录重算一致：默认正文 192.978 ms、切源码 48.705 ms、输入呈现 22.972 ms；封口共 269.344 ms，后台引擎 269.308 ms；最长主线程忙段 49.648 ms，与封口名义重叠为零。用 `python3 scripts/m6_commit_cpu.py --build "$p/isolated-release-v10/build-identity.json" --batch "$p/native-smoke-v10" --output-dir "$p/cpu-v10"` 复算已导出采样。内侧各扣 1 ms 后，封口内的 256 个输入准备栈（含 235 个解析栈）均在后台；另有 7 个主线程样点。结果仅说明探针不再把后台工作算到主线程，不能推断产品性能提升。

第二次启动 4 MiB + 1（PID 94506）默认源码并有原因、输入补丁和版本符合，但输入第 7 帧于 31.634 ms 呈现后又发生同操作重绘。动作结束于 92.249 ms，原屏障止于 135.574 ms；第 8、9 帧于 139.966、156.632 ms 才上屏。整次拒绝，停止后续短块采集；旧记录不可改判。新版在同操作的自然重绘后作废旧显示回调，从事件循环重新申请完整六次刷新机会；不改动作起止、超时、候选归属及显示区间校验，不增加样本。持续重绘无法满足屏障时仍按原时限失败。

**2026-12-12 重绘屏障复核（仍非基线）。** 独立锁定提交 `7fba6908788119150d914660e830981673d4abf2`，Release SHA-256 `78dd7692fe4570d878ede2faeb239ee8171261b6c3306a57f8967305ee4292f0`，同机内屏 120 Hz、2×、960×640。按该提交的 `--scope smoke` 先跑三格，再从原始记录复算并续跑四格；用 `python3 scripts/m6_edit_matrix.py --scope smoke --fixtures "$p/fresh-fixtures/m6-fixtures/scenarios.json" --build "$p/isolated-release-v11/build-identity.json" --output-dir "$p/native-smoke-v11" --replay` 复核 7/7。每格单次冷文档，表中时间 ms，峰值为该 PID 的 wait4 字节数，不报分位数。

| 条件 / PID | 行为和呈现 | 最长主线程忙段 | 峰值 |
|---|---|---:|---:|
| 4 MiB / 99823 | 默认正文，切源码后输入 24.454，封口 252.310（后台引擎 252.279） | 50.231 | 1690189824 |
| 4 MiB + 1 / 99869 | 默认源码并记录原因，输入 24.577；重绘 8、9 在 116.242、124.575 呈现，实际截止 155.129 | 31.687 | 1087291392 |
| 短块 / 99921 | 两种模式均抵达首尾，各三页的两段间隔均约 8.333 | 31.025 | 185008128 |
| 1 MiB 正文 / 128 | 旧快照查找拒绝，继续输入，呈现 25.782；首尾命中与选区一致 | 18.750 | 365215744 |
| 1 MiB 源码 / 170 | 输入 24.046，首尾命中与选区一致 | 22.113 | 356909056 |
| 128 KiB / 221 | 输入 31.718，两视图查找和切换 | 19.287 | 188612608 |
| Unicode / 260 | 替换 34.018，两视图查找和切换 | 19.632 | 148815872 |

以上是探针对照，不把提示键等同于提示逐字可见，不把探针显式提交、直接查找等同于用户逐键输入、跨块切入及后台查找全链路。

**2026-12-12 拒绝、阈值和热态诊断。** 提交 `f18accbe48eabbc3ddba32946148bf11cb93374b`、锁定 SHA-256 `10154b72cdcdd076e1269022e22608e7e8ff1375d7a181805114edec4a3483c4`。同机内屏、120 Hz、2×、960×640，冷/热按空窗口校准后有无同文档预热区分。以该提交执行 `python3 scripts/m6_edit_matrix.py --scope "$scope" --fixtures "$p/fresh-fixtures/m6-fixtures/scenarios.json" --build "$p/isolated-release-v12/build-identity.json" --output-dir "$p/native-${scope}-v12" --replay`。诊断各格单次，不合并不同构建、不同温度或正式采样。

- `boundary` 5/5。非法 UTF-8（PID 3843，偏移 16、错误长 1）、5 MiB 密集实体（3885，映射预算耗尽）均读到确切失败类型，对应解码/内部错误提示键，保留原文档 ID、工作版本、磁盘与内存字节，拒绝后画面分别在 37.887 / 79.642 ms 呈现。独立配置阈值 1 MiB 的相等/加一（3923/3967）分别为正文、源码且反馈原因。5 MiB 中文（4006）默认源码，输入呈现 32.862 ms、异步封口 326.145 ms、主线程最长忙段 73.757 ms、进程峰值 1,872,904,192 字节。
- `temperatures` 6/6。32 KiB 冷/热（4124/4191）打开 64.382/42.911 ms，输入 39.405/30.129 ms。128 KiB 热（4263）、1 MiB 热正文/源码（4318/4361）、Unicode 热（4411）分别验证输入 40.051、拒绝旧结果后继续输入 34.382、输入 33.444、替换 30.891 ms。
- `structure` 第一格（4059）因 Visual 三次翻页均无位移拒绝，后续五格未启动。128 KiB 巨段超过现行单项映射预算，不能把静止受限提示视为正常滚动。Source 的编辑行经 `wrap_input_row` 提前返回，旧只读计数亦会漏记，不能据此判断空屏；旧证据保留为失败。新版仍在两种模式各发三次翻页、到末尾和回开头；仅巨段、单长行的正文另验唯一提示行、真实字节预算分支、可见交集、零位移、无可滚区域以及逐帧实际呈现，不给提示计算滚动帧率。所有正常滚动仍要求持续前进、到达首尾、可见行与独立呈现证据；不减少性能格数或轮数。

**2026-12-12 结构受限路径校正。** `2336afe185a879c0d9d2775b0b627538cc3d41a6`、锁定 SHA-256 `b776c5fe36c08e25c3f4475c6017039d7b6145db6b02f716763dcd30981350fb`。同机冷态诊断 `$p/native-structure-v13` 的巨段（PID 5487）和单长行（5534）实际命中正文 131072 > 65536 字节提示，唯一提示行交集 168 px，源码前三次位移 552/1064/1576 px，到达第 32 行再返回，源码呈现间隔分别为 8.333/8.333 和 8.333/16.666 ms；均不为受限正文计算帧率。第三项巨表（5570）只记录了静止行，缺少具体提示分支，故拒绝并停止。旧记录不得追认。

`m6_large_visual_items_keep_their_native_limit_and_source_rows` 使 128 KiB 固定夹具逐个经过真实解析、阅读索引和预算预检。巨表有两列，超过单元格上限，表格被整体截断不保留部分行，绘制窗口还需 115007 > 65536 字节。密集实体为 29958 > 4096 个节点。四个受限正文各自要求匹配具体原因、实际非空提示分支、提示行与视口相交及独立呈现，并验证保留源码、持续滚动及返回，不能仅凭无位移或通用错误判定。源码首尾投影均非空，巨表为 2677 行，其余为 32 个分片。这些是受限行为诊断，不代表 Visual 已完整呈现巨量内容，不会代替滚动验收。

**2026-12-12 全场景单次诊断。** 提交 `1167037fcf34036f219af818ead8a25a962792f9`，锁定 Release SHA-256 `944ccc79fef662e5a20698dd792b062f8e87922334032eeb1e7caf72c18e7cd8`。同机、内屏 120 Hz、2×、960×640。用上一复算命令分别指定该版本与 `native-smoke-v14`、`native-boundary-v14`、`native-structure-v14b`、`native-temperatures-v14`，独立核对 7+5+6+6 个条件、136 项操作。另保留 `native-structure-v14` 的失败对照：PID 6625 缺空窗校准首帧标识，不计入有效记录。各格仅一次，不能计算基线，且旧版显式封口和同步搜索不能证明跨块定位与生产后台查找。

**编辑路径区别。** 32/128 KiB 日常样本在第 12 字节键入后，走视觉定位切到第 3 字节所在标题，要求原草稿提交一次、目标块已打开且选区落在目标，独立计提交和显示；其他显式封口仍单列后台分段。查找由原生面板提交，面板代次、查询键、快照和工作线程结果均须匹配；记录排队、后台搜索、回传采纳及包含导航的总时长。使用生产定位后第一项命中、实际选区与夹具必须一致，提交锚点从面板接受导航后起算，不能使用较早的面板帧。本文不将面板字段设置等同于系统键盘或 IME 路径。

**2026-12-12 原生交互复核。** 提交 `ac5ceb00573fc78660ae215e09016f36e47a47cb`，锁定 Release SHA-256 `367185e06d32c47cef874734c112dc0d81b77785a7d03e767d8fb3310a765daa`，同屏条件下 `temperatures` 共 6/6 格独立复算成功（`native-temperatures-v15`）。32 KiB 冷、热与 128 KiB 热跨块定位处理为 3.763、3.410、9.683 ms，从触发到显示分别 23.133、31.209、33.527 ms。上述三格和长文正文、源码、Unicode 热态共 12 次查找完成后台链、首项选区和实际显示，处理 2.935–8.732 ms，显示 24.001–48.103 ms；未混合计算分位数。

**设置更改对照。** `--scope threshold` 仅跑两格行为诊断。隔离 HOME 初始只有关闭自动保存，经偏好设置阈值字段提交 1 MiB，验证代次发布与文件持久化、原文档身份及正文模式不变。正常关闭后在同窗请求打开同一路径，要求全新文档序号、相等时为正文，超过一字节时为源码且有原因提示。首开是冷文档，重开不当作另一冷样本，二者均不进性能分位数。

**2026-12-12 原生设置复核。** 首次隔离试验 `native-threshold-v16` 已成功写入，但关闭最后一页后没有重新申请标签，返回 `ClosedWindow`。该记录作失败保留。使用生产打开路径的 `prepare_open_target` 后，提交 `23d53e642a320a66ae64af593c93b06eccb92ead`、锁定 Release SHA-256 `04e366b2b30785a054e042184ae3a42c04b4a3631053fa8d237648a42d590081` 在 `native-threshold-v16b` 复算 2/2：两者最初以正文打开，原生设置保存前后当前文档不变，核对独立配置文件，关闭后同窗以新文档序号分别打开正文/源码，超出时有反馈键。

**可见内容复核。** 只用同一次实际呈现帧的应用几何记录：列表项须与视口相交，原因文案来自真实通知子项，逐字与固定中文预期核对，并要求预绘制矩形未裁切。查找还须从当前预绘制行投影回读固定 ASCII 词、字节范围及首尾字形位置。关联到 Metal 显示，不从后续重绘补证；这是应用实际布局与系统显示的联合观测，不是屏幕像素识别或系统输入事件采集。

**2026-12-12 可见性复核。** 首轮 `native-temperatures-v17` 中列表顶部估算在初帧为零，不可据此确认实际绘制，未通过。改按预绘制项与实际裁切和列表视口的交集绑定帧号。提交 `18b72da4223ef4ba33be8139b36ca8f1db327202`、锁定 Release SHA-256 `bd3895e3d77eb7b0cced169f56ded16169c86e9f84578ef35c508616491a8cba` 分别以 `temperatures` 首格、`threshold` 两格、`boundary` 前两格与 `structure` 首格复算，共六个独立进程。32 KiB 首帧实际可见行 698×85，标题两视图均从投影回读 Section，超阈值重开、解码拒绝和内部拒绝逐字核对，巨段受限行 698×168。仍只是单次对照。

输入呈现另需当前输入行的文档身份、工作版本、请求和预绘制几何。回读光标之前的固定补丁，双向核对源码字节端点及输入区起止坐标。1 MiB 场景从末尾命中后先真实返回顶部，再执行首段输入，避免以屏外内存变化代替屏内反馈。

**2026-12-12 源码输入对照。** `6c94b06feb8c62fe9ad58c38c98751f648279384`（Release `a08fabc79059ea0837ebedf4e1e0db15ceca3c54ce7a801a585b8f1a296acb02`）在 32 KiB 正文输入回读了预期补丁，但 `native-smoke-v18` 4 MiB 源码第 9 帧虽为正确版本和模式，却没有输入行，只有后面的第 10 帧才显示补丁。原结果拒绝，不用后帧顶替。新版把源码输入前的定位独立计时并要求输入行真实可用；对输入走原生草稿结算和行重绑，封口后的全文解析仍须完成。首个实际显示帧缺少补丁仍拒绝。

**任务 3.1 离线与分批复算入口**：`python3 scripts/m6_edit_matrix_self_test.py` 只检查合成反例和固定计划，另跑 `python3 scripts/m6_daily_pair_self_test.py` 回归单对采集。夹具根按 M1/M6 生成器命令创建，`$fixtures` 指向其中的 `m6-fixtures/scenarios.json`，`$build` 为同一干净源码经 `scripts/build_m6_release.py` 登记的锁定构建身份。以下输出均须在 `logs/validation` 下用独立目录。

- `python3 scripts/m6_edit_matrix_engine.py --fixtures "$fixtures" --build "$build" --output-dir "$p/engine"`：使用本机同一 Release 目录的唯一 Rust 库做无窗口行为对照，不把它当应用二进制或原生样本。可复查 17 种输入、源码补丁/撤销与拒绝时原文档保持；无窗口不能确认实际提示、可见内容和显示时刻。
- `python3 scripts/m6_edit_matrix.py --fixtures "$fixtures" --scope matrix --output-dir "$p/plan"`：只列计划，分 19 个实际流程、24 个温度组合。18 个性能组合各 20 次独立新进程，另有 6 个配置/前缀/拒绝行为对照各一次，计划共 366 次。未纳入性能分母的探针内预热与撤销必须成功。两个拒绝输入须保持原生活动文档，设置更改须关闭再开；视口内容及提示须在对应帧独立核对。无效样本不计入分母，不能自动通过。
- 四个单轮诊断子集互斥，合计覆盖首轮 24 格，均不能当作正式矩阵的首轮样本。`--scope boundary` 按序核对非法 UTF-8、密集实体超预算、配置阈值两侧及中文 5 MiB；`--scope structure` 为其余四类结构与两种合法文件前缀；`--scope temperatures` 为 32 KiB 冷开及五种热态；其余在 `smoke`。拒绝对照单独打开已知 32 KiB 基准文档，未预热错误输入；读取失败类型、窗口反馈键、文档实例/工作版本、磁盘及活动文档字节、前后帧的窗口/文档/模式与实际呈现均须一致。通用内部错误不能单独作为映射超限证据。拒绝情形保持原文档，不用成功打开的耗时口径。
- 仅在获准的空闲 macOS 桌面，`python3 scripts/m6_edit_matrix.py --fixtures "$fixtures" --build "$build" --scope smoke --native-idle --max-launches 7 --seconds 240 --output-dir "$p/smoke"` 串行试跑默认阈值相等/加一、结构短块、1 MiB 两模式、128 KiB 与 Unicode；与完整 `--scope matrix` 使用独立目录和授权。两模式输入都先产生草稿再提交，旧任务为持有旧快照的真实查找在首次输入后执行并拒绝；滚动为连续三次 0.8 视口翻页，逐个锚点记录回调位置及属于该锚点区间的首个 Metal 呈现，不使用绘制回调计算帧率。最长主线程忙段与 RSS 是每次进程/工作负载的窗口指标，不伪称逐帧独立样本。
- 每一进程留存原始记录、运行身份及检查点；`--replay` 代替 `--native-idle --max-launches 7 --seconds 240` 离线从原始记录复算，`--resume` 仅附加到新获批准的原生分批命令。拒绝、中断、环境改变或身份不一致会阻止续采，须保留原目录并先复核。按操作序号、温度、模式、样本和同一构建/屏幕分格，nearest-rank 满 20 次才报 P50/P95；不跨构建/试跑累积。

**2026-12-12 至 13 日，任务 3.1 macOS 编辑基线（非发布复验）。** 锁定提交 `e8d81d904d932f41518096c9d8775346f048f0e1`，Release SHA-256 `393fb48d8bcc508284ccd92c6ba184cba96a5baa7b0daebcf0df0ccff108acbb`，构建清单 `$p/isolated-release-v19/build-identity.json`。Apple M5，32 GiB，内置存储约 1 TB，macOS 27.2.1（26B131）arm64，简中，内屏 3024×1964、2×、120 Hz，单窗口内容区 960×640。使用 Xcode 与 xctrace 27.2（27B52），采集时校验前台 PID、屏幕、锁屏和空闲；交流供电与系统负载只作抽查（采集后 1/5/15 分钟平均负载 1.93/3.05/4.26），未锁频、清缓存或隔离系统后台活动。宿主复制夹具会预读。冷为新进程无同文档预热，热为新进程内完整预演并撤销后重放；均先用空窗口校准，另记进程启动到探针就绪。打开不含进程启动，不能解读为冷磁盘或应用启动时间。

原生尝试 369 次，纳入 366 个独立进程、2672 条操作。18 个性能格各 20 次；6 个行为格各 1 次不报分位。未把试跑、预热、同一轮的操作、多个帧或相同内容的不同场景算作更多独立样本。每对数字为 **P50/P95**（nearest-rank 第 10/19 个），除注明外单位 ms，— 表示不适用。打开、输入、查找和切换是触发至包含预期内容的首个实际呈现；其中 Unicode 是替换、1 MiB 正文是连续两次输入与旧结果失效（均非单键）；文本处理单列服务时间。32/128 KiB 提交为切至标题的跨块处理，其余为异步封口至版本发布，均**不是**输入至显示。日常和 Unicode 两次查找按正文、源码顺序，两次切换按去源码、回正文；1 MiB 两次查找为末尾、编辑后首部。最长忙段取操作窗内完整运行循环扣除事件等待；RSS 为 Darwin wait4 进程高水位（含预热，不含独立资源 worker）。表中后二列报样本最大值，分位和逐步明细见检查点。

| 场景 | 打开 | 输入呈现 | 文本处理 (µs) | 提交处理 | 查找呈现（按序） | 切换呈现（按序） | 最长主线程忙段 max | 峰值 RSS max (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 32 KiB 冷 | 57.12/58.52 | 33.18/39.95 | 4.29/5.33 | 3.99/4.49 | 32.89/38.37；31.48/39.29 | 56.45/58.23；31.65/33.56 | 33.97 | 148.0 |
| 32 KiB 热 | 42.06/43.81 | 32.78/39.38 | 2.46/3.21 | 3.92/4.49 | 32.61/33.95；31.92/33.86 | 30.97/33.48；31.55/33.46 | 7.02 | 150.6 |
| 128 KiB 冷 | 64.70/66.98 | 31.67/42.36 | 4.54/5.75 | 12.84/13.65 | 31.98/33.55；31.68/33.22 | 48.08/49.86；31.37/33.94 | 25.64 | 178.5 |
| 128 KiB 热 | 38.62/39.82 | 33.35/41.63 | 2.17/5.88 | 11.86/12.10 | 31.38/33.47；32.74/39.43 | 31.24/33.13；31.06/33.30 | 12.38 | 184.5 |
| 1 MiB 正文 冷 | 82.84/91.53 | 31.31/33.53 | 274.71/371.67 | 41.33/42.37 | 40.93/46.47；34.45/43.27 | — | 20.23 | 353.3 |
| 1 MiB 正文 热 | 42.93/43.56 | 31.45/33.47 | 267.04/281.58 | 41.96/42.85 | 31.40/33.63；36.63/46.11 | — | 15.83 | 455.2 |
| 1 MiB 源码 冷 | 89.41/91.28 | 32.38/33.63 | 24.25/37.08 | 64.59/67.14 | 41.14/47.92；35.21/41.36 | 48.27/50.99 | 24.2 | 328.8 |
| 1 MiB 源码 热 | 49.06/50.21 | 31.45/33.90 | 6.33/9.54 | 60.78/62.88 | 39.47/46.98；37.54/38.51 | 31.23/33.55 | 8.87 | 410.0 |
| 5 MiB 中文 冷 | 263.11/272.77 | 31.18/33.93 | 9.71/15.96 | 350.74/365.05 | — | — | 66.09 | 1738.6 |
| 多短块 冷 | 65.10/67.43 | — | — | — | — | 56.47/65.73 | 34.8 | 173.1 |
| 单巨段 冷 | 55.20/57.63 | — | — | — | — | 56.38/58.15 | 33.47 | 143.6 |
| 长行 冷 | 56.38/58.13 | — | — | — | — | 56.62/66.62 | 35.11 | 144.5 |
| 巨表 冷 | 50.18/65.58 | — | — | — | — | 56.64/58.58 | 34.58 | 160.4 |
| 密集实体 冷 | 64.92/66.61 | — | — | — | — | 58.24/66.48 | 35.76 | 162.2 |
| 4 MiB 冷 | 198.51/200.15 | 31.42/32.97 | 11.67/21.21 | 265.86/268.81 | — | 47.92/50.62 | 63.18 | 1410.1 |
| 4 MiB + 1 冷 | 156.72/164.88 | 31.31/32.96 | 11.33/14.54 | 163.62/166.58 | — | — | 27.73 | 848.7 |
| Unicode 冷 | 55.23/57.25 | 31.32/33.88 | 1.75/2.33 | 0.15/0.19 | 34.24/42.22；31.89/33.52 | 56.35/65.15；31.36/33.50 | 36.01 | 140.8 |
| Unicode 热 | 30.81/37.92 | 31.75/33.47 | 2.21/2.83 | 0.13/0.16 | 34.75/37.87；32.76/39.37 | 31.43/33.32；31.58/33.71 | 8.21 | 140.8 |

| 场景 / 视图 | 间隔 1 | 间隔 2 | 逐轮最长 P50/P95/max | 有效帧率 P50/P95 |
| --- | ---: | ---: | ---: | ---: |
| 1 MiB 正文 冷 / V | 8.33/16.67 | 8.33/8.33 | 8.33/16.67/16.67 | 120.0/120.0 |
| 1 MiB 正文 热 / V | 8.33/16.67 | 8.33/16.67 | 8.33/16.67/16.67 | 120.0/120.0 |
| 1 MiB 源码 冷 / S | 8.33/16.67 | 8.33/8.33 | 8.33/16.67/16.67 | 120.0/120.0 |
| 1 MiB 源码 热 / S | 16.67/16.67 | 8.33/8.33 | 16.67/16.67/16.67 | 80.0/120.0 |
| 5 MiB 中文 冷 / S | 8.33/8.33 | 8.33/8.33 | 8.33/8.33/8.33 | 120.0/120.0 |
| 多短块 冷 / V | 8.33/16.67 | 8.33/8.33 | 8.33/16.67/16.67 | 120.0/120.0 |
| 多短块 冷 / S | 8.33/8.33 | 8.33/8.33 | 8.33/8.33/16.67 | 120.0/120.0 |
| 单巨段 冷 / S | 8.33/16.67 | 8.33/16.67 | 8.33/16.67/16.67 | 120.0/120.0 |
| 长行 冷 / S | 8.33/8.33 | 8.33/8.33 | 8.33/8.33/16.67 | 120.0/120.0 |
| 巨表 冷 / S | 8.33/16.67 | 8.33/16.67 | 8.33/16.67/16.67 | 120.0/120.0 |
| 密集实体 冷 / S | 8.33/16.67 | 8.33/8.33 | 8.33/16.67/16.67 | 120.0/120.0 |

滚动表按连续三次 0.8 视口翻页，V 为正文、S 为源码；帧率只表示该短序列实际显示变化，不代表持续压测。单巨段、长行、巨表和密集实体正文出现预期布局限制，核对具体提示、未损源码、切源码后滚动与首尾定位；正文没有位移，故不报正文帧率。1 MiB 正文和源码均可实际滚动及编辑，正文持有旧快照的查找在输入后被拒绝；两模式核对提交后的查找、补丁、撤销及磁盘文件未变。恰好 4 MiB 默认正文，手动切源码后输入可见；多一字节及 5 MiB 中文默认源码并显示原因。两个原生设置对照把阈值改为 1 MiB，当前页未变，关页再开验证等于/加一分别为正文/源码。其余四个行为对照为合法 PDF/ZIP 前缀文本、非法 UTF-8 和映射预算拒绝；拒绝时保留活动文档和版本。

对照现有 PRD 的处理时间目标，32/128 KiB 跨块处理最慢分别为 4.764/13.670 ms（目标 <10/<50 ms），两档普通正文单次文本处理最慢 0.016 ms 以内（目标 <1 ms），恰好 4 MiB 源码输入处理最慢 0.026 ms 以内（目标 <4 ms），但异步封口 P95 为 268.81 ms。它不是键入首帧耗时或同等长度的主线程阻塞。最长忙段 66.09 ms 和峰值 RSS 1,738.6 MiB 来自两次不同的 5 MiB 中文试验。保留原始慢样本；发布门槛与统计口径尚未审定。样本只说明该装置和探针路径，不能替代系统键盘、IME、像素识别、无追踪实际产品时延或持续帧率。V-05 整项仍未通过；资源在途、其它平台、预算审定及独立复验另做。

- 重采：按上节生成夹具并构建，`python3 scripts/m6_edit_matrix.py --fixtures "$fixtures" --build "$build" --scope matrix --native-idle --max-launches 366 --seconds 10800 --output-dir "$p/new-matrix"`。用新空目录，不可复用原始试次。
- 本轮按计划连续分段，`$p/native-matrix-v19` 及 `-s02`、`-s03`、`-s04`；前三段累计有效 30、53、102 次后分别停止：PID 12621 提交早于渲染超过 1 ms 时钟容差，13608 桌面干扰未导出，16514 后续帧超出操作边界。拒收各自留原处，复核后以独立新进程按同条件补录，未改变计时边界。分段检查点记录该段拒收和累计有效数，末段 `checkpoint.json` SHA-256 `890ce6ae0ed93d08da60cd1738b869a26944dbd128d835c3b9a5eb0eb138cf63`，不是全部尝试清单。
- 仅本地证据齐备时，`python3 scripts/replay_m6_edit_baseline.py` 只读复核原始 Instruments 包指纹、导出轨迹、应用与显示关联（时钟容差 1 ms）、各次行为、独立性、拒收和全部检查点；完整逐格统计见终态 `cells`，包括提交与查找分段、呈现、帧间隔、最长忙段和 RSS。另由 `diagnostic.json` 独立排序回算 536 组统计，见 `$p/source-v19/per-cell.tsv`、`independent.json`。同构建无窗口对照 `$p/engine-v19/summary.json`，工作区 `$p/isolated-workspace-v19/summary.json`（39 项，Rust 测试 1,854 通过、4 忽略）。

**2026-12-10 设备与取证范围登记（登记时尚未采集本轮基线）：** 按 V-01 先 macOS、后 Windows/Linux 的顺序登记。当前开发取证沿用决定 §24 的中文人工验证口径和决定 §45 的 macOS arm64、简体中文、已测 backing scale 2 范围；这项范围决定不改变 PRD §9 的正式 V1 三平台同发要求，也不使任何平台性能格自动通过。

| 发布平台 | 代表设备与本轮实际观察 | 系统/显示候选及缺口 |
|---|---|---|
| macOS | 当前开发主机为 Apple M5、arm64、32 GiB 内存；macOS 27.2.1（26B131）。内建 Liquid Retina XDR 显示器为 3024×1964 像素；同时连接的外接显示器为 4096×2304 像素、逻辑 2048×1152、75 Hz。当前 M6 开发取证范围为简体中文与已测 backing scale 2。 | macOS 14 是 V-01 既有的最低系统候选，尚未冻结或在该系统取证。Intel Mac 未接入。此处为早期设备登记；3.1 实测使用单一内屏，不外推到其它设备。 |
| Windows | 本轮没有接入 Windows 代表设备。 | V-01 登记的 Windows 10 22H2 x86_64 为候选，最终最低 build、ARM64 是否纳入及显示/缩放环境待定。Windows 10 与其它目标环境均无本轮 V-05 运行证据。 |
| Linux | 本轮没有接入 Linux 设备或虚拟机。 | V-01 登记的 Ubuntu 24.04 LTS、Debian 12，x86_64/aarch64 与 X11/Wayland 均为待验证候选，最终发行版及最低版本待定。没有本轮 V-05 运行证据。 |

Intel Mac、Windows 10、Linux、其它系统版本及不同缩放均保留在发布矩阵缺口中。V-05 已在当前 macOS 设备取得 3.1 编辑开发基线；发布候选与其它平台仍须按 V-01 顺序补齐，缺失格保持未测。

**2026-12-10 M6 待采场景冻结。** 在同一新证据根依次运行 `python3 scripts/generate_m1_fixtures.py --output-dir <evidence>/fixtures-generated` 和 `python3 scripts/generate_m6_v05_fixtures.py --m1-manifest <evidence>/fixtures-generated/expected.json --output-dir <evidence>/m6-fixtures`。`m6-fixtures/scenarios.json` 登记 19 个场景及 40 个文件条目，包含证据根相对路径、字节数、SHA-256、冷/热条件、操作和预期。两次独立生成的清单与逐文件字节一致，已核对哈希、大小、UTF-8、边界值、锚点和别名。复用 M1 实测 32/128 KiB、4 MiB 和 5 MiB 中文长文。5 MiB 密集实体用于映射预算压力，同哈希别名只计一次。夹具涵盖普通多块 1 MiB、默认及自定义阈值等于/超过一字节、中文组合符和 emoji 编辑、结构压力、多图、损坏 PNG、图片像素边界、有效及错误公式/Mermaid、非法 UTF-8 与 V-06 有效 `%PDF`/`PK` 前缀。资源在途与空闲从各自的原始副本开始，重复同一编辑。原生行为和性能仍待采集。运行记录位于 `logs/validation/m6-v05-performance-release-gate/fixtures-t003nuwr/verification.json`。

**2026-12-10 M6 证据记录校验。** `python3 scripts/check_m6_v05_records.py --plan <evidence>/plan.json --records <evidence>/records.jsonl --output-dir <evidence>/summary` 回读构建命令、锁及二进制、源码清单、夹具、启动回执和各操作的原始证据指纹，并按计划格重算 P50/P95。`python3 scripts/check_m6_v05_records_self_test.py` 的 16 项 CLI 正反例通过，包含错误指纹、时钟乱序、缺样、缺指标、重复采样、替代指标和路径逃逸。校验覆盖已登记的格和记录关系。原生轨迹所记帧与实际操作的因果关联、业务预期和发布预算仍需对应验证。

**2026-12-10 M6 macOS Release 构建通过，原生取证受阻。** 在 Apple M5、macOS 27.2.1 arm64、Xcode 27.2、Rust 1.98.1 下执行 `cargo build -p aline --release --locked --message-format=json`，退出码 0。构建前后源码清单一致，应用二进制为 arm64，SHA-256 为 `37d6fb819c73505ae2cd11fda4ecd4153771c0146b33ecaeaeec7e85c4401d2c`，通过 2.1 构建身份回读。显示探针检测到屏幕已锁定、显示器休眠，实窗样本为 0，首屏、输入、切换、滚动呈现、主线程忙碌、排队及应用/worker RSS 仍待采集。既有 M1 探针提供首屏 Metal 显示链，切换和滚动只记录 draw 提交，编辑与渲染 worker 指标仍需 M6 采集。构建和环境记录在 `logs/validation/m6-v05-native/run-puaz3vd8/`。

**2026-12-10 M6 解锁后实窗补证。** 同一 Release 的 32 KiB 冷打开取得一条 Metal 显示链样本。首屏约 73.828 ms，外部时钟起点不确定度 1 ms；打开至最后探针阶段的最长主线程忙碌段 15.357 ms；应用进程生命周期峰值 RSS 146,898,944 B。打开后台与主线程采纳排队分别为 47,250 ns、41,125 ns。同一二进制另经生产窗口完成可视化输入、切换源码再切回、滚动和保存关闭。版本从 0 到 1，只有一个撤销步，源码、存储和磁盘均匹配只插入一个 `X` 的独立预期。首屏与行为记录分别位于 `logs/validation/m6-v05-native/run-g1rs7vc6/` 与 `logs/validation/m6-v05-native/run-oquaxmjn/`。本次 Metal commit 晚于 draw 回调 2.909 ms。旧探针尚无法给输入、切换和滚动的真实帧绑定操作及版本，worker 峰值也待测。单样本不用于计算预算或发布分位数。

**2026-12-10 M6 macOS 帧采集适配。** `scripts/m6_window_frames.swift` 为指定 PID 的唯一合成夹具窗口读取 WindowServer 帧时间 `SCStreamFrameInfo.displayTime` 并转换到 `CLOCK_UPTIME_RAW`。8 Hz 诊断取得 101 个完整帧及 16 张抽样图，抽查确认输入 `X`、模式变化和滚动位移发生在各自的驱动调用窗口。该轮主动降采样并在回调中编码图片，首帧时延、扫描输出、滚动帧率及静默丢帧未取证。原始记录在 `logs/validation/m6-v05-native/run-2rpbodzs/`。

**2026-12-10 M6 原生模式切换关联。** `scripts/m6_mode_switch_trace.py capture --build <evidence>/build-identity.json --fixture <evidence>/sample.md --xy <窗口内X> <窗口内Y>` 限定锁定 Release 与测试窗口，记录直接投递、WindowServer 内容帧与 Metal 原始表。`match` 依人工核对的切换前后内容指纹、UTC/uptime 校准区间及唯一的 Metal 帧/CA 请求归属作匹配。旧真实 Metal 原始表可离线重算已知帧，空候选、歧义及漂移反例已核对。实窗运行启动了 Metal 与窗口帧采集，系统拒绝该驱动的 `CGEvent` 投递权限，尚无有效的原生操作匹配。现有 CUA 只提供调用包络。证据在 `logs/validation/m6-v05-native/run-c3i3k8ag/`。

**2026-12-10 M6 应用和渲染子进程驻留内存。** `scripts/m6_process_rss.swift` 用 `libproc` 同钟采样 PID、启动身份和驻留字节。采样器约 10 ms 请求周期，记录实际起止。用同一 Release 从正常入口打开隔离的 128 条边 Mermaid 文档，在约 3 秒窗口观察应用 248 个样本、同二进制 renderer 子进程 26 个样本及退出。应用和 renderer 的观察峰值分别为 153,845,760 B、18,513,920 B，原文件 SHA-256 一致。运行证据在 `logs/validation/m6-v05-native/run-413qkdyw/`。校验器从计划预先指定的 RSS 原始样本重算峰值并报告实际采样间隔，新增三项 CLI 自测通过。短于采样间隔的峰值或进程可能遗漏，此轮不用于确定进程生命周期高水位或冻结发布预算。

**2026-12-10 M6 事件权限复核。** 用户在本机「隐私与安全 → 设备控制和数据访问」开启 ChatGPT 后，`CGPreflightPostEventAccess()`、`CGPreflightListenEventAccess()` 和 `CGPreflightScreenCaptureAccess()` 均返回 `true`。前台唯一测试窗口通过 `CGEvent.postToPid` 记录到定向移动与点击的单调时刻。窗口内容仍处于可视化模式，按预期结果校验拒绝该次切换，未形成原生呈现时延。附属采集指示器相关的拒绝与定向尝试分别保留在 `logs/validation/m6-v05-native/run-wstr1qua/`、`run-a9fw6u9u/` 和 `run-a8bua9jr/`。

**2026-12-10 M6 单窗事件与呈现关联复核。** `m6_mode_switch_trace.py capture --via-cua` 复用正常窗口操作，同次启用仅绑定测试 Aline PID 的只读事件监听、WindowServer 内容帧及 Metal System Trace。目标监听收到 2 组鼠标按下/松开与 50 条滚轮事件。646 个完整窗口帧中，内容抽查确认进入源码模式并发生滚动。注入事件附带的原始时间戳落在本轮启动之前，诊断改用监听回调到达时刻。该时刻之前的投递链未纳入。点击和滚轮到选定窗口内容帧约 149.510 ms 和 32.773 ms。两者的时钟校准区间内均无唯一 Metal 扫描候选，匹配器均以非零状态退出。此轮只确认操作、同窗及 WindowServer 内容的关联。输入到真实呈现、切换与滚动的 Metal 帧归属、滚动帧间隔及编辑队列边界仍未获证。原始数据、候选与复算见 `logs/validation/m6-v05-native/run-48nzy594/`。2.2 保持未完，当前未执行其他平台或发布矩阵。

**2026-12-11 M6 限定窗口的显示器流诊断。** `m6_mode_switch_trace.py capture --via-cua --display-backed` 将显示器流限定为目标 PID 的唯一合成夹具窗口，并裁到该窗口在内置 120 Hz 显示器上的 960×672 点区域。同一 Release 的一次短试运行实际切到源码并滚动。系统报告 375 条完整帧，其中 139 条通过基本像素与时间检查，236 条因像素或显示时间不符合校验而拒绝。结束检查还发现窗口遮挡。切换与滚动的严格校准区间内均有零个 Metal 扫描候选，采集与匹配都退出 1。该轮数据仅用于诊断，见 `logs/validation/m6-v05-native/run-txe6ran3/readback.json`。既有公开窗口回调提供布局/提交边界，未暴露内容帧到 Metal drawable 的身份。若接入后端同帧取点，须按本 change design §2 单独审查 GPUI 来源或接口变更，再做针对性复验。

**2026-12-12 M6 macOS 诊断帧闭环（当前 macOS arm64 分项，不构成性能基线）。** 在 Apple M5、macOS 27.2.1、简体中文、2× backing scale、单测试窗口执行 `cargo build -p aline --release --locked`，commit `e104a23a90c31d1b47e3c9ab0807f0f70ba087be`，二进制 SHA-256 `65b8fcb6232fc665d56efe64b9346a160d367cd8617d9a6a8df2048da320e973`，构建身份回读通过，证据在 `logs/validation/m6-macos-drawable-presentation/task-4.3/run-20261212-003859/`。同一 Release 通过 CUA 驱动重放首屏、可视化→源码切换与滚动：切换前首屏内容为 `79711e93aaa7aacd25e7e38b605aeecb67a560e59a7ddc525cda91ad18e2c850`，切换后为 `c606e04d4cfe9093a7103a093923119478b278505e968a1989a26e660686e03d`，唯一归属 `presentation.tsv` frame 6（source，document_seq 1）；滚动前为 `84c8f1f117b0ce87be1f3205c7910a2b4018271c1df375daf6d39e5140b5dfda`，滚动后为 `4e12e3179c2b0a1d5af1862a4ae10dbcbc574357d8c4b819a08985e7276a9855`，唯一归属 frame 8（visual，document_seq 1）。两条 `m6_mode_switch_trace.py match` 均退出 0 且 `evidence_linked=true`：`aline-frame-6`、`aline-frame-8` 在 Metal submission 中唯一出现，assignment、Core Animation 请求与 displayed-surfaces-interval 时序闭合；摘要同时记录 UTC/uptime 误差区间与 1 ms TOC 不确定度。证据为 `task-4.3/run-20261212-010550/alignment-switch-source.json` 与 `task-4.3/run-20261212-010828/alignment-scroll.json`。本条目只证明当前 macOS arm64 单窗口的诊断呈现链，不证明首屏时延、帧率、P50/P95、内存或三平台发布性能；Windows、Linux、Intel Mac 及其它系统版本/缩放仍未测。

产物：打开、输入、块提交、查找、模式切换、滚动、图片/图表处理的 P50/P95、最长主线程停顿和内存报告。引擎处理与端到端输入到呈现分别计时；先有实际基准，再固化尚缺的打开耗时、帧率及内存门槛。PRD 的处理预算仍是目标，不是实测成绩。

由 [Splat 静态源码研究 §5](./splat-study.md#5-解析局部更新性能与异常输入)补充的实验问题（**未执行**）：紧凑映射、块复用、批量/分批派生刷新是否在保持同一来源关系的前提下降低实际成本。沿用上述规模，另加“许多短块/单个巨块”、密集实体/转义/emoji、远处引用定义变化、光标块与相邻相同块样本。分别计快照/坐标转换、解析、映射构建、布局、主线程应用、等待排队及最终呈现，记录分配和峰值内存；对优化分支与全量/未压缩路径做差分并记录优化命中率。正确性通过条件是块/源范围/映射精确性/保护/导航一致、复用后重新定位、占位与完成态同一投影文字和来源不变，且没有旧结果覆盖输入；性能结论按实际端到端报告评估，不复制 Splat 的 300/120 块或 16ms 参数，不把分批循环预算冒充巨块最长停顿保证。此实验不预先启用局部 Markdown 解析，不更改 PRD 性能门禁。

**2026-11-02 M1 样本生成器：** `scripts/generate_m1_fixtures.py --output-dir <evidence>/fixtures-generated` 以固定 seed 生成 32/128 KiB、1/4/5 MiB 五个尺寸样本，并为许多短块、单巨段、长行、巨表、密集实体各生成 128 KiB 复杂度样本；清单记录精确字节数、SHA-256 和首尾 32 字节锚点。本轮在两个独立输出目录重复运行，10 个文件字节和清单相同。大文件仅留在 `logs/validation/`。这只是可复跑输入准备，不是解析/布局/滚动性能测量；V-05 仍未执行。

**2026-11-05 报告字段（方法采纳，未执行）：**每次 V-05 运行至少记录环境与版本、源码 commit/锁定构建、样本 SHA-256、方法/操作序列、冷热缓存、计时起止、P50/P95、最大停顿、峰值内存、原始日志入口、复现命令及明确不测量项。引擎处理、组提交与端到端呈现分开计时；摘要数字须可追溯到机器可读原始输出。字段模板不冻结任何毫秒/内存门槛，门槛仍按本项实测与 PRD 目标冻结。

**2026-11-08 采集链复核（未完成性能测量）：** 汇总器与收集器补充交叉矩阵、运行身份、计时边界、逐样本指标和实际源码字节的失败关闭检查；探针尚未提供该收集契约、RSS、可信主线程停顿及冷热控制。已有单次 Release 探针烟测不是 20 次矩阵。`first_present` 记录 draw 提交后的 effect，不是屏幕扫描；事件循环间隔含调度抖动，不是精确主线程停顿。真实矩阵、P50/P95 与 V-05 判定仍缺证据。

**2026-11-06 M1 只读虚拟化分项（部分，未执行性能测量）：** `aline-ui` 已实现变高块/逻辑行双视图虚拟化、256 项高度缓存与布局键失效、1,000,000 行上限、64 KiB 单项映射窗口、>4 MiB 默认 Source；无头 `cargo test -p aline-ui --lib` 100 passed/1 ignored（命中 9、布局 15、内容 19、字体 5、阅读渲染 11；含 2026-11-06 复核与独立审查修复回归），1 MiB debug 首尾滚动见任务 5.1。**未执行：** Release 构建、20 次冷/热采样、P50/P95、最长主线程停顿、峰值内存、虚拟实例统计与真实滚动/切换序列（会话锁定阻塞）。**测量入口：** `scripts/run_m1_readonly.py` 已提供 performance/window-baseline/readonly-bytes 三套件与自测；performance 对错误、缺指标、取消、旧运行和不足 20 样本的记录一律非零，合成正例只验证入口逻辑，不是本轮成绩。本分项不构成 V-05 通过或 AC-16 判定。

**2026-11-06 M1 真实窗口滚动/切换补记（仍非性能测量）：** macOS arm64 debug 窗口（960×672）完成 1 MiB 夹具首尾/翻页/轨道滚动、第 24,407 行附近 Visual→Source→Visual 锚点恢复（source=597995）、900/600/900/960 换宽（`max_offset=1198024px` 保持、高度缓存重建、锚点恢复），以及 >4 MiB 默认 Source 分项：5,345,600 字节中文夹具默认 Source 并显示 `reading.large_source`，切 Visual 后提示清除、切回 Source 仍清除；恰好 4,194,304 字节夹具默认 Visual 且无提示。三个 131,072 字节复杂度夹具（长行/巨表/单个巨段）在 Visual 均显示布局预算提示，Source 均完整可读。原 5 MiB dense-entities 夹具因绘制字符数超过 `ParseBudget::m0().max_mapping_points()` 返回 `Mapping(BudgetExceeded)`，真实窗口以 `open_error.internal` 拒绝并保留旧文档；该行为是解析硬预算，不是视图降级，提示归入内部错误而非预算错误。证据 `logs/validation/m1-single-window-readonly/2026-11-06-continue-06/view-switch/`。**仍未执行：** Release 构建、20 次冷/热采样、P50/P95、最长主线程停顿、峰值内存、显示缩放变化与授权字体下的真实字体重排。本补记不构成 V-05/V-06 通过。

时点：M1 建基准，M6 冻结且通过全部发布门禁。对应第 7.2 节、AC-16。

**2026-11-09 M1 Release 部分性能矩阵（未通过 V-05）：** macOS arm64 的 9 类尺寸/复杂度 × 冷/热 ×20 次，共 360 个原生进程均成功采集，形成 126 个分段统计组。每个进程有 PID/起止/原始输出 SHA/事前 fixture SHA/构建工件/完整源码清单收据；墙钟只关联运行时间线，duration 与真实 Instant 起止 offset 同钟精确核对，固定量化反例及 10,000 次实际时钟不变量通过独立复审。冷条件仅为新进程且无同文档预热，启动空窗已触及字形/管线；未清 OS 文件缓存，事前哈希也已读文件。热条件为同进程完整预热后重开，不能称为磁盘热/冷隔离实验。

缓存身份补核：W1 新鲜归档门禁发现 `sys-locale@0.3.2` 旧缓存 raw `.crate` 为本地重打包（含 AppleDouble/Cargo 标记，raw SHA 不同），不能把该 raw 文件当官方归档。后续对 499 个 registry 包共 26,450 个官方归档普通文件与实际 metadata 指向的解包源码逐一核对，缺失/变化/额外源码均为 0（只排除 Cargo 标记）；sys-locale 的 15 个官方文件也完全等价。证据在同轮 `w1/runtime/source-audit/`，原缓存未覆盖。现有生产构建/360 次运行可归属相同依赖源码内容；后续 W1 运行仅在新缓存取锁 checksum 匹配的官方归档，不继承该重打包 raw 身份。

1 MiB 的 parse/mapping P50/P95：冷 27.58/34.84 ms，热 22.66/24.61 ms；首内容布局（render→子元素 prepaint）冷 4.04/6.26 ms，热 3.90/3.99 ms。这些不是端到端首屏呈现。模式切换/滚动到 draw 提交的观察与队列/reader-index 诊断均保留原始边界，不冒称屏幕呈现或精确 UI 停顿。全矩阵进程峰值 RSS 最大 1,041,940,480 bytes，由独立 worker 对唯一原生子进程的 getrusage 高水位取得；热条件包含预热，不是逐阶段峰值。

原始逐次收据、126 组 P50/P95 与方法在 `logs/validation/m1-single-window-readonly/2026-11-08-finish-01/performance/matrix-20/matrix-summary.json`。采样期间文档/tasks/W1 验证脚本有变更，变化清单和前后完整源码身份已保留；Aline 编译输入与运行二进制未改变，数据只归属于采样前冻结清单，不冒用为后续新代码成绩。标准入口仍 exit 1、`passed: false`：缺真正 first_present 和精确 main_thread_stall_ns，不把 draw effect/事件循环间隔或潜在 hang 的空表填成真值。System Trace/Metal Trace 仅取得能力与原生事件表，尚未把逐内容帧关联成可信指标；7.1 与完整 AC-16 保持未完成。

同轮 `performance/trace-bridge-smoke/` 的真实 Metal Trace 可按同 PID 的 command-buffer→frame-number/client surface→displayed-surfaces 表建立原生帧关系，但尚无 Aline 首内容帧到该关系的精确身份桥接。该烟测另记录主线程 Microhang 371,737,530 ns；当时并发 W1 重型构建且有 trace 开销，平台 hang 检测也有阈值，既不并入 360 次矩阵，也不称逐次精确最大停顿。锁定公开接口只返回 draw 提交/回调，profiler 的 Present 仍是 CPU 提交；后续需最小、安全且可审阅的内容帧/command-buffer/drawable 身份桥接及逐样本停顿观察，不能仅用墙钟就近配对。

**2026-11-10 M1 只读性能首轮 Release 矩阵（7.1 分项完成，未冻结门槛）：** macOS arm64（macOS 27.2，32 GiB，Xcode 27.2，rustc/cargo 1.98.1，`gpui-pre`/`gpui-pre-macos` 0.3.9），Release 构建 SHA-256 `06740b89…`，源码 commit `1893d4ac…`；9 类尺寸/复杂度 × 冷/热 × 20 次共 360 个原生进程、每样本 8 个阶段行，144 个（条件×冷热×阶段）组各 20 条成功样本；nearest-rank P50/P95（升序第 ceil(p/100·n) 个值，每组至少 20 样本）。标准入口 `python3 scripts/run_m1_readonly.py --suite performance --output-dir <evidence>/performance --require-matrix` exit 0、`passed: true`、`failures: []`（`summary.json`/`summary.md`）。

方法：`read_decode`/`snapshot`/`parse_mapping`/`main_thread_adopt` 为进程内同钟 Instant 边界；`first_layout` 为首内容 render 入口→根子元素 prepaint；`first_present` 改为 Metal System Trace 的 command buffer→CA client present request→displayed-surfaces-interval 显示链，取屏幕扫描开始（`external-trace-display-chain`），要求主帧 commit 身份、present 因果序与 1 ms trace 起始不确定度；`main_thread_stall_ns` 改为窗口内主线程 `individual_iteration` 扣除 `waiting_for_events` 后的最长连续忙碌段（`external-trace-runloop-busy`）。不再用 draw effect 或事件循环间隔充数。操作序列：每样本真实打开夹具，模式切换与 PageDown 滚动为程序化真实请求；冷=新进程且无同文档预热（不声称 OS 文件缓存冷，事前内容哈希已读取文件），热=同进程完整预热后重开（不声称磁盘热隔离）。计时起止：阶段 duration 与单调起止 offset 同钟，外部呈现链用 trace 相对时间并保留 1 ms 起始不确定度；逐样本原始边界在 `samples.jsonl`。

结果入口：`logs/validation/m1-single-window-readonly/2026-11-10-performance-01/performance/summary.md`（144 组全表）、`samples.jsonl`（2880 样本行 + 360 运行行）、`summary.json`。示例（32KiB 冷/热）：`first_present` P50/P95 64.209/77.297 ms 与 39.573/43.557 ms；`first_layout` 2.943/4.437 与 1.030/1.401 ms。1 MiB 冷 `parse_mapping` P50/P95 48.025/52.083 ms；4 MiB 冷 `first_present` 217.019/231.940 ms。全矩阵最长主线程停顿 93.479 ms；峰值 RSS 1,036,763,136 bytes（worker 唯一原生子进程 `getrusage` 高水位，热条件含预热，非逐阶段）；虚拟实例上限 29。fixture SHA-256：32KiB `d24324b2…`、128KiB `24eebfe0…`、1MiB `10e02e0b…`、4MiB `09f1ea66…`、>4MiB `ead464ec…`、many-short-blocks `24eebfe0…`、single-giant-block `bce86ce2…`、giant-table `fe3e6def…`、dense-entities `0873a671…`（精确字节数见 summary.md）。

证据代与补采：首轮 360 次尝试中 324 次成功；13 例由修正后的 trace 推导从失败证据恢复，9 例失败与 14 例不可用经两轮补采（21+2 条，新编号 20–22）替换；全部 324 条原收集记录用最终推导器统一重推。`rederive-report.json`、`samples-sources.json`、`samples.initial.jsonl`、`progress-reconciled.json` 记录来源目录与逐用例哈希；合并后 360 个启动 PID 唯一、每组 20 条，`check_validation_output.py` 12 项通过。补采与合并未修改 20 次下限、nearest-rank、阶段归属、运行身份/时钟不变量等拒绝规则。

明确不测：编辑/输入法/查找/资源后端时延不适用 M1，未测且不填零；Windows 10、Intel Mac、Linux 未测，不以 macOS arm64 推断；完整设置/菜单/主题矩阵未测；20 次是首轮采样方案，不是新增发布门槛。`first_present` 是屏幕扫描开始的下界，不声称像素已进入人眼；trace 录制本身有开销，阶段值与无 trace 运行不可直接混比。复现命令同上；补采与合并命令见 `tmp/m1-single-window-readonly-resume.md` 与 `rederive-report.json`。

判定：本分项只完成 7.1 的真实 Release 20 次测量与 V-05 字段回填，不冻结新性能门槛、不判完整 AC-16、不声称 M1 出口通过；8.2、7.3、V-09 整项、M0 豁免与 M2 前 V-08 保存闭环保持未关闭。

**2026-11-11 M1 1 MiB 真实窗口可视化滚动（8.2 第 6 行分项，非性能成绩）：** 此前 §13 第 6 行的 1 MiB 真实滚动记录是 2026-11-06 的 debug 构建，早于 2026-11-09 的渲染重写；2026-11-10 的 Release 性能矩阵虽覆盖 1 MiB，但那是程序化探针、无窗口截图，其口径自述「不代表屏幕呈现」。本轮在当前 Release 二进制上重取真实窗口证据：`python3 scripts/capture_m1_scroll_window.py --output-dir <evidence>/2026-11-11-82-scroll` exit 0、`passed: true`、`failures: []`。

夹具为 1,048,576 字节、17,772 个唯一编号段（`## Section NNNNNN`），末尾追加一段围栏代码块，块内是全篇唯一的 `ALINE_M1_END_OF_DOCUMENT`；夹具字节与 SHA-256（`b739ff30…`）固定在脚本内，被改动即拒绝。

位置证据有**两个互相独立的来源**。截图侧：从滚动条拇指在轨道中的位置读出滚动比例（应用按 `thumb_top = 轨道上沿 + (轨道高 − 拇指高) × 比例` 画拇指），并从正文区整行浅底的代码块认出末尾标记。实测顶部比例 0.0、真实滚轮两次后 0.0027、反向滚轮后 0.0018、滚到末尾比例 **1.0** 且末尾标记块出现在画面上（截图可见 `Section 017771`/`017772` 与 `ALINE_M1_END_OF_DOCUMENT`）、Home 回顶后比例 0.0。应用侧：文档关闭时应用把自己的回调序列落盘，本轮为 213 次 `scroll-wheel` + 2 次 `scroll-key`（End/Home），且 `has_draft=false`、`history_len=0`、`document_closed=true`、`disk_bytes_equal=true`、`source_bytes_equal=true`。

方法与边界：滚轮一次 12 页约产生 71 条回调事件（每次视口移动都会重新渲染并触发滚动回调），而应用的回调序列上限是 256 条，因此真实滚轮只投递两次、跨文档的长距离跳转交给应用自带的 `End`/`Home` 键（`ReadEnd`/`ReadStart`，走同一条滚动路径）；上限一旦被滚轮占满，后续事件会被丢弃并只留一条 `event-limit-exceeded`，本轮已显式拒绝该状态。截图读数只证明「可见内容变了」与「滚到了末尾」，**不**证明首屏呈现时延或帧率——那属上段 V-05 矩阵；本分项也不冻结任何性能门槛，不表示 V-05/V-06 整项通过。

## V-06 · 资源上限与可恢复降级

**3.2 · v21 再验。** 同上 R 与 v21，`v21-worker` 15 项管道检查、`v21-contract` 的 PNG/GIF 边界和四类采纳条件通过。以下两条命令增加 `--version 21` 重放到新目录；库链接必须用同一构建产物，不能借用其他目标目录。仅当前已实现条件，未批准或冻结任何新限额。

- 同锁定构建的行为对照 `R/v21-controls-a`，每个独立进程一次，不进入性能分位。多图正确、损坏、像素恰好 4096²、4097×4096、未知公式命令、错误图表的新版本首个目标实际结果帧依次为 25（图）、24（替代文字）、29（图）、24（替代文字）、35（诊断）、34（诊断）。错误与超限均保留较新输入及文件字节。复算与资源先导同命令，换 `--scope controls --name v21-controls-a`。原 `error-formula` 的预期不符单独保留，未知命令仅补充真实后端失败。
- `R/v21-life-{a,c}-<sample>-{replace,close}-{direct,snapshot}` 共 12 个独立应用进程。sample 为 multi-image-pressure、scaled-formula（300 项）或 heavy-mermaid（128 边）。图片替换使用 a，其余使用 c。direct 不在换文档前人为还原，直接查原任务丢弃/取消、观察到的同源子进程在退出后消失；snapshot 另存原文内存字节。两臂均检查版本、盘上字节和最终空窗；替换后第二文档另验 IN。切换关闭这里只作应用行为证据，不报告显示时延或未记录的解码完成时间。首两次图片直接关闭（a、b）RSS 采集器未赶上应用退出，原始证据保留，不计入。c 在隔离 gate 前先校验采样器参数，随后绑定本次启动 PID，不修改生产时序。复算 `python3 scripts/m6_resource_lifecycle.py --version 21 --base <R> --sample scaled-formula --phase close --name v21-life-c-scaled-formula-close-direct --replay`，snapshot 后缀另加 `--capture-original`。

**M6 3.2 · 2026-12-13 · macOS arm64 生产入口回归，未冻结新限额。** 同上 V-05 的 R 和候选。R/pilot-03、pilot-04-* 的独立窗口可见公式占位与分式、中文图表、错误图表“无法生成预览，已保留源码”、4096² 红图，以及损坏和 4097×4096 图片的替代文字；后两者没有不同的错误文案，原 1×1 图片也不能仅凭替代文字断定成功。原 error-formula 的未闭合花括号使 Markdown 未形成 Math 块，原文可见但未出现预期诊断；不把它当公式渲染器失败，保留不符。另设已识别的未知命令对照。原图保真、占位和错误诊断均不替代实际显示时延。

- `python3 scripts/m6_resource_worker.py --base <R> --output-dir <新目录>`（worker-02）：15 项独立子进程协议检查，包括原始 UTF-8 65536 B / +1、非法 UTF-8、无效语法与两个 SVG 临界值。当前固定输入的最小可用 SVG 预算为公式 1017 B、图表 5478 B，少 1 B 时均拒绝且零输出；worker-01 曾误以净化后 1013 B 为公式预算，实际还受净化前大小约束。空格填充只测管道，不证明窗口 trim 后的源码上限。
- `python3 scripts/m6_resource_contract.py --base <R> --output-dir <新目录>`（contract-03，需要原锁定 target/release 及其 rlib）：独立链接生产库，非原生时间样本。8 项图片预检涵盖坏头、4096² 成功、4097×4096 像素拒绝、有效 PNG 64 MiB / +1、512² GIF 64 / 65 帧、513×512×64 解码 67239936 B 超限。现行插件门控分别验证正常、草稿、提交、其他文档和关闭后采纳资格；IMAGE_PREVIEW 非正文缓存。原错误公式未产生 Math 块，另设未知命令产生 Math 块。contract-01 仅编译、02 锚点位于半开区间右端导致查块失败。没有以这些结果冻结总内存、队列、平台、完整资源安全矩阵或 V-06。


组 9 证据归集（2026-10-31）：预算/取消/非法输入基础已在最终 312 项 workspace 测试中执行，并按四核心公共 API 及原始输出建立[E2 发现清单（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-9/step-9.3/report.md)。本次未扩量性能/资源实验，注入预算与合作取消不冻结发布限额，也不证明第三方长调用可中断；V-06 未通过。

编码及行尾已确定：仅有效 UTF-8，保留 BOM；混合 LF/CRLF 编辑后多数派，平票 LF。>4 MiB 默认源码模式是视图降级，不等于无限制接受文件。

产物：文件、单段/单表、图片像素/解码内存、公式/图表源码及生成资产的上限与时限；主题 ZIP 包体/解压/字体资源也在 V-04/V-06 联合测量。触发后的明确错误、源码回退或打开拒绝路径；增加有效 UTF-8 但以 `%PDF`/`PK` 开头的 Markdown 样本，确认不因签名本身拒绝。按类去重的会话级降级汇总须有身份/版本/容量/生命周期，验证 UI 呈现、不持久化正文/IME 候选/敏感路径且不使用引擎 thread-local；汇总容量与 UI 布局由本项和 V-09 实测确定。验证不会截断原文、卡死或覆盖输入；超限规则加入格式与性能夹具。产品选择确认不预设或暗示任何资源限额数字。

时点：M0 固定编码用例，M1～M4 测量限额，M6 回归。对应 SAFE-01～03、第 7.2 节。

M0 编码基础证据（2026-10-31）：4.1～4.4 已固定解码/编码/往返与 create-only I/O 用例，回归入口为 `crates/aline-source/tests/`。已覆盖头部 BOM 分离、正文 U+FEFF、LF/CRLF/混合多数与平票、孤立 CR、无尾换行、有效 UTF-8 的 `%PDF`/`PK`、非法 UTF-8/UTF-16 BOM/截断/预算拒绝、原 bytes 通道、改后 BOM/多数派编码、逆补丁精确恢复、新基线替代、create-only 发布及写入/同步/竞争失败。未覆盖本项要求的文件/单段/单表/图片/公式资产上限与时限、会话级降级汇总及 UI 呈现、磁盘满/权限/断电/跨平台；这些不能由 M0 局部用例外推。V-06 仍未通过。

组 6 解析预算/敌意输入基础证据（2026-10-31）：`aline-markdown` 已把解析预算实现为八个可注入维度（源码字节、重写字节、映射片段、扫描步数、嵌套、节点、HTML 栈深、投影索引点），`ParseBudget::m0()` 的数值只是保护上限、**不是本项要冻结的发布限额**。`tests/hostile.rs` 覆盖深层嵌套、巨型输入、预算注入与预取消；`ParseStats` 记录实际扫描步数、投影索引点与预算触发次数，测试对 321 字节 HTML 密集源二分得到最小可通过扫描步数 80 并与统计值交叉一致（历史探针观察，当前回归见 `crates/aline-markdown/tests/hostile.rs`）。**复核 N-F2-2 限定**：该交叉一致原先只覆盖未过滤 HTML 样本；过滤标签（`script/style/...`）下统计值曾与真实阈值不符（8 vs 5、6 vs 3），修复后补了过滤样本交叉验证，回归见 `crates/aline-markdown/tests/hostile.rs`。协作式取消经 `CancelCheck`/`CancelToken` 注入，`parse_with_cancel` 在入口、重写编辑间、事件前与构树收尾循环轮询，取消返回 `ParseError::Cancelled` 且不产出树。未覆盖：真实端到端时延与峰值内存、1/4 MiB 与巨型单段/表格规模、图片/公式资产、会话级降级汇总与 UI 呈现、第三方 `pulldown-cmark` 内部长调用不可中断这一盲区、三平台。V-06 仍未通过。

**2026-11-02 导航预算分项：** `tests/navigation.rs` 以注入 `ParseBudget::max_nodes` 覆盖导航槽位 `entries + Σtargets` 的恰好等于与边界-1：10 个标题 + 10 个 Toc 的 T×H=100、10 个引用 + 10 个定义的 R×D 双向=200；超限触发整源 `RawFallback`、导航为空且 `budget_hits` 只增一次。该测试只证明纯数据索引的预检口径，不证明 `ParseBudget::m0()` 发布限额、真实峰值内存或端到端时延，V-06 仍未通过。

**2026-11-12 2.2b/2.2 与 linebreak 4.1c/4.2c/4.2d 按已知限制收口（V-04 仍未整项通过）：** 用户裁决（决定 §42）分别勾选 `m1-cjk-typography-font-evidence` 2.2b/2.2 与 `m1-cjk-linebreak-core-fix` 4.1c/4.2c/4.2d 及 4.1/4.2 伞项。口径：平滑与 CJK 回退的实际结果已取齐（六组合 A/B、行带不变性、fallback run / 首字符 TextSystem advance / `glyph_xs` 位置观察），**没有最小失败输入**——没有输入被证明会因平滑错排；CJK 回退侧只有 face 身份显式未知，不是可复现缺陷。face 身份仍为显式未知、`advance_px` 不是 shaped advance；不新增平台诊断钩子，不提出合成斜体/整元素 skew/换全文字体方案。勾选不表示缺陷已修复或能力通过，真实 CoreText shaping / face / shaped advance 仍未取证，V-04 / V-07 / V-09 与 M1 出口仍未整项通过。

**2026-11-26 macOS arm64 资源上限实测（任务 1.4；V-06 仍未整项通过）：** 与 V-04 同一轮取证（`scripts/probe_m4_v04_v06.py`、契约与预算在 `scripts/m4_v04_v06_rules.py`，`--self-test` 57 例、真实运行 `PROBE_OK packages=28 failed=0 json=25 images=13 fonts=13 content=12`）。本项关注的是「超限会不会真的停、停在哪」，不是「限额是多少」（限额见上一条 V-04 记录）。

*已实测（本轮可复跑）：*
- **预算在执行过程中生效，不是解压后追认**：同一炸弹包在 8 MiB 界限处**第 0 条目**中止、写满 8,388,608 B 用 1.17 ms；放到 128 MiB 界限则完整写出 67,108,864 B 用 9.58 ms。合法包 7 条目 1,277 B 用 0.45 ms。探针的 `extract` 子命令按 64 KiB 缓冲逐条写盘并在累计触顶时立即 break，报告「中止在第几条、已写多少字节」。
- **声明大小不可信**：`lying-declared-size` 样本声明 8,192 B、实际可读 33,554,432 B，被本层按「声明与实际读取不符」拒绝——`zip` 只按声明分配、不校验，预检必须自己比对。
- **目录预检的条目成本近线性**：100→50000 条对应 0.38→424.33 ms（条目 ×500、耗时 ×1116）；512 条外推约 1.5 ms，说明条目上限是拒绝构造型包的手段而非性能瓶颈。
- **图片像素无库级上限**：`image` 0.25 的 `Limits::default()` 不限宽高（只有 512 MiB 分配上限），GPUI 的 `ImageAssetLoader` 也不加每图像素上限；8192² 仍能解出 268 MiB 位图（57.83 ms）。像素上限必须由资产入口在解码前读 IHDR 判定。
- **格式拒绝不能靠解码失败**：GPUI 解码器接受 JPEG/WebP/GIF/SVG，APNG 解为 1 帧；预览「只接受静态 PNG」须由 PNG 签名与 `acTL` 块检查承担，不能把「解码失败」当作拒绝理由（反过来，能解码也不等于被允许）。
- **JSON 超限全部由本层给出**：深度 33～128、成员 4097、数组 4097、标量 4097、1 MiB+1 字节、重复 key、顶层非对象都被契约拒绝，而 `serde_json` 全部接受（11 处分歧）。解析器自身在 129 层报 `recursion limit exceeded`——若把预算设在解析器上限之上，超限会退化成库的通用错误而非类型化 `ResourceLimit`。
- **时间守卫是兜底不是性能门槛**：JSON 解析 500 ms、预览解码 1000 ms、字体准备 2000 ms、整体 5000 ms，分别对实测最坏值留 65～1200 倍余量；超时与取消标志共同终止，不靠超时隐藏结果。真实性能成绩仍归 V-05。

*本轮未测：* 文件/单段/单表/公式与图表**源码**的上限与时限（本轮的公式/Mermaid 只量耗时与产物规模，未冻结源码预算）；会话级降级汇总的身份/版本/容量/生命周期与 UI 呈现（APP-06，任务 5.5）；超限后的源码回退与打开拒绝**生产路径**（本轮只冻结规则层判定）；有效 UTF-8 但以 `%PDF`/`PK` 开头的 Markdown 打开样本（V-04 的 `not-zip` 只证明主题导入按 PK 签名拒绝，不是 Markdown 打开路径）；磁盘满/权限/断电与跨平台；第三方 `pulldown-cmark` 内部长调用不可中断这一既有盲区仍在。

*状态：* **V-06 仍未整项通过。** 主题包/字体/预览/JSON 四类资源的预算与「过程中终止」已按本轮实测冻结并取证，但文件/单段/单表/源码资产上限、会话级降级汇总、生产拒绝路径与三平台仍未覆盖。证据 `logs/validation/m4-plugins-and-themes/2026-11-26-v04-v06/`（`packages.json`、`extraction.json`、`entries.json`、`bodies.json`、`ratios.json`、`json.json`、`images.json`、`summary.json`）。

*2026-12-03 字体替换内存上界（V-06 仍未整项通过）：* 替换语义下，已加载 face 保存在只追加的 `fonts` 表中，到进程退出才释放（FontId 稳定性所需）。因此内存上界为“字体切换次数 × 单次字体预算”，而不是单次预算；回滚同样会追加。该上界为按实现推导的记录，尚未做多次切换的 RSS 实测，也未冻结切换次数上限。

**2026-11-30 公式／Mermaid 规模分项：** macOS 27.2.1 arm64，使用 `scripts/fixtures/m4-v03/probe-content` 的锁定依赖和 Release 构建，单次进程运行 `scale math|mermaid <条目数>`，每档三次取中位数，单进程等候上限 3 秒。公式重复分式从 197 到 25,597 UTF-8 字节，SVG 从 27,237 到 3,516,941 字节，渲染中位数从 0.76 到 42.18 ms（计时起点在字体初始化后）。Mermaid 串联流程图在 8／32／128／512 条边时分别为 22.58／150.33／322.45／1677.10 ms，512 条边为 14,021 源码字节、439,920 SVG 字节。1024 条边的进程超过 3 秒被外部探针终止。原始样本与逐次结果见 `logs/validation/m4-plugins-and-themes/2026-11-30-v06-assets/scale.json`。以 `/usr/bin/time -l` 独立补测 8／128／512 档的进程峰值常驻内存，公式为 3.89／7.55／20.72 MiB，Mermaid 为 6.94／8.88／11.34 MiB（同目录 `peak-rss.json`）。补测中 Mermaid 的 512 条边用时约 843 ms，显示主机负载下耗时差异较大。源码字节上限不能独立代表工作量。待补不同图类型、SVG 净化和栅格化、真正可终止的生产路径与端到端时延。本轮数值尚未冻结为生产上限。

**2026-11-30 公式／Mermaid 中止及管道分项：** `scripts/probe_m4_render_deadline.py` 以独立 Release 子进程复用 V-03 后端，8 项通过。UTF-8 源码恰好达到输入上限时渲染，超过 1 字节与非法 UTF-8 均零输出。两种资产恰好达到输出上限时可收齐，在上限少 1 字节时均零采纳，宿主最多读取上限加 1 字节。1024 边流程图在 100 ms 的墙钟限额触发终止，约 101 ms 完成回收，子进程状态为 -9，未交付 SVG。原始结果见 `logs/validation/m4-plugins-and-themes/2026-11-30-v06-render-deadline/run-02/summary.json`。这是有界管道和真实终止候选的证据，仍需实际应用入口、端到端净化/尺寸/像素限制、关闭回收和其他平台验证。

**2026-11-30 公式／Mermaid SVG 净化分项：** 将 Release 探针输出喂给 `scripts/fixtures/m4-v03/svg-boundary.rs`（用 `rustc --extern aline_ui=<工作区产物>` 链接当前 Debug 库）。在 4,000,000 源字节、8,000,000 像素、32,000,000 解码字节、1 帧的试验预算下，两后端各取 8／128／512 档。512 项公式得到 23,313×33 的自然尺寸，净化约 131 ms；512 边 Mermaid 的源 SVG 仅 439,920 字节，2× 解码尺寸 284×76,950，实际被 `PixelLimit` 拒绝。其余四档净化成功。原始数据见 `logs/validation/m4-plugins-and-themes/2026-11-30-v06-render-deadline/svg-budget.json`。需在生成后检查尺寸，并用生产构建复核净化和栅格化的期限。

**2026-11-30 应用渲染子进程分项：** macOS arm64 Debug 的 Aline 二进制可在原生窗口初始化前运行内部渲染入口。V-03 样本矩阵 56/56，通过 7 个公式、拒绝 3 个公式错误/缺字形样本，23 类 Mermaid 均返回明暗两个可净化 SVG。应用集成测试确认 4 项，包括 C4 内置人物图标保留、非法 UTF-8、字节和像素拒绝，以及可读许可证文本。1024 边样本在实验宿主的 100 ms 墙钟期限触发中止并约 103 ms 回收，零 SVG 输出。证据 `logs/validation/m4-plugins-and-themes/2026-11-30-app-render-worker/`，可用 `scripts/probe_m4_render_deadline.py --application <应用二进制> --binary <V-03 内容探针> --evidence <证据目录>` 复跑矩阵。生产宿主监督、防抖、窗口发布、实际分发包与生产预算仍待验证。

**2026-11-30 公式／Mermaid 窗口试验分项（任务 4.2）：** macOS arm64 中文 2× Debug 窗口显示块级分式、两个中文节点的 Mermaid 图和无效公式反馈。打开公式块编辑后，源码下方仍显示分式；两轮夹具文件字节一致。宿主只允许一个预览子进程，设置 300 ms 防抖并按当前工作版本、投影、组合输入、插件和外观状态核对结果。测试覆盖过大输入拒绝、实际进程取消与期限、视口缓存优先级及退出时禁止再启动。实际组合输入时旧预览消失，取消组合后恢复，见 `draft-02/step-020.png`、`step-022.png` 及 `session.tsv`。关闭最后窗口前观察到活跃子进程，约 452 ms 后应用退出且该 PID 消失，磁盘字节一致（`quit-03/result.json`）。图表主题和行内展示结果见 V-03 任务 4.2 分项。截图分别见 `logs/validation/m4-plugins-and-themes/2026-11-30-task-4.2/window-03/step-016.png` 和 `draft-01/step-018.png`。

**2026-11-30 公式／Mermaid 生产默认限额分项：** 同一 macOS arm64 Release 二进制的 V-03 支持矩阵三轮均为 56/56，最慢单项（首轮冷启动）595.1 ms，最大输出 40,463 字节。规模样本三次复测：128 节点中文流程图成功（SVG 514,057 字节，约 191～193 ms），512 节点立式流程图被像素预算拒绝，2,048 节点样本在 2 秒期限无输出；512 项分式成功（SVG 441,463 字节），70,400 字节公式被源码上限拒绝。两种最大成功样本经工作区 Release 锁定 GPUI 解码为 1,605,632／3,768,320 BGRA 字节，栅格阶段 8.5～19.1 ms。窗口预览采用 64 KiB 源码、1 MiB 净化 SVG、800 万 2× 像素、渲染子进程墙钟 2 秒的默认值。栅格化在有界 SVG 通过检查后由宿主后台执行，保持当前窗口缓存所有权；2 秒计时覆盖渲染子进程。原始证据见 `logs/validation/m4-plugins-and-themes/2026-11-30-task-4.2/release-matrix-*/` 和 `release-budget/`。默认 Release 窗口未注入调试限额，实际分式、中文图表与错误提示同屏，磁盘字节一致，见 `release-window-01/step-016.png`。V-06 整项仍未通过。

**2026-12-03 正文图片和只读预览默认限额分项：** 在 macOS arm64 用锁定 GPUI Release 库分进程解码 1024²、2048² 和 4096² 的 PNG、JPEG 和 BMP，以及 8192² 的可压缩 PNG 和 512² 的 60、64、65 帧 GIF。4096² 样本均输出 64 MiB BGRA，单图读取和解码 50～119 ms，峰值 RSS 211～242 MB。8192² PNG 的源文件为 215,575 字节，解码输出 256 MiB、峰值 RSS 746 MB。64 帧样本产生 64 MiB 位图，65 帧超出该值。正文和预览采用每图 64 MiB 源字节、16,777,216 像素、64 MiB 解码帧总字节和 64 帧上限，SVG 按 2× 像素预检。预检和解码消费同一份受限字节，正文缓存同时限制条目和估计驻留字节。复跑入口为 `scripts/probe_m4_body_raster.py`，原始数据及逐进程峰值见 `logs/validation/m4-plugins-and-themes/2026-12-03-media-budget/`。视口同时加载、慢磁盘和其他平台仍待测。V-06 仍未整项通过。

**2026-12-03 设置页无障碍节点 ID 冲突修复分项（任务 5.4 前置缺陷，不增加 V/AC 通过结论）：** macOS arm64 中文 Debug 窗口。公式与图表两个设置分区都通过 `action_choices` 以 `.id(index)` 生成选项按钮，而分区容器没有元素 id，据此推断两组按钮的元素路径相同、哈希出的无障碍 NodeId 冲突（冲突点由断言证实，具体成因为代码阅读推断）。修复前（commit `c3da9620` 的 `preferences.rs`）：只打开设置页并滚动时进程存活、无 panic，因为无障碍树要在辅助技术接入后才构建。随后用 osascript 查询窗口 AX 元素，锁定 GPUI 的 Debug 断言 `Duplicate a11y node id` 触发（`vendor/gpui-pre-0.3.9/src/window/a11y.rs:415`），进程退出，该次运行 `dup_panics=2`（匹配 stderr 行数）、`alive=no`，只有这一次运行触发，尚未重复。修复为 `section_panel` 增加必填的静态元素 id（`settings-advanced`、`settings-plugins`、`settings-formula`、`settings-diagram`、`settings-images`），使各分区下的按钮路径互不相同。同一 AX 查询序列在修复后进程存活、`dup_panics=0`，并列出设置页的导航按钮。未验证的部分：Release 构建（断言被编译掉，冲突节点会被静默丢弃）、真实屏幕阅读器、设置页其余带固定 id 的控件。两次运行的 stderr 都没有 `Accessibility activated` 日志，所以“树已激活”只由断言触发间接证明。`cargo fmt --all --check` 和 `cargo clippy -p aline-ui --all-targets -- -D warnings` 通过。原始数据、A/B 脚本和截图见 `logs/validation/m4-plugins-and-themes/2026-12-03-a11y-section-ids/`（`probe.sh`、`run_both.sh`、`base2.*`、`fixed2.*`）。

**2026-12-03 主题真实 PNG 预览分项（任务 5.1，不增加 V/AC 通过结论）：** macOS arm64 中文 Debug 窗口。用 cua-driver 向真实应用窗口发送 `cmd-alt-a` 切换外观，截取 4 家族 × 3 模式共 12 张 1350×1096 PNG，stderr 的 12 行 `m4-app-appearance` 显示 12 组合的 `palette_bg` 互不相同。12 张图通过 PREVIEW_LIMIT（≤8 MiB、≤2048×2048、1 帧）并互不相同，已用 `include_bytes!` 接入 `theme_assets::preview`，新增预算与互异性测试；`cargo test -p aline-ui --lib theme_assets` 2 通过，aline-ui clippy `-D warnings` 与 fmt 检查通过。抓取时微信拼音输入法会吞掉 Option 组合键，需切到 ABC 布局，结束后已恢复。未验证的部分：只目视了 GitHub/Light 与 Vue/Dark 两张缩略图，其余 10 张只做脚本核对；未跑 workspace 全量门禁；设置页预览弹窗的实窗显示未核对；仅 Debug 与 macOS arm64。`scripts/drive_m4_theme_previews.py` 仍不可用。证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-5.1-cua/`（`summary.md`、`appearance.txt`、`previews/`、`sha256.txt`）。

**2026-12-03 主题预览脚本复跑补记（任务 5.1，更正上一分项末句“`scripts/drive_m4_theme_previews.py` 仍不可用”，不增加 V/AC 通过结论）：** 该脚本改用 cua-driver 重写后，以 `--dry-run` 复跑一次：退出码 0，12 张预览均为 1350×1096、约 110～120 KB，失败 0 项；`appearance.txt` 的 12 个 `palette_bg` 互不相同，GitHub/Light 经回绕按键一次取得；manifest 中 12 项脚本滚动条检查均为干净。预览写入证据目录，没有覆盖已嵌入仓库的 PNG，也未与这 12 张逐张比对。12 张拼接缩略图已目视，低分辨率下未见滚动条、悬浮“+”或编辑态，未逐张放大核对。输入法仍为 `com.tencent.inputmethod.wetype.pinyin`，无残留 aline 进程。仅复跑一次，仅 Debug 与 macOS arm64。证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-5.1-script-rerun/`（`manifest.json`、`appearance.txt`、`sha256.txt`、`previews/`）。

**2026-12-03 主题工具栏模式按钮暗色修复与预览重抓分项（任务 5.1，补记并取代上两条中“只目视 2 张”的限制，不增加 V/AC 通过结论）：** 逐张查看 12 张预览时发现暗色 4 张的工具栏「源码/正文导出/设置」几乎不可见：`native_window.rs` 的 `mode_button` 把白天色（`tokens::TEXT/ACCENT/ACCENT_SOFT/HOVER`）写死，而工具栏底色跟随主题。修复为文字与强调色取 `appearance.chrome("text"/"accent")`，激活底色与悬停底色用主题色叠 0x1A / 0x0D 的 alpha，`tokens` 数值与其钉值测试不变。纠错：先前 `cargo check` 不会更新 `target/debug/aline`，第一次真实重抓用的是旧二进制，4 张暗色 SHA 与修复前完全相同；`cargo build -p aline` 后重抓，暗色 SHA 才变化。以重建后的结果为准，12 张 1350×1096，失败 0 项，12 个 `palette_bg` 互不相同，仓库内 PNG 与证据目录逐张 SHA 一致，合计 1,398,905 字节（约 1.40 MB，十进制）。目视：4 张暗色整图（缩到 700 px）已逐张看过，工具栏标签清晰，激活项带各家族强调色（GitHub 蓝、Notion 蓝、Vue 绿、Feishu 蓝）；8 张亮色与护眼只核对了工具栏横条拼图，激活项和其余标签均可读，这一轮没有再逐张放大看正文区。门禁：`cargo fmt --all --check` 通过，`cargo clippy --workspace --all-targets -- -D warnings` 通过，`cargo test --workspace` 1426 通过、0 失败、4 忽略（aline-ui 库 652 通过、2 忽略；主题包 7、预览预算与互异性 2），`python3 scripts/check_engineering.py` exit 0。`mode_button` 的颜色选择没有新增单测，仅由预览取证覆盖。未覆盖：`readonly_reader`、`insert_dialog`、`text_field`、`find_panel`、`preferences` 仍直接用 `tokens::ACCENT_SOFT`，暗色下的可读性未核对；设置页主题预览弹窗未在真实窗口核对；生产视觉默认值与 THEME-01～09 逐条验收未完成；仅 Debug 与 macOS arm64。输入源重抓前后均为 `com.apple.keylayout.US`，无残留 aline 进程。证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-5.1-mode-button-fix-rebuilt/`（`manifest.json`、`appearance.txt`、`sha256.txt`、`previews/`、`raw/`）；其上一目录 `...-mode-button-fix/` 为旧二进制的作废抓取，仅留作对照。

**2026-12-03 面板主题化缺口登记（任务 5.4，仅读代码，不增加 V/AC 通过结论）：** 复核 `tokens::ACCENT_SOFT` 的 5 处使用时读到：`find_panel.rs`、`insert_dialog.rs` 与 `preferences.rs` 的面板底色、文字色、边框直接用 `tokens::SURFACE/TEXT/BORDER/SECONDARY`，没有走 `appearance.chrome(...)`；`preferences.rs:299` 附近的设置页容器按代码推断同样写死白天底色，而其工具栏已跟随主题。按代码推断，暗色或护眼主题下这几处会保持浅色，与跟随主题的工具栏、状态栏并存；本轮没有在实窗核对，也没有取证。`readonly_reader.rs` 另有 38 处写死 token，只统计了分布，未逐处判断是回退值还是漏接。处置：归入 5.4，待面板整体接入主题后在暗色与护眼下重新取证；不属于 5.1 的 12 张预览验收。

**2026-12-03 设置页主题预览弹窗实窗核对分项（任务 5.1，不增加 V/AC 通过结论）：** macOS arm64 中文 Debug 窗口，cua-driver 按坐标点击（设置页控件未暴露到 AX 树，只有窗口与菜单栏）。cmd-, 打开设置页后点击 GitHub 缩略图，弹窗显示标题「GitHub」、当前模式「浅色」、上一模式/下一模式/返回编辑器三个按钮及完整 PNG 预览；点「下一模式」两次依次显示「暗色」「护眼」，预览图与模式对应；点弹窗里的「返回编辑器」后回到设置页（「通用」分区），不是回到编辑器，按钮文案与实际去向不一致，作为待决问题记录，未改代码。当时应用跟随系统为浅色，弹窗容器与设置页同为浅色，因此未核对应用处于暗色/护眼时弹窗容器是否仍写死 `tokens::SURFACE/TEXT`（按代码推断会如此）。未覆盖：Escape 与左右方向键、Tab 焦点顺序、返回后焦点是否回到缩略图按钮、其余三个家族、已安装用户主题的预览；仅点击一次，仅 Debug 与 macOS arm64。进程已退出，输入源为 `com.apple.keylayout.US`，`app.stderr` 为空。证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-5.1-settings-preview-dialog/`（5 张截图、`sha256.txt`、`app.stderr`）。

**2026-12-03 设置页主题预览弹窗暗色/护眼外观与键盘核对补记（任务 5.1，更正上一条“返回编辑器文案与去向不一致”，不增加 V/AC 通过结论）：** macOS arm64 中文 Debug 窗口，cua-driver 按坐标点击与按键。更正：工作树里弹窗的返回按钮已改用新增 locale 键 `theme.preview_back`（zh-CN「返回设置」，en "Back to Settings"，两个 locale 文件均为未提交改动，HEAD 里没有该键），设置页顶栏仍用 `back`「返回编辑器」。本轮截图里弹窗按钮是「返回设置」，点击或 Esc 后回到设置页，文案与去向一致，上一条记录的“文案与去向不一致”对当前工作树不再成立，该待决问题关闭。上一条截图是改前的状态，改前改后没有做对照，改动先后只由 git diff 推断。外观：用 `cmd-alt-a` 把应用推进到 GitHub 暗色（stderr 的 `m4-app-appearance` 为 `mode=Dark`、`palette_bg=161B22`）后，设置页与预览弹窗容器均为暗色，弹窗容器取样 `0d1117`；在弹窗内按右方向键切到护眼模式，容器仍是 `0d1117`，只有预览 PNG 区域是护眼底色 `f7f1e3`，符合“容器跟随应用外观、PNG 显示被预览模式”。点设置页「护眼」把应用外观切到护眼后，设置页与弹窗容器均为 `f7f1e3`，弹窗内预览为护眼 PNG。上一条里“弹窗容器是否写死 `tokens::SURFACE/TEXT`”的疑问，在暗色与护眼两种外观下均未复现；这只限于弹窗容器，设置页容器之外的面板仍按上一条登记。键盘（暗色外观、弹窗开在暗色模式时）：右方向键切到护眼预览，左方向键回到暗色（截图与刚打开时逐字节相同），Esc 关闭弹窗回到设置页。Tab 后截图与 Esc 后逐字节相同，没有可见焦点变化。没有确认的部分：Esc 后焦点是否回到被点的缩略图（降采样截图里没有看到焦点环，但没有逐像素核对，不下结论）；Tab 顺序。观察到但未查明：设置页里按 `cmd-alt-a` 后截图不变，stderr 也只有一行 `m4-app-appearance`，即这条快捷键在设置页上没有切换外观（也可能是焦点所致，没有排查）；护眼外观是靠点设置页「护眼」按钮取得的。收尾：点回「随系统」，应用已退出，无残留 aline 进程，输入源恢复为 `com.tencent.inputmethod.wetype.pinyin`。未覆盖：其余三个家族、已安装用户主题的预览、Release 构建、读屏器；每个操作只做一次，仅 Debug 与 macOS arm64。证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-5.1-settings-dark-appearance/`（14 张截图、`calls/`、`raw/`、`app.stderr`、`sha256.txt`）。

**2026-12-03 设置页主题预览弹窗其余三个家族实窗核对与 THEME-01/02 代码对照分项（任务 5.1，不增加 V/AC 通过结论）：** macOS arm64 中文 Debug 窗口，cua-driver 按坐标点击与按键，应用外观为默认的“随系统”，系统为浅色。分别打开 Notion、Vue、飞书的预览弹窗，用右方向键依次看到浅色、暗色、护眼三张预览，再按 Esc 回到设置页。拼图目视：三个家族的弹窗标题、当前模式名与预览图的明暗/底色一致，设置页的选中主题仍是 GitHub，打开预览没有改变当前主题。飞书缩略图在默认 672 高度下被挤到第二行，窗口拉到 900 高才露出，这只是窗口尺寸问题，没有判断是否算缺陷。至此四个家族的预览弹窗各自三模式都有实窗截图；其中 GitHub 另做过暗色与护眼应用外观，另外三个家族只在浅色应用外观下看过，因此“弹窗容器跟随应用外观”对这三族没有证据，只对 GitHub 成立。代码与测试对照（未改代码）：THEME-02 的首次启动默认值由 `crates/aline-app-core/tests/settings.rs` 的 `defaults_follow_frozen_product_values` 锁定为 GitHub 加随系统；`ThemeMode::from_appearance` 让“随系统”只在浅色与暗色之间切换，护眼只能显式选择；点模式按钮直接写入 `appearance.mode`，所以显式选择会离开随系统（按代码推断，没有实窗核对）；`select_bundled_theme` 只改 `theme` 并清掉已安装主题，不动 `mode`，所以切换主题家族不改变模式，但该行为没有测试，也没有实窗核对。5.1 自列的四类样本在本轮再跑一次全部通过：`cargo test -p aline-app-core --test theme_packages` 7 项（12 组合、同职责继承、数组替换、null 拒绝、两维代码配色），`cargo test -p aline-ui --lib theme_assets` 2 项。未覆盖：THEME-03 的即时切换与保留输入、选区、历史；THEME-04～09 的导入、安装、失效回退（归 5.2）；字体与透明度（归 5.3）；状态栏快速外观入口（`render_quick_appearance` 仍带 dead_code 豁免）；已安装用户主题的预览；焦点与 Tab；Release 构建；读屏器；每个操作只做一次，仅 Debug 与 macOS arm64。结束时应用已退出，无残留 aline 进程，输入源恢复为 `com.tencent.inputmethod.wetype.pinyin`，`app.stderr` 没有 `m4-app-appearance` 行，因为这一轮没有推进外观。证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-5.1-settings-families/`（14 张截图、`calls/`、`raw/`、`app.stderr`、`sha256.txt`）。

**2026-12-03 面板主题化缺口逐处复核与更正（任务 5.4，仅读代码，不增加 V/AC 通过结论）：** 更正上一条「面板主题化缺口登记」中关于 `find_panel.rs`、`insert_dialog.rs` 与 `preferences.rs` 的结论：该登记按当时的代码推断面板底色、文字色与边框写死白天 token，复核当前工作树后不成立——`find_panel.rs` 与 `insert_dialog.rs` 已无 `tokens::` 直接引用，底色、文字、强调与悬停色经 `ChromeColors` 随主题下发；`preferences.rs` 的面板底色、文字与边框走 `appearance.chrome(...)`，`tokens::` 只作为回退值。`readonly_reader.rs` 的写死 token 已逐处分类：除 `==mark==` 背景（`readonly_reader.rs:241` 直接取 `tokens::MARK_SURFACE`，不经主题查询）外，其余生产用法都是 `theme.content(...)`/`theme.chrome(...)` 的回退值，含五类 `callout.*` 告警色、代码块与行号色、滚动条色，以及 `inline.codeSpan`/`inline.strike`/`inline.emphasis` 内联色；`alert_color` 只在主题未提供 `callout.*` 时兜底。`inline.mark` 不在封闭字段集内（`crates/aline-app-core/src/theme/schema.rs` 的 `inline` 只有 `strong`/`emphasis`/`strike`/`link`/`codeSpan`），补该字段要改封闭字段集、内置主题资源与受保护根完整性核对，属产品决定，本轮未改动，登记为待裁决项。上述结论均来自代码阅读与检索，未在暗色/护眼实窗逐处取证，也不改变任何 V 项或 AC 的通过结论。

## V-07 · 编辑、格式化与只读语法夹具

**2026-12-30 · 正文点击与中文组合（分项）。** 同 V-01 本机环境，窗口截图坐标使用 cua-driver 输出的 PNG 像素，源码位置以 UTF-8 字节计。
- Visual 浅色首字右半点击（424,183）从 0 到 3，历史仍为 0。滚动后“正文第12段”左侧命中 524，再点首字右侧输入落在“正”和“文”之间。空行上下段间距点击均拒绝，命中空行本身为 460，重复点击后输入只占该行。深色短行右侧到 12，窄列“七｜八”两侧同为 145，上下行分别见 `visual-upstream.png` 和 `visual-downstream.png`。
- Source 窄列同一接缝分别显示在上一行末和下一行首（`source-wrap-end.png`、`source-wrap-start.png`）。短行右侧到 379，再点击并反向选择“1段”，切窗回来输入“正文”替换为“正文第正文”。滚动后空行从 518 输入 8 到 519，前后两段保留。
- 微信输入法以真实按键输入，Visual 的 zhongwen 确认为“中文”，Source 的 zhengwen 确认为“正文”，再次起候选后 Escape 取消，两次保存均未留下取消的拼音。窄列组合 ni 中切窗，平台将预编辑原文提交，单次撤销还原原行。候选窗口几何只记录系统提供的可见矩形，未用后台模拟字母代替中文输入法证据。见 `dark/native-*`、`dark/ime-away.png`、`dark/ime-undo.png`、`dark/source-*` 与各窗口 `app.log`。

组 9 证据归集（2026-10-31）：E3 的展示树 dump 与原始范围、E5 的块+Gap/来源/对齐映射见[9.3（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-9/step-9.3/report.md)，E4/E7 的 AC-01～04 基础与 TA-01/TA-02/ED-01 纯协议见[9.4（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-9/step-9.4/report.md)。最终门禁 312 passed 只证明当前发现并执行的基础；真实 UI 命中、灰色只读呈现、系统字素/IME、通用命令/跨块结构/格式化与尚未冻结的语法口径不因证据归集而通过。V-07 与 AC 整项仍未通过。

R07 字素边界基础（2026-11-01）：`aline-markdown` 提供绑定完整当前投影的 Unicode 17 `is/next/previous_grapheme_boundary`；区分 UTF-8 scalar 端点与扩展字素边界，覆盖 combining mark、RI、ZWJ family、Indic conjunct 版本金样、投影身份/完整上下文拒绝及扫描预算。每查询累计供给上限 4096 UTF-8 字节、每块 256 字节，超限拒绝。独立期望确认 Unicode 17 下 U+094D U+0915 为 `[0,3,6]`，Unicode 18 为 `[0,6]`；此差异已按用户准入接受。实现、测试和依赖准入原始记录见[R07（历史）](https://github.com/zsxink/Aline/tree/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/remediation/R07/run-3)。这是纯边界机制证据，不覆盖按键导航/删除、真实 UI/IME、Unicode 18 或三平台系统行为；V-07 与 AC 整项仍未通过。

已决定：基础跨块选择/复制/删除/粘贴；复杂结构命令可以拒绝并提供源码入口；表格复制优先 Markdown；缩进代码更改语言可转围栏并单步撤销。格式化仅菜单手动触发，全文差异确认后应用。

按已确认 TA-01 增加同块多个 900ms 输入组、IME 确认/取消、离块、Undo/Redo 与自动保存/恢复/导出交错用例；提交可保持块打开，离块不重记或压缩已有历史组，快照不改变分组。按 ED-01 增加组合期手动保存/另存为/导出的可取消等待，分别验证平台确认、平台取消和用户取消请求；等待及取快照不强制结束组合、不封口输入组或改历史，结束后读取的是当前文本而非请求发起时的候选。按 RS-02 验证跨模块/跨 crate 的坐标 newtype/受检范围与补丁原生表示的转换、非法端点拒绝及版本/投影身份。

M0 编码基础证据（2026-10-31）：行尾边界金样已固定 CR-X-LF 删除 X、边界插入/删除/粘贴、LF/CRLF 多数派与孤立 CR、再解码限定行尾等价及逆补丁精确恢复（回归见 `crates/aline-source/tests/`）。这些只服务编辑/格式化的编码基础，不含本项的块打开/提交分组、IME、跨块命令、格式化差异确认、只读保护与下方可视化机制矩阵。V-07 仍未通过；权限与替换竞争不在本项，归 V-08。

组 5 补丁/锚点/历史原语证据（2026-10-31）：`aline-buffer` 已用 134 例正逆补丁金样（含 `abcXYZ → aQQc!`）、11 例行索引金样和反例验证 after 逆坐标、合法空插入/无变化替换、锚点 affinity、900ms 输入组、保存点身份、重做分叉、裁剪与可撤销重载；回归入口为 `crates/aline-buffer/tests/`。这些仍是无头 buffer 原语，不含块打开/提交分组、IME 确认/取消、跨块命令、格式化差异确认、只读保护及下方可视化机制矩阵，不能据此判定 V-07 通过。

组 6 解析/映射/保护基础夹具证据（2026-10-31）：`aline-markdown` 已落地块/Gap 无缝覆盖金样（7 个夹具、57 个区间，含多空行、前导/尾随空行）、手写映射金样 6 例（实体、多字符实体、SoftBreak、硬换行、`<br>`、隐藏与合成片段混合；`tests/mapping.rs` 直接解析该 TSV 断言，不再是孤立证据文件），以及 ZWJ 家族 emoji、重复文字、连续空白、tab 与组合字符、UTF-16 局部投影的补充用例；回归入口为 `crates/aline-markdown/tests/mapping.rs` 及 `fixtures/`。保护范围覆盖 Front matter、脚注引用/定义、HTML 注释与处理指令、代码/围栏与有限 HTML 的隐藏子区间。复用拒绝已扩到块引用/列表容器内的引用定义与围栏行、配置代次变化与整源回退，差分比较加入映射来源/精确性、保护与样式范围（测试辅助；生产路径只比较块种类与块文本，`step-6.7`）。**未覆盖/待 V-07 冻结**：SoftBreak 当前投影为带来源的换行，该口径尚未冻结；有限 HTML 的空白折叠、块级标签合成换行、过滤集对 `title/textarea/xmp/noembed/noframes/plaintext` 的补全、非过滤集 void 标签（`input/link/meta/base`）展示口径、十进制/十六进制/多字符实体与“仅标签零可见文字”金样；真实 UI 命中、像素/候选窗/焦点、IME、系统字素与跨块命令；只读灰色展示仅引擎侧成立，未在 UI 验证。不能据此判定 AC-09 或 V-07 通过。

组 6 有限 HTML 修复证据（2026-10-31，F2-1）：上段列出的过滤集补全、空白折叠、块级合成换行与实体/零可见金样已落地并由 `tests/html.rs` 20 例覆盖（修复前 11 例），`tests/protection.rs` 6 例不变；回归入口为 `crates/aline-markdown/tests/html.rs`、`protection.rs`。**仍待冻结**：非过滤集 void 标签（`input/link/meta/base`）展示口径、空白折叠与块级换行口径本身、SoftBreak 口径；真实 UI 渲染与灰色只读呈现未验证。AC-09 与 V-07 仍未通过。

组 6 round-2 复核处置证据（2026-10-31）：有限 HTML 的**未支持非 void 标签**（如 `<foo>`）当前开标签字面可见、闭标签隐藏、内部空白不折叠（`<span>` 对照为两侧隐藏 + 折叠），已由 `tests/html.rs` 的 `unsupported_non_void_tags_record_the_v07_pending_asymmetry` 固定为现状记录（html 21 例），**该口径仍待 V-07 冻结、不表示已统一处理**。过滤 HTML 的扫描步数统计已与真实扫描器一致（过滤样本 5/5、3/3、3/3，未过滤 8/8、80/80），`max_mapping_points` 兼作投影片段数上限的语义已在 `budget.rs`/`parse.rs`/`projection.rs` 注明，预算出口表按实际出口更正（源码/重写字节与投影索引点返回错误，构树类维度整源回退）。跨行引用定义标签（`[foo\nbar]: /u`）现在整篇拒绝复用（当时 reuse 18 例；2026-11-02 导航收口后 `tests/reuse.rs` 为 30 例，新增用例见上文任务 6.7/6.10 记录）。回归入口为 `crates/aline-markdown/tests/html.rs`、`hostile.rs`、`reuse.rs`。**未覆盖不变**：真实 UI 命中/候选窗/焦点、IME、系统字素、跨块命令与灰色只读呈现；平台仅 macOS arm64。V-07 与 AC-09 仍未通过。

**复核 N-F3-5 限定（映射金样来源）**：“组 6 解析/映射/保护基础夹具证据”段落中“手写映射金样 6 例”的**来源不可证**——08:48 已存在修复前解析器、TSV 时间 08:52:17Z，只能证明该 TSV 先于消费者（09:31:07Z）与 round-1 复核（09:15:27Z）且未被改写，内容另经独立 Python 重算（6 例、0 问题）。

组 7 编辑计划/拒绝/最小命令证据（2026-10-31）：`aline-edit` 已落地纯 `plan_change`/`validate_change`，30 例手写金样（26 个 plan 用例 + 3 个 validate 拒绝 + 1 个 consume）先于实现建立，`tests/goldens.rs` 6 例直接解析该 TSV 断言，`tests/refusals.rs` 16 例（round-2 复核 N-F2-1 后由 15 例补至 16 例）在真实 `StringBuffer` 上比较文本/选区/revision/undo/redo/历史节点数，`tests/protection.rs` 4 例覆盖 front matter/`[toc]`/脚注引用的 Visual 拒绝与 Source 放行；命令面只有 `Replace` 与 `ToggleInlineFormat`（Strong/Strike）。回归入口为 `crates/aline-edit/tests/`。**已记录的勘误**：金样 `allow_source_footnote` 的目标选区写为 `7..7`，按统一字节规则应为 `8..8`（`4 + 4`），测试保留原值并引用 [step-7.1 报告（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-7/step-7.1/report.md) 第 3 节的书面解释，未回填金样。**已接受的语义限制**：隐藏语义比较跳过纯空白隐藏片段，且不比较片段边界与位置，不得据此声称“隐藏片段已完整保留”。**未覆盖**：块打开/提交分组与 900ms 真实计时、IME 确认/取消、离块与 Undo/Redo 交错、自动保存/恢复/导出交错、ED-01 的组合期等待/取消、列表/表格/任务框/代码语言/全文格式化命令、查找替换事务与不可见命中定位、MD-11 粘贴的独立用例（当前与跨区替换共用 `Replace` 路径）、HTML 右端越界与跨整个元素的格式命令、真实 UI/DocCore 消费者与灰色只读呈现、Windows/Linux 与其他 target。**V-07 仍未通过**，AC-04 也未通过。

组 8 输入与组合协议基础证据（2026-10-31）：无窗口 DocCore 已覆盖唯一草稿/最新快照、同块多个 900ms 输入组、提交/关块分离、待定组优先 Undo 与 Redo 选区、组合更新/替换/确认/取消、ED-01 显式发布等待/取消、自动保存组合期延后、独立恢复读取、草稿基线冲突及配置/request/关闭/模式变化后的旧结果拒收。宿主完整登记是资源集合齐备的前提，DocCore 和快照保守强持有登记引用，不自动发现或清理资源。最终局部 UI 原始日志为 109 passed（[实现及失败保留（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-8/followup-2026-10-31/report.md)、[回填与未测清单（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-8/step-8.5/report.md)）；这不替代 workspace 全量门禁。**仍未测/未实现**：真实键盘/焦点/候选窗/marked 绘制/平台 callback、真实双模式视图与选区映射、自动保存计时/目标队列、真实保存/恢复/导出及资源迁移、通用命令消费者与跨块/结构命令、Windows/Linux/Intel Mac。上方各组的未覆盖描述保留其时点；本段只补上述纯状态基础，V-07 与 AC-03/04/05/14 仍未通过。

**2026-11-06 M1 真实像素命中分项（5.2）：** 在 macOS arm64 真实窗口（debug、中文界面、960×672、scale 2）对内容/实体/字体夹具执行像素点击→映射→核心导航：Exact（普通文字与跨隐藏标记的可见文字）、Aligned（`&amp;`/`&lt;`，源码范围 22..27、28..32）、Synthetic（任务标记 `☐` 回指 `[ ]` 起点 508）均得到 `layout_text_matches_projection=true`、`open=false history=0 revision=0`；切 Source 后光标位于 `&amp;` 之前，与 `anchor=22` 一致。Hidden 片段不可由像素命中（`segment_for_drawn` 跳过零宽隐藏段），由无头用例覆盖，属设计行为；夹具 SHA-256 前后不变。该分项只覆盖只读命中/锚点与只读性，不表示 V-07 的编辑/格式化/IME/跨块命令或整项通过。证据见 `logs/validation/m1-single-window-readonly/2026-11-06-continue-06/hit/`。

产物：表格表头/整理的输入输出、跨结构选区命令边界、格式化风格和未知语法/HTML 保护样例；查找按源码、不可见命中定位、环回和退出焦点行为。

脚注、`[toc]`、Front matter 必须用灰色展示区，仅源码模式可编辑；基础展示/导航保留。补齐脚注编号/定义/回跳、目录大小写/重复标题锚点、Front matter 文首/BOM/闭合围栏样例，并验证跨块命令不会绕过只读保护。其他未知语法原文显示。

统计另立示例：中文、英文、标点、Markdown 标记、代码、空白、选区和组合字符；两模式口径一致，光标列不能用 UTF-8 字节计数冒充。

补充可视化机制回归矩阵（来源：[Splat §4～5](./splat-study.md#4-可视化编辑的实际机制)，**全部未执行**）。下表只细化已有契约；Splat 的测试源码不是本项目通过证据，未来若实验隐藏输入标记须单独立项。

| 验证问题 | 样本与方法 | 通过条件 |
|---|---|---|
| 阅读命中能否安全切为源码输入 | `**ab**` 末尾、链接显示文字/隐藏目标、`\*`、`&amp;`、多字符实体、空段落、中文/emoji；逐边界点击→开块→选区/输入→Undo | 约定锚点/affinity 稳定且带来源/精确性；输入按源码、不隐式转义；无非法 UTF-8/UTF-16 边界；不可见目标有源码入口 |
| 换行与结构边界是否混淆 | 段内 LF、两空格硬换行、反斜杠硬换行、HTML `<br>`、纯布局软折行，嵌套列表/引用/代码的 Enter/退格/Tab，跨块 Gap/atom 选区 | 文字/结构与来源各有金样；软折行不加源码 LF；删除/粘贴使用完整来源及保护规则；不自动带入富文本容器清理 |
| 字符与选区方向是否完整 | emoji 代理对、ZWJ、组合附加符、正反向拖选及跨块复制/删除；非法平台端点注入 | 用户字符不拆坏，anchor/head 方向保留；非法端点受检拒绝，拒绝前后文本/草稿/组合/选区/undo/redo 均不变 |
| 旧映射与输入能否竞争 | 暂停解析结果采纳，在源码变化后立即点击旧展示/输入，再乱序交付结果；组合更新/确认/取消与切块、切模式、菜单、发布等待交错 | 不用旧范围写入，不静默丢当前输入；保留草稿/组合并重新定位或进入冲突；TA-01/ED-01 分组与快照条件全部保持 |
| 表格纯导航是否引发格式化 | 不齐空格、转义管道、行内代码、引用/列表内表；已有格 Tab/Shift-Tab/上下移动，与末格追加行/显式整理分别记录 before/after | 纯导航 bytes/history 不变；结构/整理仅按显式命令的源片段补丁改变，一步撤销恢复原字节/选区；不从展示表序列化 |
| 局部优化是否漏全局语义 | 同文档前后修改引用定义、脚注、Front matter、未闭合围栏/HTML/列表；固定随机 seed，将候选结果与完整重算逐项比较，并记录回退 | 树/块/Gap/来源映射/保护/导航一致；复用位置更新；失败安全退全量，不能静默填末尾映射；确实命中优化的样本与全量回退样本分开报告 |

纯状态机金样先行；像素命中、候选窗、焦点和系统字素行为另在锁定 GPUI 与真实三平台环境验证，不能只靠标量/代理对单测宣称 IME 或导航完成。

时点：M0 解析夹具，M2 输入/选择/搜索边界，M3 命令和格式化；M4 前冻结统计口径。对应 EDIT-01～14、FIND-01～03、MD-11、FORMAT-01～02。

**接口基础记录（2026-10-31，任务 3.3）：** 八接口（decode/encode/parse/映射/plan/validate/apply/snapshot）的输入输出、错误类别、唯一写入口与相等证据来源已按已确认架构/引擎规范冻结；实际落地的包括 `TextSnapshot`/`StorageSnapshot`、受检坐标/身份、`CheckedBatch` 构造/校验、恒等 `Projection` 与 `InputIdentity`，decode/encode、完整 parse、edit 层 plan/validate、apply 与 `snapshot_current` 内容快照仍仅契约未验证。公开面追踪未发现映射 API 的 UI 生产消费者，当前仓库扫描也未发现映射外手算局部差或自建 UTF-16 表，但公开坐标访问器仍可被绕过；这不证明真实命中、IME、保存或本节任何用例通过。完整记录见[任务 3.3 记录（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-3/step-3.3/report.md)。本节上方“补充可视化机制回归矩阵”仍全部未执行。

**2026-11-02 M1 V-07 夹具分项：** `crates/aline-markdown/tests/fixtures/m1/README.md` 区分现状、独立预期和待冻结语义，覆盖 SoftBreak/HardBreak/布局软折行、HTML void/未知/交叉嵌套/过滤集、未闭合 Front matter、TOC 大小写与重复标题、脚注缺失/重复/大小写/含非 ASCII 字符标签。新增 `readonly_presentation` 实际消费五组展示预期并检验源码块+Gap 完整分区；导航回归先复现大小写标签目标丢失，再按 pulldown-cmark 0.13.6 的 ASCII-only `UniCase` 等价规则修复。HTML void 与未支持标签差异、SoftBreak 展示口径、真实 UI/像素命中仍未冻结或未执行。本分项不改变 V-07 未通过状态，也不宣称 AC-09 通过。

**2026-11-05 随机不变量补充（方法采纳，未执行）：**E-T20 的 fuzz 可作为 V-07 的补充证据：确定性 RNG 驱动 parse/buffer/edit/DocCore，每步检查不变量，周期保存往返或与全量权威路径差分，失败保留 seed、步号、操作日志与最小输入。fuzz 不替代本项的金样、真实 UI 命中、IME、跨块命令与格式化夹具；不能用测试辅助函数把已知语义丢失规范化后视为通过。

**2026-11-06 M1 只读命中分项（部分，真实像素未验证）：** 点击链已接 GPUI 文本布局局部绘制偏移 → `HitTarget`/`Projection::source_at`/`aligned` → 受检源码锚点，覆盖 Exact/Aligned/Hidden/Synthetic、实体两侧、重复文字/空白、中文/emoji/组合字符与软折行/Gap 的内联无头用例（`cargo test -p aline-ui --lib native_window::readonly_hit` 9 passed）；命中不开编辑块，debug 日志输出 `open`/`history`/`revision` 供核对。**未执行：** 真实像素点击→切 Source 核对锚点的平台序列（会话锁定阻塞）；不据此判定 V-07 或 AC-09 通过。

**2026-11-06 M1 内容展示分项（部分，真实窗口）：** Visual 视图对基础行内样式、嵌套列表/引用、五类 Alerts、三列对齐表格、任务框、有限 HTML、灰色 Front matter/脚注/目录、公式/Mermaid/图片原文回退的实际绘制已取得 macOS 真实窗口截图（`logs/validation/m1-single-window-readonly/2026-11-06-continue-06/content/`），无头内容测试 20 passed。**未执行：** 开块编辑与低对比标记、编辑/格式化命令、IME、跨块粘贴、逐类 Source 视图对照与真实点击定位；本分项不表示 V-07 或 AC-09 整项通过。

**2026-11-06 M1 只读导航夹具分项（部分，真实窗口）：** 目录重复标题、脚注引用/定义双向回跳、同一脚注多引用回跳、替换文档后旧导航与键盘激活已取得 macOS 真实窗口操作与截图：两个同名「重复标题」分别定位源码 17/4712；引用 41→定义 56、定义 74→引用 40、引用 49→定义 75、定义 93→引用 47；长文档引用 75→定义 8063、定义→首个引用 52；`navigation-nearby.md` 的 Tab 环包含两个灰色定义行，定义行 Enter 输出 `m1-navigate source=40 row=6 mode=Visual`；长→近→长替换后旧偏移不再生效，重新打开长文档后目录仍定位 4712；打开等待取消后位置/统计不变。所有命中日志 `history=0 revision=0`，状态栏字符/行数不变。空目录显示 `content.toc_empty`、悬空脚注引用无导航条目、重复标签保留全部目标由无头用例覆盖；挂起定位提示条只出现一帧，无法人工点击「取消定位」，取消语义由内联用例覆盖。**未执行：** 无标题文档空目录的真实截图与图片预览状态；本分项不表示 V-07 或 AC-09 整项通过。证据 `logs/validation/m1-single-window-readonly/2026-11-06-continue-06/navigation/`。

**2026-11-09 CJK 软折行语义覆盖（未通过）：** `m1-cjk-linebreak-core-fix` 的金样区分自动软折行与原文开头/显式换行豁免，覆盖中英混排、开闭括号、全角引号（待独立预期，只校验 UTF-8/簇）、ZWJ/旗帜/肤色、组合字符、拉丁连字、仅标点与超宽单簇；现状 oracle 复现行首/行尾禁则和簇内断点。无合法候选与超宽簇的“真实受限结果”契约尚未满足，接口提案待裁决；本轮未编译候选 GPUI、未做真实 shaping/像素命中/截断/IME。覆盖只说明缺陷可复现与规则/隔离 diff 形态，不改变 V-07 未通过状态。

**2026-11-09 W3 随机不变量闭环：** 四引擎 `engine-fuzz-invariants` 使用确定性 RNG/默认 16 seeds ×100 steps，并完成 64×500 扩量，13 项测试通过；每步层内不变量、source 精确解码/编码、buffer 拒绝不变性、edit 合法/预期拒绝及 no-op oracle、markdown 复用/样式/保护/可见映射差分均有落点。失败保留 seed/步号/操作日志/输入；四 crate 的真实字节损失注入各重复两次均预期失败，去注入后通过。独立审查发现的 edit 意外 Err/no-op 静默吞掉已修复；Hidden 全局绘制端点受相邻 Synthetic 锚点影响，不能当块局部双射，仍复验精确性/范围。审查 `logs/validation/m1-single-window-readonly/2026-11-08-finish-01/review/fuzz-final-review.md`、运行同轮 `w3/`，主 Agent 统一 workspace 29 项通过见 `workspace-final-02/summary.json`。随机测试不替代真实 IME、文件故障或 M2 保存恢复。

**2026-11-09 M1 原样本字节观测：** 同轮 `readonly-bytes-02/` 由真实原生窗口逐个打开 BOM、混合行尾、孤立 CR、无尾换行和纯空白五个原始样本，实际滚动输入、像素命中尝试、Visual→Source→Visual、关闭；导出各样本的 opened/source-before/source-after/stored/disk-after 独立字节，磁盘与精确源码均相等，revision 前后 0、无开块/草稿/组合、undo/redo/历史均 0。五个原样本均未完成主动跳转，不能以这些观测关闭 7.3；纯空白点击接受的是空白映射回调，不表述为命中可见字形。用户明确不接受配对夹具替代，原样本和七步标准保持。`observations.json` 的 `all_required_observed: false`、记录器 exit 1 为正确结果，不转换成标准 results.json 的通过记录。

**2026-11-11 样本形态裁决：** 用户裁决「修改原样本使其可跳转」——不引入配对的替代夹具，改为在每个原样本内补入 `# 标题` 与 `[toc]`，保留各自保真特征（BOM / 混合行尾 / 孤立 CR / 空白 / 无尾换行），使原样本自身可完成主动跳转。样本数量与保真维度不变；改动记于 `scripts/run_m1_readonly.py` 的 `BYTES_CASES`，形态回归见 `crates/aline-markdown/tests/readonly_bytes_samples.rs`。本条只记录样本形态裁决，7.3 的真实七步证据尚未取得，AC-01/AC-09 分项仍未回填。

**2026-11-11 M1 只读七步真实窗口分项（AC-01 字节 / AC-09 展示，回填分项）：** macOS arm64 真实原生窗口上，五个保真样本逐个走完打开→滚动→命中→主动跳转→两视图往返→关闭七步，由应用自身回调落盘逐步证据：每样本 `steps` 折叠后恰为 `open,scroll,hit,jump,visual_to_source,source_to_visual,close`，且 `disk_bytes_equal`、`source_bytes_equal` 均为 true、`has_draft=false`、`history_len=0`、`revision` 前后均为 0。标准入口 `python3 scripts/run_m1_readonly.py --suite readonly-bytes --results <evidence>/results.json --output-dir <evidence>/acceptance` exit 0、`passed: true`、`failures: []`；`cargo test -p aline-ui --test readonly_document` 9 项通过。**主动跳转为真实点击目录项**：截图中目录条目呈激活态；**命中为真实像素点击**（按截图暗像素聚类定位标题行中心），非程序化定位。证据 `logs/validation/m1-single-window-readonly/2026-11-11-73-real4/`（`driver/` 为逐动作命令、原始返回与截图及启动等待记录，`snapshots/case-001..005/` 为逐样本字节与状态）。**取证过程中修复的三个真实缺陷：**（一）打开面板会列出证据目录，无障碍树节点数超过工具遍历上限后「前往文件夹」面板被截断、路径输入框不可见，真实打开步骤必然失败——改为向当前焦点投递路径（`type-text`），并把驱动的动作留证移入独立子目录，使面板列举不再撑爆树；（二）点击窗口关闭按钮后窗口立即消失，工具回报 `window_not_found`，实为关闭成功，按失败计会误判一次正确收尾；（三）应用进程刚启动时虽已存在，却尚未登记进无障碍树，此刻投递只会得到 `app_not_found`，头几个样本因此在**打开文档之前**整批夭折——驱动改为投递第一个动作前先探测窗口是否可寻址，未可寻址则等待后重试，等待轮数留证于 `driver/startup-wait.json`（本轮 1 轮、0.289 秒）。**口径边界：** 本分项只回填 AC-01 的字节保真分项与 AC-09 的只读展示分项（真实窗口下打开、滚动、像素命中、目录主动跳转、两视图往返与关闭）；**保存/重开仍归 M2**，不因此关闭；V-07、AC-09、AC-16 整项与 M1 出口仍未通过。**2026-11-11 门禁收紧（独立评审发现的真实缺口）：** 评审实测出标准入口只读 `results.json` 这一**自述**文件、字段自洽即放行，从不回读原始证据——一份完全虚构的 `results.json`（run_id、pid、哈希全自编）能以 `passed: true`、`failures: []` 通过；另有驱动退出码不进标准入口、收据 `raw_sha256` 绑定空 `app.stdout`（哈希为公开常量 `e3b0c442…`）两处绑定失效。四项处置见[决定 §33](decisions.md#33-2026-11-11-只读字节门禁必须回读原始证据)：标准入口按 `evidence_root` 回读 `snapshots/case-*/` 重算原始字节哈希并重新折叠 `state.tsv` 的回调序列；驱动退出码经 `driver/driver-exit.json` 与收据交叉核对；`raw_sha256` 改绑每轮非空的 `driver.stdout` 并由门禁实际重算比对；文档事实更正（上一段称门禁 `final3` 的 33 项含驱动自测，实际 `final3` 不含，含该条目的是 34 项的 `final4`）。收紧后重新在真实窗口取证一轮（证据 `logs/validation/m1-single-window-readonly/2026-11-11-73-real5/`）：五个样本仍逐个走完七步，标准入口 exit 0、`passed: true`、`failures: []`；标准入口自测由 21 例增至 31 例，五处守卫各自以 mutation 验证「退回即失败」；收紧只判结构不判真伪，门禁证明的是「所声明的每一条都能在原始证据里找到对应」，证据本身可信度仍靠独立复核截图与操作日志。

**2026-11-09 CJK 断点修复复核轮（未通过）：** `logs/validation/m1-single-window-readonly/2026-11-09-cjk-02/cjk-linebreak/` 只复跑 1.1 / 2.1 的无依赖纯规则与合成度量金样，以及证据记录完整性正/负例；未做真实像素命中、新折行边界两侧点击或两视图往返，未编译或激活候选补丁（`未构建、未激活、未批准、未编译`）。接口裁决与精确来源准入待用户裁决，见该轮 `review/adjudication-questions.md`。原五个保真样本缺主动导航造成的 7.3 阻塞、M0 验收豁免与 W4/W5 的 M2 前置均保留；不改变 V-07 未整项通过状态，也不宣称 AC-09 通过。

**2026-11-09 裁决落定（不改变 V-07 未通过状态）：** 接口裁决已按用户授权的最小公开面方案落定、spec delta 未改；来源准入结论为暂不批准、暂不允许 3.2 编译（见[决定 §29](./decisions.md#29-2026-11-09-按授权落定的接口裁决与来源准入结论)）。真实 CoreText 簇索引形态与 `LineWrapper` 按字符迭代的残余风险仍开放，需 3.2 真实 run 证据；这直接关系 M2 的 IME / 组合字符，不得当已解决。本轮仍无真实像素命中、两视图往返或原 Aline 映射/命中回归，未构建/激活 patched GPUI，不改变 V-07 未整项通过状态，也不宣称 AC-09 通过。

**2026-11-09-cjk-04 隔离编译分项（不改变 V-07 未通过状态）：** 具体批准后仅在 logs 隔离副本编译 patched 核心，`cargo test -p aline-ui --lib` 111 passed / 1 ignored，确认统一像素命中链所依赖的原 Aline 映射/命中测试在该来源下仍通过；三入口回归 13/13（合成度量）。**未执行**真实像素点击、两视图往返、换宽/字体失效与源码锚点恢复，也未取得真实 CoreText 簇索引形态；typed 受限状态在最小公开面下外部不可读，需 5.1 真实 Window 证据。独立评审已完成（两份 `pass-with-findings`，高 finding 未清零）。见 `logs/validation/m1-single-window-readonly/2026-11-09-cjk-04/cjk-linebreak/3_2/` 与 `review/independent-review-request.md`；V-07 与 AC-09 仍不宣称通过。

**2026-11-11-cjk-06 5.1 真实窗口分项（V-07 仍未整项通过）：** 同一 logs 隔离 patched Release（`app_sha256=c87400a9…`，commit `6ed33f08…`）在 macOS arm64 真实窗口完成：5.1a 六组合（372/532/960 窗口、320/480/768 正文宽 × Visual/Source）真实断点/行高（28.000/32.500/43.000）与受限状态记录（`Some(NoLegalBreak)` 6 条，显示行 3；`Some(ClusterWiderThanLine)` 0 条）；5.1b 在 320 可视化新断点两侧真实像素点击（侧 A caret 52.0、侧 B 68.0、间隙 16.0）、两视图往返回到 68.0、换宽 480/768 与源码锚点恢复（480 为 362.5，768/回 320 为 68.0）；5.1c 30/30 动作截图在 patched 与生产未打补丁二进制之间逐像素一致、布局/run 语义身份相等（排除进程内 `run_id`/`font_id`）、映射边界 `2:4` → 源码 byte 57、`state.tsv` 的 bytes/source/revision/draft/history 不变量全为 true；5.1d 五个原样本（已按裁决补入标题与 `[toc]`）各 49 条事件、七步序列完整、`failures: []`。**缺口：** M1 的 `BUNDLED_FONTS` 为空，`FontEnvironment::activate` 只推进 generation，没有 UI/环境触发字体失效的入口（`font_invalidation.attempted=false`），5.1b 的“字体失效”未取得；`ClusterWiderThanLine` 未观测；本轮是 logs 隔离候选，生产来源未准入，不替代真实 CoreText 簇索引形态以外的 shaping 结论。证据 `logs/validation/m1-single-window-readonly/2026-11-11-cjk-06/cjk-linebreak/`（`3_5_1a/`、`4_5_1bd/`）。V-07、AC-09 与 M1 出口仍未整项通过。

**2026-11-11-cjk-06 补采：`Some(ClusterWiderThanLine)` 真实窗口取得（V-07 仍未整项通过）：** 上面「缺口」段中的「`ClusterWiderThanLine` 未观测」已被本次补采取代，其余缺口不变。同一 patched Release 把真实窗口收窄到正文宽 108 / 68（窗口 160 / 120，仍高于 `MIN_TEXT_WIDTH=64`），使真实字体栈最大单簇 U+FDFD 的 113.644 px 宽于行长，取得 `Some(ClusterWiderThanLine)` 3 条：可视化 108 与 68（`line_width=113.644`、`wrap_width` 108.000 / 68.000、1 簇 1 glyph、无折行边界）、源码 68（`line_width=123.092`、3 簇 3 glyph、折行边界 `1:0`）。同一窗口 108 宽的源码视图因存在合法候选未触发（`wrap_limit=none`）。**边界：** 108 / 68 是补采窗口宽度，不计入 5.1a 六组合；这是布局级 `wrap_limit()`，不是像素命中；生产来源仍未准入；5.1b 的字体失效仍未取得。证据 `logs/validation/m1-single-window-readonly/2026-11-11-cjk-06/cjk-linebreak/3_5_1a/report-cluster-wider.md`、`runs/run-8/`、`runs/run-9/`。

**2026-11-12 M1 字体失效与来源准入裁决（V-07 仍未整项通过）：** 用户按[决定 §35](./decisions.md#35-2026-11-12-m1-剩余七项裁决与受控失败实验) 裁决：**5.1b 的字体失效接受为已知限制**——`BUNDLED_FONTS` 为空、无 UI/环境入口，M1 不发布运行中字体切换，加隔离测试入口等于为不发布的能力写产品代码，故 5.1 伞项保持不勾；**3.2e 生产来源准入本轮不立项**，vendor 推到 M2，`m1-cjk-linebreak-core-fix` 以 evidence-only 收尾，生产清单/锁/策略资产保持零变更；**5.2d 不另安排定向复审**，H1 已由 5.1 真实窗口经公开 `TextLayout::wrap_limit()` 取得、H2 由 §34 任务拆分消解，5.2d 保持未勾作为「生产准入未推进」的显式边界，不写成已清零。**边界：** 上述是范围与方向裁决，不是能力通过；真实 CoreText shaping / 簇索引形态仍只在 logs 隔离 patched 二进制取证，V-07、AC-09 与 M1 出口仍未整项通过。

**2026-11-12 追加裁决（决定 §36，不改写上文）：** 用户解除「不写生产清单/锁/策略资产」的限制，生产来源准入已按完整链路落地：`vendor/gpui-pre-0.3.9`（发布包 + 8 文件补丁身份）、根 `Cargo.toml` 的 `[patch.crates-io]`、`Cargo.lock` 仅去 source/checksum、守卫新增 `local-patch` 精确身份（全树 + 逐文件摘要）、准入账本登记 `license.local_paths`、7 个 `gpui_subtree_sha256` 按真实图重导。§35 其一/其七中「3.2e 本轮不立项 / 本轮不做生产接入」的执行边界不再适用；历史记录保留，`policy-draft.json` 的 `applied: false` 仍描述该草稿自身，不表示生产图未接入。4.1c / 5.2d 仍未完成，「候选补丁未准入」不再适用于生产图，能力结论不变。

**2026-11-12 追加更正（撤销 §35 其四：字体失效分项取得；V-07 仍未整项通过）：** 上文「5.1b 的字体失效接受为已知限制」（本节 §35 段）与「字体失效不可触发 / 没有 UI·环境入口」（2026-11-11-cjk-06 六组合段）两处表述已被[决定 §36](./decisions.md#36-2026-11-12-m1-生产来源准入本地-vendor--守卫扩展) 同日的后续裁决撤销，历史记录保留、不改写。新增验证专用入口 `crates/aline-ui/src/native_window/font_invalidate.rs`：仅当 `ALINE_M1_FONT_INVALIDATE_FAMILY` 与 `ALINE_M1_FONT_INVALIDATE_MARK` 同时设置时生效，快捷键 `cmd-alt-i` 也只在此时绑定；触发走既有 `FontEnvironment::activate`（注册成功且字族可见 → 字体代次 +1 → 布局缓存键变化 → `prepare` 重置高度缓存并重测），不以「注册失败」制造失效。2026-11-12 在 macOS arm64 真实窗口取得：baseline 不写标记；触发组标记 `family=Menlo status=active outcome=activated before=0 after=1`，截图可见一级标题由单行变为两行换行，`ink_sum` 由 10,729,803 降至 9,277,343。**边界：** 本分项证明的是「触发链」（代次 0→1 → 可见重排 → 仅触发组写标记），不等于失效后的像素点击、两视图往返、换宽与源码锚点恢复已在同一轮复验——后四项在 2026-11-11-cjk-06 run-6 单独取得，与本轮不在同一轮；入口只为取证，`BUNDLED_FONTS` 仍为空，产品无运行中字体切换 UI/入口。5.1b 是否据此勾选留待用户裁决，本次不改写其未勾选状态；V-07、AC-09、V-09 与 M1 出口仍未整项通过。证据 `logs/validation/m1-single-window-readonly/2026-11-12-font-invalidation/`。同段「5.2d 不另安排定向复审」亦因生产准入落地而不再适用：已对最终补丁安排独立定向复审（`logs/validation/m1-single-window-readonly/2026-11-12-5_2d/`），结论为 pass-with-findings，重要 finding 尚未清零，5.2d 保持未勾。

**2026-11-12 后续裁决（决定 §37，不改写上条）：** F1（高）经用户明确接受为已知边界，F2/F3（中）保留未修，vendor 字节与策略资产零变更；按复审员 A「F1 修复或用户明确接受」的处置口径，5.2d 已勾选、5.2 伞项成立，**不写成 F1 已修复或已清零**。字体失效证据已按修正后的 baseline 重跑（对照组同样发送 `cmd-alt-i`，不写标记且墨迹前后相同；触发组代次 0→1），构建回执见 `logs/validation/m1-single-window-readonly/2026-11-12-font-invalidation/report.md` 与 `runs/run-3/`。5.1b 仍未勾选；V-07、AC-09、V-09 与 M1 出口仍未整项通过。

**2026-11-12 后续裁决（决定 §38，不改写上条）：** 5.1b 已按用户指令「5.1b 也勾选」勾选，5.1 伞项随之勾选。勾选口径为**跨轮证据组合**：run-6（`4_5_1bd/`）覆盖新断点两侧真实像素点击、两视图往返、换宽与源码锚点恢复；2026-11-12 字体失效补跑（run-3）覆盖字体失效分项。不写成同一轮取证；字体失效仍只证明触发链，不证明失效后的点击/锚点/滚动。V-07、AC-09、V-09 与 M1 出口仍未整项通过。

**2026-11-17 M2 无头编辑分项（V-07 仍未整项通过）：** 本轮 workspace tests 通过，其中 `aline-ui` 188 项用例中 187 passed、1 ignored，覆盖 37 项输入分组、5 项 native-input 发布协议与 11 项 handler 单测；另有 DocCore 查找替换原子拒绝、普通输入跨块重定向、同版本旧行 callback 拒绝、删除/方向键、Source 换行后继续输入、组合离开当前 reader 行时自然结束等无头回归。CodeGraph sync/status、公开 API、engineering/lints/safety 守卫通过。**未执行/未通过：** 真实原生输入窗口操作及中文系统 IME 矩阵、候选窗定位/滚动/DPI、编辑态焦点借还、候选发布等待保存、生产打开写入；独立分析确认普通输入/IME 候选发布仍可能同步全文解析/构造候选，未满足 M2 热路径要求；Windows/Linux/Intel Mac 未测。查找面板尚无本轮真实中文逐项跳转/替换证据。不得据此判定 V-07、AC-02～08 或 M2 整项通过。代码与限制记录见 `openspec/changes/archive/2026-11-23-m2-editable-core/tasks.md`、`openspec/changes/archive/2026-11-23-qmd-w5-native-ime-input/tasks.md` 和本地 `logs/validation/m2-editable-core/2026-11-17-wrap-up.md`。

**2026-11-19 真实窗口组合与查找分项（V-07 仍未整项通过）：** macOS 27.2 arm64 真实窗口、微信输入法拼音、合成 440 字节夹具：组合期 AXPress 切源码模式与 `cmd+z` 均被拒且应用侧采样零变化，界面显示「输入法组合尚未结束，请先完成或取消输入。」；真实点击语法块行后平台先原样自然提交 `ni`（440→442，版本 1、撤销深度 1），块保持打开时后续 h/a/o 只形成新一轮组合并提交「好」一次（445），撤销链回 440。修复前构建 `m2-17` 同路径无 `ni` 提交、只提交「好」（443），构成可区分证据。查找面板：`cmd+f` 后输入「段」显示「第 1 项，共 3 项」，逐项上下跳转，替换当前为「节」后计数刷新为「第 0 项，共 2 项」，关闭面板后撤销回基线。平台顺序锚点为 `gpui-pre-macos-0.3.9/src/window.rs:2883-2888`（MouseDown 在 GPUI 分发前先交输入上下文，`prevent_default` 不能阻止这次平台提交）。**未覆盖：** 候选替换/取消（Escape 取消 marked）、选中文字上开始组合、菜单借焦、窗口失活、组合期 Redo、候选窗位置/折行/DPI/多屏、保存等待与取消、代码块真实水平滚动、跨块/格式化命令、真实复制粘贴/剪贴板；Windows/Linux/Intel 未测。不得据此判定 V-07、AC-02～08 或 M2 整项通过。证据 `logs/validation/m2-editable-core/2026-11-19-native-run/`（`m2-17`～`m2-20`，结论见各目录 `run-notes.md`）。

**2026-11-20 真实窗口失活分项（V-07 仍未整项通过）：** macOS 27.2 arm64 真实窗口、微信输入法拼音、100 字节合成夹具：组合 `ni` 进行中经 System Events 让 Finder 真实成为前台（前台 unix id 679），失活期间不经 orca 读取窗口；关闭采样显示平台把 marked `ni` 原样自然提交为字面文本（100→102、撤销深度 0→1），应用未自行取消或重放。重新激活本实例（前台回被测 pid）后原块仍打开、插入点保留在提交后位置，继续 h/a/o 组合并由空格提交「好」一次（102→105、撤销深度 1→2）；采样无文本长度回落，最终源字节为基线的单点连续插入 `ni好`（位置 11、5 字节 `6e69e5a5bd`），无相邻重复单元。1 秒自动保存先写盘 105 字节（`autosave_changed_disk=true`），显式 `cmd+s` 无进一步变化；关闭采样 `source-after.bin`/`stored-after.bin`/`disk-after.bin` 与磁盘目标均 105 字节同一 sha256（`14a4126f…223848a0`）、`disk_equals_source=true`/`disk_equals_stored=true`，干净关闭后恢复存储无 Active 完整代、进程 exit 0。失败轮 `run-1`（失活期间读取窗口致 Orca 稍后抢回前台、重新激活误判）保留。同日另一真实窗口运行（入口 `scripts/drive_m2_menu_focus.py`）另取得组合期菜单借焦点与 Escape 取消证据（`logs/validation/m2-editable-core/2026-11-20-composition-wait/run-4`）：组合 `ni` 经真实「文件 → 保存」菜单借焦点后 marked `ni` 保留、同一组合续输 `ni'hao` 并由空格提交「你好」一次（100→106），等待保存随后结算写盘；组合 `shi` 在「文件 → 取消等待保存」后按 Escape 被平台取消，文本 106 字节、撤销深度 1 与磁盘均不变（截图无 `shi`），随后同一位置新组合 `hao` 提交「好」一次（106→109）。同日另取得组合期 Redo 拒绝证据（入口 `scripts/drive_m2_composition_redo.py`，`logs/validation/m2-editable-core/2026-11-20-composition-redo/run-1`）：撤销提交留下 redo 分支后重新组合 `ni`，组合中经真实「编辑 → 重做」菜单触发被拒，截图显示「输入法组合尚未结束，请先完成或取消输入。」且 marked `ni` 保持（AX 树不含自绘内容），采样在组合推进与提交之间零变化；空格提交「你」一次（100→103、版本 3、撤销深度 1、redo 清零），自动保存先写盘、显式保存无变化，关闭三方同 sha256（`eca80130…`）。同日另取得选中文字上开始组合证据（入口 `scripts/drive_m2_selection_composition.py`，`logs/validation/m2-editable-core/2026-11-20-selection-composition/run-1`）：点击标题行后 Shift+Left 真实选中「等」（锚点 11、头 8、选区 8–11），直接组合 `ni` 时平台把 marked 范围设为原选区（`composition_start=8`、`composition_end=11`），组合期截图显示「等」被 marked `ni` 替换；空格提交「你」一次（版本 1、撤销深度 1），源文本保持 100 字节、为基线在 8–11 的等长替换（3 字节 `e4bda0`），自动保存先写盘、显式保存无变化，关闭三方同 sha256（`baee8f62…314e3d1a4`）。同日另取得组合跨虚拟滚动证据（入口 `scripts/drive_m2_virtual_scroll.py`，`logs/validation/m2-editable-core/2026-11-20-virtual-scroll/run-5`）：18,875 字节、1604 个阅读行的长夹具首屏布局报告为 `rows=1604`、`rendered=13`、`top_row=0`，3 次真实像素滚轮向下后 `top_row=56`、`rendered=15`（原首行已不在渲染集合）；在标题偏移 11 组合 `ni` 期间执行同一滚动序列（截图 step-036 显示 Section 0043–0046），向上补滚 12 次后首行重新挂载且 marked `ni` 保持（step-049）；空格提交「你」一次（18,875→18,878、版本 1、撤销深度 1、redo 0），基线在 11 的单点连续插入 3 字节 `e4bda0`（step-051），自动保存先写盘、显式保存无变化，关闭三方同 sha256（`7feca5ea…d2d3dad7`）。**未覆盖：** 候选窗折行/DPI/多屏、滚动中的候选窗位置、代码块真实水平滚动、跨块/格式化命令、真实复制粘贴/剪贴板；Windows/Linux/Intel 未测。候选替换与候选窗位置见下条 2026-11-20 候选替换分项；候选窗展开时失活与菜单借焦后失活见后条 2026-11-20 候选窗/菜单失活分项。不得据此判定 V-07、AC-02～08 或 M2 整项通过。证据 `logs/validation/m2-editable-core/2026-11-20-deactivation/run-2/`、`logs/validation/m2-editable-core/2026-11-20-composition-wait/run-4/`（菜单借焦/取消分项）、`logs/validation/m2-editable-core/2026-11-20-composition-redo/run-1/`（组合期 Redo）、`logs/validation/m2-editable-core/2026-11-20-selection-composition/run-1/`（选中文字上组合）、`logs/validation/m2-editable-core/2026-11-20-virtual-scroll/run-5/`（组合跨虚拟滚动）。

**2026-11-20 候选替换与候选窗几何分项（V-07 仍未整项通过）：** macOS 27.2 arm64 真实窗口、微信输入法拼音、100 字节合成夹具：run-3 先经 System Events 确认前台（前台 unix id 等于被测 pid），再用系统 HID 事件流注入 `n`/`i` 与数字键 `2`；数字键没有改选候选，平台把 marked 原文 `ni` 原样提交（102 字节、`6e69`），按失败保留。run-4 在同一前台条件下用 HID 下方向键改选、空格提交：对照空格提交首候选「你」一次（采样 seq 4、位置 11、3 字节 `e4bda0`、版本 1、撤销深度 1）；`cmd+z` 回基线并留下 redo 分支（seq 6、版本 2、撤销 0、redo 1）；重新组合 `ni` 时文本保持 100 字节、版本 2、redo 保留（seq 10–11、草稿 1→2 字节）；下移后空格提交「尼」一次（seq 12、位置 11、3 字节 `e5b0bc`、版本 3、撤销深度 1、redo 0）。两次提交均为同一位置的单点连续插入且字符不同，截图 step-029 显示 marked `ni`、step-032 显示「组合等尼待菜单夹具」。组合中经 CGWindowList 只记录候选窗几何：owner「微信输入法」、layer 2147483629、bounds `(434,307,510,32)`、onscreen=true；插入点屏幕估算 `(486.8,296.2)`、偏移 `(-52.8,+10.8)`，未读取窗口名称或候选正文。1 秒自动保存先写盘 103 字节（`7f7205ec…8d0aee`），显式 `cmd+s` 无进一步变化；关闭采样 `source-after.bin`/`stored-after.bin`/`disk-after.bin` 与磁盘目标同 sha256、`disk_equals_source=true`，恢复存储无 Active 完整代、进程 exit 0。**未覆盖：** 候选窗折行/DPI/多屏、滚动中的候选窗位置、其他输入法；Windows/Linux/Intel 未测。不得据此判定 V-07、AC-02～08 或 M2 整项通过。证据 `logs/validation/m2-editable-core/2026-11-20-candidate-replace/run-4/`（驱动 `scripts/drive_m2_candidate_replace.py`；失败轮 run-1～run-3 保留）。

**2026-11-22 组合期另存为分项（V-07/V-08 仍未整项通过）：** macOS arm64 的微信输入法组合中经文件菜单请求另存为，原选区、草稿、源码、版本及历史保持，选择器在空格确认后才打开。新目标为基线在偏移 11 插入「你」所得的 50 字节，原目标仍为原始 47 字节，关闭后内存源码、存储编码与新目标一致。第二次等待被用户取消时候选仍在，随后 Escape 清除组合，选择器未出现，历史仍为一步。证据 `logs/validation/m2-editable-core/2026-11-22-ime-save-as/run-2/`。本轮按用户指定只执行 macOS arm64，Windows、Linux、Intel Mac 保留未测。

**2026-11-22 候选窗折行分项（V-07 仍未整项通过）：** macOS 27.2.1 arm64、微信输入法拼音、内建 Retina 2×。在同一物理行的两个显示行开始组合，源码起点 300→582，真实候选窗纵坐标 317→407 点。两次 Escape 分别恢复组合前选区并清空草稿，版本及撤销/重做深度均为 0，关闭采样源码、存储与磁盘均为 2701 字节且逐字节一致。证据 `logs/validation/m2-editable-core/2026-11-22-ime-wrap/run-10/`。不同 backing scale 与跨屏定位仍未测。

**2026-11-23 候选窗跨屏定位分项（V-01/V-07 仍未整项通过）：** macOS arm64、微信输入法拼音、2701 字节折行夹具。被测窗口经自写 AX helper（`scripts/fixtures/move_window.swift`）移到外接屏 F27B40Q（display_id 3，frame `(1512,-58,2048,1152)`，非内建），窗口原点 `(1632,32)`、`screenIndex=1`。在移屏后的窗口内组合 `ni`，CGWindowList 记录候选窗 owner「微信输入法」、layer 2147483629、bounds `(2090,181,510,32)`、onscreen=true，完整落在外接屏范围内（相对插入点偏移 `(-12.8,19.0)`；只记几何，不读窗口名称或候选正文）。组合期源码/版本/历史不变，Escape 取消后夹具未变，关闭采样 source/stored/disk 三方同为 2701 字节且两相等标志为 true，恢复存储无 Active 完整代，进程 exit 0；输入源前后均 `com.tencent.inputmethod.wetype.pinyin`。两块显示器 `backingScaleFactor` 均为 2（`distinct_backing_scales=[2]`），本机无不同 backing scale，缩放差异未测、列为平台限制。Windows、Linux、Intel Mac 按用户本轮范围保留未测。证据 `logs/validation/m2-editable-core/2026-11-23-multiscreen/run-1/`（驱动 `scripts/drive_m2_multiscreen.py`）。不得据此判定 V-01/V-07、AC-02～08 或 M2 整项通过。

**2026-11-20 候选窗展开与菜单借焦后失活分项（V-07 仍未整项通过）：** macOS 27.2 arm64 真实窗口、微信输入法拼音、106 字节合成夹具，同一次运行内两个场景（入口 `scripts/drive_m2_candidate_menu_deactivation.py`）。场景 A：组合 `ni` 且候选窗上屏（CGWindowList 记录 owner「微信输入法」、layer 2147483629、bounds `(450,307,510,32)`、onscreen=true）时经 System Events 让 Finder 真实成为前台（前台 unix id 679），失活后窗口列表无已上屏输入法窗口；平台把 marked `ni` 原样自然提交一次（106→108、插入点 14、撤销深度 0→1），应用未自行结束或重放。重新激活（前台回被测 pid 76582）后原块仍打开，继续 h/a/o 组合并由空格提交一个候选字（实际「号」`e58fb7`，108→111、撤销深度 1→2）。场景 B：第二段组合 `ni`（候选窗 bounds `(485,307,510,32)`）后经 System Events 真实点开「文件」菜单（退出码 0），菜单展开时窗口列表出现应用自己的 layer 101 窗口 `(14,-41,373,398)`、候选窗已退场但组合保留（本地观察，非平台契约）；在菜单仍展开时让 Finder 成为前台，平台把 marked `ni` 原样自然提交一次（111→113、插入点 19、撤销深度 2→3）；重新激活后继续 h/a/o 并空格提交一个候选字（113→116、撤销深度 3→4）。四次插入在采样中首尾相接（14→16→19→21）、文本长度无回落，最终源字节为 116 字节、基线在 14 的单点连续插入 `ni号ni号`（10 字节 `6e69e58fb76e69e58fb7`）；自动保存后显式 `cmd+s`，关闭采样 `source-after.bin`/`stored-after.bin`/`disk-after.bin` 三方同 sha256（`814c4799…d71786`）、`disk_equals_source=true`/`disk_equals_stored=true`，恢复存储无 Active 完整代、进程 exit 0。失败轮 `run-1` 保留：几何与四段提交事实相同，但驱动把继续组合首候选写死为「好」而实际「号」，仅断言失败；本记录改为只要求单个非 ASCII 可打印候选字，不记录候选正文。**未覆盖：** 候选窗折行/DPI/多屏、滚动中的候选窗位置、其他输入法、重复/迟到回调；Windows/Linux/Intel 未测。不得据此判定 V-07、AC-02～08 或 M2 整项通过。证据 `logs/validation/m2-editable-core/2026-11-20-candidate-menu-deactivation/run-2/`（失败轮 `run-1` 一并保留）。

**2026-11-20 组合等待保存 × 跨虚拟滚动分项（V-07 仍未整项通过）：** macOS 27.2 arm64 真实窗口、微信输入法拼音、18,875 字节 400 节 1604 阅读行长夹具（入口 `scripts/drive_m2_scroll_save_wait.py`）。首屏布局 `rows=1604`、`rendered=12`、`top_row=0`；3 次真实像素滚轮向下（每次 -900）后 `top_row=172`、`rendered=14`，按报告补滚 1 轮回到 `top_row=0`。在首行块组合 `ni`（`composition_start=2`，落在标题行内）后经真实「文件 → 保存」菜单进入等待：step-036 显示「组合输入进行中，保存将在输入结束后继续」且 marked `ni` 保持，采样 seq 4 为 `wait=pending`/`save=waiting-for-composition`、文本 18,875 字节、版本 0、撤销/redo 0、块打开。等待中执行同一 3 次向下滚轮（step-040 显示 Section 0029–0031，原行不在渲染范围）再向上补滚 12 次；step-053 首行重挂、marked `ni` 与等待反馈仍在，入等待/滚出后/滚回后三次磁盘采样均为基线 18,875 字节同 sha256（`ca41114b…7dad1ed89d1f`），保存未提前发生。空格确认后采样 seq 5 为 `wait=idle`/`save=idle`、版本 1、撤销深度 1、redo 0，文本 18,878 字节，磁盘同次变为 18,878 字节（`a8dfc410…2f26c78b`）；显式 `cmd+s` 无进一步变化，关闭采样 `source-after.bin`/`stored-after.bin`/`disk-after.bin` 与磁盘目标同 sha256、两相等标志为 true，恢复存储无 Active 完整代、进程 exit 0。最终源字节为基线在 2 的单点连续插入 3 字节 `e4bda0`（step-055 显示「# 你虚拟滚动组合夹具」）。失败轮 `run-1` 保留：等待、滚动、保存结算与关闭事实相同，但断言把组合起始位置写死为 11、实际为 2；run-2 改为从采样读取组合起始位置。本分项同时给出一条真实窗口下的保存等待结算与写盘交错证据，但 V-08 的替换、恢复与故障注入分项仍未通过。**未覆盖：** 候选窗折行/DPI/多屏、滚动中的候选窗位置、其他输入法、等待期外部重命名/移动目标；Windows/Linux/Intel 未测。不得据此判定 V-07、V-08、AC-02～08 或 M2 整项通过。证据 `logs/validation/m2-editable-core/2026-11-20-scroll-save-wait/run-2/`（失败轮 `run-1` 一并保留）。


**2026-11-22 M2 整合核对（V-07 未整项通过）：** 中文输入、双模式选区续输、撤销/重做、拒绝/取消、查找与横向滚动的 macOS arm64 窗口分项已核对。emoji 和实体/转义相邻的组合编辑、同块连续输入跨过多个 900ms 后逐组撤销仍缺完整原生序列；格式命令、列表及表格归 M3。折行在内建 Retina 2× 已测，跨屏和不同 backing scale 在该时点未测（跨屏已于 2026-11-23 补证，见上条；不同缩放仍为平台限制）。旧构建的组合丢失、块内删除后关闭，以及无完整采样的另存为尝试均作为失败样本保留。详见 `logs/validation/m2-editable-core/2026-11-22-task-5.3/operation-matrix.md`。

**2026-11-23 M2 原生出口补证（V-07 仍未整项通过）：** macOS 27.2.1 arm64、微信输入法拼音。真实物理 a/b/c 输入间隔 1726.253/1725.918ms，同一 Visual 打开块中形成三组，采样 seq 13～19 的逐组 Undo/Redo 精确恢复文本与深度。emoji ZWJ 原选区 37..48 的 marked 确认形成单步并可撤销恢复选区；组合符原选区 49..52 的 marked 被平台取消，文本/历史/原选区保持。实体与转义周边源码保全；Source 的 q 草稿 seq 67、切 Visual 后的 w 草稿 seq 70 证明实际双模式直接续输。源码/存储/磁盘包按独立预期核查，驱动 4 正例/23 违规反例通过，前三轮文件面板失败保留。证据 `logs/validation/m2-archive/2026-11-23-exit-native-run-4/`。前述 2026-11-22 三项原生缺口已补齐；不同缩放、其他平台与 M3 命令全量仍未测。

**2026-11-24 M3 阶段出口核对（V-07 仍未整项通过）：** macOS 27.2.1（26B131）arm64、简体中文、2×。AC-04 实测格式快捷键和标题菜单、列表续行/缩退/任务框、已有格导航、末格追加、右键插行和整表 Markdown 剪贴板。AC-08 实测目录标记可视化替换拒绝，以及显式定位后源码替换与撤销。AC-09 实测 HTML 原文修改、活跃组合确认、保存重开和源码定位，核对源码、存储和磁盘字节。AC-17 实测预览取消、确认、一步撤销、活跃组合拒绝和陈旧预览拒绝。结构操作、保护组合、存储以及可复现随机序列另由无头金样验证。实机取证见 `logs/validation/m3-commands-and-tables/2026-11-24-native/` 与 `logs/validation/m3-commands-and-tables/2026-11-24-native-tab/`。列表打开原文编辑时部分项可同时出现在输入区和阅读行，保留为 V-09／EDIT-02 呈现缺口。其他平台、缩放和完整 AC/V 组合待取证。

## V-08 · 文件操作、临时图片与恢复事务

**M0 身份/快照设计准备（2026-10-31，组 8）：** 已有文档/工作版本/快照来源/配置/请求采纳身份、冻结当前输入与已登记资源、组合期显式等待/自动保存延后及独立恢复读取的无头基础。`SnapshotId` 不是版本或内容哈希；宿主须在引用生效前完整登记资源，M0 保守保留而不精确追踪/回收。source create-only 集成用例只证明宿主可保留实际 `Written` 及既有目标拒绝分类，即使派生输入过期/块关闭也不能丢弃已发生写盘事实；它未消费到 DocCore 保存点或真实文件协调器。**未执行**：现有文件安全替换及 metadata 保全、版本竞争/权限/断电、多资源事务、真实手动/自动保存、10 秒恢复与恢复图片可读、另存为迁移/清理、真实平台组合等待、Windows/Linux/Intel Mac。M2 前身份/事务方案及最小安全闭环仍为独立出口，V-08 未通过。证据见[8.5 回填记录（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-8/step-8.5/report.md)。

**2026-11-17 M2/W4 中途状态（V-08 仍未通过）：** V-08 身份/事务 design 已通过独立审查；`DocCore` 发布等待状态与 `PersistenceCoordinator` 有无头测试，ALINEREC v1 仅有解码器金样/单测，W4 ED-01 等待/取消与晚到回执有 10 项隔离验证。现有 `prepare_checked_replace` 的 staging 权限、元数据迁移和发布对象身份步骤仍拒绝，不能用于生产 Save/Save As；W4 无生产会话消费者、真实写入成功回执、自动保存/冲突重载/10 秒磁盘恢复/资源迁移。独立架构审查记录该路径需平台专用 `aline-source` 能力及 macOS 文件/目录同步与权限取证；当前无依据绕过拒绝点。生产保存仍关闭，Windows/Linux/Intel Mac 及断电保证未测。详见 `openspec/changes/archive/2026-11-23-qmd-w4-persistence-recovery/tasks.md`、`design.md` 与本地 `logs/validation/m2-editable-core/2026-11-17-wrap-up.md`。

**2026-11-19 W4 4.2 状态（V-08 仍未通过）：** 4.2a 已落地临时资源根、按文档隔离的资源目录、另存为迁移、引用存活与清理及生产临时资源读取源，其 crate 内测试已覆盖迁移、清理与“引用中不删除”等无头验证。4.2b 已接线首次保存/另存为窗口动作与目标选择、生产恢复运行时与启动扫描、逐文档恢复面板和恢复专用内存文档构造器。已覆盖：启动扫描只列出 `Active` 且有最新完整代的记录，损坏/未知/阻塞项只报告不提供动作；恢复与丢弃均逐文档、无批量入口；丢弃需二次确认且只在 `RecoveryStore::discard` 返回 `Retired`/`AlreadyRetired` 后移除，`Deferred`/错误保留记录并反馈；恢复失败保留记录；恢复文档默认无自动保存与恢复挂接，首次关联成功后才授予路径代次并布防恢复；内嵌资源写回临时根后可读，目标内容冲突时失败关闭。未测：真实 GPUI 窗口渲染/焦点/点击与菜单、面板、选择器操作链，真实平台计时/线程切换，跨进程竞争与断电保证，以及 Windows/Linux/Intel Mac；V-08 整项仍未通过，真实窗口交互证据留 M2 5.2。

**2026-11-19 W4 5.4 逐项核对（V-08 仍未通过）：** 按 PRD AC-05/06/10、V-08 分项与架构 §7/§13 逐项核对，本 change 的无头与真实 macOS 文件回归覆盖保存协调器（回执/基线/旧失败不覆盖新成功）、1 秒防抖自动保存（注入时钟）、外改/冲突四出口与可撤销重载、10 秒独立恢复（注入时钟、临时图片可读、恢复不改源文件）以及首次保存/另存为资源迁移与失败回滚；`checked_replace` 8 项真实文件回归覆盖同 size/mtime 外改、ACL/xattr/mode 迁移与失败关闭。未测：真实 macOS 中文 UI 的打开→输入→保存→关闭→重开、组合等待、菜单与面板操作链（5.2，当前会话 `CGSSessionScreenIsLocked=true`）；目录同步失败故障注入、并发读者中间态、掉电/网络卷保证、Windows/Linux/Intel Mac（2.2）。受检替换的写前检查与 `renameatx_np(RENAME_SWAP)` 不是跨进程 CAS，不能据此声明 V-08 或任一 AC 整项通过。

产物：文件树拖拽源/目标、目录移动、跨卷/外部拖放、冲突/取消/权限失败、回收站不可用、打开文件移动时的保存与关联行为。文档路径、图片预览和资源引用的同步需有实际样例；不能静默覆盖重名目标或破坏源文件。

按已确认 UI-05 验证“移动到…”键盘目标选择与拖动共用工作区内校验/影响提示，覆盖取消、无效目标、自身/后代、重名、权限失败及资源引用同步。按 UI-06 验证关闭工作区仅退出该窗口文件夹上下文，保留 Markdown/图片标签及输入/选区/历史/恢复材料，不触发逐 tab 询问，不影响其他窗口；待恢复根记为空，未随后使用新工作区时常规启动不恢复旧根。不借此重置侧栏布局字段，后续关闭标签仍按 FILE-08 保护。

未命名图片临时目录以文档身份隔离；首次保存/另存为按资源设置复制并更新引用。验证保存取消、复制部分失败、磁盘写入失败、恢复后未保存、路径变化、撤销仍引用临时图片、多次保存/另存为等情况。恢复记录和临时图片共同保留，清理遵循 PRD 状态表并验证不早删、不互删。

文件关联样例验证仅注册 Markdown 打开候选并提供系统选择指引，不出现应用内设默认按钮或自动更改 OS 默认。权限复制故障注入需区分明确 Unsupported/ENOTSUP 与其他权限错误；只有前者且临时文件创建/替换访问语义经平台证明安全时才继续，否则停止并保全原文（V-01/V-08）。异常恢复只逐文档恢复/丢弃，不出现全部丢弃动作。通用 UI 命令不新增 catch 隔离边界，验证依现有受检事务与拒绝零副作用契约。自动保存前版本检查与外部冲突、重复进程转交、逐 tab 保存询问均需集成用例；本地无修改自动重载，有冲突暂停自动保存并提示。按已确认 TA-02 验证自动重载与“载入磁盘”均可撤销：Undo/Redo 仅改内存，磁盘基线不回退，恢复旧内容正确判脏并提示、暂停自动保存且不覆盖磁盘；显式保存/另存为成功或重做回基线后恢复正常自动保存策略，重做回基线恢复未修改，后续保存仍检查外改版本。按 ED-01，手动保存/另存为在组合期进入可取消等待，平台确认/取消后再取当前快照；覆盖确认、磁盘版本与资源计划在实际执行时重新检查。覆盖“等待期间继续更新候选、取消请求、平台取消组合、路径/目标变化及关闭”的交错，确认不会提前写候选、丢输入或把取消报成保存成功。

时点：M2 前形成身份与保存设计；M2 出口验证单文档保存/自动保存、外改与可撤销重载、10 秒恢复及未命名临时图片的最小安全闭环，覆盖取消/失败与恢复图片可读；M4 完成完整资源迁移链路，M5 完成文件树与多窗口回归。最小闭环不能后置 M4/M5，完整矩阵也不能由 M2 最小用例代替。对应 FILE-02～09、SAFE-04～08、IMAGE-07～08、AC-05～07/10/15/18/20。

由 [Splat 文件链路差异](./splat-study.md#6-文件保存保真外改依赖与测试)补充反例（**未执行**）：外部文件在检查间隙被同尺寸改写、时间戳不变/不可读、刚完成自身保存后再外改，以及本地草稿/组合尚未写入 Buffer 时触发检查。使用受控文件服务/故障注入并辅以实际平台文件操作，记录内容基线、工作版本、检查及写盘顺序；通过条件是按当前工作内容判冲突、写前重验磁盘版本，不以 mtime/size 或通知缺失证明未变，不丢本地输入；重载依 TA-02 可撤销且不清旧历史，磁盘基线不随 Undo/Redo 回退。BOM、混合行尾多数/平票、无末尾换行另做字节对照，未修改仍返回原 bytes，不继承 Splat 的混合行尾保持策略。

**2026-11-05 保存/恢复分离核对点（方法采纳，未执行）：**验证 1 秒自动保存与 10 秒恢复快照是独立目标、独立状态：自动保存只写用户文档，恢复先入内存且不覆盖磁盘；恢复快照写应用管理的独立目标，不以文档旁 `.bak`/`.corrupt-*` 副本作为恢复手段。写入按同目录临时文件 → 写完 → 同步 → 平台受检替换 → 按平台同步目录/处理权限核对，写前检查磁盘基线；失败保留原文件、内存与恢复材料，恢复写失败单列诊断。原子替换/目录同步只按平台实测说明保证范围，不称为跨进程 CAS。M2 最小闭环仍须覆盖 SAFE-04/05/07/08 与本项既有故障矩阵。

**2026-11-19 真实窗口打开/关闭分项（V-08 仍未通过）：** 同一真实窗口运行完成「启动面板打开 → 中文组合输入 → 撤销 → `cmd+w` 关闭 → 采样落盘 → 关窗」：`final.tsv` 与 `source-after.bin`/`stored-after.bin`/`disk-after.bin` 均为 440 字节且与基线相等，`disk_equals_source=true`，夹具 sha256 未变；关闭 guard 与应用侧证据落盘链路可复核。**未覆盖：** 保存/另存为落盘、1 秒自动保存、同尺寸外改四出口、可撤销重载、10 秒恢复与恢复图片可读，以及组合等待与保存交错；Windows/Linux/Intel 未测。因此不据此勾选 W4 5.2，也不把 V-08 写成通过。证据 `logs/validation/m2-editable-core/2026-11-19-native-run/m2-20/`。

**2026-11-20 真实窗口恢复保存链分项（V-08 仍未通过）：** 同一 macOS 中文会话取得「组合未提交 → 独立 10 秒恢复代真实写盘 → SIGKILL → 启动面板逐文档恢复 → 恢复后继续组合 → 首次保存经系统保存位置选择器关联新目标 → 关联后自动保存 → 关闭采样 → 显式丢弃 → 新进程重开」证据：恢复代 `source.utf8` 105 字节（夹具 103＋未提交 `ni`），`baseline.bytes` 与夹具 sha256 相同；恢复只入内存，夹具字节/mtime 不变、记录未消费；首次保存选择 `recovered.md` 后写入 108 字节；关联后不再按保存键，组合提交后约 1 秒（采样等待 0.833 秒）自动保存更新为 111 字节；`cmd+w` 关闭采样包 `source-after.bin`/`stored-after.bin`/`disk-after.bin` 与磁盘目标均为 111 字节、`disk_equals_source=true`；显式丢弃二次确认后恢复代清空且目标不变；新进程重开采样首条 111 字节、`undo_depth=0`、源/盘字节一致。该轮同时修复文件面板导航驱动（系统面板服务窗口改由 System Events 前往文件夹并写路径字段），失败轮保留在 `run-1`。**未覆盖：** M2 最小临时图片真实可读、组合等待与保存/恢复交错、文件被删除、断电/网络卷保证、Windows/Linux/Intel；`renameatx_np(RENAME_SWAP)` 仍非跨进程 CAS。因此 V-08 与 AC-05 整项仍不通过。证据 `logs/validation/m2-editable-core/2026-11-20-recovery-save-chain/run-2/`。

**2026-11-20 真实窗口组合等待保存/恢复分项（V-08 仍未通过）：** 同一 macOS 中文会话使用微信输入法拼音，经「文件 → 保存」/「文件 → 取消等待保存」真实菜单动作（System Events 点击，绕开组合期被输入法消费的 `Cmd+S` 和弦）取得 ED-01 等待/取消与交叉证据：组合期保存进入等待（应用侧采样 `wait=pending`/`save=waiting-for-composition`），等待中继续输入候选 `ni`→`ni'hao` 磁盘不变，空格确认后等待结算写盘 100→106 字节；组合期菜单保存后取消等待留下 `wait=cancelled`，取消等待与 Escape 取消组合都不写盘；再次组合后不按键 11 秒，等待保持且独立 10 秒恢复代发布——`source.utf8` 为当前磁盘基线 106 字节在位置 20 单点插入未提交拼音 `hao`（109 字节），`baseline.bytes` 与磁盘一致；提交候选后等待结算写盘 109 字节；关闭采样 `source-after.bin`/`stored-after.bin`/`disk-after.bin` 与磁盘目标均 109 字节、`disk_equals_source=true`，干净关闭后恢复存储无 Active 完整代。失败轮 `run-1`（恢复代按末尾追加比较）、`run-2`（新进程激活瞬时未取得前台，含 `run-1` 遗留恢复代归档）、`run-3`（无组合时 `composition_len` 空串被终态断言误判）保留。**未覆盖：** M2 最小临时图片真实可读、等待期的目标/路径变化与关闭交错、断电/网络卷保证、Windows/Linux/Intel；`renameatx_np(RENAME_SWAP)` 仍非跨进程 CAS。因此 V-08 与 AC-05 整项仍不通过。证据 `logs/validation/m2-editable-core/2026-11-20-composition-wait/run-4/`。

**2026-11-20 真实窗口组合等待 × 关闭交错分项（V-08 仍未通过）：** 组合 `ni` 经「文件 → 保存」进入等待后点击窗口关闭按钮，窗口保持存活、磁盘 109 字节不变（`wait-close-proof.json` `window_survived=true`），随后空格提交候选，等待结算写盘至 112 字节；关闭采样 `source-after.bin`/`stored-after.bin`/`disk-after.bin` 与磁盘目标均 112 字节同一 sha256、`disk_equals_source=true`/`disk_equals_stored=true`，干净关闭后恢复存储无 Active 完整代。等待期的目标/路径变化仍未覆盖；M2 最小临时图片真实可读、断电/网络卷保证、Windows/Linux/Intel 仍未测。因此 V-08 与 AC-05 整项仍不通过。证据 `logs/validation/m2-editable-core/2026-11-20-composition-wait/run-5/`。

**2026-11-20 真实窗口删除目标分项（V-08 仍未通过）：** 同一 macOS 中文会话取得「删除磁盘文件后本地继续编辑」证据：100 字节基线夹具（sha256 `41b02b6e…a269649`）打开后块内输入 `Z` 变脏（采样 `draft_len=1 draft_hex=5a`），删除磁盘目标（先留存字节副本），`Cmd+S` 保存冲突并触发静默检查——缺失态冲突面板 0.241 秒呈现，AX 仅启用「重试检查磁盘」「收起冲突提示」，「载入磁盘内容」「确认覆盖磁盘」禁用（面板标题自绘、不在 AX）；暂停期 2 秒内文件未被重建；「收起冲突提示」后采样保持 `save=conflict`/`autosave_paused=true`，重新激活窗口 0.314 秒重现；目标仍缺失时重试保持面板，恢复基线字节后重试解除；随后自动保存把本地文本 101 字节（基线单点插入 `Z`，位置字节 11）写盘，`Escape` 封口待定组（采样 `text_len=101 draft_len=0`）后 `Cmd+W` 关闭：`source-after.bin`/`stored-after.bin`/`disk-after.bin` 与磁盘目标均 101 字节、同一 sha256，`disk_equals_source=true`/`disk_equals_stored=true`；关闭后恢复存储无 Active 完整代。失败轮 `run-3`/`run-4`/`run-5`（`Left` 未结算草稿导致关闭包 `source_len < stored_len`）与 `run-1`/`run-2`（标题 AX 断言、瞬时 `app_not_found`）保留在同目录。**未覆盖：** M2 最小临时图片真实可读、组合等待与保存/恢复交错、断电/网络卷保证、Windows/Linux/Intel；`renameatx_np(RENAME_SWAP)` 仍非跨进程 CAS。因此 V-08 与 AC-05 整项仍不通过。证据 `logs/validation/m2-editable-core/2026-11-20-external-missing/run-6/`。

**2026-11-20 真实窗口组合等待 × 目标变化/关闭分项（V-08 仍未通过）：** 组合 `ni` 经「文件 → 保存」进入等待后（磁盘 110 字节不变），经 System Events 点击「另存为…」：动作送达应用但未打开系统保存位置选择器（`wait-target-proof.json` 中可设置文本字段 0、保存类按钮为空；菜单项 `enabled` 在未展开菜单上观测为 true，不作为判定依据），磁盘与保存目标均不变；空格提交候选后等待仍结算写原目标 110→113 字节，证明等待期目标未被更换。另在等待中点击窗口关闭按钮，窗口保持、磁盘 113 字节不变，提交后结算 113→116 字节；关闭采样 `source-after.bin`/`stored-after.bin`/`disk-after.bin` 与磁盘目标均 116 字节同一 sha256、`disk_equals_source=true`/`disk_equals_stored=true`，干净关闭后恢复存储无 Active 完整代。失败轮 `run-6`（关闭按钮点击后输入法回到直接输入态）、`run-7`（菜单未展开时 AX `enabled` 观测矛盾）、`run-8`（证据读取器解包缺陷）保留。**未覆盖：** 外部重命名/移动目标、M2 最小临时图片真实可读、断电/网络卷保证、Windows/Linux/Intel；`renameatx_np(RENAME_SWAP)` 仍非跨进程 CAS。因此 V-08 与 AC-05 整项仍不通过。证据 `logs/validation/m2-editable-core/2026-11-20-composition-wait/run-9/`。

**2026-11-20 W4 2.2 替换后同步失败分项（V-08 仍未整项通过）：** 在真实文件上以 macOS `renameatx_np(RENAME_SWAP)` 完成替换，仅在既有 `publish_with` 的 `sync_parent` 接缝注入 `PermissionDenied`，取得「已替换但持久性不确定」的完整事实：回执目标路径、被替换版本 2、新版本 3、冻结字节 `changed\n`、`ReplacementDurability::Uncertain(PermissionDenied)`、`ReplacementCleanup::Removed` 齐全；`into_baseline` 回读与目标路径实际字节均为已发布字节，staging 不存在，目录同步只在交换后尝试 1 次。宿主侧 `PublishedUncertain` 保留新旧双基线并以 `CloseBlocker::PublishedUncertain` 阻断关闭。外改竞争窗口由真实文件回归覆盖：观察后同字节异 inode、权限迁移后目标改写、观察后换名、最终窗口同尺寸原地改写，均拒绝发布或 swap 后回滚并保留目标/staging。**边界：** 实际 APFS 目录 `fsync` 未失败（平台探针返回 0），失败在既有代码接缝注入，未做 OS 级故障注入；未新增依赖/unsafe 或生产故障钩子；`RENAME_SWAP` 仍非跨进程 CAS；断电/网络卷、case-sensitive APFS、并发读者中间态与 Windows/Linux/Intel 未测。因此 W4 2.2 按此勾选，V-08 与 AC-05 整项仍不通过。

**2026-11-22 真实窗口图片迁移分项（V-08 仍未整项通过）：** macOS arm64 已从播种的恢复代恢复临时 PNG，取消首次保存后仍保留文档；占用资源目录导致复制失败时，未写 Markdown 目标，临时图片、原文档和恢复代均保留。解除阻断后首次保存改写临时引用；跨目录另存为后，两个 98 字节 Markdown 的相对引用各自指向同字节、可独立解码的 PNG，关闭采样源码、存储与新磁盘目标逐字节一致。证据 `logs/validation/m2-editable-core/2026-11-22-image-migration/run-1/`。此轮覆盖 M2 最小图片保全，生产插图入口及完整 AC-10 仍无端到端证据；其他平台保留未测。

**2026-11-22 M2 保存整合复核（V-08 未整项通过）：** 真实窗口复验恢复文档首次保存、跨目录另存、下一次保存建议和取消。窗口标题、默认目录与建议文件名随成功关联同步。图片迁移实际改写源码后，阅读投影回到当前版本，可直接点击正文开启新的中文组合。关闭三方采样一致。M2 最小图片取消、失败保全已覆盖；生产插图入口、完整 AC-10、断电及网络盘未验收。Windows、Linux、Intel Mac 本轮未测。证据 `logs/validation/m2-editable-core/2026-11-22-task-5.3/`。

**2026-11-20 真实窗口恢复图片可读分项（V-08 仍未整项通过）：** 因 M2 无生产图片插入入口，先由 crate 内 `#[ignore]` 播种测试经生产恢复编码器在隔离 HOME 写入一条含内嵌 1×1 PNG 的完整代（document `0000000000000064`、generation 1、locator `aline-temp:00000000000000a1/00000000000000b2.png`、source 117 字节、PNG 70 字节），再以真实 `target/debug/aline` 与该 HOME 启动取得：「启动面板仅列一条完整代并提供恢复/丢弃 → 点击恢复，窗口标题 `origin.md` → 临时根按记录物化图片，独立解码为 1×1 RGBA PNG（首像素 `[255,0,0,127]`）且与记录资源同 sha256（`c414cd0e…`）→ 原夹具 38 字节 sha256（`9a89cc7e…`）恢复前后不变 → 首次 `cmd+w` 关闭，关闭采样 `session.tsv` 源码 117 字节与记录全文一致、`source-after.bin`/`stored-after.bin` 同源 sha256、`disk-after.bin` 为原夹具，`final.tsv` `disk_equals_source=false` → 关闭清理删除临时图片，面板只剩丢弃 → 丢弃二次确认清空恢复代、夹具不变 → exit 0」。**边界：** 记录内容由生产编码器播种（test-only 入口），真实链路为启动扫描、面板、恢复、物化、关闭清理与丢弃；不含应用内插图→首次保存/另存为的资源与引用一致及取消/失败保留临时资源（AC-10 其余分句仅有无头用例）。失败轮 `run-1`（关闭前读取仅在关闭时落盘的 `session.tsv`）保留。**未覆盖：** 外部重命名/移动目标、断电/网络卷保证、Windows/Linux/Intel；`renameatx_np(RENAME_SWAP)` 仍非跨进程 CAS。因此 V-08 与 AC-10 整项仍不通过。证据 `logs/validation/m2-editable-core/2026-11-20-recovery-image/run-2/`。

**2026-11-23 混合行尾双模式保存重开补证（V-08 仍未整项通过）：** 同一次脚本串行两进程：BOM 与 CRLF 多数派混合行尾文件经真实查找/Unicode 编辑/双模式续输后保存；编辑源码 155 字节保留混合行尾，存储/磁盘 159 字节重放 BOM 与 CRLF 多数派。重开源码 156 字节，存储/磁盘仍为 159 字节且双模式零历史、revision 0；`disk_equals_source=false` 来自合法 BOM/行尾表示差异，`disk_equals_stored=true`，不要求三者物理相同。两阶段唯一 `truncated=false` 尾标记、自然退出 0，恢复存储无 Active 完整代，输入源恢复。证据 `logs/validation/m2-archive/2026-11-23-exit-native-run-4/`。与既有保存/恢复/资源分项合并支持 M2 最小出口；完整生产插图/AC-10、clean 自动重载两个历史入口同次原生链与断电/网络盘仍保留后续。

**2026-11-26 M4 生产插图入口分项（V-08 仍未整项通过）：** macOS arm64 中文会话，命名文档 `notes.md`（基线 30 字节）经真实文件面板打开并切源码视图，`Cmd+A` 全选后粘贴由 osascript 写入的 136 字节 PNG（写后把剪贴板 PNG 数据读回文件，与源文件逐字节一致）：正文提交相对引用 `![pasted](./assets/pasted.png)`，资产写入文档目录 `assets/pasted.png`，与剪贴板同 sha256（`1bc8d825…`）；`Cmd+Z` 撤销引用后文本回基线且已发布资产保留（IMAGE-08），`Cmd+Shift+Z` 重做恢复引用；`Cmd+S` 后磁盘文档 30 字节等于引用文本，关闭采样 `final.tsv` `disk_equals_source=true`/`disk_equals_stored=true`，M1 只读取证 `document_closed=true`，`source-after.bin`/`stored.bin`/`disk-after.bin` 均为引用文本；编辑后 `source_bytes_equal=false`/`disk_bytes_equal=false` 是相对打开时基线的预期差异。**未覆盖：** 未命名文档插入（应用尚无「新建」命令，无生产 UI 入口，只由文档层测试覆盖）、真实 Finder 拖拽（拖放适配器仅单测）、绝对图片目录设置（无设置页入口，归 5.4）、写入中途失败/冲突与在途/历史引用故障的真实窗口注入（仅文档层测试）、断电/网络卷、Windows/Linux/Intel。失败轮 `run-image-insert-1`～`run-image-insert-7` 保留。因此 V-08 与 AC-10 整项仍不通过。证据 `logs/validation/m4-plugins-and-themes/2026-11-26-task-3.2/run-image-insert-8/`。

**2026-12-03 M4 6.2 资源链路复跑分项（V-08 仍未整项通过）：** macOS arm64、简体中文、2×，隔离配置与隔离主题根，命名文档粘贴 PNG 的完整资源链路复跑通过：`image_insert-round2` 取得相对引用 `./assets/pasted.png`、资产与剪贴板 sha256 一致（`1bc8d825…`）、撤销只撤销引用且已发布资产保留、重做恢复引用、保存后磁盘文档等于引用文本、关闭后 source/stored/disk 三包逐字节一致（`equal_reference: true`）；`body_media-round2` 另取得关闭后 source/stored/disk 三包与磁盘逐字节一致（sha256 `dce87b4f…`）、进程自然退出 0。该轮不引入新的写入路径，只复跑既有命名文档链路。**未覆盖：** 未命名文档插入、首次保存/另存为、写入中途失败与冲突、真实 Finder 拖拽、绝对图片目录设置、文件树拖拽与跨卷/外部拖放、回收站不可用、多窗口路径回归与断电/网络卷保证，Windows/Linux/Intel 未测。因此 V-08 与 AC-10 整项仍不通过。证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-6.2-native/`。

**2026-12-05 M5 6.5 系统回收站分项（V-08 仍未整项通过）：** macOS 27.2.1（26B131）arm64、简体中文、2×、960×672 点窗口，使用隔离 HOME 与临时 APFS 卷复跑 `python3 scripts/drive_m5_trash.py`，11 项断言通过。脏文档在确认前拦截，确认列出目录及两份打开文档；取消保留原件和标签，只读父目录触发系统回收站拒绝，原文件字节和身份不变。成功后目录从工作区消失，卷内 `.Trashes` 的目录和两份文件保持原身份与字节；两个标签分别显示磁盘缺失及各自内存正文。两个恢复代仍可读，删除前后 11 个恢复文件的哈希一致。驱动在核对后只清理本次回收条目。`cargo test --locked -p aline-ui trash` 的 13 项测试及 macOS 适配器路径拒绝单测通过。早期驱动的输入命中及截图采样失败保留为失败记录。本次只覆盖该平台、缩放和 APFS 夹具，Intel macOS、Windows、Linux 与其他卷未测，AC-06/18 与 V-08 整项状态不变。证据 `logs/validation/m5-application-shell/run-vt_vpxru/`。

**2026-12-05 M5 6.6 生产图片资源分项（AC-10 当前环境、V-08 仍未整项通过）。** macOS 27.2.1（26B131）arm64、简体中文、2×、960×672 点窗口，以隔离 HOME 运行 `python3 scripts/drive_m5_image_resources.py`，17 项断言通过。后台 B 与未命名 A 经系统剪贴板分别插入一张和两张 PNG，资产逐字节匹配独立夹具。A 的两条临时引用生成完整恢复代，实窗收起编辑块后显示两图。取消首次保存位置选择保留材料。占用全部 Markdown staging 候选时，两图正常复制，但文档未发布，已有 staging、临时图、恢复内容及 B 均保全。解除阻断后重试首存成功，引用更新为 `./assets/`。另存为时占用排序靠后的目标图，复制失败只撤回本次生成的资产，原文、原图和占用文件不受影响。解除占用后跨目录另存得到物理独立的资产。经文件树重命名后，原生标题与活动标签同新路径，磁盘文件身份与字节保留。撤销引用改写重新显示两张临时图，并写出关联新路径、含原图字节的新恢复代。重做后恢复相对引用，关闭 B 后 A 的历史图片、双方文档和资源均可读。证据 `logs/validation/m5-application-shell/run-2_6aoir8/`。早期实窗发现移动后标题仍保留旧名，已修复活动文档和活动图片的标题同步。活动图片旁证核对了重命名后的原生标题、标签路径、文件身份及字节，2 项通过，见 `logs/validation/m5-application-shell/run-jcekb1t4/`。文档层 315 项通过、2 项忽略，路径更新 3 项通过。未测其他平台、缩放、卷及断电故障，本次结论限定为 AC-10 的 M5 样例。

## V-09 · 视觉尺寸、默认值与平台状态

**2026-12-30 · 输入焦点与借还（分项）。** 同 V-01 本机环境。查找与右键菜单出现时正文活动光标隐藏，分别 Escape 返回后键入 1、2，保存位置连续。切到空标签再关闭，原文档可直接续输；双窗口的按键、外改与保存未串写。首次复测发现后台封口或组合确认引发重新解析时，当前行有时会被置顶，修复及复测见下。见 `light/find-*`、`light/menu-*`、`light/tab-return.png`、`light/seal-away.png` 和 `dark/external-*`。截图为激活后首次采样，未逐帧测量系统合成时延。上述条目均不改变 V-01/04/07/09 整项与三平台发布结论。

**独立复核后复测。** 同机另开隔离的深色窗口。点击空单元格与相邻右对齐单元格分别落在 405 和 408，点击脚注前“文”字右半未触发跳转。带未封口草稿点击另一段续行首，重解析后插入点仍显示在所点行首（源码 160），下一次输入落在“九”和“十”之间。再次跨块后立即打开查找，9 只进入查询框，保存的正文中未新增 9。见 `review/empty-cell.png`、`right-cell.png`、`footnote-before.png`、`cross-wrap.png`、`cross-find.png` 与同目录日志。此取样没有强制异步回执晚于借焦点，回执不再调用聚焦的约束另由代码复核。

**2026-12-30 · 后台提交保留视口（分项复测）。** 同 V-01 的 macOS arm64、中文 2× 环境，两个隔离的 960×640 点原生窗口。滚动后在视口中部输入并切窗，再激活原窗口。按 1366×911 截图的正文前缀区域（横坐标 410～495）逐行比较切窗前、失活后、返回时的字形纵向范围。
- 浅色 Visual 第 11 段输入 8，三次均在 y=510～529。深色 Source 第 10 段输入 7，三次均在 y=526～543，回窗直接输入 6，保存文件含“正文第10段 76”。两个窗口分别有 10、9 行可比，所有行纵向范围一致。
- Visual 第 20 段输入 5 后滚离草稿，点击第 31 段，视口仍从第 25 段开始。第 31 段调起微信输入法 zhongwen 候选并切窗，平台提交拼音原文，三次采样第 31 段均在 y=579～597，10 行纵向范围一致。结果只覆盖这些样本和采样时刻，未做逐帧合成时延验证。
- 证据在 `logs/validation/stabilize-editor-caret-and-focus/` 下的 `steady/`、`steady-source/` 与 `viewport-lines.log`。截图取 `before/away/return`、`retarget-result`、`candidate/candidate-away/candidate-return`。主动导航、队列替换、过期投影、滚离后跨块另有无头回归。

**2026-12-26 · M7 主窗口与编辑命令分项。** 当前 macOS arm64、简体中文、2×。用《春日笔记》在 1220×800 和 680×700 对照 legacy 原型与原生窗口。原型保留模拟系统菜单和示例树，原生使用平台装饰，按 UI §4.1/10.5 排除原型独有操作。侧栏与标签改为同顶，标题线收进正文列。设置改为全高左导航和右侧标题栏。原始窗口图与日志保留在 `logs/validation/m7-ui-and-feature-polish/`。

- `scripts/drive_m5_tab_strip.py` 在原生窗口核对侧栏与首标签同顶、同名路径、长名、脏标记和自动保存、后台标签关闭、列表、全关及 380×600 窄窗键盘切换。回绕后的首标签位于文档列左界。记录见 `logs/validation/m5-application-shell/run-rpn40z79/`。
- `scripts/drive_m5_workspace_sidebar.py` 核对文件树与大纲切换、固定树头、键盘展开、长列表滚动与定位、图片大纲提示和拖宽等 15 项。树行宽度从 249 变为 313，见 `logs/validation/m5-application-shell/run-rqub5487/`。在长文首行及滚动后的第 23 段分别组合拼音，微信输入法候选窗纵坐标从 278 移到 610。两次 Escape 后文件与原样本逐字节一致。
- 可视化模式选择“正文”，工具栏粗体后保存得到 `**正文**`，一次撤销后保存与原夹具字节一致。在窄窗从溢出菜单用方向键和回车打开链接对话框，取消后未插入链接。独立审查指出查找焦点和源码模式下的门控差异，本轮按编辑能力补充拒绝原因。
- 正文图片用 `scripts/generate_m6_v05_fixtures.py` 的纯色样本复核。120×64 可见，损坏内容和 4097×4096 超限图片保留各自的替代文字。独立图片标签可适应窗口。状态栏保持原有统计口径，光标字符列仍待 V-07，不从网页的行列值推导。
- `scripts/drive_m5_move_entry.py` 的 12 项真窗检查覆盖拖放提示、成功移动、取消、重名、权限失败与键盘移动一致性，见 `logs/validation/m5-application-shell/run-97cp1e8j/`。查找框首次聚焦时格式和导出组置灰，退出恢复。源码模式下四项可视化行内操作置灰，链接仍可用。跨标签打开新文件后原段落菜单撤销，两份夹具内容未变。快速主题弹层、设置导航与插件分区已检查。
- 工程复核通过 fmt、Clippy、工作区测试（1,886 通过、4 个标记忽略）、双语目录、依赖图（all 与 macOS arm64 场景）、lint、安全、公共边界和 OpenSpec 严格校验。侧栏夹具最初因临时目录含符号链接而触发主题目录保护。独立启动对照中，未解析路径时未落地主题，解析后生成 4 份内置主题。两项窗口驱动均改用真实目录，生产路径保护保持不变。
- 本次样本不冻结视觉参数，不代表其他平台、其他缩放、完整 V-07/V-09、M6 正式出口或 V1 发布通过。

**2026-12-25 · M6 外观设置。** 排版覆盖控件已移到主题配置之前，已导入主题的预览按钮保留固定高度，无需先打开大图。状态测试见 V-04，本轮未在原生窗口复核排版、图像和键盘焦点。

**2026-12-06 M5 8.2 中文实窗键盘分项（V-09 仍未整项通过）。** macOS 27.2.1（26B131）arm64，原生截图实测 2×，常用窗口 960×672 点、窄窗口 420×580 点。隔离 HOME 执行 `python3 scripts/drive_m5_keyboard.py`，13 项断言全部通过。四标签在窄窗两向回绕时揭示首项及长名末项，且右侧新建及列表按钮仍在窗内。文件树由 Shift-Tab 定位树头，Enter 收起目录。Shift-F10、方向键和 Enter 从树菜单进入“移动到…”，Escape 取消不改源文件或目标目录，回到原树行后可直接重新打开菜单。原生文件菜单名称、顺序与门控另见 M5 3.5 的 `logs/validation/m5-application-shell/run-wrxic0dm/`，键盘移动成功与磁盘结果见 M5 6.4 的 `logs/validation/m5-application-shell/run-ru5ioi6e/`。

设置页快捷键一览实显关闭设置、正反向焦点键，Escape 关闭弹窗并回到触发按钮。逆向环回末项时，焦点描边可见，工具栏标题与侧栏选中均到代码高亮。正向进入原先在视口外的语言控件时，焦点描边可见，两处均归通用。公式颜色确认控件在两向切换前均被滚至 y=3326 点，窗口可见范围为 y=158～830 点。Tab、Shift-Tab 聚焦后控件都出现在 y=793 点，焦点描边可见。Enter 确认写入 `#19a8d1`，再编辑后经取消键按 Enter，持久化值仍为 `#19a8d1`。PDF 页边距确认、取消与主题说明也接入同一几何上报，实窗内联取证使用公式颜色。修复前，环回时末项 AX 框起点 y=3582.5 点，已出窗口，Enter 却能重置隔离配置中的代码高亮。原对照 `logs/validation/m5-application-shell/run-_zd_lw5g/`，早期视觉分区偏差 `logs/validation/m5-application-shell/run-irwbz8hv/settings-wrap-backward.png`。

Cmd+F 将输入送入查找框，Escape 还给原源码选区。应用内切换语言并切回中文后，草稿与选区保留，替换及撤销均作用于原标签，磁盘字节不变。Cmd+W 保护中间脏标签，Escape 保留草稿与选区。明确选择放弃后，右邻 `right.md` 被选中，无需点正文即可继续输入。实窗证据 `logs/validation/m5-application-shell/run-afddzoz3/`。中英 catalog 的键集、占位符和直接文案守卫均通过，证据 `logs/validation/ui-catalog/run-uji3u_u9/` 与 `logs/validation/ui-catalog/run-5jolakly/`。本分项只覆盖上述键盘链，其他系统、缩放、完整主题矩阵和真实输入法组合不计入本轮。另用带尾随换行的多行源码探测 Cmd+A 后键入，截图只有末行光标且正文未变，两次投递均未得到工具确认，原因待 V-07 单独定位，见 `logs/validation/m5-application-shell/run-mtv93x1k/`。

**2026-11-03 M1 启动语言分项（历史，裁决前）：** `aline` 通过锁定 `sys-locale@0.3.2` 读取 macOS 首选语言列表首项，中文/英语选择双语内嵌 catalog；首项缺失或不支持时回退英语并在窗口显示说明。实际 macOS 首选项最初为 `zh-Hans-CN`；临时把系统 `AppleLanguages` 偏好改为 `en-US` 后，以当前用户默认启动参数运行原生 app，窗口标题为 “Aline”，空状态为 “Open a Markdown document to start reading.”，见 `logs/validation/m1-single-window-readonly/2026-11-03-continue-02/catalog-en/english-empty-window.png`。测试后恢复 `zh-Hans-CN`；`AppleLocale` 为 `zh_CN`，provider 依据首选语言列表而非 locale 字段。当前截图是在回退提示接线前取得；正常英语文案相同。catalog 正反例与启动语言映射/空列表回退测试已运行，当前新增 catalog keys 的专项复跑待记录。此分项不表示完整 V-09/AC-15 通过。按[决定 §24](./decisions.md#24-2026-11-03-验证取证只做中文)，后续该分项复跑只核对中文启动，英文观测不再作为必需步骤。

**2026-11-03 M1 主窗骨架分项（部分，非 V-09 整项通过）：** 按 UI §4.1 的原型对照实现工具栏行 44px、内容区 `flex_1`、状态栏行 28px 的三段主窗。内容列按 border-box 880（含左右各 56，文本宽 768），首末行垂直留白 40/100，窄窗 ≤900 取 28/30/80、≤600 取 20/24/60，正文 16px/行高 28（16×1.75）；这些仍是实验候选，未冻结。代码侧实际取得：`geometry.rs` 为唯一几何数值源（`rg` 仅一处定义），5 例几何边界、5 例统计口径、12 例只读布局、9 例只读文档测试通过，`cargo test -p aline-ui --lib` 61 passed/1 ignored；完整 workspace 门禁、`check_workspace.py` 与 engineering/lints/safety/public-api 检查全部通过，证据 `logs/validation/m1-single-window-readonly/2026-11-03-continue-04/`。工具栏只渲染品牌区与文档打开时的“编辑模式”组，状态栏只渲染字符数、行数、未就绪占位与模式标签，无文档态不显示统计。**未测边界：** 真实 macOS 窗口的三段顺序截图、模式按钮键盘焦点、统计 A→B 序列与未就绪/零值截图、双视图往返列宽对比、三档窄窗截图、中文界面裁切仍未取得；验证期间多数检查在会话锁定（`CGSSessionScreenIsLocked`）下进行，未尝试解锁或绕过。2026-11-03 会话解锁后仅补做 11.3：无文档态与打开 README 后的窗口品牌区截图、图标资源身份检查通过，证据 `logs/validation/m1-single-window-readonly/2026-11-03-continue-05/brand/`；该截图不替代其余 V-09 项。Windows 10/Intel Mac/Linux、显示缩放与完整主题/字体矩阵未测。本分项不表示 V-09、AC-15 或 AC-20 整项通过。

**2026-11-05 离屏视觉证据边界（方法采纳，未执行）：**若 W1 通过依赖准入与能力 spike，可用锁定 GPUI 的离屏窗口、模拟键鼠和截图补充 V-09；证据须与真实窗口截图分开命名、分目录，并记录 feature/平台/版本。离屏通过只说明离屏渲染路径，不证明真实窗口、IME、显示缩放、锁屏恢复或三平台行为；真实证据受阻时记录阻塞，不以离屏或原型截图替代。

**2026-11-06 M1 内容/导航/字体分项（部分，真实窗口）：** 只读内容行、表格单元格、五类 Alerts、灰色 Front matter/脚注/目录、公式/Mermaid/图片原文回退、目录与脚注主动导航、统一代码行号与常显行号、字体代次与失败反馈已接 GPUI 渲染；无头 `cargo test -p aline-ui --lib` 103 passed/1 ignored（内容 22、命中 9、布局 15、字体 5、阅读渲染 11；含 2026-11-06 复核、独立审查修复、脚注定义行键盘回跳与代码长行编号回归），内容测试在 6.1 复跑为 20 passed、脚注定义行回跳新增后 21 passed、代码长行编号回归后 22 passed。真实窗口已取得：五类内容夹具截图（Front matter/目录/行内样式/引用/列表/任务框/表格/代码/公式/Mermaid/图片/脚注回退）、目录两个同名「重复标题」分别跳转到源码偏移 17 与 4712（状态栏字符/行数不变）、脚注引用↔定义双向回跳与多引用回跳、替换文档后旧导航失效、完整 Tab 环（含两个灰色定义行）与定义行 Enter 回跳、打开等待取消后位置/统计不变；代码夹具另确认 `rust`/未知语言只读标识、行号含空行与两位数单行（修复行号栏宽度后）、长行不换行并在右缘截断、指针在代码块内时主纵向滚动不被困住，证据 `logs/validation/m1-single-window-readonly/2026-11-06-continue-06/content/`、`.../navigation/` 与 `.../code/`。**未执行：** 无标题文档空目录的真实截图、真实横向滚动交互（合成输入未使代码区水平位移；长行不换行/截断已观测，真实横滚留作残余边界）、中文回退/标点/emoji 观测、窄窗三档与双视图往返（会话锁定阻塞；双视图往返与窄窗三档后于 2026-11-06/07 补齐，见任务 13.2 与下段 13.3）；V-09 与 AC-15/20 仍只按分项记录，不整项通过。

**2026-11-07 M1 窄窗三档分项（真实窗口，非 V-09 整项通过）：** 在 960/900/600 × 672 三档窗口上打开 8085 B 长行夹具（与 `navigation-long.md` 逐字节相同，SHA-256 `7d687ddf…0352`），截图 `logs/validation/m1-single-window-readonly/2026-11-07-content-column/00～02-width*-long-line.png`，测量记录 `.../2026-11-06-continue-06/content-column/narrow-3widths.md`。正文左缘实测 90.5/32.5/20.5 pt，与 `content_metrics` 的 90/32/20 相差 0.5 pt（字形 bearing），档位内边距差 56/28/20 一致；600 pt 时长段落在「…来自导」后折行，第二行「航索引。」完整可见，首行右缘 553.5 pt < 正文右缘 568 pt，无横向溢出/裁切；900 与 960 为单行。1 MiB 夹具宽度调整中 `max_offset=1198024px` 不变、锚点 597947/597946/597898/597897 恢复（见 §5.3.3 证据）。回归 `cargo test -p aline-ui --lib --offline native_window::` → 69 passed/0 failed。**边界：** 仅 macOS arm64、scale 2、单一长行夹具与三档宽度；未覆盖显示缩放、主题包字体与跨平台；本分项不表示 V-09/AC-15/AC-16 整项通过。同次会话随后再次锁定（`CGSSessionScreenIsLocked=true`），7.2/15.2 的 14 项窗口基线矩阵未执行；停止前仅捕获无文档态 `logs/validation/m1-single-window-readonly/2026-11-06-continue-06/window-baseline/02-no-document.png`，锁定探测见同目录 `lock-state-2026-11-07.md`。

**2026-11-07 M1 主窗 V-09 十四项矩阵（真实窗口，非 V-09 整项通过）：** 会话解锁后按任务 7.2 执行 `python3 scripts/run_m1_readonly.py --suite window-baseline --output-dir logs/validation/m1-single-window-readonly/2026-11-06-continue-06/window-baseline`，exit 0（`passed: true`，14/14，`failures: []`；观测输入 `window-baseline/observations.json`，结果 `summary.json`/`summary.md`）。覆盖：无文档态（`03`）、5 MiB 加载帧（`12`，60 fps 抓帧第 12 帧「正在读取 Markdown 文档…」）、正常阅读（`05`，2857 字符/42 行）、非 UTF-8 读取失败（`04`/`24`）、打开取消（`11`，焦点归还打开按钮）、>4 MiB 回退源码（`13`，1778400 字符/10401 行与回退原因）、窄窗 900/600（`15`/`16`，实测正文左缘 32.5/20.5 pt，600 pt 折行后「航索引。」完整可见）、高 DPI scale 2 滚动与命中（`06` 与 `../hit/observations.md`）、长英文文件名（`17`，96 字符标题完整、状态栏 91 字符 7 行）、打开/双视图键盘（`07～10`，`m1-anchor restored source=636 row=4`）、大纲/脚注键盘（`18～22`，目录项 Enter `m1-navigate source=17 row=4`，定义行 Enter 回跳 `m1-navigate source=40 row=6`）、反馈键盘（`23`/`24`，错误条「文档不是有效的 UTF-8 文本。」、焦点环留在打开按钮）与中文界面（`catalog-chinese-2026-11-07.log`，`m1_window_catalog` 2 passed）。**边界：** 仅 macOS arm64、scale 2；AX 快照只暴露窗口与「打开 Markdown 文档…」按钮，提示条文本未作为 AX 静态文本暴露，不宣称辅助技术支持；Windows 10/Intel Mac/Linux 与完整设置/菜单/主题矩阵未测。本分项不表示 V-09、AC-15 或 AC-20 整项通过。

**2026-11-11-cjk-06 六组合真实窗口分项（V-09 仍未整项通过）：** 同一 logs 隔离 patched Release 在 macOS arm64 真实窗口按正文逻辑宽 320/480/768 × Visual/Source 六组合记录真实断点、文字行高（28.000/32.500/43.000）与受限状态（`Some(NoLegalBreak)` 6 条、`Some(ClusterWiderThanLine)` 0 条）；窗口宽 372/532/960、截图 scale 2。visual 768 第 25 行由同一二进制/钩子的独立 960×640 进程补采（run-7 在 768 只绘制首屏）。六组合第 25 行布局：可视化 `line_width=481.465`、源码 `518.695`，36 簇/36 glyph，`wrap_limit=none`。5.1b 换宽 480/768 后源码锚点恢复与 5.1c 的截图/布局/映射身份见 V-07 同轮条目。**边界：** 字体失效不可触发（`BUNDLED_FONTS` 为空、无 UI/环境入口），显示缩放、主题/字体完整矩阵与 Windows/Intel Mac/Linux 仍未测；本分项不表示 V-09、AC-15/16/20 或 M1 出口整项通过。证据 `logs/validation/m1-single-window-readonly/2026-11-11-cjk-06/cjk-linebreak/3_5_1a/` 与 `5_m1_typography/`。

**2026-11-12 追加更正（决定 §36/§38，不改写上条）：** 上条边界中的「字体失效不可触发」只对生产路径成立；验证专用入口已取得字体失效触发链（见 V-07 同日条目），5.1b 与 5.1 伞项已按[决定 §38](./decisions.md#38-2026-11-12-51b-勾选裁决接受跨轮证据组合并滚动勾选-51) 勾选。V-09 仍未整项通过。

**2026-11-11-cjk-06 补采：窄窗受限状态（V-09 仍未整项通过）：** 同一 patched Release 把真实窗口收窄到 160×640 与 120×640（正文宽 108 / 68，`geometry.rs` 换算为 `available = window − 12`、紧凑档内边距 20），取得 `Some(ClusterWiderThanLine)` 3 条：可视化 108/68 与源码 68。这补上了上面「0 条」的缺口，同时给出窄窗档位的实测：108 与 68 均未触发横向溢出保护之外的行为，正文宽仍高于 `MIN_TEXT_WIDTH=64`。**边界：** 108 / 68 不是产品设计目标，也不在六组合内；`MIN_TEXT_WIDTH` 与窄窗收窄规则仍是实验候选，冻结与否仍由 V-09 裁决；显示缩放、主题/字体完整矩阵与 Windows/Intel Mac/Linux 仍未测。证据 `logs/validation/m1-single-window-readonly/2026-11-11-cjk-06/cjk-linebreak/3_5_1a/report-cluster-wider.md`。

产物：主窗口、设置、菜单、对话框和图片预览 tab 的尺寸与状态基准；窗口最小尺寸、侧栏范围、字体/间距、键盘焦点与中文界面裁切检查（界面语言取证按[决定 §24](./decisions.md#24-2026-11-03-验证取证只做中文)只做中文；中英文混排、标点、emoji 与组合字符作为内容排版样本仍保留）。主题预览必须反映实际三模式；验证 outline/filled 两种图标风格的实际覆盖、描边参数与可辨认状态，并记录预览图与实际样式一致。主窗口结构与控件邻接按[UI 规范 §4.1 原型布局对照](./ui-spec.md#41-原型布局对照实现参照)实现，数值以原型取值为测量起点、再由本项实测冻结。数值和平台支持由样本实测确定。

按已确认 TA-03 增加常规启动单窗口恢复最后工作区根、侧栏显隐/宽度/文件或大纲视图的状态样例；不恢复 tabs，显式打开请求不因偏好恢复额外开窗，异常恢复提示独立验收。

按已确认 WC-01 验证 APP-06 降级摘要的中文界面呈现（英文文案由 catalog 自动校验覆盖，见[决定 §24](./decisions.md#24-2026-11-03-验证取证只做中文)）、键盘焦点可达性、按类别去重、会话/文档/版本归属、容量边界、关闭文档释放所属条目、关闭后旧任务晚到不得恢复条目、关闭会话释放集合，以及版本变化后旧结果失效且不回填；验证中不预设容量或布局数值。以上样例均未执行。

按已确认 UI-01～UI-06 增加主窗口内设置页及返回原编辑上下文、名称按钮应用主题/缩略图独立预览及各自焦点、已确认[菜单/工具栏/键位基线](./ui-spec.md#105-菜单与工具栏编排基线ui-04-已确认)的实际名称/触发/系统冲突（含 Windows AltGr/欧洲键盘输入不被 Ctrl+Alt 键位误吞）、“移动到…”键盘访问/取消/焦点归还、关闭工作区后标签保留与根偏好为空等样例。大纲验标题层级与主动跳转，不将正文滚动反向高亮/自动展开/揭示标题纳入 V1 门禁（UI-03）。尺寸、收纳与平台能力仍需实测，决定确认不等于本项通过。

按已确认 TH-01～TH-10 增加主题设置与目录状态样例：导入成功后仍保持当前应用主题，点击名称按钮才应用；缩略图/大图浏览不应用；普通同 ID 冲突可读且无覆盖升级/删除入口；手工替换或删除后刷新结果可见；主题失效时选择身份保留、当前有效默认渲染且有说明，修复后不自动应用，用户显式选择后才生效。加入 PNG 预览、outline/filled 样式可见性、有效与失败字体/透明状态样本。schema 结构/继承校验归 V-04，图标实际覆盖与视觉数值归本项；选择确认不等于通过。

按已确认 PL-01～PL-03 增加全窗口门控与配色/图片视口状态样例：Mermaid 独立图像操作不受 export 开关影响；关闭高亮切回当前内容主题普通代码表面，独立配置保留暂停、再启用恢复；图片预览再启用自动恢复仍打开 tab，分别检查适应模式重算及手动缩放/平移约束、文件变化/失败说明、关闭 tab 不复活及无常规重启 tabs 恢复。设置专属分区隐藏仍保配置，图片视口是 tab 状态；整个交错不改 Markdown 输入、选区或历史。

保留标签列表“全部关闭”下横线；V1 范围外入口隐藏，当前状态不可用置灰并说明。确认菜单/工具栏/快捷键名称、插件启停门控以及 PRD 默认值表一致。打字机、拼写检查和 PlantUML 无入口；自动换行和代码换行有真实行为。

时点：M1 主窗口基准，M4～M5 完整交互基准，M6 跨平台验收。对应 APP-01～06、第 5.13 节、第 6 节、AC-15/19～20。

**2026-12-03 M4 视觉数值范围冻结（冻结值，未经金样；V-09 仍未整项通过）：** 主题字段的数值范围冻结为字号 8~96 px、行高 1.0~3.0 倍、间距/外距/内距 0~512 px。圆角与描边宽度不在本冻结范围内，沿用渲染器的 1024 技术上限。随应用分发与夹具主题的 42 项正文值和 2 项应用值均在范围内。校验已覆盖端点（8、96、1.0、3.0、0、512）与越界样本（7.99、96.01、0.99、3.01、512.01、-0.01、NaN）；这只证明校验行为，不证明端点处的视觉可用。端点实窗截图与金样仍待补取，在此之前范围可能调整。

**2026-12-03 视觉默认值暂定基线冻结（用户裁决；V-09 仍未整项通过）：** 用户裁决按暂定基线冻结当前随应用视觉默认值。`aline-ui` 主题资源测试新增两项：GitHub（默认家族与受保护根）三模式的内容/界面表面色、排版/间距/代码块/表格数值与图标风格；四家族三模式的背景、正文、强调色与窗口底色。GitHub 浅色六色仍以 PRD 已确认值为准，dark/sepia 与全部数值为暂定基线，未经视觉金样；修改须同步更新测试、任务记录与本节。工作区 fmt、clippy、1447 项测试（0 失败、4 忽略）与工程门禁 exit 0。证据 `logs/validation/m4-plugins-and-themes/2026-12-03-task-5.1-baseline-freeze/`。

**2026-11-09 CJK 断点修复复核轮（未通过）：** `logs/validation/m1-single-window-readonly/2026-11-09-cjk-02/cjk-linebreak/` 未产生新的六组合真实截图、窗口尺寸或视觉尺寸实测；W2 的 320/480/768 × Visual/Source 六组合仍是既有观测，不充当修复成绩，也不重测真实断点/行高。本轮候选本地来源**未构建、未激活、未批准、未编译**，接口裁决与精确来源准入待用户裁决（见该轮 `review/adjudication-questions.md`）。只 macOS arm64 为本轮范围；Windows 10 / Intel Mac / Linux、显示缩放与完整主题 / 字体矩阵仍未测，V-09 仍只按分项记录、不整项通过。

**2026-11-09 裁决落定（不改变 V-09 未通过状态）：** 受限状态的用户可见提示（显示形态 / `t("key")` 键与插值 / 呈现位置 / 与 WC-01 降级汇总的关系 / 编辑态与只读态差异）按面向 M2 / M5 的考虑**另立后续 change 待裁决**，本 change 不接线，见[决定 §29](./decisions.md#29-2026-11-09-按授权落定的接口裁决与来源准入结论)。本轮未产生新的六组合截图、窗口尺寸或视觉尺寸实测，未重测真实断点/行高，未构建/激活 patched GPUI；不冻结合成斜体角度或平滑数值，V-09 仍只按分项记录、不整项通过。

**2026-11-09-cjk-04 具体批准后的隔离编译（不改变 V-09 未通过状态）：** 用户具体批准只授权 logs 隔离副本的 3.2 编译，未授权 Release 六组合重测或真实窗口取证。本轮三入口回归按 `golden.md` 声明度量重放 320/480/768 宽度，但严格禁则断言只覆盖**受检纯 CJK 子集**（3 个纯中文文本 × 3 宽度 + 1 个禁则集为空样本），**不等于 `cases.tsv` 全量 22 用例禁则通过**；混排文本只做度量无关断言，且使用 `NoopTextSystem` / `ClusterTextSystem` 合成度量，不产生真实断点/行高/截图；第一次尝试用错度量（9.6px 统一前进量配 30px 宽）暴露的「禁则行尾 `《`」观察已如实保留在 `3_2/first-attempt.md`，未被写成通过。用户可见受限提示仍按裁决另立后续 change，本 change 不接线。V-09 仍只按分项记录、不整项通过。

**2026-11-12 受控失败实验（engineering 2.2c，负结果；V-09 仍未整项通过）：** 用户按决定 §35 其六批准非侵入实验，不改产品代码、不注入后门。用 `sandbox-exec` 从进程外部剥夺 WindowServer 访问后启动同一 Release 二进制（`app_sha256=dbbb3340…`），两条剖面（仅禁 windowserver 服务 / 禁全部 mach-lookup）均得：进程存活、窗口数 0、stderr 无 `startup.window_failed` 文案、不自退；对照基线正常建窗（在屏 1、全部 6）、stderr 为空。**结构性依据**：锁定 `gpui-pre 0.3.9` 的 `Window::new` 全函数唯一可失败点是 `platform.open_window`，`MacPlatform::open_window` 唯一 `Err` 出口是 `WindowKind::AnchoredPopup`，`MacWindow::open` 返回 `Self` 而非 `Result`；Aline 使用 `WindowKind::Normal`，故 `open_initial_window` 的 `Err` 分支在锁定 macOS 后端下**结构不可达**。**结论：** 真实初窗失败收据仍未取得，且在当前后端下无法通过非侵入手段闭合；同时观察到「窗口服务不可达时无窗口、无提示、进程不退」是当前实际行为，属待裁决的产品质量缺口，本轮不提出实现方案。`deny-windowserver` 是人为条件，不等于用户真实环境。证据 `logs/validation/m1-single-window-readonly/2026-11-12-startup-failure/`。本段只记录负结果，不把静态结论写成平台通过。

**2026-11-12 窗口失败反馈修复（新增分项；V-09 仍未整项通过）：** 针对上一条记录的产品质量缺口，新增 change `m1-startup-window-failure-feedback` 并在 `crates/aline-ui/src/native.rs` 于 `Application::run` 之前检查活跃显示数：首查为 0 时延迟 2 秒复检，仍为 0 则输出本地化 `startup.no_display` 并以状态码 1 退出。真实剖面复核（Release `app_sha256=dd769015…`，macOS 27.2.1 arm64）`deny-windowserver` / `deny-mach` 均在约 2.3 秒自行退出、退出码 1、stderr 出现该文案；沙箱剖面下进程在窗口枚举前已退出，因此**未做窗口枚举**（`window_probe_run=false`），不得读作「窗口数为 0」。基线正常建窗（在屏 1、全部 6）、stderr 为空、实测 0.71 秒内出窗。**信号依据：** 独立同进程 Swift 探针（`signal-probe/`）三剖面实测 `CGGetActiveDisplayList` 失败态为 0、基线为 1，`windowNumber` 由 11513 变 0；`occlusionState`（GPUI `Window::is_visible()` 依据）基线与失败态**都为 false**，不可用作判别。**边界：** 2 秒复检只降低显示器睡眠期误判概率，不保证不误判；不处理运行中显示器热插拔或睡眠唤醒后的窗口恢复；显示枚举非空也不证明窗口服务可用（本检测的漏检方向）；反馈依赖终端启动才可见；仅 macOS arm64 实测，Windows/Linux 未测；「启动回调是否执行」不可判定，检测点前移的理由是可观察行为而非回调不执行；本项不构成真实窗口/像素证据通过。证据 `logs/validation/m1-single-window-readonly/2026-11-12-window-failure/report.md`。

**2026-11-12 engineering 2.2 收口与 startup 4.3 落地（V-09 仍未整项通过）：** 用户裁决（决定 §42）按「静态边界 + 显式缺口」勾选 `m1-engineering-evidence-gates` 2.2 伞项：真实初窗失败收据在锁定 `gpui-pre 0.3.9` 的 macOS 后端下结构不可达（`Window::new` 唯一可失败点为 `platform.open_window`，`MacPlatform::open_window` 唯一 `Err` 出口为 `WindowKind::AnchoredPopup`，Aline 使用 `WindowKind::Normal`），缺口保留，不写成平台通过。同轮授权并完成 `m1-startup-window-failure-feedback` 4.3：`run_window_failure_probe.py` / `run_signal_probe.py` 及必要 Swift 源移入 `scripts/`，新增合成自测（窗口 17 例、信号 8 例）并接入 `check_workspace.py` 与 `check_validation_output.py` 输出路径拒绝矩阵；统一门禁 37/37 exit 0（含两个新自测），`check_validation_output.py` 14/14。自测只证明文案分类/信号解析与证据解释逻辑，不执行真实沙箱或窗口实验；既有真实收据结论不变。证据 `logs/validation/m1-single-window-readonly/2026-11-12-startup-4_3/`。

**2026-11-12 startup 4.3 独立复审与修复（不改写上条；V-09 仍未整项通过）：** 4.3 的独立复审结论为 `pass-with-findings`，4 条中级 findings 已修复：窗口探针 baseline 与 case 的 `window_probe_run` 语义统一并新增 `window_probe_ok`，字段缺失或类型不符不再默认成 0 窗口；自测绑定实际 locale 文件与剖面独立字面量，并固定用例名单（窗口 32 例、信号 11 例）；真实模式原始输出、excerpt 与 `results.json` 统一经 `evidence_paths` 规范化；迁移文件随本次提交纳入 git。修复后复跑：门禁 37/37、输出路径守卫 14/14、窗口自测 32/32、信号自测 11/11。自测仍不执行真实沙箱或窗口实验，既有真实收据与 V-09 边界不变；复跑证据 `logs/validation/m1-single-window-readonly/2026-11-12-startup-4_3-r2/`。

**2026-11-13 M1 复核修复（不增加 V/AC 证据）：** 打开成功条件扩展为只读阅读面及索引准备成功；失败时保持旧文档/位置，合法逻辑行数上限与长行分片开销分开核算。整篇解析回退现在以只读 Source 和本地化诊断呈现。`cargo check -p aline-ui --locked --offline`、`cargo clippy -p aline-ui --all-targets --locked --offline -- -D warnings`、`cargo fmt --all --check`、`git diff --check` 及 OpenSpec 严格校验通过；本次没有运行测试或真实窗口实验，V-01～V-09 及 M1 阶段出口状态不变（M1 阶段出口随后于同日按[决定 §43](./decisions.md#43-2026-11-13-m1-阶段出口裁决macos-arm64-范围)单独裁决）。

## 结果记录

| 编号 | 当前状态 | 规范/实验/产物证据 | 受影响需求 | 结论及回写日期 |
|---|---|---|---|---|
| V-01 | macOS arm64 当前样本通过系统打开、关联及双进程分项。Windows、Intel Mac、Linux 和三平台发布矩阵待验 | [M5 阶段出口核对](#m5-阶段出口核对)、V-01 任务 7.4 与 7.3 | FILE-02～03、第 7.1 节 | 未整项通过，2026-12-06 |
| V-02/V-04/V-05 | V-04/V-05 已按 M1 分项执行（字体分项、Release 360 样本矩阵）；完整产物/平台/性能/视觉实验仍未执行；ED-01 等纯协议不代替产物 | [未测与交接清单（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-9/step-9.5/report.md) | 见各条目 | 未整项通过，2026-11-12 |
| V-03 | 共栏图片标签六项实窗回归与迟到结果另轮通过。完整媒体、协议、缩放和平台矩阵待验 | [M5 阶段出口核对](#m5-阶段出口核对)、V-03 任务 8.1 | AC-19、PREVIEW-01～04 | 未整项通过，2026-12-06 |
| V-06～V-07 | 无头基础分项已执行；V-07 已补 2026-11-06 内容/导航/代码分项与 2026-11-11 五样本七步真实窗口分项；限额、真实输入/显示及完整语法命令未完成 | [E2/E3/E5（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-9/step-9.3/report.md)、[E4/E7（历史）](https://github.com/zsxink/Aline/blob/59d601242775db5e08f53d03a5d2b5c46154eaf0/docs/validation/m0-engine-foundation/group-9/step-9.4/report.md) | SAFE-01～03、EDIT、MD、FORMAT 等，见各条目 | 未整项通过，2026-11-12 |
| V-08 | 当前 macOS 保存、恢复、生产图迁移、同卷移动及回收站已有分项。跨卷、网络卷、掉电及平台事务矩阵待验 | [M5 阶段出口核对](#m5-阶段出口核对)、V-08 任务 6.5 与 6.6 | FILE、SAFE、IMAGE 等，见本项 | 未整项通过，2026-12-06 |
| V-09 | 当前 macOS、中文、已测 2× 实窗键盘链通过。完整视觉、设置和平台矩阵待验 | [M5 阶段出口核对](#m5-阶段出口核对)、V-09 任务 8.2 | AC-15/19/20、APP-01～06 | 未整项通过，2026-12-06 |

完成标准：证据可检查、支持和拒绝边界明确、PRD/专门规范已同步、相关验收通过。范围决定不再重复询问；尚未确定的规范细节由方案和样本收口，不能仅通过归档动作标记验证完成。

**2026-11-09 W6/W7 交付分项：** 语义 token 原值/守卫通过，真实 Visual 字面值控制版与 token 版在相同构建条件、夹具、960×672 pt/2×中文窗口比较。控制版由同一快照反向展开 token 构建、不是历史二进制；初次正文/工具栏/状态栏区域像素差 0，原生标题和滚动条有差异，追加 End/Home 的抓图阅读位置不一致，不能据该对照宣称全窗零差。图、源清单、19 色核对及结果见 `logs/validation/m1-single-window-readonly/2026-11-08-finish-01/w6-before/visual-comparison.json` 及同目录 manifest/method。本轮未覆盖 Source 视觉 A/B、所有语法配色或 M4 主题。W7 的 UI 直接文案/翻译字面首参守卫、正反例及各测量入口自测已接现有 workspace；变量/数组间接 key、宏与动态串仍需人工。真实初窗失败尚无平台收据，完整性能报告仍缺呈现/精确停顿，不因此关闭 W7 2.2/3.1。

**2026-11-09 统一门禁最终记录：** `workspace-final-03/summary.json` 共30项通过（新增W1离屏运行器自测）；包括 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 及真实依赖/lint/safety/public-api/catalog/token/输出路径和测量工具正反例。新 CJK 修复规划建档后 OpenSpec strict 16/16，记录在同轮 `final/openspec-strict.*`。独立复核已将 W2 2.1 退回未完成：六组合已证部分保留，回退/平滑未测不能以记录完整布尔值代替。仅 macOS arm64，不将目标图解析当跨平台实测。
