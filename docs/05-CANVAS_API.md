# [DOC-031] Graphite 画布 API 设计

> 状态：当前实现 + 目标设计
> 目标：定义 Graphite 作为基础画布软件时，对外暴露的核心 API。
>
> 本文件同时记录当前真实路径和目标 API。阅读前先看 [10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md)。
> 目标 API 见 [04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)。

## 0. 当前实现 [已实现]

> **架构变更（`ebd8e28`）**：旧 `pg-runtime`（`CanvasApi` / `CommandBus` / `CanvasEvent` / `GraphSnapshot`）已删除。本节以下内容描述旧架构，`[设计中]` 的目标 API 仅作未来参考；当前真实路径以本节更新后的说明为准，类型细节见 [02-ARCHITECTURE.md](02-ARCHITECTURE.md)。

`pg-app` 的真实写入路径：

```text
UI 操作（指针 / 快捷键）
  ↓
pg-interaction（ToolState / dispatch_action）产出 ResolvedCommand
  ↓
Transaction
  ↓
Document::commit（或 CommandEngine::submit：插件校验 → ABAC → 提交）
  ↓
EventLog + InverseOp（驱动 pg-history 撤销与 pg-storage 同步）
```

当前能力：

- `Document` 唯一拥有节点 arena、边、事件日志、ABAC 策略与空间索引
- `CommandEngine` 是设计上的唯一写入入口（插件校验 + ABAC + 提交）；`pg-app` 当前仍直接 `Document::commit`，接入 `CommandEngine` 是下一步
- 逆操作随提交产生，`pg-history` 据此实现全局撤销
- 只读查询通过 `Document::query_*` / `text_of` / 渲染树
- UI 状态（选择、拖拽、平移）留在 `pg-interaction::Selection` / `ToolState`

当前差距：

| 目标能力 | 当前状态 |
| --- | --- |
| UI 唯一经 `CommandEngine` 写入 | 画布写入经 `DocumentHistory::record`（内含 `commit_collecting`）；`CommandEngine` 写入经待接入队列汇入历史 |
| 命令自动驱动历史 | `DocumentHistory` 已实现，撤销/重做由可配置快捷键驱动，事件日志保持一致 |
| 事件订阅 | `EventLog` 已实现，UI 尚未消费事件流 |
| 插件 / Agent 统一 API | `CommandEngine` + `Plugin` 已提供基础，Agent 工具未实现 |
| 节点类型注册 | `PluginRegistry` / 组件 schema / 节点操作注册表已提供 |
| 剪贴板（复制 / 剪切 / 粘贴） | 已实现：`pg_model::clipboard` 生成 payload 与单事务命令；内部剪贴板 + 系统剪贴板 JSON；居中粘贴；外来纯文本回退为文本节点 |

本文件第 3 节以下为 `[设计中]` 目标 API，其中大部分建立在已删除的 `pg-runtime` 类型上，重建时需按 `pg-model` 现有类型重新映射。

## 1. 设计目标 [设计中]

`create / save / export` 只覆盖文件生命周期，不足以支撑二次开发。

一个可二次开发的基础画布至少还需要：

- 打开 / 加载
- 查询
- 命令修改
- 撤销重做
- 相机视口
- 选择状态
- 节点类型注册
- 事件订阅
- 校验修复

这些 API 共同构成插件、Agent、UI、导入导出器的统一操作入口。

## 2. 核心原则 [设计中]

### 2.1 不暴露内部数据结构

插件和 Agent 不能直接访问：

```rust
Graph
DocumentState
AppState
Camera 内部字段
```

只能访问：

```rust
CanvasApi
```

### 2.2 所有修改走命令总线

所有写操作都进入：

```text
CanvasCommand
  ↓
CommandApi
  ↓
Document
  ↓
CanvasEvent
```

这样撤销重做、自动保存、日志、插件监听、Agent 操作都能统一。

### 2.3 查询 API 只读

查询接口只返回视图或快照，不返回内部可变引用：

```rust
NodeView
EdgeView
GraphSnapshot
```

### 2.4 事件 API 用于观察

插件通过事件感知变化，不直接 hook 内部函数。

## 3. API 总览 [设计中]

```rust
pub struct CanvasApi {
    pub document: DocumentApi,
    pub commands: CommandApi,
    pub query: QueryApi,
    pub history: HistoryApi,
    pub viewport: ViewportApi,
    pub selection: SelectionApi,
    pub node_types: NodeTypeApi,
    pub events: EventApi,
    pub validation: ValidationApi,
}
```

## 4. 文档生命周期 API [设计中]

### 4.1 职责

负责文档创建、打开、保存、另存为、导入和导出。

```rust
pub struct DocumentApi;

impl DocumentApi {
    pub fn create(&mut self) -> AppResult<DocumentId>;

    pub fn open(&mut self, path: &Path) -> AppResult<DocumentId>;

    pub fn save(&mut self, document: DocumentId) -> AppResult<()>;

    pub fn save_as(
        &mut self,
        document: DocumentId,
        path: &Path,
    ) -> AppResult<()>;

    pub fn export(
        &self,
        document: DocumentId,
        format: ExportFormat,
        path: &Path,
    ) -> AppResult<()>;

    pub fn import(
        &mut self,
        format: ImportFormat,
        path: &Path,
    ) -> AppResult<DocumentId>;

    pub fn close(&mut self, document: DocumentId) -> AppResult<()>;

    pub fn is_dirty(&self, document: DocumentId) -> bool;
}
```

### 4.2 Save 与 Export 的区别

| API | 含义 |
| --- | --- |
| `save` | 保存 Graphite 原生格式，保留全部信息 |
| `save_as` | 另存为原生格式 |
| `export` | 导出为外部格式，允许丢失平台内部信息 |
| `import` | 导入外部格式，并转换为原生文档 |
| `open` | 打开原生工程 |

不要将 `save` 和 `export` 混用。

### 4.3 事件

```rust
DocumentOpened { path }
DocumentSaved { path }
DocumentExported { format, path }
DocumentImported { format, path }
DocumentClosed
```

## 5. 查询 API [设计中]

### 5.1 职责

提供只读访问能力，供插件、Agent、UI 查询当前画布状态。

```rust
pub struct QueryApi;

impl QueryApi {
    pub fn nodes(&self) -> Vec<NodeView>;

    pub fn node(&self, id: NodeId) -> Option<NodeView>;

    pub fn edges(&self) -> Vec<EdgeView>;

    pub fn edge(&self, id: EdgeId) -> Option<EdgeView>;

    pub fn graph_snapshot(&self) -> GraphSnapshot;

    pub fn selected_nodes(&self) -> Vec<NodeId>;

    pub fn hovered_node(&self) -> Option<NodeId>;

    pub fn bounds(&self) -> Rect;

    pub fn node_count(&self) -> usize;

    pub fn edge_count(&self) -> usize;

    pub fn find_by_type(&self, kind: NodeTypeId) -> Vec<NodeView>;

    pub fn find_by_text(&self, text: &str) -> Vec<NodeView>;
}
```

### 5.2 查询视图

```rust
pub struct NodeView {
    pub id: NodeId,
    pub kind: NodeTypeId,
    pub title: String,
    pub position: Point2D,
    pub size: Size2D,
    pub payload: serde_json::Value,
}

pub struct EdgeView {
    pub id: EdgeId,
    pub from: NodeId,
    pub from_port: PortId,
    pub to: NodeId,
    pub to_port: PortId,
    pub kind: EdgeKind,
}

pub struct GraphSnapshot {
    pub nodes: Vec<NodeView>,
    pub edges: Vec<EdgeView>,
}
```

查询 API 只返回快照或不可变视图。

## 6. 命令修改 API [设计中]

### 6.1 职责

所有写操作都必须经过命令层。

```rust
pub struct CommandApi;

impl CommandApi {
    pub fn execute(&mut self, command: CanvasCommand) -> AppResult<()>;

    pub fn execute_batch(
        &mut self,
        commands: Vec<CanvasCommand>,
    ) -> AppResult<()>;

    pub fn begin_transaction(&mut self, label: impl Into<String>);

    pub fn commit_transaction(&mut self) -> AppResult<()>;

    pub fn rollback_transaction(&mut self) -> AppResult<()>;
}
```

### 6.2 命令定义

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
    SetNodePayload {
        id: NodeId,
        payload: serde_json::Value,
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
}
```

### 6.3 执行流程

```text
execute(command)
  ↓
validate(command)
  ↓
apply(command)
  ↓
push history
  ↓
emit CanvasEvent
  ↓
notify UI / plugin / autosave
```

### 6.4 命令来源

统一来源包括：

```text
鼠标操作
键盘快捷键
Agent Tool
Plugin Command
Importer
Script
```

所有来源行为一致。

## 7. 历史 API [设计中]

```rust
pub struct HistoryApi;

impl HistoryApi {
    pub fn undo(&mut self) -> AppResult<()>;

    pub fn redo(&mut self) -> AppResult<()>;

    pub fn can_undo(&self) -> bool;

    pub fn can_redo(&self) -> bool;

    pub fn begin_group(&mut self, label: impl Into<String>);

    pub fn end_group(&mut self);

    pub fn clear(&mut self);
}
```

历史记录由命令总线自动驱动。

插件不应该自己实现撤销重做。

## 8. 相机 / 视口 API [设计中]

```rust
pub struct ViewportApi;

impl ViewportApi {
    pub fn camera(&self) -> CameraState;

    pub fn set_camera(&mut self, state: CameraState);

    pub fn pan_by_screen_delta(&mut self, delta: Vector2D);

    pub fn zoom_at(&mut self, screen_point: Point2D, factor: f32);

    pub fn zoom_to_fit(&mut self);

    pub fn screen_to_world(&self, point: Point2D) -> Point2D;

    pub fn world_to_screen(&self, point: Point2D) -> Point2D;

    pub fn viewport_size(&self) -> Size2D;
}
```

用途：

- 自动聚焦节点
- 布局后缩放到内容
- 插件绘制辅助线
- 导出指定区域

## 9. 选择 / 交互状态 API [设计中]

```rust
pub struct SelectionApi;

impl SelectionApi {
    pub fn selected_nodes(&self) -> Vec<NodeId>;

    pub fn select(&mut self, id: NodeId);

    pub fn select_many(&mut self, ids: Vec<NodeId>);

    pub fn toggle(&mut self, id: NodeId);

    pub fn clear(&mut self);

    pub fn editing_node(&self) -> Option<NodeId>;

    pub fn hovered_node(&self) -> Option<NodeId>;
}
```

第一阶段可以先只支持单选，但接口应该预留多选。

## 10. 节点类型注册 API [设计中]

```rust
pub struct NodeTypeApi;

impl NodeTypeApi {
    pub fn register(&mut self, node_type: Box<dyn NodeType>);

    pub fn unregister(&mut self, id: NodeTypeId);

    pub fn list(&self) -> Vec<NodeTypeDescriptor>;

    pub fn descriptor(&self, id: NodeTypeId) -> Option<NodeTypeDescriptor>;

    pub fn create_payload(&self, id: NodeTypeId) -> Option<serde_json::Value>;
}
```

### 10.1 NodeType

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

### 10.2 内置节点类型建议

```text
node.text
node.markdown
node.image
node.group
node.agent_task
node.file_ref
```

## 11. 事件 API [设计中]

```rust
pub struct EventApi;

impl EventApi {
    pub fn subscribe(&mut self, handler: CanvasEventHandler);
}
```

### 11.1 事件定义

```rust
pub enum CanvasEvent {
    NodeAdded {
        id: NodeId,
        node_type: NodeTypeId,
    },
    NodeRemoved {
        id: NodeId,
    },
    NodeMoved {
        id: NodeId,
        from: Point2D,
        to: Point2D,
    },
    NodeTextChanged {
        id: NodeId,
        text: String,
    },
    EdgeAdded {
        id: EdgeId,
    },
    EdgeRemoved {
        id: EdgeId,
    },
    SelectionChanged {
        nodes: Vec<NodeId>,
    },
    CameraChanged {
        camera: CameraState,
    },
    DocumentOpened {
        path: PathBuf,
    },
    DocumentSaved {
        path: PathBuf,
    },
}
```

### 11.2 典型订阅者

```text
Outline 插件
Agent 上下文记录
自动保存
日志系统
状态栏
缩略图
```

## 12. 校验 / 修复 API [设计中]

```rust
pub struct ValidationApi;

impl ValidationApi {
    pub fn validate(&self) -> Vec<ValidationIssue>;

    pub fn validate_node(&self, id: NodeId) -> Vec<ValidationIssue>;

    pub fn repair(&mut self) -> AppResult<()>;

    pub fn migrate(&mut self, from_version: u32) -> AppResult<()>;
}
```

### 12.1 校验问题

```rust
pub struct ValidationIssue {
    pub severity: IssueSeverity,
    pub code: &'static str,
    pub message: String,
    pub node: Option<NodeId>,
    pub edge: Option<EdgeId>,
}
```

### 12.2 使用场景

- 工程加载后校验
- 导入外部格式后校验
- Agent 修改后校验
- 插件节点升级后迁移

## 13. 最小实现范围 [第一阶段]

第一阶段建议只实现以下 API：

```text
DocumentApi
  create / open / save / save_as

CommandApi
  execute / undo / redo

QueryApi
  nodes / node / edges / selected_nodes

ViewportApi
  camera / set_camera / zoom_to_fit / screen_to_world / world_to_screen

NodeTypeApi
  register / list / descriptor

EventApi
  subscribe

ValidationApi
  validate
```

暂时不实现：

```text
export / import 的完整插件化
自动布局
多选复杂操作
协同编辑
脚本引擎
```

## 14. 插件使用示例 [设计中]

```rust
struct HelloPlugin;

impl Plugin for HelloPlugin {
    fn activate(&mut self, ctx: &mut PluginContext) -> AppResult<()> {
        ctx.canvas().node_types.register(HelloNodeType);

        ctx.canvas().events.subscribe(|event| {
            if let CanvasEvent::NodeAdded { node_type, .. } = event {
                log::info!("node added: {}", node_type.as_str());
            }
        });

        Ok(())
    }
}
```

## 15. Agent 使用示例 [设计中]

```rust
pub struct CreateNodeTool {
    api: CanvasApiHandle,
}

impl AgentTool for CreateNodeTool {
    fn execute(&self, arguments: &Value) -> AgentResult<String> {
        let command = CanvasCommand::AddNode {
            node_type: NodeTypeId::new("node.text"),
            position: parse_position(arguments)?,
            payload: parse_payload(arguments)?,
        };

        self.api.commands.execute(command)?;
        Ok("node created".into())
    }
}
```

Agent 不直接写 `Graph`，而是通过命令总线。

## 16. 后续演进 [未来]

第二阶段可以补充：

```text
ClipboardApi      复制 / 剪切 / 粘贴 / 副本
LayoutApi         自动布局
SearchApi         全文搜索
OutlineApi        文档大纲
ThumbnailApi      缩略图
CompareApi        工程差异比较
MigrationApi      数据迁移注册
```

## 17. 验收标准 [设计中]

画布 API 第一阶段完成后，应满足：

- UI、插件、Agent 都通过同一套 API 操作画布
- 所有写操作都能进入命令总线
- 所有命令都能被撤销重做
- 所有变化都能产生事件
- 插件可以注册新节点类型
- 插件可以只读查询画布
- 外部代码无法直接修改内部图结构
- 工程保存和打开不依赖 UI 层
- Agent 工具不绕过权限和历史系统
