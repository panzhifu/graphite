# [DOC-021] 数据结构设计

> 状态：[已废弃 →待按新内核重写]
> **架构变更（`ebd8e28`）**：本文档写于旧架构时期，描述的 `NodeTypeId + payload` 模型、`f32` 几何类型、`pg-runtime` 运行时层均已删除或替换。当前真实结构见 [02-ARCHITECTURE.md](02-ARCHITECTURE.md) 与各 crate 源码；下文所有 `[已实现]` 标签在重构后不再准确，仅作历史设计参考。
> 状态标签定义见 [10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md)。
> **更新（Loro 范式）**：`pg-model` 现采用 OpLog（append-only 因果操作历史）/ DocState（可见状态投影）分离，配套 `VersionVector`、`Frontiers`、`UndoManager`（补偿 op）与 shallow snapshot。详见 [02-ARCHITECTURE.md](02-ARCHITECTURE.md) 的 pg-model 模块表。

## 0. 设计定位 [已实现 + 设计中]

Graphite 的数据结构分为三层（**已按 `ebd8e28` 更新**）：

```text
几何基础层
  pg-geometry（定点数 Fixed、Point2D、Transform2D、Camera）

文档内核层
  pg-model（Document、Command/Event/Transaction、ABAC、CRDT、索引、快照、同步）

应用状态层
  pg-app（GPUI UI 状态：选择、拖拽、平移）
```

原则：

- 数据结构层不依赖 GPUI
- 数据结构层不依赖文件系统
- 数据结构层不依赖 UI 状态
- 查询 API 只返回只读数据
- 节点类型通过稳定 `KindId`（UUID）扩展
- 节点内容通过组件 schema + 属性 + CRDT 文本表达
- 所有数值使用定点数 `Fixed`，保证跨机器字节级复现

---

# 1. pg-geometry [已实现]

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

## 1.4 Rect

```rust
pub struct Rect {
    pub origin: Point2D,
    pub size: Size2D,
}
```

约定：

- `origin` 是左上角
- `size` 非负
- 边界判断使用闭区间
- `from_min_max` 会规范化反序角点

---

# 2. pg-model 当前实现 [已实现]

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
- 单调递增
- 删除后不复用

## 2.2 NodeTypeId

```rust
pub struct NodeTypeId(String);
```

节点类型使用字符串 ID，不再使用封闭 enum。

内置常量：

```text
node.text
node.unknown
```

API：

```rust
NodeTypeId::text()
NodeTypeId::unknown()
NodeTypeId::new(...)
node_type.as_str()
node_type.is_text()
node_type.is_unknown()
```

使用 owned `String` 的原因：

- 插件可以在运行时注册节点类型
- 序列化后是普通字符串
- 不要求修改核心 enum

## 2.3 Node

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

所有节点统一为：

```text
稳定字段 + kind + payload
```

不再存在：

```text
NodeKind::Text
node.text()
node.set_text()
Node::text_node()
Node::text_node_with_size()
```

默认节点尺寸：

```rust
pub const DEFAULT_NODE_SIZE: Size2D = Size2D::new(160.0, 48.0);
```

## 2.4 TextPayload

文本节点是内置节点类型，不再通过 `Node` 的特殊方法访问。

```rust
pub struct TextPayload {
    pub text: String,
}
```

API：

```rust
TextPayload::new(text)
TextPayload::from_value(&value)
TextPayload::from_node(&node)
TextPayload::to_value()
```

文本节点结构：

```json
{
  "kind": "node.text",
  "payload": {
    "text": "hello"
  }
}
```

## 2.5 PortId / Port

```rust
pub struct PortId(String);
```

默认端口：

```text
in
out
```

```rust
pub enum PortDirection {
    Input,
    Output,
}

pub enum PortDataType {
    Any,
    Text,
    Number,
    Boolean,
    Asset,
    Custom(String),
}

pub struct Port {
    pub id: PortId,
    pub name: String,
    pub direction: PortDirection,
    pub data_type: PortDataType,
    pub side: ConnectionSide,
}
```

## 2.6 NodeFlags

```rust
pub struct NodeFlags {
    pub locked: bool,
    pub hidden: bool,
    pub deletable: bool,
    pub resizable: bool,
}
```

默认：

```text
locked: false
hidden: false
deletable: true
resizable: true
```

## 2.7 ConnectionSide

```rust
pub enum ConnectionSide {
    Left,
    Right,
    Top,
    Bottom,
    Auto,
}
```

提供：

- `opposite`
- `for_vector`
- `resolved`
- `point_on`

## 2.8 EdgeKind / EdgeStyle

```rust
pub enum EdgeKind {
    Line,
    Bezier { curvature: f32 },
}
```

```rust
pub struct EdgeStyle {
    pub color: Option<String>,
    pub width: f32,
    pub dashed: bool,
    pub arrow: bool,
}
```

## 2.9 Edge

```rust
pub struct Edge {
    pub id: EdgeId,
    pub from: NodeId,
    pub from_port: PortId,
    pub to: NodeId,
    pub to_port: PortId,
    pub kind: EdgeKind,
    pub from_side: ConnectionSide,
    pub to_side: ConnectionSide,
    pub style: EdgeStyle,
    pub metadata: serde_json::Value,
}
```

默认端口：

```text
from_port = out
to_port = in
```

## 2.10 Graph

```rust
pub struct Graph {
    nodes: HashMap<NodeId, Node>,
    edges: HashMap<EdgeId, Edge>,
    next_node_id: u64,
    next_edge_id: u64,
}
```

主要 API：

```rust
add_node(kind, position, size, payload)
remove_node(id)
add_edge(from, to, kind)
add_edge_with_ports(...)
set_node_payload(id, payload)
set_node_position(id, position)
resize_node(id, size)
node_at(point)
bounding_rect()
```

---

# 3. 当前不变量 [已实现]

## 3.1 ID 不复用

`Graph` 维护单调递增 ID，删除节点或边不会回滚。

## 3.2 Edge 必须引用存在的 Node

`add_edge` 会检查 `from` 和 `to` 是否存在，不存在时返回：

```rust
GraphError::UnknownNode
```

不消耗 EdgeId。

## 3.3 端口校验

`add_edge_with_ports` 会检查端口：

- 节点定义了端口：必须匹配其中一个
- 节点没有端口：允许默认 `in` / `out`

## 3.4 删除 Node 时删除关联 Edge

避免悬空边。

## 3.5 命中检测

`Graph::node_at(point)`：

- 使用世界坐标
- 忽略 hidden 节点
- 使用矩形命中
- 优先 `z_order`
- 再比较 `NodeId`

## 3.6 包围盒

`Graph::bounding_rect()`：

- 忽略 hidden 节点
- 使用所有可见节点的 `Rect`
- 取最小 left/top 和最大 right/bottom

用途：

- `zoom_to_fit`
- 导出范围
- 多选区域
- 小地图

---

# 4. 工程存储结构 [已实现]

当前版本：

```rust
pub const FORMAT_VERSION: u32 = 2;
```

旧版本文件不再在运行时迁移，直接拒绝并报错。

```rust
pub struct ProjectFile {
    pub version: u32,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub camera: CameraState,
}
```

```rust
pub struct ProjectData {
    pub graph: Graph,
    pub camera: CameraState,
}
```

当前只接受：

```text
version = 2
```

---

# 5. 历史记录结构 [已实现]

```rust
pub enum GraphChange {
    AddNode { node: Node },
    RemoveNode { node: Node, edges: Vec<Edge> },
    MoveNode { id, from, to },
    EditPayload { id, from, to, from_size, to_size },
    AddEdge { edge },
    RemoveEdge { edge },
}
```

文本编辑被表达为 payload 修改：

```text
EditPayload
  from = TextPayload::new("before").to_value()
  to   = TextPayload::new("after").to_value()
```

---

# 6. 错误类型 [已实现]

错误模型详见 [06-ERROR_HANDLING.md](06-ERROR_HANDLING.md)。

```rust
pub enum GraphError {
    UnknownNode(NodeId),
    UnknownEdge(EdgeId),
    UnknownNodeType(NodeTypeId),
    UnknownPort(NodeId, PortId),
}
```

---

# 7. 平台化待实现结构 [设计中]

以下结构中，`pg-runtime`、`CanvasCommand`、`CanvasEvent`、`GraphSnapshot` 与 `CanvasApi` 属于**已删除的旧架构 [已废弃]**；对应能力现由 `pg-model::CommandEngine` / `Document` / `EventLog` 承担。其余仍为设计目标，详见 [08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)。

```text
CanvasApi
DocumentApi
CommandApi
QueryApi
HistoryApi
ViewportApi
SelectionApi
NodeTypeApi
EventApi
ValidationApi
```

以及：

```text
CanvasCommand
CanvasEvent
RuntimeSnapshot
Document
SelectionState
InteractionState
NodeTypeRegistry
NodeRendererRegistry
Plugin
PluginManifest
PluginContext
PluginContribution
```

---

# 8. 测试覆盖 [已实现]

当前测试覆盖：

- NodeTypeId 序列化
- TextPayload 往返
- 节点 payload 更新
- 节点 z_order 命中
- hidden 节点不参与命中
- 删除节点清理关联边
- 边端口默认值
- 未知节点错误
- 端口校验
- 历史 payload 修改撤销重做
- 工程保存和读取
- 不支持版本拒绝加载

验证命令：

```bash
cargo test -p pg-model
cargo test -p pg-history -p pg-storage
```

---

# 9. 下一阶段 [第一阶段]

下一阶段应实现：

```text
1. CommandEngine 全量接入 pg-app
2. Agent 工具（ResolvedCommand 封装）
3. NodeType / 组件 schema 内置类型
4. 事件订阅消费
5. 只读查询 API 稳定化
```

这些会把当前数据结构接入统一的命令入口和插件 API。
