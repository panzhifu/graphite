# [DOC-103] Agent 循环预算、无进展守卫与后台累计预算 TODO

> 状态：已实现
> 目标：交互式根回合保持无硬步数上限，增加时间/token 安全预算提醒；为后台同事消息回合启用有界回合预算；升级循环守卫识别交替/周期性重复与重复输出；按员工累计连续自动回合的 token 与墙钟时间预算。
> 相关：[DOC-102 文件读取账本与无步数上限](46-READ-LEDGER-UNBOUNDED-LOOP-TODO.md)、[DOC-096 消息自动回合与权限](40-MESSAGE-PERMISSION-AUTO-TURN-TODO.md)、[DOC-089 工具 Schema 与循环加固](33-TOOL-SCHEMA-SEARCH-TODO.md)

## 1. 回合预算 `TurnBudget`

- [x] `pg-agent-core` 新增 `TurnBudget`：`soft_steps` / `hard_steps` / `warn_wall_time` / `max_wall_time` / `warn_total_tokens` / `max_total_tokens`。
- [x] 默认值按场景区分：
  - `TurnBudget::interactive()`：无硬步数上限、无硬时间/token 上限；仅提供时间（默认 10 分钟）与累计 token（默认 1,000,000）安全提醒。作为 `AgentLoop` 默认预算。
  - `TurnBudget::background()`：后台/同事消息回合使用软 50 / 硬 100 轮工具调用、5 分钟提醒 / 10 分钟硬上限、800,000 token 提醒 / 2,000,000 token 硬上限。
  - `TurnBudget::unlimited()`：测试与嵌入场景可显式关闭全部预算。
- [x] `AgentLoop` 新增 `with_turn_budget` 与 `turn_budget()`；显式 `with_step_limit` 保持兼容（与 `hard_steps` 取更严者）。
- [x] 预算跟踪：
  - 工具轮次语义与现有 `step` 一致（仅工具轮次/成员 settle/插话轮次递增）。
  - token 累计主模型请求与压缩摘要请求的 `input_tokens + output_tokens`。
  - 墙钟时间统计本回合执行时间，审批等待（显式审批与工具权限审批）不计入。
  - 软步数到达时注入一次收尾提醒；时间/token 提醒按阈值周期重复注入。
  - 硬上限到达时追加系统说明并以 `TurnEndReason::BudgetExhausted` 结束，不视为 `Error`。

## 2. 循环守卫升级

- [x] `RepeatGuard` 在保留连续相同调用提醒（3/5/8 及每 5 次）的同时，增加滑动窗口（最近 16 次）重复检测：同一调用非连续出现 4 次即提醒，可识别 `A,B,A,B` 交替循环；离开窗口后可再次提醒。
- [x] 新增 `RepeatedOutputGuard`：同一工具连续返回相同成功结果时按 3/5/8 次提醒“可能没有实际进展”（失败重复仍由 `ConsecutiveFailureGuard` 负责，避免重复提示）。
- [x] 守卫提醒保持纯建议、不硬停回合；仅显式 `hard_steps`/`step_limit` 或资源硬上限会结束回合。

## 3. 后台/同事消息与累计预算

- [x] 后台同事消息回合（`employee/chat/peer.rs`）使用 `TurnBudget::background()`。
- [x] `agent_company.db` 的 `company_employee_auto_turns` 增加 `tokens`、`wall_ms` 列（不保留旧库兼容代码，本机现有数据库手动迁移），按员工累计连续自动回合资源消耗。
- [x] `try_begin_auto_turn` 在原有 12 次回合上限之外检查累计 token/时间上限并返回明确原因；`AUTO_TURN_RESET_SECS` 超时或用户主动对话时随行一起清零。
- [x] 后台回合结束后把本回合 `SessionEvent::Usage` 的 token 与实际墙钟时间写回 `charge_auto_turn_usage`。
- [x] 后台回合因 `MaxSteps` / `BudgetExhausted` 没有回复时返回明确的预算耗尽错误，走现有失败上报与任务阻塞链路。

## 4. 文档与测试

- [x] 更新 `docs/00-DOCUMENT_INDEX.md`。
- [x] `pg-agent-core` 测试：默认无步数上限保持；`hard_steps` 返回 `MaxSteps`；token 硬上限返回 `BudgetExhausted`；时间/token 提醒只注入一次/按周期；软步数提醒；审批等待暂停计时；压缩摘要 token 计入预算；交替循环与重复输出提醒。
- [x] `graphite-company` 测试：连续自动回合累计 token/时间上限、燃烧后拒绝下一次、超时/用户对话重置、charge 累加。
- [x] 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、定向测试 `pg-agent-core` / `graphite-company`。

## 进度记录

- 2026-12-31：创建 DOC-103，确定方案：交互式根回合仅做时间/token 安全提醒、不设硬步数上限；后台回合有界预算；按员工累计连续自动回合资源预算；守卫升级为滑动窗口周期检测与重复输出检测。
- 2026-12-31：实现 `loop_engine/budget.rs`（`TurnBudget::interactive/background/unlimited`、`BudgetTracker`、`TurnEndReason::BudgetExhausted`），主循环接入软/硬步数与时间/token 预算，审批等待暂停计时，压缩摘要 token 计入预算并同步 `TurnEndReason` 各宿主映射；`RepeatGuard` 增加最近 16 次调用滑动窗口（同签名 4 次触发一次交替/周期提醒，离开窗口后可再次触发），新增 `RepeatedOutputGuard`（成功输出连续相同 3/5/8 及每 5 次提醒）。
- 2026-12-31：后台同事消息回合接入 `TurnBudget::background()`；`company_employee_auto_turns` 增加 `tokens`/`wall_ms`（不保留旧库兼容代码，本机数据手动迁移），`try_begin_auto_turn` 检查回合数/累计 token/累计时间上限，`charge_auto_turn_usage` 写回本回合 usage token 与墙钟时间，超时或用户对话重置整条链；`BudgetExhausted`/`MaxSteps` 无回复时走失败上报。
- 2026-12-31：验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（839 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-agent-core`（122 lib + 37 + 10 + 6 + 2 通过）、`cargo test --locked --package graphite-company`（544 passed / 3 ignored）。顺带修复 `pg-voice` 在 Windows `cfg` 下 `tts.rs` 变量未使用的编译告警以通过 workspace clippy。

- 2026-12-31：移除 `MessageBus::from_connection` 中旧库 `ALTER TABLE` 兼容代码；本机 `agent_company.db` 已手动迁移并验证（备份于 `~/.local/share/graphite-migrations/loop-budget-remote-compaction-20261231-103119/`），release 二进制已覆盖安装到本机程序目录。
