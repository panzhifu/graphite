# [DOC-021] 数据结构设计

> 状态：[已实现 + 设计中]
> 适用范围：`pg-geometry` 几何基础、`pg-model` 文档内核（Loro 范式）、快照与同步的数据结构。
> 相关文档：[DOC-020 架构](02-ARCHITECTURE.md)、[DOC-031 画布 API](05-CANVAS_API.md)、[DOC-040 扩展](08-EXTENSIBILITY.md)、[DOC-022 SQLite 存储](12-SQLITE_STORAGE.md)。
> 本文档按 `ebd8e28` 之后的 Loro 范式内核重写，替代旧版 `NodeId(u64)` / `NodeTypeId(String) + payload` / `f32` 几何 / `Graph` / `pg-runtime` 描述。
> 状态标签定义见 [10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md)。

## 0. 设计定位 [已实现]

数据结构分为三层：

```text
几何基础层
  pg-geometry（定点数 Fixed、Point2D、Vector2D、Size2D、Rect、Transform2D、Camera）

文档内核层
  pg-model（Document = DocState 投影 + OpLog 真源、Command / Event / Transaction、
           ABAC、CRDT 文本、空间索引、快照、同步、UndoManager）

应用状态层
  pg-app（GPUI UI 状态：选择、拖拽、平移、预览变换）
```

原则：

- 数据结构层不依赖 GPUI、文件系统、UI 状态
- 查询 API 只返回只读数据，写操作走统一命令管线
- 节点类型通过稳定 `KindId`（UUID）扩展
- 节点内容通过组件 schema + 属性 + CRDT 文本表达
- 所有数值使用定点数 `Fixed`，保证跨机器字节级复现
- 可见状态是投影，历史真源是 OpLog（Loro 范式）

---

# 1. pg-geometry [已实现]

| 类型 | 模块 | 用途 |
| --- | --- | --- |
| `Point2D` / `Vector2D` / `Size2D` / `Rect` | `point` / `vector` / `size` / `rect` | 世界与屏幕坐标、位移增量、节点与视口尺寸 |
| `Fixed`（`FIXED_SCALE`） | `fixed` | 定点数，替代浮点的确定性算术 |
| `Transform2D` | `transform` | 节点位置 / 旋转 / 缩放；旋转在定点数域完成（sin/cos 的确定性整数近似） |
| `Camera` | `camera` | 视口变换（缩放中心跟随指针） |
| `collision` / `arrange` | 同名模块 | 碰撞检测与选区排列（横排 / 纵排 / 网格）几何 |

关键约束：

- 所有几何数值为定点数，重复执行跨机器字节级复现
- `WorldBounds` 沿父链计算局部矩形并做定点旋转（`pg_model::geometry`）

---

# 2. ID 与 Revision [已实现]

所有领域 ID 由 `pg_model::id` 的宏生成，包装 `Uuid`：

- `NodeId` / `EdgeId` / `DocumentId` / `ProjectId` / `ComponentId` 等均为 **UUID v7**（`Uuid::now_v7()`），带 `Copy` / `Eq` / `Hash` / `Ord` / `Display` / `parse`
- `OperationId` 为运行时操作编号，参与操作请求与回执，不写入文档持久化格式
- **删除后不复用**
- `ActorId`：同步参与者（本地 actor、远程 peer、Agent）
- `Revision { lamport: u64, actor: ActorId }`：逻辑时钟 + actor 决胜，构成全序
- `OpId { lamport, actor }`：因果 DAG 中一个操作的 ID（`frontier.rs`）

存储容器：

```rust
pub struct Arena<T> { /* 按 typed UUID 键 */ }
```

序列化时数组编码（JSON 对象键必须是字符串；tuple / 整数键需显式数组编码，`spatial.rs`、`sync.rs` 均按此处理）。

---

# 3. Document：投影与真源分离 [已实现]

```rust
pub struct Document {
    pub id: DocumentId,
    pub schema_version: u32,
    pub(crate) state: DocState,          // 可见状态；Document Deref 到它
    pub(crate) oplog: OpLog,             // append-only 因果历史 —— 真源
    pub(crate) event_log: EventLog,
    pub(crate) principals: BTreeMap<u128, Principal>,   // ABAC
    pub(crate) policies: PolicySet,
    pub(crate) transaction_events: BTreeMap<u128, (usize, usize)>,
    pub(crate) lamport: u64,
    pub(crate) clock: u64,
    pub(crate) local_actor: Option<ActorId>,
    pub(crate) undo_manager: UndoManager,             // 本地撤销栈；远程 op 不入栈
    pub(crate) pending_edits: Vec<CommittedEdit>,     // 待历史集成的提交队列
    pub(crate) pending_remote: BTreeMap<EventId, PendingRemote>, // 因果依赖未到的远程事件
}
```

要点：

- `Document` deref 到 `DocState`，既有 `document.nodes()` / `.edges()` 调用点无需改动
- **写入路径唯一**：追加 OpLog → 投影 DocState；事件日志只驱动撤销、协作与同步
- 远程事件在其因果依赖到达前暂存于 `pending_remote`，到达后按依赖序应用

---

# 4. DocState：可见状态 [已实现]

```rust
pub struct DocState {
    nodes: Arena<Node>,
    edges: Arena<Edge>,
    components: ComponentStore,
    assets: AssetStore,
    root_ids: Vec<NodeId>,
    spatial: SpatialIndex,                     // rtree 派生索引
    version: BTreeMap<u128, u64>,              // 每节点版本
    text_buffers: BTreeMap<u128, TextBuffer>,  // CRDT 文本缓冲
    state_version: u64,                        // 每次应用操作自增，廉价变更检测
}
```

`DocState` 刻意不包含任何历史元数据（见 `doc_state.rs` 模块注释）。

节点与边：

```rust
pub struct Node {
    pub kind: KindId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,        // 分组容器结构
    pub transform: Transform2D,
    pub flags: NodeFlags,
    pub attributes: Attributes,
    pub revision: Revision,
    pub size_adjust: SizeAdjust,      // Auto（随文本自适应）/ Manual；serde(default) 保证旧文档可载
}

pub struct Edge {
    pub kind: KindId,
    pub source: NodeId,
    pub target: NodeId,
    pub flags: EdgeFlags,
    pub attributes: Attributes,
    pub revision: Revision,
}
```

端口结构（`ports.rs`）：`Connection` / `Endpoint` / `Port` / `PortDirection` / `PortPair` / `PortSide`，支持四侧连接与方向切换。

---

# 5. OpLog 与因果元数据 [已实现]

```rust
pub struct OpEntry {
    pub id: OpId,
    pub deps: Frontiers,             // 创建时已存在的前沿（因果父）
    pub payload: ResolvedCommand,
}

pub struct OpLog {
    ops: Vec<OpEntry>,               // append-only
    vv: VersionVector,
}
```

- `VersionVector(BTreeMap<ActorId, u64>)`：每 actor 已见最高逻辑时钟，`observe` / `merge`（点态最大），用于增量同步时精确计算对端缺失的 op
- `Frontier` / `Frontiers`：因果 DAG 的真尖端集合（不被其他已知 op 因果覆盖的 op）；`advance` 按新 op 的 `deps` 移除被取代的父尖端，**多个并发 tip 可共存**，这是分支 / 合并与时间旅行的基础（`frontier.rs`）

---

# 6. 事件与撤销 [已实现]

```rust
pub struct Event {
    pub id: EventId,
    pub transaction: TransactionId,
    pub sequence: u32,
    pub revision: Revision,
    pub actor: ActorId,
    pub payload: ResolvedCommand,
    pub inverse: InverseOp,          // 内部精确逆操作，不依赖插件重放
    pub timestamp: u64,
}

pub struct Transaction {
    pub id: TransactionId,
    pub actor: ActorId,
    pub commands: Vec<Command>,
}
```

`EventLog { entries }` 为 append-only。

`UndoManager`（Loro 风格，`undo_manager.rs`）：

- 本地编辑与经用户审批的 Agent 编辑共享一个栈；远程回放永不入栈
- 撤销 = **向 OpLog 追加补偿操作**，历史永不物理截断，撤销本身对协作者可观察
- `UndoEntry { transaction, op_ids, inverses, custom_state }`，`custom_state` 由宿主捕获 UI 状态（光标 / 选区）

---

# 7. 命令引擎 [已实现]

```rust
pub struct CommandEngine {
    document: Document,
    plugins: Arc<PluginRegistry>,
}
```

UI、Agent、脚本编辑文档的唯一入口。`AppState` 独占一个 `CommandEngine`（`Deref<Target=Document>` 供读取；插件注册表同属引擎）。每个事务的管线：

```text
插件校验 → ABAC / 乐观锁校验 → 提交 → CommittedEdit 排队待宿主历史集成
```

写入方法：

| 方法 | 用途 |
| --- | --- |
| `submit` | 校验 + 提交并排队 CommittedEdit |
| `submit_silent` | 校验 + 提交（UI 路径，历史容量由宿主处理） |
| `submit_approved_agent_silent` | Agent 审批写，作者为 Agent、本地撤销栈归属本地 actor |
| `check` | 只校验不落盘 |
| `replace_document` | 整体替换（切标签 / 导入 / 重置），不进撤销栈 |

错误：`EngineError::Plugin(ValidationError)` / `EngineError::Document(Conflict)`。

---

# 8. 快照与存储 [已实现]

```rust
pub const MAGIC: &[u8; 8] = b"GRAPHITE";
pub const BINARY_VERSION: u32 = 4;    // Loro 风格 OpLog 格式；旧版本拒绝加载
```

`DocumentSnapshot` 持有真源数据：`format_version`、`id`、`schema_version`、`nodes`、`edges`、`components`、`assets`、`event_log`、`root_ids`、`principals`、`policies`、`version`、`text_buffers`、`lamport`、`clock`、OpLog。

约束：

- 只存真源数据；派生数据（空间索引）**加载时重建**，快照不可能携带过期缓存
- 版本 4 不兼容旧版文件，旧版直接拒绝并报错（不做运行时迁移）
- shallow snapshot 只保留可见状态，用于快速恢复（测试覆盖）

---

# 9. 同步结构 [已实现 + 设计中]

```rust
pub struct SyncCursor { pub lamport: u64, pub actor: ActorId }   // 全序、确定

pub struct ChangeSet {
    pub origin: ActorId,
    pub events: Vec<Event>,
    pub deps: BTreeMap<OpId, Frontiers>,   // 线上保留真实因果 DAG
}
```

- `pg-storage::sync_engine`：`SyncEngine` + `CloudStore` trait + `InMemoryCloud` [已实现]，增量 / 冲突报告逻辑具备（`SyncReport`）
- `canvas_sync_cursors` 表已随 schema v1 建立并由 `SqliteProjectStore::sync_cursor` / `set_sync_cursor` 读写；`SyncEngine::with_cursor_store` 在传统游标同步路径持久化 pull / push 游标，VV 同步仍以 OpLog / VersionVector 为准。真实云后端 [设计中]，见 [12-SQLITE_STORAGE.md](12-SQLITE_STORAGE.md) 第 12 节
- 多人协同编辑明确为 [未来]（第一阶段非目标），OpLog / VersionVector 为其预留数据基础

---

# 10. 扩展结构 [已实现]

| 结构 | 说明 |
| --- | --- |
| `KindId`（UUID） | 稳定节点类型标识；配合 `ComponentSchema` / `FieldDef` / `FieldType` / `ComponentStore`（`component.rs`）；内置轻量笔记 `SIMPLE_NOTE_KIND = 11`、复合笔记 `COMPOSITE_KIND = 10` |
| `Attributes` / `AttrValue` | 节点属性（`attribute.rs`） |
| `NodeStyle` | 节点样式，属性键 `graphite.style`（`style.rs`）；解析顺序：节点覆盖 → 容器继承 → 内置默认 |
| `DataValue` / `PortValues` | 端口值（`data.rs`）；浮点数据用 `Fixed`，重复执行字节一致 |
| `CompositeBlocks` / `ContentBlock` | 复合节点的有序内容块（`composite.rs`）；`BlockKind` 为 `Paragraph` / `Formula` / `Code` / `Image` / `Video` / `Audio`，块清单与正文保存在 `graphite.composite.blocks` 的版本化 JSON 属性中；版本 1 为纯文本块，含代码或媒体块时升级到版本 2。媒体只保存 `AssetRef`，字节存在文档 `AssetStore` 中；块不是 `Node`，不进入 `parent/children` |
| `TextBuffer` / `CharId` / `TextOp` | CRDT 文本（`text.rs`） |
| `OrSet<T>` | observed-remove 集合 CRDT（`crdt.rs`） |
| `ClipboardPayload` | 剪贴板图载荷（`clipboard.rs`，带 `CLIPBOARD_KIND` / `CLIPBOARD_VERSION` / `copy_graph` / `paste_commands`） |
| `Policy` / `PolicySet` / `Principal` | ABAC（`abac.rs` / `principal.rs`）；Agent 以 `PrincipalKind::Agent` 复用同一策略层 |

扩展点与渲染描述符详见 [08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)。

---

# 11. 不变量 [已实现]

1. **ID 稳定**：UUID v7，删除后不复用
2. **边必须引用存在的节点**；删除节点级联删除子树与关联边（`remove_node_cascade`，测试覆盖）
3. **端口属性校验**：写入经 `validate_port_attribute`
4. **图数据层不依赖任何 UI 框架**
5. **定点数确定性**：几何与浮点数据均用 `Fixed`，跨机器字节级复现
6. **OpLog 只追加**：撤销 = 补偿 op，历史永不物理截断
7. **快照只存真源**：派生数据加载时重建
8. **远程 op 不进本地撤销栈**
9. **复合块不是图节点**：`BlockId` 在节点内稳定且唯一；块顺序来自 `CompositeBlocks.blocks`，不依赖属性字符串排序或图父子关系

---

# 12. 测试覆盖 [已实现]

`pg-model/tests/document_test.rs`（15 个测试），覆盖：

- 提交后撤销、级联删除、变换精确恢复、级联子树恢复
- VersionVector 同步收敛 OpLog
- shallow snapshot 保留可见状态
- UndoManager 撤销重做与 custom state 恢复

验证命令：

```bash
cargo test -p pg-model
cargo test -p pg-history -p pg-storage
```

---

# 13. 下一阶段 [第一阶段]

按依赖顺序：

```text
1. ~~pg-app 写入完整切换 CommandEngine~~（已接入；状态栏已只读消费最近事件，完整事件面板/订阅仍待做，见 05-CANVAS_API.md §0 差距表）
2. 只读查询 API 稳定化为公开契约
3. CanvasApi 第一阶段最小集（需按 pg-model 现有类型重映射，见 05-CANVAS_API.md §13）
4. 错误类型统一、磁盘完整性校验与更完整的 SQLite 测试覆盖（见 12-SQLITE_STORAGE.md §12 剩余工作）
```
