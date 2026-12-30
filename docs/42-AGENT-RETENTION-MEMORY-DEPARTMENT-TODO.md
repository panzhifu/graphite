# [DOC-098] 上下文保留、记忆自动核实与部门删除 TODO

> 状态：[已实现]  
> 目标：修复对话每轮读取摘要导致遗忘的问题；让长期记忆自动检查并入库，用户只负责查看和管理；补齐部门删除的领域层、工具层与界面链路。  
> 相关：[09-AGENT_CORE.md](09-AGENT_CORE.md)、[17-COMPANY-PILOT.md](17-COMPANY-PILOT.md)、[28-CONTEXT-POLICY-TODO.md](28-CONTEXT-POLICY-TODO.md)、[37-CONVERSATION-HISTORY-TODO.md](37-CONVERSATION-HISTORY-TODO.md)

## 1. 上下文保留与压缩

### 现状问题

- `compress_session_with_spec` 每次请求都按 `retain_tokens`（默认 20,000）从尾部倒切，更早事件转成确定性摘要；即使总 token 远低于压缩阈值（默认 87,040）也会发生。
- 确定性摘要把用户请求截到 220 字、只保留首条加最近 4 条，助手结论只保留最近 5 条各 240 字，工具结果不留正文，导致早期事实被静默丢弃。
- 真正出现 `SessionEvent::Compaction` 后，`compress_session_with_spec` 仍会对 checkpoint 之后事件再次按 tail 摘要；`prepare_compaction` / `paired_events` 又跳过旧的 `Compaction` 事件，二次压缩会丢掉上一份 checkpoint。
- 摘要边界每轮滑动导致请求前缀变化，KV cache 命中下降。

### 实现任务

- [x] `compress_session_with_spec` 无 checkpoint 时完整渲染所有事件原文，不再每轮按 `retain_tokens` 切分或注入摘要；长工具结果仍只在模型视图做 8192/4096/1024 头尾裁剪，Session 日志保持原样。
- [x] 有 checkpoint 时只输出 `[system prompt, checkpoint, seq ≥ first_kept_seq 事件原文]`；checkpoint 使用带 DSH 风格 preamble 的 `Message::User` 背景消息，内容包在 `<compacted-summary>` 中，不再二次摘要。
- [x] 旧版 `compress_session` 只在真正超出预算时折叠旧事件；预算内保持原文。
- [x] 生成新 checkpoint 时把上一份 checkpoint 摘要传入摘要请求并合并（Pi 风格更新提示），摘要失败回退确定性摘要时也保留旧 checkpoint。
- [x] `context_snapshot_with_spec` 的本地字符预算口径与新的投影一致（按阈值估算上限），同步调整上下文面板显示与测试。
- [x] 单元测试：低于阈值保留全部历史且不出现 `Earlier conversation checkpoint`；有 checkpoint 只保留 checkpoint + 尾部原文；连续两次压缩保留旧摘要；旧版预算内不摘要；工具结果只裁剪模型视图。

## 2. 记忆自动检查与自动保存

### 现状问题

- `company.memory.propose` 与员工档案手动录入都调用 `add_memory`，固定写入 `MemoryStatus::Pending`；只有 `Verified` 记忆进入知识召回。
- 总控 GH-0000 无法通过工具核实自己的记忆，必须人工在档案抽屉点「核实」，流程繁琐。

### 实现任务

- [x] `pg-employee` 新增自动核实写入接口 `add_memory_verified`：执行现有字段校验、归档校验和重复检测；完全相同的记忆返回已有编号（若旧记录为 pending 则顺便转为 verified）；新记忆直接写入 `Verified`；保留 `add_memory` 的旧语义供显式待核实流程与测试使用。
- [x] 新增 `auto_verify_pending_memories` 兼容迁移：应用启动 bootstrap 时把旧的 pending 记忆通过同样检查转为 `Verified`。
- [x] `DirectoryCompany` / `DirectoryStore` 兼容层新增自动核实入口；`company.memory.propose` 工具与员工档案「录入记忆」改用该入口，返回 `status=verified` 和可管理提示，并记录 `memory.auto_verify` 审计。
- [x] 更新 `memory_tool.rs` 描述、`tool_meta.rs`、`prompt.rs`、员工档案表单/提示文案、`knowledge.rs` 注释；保留旧 pending 记忆的「核实」按钮与停用/启用、替代、删除、归档/恢复、搜索等管理能力。
- [x] 测试：工具与档案录入直接变为 verified 并可被召回；重复提交幂等；旧 pending 迁移；原有管理操作测试保持通过。

## 3. 部门删除

### 现状问题

- `DepartmentOp` 只有 `Query / Create / Update`，没有删除工具。
- `EmployeeDirectory` / `EditSession` 没有删除部门接口，`DirectoryCompany` 也没有包装。
- 组织管理界面每行只有「设总管」「编辑」，没有删除按钮；因此界面和 Agent 都无法删除部门。

### 实现任务

- [x] 领域层新增 `EmployeeDirectory::delete_department` 与 `EditSession::remove_department`，删除部门节点/绑定/角色并同步快照。
- [x] 删除前置校验：部门存在；无子部门；无员工（含离任）归属；无员工岗位引用该部门岗位；工具层拒绝仍有未结束任务的部门；错误信息给出阻塞原因与数量。
- [x] 兼容层新增 `DirectoryCompany::delete_department` / `DirectoryStore` 包装。
- [x] 新增 `company.department.delete`：能力 `company.member.manage`、风险 `Destructive`（走审批）、审计 `department.delete`、刷新组织策略；接入 `DepartmentTool::ALL`、`tool_meta.rs`、`chat/events.rs`。
- [x] 组织管理界面部门行新增 Danger「删除」按钮与二次确认页；失败时展示阻塞原因，成功后刷新组织与员工列表。
- [x] 测试：空部门删除成功且节点/角色移除；有子部门、有员工、有岗位引用、有未结束任务时拒绝；权限/审计；工具 schema 与界面保存逻辑。

## 4. 文档与验证

- [x] 更新 `docs/09-AGENT_CORE.md`、`docs/17-COMPANY-PILOT.md`、`docs/00-DOCUMENT_INDEX.md`。
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] 定向测试：`cargo test --locked --package pg-agent-core --package pg-employee --package graphite-company`
- [x] release 构建验证 `cargo build --locked --release --package graphite-company`

## 进度记录

- 2026-12-30：创建 DOC-098，确定上下文保留、记忆自动核实、部门删除三项方案；在独立 worktree `fix/context-memory-department` 实施。
- 2026-12-30：完成上下文保留修复：`compress_session_with_spec` 未压缩时保留全部原文，checkpoint 改为带 preamble 的 User 背景消息且不二次摘要；`compress_session` 仅在超预算时折叠；二次压缩合并上一份 checkpoint 摘要；`context_snapshot_with_spec` 字符上限改按阈值估算；上下文测试拆分为 `context/tests.rs` 与 `context/compaction_tests.rs` 以满足单文件行数限制。
- 2026-12-30：完成记忆自动核实：`pg-employee` 新增 `add_memory_verified` / `auto_verify_pending_memories`，`DirectoryCompany` 与 `DirectoryStore` 接入 `remember_auto`；`company.memory.propose` 与档案「录入记忆」自动核实保存（重复提交幂等，写 `memory.auto_verify` 审计），应用启动 bootstrap 自动迁移旧 pending；更新工具描述、提示词、档案文案与测试。
- 2026-12-30：完成部门删除：`pg-employee` 新增 `delete_department`（校验子部门、员工归属、岗位引用）、兼容层包装；新增 `company.department.delete` 工具（`Destructive`、审批、`department.delete` 审计、未结束任务阻塞、刷新组织策略、deferred 元数据与界面刷新事件）；组织管理 UI 新增「删除」按钮与二次确认；补充领域与工具测试。
- 2026-12-30：验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（818 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、定向测试（pg-agent-core 165、pg-employee 44、graphite-company 511 通过/1 ignored）、`cargo build --locked --release --package graphite-company`。
