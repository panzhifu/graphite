# [DOC-073] 第二阶段 TODO：工具目录与宿主适配器拆分

> 状态：[第一阶段]（工具目录、分发接口与画布/插件工具已迁入宿主；Agent 核心已无 pg-model 依赖；独立构建验收待补）
> **后续更新（2026-12-26）**：本页记录的第二阶段拆分已被 [DOC-080](adr/0011-unified-tool-runtime.md) 的统一工具运行时取代。`pg-agent-core` 只保留 `ToolDispatcher`；`pg-tool-api` 为纯契约；`pg-tool-runtime` 为唯一注册表与管线；`pg-agent-canvas-host` 仅作为画布工具包（`CanvasToolkit` + `CanvasPort`）；三端 `runtime.rs`、工作流工具、开发者工具与协作工具均已迁移。
> 目标：按 [DOC-070](18-TARGET_ARCHITECTURE.md) §10 阶段 2，把工具目录与分发从 Agent 循环中拆开，把画布端口、工作流桥接移到宿主适配器；保留模型、会话和取消机制。

## 1. 边界

- 工具目录只保存稳定描述（名称、参数、风险），不保存 `Document`、GPUI、数据库或当前会话状态。
- Agent 循环只消费目录描述与调用结果，不直接拥有画布端口。
- 宿主适配器负责把工具调用接到画布命令、插件和工作流。
- 无工具时发给模型的工具列表必须为空。
- 保持现有工具行为、审批、ABAC、事件与历史路径不变。

## 2. 当前盘点

| 位置 | 当前职责 | 迁移方向 |
| --- | --- | --- |
| `crates/pg-agent-core/src/tool.rs` | `ToolDispatcher` 接口 | 仅保留无上下文的工具分发契约 |
| `apps/graphite-editor/src/workspace/agent/canvas_tools.rs` | 画布工具实现（已移入宿主） | 保留在宿主适配器 |
| `apps/graphite-editor/src/workspace/agent/plugin_tools.rs` | 插件工具实现（已从 Agent 核心移入宿主） | 保留在宿主适配器 |
| `apps/graphite-editor/src/workspace/agent/port.rs` 与同目录 `tool.rs` | `CanvasPort` / `ToolContext`（宿主本地） | 保留在宿主适配器 |
| `crates/pg-agent-core/src/loop_engine.rs` | Agent 循环与工具分发接口 | 只依赖工具目录/分发接口 |
| `crates/pg-agent-core/src/subagent.rs` | 子 Agent 复用循环的分发器 | 保持模型、会话、取消 |
| `apps/graphite-editor/src/workspace/agent/runtime.rs` | `Port`、`CheckedQuery`、`base_tools` | 宿主装配入口 |
| `apps/graphite-editor/src/workspace/agent/workflow_executors.rs` | 工作流工具桥接 | 宿主适配器 |

## 3. 实施清单

### 3.1 工具目录

- [x] 新增 `crates/pg-tool-api`
- [x] 抽出 `ToolSpec` / `ToolRisk`
- [x] 新增 `ToolCatalog`，重名保留首次绑定
- [x] `pg-app` 宿主 `ToolRegistry` 使用 `ToolCatalog`
- [x] `pg-tool-api` 单元测试：重名拒绝、稳定排序、upsert 覆盖
- [x] 编辑器通过 `HostTools` 将 `ToolCatalog` 的描述交给 Agent 循环
- [x] 为“无工具时模型工具列表为空”补测试（`no_tools_reaches_model_as_empty_list`）

### 3.2 工具分发与 Agent 循环

- [x] 定义 `ToolDispatcher` 接口，与 `ToolRegistry` 解耦
- [x] `AgentLoop` 只依赖 `ToolDispatcher`，不依赖具体注册表
- [x] 保留模型、会话、上下文压缩、取消与审批机制（现有测试通过）
- [x] `LocalSubAgentSpawner` 复用同一分发接口（已无画布上下文参数）

### 3.3 画布端口与画布工具

- [x] `CanvasPort` 移到宿主适配器（`apps/graphite-editor/src/workspace/agent/port.rs`）
- [x] `canvas_tools.rs` 移到宿主侧（`apps/graphite-editor/src/workspace/agent/canvas_tools.rs`）
- [x] `ToolContext` 的画布访问只出现在宿主适配器
- [x] 原生插件工具从 `pg-agent-core` 移到 `pg-app` 宿主
- [x] 宿主继续复用 `CommandEngine`、ABAC、插件校验和文档历史

### 3.4 工作流桥接

- [x] `workflow_executors` 的工具桥接位于 `pg-app` 宿主适配器
- [x] 工作流只通过注入的工具接口调用，不直接依赖 Agent 循环
- [ ] 关闭工具时工作流只运行无需工具步骤

### 3.5 独立构建与验收

- [ ] 单画布构建：不依赖 Agent 工具目录
- [ ] 纯 Agent 构建：无画布、无工具时工具列表为空
- [ ] 独立工具宿主：不依赖窗口、画布和 Agent 循环
- [x] 正常依赖树检查：`cargo tree -p pg-agent-core` 不含 `pg-model`
- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] 相关 crate 测试（`pg-agent-core` 34、`pg-app` 220 passed，2 ignored）

## 4. 验收记录

| 日期 | 项目 | 证据 | 结果 |
| --- | --- | --- | --- |
| 2026-12-25 | 初始依赖审计 | 初始发现 `pg-agent-core` 持有 `CanvasPort`、画布工具与插件工具；已列入迁移清单 | 完成 |
| 2026-12-25 | 工具目录 crate | `crates/pg-tool-api`：`ToolSpec` / `ToolRisk` / `ToolCatalog` + 3 个单元测试 | 完成 |
| 2026-12-25 | ToolRegistry 接入目录 | `pg-app` 宿主 `ToolRegistry` 使用 `ToolCatalog` 拒绝重名 | 完成 |
| 2026-12-25 | 工具分发接口 | `pg-agent-core::tool::ToolDispatcher`；`AgentLoop` 持有 `Box<dyn ToolDispatcher>` | 完成 |
| 2026-12-25 | 插件工具迁移 | `apps/graphite-editor/src/workspace/agent/plugin_tools.rs`；`pg-agent-core` 不再导出插件工具 | 完成 |
| 2026-12-25 | 画布工具迁移 | `apps/graphite-editor/src/workspace/agent/canvas_tools.rs`；`pg-agent-core` 不再导出画布工具 | 完成 |
| 2026-12-25 | 无工具验收 | `no_tools_reaches_model_as_empty_list` | 完成 |
| 2026-12-25 | 画布端口/画布工具迁移 | `CanvasPort`、`ToolContext`、`canvas_tools` 已迁入 `pg-app`；`pg-agent-core` 不再依赖 `pg-model` | 完成 |
| 2026-12-25 | 依赖边界验证 | `cargo tree -p pg-agent-core --edges normal` 仅含 `pg-error` / `pg-tool-api` 等，不含 `pg-model` | 通过 |

## 5. 相关文档

- [18-TARGET_ARCHITECTURE.md](18-TARGET_ARCHITECTURE.md) §4、§6、§10
- [14-BRANCH_STRATEGY.md](14-BRANCH_STRATEGY.md)
- [02-ARCHITECTURE.md](02-ARCHITECTURE.md)
- [20-PHASE1_MOVE_OPERATION.md](20-PHASE1_MOVE_OPERATION.md)
