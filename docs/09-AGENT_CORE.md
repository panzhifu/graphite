# [DOC-041] Agent Core 设计

> 状态：[已实现]（核心 API 与画布工具，`pg-app` UI 集成待后续）  
> 参考：官方 `deepseek-harness` 的核心分层  
> 相关文档：[02-ARCHITECTURE.md](02-ARCHITECTURE.md)、[08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)、[01-PLATFORM_DESIGN.md](01-PLATFORM_DESIGN.md)

> **实现进度**：`pg-agent-core` 已重建并通过 24 个单元测试 + workspace clippy。已落地：`Session` / `SessionStore`、`ModelAdapter` / `DeepSeekAdapter`（SSE）、`AgentLoop`（含流式事件）、`Tool` / `ToolRegistry`（`ToolContext`）、`PermissionPolicy` / 审批、子 Agent，以及 7 个画布工具（`canvas.create_node` / `delete_node` / `move_node` / `edit_text` / `connect_nodes` / `query_graph` / `canvas.invoke_node_operation`）。写入经 `CanvasPort` 端口 → `CommandEngine::submit`，与用户编辑共享插件校验、ABAC、事件日志与撤销逆操作。下文 `[设计中]` 的接口已按此实现；`pg-app` 面板与后台线程集成仍为后续工作。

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

## 2. 重建目标 [设计中]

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
CommandEngine::submit（插件校验 → ABAC → 提交）
  ↓
EventLog + InverseOp（自动进入撤销历史与同步流）
  ↓
事件通知 UI 刷新
```

与旧设计的关键差异：

| 旧设计 | 新设计 |
| --- | --- |
| Agent 直接改 `Graph` | Agent 只提交 `Transaction`，经 `CommandEngine` |
| 独立 `PermissionPolicy` | 复用 `pg-model` ABAC：`PrincipalKind::Agent` + `Policy` |
| 独立事件模型 | 复用 `Event` / `InverseOp`，Agent 操作天然可撤销 |
| 空工具集 | 工具直接映射到 `ResolvedCommand` |
| 会话 JSONL 自定义格式 | 会话持久化复用 `pg-storage` |

## 3. Crate 结构 [设计中]

```text
crates/pg-agent-core/
├── src/
│   ├── lib.rs
│   ├── session.rs        # append-only 会话日志
│   ├── loop_engine.rs    # turn / step 主循环与 ModelAdapter 端口
│   ├── deepseek.rs       # DeepSeek Chat Completions + SSE
│   ├── tool.rs           # Tool trait、ToolRegistry、工具 spec
│   ├── canvas_tools.rs   # 画布工具：Transaction 构造（经 CommandEngine）
│   ├── permission.rs     # ABAC 之上的审批 UI 决策
│   ├── streaming.rs      # 流式事件
│   ├── store.rs          # 多会话存储（复用 pg-storage）
│   └── error.rs
└── Cargo.toml
```

依赖：`pg-model`（必须）、`pg-error`、`pg-storage`、`serde` / `serde_json`；不依赖 GPUI。

## 4. 核心类型 [设计中]

### Session [设计中]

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

### Tool [设计中]

```rust
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    fn execute(&self, ctx: &ToolContext, arguments: &serde_json::Value) -> AgentResult<String>;
}
```

`ToolContext` 提供对 `CommandEngine` 的受控访问（提交事务、只读查询），不暴露 `Document` 可变引用。

### ModelAdapter [设计中]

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

### AgentLoop [设计中]

```rust
pub struct AgentLoop {
    model: Box<dyn ModelAdapter>,
    tools: ToolRegistry,
    max_steps: usize,
    system_prompt: String,
}
```

流程：写入 Session → 组装请求 → 模型返回文本或 ToolCall → 执行工具并写回 `ToolResult` → 循环直到无工具调用或达到 `max_steps` → `TurnEnd`。

## 5. 画布工具集 [设计中]

Agent 不直接修改文档，全部工具映射为 `ResolvedCommand` 并经 `CommandEngine` 提交：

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

每个工具在 `ToolSpec` 中声明所需权限，对应 ABAC `Action`（`Create` / `Write` / `Delete` / `Read`）。

## 6. 权限模型 [设计中]

复用 `pg-model` ABAC，不另起炉灶：

```text
Agent 进程
  ↓ 注册
Principal { kind: Agent, attributes: {role, session...} }
  ↓
PolicySet::evaluate(actor, resource, action)
  ↓ Allow / Deny
CommandEngine::submit
```

分层：

1. **ABAC 策略**（已有）：文档级自动授权 / 拒绝
2. **审批策略**（待实现）：高风险工具（删除、批量操作）在执行前通过 UI 弹窗征求用户同意，对应旧 `ApprovalResolver`
3. **工具风险元数据**（待实现）：`ToolSpec.risk: ToolRisk`

## 7. 与 DeepSeek Harness 的对应关系

| DeepSeek Harness | pg-agent-core（重建后） |
| --- | --- |
| `session` | `session.rs` |
| `session-store` | `store.rs`（复用 `pg-storage`） |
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

## 8. 实施顺序 [第一阶段]

```text
1. 新建 pg-agent-core crate，恢复并适配 session / loop / model adapter（对齐 pg-model 新 API）
2. 实现 canvas_tools：把 ResolvedCommand 构造封装为工具，经 CommandEngine 提交
3. pg-app 接入：Agent 面板 + 后台线程运行 + 事件回 UI
4. ABAC 策略配置 + 高风险工具审批入口
5. 会话列表与恢复
6. 上下文压缩 / MCP（后续）
```

## 9. 当前阶段限制

- `pg-agent-core` 已建立，会话/模型适配/工具注册为基础实现，画布工具已注册
- `pg-app` 中无 Agent UI（旧 `agent_panel.rs` 已删除）
- 未配置 DeepSeek 相关环境变量读取
- Agent 工具经 `CommandEngine` 写入会进入待接入队列，宿主可 drain 到撤销历史；`canvas.undo` 已注册，经 `CanvasPort::undo_last` 回放宿主历史栈（GUI 宿主需实现该方法）。
