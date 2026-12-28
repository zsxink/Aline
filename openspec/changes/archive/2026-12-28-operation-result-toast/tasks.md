## 1. 纯逻辑机制
- [x] 1.1 新增 `crates/aline-ui/src/native_window/toast.rs`：承载分类枚举与数据驱动分类表（19 个结果类键，表外默认横幅）
- [x] 1.2 同模块实现 `ToastQueue`：入队顺序、可见过滤、上限淘汰、到期丢弃、重复键各自成条、文案快照不被后续结算改写
- [x] 1.3 为 1.1/1.2 补单元测试：表内表外判据、队列不变量、到期与淘汰边界

## 2. 状态所有权与唯一写入口
- [x] 2.1 `NativeOpenCoordinator` 增加 `set_feedback` 写入口，只承载横幅类提示，并以 `debug_assert!` 约束不变量
- [x] 2.2 协调器内既有提示写入点全部改走 `set_feedback`；`feedback = None` 的清空语义保持只清横幅
- [x] 2.3 `NativeDocumentWindow` 增加 `publish_feedback` 写入口与 `resolve_feedback_text` 文案解析，按分类表分流到浮层或提示条
- [x] 2.4 窗口层既有提示写入点全部改走 `publish_feedback`
- [x] 2.5 侧栏结果类提示转交浮层并清空侧栏槽；失败类提示继续留在侧栏反馈行
- [x] 2.6 导出结算点：原文档已关闭的导出结果入队浮层并清空 `detached_publication`，横幅不再重复显示
- [x] 2.7 更新既有断言：结果类提示不再出现在提示条槽，相关测试改为断言对应承载面

## 3. 浮层渲染与到期
- [x] 3.1 实现浮层渲染：底部居中、绝对定位、无遮罩、不可聚焦、主题语义取色、最大宽度与行数上限
- [x] 3.2 浮层覆盖层与到期定时器同时挂到文档分支与设置页分支
- [x] 3.3 实现一次性到期定时器：按最早到期安排重绘，迟到回调不误删新条目
- [x] 3.4 导出类浮层按"先前文档"上下文组合文案，保留版本与草稿代次归属

## 4. 规范与决定回填
- [x] 4.1 `docs/decisions.md` 新增决定：结果类提示承载面、位置、时长为 V-09 待冻结候选、失败类另行裁决（§54）
- [x] 4.2 `docs/ui-spec.md` §12.2/§4.1/§5.4 记录已确认的承载分界与本次不动的范围
- [x] 4.3 `docs/v1-validation-plan.md` 回填中文实窗取证结论与未取证项

## 5. 验证
- [x] 5.1 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`
- [x] 5.2 当前 macOS arm64、简体中文、已测 scale 2 范围实窗取证：位置、文案、主题取色、自动消失、不抢焦点与不拦点击；含设置页内的主题与图表结果浮层；产物写 `logs/validation/2026-12-28-operation-result-toast/run-1/`（该目录不入库，另附 `README.md` 索引）
- [x] 5.3 记录未取证项：侧栏新建/复制/移动/回收站一类的结果浮层、设置页内"删除当前自定义图表主题"的结果浮层（被 §56 的整帧冻结挡住）、其它平台、不同缩放、屏幕阅读器播报（锁定版 GPUI 无 live region）
- [x] 5.4 运行 `codegraph sync` 并确认 `codegraph status` 无陈旧索引
