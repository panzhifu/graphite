# [DOC-106] 员工 AgentBackend 边界与外部 Agent 适配 TODO

> 状态：进行中（阶段 1-13 已实现；外部 Agent 结构化表单/URL 交互、后台交互策略、CLI 环境探测与登录/更新入口已桥接）
> 目标：为 Graphite 公司员工定义统一的 `AgentBackend` 边界，让员工可以选择内置 `AgentLoop` 或外部 Agent（Claude Code / Codex / ACP agent）；公司外层的权限、任务、审计与沙箱继续包住外部执行。
> 相关：[DOC-041 Agent 核心](09-AGENT_CORE.md)、[DOC-061 员工画布](16-EMPLOYEES.md)、[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-063 Agent 公司工作台技术设计](12-AGENT_COMPANY_WORKBENCH.md)、[DOC-105 统一 Slash 命令](49-UNIFIED-SLASH-COMMAND-TODO.md)

## 1. 目标与边界

### 1.1 两类后端

| 后端 | 标识 | 循环归属 | 工具 | 说明 |
| --- | --- | --- | --- | --- |
| 内置 AgentLoop | `builtin`（默认） | Graphite `pg-agent-core::AgentLoop` | 公司 `CompanyToolRegistry`、MCP、插件 | 现有行为不变 |
| Claude Code CLI | `claude-code` | Claude Code 进程 | 外部 Agent 自带工具 | 通过 `claude -p --output-format stream-json` 驱动，`--resume` 续接 |
| Codex CLI | `codex` | Codex 进程 | 外部 Agent 自带工具 | 通过 `codex exec --json` 驱动，`thread_id` 续接 |
| ACP Agent | `acp` | ACP agent 进程 | 外部 Agent 自带工具 + ACP 权限请求 | JSON-RPC 2.0 over stdio（`initialize` / `session/new` / `session/prompt` / `session/update` / `session/request_permission` / `session/cancel`） |

外部后端不经过 `ModelAdapter`：它们拥有自己的 Agent 循环，Graphite 只负责会话宿主、事件归一化、审批桥接、审计与沙箱。

### 1.2 边界数据形状 [第一阶段]

`crates/pg-agent-core/src/backend.rs`：

```rust
pub enum AgentBackendKind { Builtin, ClaudeCode, Codex, Acp }

pub struct AgentBackendSettings {
    pub kind: AgentBackendKind,
    pub command: String,   // 空 = 对应后端默认可执行文件
    pub args: Vec<String>, // 额外命令行参数
    pub model: Option<String>,
}

pub struct BackendTurnRequest {
    pub workspace: PathBuf,
    pub prompt: String,
    pub system_prompt: Option<String>,
    pub session_ref: Option<String>,
    pub permission_mode: String,          // ask / trust / readonly / deny / yolo
    pub sandbox_mode: BackendSandboxMode, // ReadOnly / WorkspaceWrite / DangerFullAccess
    pub model_label: String,
    pub context_window: usize,
    pub command_wrapper: Option<CommandWrapper>, // 宿主注入的 OS 沙箱包装
    pub approval: Option<Arc<dyn ApprovalResolver>>,
}

pub trait AgentBackend: Send + Sync {
    fn kind(&self) -> AgentBackendKind;
    fn run_turn(
        &self,
        request: &BackendTurnRequest,
        cancel: &CancellationToken,
        on_event: &mut dyn FnMut(BackendEvent) -> AgentResult<()>,
    ) -> AgentResult<TurnEndReason>;
}

pub fn run_external_turn(
    settings: &AgentBackendSettings,
    request: &BackendTurnRequest,
    session: &mut Session,
    cancel: &CancellationToken,
    on_event: &mut dyn FnMut(AgentStreamEvent) -> AgentResult<()>,
) -> AgentResult<TurnEndReason>;
```

`BackendEvent` 为归一化中间事件：`TextDelta` / `ReasoningDelta` / `ToolCall` / `ToolResult` / `Usage` / `SessionRef`；`run_external_turn` 将它们写入 `SessionEvent::{Assistant, ToolCall, ToolResult, Usage, AgentBackendSession, TurnEnd}` 并转发 `AgentStreamEvent`。`CommandWrapper` 由宿主注入以套用 OS 沙箱。

约束：

- 外部后端的输出统一归一化为 `AgentStreamEvent::{TextDelta, ReasoningDelta, ToolCall, ToolResult, TurnEnd}` 并写入既有 `SessionEvent::{Assistant, ToolCall, ToolResult, Usage, TurnEnd}`；
- 外部会话续接 id 以新增 log-only 事件 `SessionEvent::AgentBackendSession { backend, session_id }` 持久化，上下文投影、token 计量与压缩忽略该事件；
- 宿主（公司应用）负责 `cwd`、系统提示词、审批解析器、沙箱包装与审计；`pg-agent-core` 不依赖 `pg-shell`、GPUI 或公司业务；
- 进程取消：`CancellationToken` 触发后向协议发送取消（ACP `session/cancel`）并终止子进程，返回 `AgentError::Cancelled`，会话写入 `TurnEnd { reason: "cancelled" }`。

### 1.3 配置 [第一阶段]

`pg-config` 的 `AiConfig` 新增（全部 `serde(default)`，兼容旧 `config.json`）：

- `agent_backend: String`（默认 `"builtin"`）
- `agent_command: String`（外部后端可执行文件；空则用默认 `claude` / `codex`，ACP 必填）
- `agent_args: Vec<String>`（额外参数）
- `agent_workdir: String`（外部后端工作目录；空则取第一个 active 项目根，没有项目时取配置目录）

`AiEmployeeOverride` 新增 `agent_backend: Option<String>`，`AiSelection` 暴露解析后的 `agent_backend`，实现“按员工/角色选择后端”。

### 1.4 公司外层包装 [第一阶段]

- **工作区**：外部后端 `cwd` 限制在 `agent_workdir` 或已登记 active 项目根；未配置且无项目时使用配置目录。
- **沙箱**：`pg-shell::sandbox::wrap_command` 暴露给宿主；Linux bwrap / macOS sandbox-exec 包装外部 Agent 进程（Windows 受限令牌通道暂不覆盖外部进程，保持 `policy-only`）。外部 Agent 的 `--permission-mode` / `-c sandbox_mode=...` 参数按公司沙箱/权限模式映射：`readonly` 或 `ReadOnly` → Claude `plan` / Codex `read-only`；Claude `yolo` → `bypassPermissions`；其余 Claude → `acceptEdits`，Codex 使用公司沙箱模式。
- **权限与审批**：ACP `session/request_permission` 经 `ApprovalResolver` 走公司审批（用户对话走 `ChatApproval` 审批条，后台回合走 `BackgroundApproval` 自动策略）；Claude/Codex 第一阶段按权限模式映射非交互参数。
- **审计**：外部回合开始/结束写 `company_permission_audit`（action `agent.backend.turn`，detail 记录 backend、workspace、结果）。
- **任务**：后台消息回合继续携带 `task_id` 前缀、受自动回合预算/失败上报/取消/BusyRegistry 控制。
- **会话**：用户消息、`CommandContext`、`PeerMessage` 由宿主写入 `Session`；外部事件归一化后写入同一 `Session`，UI 时间线、统计、历史恢复复用现有路径。

### 1.5 已知限制（第一阶段不做） [未来]

- 外部 Agent 通过 MCP 桥 `graphite` 调用 `company.*` / `developer.*`，但 MCP 桥没有交互式审批 UI：`trust/ask` 下只自动放行只读/写入/受沙箱约束且命令策略允许的 Shell，Network/Destructive 与未放行 Shell 会直接拒绝（`yolo` 可全部放行，`readonly/deny` 收紧）。Claude / Codex 原生的交互式权限请求也尚未桥接到审批 UI（只有 ACP 支持）。
- ACP 协议无运行中引导原语，ACP 回合中的插话作为本轮结束后的下一次 prompt 发送（Chat 宿主既有行为），不会丢失。Codex `mcpServer/elicitation`（form / url）与 `item/tool/requestUserInput` 在对话外部回合显示 Graphite 表单卡片（文本/选项/布尔/必填校验、schema default、URL 模式浏览器打开按钮；elicitation 答案按 schema 转 string/number/boolean/array content，requestUserInput 组装 `{answers:{id:{answers:[...]}}}`）；后台回合用 `BackgroundInteraction` 仅填充带 default 的字段，必填但无默认值时返回 JSON-RPC 错误（不再静默回退空 content/空 answers）；`item/tool/call` 明确返回不支持动态工具的错误；`account/chatgptAuthTokens/refresh` 与 `attestation/generate` 明确提示 Graphite 不托管 ChatGPT 令牌 / attestation，需要本机 CLI 登录态。
- 真实 CLI 探测已覆盖安装/版本、登录状态、Codex `model/list` 模型目录与 `account/rateLimits/read` 额度快照，以及应用内打开终端执行 `claude auth login` / `codex login` 与 `claude update` / `codex update`；Claude 模型目录由 CLI 自身管理（展示当前配置模型），额度统计仅 Codex app-server 提供；更复杂的 OAuth/套餐管理仍由 CLI 自身承担。

## 2. 实施清单

### 阶段 1：边界与配置 [第一阶段]

- [x] `pg-config`：新增后端常量、`AiConfig` 字段、`AiEmployeeOverride.agent_backend`、`AiSelection.agent_backend` 与解析。
- [x] `pg-agent-core`：新增 `AgentBackendKind` / `AgentBackendSettings` / `BackendTurnRequest` / `AgentBackend` trait / `run_external_turn`，新增 `SessionEvent::AgentBackendSession` 并让上下文/token/压缩忽略。
- [x] `pg-agent-core`：`ApprovalResolver` 支持 `Arc<T>`；`Session` 提供按后端读取最近 session id。
- [x] `pg-shell`：公开 `sandbox::wrap_command`。

### 阶段 2：外部后端实现 [第一阶段]

- [x] ACP 后端：stdio JSON-RPC 客户端（initialize / session/new / session/load 兼容回退 / session/prompt / session/update / session/request_permission / session/cancel），进程取消与错误输出。
- [x] Claude Code 后端：`claude -p --output-format stream-json --verbose --model --resume --append-system-prompt --permission-mode`，stdin 输入 prompt，解析 system/stream_event/assistant/user/result JSONL。
- [x] Codex 后端：`codex exec --json --skip-git-repo-check -c sandbox_mode=... --model`（`resume <id>` 续接，cwd 即工作目录），解析 thread.started/item/turn 事件与 usage。
- [x] 纯函数解析器单测 + 子进程往返/取消测试（Python 假 Agent，缺少 Python 时跳过）。

### 阶段 3：公司应用接入 [第一阶段]

- [x] 新增 `company_workbench/employee_backend.rs`：后端解析、工作区解析、沙箱包装、外部提示词、审计记录。
- [x] `employee/chat.rs`：外部后端分支（不读 API Key、不经 ModelAdapter），保持内置分支行为不变。
- [x] `employee/chat/peer.rs` + `employee/message_worker.rs`：后台消息回合支持外部后端，保留 BusyRegistry、取消、自动回合预算与失败上报。
- [x] 公司 AI 设置页（工作台 + 员工设置）增加后端下拉与外部命令/工作目录输入；额外参数通过 `config.json` 的 `ai.agent_args` 配置；员工覆盖 JSON 校验 `agent_backend`。

### 阶段 5：公司工具 MCP 桥接（继续实现）[第一阶段]

- [x] `pg-agent-core::BackendMcpServer`：外部请求可携带 stdio MCP server 列表；Claude Code 生成 `--mcp-config` JSON 与 `--allowedTools mcp__<name>`；Codex 生成 `-c mcp_servers.<name>.command/args/env` TOML 覆盖；ACP 在 `session/new` / `session/load` 传 `mcpServers`。
- [x] `company_workbench/mcp_server.rs`：`graphite-company company-mcp --config-root --employee --session --permission-mode` 无窗口 stdio MCP server（newline-delimited JSON-RPC：`initialize` / `ping` / `tools/list` / `tools/call` / `resources/list` / `prompts/list`），通过 `CompanyRuntime` 全量工具（含 Deferred）执行，按员工能力/权限模式/沙箱策略做风险决策并写 `agent.backend.tool` 审计。
- [x] `main.rs` 在启动 GUI 前处理 `company-mcp` 子命令；`employee_backend::mcp_servers` 用当前可执行文件生成桥接命令；对话与后台消息的外部回合都挂载 `graphite` MCP server；外部提示词说明可调用公司工具且受权限/沙箱约束。
- [x] 单测：MCP 参数解析、stdio 协议往返（initialize/list/call/error/notification）、风险策略（readonly/deny/trust/yolo、Shell 策略、sandbox-first、worktree、Network）、Claude/Codex/ACP 的 MCP 配置生成。

### 阶段 6：MCP 桥交互审批（继续实现）

- [x] 新增 `company_workbench/mcp_approval.rs`：宿主在外部回合期间启动 `127.0.0.1` 临时审批 broker（随机 token、每连接独立线程、Drop 关闭），把 MCP 子进程的审批请求转给当前回合的 `ApprovalResolver`（对话 `ChatApproval` 弹审批条，后台 `BackgroundApproval` 自动策略）；新增客户端 `request_approval`。
- [x] `mcp_server.rs`：接收 `--approval-addr` / `--approval-token`；`permission_verdict` 区分 Allow / Ask / Deny；Ask 且提供审批通道时请求宿主审批，允许则执行，拒绝或不可达返回工具错误；无通道时保持拒绝并说明原因。
- [x] `employee_backend::mcp_servers` 追加审批端点参数；对话与后台外部回合启动 broker 并在回合存续期间保持存活。
- [x] 单测：broker 允许/拒绝/错误 token/参数透传；MCP 策略 Allow/Ask/Deny 映射；服务参数解析。

### 阶段 7：MCP 子进程会话事件回传（继续实现）

- [x] `mcp_server.rs`：`--session-events <file>` 参数；`CompanyMcpBridge` 设置 `Runtime.context.session_events` sink，每次工具调用后把新事件以 JSONL 追加到 spool 文件；提供 `append_session_events` 供父进程读取并追加到父会话后删除文件。
- [x] `employee_backend`：新增每回合唯一的 `session_events_spool` 路径并传给 `mcp_servers`；对话与后台外部回合在 `run_external_turn` 返回后把 spool 事件追加到本地 `Session`（如 `SessionEvent::SandboxMode`），再持久化会话。
- [x] 单测：参数解析含 `--session-events`；spool 写入/读取往返并删除文件；spool 路径在 `agent-company/mcp-session-events` 下且唯一。

### 阶段 8：Claude / Codex 原生权限请求桥接（继续实现）

- [x] MCP 服务新增 `approve_permission` 工具（带审批端点时出现在 `tools/list`）：接收 Claude `{tool_name, input, tool_use_id}`，把 Bash 映射为 `developer.shell`、其余映射为 `claude.<tool>` 后经审批 broker 请求宿主 `ApprovalResolver`，返回 `{behavior:"allow", updatedInput, toolUseID?}` 或 `{behavior:"deny", message}`。
- [x] Claude Code 后端：当 `graphite` MCP server 带审批端点参数时追加 `--permission-prompt-tool mcp__graphite__approve_permission`，由 Claude 在 `-p` 模式下把权限请求交给该 MCP 工具。
- [x] Codex 后端改用 `codex app-server` JSONL JSON-RPC：`initialize` / `initialized` → `thread/start`（或 `thread/resume`）→ `turn/start`，消费 `item/*` 与 `turn/completed` 通知；处理 `item/commandExecution/requestApproval`（映射 `developer.shell`）、`item/fileChange/requestApproval`、`item/permissions/requestApproval` 并经 `ApprovalResolver` 返回 `accept/decline/cancel`；`readonly/deny` 直接拒绝，`yolo` 直接接受；MCP 配置继续通过 `-c mcp_servers.*` 注入。
- [x] 单测：MCP `approve_permission` 允许/拒绝往返与工具映射；Claude 参数包含 `--permission-prompt-tool`；Codex 假 app-server 往返（含审批请求响应、文本/工具/usage/thread 事件）与参数生成。

### 阶段 9：图片输入与外部 Agent 插话注入（继续实现）

- [x] `BackendTurnRequest` 新增 `images: Vec<ModelImage>` 与 `interjections: Option<InterjectionBuffer>`（builder `with_images` / `with_interjections`）；`BackendEvent` 新增 `InterjectionsDelivered`，`TurnRecorder` 写入 `SessionEvent::User/UserWithImages`（`format_interjection` 包装）并转发 `AgentStreamEvent::InterjectionsDelivered`。
- [x] Claude Code：改为 `--input-format stream-json` 输入模式，首条用户消息包含 text + base64 image 块；turn 期间轮询 `InterjectionBuffer`，把插话作为新的 stream-json 用户消息写入 stdin 并发送 `InterjectionsDelivered`；收到 `result` 事件后主动关闭 stdin 并收尾。
- [x] Codex app-server：`turn/start` 输入把图片解码写入临时目录并作为 `localImage` 块传入；turn 期间轮询插话并发送 `turn/steer`（`{threadId, expectedTurnId, input}`），图片同样写临时文件；回合结束清理临时目录。
- [x] ACP：`session/prompt` 的 prompt 数组追加 `{type:"image", data, mimeType}` 块；运行中插话受协议限制留在宿主回合结束后续发。
- [x] 公司对话外部分支传入 `user_images` 与 `interjections`；后台消息无图片/插话保持原样。
- [x] 测试：Claude 假 CLI 流式输入（含图片块 + 运行中插话）、Codex 假 app-server（`localImage` + `turn/steer` + InterjectionsDelivered）、ACP prompt 图片块单测。

### 阶段 10：Windows 受限令牌外部 Agent 进程沙箱（继续实现）

- [x] `pg-shell`：公开 `SandboxedChild` / `SandboxedProcess` / `spawn_sandboxed(mode, workspace, program, args, cwd)`，复用 `windows_sandbox::spawn` 创建受限令牌进程并提供管道 stdio、kill/wait。
- [x] `pg-agent-core::backend`：新增 `BackendChildHandle` / `BackendSpawnedProcess` / `BackendProcessSpawner` 与 `BackendTurnRequest.spawner`；`process` 抽象为默认 std spawner 与宿主自定义 spawner，三个外部后端统一使用抽象子进程句柄。
- [x] 公司 `employee_backend::process_spawner`：Windows 且沙箱模式非 `DangerFullAccess` 时返回基于 `pg_shell::spawn_sandboxed` 的 spawner；对话与后台外部回合把 spawner 传入 `BackendTurnRequest`。
- [x] 测试：Windows 下通过 spawner 以受限令牌执行 `cmd /C echo sandbox-ok` 并验证 stdout/exit code；已有 Claude/Codex/ACP 假 CLI 往返测试在抽象进程层下继续通过。

### 阶段 11：Codex legacy approval 与非审批服务端请求桥接（继续实现）

- [x] Codex app-server `execCommandApproval`：`command` 合并为字符串并映射 `developer.shell`，经审批策略/`ApprovalResolver` 返回 legacy `ReviewDecision`（accept→approved，cancel→abort，其余→`{denied:{rejection}}`）。
- [x] `applyPatchApproval`：映射 `codex.file_change` 后返回 legacy `ReviewDecision`。
- [x] `mcpServer/elicitation/request`：映射 `codex.mcp_elicitation` 走审批；接受时返回 `{action:"accept"}`（url）或 `{action:"accept", content:{}}`（form），取消/拒绝返回 `cancel`/`decline`。
- [x] `item/tool/requestUserInput`：返回 `{answers:{}}`；`item/tool/call`：返回明确的 `errorMessage`（不支持外部 Codex 动态工具）。
- [x] 测试：假 app-server 顺序发出 5 类服务端请求并校验响应后完成回合。

### 阶段 12：结构化表单与问答输入（继续实现）

- [x] `pg-agent-core::backend` 新增 `BackendInteraction` 与 `BackendFormRequest/Field/Response/Origin`；`BackendTurnRequest.interaction` + `with_interaction`。
- [x] Codex 客户端：`mcpServer/elicitation/request` 的 form/openai 模式从 `requestedSchema` 生成表单字段（enum→options、boolean→true/false、password→secret、required），经 `BackendInteraction` 收集答案并转换 JSON content（string/number/integer/boolean/array）后返回 accept；`item/tool/requestUserInput` 从 questions 生成表单（options 标签、header/question、isSecret）收集答案并组装 `{answers:{id:{answers:[...]}}}`；无 interaction 时保留旧的空 answers/空 content 回退。
- [x] 公司 UI：`ChatEvent::Form` / `PendingForm`（字段、懒创建 `InputState`、options 选择按钮、必填校验、提交/取消）；`ChatInteraction` 实现 `BackendInteraction`；对话外部回合挂载；渲染在审批条下方的表单卡片；取消/回合结束清理待填表单。
- [x] 测试：Codex 假 app-server 校验表单字段生成与提交值转换（elicitation form + requestUserInput）；无 interaction 回退保持通过。

### 阶段 13：后台交互、URL 引导、CLI 探测与登录/更新入口（继续实现）

- [x] `BackendFormField.default_value` 与 `BackendFormRequest.url`：Codex elicitation 从 `requestedSchema` 的 `default` 填充默认值，url 模式提交 `BackendFormRequest`（含 URL）并支持 `{action:"accept"|"cancel"}` 与 JSON-RPC 错误；交互失败改为显式 JSON-RPC `-32000` 错误，不再静默回退空 content/空 answers。
- [x] 后台回合挂载 `BackgroundInteraction`：使用 schema 默认值填充可选/带默认值字段；必填且无默认值时返回明确错误，使后台回合显式失败而非空值提交。
- [x] 公司对话表单卡片支持 URL 模式：展示链接与「打开链接」按钮（仅 http/https，按平台调起浏览器），提交后返回 accept。
- [x] `account/chatgptAuthTokens/refresh` 与 `attestation/generate` 明确返回 -32000 说明 Graphite 不托管 ChatGPT 令牌/attestation，需使用本机 CLI 登录态。
- [x] `company_workbench/backend_probe.rs` + 工作台/员工 AI 设置页「外部 Agent 环境」：探测 Claude/Codex 安装与版本、登录状态、Codex `model/list` 模型目录与 `account/rateLimits/read` 额度快照（ACP 展示命令与 `--version`）；提供在终端打开登录（`claude auth login` / `codex login`）与更新（`claude update` / `codex update`）的按钮。
- [x] 测试：Codex 假 app-server 表单/URL/默认值往返、后台交互默认值与必填报错、URL 协议校验、CLI 登录状态解析与配置命令选择、本机真实 CLI 探测冒烟。

### 阶段 4：文档与验证 [第一阶段]

- [x] 更新 `docs/00-DOCUMENT_INDEX.md`、`docs/09-AGENT_CORE.md`、`docs/17-COMPANY-PILOT.md`。
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `cargo test --locked --package pg-config`
- [x] `cargo test --locked --package pg-shell`
- [x] `cargo test --locked --package pg-agent-core`
- [x] `cargo test --locked --package graphite-company`

## 进度记录

- 2026-12-31：完成 `pg-config` 后端配置（`agent_backend` / `agent_command` / `agent_args` / `agent_workdir` 与员工覆盖），新增 `crates/pg-config/src/ai.rs` 拆分 `ai_requires_api_key` 以满足 800 行限制。
- 2026-12-31：完成 `pg-agent-core::backend`（`AgentBackendKind` / `AgentBackendSettings` / `BackendTurnRequest` / `BackendEvent` / `AgentBackend` / `run_external_turn` / `TurnRecorder`）、ACP / Claude Code / Codex 三个外部后端与 `SessionEvent::AgentBackendSession`；25 项后端单测与假 CLI 往返/取消测试通过。
- 2026-12-31：完成公司接入：`employee_backend.rs`（工作区/沙箱/审计/配置解析）、`employee/chat/backend.rs`（对话回合分派，拆出以控制文件行数）、`peer.rs` + `message_worker.rs` 后台回合分派、AI 设置页后端下拉与外部命令/工作目录输入、员工覆盖 JSON `agent_backend` 校验。
- 2026-12-31：更新 `docs/09-AGENT_CORE.md`、`docs/17-COMPANY-PILOT.md` 与文档索引。
- 2026-12-31：验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（852 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-config`（20 passed）、`cargo test --locked --package pg-shell`（46 passed）、`cargo test --locked --package pg-agent-core`（155 lib + 37 + 10 + 6 + 2 passed）、`cargo test --locked --package graphite-company`（552 passed / 3 ignored）。
- 2026-12-31：继续实现 DOC-106 阶段 5：新增公司工具 MCP 桥（`BackendMcpServer` + Claude/Codex/ACP 注入 + `company-mcp` 子命令 + `CompanyMcpBridge` 权限/审计 + 外部提示词），补充 4 项 MCP 单测与 3 项后端配置生成测试；详见阶段 5 清单。
- 2026-12-31：继续实现 DOC-106 阶段 6：新增 `company_workbench/mcp_approval.rs`（127.0.0.1 临时审批 broker + token 校验 + 每连接线程 + client `request_approval`），`mcp_server.rs` 支持 `--approval-addr/--approval-token` 与 Allow/Ask/Deny 判定（Ask 调宿主审批，无通道拒绝），`employee_backend::mcp_servers` 传入端点，对话与后台外部回合启动 broker 并在回合存续期间保持；新增 3 项 broker 测试并更新 MCP 策略测试。
- 2026-12-31：继续实现 DOC-106 阶段 7：`mcp_server` 新增 `--session-events <file>` 与 `append_spooled_events`/`append_session_events`，`CompanyMcpBridge` 设置 `runtime.context.session_events` sink 并在每次工具调用后把事件以 JSONL 追加到 spool；`employee_backend` 新增每回合唯一的 `session_events_spool` 路径并传给 `mcp_servers`；对话与后台外部回合在 `run_external_turn` 后把 spool 事件追加到本地 `Session` 再持久化；新增 2 项测试（spool 往返删文件、spool 路径唯一与 sanitize）。
- 2026-12-31：继续实现 DOC-106 阶段 8：MCP 服务新增 `approve_permission` 工具（Claude 权限请求映射 `developer.shell` / `claude.<tool>` 后走审批 broker，返回 allow/deny JSON）；Claude Code 后端在 MCP server 带 `--approval-addr` 时追加 `--permission-prompt-tool mcp__graphite__approve_permission`；Codex 后端由 `codex exec --json` 改为 `codex app-server` JSONL JSON-RPC（initialize/initialized、thread/start|resume、turn/start、item/turn 通知、usage、审批请求响应与 read-only/deny 拒绝、yolo 接受），测试拆到 `codex_tests.rs`；新增 Claude 参数测试、MCP 映射/响应测试、Codex 假 app-server 往返/拒绝/取消测试，并用真实 `codex app-server` 验证 initialize 与 thread/start 握手。
- 2026-12-31：继续实现 DOC-106 阶段 9：`BackendTurnRequest` 支持图片与插话缓冲，`BackendEvent::InterjectionsDelivered` 记录用户插话并转发；Claude Code 改为 `--input-format stream-json`（text + base64 image 块）并在运行中向 stdin 追加插话消息，收到 `result` 后关闭 stdin；Codex app-server 使用临时目录把图片写成 `localImage`，运行中轮询插话并发送 `turn/steer`；ACP prompt 增加 image 块；公司对话外部回合传入 `user_images` 与 `interjections`。新增/更新 Claude 图片+插话流式测试、Codex localImage+turn/steer 测试、ACP 图片 prompt 测试。
- 2026-12-31：继续实现 DOC-106 阶段 10：`pg-shell` 公开 `spawn_sandboxed` 与 `SandboxedChild`/`SandboxedProcess`（复用 Windows 受限令牌 + capability SID/ACL + 管道 stdio）；`pg-agent-core::backend` 新增 `BackendChildHandle`/`BackendSpawnedProcess`/`BackendProcessSpawner` 与 `BackendTurnRequest.spawner`，进程层抽象 std spawner 与宿主 spawner，Claude/Codex/ACP 统一改用抽象子进程句柄；公司 `employee_backend::process_spawner` 在 Windows 非 `DangerFullAccess` 模式返回受限令牌 spawner 并接入对话/后台外部回合；新增 Windows 真受限令牌 `cmd /C echo sandbox-ok` 测试。
- 2026-12-31：继续实现 DOC-106 阶段 11：Codex 客户端补充 legacy `execCommandApproval` / `applyPatchApproval`（映射 `developer.shell` / `codex.file_change` 并转换 legacy ReviewDecision）、`mcpServer/elicitation/request`（映射 `codex.mcp_elicitation`，accept 返回空 content 或 url action）、`item/tool/requestUserInput`（空 answers）、`item/tool/call`（明确 errorMessage）；新增假 app-server 5 类服务端请求往返测试。
- 2026-12-31：继续实现 DOC-106 阶段 12：新增 `BackendInteraction` / `BackendFormRequest/Field/Response` 与 `BackendTurnRequest.interaction`；Codex elicitation form 从 `requestedSchema` 生成字段（enum/boolean/array options、password secret、required）并把提交值转为 JSON content，`item/tool/requestUserInput` 生成问题字段并组装 answers；公司聊天新增 `ChatInteraction`、`ChatEvent::Form`、`PendingForm` 表单卡片（懒创建 InputState、选项按钮、必填校验、提交/取消）并接入外部对话回合；新增假 app-server 表单收集测试。
- 2026-12-31：阶段 13 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（881 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-agent-core`（161 lib + 37 + 10 + 6 + 2 passed）、`cargo test --locked --package graphite-company`（610 passed / 4 ignored，含本机真实 CLI 探测 `--ignored` 冒烟）。
- 2026-12-31：继续实现 DOC-106 阶段 13：后台回合改为 `BackgroundInteraction`（默认值填充、必填缺失显式报错），URL 模式 elicitation 打开浏览器并接受/取消，Codex 交互失败返回 JSON-RPC `-32000`，`account/chatgptAuthTokens/refresh` / `attestation/generate` 给出明确说明；新增 `company_workbench/backend_probe.rs` 与共享设置项，探测 Claude/Codex 版本、登录状态、Codex 模型目录与额度，并提供终端登录/更新入口；真机冒烟输出 `Claude Code: 2.1.358 · 已登录（oauth_token）`、`Codex: codex-cli 0.174.0 · 未登录 · 模型：gpt-6.2-sol、gpt-6.3-astra`。
- 2026-12-31：阶段 12 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（879 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-agent-core`（161 lib + 37 + 10 + 6 + 2 passed）、`cargo test --locked --package graphite-company`（602 passed / 3 ignored）。
- 2026-12-31：阶段 11 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（877 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-agent-core`（160 lib + 37 + 10 + 6 + 2 passed）、`cargo test --locked --package graphite-company`（600 passed / 3 ignored）。
- 2026-12-31：阶段 10 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（876 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-shell`（46 passed）、`cargo test --locked --package pg-agent-core`（159 lib + 37 + 10 + 6 + 2 passed）、`cargo test --locked --package graphite-company`（598 passed / 3 ignored，含 Windows 受限令牌 `cmd /C echo sandbox-ok` 实机测试）。
- 2026-12-31：阶段 9 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（876 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-agent-core`（159 lib + 37 + 10 + 6 + 2 passed）、`cargo test --locked --package graphite-company`（595 passed / 3 ignored）。
- 2026-12-31：阶段 8 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（873 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-agent-core`（158 lib + 37 + 10 + 6 + 2 passed）、`cargo test --locked --package graphite-company`（591 passed / 3 ignored）。修复审批 broker 在 Windows 上继承非阻塞标志导致偶发连接重置：`handle_connection` 显式置回阻塞模式，并连续 30 轮 mcp_approval 测试通过。真实 `codex app-server` 握手验证通过（initialize/initialized + thread/start）。
- 2026-12-31：阶段 7 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（866 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package graphite-company`（578 passed / 3 ignored）。
- 2026-12-31：阶段 6 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（865 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package graphite-company`（571 passed / 3 ignored，含 mcp_approval 3 项与 mcp_server 4 项）。
- 2026-12-31：阶段 5 验证：`cargo test --locked --package pg-agent-core --lib backend`（28 passed，含 MCP 配置生成）、`cargo test --locked --package graphite-company mcp_server`（4 passed）；真实 `target/debug/graphite-company.exe company-mcp --config-root target/tmp-mcp-smoke --employee GH-0000 --session smoke --permission-mode trust` 冒烟：initialize 返回 `graphite-company 0.1.1`，`tools/list` 返回 81 个工具，`tools/call company.project.query` 返回 `{"count":0,"projects":[]}` 且 `isError=false`。全量验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（864 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-agent-core`（158 lib + 37 + 10 + 6 + 2 passed）、`cargo test --locked --package graphite-company`（568 passed / 3 ignored）。
