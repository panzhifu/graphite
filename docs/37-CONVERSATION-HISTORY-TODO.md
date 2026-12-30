# [DOC-093] 公司对话流统一、回合取消、输入历史与 L3 Skill 管理 TODO

> 状态：[已实现]
> 目标：统一用户与 Agent 的对话时间线、提高用户输入优先级、支持取消进行中的回合、按 Pi 语义优化输入框历史导航，并允许 L3 管理自己的 skill 技能。
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-041 Agent 核心](09-AGENT_CORE.md)、[DOC-079 工具运行时](25-TOOL_RUNTIME_TODO.md)

## 1. 统一对话时间线

- [x] `SessionRecord` 增加可选时间戳 `at: Option<i64>`（`#[serde(default)]` 兼容旧 JSONL），用于用户消息与 MessageBus 消息按时间合并。
- [x] 新增 `employee/chat/timeline.rs` 纯展示模型 `ChatTimelineEntry`（发送者/接收者/回复对象、正文、图片、工具、时间、投递状态、是否可取消）。
- [x] 时间线合并：直接对话来自 `Session`，员工↔员工消息来自 `MessageBus.involving(employee_id)`；`SessionEvent::PeerMessage` 按 `message_id` 与 MessageBus 去重。
- [x] 移除独立“消息”按钮、未读消息浮层与 `messages_open/message_entries/messages_scroll` 状态；对话区统一渲染时间线，只显示发送者名称，不再显示“同事消息”标签。
- [x] 回复消息显示 `发送者 · 回复 原发送者名称`；发送者/收件人名称从员工名册解析（名称 + 展示编号）。
- [x] 后台消息更新时，800ms 轮询刷新当前打开对话的时间线；进入对话时加载时间线并标记已读。

## 2. 回合优先级与调度

- [x] `BusyRegistry` 升级为按员工维护运行回合的协调器：`User(0) > PeerDirect(1) > PeerBroadcast(2)`，同级按消息 ID FIFO；记录取消 token 与消息 ID。
- [x] `company_message_deliveries` 增加 `priority INTEGER NOT NULL DEFAULT 0`（`ALTER TABLE` 兼容旧库）；直接消息 `priority=1`，广播 `priority=2`；`queued_deliveries` 按 `priority ASC, message_id ASC` 排序。
- [x] 用户发起对话时以最高优先级抢占：若目标员工正在跑后台 peer 回合，取消该回合并标记投递为 `cancelled`，随后启动用户回合；若已有用户回合则保持现有插话机制。
- [x] 后台 worker 跳过有用户回合等待/运行的员工，并跳过已排队用户回合。

## 3. 取消对话

- [x] 对话面板头部在任意回合运行中（用户回合或后台 peer 回合）显示「取消」按钮；输入区保留流式取消按钮。
- [x] `ChatState.cancel` 取消用户回合；`BusyRegistry::cancel_active(employee_id)` 取消后台 peer 回合的 token。
- [x] 后台回合取消后 `MessageBus::mark_cancelled(message_id, recipient)` 标记 `cancelled`，不写回复、不计未读、不自动重试；原发送者可通过 `company.message.retry` 重试。
- [x] 时间线显示 `queued/processing/failed/cancelled` 状态，取消后实时刷新。

## 4. 输入框历史导航（Pi 语义）

- [x] 历史数据：最新在前、最多 100 条、去重；保存 `historyIndex`（-1 未浏览）与完整草稿快照（文本 + 光标位置）。
- [x] ↑：仅当光标在第 0 行且（输入框为空 或 正在浏览历史 或 光标在第 0 列）时切换上一条历史；否则在第 0 行跳到行首，否则光标上移一行。
- [x] ↓：仅当正在浏览历史且光标在最后一行时切换下一条历史（回到最新恢复草稿与光标）；否则在最后一行跳到行尾，否则光标下移一行。
- [x] ←/→：始终只移动光标，不切换历史。
- [x] 进入历史时保存草稿；↑ 取出的条目光标放开头，↓ 取出的放末尾；输入字符或外部设置文本退出历史浏览。
- [x] 保留可选独立历史快捷键（Ctrl+P/Ctrl+N）直接浏览历史。
- [x] 测试覆盖边界判断、草稿恢复、光标放置、100 条上限/去重、退出历史浏览。

## 5. L3 自有 Skill 管理

- [x] 新增工具 `company.skill.manage_own`（deferred，category `skill`）：`action = add | edit | delete`，参数 `skill_id`、`title?`、`description?`、`markdown?`、`expected_version?`。
- [x] 权限：能力 `company.skill.manage` + `LEVEL_BOSS`（仅 L3）；只允许操作分配给自己的 skill；写 `skill.add/skill.edit/skill.delete` 审计。
- [x] `add`：技能文档不存在时创建本地 Skill 节点+映射；已存在但未分配时仅分配给 L3；`markdown` 必填（仅新建时），并把自己加入 `profile.skills`。
- [x] `edit`：要求已分配给自己；修改 markdown/title/description，保留 Skill 元数据、更新 `updated_at`、清空 checksum；支持 `expected_version` CAS（`StaleData`）。
- [x] `delete`：先从自己 `profile.skills` 移除；若其他在职员工不再引用则删除 Skill 节点与映射，否则保留共享文档并返回 `document_deleted:false`。
- [x] `skill_store` 新增创建/编辑/删除/引用查询辅助；`workspace_store::replace_skill` 支持版本校验；`tool_meta`、`prompt` 补充说明；补充测试（L3 增删改成功、L1/L2 拒绝、未分配拒绝、CAS、共享引用保留、审计）。
- [x] 保持 `company.member.update` 修改 L3 自己 `skills` 列表可用。

## 6. 测试与验证

- [x] `message_bus_tests`：优先级排序、广播低于直接消息、`cancelled` 状态、重试、旧库迁移、回复对象名称。
- [x] 调度/取消测试：用户抢占后台、后台让路、FIFO、取消 token 终止、取消不自动重试。
- [x] 时间线测试：Session 与 MessageBus 合并去重、时间排序、发送者/回复名称、状态展示。
- [x] 输入历史测试；Skill 增删改测试。
- [x] 文档更新：`docs/17-COMPANY-PILOT.md`、`docs/09-AGENT_CORE.md`、`docs/00-DOCUMENT_INDEX.md`。
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] 定向测试：`pg-agent-core`、`graphite-company`（含 `--all-targets --all-features`）
- [x] release 构建并覆盖安装 `graphite-company`

## 进度记录

- 2026-12-30：创建 DOC-093，确定对话时间线统一、用户输入最高优先级、回合取消标记 cancelled、Pi 语义输入历史以及 L3 自有 skill 增删改方案。
- 2026-12-30：完成全部实现：SessionRecord 时间戳、MessageBus priority/cancelled/reply_to_sender_id、BusyRegistry 优先级抢占与取消、统一聊天时间线（移除独立消息面板）、Pi 语义输入历史（含 Ctrl+P/Ctrl+N 直接浏览）、`company.skill.manage_own` add/edit/delete 与 skill_store 辅助；workspace 测试 1782 通过 / 0 失败 / 8 ignored，clippy 通过。
- 2026-12-30：release 构建并覆盖安装 `graphite-company`（备份 `.pre-doc093.bak`，sha256 `115578b525d01b7357edc9f194d021dcbbfd2b01a5f2187810bf7173d87c0beb`）；`pg-employee` 未变（sha256 `df78cad242ba3c82d6761dc7c559848ee21d300054acd3a136d6147215f32e13`）。
- 2026-12-30：修复“新会话仍有消息”：新增 log-only `SessionEvent::TimelineReset { message_id }` 记录新会话的消息基线，`MessageBus::latest_message_id` 取当前最大消息 ID；点击新会话时写入基线并清空 `message_entries`，时间线只展示 `message_id > 基线` 的员工间消息，历史重置事件不进入模型上下文/摘要；补充测试。
- 2026-12-30：重新 release 构建并覆盖安装（备份 `.pre-newsession.bak`，sha256 `777d1ec184e6c2000da0e3dfd45a87a82fc97c89f433d607923282c23bfa92ab`）；`pg-agent-core` 104+37+10+6+2 通过，`graphite-company` 502 通过 / 3 ignored。
- 2026-12-30：修复档案变更后界面不刷新：对话工具结果触发条件扩展到 skill/permission/avatar/hooks/department/memory；`refresh_employees_in_place` 同步刷新打开的档案抽屉与组织管理面板；抽屉每次读取/保存强制同步最新员工快照；窗口重新激活时刷新员工列表。重新 release 构建并安装（备份 `.pre-refresh.bak`，sha256 `1d31590ca8ab275d465c337c90dc07b1fdf47bcd03fea5aad2dc4372d1fd340e`），`graphite-company` 503 通过 / 3 ignored，workspace clippy 通过。
- 2026-12-30：优化对话滚动：新增 `follow_bottom` 状态，底部阈值 48px；用户位于底部或跟随状态时新 delta/tool/peer 消息自动滚到底部；用户上滚后停止强制滚动；`on_scroll` 根据偏移重新判定（48px 内恢复跟随），发送消息/打开会话强制回到底部；补充底部间距单测。
- 2026-12-30：修复切换员工被进行中回合阻塞：点击其他员工切换对话时主动取消上一回合并打开新对话；同一员工保持当前流式会话；避免隐藏的慢/挂起回合导致点击员工不出现对话卡片。
- 2026-12-30：修复流式回复中发送新消息不显示：插话入队时立即在对话时间线追加普通用户气泡（不显示额外状态文字，仍等待模型下一步接受），下一步送达后追加回复占位；取消/回合结束未送达时移除 pending 气泡并恢复文本到输入框；补充插话测试断言。
