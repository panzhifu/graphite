# [DOC-097] 员工场景刷新抑制与对话卡片性能优化 TODO

> 状态：[已实现]  
> 目标：修复切换软件窗口/应用内界面时员工模型与画布被重置的问题；保留对话与相机状态（侧栏打开时仍隐藏主对话）；降低长会话、流式回复和滚动时的对话卡片卡顿。  
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-093 公司对话流](37-CONVERSATION-HISTORY-TODO.md)、[DOC-095 Agent 语音与气泡](39-AGENT-VOICE-BUBBLE-NOTIFICATION-TODO.md)

## 1. 切换界面刷新根因与修复

### 根因

- `employee.rs` 的 `observe_window_activation` 每次窗口从失焦恢复时无条件调用 `refresh_people(None)`。
- `refresh_people` / `refresh_employees_in_place` 每轮重新读取全部员工、重新解析 GLB、`cache.clear(cx)` 清空已渲染形象帧，并重建 `Scene`（丢失相机缩放/平移与当前聚焦员工）。
- `DirectoryCompany::employees()` 每次都为所有员工重新执行 `Model::from_glb`。
- `tool_changes_people` 把只读的 `company.department.query` 与所有 `company.memory.*`（包括 `memory.query`）当成员工数据变化，导致对话工具调用后触发整场景刷新。
- 打开任务/文档/技能/资产/插件/组织管理面板时调用 `reset(cx)`，关闭侧栏时又 `refresh_people`，导致相机重置和全量重载。

### 实现

- [x] 窗口激活只更新 `window_active`，失焦时清理 hover/press；恢复窗口不再调用 `refresh_people`。
- [x] `prepare_side_panel` 替代侧栏打开路径的 `reset(cx)`：保留对话状态（仅隐藏主对话，符合侧栏打开时隐藏主栏对话的要求）、保留场景聚焦与相机，只清理侧栏面板与抽屉。
- [x] `close_side_panels` / `close_panel` 不再无条件全量刷新；从组织管理点击员工直接在当前员工列表定位并聚焦，不重新读盘。
- [x] `apply_people` 差分刷新：
  - 员工 ID 顺序不变时复用现有 `Scene`、相机、聚焦、yaw、渲染帧；仅对 `avatar_hash` 变化的员工调用 `Cache::invalidate(index)`；
  - 名单增减/重排时才重建场景，但通过 `Scene::restore_view` 恢复相机并尽量恢复聚焦员工；
  - 仅在聚焦员工消失时关闭抽屉/对话。
- [x] `DirectoryCompany` 增加按 `employee_id + avatar_hash` 的进程内 `Model` 缓存，刷新时同一形象不重复解析 GLB；`Employee` 增加 `avatar_hash`。
- [x] `tool_changes_people` 改为显式写操作白名单（成员、形象、技能写操作、权限、部门增删改、记忆 propose/review/supersede/disable/forget/archive）；只读的 `department.query`、`memory.query`、`skill.load` 不再触发刷新。

## 2. 对话卡片性能优化

### 根因

- 每个流式 `Delta`/`Reasoning`/`ToolProgress` 都 `cx.notify()` 整个 `EmployeeView` 根视图。
- `chat_messages` 每帧重建 `build_timeline`、克隆全部消息/工具、重建 roster、遍历全部消息与全部工具步骤。
- `TextView::markdown` 每帧接收新分配的 `String`，且元素 ID 依赖临时 index；工具卡片折叠时也构建全部步骤元素。
- 每帧调用 `context_meter_snapshot`（全量扫描 Session + 重建上下文投影）和 `ChatStats::from_session`。
- `on_scroll` 无条件 `cx.notify()` 重绘根视图。
- 打开员工对话时同步读取和解析整份 JSONL 会话文件，阻塞 UI 线程；800ms 轮询在 UI 线程打开 SQLite。

### 实现

- [x] 流式更新合批：`schedule_chat_stream_notify` 将 `Delta`/`Reasoning`/`ToolProgress` 合并为约 33ms 一次重绘；回合结束/错误/取消立即刷新。
- [x] 缓存派生时间线：`ChatState` 保存 `timeline_cache` 与 `TimelineKey`（目标、消息长度/最后消息内容长度、工具状态、entries 哈希、roster 哈希），仅输入变化时重建；`TimelineEntry` 文本与推理改为 `SharedString`，避免每帧重新分配字符串。
- [x] 分段渲染消息：默认只构建最新 24 条时间线条目，顶部提供「显示更早消息（还有 N 条）」按 24 条增量加载；避免长会话一次性构建全部 Markdown/工具元素（`v_virtual_list` 需要预先测量全部变高行，当前 Markdown 使用分段窗口 + 高度缓存替代）。
- [x] 工具步骤折叠：普通状态下每条助手消息最多构建前 4 步工具卡片，剩余显示「还有 N 步 · 点击展开」；展开/收起状态保存在 `ChatState.expanded_tool_groups`。
- [x] 缓存会话指标：`ChatState` 保存 `cached_snapshot`、`cached_stats` 与 `metrics_dirty`；`ensure_chat_metrics` 只在会话加载/回合结束/新会话/AI 设置变化时重算；`context_meter_snapshot` 返回缓存值与 `chat_status_dock` 使用缓存统计。
- [x] 滚动通知收敛：`on_chat_scroll` 仅在 `follow_bottom` 状态翻转时返回 true 并触发 `cx.notify()`，普通滚动不再重建根视图。
- [x] 异步加载会话：`load_chat_session_async` 在后台线程读取/解析 JSONL、生成消息与输入历史、必要时创建新会话文件；`session_request` 作为代次丢弃过期结果；加载期间显示「正在加载会话…」并暂缓发送。
- [x] 新会话/打开员工时重置时间线缓存、可见窗口、工具展开组与会话请求代次。
- [x] `chat.rs` 滚动/合批辅助拆到 `chat/scroll.rs` 以满足单文件行数限制。

## 3. 验证

- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `cargo test --locked --package pg-employee --package graphite-company`

## 进度记录

- 2026-12-30：在 worktree `fix/employee-ui-perf` 基于当前主工作区快照（含 DOC-095/DOC-096 并行改动）实现本计划；完成窗口激活/侧栏切换刷新修复、GLB 模型缓存与形象帧差分失效、对话流式合批、时间线/指标缓存、消息分段渲染、工具步骤折叠、异步会话加载与滚动通知收敛。验证：`cargo fmt --all -- --check` 通过；`python -I scripts/check_file_lines.py` 通过（830 文件最大 800）；workspace clippy `-D warnings` 通过；`pg-employee` 与 `graphite-company` 测试通过（graphite-company 523 passed / 1 ignored）。
