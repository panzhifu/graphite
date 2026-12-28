# [DOC-077] 开发者后端适配层（Pi 优先）

- 状态：已废弃（`crates/pg-developer` 与 `developer.pi` 工具已移除，由原生 `developer.*` 文件/Shell/终端/沙箱工具替代）
- 相关文档：[DOC-063 公司工作台](12-AGENT_COMPANY_WORKBENCH.md)、[DOC-040 可扩展设计](../08-EXTENSIBILITY.md)

## 背景

公司工作台的智能体需要真正修改代码、运行测试并提交结果，但 Graphite 近期先不内置文件/Shell 编码工具，也不把 TypeScript 运行时整体引入为 Agent 内核。Pi 提供 `pi --mode json` 无头入口，可输出会话事件、工具调用和最终文本，适合作为第一个外部编码后端。

## 决策

1. 新增无 UI、无文档依赖的 `crates/pg-developer`，提供统一 `DeveloperBackend` trait、`DeveloperRequest`、`DeveloperEvent` 与 `DeveloperResult`。
2. 第一个实现是 `PiBackend`：
   - 通过子进程调用 `pi --mode json`；
   - 默认禁用扩展和 MCP、不信任项目资源，除非调用方显式开启；
   - 支持 session 恢复、模型/协议/工具限制、超时与取消；
   - 将 Pi JSONL 事件规范化为 Session、AgentStart、TextDelta、AssistantMessage、ToolStart、ToolEnd、AgentSettled；
   - 失败时终止整个进程组，返回退出码与 stderr 尾部。
3. 适配层不持有公司数据、不直接写 Graphite 文档、不决定权限；调用方负责选择工作区（后续使用独立 git worktree）、审批和结果审核。
4. 后续 native 编码工具、MCP 工具或其他外部后端（dsh / Codex / Claude Code）实现同一接口，不改变上层调用方式。

## 影响

- 总智能体可通过该适配层先获得真实编程能力，同时保留 Graphite 的流程、权限和审计边界。
- 运行依赖本机已安装并配置好的 `pi`；未安装时返回明确的启动错误。
- 编码工具和原生工具后续仍需实现；Pi 只是当前阶段的开发者后端。
