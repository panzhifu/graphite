# Agent Core 设计

`pg-agent-core` 是 ProGraph 的 Agent 核心 crate，设计参考官方 `deepseek-harness` 的核心分层。

参考仓库：

```text
reference/deepseek-harness
```

当前实现借鉴了以下核心概念：

- append-only session log
- turn / step agent loop
- tool registry
- model adapter port
- system prompt assembly
- mock model adapter
- JSONL session persistence
- tool risk metadata
- permission policy
- multi-session store
- streaming model port
- DeepSeek SSE stream parsing
- local sub-agent spawning

## Crate 结构

```text
crates/pg-agent-core/
├── src/
│   ├── deepseek.rs
│   ├── error.rs
│   ├── loop_engine.rs
│   ├── permission.rs
│   ├── session.rs
│   ├── store.rs
│   ├── subagent.rs
│   ├── streaming.rs
│   ├── tool.rs
│   └── lib.rs
└── Cargo.toml
```

## 核心类型

### Session

```rust
pub struct Session {
    pub header: SessionHeader,
    records: Vec<SessionRecord>,
    index: HashMap<SessionSeq, usize>,
}
```

特性：

- 事件只追加，不原地修改
- 每条事件有单调递增 `SessionSeq`
- 支持 JSONL 序列化与加载
- 支持按序号读取事件

### SessionEvent

当前事件类型：

```rust
pub enum SessionEvent {
    User { text: String },
    Assistant { text: String },
    ToolCall { id, name, arguments },
    ToolResult { call_id, name, output, ok },
    System { text: String },
    TurnEnd { reason: String },
}
```

### Tool

```rust
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    fn execute(&self, arguments: &Value) -> AgentResult<String>;
}
```

`ToolRegistry` 负责：

- 注册工具
- 生成工具 spec
- 执行工具调用
- 报告未知工具和工具执行错误

### ModelAdapter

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

当前提供：

- `MockModelAdapter`：用于测试，不访问网络
- `DeepSeekAdapter`：DeepSeek Chat Completions API 适配器

`DeepSeekAdapter` 支持：

- 从 `DEEPSEEK_API_KEY` / `DEEPSEEK_BASE_URL` / `DSH_MODEL` 创建配置
- 组装 Chat Completions 请求
- 解析文本响应
- 解析 tool calls
- 解析 token usage
- 解析 `text/event-stream` SSE 增量
- 累积流式 tool call 参数

后续会加入：

- MCP
- 上下文压缩
- reasoning 记录

### AgentLoop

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

流程：

```text
用户输入
  ↓
写入 Session
  ↓
组装 ModelRequest
  ↓
模型返回 Text 或 ToolCall
  ↓
ToolCall 执行并写入 ToolResult
  ↓
如果还有工具调用，进入下一步
  ↓
无工具调用，写入 TurnEnd(Completed)
```

超过 `max_steps` 时：

```text
写入 TurnEnd(MaxSteps)
```

## 与 DeepSeek Harness 的对应关系

| DeepSeek Harness | pg-agent-core |
| --- | --- |
| `session` | `session.rs` |
| `session-store` | `Session::save/load`，后续扩展 |
| `system-prompt` | `AgentLoop::system_prompt` 和 `build_request` |
| `tools` | `tool.rs` |
| `agent-loop` | `loop_engine.rs` |
| LLM adapter | `ModelAdapter` |
| mock adapter | `MockModelAdapter` |

## pg-app 集成

`pg-app` 的右侧 Agent 面板负责 UI 编排：

- `agent_panel.rs` 渲染提示词输入框、运行状态和流式文本
- `AppState::run_agent` 使用 `cx.background_executor()` 运行阻塞的 DeepSeek 请求
- `AgentStreamEvent` 通过共享队列分批同步回 UI 线程
- 会话保存在 `AppState.agent_session`，跨多次提问复用
- `Ctrl+Enter` 或面板中的 Run 按钮触发运行
- API key 只从 `DEEPSEEK_API_KEY` 读取，不写入配置文件或输出

当前没有把画布编辑操作暴露为工具，因此 `ToolRegistry` 为空；模型可用于纯对话和后续工具扩展。

## 当前阶段限制

- 同步工具执行
- 工具集为空，尚不能操作画布
- 权限决策没有 UI 审批入口
- 没有 MCP
- 没有压缩 / 恢复上下文

## 下一步

建议顺序：

```text
1. 将节点创建、编辑、连线封装为 pg-agent-core 工具
2. 为写操作增加 UI 审批入口
3. 增加 Agent 会话列表与恢复
4. 接入 MCP
5. 增加上下文压缩
```
