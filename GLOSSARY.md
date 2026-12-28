# [DOC-003] Graphite 产品术语表

本表说明 Graphite 的画布、Agent 和工具系统及相关业务术语。

## Language

**Graphite**

不依赖具体业务的通用底座，提供可独立使用或按需组合的画布、Agent 和工具系统。

**业务应用**

基于 Graphite 构建、面向特定业务的产品。应用自行定义业务规则，例如员工管理应用规定谁可以修改员工档案。

**画布**

用于放置和组织节点的工作空间。

**画布文件格式**

现行 .graphite 文件使用二进制容器版本 5 和文档快照版本 4，合称 5/4。两者必须同时匹配。旧版、未来版本、版本错配或不完整的文件均拒绝加载和覆盖。节点内容版本由应用单独定义。

**一次性迁移**

操作者在日常应用之外明确启动的数据转换。先保留原件并验证备份可恢复，再向独立目标写入新格式，逐项核对内容、引用、数量及失败清单。打开、导入、恢复和保存都不触发迁移。

**节点**

画布上承载内容的对象。

**节点类型**

按可复用的绘制和交互行为划分的一类节点。画布按 `kind` 查找实现。不同员工可以使用同一种员工卡片，工号、颜色和状态的变化都不需要新增类型。

**节点内容**

节点携带的数据。应用可以只保存正文、只保存外部引用，或把两者放在一起。例如一张卡片可以保存本地批注和员工工号。复制后两张卡片可分别修改批注，工号仍指向同一人。

**内容版本**

应用为节点内容选定的编码版本。画布保留版本和原始字节。应用遇到无法解释的内容时只读展示。并发写入另由节点的变更版本检查。

**节点标签**

挂载在统一节点上的通用名称、说明和附加属性，用于标记节点的可搜索特征。业务含义由应用解释。

**员工总览**

公司工作台唯一的数据工程，保存组织元数据、员工节点和素材资产，位于配置目录下的 `agent-company/overview`。

**节点内部交互**

用户对节点内的内容或控件进行的操作，例如编辑便签正文或拖动滑块。

**操作历史**

按执行顺序记录可撤销操作的序列，供用户撤销和重做。

**撤销单位**

一次撤销所涉及的单个操作或一组相关操作。

**Agent**

能结合上下文理解任务并执行操作的智能助手。

**总智能体**

公司中统筹全局的智能体，通常作为用户的主要对话对象，并向部门领导或员工派发任务。

**部门领导**

负责一个部门的智能体节点，本身也是智能体节点的一种职责。

**智能体节点**

画布上代表一个智能体（包括员工智能体）的节点，承载其身份、技能引用、记忆和运行状态。

**协作通道**

两个智能体节点之间表示交流关系的连线，可由用户建立或由智能体建立。

**对话面板**

点击智能体节点放大后出现的对话界面，包含结果区域、输入框和员工档案。

**消息流光**

智能体之间真实消息或任务事件发生时，沿协作通道播放的临时视觉动画。

**全局 Skill / 专属 Skill**

全局 Skill 是所有智能体可用的通用能力；专属 Skill 是绑定给某个智能体作为侧重的技能引用。

**任务工作区（Task Worktree）**

公司工作台为单个开发任务从仓库基线创建的独立 Git 分支与工作目录，改动经审核后由用户决定合并或丢弃。

**MCP 客户端（`McpClient` / `McpToolBridge`）**

Agent 核心连接外部 Model Context Protocol 服务器的 stdio 客户端：从 JSON 配置启动服务，完成初始化与工具发现，把远程工具以 `mcp.<server>.<raw>` 本地名（模型侧 `mcp__<server>__<raw>`）合并进工具调度，默认 Network 风险需审批；当前仅 stdio。公司工作台在应用启动时读取 `<配置目录>/mcp.json`，员工对话与后台 worker 共用同一个 `McpToolBridge`；公司侧以能力 `company.mcp.use`（默认 L3）门控 MCP 工具可见性，调用支持取消并在 server 退出后按需自动重连，每次调用写 `mcp.tool.call` 审计。

**插件独立工具（`PluginToolDescriptor` / `PluginToolDispatcher`）**

不绑定画布节点的插件 Agent 工具，由 `plugin.toml` 的 `[[tools]]` 声明、WASM `tool_call` 导出执行，稳定 ID 为 `plugin.<plugin-id>.<name>`。公司侧由能力 `company.plugin.use` 门控并写 `plugin.tool.call` 审计；`capabilities.network` 控制宿主 `env.web_search` 网络搜索导入。内置网络搜索插件位于 `plugins/web-search/`，提供 `plugin.web-search.search` 工具。

**开发者后端（Developer Backend）**

供 Graphite 调用、在指定工作区执行编码任务并返回进度与结果的外部程序（当前为 Pi，后续可替换为原生工具或其他后端）。

**语音输入**

将麦克风语音转写为文字并插入输入框的通用功能，支持本地识别和云端 API 两种方式。平台后端：Linux 本地使用 `pw-record`（或共享 cpal `Microphone`）加 `libsherpa-onnx-c-api.so` 流式识别器边说边输出部分文字（实时更新输入框，停止时输出最终文本；缺少共享库时回退停止后 CLI 转写），不经过 `vinput-daemon`/Fcitx 以避免重复提交；macOS 使用系统 `SFSpeechRecognizer`（离线），Windows 使用 `Windows.Media.SpeechRecognition`；云端模式三端统一用平台麦克风采集后上传 OpenAI 兼容转写接口。

**子 Agent**

由另一个 Agent 创建和管理、协作完成任务的 Agent。

**会话上下文**

Agent 在当前会话中理解和继续任务所用的信息。

**员工消息总线**

公司员工之间持久化的 1:1 与部门广播消息通道：`agent_company.db` 的 `company_messages` 与 `company_message_deliveries` 保存线程、投递状态、失败原因与嵌套深度，`company.message.send/query/retry/broadcast` 是工具入口，应用后台 `company-message-worker` 按 FIFO 异步投递；delivery 的 `read_at` 驱动员工卡片与对话「消息」按钮的未读角标（打开对话/消息面板即标为已读）；消息内容是不可信数据，不授予权限，接收方仍使用自己的权限运行，跨部门需显式能力 `company.message.cross_department`。

**上下文用量（`ContextSnapshot`）**；上下文圆环按 `min(模型窗口, 系统提示 + 工具定义 + 本地消息预算)` 的有效上限计算，明细同时显示提供方模型窗口占比与本地裁剪预算，状态栏累计 token 为会话累计请求用量。。自适应上下文策略（DOC-084）通过 `ContextPolicy`/`ContextSpec` 结合模型窗口与 `max_output_tokens`、软上限、阈值比例、reserve/headroom 与保留最近 token 数计算压缩触发点；达到阈值时生成 `SessionEvent::Compaction` checkpoint 摘要并保留最近原文。

由最近一条提供方 `SessionEvent::Usage` 的 prompt token 锚点叠加其后会话事件的启发式增量得到的近似窗口占用，包含系统提示词/工具定义/对话消息构成与本地裁剪预算字符用量；模型窗口自动读取配置模型的 `/models` 元数据（未声明时回退 128000），仅用于展示，不参与上下文压缩决策。

**项目节点（`ProjectNode`）**

公司总览画布上代表真实项目目录的节点，编号 `PRJ-xxxx`，保存项目名称、绝对根路径、默认分支（Git 仓库自动识别）、说明与归档状态；不再区分项目类型，目录是否为 Git 仓库由 `.git` 自动判断。员工/任务/Agent 工具通过项目节点解析真实项目路径，避免在提示词中硬编码路径。

**展示编号（`display_number`）**

员工档案中面向用户显示的工号（`GH-xxxx`），可与内部不可变身份 `employee_id` 不同：已辞退员工的展示编号可回收给新员工，权限、任务、会话和审计仍使用内部 `employee_id`。

**知识条目元数据（KnowledgeMetadata）**
`pg-agent-core::Knowledge` 中知识条目的结构化信息：标题、标签、来源、创建/更新时间与领域属性（如记忆的项目/模块/证据），默认空元数据不参与序列化。用于检索排序、展示与应用侧结构化存取。

**长期记忆**

Agent 可跨会话保留并在后续任务中使用的信息。

**Skill**

Agent 可重复使用的做事方法，例如整理一份周报的步骤。以 `SKILL.md` 与可选资源文件组织，启动时只加载元数据，需要时再加载正文；见 [DOC-078](docs/24-AGENT_SKILLS.md)。

**工具系统**

统一管理工具注册、发现、权限检查和调用分发的系统。

**工具运行时（`pg-tool-runtime`）**

唯一的通用工具注册与执行管线：负责能力门槛、scope/restriction、条件激活、审批、around/timeout、输出校验和结果事件；不依赖画布或具体业务。

**画布工具包（`pg-agent-canvas-host`）**

保留 `CanvasPort`/`CanvasContext` 与画布工具实现的宿主包；通过 `CanvasToolkit` 把画布工具、插件工具和 `move_node` 注册进统一工具运行时，不再是第二套注册表。

**公司工具注册表（`CompanyToolRegistry`）**

公司应用基于统一运行时构建的工具注册表，按 `boss`/`department_head`/`employee`/`workspace_agent` profile 与实时能力集合提供工具视图；不包含子代理工具。

**权限访问（`PermissionAccess`）**

工具运行时使用的调用身份与有效能力集合；由 `CompanyPermissions` 计算并可实时作为 capability gate。

**破坏性工具风险（`ToolRisk::Destructive`）**

会永久删除、不可逆或大范围改变状态的公司操作（如记忆取代/停用/删除/归档/清理）；在 `Trust` 权限模式下仍需用户审批确认。

**能力 ID（`ToolCapability`）**

模块.动作形式的最小权限单位，例如 `company.permission.grant_department`、`developer.shell`；工具通过声明 capability 由运行时统一过滤。

**工具**

可由不同调用者按各自权限复用的操作，例如查询员工档案。


**任务 Pull Request 关联（`TaskPullRequest`）**

公司任务 JSON 中保存的 GitHub Pull Request 快照：目标仓库 `owner/repo`、编号、URL、状态（open/merged/closed）、head/base 分支与 SHA、提交数、检查统计、审阅结论、合并提交与同步时间。任务分支为 `company/task-<任务 UUID 前 8 位>`；fork 项目以 `upstream` 为目标仓库、`origin` 为推送来源。PR 合并自动完成非终态任务，任务接受会合并打开的 PR，取消任务会关闭打开的 PR。

**GitHub CLI 后端（`pg-github`）**

通过本机 `gh` CLI（复用 `gh auth login` 登录态）访问 GitHub 的独立 crate：解析仓库与 PR 引用、读取 PR JSON 快照、创建/合并/评审/评论/关闭 PR、fork 与克隆仓库；不读取或保存 token。`company.task.pull_request`（能力 `company.task.github`，L2/L3 默认拥有）与 `company.project.clone`（能力 `company.project.manage`）是通过它接入任务系统与项目节点的工具入口。


**任务员工匹配（`company.task.match`）**

基于任务标题/项目说明与员工档案的技能、方向、标签、部门一致性打分的只读员工推荐；使用当前未结束任务数做轻量负载排序，返回分数与理由，不自动写入任务分配。前端任务详情展示前 3 名推荐负责人供一键改派。


**部门节点（`DepartmentNode`）**

公司画布上代表部门的节点，内容包含部门 ID、名称、上级部门、总管员工与岗位列表；使用 Graphite 分组节点能力，员工节点作为其子节点；取代原先嵌在 `CompanyMeta` 里的部门数组。

**任务画布（Task Canvas）**

独立画布 `agent-company/company_tasks.graphite`，每个任务以标准节点保存完整任务聚合数据；任务节点 content 是任务唯一事实来源，通过 `TaskLedger` / `CanvasTaskRepository` 读写。

**项目画布（Project Canvas）**

每个公司项目独立的画布 `agent-company/projects/<PRJ-xxxx>/project.graphite`，保存 `ProjectNode` 作为项目唯一事实来源；公司画布不再复制项目节点。
