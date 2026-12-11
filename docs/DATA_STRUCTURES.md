# 数据结构设计

> 状态：当前实现 + 平台化设计  
> 当前代码已采用 `NodeTypeId + payload` 模型，不再保留文本节点兼容 API。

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
- 查询 API 只返回只读快照
- 节点类型通过字符串 ID 扩展
- 节点内容通过 payload 表达

---

# 1. pg-geometry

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

# 3. 当前不变量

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

# 4. 工程存储结构

当前版本：

```rust
pub const FORMAT_VERSION: u32 = 2;
```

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

旧版本文件不再在运行时迁移，直接拒绝并报错。

---

# 5. 历史记录结构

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

# 6. 错误类型

```rust
pub enum GraphError {
    UnknownNode(NodeId),
    UnknownEdge(EdgeId),
    UnknownNodeType(NodeTypeId),
    UnknownPort(NodeId, PortId),
}
```

---

# 7. 平台化待实现结构

以下结构仍在设计中，尚未落地代码：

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

# 8. 测试覆盖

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

# 9. 下一阶段

下一阶段应实现：

```text
1. pg-runtime
2. CanvasCommand
3. CanvasEvent
4. NodeTypeRegistry
5. CanvasApi
```

这些会把当前数据结构接入统一的命令总线和插件 API。
