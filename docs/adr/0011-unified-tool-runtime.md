# [DOC-080] 统一工具运行时

> 状态：已实现
> 日期：2026-12-26
> 相关文档：[DOC-041](09-AGENT_CORE.md)、[DOC-042](0006-application-tools.md)、[DOC-073](21-PHASE2_TOOL_ISOLATION.md)、[DOC-079](25-TOOL_RUNTIME_TODO.md)

## 背景

画布、插件、工作流、开发者工具和公司权限工具曾分散在 `pg-agent-canvas-host` 的 `ToolRegistry`、`HostTools` 与三端各自的 `base_tools()` authorizer 中。每端重复维护工具目录、权限匹配、执行管线和操作幂等日志，导致公司权限能力无法统一接入，也无法保证 Agent 与 UI 路径、不同应用之间的行为一致。

## 决策

1. **`pg-tool-api` 只保留纯契约**：`ToolSpec`、`ToolRisk`、`ToolCapability`、`ToolContent`、`ToolOutputSpec`、`ToolErrorInfo`、`ToolFailure`、`ToolDecision`、`ToolGuardDenial`，以及操作幂等类型（`OperationKind`、`OperationRequest`、`OperationOutcome`、`OperationStatus`、`Receipt`）。删除旧 `ToolRuntime`、journal、dispatch 与 `runtime` feature。
2. **新增 `pg-tool-runtime` 作为唯一通用注册中心**：
   - `Tool<C>` 声明 spec、capability、output schema、timeout、concurrency key、render 与 `execute(&mut C, &ToolCall, args)`；
   - `ToolRegistry<C, A>` 提供注册/唯一名/disposer、global + 命名 scope 覆盖、条件激活 `when`、restriction（allow/deny）、step-level `resolve` 与代际失效检查；
   - 执行管线固定为：取消检查 → 可见性与参数级 authorizer → pre-execute（Allow/Deny/Ask + approval）→ guard → around wrapper → tool body → timeout 检查 → 输出 schema 校验 → post-execute → result observer；
   - capability gate 按工具声明 capability（未声明时回退到工具名）统一过滤发现与执行；
   - `StepDispatcher` 实现 `pg-agent-core::ToolDispatcher`，每次模型 step 持有 `ResolvedToolSet`；
   - 操作幂等日志 `OperationJournal` 迁入 `pg-tool-runtime`，保持按身份 + 操作 ID + 完整请求指纹的 replay/IdConflict/Unknown 语义。
3. **`pg-agent-canvas-host` 改为画布工具包**：删除旧通用 `ToolRegistry`、`Tool` trait、旧 authorizer/pipeline 和旧运行时依赖；保留 `CanvasPort`、`CanvasContext`、`CanvasText` 与画布工具实现。`CanvasToolkit` 只是画布配置外观（持有唯一 `pg_tool_runtime::ToolRegistry<CanvasContext, Caller>`、插件门控、文本投影、移动审批与 journal），`HostTools` 只是 `CanvasContext → ToolDispatcher` 的薄适配器。画布工具、插件工具、`canvas.move_node`、工作流、开发者工具和协作工具均注册进同一运行时。
4. **画布三边界**：
   - 仅工具化画布操作，绘制/相机/缩放/选择/吸附/布局/命中测试/缓存留在 UI 层；
   - `pg-tool-runtime` 不依赖 `pg-model` 或 `CanvasPort`；
   - UI 与 Agent 共用 `pg-model` 操作内核，但 UI 快速路径不经过 Agent 权限/审批管线；`move_node` 的四类来源共享同一 journal 与 `MoveGuard` 语义，Agent 调用不再由 `HostTools` 特判。
5. **不做兼容层**：所有调用方在同一个迁移波次内切到新 API；旧 `pg-tool-api::runtime` 与 `pg-agent-canvas-host` 旧注册表删除。
6. **结构化结果**：未知工具、拒绝、guard 拒绝、超时、输出 schema 不匹配和工具自身错误都以结构化 `AgentError` 返回给 `AgentLoop`，由循环写回 `ToolResult` 并允许模型继续；取消仍结束回合。

## 影响

- 工具错误/拒绝/超时对模型可见为失败结果而非中断对话；
- 三端 Agent 使用同一运行时，工具 capability/risk 声明一致；
- 新增工具只需实现 `Tool<C>` 并注册到宿主的一个 registry；
- 画布 `CanvasContext` 拥有 `CanvasPort`，直接测试/工作流工具通过 `into_port` 或托管上下文访问；
- 运行时增加 output schema 校验、around wrapper 与 timeout 元数据，为后续指标、并发和 MCP 接入留出统一节点。
