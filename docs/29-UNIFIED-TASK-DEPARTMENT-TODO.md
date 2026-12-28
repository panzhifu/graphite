# [DOC-085] 部门系统与统一任务系统 TODO

> 状态：[设计中]  
> 目标：先补齐部门系统缺口，再把分散在任务账本、旧工作台浮层、画布任务节点中的任务入口统一到唯一任务服务与唯一任务面板。  
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-063 工作台设计](12-AGENT_COMPANY_WORKBENCH.md)、[DOC-079 工具运行时](25-TOOL_RUNTIME_TODO.md)、[DOC-083 GitHub PR](27-GITHUB-PR.md)、[DOC-084 上下文策略](28-CONTEXT-POLICY-TODO.md)

## 1. 现状结论

### 1.1 部门系统：底层已实现，入口与任务联动仍不完整

**已经实现：**

- **组织数据模型**：`graphite-company-model/src/employee_node.rs` 的 `CompanyDepartment { id, name, parent_id }`、`CompanyRole { id, title, department_id }`；`DirectorySnapshot` 校验部门 ID 唯一、名称唯一、父部门存在、无环、岗位归属部门有效。
- **持久化**：部门、岗位、员工正式归属保存在公司总览画布元数据 `CompanyMeta`（ADR-076 指定公司数据只来自员工总览）。
- **员工部门归属**：`EmployeeProfile.department: Option<DepartmentRef>`；支持 `set_department` / `update_profile`，单员工一个正式部门；员工档案抽屉、组织管理、CLI (`set-department` / `clear-department`) 可维护。
- **部门树与权限策略**：`permission_policy.rs` 从快照构建 `OrganizationPolicy`，提供 `department_chain()`、部门总管校验；部门总管 `supervisor_employee_id` 存在 `agent_company.db` 的 `company_department_settings`。
- **部门相关权限行为**：
  - L2 部门总管 profile（`CompanyProfile::DepartmentHead`）；
  - 任务审阅：部门总管可审阅本部门及下级部门任务（`task_tool.rs`）；
  - 成员更新：可管理本部门/下级部门员工；
  - 部门消息广播与部门内消息策略（`message_bus.rs` / `message_tool.rs`）；
  - 部门范围能力授予/收回（`permission_policy.rs`）；
  - `company.permission` 工具支持 `set_supervisor` 设置/清除部门总管。
- **组织管理 UI**：`employee/organization.rs` + `organization/render.rs` 支持组织顶层改名、部门新建/编辑（名称、上级部门）、岗位新建/编辑、员工登记/档案/辞退。

**缺失或半成品：**

- 没有独立的 `company.department.*` Agent 工具：智能体只能通过 `company.permission set_supervisor` 或 `company.member.query organization` 查看组织，不能直接创建/修改部门。
- 组织管理 UI 只显示部门名称/上级部门，不显示部门总管、成员数、岗位数、关联任务数；不能直接设置部门总管。
- 部门没有归档/停用/删除约束（目前只有部门树，不能删除或停用）。
- 任务与部门联动只做到“创建时校验 department_id + 审阅权限按部门”：
  - 任务创建后不能修改所属部门；
  - 任务查询不能按 `department_id` 过滤；
  - 任务面板不能编辑/筛选部门；
  - 任务详情的推荐负责人未使用任务部门作为偏好；
  - L2 分派责任没有按部门范围校验（当前只要拥有 `company.task.assign` 即可分派任意员工/任意任务）。
- 部门没有任务概览/负载统计页面（只在 `task_matching.rs` 内部计算进行中任务数）。

### 1.2 任务系统：存在三套并行入口，尚未统一

| 入口 | 位置 | 当前行为 | 问题 |
| --- | --- | --- | --- |
| 正式任务账本与员工任务面板 | `company_workbench/task.rs`、`ledger.rs`、`employee/task_panel/` | SQLite `company_tasks` 持久化，支持文档/项目/PR/审阅/筛选/改派/推荐 | 唯一的权威任务系统；UI 操作直接调用 ledger，部分操作绕过统一权限/审计 |
| 旧工作区「公司工作台」浮层 | `workspace/company_workbench.rs`、`company_workbench/assignment_ui.rs` | 同一 SQLite 账本，但自带 `Desk`/`CompanyWorkbenchHost`、自建任务（仅标题+文档）、旧负责人输入框/撤销重做 | 与员工任务面板重复；生产路径未调用 `set_assignment_session`，负责人区实际显示“宿主未提供可信分配授权”；不走新能力/项目/匹配流程 |
| 画布任务节点模板 | `graphite-company-model/task_node.rs`、`creation/nodes.rs`、`node_ui/task.rs`、`node_registry.rs` | 画布 `CompanyContent::Task(TaskNode)`，字段 `title/status/assignee/description`，可在画布模板创建 | 与 SQLite 任务账本完全独立，不是真任务；会误导用户把画布任务卡当公司任务 |

## 2. 统一原则与目标形态

1. **唯一事实来源**：公司任务只存在于 `agent_company.db` 的 `company_tasks` 任务账本；项目关联、部门、负责人、文档、PR、审阅、事件全部写在这个聚合里。
2. **唯一任务服务**：新增应用层任务命令服务（建议 `company_workbench/task_service.rs`），统一封装：
   - 参数校验、存在性/active 校验、状态机与乐观锁；
   - 权限能力检查 + 部门/层级范围检查；
   - 审计写入（`task.create/assign/project/department/update/review/cancel/set_*`）；
   - UI 与 Agent 工具共用同一套命令入口，禁止 UI 直接改任务或绕开审计。
3. **唯一任务界面**：员工工作台「任务」面板是唯一任务 UI；原工作区浮层任务/分配入口下线；任务面板增加创建表单与完整关系编辑。
4. **唯一任务模型**：画布 `TaskNode` 不再新建；已有任务节点先保留只读并备份，手工迁移到任务账本后，再移除创建模板/注册与旧代码。
5. **部门与任务闭环**：
   - 任务是部门工作的基本单位：任务带 `department_id`，支持查询/筛选/编辑/推荐偏好；
   - 部门总管按本部门及下级部门范围分派、审阅、管理；总控/操作者全局；
   - 组织面板显示部门总管、成员/岗位/任务统计，并可设置总管；
   - 任务匹配在有部门时优先本部门/下级部门，但保留跨部门技能匹配候选。
6. **不破坏现有数据**：所有旧任务、旧画布、旧数据库先备份；不做启动时静默自动迁移；迁移不写进仓库运行时代码，按手工步骤逐项核对。

## 3. 分阶段实施清单

### 阶段 0：基线盘点与安全备份

- [ ] 备份 `~/.config/graphite/agent-company/agent_company.db`、公司文档画布与员工总览画布。
- [ ] 盘点当前 `company_tasks` 记录、旧工作区浮层使用情况、所有画布中的 `CompanyContent::Task` 任务节点清单。
- [ ] 固化现有测试基线：`graphite-company`、`pg-employee`、`pg-model` 定向测试。
- [ ] 在文档中记录旧任务节点迁移映射（标题/状态/负责人/描述 → 新任务字段，无文档引用任务允许保留提案状态）。

### 阶段 1：部门系统补齐

- [ ] 新增 `company.department.query`（只读，能力 `company.member.read` 或 `company.project.read` 同级的读能力）：返回部门树、每个部门总管、上级部门、成员数、岗位数、进行中任务数。
- [ ] 新增 `company.department.create` / `company.department.update`（能力 `company.member.manage` 或 `company.permission.grant_department`；写审计 `department.create/update`）：校验名称唯一/无环/父部门存在；返回新部门/更新结果。
- [ ] 部门总管设置在组织管理 UI 中可操作：
  - 部门行显示总管 `GH-xxxx · 姓名` 或“未设置”；
  - 提供选择在职员工/清除总管的按钮；
  - 复用 `set_department_supervisor`（仍保留 `company.permission set_supervisor` 兼容入口）。
- [ ] 部门概览信息：组织管理部门卡片显示成员数、岗位数、进行中/待审阅任务数（只读统计；数据来自 `DirectoryCompany` + `TaskLedger`）。
- [ ] 明确部门停用/删除约束：
  - 第一阶段只实现“有成员/岗位/未结束任务的部门不可删除或归档”的校验（先做工具/存储校验，不急着暴露危险删除按钮）；
  - 若产品决定需要删除，必须二次确认并写审计。
- [ ] 部门范围辅助函数统一放在 `permission_policy.rs`/`message`/`task` 共用：
  - `department_in_chain(actor_department, target_department)`；
  - 总管是否覆盖目标部门；
  - 在 `OrganizationPolicy` 暴露复用方法，避免各工具重复拼逻辑。
- [ ] 测试：部门工具 CRUD、总管 UI/权限、部门树边界、无成员/无任务约束。

### 阶段 2：任务模型与统一任务服务

- [ ] `Task` 增加 `set_department(next: Option<DepartmentId>)`：
  - 仅 `Proposed / Ready` 允许修改（开始后固定，避免审阅权限漂移）；
  - 校验 department_id 有效；
  - 乐观锁 bump revision，与 `set_project` 规则一致。
- [ ] `TaskLedger` 增加 `set_department(id, expected_revision, next)`。
- [ ] 新增 `company.task.set_department`（能力 `company.task.assign`，Write，校验部门存在）。
- [ ] `company.task.query list` 增加 `department_id` 过滤并返回 `department_id`；已有 `project_id` / `assignee_id` / `status` 过滤保持兼容。
- [ ] 新增 `company_workbench/task_service.rs`（名称可调整）：
  - 输入命令：Create / Assign / SetProject / SetDepartment / SetStatus / Propose / Review / Cancel / SyncPullRequest；
  - 校验：能力、部门范围、员工存在且在职、项目 active、任务状态与 revision；
  - 审计：统一写 `company_permission_audit`，UI 以 `operator` 记审计，工具以真实 `ctx.actor` 记审计；
  - 所有 UI（`task_panel/actions.rs`）与 `task_tool.rs` 改用该服务；禁止继续直接调用 `TaskLedger` 修改任务。
- [ ] 统一任务权限规则：
  - L1 员工：查询、更新/提交自己负责的任务；
  - L2 部门总管：分派/改派/改项目/改部门/审阅/取消范围限制在本部门及下级部门；跨部门需要总控或额外能力；
  - L3 总控 / operator：全局；
  - 审阅部门规则保持与当前 `task_tool.rs` 一致并测试。
- [ ] 任务面板补齐：
  - 详情「负责人 / 项目 / 部门」区可改派负责人、修改项目、修改部门；
  - 部门芯片显示部门名称，任务快照加载部门树；
  - 列表增加部门筛选（全部部门 / 未分配部门 / 具体部门）；
  - 推荐负责人优先本部门/下级部门（`preferred_department`），仍返回技能匹配候选。
- [ ] 任务创建 UI 表单（标题、部门、项目、负责人、文档、是否 Ready）走 `task_service`，复用 `company.task.create` 同一校验。
- [ ] 测试：`set_department` 乐观锁/开始后拒绝、部门过滤、任务服务权限/范围/审计、任务面板部门编辑与筛选。

### 阶段 3：统一旧入口与旧任务节点

- [ ] 旧工作区「公司工作台」浮层下线/改造：
  - 移除 `workspace/company_workbench.rs` 的独立任务创建/分配/审阅逻辑，或将其按钮改为打开员工任务面板；
  - 删除 `assignment_ui.rs` 中生产不可达的 `set_assignment_session` 死路径及其配套重复 UI（先确认无调用方后再删）；
  - 保留画布任务文档编辑能力的部分改为跳转正式任务面板。
- [ ] 画布 `TaskNode` 退场：
  - 从新建菜单/模板/右键菜单隐藏 `template/task___`（`creation/nodes.rs`、`context_menu.rs`、`node_registry.rs` 对应入口）；
  - 旧任务节点只读显示，并在卡片标注“旧任务节点，请迁移到任务系统”；
  - 编写一次性手工迁移步骤：从画布备份中读取旧 TaskNode → 调用任务服务创建对应任务 → 在任务面板核对；不把迁移脚本提交进仓库；
  - 迁移完成并经用户确认后，移除 `TaskNode` 创建与渲染注册代码。
- [ ] 测试：旧模板不可创建、旧节点仍可读取/展示（迁移前）、旧工作台入口无重复写路径。

### 阶段 4：部门任务视图与部门协作完善

- [ ] 部门概览/任务面板按部门查看任务（复用任务面板过滤即可，不新建第二套列表）。
- [ ] 员工匹配结果补充部门层级信息（`department_matches_task_department` 或 reason），任务面板推荐区显示“本部门”标记。
- [ ] 任务分配默认提示/校验：
  - 部门总管只能分派本部门及下级部门员工（除总控/显式跨部门能力）；
  - 普通员工被分派跨部门任务时允许（由上级安排），但在匹配中降低非本部门优先级。
- [ ] 预留后续字段：项目节点是否归属部门（`ProjectNode.department_id`）暂不在本阶段实现，先记录为后续设计项，避免一次改动过多影响数据格式。

### 阶段 5：文档、验证与发布

- [ ] 更新 `docs/17-COMPANY-PILOT.md`（部门工具/总管 UI/任务部门筛选与统一服务）、`docs/25-TOOL_RUNTIME_TODO.md`、`GLOSSARY.md`。
- [ ] 运行：
  ```bash
  cargo fmt --all -- --check
  python -I scripts/check_file_lines.py
  cargo clippy --locked --workspace --all-targets -- -D warnings
  cargo test --locked --package graphite-company --package pg-employee --package pg-model
  ```
- [ ] 手工迁移前备份并核对真实配置目录数据；迁移后在任务面板核对任务数/部门/项目/PR/审阅记录。
- [ ] `cargo build --locked --release --package graphite-company`，无警告后替换 `~/.local/bin/graphite-company` 并核对 sha256，提醒重启旧进程。
- [ ] 用户确认后提交并推送改动。

## 4. 优先级说明

1. **阶段 1（部门补齐）**先做：部门是任务归属、分派范围和推荐排序的基础。
2. **阶段 2（统一任务服务 + 部门联动）**是核心：把当前已有的项目/员工/PR/筛选能力收口到一个命令服务，消除 UI 绕过权限和审计的问题。
3. **阶段 3（旧入口退场）**必须先“隐藏新建 + 备份迁移”，再删除旧代码，避免误删历史画布数据。
4. **阶段 4（部门视图/协作）**可在统一服务稳定后迭代。

## 5. 待确认的产品决策

- 部门是否需要“归档/删除”功能，还是只允许改名/移动上级？
- L2 部门总管是否允许跨部门分派，还是完全禁止（总控可跨部门）？
- 旧画布任务节点迁移是只在用户手动触发时进行，还是提供一个一次性 CLI 迁移命令（脚本不进仓库）？
