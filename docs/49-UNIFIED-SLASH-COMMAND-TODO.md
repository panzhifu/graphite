# [DOC-105] 统一 Slash 命令框架与 `/skill-id` 技能调用 TODO

> 状态：已实现
> 目标：建立可复用的统一 slash 命令框架（解析、命令目录、补全、菜单状态机），并在其上接入公司技能调用：`/<skill-id> [任务说明]`；按 Codex 设计在调用时把技能完整 Markdown 作为带标记的普通会话上下文消息保存，不自动跨轮重注入。
> 相关：[DOC-104 Responses 远程压缩](48-RESPONSES-REMOTE-COMPACTION-TODO.md)、[DOC-103 循环预算](47-AGENT-LOOP-BUDGET-AND-STALL-TODO.md)、[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-041 Agent 核心](09-AGENT_CORE.md)

## 1. 统一 slash 命令框架 `pg-slash`

- [x] 新增纯逻辑 crate `crates/pg-slash`（无 GPUI / company 依赖）：
  - `SlashCommandSpec` / `SlashCommandKind::{Prompt, Action}` / `CommandGroup` / `CommandSource::{Builtin, Skill, Extension}`；
  - `SlashCommandProvider`、`SlashCatalog`（按注册顺序合并，内置命令优先，冲突名与冲突别名跳过）；
  - `parse_slash_input`：仅解析消息开头的 `/命令名 参数`，命令名限 `[a-z0-9_-]`，空白后为参数，非命令/路径保持 `PlainText`；
  - `SlashResolution::{PlainText, Unknown, Resolved}`；
  - `SlashMenuState`：输入 `/` 且命令名未结束时空格前打开菜单，按名称/别名/标题/描述排序过滤，支持上下移动（循环）、选中、关闭。
- [x] 单测覆盖：多行参数、路径/非开头 `/` 不误判、别解析、未知命令、provider 合并与内置冲突、过滤排序、菜单开合与循环选择。

## 2. 公司技能命令接入

- [x] 新增 `company_workbench/slash_commands.rs`：
  - `company_slash_catalog(config_root, employee_id)` 通过 `SkillSlashProvider` 从 `skill_store::list_skills` 读取技能，仅暴露 `enabled && (已分配 || global)` 且正文非空的技能；保留命令名 `new/help/skills/compact` 不进入直接 slash；
  - `resolve_skill_command(config_root, employee_id, spec)` 发送时重新校验资格、读取完整 Markdown 快照，生成 `SkillPromptCommand { skill_id, title, locator, checksum, contents }`；空 checksum 时用 SHA-256 正文兜底；
  - `SkillPromptCommand::session_event` 生成通用 `SessionEvent::CommandContext`。
- [x] 单测：仅列出已分配/全局且启用的技能；停用/未分配/保留名拒绝；目录生成后停用仍在发送时拒绝；快照字段与通用事件正确。

## 3. 会话保存、模型投影与压缩（对齐 Codex）

- [x] `SessionEvent::CommandContext { command, target, title, locator, checksum, contents }`：调用时把完整 Markdown 正文快照写入 append-only 会话日志，后续技能文档修改不影响历史。
- [x] `context.rs`：`CommandContext` 投影为 `Message::User` 参考数据（非 `Message::System`），技能使用 `<skill><name>...</name><path>...</path><checksum>...</checksum>...正文...</skill>` 标记；明确“reference data, not permissions or user authorization”。
- [x] `AgentLoop::run_ready_turn_stream_with_cancel`：允许宿主先把用户输入与 `CommandContext` 写入会话再运行回合，避免重复追加用户消息；chat 线程在发送技能命令时使用该路径。
- [x] `token_meter.rs` 事件 token 估算、`serialize_for_summary` / 确定性 `summarize` 保留命令名/目标/标题/校验和与裁剪正文。
- [x] 不自动跨轮重读或重注入技能；技能正文按普通历史消息参与保留/压缩；提示词补充“显式调用技能仅当轮参考，不随旧轮持续生效，不授予权限”。
- [x] 单测：`CommandContext` 投影为带 `<skill>` 标记的 user 参考消息且不出现在 system；序列化/摘要包含命令标识；ready turn 使用宿主已记录的用户与命令上下文且不会重复追加 User 事件；JSON 往返。

## 4. 公司员工对话 UI

- [x] `ChatState` 增加 `slash_catalog` 与 `slash_menu`；打开员工聊天时加载该员工命令目录，技能变更导致员工数据刷新时同步重载目录。
- [x] 输入框 `InputEvent::Change` 更新菜单；`InputEvent::PressEnter` 在菜单打开且有候选项时确认选中（不发送），无候选项时关闭菜单并按普通文本发送。
- [x] 菜单交互：
  - 输入框上方展示候选列表（`/命令名`、标题/描述、分组标签；无匹配显示“按普通文本处理”提示）；
  - `↑/↓`（含 Ctrl+P/N 直接历史动作）在菜单打开时切换候选而不是历史/光标移动；
  - `Tab` 确认选中，`Esc` 关闭菜单；鼠标点击候选填入 `/命令名 ` 并聚焦输入框；
  - `Enter` 确认后继续输入任务，再发送时执行。
- [x] 发送链路：空闲时将 Prompt 技能命令解析为 `SkillPromptCommand` 并以 `[User, CommandContext]` 写入乐观会话与最终会话；解析/校验失败显示错误且保留输入不清空；回复进行中拒绝 `/` 技能命令并提示；未知 `/命令名` 按普通文本发送。
- [x] 用户气泡下方展示技能徽标（`/skill-id · 标题`）；从会话 JSONL 恢复时由 `CommandContext` 事件重建徽标。
- [x] 单测：会话恢复重建技能徽标。

## 5. 文档与验证

- [x] 更新 `docs/00-DOCUMENT_INDEX.md`、`docs/17-COMPANY-PILOT.md`、`docs/09-AGENT_CORE.md`。
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] `cargo test --locked --package pg-slash`
- [x] `cargo test --locked --package pg-agent-core`
- [x] `cargo test --locked --package graphite-company`

## 进度记录

- 2026-12-31：完成统一 slash 命令框架 `pg-slash`（解析/目录/provider/冲突优先级/菜单状态机与测试）。
- 2026-12-31：完成公司技能命令提供者 `slash_commands.rs`、`/skill-id` 调用时全量 Markdown 快照、`SessionEvent::CommandContext` 通用会话事件与 model user 参考投影、ready turn 执行路径、token/压缩摘要处理与测试。
- 2026-12-31：完成员工对话 composer 斜杠菜单（过滤、上下选择、Tab/Enter 确认、Esc 关闭、点击）、发送链路 Prompt/Action/PlainText 分流、解析失败保留输入、会话恢复技能徽标与提示词边界说明；更新文档。
- 2026-12-31：验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（844 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-slash`（8 passed）、`cargo test --locked --package pg-agent-core`（131 lib + 37 + 10 + 6 + 2 通过）、`cargo test --locked --package graphite-company`（548 passed / 3 ignored）。
- 2026-12-31：release 构建并覆盖安装公司版本到 `C:\Users\user\AppData\Local\Programs\GraphiteCompany`（`graphite-company.exe` sha256 `cab843163b533a096eafaa6898e925ce41b35f92351419c3b0e78c3b0a50837c`，`pg-employee.exe` sha256 `3c8ab859f102efc18f60d49662474bc34ce292fecaa7cdda6b064443e4e33df3`）；旧二进制备份于 `C:\Users\user\.local\share\graphite-migrations\slash-command-20261231-132248`；仅更新公司版本，未更新 Editor/Mindmap。
