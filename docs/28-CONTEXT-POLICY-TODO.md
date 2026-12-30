# [DOC-084] 上下文预算策略改造 TODO

> 状态：[已实现]  
> 目标：采用 DSH 自适应公式 + Pi 工程约束 + 软上限的混合上下文预算策略，替换当前固定字符/事件硬裁剪。  
> 相关：[09-AGENT-CORE.md](09-AGENT-CORE.md)、[17-COMPANY-PILOT.md](17-COMPANY-PILOT.md)、[25-TOOL_RUNTIME_TODO.md](25-TOOL_RUNTIME_TODO.md)

## 设计结论

```text
effectiveWindow = min(provider contextWindow, modelOverride/global softLimitTokens)

outputReserve = provider max_output_tokens（缺失时用配置值/默认值）
reserveTokens = max(
    16384,
    outputReserve + headroomTokens,
    ceil(projectedInputTokens * 0.15) 的安全留白按需限制输出
)

thresholdTokens = min(
    floor(effectiveWindow * thresholdRatio),
    effectiveWindow - reserveTokens
)

retainTokens = keepRecentTokens（默认 20000，可由模型覆盖）
```

- 触发：`projectedTokens > thresholdTokens`。
- 顺序：工具结果裁剪（8192/4096/1024）→ 重新测量 → 仍超阈值则 LLM 结构化 checkpoint 摘要 → 保留最近 `retainTokens` 原文。
- 模型切换：按目标模型窗口与 `max_output_tokens` 重新解析预算；必要时发请求前先压缩。
- 统计圆环与压缩决策使用同一套 `ContextPolicy` / `ContextSnapshot`。
- 溢出恢复：provider 报上下文溢出或输出因 length 截断时，最多压缩并重试一次。
- 配置：保留旧字段兼容读取；新增 `context` 策略配置与 `model_overrides`；本机配置备份后更新。

## 任务清单

### 0. 准备
- [x] 克隆 Codex 源码到 `/home/noke/Code/codex`（`openai/codex`，浅克隆进行中，网络较慢）。
- [x] 检查当前文档索引，登记 DOC-084。

### 1. 模型元数据
- [x] `pg-agent-core/model_info.rs` 增加 `ModelContextInfo { context_window, max_output_tokens }`，解析 `/models` 中的 `max_output_tokens` / `maxTokens` / `defaultMaxTokens` / `max_completion_tokens` / `max_output` / `outputTokenLimit`。
- [x] 保留 `resolve_model_context_window` 兼容接口；新增 `resolve_model_context_info` / `extract_model_context_info`。
- [x] `ContextWindowCache` 缓存完整 `ModelContextInfo`，新增不触发网络的 `peek`。
- [x] 单元测试：Magpie 样例中 `qwenwork/deepseek-flash` context=1,000,000、max_output=32,768。

### 2. 配置与策略解析
- [x] `pg-config` 新增 `ContextPolicyConfig` + `ContextModelOverride` + `ResolvedContextPolicy.for_model()`：
  - `soft_limit_tokens`（默认 128_000）
  - `threshold_percent`（默认 80）
  - `headroom_tokens`（默认 8_192）
  - `reserve_tokens`（默认 16_384）
  - `keep_recent_tokens`（默认 20_000）
  - `auto`（默认 true）
  - `model_overrides`（按 provider/model 精确覆盖）
- [x] `AppConfig` 接入 `context` 配置；保留旧 `ai.context_max_events/chars/keep_recent` 字段用于兼容读取。
- [x] `pg-agent-core` 新增 `ContextPolicy` / `ContextSpec` / `resolve_context_spec`：
  - 1M 窗口 + 32K output + 128K soft limit → effective=128K，reserve=40,960，threshold=87,040，retain=20,000；
  - 小窗口模型自动保留历史空间；soft_limit=0 禁用软上限。
- [x] 单元测试覆盖大模型、小窗口、无软上限和配置模型覆盖。

### 3. AgentLoop 集成
- [x] `AgentLoop` 增加 `with_context_spec`；保留旧 `context_budget` 回退。
- [x] 每步发请求前用 provider usage 锚点 + 尾部估算测量；压缩后锚点失效时回退投影估算。
- [x] 达到 `threshold_tokens` 时：
  - `compress_session` / `compress_session_with_spec` 始终对模型视图做工具结果头尾裁剪（8192/4096/1024，保留原 session 日志）；
  - 使用 LLM 生成结构化 checkpoint 摘要（Goal/Constraints/Progress/Key Decisions/Next Steps/Critical Context）；
  - 保留最近 `retain_tokens` 原文，写入 `SessionEvent::Compaction { summary, first_kept_seq, tokens_before }`；
  - 摘要失败回退确定性结构化摘要；摘要输入工具结果截断 2000 字符；摘要请求不带工具定义。
- [x] `compress_session` / `compress_session_with_spec` 优先使用最新 compaction 边界与 `<compacted-summary>`。
- [x] provider 上下文溢出类错误最多强制压缩并重试一次。
- [x] 单元测试：token policy 触发生成 checkpoint、下次请求包含摘要与尾部；工具结果序列化截断；checkpoint 投影。

### 4. 公司应用接入
- [x] 员工对话 / 后台 peer worker 从 `ContextWindowCache` 读取完整 `ModelContextInfo`，按 `ContextPolicyConfig::for_model` + `resolve_context_spec` 构造 `ContextSpec` 传给 `AgentLoop`。
- [x] 上下文统计 `context_snapshot_with_spec` 使用同一 `ContextSpec`：圆环按 `threshold_tokens`，明细显示有效窗口、阈值/保留量、模型窗口占比、本地裁剪预算。
- [x] 本机 `config.json` 备份并写入 `context` 配置（备份：`~/.local/share/graphite-migrations/context-policy-20261228-233337/config.json`）。
- [x] 设置页暴露 context 数值编辑：AI 设置页新增「上下文预算」分组（自动压缩、有效窗口软上限、压缩阈值百分比、输出预留余量、最小预留、保留最近原文），Workspace 与公司员工设置页共用 `context_settings.rs`，修改即持久化到 `config.json`（设置页说明模型窗口与最大输出 token 仍自动从 `/models` 读取，`model_overrides` 继续在 `config.json` 配置）。

### 5. 文档、验证、安装
- [x] 更新 `docs/09-AGENT-CORE.md`、`docs/17-COMPANY-PILOT.md`、`docs/25-TOOL_RUNTIME_TODO.md`、`GLOSSARY.md`、`docs/00-DOCUMENT_INDEX.md`。
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] 定向测试：pg-config、pg-agent-core、graphite-company、pg-app、graphite-mindmap。
- [x] `cargo build --locked --release --package graphite-company`，替换 `~/.local/bin/graphite-company` 并核对 sha256。

## 进度记录

- 2026-12-28：创建 TODO 文档，准备开始实现。
- 2026-12-28：完成模型元数据（max_output_tokens）、pg-config `context` 配置与覆盖合并、`ContextPolicy`/`ContextSpec` 解析与测试；完成 AgentLoop token 策略压缩（LLM 结构化摘要 + 失败回退）、`SessionEvent::Compaction`、工具结果裁剪、溢出强制压缩重试；完成公司员工对话/后台 worker 接入与上下文圆环/明细细化；写入本机配置备份。
- 完成文档更新、验证与 release 安装：fmt/check_file_lines/workspace clippy 通过；测试 pg-config 15、pg-agent-core 82+37+9+6+2、graphite-company 443、pg-app 234、graphite-mindmap 217；安装 sha256 `8c25a7a69d0cdfa70c44f41165531c0570f456e4ad9a75b692b2eba0116dde70`。
- 进行中：Codex 浅克隆（对象已接收，后台 `git checkout` 因网络约 10-20KB/s 仍在执行）。
- 2026-12-30：完成设置页 context 数值编辑：新增 `apps/graphite-company/src/context_settings.rs`，接入 Workspace AI 设置页与公司员工设置页 AI 页；修复 Workspace `save_preferences` 未持久化 `context` 的问题并补充保存/重载测试，员工设置持久化与后台消息 worker 同步更新；fmt、clippy、graphite-company 全量测试通过。
- 2026-12-30：上下文预算设置页改为显式表单：5 个数值输入 + `model_overrides` JSON 输入（解析校验），新增「保存上下文预算」「恢复默认」按钮与内联错误提示，仅在保存/恢复时写 `config.json`（不再每次按键持久化）；自动压缩开关保留；补充 `parse_policy` 单元测试（合法策略、范围错误、无效 JSON）。
