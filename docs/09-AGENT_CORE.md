# [DOC-041] Agent Core 设计

> [已实现] 核心 API、统一工具运行时（`pg-tool-runtime`）、画布工具包、原生插件工具自动注册、多 Provider / 多协议（OpenAI Chat Completions、OpenAI Responses、Anthropic Messages、Google Gemini）、Magpie 集成插件、取消与任务状态、上下文压缩、可选工作流联动、pg-app 联网面板、公司分层权限工具接入、外部 Agent 后端（ACP / Claude Code / Codex）。[设计中] Agent 模块可选，运行时 Skill / MCP 接入。
> 参考：官方 `deepseek-harness` 的核心分层  
> 相关文档：[02-ARCHITECTURE.md](02-ARCHITECTURE.md)、[08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)、[01-PLATFORM_DESIGN.md](01-PLATFORM_DESIGN.md)

> **使用入口** 打开画布，点击顶栏右侧的 **Agent**。先在「设置 → AI」选择服务商和 API 协议，或使用 Magpie 的 Graphite Agent 插件写入模型配置。输入消息后回车或点击「发送」，核对工具名和参数，再选择「允许本次调用」或「拒绝」。新节点位于视口中心，可通过画布撤销。面板也接受完整工具调用和 `workflow.*` 工作流工具。详见第 4、8 节。

## 当前接入方式 [已实现]

[`pg-app`](../apps/graphite-editor/Cargo.toml) 当前必须依赖 `pg-agent-core`。[`Plugin::agent_tools`](../crates/pg-model/src/plugin.rs) 默认从每个声明的节点操作派生一个 Agent 工具。

[`ToolContext`](../apps/graphite-editor/src/workspace/agent/tool.rs) 由 `pg-app` 宿主适配器持有并依赖 `CanvasPort`；[`AgentLoop`](../crates/pg-agent-core/src/loop_engine.rs) 构建请求时将 `ToolDispatcher` 提供的工具描述交给模型。

## 目标设计 [设计中]

[目标架构](18-TARGET_ARCHITECTURE.md) 允许 Agent 脱离画布独立运行，系统组合见 [DOC-043](adr/0007-independent-modules.md)。[DOC-029](adr/0005-optional-agent.md) 约定 Agent 提供长期记忆与 Skill 的机制和接口，应用决定记忆归属、范围与策略，并管理 Skill。

Agent、子 Agent 和 Skill 只能通过 [DOC-042](adr/0006-application-tools.md) 规定的统一入口调用获准的工具。

## 1. 历史与现状 [已废弃]
旧 `crates/pg-agent-core` 曾实现以下能力，并在 `ebd8e28` 提交中整体删除：

- append-only session log（`Session` / `SessionEvent` / `SessionSeq`）
- turn / step agent loop（`AgentLoop` / `ModelAdapter` / `MockModelAdapter`）
- tool registry（`Tool` / `ToolRegistry` / `ToolSpec`）
- DeepSeek Chat Completions 适配与 SSE 流解析（`DeepSeekAdapter`）
- 权限策略与审批（`PermissionPolicy` / `ApprovalResolver` / `ToolRisk`）
- JSONL 会话持久化（`SessionStore`）
- 本地子 Agent（`LocalSubAgentSpawner`）
- `pg-app` 侧 `agent_panel.rs` 对话面板与后台线程请求

删除原因：重构后的文档内核（`pg-model::CommandEngine`、ABAC、事务）提供了更深层的集成点，旧实现基于已被移除的 `pg-runtime` / `Graph` API，无法直接复用。

旧代码可从 git 历史恢复参考实现：

```bash
git show 10878ff:crates/pg-agent-core/src/lib.rs
```

## 2. 运行路径 [已实现]

编辑器通过宿主分发器接入画布工具。Agent 发起的画布写入同样经过命令引擎。

```text
用户输入
  ↓
AgentLoop（turn / step）
  ↓
ModelAdapter（DeepSeek / OpenAI-compatible / Ollama / Mock）
  ↓
ToolCall → ToolDispatcher（HostTools）→ ToolRegistry
  ↓
画布写工具构造 ResolvedCommand / Transaction
  ↓
CanvasPort（嵌入式 CommandEngine 或 GUI 主线程，先校验插件再经 ABAC 提交）
  ↓
Document 记录事件和逆操作
  ├─ 事件通知 UI 刷新
  └─ 历史归属匹配本地 actor 时，事务进入文档本地历史
       └─ 撤销需要可执行的逆操作。InverseOp::Custom 由宿主接入并执行
```

与旧设计的关键差异：

| 旧设计 | 新设计 |
| --- | --- |
| Agent 直接改 `Graph` | Agent 通过 `CanvasPort` 提交事务或请求宿主撤销 |
| 独立 `PermissionPolicy` | 复用 `pg-model` ABAC：`PrincipalKind::Agent` + `Policy` |
| 独立事件模型 | 复用 `Event` / `InverseOp`。只有进入文档本地历史且支持逆操作的事务才能撤销。自定义业务逆操作须由宿主接入并执行。 |
| 空工具集 | 工具直接映射到 `ResolvedCommand` |
| 会话 JSONL 自定义格式 | 面板通过 SessionStore 在本机分画布保存 JSONL |

## 3. Crate 结构 [已实现]

```text
crates/pg-agent-core/
├── src/
│   ├── lib.rs
│   ├── session.rs        # append-only 会话日志
│   ├── loop_engine.rs    # turn / step 主循环与 ModelAdapter 端口
│   ├── context.rs        # 上下文预算与确定性摘要
│   ├── token_meter.rs    # 上下文占用快照、启发式估算与 token 构成
│   ├── model_info.rs     # 从服务商 /models 元数据解析模型上下文窗口
│   ├── mcp.rs            # MCP stdio 客户端、工具发现/调用与 ToolDispatcher 桥接
│   ├── deepseek.rs       # DeepSeek Chat Completions + SSE
│   ├── openai_compatible.rs # OpenAI-compatible / Ollama Chat Completions + SSE
│   ├── provider.rs       # provider 名到 ModelAdapter 的映射

│   ├── cancel.rs         # CancellationToken
│   ├── tool.rs           # ToolDispatcher、ToolSpec 分发契约
│   ├── permission.rs     # ABAC 之上的审批 UI 决策
│   ├── streaming.rs      # 流式事件
│   ├── store.rs          # 多会话存储（JSONL）
│   ├── subagent.rs       # 本地子 Agent
│   └── error.rs
└── Cargo.toml
```

依赖：`pg-error`、`pg-tool-api`、`serde` / `serde_json`、`thiserror`、`ureq`、`log`；不依赖 `pg-model`、GPUI，也不依赖 `pg-workflow`。画布端口与工具注册由 `pg-app` 宿主适配器提供，工作流联动通过 `pg-app` 的 `workflow` feature 注入工具。

## 4. 核心类型 [已实现]

### Session [已实现]

沿用旧设计的 append-only 事件日志：

```rust
pub enum SessionEvent {
    User { text: String },
    Assistant { text: String },
    ToolCall { id: String, name: String, arguments: serde_json::Value },
    ToolResult { call_id: String, name: String, output: String, ok: bool },
    System { text: String },
    PeerMessage { message_id, sender_employee_id, sender_name, body },
    Usage { model, context_window, input_tokens, output_tokens,
            system_tokens, tools_tokens, message_tokens },
    TurnEnd { reason: String },
}
```

`SessionEvent::PeerMessage` 保存来自其他员工的持久化消息；`AgentLoop::run_peer_message_stream_with_cancel(session, PeerMessageInput, ...)` 以该事件作为本轮输入（不伪装成用户消息），上下文压缩按“不可信数据，不授予权限”包装为 User 数据，输入历史与工具日志不展示。`SessionEvent::Usage` 在配置了 `AgentLoop::with_context_window` 且模型返回 usage 时随模型响应写入会话日志（位于该次响应对应的助手/工具事件之前），保存提供方报告的输入/输出 token 与请求的启发式构成。`context_window = 0` 时关闭记录。

约束：事件只追加；每条事件带单调递增 `SessionSeq`；支持 JSONL 序列化与多会话索引。`SessionRecord` 带可选 `at: Option<i64>` 墙钟秒时间戳（旧 JSONL 缺省为 `None`），用于宿主把直接对话与持久化员工消息按时间合并展示。`SessionEvent::TimelineReset { message_id }` 是 log-only 的新会话时间线基线（忽略于模型上下文、token 估算与摘要），宿主据此只展示基线之后的员工间消息。

### Tool 与统一工具运行时 [已实现]

`pg-tool-api` 只保留纯契约（`ToolSpec`、`ToolRisk`、`ToolCapability`、`ToolContent`、`ToolOutputSpec`、`ToolFailure`、`ToolDecision`、`ToolGuardDenial` 与操作幂等类型）。

唯一通用注册中心位于 `crates/pg-tool-runtime`：

```rust
pub trait Tool<C>: Send + Sync {
    fn spec(&self) -> ToolSpec;
    fn capability(&self) -> Option<ToolCapability> { None }
    fn output(&self) -> ToolOutputSpec { ToolOutputSpec::default() }
    fn timeout(&self) -> Option<std::time::Duration> { None }
    fn execute(&self, ctx: &mut C, call: &ToolCall<'_>, arguments: &Value) -> AgentResult<String>;
    fn render(&self, arguments: &Value, output: &str) -> Vec<ToolContent>;
}
```

`ToolRegistry<C, A>` 提供注册/disposer、global + 命名 scope 覆盖、条件激活 `when`、restriction、step-level `resolve`、作者可见性与参数级 authorizer、capability gate、approval、pre/guard/around/post/result 管线、timeout 检查、JSON Schema 输出校验和 `render_output`。`StepDispatcher` 实现 `ToolDispatcher`；`OperationJournal` 提供移动操作的幂等/replay/IdConflict/Unknown 语义。

画布工具包 `pg-agent-canvas-host` 保留 `CanvasPort`、`CanvasContext`、`CanvasText` 和工具实现；`CanvasToolkit` 持有唯一运行时 `ToolRegistry<CanvasContext, Caller>`，`HostTools` 只是把 `CanvasContext` 适配成 `ToolDispatcher` 的薄层。画布工具、插件工具、`canvas.move_node`、工作流与开发者工具都通过同一管线执行；三端不再各自维护 authorizer match 或第二套注册表。公司应用另有基于同一运行时的 `CompanyToolRegistry`，按 profile 和 `PermissionAccess` 过滤（见 DOC-081）；其中已注册 `company.permission`、`company.member.query/recruit/update/dismiss`、`company.task.query/create/assign/update/review/cancel`、`company.document.query/create/update/delete`、`company.project.*`、`company.memory.*` 与 `company.message.send/query/retry/broadcast`，成员、任务与文档分别复用员工目录、SQLite 任务账本和公司文档画布/`DocumentWorkbenchService`。

`AgentStreamEvent::ToolResult { name, ok, output }` 把工具成功/失败/拒绝作为结构化生命周期事件送到面板与对话 UI；失败不会中断回合，模型可基于结果继续。

### ModelAdapter [已实现]

```rust
pub trait ModelAdapter: Send + Sync {
    fn name(&self) -> &str;
    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse>;
    fn complete_stream(
        &self,
        request: &ModelRequest,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<ModelResponse>;
}
```

提供 `MockModelAdapter`、`DeepSeekAdapter`、`OpenAiCompatibleAdapter`、`OpenAiResponsesAdapter`、`AnthropicMessagesAdapter` 与 `GoogleGenerativeAiAdapter`。`ModelProviderConfig` 按 `api` 协议字段选择 adapter：

| api 协议 | adapter | 说明 |
| --- | --- | --- |
| `openai-completions` | `DeepSeekAdapter`（`provider=deepseek`）或 `OpenAiCompatibleAdapter` | DeepSeek、OpenAI 兼容网关及多数国产厂商的 Chat Completions 接口 |
| `openai-responses` | `OpenAiResponsesAdapter` | OpenAI Responses API 及兼容网关 |
| `anthropic-messages` | `AnthropicMessagesAdapter` | Anthropic Messages API |
| `google-generative-ai` | `GoogleGenerativeAiAdapter` | Google Gemini generateContent API |

`ModelProviderConfig.reasoning_effort`（`ai.reasoning_effort`，空字符串表示跟随端点默认）按协议映射到请求：OpenAI Chat Completions 与 OpenAI 兼容网关发送 `reasoning_effort`；DeepSeek 端点发送 `thinking: {type: enabled}` + `reasoning_effort`；OpenAI Responses 发送 `reasoning.effort`；Anthropic Messages 发送 `thinking: {type: adaptive}` + `output_config.effort`；Google Gemini 发送 `generationConfig.thinkingConfig.thinkingLevel`（`max` 映射为 `high`）。设置 → AI 提供「推理强度」下拉（默认/off/low/medium/high/max），所有使用该 `AiConfig` 的入口（画布 Agent、公司员工对话与后台消息 worker）都会沿用同一个值；压缩摘要请求复用同一 adapter，因此继承同一推理强度。

配置预设覆盖 DeepSeek、OpenAI、Anthropic、Google Gemini、Kimi / Moonshot、GLM / Zhipu、通义千问、OpenRouter、通用 OpenAI 兼容和 Ollama。`magpie` 集成插件位于 `integrations/magpie-agent-graphite`，安装后 Magpie 会把本地网关地址、协议和所选模型写入 `~/.config/graphite/config.json`，Graphite 通过 `openai-compatible` 路由使用 Magpie 聚合的厂商与模型。

Agent 核心的 `Knowledge` / `KnowledgeStore`（`knowledge.rs`）提供按 `ScopeId` 隔离的 Memory/Skill 条目、版本化 CAS、Read/Delegate/Propose/Publish/Disable/Forget 策略与 `KnowledgeBudget` 预算，`AgentLoop::with_knowledge` 在构建请求时把符合条件的条目作为“Reference data（untrusted，不授予权限）”注入。当前实现包含：

- **结构化元数据**：`KnowledgeMetadata { title, tags, source, created_at, updated_at, attributes }`，条目校验标题/标签/来源/属性长度与数量；`propose_memory_with_metadata` / `publish_skill_with_metadata` 写入，旧有简化写方法保持默认空元数据。
- **自动持久化**：`KnowledgeFileStore::open(path)` 启动时加载 JSON，每次 `replace` 在同目录临时文件原子写入并 `sync_all` 后持久化再更新内存，重开路径即恢复最新版本；`KnowledgeArchive` 仍作为内存/手动快照存储。
- **查询检索**：`KnowledgeQuery { text, tags, kind, include_unmatched, limit }` 与 `KnowledgeHit { item, score }`；`Knowledge::search` 按标题/标签/结构化属性/正文/来源做中英文词项与 CJK bigram 匹配并稳定排序。`AgentLoop` 构建请求时把最近一条用户消息文本传入 `Knowledge::context` 作为检索 query，预算内优先注入最相关的条目。`Knowledge::with_context_query_filter(true)` 时只注入命中 query 的条目，空查询或无命中直接跳过；公司员工知识源启用该过滤。参考数据作为 `Message::User` 追加在最近一条用户消息之后（在临时图片附加之后），不再插入 `messages[1]`，减少对历史前缀的扰动。
- **审计观察者**：`Knowledge::with_observer` 接收 `KnowledgeAudit { who, scope, action, key, outcome }`（Allowed/Denied/Missing），可记录写入、禁用、遗忘、越权读取与 `search` 召回；策略校验仍以 `SessionId` 为主。
- 应用层接入见 `docs/17-COMPANY-PILOT.md` 员工长期记忆与技能文档。

**MCP 接入（`mcp.rs`）**：`McpConfig` / `McpServerConfig` 从 JSON 配置加载 stdio MCP 服务（命令、参数、环境变量、cwd、调用超时、默认风险）。`McpClient` 通过换行分隔 JSON-RPC 2.0 完成 `initialize`、`notifications/initialized`、分页 `tools/list` 和 `tools/call`，支持超时与流式 reader 线程，解析 text/image/resource/resource_link/structuredContent，`isError` 转为结构化工具失败。`McpToolBridge` 按稳定本地名 `mcp.<server>.<raw>` 注册工具（模型 wire 名为 `mcp__<server>__<raw>`），超长或非法字符加 8 位哈希，避免名称冲突；默认 `ToolRisk::Network` 需审批，可用 `risk` 覆盖。`McpToolDispatcher<D>` 包装宿主 dispatcher，将 MCP 工具与原生工具合并暴露，并把调用路由到对应服务器。当前仅 stdio 传输，暂不支持 Streamable HTTP、resources/prompts 与自动重连。

**模型上下文窗口（`resolve_model_context_window`）**：`model_info.rs` 按协议构造 `/models` 列表请求（OpenAI 兼容/DeepSeek、OpenAI Responses、Anthropic、Google），解析配置模型对应条目的 `context_window` / `context_length` / `max_input_tokens` / `inputTokenLimit` 等容量字段；未声明或请求失败由调用方回退 `DEFAULT_CONTEXT_WINDOW`（128000）。`ai.context_window` 手动配置项已删除，不再读取或保存（不保留旧配置兼容层）。

**上下文用量（`context_snapshot`）**：`token_meter.rs` 从最近一条 `SessionEvent::Usage` 读取提供方 prompt token 作为锚点，把其后追加的消息、工具调用/结果按固定启发式（4 字符 ≈ 1 token + 结构/角色开销，图片按固定估算）折算为增量，得到下一次请求的预计占用（`projected_tokens`），并按 `system_tokens / tools_tokens / message_tokens` 拆分构成；同时通过 `compress_session` 计算当前本地裁剪预算已用字符数。该快照仅用于界面参考，不参与 `compress_session` 或压缩决策；无 usage 样本时不返回。OpenAI 兼容与 DeepSeek 流式请求自动附加 `stream_options.include_usage = true` 以获取 usage 尾块。

**统一 Slash 命令与技能上下文事件**：纯逻辑框架位于 `crates/pg-slash`（解析消息开头 `/命令名 参数`、命令目录 provider 合并与内置优先冲突处理、`SlashMenuState` 过滤/选择状态机）；公司员工对话通过 `company_workbench/slash_commands.rs` 注册 `/<skill-id>` Prompt 命令，调用时读取完整技能 Markdown 并生成 `SkillPromptCommand` 快照。会话日志新增 `SessionEvent::CommandContext { command, target, title, locator, checksum, contents }`，`context.rs` 将其投影为 role=user 的 `<skill>` 参考数据消息（非 system、不授予权限），token 计量与压缩摘要保留命令标识；`AgentLoop::run_ready_turn_stream_with_cancel` 允许宿主先写入用户消息与命令上下文再运行回合；不会跨轮自动重读/重注入技能，正文按普通历史消息参与压缩；提示词明确旧技能不自动持续生效。

`SessionEvent::UserWithImages { text, images }` 可在会话中持久化用户图片；`AgentLoop::with_input_images` 将其写入用户事件，`with_turn_images` 仍只把调用方显式提供的临时图片合并到最新用户请求。`Message::UserWithImages { text, images }` 携带本轮图片附件（`ModelImage { mime, data(base64) }`），`AgentLoop::with_turn_images` 将其附加到最近一条用户消息；OpenAI-compatible / DeepSeek、OpenAI Responses、Anthropic Messages、Google Gemini 适配器分别映射为对应图片内容块。`with_input_images` 的图片会写入会话日志，`with_turn_images` 的临时图片不写入会话日志。所有联网 adapter 的 SSE 流都检查 `CancellationToken`，取消后返回 `AgentError::Cancelled`。OpenAI 兼容与 DeepSeek 流式响应中的 `reasoning_content` / `reasoning` 通过 `ModelStreamEvent::ReasoningDelta` 转发为 `AgentStreamEvent::ReasoningDelta`，不并入最终回复正文。

### 外部 Agent 后端（AgentBackend）[已实现]

`crates/pg-agent-core/src/backend.rs` 为公司员工提供“内置 AgentLoop 或外部 Agent”边界（详见 [DOC-106](50-AGENT-BACKEND-TODO.md)）：

| 后端 | 标识 | 驱动方式 |
| --- | --- | --- |
| 内置 AgentLoop | `builtin`（默认） | 现有 HTTP `ModelAdapter` + `AgentLoop` + 公司工具 |
| Claude Code | `claude-code` | `claude -p --output-format stream-json --verbose`，stdin 输入 prompt，`--resume` 续接 |
| Codex | `codex` | `codex exec --json --skip-git-repo-check -c sandbox_mode=... -`，`resume <id>` 续接 |
| ACP Agent | `acp` | stdio JSON-RPC：`initialize` / `session/new`（或 `session/load`）/ `session/prompt` / `session/update` / `session/request_permission` / `session/cancel` |

- 边界类型：`AgentBackendKind`、`AgentBackendSettings`、`BackendTurnRequest`、`BackendEvent`、`AgentBackend` trait、`run_external_turn`；宿主注入 `CommandWrapper` 与 `ApprovalResolver`。
- 外部事件归一化后写入既有 `SessionEvent::{Assistant, ToolCall, ToolResult, Usage, TurnEnd}`；外部会话 id 保存在 log-only 的 `SessionEvent::AgentBackendSession { backend, session_id }`，上下文投影、token 计量与压缩忽略该事件。
- 公司宿主（`employee_backend.rs`、`employee/chat/backend.rs`、`peer.rs`）负责工作目录（`ai.agent_workdir` → 首个 active 项目 → 配置目录）、OS 沙箱包装、审批桥（对话 `ChatApproval` / 后台 `BackgroundApproval`）、`company_permission_audit` 审计与任务/自动回合预算；不读取 API Key、不经 `ModelAdapter`。
- 外部 Agent 通过 `BackendMcpServer` 接收宿主提供的 stdio MCP server：公司应用以 `graphite-company company-mcp --config-root ... --employee ... --session ... --permission-mode ...` 启动无窗口 MCP 桥，把 `company.*` / `developer.*` 工具经 `CompanyRuntime` 暴露给 Claude Code（`--mcp-config` + `--allowedTools mcp__graphite`，带审批端点时再加 `--permission-prompt-tool mcp__graphite__approve_permission`）、Codex（`codex app-server` + `-c mcp_servers.graphite.*`）与 ACP（`session/new` / `session/load` 的 `mcpServers`）；MCP 桥按员工能力/权限/命令策略/沙箱做风险决策并写 `agent.backend.tool` 审计；需要人工/自动审批的调用经本机 `127.0.0.1` 临时审批 broker 回到宿主 `ApprovalResolver`（对话弹审批条，后台走自动策略，无通道/拒绝返回工具错误）；MCP 子进程内工具产生的会话事件（如 `SessionEvent::SandboxMode`）经每回合唯一 spool JSONL 回写父会话后再持久化。
- Claude Code 原生权限请求经 MCP `approve_permission` 工具映射走审批 broker；Codex app-server 的 command/fileChange/permissions 审批请求按权限模式与 `ApprovalResolver` 返回 accept/decline/cancel。
- 外部回合支持图片、运行中插话（Claude stream-json 追加消息 / Codex `turn/steer`；ACP 留待下一 prompt）、结构化表单/问答与 URL 引导；后台回合通过 `BackgroundInteraction` 使用 schema 默认值并在必填缺失时显式报错，交互失败返回 JSON-RPC `-32000`。
- 公司设置页提供外部 CLI 安装/版本/登录状态/Codex 模型目录与额度快照探测，以及终端登录与更新入口；外部会话与内置历史仍不互通，ACP 无运行中插话原语。

### AgentLoop [已实现]

```rust
pub struct AgentLoop {
    model: Arc<dyn ModelAdapter>,
    tools: Arc<dyn ToolDispatcher>,
    step_limit: Option<usize>, // 默认 None：无内置步数上限（对齐 dsh）
    turn_budget: TurnBudget,   // 默认 TurnBudget::interactive()
    system_prompt: String,
    permission: PermissionPolicy,
    approval: Option<Arc<dyn ApprovalResolver>>,
}
```

流程：写入 Session → 按 `ContextBudget` 压缩为请求消息 → 模型返回文本或 ToolCall → 执行工具并写回 `ToolResult` → 循环直到模型不再发起工具调用、取消或错误 → `TurnEnd`。与 dsh 核心循环一致，普通对话/AI 面板不设内置步数上限；仅协作子代理等有界嵌入场景可通过 `with_step_limit(Some(n))` 显式选择步数上限。`ai.max_steps` 配置项和设置页「最大步数」已删除（旧配置读取时忽略该字段）。

`TurnBudget` 按场景提供分层控制（`loop_engine/budget.rs`）：`interactive()` 为默认，无硬步数/时间/token 上限，只在累计约 10 分钟或 1,000,000 token 时注入模型提醒（按阈值周期重复，一次工具轮次软上限与硬上限均不启用）；`background()` 用于后台同事消息回合，软 50 / 硬 100 轮工具调用、5 分钟提醒 / 10 分钟硬上限、800,000 token 提醒 / 2,000,000 token 硬上限，硬上限以 `TurnEndReason::BudgetExhausted`（步数硬上限为 `MaxSteps`）结束并进入失败上报；`unlimited()` 关闭全部预算。预算统计主模型请求与上下文压缩摘要请求的 input+output token；墙钟时间不包含工具审批等待。`soft_steps` 到达时注入一次收尾提醒；所有提醒以 `SessionEvent::System` 写入会话，不硬停回合。

上下文压缩只投影到 `ModelRequest`，不修改 append-only Session，也不做每轮摘要：未达到压缩阈值时按原文完整渲染事件（长工具结果仍在模型视图做 8192/4096/1024 头尾裁剪，Session 日志保留原文）；真正达到阈值时才由 AgentLoop 写入 `SessionEvent::Compaction` checkpoint，之后投影为带 preamble 的 User 背景 checkpoint + 恢复的 `File read ledger` 系统消息 + `first_kept_seq` 之后的事件原文，不再二次切分摘要；再次压缩会把上一份 checkpoint 摘要合并进摘要请求。对 OpenAI / Azure / Bedrock / Vertex Responses 后端（`api = openai-responses` 且 provider 或 base_url 匹配对应端点），`compact_if_needed` 优先发送末尾带 `{"type":"compaction_trigger"}` 的 Responses 请求，把返回的 `compaction` / `context_compaction` 不透明 item（`encrypted_content`）保存到 `SessionEvent::Compaction.remote`；后续请求在 `input` 中原样回放该 item 与 `first_kept_seq` 之后的尾部事件，同时 `summary` 保存确定性可读摘要供其他 provider 或显示/降级使用。远程压缩失败时自动回退本地摘要，远程压缩请求的 `usage` 计入回合 token 预算。文件账本由 `context/read_ledger.rs` 从持久工具结果重建，记录路径、hash、已读行范围与原因；`developer.file.read` 使用 `offset/limit` 分段流式读取并返回 `file_hash` / `read_ranges` / `already_read`，重复读取仅提示而不硬拦截。重复调用与失败保护只注入提醒，不再强制结束回合：`RepeatGuard` 除连续相同调用（3/5/8 及每 5 次）外，还用最近 16 次调用的滑动窗口识别交替/周期性重复（同一调用出现 4 次即提醒）；`ConsecutiveFailureGuard` 处理连续失败；`RepeatedOutputGuard` 在成功工具连续返回相同输出（3/5/8 及每 5 次）时提醒可能没有实际进展。旧版固定预算 `compress_session` 仅在事件数或字符数超出预算时才折叠较早事件。

### 待发输入（PendingInput）[已实现]

运行中的回合可以在 step 边界继续接收用户消息，不再丢输入。队列句柄由发起该回合的宿主持有，引擎只在边界消费：

```rust
pub struct UserInput { pub text: String, pub images: Vec<ModelImage> }
pub struct InputId(u64);

#[derive(Clone, Default)]
pub struct PendingInput(/* Arc<Mutex<...>> */);
impl PendingInput {
    pub fn push(&self, input: UserInput) -> InputId;
    pub fn cancel(&self, id: InputId) -> bool;      // 仅未送达时可撤回
    pub fn snapshot(&self) -> Vec<(InputId, UserInput)>;
    pub fn take_front(&self) -> Option<(InputId, UserInput)>;
}
```

- 挂载：`AgentLoop::with_pending_input(pending)`。不挂载的回合（A2A peer 回合、子 Agent）没有任何待发语义。
- 注入点一：每步 `compact_if_needed` 之后、`build_request` 之前 `drain`，按序追加 `SessionEvent::User` / `UserWithImages` 并发出 `AgentStreamEvent::InputInjected { id, input }`；先压缩后注入让 steer 文本原样留在上下文里。
- 注入点二：本轮模型不再调用工具、本应收尾时若队列非空，则 `step += 1` 继续本回合，覆盖「最后一次请求期间才到达」的输入。
- 归属：`PendingInput` 由宿主创建并持有，引擎不主动发起新回合；`step_limit` / 取消 / 结束时仍未送达的条目留在队列里，由宿主 `take_front()` 接管。
- 员工聊天（`apps/graphite-company/src/employee/chat/pending.rs`）：运行中回车 = 入队（`ChatEvent::Injected` 到达时才在转录里出现用户气泡）；待发区可删除、可发送；回合正常结束后自动把队首转成下一个回合；取消或失败则把待发消息留在待发区等用户决定；空输入回车发送队首待发。

## 5. 画布工具集 [已实现]

Agent 不直接修改文档，写工具构造事务并通过宿主提交。查询读取快照，撤销请求宿主回放历史：

| 工具 | 映射 |
| --- | --- |
| `canvas.create_node` | `ResolvedCommand::AddNode` |
| `canvas.delete_node` | `ResolvedCommand::RemoveNode` |
| `canvas.move_node` | `ResolvedCommand::SetTransform`（工具实现位于 `pg-app` 宿主适配器） |
| `canvas.edit_text` | `ResolvedCommand::EditText`（CRDT `TextOp`） |
| `canvas.connect_nodes` | 默认 `ResolvedCommand::AddEdge`（普通无端口边，kind 为 `DEFAULT_EDGE_KIND`）；若显式传 `source_port` 或 `target_port`，则走 `ResolvedCommand::ConnectPorts`，缺失的一侧默认 `out` / `in` |
| `canvas.set_attribute` [已实现] | `ResolvedCommand::SetAttribute`（节点/边，值支持 bool/int/string） |
| `canvas.query_graph` | 返回节点和边，节点的 `ports` 为显式声明的端口数组（无端口节点返回 `[]`），边的 `ports` 为两端的端口 ID 或 `null` |
| `canvas.invoke_node_operation` [已实现] | `ResolvedCommand::Custom`（插件定义节点操作，与 UI Inspector 共用注册表） |
| `canvas.undo` [已实现] | 通过 `CanvasPort::undo_last` 回放宿主历史栈的最近事务 |
| `plugin.<plugin_id>.<operation>` [已实现] | 原生插件 `NodeOperationDescriptor` 自动派生的 Agent 工具，经 `ResolvedCommand::Custom` 提交 |
| `workflow.start/status/events/step/run/cancel` [可选] | `pg-app --features workflow` 下注册，经 `WorkflowHost` 启动、观察、推进和取消工作流 |

工具在 `ToolSpec.risk` 中声明风险（`read_only` / `write` / `destructive` / `shell` / `network` / `unknown`）；`destructive` 在公司对话的 `Trust` 模式下也会进入审批，不能被自动执行。宿主按命令执行插件校验，文档按命令和资源属性做 ABAC 检查。`Port` 在 Agent 执行前把 Agent 主体注册到快照；`canvas.move_node` 经 `pg_model::operation::plan_move_node` 再校验节点写权限与预期版本，其他工具仍由命令引擎统一 ABAC。原生插件工具执行器位于 `pg-app` 的宿主适配器，不再属于 Agent 核心。

`preview_connect_nodes_arguments(arguments)` 可纯校验并归一化 `canvas.connect_nodes` 参数：普通模式不输出端口字段；端口模式补齐缺失的 `out` / `in`；非法 source/target、kind 或非字符串端口返回 `AgentError::InvalidArguments`。`ConnectNodesTool::execute` 复用同一归一化结果；预览只生成 JSON，不访问画布、不提交命令。

## 6. 权限模型 [已实现]

1. 面板权限模式来自「设置 → AI」的 `permission_mode`，默认为 `ask`。每次调用都经 `ApprovalResolver` 审批（除非用户显式选择 trust/yolo），包括只读查询和撤销。关闭面板会取消当前任务并断开待处理请求，已经提交的事务保留。
2. 写入使用独立的 `PrincipalKind::Agent`，角色为 `agent`。宿主不调用会追加允许策略的 `register_agent_principal`。默认新文档允许创建和写入，删除仅限 editor。用户批准也无法越过文档策略。
3. `canvas.query_graph` 会返回完整图。面板通过 `CheckedQuery` 逐节点检查 `Action::Read`，任一节点不可读便拒绝整次查询。默认新文档尚未授予读取权限，有节点时查询会返回权限错误。
4. `canvas.undo` 调用 `AppState::undo`，与用户共享历史，可能撤销用户最近的操作。审批时单独提示。它沿用宿主撤销语义，不作为新的 Agent 写事务提交。

## 7. 与 DeepSeek Harness 的对应关系

| DeepSeek Harness | pg-agent-core（重建后） |
| --- | --- |
| `session` | `session.rs` |
| `session-store` | `store.rs`（JSONL） |
| `system-prompt` | `AgentLoop::system_prompt` |
| `tools` | `pg-app` 宿主：`tool.rs` + `canvas_tools.rs` |
| `agent-loop` | `loop_engine.rs` |
| LLM adapter | `ModelAdapter` |
| mock adapter | `MockModelAdapter` |
| 权限 / 审批 | `pg-model` ABAC + `permission.rs` |

参考实现位置：

```text
/home/noke/Documents/deepseek-harness   # 概念参考（源码工作区为空，本体为 dsh 二进制）
```

## 8. 桌面面板 [已实现]

1. 打开画布顶栏的「Agent」。需要先在「设置 → AI」配置模型服务，或通过 Magpie 插件写入模型配置；未配置时发送会提示配置模型。打开面板会自动恢复本画布最近会话。
2. 选择「API 设置」，输入当前 provider 的 API Key，点击「保存并联网」。以后可选择「使用已存密钥联网」。密钥按 provider 隔离存放在系统凭据管理器，DeepSeek 沿用旧 key，OpenAI-compatible 使用独立 key，Ollama 不需要密钥。模型、API 地址、provider、工具审批模式在「设置 → AI」中统一配置（无内置步数上限）。上下文预算使用 `config.json` 的 `ai.context_max_events / context_max_chars / context_keep_recent` 字段（旧配置自动使用默认值）。
3. 联网模式按 provider 构造 adapter：DeepSeek、OpenAI-compatible、Ollama。发送消息时会提交压缩后的上下文、工具参数和结果、视口中心与工具定义，可能产生费用（本地 Ollama 除外）。工具执行前仍须审批，拒绝会将拒绝状态反馈给模型。每次写入成功后更新文档快照和审批版本。
4. 点击「委派子 Agent」后发送一条任务。子 Agent 使用独立上下文和当前模式，沿用相同的工具审批与文档权限。父会话记录任务、工具结果和回复。委派只对下一条消息生效，同一时间执行一个任务，不递归委派。
5. 点击「新会话」开始空白对话，用「更早」和「更新」切换已保存的会话。序号 1 是最近修改的会话。会话以明文 JSONL 存储在配置目录下的 `agent-sessions/<画布 ID>/<provider>`，包括对话和工具返回的数据。删除密钥不会删除历史。重新打开面板后恢复该 provider 最近会话。
6. 任务状态为 `Idle / Running / WaitingApproval / Cancelling`。运行或等待审批时可点击「取消」：设置 `CancellationToken`、拒绝待审批调用，并阻止后续画布写入；若启用 `workflow` feature，还会取消当前工作流运行。切换画布、关闭面板或返回首页也会取消当前任务。HTTP 阻塞读取期间只能在 SSE 行间检查取消，最长受 adapter 超时限制。

运行 `cargo test -p pg-agent-core -p pg-app` 验证。联网协议测试使用本机模拟 SSE 服务，不需要真实密钥。

## 9. 工作流联动 [可选]

启用 `pg-app --features workflow` 后，Agent 可注册 `workflow.start/status/events/step/run/cancel`。`WorkflowHost` 是运行态唯一 owner，持有 `WorkflowSession` 与取消令牌；Agent 工具只通过它读取状态和事件，不接触内部可变引用。工作流事件通过 `AgentStreamEvent::WorkflowEvent` 推送到 UI。

宿主注入执行器包括 `workflow.llm_step`、`workflow.tool` 与 `workflow.subgraph`：分别复用当前 Provider、`ToolRegistry` / 原生插件 Agent 工具和嵌套 `ExecutionPlan`，并沿用审批、事件与取消边界。

## 10. 后续范围

后续可加入文档策略配置 UI、MCP、WASM Agent 工具 ABI、插件能力模型强制执行、会话删除/脱敏、并发任务队列与失败续跑。


## 上下文预算与压缩 [已实现]

- 模型元数据从 provider `/models` 解析 `context_window` 与 `max_output_tokens`（`ModelContextInfo`），`ContextWindowCache` 缓存完整元数据。
- `ContextPolicy` / `ContextSpec` 计算有效窗口、压缩阈值与保留量：
  `effectiveWindow = min(contextWindow, softLimitTokens)`；
  `reserve = max(reserveTokens, maxOutputTokens + headroomTokens)`；
  `threshold = min(effectiveWindow * thresholdPercent / 100, effectiveWindow - reserve)`；
  `retain = min(keepRecentTokens, threshold / 2)`。
- `AgentLoop::with_context_spec` 在每步模型请求前测量上下文（provider usage 锚点 + 尾部估算；压缩后回退投影估算），达到阈值时生成结构化 LLM checkpoint（Goal/Constraints/Progress/Key Decisions/Next Steps/Critical Context），写入 `SessionEvent::Compaction { summary, first_kept_seq, tokens_before }`；再次压缩时把上一份 checkpoint 摘要传入摘要请求并要求合并保留，摘要失败回退确定性结构化摘要（同样保留旧摘要）；工具结果按 8192/4096/1024 头尾裁剪，上下文溢出类错误最多强制压缩重试一次。
- `compress_session_with_spec` 未达阈值时完整保留历史原文；有 checkpoint 时输出带 preamble 的 User 背景消息 `<compacted-summary>` + `first_kept_seq` 后事件原文，不再按 `retain_tokens` 每轮切分或二次摘要。`compress_session` 仅在超出预算时折叠旧事件。`context_snapshot_with_spec` 用同一策略计算圆环百分比与投影字符明细（字符上限按阈值估算）。
