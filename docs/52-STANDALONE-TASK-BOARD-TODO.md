# [DOC-108] 独立任务看板页面 TODO

> 状态：[已实现]
> 目标：把公司工作台的「任务」从右侧窄面板升级为独立主界面（与「项目」同级），借鉴 TeamBuddy 看板结构提供看板/列表两种视图、搜索、状态计数与卡片信息层级；保留既有 PR 式任务详情与状态机操作。
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-063 工作台设计](12-AGENT_COMPANY_WORKBENCH.md)、[DOC-085 统一任务节点](29-UNIFIED-TASK-DEPARTMENT-TODO.md)

## 现状差距

- 「任务」当前是员工视图右侧窄面板（宽度 420–520），筛选 chip 占 4–5 行，无法容纳多列看板。
- 只有扁平卡片列表，没有看板/列表切换、搜索、状态计数与泳道计数。
- 任务卡片只有标题/优先级/状态与一行元信息，缺少阻塞原因与最新事件层级。
- 任务页需要单独的根视图（title bar + 左侧导航栏 + 内容区），与项目节点页面一致。

## 数据形状与边界

- 任务真相仍是 `agent-company/company_tasks.graphite` 的 `Task` 节点与 `TaskLedger` 状态机；本页不新增持久化数据。
- 视图模型为纯投影：`TaskFilter` 统一为状态分组（全部 / 待开始 / 进行中 / 待审阅 / 已完成 / 已阻塞 / 已取消），看板泳道与列表状态 tab 共用；分组、计数、搜索匹配为纯函数并有单测。
- 不引入自定义状态/泳道 CRUD（状态是封闭状态机枚举）；不引入拖拽改状态（后续阶段再映射合法 `TaskAction`）。
- 第一阶段只做看板展示与查看，详情继续走既有 PR 式详情（`detail.rs` / `relation.rs` / `pr.rs`）。

## 分阶段清单

### 阶段 1：纯逻辑与数据投影

- [x] `TaskFilter` 改为状态分组枚举，提供 `ALL` / `LANES` / `label` / `matches`
- [x] 新增搜索匹配纯函数（标题 / 编号 / 负责人 / 项目 / 阻塞原因 / 事件备注）
- [x] 补充/更新单测：状态分组、搜索匹配、优先级排序

### 阶段 2：独立任务界面骨架

- [x] `EmployeeView` 增加 `tasks_root` 根视图（title bar + navigation + 任务页）
- [x] 导航「任务」、通知定位任务改为打开根视图；任务从右侧面板移除
- [x] 左侧选中员工「任务」tab 继续使用嵌入模式（compact 列表）
- [x] `TaskPanel` 区分 Page / Embedded 两种渲染模式并拆分文件保持单文件 ≤ 800 行

### 阶段 3：TeamBuddy 式看板/列表/搜索

- [x] 页头：标题 + 全量状态统计 + 看板/列表切换 + 搜索框 + 刷新
- [x] 筛选区收敛：保留优先级 / 负责人 / 项目 / 部门筛选
- [x] 看板视图：按状态分组的横向泳道（固定宽度、圆角、颜色点 + 标题 + 计数徽章、空态）
- [x] 列表视图：状态 tab 带计数 + 表格行（任务 / 状态 / 负责人 / 项目 / 文档与变更）
- [x] 卡片：优先级标签、两行标题、阻塞标记与原因、负责人、项目/PR、最新事件
- [x] 点击卡片进入既有 PR 式详情，返回按钮回到看板/列表
- [x] 空态区分「暂无数据」与「无匹配任务」

### 阶段 4：验证与文档

- [x] `docs/17-COMPANY-PILOT.md` 更新任务界面描述
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `cargo test --locked --package graphite-company`

### 阶段 5：看板偏好持久化与泳道设置

- [x] `pg-config` 的 `CompanyUiConfig` 新增 `task_view` / `task_lane_order` / `task_hidden_lanes`（serde default 兼容旧配置）并补测试
- [x] `TaskFilter::key/from_key/of_status` 与偏好解析纯函数 + 单测
- [x] 视图切换写配置；页头「泳道」设置弹窗支持上移/下移/隐藏显示/恢复默认并持久化
- [x] 看板按配置顺序渲染并隐藏指定泳道

### 阶段 6：拖拽流转到合法状态机动作

- [x] 新增 `DropPlan` 纯函数（Action / Confirm / Reason / Invalid / Noop）与单测
- [x] 卡片 `on_drag` + 泳道 `on_drop`；直接流转、确认弹窗、原因输入弹窗与非法提示
- [x] 页头通知条展示动作成功、失败与非法拖拽原因

### 阶段 7：新增任务入口

- [x] 新增 `CreateTaskInput` 与 `create_task` 执行路径（标题、部门、同部门负责人、项目、优先级校验）
- [x] 页头「+ 新增任务」按钮与表单弹窗；创建成功后关闭弹窗并更新列表

### 阶段 8：任务时间戳与相对时间

- [x] `Task` 增加 `created_at` / `updated_at`（serde default 兼容旧任务画布），状态与关系变更刷新；`TaskEvent` 增加 `at`
- [x] 相对时间纯函数 + 单测；看板卡片、列表行显示更新时间

### 阶段 9：验证与文档

- [x] 更新 `docs/17-COMPANY-PILOT.md` 与 TODO 清单
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `cargo test --locked --package pg-config`
- [x] `cargo test --locked --package graphite-company`

### 阶段 10：任务实时活动流与落点高亮

- [x] 新增 `company_workbench/task_activity.rs`：进程内最新任务活动 hub（Running/Completed/Error、kind、preview、at、sequence、最近活动环）
- [x] 状态转换（TaskNotificationObserver）、后台委派消息回合与对话工具调用/结果写入活动；任务页轮询合并到卡片/列表/嵌入列表
- [x] 看板拖拽落点高亮：`on_drag_move` 更新 `drag_over`，目标泳道边框高亮，落点/拖拽结束清除

### 阶段 11：新增任务支持文档引用与创建即待开始

- [x] `TaskSnapshot` 提供可选公司文档引用（节点/画布 ID + 标题）；`CreateTaskInput` 增加 `documents` 与 `ready`
- [x] 创建表单支持多选文档引用与「已提出 / 待开始」状态；`create_task` 校验文档存在与待开始前置条件并 `mark_ready`
- [x] 补充单测（文档校验、待开始前置条件）

### 阶段 12：嵌入左栏任务标签支持看板与拖拽

- [x] 嵌入模式页头增加看板/列表切换；看板使用紧凑泳道宽度并复用拖拽流转
- [x] 保持列表模式为原紧凑列表与筛选，嵌入切换不写全局偏好

### 阶段 13：验证与文档

- [x] 更新 `docs/17-COMPANY-PILOT.md` 与 TODO 清单
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `cargo test --locked --package graphite-company`

### 阶段 14：活动流补齐、嵌入偏好持久化与文档选择完善

- [x] 委派消息回合的内置/外部 Agent 工具调用、进度与结果写入任务活动流（`task_activity::record_stream_event` + `peer.rs` 回合回调）
- [x] 嵌入左栏看板/列表偏好持久化到 `company_ui.task_embedded_view`（加载/保存 + 配置测试）
- [x] 新增任务文档选择纳入技能文档（公司文档全量可选，校验同步放开）
- [x] 补充活动流事件测试与配置回归测试

### 阶段 15：活动流持久化、跨进程与 MCP 子进程回传

- [x] 新增 `company_workbench/task_activity_store.rs`：`company_task_activity` 表/索引、`ensure_schema`、`insert`（保留最近 1000 条）、`latest_snapshot` / `latest_for` / `recent`，含重开数据库与截断单测
- [x] `task_activity` 记录优先写入 SQLite 并在内存 Hub 兜底；快照读取合并数据库与内存（重启恢复 + 跨进程可见）
- [x] `bootstrap::ensure_default_boss` 与 `CompanyMcpBridge::open` 初始化活动表结构
- [x] `company-mcp` 新增 `--task-id` 参数并优先按工具参数 `task_id` 解析；工具执行前/后写入 Running / Completed / Error 活动；`employee_backend::mcp_servers` 传入委派任务 ID
- [x] 补充 MCP 参数解析/任务 ID 解析测试与存储层测试

### 阶段 16：活动流事件推送与无任务上下文关联

- [x] 新增 `company_workbench/task_activity_notify.rs`：async-channel 订阅通道 + 环回 UDP 监听端点；`task_activity::record` 写库后即时通知进程内订阅者，MCP 子进程写库后发送 UDP ping 唤醒父进程
- [x] `TaskPanel` 改为事件驱动 watch（启动时读取一次数据库快照，移除约 700ms 轮询）
- [x] `company-mcp` 新增 `--activity-addr` 参数，`employee_backend::mcp_servers` 自动附带父进程端点
- [x] 无 `--task-id` 且工具参数无 `task_id` 时，`company-mcp` 回退到该员工最近活跃的非终态负责任务（InProgress > Review > Blocked > Ready > Proposed，再按 `updated_at`）
- [x] 补充通知/UDP ping 单测与回退任务选择单测

### 阶段 17：无端点外部写库回退检测与任务关联兜底

- [x] `task_activity_notify` 新增数据库文件元数据 watcher（主库 + `-journal`/`-wal`/`-shm` 长度与 mtime，约 1s 检查一次，不查询 SQLite），发现外部写入无 `--activity-addr` 时也通知订阅者自动刷新
- [x] `company-mcp` 回退任务关联扩展为分层兜底：员工负责任务 → 员工所在部门非终态任务 → 公司最近活跃非终态任务（状态优先级 + updated_at）
- [x] 补充文件签名变化单测与部门/公司兜底关联单测

### 阶段 18：系统级文件事件监听与零任务兜底

- [x] `task_activity_notify` 用 `notify` crate 的系统级文件事件监听替换约 1s 元数据扫描：监听 `agent-company` 目录下 `agent_company.db` 及 `-journal`/`-wal`/`-shm` 的 Create/Modify/Remove 事件，即时唤醒订阅者；OS 监听失败时才回退到元数据扫描
- [x] `company-mcp` 任务关联兜底补齐终态与零任务：非终态负责任务 → 部门 → 公司 → 终态负责任务 → 部门 → 公司 → 公司无任务时自动创建「外部 Agent 会话 · <员工>」待开始任务
- [x] `TaskPanel` 收到指向未知任务的活动时自动重新加载任务快照，使自动兜底创建的任务立即出现在看板
- [x] 补充系统文件监听单测与零任务自动创建单测

## 已知限制与后续阶段

- 任务活动持久化在 `agent-company/agent_company.db` 的 `company_task_activity` 表（保留最近 1000 条）；界面事件驱动刷新：进程内记录直接通知订阅者，`company-mcp` 子进程通过环回 UDP ping 唤醒父进程，未带 `--activity-addr` 的外部写库由系统级文件事件监听（Windows ReadDirectoryChangesW / Linux inotify / macOS FSEvents）即时唤醒；仅在 OS 文件监听不可用时回退到约 1s 元数据扫描。
- 无任务上下文的外部 Agent 调用按分层兜底关联：员工非终态负责任务 → 部门非终态任务 → 公司非终态任务 → 终态任务兜底 → 公司无任务时创建「外部 Agent 会话 · <员工>」待开始任务并关联；不会再出现无法关联具体任务的外部调用。
- 嵌入左栏任务标签的看板/列表偏好持久化到 `company_ui.task_embedded_view`；紧凑看板使用 216px 泳道宽度。
- 新增任务支持选择全部公司文档（含技能文档）与创建为待开始；任务聚合仅支持单个 `project_id`，暂不支持多项目关联。

## 进度记录

- 2026-12-31：完成阶段 1–4：`TaskFilter` 统一为状态分组（全部/待开始/进行中/待审阅/已完成/已阻塞/已取消），新增搜索匹配、事件摘要与泳道可见性纯函数及单测；`TaskPanel` 拆分为 `page` / `board` / `list` / `render` 并支持 Page / Embedded 两种模式；「任务」改为独立根视图（`tasks_root`：title bar + navigation + 任务页），通知定位与导航入口统一走根视图，右侧窄面板移除；页头提供状态统计、看板/列表切换、搜索、刷新与折叠筛选；看板泳道、卡片、列表表格与详情返回均复用既有状态机与 PR 式详情。
- 2026-12-31 验证：`cargo fmt --all -- --check` 通过；`python -I scripts/check_file_lines.py` 通过（864 files, max 800）；`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；`cargo test --locked --package graphite-company` 通过（568 passed, 3 ignored）；`cargo build --locked --package graphite-company` 通过。未运行 GUI 实机（遵守 Computer Use 限制）。
- 2026-12-31：完成阶段 5（泳道偏好持久化与设置弹窗）：`pg-config` `CompanyUiConfig` 新增 `task_view` / `task_lane_order` / `task_hidden_lanes`（serde default 兼容旧配置，补模型测试）；`TaskFilter` 新增 `key/from_key/of_status`；新增 `task_panel/prefs.rs` 解析与持久化（视图切换与泳道上移/下移/隐藏/恢复默认写入配置）；看板按配置顺序与显隐渲染，页头新增「泳道」设置弹窗。
- 2026-12-31：完成阶段 6（拖拽流转）：新增 `task_panel/drop.rs` 纯函数 `plan_drop` + 单测（Action/Confirm/Reason/Invalid/Noop 与守卫原因）；看板卡片 `on_drag` + 泳道 `on_drop` 调用 `request_drop`，直接动作走既有 `TaskAction`，完成任务弹确认框，阻塞/取消弹原因输入框，非法流转写入页头通知条；页头新增成功/失败通知条，Esc 逐层关闭弹窗/详情/页面。
- 2026-12-31：完成阶段 7（新增任务）：新增 `task_panel/create.rs`（`CreateTaskInput` + `create_task` 校验标题、部门、负责人同部门、active 项目、优先级并写入任务画布）；`TaskAction::Create` 接入 `execute`；页头新增「+ 新增任务」按钮与表单弹窗（标题/部门/负责人/项目/优先级），创建成功关闭弹窗并按 `任务已创建` 提示。
- 2026-12-31：完成阶段 8（时间戳与相对时间）：`Task` 新增 `created_at`/`updated_at`（serde default，旧任务 0 兼容），状态转换与关系/优先级/PR 变更刷新 `updated_at`；`TaskEvent` 新增 `at`；新增 `task_panel/format.rs` 相对时间与 UTC 日期纯函数 + 单测；看板卡片、列表行与详情显示更新时间。
- 2026-12-31 续阶段 5-9 验证：`cargo fmt --all -- --check` 通过；`python -I scripts/check_file_lines.py` 通过（873 files, max 800）；`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；`cargo test --locked --package pg-config` 通过（21 passed）；`cargo test --locked --package graphite-company` 通过（591 passed, 3 ignored）。未运行 GUI 实机（遵守 Computer Use 限制）。
- 2026-12-31：完成阶段 10：新增 `company_workbench/task_activity.rs`（进程内最新任务活动 Hub：Running/Completed/Error、kind、preview、at、sequence、最近 200 条环；含单测）；`TaskNotificationObserver`、`message_worker`（开始/完成/失败/取消/等待重试/离职）与 `employee/chat/events.rs`（对话工具调用/结果/进度按参数 `task_id`）写入活动；任务页 700ms 轮询合并，看板卡片/列表行/嵌入列表优先显示最新活动（状态图标+预览+相对时间），无活动回退 `TaskEvent`。看板拖拽落点高亮：泳道 `on_drag_move` 更新 `drag_over`（主色边框+底色），页面/嵌入根节点 Capture 清除，落点或拖拽结束后恢复；卡片拖拽预览与确认/原因弹窗在嵌入模式同样可用。
- 2026-12-31：完成阶段 11：`TaskSnapshot` 新增 `documents`（非技能公司文档的 `CanvasRef` + 标题）；`CreateTaskInput` 增加 `documents` 与 `ready`，`create_task` 校验文档引用存在、待开始需要至少一个文档或项目，创建后按 `ready` 执行 `mark_ready`；新增任务弹窗改为 `create_dialog.rs`（独立文件满足 800 行上限），支持多选/清空文档引用（滚动区）与「已提出 / 待开始」状态切换；补充空标题与待开始前置条件单测。
- 2026-12-31：完成阶段 12：嵌入左栏任务标签页头增加「看板 / 列表」切换（仅本地会话，不写全局偏好）；看板复用拖拽流转与落点高亮，紧凑模式泳道宽 216px、间距/内边距缩小；列表模式隐藏状态筛选行，保留原紧凑列表与其余筛选；嵌入模式同样渲染通知条与确认/原因弹窗。
- 2026-12-31 续阶段 10-13 验证：`cargo fmt --all -- --check` 通过；`python -I scripts/check_file_lines.py` 通过（876 files, max 800）；`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；`cargo test --locked --package graphite-company` 通过（595 passed, 3 ignored）。未运行 GUI 实机（遵守 Computer Use 限制）。
- 2026-12-31：完成阶段 14：新增 `task_activity::record_stream_event` 并在 `employee/chat/peer.rs` 委派消息回合（内置 AgentLoop 与外部后端）记录工具调用/进度/结果活动（测试从 peer 移入 `task_activity`）；`pg-config` `CompanyUiConfig` 新增 `task_embedded_view`（serde default + 模型测试），`prefs::load_embedded_view/save_embedded_view` 持久化嵌入左栏看板/列表切换；新增任务文档列表放开技能文档（`TaskSnapshot.documents` 与 `create_task` 校验同步全量公司文档）；拆分 `peer.rs` 辅助函数控制文件行数（779 行）。
- 2026-12-31 续阶段 14 验证：`cargo fmt --all -- --check` 通过；`python -I scripts/check_file_lines.py` 通过（876 files, max 800）；`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；`cargo test --locked --package pg-config` 通过（21 passed）；`cargo test --locked --package graphite-company` 通过（598 passed, 3 ignored）。未运行 GUI 实机（遵守 Computer Use 限制）。
- 2026-12-31：完成阶段 15：新增 `task_activity_store.rs`（SQLite `company_task_activity` 持久化、busy_timeout 5s、保留最近 1000 条、最新快照/单任务/最近活动查询；tempfile 重开与截断单测）；`task_activity::record` 优先落库并保留内存 Hub 兜底，`latest_snapshot`/`latest_for`/`recent` 合并数据库与内存快照（测试环境跳过全局落库保持单测隔离）；`bootstrap` 与 `CompanyMcpBridge::open` 初始化表结构；`company-mcp` 新增 `--task-id` 与工具参数 `task_id` 解析并在工具调用前/后写入活动；`employee_backend::mcp_servers` 为委派任务外部回合传入 `--task-id`；补充 MCP 解析测试与存储层测试。
- 2026-12-31 续阶段 15 验证：`cargo fmt --all -- --check` 通过；`python -I scripts/check_file_lines.py` 通过（877 files, max 800）；`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；`cargo test --locked --package graphite-company` 通过（600 passed, 3 ignored）。未运行 GUI 实机（遵守 Computer Use 限制）。
- 2026-12-31 跨进程冒烟：以 `target/debug/graphite-company.exe company-mcp --config-root target/tmp-mcp-smoke --employee GH-0000 --session smoke-activity --task-id smoke-task-123 --permission-mode trust` 调用 `tools/call company.project.query`，`agent_company.db` 的 `company_task_activity` 表分别记录 `smoke-task-123` 的 `running 调用 company.project.query` + `error 失败 · missing field action`，以及 `smoke-task-456` 的 `running` + `completed company.project.query 完成`，确认 MCP 子进程直接落库、跨进程可读且重启保留。
- 2026-12-31：完成阶段 16：新增 `task_activity_notify.rs`（async-channel 订阅 + 环回 UDP 监听端点；`record` 直接 notify、MCP 写库后 `send_ping`）；`TaskPanel` 启动时读取初始快照并改为事件驱动 watch（移除 700ms 轮询）；`company-mcp` 新增 `--activity-addr`，`employee_backend::mcp_servers` 自动附带父进程端点；`mcp_server` 无显式 task_id 时回退选择员工最近活跃的非终态负责任务（状态优先级 + updated_at）；新增 UDP/通知与回退任务单测。
- 2026-12-31 续阶段 16 验证：`cargo fmt --all -- --check` 通过；`python -I scripts/check_file_lines.py` 通过（879 files, max 800）；`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；`cargo test --locked --package pg-agent-core` 通过；`cargo test --locked --package graphite-company` 通过（602 passed, 3 ignored）。
- 2026-12-31：完成阶段 17：`task_activity_notify` 新增数据库文件元数据 watcher（主库 + journal/wal/shm 长度与 mtime 签名，约 1s 比较一次，变化才 notify，不查询 SQLite），兜底无 `--activity-addr` 的外部写库刷新；`company-mcp` 回退任务关联扩展为员工负责任务 → 员工部门任务 → 公司最近活跃任务（状态优先级 + updated_at），并读取员工部门 ID；新增文件签名变化单测与部门/公司兜底关联单测。
- 2026-12-31 续阶段 17 验证：`cargo fmt --all -- --check` 通过；`python -I scripts/check_file_lines.py` 通过（879 files, max 800）；`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；`cargo test --locked --package graphite-company` 通过（603 passed, 3 ignored）。
- 2026-12-31：完成阶段 18：`task_activity_notify` 改用 `notify` crate 监听 `agent-company` 目录（过滤 `agent_company.db*` 的 Create/Modify/Remove 事件），即时唤醒；OS 监听失败保留元数据扫描兜底；`company-mcp` 兜底任务扩展为终态任务兜底及零任务自动创建「外部 Agent 会话 · <员工>」；`TaskPanel` 在活动指向未知任务时重新加载快照；新增系统文件监听单测与零任务自动创建单测。
- 2026-12-31 续阶段 18 验证：`cargo fmt --all -- --check` 通过；`python -I scripts/check_file_lines.py` 通过（881 files, max 800）；`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过；`cargo test --locked --package graphite-company` 通过（610 passed, 4 ignored）。
