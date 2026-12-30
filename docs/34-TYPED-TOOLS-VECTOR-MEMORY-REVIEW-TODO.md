# [DOC-090] 类型化工具、Tokio 文件锁、向量记忆与代码审阅 TODO

> 状态：[已实现]
> 目标：参考 Grok Build 重写 Graphite 工具契约与运行时；用 Tokio 实现文件操作锁；为员工记忆引入向量检索栈；借鉴 Zed 但聚焦轻量编辑和代码查看/审阅；同时接入前序调研中值得借鉴的循环、权限、插件市场和提示词机制。
> 相关：[DOC-089 工具 Schema 与搜索](33-TOOL-SCHEMA-SEARCH-TODO.md)、[DOC-088 项目审阅](32-PROJECT-FILE-REVIEW-TODO.md)、[DOC-086 Token 优化](30-TOKEN-OPTIMIZATION-TODO.md)

## 1. 类型化工具系统（重构全部工具）

参考 `reference/grok-build/crates/common/xai-tool-runtime`、`xai-tool-types`、`xai-grok-tools-api`。

- [x] `pg-tool-runtime::Tool<C>` 改为泛型非对象安全 trait：
  - `type Args: DeserializeOwned + JsonSchema + Send`
  - `type Output: Serialize + Send`（可选契约 trait）
  - `description(&self, ctx: &ListToolsContext) -> ToolDescription` / 参数 Schema 由 `schemars::schema_for!(Args)` 生成
  - `execute(&self, ctx, call, args: Args) -> AgentResult<Output>`，消除工具内部的 `serde_json::Value` 手工解析
- [x] 新增对象安全 `ToolDispatch` / `ToolDyn` 边界：运行时只存类型擦除后的 dispatch；JSON 编解码只发生在边界，参数反序列化/输出序列化统一错误映射
- [x] 新增 `ListToolsContext`：会话、actor、项目/工作区、权限、profile 等；工具可按轮次动态描述和 `should_list(ctx)` 过滤
- [x] 新增 `ToolCapabilities`：`read_only`、`destructive`、`scope`（company/canvas/plugin/...）、`concurrency`（Sequential/ParallelSafe）、`timeout_ms`、`exposure` 等；移除散落在宿主代码里的工具能力判断
- [x] 合并/收敛已有 `ToolSpec.meta`，保持模型下发字段仅 `name/description/parameters`
- [x] 全部生产工具入口重写为 `type Args / type Output` + `schemars::JsonSchema`（tool trait 不再接收/返回 `Value`）：
  - 公司工具：asset/avatar/code/department/document/github/member/memory/message/permission/plugin/task/task_pr/skill/shell/terminal/sandbox/worktree
  - 画布工具：`pg-agent-canvas-host`（canvas_tools/movement/collaboration/plugin_tools）
  - 工作流工具：company/editor/mindmap 三处 workflow_tools
  - 动态插件工具：由 manifest JSON Schema 生成类型边界校验
- [x] 领域 helper 内部清理为类型化字段访问：公司/画布/工作流工具直接匹配类型化 Args，删除 `serialize_args` 与手工 `Map<String, Value>` 参数解析
- [x] `pg-tool-search` 索引改为直接消费类型化工具元数据，补齐 camelCase/`__`/`-` 拆分、精确名称快路径

## 2. Grok Build 其他优先借鉴项

- [x] 工具流式输出：`ToolStream`（Progress + Terminal），公司聊天 UI 展示长任务进度
- [x] Agent 循环：
  - [x] 中途插话统一 `<user_query>` 封装与未完成任务提醒
  - [x] 结构化取消/结束分类（stalled/error/cancel/max_steps/context_overflow）
  - [x] before_turn / after_turn hook 载荷
  - [x] 两阶段压缩和“不拆开 ToolCall/ToolResult 边界”的压缩切分
- [x] 权限规则引擎：路径 glob、Bash 命令拆分/wrapper 分析、env/exec 风险、fail-closed 转 Ask、规则来源与 folder trust
- [x] 技能/插件市场安全：相对路径 canonicalize 防越界、来源身份、SHA/分支固定、trust、索引优先/文件系统回退
- [x] Hooks：PreToolUse/PostToolUse 生命周期、matcher、deny/ask/改写输入/额外上下文、信任与 fail-open/fail-closed 区分
- [x] 工作流：确定性脚本限制、journal 重放、pause/complete/cancel 和 host-call 预算
- [x] 提示词/规则/Skills 发现：AGENTS.md/rules 层级、gitignore、来源优先级、ignore/disabled/插件限定名

## 3. Tokio 文件操作锁（不保留旧实现兼容）

参考 `reference/grok-build/crates/codegen/xai-grok-tools/src/implementations/editor_infra/file_operation_lock.rs`。

- [x] 工作区新增 `tokio` 依赖（`sync`/`rt` 等必要特性），新增基于 Tokio 的文件锁管理器
- [x] 支持按路径共享锁 + 全局独占锁；FIFO 队列并防止独占锁饥饿；取消/项目清理自动释放
- [x] 替换 `project_files.rs` 及 `code_tool.rs` 的读写保存锁/并发路径，不保留旧锁兼容层
- [x] 并发测试：多 Agent 同时读写不同/相同文件、独占修改、取消后无幽灵锁

## 4. 员工记忆向量栈

参考高星开源记忆项目（已克隆到 `reference/memory/`）：Mem0、Graphiti、Cognee、Letta 等。

- [x] 新增向量存储与检索层（纯 Rust）：Embedding trait/客户端、向量索引（SQLite 存储 blob/JSON + cosine 检索）、混合检索（BM25/关键词 + 向量分数融合）
- [x] 配置与降级：优先调用配置的 OpenAI-compatible `/embeddings` 端点；无 API/离线时使用本地确定性哈希 n-gram 向量回退，保证测试与离线可用
- [x] 记忆检索时按 key/version/text_hash 增量生成并缓存向量；模型/维度变化自动失效重建
- [x] 预算裁剪、MMR 选择接入最终上下文并补充 query expansion（已提供 MMR 工具函数）
- [x] 公司记忆工具与 `Knowledge` 注入使用混合检索；保留已核实/未核实、归档、权限、审计边界
- [x] 记忆项目克隆完成并整理可借鉴点（提取/图谱/时间/去重/压缩/检索融合）

### 已克隆记忆项目可借鉴点

- **Mem0（71k★）**：ADD-only 单次提取、entity linking、语义 + BM25 + 实体多路融合、时间感知检索。
- **Graphiti（34k★）**：时序上下文图谱、事实有效期与来源追踪、语义 + 关键词 + 图遍历混合检索。
- **Cognee（34k★）**：ECL（Extract/Cognify/Load）认知管道、图 + 向量 + 关系联合存储、可选本地模型。
- **Letta（26k★）**：有状态 Agent、分层 memory blocks 与持久化会话记忆。
- 当前 Graphite 第一阶段已落地本地 hash embedding、OpenAI-compatible embedding 接口、SQLite 向量缓存、混合评分与 MMR 工具；图/实体链接、时序图谱与 LLM 抽取留作后续。

## 5. 代码查看与审阅（借鉴 Zed，轻量编辑）

参考 Zed 的编辑/审阅交互，但 Graphite 定位是代码查看与审阅优先，主要编辑由 Agent 完成，人工只做轻量修改。

- [x] 项目右侧面板以查看/审阅为主：
  - [x] 文件内容默认只读审阅视图 + 行号 + “审阅模式/轻量编辑”切换
  - [x] 文件树快速筛选、只读行号、基础语法色调、跳转行/内容搜索
  - [x] 文件级/仓库级 Diff 审阅：文件统计、按 hunk 上一处/下一处导航、二进制/大文件降级
  - [x] 轻量编辑：单文件编辑、保存/还原、未保存保护、外部修改冲突提示（复用 SHA-256 + 审计）
  - [x] 明确边界：不做完整 IDE，复杂编辑交给 Agent 工具
- [x] 借鉴 Zed 的轻量审阅体验：行号、soft-wrap（编辑模式）、行/内容定位、保存/外部变更检测、审阅模式只读切换；命令面板/选区/括号匹配不做（轻量审阅边界）
- [x] 用项目文件锁保证人工保存与 Agent 编辑不并发覆盖

## 6. 验证与交付

- [x] 更新 DOC-090 索引与进度
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] 定向 crate 测试 + 关键集成测试
- [x] 构建并覆盖安装 `graphite-company`、`pg-employee`（编辑器/导图不更新）

## 进度记录

- 2026-12-30：创建 DOC-090 TODO 并登记索引。
- 2026-12-30：克隆高星记忆项目到 `reference/memory/{mem0,graphiti,cognee,letta}`（Mem0 58M、Graphiti 12M、Cognee 190M、Letta 231K，均为 shallow clone）。
- 2026-12-30：工具运行时升级为类型化契约：`Tool<C>::Args: DeserializeOwned + JsonSchema`、`Output: ToolResult`、对象安全 `ToolDispatch`/`ToolAdapter`、`ListToolsContext`（动态 description/should_list）、`ToolCapabilities`（read_only/destructive/scope/concurrency/timeout/cancel/streaming）、`NullableField`、schemars 生成 schema；公司、画布、工作流、插件工具全部改到新 trait。
- 2026-12-30：新增 Tokio 文件锁（`pg-tool-runtime::file_lock`：per-path Semaphore + 全局 RwLock，支持阻塞封装与并发测试），接入 `project_files.rs`、`code_tool/files.rs`、`code_tool/patch.rs`（patch 使用全局独占锁）。
- 2026-12-30：新增 `pg-memory` 向量栈（HashEmbedder 本地离线、OpenAiEmbedder、SQLite 向量缓存、版本/文本哈希失效、cosine 检索、MMR 工具、混合评分函数）；`Knowledge` 增加 semantic scorer，员工知识检索使用 `agent-company/memory_vectors.sqlite` 混合检索；支持环境变量 `GRAPHITE_EMBEDDING_BASE_URL/MODEL/API_KEY/DIMENSION` 切换远程 embedding，失败时回退词法检索。
- 2026-12-30：项目审阅面板默认只读审阅模式（行号、注释弱化、4000 行预览上限），显式“编辑”进入轻量编辑，保存后回到审阅模式；保留 Diff 视图与 SHA-256 审计。
- 2026-12-30（第二轮）：
  - `pg-tool-search`：补齐 camelCase/`__`/`_`/`-`/`.` 标识符拆分与精确名称快路径。
  - 工具流式进度：新增 `ToolProgress`、`ToolStreamItem`/`terminal_only`/`with_progress`；loop 转发 `ToolProgress` 事件；Shell/Terminal 工具发出进度；公司聊天工具卡片实时显示进度。
  - Agent 循环：中途插话使用 `<user_query>` 封装与未完成任务提醒；`ContextOverflow` 结束分类；`TurnHook` before/after_turn 载荷；两阶段压缩 + 不拆分 ToolCall/ToolResult 边界。
  - 权限规则：`pg-shell::permission_rules`（路径 glob、Bash 分段/wrapper/inline-shell 递归、env/exec 风险、fail-closed Ask、provenance、folder trust）及 `.graphite/permissions.json` 接入 Shell/文件写入。
  - 技能市场：资源根目录 canonicalize 越界防护、`SkillSource::identity()`、分支/checksum 校验路径。
  - 新增 `pg-hooks`（Pre/PostToolUse、matcher、信任、deny/ask/改写输入/额外上下文、fail-open）并接入公司模块。
  - 工作流：`WorkflowSession` JSON journal 导出/恢复、暂停后继续、预算校验。
  - 提示词/规则/Skills：`instruction_discovery`（AGENTS.md/规则链、gitignore、来源信任、Skills 优先级/禁用/插件限定名）。
  - 记忆：MMR 重排接入 `Knowledge` 最终结果、`expand_query` 查询扩展、向量缓存失效。
  - 代码审阅 UI：文件树筛选、只读行号、定位行/内容搜索、基础语法色调、Diff hunk 导航与变更统计。
  - 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、workspace clippy `-D warnings`、workspace 测试全部通过（graphite-company 458）。
- 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、workspace clippy `-D warnings`、workspace 测试全部通过（graphite-company 454）。已构建并覆盖安装 `graphite-company` / `pg-employee`；编辑器与导图未更新。
- 2026-12-30（第三轮）：完成工具领域 helper 的类型化清理：`shell/terminal/github/worktree/workflow/avatar/member/project/skill_market/sandbox/memory/code/task` 全部直接消费 `Args` 结构体，移除生产路径的 `serialize_args`、`Map<String, Value>`、`check_keys`/`required_str` 手工解析；DOC-090 全部完成。
- 2026-12-30（第四轮）：完成技能画布硬切换：本机 5 个旧技能文档从 `company_documents.graphite` 迁移到 `company_skills.graphite`（备份于 `~/.local/share/graphite-migrations/company-update-20261230-095253/`），删除 `skill_store` 文档画布回退、旧文档格式分支与旧画布卸载路径，新增无回退回归测试；保留运行期旧兼容代码的测试夹具仅用于验证序列化字段。
