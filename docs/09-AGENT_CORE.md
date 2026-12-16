# [DOC-041] Agent Core 设计

> 状态：[已实现]（核心 API、九个画布工具和 pg-app 离线面板）
> 参考：官方 `deepseek-harness` 的核心分层  
> 相关文档：[02-ARCHITECTURE.md](02-ARCHITECTURE.md)、[08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)、[01-PLATFORM_DESIGN.md](01-PLATFORM_DESIGN.md)

> **使用入口** 打开画布，点击顶栏右侧的 **Agent**。输入 `新建 项目计划` 后回车或点击「发送」，核对工具名和参数，再选择「允许本次调用」或「拒绝」。新节点位于视口中心，可通过画布撤销。面板也接受 `查询`、`撤销` 和完整工具调用，例如 `canvas.create_node {"x":20,"y":30,"text":"草稿"}`。所有指令在本机运行。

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

新 `pg-agent-core` 的原则：**Agent 不是旁路，而是文档内核的一等参与者**。

```text
用户输入
  ↓
AgentLoop（turn / step）
  ↓
ModelAdapter（DeepSeek / Mock）
  ↓
ToolCall → ToolRegistry
  ↓
画布工具：构造 ResolvedCommand / Transaction
  ↓
CanvasPort（嵌入式 CommandEngine 或 GUI 主线程，先校验插件再经 ABAC 提交）
  ↓
EventLog + InverseOp（自动进入撤销历史与同步流）
  ↓
事件通知 UI 刷新
```

与旧设计的关键差异：

| 旧设计 | 新设计 |
| --- | --- |
| Agent 直接改 `Graph` | Agent 通过 `CanvasPort` 提交事务或请求宿主撤销 |
| 独立 `PermissionPolicy` | 复用 `pg-model` ABAC：`PrincipalKind::Agent` + `Policy` |
| 独立事件模型 | 复用 `Event` / `InverseOp`，Agent 操作天然可撤销 |
| 空工具集 | 工具直接映射到 `ResolvedCommand` |
| 会话 JSONL 自定义格式 | Core 提供独立的 SessionStore，面板暂不落盘 |

## 3. Crate 结构 [已实现]

```text
crates/pg-agent-core/
├── src/
│   ├── lib.rs
│   ├── session.rs        # append-only 会话日志
│   ├── loop_engine.rs    # turn / step 主循环与 ModelAdapter 端口
│   ├── deepseek.rs       # DeepSeek Chat Completions + SSE
│   ├── tool.rs           # Tool trait、ToolRegistry、工具 spec
│   ├── canvas_tools.rs   # 画布工具：Transaction 构造（经 CanvasPort）
│   ├── permission.rs     # ABAC 之上的审批 UI 决策
│   ├── streaming.rs      # 流式事件
│   ├── store.rs          # 多会话存储（JSONL）
│   ├── port.rs           # CanvasPort 宿主接口
│   ├── subagent.rs       # 本地子 Agent
│   └── error.rs
└── Cargo.toml
```

依赖：`pg-model`（必须）、`pg-error`、`serde` / `serde_json`、`thiserror`、`ureq`、`log`；不依赖 GPUI。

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
    TurnEnd { reason: String },
}
```

约束：事件只追加；每条事件带单调递增 `SessionSeq`；支持 JSONL 序列化与多会话索引。

### Tool [已实现]

```rust
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    fn execute(&self, ctx: &mut ToolContext<'_>, arguments: &serde_json::Value) -> AgentResult<String>;
}
```

`ToolContext` 通过 `CanvasPort` 提供对画布的受控访问（提交事务、只读查询），不暴露 `Document` 可变引用。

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

提供 `MockModelAdapter`（测试，不访问网络）与 `DeepSeekAdapter`（`DEEPSEEK_API_KEY` / `DEEPSEEK_BASE_URL`，SSE 增量解析、tool call 参数累积、token usage）。

### AgentLoop [已实现]

```rust
pub struct AgentLoop {
    model: Box<dyn ModelAdapter>,
    tools: ToolRegistry,
    max_steps: usize,
    system_prompt: String,
    permission: PermissionPolicy,
    approval: Option<Box<dyn ApprovalResolver>>,
}
```

流程：写入 Session → 组装请求 → 模型返回文本或 ToolCall → 执行工具并写回 `ToolResult` → 循环直到无工具调用或达到 `max_steps` → `TurnEnd`。

## 5. 画布工具集 [已实现]

Agent 不直接修改文档，写工具构造事务并通过宿主提交。查询读取快照，撤销请求宿主回放历史：

| 工具 | 映射 |
| --- | --- |
| `canvas.create_node` | `ResolvedCommand::AddNode` |
| `canvas.delete_node` | `ResolvedCommand::RemoveNode` |
| `canvas.move_node` | `ResolvedCommand::SetTransform` |
| `canvas.edit_text` | `ResolvedCommand::EditText`（CRDT `TextOp`） |
| `canvas.connect_nodes` | `ResolvedCommand::ConnectPorts`。可传 `source_port` 和 `target_port`，默认使用 `out` 和 `in` |
| `canvas.set_attribute` [已实现] | `ResolvedCommand::SetAttribute`（节点/边，值支持 bool/int/string） |
| `canvas.query_graph` | 返回节点和边，节点的 `ports` 包含端口定义，边的 `ports` 为两端的端口 ID 或 `null` |
| `canvas.invoke_node_operation` [已实现] | `ResolvedCommand::Custom`（插件定义节点操作，与 UI Inspector 共用注册表） |
| `canvas.undo` [已实现] | 通过 `CanvasPort::undo_last` 回放宿主历史栈的最近事务 |

工具在 `ToolSpec.risk` 中声明风险。宿主按命令执行插件校验，文档按命令和资源属性做 ABAC 检查。

## 6. 权限模型 [已实现]

1. 面板显式采用 `PermissionMode::Default` 和 `ApprovalResolver`，覆盖 Core 构造器的 Yolo 默认值。每次调用都要审批，包括只读查询和撤销。关闭面板会断开待处理请求，已经提交的事务保留。
2. 写入使用独立的 `PrincipalKind::Agent`，角色为 `agent`。宿主不调用会追加允许策略的 `register_agent_principal`。默认新文档允许创建和写入，删除仅限 editor。用户批准也无法越过文档策略。
3. `canvas.query_graph` 会返回完整图。面板通过 `CheckedQuery` 逐节点检查 `Action::Read`，任一节点不可读便拒绝整次查询。默认新文档尚未授予读取权限，有节点时查询会返回权限错误。
4. `canvas.undo` 调用 `AppState::undo`，与用户共享历史，可能撤销用户最近的操作。审批时单独提示。它沿用宿主撤销语义，不作为新的 Agent 写事务提交。

## 7. 与 DeepSeek Harness 的对应关系

| DeepSeek Harness | pg-agent-core（重建后） |
| --- | --- |
| `session` | `session.rs` |
| `session-store` | `store.rs`（JSONL） |
| `system-prompt` | `AgentLoop::system_prompt` |
| `tools` | `tool.rs` + `canvas_tools.rs` |
| `agent-loop` | `loop_engine.rs` |
| LLM adapter | `ModelAdapter` |
| mock adapter | `MockModelAdapter` |
| 权限 / 审批 | `pg-model` ABAC + `permission.rs` |

参考实现位置：

```text
/home/noke/Documents/deepseek-harness   # 概念参考（源码工作区为空，本体为 dsh 二进制）
```

## 8. pg-app 首版接入 [已实现]

- `shell.rs` 提供顶栏入口，`workspace/agent.rs` 管理当前一轮的输入、运行状态、工具名与参数、审批、结果和错误。同一时间只能运行一轮。切换画布或分栏、关闭画布或返回首页会关闭原面板。
- `workspace/agent/runtime.rs` 在独立线程运行 `AgentLoop::run_turn_stream`。有界通道将事件和请求发回 GPUI，只有后台线程等待审批和提交结果。工具结果从本轮 `SessionEvent` 补齐。输入错误、工具失败和后台中断都可在面板查看。
- 后台通过 `CanvasPort` 读取发送时的文档快照。审批和提交时检查画布身份及修改计数，过期请求须重新发送。主线程追加分组适配命令、校验当前插件，再通过 `DocumentHistory::record_approved_agent` 调用 `Document::commit_approved_agent_silent`。文档使用 Agent 身份校验权限并记录事件，已批准的事务进入本地审批人的撤销栈。每个成功事务只进一次历史，同时标记脏状态并通知视图刷新。
- 离线回归命令为 `cargo test -p pg-app workspace::agent`。覆盖创建与撤销重做、拒绝和断连、无效参数、读取授权、删除限制和过期撤销。

## 9. 后续范围

- 首版使用 `MockModelAdapter` 和固定指令，每轮最多调用一个工具。面板不读取 API 密钥，不发出模型请求。Core 的 `DeepSeekAdapter::from_env` 和 SSE 已存在。接入真实模型前需提供明确的联网选择、数据发送边界和多步调用间的快照刷新。
- 后续可增加文档策略配置、会话列表与恢复、跨轮上下文、上下文压缩和 MCP。当前面板仅保留本轮回显，未接入子 Agent。
