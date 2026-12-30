# [DOC-096] 消息自动回合防失控、后台授权与部门级权限 TODO

> 状态：已实现
> 目标：解除消息自动投递嵌套深度上限，增加员工连续自动回合防失控保护；修复已授权能力在后台同事消息回合不可用；新增按部门子树授予、撤销和清除能力的部门级权限。
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-079 工具运行时](25-TOOL_RUNTIME_TODO.md)、[DOC-081 公司三层组织分级权限](adr/0012-company-permission-hierarchy.md)

## 1. 消息嵌套限制解除与连续自动回合防失控

- [x] 移除 `MAX_AUTO_DEPTH = 2` 及所有深度拦截：`message_tool` 的 send/retry/broadcast、`peer.rs` 的 deliver 不再按嵌套深度拒绝。
- [x] 移除消息链路中的 `depth` 字段传递（`QueuedDelivery`/`RetryMessage`/`PeerTurnRequest`、`CompanyPermissionContext.message_depth`、`create_direct/create_many` 参数与 `open_at_with_message_depth`）；旧库已有 `depth` 列保留但不再读写。
- [x] 新增员工连续自动回合防失控保护：
  - `agent_company.db` 新增 `company_employee_auto_turns(employee_id TEXT PRIMARY KEY, turns INTEGER NOT NULL, updated_at INTEGER NOT NULL)`。
  - 每次真正开始一个后台同事消息回合前，对收件人员工累计连续自动回合数；超过 `MAX_CONSECUTIVE_AUTO_TURNS = 12` 时拒绝该投递并回写失败原因，不执行模型回合。
  - 同一员工两次自动回合间隔超过 `AUTO_TURN_RESET_SECS = 300` 秒，或用户主动与该员工发起对话时，自动回合计数清零。
  - 忙时让路/重试排队不消耗连续自动回合次数。
- [x] 补充测试：连续多轮自动消息不受原 2 层限制；超过上限后投递失败且不执行回合；用户对话或超时后计数重置。

## 2. 后台同事消息回合授权审批

- [x] 根因：权限不是缓存问题；`CompanyRuntime` 每回合重新打开数据库并计算 `PermissionAccess`。实际拦截来自 `peer.rs` 的 `AutoDenyApproval` 只允许 `developer.worktree` 自动操作，`ToolRisk::Shell` 在 `PermissionMode::Trust` 下走审批时被拒绝。
- [x] 抽取交互式对话与后台回合共用的 Shell 自动审批判定：
  - `ShellPolicy::Allow` 的安全只读命令允许；
  - `ShellPolicy::Ask` 的普通命令在真实 OS 沙箱且 `workspace-write` 模式下允许；
  - `ShellPolicy::Deny` 继续拒绝；
  - `developer.worktree` 自动允许范围保持不变；其他高风险/网络工具后台仍自动拒绝。
- [x] `peer.rs` 回放接收方会话的 `SessionEvent::SandboxMode`，并按与 `chat.rs` 相同的规则计算 `sandbox_first`。
- [x] 测试：授权 `developer.shell` 的员工后台回合可执行普通命令；只读命令在无真实沙箱时仍允许；危险命令仍拒绝；原 worktree 自动允许保持。

## 3. 部门级权限授予、撤销与清除

- [x] 数据层：`agent_company.db` 新增 `company_department_grants(department_id INTEGER, capability TEXT, effect TEXT CHECK(effect IN ('grant','revoke')), granted_by TEXT, updated_at INTEGER, PRIMARY KEY(department_id, capability))`。
- [x] 部门以公司画布节点与 `OrganizationPolicy` 为准，操作前校验部门存在；写入复用 `company_permission_audit`。
- [x] 生效规则：
  1. 员工等级默认能力；
  2. 部门级覆盖（支持 `grant` / `revoke`），默认覆盖该部门及全部下级部门，子部门覆盖父部门；
  3. 员工个人覆盖优先级最高，可覆盖部门级结果；
  4. 新入职/调入部门员工自动继承；调出/离职员工自动失效。
- [x] 权限计算改造：`CompanyPermissions::effective_capabilities_with_departments(employee_id, department_chain)`；`permission_policy` 提供基于 `OrganizationPolicy` 的有效能力计算；`PermissionAccess`、`CompanyDispatcher`、`CompanyRuntime` 及任务/成员/形象/记忆/技能/消息等工具检查统一走带部门链的计算。
- [x] 管理层级：仅 `operator` 或 L3（并具备相应 `company.permission.grant` / `revoke` 且只授予自己拥有的能力）可设置、撤销、清除部门级覆盖。
- [x] 审计与级联：部门级 grant/revoke/clear 写 `department.grant` / `department.revoke` / `department.clear_override` 审计，目标为 `department:<id>`；授权人失去能力或授权资格时，其签发的部门级覆盖与员工级委托一起级联清除。
- [x] 工具 `company.permission` 新增动作：`department`（查询部门覆盖）、`grant_to_department`、`revoke_from_department`、`clear_department_override`（`department_id` + `capability`）；`employee` 查询返回含部门覆盖的真实有效能力。
- [x] 测试：部门子树继承、子部门覆盖父部门、员工个人覆盖优先、清除恢复默认、新成员继承、无部门成员不受影响、仅 L3/operator 可管理、能力子集校验、级联清除、审计与工具 schema。

## 4. 依赖与实施顺序

- [x] 第 1、2 项都涉及 `employee/chat/peer.rs` 与消息后台链路，合并实施。
- [x] 第 3 项改造有效能力计算入口后再补充工具动作。
- [x] 更新文档：`docs/00-DOCUMENT_INDEX.md`、`docs/17-COMPANY-PILOT.md`、`docs/25-TOOL_RUNTIME_TODO.md`、`docs/adr/0012-company-permission-hierarchy.md`。
- [x] 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、定向 clippy、`cargo test --locked --package graphite-company`。

## 进度记录

- 2026-12-30：完成实现并验证：移除嵌套深度与 depth 传递，新增按员工连续自动回合上限 12 防失控（300 秒或用户对话重置）；后台消息回合复用 Shell 沙箱自动审批并回放沙箱模式；新增部门级权限表、子树生效/三级优先级、仅操作者或 L3 管理及 `company.permission` 部门动作；补充权限/消息/审批测试与文档。验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package graphite-company`（523 passed / 1 ignored）。
- 2026-12-30：创建 DOC-096，确认方案：移除嵌套深度上限，按员工连续自动回合上限 12 次防失控（超时 300 秒或用户对话重置）；后台回合复用交互式 Shell 沙箱自动审批；部门级权限按部门子树生效、优先级为等级默认 → 部门覆盖 → 员工个人覆盖，仅 operator 或 L3 管理。
