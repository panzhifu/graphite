# [DOC-041] Agent Core 设计

> 状态：[已实现]（核心 API、九个画布工具和 pg-app 离线与联网面板）
> 参考：官方 `deepseek-harness` 的核心分层  
> 相关文档：[02-ARCHITECTURE.md](02-ARCHITECTURE.md)、[08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)、[01-PLATFORM_DESIGN.md](01-PLATFORM_DESIGN.md)

> **使用入口** 打开画布，点击顶栏右侧的 **Agent**。输入 `新建 项目计划` 后回车或点击「发送」，核对工具名和参数，再选择「允许本次调用」或「拒绝」。新节点位于视口中心，可通过画布撤销。面板也接受 `查询`、`撤销` 和完整工具调用，例如 `canvas.create_node {"x":20,"y":30,"text":"草稿"}`。默认离线运行。选择「API 设置」可启用 DeepSeek，详见第 8 节。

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
| 会话 JSONL 自定义格式 | 面板通过 SessionStore 在本机分画布保存 JSONL |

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

## 8. 桌面面板 [已实现]

1. 打开画布顶栏的「Agent」。每次打开默认离线，自动恢复本画布最近的离线会话。离线模式只解析固定指令。
2. 选择「API 设置」，输入 DeepSeek API Key，点击「保存并联网」。以后可选择「使用已存密钥联网」。密钥通过 GPUI 存入系统凭据管理器，Windows 使用 Windows 凭据管理器。保存只检查输入格式，发送首条消息时才请求服务。可以切回离线或删除密钥。模型、API 地址、工具审批模式和最大步数也可在「设置 → AI」中统一配置；Agent 面板联网时读取该配置，不再使用硬编码模型和地址。
3. 联网模式使用官方 DeepSeek 接口和 `deepseek-v4-flash`，关闭思考模式。发送消息时会提交当前联网会话的历史、工具参数和结果、视口中心与工具定义，可能产生费用。工具执行前仍须审批，拒绝会将拒绝状态反馈给模型。每轮最多八步，每次写入成功后更新文档快照和审批版本。
4. 点击「委派子 Agent」后发送一条任务。子 Agent 使用独立上下文和当前模式，沿用相同的工具审批与文档权限。父会话记录任务、工具结果和回复。委派只对下一条消息生效，同一时间执行一个任务，不递归委派。
5. 点击「新会话」开始空白对话，用「更早」和「更新」切换已保存的会话。序号 1 是最近修改的会话。会话以明文 JSONL 存储在配置目录下的 `agent-sessions/<画布 ID>/offline` 或 `deepseek`，包括对话和工具返回的数据。删除密钥不会删除历史。重新打开面板后需明确选择联网才恢复联网历史。
6. 切换画布、关闭面板或返回首页会断开当前任务。已提交的画布操作保留，未结束的对话可能未保存。关闭面板无法撤回已经发给服务的请求。

运行 `cargo test -p pg-agent-core -p pg-app` 验证。联网协议测试使用本机模拟 SSE 服务，不需要真实密钥。

## 9. 后续范围

当前会话使用完整历史，长会话达到模型上下文限制时可新建会话。后续可加入上下文压缩、文档策略配置和 MCP。
