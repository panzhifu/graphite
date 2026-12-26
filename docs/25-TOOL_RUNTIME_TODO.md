# [DOC-079] 工具注册统一与公司权限 TODO

> 状态：进行中（阶段 1 契约基础已开始）  
> 更新日期：2026-12-26  
> 仓库：`/home/noke/Code/graphite`，分支 `main`，本 TODO 写入前 HEAD 为 `d511a94`  
> 相关文档：[DOC-041 Agent 核心](09-AGENT_CORE.md)、[DOC-042 应用工具](adr/0006-application-tools.md)、[DOC-073 工具隔离](21-PHASE2_TOOL_ISOLATION.md)、[DOC-078 Agent Skills](24-AGENT_SKILLS.md)、[DOC-063 公司工作台设计](12-AGENT_COMPANY_WORKBENCH.md)

## 1. 接手先读

1. `AGENTS.md`（测试/工具规则，禁止默认使用 Computer Use）
2. `docs/09-AGENT_CORE.md`（现有 AgentLoop、ToolDispatcher、工具边界）
3. `docs/21-PHASE2_TOOL_ISOLATION.md`（现有工具目录与画布宿主拆分）
4. `docs/24-AGENT_SKILLS.md`（Skill 规范与 Claude Code 最佳实践摘要）
5. 当前实现入口：
   - `crates/pg-tool-api/`
   - `crates/pg-agent-core/src/tool.rs`、`loop_engine.rs`
   - `crates/pg-agent-canvas-host/src/`（`Tool`、`ToolRegistry`、`HostTools`、`canvas_tools`、`plugin_tools`）
   - `apps/graphite-editor/src/workspace/agent/runtime.rs`
   - `apps/graphite-mindmap/src/workspace/agent/runtime.rs`
   - `apps/graphite-company/src/workspace/agent/runtime.rs`
   - `apps/graphite-company/src/employee/chat.rs`（总智能体对话，目前仍是 `NoTools` + `max_steps=1`）
   - `apps/graphite-company/src/company_workbench/`、`apps/graphite-company/pg-employee/`

## 2. 已确认的决策

### 2.1 多 Agent 与员工

- 公司应用：**一个员工 = 一个长期 Agent**，有 GH 工号、部门、权限、会话、任务、3D 形象。
- **不开放子代理（subagent）**：任务只派给员工；不把核心库的 `spawn_agent / list_agents / send_message / wait_agent / interrupt_agent` 临时子代理工具暴露给公司 profile。
- 核心库的多 Agent 代码保留给编辑器/导图等开发型 Agent；公司应用后续需要时再以显式受限能力开放（默认关闭，不能递归创建，无独立工号，不能发公司消息/改公司数据，需审计）。
- 员工之间、部门之间需要交流：后续做持久化员工消息总线，参考 Claude Code cross-session messaging；消息是数据，不授予权限，不能替用户批准操作，接收方权限仍然生效。
- 消息策略采用 **A（组织关系限制）**：
  - 总智能体 ↔ 任意员工允许；
  - 部门总管 ↔ 本部门员工、其他部门总管允许；
  - 员工 ↔ 同部门员工、直属上下级允许；
  - 跨部门员工 ↔ 员工默认需要授权。
  - 消息总线 UI/协作流光在后续阶段实现，本轮不先做。

### 2.2 底层工具注册统一

- 底层采用 dsh-style 完整统一方向：
  - 唯一 `ToolRegistry` / `ToolService`；
  - 工具定义声明输入 schema、输出 schema + render、risk、capability、取消、超时/并发元数据、presentation；
  - 作用域分层（global / App / Agent profile）、`restrict(allow/deny)`、条件激活 `when`、step 级 `resolve()`；
  - 注册返回 disposer，支持动态卸载/插件/MCP 工具更新；
  - 统一管线：pre-execute（可见性/参数授权/allow-deny-ask/审批/guard）→ around wrapper（超时/取消/指标）→ tool body（协作式取消）→ post-execute（替换/阻止/附加上下文）→ finalize → result 观察事件；
  - 结构化工具错误/拒绝/未知工具/超时成为正常工具结果回给模型，对话继续；只有取消/致命错误结束回合。
- 分层方案：
  - `pg-tool-api`：只保留纯契约和类型；
  - **新增 `pg-tool-runtime`**：唯一通用注册中心 + 权限/作用域 + 执行管线；
  - **画布职责属于工具本体，但有三个边界**：
    - 画布操作 `canvas.query_graph / create_node / edit_text / connect_nodes / set_attribute / delete_node / undo / move_node / invoke_node_operation` 都是统一工具系统里的原生工具，不是独立“画布宿主”注册层；
    - **边界 1（只工具化操作）**：只把画布数据操作作为工具；绘制、相机、缩放、选择、吸附、布局、命中测试、缓存等 UI/交互职责仍留在应用、`pg-canvas-ui`、`pg-interaction`，不进工具层；
    - **边界 2（通用运行时保持画布无关）**：`pg-tool-runtime` 只做通用注册/管线，不依赖 `CanvasPort` 或 `pg-model` 画布实现；删除 `pg-agent-canvas-host` 的 `ToolRegistry/HostTools/通用 authorizer/独立管线`，但保留其画布工具实现与 `CanvasPort`，改造成画布工具包（建议 `pg-tool-canvas`，或保留原名但只作工具包），通过 `register_canvas_tools(&mut registry, ...)` 注册进唯一 `ToolRegistry`；不得再拥有第二套注册表/授权表；
    - 画布工具和其他工具一样声明 `spec / output / risk / capability / cancel`，走同一套 profile、权限、审批、执行管线与事件；
    - **边界 3（共用操作内核，分开调用路径）**：UI/快捷键直接操作与 Agent 工具调用共用 `pg-model`/操作内核，但 UI 直接路径保持原快速路径，不绕 Agent 工具权限与审批管线；Agent 工具路径才包装权限、审批、审计、取消与结构化结果；
    - `move_node` 的幂等/版本检查/回执语义保留在共享操作内核与工具元数据中，UI 和 Agent 共用同一实现；运行时管线处理 Agent 调用路径，不再由 `HostTools` 特判；
  - `pg-agent-core`：AgentLoop 继续只依赖 `ToolDispatcher`，由运行时提供适配器和 step 工具集。
- **不做向后兼容层**：直接迁移所有调用方，删除旧的重复注册/授权表和旧 `pg-tool-api::runtime` 实现（操作幂等日志迁移到新运行时）。
- 权限/审批分层：
  - 工具层负责能力可见性、scope、参数级 allow/deny/guard；
  - AgentLoop 保留 `PermissionPolicy + ApprovalResolver`；
  - `ReadOnly` 自动；公司内部写操作默认自动；`Shell / Network / worktree 合并丢弃` 高风险需确认（总智能体对话需要补审批 UI 或队列）。
- 公司应用统一一个 `CompanyToolRegistry`，按 profile 提供工具视图：
  - `boss`（总智能体）
  - `department_head`（部门总管）
  - `employee`（员工）
  - `workspace_agent`（编辑器工作区 Agent）
  - 不包含 subagent 工具。

### 2.3 部门等级、员工权限等级与授权

- 组织结构只有三层（人类操作者不占员工节点）：
  ```text
  人类操作者（最高控制者）
    └─ 总智能体（Boss，AI 根代理）
         ├─ 部门总管
         └─ 员工
  ```
- **部门等级**：按推荐方案，直接使用现有部门树层级（`parent_id` 派生一级/二级……），不额外存数字部门等级。
- **部门总管**：在 `agent_company.db` 公司内部表里显式存 `supervisor_employee_id`，写入部门设置表，不写员工节点/画布节点。
- **员工权限等级**：
  - 数字等级先用 3 档：`L1 员工`、`L2 部门总管`、`L3 总智能体`，表结构允许以后扩展更高数字；
  - 数字等级 = 默认权限套餐 / 界面展示；
  - 实际校验单位为模块+动作能力（capability atom）：`company.task.read/create/assign/review/cancel`、`company.document.read/create/update/delete`、`company.avatar.edit_self/edit_other`、`company.member.read/manage`、`company.permission.grant/revoke`、`company.message.read/send/broadcast_department`、`developer.pi`、`developer.worktree`、`canvas.read/write`、`workflow.run` 等；
  - 默认套餐建议：
    - L1 员工：基础任务读/更新/提交、文档读/建/改、自己的形象、消息收发、只读画布；
    - L2 部门总管：L1 + 任务创建/分派/审阅/取消、文档删除、本部门/下级部门成员查看、部门消息广播、本部门权限授予/收回；
    - L3 总智能体：当前公司全部能力（后续按产品规划收窄为任务派发/组织协调等）。
  - 上级可以给员工设置等级 + 在能力上增/减（explicit grant/revoke）；
  - 授权规则：
    - 人类操作者最高，可管理所有；
    - 总智能体当前默认拥有全部公司能力，可管理所有下级；
    - 部门总管可管理本部门及下级部门员工；
    - 上级只能授予自己当前拥有的能力子集；
    - 下级不能修改上级、同级、自己的权限；
    - 上级回收能力时，下级依赖该链路的授权自动失效（级联）；
    - 所有变更写审计。
- **权限存储**：放在 `agent_company.db`，不放员工画布节点。计划新表：
  - `company_permission_levels`（等级 → 默认能力套餐 JSON）
  - `company_employee_levels`（员工工号 → 等级）
  - `company_permission_grants`（员工能力授予/撤销，含 granted_by）
  - `company_department_settings`（部门 id → `supervisor_employee_id`）
  - `company_permission_audit`（审计）
- 管理入口：
  - 人类操作者：公司工作台组织/权限界面；
  - 总智能体：通过受 `company.permission.*` 能力保护的工具管理下属权限；
  - 尚未确认：阶段 5 是否同时做最小管理 UI，还是先只做数据库/服务/工具/测试。

### 2.4 其他已确认

- 总智能体当前默认拥有公司全部能力；后续会收窄（不再做编码等基础工作，只负责下发任务等）。
- 不做兼容旧数据/旧 API；可直接升级格式与删除旧代码。
- 之前已完成且不在本 TODO 范围的改动：
  - `0ae2b31 feat(employee): add avatar replace command`
  - GH-0001 总智能体形象已替换为红绒金冠版（运行工作台可见）；
  - `d511a94 docs: add Agent Skills standard and Graphite integration guide`（DOC-078）。
- 之前讨论但**本轮暂不实现**：
  - Sculta/Claykit/mmcad 等 3D 建模引擎接入与头像 PBR 管线升级；
  - 总智能体修改自身 3D 形象的工具；
  - 任务系统、文档系统接入及公司工作台新面板；
  - 通用 Markdown 渲染组件（`pg-canvas-ui::markdown`）与对话 Markdown 渲染；
  - 完整员工消息总线、协作通道流光动画、权限管理 UI 全量版本。

## 3. 实施阶段清单

> 状态标记：`[ ]` 未开始；`[x]` 已完成。每阶段完成后按 `AGENTS.md` 运行定向测试、clippy、fmt、行数检查并记录结果。

### 阶段 1：`pg-tool-api` 纯契约整理

- [x] 保留/完善 `ToolSpec`、`ToolRisk`、新增 `ToolCapability`（模块.动作能力 ID）
- [x] 增加基础结构化输出/错误/策略类型：`ToolContent`、`ToolOutputSpec`、`ToolErrorInfo`、`ToolFailure`、`ToolDecision`、`ToolGuardDenial`
- [ ] render/presentation 回调契约在 `pg-tool-runtime` 中实现
- [x] 清理 `pg-agent-core/src/permission_types.rs` 重复/未引用的 ToolRisk 定义
- [ ] 保留操作幂等类型（OperationKind/Receipt 等）
- [ ] 移除旧 `runtime` 实现（`ToolRuntime`、journal、dispatch），迁移到阶段 2
- [ ] 检查 `pg-tool-api` tests/examples 并迁移或删除旧用例

### 阶段 2：新增 `crates/pg-tool-runtime`

- [x] 新建 crate 并加入 workspace/Cargo.lock；`pg-tool-api` 保持无 UI/无 agent-loop 依赖
- [x] 实现基础 `Tool<C>` trait 与 `ToolCall`（spec/capability/output/execute，携带 session/call/取消）
- [x] 增加 `with_capability_gate`：按工具声明/名称推导 capability 统一过滤发现与执行
- [x] 实现 `ToolRegistry<C, A>` 基础核心：注册/唯一名/authorizer 可见性与参数级检查/discover/allows/execute/取消检查/能力与输出查询
- [x] 补全注册 disposer、restriction(allow/deny)、条件激活/when、step resolve
- [x] 补全按 scope 分层的工具覆盖存储（global + 命名 scope，scope 覆盖 global；暂为单层 scope，不含 scope 继承链）
- [x] 实现基础执行管线（pre/ask+approval/guard/post/result；around timeout/metrics 待补）
- [x] 取消检查、未知工具/拒绝/guard 拒绝错误路径（结构化结果和超时待补）
- [x] 补 `render` 输出投影（`Tool::render` + `render_output`，按 scope 解析）
- [ ] 补 around wrapper、timeout、结构化输出 schema 校验；模型 schema 投影已有 `specs`/`discover`
- [x] 提供 `AgentLoop` 的 step 工具集适配器（`StepDispatcher` 实现 `ToolDispatcher`）
- [x] 单测覆盖：重名、restriction、条件、disposer、step resolve 失效、pre/guard/post/result 管线、取消、未知工具

### 阶段 3：把画布职责并入统一工具层（改造 `pg-agent-canvas-host` 为画布工具包）

- [ ] 删除 `pg-agent-canvas-host` 的通用 `ToolRegistry`、`HostTools`、`Tool` 抽象、通用 authorizer 和旧运行时依赖
- [ ] 保留 `CanvasPort`、画布上下文与文本访问接口，作为画布工具包的宿主服务接口（可迁入 `pg-tool-canvas` 或保留 crate 名）
- [ ] 将画布工具（`canvas.*`）、插件工具（`plugin.*`）、文档/节点操作与 `move_node` 作为原生工具注册进新 `pg-tool-runtime`；画布工具包只提供 `register_canvas_tools(&mut ToolRegistry, ...)`
- [ ] 画布工具声明 capability（如 `canvas.read / canvas.write / canvas.move`）、risk、取消与结构化输出，走统一管线
- [ ] 保持 UI/快捷键直接路径只走共享操作内核，不经过 Agent 工具权限/审批；`move_node` 底层幂等/版本检查/回执保持不变
- [ ] 迁移画布工具测试（原 `pg-agent-canvas-host` 的 `canvas_tools_tests.rs`、`tests/policy.rs`、`tests/movement.rs`）
- [ ] 确认所有依赖方与 workspace 成员同步更新，且不存在第二套 registry/authorizer

### 阶段 4：迁移三个应用与工作流

- [ ] `apps/graphite-editor/src/workspace/agent/runtime.rs`：改为新运行时注册构建，删除重复 authorizer match/base_tools
- [ ] `apps/graphite-mindmap/src/workspace/agent/runtime.rs`：同上
- [ ] `apps/graphite-company/src/workspace/agent/runtime.rs`：同上，保留 native 工具 `developer.pi`、`developer.worktree`
- [ ] 三端 `workflow_executors.rs` / `workflow_tools.rs` 共用新运行时，不再各自构造旧 registry
- [ ] 现有工具逐个迁移：canvas.*、plugin.*、workflow.*、developer.*、协作工具（仅编辑器/导图保留）
- [ ] 公司应用 profile 不注册 `spawn_agent / list_agents / send_message / wait_agent / interrupt_agent`
- [ ] 删除旧重复文件/分支，更新所有相关测试

### 阶段 5：公司 `CompanyToolRegistry` + 分级权限

- [ ] 新建公司工具注册模块（建议 `apps/graphite-company/src/tools/` 或 `company_tools.rs`，按职责拆分，单文件不超过 800 行）
- [ ] 定义 profile：`boss`、`department_head`、`employee`、`workspace_agent`
- [x] 在 `agent_company.db` 建表/初始化：
  - `company_permission_levels`
  - `company_employee_levels`
  - `company_permission_grants`
  - `company_department_settings`
  - `company_permission_audit`
- [x] 种子 L1/L2/L3 默认能力套餐；能力常量集中在 `company_workbench::permissions::capabilities`
- [x] 权限数据服务基础：读取等级/有效能力、等级设置、能力 grant/revoke/clear、部门总管设置、审计查询（`permissions.rs`，单测 4 项）
- [x] 权限策略：上级/部门总管层级校验、能力子集校验、委派 grant 级联失效（`permission_policy.rs`，4 项单测）
- [x] 从员工总览快照构建 `OrganizationPolicy`（`from_snapshot`，含汇报树/部门树单测）
- [x] 增加 `PermissionAccess`（operator / employee 有效能力 → `ToolCapability` 集合并实现 `allows`），可与运行时 capability gate 直接组合
- [ ] 等级/撤销的完整级联与公司工具注册/运行时正式接通
- [ ] 公司工作台接入权限服务（UI 最小入口待确认）
- [ ] 实现 `company.permission` 等管理工具（`list/set_level/grant/revoke/set_supervisor`，按能力与层级校验）
- [ ] 工具运行时按 profile + 有效能力 + 风险审批过滤/拒绝；工具声明 required capability
- [ ] 人类操作者最高权限入口与总智能体默认全能力（后续可收窄）接入
- [ ] 待确认：最小权限管理 UI（员工档案/组织管理）是否本轮加入

### 阶段 6：接入总智能体对话

- [ ] `apps/graphite-company/src/employee/chat.rs`：`NoTools` → 统一运行时解析的 `boss` profile dispatcher
- [ ] `max_steps` 使用 `config.ai.max_steps`（默认 8，至少 2）
- [ ] 增加工具生命周期事件（ToolCall/ToolResult/失败/拒绝）到 `ChatEvent` 和对话 UI
- [ ] 取消工具执行；高风险工具审批提示（Shell/Network/merge/discard；公司写操作默认自动）
- [ ] 失败/拒绝以结构化结果回模型继续对话；系统提示词保持简短，Skill 元数据懒加载
- [ ] 验证总智能体能调用公司/权限工具，且无法调用 subagent 工具

### 阶段 7：文档与验证

- [ ] 更新 `docs/09-AGENT_CORE.md` 工具运行时/管线
- [ ] 更新 `docs/21-PHASE2_TOOL_ISOLATION.md`、`docs/24-AGENT_SKILLS.md`、`docs/00-DOCUMENT_INDEX.md`
- [ ] 新增/更新 ADR 记录工具运行时与公司权限设计
- [ ] 运行：
  ```bash
  cargo fmt --all -- --check
  python -I scripts/check_file_lines.py
  cargo clippy --locked --workspace --all-targets -- -D warnings
  cargo test --locked --package pg-tool-api --package pg-tool-runtime --package pg-agent-core
  # 若画布工具仍以独立测试 crate 存在，再加入对应 package；最终应不存在第二套 registry
  cargo test --locked --package graphite-company --package pg-app --package graphite-mindmap
  ```
- [ ] 若改 `pg-employee` 数据库/目录接口，补 `pg-employee` 定向测试
- [ ] 提交前检查工作区 diff，记录提交号与测试结果

## 3.1 进度记录

- 2026-12-26：完成阶段 1 基础契约（`208070d`）：`ToolCapability`、`ToolContent`、`ToolOutputSpec`、`ToolErrorInfo`、`ToolFailure`、`ToolDecision`、`ToolGuardDenial`；清理未引用的 `permission_types.rs`。
- 2026-12-26：开始阶段 2（8176df7）：新增 `crates/pg-tool-runtime`，实现泛型 context 的基础 `Tool<C>` / `ToolRegistry<C, A>` 注册、唯一名、authorizer、discover/allows/execute、取消检查与能力/输出查询，并补充单测。
- 2026-12-26：继续阶段 2：拆分 `tool/policy/registry` 模块；增加 registration disposer、`ToolRestriction`、条件激活、`resolve/execute_resolved` 失效检查、pre/approve/guard/post/result 管线钩子与 `AllowAllApproval`；单测 9 项通过。
- 2026-12-26：增加 `StepDispatcher`（`ToolDispatcher` 适配器）及测试；单测 10 项通过。
- 2026-12-26：增加命名 scope 覆盖（global + scope shadowing）、scoped restrict/resolve/execute、Registration scope 与注销隔离、`Tool::render` 输出投影和 `render_output`；单测 12 项通过。
- 2026-12-26：提前落地公司权限数据层基础到 `company_workbench/permissions.rs`：5 张 SQLite 表、L1/L2/L3 能力套餐、有效能力计算、能力覆盖、部门总管、审计及 4 项单测。
- 2026-12-26：增加 `company_workbench/permission_policy.rs`：汇报树/部门树管理层级校验、目标等级低于操作者、能力子集校验、部门总管范围（本部门及子部门）、委派覆盖级联清除；与数据层合计 8 项权限单测通过。
- 2026-12-26：增加 `OrganizationPolicy::from_snapshot`，从 `pg_employee::directory::DirectorySnapshot` 构建汇报关系与部门树，并补充临时目录集成单测；权限单测 9 项通过。
- 2026-12-26：运行时增加 capability gate；公司侧增加 `PermissionAccess::operator / for_employee`，将有效能力转换为 `ToolCapability` 集合；单测补充。
- 2026-12-26：新增 `company.permission` 原生工具（`permission_tool.rs`），经 `ToolRegistry<CompanyPermissionContext, PermissionAccess>` 注册并用 capability gate 过滤；验证总智能体/部门总管可用、普通员工不可发现；公司测试 341 项通过。

## 4. 待确认问题（开始编码前）

1. 本轮范围：一次完成阶段 1–6，还是先做阶段 1–4（底层统一+应用迁移）停下来审阅，再做 5–6？
2. 阶段 5 权限管理 UI：本轮做最小 UI，还是先只做数据库、服务、工具和测试？
3. 总智能体默认全能力：已确认（当前全部能力，后续收窄）。

## 5. 关键风险与注意

- 单文件不得超过 800 行；新运行时/工具模块按职责拆分。
- 不保留兼容层，但迁移要覆盖所有调用者和测试，避免半迁移状态。
- 权限校验必须在工具运行时实时执行，不能缓存在启动时的静态集合中。
- 子代理工具不要在迁移过程中误注册到公司 profile。
- 消息总线、Skill、MCP、插件工具都不能扩大权限；权限来源只能是公司权限表和 profile。
- 高风险操作审批必须由宿主确定性执行，不能仅写在提示词里。
