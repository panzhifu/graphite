# [DOC-107] Durable 事件日志、投影与 Outbox Worker lanes TODO

> 状态：进行中（第一阶段 + 阶段 5/6 裁剪、心跳、投影迁移与任务对账已实现）
> 目标：借鉴 `reference/t3code/apps/server/src/orchestration-v2/`（EventSink、EffectOutbox、EffectWorker、ProjectionStore、StepRetention）的原则，为公司应用引入持久化事件日志、投影快照、命令回执与 Outbox worker lanes，把任务账本、消息 worker 与审计从“SQLite 表 + 内存队列”升级为崩溃可恢复、按 lane 保序、跨版本可解码的持久编排。
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-063 Agent 公司工作台技术设计](12-AGENT_COMPANY_WORKBENCH.md)、[DOC-106 员工 AgentBackend](50-AGENT-BACKEND-TODO.md)、[DOC-041 Agent 核心](09-AGENT_CORE.md)

## 1. 借鉴原则与第一阶段映射

| T3 原则 | Graphite 第一阶段落地 |
| --- | --- |
| 先提交事件 + 投影 + 回执 + outbox，再通知 | `orchestration::commit_in` 在单个 SQLite 事务中写入 `company_events`、`company_projections`、`company_outbox`、`company_receipts`；消息/审计/任务领域更新与这些写入共用同一事务 |
| per-thread 保序；卡住的 provider 不阻塞 Stop 或 cleanup | Outbox 以员工 id 为 `lane`，同一 lane 同时最多一个 `in_flight` effect（SQL 条件 claim）；消息 worker 改为 3 个并发 lane 线程，单个外部 Agent 卡住只占一条 lane；取消仍经 `BusyRegistry` 取消 token 并终止外部进程 |
| 重启回收丢失进程的 effect | `recover_lost_effects(pid, now)` 把 `in_flight` 且 `owner_pid != 当前进程` 或租约过期的 effect 重新置为 `pending`；租约为 1 小时防长回合被误回收；worker 启动时执行一次回收 |
| 投影持久化、有界日志不能重建、旧事件跨版本可解码 | 投影存入 `company_projections(name, schema_version, last_seq, state)` 独立于事件日志；事件带 `schema_version`，`decode_payload` 接受旧版本并由 serde default 补字段，拒绝未知新版本；`ProjectionEnvelope::decode` 同样按版本校验 |
| 有界日志裁剪不丢持久化输出 | 第一阶段保留全部事件（不裁剪）；投影不依赖日志重建；后续裁剪只删事件行，保留投影与 outbox，消息/任务正文仍在其领域表 |

## 2. 数据形状与表结构 [第一阶段]

`apps/graphite-company/src/company_workbench/orchestration.rs`（表结构/类型/事务提交）与 `orchestration/store.rs`（`DurableOrchestrator` 句柄）：

```rust
pub const CURRENT_EVENT_VERSION: u32 = 1;
pub const CURRENT_PROJECTION_VERSION: u32 = 1;
pub const MAX_EFFECT_ATTEMPTS: u32 = 5;
pub const DEFAULT_LEASE_SECS: i64 = 3600;

pub struct CompanyEvent {
    pub kind: String,
    pub entity_id: String,
    pub schema_version: u32,
    pub payload: serde_json::Value,
}

pub struct PendingEffect {
    pub effect_id: String,
    pub lane: String,
    pub kind: String,
    pub schema_version: u32,
    pub priority: u8,
    pub payload: serde_json::Value,
}

pub struct PendingProjection {
    pub name: String,
    pub schema_version: u32,
    pub state: serde_json::Value,
}

pub struct PendingReceipt {
    pub key: String,
    pub kind: String,
    pub result: serde_json::Value,
}

pub struct CommitBatch {
    pub events: Vec<CompanyEvent>,
    pub effects: Vec<PendingEffect>,
    pub projections: Vec<PendingProjection>,
    pub receipt: Option<PendingReceipt>,
}

pub enum CommitOutcome {
    Committed { seqs: Vec<i64> },
    AlreadyApplied { result: serde_json::Value },
}

pub struct DurableOrchestrator { /* Connection */ }
```

SQLite 表（与公司库 `agent-company/agent_company.db` 同库）：

```sql
company_events(seq INTEGER PRIMARY KEY AUTOINCREMENT, event_id TEXT UNIQUE, kind TEXT,
               entity_id TEXT, schema_version INTEGER, payload TEXT, created_at INTEGER)
company_projections(name TEXT PRIMARY KEY, schema_version INTEGER, last_seq INTEGER,
                    state TEXT, updated_at INTEGER)
company_outbox(id INTEGER PRIMARY KEY AUTOINCREMENT, effect_id TEXT UNIQUE, lane TEXT,
               kind TEXT, schema_version INTEGER, payload TEXT, status TEXT, attempts INTEGER,
               owner TEXT, owner_pid INTEGER, lease_until INTEGER, last_error TEXT,
               priority INTEGER, created_at INTEGER, updated_at INTEGER)
company_receipts(key TEXT PRIMARY KEY, kind TEXT, result TEXT, created_at INTEGER)
```

`DurableOrchestrator` API：

- `open(path)` / `in_memory()` / `from_connection(connection)`，初始化表和 `busy_timeout`
- `commit(batch) -> CommitOutcome`：回执 key 已存在时返回 `AlreadyApplied` 且不写任何行；否则在一个 `BEGIN IMMEDIATE` 事务里写事件、回执、outbox（同一 `effect_id` 可重新置 pending）与投影快照（`last_seq` 取已有与本次事件最大 seq）
- `events_after(after_seq, limit)` / `events_for_entity(entity_id, limit)`
- `projection(name) -> Option<PersistedProjection>`，`PersistedProjection::decode<T>()` 校验 `schema_version <= CURRENT_PROJECTION_VERSION` 后反序列化（旧字段用 serde default）
- `claim_next_effect(owner, owner_pid, now, lease_secs)`：按 `priority ASC, id ASC` 选择 `pending` 且该 `lane` 无 `in_flight` 的 effect，置 `in_flight`、`attempts += 1`、写 owner/pid/lease
- `complete_effect(effect_id)`、`release_effect(effect_id)`（回退 attempts）、`fail_effect(effect_id, error, retryable)`（未超过 `MAX_EFFECT_ATTEMPTS` 重新 pending，否则 failed）
- `recover_lost_effects(current_pid, now) -> usize`（超过尝试上限的置 failed）
- `receipt(key)`、`outbox_effect(effect_id)`、`pending_effect_count(kind)`

## 3. 领域接入 [第一阶段]

### 3.1 消息总线与 worker lanes

- `MessageBus` 初始化时同时创建 orchestration 表；`create_many` 在原有消息+投递事务内追加 `message.queued` 事件、每个收件人一个 `message.deliver` outbox effect（`lane=recipient`，`effect_id=message:<message_id>:<recipient>`，priority 沿用投递优先级）和 `message_board` 投影快照。
- `mark_processing` / `complete_reply` / `mark_failed` / `mark_cancelled` / `requeue_processing` / `reset_for_retry` 在同一事务写对应 `message.processing` / `message.replied` / `message.failed` / `message.cancelled` / `message.requeued` / `message.queued(retry=true)` 事件与刷新 `message_board` 投影（各状态计数）；`reset_for_retry` 同时把对应 effect 重新置 `pending`。
- `message_board` 投影状态：`{ "counts": { "queued": n, "processing": n, "replied": n, "delivered": n, "failed": n, "cancelled": n, "other": n } }`。
- `MessageWorker` 启动 3 个 lane 线程（`owner = <pid>:<slot>`）；每个线程首次可用时调用 `recover_lost_effects`。每次 tick：
  1. `claim_next_effect`；
  2. 读取 effect payload `{ message_id, recipient_employee_id }` 与投递记录：`replied/delivered/failed/cancelled` → 直接 `complete_effect`；`processing`（上次崩溃遗留）→ `requeue_processing` 后继续；`queued` → 正常处理；
  3. `BusyRegistry` 正在占用该员工 → `release_effect` 等下一轮；否则执行 `process_job`；
  4. `Done` → `complete_effect`，`Requeue`（员工忙）→ `release_effect`，基础设施错误 → `fail_effect(retryable=true)`。
- 保留现有 `BusyRegistry` 抢占、取消、自动回合预算、失败上报与通知。

### 3.2 任务账本事件与投影

- `TaskRepository` 新增默认方法 `event_log_path() -> Option<&Path>`；`CanvasTaskRepository` 在 `<config>/agent-company/company_tasks.graphite` 同目录下返回 `agent_company.db`。
- `TaskLedger` 保存事件日志路径；每次状态真正变化（`before_status != after_status`）后追加 `task.transition` 事件（`entity_id=task_id`，payload 含 `task_id/from/to/revision/assignee_id/department_id/project_id/actor_id/note`）并写入 `task_board` 投影（各状态计数 + 任务摘要数组）。任务画布与 SQLite 仍是两个存储，第一阶段为尽力写入（失败仅日志），不声称跨存储 ACID。

### 3.3 审计事件

- `CompanyPermissions::record_audit` 在写 `company_permission_audit` 的同一事务追加 `audit.recorded` 事件（`entity_id=target`，payload 含 actor/target/action/capability/detail）并初始化 orchestration 表。

## 4. 与 UI / CLI / 插件的关系

第一阶段持久化投影与事件供宿主、CLI 与插件通过 `DurableOrchestrator` 读取；现有 UI/CLI/插件仍读领域表（`company_messages`、任务画布、`company_permission_audit`），两者在同一事务写入，保持一致。把所有读取路径迁移到投影/事件是后续阶段，不在本阶段破坏现有界面。

## 5. 已知限制与后续 [未来]

- 事件日志提供 `prune_events_before` / `prune_events_to_keep`（仅裁剪所有投影 checkpoint 覆盖范围并记录 `pruned_through_seq`），消息 worker 首次启动时按 `DEFAULT_EVENT_RETENTION` 执行一次；尚无按时间窗口或配置项的自动保留策略，消费者需检查 `pruned_through_seq` 识别缺口。
- 事件日志与任务画布文件不是同一存储事务；任务画布保存成功后事件写入失败只记日志，`TaskLedger::reconcile_projection` 在消息 worker 首次启动时按任务画布对账修复 `task_board` 投影与缺失/移除事件，但两次启动之间仍可能出现暂时不一致。
- Outbox 已支持租约心跳（`heartbeat_effect` + worker 长回合心跳线程，默认租约 120 秒）与丢失 owner 回收，但仍以单进程 `owner_pid` 模型为主，多进程并发写同一公司库不在第一阶段范围。
- 消息会话 JSONL、技能市场、权限表等尚未全部事件化；UI/CLI/插件仍读领域表，尚未迁移到 `message_board` / `task_board` 投影。
- 投影提供 `migrate_projection`（按版本调用迁移函数并保留 `last_seq`），但没有内置各投影的具体迁移步骤或缺失投影自动重建工具。

## 6. 实施清单

### 阶段 1：编排核心 [第一阶段]

- [x] 新增 `company_workbench/orchestration.rs`：表结构、`CompanyEvent`/`PendingEffect`/`PendingProjection`/`PendingReceipt`/`CommitBatch`/`CommitOutcome`、`DurableOrchestrator`。
- [x] `commit`：回执幂等；事件 + 投影 + outbox + 回执同事务；投影 `last_seq` 计算；outbox upsert 重排队。
- [x] `claim_next_effect` lane 保序 + priority；`complete/release/fail`；`recover_lost_effects` 按 owner_pid/lease 回收并处理尝试上限。
- [x] 事件/投影跨版本解码测试：旧 schema_version + 缺省字段可解码，未知新版本拒绝；投影持久化重开恢复。

### 阶段 2：消息总线与 Worker lanes [第一阶段]

- [x] `MessageBus`：初始化 orchestration 表；`create_many` 写事件/outbox/投影；所有状态迁移写事件与 `message_board` 投影；`reset_for_retry` 重排 outbox。
- [x] `MessageBus::delivery_job(message_id, recipient)` 读取投递 + 消息 + 状态供 worker 对账。
- [x] `MessageWorker` 改为 3 个 lane 线程，启动回收遗留 effect，claim → 对账 → 处理 → complete/release/fail；`process_job` 返回 `Done`/`Requeue`。

### 阶段 3：任务与审计 [第一阶段]

- [x] `TaskRepository::event_log_path` + `CanvasTaskRepository` 实现；`TaskLedger` 状态变化写 `task.transition` 事件与 `task_board` 投影。
- [x] `CompanyPermissions::record_audit` 同事务写 `audit.recorded` 事件并初始化 orchestration 表。

### 阶段 5：裁剪、Outbox 心跳与投影迁移（继续实现）

- [x] `DurableOrchestrator::prune_events_before(before_seq)`：仅裁剪已被所有投影 checkpoint 覆盖的事件，记录 `pruned_through_seq` 水位；投影、outbox、领域表与回执不受影响；无投影时拒绝裁剪；新增 `pruned_through_seq()` 供消费者识别事件缺口。
- [x] `DurableOrchestrator::heartbeat_effect(effect_id, owner, owner_pid, now, lease_secs)`：续租校验 owner/pid/状态；默认租约改为 120 秒；消息 worker 在 `process_job` 期间启动独立心跳线程（间隔约租约 1/3）并在收尾前停止。
- [x] `DurableOrchestrator::migrate_projection(name, target_version, migrate)`：校验版本（拒绝降级/未知未来版本/缺失投影），调用迁移函数更新投影状态与 `schema_version`，保留 `last_seq`。
- [x] 单测：裁剪边界与水位/无投影拒绝/投影与 outbox 保留；心跳续租阻止回收/owner 不匹配返回 false；投影迁移版本与状态更新/拒绝降级与缺失。

### 阶段 6：自动保留策略与任务账本对账（继续实现）

- [x] `DurableOrchestrator::prune_events_to_keep(keep_last)`：保留最近 N 条事件，仍受所有投影 checkpoint 限制；`DEFAULT_EVENT_RETENTION` 并在消息 worker 首次启动时执行一次裁剪与日志。
- [x] `TaskLedger::reconcile_projection`：以任务画布为真相源重建/校正 `task_board` 投影；对缺失、状态或 revision 变化的投影条目补写带 `reconciled=true` 的 `task.transition` 事件，对消失任务写 `task.removed` 事件；幂等（一致时 0 写入）；消息 worker 首次启动时调用一次并记录结果。
- [x] 单测：自动按条数裁剪与 checkpoint 限制；对账幂等、陈旧投影修复、任务移除事件与非空投影一致快照。

### 阶段 4：文档与验证 [第一阶段]

- [x] 更新 `docs/00-DOCUMENT_INDEX.md`、`docs/17-COMPANY-PILOT.md`、`docs/11-AI_WORKFLOW.md`（新增 `pstack-todo-first` skill）。
- [x] 新增项目 skill `.agents/skills/pstack-todo-first/` 并同步 `.claude/skills/pstack-todo-first/`。
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `cargo test --locked --package graphite-company`

## 进度记录

- 2026-12-31：创建 TODO 文档与 `pstack-todo-first` skill（`.agents/skills` + `.claude/skills` 副本），登记 DOC-107。
- 2026-12-31：完成 `company_workbench/orchestration.rs`：表结构、版本化 `CompanyEvent` / `PersistedProjection`、`CommitBatch` / `PendingEffect` / `PendingProjection` / `PendingReceipt`、`DurableOrchestrator`（commit、回执幂等、事件查询、投影读取、`claim_next_effect` lane 保序 + 优先级、complete/release/fail 尝试上限、`recover_lost_effects`）。
- 2026-12-31：消息总线接入：新增 `message_bus/events.rs` 与 `message_bus/schema.rs`；`create_many` 写 `message.queued` 事件 + 每收件人 `message.deliver` effect + `message_board` 投影；处理/回复/失败/取消/重排/重试状态迁移同事务写事件与投影并重排 effect；新增 `delivery_job` 对账查询。
- 2026-12-31：消息 worker 改为 3 个并发 lane 线程，启动回收遗留 effect，按 claim → 对账 → 处理 → complete/release/fail 运行；`process_job` 返回 `JobOutcome::{Done, Requeue}`。
- 2026-12-31：任务账本与审计接入：`TaskRepository::event_log_path`、`CanvasTaskRepository` 同目录 db 路径、`TaskLedger` 写 `task.transition` 事件 + `task_board` 投影；`CompanyPermissions::record_audit` 同事务写 `audit.recorded` 事件。
- 2026-12-31：新增 `orchestration_tests.rs` 10 项测试（事务提交/回执幂等/版本解码/lane 保序与优先级/attempt 上限/lost owner 与租约回收/投影形状/消息迁移与重试 effect/任务转换/审计事件）。
- 2026-12-31：按职责拆分以满足 800 行限制：`orchestration.rs` + `orchestration/store.rs`、`message_bus.rs` + `message_bus/{events,query,schema}.rs`。
- 2026-12-31：验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package graphite-company`（562 passed / 3 ignored，含 10 项编排测试）。
- 2026-12-31：继续实现 DOC-107 阶段 5：`orchestration` 新增 `company_orchestration_meta` 表、`prune_events_before` / `pruned_through_seq`（仅裁剪所有投影 checkpoint 覆盖的事件，保留投影/outbox/回执/领域表，无投影拒绝）、`heartbeat_effect`（owner/pid 校验续租，默认租约 120 秒）、`migrate_projection`（拒绝降级/未来版本/缺失投影，迁移状态并保留 `last_seq`）；消息 worker 在 `process_job` 期间启动租约心跳线程并在收尾前停止；新增 3 项编排测试（裁剪边界与水位、心跳续租与 owner 校验、投影迁移）。
- 2026-12-31：继续实现 DOC-107 阶段 6：新增 `DEFAULT_EVENT_RETENTION` 与 `prune_events_to_keep`；`TaskLedger` 抽出 `board_entries` 并新增 `reconcile_projection`（缺失/状态/revision 变化补写 `reconciled=true` 的 `task.transition`，消失任务写 `task.removed`，投影一致时 0 写入）；消息 worker 首次启动（进程内只跑一次）在回收 outbox 后执行事件裁剪日志与任务投影对账日志；新增 2 项编排测试。
- 2026-12-31：阶段 6 最终验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（866 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package graphite-company`（576 passed / 3 ignored，含 15 项编排测试）。
- 2026-12-31：阶段 5 最终验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（866 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package graphite-company`（574 passed / 3 ignored，含 13 项编排测试）。
