# 数据结构设计

> 状态：当前实现 + 平台化目标  
> 目标：定义 ProGraph 作为基础画布软件时的核心数据结构、不变量和演进路线。

## 0. 设计定位

ProGraph 的数据结构分为三层：

```text
几何基础层
  pg-geometry

图模型层
  pg-model

运行时状态层
  pg-runtime（设计中）
```

原则：

- 数据结构层不依赖 GPUI
- 数据结构层不依赖文件系统
- 数据结构层不依赖 UI 状态
- 运行时状态由命令总线修改
- 查询 API 只返回只读快照
- 持久化格式必须版本化

---

# 1. pg-geometry

`pg-geometry` 是纯几何基础层。

## 1.1 Point2D

```rust
pub struct Point2D {
    pub x: f32,
    pub y: f32,
}
```

用途：

- 世界坐标
- 屏幕坐标
- 节点位置
- 矩形角点

提供操作：

- `new`
- `distance_to`
- `translate`
- `vector_to`
- `is_finite`
- `Point2D - Point2D -> Vector2D`
- `Point2D + Vector2D -> Point2D`

## 1.2 Vector2D

```rust
pub struct Vector2D {
    pub x: f32,
    pub y: f32,
}
```

用途：

- 位移
- 速度
- 拖拽增量
- 相机平移量

提供操作：

- `new`
- `from_points`
- `length_squared`
- `length`
- `normalize`
- `dot`
- `clamp`
- `is_finite`
- 加减、取反、数乘、数除、`AddAssign`、`SubAssign`

`normalize()` 在零向量或非有限长度时返回 `Vector2D::ZERO`。

## 1.3 Size2D

```rust
pub struct Size2D {
    pub width: f32,
    pub height: f32,
}
```

用途：

- 节点尺寸
- 视口尺寸
- 矩形尺寸

`is_empty()` 在宽度或高度小于等于零时返回 `true`。

## 1.4 Rect

```rust
pub struct Rect {
    pub origin: Point2D,
    pub size: Size2D,
}
```

约定：

- `origin` 是左上角
- `size.width` 和 `size.height` 非负
- 边界判断使用闭区间
- `from_min_max` 会规范化反序角点

提供操作：

- `from_min_max`
- `left` / `top` / `right` / `bottom`
- `center`
- `contains_point`
- `intersects`
- `translated`
- `expanded`
- `bounding`
- `is_finite`

---

# 2. pg-model 当前实现

## 2.1 NodeId / EdgeId

```rust
pub struct NodeId(u64);
pub struct EdgeId(u64);
```

特性：

- `Copy`
- `Eq`
- `Hash`
- `Ord`
- `Display`

ID 由 `Graph` 单调递增生成，删除后不复用。

## 2.2 NodeKind

当前实现：

```rust
pub enum NodeKind {
    Text { text: String },
}
```

当前第一阶段只有文本节点。

## 2.3 Node

```rust
pub struct Node {
    pub id: NodeId,
    pub position: Point2D,
    pub size: Size2D,
    pub kind: NodeKind,
}
```

提供操作：

- `new`
- `text_node`
- `rect`
- `text`
- `set_text`

默认节点尺寸：

```rust
pub const DEFAULT_NODE_SIZE: Size2D = Size2D::new(160.0, 48.0);
```

## 2.4 ConnectionSide

```rust
pub enum ConnectionSide {
    Left,
    Right,
    Top,
    Bottom,
    Auto,
}
```

用途：

- 自动连线方向
- 端口位置解析
- 边的起止点计算

## 2.5 EdgeKind

```rust
pub enum EdgeKind {
    Line,
    Bezier { curvature: f32 },
}
```

当前支持：

- 直线
- 简单贝塞尔曲线

## 2.6 Edge

当前实现：

```rust
pub struct Edge {
    pub id: EdgeId,
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
    pub from_side: ConnectionSide,
    pub to_side: ConnectionSide,
}
```

`connects(a, b)` 是对称判断，因此 `from -> to` 与 `to -> from` 都会返回 `true`。

## 2.7 Graph

```rust
pub struct Graph {
    nodes: HashMap<NodeId, Node>,
    edges: HashMap<EdgeId, Edge>,
    next_node_id: u64,
    next_edge_id: u64,
}
```

提供操作：

- `new`
- `node_count`
- `edge_count`
- `node`
- `node_mut`
- `edge`
- `nodes`
- `edges`
- `add_node`
- `add_text_node`
- `remove_node`
- `add_edge`
- `remove_edge`
- `move_node`
- `resize_node`
- `set_node_text`
- `edges_connected_to`
- `bounding_rect`

---

# 3. 当前不变量

## 3.1 ID 不复用

`Graph` 内部维护 `next_node_id` 和 `next_edge_id`，从 1 开始递增。删除节点或边不会回滚计数器。

## 3.2 Edge 必须引用存在的 Node

`add_edge` 会检查 `from` 和 `to` 是否存在。任一不存在时返回：

```rust
GraphError::UnknownNode
```

且不消耗 `EdgeId`。

## 3.3 删除 Node 时删除关联 Edge

`remove_node` 先收集所有关联边并删除，再删除节点。这样可以避免图中残留悬空边。

## 3.4 Rect 边界规范

`Rect::from_min_max` 会规范化输入，因此即使传入反序角点，也会生成非负宽高的矩形。

---

# 4. 平台化目标数据结构

当前结构足够支撑文本节点画布，但不足以支撑多类型节点、插件和 Agent。目标结构如下。

## 4.1 NodeTypeId

目标：

```rust
pub struct NodeTypeId(String);
```

节点类型不再使用封闭 enum，而使用稳定字符串 ID。实际实现使用 owned String，以便插件在运行时注册新类型。

内置节点：

```text
node.text
node.markdown
node.image
node.group
node.agent_task
node.file_ref
```

插件节点：

```text
plugin.outline.card
plugin.flow.condition
plugin.ai.prompt
```

原因：

- 插件可以注册新节点类型
- 数据格式稳定
- 不要求修改核心 enum
- 兼容性更好

## 4.2 目标 Node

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
    pub z_order: u32,
}
```

字段说明：

| 字段 | 说明 |
| --- | --- |
| `id` | 稳定节点 ID |
| `kind` | 节点类型 ID |
| `position` | 世界坐标位置 |
| `size` | 节点尺寸 |
| `title` | 可显示标题 |
| `payload` | 节点类型自定义数据 |
| `ports` | 端口列表 |
| `flags` | 行为标志 |
| `z_order` | 绘制层级 |

## 4.3 NodeFlags

```rust
pub struct NodeFlags {
    pub locked: bool,
    pub hidden: bool,
    pub deletable: bool,
    pub resizable: bool,
}
```

用途：

- 锁定节点
- 临时隐藏
- 禁止删除核心节点
- 控制是否允许缩放

## 4.4 Port

```rust
pub struct Port {
    pub id: PortId,
    pub name: String,
    pub direction: PortDirection,
    pub data_type: PortDataType,
    pub side: ConnectionSide,
}
```

```rust
pub enum PortDirection {
    Input,
    Output,
}
```

```rust
pub enum PortDataType {
    Any,
    Text,
    Number,
    Boolean,
    Asset,
    Custom(String),
}
```

端口系统支撑：

- 工作流节点
- Agent 节点
- 类型检查
- 精确连线

## 4.5 目标 Edge

```rust
pub struct Edge {
    pub id: EdgeId,
    pub from: NodeId,
    pub from_port: PortId,
    pub to: NodeId,
    pub to_port: PortId,
    pub kind: EdgeKind,
    pub style: EdgeStyle,
    pub metadata: serde_json::Value,
}
```

当前边只记录 `from / to / side`。目标结构加入端口和元数据，以支持：

- 多端口节点
- 工作流语义
- 插件自定义边属性
- 边标签

## 4.6 EdgeStyle

```rust
pub struct EdgeStyle {
    pub color: Option<String>,
    pub width: f32,
    pub dashed: bool,
    pub arrow: bool,
}
```

样式数据存在图模型中，具体绘制由 `pg-render` 决定。

---

# 5. 运行态数据结构

运行态数据不属于 `pg-model`，应放在 `pg-runtime`。

## 5.1 Document

```rust
pub struct Document {
    pub id: DocumentId,
    pub title: String,
    pub graph: Graph,
    pub camera: CameraState,
    pub metadata: ProjectMetadata,
    pub dirty: bool,
}
```

用途：

- 一个标签页对应一个 Document
- 多文档运行时管理
- 保存、打开、关闭都以 Document 为单位

## 5.2 CameraState

```rust
pub struct CameraState {
    pub location: Point2D,
    pub scale: f32,
}
```

不变量：

- `scale > 0`
- `scale.is_finite()`
- `location` 必须有限

## 5.3 SelectionState

```rust
pub struct SelectionState {
    pub nodes: Vec<NodeId>,
    pub edges: Vec<EdgeId>,
}
```

第一阶段可只用单选，但结构预留多选。

## 5.4 InteractionState

```rust
pub enum InteractionState {
    Idle,
    Panning { last_screen: Point2D },
    DraggingNode { id: NodeId, offset: Vector2D },
    Connecting { from: NodeId, from_port: PortId, current: Point2D },
    Erasing,
    EditingText { id: NodeId },
}
```

用途：

- 明确交互状态机
- 防止手势间状态跳变
- 插件可读取当前交互状态
- 输入层不持有业务数据

## 5.5 RuntimeSnapshot

```rust
pub struct RuntimeSnapshot {
    pub document: Document,
    pub selection: SelectionState,
    pub interaction: InteractionState,
}
```

查询 API 返回快照，避免暴露内部可变引用。

---

# 6. 持久化数据结构

## 6.1 当前工程格式

当前实现：

```text
.pg.json
```

当前代码已支持：

- `FORMAT_VERSION = 2` 保存
- 读取 `version = 1` 旧工程并迁移到 v2
- v2 保存新节点结构、端口、payload、flags、z_order

保存：

```text
version
nodes
edges
camera
```

## 6.2 目标项目包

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

## 6.3 project.json

```rust
pub struct ProjectManifest {
    pub schema_version: u32,
    pub name: String,
    pub created_at: String,
    pub updated_at: String,
    pub app_version: String,
}
```

## 6.4 图文件

```rust
pub struct GraphFile {
    pub schema_version: u32,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}
```

## 6.5 迁移规则

```text
.pg.json v1
  ↓
project.json v2
graph.json
camera.json
```

规则：

- 保留旧文件
- 新版本只向前迁移
- 未知版本拒绝覆盖
- 插件状态缺失时使用默认值
- 非法文件归档为 `.bad`

---

# 7. 运行时事件数据

事件数据用于插件、Agent、日志和自动保存。

```rust
pub enum CanvasEvent {
    NodeAdded { id: NodeId, kind: NodeTypeId },
    NodeRemoved { id: NodeId },
    NodeMoved { id: NodeId, from: Point2D, to: Point2D },
    NodeResized { id: NodeId, from: Size2D, to: Size2D },
    NodeTextChanged { id: NodeId, text: String },
    EdgeAdded { id: EdgeId },
    EdgeRemoved { id: EdgeId },
    SelectionChanged { nodes: Vec<NodeId>, edges: Vec<EdgeId> },
    CameraChanged { camera: CameraState },
    DocumentOpened { path: PathBuf },
    DocumentSaved { path: PathBuf },
}
```

事件只描述“已经发生了什么”，不用于修改状态。

---

# 8. 命令数据

命令用于表达“要做什么”。

```rust
pub enum CanvasCommand {
    AddNode {
        kind: NodeTypeId,
        position: Point2D,
        payload: serde_json::Value,
    },
    RemoveNode { id: NodeId },
    MoveNode { id: NodeId, from: Point2D, to: Point2D },
    ResizeNode { id: NodeId, from: Size2D, to: Size2D },
    EditText { id: NodeId, text: String },
    AddEdge {
        from: NodeId,
        from_port: PortId,
        to: NodeId,
        to_port: PortId,
    },
    RemoveEdge { id: EdgeId },
    SetCamera { camera: CameraState },
}
```

命令要求：

- 可验证
- 可执行
- 可撤销
- 可记录
- 可事件化

---

# 9. 兼容策略

## 9.1 当前到目标

当前 `NodeKind::Text { text }` 迁移为目标结构：

```json
{
  "id": 1,
  "kind": "node.text",
  "position": { "x": 0, "y": 0 },
  "size": { "width": 160, "height": 48 },
  "title": "",
  "payload": {
    "text": "hello"
  },
  "ports": [],
  "flags": {
    "locked": false,
    "hidden": false,
    "deletable": true,
    "resizable": true
  },
  "z_order": 0
}
```

## 9.2 字段缺省

新增字段必须支持缺省：

```rust
#[serde(default)]
```

## 9.3 未知节点类型

加载时如果遇到未知 `NodeTypeId`：

- 不删除节点
- 用 `node.unknown` 占位渲染
- 保留原始 payload
- 记录日志
- 保存时不丢失数据

---

# 10. 错误类型

当前：

```rust
pub enum GraphError {
    UnknownNode(NodeId),
    UnknownEdge(EdgeId),
    UnknownNodeType(NodeTypeId),
    UnknownPort(NodeId, PortId),
}
```

目标扩展：

```rust
pub enum GraphError {
    UnknownNode(NodeId),
    UnknownEdge(EdgeId),
    UnknownNodeType(NodeTypeId),
    UnknownPort(PortId),
    IncompatiblePort { from: PortId, to: PortId },
    CycleDetected,
    InvalidPayload { node: NodeId, message: String },
    VersionMismatch { expected: u32, found: u32 },
}
```

---

# 11. 测试策略

必须覆盖：

- ID 单调递增
- 删除后 ID 不复用
- Edge 不引用不存在 Node
- 删除 Node 清理关联 Edge
- Rect 边界规范
- Camera scale 合法
- Node payload 缺失字段使用默认值
- 未知 NodeType 占位
- v1 到 v2 迁移
- 命令执行后事件数量正确
- 命令撤销后状态一致

---

# 12. 下一阶段

下一阶段应先把当前 `pg-model` 迁移到目标结构：

1. 引入 `NodeTypeId`
2. 引入 `Port` / `PortId`
3. 引入 `NodeFlags`
4. `NodeKind` 改为 `kind + payload`
5. `Edge` 加入端口字段
6. 增加 v1 → v2 迁移
7. 增加未知节点类型占位
