# [DOC-092] 工具搜索排序、MCP 纳入与元数据优化 TODO

> 状态：[进行中]
> 目标：吸收 Pi、Codex、DeepSeek Harness 的延迟工具发现实现，提升 `tool_search` 的排序质量、MCP 工具覆盖、结果协议和元数据生成；保留单步搜索自动加载、权限复检和会话级加载记录。
> 相关：[DOC-089 工具 Schema 与搜索](33-TOOL-SCHEMA-SEARCH-TODO.md)、[DOC-090 类型化工具与向量记忆](34-TYPED-TOOLS-VECTOR-MEMORY-REVIEW-TODO.md)

## 1. BM25 分词与多字段排序

- [x] `pg-tool-search`：去掉 `tokenize` 的全局去重，保留词频；name / keywords / category / text 分字段建模，仅文本字段参与 BM25 长度归一化
- [x] `pg-tool-search`：排序改为 `exact > covered_terms > score > name`；名称归一化支持 `.` / `__` 分隔和本地后缀精确匹配；保留完整工具名精确匹配快路径
- [x] `pg-tool-search`：英文 stop words、简单复数词干、缩写边界 camelCase 拆分；CJK 仅对 CJK/假名/谚文使用单字+二元组，其他非 ASCII 字母作为完整词保留
- [x] `pg-tool-search`：递归索引参数 schema（`$ref`/`$defs`、`properties`、`items`、`anyOf`/`oneOf`/`allOf`），并索引 `meta.guidance`
- [x] 测试：多字段权重、coverage 优先、精确名/后缀名、name 命中高于 description 多次提及、Unicode/复数/stop words、递归 schema、已加载过滤

## 2. 已加载工具与搜索协议

- [x] `tool_search`：候选过滤已加载 deferred 工具；无未加载命中时返回 `already_loaded` 提示；只把新加载工具写入 session
- [x] `tool_search`：`limit` 严格校验 1..20（拒绝 0 或越界），不再静默 clamp
- [x] `tool_search`：结果预览补充 category、required 参数和 guidance 摘要，帮助模型下一步选择
- [x] `CompanyDispatcher`：搜索路径直接消费 `resolved` specs 引用，避免每次搜索 clone 全部 deferred specs；减少可见性检查中的重复构建

## 3. 元数据与提示词

- [x] `tool_meta`：新增按工具集合汇总 deferred category 的有界摘要，供系统提示和 `tool_search` 说明使用
- [x] `prompt.rs`：`tool_search` 提示改为由 `ToolMeta`/MCP/plugin 前缀动态生成，不再硬编码分类列表；MCP 提示说明可通过 `tool_search` 搜索服务器与工具名
- [x] `tool_search` 描述补充 MCP/plugin 延迟发现说明和常见名称示例

## 4. MCP 工具纳入统一延迟目录

- [x] 公司侧新增 `McpTool` 包装，把 `McpToolBridge` 工具注册进 `CompanyToolRegistry`，`ToolMeta` 为 Deferred + category `mcp` + server 关键词 + guidance
- [x] `CompanyRuntime` 在员工具备 `company.mcp.use` 且 bridge 非空时挂载 MCP 工具目录；员工聊天和后台消息 worker 移除外层 `McpToolDispatcher` 包装，保留 `AuditMcpDispatcher` 审计
- [x] `tool_search` 可搜索 `mcp.<server>.<tool>` / `mcp__<server>__<tool>` / 工具名后缀，搜索命中后按统一权限与审批链路执行
- [x] 测试：MCP 工具默认不出现在可见 specs；`tool_search` 可发现并加载；加载后通过统一 registry 执行；无 `company.mcp.use` 不注册；审计仍记录 `mcp.tool.call`

## 5. 性能与后续演进

- [x] 按工具目录版本缓存 BM25 索引：`ToolSearchIndex` 预构建文档，`CompanyDispatcher` 按完整 resolved specs 快照复用（最多 8 份 LRU），插件安装或 MCP 热重载导致 specs 变化时自然失效重建
- [x] 目录回归测试：全部 deferred 工具可按精确名发现，形象/成员/消息/记忆/部门/项目优先级/GitHub/技能市场/插件安装/终端/任务匹配/项目登记及自然语言完整请求等代表性中英文查询命中预期工具
- [x] 评测集与评测 harness：38 条真实请求离线检索指标（top-1/top-8 均 100%）固化在 `company_dispatcher_tests.rs`；`employee/chat/tool_search_eval_tests.rs` 真实模型评测覆盖搜索触发率、top-1/top-8、无效参数、步数与 token；`deepseek-flash`、`qwen3.8-flash`、`glm-5.3-flash` 三个当前模型均完成 10 例评测
- [x] 混合检索：`pg-tool-search` 支持 `TextEmbedder` 与 `ToolSearchIndex::new_with_embedder`，BM25 与 embedding 余弦融合（0.75/0.25），`graphite-company` 接入本地 `HashEmbedder`；38 条标注查询 BM25 与混合检索 top1/top8 均为 38/38

## 6. 验证与交付

- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] 定向测试：`pg-tool-search` 9 项、`graphite-company` 的 `tool_search`/MCP/prompt 相关用例通过；`graphite-company` 全量 467 通过、2 个既有 Windows hook 测试失败（已修复为平台适配 hook 输出，全量测试通过）
- [x] 重新构建并覆盖安装 `graphite-company` / `pg-employee`（仅公司应用）

## 进度记录

- 2026-12-30：创建 DOC-092，按 Pi/Codex/DeepSeek Harness 的对比结论拆分搜索排序、MCP 统一目录、元数据提示词和后续性能评测四阶段。
- 2026-12-30：完成第一阶段核心优化：`pg-tool-search` 改为分字段 BM25（name/keywords/category/text）、coverage-first + exact 排序、stop words/复数词干/缩写拆分/Unicode 词分组、递归 schema（`$ref`/`items`/`anyOf`/`oneOf`/`allOf`）与 guidance 索引、已加载过滤；`tool_search` 限制严格校验、结果增加 category/required/guidance 和 `already_loaded`；`CompanyDispatcher` 拆分到 `company_dispatcher.rs` 并复用 resolved specs 引用；提示词按 `ToolMeta`/MCP/plugin 前缀动态生成分类摘要；MCP 工具通过 `McpTool` 注册为统一 Deferred 目录并可搜索加载，员工聊天与后台 worker 移除 `McpToolDispatcher` 外包装，保留 `AuditMcpDispatcher` 审计。验证：fmt、行数（799 文件）、workspace clippy、定向测试通过；全量 graphite-company 467 通过 + 2 个既有 hook 测试失败；release 构建并覆盖安装公司应用。索引缓存与真实模型评测留在第 5 节后续。

- 2026-12-30：新增 `ToolSearchIndex` 预构建索引与 `CompanyDispatcher` 目录快照缓存（完整 resolved specs 作为 key，8 份上限），插件/MCP 工具目录变化时自动失效；补充索引复用测试。

- 2026-12-30：新增公司工具目录搜索回归测试 `company_dispatcher_tests.rs`，覆盖全部 deferred 工具精确名发现与 12 组代表性中英文查询。

- 2026-12-30：MCP 服务器 instructions 纳入对应 MCP 工具的搜索 guidance（`McpToolBridge::instructions_for`），提示词分类摘要补充 MCP 服务器名（最多 6 个），扩大服务器领域词的可发现性。

- 2026-12-30：挂载 MCP 工具时改为向现有 `CompanyToolRegistry` 注册 `McpTool`，员工对话/后台 worker 不再因附加 MCP bridge 重复加载插件目录。

- 2026-12-30：扩充自然语言查询回归用例（项目优先级调整、部门广播、工作记忆、技能市场、GitHub issue、终端、招聘、任务匹配），全部命中预期工具；插件工具补充 `plugin`/`插件` 关键词。

- 2026-12-30：`pg-tool-search` 引入 `unicode-normalization` 做 NFC 归一化，工具名匹配与分词统一处理组合重音字符，补充分音字符等价回归测试。

- 2026-12-30：`tool_search` 预览折叠多余空白，查询参数说明补充工具名/MCP 线名/服务器名示例，并补充预览和 limit 校验单测。

- 2026-12-30：`conflict_cleanup_tests` 的 hook 输出命令改为平台适配（Unix `printf`，Windows PowerShell `-EncodedCommand`），修复既有 Windows hook 测试失败，`graphite-company` 全量测试通过。

- 2026-12-30：建立 38 条真实请求检索评测集（`retrieval_metrics_on_labeled_real_requests`）：优化前 top1 12/38 (31.6%)、top8 36/38 (94.7%)；发现类别共享 metadata 无法区分同类工具动作词，改为逐工具动作关键词/guidance 后 top1 38/38 (100%)、top8 38/38 (100%)，并固化断言。

- 2026-12-30：新增可选真实模型评测 `employee/chat/tool_search_eval_tests.rs`（`#[ignore]`，需本地 OpenAI 兼容端点，`GRAPHITE_EVAL_MODELS=... cargo test ... -- --ignored --nocapture`）。`qwenwork/deepseek-flash` 首轮 10 例：deferred 搜索触发 7/8、top1 7/8、top8 7/8、无搜索场景 2/2、无效参数 0、平均 3.2 步、平均输入 21.6K/输出 501 token（约 52 秒）；未触发场景为“给这个任务找一个最合适的负责人”，模型未调用 tool_search。`qwenwork/qwen3.8-flash` 部分运行（前 6 例）deferred 搜索触发 5/5、top1/top8 5/5、无效参数 0。

- 2026-12-30：继续实测 `qwenwork/qwen3.8-flash`；本地端点单次响应较慢，完整 10 例命令两次分别在 60s 警告后超时（240s/300s）。第一次中止前 6 例中 5 个 deferred 触发搜索且 top1/top8 5/5；第二次中止前 7 例中搜索触发 6/7、top1/top8 5/7，任务匹配用例模型搜索词偏向 member 且未命中 task.match，显示模型查询词质量存在明显波动。`qwenwork/glm-5.3-flash` 尚未完成评测。

- 2026-12-30：复现“任务匹配负责人未触发 tool_search”用例：加 `GRAPHITE_EVAL_FILTER/TRACE` 追踪后，相同输入下 `deepseek-flash` 实际先调 `company.task.query` 再调 `tool_search`，成功加载 `company.task.match` 排第一；此前直接回答属于模型采样波动、测试输入缺少具体任务信息以及评测 mock 返回空数据的组合影响，不是本地 `tool_search` 加载链路故障。已将任务匹配评测用例改为带具体任务标题的请求，并保留过滤/事件追踪开关。

- 2026-12-30：借鉴 ZCode，为 `tool_search` 增加 `select:<name>[,<name>...]` 精确批量加载语法：支持 MCP 线名归一化、按请求顺序去重、忽略不存在项、不受 limit 截断、过滤已加载工具并回报 `already_loaded`；`TOOL_NOT_LOADED` 错误改为提示 `select:{name}`。

- 2026-12-30：按 ZCode 建议完成两项补齐：1）`pg-tool-search` 支持 `select:<name>[,<name>...]` 精确批量加载（MCP 线名归一化、顺序去重、跳过已加载、不受 limit 截断）；2）员工系统提示在“可用工具”后增加未加载 deferred 工具公告，列出准确工具名与短摘要（最多约 4000 字符，超出提示继续用 tool_search），并说明 `select:` 语法；聊天与后台消息 worker 均排除已加载工具。

- 2026-12-30：按 ZCode 建议实测：系统提示公告后，`deepseek-flash` 对“整理工具搜索评测报告负责人”请求先调 `company.task.query`，随后 `tool_search` 查询 `company.task.match 匹配候选负责人`，top1 命中 `company.task.match`，并成功继续调用目标工具；系统提示 token（估算）由约 1070 增至 2183（新增未加载 deferred 工具名称+摘要公告）。
- 2026-12-30：完成 `qwenwork/glm-5.3-flash` 全量 10 例真实模型评测：deferred 8 例搜索触发 7/8、top1 6/8、top8 7/8、无搜索场景 2/2、无效参数 0、平均 2.90 步、平均输入 18,385 / 输出 264 token（75.3 秒，无错误）；未命中项为“给所有在职员工广播一条通知”（未调用 tool_search）与“辞退一名员工”（先加载 `company.member.query` 而非 `company.member.dismiss`）。
- 2026-12-30：完成 `qwenwork/qwen3.8-flash` 全量 10 例真实模型评测（426.1 秒）：deferred 8 例搜索触发 8/8、top1 7/8、top8 8/8、无搜索场景 2/2、无效参数 0、平均 3.10 步、平均输入 21,481 / 输出 651 token；唯一 top1 未命中为“辞退一名员工”（先加载 `company.member.query` 后加载 `company.member.dismiss`，top8 命中）。至此当前使用的三个模型评测全部完成。
- 2026-12-30：实现并评估 BM25 + embedding 混合检索：`pg-tool-search` 新增 `TextEmbedder` 与 `ToolSearchIndex::new_with_embedder`，将归一化 BM25 与语义余弦按 0.75/0.25 融合，语义-only 候选阈值 0.2；`graphite-company::CompanyDispatcher` 缓存索引接入 `pg_memory::HashEmbedder`，38 条标注查询 BM25 与混合检索 top1/top8 均为 38/38。评测 harness 修复与扩充：`top1` 判定区分 `select:` 依赖加载顺序（目标命中即可）与普通搜索（rank=1）；默认重复采样 2 次（`GRAPHITE_EVAL_REPEATS`），新增 top8/top1/无效参数/无搜索阈值断言；用例扩至 16 条（12 deferred + 4 no-search）；对全部工具参数做 schema 校验（`pg-tool-runtime::validate_json`）并委托真实 preflight；`deepseek-flash` 扩展集（16 例，`GRAPHITE_EVAL_REPEATS=1`）通过：12/12 搜索触发、12/12 top1/top8、无搜索 4/4、无效参数 0、平均 3.38 步、平均输入 20,538 / 输出 602 token（103.7 秒）。
- 2026-12-30：压缩固定上下文开销：延迟工具公告改为按分类列出工具名（移除逐工具摘要，上限 4000→2400 字符），精简 `developer.*` 与 `tool_search` 描述；实测「你好」`input_tokens` 6123→5656（`system_tokens` 2183→1442，`tools_tokens` 4307→3945）。
