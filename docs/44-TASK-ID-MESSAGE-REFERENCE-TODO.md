# [DOC-100] 任务 ID 复用与消息任务引用 TODO

> 状态：[已实现]
> 目标：统一任务响应中的任务 ID 字段、让智能体复用已知 task_id 降低重复搜索，并在消息中结构化保存/展示任务引用（标题与状态）。
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-079 工具运行时](25-TOOL_RUNTIME_TODO.md)、[DOC-093 公司对话流](37-CONVERSATION-HISTORY-TODO.md)

## 1. 任务 ID 统一

- [x] `company.task.query list` 任务项同时返回 `task_id` 与 `id`。
- [x] `task_json` 完整任务对象同时返回 `task_id` 与 `id`（create/get/assign/update/review/cancel/pull_request 等全部统一）。
- [x] 工具描述与系统提示词明确：task_id 稳定；已知时直接传给 get/assign/set_project/set_department/set_priority/update/review/cancel/pull_request/match，不要重复 list 搜索。

## 2. 消息任务引用

- [x] `company_messages` 表结构新增 `task_id TEXT` 列（不保留旧库兼容代码；本机数据库已手动加列），消息记录/查询/重试/队列投递结构携带 `task_id`。
- [x] `company.message.send` 与 `company.message.broadcast` 新增可选 `task_id` 参数；发送前校验任务存在，写入 `message.send`/`message.broadcast` 审计。
- [x] `company.message.query` 返回 `task_id` 与 `task {task_id, title, status}`。
- [x] 后台 peer worker 投递时在消息正文前附加 `[关联任务 task_id=...]` 提示接收员工直接复用 ID；系统提示词要求分发任务时使用 `task_id` 参数，不需要重复搜索。
- [x] 对话时间线 `MessageRecord` / `TimelineEntry` 携带任务引用，UI 气泡底部展示任务标题、当前状态与 task_id（任务标题/状态在消息加载时从任务账本解析）。
- [x] 测试覆盖：消息任务引用持久化与查询摘要解析、非法 task_id 拒绝、时钟线字段传播、队列投递 task_id、任务 task_id/id 统一。

## 验证

- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `graphite-company` 测试

## 进度记录

- 2026-12-31：完成 task_id/id 字段统一、消息结构化 task_id（含旧库迁移）、查询任务标题/状态、peer worker 任务上下文注入、时间线任务徽标与提示词指引；补充测试并验证。
- 2026-12-31：验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`pg-agent-core`/`pg-employee` 测试、`graphite-company` 531 passed / 1 ignored；release 构建并安装 `~/.local/bin/graphite-company`。
