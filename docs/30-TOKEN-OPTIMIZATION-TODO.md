# [DOC-086] Token 上下文优化 TODO

> 状态：[已实现]
> 目标：降低每轮请求的固定上下文开销，减少简单对话（如“你好”）的 token 占用，同时保留员工技能、记忆、工具能力并按需加载。
> 相关：[DOC-041 Agent 核心](09-AGENT_CORE.md)、[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-079 工具运行时](25-TOOL_RUNTIME_TODO.md)、[DOC-084 上下文预算](28-CONTEXT-POLICY-TODO.md)

## 基线（本机 GH-0003 / L1 / Standard）

- 供应商上报输入：4,452 tokens（模型窗口 1,000,000，压缩阈值约 87,040）
- 系统提示词：630
- 工具定义：2,614（16 个工具，schema 合计 10,421 字符）
- 对话消息：1,412
  - “你好”：约 10
  - 自身头像：约 256（已移除）
  - 自动注入知识参考：约 1,146
- 参考实现：DeepSeek Harness 的 skill catalog / `deferLoading` / MCP on-demand load；Codex 的 skill 目录 2% 上限与 `tool_search`；Pi 的分段系统提示词与动态工具加载；OpenCode 的 skill 摘要目录。

## 阶段 1：知识相关性过滤与缓存友好放置

- [x] `Knowledge::context` 支持仅按当前用户查询相关性注入（空查询/无命中不注入）
- [x] 公司知识源启用相关性过滤；知识参考价格、长度上限保持约束
- [x] 将临时知识参考移到当前用户消息之后，不再插入 `messages[1]`，保护已有历史前缀
- [x] 更新通用知识/协作测试，覆盖无命中不注入、命中只注入相关项

## 阶段 2：Skill 目录化与按需加载

- [x] 员工技能不再把完整 Markdown 正文自动注入每轮上下文，改为紧凑目录摘要（skill_id、标题、加载提示）
- [x] 新增只读工具 `company.skill.load`（能力 `company.document.read`），按 skill_id 读取完整技能文档
- [x] 员工对话提示词增加按需加载技能说明（仅工具可见时）
- [x] 更新知识/技能测试：目录摘要进入上下文，完整正文通过工具加载

## 阶段 3：Standard 工具按需加载

- [x] Standard 模式隐藏低频工具，仅暴露核心工具与 `company.tool.search`
- [x] 新增 `company.tool.search`（action=search/load）：搜索延迟工具，加载后在下一步请求中暴露完整 schema
- [x] 延迟工具包括：项目维护（register/update/archive/delete/clone）、GitHub、记忆管理/查询、任务匹配、部门查询等
- [x] 保持 Full 模式与权限能力校验不变；加载后的工具仍走统一能力与审批管线
- [x] 工具列表顺序保持稳定：核心按名排序，延迟工具按加载顺序追加
- [x] 更新公司工具测试，覆盖初始隐藏、搜索、加载、执行与 Full 模式

## 阶段 4：提示词与文档收尾

- [x] 精简员工提示词中已由工具 schema 表达的重复说明；补充 `company.tool.search` 指引
- [x] 更新 `docs/09-AGENT-CORE.md`、`docs/17-COMPANY-PILOT.md`、`docs/25-TOOL_RUNTIME_TODO.md`、`docs/00-DOCUMENT_INDEX.md`
- [x] 运行 `cargo fmt --all -- --check`
- [x] 运行 `python -I scripts/check_file_lines.py`
- [x] 运行 `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] 运行受影响包测试：`pg-agent-core`、`pg-canvas-ui`、`graphite-company`、`pg-app`、`graphite-mindmap`

## 进度记录

- 2026-12-29：创建 TODO 文档并登记 DOC-086，开始按阶段实施。

- 2026-12-29：完成阶段 1：`Knowledge::with_context_query_filter(true)` 支持相关性过滤（空查询/无命中不注入），公司知识源启用；知识参考改为追加在最近用户消息之后，不再插入 `messages[1]`；补充无命中与放置顺序测试。
- 2026-12-29：完成阶段 2：技能 Knowledge 条目只保留目录摘要（skill_id、标题、加载提示），新增 `company.skill.load` 只读工具按需读取本人已分配技能的完整 Markdown，提示词补充条件说明；知识/技能测试通过。
- 2026-12-29：完成阶段 3：Standard 工具模式新增 `company.tool.search`，延迟加载项目维护/GitHub/记忆/任务匹配/部门查询等 11 个工具；GH-0003 L1 初始可见工具从 16 个 / 10,421 JSON 字符降至 8 个 / 4,375 字符；加载工具按加载顺序追加，Full 模式和权限/审批校验保持不变。
- 2026-12-29：完成阶段 4：提示词条件说明与工具模式设置文案更新，文档同步；验证：fmt、文件行数、workspace clippy、pg-agent-core（含 knowledge/collaboration 测试）、graphite-company 433 通过（3 ignored）、pg-canvas-ui、pg-app、graphite-mindmap 定向测试通过。

- 2026-12-30：四个阶段全部完成，文档状态归档为已实现。
- 2026-12-30：压缩固定上下文开销：系统提示的延迟工具公告按分类仅列工具名（去逐工具摘要），精简 `developer.*` / `tool_search` 工具描述；实测「你好」请求 `input_tokens` 6123→5656（系统提示 2183→1442，工具定义 4307→3945）。
