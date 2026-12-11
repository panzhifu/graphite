# ProGraph Agent 阅读指南

本文件给 AI Agent 使用。  
在开始修改 ProGraph 代码前，请先按下面顺序阅读文档。

## 1. 必读顺序

1. `AGENTS.md`
   - 项目开发规则
   - 测试规则
   - Clippy / fmt 规则
   - crate 职责边界

2. `docs/ARCHITECTURE.md`
   - 当前 workspace 结构
   - crate 依赖关系
   - 当前实现状态

3. `docs/API_PRINCIPLES.md`
   - 公共 API 设计原则
   - 命名规范
   - 稳定性与兼容性规则
   - 架构禁令

4. `docs/CANVAS_API.md`
   - 画布 API 设计
   - Document / Command / Query / Event / Viewport 等 API 分组
   - 插件和 Agent 调用画布的标准方式

5. `docs/PLATFORM_DESIGN.md`
   - 平台化总方案
   - `pg-runtime` 设计
   - 插件系统设计
   - 多类型节点设计
   - 存储格式升级路线

6. 按任务阅读专项文档
   - Agent：`docs/AGENT_CORE.md`
   - 数据结构：`docs/DATA_STRUCTURES.md`
   - 配置与日志：查看 `crates/pg-config`、`crates/pg-log` 和 `docs/ARCHITECTURE.md`

## 2. 修改前检查

修改代码前必须确认：

- 本次修改属于哪个 crate
- 是否涉及公共 API
- 是否涉及数据格式
- 是否涉及插件或 Agent 可见接口
- 是否需要同步更新文档
- 是否需要迁移旧数据

如果涉及公共 API，必须先阅读：

```text
docs/API_PRINCIPLES.md
docs/CANVAS_API.md
docs/PLATFORM_DESIGN.md
```

## 3. 编码约束

- `pg-app` 只做 UI 组合和交互状态，不写复杂业务逻辑
- 纯逻辑放在 `pg-geometry`、`pg-model`、`pg-camera`
- 配置读写放在 `pg-config`
- 工程存储放在 `pg-storage`
- 错误类型放在 `pg-error`
- 历史操作放在 `pg-history`
- 日志放在 `pg-log`
- Agent 核心放在 `pg-agent-core`
- 渲染层 `pg-render` 不修改业务数据
- 输入层 `pg-shortcuts` 不持有业务数据

## 4. API 变更约束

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

## 5. 验证顺序

修改 Rust 文件后：

```bash
cargo fmt --all
cargo clippy -p <changed-crate> --all-targets -- -D warnings
cargo test -p <changed-crate>
```

涉及多个 crate 或公共 API 时：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p <changed-crate> -p <direct-dependent-crate>
```

不要默认运行：

```bash
cargo test --workspace
```

除非用户明确要求、发布前、或跨 crate 大范围重构。

## 6. 文档维护

以下变更必须同步更新文档：

| 变更 | 文档 |
| --- | --- |
| 新增公共 API | `docs/CANVAS_API.md` 或对应专项文档 |
| API 设计原则变化 | `docs/API_PRINCIPLES.md` |
| crate 依赖变化 | `docs/ARCHITECTURE.md` |
| 数据结构变化 | `docs/DATA_STRUCTURES.md` |
| Agent 能力变化 | `docs/AGENT_CORE.md` |
| 平台架构变化 | `docs/PLATFORM_DESIGN.md` |

## 7. 当前平台方向

ProGraph 正在从“画布应用”演进为“基础画布平台”。

目标架构关键词：

```text
稳定核心
命令总线
只读查询
事件观察
节点类型注册
插件扩展
Agent 工具化
版本化存储
```

## 8. 用户协作偏好

- 使用中文沟通
- 大方向先讨论，确认后再实现
- 用户偏好直接推进，但涉及架构级改动要先给方案
- 提交推送使用 jj 工作流
- 不要频繁反问环境细节，优先查看仓库和文档
