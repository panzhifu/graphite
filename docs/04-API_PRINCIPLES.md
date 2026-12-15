# [DOC-030] Graphite API 设计原则

> 状态：项目规范  
> 适用范围：`pg-model`（`CommandEngine` / `Document` / `Plugin`）、`pg-storage`、`pg-agent-core`（重建后）以及所有对外公共 API。  
> 文档状态标签见 [10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md)，错误处理见 [06-ERROR_HANDLING.md](06-ERROR_HANDLING.md)。

## 1. 参考来源

本规范参考了以下公开 API 设计原则，并结合 Graphite 的 Rust / GPUI / 插件化场景做了取舍：

- Rust API Guidelines  
  https://rust-lang.github.io/api-guidelines/
- Rust API Guidelines Checklist  
  https://rust-lang.github.io/api-guidelines/checklist.html
- Google API Design Guide / AIP Design Principles  
  https://google.aip.dev/principles
- Microsoft Framework Design Guidelines - General Naming Conventions  
  https://learn.microsoft.com/en-us/dotnet/standard/design-guidelines/general-naming-conventions

这些来源是指导原则，不是强制法律。Graphite 以“稳定、可组合、可演化、易二次开发”为主要取舍标准。

## 2. 当前 API 遵循的原则

当前 `pg-model` 公共 API 已遵循以下原则：

### 2.1 不暴露内部数据结构

插件、Agent 和外部代码不能直接访问：

```text
Document 内部 arena / 可变引用
EventLog 内部缓冲
Camera 内部字段
GPUI 类型
```

只能通过：

```rust
CommandEngine::submit / check   // 写入
Document::query_* / text_of     // 只读查询
NodeView / RenderDescriptor     // 插件边界
```

原因：

- 内部数据结构会被持续重构
- 直接暴露会导致插件和版本强耦合
- 无法统一做校验、日志、权限、历史、事件

### 2.2 所有写操作走命令总线

```text
Caller
  ↓
CanvasCommand
  ↓
CommandApi
  ↓
Document
  ↓
CanvasEvent
```

写操作必须可：

- 撤销重做
- 记录日志
- 触发事件
- 触发自动保存
- 被 Agent / Plugin / UI 复用

### 2.3 查询 API 只读

查询接口只返回：

```text
NodeView
EdgeView
GraphSnapshot
CameraState
```

不返回内部可变引用。

### 2.4 事件用于观察，不用于修改

事件 API 用于通知变化：

```text
NodeAdded
NodeRemoved
NodeMoved
DocumentSaved
```

插件不应在事件回调中直接改内部状态；如需修改，应通过 `CommandApi`。

### 2.5 稳定字符串 ID

节点类型、插件、命令、工具、文件格式使用稳定 ID：

```text
node.text
plugin.outline
command.canvas.zoom_to_fit
tool.canvas.create_node
```

稳定 ID 比 Rust 枚举更适合插件化。

## 3. 项目级 API 原则

### 3.1 可读性优先

参考 Microsoft Framework Design Guidelines：

> Favor readability over brevity.

推荐：

```rust
pub fn selected_nodes(&self) -> Vec<NodeId>;
pub fn zoom_to_fit(&mut self);
pub fn screen_to_world(&self, point: Point2D) -> Point2D;
```

不推荐：

```rust
pub fn sel_nodes(&self) -> Vec<NodeId>;
pub fn ztf(&mut self);
pub fn s2w(&self, p: Point2D) -> Point2D;
```

例外：数学和几何领域广泛接受的缩写可以使用，例如：

```text
dx
dy
id
pos
rect
```

### 3.2 最小充分 API

每个 API 都应该有明确用途。

优先提供：

```text
create / open / save / execute / query / subscribe
```

避免：

```text
do_it / handle / process / manage / helper
```

如果一个 API 无法用一句话说明用途，应该拆分。

### 3.3 单一职责

API 分组按职责划分：

| API | 职责 |
| --- | --- |
| `DocumentApi` | 文档生命周期 |
| `CommandApi` | 写操作 |
| `QueryApi` | 只读查询 |
| `HistoryApi` | 撤销重做 |
| `ViewportApi` | 相机与坐标 |
| `SelectionApi` | 选择与交互状态 |
| `NodeTypeApi` | 节点类型注册 |
| `EventApi` | 事件订阅 |
| `ValidationApi` | 校验与修复 |

不要把不同职责混在一个 trait 中。

### 3.4 显式错误，不静默失败

公共 API 返回：

```rust
AppResult<T>
```

或明确的 `Option<T>`。

不要：

```rust
fn save(&self) {
    let _ = fs::write(...);
}
```

必须让调用方知道失败：

```rust
fn save(&self, path: &Path) -> AppResult<()>;
```

### 3.5 类型表达约束

参考 Rust API Guidelines：

> Make invalid states unrepresentable.

优先用类型表达约束：

```rust
pub struct NodeTypeId(String);
pub struct DocumentId(u64);
```

而不是到处传裸字符串或裸整数。

### 3.6 默认行为稳定

公共 API 的默认行为必须稳定：

- 默认配置稳定
- 默认节点尺寸稳定
- 默认快捷键稳定
- 默认保存路径稳定
- 默认日志路径稳定

行为变化必须伴随版本号或迁移逻辑。

### 3.7 避免破坏性变更

公共 API 修改遵循：

```text
新增字段用 serde(default)
新增 trait 方法提供默认实现
旧 API 标记 deprecated 而不是立即删除
数据格式通过 schema_version 迁移
```

### 3.8 命令与事件分离

- 命令表达“我要做什么”
- 事件表达“已经发生了什么”

不要混用：

```text
NodeMovedCommand
NodeMovedEvent
```

它们语义不同。

### 3.9 输入输出边界清晰

API 边界使用稳定数据格式：

```text
Point2D
Size2D
serde_json::Value
NodeView
GraphSnapshot
```

不要把 GPUI 内部类型暴露给插件：

```text
Entity<T>
Context<T>
Window
Stateful<Div>
AnyElement
```

这些只能出现在 UI 层。

### 3.10 插件能力最小化

插件默认没有权限。

必须声明：

```toml
[capabilities]
read_graph = true
write_graph = false
register_panel = true
```

能力越小，系统越稳定。

## 4. 命名规范

### 4.1 Rust 命名

遵循 Rust 习惯：

```rust
struct NodeTypeId;
enum CanvasCommand;
trait NodeType;
fn selected_nodes();
fn is_dirty();
```

不使用：

```text
hungarian notation
下划线类型名
全大写函数名
```

### 4.2 ID 命名

稳定 ID 使用小写点分命名：

```text
node.text
node.markdown
plugin.outline
tool.canvas.create_node
command.canvas.zoom_to_fit
```

### 4.3 错误码命名

错误码使用 screaming snake case：

```text
CONFIG_PARSE_FAILED
PROJECT_VERSION_UNSUPPORTED
PLUGIN_LOAD_FAILED
PERMISSION_DENIED
```

### 4.4 事件命名

事件使用过去式：

```text
NodeAdded
NodeRemoved
NodeMoved
DocumentSaved
```

### 4.5 命令命名

命令使用动词：

```text
AddNode
RemoveNode
MoveNode
SaveProject
ExportProject
```

## 5. 版本化规范

### 5.1 公共 API 版本

SDK 对外暴露版本：

```text
major.minor.patch
```

规则：

- `major`：破坏性 API 变更
- `minor`：新增兼容 API
- `patch`：修复问题

### 5.2 数据格式版本

所有持久化格式必须包含：

```json
{
  "schema_version": 2
}
```

迁移规则：

```text
只向前迁移
保留旧文件
迁移函数可测试
未知版本拒绝覆盖
```

## 6. 兼容性规范

### 6.1 新增字段

JSON / TOML 配置新增字段必须可缺省：

```rust
#[serde(default)]
pub fn new_field() -> bool { true }
```

### 6.2 新增 trait 方法

新增 trait 方法必须有默认实现：

```rust
trait NodeType {
    fn validate(&self, payload: &Value) -> AppResult<()> {
        Ok(())
    }
}
```

### 6.3 弃用 API

弃用流程：

```text
#[deprecated(note = "use xxx instead")]
  ↓
文档说明迁移方式
  ↓
至少保留一个 minor 版本
  ↓
major 版本删除
```

## 7. 测试规范

每个公共 API 至少具备：

- 成功路径测试
- 失败路径测试
- 边界条件测试
- 兼容性测试

命令 API 还需要：

- 撤销后状态一致
- 重做后状态一致
- 批量命令原子性
- 事件触发次数正确

插件 API 还需要：

- 插件崩溃不影响主程序
- 未声明权限不可访问
- 插件状态可保存和恢复

## 8. 架构禁令

以下做法禁止：

- 插件直接访问 `AppState`
- Agent 直接访问 `Graph`
- UI 直接写配置文件
- 渲染层修改业务数据
- 输入层持有业务数据
- 存储层依赖 GPUI
- 公共 API 暴露 GPUI 内部类型
- 用 `#[allow(...)]` 掩盖 Clippy 架构警告
- 用未版本化的 JSON 结构做长期存储

## 9. 未来补充原则

### 9.1 WASM 插件 ABI [已实现]

`pg-wasm` 当前使用 bincode 编码的稳定 ABI（不是早期设计中的 JSON 协议）：

- guest 导出 `memory`、`alloc(size)->ptr`、`render`、`validate`、`schemas`。
- `(ptr, len) -> out_len` 调用约定，`0` 表示无输出 / 校验通过。
- 每次调用使用全新 `wasmi` store，插件陷入或状态污染不影响宿主。
- 插件 manifest 由 `pg-plugin-host` 在文件边界校验：`plugin.toml` 字段可缺省、未知字段忽略、模块路径禁止逃逸。
- 能力声明目前只做展示，尚未形成执行点。

未来补充：

- 插件权限模型（capability 强制执行）
- 插件版本兼容策略
- 事件 schema 版本

## 10. 总结

Graphite API 设计的核心一句话：

```text
 stable core, explicit commands, readonly queries, observable events, versioned data, capability-based extensions.
```

即：

```text
稳定核心、显式命令、只读查询、可观察事件、版本化数据、基于能力的扩展。
```
