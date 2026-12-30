# [DOC-081] 公司三层组织分级权限

> 状态：已实现
> 日期：2026-12-26
> 相关文档：[DOC-062](17-COMPANY-PILOT.md)、[DOC-063](12-AGENT_COMPANY_WORKBENCH.md)、[DOC-079](25-TOOL_RUNTIME_TODO.md)、[DOC-080](0011-unified-tool-runtime.md)

## 背景

公司工作台需要人类操作者、总智能体、部门总管、员工之间的明确权限边界，并且权限数据必须属于公司内部数据库而不是画布员工节点。旧实现只有 `NoReviewerAuthority` 占位，无法支撑总智能体管理下属权限或在工具运行时实时校验。

## 决策

1. **组织三层**：人类操作者（最高）→ 总智能体（Boss）→ 部门总管（由部门树派生层级）→ 员工。部门等级不存数字，由 `parent_id` 派生；部门总管显式存 `agent_company.db` 的 `company_department_settings.supervisor_employee_id`。
2. **员工权限等级与能力分离**：
   - 等级 L1/L2/L3 只作为默认能力套餐与展示；
   - 实际校验单位为 capability atom（`company.task.*`、`company.document.*`、`company.avatar.*`、`company.member.*`、`company.permission.*`、`company.message.*`、`developer.shell`、`developer.worktree`、`canvas.read/write`、`workflow.run` 等）；
   - L1/L2/L3 在 `company_permission_levels` 中种子化；允许未来扩展更高等级。
3. **五张内部表**：`company_permission_levels`、`company_employee_levels`、`company_permission_grants`（grant/revoke，含 `granted_by`）、`company_department_settings`、`company_permission_audit`。所有变更写审计。
4. **层级策略**：
   - 人类操作者最高（`operator`）；
   - 上级只能管理等级严格低于自己的员工，不能改自己/上级/同级；
   - 只能授予自己当前拥有的能力子集；部门总管还须是本部门或下级部门总管；
   - 上级失去某能力或部门总管范围时，其此前发出的 grants 级联清除；
   - 只有操作者或总智能体（拥有全局 grant 且高于总管）可设置部门总管。
5. **实时接入工具运行时**：
   - `PermissionAccess::for_employee` 将有效能力转换为 `ToolCapability` 集合；`operator()` 全允许；
   - `CompanyToolRegistry` 基于唯一 `pg-tool-runtime`：capability gate 实时检查有效能力，profile（`boss`/`department_head`/`employee`/`workspace_agent`）只做额外上限限制，不授予能力；
   - 所有公司 profile 排除 `spawn_agent/list_agents/send_message/wait_agent/interrupt_agent`；
   - 软件首次启动自动创建默认总智能体 `GH-0000` 并初始化为 L3，默认拥有公司全部能力；无 `GH-0000` 时保留 `GH-0001` 单智能体回退；其他员工默认 L1 并由 L3 创建/管理；
   - `CompanyPermissionTool`（`company.permission`）支持 `list_levels/employee/set_level/grant/revoke/clear_override/set_supervisor/audit`，actor 只从宿主上下文获取，不能由模型参数伪造。
6. **审批分层**：工具层负责能力可见性与参数级授权；`AgentLoop` 保留 `PermissionPolicy` + `ApprovalResolver`。员工对话使用 `PermissionMode::Trust`（ReadOnly/Write 自动，Shell/Network 需询问）；`developer.worktree` 的 create/list/review/prepare 自动，merge/discard 询问；公司写操作默认自动。失败/拒绝作为结构化结果回给模型继续。
7. **最小 UI 入口**：公司工作台设置页展示权限等级与最近审计摘要；完整权限编辑 UI、消息总线与 Skill 运行时不在本轮范围。

8. **成员招聘与任务文档工具接入**：`company.member.query/recruit/update` 复用员工目录 `DirectoryCompany`，招聘自动分配工号、设置可选的上级/部门/岗位/技能，并写入审计；`company.task.*` 与 `company.document.*` 通过同一 `CompanyToolRegistry` 注册，分别复用 `TaskLedger`/`SqliteTaskRepository` 与 `company_documents.graphite` 文档画布/`DocumentWorkbenchService`；任务文档引用仍使用 `CanvasRef` 与内容 pin。总智能体与部门总管审阅分别 mint `ReviewerKind::Boss` 与 `ReviewerKind::DepartmentSupervisor`，L1 仅可查询、更新自己任务与编辑文档。完整权限编辑 UI、消息总线与 Skill 运行时仍未在本轮范围。


9. **部门级权限覆盖（DOC-096）**：`agent_company.db` 新增 `company_department_grants(department_id, capability, effect, granted_by, updated_at)`；部门以公司画布部门节点与 `OrganizationPolicy` 为准，部门覆盖默认作用于该部门及全部下级部门（子部门覆盖父部门），生效优先级为等级默认 → 部门覆盖 → 员工个人覆盖；只有操作者或 L3 总智能体可管理，非操作者只能授予自己拥有的能力；授权人失去能力或授权资格时其签发的部门级覆盖与员工级委托一起级联清除；`company.permission` 增加 `department` / `grant_to_department` / `revoke_from_department` / `clear_department_override` 动作并写 `department.grant` / `department.revoke` / `department.clear_override` 审计。
10. **消息自动回合与后台审批（DOC-096）**：移除消息自动嵌套深度上限与 `depth` 传递，改为按员工累计连续自动回合（上限 12，300 秒无自动回合或用户主动对话清零）防失控；后台同事消息回合与交互式对话共用 Shell/沙箱自动审批规则并回放会话沙箱模式，修复已授权能力在后台回合不可用。

## 影响

- 员工节点只承载身份/形象/技能等画布数据，权限状态全部在公司数据库中；
- 总智能体和部门总管可以通过统一工具管理权限，同时受到层级、子集与审计约束；
- 工具运行时能力过滤实时读取数据库有效能力，不缓存启动时快照；
- 后续任务/文档/消息工具只需声明对应 capability 并注册进 `CompanyToolRegistry` 即可继承 profile 与分级权限。
