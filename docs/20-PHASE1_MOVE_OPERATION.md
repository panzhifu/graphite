# [DOC-072] 第一阶段迁移 TODO：移动操作收敛

> 状态：[第一阶段]（核心切片已完成，待扩展验收）
> 目标：按 [DOC-070](18-TARGET_ARCHITECTURE.md) §10 第一阶段，先把“移动节点”收敛为一份操作实现，再推广到其他操作。
> 范围：只迁移移动；不拆 crate、不改二进制格式、不做跨库业务历史。

## 1. 已确认的边界

- **操作落点**：`pg-model::operation`。`pg-interaction` 与编辑器宿主共用该模块。第二阶段已将画布工具迁至宿主，`pg-agent-core` 的依赖见 [DOC-073](21-PHASE2_TOOL_ISOLATION.md)。
- **唯一写入口**：移动操作只生成 `ResolvedCommand::SetTransform`，最终仍由宿主调用 `CommandEngine` 提交；不绕过插件校验、ABAC、事件和文档历史。
- **验收范围（先做）**：鼠标拖动 + Agent 工具调用。快捷键移动当前没有独立 action，工作流移动复用 Agent 工具，作为后续验证项。
- **回退方式**：停用新增绑定，保留原有授权校验；不双写、不转换文件。

## 2. 现有移动入口盘点

| 入口 | 当前位置 | 处理 |
| --- | --- | --- |
| 鼠标拖动（单选和多选） | `crates/pg-interaction/src/tool.rs::pointer_up` → `move_commands` | 迁移为调用 `pg_model::operation::plan_move_node` |
| Agent `canvas.move_node` | `apps/graphite-editor/src/workspace/agent/canvas_tools.rs::MoveNodeTool::execute` | 迁移为薄适配器，删除自己读尺寸/拼 `Transform2D` 的逻辑 |
| 分组自动适配 | `pg_model::group::append_fit_commands` | 保留为移动事务的补充命令，不纳入操作迁移 |
| Inspector / arrange / group 等 | 各自生成 `SetTransform` | 本阶段只登记，不迁移 |
| 撤销/重做 | `CommandEngine::undo` / `redo` + 文档 `UndoManager` | 复用，不新建历史栈 |

## 3. 实施清单

### 3.1 数据形状

- [x] 新增 `OperationId` 稳定 ID 类型
- [x] 新增 `MoveNodeRequest`（操作编号、目标文档、节点、预期版本、目标位置）
- [x] 新增 `MoveNodeOutcome` / `MoveNodePlan`（含回执所需的 `from` / `to` / `ReadSet`）
- [x] 新增 `MoveNodeError`（未知节点、错误文档、版本冲突、未知主体、权限拒绝）

### 3.2 操作实现

- [x] 在 `pg-model::operation` 实现 `plan_move_node`
- [x] 校验文档、节点、主体、写权限、节点版本
- [x] 零位移返回 `Unchanged`，不产生命令
- [x] 为成功/失败/零位移/版本冲突/权限拒绝补单元测试

### 3.3 调用方迁移

- [x] `pg-interaction::ToolState::pointer_up` 的 `MoveNodes` 分支使用 `plan_move_node`。子树移动随导图专用功能移出
- [x] 宿主 `MoveNodeTool` 改为薄适配器，删除重复尺寸逻辑
- [x] `pg-app::Port` 在 Agent 执行前注册 Agent 主体，保证操作层鉴权可用
- [x] `pg-interaction` 测试夹具补充 `Action::Write` 权限
- [x] 删除旧的 `MoveNodeTool` 尺寸/`Transform2D` 构造逻辑（同一波删除）

### 3.4 验证

- [x] `cargo fmt --all`
- [x] `cargo clippy -p pg-model --all-targets -- -D warnings`
- [x] `cargo clippy -p pg-interaction --all-targets -- -D warnings`
- [x] `cargo clippy -p pg-agent-core --all-targets -- -D warnings`
- [x] `cargo test -p pg-model`
- [x] `cargo test -p pg-interaction`
- [x] `cargo test -p pg-agent-core`
- [x] `cargo test -p pg-app`（直接依赖者）
- [x] 鼠标拖动：单节点移动保留尺寸、一个撤销单位
- [x] Agent `canvas.move_node`：同一目标位置、相同尺寸、可撤销
- [x] 零位移不写历史
- [x] 版本冲突返回 `StaleData` 安全错误
- [x] 无权限返回 `PermissionDenied` 安全错误
- [x] `canvas.query_graph` 重名注册修复（`register_canvas_tools_without_query` + `register_unique`）

### 3.5 本阶段暂不做（后续 TODO）

- [ ] 快捷键移动 action 与四入口完整验收
- [ ] 工作流 `workflow.tool` 移动验收（复用 Agent 工具，待独立用例）
- [ ] 相同操作编号幂等去重（需要宿主操作记录）
- [x] 工具目录与分发从 Agent 循环分离，画布端口与工作流桥接归属宿主。独立组合验收见 [DOC-073](21-PHASE2_TOOL_ISOLATION.md)
- [ ] 阶段 3：统一扩展与数据边界
- [ ] 阶段 4：业务历史与跨存储补偿
- [ ] 阶段 5：故障隔离与交付验证

## 4. 验收记录

| 日期 | 项目 | 证据 | 结果 |
| --- | --- | --- | --- |
| 2026-12-25 | 现有移动入口盘点 | `pg-interaction::tool::move_commands`、`pg-agent-core::MoveNodeTool` | 完成 |
| 2026-12-25 | 操作落点决策 | `pg-model::operation`，两调用方已依赖 `pg-model` | 完成 |
| 2026-12-25 | 统一操作实现 | `crates/pg-model/src/operation.rs`；`plan_move_node` + 6 个单元测试 | 完成 |
| 2026-12-25 | 调用方迁移 | `pg-interaction::tool`、`pg-agent-core::MoveNodeTool`、`pg-app::Port::new` | 完成 |
| 2026-12-25 | `canvas.query_graph` 重名注册 | `register_canvas_tools_without_query`、`ToolRegistry::register_unique`、`plugin_cannot_replace_checked_query` 测试 | 完成 |
| 2026-12-25 | 验证 | `cargo fmt --all -- --check`；`python -I scripts/check_file_lines.py`；`cargo clippy --workspace --all-targets -- -D warnings`；`cargo test -p pg-model -p pg-interaction -p pg-agent-core -p pg-app --quiet`（全部通过；pg-app 188 passed，2 ignored） | 通过 |

## 5. 相关文档

- [18-TARGET_ARCHITECTURE.md](18-TARGET_ARCHITECTURE.md) §4、§8、§10
- [02-ARCHITECTURE.md](02-ARCHITECTURE.md) §3–§4
- [05-CANVAS_API.md](05-CANVAS_API.md)
- [04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)
