# [DOC-102] 文件读取账本、分段读取与无步数上限 TODO

> 状态：[已实现]
> 目标：对齐 DeepSeek Harness 的读取与上下文管理思路，避免大文件、重复读取、上下文压缩或步数上限导致 Agent 卡死。
> 相关：[DOC-101 统一取消入口与失败上报](45-CANCEL-AND-FAILURE-ESCALATION-TODO.md)、[DOC-089 工具 Schema 与循环加固](33-TOOL-SCHEMA-SEARCH-TODO.md)

## 1. 取消 AgentLoop 默认步数上限

- [x] `AgentLoop` 默认 `step_limit = None`，普通对话 / 员工后台消息 / 画布助手不再受 60 步默认上限截断。
- [x] 保留显式 `with_step_limit(Some(n))` 仅供有界测试或嵌入场景使用；主应用不设置步数上限。
- [x] 连续重复调用与连续失败保护改为提示注入，不再在第 8 次直接以 `Stalled` 强制结束回合；模型可继续收尾或由用户取消。
- [x] 测试覆盖 75 步连续工具调用完成后正常返回，及 8 次重复调用只产生 3/5/8 提醒且回合正常完成。

## 2. `developer.file.read` 分段读取与大文件支持

- [x] 参数改为 `offset` / `limit`（1-based，默认 1/500，limit 上限 500 行），新增可选 `reason`。
- [x] 单行最多 2000 字符（超长截断并标注），单次输出最多 256 KiB；文件总大小不再限制，采用逐行读取流式统计 `total_lines` 与 SHA-256。
- [x] 输出新增 `workspace`、`file_hash`、`next_offset`、`already_read`、`read_ranges`、`reason`，保留原有 `path` / `start_line` / `end_line` / `truncated` / `content` 供 UI 渲染。
- [x] 编辑/写入/补丁/shell 会清空对应观察与读取账本，避免旧范围在新文件版本上被误用。

## 3. 会话级文件读取账本

- [x] 新增进程内读取账本（会话 + 规范化路径为键），记录文件指纹（mtime/size 版本 + SHA-256）与已读行范围；相邻/重叠范围自动合并。
- [x] 同一文件版本下重复读取已覆盖范围返回 `already_read=true`，但**仍返回内容**（上下文压缩后内容可能已不在上下文中，禁止重读会导致卡死）；范围未覆盖或文件变化时正常读取并重置旧范围。
- [x] 与 DSH 一致：账本只做提示和状态记录，不做硬性禁止；文件变化、压缩后恢复、未覆盖范围都允许重读。

## 4. 上下文压缩后恢复账本

- [x] `pg-agent-core` 新增 `context/read_ledger.rs`，从 append-only 会话日志中的成功 `developer.file.read` 结果重建有界账本（最多 12 个文件、1800 字符）。
- [x] `compress_session` / `compress_session_with_spec` 在压缩检查点之后注入 `File read ledger` 系统消息，包含路径、短 hash、已读范围、总行数与读取原因。
- [x] 压缩提示词明确保留文件路径、行范围、file hash、结论与待交付事项；重启后仍可从持久会话日志恢复账本。
- [x] 员工提示词更新：大文件先 `developer.code.search` / `rg` 定位再分段读；复用 `file_hash` / `read_ranges`；仅未覆盖范围、文件变化或压缩后需要恢复时重读。

## 验证

- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo test --locked --package pg-agent-core`
- [x] `cargo test --locked --package graphite-company`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`

## 进度记录

- 2026-12-31：实现 `offset/limit` 流式分段读取、SHA-256 文件指纹与读取账本；压缩后从会话日志恢复账本；移除 AgentLoop 默认步数上限，重复/失败保护改为纯提示。
