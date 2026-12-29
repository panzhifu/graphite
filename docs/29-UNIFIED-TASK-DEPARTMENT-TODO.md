# [DOC-085] 公司业务数据统一节点迁移 TODO

> 状态：[已实现]  
> 目标：把公司业务对象统一到 Graphite 的节点数据结构，按 **公司 → 部门 → 员工 → 任务 → 文档 → 项目** 顺序完成迁移；画布按业务域拆分，系统运行数据保留在 SQLite/文件。  
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-063 工作台设计](12-AGENT_COMPANY_WORKBENCH.md)、[DOC-076 公司数据来源](adr/0009-company-overview-source.md)、[DOC-079 工具运行时](25-TOOL_RUNTIME_TODO.md)、[DOC-083 GitHub PR](27-GITHUB-PR.md)

## 目标形态

```text
公司画布（一个画布 = 公司）
  公司根节点（公司级配置/元数据）
  部门分组节点 DepartmentNode（可嵌套，节点内容即部门数据）
    └─ 员工节点 EmployeeNode（属于部门分组）
    └─ 子部门分组节点

任务画布（独立画布）
  完整 TaskNode（节点 content 是任务唯一事实来源）
  关联 department_id / assignee_id / project_id / 文档引用

项目画布（每个项目独立画布）
  ProjectNode（项目唯一事实来源）及项目资料/文档节点

文档画布
  DocumentNode（唯一文档实体）

系统 SQLite / 文件（不节点化）
  权限等级/授权/审计、消息队列与投递状态、沙箱模式、
  形象配方历史、配置、日志/会话、worktree、凭据
```

### 核心原则

- **业务对象节点化**：公司、部门、员工、任务、文档、项目都有稳定的业务 ID 和节点内容；节点 `content` 是唯一事实来源，不再同时保留第二份可写元数据。
- **任务独立画布**：任务节点保存完整任务聚合数据；`TaskService` 统一读写，UI 和 Agent 工具共用；删除 `company_tasks` 作为任务真相。
- **部门分组节点**：部门直接使用分组能力（`parent/children`、移动、自动适配），节点内容保存部门业务字段；不再放 `CompanyMeta.departments/roles`。
- **项目独立画布**：每个项目一个画布，`ProjectNode` 在自己画布中；公司画布只保留组织结构和项目入口/引用。
- **跨画布引用**：跨画布按稳定业务 ID 解析；不复制节点。
- **系统数据隔离**：权限、审计、消息投递、运行配置等继续使用 SQLite/文件，不放进用户画布。
- **部门规则**：任务必须有部门；负责人必须属于任务所在部门；禁止跨部门分派。同部门员工允许直接交流。
- **旧数据迁移**：备份后手工迁移，不把迁移代码留进运行时；旧入口先隐藏/只读，确认后再删除旧代码。

## 实施顺序（粗粒度阶段）

### 阶段 1：公司（Company）

- [x] 明确公司根节点 CompanyRoot/CompanyMeta 内容，移除部门/岗位数组；
- [x] 公司级元数据、根名称、目录入口统一由公司节点承载；
- [x] 清理旧兼容读取代码；迁移前保留手工备份路径；
- [x] 验证公司节点渲染、目录快照、工具查询和管理入口。

### 阶段 2：部门（Department）

- [x] 新增 `DepartmentNode` 节点内容（部门 ID、名称、上级、总管、岗位列表/状态）；
- [x] 部门节点使用分组节点能力，员工节点归属部门分组；
- [x] 删除 `company_department_settings` 兼容层，部门总管只存部门节点，权限策略从部门节点构建部门树；
- [x] 补齐 `company.department.query/create/update` 工具与组织管理 UI（总管显示/设置、成员/岗位/任务统计）；
- [x] 落实任务必须设置部门、负责人必须同部门、禁止跨部门分派；
- [x] 确认同部门员工消息交流保持允许，并补充测试；
- [x] 迁移旧 `CompanyMeta.departments/roles` 到部门节点。

### 阶段 3：员工（Employee）

- [x] 员工节点保持统一 `EmployeeNode` schema，部门引用只存部门 ID，名称从部门节点解析；
- [x] 员工节点按部门分组维护（新增/编辑部门时同步分组关系）；
- [x] 统一员工档案、标签、记忆、技能更新入口到节点仓储；
- [x] 验证权限/消息/任务推荐/组织管理读取新部门节点。

### 阶段 4：任务（Task）

- [x] 新增独立任务画布（`agent-company/company_tasks.graphite`）；
- [x] `TaskNode.content` 保存完整任务数据（标题、状态、部门、负责人、项目、文档 pin/diff、审阅、事件、PR、revision）；
- [x] 新增 canvas-backed `TaskRepository` / `TaskService`，UI、Agent 工具、GitHub/PR、文档保护全部切换；
- [x] UI 任务面板读写任务节点；保留筛选、改派、改项目、改部门、推荐、PR 流程；
- [x] 移除生产路径对 SQLite `company_tasks` 的依赖；旧任务手工备份迁移；
- [x] 删除旧轻量 `TaskNode` 模型、渲染与模板入口；
- [x] 补充同部门分派限制/匹配/任务画布读写测试。

### 阶段 5：文档（Document）

- [x] 确认公司文档全部使用 DocumentNode 内容与节点引用；
- [x] 统一任务文档引用、技能文档映射、文档 pin/diff 与节点仓储；
- [x] 清理可派生的映射数据，保留必要的节点引用；
- [x] 验证文档创建/更新/删除、任务引用保护与跨画布引用。

### 阶段 6：项目（Project）

- [x] 每个项目独立画布（`agent-company/projects/<PRJ-xxxx>/...graphite`）；
- [x] `ProjectNode` 内容为项目唯一事实来源，公司画布不再复制项目节点（可保留轻量引用/导航）；
- [x] 项目创建/更新/归档/删除/克隆、worktree、GitHub PR 全部通过项目节点仓储；
- [x] 统一项目与部门/任务/文档引用；
- [x] 手工迁移旧 overview 画布中的项目节点并删除旧解析兼容；
- [x] 验证项目画布打开、项目查询/工具、PR 创建/同步/合并。

### 阶段 7：收尾

- [x] 下线旧工作区公司工作台任务浮层与不可达分配入口；
- [x] 删除旧 SQLite 任务存储/旧任务模板/旧部门元数据/旧总管表等遗留兼容代码；
- [x] 更新 `docs/17-COMPANY-PILOT.md`、`docs/25-TOOL_RUNTIME_TODO.md`、`GLOSSARY.md` 与文档索引；
- [x] 执行 fmt、文件行数、workspace clippy、定向测试；
- [x] 构建并替换 `~/.local/bin/graphite-company`，核对 sha256；
- [x] 每个阶段完成一个可验证提交并推送到 `origin/main`，直至全部完成。

## 进度记录

- 2026-12-29：创建最终版 TODO，确定画布划分（公司画布/任务画布/项目画布/文档画布）与业务节点统一方案；完成公司/部门/员工/任务/文档/项目节点迁移与旧入口清理；详见 `docs/25-TOOL_RUNTIME_TODO.md` 2026-12-29 进度记录。
- 2026-12-29：按要求删除所有兼容层与遗留代码：旧 `TaskNode` 模型/内容/渲染/模板、`SqliteTaskRepository`、旧分配历史模块、`CompanyMeta` 旧部门/岗位字段、旧总管 SQLite 表与权限回退、overview 旧项目节点解析都移除；本机数据已手工迁移并备份。
