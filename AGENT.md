# [DOC-002] Graphite Agent 阅读与执行规范

本文件给 AI Agent 使用。  
在开始修改 Graphite 代码前，先按下面顺序阅读文档，并按 `docs/11-AI_WORKFLOW.md` 的规范执行。

> 未经用户明确授权，禁止使用 Computer Use（`computer-use`）技能及其操作工具。分发任务时须同步此限制，详见 [开发规则](AGENTS.md#computer-use-使用权限)。

## 1. 必读文档

1. `AGENTS.md`
   - 项目开发规则
   - 测试规则
   - Clippy / fmt 规则
   - crate 职责边界

2. `AGENT.md`
   - Agent 阅读与执行规范总入口

3. `docs/02-ARCHITECTURE.md`
   - workspace 结构
   - crate 依赖关系
   - 当前实现状态

4. `docs/04-API_PRINCIPLES.md`
   - 公共 API 设计原则
   - 命名规范
   - 稳定性与兼容性规则
   - 架构禁令

5. `docs/05-CANVAS_API.md`
   - 画布 API 设计
   - Document / Command / Query / Event / Viewport 等 API 分组
   - 插件和 Agent 调用画布的标准方式

6. `docs/01-PLATFORM_DESIGN.md`
   - 平台化总方案
   - 命令 / 事件 / 运行时设计（`pg-runtime` 已删除，现由 `pg-model::CommandEngine` 承担）
   - 插件系统设计
   - 多类型节点设计
   - 存储格式升级路线

7. `docs/03-DATA_STRUCTURES.md`
   - 几何与图模型数据结构
   - 当前不变量
   - 持久化格式

8. `docs/09-AGENT_CORE.md`
   - Agent 核心运行时

9. `docs/11-AI_WORKFLOW.md`
   - pstack 适配后的开发规范
   - skill / principle / playbook 使用方式

10. `docs/14-BRANCH_STRATEGY.md`
   - 在一个工作区内协作，按包选择应用
   - [工作区和接入清单](docs/22-WORKSPACE_APPS.md)中的产品目录、模型归属和节点内容契约
   - 参考项目管理（`reference/` 目录检查与项目清单）

按任务追加阅读：

- 修改画布 API：`docs/05-CANVAS_API.md`
- 修改数据结构或工程格式：`docs/03-DATA_STRUCTURES.md`
- 修改 SQLite 存储或元数据索引：`docs/12-SQLITE_STORAGE.md`
- 修改错误处理：`docs/06-ERROR_HANDLING.md`
- 修改日志：`docs/07-LOGGING.md`
- 新增节点类型、插件、Agent 工具：`docs/08-EXTENSIBILITY.md`
- 判断文档中的实现状态：`docs/10-STATUS_CONVENTIONS.md`
- 工作区协作或管理参考项目见 [DOC-052](docs/14-BRANCH_STRATEGY.md)
- 导图分支、布局和手势见 [DOC-064](docs/23-MINDMAP.md)
- 公司应用见 [员工画布](docs/16-EMPLOYEES.md)、[试用库](docs/17-COMPANY-PILOT.md) 和 [工作台设计](docs/12-AGENT_COMPANY_WORKBENCH.md)

## 2. 已安装 Skills

项目级 skills 在：

```text
.agents/skills/
```

Claude Code 项目级注册入口在：

```text
.claude/skills/
```

`.claude/skills/<name>/SKILL.md` 是 `.agents/skills/<name>/SKILL.md` 的真实副本。
不要使用符号链接或 junction，新版 Claude Code 会跳过它们。
新增、删除或重命名 skill 后，必须同步更新 `.claude/skills/` 中的副本。

非平凡任务必须先使用：

```text
/pstack-poteto-mode
```

按任务类型使用：

```text
/pstack-architect
/pstack-feature
/pstack-bug-fix
/pstack-refactoring
/pstack-verification
/pstack-prove-it-works
/pstack-no-comments
/pstack-fix-root-causes
/pstack-boundary-discipline
/pstack-type-system-discipline
/pstack-migrate-callers
/pstack-tdd
/pstack-benchmark-checklist
/pstack-correct
/pstack-show-me-your-work
/pstack-figure-it-out
/pstack-blast-radius
/pstack-no-prose
/pstack-how
/pstack-why
/pstack-recall
/pstack-todo-first
```

## 3. 修改前检查

修改代码前必须确认：

- 本次修改属于哪个 crate
- 是否涉及公共 API
- 是否涉及数据格式
- 是否涉及插件或 Agent 可见接口
- 是否需要同步更新文档
- 是否涉及数据迁移。日常运行只读写新格式，禁止旧格式回退、自动转换和双写。旧数据通过独立的一次性工具显式迁移，保留原件与可恢复备份，逐项核对并报告失败。新格式内的未知内容须原样保留

如果涉及公共 API，必须先阅读：

```text
docs/04-API_PRINCIPLES.md
docs/05-CANVAS_API.md
docs/01-PLATFORM_DESIGN.md
```

## 4. 编码约束

- `pg-app` 只做 UI 组合和交互状态，不写复杂业务逻辑
- 通用几何和文档逻辑分别放在 `pg-geometry`、`pg-model`。产品业务留在 `apps/`，应用可复用独立模型库，入口之间不互相依赖
- 节点内容按 [DOC-074](docs/22-WORKSPACE_APPS.md) 的方案 B 接入，旧设计中的业务载荷示例不作为当前接口
- 动作与工具映射放在 `pg-interaction`
- 配置读写放在 `pg-config`
- 工程存储放在 `pg-storage`
- 错误类型放在 `pg-error`
- 历史操作放在 `pg-history`
- 日志放在 `pg-log`
- Agent 核心放在 `pg-agent-core`（见 `docs/09-AGENT_CORE.md`）
- 文档内核 `pg-model` 不依赖 UI
- 插件和 Agent 不接收 GPUI 内部类型

## 5. API 变更约束

公共 API 变更必须满足：

- 不暴露内部可变引用
- 不暴露 GPUI 内部类型给插件或 Agent
- 写操作走命令总线
- 查询 API 只读
- 变化通过事件通知
- 新增字段带 `serde(default)`
- 新增 trait 方法提供默认实现
- 数据格式带 `schema_version`
- 错误用 `AppResult<T>` 或明确 `Option<T>`

## 6. 验证顺序

修改 Rust 文件后：

```bash
cargo fmt --all
cargo clippy --locked --package <changed-crate> --all-targets -- -D warnings
cargo test --locked --package <changed-crate>
```

涉及多个 crate 或公共 API：

```bash
cargo fmt --all -- --check
python -I scripts/check_file_lines.py
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --package <changed-crate> --package <direct-dependent-crate>
```

单个 Rust 源文件不得超过 800 行。超限时按职责拆分模块。

不要默认运行：

```bash
cargo test --locked --workspace
```

除非用户明确要求、发布前、或跨 crate 大范围重构。

## 7. 文档维护

以下变更必须同步更新文档：

| 变更 | 文档 |
| --- | --- |
| 新增公共 API | `docs/05-CANVAS_API.md` 或对应专项文档 |
| API 设计原则变化 | `docs/04-API_PRINCIPLES.md` |
| 文档状态标签或写法变化 | `docs/10-STATUS_CONVENTIONS.md` |
| crate 依赖变化 | `docs/02-ARCHITECTURE.md` |
| 数据结构变化 | `docs/03-DATA_STRUCTURES.md` |
| 错误类型或错误码变化 | `docs/06-ERROR_HANDLING.md` |
| 日志级别、target 或脱敏变化 | `docs/07-LOGGING.md` |
| 扩展点或插件路线变化 | `docs/08-EXTENSIBILITY.md` |
| Agent 能力变化 | `docs/09-AGENT_CORE.md` |
| 平台架构变化 | `docs/01-PLATFORM_DESIGN.md` |
| 开发流程变化 | `docs/11-AI_WORKFLOW.md` |
| SQLite 元数据或存储变化 | `docs/12-SQLITE_STORAGE.md` |
| 应用目录、包名或依赖边界变化 | [工作区指南](docs/22-WORKSPACE_APPS.md) |
| 分支策略或参考项目清单变化 | `docs/14-BRANCH_STRATEGY.md` |

## 8. 用户协作偏好

- 使用中文沟通
- 大方向先讨论，确认后再实现
- 用户偏好直接推进，但涉及架构级改动要先给方案
- 按任务指定的工作树、分支和授权范围操作 Git，提交、集成与推送分别遵循任务安排
- 不要频繁反问环境细节，优先查看仓库和文档
