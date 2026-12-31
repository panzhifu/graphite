# [DOC-011] Graphite 文档索引

> 状态：项目规范
> 适用范围：全仓文档。本表是文档编号的唯一权威来源。

所有设计文档使用 `DOC-xxx` 稳定编号，供代码注释、提交信息与讨论中引用。根目录下的 `README.md` / `AGENTS.md` / `AGENT.md` 是工具约定文件名，不重命名，但同样分配编号。

## 总览

| 编号 | 文件 | 标题 | 状态 |
| --- | --- | --- | --- |
| DOC-000 | `README.md` | 项目总览与入口 | 持续更新 |
| DOC-001 | `AGENTS.md` | 开发硬规则 | 持续更新 |
| DOC-002 | `AGENT.md` | Agent 阅读与执行规范 | 持续更新 |
| DOC-003 | `GLOSSARY.md` | Graphite 产品术语表 | 持续更新 |
| DOC-010 | `docs/01-PLATFORM_DESIGN.md` | 平台化目标与路线 | 设计中 |
| DOC-011 | `docs/00-DOCUMENT_INDEX.md` | 文档编号索引 | 项目规范 |

## 架构

| 编号 | 文件 | 标题 | 状态 |
| --- | --- | --- | --- |
| DOC-020 | `docs/02-ARCHITECTURE.md` | 当前架构与 crate 边界 | 已实现 + 设计中 |
| DOC-021 | `docs/03-DATA_STRUCTURES.md` | 数据结构设计 | 已实现 + 设计中 |
| DOC-022 | `docs/12-SQLITE_STORAGE.md` | SQLite 数据管理设计 | 已实现 + 设计中 |
| DOC-023 | `docs/13-UPDATES.md` | 软件更新机制 | 已实现 |
| DOC-024 | `docs/adr/0001-node-data-ownership.md` | 节点内容的保留与解释 | 设计中 |
| DOC-025 | `docs/adr/0002-standalone-canvas.md` | 单张画布独立保存 | 设计中 |
| DOC-027 | `docs/adr/0003-shared-history.md` | 共用操作历史 | 设计中 |
| DOC-028 | `docs/adr/0004-node-rendering-and-interaction.md` | 节点内部渲染与交互 | 设计中 |
| DOC-029 | `docs/adr/0005-optional-agent.md` | 可选的 Agent 模块 | 设计中 |
| DOC-043 | `docs/adr/0007-independent-modules.md` | 画布、Agent 与工具系统独立组合 | 设计中 |
| DOC-070 | `docs/18-TARGET_ARCHITECTURE.md` | Graphite 目标架构 | 设计中 |
| DOC-071 | `docs/19-PLATFORM_SERVICES.md` | Graphite 基础服务与故障处理 | 设计中 |
| DOC-072 | `docs/20-PHASE1_MOVE_OPERATION.md` | 第一阶段迁移 TODO：移动操作收敛 | 第一阶段 |
| DOC-073 | `docs/21-PHASE2_TOOL_ISOLATION.md` | 第二阶段 TODO：工具目录与宿主适配器拆分 | 第一阶段 |
| DOC-074 | `docs/22-WORKSPACE_APPS.md` | 单工作区的三个独立应用与接入清单 | 第一阶段 |
| DOC-075 | `docs/adr/0008-node-tags.md` | 节点通用标签 | 已实现 |
| DOC-076 | `docs/adr/0009-company-overview-source.md` | 公司数据只来自员工总览 | 已实现 |
| DOC-077 | [`docs/adr/0010-developer-backend.md`](adr/0010-developer-backend.md) | 开发者后端适配层（Pi 优先） | 已废弃 |
| DOC-080 | [`docs/adr/0011-unified-tool-runtime.md`](adr/0011-unified-tool-runtime.md) | 统一工具运行时 | 已实现 |
| DOC-081 | [`docs/adr/0012-company-permission-hierarchy.md`](adr/0012-company-permission-hierarchy.md) | 公司三层组织分级权限 | 已实现 |

## API

| 编号 | 文件 | 标题 | 状态 |
| --- | --- | --- | --- |
| DOC-030 | `docs/04-API_PRINCIPLES.md` | API 设计原则 | 项目规范 |
| DOC-031 | `docs/05-CANVAS_API.md` | 画布 API | 已实现 + 设计中 |
| DOC-032 | `docs/06-ERROR_HANDLING.md` | 错误处理 | 已实现 |
| DOC-033 | `docs/07-LOGGING.md` | 日志设计 | 已实现 + 设计中 |

## 扩展

| 编号 | 文件 | 标题 | 状态 |
| --- | --- | --- | --- |
| DOC-040 | `docs/08-EXTENSIBILITY.md` | 扩展与插件 | 已实现 + 设计中 |
| DOC-041 | `docs/09-AGENT_CORE.md` | Agent 核心 | 已实现 + 设计中 |
| DOC-042 | `docs/adr/0006-application-tools.md` | 工具的统一注册与调用 | 设计中 |
| DOC-078 | [`docs/24-AGENT_SKILLS.md`](24-AGENT_SKILLS.md) | Agent Skills 标准与 Graphite 接入规范 | 项目规范 + 设计中 |
| DOC-079 | [`docs/25-TOOL_RUNTIME_TODO.md`](25-TOOL_RUNTIME_TODO.md) | 工具注册统一与公司权限 TODO | 进行中 |
| DOC-082 | [`docs/26-DEVELOPER_TOOLS_TODO.md`](26-DEVELOPER_TOOLS_TODO.md) | 原生编程工具与 Shell 工具 TODO | 已实现 |
| DOC-083 | [`docs/27-GITHUB-PR.md`](27-GITHUB-PR.md) | GitHub Pull Request 集成 | 已实现 |
| DOC-084 | [`docs/28-CONTEXT-POLICY-TODO.md`](28-CONTEXT-POLICY-TODO.md) | 上下文预算策略改造 TODO | 已实现 |
| DOC-085 | [`docs/29-UNIFIED-TASK-DEPARTMENT-TODO.md`](29-UNIFIED-TASK-DEPARTMENT-TODO.md) | 部门系统与统一任务系统 TODO | 设计中 |
| DOC-086 | [`docs/30-TOKEN-OPTIMIZATION-TODO.md`](30-TOKEN-OPTIMIZATION-TODO.md) | Token 上下文优化 TODO | 已实现 |
| DOC-087 | [`docs/31-AGENT-ENV-TODO.md`](31-AGENT-ENV-TODO.md) | Agent 通用环境与失败引导 TODO | 已完成 |
| DOC-060 | `docs/15-WORKFLOW_RUNTIME.md` | 图工作流运行时 | 已实现 |

## 应用

| 编号 | 文件 | 标题 | 状态 |
| --- | --- | --- | --- |
| DOC-061 | [`docs/16-EMPLOYEES.md`](16-EMPLOYEES.md) | 员工画布、形象与名册 | 已接入单工作区，完整回归待核对 |
| DOC-062 | [`docs/17-COMPANY-PILOT.md`](17-COMPANY-PILOT.md) | 公司工作台与员工总览 | 已实现 |
| DOC-063 | [`docs/12-AGENT_COMPANY_WORKBENCH.md`](12-AGENT_COMPANY_WORKBENCH.md) | Agent 公司工作台技术设计 | 设计中 |
| DOC-064 | [`docs/23-MINDMAP.md`](23-MINDMAP.md) | 思维导图 | 第一阶段 |
| DOC-088 | [`docs/32-PROJECT-FILE-REVIEW-TODO.md`](32-PROJECT-FILE-REVIEW-TODO.md) | 项目右侧文件树、Diff 审阅与文件编辑 TODO | 已实现 |
| DOC-089 | [`docs/33-TOOL-SCHEMA-SEARCH-TODO.md`](33-TOOL-SCHEMA-SEARCH-TODO.md) | 工具 Schema 统一、搜索重构与循环加固 TODO | 已实现 |
| DOC-090 | [`docs/34-TYPED-TOOLS-VECTOR-MEMORY-REVIEW-TODO.md`](34-TYPED-TOOLS-VECTOR-MEMORY-REVIEW-TODO.md) | 类型化工具、Tokio 文件锁、向量记忆与代码审阅 TODO | 已实现 |
| DOC-091 | [`docs/35-INTERJECTION-CONFLICT-CLEANUP-TODO.md`](35-INTERJECTION-CONFLICT-CLEANUP-TODO.md) | 插话交互与功能冲突清理 TODO | 已实现 |
| DOC-092 | [`docs/36-TOOL-SEARCH-OPTIMIZATION-TODO.md`](36-TOOL-SEARCH-OPTIMIZATION-TODO.md) | 工具搜索排序、MCP 纳入与元数据优化 TODO | 进行中 |
| DOC-093 | [`docs/37-CONVERSATION-HISTORY-TODO.md`](37-CONVERSATION-HISTORY-TODO.md) | 公司对话流统一、回合取消、输入历史与 L3 Skill 管理 TODO | 已实现 |
| DOC-094 | [`docs/38-SKILL-MARKET-COMPLETION-TODO.md`](38-SKILL-MARKET-COMPLETION-TODO.md) | Skill 市场资源目录、本地修改保护与可视化管理 TODO | 进行中 |
| DOC-095 | [`docs/39-AGENT-VOICE-BUBBLE-NOTIFICATION-TODO.md`](39-AGENT-VOICE-BUBBLE-NOTIFICATION-TODO.md) | Agent 语音对话、头顶气泡、任务通知与项目筛修复 TODO | 已实现 |
| DOC-096 | [`docs/40-MESSAGE-PERMISSION-AUTO-TURN-TODO.md`](40-MESSAGE-PERMISSION-AUTO-TURN-TODO.md) | 消息自动回合防失控、后台授权与部门级权限 TODO | 进行中 |
| DOC-097 | [`docs/41-EMPLOYEE-UI-REFRESH-CHAT-PERF-TODO.md`](41-EMPLOYEE-UI-REFRESH-CHAT-PERF-TODO.md) | 员工场景刷新抑制与对话卡片性能优化 TODO | 已实现 |
| DOC-098 | [`docs/42-AGENT-RETENTION-MEMORY-DEPARTMENT-TODO.md`](42-AGENT-RETENTION-MEMORY-DEPARTMENT-TODO.md) | 上下文保留、记忆自动核实与部门删除 TODO | 已实现 |
| DOC-099 | [`docs/43-GLOBAL-ALWAYS-LOAD-SKILL-TODO.md`](43-GLOBAL-ALWAYS-LOAD-SKILL-TODO.md) | 全局 Skill 与常驻 Skill TODO | 已实现 |
| DOC-100 | [`docs/44-TASK-ID-MESSAGE-REFERENCE-TODO.md`](44-TASK-ID-MESSAGE-REFERENCE-TODO.md) | 任务 ID 复用与消息任务引用 TODO | 已实现 |
| DOC-101 | [`docs/45-CANCEL-AND-FAILURE-ESCALATION-TODO.md`](45-CANCEL-AND-FAILURE-ESCALATION-TODO.md) | 统一取消入口与失败上报 L3 TODO | 已实现 |
| DOC-102 | [`docs/46-READ-LEDGER-UNBOUNDED-LOOP-TODO.md`](46-READ-LEDGER-UNBOUNDED-LOOP-TODO.md) | 文件读取账本、分段读取与无步数上限 TODO | 已实现 |
| DOC-103 | [`docs/47-AGENT-LOOP-BUDGET-AND-STALL-TODO.md`](47-AGENT-LOOP-BUDGET-AND-STALL-TODO.md) | Agent 循环预算、无进展守卫与后台累计预算 TODO | 已实现 |
| DOC-104 | [`docs/48-RESPONSES-REMOTE-COMPACTION-TODO.md`](48-RESPONSES-REMOTE-COMPACTION-TODO.md) | Responses 远程压缩接入 TODO | 已实现 |
| DOC-105 | [`docs/49-UNIFIED-SLASH-COMMAND-TODO.md`](49-UNIFIED-SLASH-COMMAND-TODO.md) | 统一 Slash 命令框架与 `/skill-id` 技能调用 TODO | 已实现 |
| DOC-106 | [`docs/50-AGENT-BACKEND-TODO.md`](50-AGENT-BACKEND-TODO.md) | 员工 AgentBackend 边界与外部 Agent 适配 TODO | 进行中 |
| DOC-107 | [`docs/51-DURABLE-ORCHESTRATION-TODO.md`](51-DURABLE-ORCHESTRATION-TODO.md) | Durable 事件日志、投影与 Outbox Worker lanes TODO | 进行中 |
| DOC-108 | [`docs/52-STANDALONE-TASK-BOARD-TODO.md`](52-STANDALONE-TASK-BOARD-TODO.md) | 独立任务看板页面 TODO | 已实现 |

旧引用 `DOC-AGENT-COMPANY` 对应 DOC-063。文件名前缀同为 `12-` 的 [SQLite 设计](12-SQLITE_STORAGE.md) 仍为 DOC-022。开发入口见 [DOC-074](22-WORKSPACE_APPS.md)。

## 规范

| 编号 | 文件 | 标题 | 状态 |
| --- | --- | --- | --- |
| DOC-050 | `docs/10-STATUS_CONVENTIONS.md` | 文档状态标签约定 | 项目规范 |
| DOC-051 | `docs/11-AI_WORKFLOW.md` | AI 执行流程 | 项目规范 |
| DOC-052 | `docs/14-BRANCH_STRATEGY.md` | 单工作区协作与参考项目 | 项目规范 |

## 编号使用规则

1. 引用文档时优先写编号，例如"见 DOC-020"。
2. 文件名编号前缀与表中编号前两位不完全一致时，以本表为准（文件名前缀仅用于目录排序）。
3. 新增文档必须先在本表登记编号，再创建文件。
4. 状态标签含义见 DOC-050。
