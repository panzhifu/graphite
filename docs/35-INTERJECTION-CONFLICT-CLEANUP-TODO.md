# [DOC-091] 插话交互与功能冲突清理 TODO

> 状态：[已实现]
> 目标：把运行中输入统一为步骤边界插话并移除队列；统一 Hooks 单轨并接入运行链路；统一项目权限规则入口；清理记忆评分与 `tool_search` 契约重复。
> 相关：[DOC-090 类型化工具与向量记忆](34-TYPED-TOOLS-VECTOR-MEMORY-REVIEW-TODO.md)、[DOC-089 工具 Schema 与搜索](33-TOOL-SCHEMA-SEARCH-TODO.md)

## 1. 插话替代队列

- [x] `pg-agent-core`：`PendingInput` 收敛为 `InterjectionBuffer`，移除 `take_front` / `next_turn_after` 队列消费 API
- [x] `pg-agent-core`：`InputInjected` 改为批量 `InterjectionsDelivered`，按步骤边界一次送达全部在途插话
- [x] `pg-agent-core`：保留 `<user_query>` 插话封装和未完成任务提醒；子代理不继承插话
- [x] 公司聊天：运行中 Enter 作为插话发送，不再提供队列条、队列发送、队列续跑
- [x] 公司聊天：显示“插话 · 下一步送达”临时用户气泡，送达后转为正式消息，同一批只保留一个助手占位
- [x] 公司聊天：取消时把未送达插话连同附件回填输入框
- [x] 公司聊天：回合收尾才到达的插话自动无缝进入下一轮，不保留队列状态
- [x] 测试：步骤边界注入、收尾竞态、多条插话合并、取消回填、无队列 API

## 2. 统一 Hooks 单轨

- [x] 删除 `pg-agent-core::TurnHook` 双轨，改为直接使用 `pg-hooks`
- [x] `pg-hooks`：补全配置加载（用户级与 `.graphite/hooks.json` 项目级）与项目信任过滤
- [x] `pg-hooks`：补全真实命令执行器（stdin JSON、stdout JSON、超时、异常 fail-open）
- [x] 接入 PreToolUse / PostToolUse（deny / ask / 改写参数 / 附加上下文）
- [x] 接入 BeforeTurn / AfterTurn / SessionStart
- [x] 审批：Hook Ask 走交互审批，后台无审批界面自动拒绝
- [x] 测试：事件、matcher、信任过滤、fail-open、Deny 优先、审批拒绝

## 3. 项目权限规则统一

- [x] 项目规则检查集中到公司工具统一入口，不再由个别工具零散调用
- [x] `Deny` 立即拒绝并带来源；`Ask` 进入交互审批，无审批面 fail-closed
- [x] 覆盖 shell、terminal、file read/list/search/edit/write、apply_patch
- [x] 明确优先级：硬拒绝 > 项目规则 Deny > Hook Deny > 项目规则 Ask > ToolRisk 审批 > Allow
- [x] 测试：Ask 不被忽略、patch/terminal/read 不绕过、后台自动拒绝

## 4. 评分与工具契约去重

- [x] 记忆混合评分公式只保留一处定义，`Knowledge` 复用并补测试
- [x] `tool_search` 使用类型化 `ToolSearchArgs`，移除手工 JSON 参数校验

## 5. 验证与交付

- [x] 更新 DOCUMENT_INDEX 与进度记录
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] 定向测试 + workspace 测试
- [x] 仅重新构建安装 `graphite-company`（不动编辑器与导图）
- [x] 提交并推送远端

## 进度记录

- 2026-12-30：创建 DOC-091，确认采用“插话替代队列 + Hooks 单轨 + 权限统一入口 + 评分/工具契约去重”方案。
- 2026-12-30：完成插话替代队列：`InterjectionBuffer` / `InterjectionId` / 批量 `InterjectionsDelivered` 取代 `PendingInput` 与 `InputInjected`；移除队列条、队列续跑、队列发送按钮；运行中消息显示“插话 · 下一步送达”，同一批只生成一个助手占位；取消回填未送达文本与附件；收尾迟到插话自动进入下一轮。
- 2026-12-30：Hooks 单轨完成：删除 `TurnHook`，`AgentLoop` 直接使用 `pg-hooks::HookRuntime`；新增 `CommandHookExecutor`、用户/项目 hooks.json 加载与项目信任过滤；接入 `PreToolUse` / `PostToolUse`（deny/ask/改写参数/附加上下文）、`BeforeTurn` / `AfterTurn` / `SessionStart`；Hook Ask 走显式交互审批，后台无审批面自动拒绝。
- 2026-12-30：项目权限规则统一到 `CompanyDispatcher` preflight/postflight：覆盖 shell、terminal.send、file read/list/search/edit/write、apply_patch；修复 Ask 被忽略与 patch/terminal 绕过；Deny 优先、Ask 走显式审批、`Search` 跳过受限读取文件；支持 Hook 改写参数后重新评估权限。
- 2026-12-30：记忆混合评分公式收口到 `pg-agent-core::combine_lexical_semantic`；`tool_search` 参数改为类型化 `ToolSearchArgs` + schemars schema。
