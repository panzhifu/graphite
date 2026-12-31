# [DOC-101] 统一取消入口与失败上报 L3 TODO

> 状态：[已实现]
> 目标：统一员工对话输入框取消当前回合（包括后台智能体消息处理），并将员工失败结构化上报至管理者链和 L3，补充任务阻塞与通知。
> 相关：[DOC-095 Agent 语音与气泡](39-AGENT-VOICE-BUBBLE-NOTIFICATION-TODO.md)、[DOC-096 消息权限与后台回合](40-MESSAGE-PERMISSION-AUTO-TURN-TODO.md)、[DOC-100 任务 ID 与消息引用](44-TASK-ID-MESSAGE-REFERENCE-TODO.md)

## 1. 统一输入框取消

- [x] 输入框停止/取消按钮在 `chat.streaming || chat_busy.is_busy(target)` 时显示，覆盖后台同事消息回合；有草稿时同时保留发送（打断后台回合）。
- [x] `cancel_chat` 区分用户直接回合与后台 peer 回合：后台回合只请求取消并保留聊天记录，返回“已请求取消后台消息处理”或“当前没有正在运行的可取消回合”提示。
- [x] `BusyRegistry` 增加 `preparing` 取消注册：`message_worker` 在 `mark_processing` 前注册 cancellation token，消除 processing 与进入 deliver 之间的取消空窗；`is_busy` / `cancel_active` / 用户回合抢占均覆盖 preparing。
- [x] `WorkerDeliveryService::deliver` 在进入后立即检查取消 token；新增前序取消与 `is_busy` 测试。

## 2. 失败上报与 L3 汇总

- [x] 新增 `company_workbench/failure_report.rs` 与 `company_failure_reports` 表，保存失败员工、任务/消息/线程、错误、上报链与时间。
- [x] 上报链解析：直属 `manager_id` → 部门总管/上级部门总管 → L3（`LEVEL_BOSS`，优先 `GH-0000`）→ 原消息发送方；去重并记录 L3 目标。
- [x] `message_worker` 在接收方不在任、处理失败（含自动回合上限等）时记录失败报告、向操作者发送 Error 级通知（标题含 `L3 需要关注`，action 定位 L3，无 L3 时定位任务）。
- [x] 失败消息带 `task_id` 时自动将未结束任务置为 `Blocked`（`委派消息处理失败：<错误>`），复用任务阻塞通知。
- [x] L3 与上报链员工系统提示新增 `待处理失败上报` 段（最近 7 天未解决，最多 10 条），由 L3 汇总告知用户；失败上报为参考数据、不授予权限。
- [x] 测试覆盖：上报链与 L3 选择、失败提示文本、任务失败自动阻塞、取消准备阶段可见可取消。

## 验证

- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `graphite-company` 测试

## 进度记录

- 2026-12-31：实现统一输入框取消与取消时序修复；新增失败报告表、管理者/L3 上报链、L3 提示注入、任务失败自动 Blocked 与系统通知；补充测试。
- 2026-12-31：修复取消后台消息后输入框仍显示停止键：`BusyRegistry` 合并为单一互斥状态，取消 active/preparing 后台回合时立即移出忙碌集合；用户回合保留独占槽位至线程退出；界面改用 `is_peer_busy` 区分后台回合与残留用户槽位，补充取消即时清除与竞态测试。
