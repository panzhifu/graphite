# 数据结构设计

当前阶段实现了两个纯数据 crate：

- `pg-geometry`
- `pg-model`

它们不依赖 GPUI、文件系统或任何 UI 框架。

## 1. pg-geometry

### 1.1 Point2D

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

### 1.2 Vector2D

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

### 1.3 Size2D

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

### 1.4 Rect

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

## 2. pg-model

### 2.1 NodeId / EdgeId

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

### 2.2 NodeKind

```rust
pub enum NodeKind {
    Text { text: String },
}
```

第一阶段只有文本节点。后续可以扩展为：

```rust
pub enum NodeKind {
    Text { text: String },
    Image { asset_id: AssetId },
    Latex { source: String },
    Section { title: String },
    Url { url: String },
}
```

当前 `NodeKind::set_text` 只在 `Text` 变体上有效。扩展节点类型后应返回 `Result`，避免静默失败。

### 2.3 Node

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

### 2.4 EdgeKind

```rust
pub enum EdgeKind {
    Line,
    Bezier { curvature: f32 },
}
```

第一阶段只使用 `Line` 和简单贝塞尔曲线。`Bezier.curvature` 后续用于控制曲线弯曲程度。

### 2.5 Edge

```rust
pub struct Edge {
    pub id: EdgeId,
    pub from: NodeId,
    pub to: NodeId,
    pub kind: EdgeKind,
}
```

`connects(a, b)` 是对称判断，因此 `from -> to` 与 `to -> from` 都会返回 `true`。

### 2.6 Graph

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

## 3. 不变量

### 3.1 ID 不复用

`Graph` 内部维护 `next_node_id` 和 `next_edge_id`，从 1 开始递增。删除节点或边不会回滚计数器。

### 3.2 Edge 必须引用存在的 Node

`add_edge` 会检查 `from` 和 `to` 是否存在。任一不存在时返回 `GraphError::UnknownNode`，且不消耗 EdgeId。

### 3.3 删除 Node 时删除关联 Edge

`remove_node` 先收集所有关联边并删除，再删除节点。这样可以避免图中残留悬空边。

### 3.4 Rect 边界规范

`Rect::from_min_max` 会规范化输入，因此即使传入反序角点，也会生成非负宽高的矩形。

## 4. 错误类型

```rust
pub enum GraphError {
    UnknownNode(NodeId),
}
```

当前只有一种错误。后续扩展时可能增加：

- `UnknownEdge(EdgeId)`
- `InvalidNodeKind`
- `Serialization`
- `VersionMismatch`

## 5. 测试覆盖

当前测试覆盖：

- 向量加减、归一化、钳制
- 点平移、点差转向量
- 尺寸判空与缩放
- 矩形规范化、命中、相交、包围盒、扩展
- ID 显示与数值访问
- 文本节点默认尺寸
- 边的对称连接判断
- 添加/删除节点和边
- 删除节点时清理关联边
- 未知节点错误
- ID 不因失败操作而消耗
- 图包围盒计算
- 变更操作对未知节点的错误返回

验证命令：

```bash
cargo test -p pg-geometry
cargo test -p pg-model
```
