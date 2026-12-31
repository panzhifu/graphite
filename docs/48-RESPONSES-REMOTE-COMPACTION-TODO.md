# [DOC-104] Responses 远程压缩接入 TODO

> 状态：已实现
> 目标：在 OpenAI / Azure / Bedrock / Vertex 等 Responses 后端上使用服务端 `compaction_trigger` + 不透明 checkpoint 压缩上下文；不支持的 provider 或远程压缩失败时继续使用本地摘要压缩。
> 相关：[DOC-103 Agent 循环预算](47-AGENT-LOOP-BUDGET-AND-STALL-TODO.md)、[DOC-041 Agent 核心](09-AGENT_CORE.md)、[DOC-102 文件读取账本](46-READ-LEDGER-UNBOUNDED-LOOP-TODO.md)

## 1. 能力与协议

- [x] `ModelAdapter` 新增 `supports_remote_compaction()`（默认 `false`）与 `remote_compact(&ModelRequest)`（默认返回不支持错误）。
- [x] 新增 `RemoteCompaction { kind, id, encrypted_content }`、`RemoteCompactionKind::{Compaction, ContextCompaction}` 与 `RemoteCompactionResponse { compaction, usage }`，从 `pg-agent-core` 导出。
- [x] `OpenAiResponsesConfig` 新增 `remote_compaction: bool`；`ModelProviderConfig::into_adapter` 在 `api == "openai-responses"` 时按后端识别启用：
  - OpenAI：provider `openai` 或 endpoint `api.openai.com`；
  - Azure：provider 含 `azure` 或 `openai.azure.` / `cognitiveservices.azure.` / `aoai.azure.` / `azure-api.` / `azurefd.` / `windows.net/openai`；
  - Bedrock：provider 含 `bedrock` 或 endpoint `bedrock-mantle.` / `bedrock-runtime.`；
  - Vertex/GCP：provider 含 `vertex` / `vertex-ai` / `gcp` / `google-cloud` 或 endpoint `aiplatform.googleapis.com`。
- [x] `OpenAiResponsesAdapter::remote_compact` 构造原请求并在 `input` 末尾追加 `{"type":"compaction_trigger"}`，解析响应中恰好一个 `compaction` 或 `context_compaction` item（要求非空 `encrypted_content`，接受可选 `id`），并返回用量。
- [x] 远程压缩 item 在后续 Responses 请求中原样回放到 `input`（`compaction` / `context_compaction` 类型、可选 `id`、`encrypted_content`）。

## 2. 会话存储与投影

- [x] `SessionEvent::Compaction` 增加字段 `remote: Option<RemoteCompaction>`（不再写兼容属性，始终序列化 `null` 或对象）；`summary` 同时保存确定性可读摘要，供非 Responses provider 降级使用。
- [x] 新增 `Message::RemoteCompaction`；`compress_session_with_spec_mode(..., use_remote_checkpoint)` 在启用远程压缩且 checkpoint 存在时投影不透明 item，否则投影 `<compacted-summary>` 可读摘要；文件读取账本照常注入。
- [x] `AgentLoop::build_request` 与上下文压力估算按 `model.supports_remote_compaction()` 选择投影；token 计量与其它协议适配器（OpenAI-compatible/DeepSeek、Anthropic、Google）对不透明 item 提供安全的不可读占位说明。
- [x] `AgentLoop::compact_if_needed` 优先调用远程压缩：成功写入 `Compaction { remote: Some(...), summary: deterministic, .. }` 并计入远程压缩 usage；失败记录告警后回退现有本地 LLM 摘要/确定性摘要流程。

## 3. 测试与验证

- [x] `openai_responses`：远程 item 回放、`compaction_trigger` 请求构造、checkpoint 解析（成功、`context_compaction`、缺失/重复/空内容拒绝）。
- [x] `provider`：OpenAI / Azure / Bedrock / Vertex 能力识别与通用 provider 不启用。
- [x] `context`：远程/本地投影切换、`remote` 字段始终序列化与 JSON 往返。
- [x] `loop_engine`：远程压缩成功保存 checkpoint 并回放、仅保留 `first_kept_seq` 之后尾部；远程失败回退本地摘要。
- [x] 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-agent-core`、`cargo test --locked --package graphite-company`。

## 进度记录

- 2026-12-31：创建 DOC-104，确定接入 Responses 远程压缩能力、会话 checkpoint 存储与本地摘要回退方案。
- 2026-12-31：完成实现：`ModelAdapter` 远程压缩接口、`OpenAiResponsesAdapter` `compaction_trigger` 请求与 `compaction` / `context_compaction` 解析及 opaque item 回放、provider/base_url 能力识别（OpenAI/Azure/Bedrock/Vertex）、`SessionEvent::Compaction.remote` 始终序列化存储（不保留旧日志兼容属性）、远程/本地投影切换与失败回退本地摘要；同步更新 `docs/09-AGENT_CORE.md` 与文档索引。
- 2026-12-31：验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（840 文件，最大 800）、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --package pg-agent-core`（129 lib + 37 + 10 + 6 + 2 通过）、`cargo test --locked --package graphite-company`（544 passed / 3 ignored）。

- 2026-12-31：按“不保留旧数据兼容”清理：删除 `SessionEvent::Compaction.remote` 的 serde 兼容属性与 `MessageBus` 旧库 `ALTER TABLE` 兼容代码；手动迁移本机数据并备份到 `~/.local/share/graphite-migrations/loop-budget-remote-compaction-20261231-103119/`（`agent_company.db` 新增 `company_messages.task_id`、创建 `company_employee_auto_turns`（含 `tokens`/`wall_ms`）、`company_department_grants`、`company_failure_reports` 及索引；现有 3 条消息/3 条投递/1 条员工等级记录保留，`PRAGMA integrity_check` 为 ok；扫描 18 个会话 JSONL，0 条 compaction 事件需要迁移）。
- 2026-12-31：release 构建并覆盖安装本机 `AppData/Local/Programs/GraphiteCompany/{graphite-company,pg-employee}.exe`、`GraphiteEditor/graphite-editor.exe`、`GraphiteMindmap/graphite-mindmap.exe`，与 `target/release` 哈希一致；旧二进制备份到上述迁移目录。验证：fmt、文件行数（840 文件，最大 800）、workspace clippy、`pg-agent-core` 测试、`graphite-company` 544 passed / 3 ignored。
