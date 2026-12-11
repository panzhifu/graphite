<div align="center">
  <img src="assets/graphite-icon.svg" alt="Graphite 图标" width="128" height="128" />
</div>

# Graphite

Graphite 是一个基于 Rust 与 GPUI 的原生桌面画布底座，面向流程图、思维导图、知识图谱、AI Agent 编排画布等场景。它提供节点、连线、相机、历史、工程存储与统一运行时 API；业务差异通过开放节点模型、插件和 Agent 工具逐步扩展。

> 定位：不是某个具体业务软件，而是可二次开发的画布内核。

## 当前能力

### 画布与交互

- 无限画布与点阵背景
- 相机平移、缩放、缩放到内容
- 节点创建、移动、编辑、删除
- 节点连线与自动端口方向
- 中英文界面与主题切换

### 工程与历史

- 撤销与重做
- 多文档 / 多标签页状态
- `.pg.json` 工程保存与打开
- 统一配置与文件日志

### 平台与扩展

- 开放节点模型：`NodeTypeId(String) + payload`
- `pg-runtime`：命令总线、事件总线、只读快照与撤销重做
- Agent 核心运行时与对话面板
- 版本化工程文件格式

## 快速开始

仓库自带 `rust-toolchain.toml`，使用 `rustup` 时会自动选择所需工具链。

运行桌面应用：

```bash
cargo run
```

运行运行时基础设施测试：

```bash
cargo test -p pg-runtime
```

检查运行时 crate：

```bash
cargo check -p pg-runtime
```

检查单文件行数上限（800 行）：

```bash
python -I scripts/check_file_lines.py
```

## 架构概览

工作区按职责拆分为多个 crate：

| crate | 职责 |
| --- | --- |
| `pg-geometry` | 纯几何计算 |
| `pg-model` | 图数据结构 |
| `pg-camera` | 相机与坐标变换 |
| `pg-render` | GPUI 渲染 |
| `pg-shortcuts` | 快捷键与输入动作 |
| `pg-history` | 撤销重做 |
| `pg-error` | 统一错误类型 |
| `pg-config` | 配置管理 |
| `pg-i18n` | 多语言 |
| `pg-log` | 文件日志与脱敏 |
| `pg-storage` | 工程文件读写 |
| `pg-agent-core` | Agent 会话、工具与模型适配 |
| `pg-runtime` | 画布运行时、命令总线、事件总线 |
| `pg-app` | GPUI 应用装配层 |

核心边界：

```mermaid
flowchart TD
    UI[UI / Agent / Plugin] --> API[CanvasApi]
    API --> CMD[CommandBus]
    CMD --> DOC[Document]
    DOC --> EVT[CanvasEvent]
```

`pg-runtime` 是二次开发的推荐入口。外部调用者通过 `CanvasApi` 执行 `CanvasCommand`，查询只读 `GraphSnapshot`，订阅 `CanvasEvent`，不直接访问 `Graph` 或 GPUI 内部类型。

## 运行时示例

```rust
use pg_geometry::Point2D;
use pg_model::{DEFAULT_NODE_SIZE, NodeTypeId, TextPayload};
use pg_runtime::{CanvasApi, CanvasCommand};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut api = CanvasApi::default();
    api.create_document();

    api.execute(CanvasCommand::AddNode {
        kind: NodeTypeId::text(),
        position: Point2D::new(0.0, 0.0),
        size: DEFAULT_NODE_SIZE,
        payload: TextPayload::new("hello").to_value(),
    })?;

    let snapshot = api.snapshot().expect("active document");
    assert_eq!(snapshot.nodes.len(), 1);
    Ok(())
}
```

## 二次开发路线

当前已经提供：

- `NodeTypeId(String) + payload` 的开放节点模型
- `pg-runtime` 的命令执行、事件订阅、只读快照与撤销重做
- `pg-app` 已迁移到运行时：UI 写入走 `CanvasCommand`，读取走运行时查询
- Agent `ToolRegistry` 基础设施
- 版本化工程文件读写
- 统一错误与日志基础设施

下一步路线：

1. 增加 `NodeTypeRegistry` 与默认节点渲染注册
2. 把画布能力注册为 Agent 工具
3. 引入编译期插件
4. 评估 WASM 插件边界

## 文档索引

- [架构设计](docs/ARCHITECTURE.md)
- [API 设计原则](docs/API_PRINCIPLES.md)
- [画布 API](docs/CANVAS_API.md)
- [数据结构设计](docs/DATA_STRUCTURES.md)
- [错误处理](docs/ERROR_HANDLING.md)
- [日志设计](docs/LOGGING.md)
- [扩展设计](docs/EXTENSIBILITY.md)
- [平台设计](docs/PLATFORM_DESIGN.md)
- [Agent 核心](docs/AGENT_CORE.md)
- [文档状态约定](docs/STATUS_CONVENTIONS.md)

项目文档区分“当前实现”和“目标设计”。不要把 `[设计中]` 的接口当成当前已经可用的 API。

## 开发规范

修改代码前请阅读：

- [AGENTS.md](AGENTS.md)
- [AGENT.md](AGENT.md)
- [AI_WORKFLOW.md](docs/AI_WORKFLOW.md)

常用验证：

```bash
cargo fmt --all -- --check
python -I scripts/check_file_lines.py
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p <changed-crate>
```

## 许可

当前仓库以源码形式提供，第三方使用与分发方式待项目稳定后补充 LICENSE。
