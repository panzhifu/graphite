# [DOC-040] 可扩展设计

> 状态：当前基础 + 目标设计  
> 相关规范：[10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md)、[05-CANVAS_API.md](05-CANVAS_API.md)、[01-PLATFORM_DESIGN.md](01-PLATFORM_DESIGN.md)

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

> **架构变更（`ebd8e28`）**：旧 `NodeTypeId(String) + payload` 模型与 `pg-agent-core::ToolRegistry` 已删除，`pg-runtime` 命令总线由 `pg-model::CommandEngine` 取代，渲染由 `RenderDescriptor` 声明式描述符承担。本节已按新架构更新。

### 2.1 节点类型 ID

节点类型使用稳定 `KindId`（UUID）：

```rust
pub struct KindId(Uuid);
```

类型语义由插件声明（`Plugin::node_types` / `Plugin::node_type`）并注册组件 schema；核心不维护插件类型枚举。

内置节点类型集中在 `pg-app::node_registry`：当前 ID 仅保留 `IMAGE=4`、`GROUP=6`、`MEDIA_AUDIO=7`、`MEDIA_VIDEO=8`、`COMPOSITE=10`（笔记），以及 `workflow` feature 下的 7 个 kind；`1..3`、`5`、`9` 已退役。`NodeKindRegistry::creatable_with(&PluginRegistry)` 动态生成可创建列表：内置可创建列表（不含 Group）加上插件描述符，剔除 `creatable=false`、与内置已占用 ID 冲突以及重复 ID 的项；插件类型默认 `SizeAdjust::Manual`，分类显示为插件分类（i18n `category_plugin`）。

### 2.2 组件与属性

节点内容通过组件 schema + 属性表达：

```rust
ComponentStore.register(ComponentSchema { id, kind, version, fields })
ResolvedCommand::SetComponent { node, component, values: Attributes }
ResolvedCommand::SetAttribute { target, key, value }
```

### 2.3 Agent 工具

`pg-agent-core::ToolRegistry` 已重建，详见 [09-AGENT_CORE.md](09-AGENT_CORE.md)。新工具直接映射到 `ResolvedCommand` 并经 `CommandEngine` 提交。

### 2.4 当前差距

| 能力 | 当前状态 |
| --- | --- |
| 节点类型 / 组件 schema 注册 | 已实现（`PluginRegistry` + `ComponentStore`） |
| 内置节点类型统一注册中心 | 已实现（`pg-app::node_registry`：内置 ID、显示名、默认尺寸、可创建列表；菜单、快捷键、创建、默认端口均从此读取） |
| 插件可注册并在 UI 中创建新节点类型 | 已实现（`NodeTypeDescriptor` 投影到快捷创建面板、右键空白菜单、原生 Create 菜单、创建路径与搜索/命名；插件自定义面板 UI 未实现） |
| 声明式渲染描述符 | 已实现（`RenderDescriptor`） |
| WASM 插件 | 已实现（`pg-wasm`：validate / render / schemas / tool_call ABI；manifest 声明独立工具；`network` 网络能力由宿主强制校验） |
| `CommandEngine` 统一写入 | 已实现；`pg-app` 真实写路径已接入（`AppState.engine`） |
| Agent 画布工具 | 已实现（见 [09-AGENT_CORE.md](09-AGENT_CORE.md)） |
| 插件 manifest / host | 已实现（`pg-plugin-host`：discover / install / enable / registry） |
| 插件管理设置页 / 面板 | 设置页已实现（显示类型、工具、能力与加载失败原因）；插件面板未实现 |
| 插件独立 Agent 工具 | 已实现（`PluginToolDescriptor` / `PluginRegistry::plugin_tools` / `call_plugin_tool`；公司员工对话与后台消息接入，`company.plugin.use` 门控并写审计；画布 Agent 仍只消费节点操作型工具） |

## 3. 开放节点类型模型 [已实现 + 设计中]

每个节点类型由三部分组成：

```text
KindId  +  ComponentSchema  +  RenderDescriptor
```

节点操作由 `NodeTypeDescriptor` / `NodeOperationDescriptor` 声明，通过 `NodeOperationRegistry` 供 Inspector 与 Agent 工具发现：

```text
Plugin::node_types()        -> Vec<NodeTypeDescriptor>   // 默认空，可批量声明节点类型
Plugin::node_type(kind)     -> Option<NodeTypeDescriptor> // 也可按 kind 单独实现
Plugin::operations()        -> Vec<NodeOperationDescriptor>
Plugin::invoke(...)         -> Option<Value>   // 插件语义校验，宿主仍负责写入
```

`pg_model::NodeTypeDescriptor` 字段：

```rust
pub struct NodeTypeDescriptor {
    pub kind: KindId,
    pub display_name: String,
    pub icon: Option<String>,
    pub default_size: (f64, f64),
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default = "default_creatable")] // 默认 true
    pub creatable: bool,
    #[serde(default)]
    pub ports: Option<Vec<Port>>, // None/Some(vec![]) 表示无端口；非空列表启用高级端口模式
}
```

规则：

1. `KindId` 是稳定 UUID，由插件声明，核心不维护类型枚举。
2. 同一种节点类型的组件结构由 `ComponentSchema`（版本化）定义与校验。
3. 节点内容存放在组件属性与 CRDT 文本缓冲中。
4. 未知节点类型显示为占位节点，不能丢失数据（占位渲染 [设计中]）。
5. schema 迁移必须在加载时完成，不覆盖原文件（[设计中]）。
6. 插件自定义操作通过 `ResolvedCommand::Custom { kind, operation, payload }` 写入；撤销依赖 payload 内携带可逆信息（开发者约定）。

## 4. Plugin 与类型注册 [已实现 + 第一阶段]

类型与校验通过 `pg_model::Plugin` 承担（原生与 WASM 插件同一契约）：

```rust
pub trait Plugin: Send + Sync {
    fn id(&self) -> &str;
    fn node_kinds(&self) -> Vec<KindId>;
    fn node_types(&self) -> Vec<NodeTypeDescriptor> { Vec::new() }
    fn node_type(&self, kind: KindId) -> Option<NodeTypeDescriptor> { None }
    fn operations(&self) -> Vec<NodeOperationDescriptor> { Vec::new() }
    fn component_schemas(&self) -> Vec<ComponentSchema>;
    fn validate(&self, actor: ActorId, action: Action, command: &ResolvedCommand)
        -> Result<(), ValidationError>;
    fn render(&self, view: &NodeView) -> Option<RenderDescriptor>;
    fn plugin_tools(&self) -> Vec<PluginToolDescriptor> { Vec::new() }
    fn call_plugin_tool(&self, tool: &str, arguments: &Value)
        -> Result<Value, ValidationError> { Err(...) }
}
```

注册表职责（`PluginRegistry`，已实现）：

- `register` 汇总 `node_types()` 与按 `node_kinds()` 查得的 `node_type(kind)`，同一 kind 以后者覆盖；未填字段补全默认 `display_name`（plugin id）与 `default_size`（`160x100`）
- 汇总所有插件的 `node_kinds` 与 `component_schemas`
- `node_types()` 枚举描述符，`NodeOperationRegistry` 也提供 `node_types()` 与 `node_type(kind)`
- 在 `CommandEngine::submit` 前逐命令调用 `validate`
- 提供 `render` 查找
- 汇总并校验插件独立工具：ID 必须以 `plugin.` 开头、属于声明插件、风险为 `read`/`write`/`network`/`shell`、参数为 JSON 对象；`call_plugin_tool` 按工具 ID 路由到所属插件

约束：

- ID / schema 重复注册必须失败。
- 未注册类型使用占位类型显示。
- 注册表不依赖 GPUI，不直接修改文档。

### 4.1 节点类型元数据在 UI 中的投影 [已实现]

插件 `KindId` 的显示名、别名、默认尺寸与端口从 `NodeTypeDescriptor` 投影到各入口：

- 创建入口：`canvas_view/palette.rs`（快捷创建面板）、`context_menu.rs`（右键空白菜单）、`menu.rs`（原生 Create 菜单）。原生菜单在启动、语言切换（`i18n::activate_with_plugins`）与插件重载时刷新。
- 创建路径：`creation/nodes.rs`、`creation/group.rs`、`clipboard_ui.rs` 使用 `NodeKindRegistry::default_size_with` 取默认尺寸，并通过 `seed::ports_for_kind(kind, plugins)` 取端口。
- 命名与搜索：`panels/mod.rs::display_names`（大纲/检查器）、`seed::kind_name_with`、`canvas_view/find/results.rs`；插件别名参与查找匹配。

渲染仍由 `Plugin::render(view) -> Option<RenderDescriptor>` 提供；节点内置面板由 `node_ui::panel(kind)` 读取；插件自定义面板通过 `[[panels]]` 声明 + WASM `panel(ptr,len)` 导出返回声明式 `PanelDescriptor`，由公司工作台「插件」面板（GPUI）渲染。

## 5. 渲染描述符 [已实现]

渲染接口是声明式描述符，不依赖 `pg-render`（已删除）：

```rust
pub enum RenderDescriptor {
    Rect { corner_radius: i32, fill: Option<Color>, stroke: Option<Stroke> },
    Ellipse { .. },
    Text { body: String, size: i32, color: Color },
    Image { asset_hash: String },
    Group { child_ids: Vec<NodeId> },
    Hidden,
}
```

约束：

- `pg-model` 不依赖 GPUI；描述符可 bincode 序列化。
- 宿主（`pg-app`）负责把描述符画出来。
- 渲染器只读节点，不能修改业务数据。
- 没有描述符时使用默认占位渲染。

## 6. 命令与事件 [已实现 + 第一阶段]

扩展要操作画布，只能通过命令：

```text
UI / Agent / Plugin / Importer
        ↓
ResolvedCommand
        ↓
Transaction
        ↓
CommandEngine（插件校验 → ABAC → 提交）
        ↓
Document
        ↓
EventLog + InverseOp
```

规则：

1. 所有写操作只有一个路径。
2. 命令成功后必须产生事件。
3. 命令必须支持撤销重做。
4. 插件只订阅事件，不 hook 内部函数。
5. 事件回调不直接修改图，如需修改必须再发命令。

详见 [05-CANVAS_API.md](05-CANVAS_API.md)。

## 7. Agent 工具 [已实现]

Agent 通过工具操作画布。`canvas.connect_nodes` 默认创建普通无端口边；显式传 `source_port` 或 `target_port` 时使用端口连接模型（缺失的一侧默认 `out` / `in`）。详见 [09-AGENT_CORE.md](09-AGENT_CORE.md)。

```text
canvas.create_node
canvas.edit_node
canvas.move_node
canvas.connect_nodes
canvas.delete_node
canvas.query_graph
canvas.save_project
```

插件贡献的 `NodeOperationDescriptor` 会自动派生 Agent 工具：

```text
plugin.<plugin_id>.<operation>
```

`PluginRegistry::agent_tools()` 汇总描述符，`pg_agent_core::register_plugin_tools` 注册到 `ToolRegistry`。插件工具参数包含 `id` 与 `payload`，执行时转成 `ResolvedCommand::Custom`，仍经 `CommandEngine` 和 ABAC 校验。

### 7.1 独立插件工具 [已实现]

不依赖画布节点的插件工具通过 `manifest.tools` 声明（也可由原生插件实现 `Plugin::plugin_tools`），稳定 ID 为 `plugin.<plugin-id>.<name>`：

```toml
[[tools]]
name = "search"
risk = "network"
parameters = { type = "object", properties = { query = { type = "string" } }, required = ["query"] }
```

- 宿主通过 `PluginRegistry::plugin_tools()` / `plugin_tool(id)` 发现，`call_plugin_tool(id, args)` 路由到声明插件执行。
- 公司员工对话与后台消息使用 `PluginToolDispatcher` 包装现有 dispatcher：具备 `company.plugin.use` 能力的员工可见并调用这些工具；没有能力的员工不可见，直接调用返回能力错误。
- 插件工具调用每次写入 `plugin.tool.call` 审计（工具名、`ok`/`error`，不记录参数正文）；`network` 等风险沿用 Agent 审批策略（Trust 模式询问、后台自动拒绝）。
- 画布工作区 Agent 当前仍只消费节点操作型插件工具，独立插件工具暂未注入画布 Agent 面板。

规则：

- 工具参数使用 JSON schema 描述。
- 工具最终转成 `ResolvedCommand` 并经 `CommandEngine` 提交。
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

## 9. WASM 插件 [已实现 + 未来增强]

WASM 插件运行时已实现（`pg-wasm`，bincode ABI），每次调用使用全新 `wasmi` store 隔离，插件陷入或状态污染不影响宿主。

Guest ABI：

- `memory`、`alloc(size) -> ptr`
- `render(ptr, len) -> out_len`：bincode `NodeView` → `RenderDescriptor`
- `validate(ptr, len) -> out_len`：bincode `ValidationRequest`；0 表示放行，否则返回 bincode 错误字符串。**存在 `validate` 导出时，编码失败、陷入或返回畸形结果均 fail-closed 拒绝写入**；没有该导出则视为无校验钩子。
- `schemas(ptr, len) -> out_len`：bincode `Vec<ComponentSchema>`
- `tool_call(ptr, len) -> out_len`：bincode `PluginToolCallRequest { tool, arguments }`，输入参数为 JSON 字符串，输出 UTF-8 JSON；只允许声明过的插件工具 ID 调用。
- `panel(ptr, len) -> out_len`：bincode `PanelRequest { panel, action, payload }` 输入，输出 UTF-8 JSON `PanelDescriptor`（`blocks` 为声明式内容）；声明了 `[[panels]]` 的插件必须导出。

Host imports（模块 `env`）：

- `web_search(req_ptr, req_len, out_ptr, out_cap) -> out_len`：执行网络搜索并写入 UTF-8 JSON。只有 manifest `capabilities.network = true` 才允许发起网络请求，否则返回 `{"error":"plugin network capability is not enabled"}`。请求限 `query`（1–500 字符）、`limit`（1–10，默认 5）；Bing HTML 解析结果返回 `{provider, query, count, results:[{title,url,snippet}]}`；单次请求超时 10 秒并依次尝试 `www.bing.com` / `cn.bing.com`。

Manifest 扩展：

- `[[tools]]` 声明独立 Agent 工具（`name` / `label` / `description` / `risk` / `parameters`）；插件无需再从 WASM 导出工具描述符。
- 模块文件既可为 `.wasm` 二进制，也可为 `.wat` 文本源码（宿主用 `wat` 编译）。
- `capabilities.network` 已由宿主强制校验；`read_graph`/`write_graph` 仍由宿主注册边界隔离（插件不直接获得写入命令）；`register_panel` 面板已实现（声明式 `[[panels]]` + `panel` 导出），`shell` 尚未实现。

### 9.1 插件目录与设置页 [第一阶段]

设置 → 插件页面管理已安装插件：

- `pg-plugin-host` 扫描插件目录、校验 `plugin.toml` manifest、安装/移除插件、持久化启用状态。
- 启用/禁用、安装、移除均立即重建 `PluginRegistry`，画布通过 `AppState` 观察自动刷新。
- 无法解析的 manifest 或损坏的模块在列表中显示为“加载失败”并附原因，不会阻止其他插件加载；`build_registry` 跳过失败插件。
- manifest 字段均可缺省（未知字段忽略），模块路径禁止绝对路径与 `..` 逃逸；工具名、重复工具、风险与参数对象在 manifest 边界校验。
- 设置页显示插件类型、独立工具 ID、能力与能力校验说明（当前 `network` 强制）。

### 9.2 内置网络搜索插件 [已实现]

仓库 `plugins/web-search/` 提供可直接复制到 `<配置目录>/plugins/web-search/` 的网络搜索插件：

- manifest：`id = "plugin.web-search"`、`capabilities.network = true`、工具 `plugin.web-search.search`（`risk = "network"`，参数 `query` / `limit`）。
- guest：`plugin.wat`，薄转发 `tool_call` → `env.web_search`，自身不解析网络响应。
- 公司侧：员工对话与后台消息自动加载 `<配置目录>/plugins` 下的启用插件，通过 `PluginToolDispatcher` 暴露 `plugin.web-search.search`；需要 `company.plugin.use` 能力（L1/L2/L3 默认拥有），调用为 Network 风险需用户审批，写 `plugin.tool.call` 审计。未安装/禁用时零开销跳过。
- 启用后可在员工对话中让智能体调用 `plugin.web-search.search`（例如 `{"query":"Rust 2026 新特性","limit":5}`）。
- 测试：`pg-plugin-host` 实时 Bing 测试标记为 `#[ignore]`，需要时运行 `cargo test --package pg-plugin-host --test web_search_plugin -- --ignored --nocapture`。
- 插件自定义面板：manifest 增加 `[[panels]]` 与 `capabilities.register_panel = true` 校验；WASM 模块导出 `panel(ptr,len) -> i32`（bincode `PanelRequest` 输入、UTF-8 JSON `PanelDescriptor` 输出，支持 `heading`/`text`/`list`/`table`/`key_value`/`divider`/`button`）；`Plugin::plugin_panels`/`call_panel` 与 `PluginRegistry` 路由；公司工作台左侧导航「插件」打开 `PluginPanel`，按钮动作回传插件并刷新描述符。示例模板 `plugins/template/hello-tool` 同时演示工具与面板。
- 插件开发闭环：启动时自动创建/登记专用项目「Graphite 插件开发」（含 `plugins/hello-tool` 最小示例与 `plugins/web-search`），并给默认总智能体分配 `plugin-development` 技能文档；员工在项目内写 `plugin.toml` + 模块后，用 `company.plugin.install`（能力 `company.plugin.manage`，风险 Shell 需审批，写 `plugin.install` 审计）由宿主校验并复制到应用配置的 `plugins/<id>/`，下一轮请求加载插件工具。开发指南见 [插件开发 Runbook](runbooks/plugin-development.md)，模板位于 `plugins/template/hello-tool/`。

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

1. ~~将 `pg-app` 创建、删除、移动、编辑、连线迁移到统一命令入口。~~（已接入 `CommandEngine`：`AppState.engine` 为唯一写入门面）
2. 完善 `PluginRegistry` / 组件 schema 的内置节点类型。
3. 基于 `RenderDescriptor` 完善默认渲染。
4. 增加未知节点类型占位显示。

## 12. 暂不实现 [未来]

- 插件市场
- 自动布局插件（后续默认采用分层有向布局）
- 节点生命周期事件订阅（后续以 `pg-model` 订阅机制实现）
- 完整脚本引擎
- 多人协同扩展

## 13. 验收标准

- 新节点类型无需修改 `pg-model` enum。
- 插件不能绕过命令总线修改画布。
- 未知节点类型可以安全打开和保存。
- Agent 工具与 UI 操作产生同一批事件。
- 渲染层只读节点数据。
- 插件默认没有写权限。
