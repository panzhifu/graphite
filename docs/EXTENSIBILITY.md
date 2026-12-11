# 可扩展设计

> 状态：当前基础 + 目标设计  
> 相关规范：[STATUS_CONVENTIONS.md](STATUS_CONVENTIONS.md)、[CANVAS_API.md](CANVAS_API.md)、[PLATFORM_DESIGN.md](PLATFORM_DESIGN.md)

## 1. 目标

Graphite 核心只提供基础画布能力。业务差异通过扩展实现：

```text
节点类型
节点渲染器
命令
事件订阅
Agent 工具
面板
导入导出
插件
```

扩展设计坚持：

1. 核心稳定，扩展可变。
2. 稳定字符串 ID。
3. 默认无权限，能力显式声明。
4. 扩展不能直接访问 `Graph` / `AppState` / GPUI 类型。
5. 所有写操作走命令总线。

## 2. 当前基础 [已实现]

### 2.1 节点类型 ID

`NodeTypeId` 使用 owned `String`：

```rust
pub struct NodeTypeId(String);
```

当前内置：

```text
node.text
node.unknown
```

这是正确的平台化方向，因为插件可以在运行时注册新 ID，不需要修改核心 enum。

### 2.2 Payload

节点内容统一通过：

```rust
pub payload: serde_json::Value
```

文本节点使用：

```json
{
  "kind": "node.text",
  "payload": {
    "text": "hello"
  }
}
```

### 2.3 Agent ToolRegistry

`pg-agent-core` 已有 `ToolRegistry`，支持工具注册、风险等级和权限决策。

但当前 `pg-app` 创建的是空注册表，还没有画布工具。

### 2.4 当前差距

| 能力 | 当前状态 |
| --- | --- |
| `NodeTypeRegistry` | 未实现 |
| `NodeRendererRegistry` | 未实现 |
| `CanvasCommand` / 命令总线 | `pg-runtime` 第一阶段已实现 |
| `CanvasEvent` / 事件订阅 | `pg-runtime` 第一阶段已实现 |
| Agent 画布工具 | 未实现 |
| 插件 manifest / host | 未实现 |
| WASM 插件 | 未实现 |

## 3. 开放节点类型模型 [设计中]

每个节点类型由三部分组成：

```text
NodeTypeId  +  payload schema  +  renderer
```

规则：

1. `NodeTypeId` 是稳定字符串 ID。
2. 同一种节点类型的 payload 结构由该类型自己校验。
3. payload 必须包含 `schema_version`。
4. 未知节点类型显示为占位节点，不能丢失数据。
5. payload 迁移必须在加载时完成，不覆盖原文件。

## 4. NodeTypeRegistry [第一阶段]

```rust
pub trait NodeType: Send + Sync {
    fn id(&self) -> NodeTypeId;
    fn display_name(&self) -> &str;
    fn default_size(&self) -> Size2D;
    fn default_payload(&self) -> serde_json::Value;
    fn validate_payload(&self, payload: &serde_json::Value) -> AppResult<()>;
}
```

注册表职责：

```rust
pub struct NodeTypeRegistry;

impl NodeTypeRegistry {
    pub fn register(&mut self, node_type: Box<dyn NodeType>) -> AppResult<()>;
    pub fn get(&self, id: &NodeTypeId) -> Option<&dyn NodeType>;
    pub fn list(&self) -> Vec<NodeTypeDescriptor>;
}
```

约束：

- ID 重复注册必须失败。
- 未注册类型使用占位类型显示。
- 注册表不依赖 GPUI。
- 注册表不直接修改 `Graph`。

## 5. NodeRendererRegistry [第一阶段]

渲染接口放在 `pg-render`：

```rust
pub trait NodeRenderer: Send + Sync {
    fn node_type(&self) -> NodeTypeId;
}
```

约束：

- `pg-model` 不依赖 GPUI。
- 渲染器只读节点。
- 渲染器不能修改业务数据。
- 没有渲染器时使用默认占位渲染。

## 6. 命令与事件 [第一阶段]

扩展要操作画布，只能通过命令：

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
```

规则：

1. 所有写操作只有一个路径。
2. 命令成功后必须产生事件。
3. 命令必须支持撤销重做。
4. 插件只订阅事件，不 hook 内部函数。
5. 事件回调不直接修改图，如需修改必须再发命令。

详见 [CANVAS_API.md](CANVAS_API.md)。

## 7. Agent 工具 [第二阶段]

Agent 通过工具操作画布：

```text
canvas.create_node
canvas.edit_node
canvas.move_node
canvas.connect_nodes
canvas.delete_node
canvas.query_graph
canvas.save_project
```

规则：

- 工具参数使用 JSON schema 描述。
- 工具最终转成 `CanvasCommand`。
- 工具不能直接访问 `Graph`。
- 写工具默认需要 `WriteCanvas` 权限。
- 每个工具执行产生可审计日志。

## 8. 编译期插件 [第二阶段]

第一阶段插件不做动态加载，只做编译期注册：

```rust
pub trait Plugin: Send + Sync {
    fn manifest(&self) -> PluginManifest;
    fn activate(&mut self, ctx: &mut PluginContext) -> AppResult<()>;
}
```

贡献点：

```text
node types
node renderers
commands
agent tools
panels
settings namespace
importers / exporters
```

约束：

- 插件默认无权限。
- 能力在 manifest 中声明。
- 插件错误不能导致主程序崩溃。
- 插件状态按 plugin id 隔离存储。

## 9. WASM 插件 [未来]

暂不实现 WASM 插件。重新评估条件：

- 命令与事件 API 已稳定
- 插件权限模型已测试
- JSON 边界协议已定义
- 编译期插件已有实际用例

实现路线：

```text
Host ←→ JSON messages ←→ WASM plugin
```

不直接使用 Rust `cdylib` + 裸 `extern "C"` ABI。

## 10. 能力模型 [设计中]

```text
ReadOnly
WriteCanvas
WriteFiles
Network
Shell
RegisterNodeType
RegisterPanel
```

规则：

1. 默认无能力。
2. 能力按插件 ID 授予。
3. 用户可禁用插件或撤销能力。
4. `WriteCanvas` 不等于 `WriteFiles`。
5. `Network` 与 `Shell` 必须显式审批。

## 11. 第一阶段 [第一阶段]

1. ~~将 `pg-app` 创建、删除、移动、编辑、连线迁移到 `pg-runtime` 命令总线。~~（已完成）
2. 实现 `NodeTypeRegistry`。
3. 实现 `NodeRendererRegistry` 的最小默认渲染。
4. 增加未知节点类型占位显示。

## 12. 暂不实现 [未来]

- WASM 插件
- 插件市场
- 自动布局插件
- 完整脚本引擎
- 多人协同扩展

## 13. 验收标准

- 新节点类型无需修改 `pg-model` enum。
- 插件不能绕过命令总线修改画布。
- 未知节点类型可以安全打开和保存。
- Agent 工具与 UI 操作产生同一批事件。
- 渲染层只读节点数据。
- 插件默认没有写权限。
