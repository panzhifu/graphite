# [DOC-010] Graphite 基础画布平台设计

> 状态：目标设计 [设计中]
> 三套系统的独立使用与组合见 [DOC-043](adr/0007-independent-modules.md)，完整目标架构见 [DOC-070](18-TARGET_ARCHITECTURE.md)。
> 目标：把 Graphite 从单功能画布应用升级为可二次开发的基础画布平台。
>
> **架构变更（`ebd8e28`）**：画布内核已整体重构（`pg-model::CommandEngine`、ABAC、CRDT、`pg-wasm` 等），旧 `pg-runtime` / `pg-render` / `pg-camera` / `pg-agent-core` / `pg-i18n` 已删除，Dock / 多标签页 / Agent 面板等旧 UI 已移除（此后 `pg-agent-core` 已重建完成，多语言能力由 `pg-app::i18n` 以 TOML 文件重新实现）。本文件中的"当前能力 / 当前起点"等小节写于重构前，仅作历史记录；当前实现状态见 [02-ARCHITECTURE.md](02-ARCHITECTURE.md) 和 [10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md)。
> 下文第 5–19 节使用的设计词汇对应新架构如下：

| 本文件旧设计词汇 | 当前实现 |
| --- | --- |
| `pg-runtime` / `CommandBus` | `pg-model::CommandEngine` |
| `CanvasCommand` | `ResolvedCommand` + `Transaction` |
| `CanvasEvent` | `EventLog` / `Event` + `InverseOp` |
| `CanvasApi` | `CommandEngine` + `Document::query_*` |
| `NodeTypeId(String)` | `KindId`（UUID）+ `ComponentSchema` |
| `GraphSnapshot` | `DocumentSnapshot` / `NodeView` |
| `pg-render::NodeRenderer` | `RenderDescriptor` |
| `.pg.json` 工程 | `.graphite` 二进制快照 |

> 相关文档：[05-CANVAS_API.md](05-CANVAS_API.md)、[03-DATA_STRUCTURES.md](03-DATA_STRUCTURES.md)、[06-ERROR_HANDLING.md](06-ERROR_HANDLING.md)、[07-LOGGING.md](07-LOGGING.md)、[08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)、[04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)

## 1. 背景

重构前 Graphite 曾具备画布编辑器的基础能力（**以下为历史记录，部分能力已随 `ebd8e28` 移除，当前能力见 02-ARCHITECTURE.md**）：

- 无限画布与点阵背景
- 相机平移、缩放
- 节点创建、移动、编辑、删除
- 自动连线
- 多标签页（已移除）
- 撤销重做
- 工程保存与打开
- 多语言（`pg-app::i18n`，已重建）
- 主题管理
- 配置管理
- 日志系统
- Agent 核心（`pg-agent-core`，已重建）
- Dock 布局（已移除）
- 文件树展示（已移除）

这些能力目前能支撑一个基础画布工具，但如果要让其他开发者基于 Graphite 二次开发，还需要进一步平台化：

- 核心逻辑需要从 `pg-app` 中抽离
- 所有画布修改需要统一进入命令层
- 节点类型需要可扩展，而不是写死为文本节点
- 插件需要有一套稳定 API
- Agent 应通过标准工具操作画布
- 工程格式需要支持插件状态和资源文件
- 错误、配置、日志需要形成统一基础设施

## 2. 目标

构建一个“基础画布软件”，它本身只提供基础能力，业务功能尽量通过插件扩展。

### 2.1 核心目标

- 稳定的基础画布
- 可扩展节点类型
- 统一配置管理
- 统一日志系统
- 统一错误处理
- Agent 工具化
- 版本化工程存储
- 插件系统
- 二次开发 SDK

### 2.2 适用场景

别人可以基于该平台开发：

- 通用节点图工具
- 流程图工具
- 节点式工作流编辑器
- AI Agent 编排画布
- 知识图谱工具
- 低代码流程设计器
- 自定义图表编辑器

## 3. 非目标

第一阶段不做：

- 插件市场
- 云端同步
- 多人协同
- 完整脚本语言
- 原生 C ABI 插件
- Web 版本
- 完整可视化自动布局引擎

这些能力可以在平台基础稳定后再逐步增加。

## 4. 设计原则

### 4.1 核心稳定，扩展可变

核心只提供：

```text
画布、相机、节点、连线、命令、事件、存储、配置、日志、错误
```

业务差异通过扩展实现：

```text
节点类型、面板、命令、Agent 工具、导入导出、主题、语言包
```

### 4.2 UI 层只做组合

`pg-app` 只负责：

- 创建窗口
- 组装 UI
- 将用户操作转换为命令
- 注册快捷键
- 承载 Dock 和面板

不应直接在 `pg-app` 中实现复杂业务算法。

### 4.3 所有修改走命令总线

> [设计中] 业务应用接入统一操作历史的约定见 [DOC-027](adr/0003-shared-history.md)。

所有画布修改统一进入命令层：

```text
UI / Agent / Plugin / Importer
        ↓
CanvasCommand
        ↓
CommandBus
        ↓
Document
        ↓
CanvasEvent
        ↓
History / Storage / Plugin / UI
```

这样撤销重做、自动保存、插件监听、Agent 操作都走同一条路径。

### 4.4 插件不能直接访问内部数据结构

插件只能通过公开 API 操作：

```rust
ctx.commands().dispatch(...)
ctx.graph().query(...)
ctx.events().subscribe(...)
```

不得直接访问 `Graph` 私有字段或 GPUI 内部元素。

### 4.5 稳定 ID 与版本化格式

所有可扩展对象都必须有稳定字符串 ID：

```text
node.text
node.markdown
plugin.outline
tool.create_node
command.canvas.zoom_to_fit
```

数据格式必须带 `schema_version`，并支持迁移。

## 5. 总体架构

```mermaid
graph TD
    A[pg-app UI Shell] --> B[pg-runtime]
    A --> C[pg-render]
    A --> D[pg-shortcuts]

    B --> E[pg-model]
    B --> F[pg-history]
    B --> G[pg-storage]
    B --> H[pg-agent-core]
    B --> I[pg-plugin-host]

    I --> J[pg-plugin-api]
    J --> K[Built-in Plugins]
    J --> L[WASM Plugins]

    B --> M[pg-config]
    B --> N[pg-log]
    B --> O[pg-error]

    C --> E
    D --> B
```

## 6. Crate 分层

### 6.1 现有 Crate

| Crate | 当前职责 | 后续调整 |
| --- | --- | --- |
| `pg-geometry` | 点、向量、尺寸、矩形 | 保持稳定 |
| `pg-model` | 图、节点、边 | 扩展为开放节点类型模型 |
| `pg-camera` | 坐标变换、缩放平移 | 保持稳定 |
| `pg-render` | 画布绘制 | 接入节点渲染注册表 |
| `pg-history` | 撤销重做 | 由命令总线统一驱动 |
| `pg-error` | 统一错误 | 增加错误码和严重级别 |
| `pg-config` | 设置存储 | 增加插件配置命名空间 |
| `pg-i18n` | 多语言 | 支持插件语言包 |
| `pg-storage` | 工程读写 | 升级为版本化项目包 |
| `pg-agent-core` | Agent 核心 | 通过工具调用命令总线 |
| `pg-log` | 日志 | 保持稳定 |
| `pg-app` | UI 入口 | 瘦身，只做装配 |

### 6.2 建议新增 Crate

```text
crates/
├── pg-runtime/          # 命令总线、事件总线、文档状态、运行时服务
├── pg-node-api/         # 节点类型 API
├── pg-plugin-api/       # 插件公开 API
├── pg-plugin-host/      # 插件加载、生命周期、权限
└── pg-canvas-sdk/       # 二次开发统一 SDK
```

## 7. 核心运行时：`pg-runtime`

### 7.1 职责

`pg-runtime` 是平台核心，负责：

- 管理当前文档
- 管理命令总线
- 管理事件总线
- 管理节点类型注册表
- 管理历史记录
- 对接存储
- 对接 Agent 工具
- 对接插件 host
- 提供统一 API 给 UI 和插件

### 7.2 核心结构

```rust
pub struct Runtime {
    document: Document,
    command_bus: CommandBus,
    event_bus: EventBus,
    node_registry: NodeTypeRegistry,
    plugin_host: PluginHost,
    history: History,
    storage: StorageService,
    agent_bridge: AgentBridge,
}
```

### 7.3 对外 API

```rust
impl Runtime {
    pub fn dispatch(&mut self, command: CanvasCommand) -> AppResult<()>;
    pub fn subscribe(&mut self, handler: EventHandler);
    pub fn document(&self) -> &Document;
    pub fn register_node_type(&mut self, node_type: Box<dyn NodeType>);
    pub fn register_tool(&mut self, tool: Box<dyn AgentTool>);
    pub fn save(&mut self) -> AppResult<()>;
    pub fn load(&mut self, path: &Path) -> AppResult<()>;
}
```

## 8. 命令系统

### 8.1 命令定义

```rust
pub enum CanvasCommand {
    AddNode {
        node_type: NodeTypeId,
        position: Point2D,
        payload: serde_json::Value,
    },
    RemoveNode {
        id: NodeId,
    },
    MoveNode {
        id: NodeId,
        from: Point2D,
        to: Point2D,
    },
    EditText {
        id: NodeId,
        text: String,
    },
    AddEdge {
        from: NodeId,
        from_port: PortId,
        to: NodeId,
        to_port: PortId,
    },
    RemoveEdge {
        id: EdgeId,
    },
    SetCamera {
        location: Point2D,
        scale: f32,
    },
    Undo,
    Redo,
}
```

### 8.2 执行流程

```text
dispatch(command)
  ↓
validate(command)
  ↓
apply(command)
  ↓
push history
  ↓
emit events
  ↓
notify UI / plugin / autosave
```

### 8.3 命令来源

所有来源统一：

```text
鼠标操作
快捷键
Agent 工具
插件命令
导入器
脚本
```

这样 Agent 创建节点和用户手动创建节点行为一致，都可以撤销、保存、被插件监听。

## 9. 事件系统

### 9.1 事件定义

```rust
pub enum CanvasEvent {
    NodeAdded { id: NodeId, node_type: NodeTypeId },
    NodeRemoved { id: NodeId },
    NodeMoved { id: NodeId, from: Point2D, to: Point2D },
    NodeTextChanged { id: NodeId, text: String },
    EdgeAdded { id: EdgeId },
    EdgeRemoved { id: EdgeId },
    SelectionChanged { node: Option<NodeId> },
    DocumentOpened { path: PathBuf },
    DocumentSaved { path: PathBuf },
}
```

### 9.2 用途

- 插件监听画布变化
- Agent 记录操作上下文
- 自动保存
- 缩略图刷新
- 大纲视图刷新
- 自动化测试断言

## 10. 多类型节点系统

### 10.1 节点模型

> [设计中] 节点内容的保留与解释见 [DOC-024](adr/0001-node-data-ownership.md)，下方示例不限定节点内容的表示方式。

```rust
pub struct Node {
    pub id: NodeId,
    pub kind: NodeTypeId,
    pub position: Point2D,
    pub size: Size2D,
    pub title: String,
    pub payload: serde_json::Value,
    pub ports: Vec<Port>,
    pub flags: NodeFlags,
}
```

`kind` 使用稳定字符串 ID。当前代码使用 owned `String`，以支持运行时注册：

```rust
pub struct NodeTypeId(String);
```

内置节点类型建议：

```text
node.text
node.markdown
node.image
node.group
node.agent_task
node.file_ref
```

### 10.2 节点类型 Trait

```rust
pub trait NodeType: Send + Sync {
    fn id(&self) -> NodeTypeId;
    fn display_name(&self) -> &str;
    fn default_size(&self) -> Size2D;
    fn default_payload(&self) -> serde_json::Value;
    fn ports(&self) -> Vec<PortSpec>;
    fn validate(&self, payload: &serde_json::Value) -> AppResult<()>;
}
```

### 10.3 渲染 Trait

> [设计中] 节点内部渲染与交互的职责划分见 [DOC-028](adr/0004-node-rendering-and-interaction.md)，下方接口仅为早期设计示例。

渲染接口单独放在渲染层：

```rust
pub trait NodeRenderer: Send + Sync {
    fn node_type(&self) -> NodeTypeId;
    fn render(&self, node: &Node, cx: &mut RenderContext) -> AnyElement;
}
```

这样：

- `pg-model` 不依赖 GPUI
- `pg-render` 根据注册表渲染节点
- 插件可以提供自己的节点渲染器

## 11. 存储系统

> [设计中] 单张画布的独立保存与打开见 [DOC-025](adr/0002-standalone-canvas.md)。

### 11.1 当前格式

当前工程文件：

```text
.pg.json
```

适合简单场景，但不利于插件状态和资源文件扩展。

### 11.2 新项目包格式

建议升级为目录型项目：

```text
my-project.pgproj/
├── project.json
├── graph.json
├── camera.json
├── settings.json
├── plugins/
│   ├── outline/state.json
│   └── agent/session.json
└── assets/
    └── image-001.png
```

### 11.3 `project.json`

```json
{
  "schema_version": 2,
  "name": "My Project",
  "created_at": "...",
  "updated_at": "...",
  "app_version": "0.1.0"
}
```

### 11.4 旧迁移设想 [设计中]

第 11.1–11.4 节记录早期的 `.pg.json` 迁移设想，当前未采用。现有保存流程见 [DOC-071](19-PLATFORM_SERVICES.md)。

```text
.pg.json v1
  ↓
project.json v2 + graph.json + camera.json
```

规则：

- 保留旧文件
- 损坏文件归档为 `.bad`
- 每个版本实现明确迁移函数
- 插件状态缺失时使用默认值

### 11.5 自动保存 [已实现]

```text
command applied
  ↓
mark dirty
  ↓
autosave tick (editor.autosave_interval_secs, 默认 30s)
  ↓
write recovery/<project>/<canvas>.graphite (原子写 + sync_all)
```

当前实现由 GPUI 定时器触发自动备份，将独立快照写到 `.graphite/recovery/`。每个画布仅保留最新一份快照，后续自动备份会替换它。应用不提供手动恢复入口；如需找回快照，可到项目目录的 `.graphite/recovery/` 中按画布 ID 找到对应 `.graphite` 文件。

## 12. 配置管理

### 12.1 配置分层

```text
用户级配置
  ~/.config/graphite/settings.json

项目级配置
  my-project.pgproj/settings.json

插件级配置
  settings.json -> plugins.<plugin_id>
```

### 12.2 配置示例

```json
{
  "language": "zh-CN",
  "theme": "light",
  "window": {
    "width": 900,
    "height": 600,
    "maximized": false
  },
  "canvas": {
    "showGrid": true,
    "snapToGrid": false,
    "collisionStrategy": "push"
  },
  "ai": {
    "provider": "deepseek",
    "model": "deepseek-v4-flash",
    "base_url": "https://api.deepseek.com",
    "permission_mode": "ask",
    "max_steps": 8
  },
  "plugins": {
    "outline": {
      "enabled": true,
      "sortBy": "title"
    }
  }
}
```

> API Key 不写入 `config.json`。设置页中的 AI 密钥按 provider 隔离保存到系统凭据管理器，Agent 面板复用同一凭据。稳定 provider 名为 `deepseek`、`openai-compatible`、`ollama`；切换 provider 时由 `AiConfig::default_for_provider` 提供默认模型与地址。

### 12.3 插件配置 API

```rust
pub trait PluginSettings {
    fn namespace(&self) -> &'static str;
    fn default_value(&self) -> serde_json::Value;
}
```

插件只能读写自己的 namespace。

## 13. 错误处理 [已实现 + 设计中]

> 错误模型见 [DOC-032](06-ERROR_HANDLING.md)。故障处理与重试条件见 [DOC-071](19-PLATFORM_SERVICES.md)。

### 13.1 错误模型 [已实现]

```rust
pub type AppResult<T> = Result<T, AppError>;

pub enum ErrorSeverity {
    Info,
    Warning,
    Error,
    Fatal,
}

pub struct AppError {
    pub code: ErrorCode,
    pub severity: ErrorSeverity,
    pub message: String,
    pub fields: BTreeMap<String, String>,
    // source: Option<Box<dyn StructuredError>>，context: Vec<String>
}

pub trait StructuredError: std::error::Error + Send + Sync + AsAny {
    fn code(&self) -> ErrorCode;
    fn fields(&self) -> BTreeMap<String, String>;
}
```

`pg-config` 和 `pg-storage` 通过 `AppResult<T>` 返回结构化错误。

### 13.2 错误码 [已实现]

完整 27 个错误码见 [06-ERROR_HANDLING.md](06-ERROR_HANDLING.md) 第 5 节，UI 通过 `ErrorCode` 本地化，日志通过 `pg_log::log_error` 记录错误码、字段与错误链。

### 13.3 当前处理 [已实现]

| 场景 | 处理 |
| --- | --- |
| 配置加载 | `FileConfigStore::load` 在 `path.exists()` 为假时尝试写入默认配置。读取、解析或版本检查失败时返回错误，不自动归档为 `.bad`。`pg-app` 在加载失败时向标准错误输出诊断，使用内存默认值继续启动。 |
| 插件加载 | 启动时 `PluginCatalog::build_registry` 失败，`pg-app` 记录警告并使用内置插件。运行中重载失败时保留原注册表，报告错误。 |
| 文件 IO | `pg-storage` 在临时文件写入、同步或替换失败时返回错误。当前没有通用自动重试机制。 |

### 13.4 处理目标 [设计中]

| 场景 | 处理 |
| --- | --- |
| 配置损坏 | 保留原件，提示用户正在使用临时设置 |
| 项目版本不支持 | 提示用户，不覆盖 |
| 插件加载失败 | 隔离故障插件并记录错误 |
| Agent HTTP 失败 | UI 提示 + 日志 |
| 节点类型缺失 | 用占位节点显示 |
| IO 失败 | 仅在故障是暂时的且重复执行安全时限次重试。结果未知时先核对写入状态。 |

## 14. 日志系统 [已实现 + 设计中]

> 详细设计见 [07-LOGGING.md](07-LOGGING.md)。

基于当前 `pg-log` 继续扩展。

### 14.1 日志分区

```text
pg_app
pg_runtime
pg_storage
pg_agent
pg_plugin
pg_config
```

### 14.2 日志级别

- 默认 `Info`
- 开发模式可开启 `Debug`
- 启动追踪模式强制刷盘

### 14.3 安全规则

不记录：

- API Key
- 完整请求体
- 用户完整路径
- Agent 完整输出

路径统一脱敏：

```text
C:\Users\Alice\project → ~/project
```

## 15. Agent 功能

> [设计中] 可选 Agent 模块及其长期记忆与 Skill 能力见 [DOC-029](adr/0005-optional-agent.md)，工具的统一注册与调用见 [DOC-042](adr/0006-application-tools.md)。

### 15.1 当前能力 [已废弃 → 重建中]

旧 `pg-agent-core`（Session、ToolRegistry、ModelAdapter、DeepSeekAdapter、SSE 流式解析、权限策略、子 Agent）已在 `ebd8e28` 中删除，重建设计见 [09-AGENT_CORE.md](09-AGENT_CORE.md)。

### 15.2 画布工具

Agent 不直接改图，而是调用标准工具：

```text
Agent Tool
  ↓
ResolvedCommand
  ↓
CommandEngine（插件校验 → ABAC → 提交）
  ↓
Document
```

建议工具：

| 工具 | 作用 |
| --- | --- |
| `canvas.create_node` | 创建节点 |
| `canvas.edit_node` | 编辑节点 |
| `canvas.move_node` | 移动节点 |
| `canvas.connect_nodes` | 连线（默认无端口边且 kind 为 `DEFAULT_EDGE_KIND`；显式传 `kind` 时覆盖边 kind；显式传端口参数时走端口连接） |
| `canvas.delete_node` | 删除节点 |
| `canvas.query_graph` | 查询图结构 |
| `canvas.save_project` | 保存工程 |
| `plugin.invoke` | 调用插件命令 |

### 15.3 权限模型

```text
ReadOnly
WriteCanvas
WriteFiles
Network
Shell
```

画布工具默认 `WriteCanvas`。

插件注册工具时声明权限，用户可禁用。

## 16. 插件系统 [设计中]

> 扩展点与阶段路线见 [08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)。

### 16.1 不推荐的方式

不要直接使用 Rust `cdylib` + 裸 `extern "C"` ABI：

```rust
#[no_mangle]
extern "C" fn ...
```

原因：

- Rust ABI 不稳定
- 跨边界类型 unsafe
- panic 难处理
- 版本兼容困难

### 16.2 推荐路线

#### 第一阶段：编译期插件

```text
built-in plugins compiled into binary
```

优点：

- 简单
- 类型安全
- 适合验证 API

示例：

```text
plugins/outline
plugins/markdown-node
plugins/agent-tools
```

#### 第二阶段：WASM 插件

```text
plugin.wasm
```

通过 JSON 消息通信：

```text
Host ←→ WASM Plugin
```

优点：

- 安全
- 跨平台
- 版本隔离
- 不暴露 Rust 内部结构

#### 第三阶段：可选原生插件

如果确实需要高性能原生插件，再考虑 `abi_stable`。

### 16.3 插件 Manifest

```toml
[id]
name = "outline"
version = "0.1.0"
description = "Show document outline"

[capabilities]
read_graph = true
write_graph = false
register_panel = true
```

### 16.4 插件 Trait

```rust
pub trait Plugin: Send + Sync {
    fn manifest(&self) -> PluginManifest;

    fn activate(&mut self, ctx: &mut PluginContext) -> AppResult<()>;

    fn deactivate(&mut self, ctx: &mut PluginContext) -> AppResult<()> {
        Ok(())
    }
}
```

### 16.5 插件贡献点

```rust
pub struct PluginContribution {
    pub node_types: Vec<Box<dyn NodeType>>,
    pub node_renderers: Vec<Box<dyn NodeRenderer>>,
    pub commands: Vec<CommandDescriptor>,
    pub tools: Vec<Box<dyn AgentTool>>,
    pub panels: Vec<PanelDescriptor>,
    pub settings: Option<Box<dyn PluginSettings>>,
    pub importers: Vec<Box<dyn Importer>>,
    pub exporters: Vec<Box<dyn Exporter>>,
}
```

### 16.6 生命周期

```text
discover
  ↓
read manifest
  ↓
check capabilities
  ↓
instantiate
  ↓
register contributions
  ↓
activate
  ↓
handle events
  ↓
deactivate
```

### 16.7 插件隔离

- 插件错误不能导致主程序崩溃
- 插件连续崩溃后自动禁用
- 插件只能访问声明过的能力
- 插件状态存在项目的 `plugins/<id>/state.json`

## 17. UI Shell

### 17.1 当前结构 [已废弃]

重构前的结构（Dock / Agent 面板已随 `ebd8e28` 移除）：

```text
TitleBar
└── DockArea
    ├── Left Dock
    │   └── FileTreePanel
    └── Center
        ├── Canvas
        └── AgentPanel
```

当前结构：

```text
TitleBar（gpui-kit）
└── CanvasView
    └── 画布（渲染树 + 指针交互）
```

### 17.2 目标结构

```text
TitleBar
└── DockArea
    ├── Left Dock
    │   ├── FileTree
    │   ├── Outline
    │   └── Plugin Panels
    ├── Center
    │   ├── Canvas
    │   └── Tabbed Documents
    ├── Right Dock
    │   ├── Inspector
    │   ├── Agent
    │   └── Plugin Panels
    └── Bottom Dock
        ├── Problems
        ├── Logs
        └── Console
```

所有面板通过 `PanelDescriptor` 注册。

## 18. 二次开发体验

第三方开发者流程：

```text
1. 引入 pg-canvas-sdk
2. 实现 Plugin trait
3. 注册节点类型 / 命令 / Agent 工具
4. 编译为 WASM 或编译期插件
5. 放到 plugins 目录
6. 在设置页启用插件
```

示例：

```rust
struct HelloPlugin;

impl Plugin for HelloPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest::new("hello", "0.1.0")
    }

    fn activate(&mut self, ctx: &mut PluginContext) -> AppResult<()> {
        ctx.register_node_type(HelloNodeType);
        ctx.register_command(HelloCommand);
        Ok(())
    }
}
```

## 19. 实施阶段

### Phase 1：重构基础层

目标：把 `pg-app` 中的业务状态拆出去。

内容：

- 新增 `pg-runtime`
- 引入 `CanvasCommand`
- 引入 `CanvasEvent`
- 引入 `CommandBus`
- 引入 `EventBus`
- 将现有画布操作迁移到命令总线
- `pg-history` 接入命令总线

结果：

```text
所有画布修改都可追踪、可撤销、可被插件监听
```

### Phase 2：节点类型系统

内容：

- 新增 `pg-node-api`
- `NodeTypeId`
- `NodeTypeRegistry`
- `NodeRendererRegistry`
- 实现 3 到 5 个内置节点类型

结果：

```text
画布支持多类型节点，插件可以注册新节点
```

### Phase 3：存储系统升级

内容：

- `.pgproj` 项目目录格式
- v1 到 v2 迁移
- 插件状态目录
- 自动保存与备份

结果：

```text
项目可扩展、可迁移、可携带资源
```

### Phase 4：插件 API 与编译期插件

内容：

- 新增 `pg-plugin-api`
- 新增 `pg-plugin-host`
- 实现内置插件：
  - Outline
  - Markdown Node
  - Agent Canvas Tools
  - Log Viewer

结果：

```text
插件体系验证完成
```

### Phase 5：Agent 工具化

内容：

- `pg-agent-core` 接入 `pg-runtime`
- 实现画布工具
- 加权限确认
- 支持子 Agent 操作局部图

结果：

```text
Agent 可以通过标准工具安全操作画布
```

### Phase 6：WASM 插件

内容：

- 定义 JSON 插件协议
- WASM host
- 插件权限校验
- 插件管理界面

结果：

```text
支持第三方外部插件
```

## 20. 测试策略

### 纯逻辑测试

- 命令执行
- 事件发射
- 历史撤销重做
- 节点类型注册
- 工程格式迁移
- 配置迁移
- 插件 manifest 校验

### 集成测试

- UI 操作产生正确命令
- Agent 工具产生正确命令
- 插件注册节点后画布可显示
- 保存后重新打开状态一致
- 插件加载失败不影响主程序

### 手动验证

- 主题切换
- 多语言切换
- Dock 布局
- 节点交互
- Agent 流式输出
- 文件保存和打开

## 21. 当前起点 [已按 `ebd8e28` 更新]

重构后当前项目已经具备：

- `pg-config` 配置存储
- `pg-log` 文件日志
- `pg-error` 错误码与结构化错误
- `pg-storage` 二进制持久化与同步引擎
- `pg-model` 命令引擎、ABAC、CRDT、空间索引、快照
- `pg-history` 提供文档本地历史接口
- `pg-wasm` WASM 插件运行时
- 基础节点交互（`pg-interaction`）
- `pg-agent-core` 已重建（画布工具、DeepSeek 适配、流式输出、逐次审批、会话存储、单层子 Agent）

因此不需要重写，重点是：

```text
1. `pg-app` 历史/存储宿主集成（撤销重做、保存、打开、外部编辑 drain 已接入）
2. 重建 pg-agent-core 并接入画布工具（已重建：画布工具、流式输出、逐次审批、Agent 面板均已接入）
3. 节点类型 / 组件 schema 内置化
4. 插件 API 与面板
5. UI 完整性（多标签、打开保存）
```

## 22. 下一步建议

Agent 与宿主集成已完成（打开工程、保存、Agent 面板与流式输出均已接入）。当前优先级：

```text
1. `pg-app` 写入完整切换到 `pg-model::CommandEngine`（已接入；状态栏已只读消费最近事件，完整事件面板/订阅仍待做）
2. 插件面板与 capabilities 强制执行
3. 快捷键配置 UI（已实现）
```
