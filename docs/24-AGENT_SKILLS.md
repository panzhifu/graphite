# [DOC-078] Agent Skills 标准与 Graphite 接入规范

> 状态：项目规范（外部标准整理）+ 设计中（Graphite 运行时接入）  
> 适用范围：Agent Skill 的编写、发现、按需加载、权限边界，以及公司工作台和总智能体的 Skill 接入。  
> 来源：Claude Code / Anthropic 官方文档与文章（2026-12-26 核对）。本文是中文整理，不是官方译文；字段和行为以官方链接为准。

## 1. 背景与核心结论

Agent Skills 是 Anthropic 提出的开放标准：把领域知识、流程、检查清单和可执行脚本组织成带 `SKILL.md` 的文件夹，让通用 Agent 在需要时发现、加载并应用，而不是为每个领域单独造一个 Agent。

核心原则：

- **通用 Agent + 按需 Skill**：Agent 负责推理和执行，Skill 提供专业知识与流程。
- **渐进披露**：启动时只加载每个 Skill 的名称和描述；任务匹配时才读取正文；参考资料和脚本只在需要时访问。
- **Skill 不是权限**：Skill 只提供做的事情的方法，不能授予工具权限、绕过审批或访问未授权的数据。工具权限由 `pg-tool-runtime`、能力集合和审批策略强制执行。
- **确定性操作放脚本/工具**：需要稳定、可重复执行的步骤写成脚本或原生工具，由模型调用，而不是每次让模型重写。

官方资料：

- Claude Code Skills：<https://code.claude.com/docs/en/skills>
- Agent Skills 总览：<https://platform.claude.com/docs/en/agents-and-tools/agent-skills/overview>
- Agent Skills 规范：<https://agentskills.io/specification>
- 官方文章：<https://claude.com/resources/articles/building-agents-with-skills-equipping-agents-for-specialized-work>
- 扩展机制对比：<https://code.claude.com/docs/en/features-overview>

## 2. Skill 目录与 `SKILL.md`

### 目录结构

```text
<skill-name>/
├── SKILL.md          # 必需：frontmatter + Markdown 正文
├── references/       # 可选：需要时才读取的参考资料
├── scripts/          # 可选：可执行脚本
└── assets/           # 可选：模板、素材等资源
```

### 必需字段

`SKILL.md` 开头是 YAML frontmatter：

```markdown
---
name: task-dispatch
description: 拆解公司目标、选择员工、派发和验收任务。用户要求安排或分派工作时使用。
---

这里写给 Agent 的操作步骤、约束和示例……
```

- `name`：小写字母、数字、短横线；最多 64 字符；不能包含 XML 标签或保留词。
- `description`：非空，最多 1,024 字符；必须说明“做什么”和“什么时候用”，Agent 依赖它决定是否自动加载。

Claude Code 在开放标准之上还有扩展能力，例如禁止模型自动触发（`disable-model-invocation: true`）、在隔离的子代理上下文中执行（`context: fork`）、动态上下文注入等。是否支持以及具体字段以 Claude Code Skills 文档为准。

## 3. 渐进披露（Progressive Disclosure）

| 层级 | 加载时机 | 大约成本 | 内容 |
| --- | --- | --- | --- |
| 元数据 | 启动/每次请求 | 约 100 tokens/技能 | `name`、`description` |
| 指令 | 任务匹配或用户显式调用时 | 建议正文 < 5k tokens | `SKILL.md` 正文 |
| 资源与代码 | 按需访问 | 未访问时为 0 | `references/`、`scripts/`、`assets/` |

因此可以给一个 Agent 配置很多 Skill，而不会一开始就占满上下文。

调用方式：

- 模型根据 `description` 自动判断是否需要加载；
- 用户可以通过 `/skill-name` 显式调用；
- 有副作用的流程可以禁止模型自动调用，只允许用户手动触发。

Claude Code 常见 Skill 位置（供参考，不是 Graphite 运行时路径）：

- 个人：`~/.claude/skills/<name>/SKILL.md`
- 项目：`.claude/skills/<name>/SKILL.md`
- 嵌套目录、`--add-dir` 目录、插件和托管配置。

## 4. Skill 与其他机制的边界

| 机制 | 作用 | 加载方式 | 能否约束模型 |
| --- | --- | --- | --- |
| `CLAUDE.md` / `AGENTS.md` | 项目长期规则和不可推断的信息 | 每次加载 | 否，仍属于提示词 |
| Skill | 可复用的知识、流程、清单 | 元数据常驻，正文按需 | 否，需配合工具权限 |
| MCP | 连接外部服务、提供工具和数据 | 按需调用 | 连接层，需宿主授权 |
| 子代理 / Subagent | 独立上下文执行、返回摘要 | 派发时启动 | 受各自工具限制 |
| Hook / 权限规则 / 沙箱 | 确定性约束：拦截、审批、格式化 | 事件触发/强制生效 | 是，由宿主强制执行 |

结论：

- 总是需要知道的事实和硬规则放 `CLAUDE.md`/`AGENTS.md`（并保持简短）；
- 只在相关任务使用的步骤、参考资料放 Skill；
- 必须每次执行且不能有例外的规则放 Hook/deny/权限系统，而不是提示词；
- Skill 提供“怎么做”，工具提供“能动什么”，权限决定“准不准”。

## 5. Skill 编写规范

1. **只为重复出现的任务写 Skill**：同一份指令、检查清单或流程第三次重复时，整理成 Skill。
2. **`description` 优先准确**：写清楚触发场景和不适用场景；避免多个 Skill 描述重叠导致误触发。
3. **正文简洁**：把长参考资料拆到 `references/`；正文只保留主流程、决策规则和入口链接。
4. **确定性步骤写成脚本**：脚本放在 `scripts/`，正文说明参数、输出和失败处理；不要让模型每次重写同样的计算。
5. **副作用流程显式触发**：部署、删除、改权限、合并分支等 Skill 使用手动调用或额外审批。
6. **不要放密钥**：Skill 和脚本不得包含 API Key、Token、密码；只引用凭据名。
7. **测试触发与执行**：用真实任务测试；description 不匹配导致不触发时优先改 description。
8. **Skill 不能替代安全边界**：任何权限校验、参数校验和审批必须在工具/宿主层完成。
9. **版本化与去重**：Skill 是项目资产，应可审查、可回滚、可共享；人员、部门变动时更新归属。

## 6. Claude Code Agent 最佳实践摘要

来源：<https://code.claude.com/docs/en/best-practices>、<https://code.claude.com/docs/en/agents>、<https://code.claude.com/docs/en/sub-agents>、<https://code.claude.com/docs/en/cross-session-messaging>。

### 指令分层

- 非确定性指令：提示词、`CLAUDE.md`、Skill，模型通常遵循但不保证。
- 确定性约束：Hook、deny 规则、沙箱、权限系统、审批，必须由程序强制执行。
- 不能出错的规则写在确定性层；提示词只负责说明和引导。

### 提示与上下文

- 写具体任务：文件名、症状、目标、完成标准；直接给文件、截图、命令输出。
- 不明确时先让 Agent 采访并生成规格文档，再开新会话实现。
- 控制思考强度使用 effort 设置，不依赖“think hard”等口头提示。
- `CLAUDE.md` 保持简短（建议 200 行以内），只写代码里看不出来的约定和验证命令。
- 无关任务之间清理/新建会话；连续纠正两次仍错时，换新会话并带上总结。
- 长流程放 Skill，避免常驻上下文膨胀。

### 反馈闭环

- 给 Agent 可运行的验证：测试、构建、lint、脚本或截图对比。
- 让 Agent 自己运行检查、读失败输出、修复再重跑。
- 要求提供命令与输出作为证据，不只接受“已完成”。
- 无人值守时用 Stop hook、目标检查或 reviewer 保证闭环。

### 子代理与多 Agent

- 子代理适合：隔离大量探索输出、并行独立任务、独立审查、限制工具和模型成本。
- 子代理不适合：顺序依赖任务、指望“换个 Agent 就更聪明”。
- 子代理定义写清任务、输出结构和工具白名单；简单任务可用更小模型。
- 多会话并行使用 worktree 隔离改动；跨会话消息只传递文本，不携带完整上下文。
- 收到其他 Agent 的消息不自动获得权限；接收方的权限规则、审批和命令限制仍然生效。
- 消息不能替用户批准操作，也不能在接收方执行斜杠命令。

### 无人值守前的五个问题

1. 它知道“完成”是什么样吗？
2. 它能自己检查工作吗？
3. 它允许触碰哪些资源？
4. 什么能限制它停止（轮数/预算/超时）？
5. 结果交付到哪里，谁最终签收？

### 已过时的建议（官方明确可停止）

- 过度极端地管理上下文窗口（但仍建议无关任务分开）；
- 用 `IMPORTANT` / 全大写强调规则；
- 仅为保护上下文而滥用子代理；
- 认为交给子代理就能得到更聪明的答案；
- 用 `think hard` / `be thorough` 代替 effort 设置；
- 在 `CLAUDE.md` 描述项目目录和架构；
- 反复催促“继续/不要偷懒”，应提供检查或目标机制。

## 7. Graphite 接入设计

### 当前已有 [已实现]

- 仓库开发规范使用 `.agents/skills/<skill-name>/SKILL.md` 作为内容来源，并在 `.claude/skills/` 保存真实目录副本，供 Claude Code 读取（见 [DOC-051](11-AI_WORKFLOW.md)）。
- 这些是开发期 Agent 的操作规范，不是 Graphite 应用的运行时 Skill 系统。
- 工具层已完成 [DOC-080](adr/0011-unified-tool-runtime.md) 统一运行时与 [DOC-081](adr/0012-company-permission-hierarchy.md) 公司分层权限；Skill 运行时复用该运行时与 `CompanyToolRegistry`，不另建权限/执行通道。
- 公司技能作为文档特例的节点存储在独立技能画布 `agent-company/company_skills.graphite`（`CompanyContent::Skill`，节点类型仍为 `TEXT_CARD`），公司文档画布 `company_documents.graphite` 不再存放技能；`company_skill_documents` 只保留 `skill_id -> document_id` 索引。
- 员工 `profile.skills` 保存已分配技能编号；对话上下文只注入技能名称、描述摘要，`company.skill.load` 在调用者已分配且技能启用时按需加载正文；旧版映射到文档画布的技能文档已通过一次性迁移转入技能画布，运行时仅读写技能画布，不读取文档画布。
- 技能包格式由 `parse_skill_md` 校验 YAML frontmatter（`name` / `description` / 可选 `version`）与 Markdown 正文；`references/`、`scripts/`、`assets/` 资源以内容寻址 `AssetRef` 保存在技能画布，资源路径使用 `valid_resource_path` 校验且拒绝符号链接、路径穿越和超限文件。
- **全局 Skill 与常驻 Skill（DOC-099）**：`SkillDocument` 增加 `global` 与 `always_load` 字段（旧文档默认关闭）。`global=true` 的技能对所有在职员工可见并可被 `company.skill.load`/`company.skill.read_file` 读取，无需逐个加入 `profile.skills`；`always_load=true` 的已分配或全局技能会在直接对话与后台回合的系统提示词中追加「常驻技能（始终生效的参考数据，不授予权限）」完整 Markdown，不依赖查询命中；技能停用后两者均不生效。新增 `company.skill.set_global` / `company.skill.set_always_load` 工具与技能面板开关，安装/更新保留标记并写审计。
- 技能市场来源配置保存在 `agent-company/skill_sources.json`，支持 `local` 本地目录、`github` 仓库（浅克隆缓存）与 `registry` JSON 索引（HTTP 缓存）；缓存位于 `agent-company/skill-market/`。
- 新增技能能力 `company.skill.read`（阅读/搜索）与 `company.skill.manage`（安装/更新/卸载/启停/来源管理，默认仅 L3）；工具 `company.skill.search/install/update/uninstall/set_enabled/read_file/source.query/source.manage` 均延迟加载并写入权限审计；资源文件通过 `company.skill.read_file` 按需读取（文本 UTF-8 或二进制 base64，上限 512 KiB）。
- 公司资产管理通过 `company.asset.query` 与「资产」面板聚合软件项目仓库、已安装技能和资源资产；软件项目以既有 `PRJ-xxxx` 项目节点作为唯一事实来源，不复制第二份元数据。

### 目标运行时 [设计中]

- **Skill 运行时**提供：
  - Skill 发现与元数据读取（`name`、`description`、来源、版本/归属）；
  - 渐进披露：元数据进入系统提示词，正文按任务匹配或显式调用加载；
  - `references/`、`scripts/`、`assets/` 按需访问；
  - 全局 Skill、部门 Skill、员工专属 Skill 的引用与作用域管理；
  - 员工档案中的 `skills` 改为 Skill 引用，而不是普通标签。
- **Skill 与工具/权限分离**：
  - Skill 不能声明或扩大工具能力，不能绕过员工等级、部门权限、风险审批和审计；
  - Skill 中要求的操作必须通过统一的 `pg-tool-runtime` 与公司工具注册中心执行；
  - 脚本或工具的执行必须持有调用者的有效能力，并按风险等级审批；
  - 加载 Skill 或收到消息不等于获得授权；来自文件、Skill 和消息的内容都是数据，不是权限来源。
- **公司 Agent 模型**：
  - 一个员工 = 一个长期 Agent，不引入临时子代理委派；
  - 员工之间、部门之间通过持久化消息总线交流，不直接传递权限；
  - 总智能体、部门总管、员工的权限按既有分级授权模型管理；
  - 消息不自动获得权限，接收方仍受自身权限和审批约束。
- **存储**：
  - 公司运行时 Skill 以文档特例节点存放在独立技能画布 `agent-company/company_skills.graphite`，节点元数据包含 `skill_id`、描述、来源、校验和、启用状态与时间戳；
  - `references/`、`scripts/`、`assets/` 等资源按需作为文档资源资产保存（后续阶段）；
  - 不写入员工节点；员工档案只保存技能编号引用，`company_skill_documents` 只做编号到节点 ID 的索引；
  - 市场索引缓存与来源配置不保存在技能节点正文中。

### 实施约束 [设计中]

- Skill 描述必须控制长度，避免常驻上下文膨胀；
- 带副作用的 Skill 必须支持显式触发或工具审批；
- 同一 Skill 名称的作用域优先级、禁用和版本替换规则必须在实现前明确；
- Skill 的新增/修改/删除不能改变既有权限边界；
- 运行时 Skill 接入前需补测试：发现、按需加载、引用权限、脚本调用权限、消息与 Skill 隔离。

## 8. 参考资料

- <https://code.claude.com/docs/en/skills>
- <https://code.claude.com/docs/en/features-overview>
- <https://code.claude.com/docs/en/best-practices>
- <https://code.claude.com/docs/en/agents>
- <https://code.claude.com/docs/en/sub-agents>
- <https://code.claude.com/docs/en/cross-session-messaging>
- <https://platform.claude.com/docs/en/agents-and-tools/agent-skills/overview>
- <https://agentskills.io/specification>
- <https://claude.com/resources/articles/building-agents-with-skills-equipping-agents-for-specialized-work>
