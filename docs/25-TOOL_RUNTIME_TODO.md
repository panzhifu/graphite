# [DOC-079] 工具注册统一与公司权限 TODO

> 状态：核心阶段 1–7 已完成（运行时、画布工具包、三端迁移、公司权限/工具注册、总智能体对话、文档与验证）
> 更新日期：2026-12-26
> 仓库：`/home/noke/Code/graphite`，分支 `main`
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
  - 实际校验单位为模块+动作能力（capability atom）：`company.task.read/create/assign/review/cancel`、`company.document.read/create/update/delete`、`company.avatar.edit_self/edit_other`、`company.member.read/manage`、`company.permission.grant/revoke`、`company.message.read/send/broadcast_department`、`developer.shell`、`developer.worktree`、`canvas.read/write`、`workflow.run` 等；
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
- [x] render/presentation 回调契约在 `pg-tool-runtime` 中实现（`Tool::render` + `render_output`）
- [x] 清理 `pg-agent-core/src/permission_types.rs` 重复/未引用的 ToolRisk 定义
- [x] 保留操作幂等类型（OperationKind/Requirement/Receipt 等，`pg-tool-api::operation`）
- [x] 移除旧 `runtime` 实现（`ToolRuntime`、journal、dispatch），`OperationJournal` 迁入 `pg-tool-runtime`
- [x] 检查 `pg-tool-api` tests/examples 并迁移或删除旧用例（旧 runtime 用例与示例已删除）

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
- [x] 补 around wrapper（`with_around`/`ToolAround`）、timeout 元数据检查、结构化输出 JSON Schema 校验与单测
- [x] 提供 `AgentLoop` 的 step 工具集适配器（`StepDispatcher` 实现 `ToolDispatcher`）
- [x] 单测覆盖：重名、restriction、条件、disposer、step resolve 失效、pre/guard/post/result 管线、取消、未知工具

### 阶段 3：把画布职责并入统一工具层（改造 `pg-agent-canvas-host` 为画布工具包）

- [x] 删除 `pg-agent-canvas-host` 的旧通用 `ToolRegistry`、`Tool` trait、通用 authorizer 与旧运行时依赖；`CanvasToolkit` 仅作画布配置外观，`HostTools` 保留为 `CanvasContext → ToolDispatcher` 薄适配器
- [x] 保留 `CanvasPort`、`CanvasContext` 与文本访问接口，作为画布工具包的宿主服务接口
- [x] 将画布工具（`canvas.*`）、插件工具（`plugin.*`）、文本/节点操作与 `move_node` 注册进唯一 `pg-tool-runtime` 注册表；`register_canvas_tools` 只向该注册表注册
- [x] 画布/插件/移动工具声明 capability（`canvas.read`/`canvas.write`）、risk、取消检查与结构化对象输出，走统一管线
- [x] UI/快捷键直接路径只走共享操作内核；`move_node` 使用统一 journal/guard/版本检查/回执，Agent 调用不再由 HostTools 特判
- [x] 迁移画布工具测试（`canvas_tools_tests.rs` 30 项、`tests/policy.rs` 7 项、`tests/movement.rs` 8 项全通过）
- [x] 确认所有依赖方与 workspace 成员同步更新，不存在第二套 registry/authorizer 或独立管线

### 阶段 4：迁移三个应用与工作流

- [x] `apps/graphite-editor/src/workspace/agent/runtime.rs`：改为 `CanvasToolkit` + 单运行时注册构建
- [x] `apps/graphite-mindmap/src/workspace/agent/runtime.rs`：同上
- [x] `apps/graphite-company/src/workspace/agent/runtime.rs`：同上，保留 native 工具 `developer.worktree`（Pi 后端已移除）
- [x] 三端 `workflow_executors.rs` / `workflow_tools.rs` 共用新运行时，不再各自构造旧 registry
- [x] 现有工具逐个迁移：canvas.*、plugin.*、workflow.*、developer.*、协作工具（编辑器/导图/公司工作区显式开关）
- [x] 公司 `CompanyToolRegistry` 所有 profile 不注册 `spawn_agent / list_agents / send_message / wait_agent / interrupt_agent`；公司工作区旧多 Agent 协作保留为显式默认关闭开关
- [x] 删除旧重复文件/分支与旧 API，更新三端及画布测试

### 阶段 5：公司 `CompanyToolRegistry` + 分级权限

- [x] 新建 `apps/graphite-company/src/company_workbench/company_tools.rs`（`CompanyToolRegistry`、`CompanyDispatcher`、`CompanyRuntime`）
- [x] 定义 profile：`boss`、`department_head`、`employee`、`workspace_agent`，profile 仅做能力上限不授予能力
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
- [x] 等级/撤销完整级联与公司工具注册/运行时正式接通（capability gate 实时读有效能力）
- [x] 公司工作台设置页接入权限服务最小入口（权限等级与最近审计只读摘要，`reload_permission_summary`）
- [x] 实现 `company.permission` 等管理工具（`list_levels/employee/set_level/grant/revoke/clear_override/set_supervisor/audit`，按能力与层级校验）
- [x] 工具运行时按 profile + 有效能力 + 风险审批过滤/拒绝；工具声明 required capability（capability gate + profile restriction + output schema）
- [x] 人类操作者最高权限入口（`PermissionAccess::operator`）与总智能体默认全能力（`GH-0001` 无显式等级时初始化为 L3）接入
- [x] 待确认项决策：本轮加入设置页只读权限摘要入口；员工档案/组织管理的完整编辑 UI 延后

### 阶段 6：接入总智能体对话

- [x] `apps/graphite-company/src/employee/chat.rs`：`NoTools` → `CompanyRuntime` + `CompanyDispatcher`（按等级解析 boss/department_head/employee profile）
- [x] ~~`max_steps` 使用 `config.ai.max_steps.max(2)`（默认 8）~~ → 已对齐 dsh：删除内置步数上限与配置项，循环直到模型停止调用工具/取消/错误
- [x] 增加工具生命周期事件 `AgentStreamEvent::ToolResult` 与 `ChatEvent::ToolCall/ToolResult` 到对话 UI 工具日志
- [x] 取消工具执行；高风险工具审批 UI（Shell/Network 与 worktree merge/discard 需按钮确认；公司写操作自动；`ChatApproval` + `PendingApproval` 队列）
- [x] 失败/拒绝以结构化结果回模型继续对话；系统提示词保持简短（Skill 正文运行时加载随 DOC-078 后续接入，当前仅列出员工技能元数据）
- [x] 验证总智能体能调用 `company.permission` 且员工 profile 无法调用；所有公司 profile 无 subagent 工具（`company_tools` 测试通过）

### 阶段 7：文档与验证

- [x] 更新 `docs/09-AGENT_CORE.md` 工具运行时/管线
- [x] 更新 `docs/21-PHASE2_TOOL_ISOLATION.md`、`docs/24-AGENT_SKILLS.md`、`docs/00-DOCUMENT_INDEX.md`、`GLOSSARY.md`
- [x] 新增 ADR `docs/adr/0011-unified-tool-runtime.md`（DOC-080）与 `docs/adr/0012-company-permission-hierarchy.md`（DOC-081）
- [x] 运行验证：
  ```bash
  cargo fmt --all -- --check
  python -I scripts/check_file_lines.py
  cargo clippy --locked --workspace --all-targets -- -D warnings
  cargo test --locked --package pg-tool-api --package pg-tool-runtime --package pg-agent-core
  # 若画布工具仍以独立测试 crate 存在，再加入对应 package；最终应不存在第二套 registry
  cargo test --locked --package graphite-company --package pg-app --package graphite-mindmap
  ```
- [x] `pg-employee` 定向测试通过（33 + 10 项）
- [x] 提交前检查工作区 diff，记录提交与测试结果

## 3.1 进度记录

- 2026-12-29：修复 Windows 受限令牌沙箱在无控制台 GUI 宿主（如 `graphite-company.exe`）中启动 `cmd.exe`/`git.exe` 失败 `0xC0000142 STATUS_DLL_INIT_FAILED`：`windows_sandbox/winsec.rs` 不再覆盖受限令牌默认 DACL 且仅授予 R/W/X，而是保留原默认 DACL 并通过 `SetEntriesInAclW` 合并 logon SID 的 `FILE_ALL_ACCESS` ACE；保留 `WinSta0\Default` 与隐藏窗口。验证：无控制台 GUI 探针运行 `cmd.exe /C git --version`、`cmd.exe /C echo hi`、直接 `git.exe --version` 均成功，`pg-shell` 31 项测试通过（新增默认 DACL 回归测试）。

- 2026-12-29：修复项目卡片标题被纵向压缩裁切（卡片 304×220 改为 304×248，并为头部、标题、说明与元信息设置 `flex_shrink_0`，确保两行说明与底部操作区完整显示）；员工对话点击取消不再显示红色“已取消本次回复”错误条，仅结束流式状态、标记未完成工具并清理空助手消息；同时移除 `code_tool` 测试夹具中的全局 `observe::clear_all()`，避免并行测试互相清空观察记录导致 `FS_NOT_OBSERVED` 偶发失败。验证：`pg-shell` 31 项、`graphite-company` 433 项通过。

- 2026-12-29：Token 上下文优化（DOC-086）：`Knowledge::with_context_query_filter(true)` 使公司知识只注入当前查询命中项，空查询/无命中不注入，知识参考移到当前用户消息之后；员工技能只注入目录摘要，新增只读工具 `company.skill.load` 按需加载完整 Markdown（仅本人已分配技能）；Standard 公司工具模式把项目维护/GitHub/记忆/任务匹配/部门查询等低频工具延迟到新工具 `company.tool.search`（action=search/load，按加载顺序追加 schema），GH-0003 L1 初始工具从 16 个 / 10,421 JSON 字符降至 8 个 / 4,375 字符；Full 模式与权限/审批校验保持不变；提示词补充技能加载与延迟工具指引。

- 2026-12-29：员工对话与后台消息回复不再每轮自动渲染并附加自身头像 PNG（移除 `chat/vision.rs` 与 `with_turn_images` 调用），仅发送用户主动粘贴/附加的图片；提示词与文档同步，降低每轮约 256 tokens 固定上下文及头像渲染开销。验证：graphite-company 测试通过。

- 2026-12-29：清理统一节点迁移后的兼容层：删除 `TaskNode` 模型/`CompanyContent::Task`/旧任务模板与渲染、`SqliteTaskRepository`、旧分配撤销重做模块及 `company_department_settings` 表/回退；`CompanyMeta` 移除旧部门/岗位字段，overview 解析不再兼容旧项目节点或旧部门数组；本机 overview 手工迁移（清理旧字段/项目节点并迁移到独立项目画布）并备份。验证：graphite-company 428、graphite-company-model 24+5、pg-employee 31+11 通过。

- 2026-12-29：完成公司业务数据统一节点大迁移（DOC-085）：公司画布以 Organization/CompanyMeta 为公司根节点，部门迁移为分组节点 `DepartmentNode`（`GROUP_KIND` + `CompanyContent::Department`，含岗位/总管），员工节点挂入部门分组并在部门改名时同步引用；`OrganizationPolicy` 从部门节点构建树与总管，新增 `company.department.query/create/update`，组织管理 UI 显示/设置总管。任务迁移到独立画布 `agent-company/company_tasks.graphite`，新增 `CanvasTaskRepository` 以节点 content 保存完整 Task，生产路径全部切换（工具/UI/PR/文档保护），SQLite `SqliteTaskRepository` 仅保留测试；新增 `company.task.set_department` 与 `department_id` 筛选，任务必须归属部门且负责人必须同部门（禁止跨部门分派），匹配/面板推荐按部门过滤；任务面板新增部门筛选与部门/负责人/项目编辑。项目改为每个项目独立画布 `agent-company/projects/<PRJ-xxxx>/project.graphite`（`ProjectCanvasStore`），项目节点不再写 overview；文档仍为 DocumentNode；旧工作区公司工作台浮层/不可达分配入口删除，旧 `TaskNode` 新建模板隐藏；验证：graphite-company-model 31+5、pg-employee 31+11、graphite-company 447 通过。

- 2026-12-28：补齐高优先级任务系统功能：`Task`/`TaskLedger` 新增 `set_project` 乐观锁（仅 Proposed/Ready 且未关联 PR 时允许改项目，开始后拒绝）；`company.task.set_project`（`company.task.assign`，Write）校验项目节点 active 并支持 null 解除；`company.task.query list` 返回 `project_id`/`pull_request` 并支持 `project_id`/`assignee_id` 筛选；`company.task.create` 允许仅有项目节点时直接 Ready；新增 `company.task.match`（`company.task.read`，ReadOnly）与 `company_workbench/task_matching.rs` 确定性匹配器（技能/方向/标签/部门打分 + 进行中任务负载 tie-break，纯函数测试）；员工任务面板新增负责人/项目筛选条、详情「负责人 / 项目」编辑区（点击芯片改派/解除负责人、开始前更换/解除项目，并展示前 3 名推荐负责人），快照加载在职员工与项目状态；工具测试覆盖项目绑定/解除/筛选与匹配排序，面板 actions 测试覆盖关系筛选；更新 DOC-062 与提示词。验证：graphite-company 448 通过。

- 2026-12-28：实现 DSH+Pi 混合自适应上下文预算（DOC-084）：`model_info` 解析 `max_output_tokens`；`pg-config` 新增 `context` 策略配置与 `model_overrides`；`pg-agent-core` 新增 `ContextPolicy`/`ContextSpec`（1M 窗口/32K 输出/128K 软上限 → 有效 128K、阈值 87,040、保留 20K），`AgentLoop` 支持 `with_context_spec`、每步压力检测、LLM 结构化 checkpoint 摘要（`SessionEvent::Compaction` + `<compacted-summary>`）、摘要失败回退、工具结果裁剪、provider 溢出强制压缩重试一次；公司员工对话/后台 worker 接入完整模型元数据与策略，上下文圆环与明细改为按阈值与有效窗口显示。更新本机 config（备份 `context-policy-20261228-233337`）；TODO 文档见 `docs/28-CONTEXT-POLICY-TODO.md`。

- 2026-12-28：修复模型协作体验（借鉴 DeepSeek Harness）：员工提示词拆分为分段+按可见工具条件装配（`employee/chat/prompt.rs`）；新增 `ai.tool_mode`（标准默认/完整）+ 设置页下拉，标准模式隐藏头像/成员/消息/终端/记忆管理等低频工具（Schema 从约 35K 字符降到约 20K）；上下文默认 200 事件/100K 字符/最近 30 条（本机 config 已备份更新），`compress_session` 改为预算内保留最近尾部、工具结果头尾裁剪（8192/4096/1024，保留原日志）、旧历史结构化 checkpoint；AgentLoop 增加重复工具调用提醒（3/5/8 次）；修复 bwrap `--ro-bind / /` 覆盖 `/dev` 导致 `/dev/null` 权限错误；`ChatApproval` 在真实 OS 沙箱 workspace-write 模式下自动放行普通 shell 命令（危险策略仍 Deny，sandbox.set 等仍审批）。验证：pg-agent-core（73+37+9+6+2）、pg-shell（26）、pg-config（14）、graphite-company（443）。

- 2026-12-28：修复上下文占用统计圆环长期 1%：`ContextSnapshot` 新增 `effective_window` / `other_tokens`，圆环百分比改为按 `min(提供方模型窗口, 系统提示 + 工具定义 + 按当前语言比例外推的本地消息预算)` 计算，保留 `provider_percent()` 展示模型原始窗口占比；token 估算改为 CJK 字符约 1 token、拉丁/JSON 约 4 字符 1 token；本地消息预算按压缩后消息 token/字符比外推并单列本地裁剪字符百分比；状态栏累计 token 标注为「累计 N tok」（会话累计请求用量，含重复发送的提示与工具定义），明细浮层新增模型窗口占比、模板/其他拆段。补充 CJK 估算与 1M 窗口下有效预算占比测试，更新 DOC-074/DOC-078 记录。

- 2026-12-28：语音流式识别、可调卡片宽度与统一滚动条：`pg-voice` 新增 `streaming.rs` 通过 `libloading` 动态加载 `libsherpa-onnx-c-api.so`，在工作线程运行在线 transducer/CTC 识别，音频分块解码并持续发送 `StreamEvent::Partial`（停止时 `Final`），`VoiceInput` 新增 `Started`/`Partial`/`Cancelled` 事件，公司员工对话与工作区 Agent 输入框在说话过程中实时以“原始草稿 + 当前部分文本”刷新，取消/失败恢复草稿；共享库缺失时回退原有停止后转写。员工工作台左侧对话卡片与右侧侧栏/档案抽屉支持拖动分隔条调整宽度（`config.json` 新增 `company_ui.chat_width` / `company_ui.side_width` 持久化，画布保留最小宽度），新增 `panel_widths` 布局测试。统一滚动条：`pg-canvas-ui::scroll` 提供 `floating_scrollbar` / `floating_scrollbar_horizontal` / `floating_scrollbar_both`（`ScrollbarMode::Scrolling`，仅滚动/拖动时淡入、空闲淡出），`theme::apply_theme` 将所有组件滚动条强制设为 `Scrolling`；补齐消息面板、任务详情、工作区 Agent 日志与工具表单的滚动条并写入统一使用规范。验证：`pg-voice` 流式实时测试（`--ignored`，安装模型输出部分文本且最终含“昨天”）、`pg-config`、`pg-canvas-ui`、`graphite-company`、`pg-app`、`graphite-mindmap` 定向检查与测试。

- 2026-12-28：完善插件系统并交付网络搜索插件：`pg-model` 新增 `PluginToolDescriptor`、`Plugin::plugin_tools` / `call_plugin_tool` 与 `PluginRegistry` 工具路由/校验；`pg-plugin-host` manifest 新增 `[[tools]]`（名称/风险/参数校验）、支持 `.wat` 模块、列表显示失效插件并隔离加载失败；`pg-wasm` 新增 `tool_call` ABI、manifest 工具透传、`env.web_search` 宿主导入与 `capabilities.network` 强制校验、Bing 搜索解析/参数限制/超时/实体解码、`validate` 导出异常 fail-closed；设置页显示插件工具与更新后的能力说明。公司新增 `plugin_runtime`（`PluginToolDispatcher`）：按 `company.plugin.use`（默认 L1+）门控插件工具、合并工具规格、记录 `plugin.tool.call` 审计，并接入员工对话与后台消息 dispatcher；系统提示补充插件工具/审批说明。仓库新增 `plugins/web-search/`（`plugin.toml` + `plugin.wat`，工具 `plugin.web-search.search`，Bing 搜索）并安装到本机 `~/.config/graphite/plugins/web-search`；验证：pg-model / pg-wasm（16）/ pg-plugin-host（11+1+live ignored）/ graphite-company 定向测试，实时搜索 3 条结果通过。

- 2026-12-28：扩展 GitHub 通用 CLI 操作并完善 MCP 限制：`pg-github` 新增 `generic` / `generic_cli`（`GitHubGenericOps`），支持 `gh search repos/issues/code`、`gh issue list/view/create/comment`、`gh pr list`，复用 `gh` 登录态与 `GhRunner` 可测试性；公司新增 `company.github.query`（`company.github.read`，L1，ReadOnly）与 `company.github.write`（`company.github.write`，L2/L3，Network 审批），写操作记录审计。MCP 增加 `company.mcp.use`（默认 L3）能力门控，无能力员工获得空 bridge 且不注入 server instructions；`McpClient`/`McpToolBridge` 支持调用中协作式取消（取消后丢弃客户端并在下次调用重建）与子进程退出后自动重连；新增 `AuditMcpDispatcher` 记录 `mcp.tool.call` 审计；拆分 `mcp_tests.rs` 并补充取消测试。

- 2026-12-28：修复 Linux 语音重复输入并接入跨平台语音：移除对 `vinput-daemon` D-Bus 全局会话的驱动（该会话同时被 fcitx5-vinput 插件提交，且 `PwRecordInput` 额外启动 `pw-record`），Linux 本地模式改为单路 `pw-record`（失败回退 cpal `Microphone`）录音 + `pg-voice` 本地 `sherpa-onnx` 停止后转写；macOS/Windows 本地模式接入 `gpui-component` 的 `SystemRecognizer`（macOS `SFSpeechRecognizer` 离线 / Windows `Windows.Media.SpeechRecognition`）并配合平台 `Microphone`，云端模式三端统一用平台麦克风；新增 macOS `Info.plist` 权限说明模板并更新语音设置页平台文案。

- 2026-12-28：唯一总控约束：`set_employee_level` 在存在 `GH-0000` 时拒绝将其他员工设为 L3；移除 `GH-0001` 的辞退保护（仅保护 `GH-0000`、自己和同级管理角色），组织管理辞退按钮改为仅对 `GH-0000` 隐藏；补充单总控权限策略测试。

- 2026-12-28：默认总智能体不再硬编码姓名（原 `King`）：空公司启动时自动创建 `GH-0000`，初始名称直接使用工号 `GH-0000`（不弹出取名界面），之后可在员工档案中自行改名；已有员工但没有 `GH-0000` 的公司不自动追加总控；已有 `GH-0000` 启动时幂等补齐 L3；更新 `gh_0000` 启动测试与文档。

- 2026-12-28：任务系统接入 GitHub PR（DOC-083）：新增 `crates/pg-github`（`GitHubRepo` / `PullRequest` / `GitHubOps` / `GhCli`/`GitHubClient`，仅依赖 `gh` CLI 登录态）；`pg-worktree` 增加 `remotes`（读取原始 `remote.<name>.url`）、`ensure_remote`、`push_branch`、`commits_ahead`；`Task` 新增可选 `pull_request` 快照、`link_pull_request`、`apply_pull_request_snapshot`（merged 自动完成），仅项目任务允许空候选哈希审阅；新增 `company.task.pull_request`（`company.task.github`，L2/L3）与 `company.project.clone`（`company.project.manage`，Network 审批）；`github_flow` 统一实现创建/绑定/同步/关闭 PR、接受合并/要求修改/拒绝/取消对齐，任务面板新增 PR 区块与列表标记；验证：`cargo test -p pg-github`（9）、`cargo test -p pg-worktree`（7）、`cargo test -p graphite-company github_flow::tests`（7）、`project_github::tests`（2）。

- 2026-12-27：任务面板升级为 PR 式“筛选列表 + 详情”；新增任务筛选、详情页（元数据、变更文件、审阅记录、时间线、评论/意见输入）、UI 审阅操作（TaskLedger mark_ready/start/propose_completion/review/block/resume/cancel，God/操作者审阅）；拆分 `task_panel/actions.rs`、`task_panel/detail.rs`；Rust 工具链升级至 nightly 1.103.0（2026-12-27），确认 gpui-kit 1.1.0 已是最新。
- 2026-12-27：补齐员工形象建模 v1：`pg-employee` 配方新增 cylinder/cone/torus 基础体；`pg-modeler::Scene::diagnostics` 增加 watertight、boundary/non-manifold 边、非正体积与部件近似接触警告；新增 `company.avatar.rollback` 与 `company_avatar_recipe_history` 表，`company.avatar.read` 返回历史版本，保存/回滚持续递增版本并审计；MCP 增加 `enabled` 开关、server instructions 注入系统提示、应用启动后每 2 秒轮询 `mcp.json` 热重载、设置页显示配置路径。
- 2026-12-27：接入员工形象建模工具与 MCP 运行时：新增 `company.avatar.spec/read/eval/preview/save` 工具（配方/GLB 编译、诊断、PNG 预览、`company_avatar_recipes` 配方版本持久化、自改/改他人权限与审计、保存后刷新员工列表）；`company_workbench/mcp_runtime.rs` 启动后台加载 `<配置目录>/mcp.json`，员工对话与消息 worker 均通过 `McpToolDispatcher` 合并 MCP 工具（默认 Network 风险，审批/后台拒绝）；补充应用层测试与文档。
- 2026-12-27：重写标准 PBR GLB 与 PBR 渲染器：新增通用建模 crate `pg-modeler`（Scene/Part/PbrMaterial/Vertex/Mesh/诊断与 limits；标准 glTF 2.0 GLB 编码/解码：nodes/meshes/primitives/accessors/PBR metallic-roughness、scene extras 元数据、支持节点 TRS/matrix 读取；CPU PBR 渲染器使用 GGX/Fresnel/metallic-roughness 并保留 4x 旋转采样与遮挡阴影，MAX_SIDE 提升至 1536）；`pg-employee` 删除旧自定义 GLB v1 编解码与旧渲染器，改为标准 PBR GLB（schema_version 2），配方保留 gloss 映射 roughness 并可指定 metallic/roughness/name；旧 GLB 头像不再兼容。
- 2026-12-27：Agent 核心新增 MCP stdio 客户端（参考 DeepSeek Harness `mcp-client`）：`pg-agent-core::mcp` 支持 JSON 配置加载、stdio 启动与环境脱敏、`initialize`/`tools/list` 分页/`tools/call`、超时、文本/图片/资源/结构化结果与 isError 映射、`mcp.<server>.<raw>` 稳定命名与哈希、`McpToolBridge`/`McpToolDispatcher` 合并原生与 MCP 工具、默认 Network 风险；使用本地 Python stdio MCP 服务测试完整 round-trip。
- 2026-12-27：优化员工形象旋转清晰度：移除拖拽旋转时固定 256px 的低清预览帧，旋转帧始终保持与显示尺寸/DPI 匹配的高分辨率（上限提升至 1536px，按 64px 对齐并受缓存预算约束），消除放大聚焦员工旋转时的模糊；补充旋转分辨率单测。
- 2026-12-27：员工档案工作记忆卡片摘要与证据改用 `TextView::markdown` 渲染（替换确认区原结论/替代结论预览同步支持 Markdown）；公司测试 389 项通过。
- 2026-12-27：新增员工消息未读角标：`company_message_deliveries` 增加 `read_at`，MessageBus 提供 `unread_counts`/`mark_read`；员工卡片与对话「消息」按钮显示未读计数（9+ 封顶），打开对话或消息面板标为已读，800ms 轻量轮询刷新后台 worker 产生的新未读并自动刷新已打开消息面板；补充目录/配置/应用测试与文档。
- 2026-12-27：员工消息总线改为后台异步 worker 并新增部门广播：`company.message.send/retry` 改为先入队 `queued` 立即返回，`employee/message_worker.rs` 后台线程按 FIFO 处理投递、跳过忙员工、自动拒绝后台需审批的高风险工具并记录回复；`company.message.broadcast` 支持部门总管本部门/下级部门与总智能体任意部门广播，按收件人生成独立投递与回复；`company_message_deliveries` 增加 depth 列维持嵌套深度 2；删除同步送达与每顶层回合 8 次投递限制；补充工具/队列/广播测试与文档。
- 2026-12-27：实现第一版持久化员工消息总线：`company_workbench/message_bus.rs`（`company_messages`/`company_message_deliveries` 表、线程回复、失败重试、策略 A、审计；`company_workbench/message_tool.rs` 注册 `company.message.send/query/retry`）；`CompanyPermissionContext.peer_delivery` 注入宿主投递器，`employee/chat/peer.rs` 实现同步接收方回合、`BusyRegistry` 忙时拒绝、嵌套深度 2、审批路由与每自动回合 1 次审批上限；`pg-agent-core` 新增 `SessionEvent::PeerMessage` 与 `run_peer_message_stream_with_cancel`，接收方聊天界面显示带发送者标签的同事消息；员工对话标题栏新增「消息」线程面板；第一版仅 1:1，部门广播与后台 worker 留后续。
- 2026-12-27：上下文窗口自动读取并缓存：`ContextWindowCache` 按 provider/api/base_url/model 缓存解析结果（含“未声明”结果，查询失败不缓存），每个模型路由每次应用运行只请求 `/models` 一次，切换模型才重新查询；删除 `AiConfig` 旧 `context_window` 兼容字段并确认本机配置已无该键；补充缓存测试与文档。
- 2026-12-27：上下文窗口改为自动读取配置模型元数据：`pg-agent-core` 新增 `model_info.rs`（`resolve_model_context_window` 按协议查询 `/models` 并解析 `context_window`/`context_length`/`max_input_tokens`/`inputTokenLimit` 等字段，支持 OpenAI 兼容/Magpie、OpenAI Responses、Anthropic、Google；未声明或失败回退 128000），公司对话按模型路由在应用进程内缓存窗口查询结果；移除设置页 `ai.context_window` 手动输入与配置字段（不保留旧配置兼容层）；补充核心/配置测试与文档。
- 2026-12-27：新增上下文用量指示并移除添加图片按钮：`pg-agent-core` 新增 `token_meter.rs`（`ContextSnapshot`/`context_snapshot`/`ContextBreakdown`，最近 provider usage 锚点 + 表面启发式增量、系统/工具/消息构成、本地裁剪预算字符统计），`SessionEvent::Usage` 持久化每次带窗口配置的模型 usage 与构成；OpenAI 兼容/DeepSeek 流式请求附带 `stream_options.include_usage`；`pg-config` 新增 `ai.context_window`（默认 128000，最小 1024）并在公司设置页可编辑；员工对话输入框下方显示非流式上下文圆环百分比，点击展开明细面板（悬浮于输入框上方，Esc 关闭），流式期间隐藏；`chat.rs` 拆分出 `chat/render.rs` 与 `chat/context_meter.rs`；输入框移除「添加图片」图标按钮，图片通过 `Ctrl+V` 直接粘贴；补充核心/应用测试与文档。
- 2026-12-27：优化员工档案修改工具：`EmployeeDirectory::update_profile` / `DirectoryCompany::update_profile` 将 staff、部门、展示编号合并为一次 `EditSession` 原子更新（含 expected 冲突校验）；`company.member.update` 新增 `display_number` 字段与唯一性/格式校验，新增层级授权（只能改更低等级的直属下属/本部门员工，禁止改自己，operator 例外），拆分 `company.member.update` 能力给 L2/L3；员工档案抽屉增加展示编号编辑并走同一服务写入 `member.update` 审计；补充层级/展示编号/原子更新测试与文档。
- 2026-12-27：新增员工展示编号与图片输入：`EmployeeProfile.display_number`（旧数据缺省回退原工号，无迁移）；`add_trial` 为在职员工保留展示编号、回收已辞退员工展示编号而内部 `employee_id` 始终唯一；UI/组织管理/档案显示展示编号。员工对话输入框支持选择图片/粘贴剪贴板图片（最多 4 张、1600px PNG 转换、缩略图删除）；`SessionEvent::UserWithImages` + `AgentLoop::with_input_images` 持久化用户图片并与自身形象合并发送；`chat/messages.rs` 用户气泡显示图片；补充核心/应用/目录测试。
- 2026-12-27：员工对话输入框改为自动增高的多行 `TextareaState`（1~8 行，Enter 发送、Shift+Enter 换行），长文本换行展示；语音按钮移出 suffix 放到输入行右侧底对齐；历史/语音/空输入行为保持。
- 2026-12-27：修复重复点击左侧导航「任务」/「项目」/组织管理导致界面重置：`open_tasks_panel`、`open_projects_canvas`、`open_panel` 已打开时直接返回，导航点击不再抢焦点；`open_project_diff` 对同一项目已打开的 Diff 面板不重复创建/刷新。
- 2026-12-27：员工对话界面气泡优化：用户消息右对齐气泡（主题色浅底+边框），助手消息左对齐气泡；消息渲染抽到 `employee/chat/messages.rs` 以控制文件行数；助手 Markdown/思考中/流式占位保持原行为。
- 2026-12-27：项目节点独立画布与 Git Diff 查看：新增 `pg-worktree::WorktreeRepo::working_diff()`（解析 porcelain status，生成逐文件 patch/二进制标记/增删统计，包含 staged/unstaged/untracked，512KB 截断保护）与单测；公司工作台「项目」改为独立 `ProjectCanvas` 项目节点画布（员工画布切换保留员工状态，左侧导航员工/项目/任务/文档/设置），点击项目节点右侧打开 `ProjectDiffPanel`（左侧文件列表 + 右侧代码 diff 着色查看，支持刷新/关闭/Esc）；移除旧右侧项目列表面板与内嵌 diff 结构；文档更新。
- 2026-12-27：新增公司项目节点管理：`graphite-company-model` 增加 `ProjectNode/ProjectId/ProjectKind/ProjectStatus` 与 `CompanyContent::Project`；`pg-employee` 总览解析/快照/编辑接口支持在 overview 画布持久化项目节点（校验目录、Git 分支、Graphite 项目结构，自动分配 `PRJ-xxxx`）；公司工作台左侧导航新增「项目」节点面板（新建/浏览目录/编辑/归档/恢复/删除二次确认，操作写审计）；新增 `company.project.query/register/update/archive/delete` 工具与 `company.project.read/manage` 能力；员工对话提示接入项目查询；更新文档与术语表。
- 2026-12-28：简化项目节点为单一「项目」类型：移除 `ProjectKind`（`git_repo`/`graphite_project`/`folder`）与 `ProjectNode.kind` 字段（`PROJECT_NODE_VERSION` 升至 2，旧版本项目节点不再兼容）；登记/更新项目不再要求选择类型或校验 `project.json`/`canvases/`，目录含 `.git` 时自动识别默认分支、否则清空分支；移除项目表单类型选择器、卡片类型徽标与 Agent 工具 `kind` 参数，Git Diff/Worktree 操作按 `.git` 是否存在判断；更新文档与术语表。
- 2026-12-28：员工对话展示工具调用过程：`ChatMessage` 记录 `ChatToolCall`（名称、参数摘要、完整参数、状态、输出），流式处理 `AgentStreamEvent::ToolCall/ToolResult` 实时更新并在会话重放时从 `SessionEvent::ToolCall/ToolResult` 重建；助手气泡内新增可折叠工具时间线（状态图标、参数摘要、运行/完成/失败，点击单步展开参数与截断后的输出），取消/中断时未完成调用标记为失败；新增会话重放单测。
- 2026-12-28：对话状态栏改为 DeepSeek Harness 风格并移到左侧对话面板底部：新增 `chat/stats.rs` 从会话事件聚合轮次/步数/token/缓存命中/解码速度；`pg-agent-core` 扩展 `TokenUsage` 与 `SessionEvent::Usage`（cache read/write tokens、decode_ms），各协议适配器解析提供方缓存令牌，`loop_engine` 记录首 token 至完成的解码耗时；`context_meter.rs` 新增左侧底部 Dock（`N 轮 M 步 · X tok/s`、`X tok · 缓存命中 N%`、上下文圆环百分比，点击圆环在上方展开明细，Esc 关闭），移除画布输入框下方旧圆环；员工对话系统提示补充项目节点工具，`company.project.register` 支持 `create_dir=true` 创建缺失目录，L1 默认加入 `company.project.manage` 使智能体可直接创建项目节点。
- 2026-12-28：默认总智能体改为 `GH-0000`（King）：应用启动（`employee::open_gallery`）与 `CompanyRuntime::open_at` 在无显式等级时自动将 `GH-0000` 初始化为 L3（写 `set_level` 审计）；无 `GH-0000` 的公司保留 `GH-0001` 单智能体回退，其他员工默认 L1 并由 L3 创建/管理；`company.member.dismiss` 额外保护 `GH-0000`；本机数据已将 `GH-0000` 设为 L3；补充启动初始化单测与文档。
- 2026-12-28：软件首次启动自动创建默认总智能体 `GH-0000`（King，Active，方向总控）：`ensure_default_boss` 在员工总览缺少 `GH-0000` 时通过 `EmployeeDirectory::add_employee` 创建节点，并为其设置 L3（写审计）；重复启动幂等；`GH-0001` 单智能体回退仅用于没有 `GH-0000` 的孤立组件/测试；补充首次创建/幂等/其他员工默认 L1 单测。
- 2026-12-28：修复智能体创建项目后跑偏写技能文档：`pg-shell` 在 Windows 启动子进程前规范化 `\\?\` / `\\?\UNC\` 工作目录，避免 cmd.exe 拒绝扩展路径回退到 `C:\Windows`；员工系统提示明确技能/知识文档仅为只读参考、除非用户明确要求否则禁止修改技能文档、项目根目录对写入工具只读且不得绕过、项目创建成功后直接汇报；补充 Windows 路径规范化单测。
- 2026-12-28：统一项目目录与 worktree 写入模型（参考 pi：worktree 只是带 `.git` 文件的普通项目工作目录）：移除 `resolve_workspace` 的 `write` 限制，`developer.file.edit/write/apply_patch` 与 shell/terminal 一样允许在任一已登记 active 项目根目录或其 linked worktree 内读写；工具描述、系统提示、测试与文档同步更新；新增项目根目录 `file.write` 与 `apply_patch` 成功用例。
- 2026-12-28：非 Git 项目节点点击右侧面板改为友好说明：`ProjectDiffPanel` 检测项目根 `.git` 不存在时显示「该项目不是 Git 仓库」及项目目录/可在根目录直接开发提示，不再显示 `读取 Git Diff 失败 · not a git repository` 红色错误；标题/图标按项目类型切换。
- 2026-12-28：修复 Windows 受限令牌沙箱运行 Git 弹窗/失败（`git.exe` `0xC0000142 STATUS_DLL_INIT_FAILED`）：改用交互桌面 `WinSta0\Default` + `STARTF_USESHOWWINDOW/SW_HIDE` 启动子进程（保留受限令牌、capability SID/ACL、私有临时目录与 `cmd.exe` 隐藏执行）；移除私有桌面与相关 winsec 辅助代码；新增 `windows_sandbox_can_run_git_version` 回归测试（`git --version` 在 workspace-write 沙箱成功）。
- 2026-12-28：修复添加项目/查看 Git Diff 时不断弹出黑色控制台窗口：`pg-worktree` 所有 Git 调用统一经 `git_command()` 在 Windows 使用 `CREATE_NO_WINDOW`（`rev-parse`/`status`/`diff`/worktree/merge 等），`pg-employee` 项目登记 `detected_branch()` 的 `git rev-parse` 同样隐藏控制台；项目卡片与 Git Diff 面板不再闪烁多个 `git.exe` 窗口。
- 2026-12-26：完成阶段 1 基础契约（`208070d`）：`ToolCapability`、`ToolContent`、`ToolOutputSpec`、`ToolErrorInfo`、`ToolFailure`、`ToolDecision`、`ToolGuardDenial`；清理未引用的 `permission_types.rs`。
- 2026-12-26：开始阶段 2（8176df7）：新增 `crates/pg-tool-runtime`，实现泛型 context 的基础 `Tool<C>` / `ToolRegistry<C, A>` 注册、唯一名、authorizer、discover/allows/execute、取消检查与能力/输出查询，并补充单测。
- 2026-12-26：继续阶段 2：拆分 `tool/policy/registry` 模块；增加 registration disposer、`ToolRestriction`、条件激活、`resolve/execute_resolved` 失效检查、pre/approve/guard/post/result 管线钩子与 `AllowAllApproval`；单测 9 项通过。
- 2026-12-26：增加 `StepDispatcher`（`ToolDispatcher` 适配器）及测试；单测 10 项通过。
- 2026-12-26：增加命名 scope 覆盖（global + scope shadowing）、scoped restrict/resolve/execute、Registration scope 与注销隔离、`Tool::render` 输出投影和 `render_output`；单测 12 项通过。
- 2026-12-26：提前落地公司权限数据层基础到 `company_workbench/permissions.rs`：5 张 SQLite 表、L1/L2/L3 能力套餐、有效能力计算、能力覆盖、部门总管、审计及 4 项单测。
- 2026-12-26：增加 `company_workbench/permission_policy.rs`：汇报树/部门树管理层级校验、目标等级低于操作者、能力子集校验、部门总管范围（本部门及子部门）、委派覆盖级联清除；与数据层合计 8 项权限单测通过。
- 2026-12-26：增加 `OrganizationPolicy::from_snapshot`，从 `pg_employee::directory::DirectorySnapshot` 构建汇报关系与部门树，并补充临时目录集成单测；权限单测 9 项通过。
- 2026-12-26：运行时增加 capability gate；公司侧增加 `PermissionAccess::operator / for_employee`，将有效能力转换为 `ToolCapability` 集合；单测补充。
- 2026-12-26：新增 `company.permission` 原生工具（`permission_tool.rs`），经 `ToolRegistry<CompanyPermissionContext, PermissionAccess>` 注册并用 capability gate 过滤；验证总智能体/部门总管可用、普通员工不可发现；公司测试 341 项通过（`3b26417`）。
- 2026-12-26：完成阶段 3/4：`pg-tool-api` 移除旧 `runtime` feature 与实现；`pg-tool-runtime` 增加 `OperationJournal`、`ToolOutputSpec` 校验、timeout、`ToolAround`、`ToolCall.invocation`；`pg-agent-canvas-host` 改为画布工具包（`CanvasToolkit`/`CanvasContext`/`HostTools` 薄适配器），画布/插件/移动/工作流/开发者/协作工具迁移并补齐 capability 与结构化输出声明；三端 runtime 与 workflow 测试通过。
- 2026-12-26：完成阶段 5：新增 `company_tools.rs`（`CompanyToolRegistry`、`CompanyDispatcher`、`CompanyRuntime`、4 个 profile、profile 不授予能力），`GH-0001` 自动初始化 L3；`CompanyToolRegistry` / permission tool / 开发者工具注册；公司设置页增加权限等级与审计只读摘要。
- 2026-12-26：完成阶段 6：`employee/chat.rs` 接入 `CompanyRuntime` 按员工等级选择 profile、`max_steps=max(2)`、Trust 权限模式 + `ChatApproval` 审批交互（Shell/Network、worktree merge/discard 需确认，其余 worktree 操作自动）；工具生命周期事件与 UI 工具日志；`chat/approval.rs` 拆分保持文件行数。
- 2026-12-26：完成阶段 7 文档：ADR 0011/0012、DOC-041/073/078/079、索引与术语表更新；最终验证：`cargo fmt --all -- --check`、`check_file_lines.py`、workspace clippy、定向测试（pg-tool-api/pg-tool-runtime/pg-agent-core/pg-agent-canvas-host/pg-app/graphite-mindmap/graphite-company/pg-employee）及 workflow feature 测试全通过。
- 2026-12-26：补充记忆遗忘与管理接口：`ToolRisk::Destructive`（`Trust` 模式仍需审批）；新增 `company.memory.supersede/disable/forget/archive` 工具与 `company.memory.supersede/disable/forget/archive` 能力（L2 具备 supersede/disable/forget，L3 额外 archive），区分 `destructive` 风险、主管/总智能体权限与审批确认；`company.memory.query` 增加 `disabled` 过滤并通过 `KnowledgeObserver` 写 `memory.query` 审计；模型增加 `MemoryStatus::Disabled` 与 `set_memory_disabled`，员工抽屉/CLI 支持 `disable-memory` / `enable-memory`；UI/CLI 的记忆创建、核实、取代、停用/启用、删除、归档/恢复/清理统一写入 `company_permission_audit`（共享 `pg_employee::memory_audit` 写入器）；新增框架/记忆工具/CLI/目录测试与文档。
- 2026-12-26：完善底层记忆系统并在公司应用落地：`pg-agent-core` 为 `Knowledge` 增加结构化 `KnowledgeMetadata`、写穿式原子持久化 `KnowledgeFileStore`、带 query 的检索排序 `KnowledgeQuery`/`Knowledge::search`、`KnowledgeAudit` 观察者；`AgentLoop` 将最近用户消息传递给 `Knowledge::context` 做相关性召回；公司 `EmployeeKnowledgeStore` 注入结构化记忆元数据与 Skill 文档（`KnowledgeKind::Skill`）；新增 `company.memory.query/propose/review` 工具与 `company.memory.read/propose/verify` 能力（`propose` 写 pending、`review` 仅主管/总智能体验证下属、全部写审计），并更新系统提示与文档。
- 2026-12-26：修复员工对话回复后退出小人界面：`ChatEvent::Finished` 仅检查当前回合新增事件中的成员工具变更，并改为原地刷新员工列表/场景（保留选中员工、对话和右侧卡片），不再调用会重置 `overview` 的 `load`；新增输入历史 `InputHistory`（发送记录、去重、100 条上限、会话 User 消息恢复、草稿恢复），通过 `EmployeeChat > Input` 键位绑定 ↑/↓ 切换历史输入。
- 2026-12-26：员工长期记忆接入底层 Knowledge：新增 `company_workbench/knowledge.rs` 的 `EmployeeKnowledgeStore`（按员工 scope 只读适配 `pg-agent-core::KnowledgeStore`），只注入 verified/未归档/未 superseded 的记忆；`employee/chat.rs` 构造 AgentLoop 时调用 `.with_knowledge(knowledge_for_employee(...))`；新增跨员工隔离/pending/归档过滤/只读测试。
- 2026-12-26：优化 Skill 点击交互：从员工档案/抽屉点击技能只切换右侧卡片为 Skill 文档面板，保留员工画布、选中状态、对话和抽屉实例；关闭文档面板恢复原右侧卡片。
- 2026-12-26：实现软辞退：`EmployeeDirectory::dismiss_employee` / `DirectoryCompany::dismiss_employee`（保留节点/工号/形象/记忆/标签，状态改为 `Departed`，工号不复用）；新增 `company.member.dismiss` 工具（禁止辞退自己/`GH-0001`/L3，写审计，刷新组织快照）；`CompanyRuntime::open_at` 拒绝已离职员工；`company.member.query` 增加 `departed` 列表；组织管理面板增加“辞退”按钮和二次确认。
- 2026-12-26：员工档案技能接入 Skill 文档：新增 `skill_store.rs` 与 `company_skill_documents` 映射表，技能文档存入 `company_documents.graphite`；员工数据新增 `skill_ids`；悬停档案卡与右侧档案抽屉技能变为可点击并打开对应文档；招聘/更新员工自动建立缺省 Skill 文档。
- 2026-12-26：实现 Agent 视觉输入基础层：`pg-agent-core` 增加 `ModelImage` / `Message::UserWithImages` 与 `AgentLoop::with_turn_images`，四种协议适配器支持图片内容；公司对话将员工固定形象渲染为 512px PNG 作为临时视觉上下文发送（不写会话日志）。
- 2026-12-26：员工对话会话持久化：新增 `employee/chat/session.rs`，按员工写入 `agent-company/employee-sessions/<工号>/<session-id>.jsonl`；打开对话自动加载最近会话并重建消息（隐藏工具日志），发送前乐观保存用户消息，回复/取消后保存完整会话；标题栏增加“新会话”按钮并保留旧日志。
- 2026-12-26：新增 `company.member.query/recruit/update` 原生工具并注册进 `CompanyToolRegistry`：复用 `DirectoryCompany` 招聘试用员工（自动 GH-xxxx 工号、可选上级/部门/岗位/技能）、更新员工字段、查询组织/档案；`company.member.manage` 能力过滤，招聘/更新写审计；成员变更成功后对话自动刷新员工总览；新增 3 项测试。
- 2026-12-26：员工对话界面不再展示内部工具调用与结果日志（保留高风险审批条）；任务入口移入左侧导航栏（员工 / 任务 / 设置）。
- 2026-12-26：修复公司工作台主窗口缺少任务/文档入口：在 `EmployeeView` 左上角增加“组织管理 / 任务 / 文档”按钮，新增 `employee/task_panel.rs`（任务列表、状态、负责人、文档数量、刷新）与 `employee/document_panel.rs`（公司文档列表与 Markdown 预览），均接入现有 SQLite 任务账本与公司文档画布。
- 2026-12-26：任务与文档接入：新增 `workspace_store.rs`（`agent-company/company_documents.graphite` 持久化文档画布与 `CompanyWorkspace`）、`document_tool.rs`（`company.document.query/create/update/delete`，文档内容复用 `DocumentWorkbenchService`，支持 `expected_version` 与任务引用保护）、`task_tool.rs`（`company.task.query/create/assign/update/review/cancel`，复用 `TaskLedger`、`SqliteTaskRepository`、文档 pin/diff/review；总智能体/部门总管审阅权限；任务创建可关联公司文档）；`Task` 增加 `ReviewerKind::Boss` 与 `TaskLedger::reassign`；`CompanyToolRegistry` 注册全部新工具；工作区公司工作台新增“公司文档”打开入口；设置页显示公司文档画布路径。新增任务/文档端到端测试（创建文档→创建任务→Ready→start 基线→编辑文档→propose→review→完成→删除文档保护）与员工能力过滤测试。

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


## 原生编程工具第一版（`developer.*`）

- 新能力：`developer.fs.read` / `developer.fs.write`（默认仅 L3 总智能体拥有，可按能力覆盖授予）。
- 工具：`developer.file.list`、`developer.file.read`、`developer.code.search`、`developer.workspace.diff`（只读，路径 jail、跳过 .git/target/node_modules 等构建目录）；
  `developer.file.edit`、`developer.file.write`、`developer.apply_patch`（仅允许 linked worktree 内的原子写，禁止直接写项目根仓库，自动写权限审计）。
- 工作区必须解析到已注册 active 项目根路径或该仓库的 linked worktree；写入/编辑工具拒绝项目根。
- 读前观察与版本 CAS：按 `ToolCall.session_id` 记录观察到的文件版本；`edit`/`write` 覆盖/`delete`/`move` 要求先读过且版本未变化，否则返回稳定错误 `FS_NOT_OBSERVED` / `FS_STALE_VERSION` / `FS_NOT_FOUND`；写成功后刷新观察版本；`developer.shell` 执行后清空该会话观察状态。
- 搜索升级：`developer.code.search` 改用 `pattern`（默认正则，可 `literal=true`）、`ignore_case`、`context`（0–5）、`max_results`，截断时把完整匹配列表写入临时文件并在 `full_results_path` 返回。
- 多文件补丁：`developer.apply_patch` 使用 Codex 风格 `*** Begin Patch` 语法（Add/Update/Delete/Move File），先只读 preflight 全部操作（含读前观察/版本与路径 jail），全部通过后按顺序提交并逐项写审计；任一预检失败不写入任何文件。
- 后续：`developer.shell` 与 shell 增强、读前观察、搜索与补丁计划见 [DOC-082](26-DEVELOPER_TOOLS_TODO.md)。

### 2026-12-27：AgentLoop 对齐 dsh 核心循环

- 移除 `AgentLoop` 内置 `max_steps` 字段/构造参数；普通回合无限步循环，直到无工具调用、取消或错误（与 dsh `while (true)` turn/step 一致）。
- 仅保留显式 `with_step_limit(Some(n))` 供协作成员等有界嵌入场景/测试使用；主应用对话、员工后台消息、画布助手均不设步数上限。
- 删除 `pg-config` 的 `ai.max_steps` 与三个应用设置页的「最大步数」；旧配置读取时丢弃该字段。

- 2026-12-30：完成 DOC-096：移除消息自动嵌套深度上限与 depth 传递，新增 `company_employee_auto_turns` 按员工累计连续自动回合（上限 12，300 秒无自动回合或用户对话清零）防失控；后台同事消息回合复用交互式 Shell 沙箱审批并回放会话沙箱模式，修复已授权 `developer.shell` 在后台回合被 `AutoDenyApproval` 拒绝的问题；新增部门级权限覆盖表 `company_department_grants`、按部门子树计算有效能力（等级默认 → 部门覆盖 → 员工个人覆盖）、`company.permission` 的部门查询/授予/撤销/清除动作（仅操作者或 L3），并补齐审计、级联清除与测试。
- 2026-12-30：工具系统按 DOC-089 重构，统一 ToolMeta/schema、BM25 单步 `tool_search`、会话级 ToolsLoaded、插件工具并入统一注册表和循环加固；本文件中的旧 `company.tool.search`/标准工具模式记录仅作为历史。
