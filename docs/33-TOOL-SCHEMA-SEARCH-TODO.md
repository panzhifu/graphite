# [DOC-089] 工具 Schema 统一、搜索重构与循环加固 TODO

> 状态：[已实现]
> 目标：统一工具 schema 与宿主元数据；取消标准模式隐藏和调试模式；用 BM25 单步 `tool_search` 替换旧的 `company.tool.search` `action=search/load` 协议；把插件工具并入统一工具目录和搜索；加固 Agent 循环的错误收尾、截断工具调用和进度控制。
> 相关：[DOC-080 统一工具运行时](adr/0011-unified-tool-runtime.md)、[DOC-081 公司分层权限](adr/0012-company-permission-hierarchy.md)、[DOC-086 Token 优化](30-TOKEN-OPTIMIZATION-TODO.md)、[DOC-088 项目审阅](32-PROJECT-FILE-REVIEW-TODO.md)

## 背景与问题

- 现有 `ToolSpec` 只有 `name / description / parameters / risk`，暴露策略、类别、关键词、guidance、并发/超时等元数据分散在 `CompanyToolMode`、`DEFERRED_TOOL_NAMES`、`prompt.rs` 和插件 runtime 中。
- `CompanyToolMode::Standard` 隐藏 17 个有权限的工具，`company.tool.search` 只搜索 27 个手写延迟工具，模型无法发现/调用成员、消息、终端、记忆管理等工具。
- 旧 `company.tool.search` 使用 `action=search/load` 两段协议和朴素 any-token substring 匹配，无评分/limit/参数字段索引，且 `company_loaded_tools` 按员工永久累积。
- 插件工具通过单独的 `PluginToolDispatcher` 叠在工具目录之外，没有统一的 exposure/搜索元数据。
- Agent 循环缺少 transient retry、`finish_reason=length` 截断保护、无进展停止和错误 turn 收尾。

## 目标设计

### 统一 Schema

- `ToolSpec` 增加 `meta: ToolMeta`（`#[serde(skip)]`，不下发模型）：
  - `exposure: ToolExposure`：`Direct` 或 `Deferred`，无 `Hidden`，无 `Full/Standard` 调试模式
  - `category`、`keywords`（中英文搜索词）、`concurrency`、`timeout_ms`、`guidance`
- 模型协议仍只发 `name`、`description`、`parameters`；`risk` 仅用于宿主权限/策略，不进入模型 JSON
- 公司工具通过 `company_tool_meta(name)` 单一元数据目录声明 exposure/category/keywords/concurrency/timeout/guidance；删除 `CompanyToolMode::allows/deferred` 和 `DEFERRED_TOOL_NAMES`
- 所有原 17 个隐藏工具改为 Direct 或 Deferred，权限仍由 profile/capability 决定

### 新搜索协议

- 新增 `crates/pg-tool-search`：BM25 索引工具名（`.`/`_` 分词）、category、keywords、description、参数属性名+描述；中文 bigram/unigram；默认 limit 8，最大 20
- 工具名改为 `tool_search`，参数仅 `{query, limit?}`；删除旧 `company.tool.search` 和 `action=search/load`
- 搜索命中自动激活延迟工具（返回 `{loaded, tools}`，下次请求下发完整 schema）；无需二次 load
- 新增 `SessionEvent::ToolsLoaded`；加载状态按会话/分支记录，删除 `company_loaded_tools` 运行时持久化
- 系统提示词由工具目录元数据生成有界类别摘要与 guidance，不再手写 `if has(...)` 工具段

### 插件工具统一

- `PluginToolDescriptor` / manifest 增加可选 `exposure`、`category`、`keywords`、`guidance`、`concurrency`、`timeout_ms`
- 插件工具并入 `CompanyToolRegistry` 统一注册（不再是独立 `PluginToolDispatcher` 包装层），共享 exposure/tool_search/权限/审计
- 保留 `company.plugin.use` 能力门控和 `plugin.tool.call` 审计

### Agent 循环加固

- 模型响应记录 stop reason；`length/max_tokens` 场景不执行可能截断的工具调用，返回可恢复 ToolResult
- 错误也写 `TurnEnd` 并发送事件；新增无进展/步数预算停止
- 工具调用错误分类与结构保留；为超时/并发元数据预留并接入

## 实施任务

- [x] 在 `pg-tool-api` 增加 `ToolMeta` / `ToolExposure` / `ToolConcurrency` / `ToolSchema` 与校验，`ToolSpec` 携带 `meta`
- [x] 新增 `crates/pg-tool-search`（BM25 + 中英文分词 + 参数索引 + 单元测试）
- [x] 新增公司工具元数据目录，删除 `CompanyToolMode` 隐藏逻辑、`DEFERRED_TOOL_NAMES` 和旧 `company.tool.search`
- [x] 实现单步 `tool_search` 自动加载，新增 `SessionEvent::ToolsLoaded`，移除 `company_loaded_tools` 读取/写入，更新 `prompt.rs`
- [x] 扩展插件 manifest/descriptor 元数据，把插件工具注册进 `CompanyToolRegistry`，更新设置页/测试
- [x] 循环加固：错误 TurnEnd、stop reason 截断保护、无进展/步数停止
- [x] 删除 `ai.tool_mode` 设置项、配置字段与标准/完整模式分支，并手动迁移现有 `~/.config/graphite/config.json`
- [x] 更新文档索引 DOC-089，并运行 fmt、行数检查、workspace clippy、定向测试、构建并安装公司软件

## 进度记录

- 2026-12-30：创建 DOC-089 TODO。
- 2026-12-30：完成统一工具 schema（`ToolMeta`/`ToolExposure`/`ToolConcurrency`，`risk`/`meta` 不进入模型 JSON）、新增 `pg-tool-search` BM25（中英文分词与参数索引）、删除 `CompanyToolMode`/`DEFERRED_TOOL_NAMES`/旧 `company.tool.search`、实现单步 `tool_search` 自动加载和 `SessionEvent::ToolsLoaded`（移除 `company_loaded_tools` 持久化）。
- 2026-12-30：插件 manifest/descriptor 增加 exposure/category/keywords/guidance/concurrency/timeout 元数据，插件工具通过 `PluginTool` 并入 `CompanyToolRegistry`（共享 tool_search/能力门控/审计），删除 `PluginToolDispatcher` 包装层。
- 2026-12-30：Agent 循环默认步数预算设为 60、增加 `Stalled`/`Error` 收尾、length 截断工具调用不执行返回可恢复 `TOOL_CALL_TRUNCATED` 结果、非取消错误也写 `TurnEnd`，OpenAI/DeepSeek/Anthropic/Google/Responses 适配器解析 stop reason；设置页移除工具模式；`AiConfig` 的旧 `ai.tool_mode` 字段也已彻底删除（手动备份并迁移本机 config.json）。
- 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、workspace clippy `-D warnings`、pg-tool-api / pg-tool-search / pg-tool-runtime / pg-agent-core / pg-agent-canvas-host / pg-model / pg-plugin-host / pg-wasm / pg-config / graphite-company / graphite-company-model / pg-employee / pg-shell 测试通过。
