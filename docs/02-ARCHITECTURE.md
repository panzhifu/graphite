# [DOC-020] 架构设计

> 状态：当前实现说明 + 目标设计索引  
> 相关文档：[03-DATA_STRUCTURES.md](03-DATA_STRUCTURES.md)、[05-CANVAS_API.md](05-CANVAS_API.md)、[09-AGENT_CORE.md](09-AGENT_CORE.md)、[08-EXTENSIBILITY.md](08-EXTENSIBILITY.md)、[01-PLATFORM_DESIGN.md](01-PLATFORM_DESIGN.md)

## 1. 目标

本项目是一个 Rust 原生节点图工具，目标能力包括：

- 在 Linux 原生运行，不依赖 WebView、Electron 或 Taurau
- 使用多 crate 工作区隔离文档内核、交互、持久化与平台入口
- 文档内核确定性：命令、事件、撤销、同步可在任何机器上字节级复现
- 后续逐步加入 Agent 工具化、插件系统与多节点类型

当前阶段已完成：确定性文档内核（命令 / 事件 / 事务）、ABAC 权限、CRDT 文本、空间索引、渲染树、全局撤销历史、二进制持久化与同步游标、WASM 插件运行时、动作分发层、GPUI 画布应用。

## 2. 工作区结构

```text
graphite/
├── Cargo.toml                 # workspace 根配置
├── rust-toolchain.toml        # 工具链配置
├── crates/
│   ├── pg-geometry/           # 定点数几何、相机、变换
│   ├── pg-model/              # 文档内核：命令/事件/事务、ABAC、CRDT、索引、快照、同步
│   ├── pg-history/            # 文档本地历史的应用层接口
│   ├── pg-storage/            # .graphite 二进制持久化与云同步引擎
│   ├── pg-wasm/               # wasmi 插件运行时
│   ├── pg-plugin-host/        # 插件 manifest/目录/生命周期
│   ├── pg-updater/            # 更新清单解析、下载、SHA-256/Ed25519 校验
│   ├── pg-interaction/        # 选择、工具状态机、动作到命令映射
│   ├── pg-shortcuts/          # 快捷键 keymap 与解析
│   ├── pg-error/              # 统一错误码与结构化错误
│   ├── pg-log/                # 文件日志与脱敏
│   ├── pg-config/             # 应用配置（JSON）读写
│   └── pg-app/                # GPUI 应用入口
├── performance/               # 基准成员
└── docs/                      # 架构与设计文档
```

根 `Cargo.toml` 是纯 workspace 清单；应用入口在 `crates/pg-app`，`default-members` 包含 `pg-geometry`、`pg-model`、`pg-app`。

工作区使用 `resolver = "3"`；所有 crate 通过 `edition.workspace = true` 继承 `edition = "2024"`。

## 3. Crate 依赖方向 [已实现]

```mermaid
graph TD
    pg_geometry[pg-geometry] --> pg_model[pg-model]
    pg_error[pg-error] --> pg_model
    pg_geometry --> pg_interaction[pg-interaction]
    pg_error --> pg_interaction
    pg_model --> pg_interaction
    pg_model --> pg_storage[pg-storage]
    pg_model --> pg_history[pg-history]
    pg_model --> pg_wasm[pg-wasm]
    pg_model --> pg_plugin_host[pg-plugin-host]
    pg_model --> pg_workflow[pg-workflow]
    pg_error --> pg_workflow
    pg_wasm --> pg_plugin_host
    pg_error --> pg_shortcuts[pg-shortcuts]
    pg_error --> pg_config[pg-config]
    pg_error --> pg_log[pg-log]
    pg_model --> pg_app[pg-app]
    pg_interaction --> pg_app
    pg_config --> pg_app
    pg_log --> pg_app
    pg_updater[pg-updater] --> pg_app
```

依赖原则：

- `pg-geometry` 与 `pg-error` 不依赖任何上层 crate，也不依赖 GPUI
- `pg-model` 只依赖 `pg-geometry` 与 `pg-error`
- `pg-app` 是唯一组合所有 crates 的地方，也是唯一依赖 GPUI 的 crate
- `pg-storage`、`pg-history`、`pg-shortcuts`、`pg-wasm`、`pg-plugin-host` 是 `pg-app` 的正式依赖；插件管理走 `pg-plugin-host`
- `pg-workflow` 只读 `pg-model` 图快照，运行态由自身拥有，不依赖 GPUI，也不直接写 `Document`

## 4. 各 Crate 职责

### 4.1 pg-geometry [已实现]

纯几何基础层，全部数值使用定点数 `Fixed(i64)`，保证文档、事件与撤销历史跨机器字节级可复现：

- `Fixed`：定点数（`FIXED_SCALE`），`from_f64` / `to_f64` 转换
- `Point2D` / `Vector2D` / `Size2D` / `Rect`
- `Transform2D`：节点平移与尺寸
- `Camera`：世界与屏幕坐标互转、以指针为中心缩放、平移、`MIN_SCALE` / `MAX_SCALE` 约束

### 4.2 pg-model [已实现]

确定性文档内核，采用 Loro 范式：`OpLog`（append-only 因果操作历史）是事实来源，`DocState`（可见状态）是其投影。`Document` 通过 Deref 委托状态读 API，上层无感知。事件日志作为兼容视图保留。

核心模块：

| 模块 | 职责 |
| --- | --- |
| `document` | `Document`（OpLog + DocState 门面）、提交与查询 |
| `doc_state` | `DocState`：可见状态投影（节点/边/文本/空间索引/state_version） |
| `oplog` | `OpLog` / `OpEntry`：append-only 因果 DAG、ops_since、shallow_snapshot |
| `frontier` | `Frontiers` / `OpId`：因果 DAG 尖端，紧凑版本引用 |
| `version_vector` | `VersionVector`：per-actor 因果摘要，同步差集 |
| `undo_manager` | `UndoManager`：本地单 peer 结构化撤销，撤销以补偿 op 追加到 OpLog |
| `command` | `Command` / `ResolvedCommand` / `Transaction` / `ReadSet` |
| `event` | `Event` / `EventLog` / `InverseOp`（精确逆操作） |
| `engine` | `CommandEngine`：插件校验 → ABAC → 提交的唯一写入入口 |
| `abac` / `principal` | `Principal`（User / Agent / Service）、`Policy` / `PolicySet` / `Decision` |
| `geometry` | `WorldBounds` / 父子世界坐标、环检测 |
| `group` | 分组容器：`plan_group` / `plan_ungroup` / `fit_command`，复用 `parent/children` 与命令总线 |
| `composite` | 复合笔记块：`CompositeBlocks` / `BlockKind` / `BlockId`，以版本化属性保存有序段落、公式、代码和图片 / 视频 / 音频块；媒体字节存于 `AssetStore`，块不是图节点 |
| `style` | `NodeStyle` / `resolve_style`：属性中的可序列化节点样式与继承解析 |
| `plugin` | `Plugin` trait、`PluginRegistry`、`RenderDescriptor`、`ToolDescriptor`、`NodeView` |
| `component` | 组件 schema 与属性存储 |
| `text` | CRDT 文本缓冲（`TextBuffer` / `TextOp` / `CharId`） |
| `rtree` / `spatial` | R-tree 空间索引与矩形查询 |
| `render_tree` | 按相机视口裁剪的渲染树 |
| `snapshot` | `DocumentSnapshot`：bincode 序列化（`MAGIC` / `BINARY_VERSION=4`），含 OpLog 与 shallow snapshot；**不兼容旧版本文件** |
| `sync` | `SyncCursor` / `ChangeSet` / `VersionVector`：增量同步与远端变更合并 |
| `migration` | 版本迁移注册表 |

不变量：

- 删除节点时级联删除关联边与后代
- 边必须引用存在的节点
- 写入前先经插件 `validate` 与 ABAC `Decision`
- 事件日志只追加，不原地修改

### 4.3 pg-history [已实现]

每份文档由 `UndoManager` 维护当前本地 actor 的撤销和重做记录。

- `DocumentHistory::with_limit` 控制历史栈上限；容量限制在事务提交后执行
- UI 路径：`AppState::commit_commands` → `CommandEngine::submit_silent`（插件校验 + ABAC + 提交）
- Agent 审批路径：`CommandEngine::submit_approved_agent_silent` 将用户批准的 Agent 事务纳入同一撤销栈，事件仍由 Agent 署名
- `undo` / `redo` 复用 `CommandEngine::undo` / `redo`（即 `Document` 自身的事务撤销与重做路径），事件日志与撤销标记同步更新
- 远端重放不改变本地历史
- 整体文档替换（切标签 / 导入 / 重置）走 `CommandEngine::replace_document`，不进撤销栈

### 4.4 pg-storage [已实现]

本地优先持久化：

- `DocumentStore` trait：`save` / `load` / `list` / `delete`
- `FileSystemStore`：每个文档一个 `.graphite` 文件，先写临时文件再原子重命名
- `SyncEngine` + `CloudStore`（含 `InMemoryCloud`）：基于事件的增量同步与冲突报告

### 4.5 pg-wasm [已实现]

基于 `wasmi` 的插件运行时：

- 每次调用实例化全新隔离 store，guest 陷入或状态污染不影响宿主
- ABI：`alloc` / `render` / `validate` / `schemas`，缓冲区使用 bincode 编码
- `WasmPlugin` 实现 `pg_model::Plugin`，与原生插件走同一校验管线

### 4.6 pg-interaction [已实现]

纯逻辑交互层，无 GUI 依赖，宿主喂入世界坐标指针事件：

- `Selection`：选中集
- `snap`：智能吸附与对齐辅助线（`SnapSettings` / `snap_move` / `SnapGuide`）
- `ToolState`：Select / Hand 工具状态机，产出 `ToolOutcome::Commands`；拖动时应用吸附并输出辅助线
- `dispatch_action`：动作 ID → `ActionOutcome`（命令、选择、缩放、撤销重做、保存等声明式结果），由宿主执行

### 4.7 pg-shortcuts [已实现]

- `ActionId` / `ContextId`（`global` / `canvas` / `text_edit`）
- 默认 keymap 与解析器

### 4.8 pg-error [已实现]

- `ErrorCode`：27 个稳定错误码（`CONFIG_*` / `PROJECT_*` / `STORAGE_IO_ERROR` / `PLUGIN_LOAD_FAILED` / `PERMISSION_DENIED` / `COMMAND_REJECTED` / `UNKNOWN_NODE` 等），`ErrorCode::ALL` 枚举全部
- `ErrorSeverity`：Info / Warning / Error / Fatal
- `StructuredError` trait 与 `AppError`（code + severity + message + fields + source + context），公共 API 统一使用 `AppResult<T>`
- UI 侧由 `pg-app::ui_error::UiError` 投影为错误码 + 安全主题并本地化；`pg_log::log_error` 记录完整错误链与字段

### 4.9 pg-log [已实现]

- `init` / `flush` / `safe_path`，`LogConfig`（目录、大小、轮转、级别）
- `FileSink` / `RingSink` / `StderrSink`
- `LogEntry` 结构化字段；路径脱敏

### 4.10 pg-config [已实现]

- `AppConfig`：`version` / `log` / `appearance` / `editor` / `sync` / `update` / `shortcuts`，全部字段可缺省
- `FileConfigStore`：`config.json` 读写，临时文件原子替换
- 缺失字段使用默认值，未知字段忽略（向前兼容）

### 4.11 pg-updater [已实现]

半自动/自动软件更新的纯逻辑层，不依赖 GPUI：

- `UpdateManifest` / `ReleaseAsset` / `InstallPlan`：版本化更新清单与平台资产数据形状
- `check_for_update`：语义化版本比较，选择当前 `OS-ARCH` 资产
- `fetch_and_verify`：HTTPS 流式下载到 `.partial`，SHA-256 + Ed25519(`version|sha256`) 验签后原子落盘
- `graphite-updater-apply`：已签名 helper，等待主程序退出后替换 exe 并重启
- `pg-updater-sign`（`sign` feature）：密钥生成与发布清单签名工具，CI 使用

详见 [13-UPDATES.md](13-UPDATES.md)。

### 4.12 pg-app [已实现]

GPUI 桌面应用入口，当前模块：

- `main.rs`：配置加载、日志初始化、按键绑定、窗口创建
- `canvas_view.rs`：画布渲染（渲染树 + 视口裁剪）、指针交互、动作分发
- `actions.rs`：GPUI Action 类型与 KeyBinding

当前 UI 通过 `pg-interaction::dispatch_action` 与 `ToolState` 生成命令，经 `AppState::commit_commands` → `CommandEngine::submit_silent` 提交并进入全局撤销栈。撤销和重做快捷键可通过 `keymap.json` 配置。经用户审批的 `canvas.undo` 也会撤销最近一次本地编辑。

### 4.13 pg-workflow [已实现：最小内核，可选 feature]

图工作流运行时，见 [15-WORKFLOW_RUNTIME.md](15-WORKFLOW_RUNTIME.md)。

`pg-workflow` 不是思维导图开发的前置依赖。`pg-app` 默认 feature 为空；只有启用 `workflow` feature 时才引入该 crate。二次开发也可以直接依赖 `pg-workflow`，不经过 `pg-app`。

当前实现：

- `ExecutionPlan::from_document`：从 `Document` 生成只读执行计划
- `WorkflowRuntime`：启动、单步推进、运行到完成
- `NodeExecutorRegistry` / `NodeExecutor`：节点执行器扩展点
- `ExecutionState` / `ExecutionEvent`：运行状态与可观察事件
- 内置 `workflow.start` 执行器

约束：

- 不依赖 GPUI
- 不写 `Document`
- 不调用 `CommandEngine`
- 结果需要落盘或回写画布时，由宿主另行提交命令

### 4.14 已删除的旧 crate [已废弃]

以下 crate 在 `ebd8e28` 重构中删除，文档中如再出现请以本表为准：

| 旧 crate | 替代方案 |
| --- | --- |
| `pg-runtime` | `pg-model::CommandEngine` + `Document` |
| `pg-render` | `pg-app` 内基于 `RenderDescriptor` 的绘制 |
| `pg-camera` | `pg-geometry::Camera` |
| `pg-i18n` | `pg-app::i18n`（TOML 多语言，当前 11 种） |
| `pg-agent-core` | 已于同名 crate 重建，见 [09-AGENT_CORE.md](09-AGENT_CORE.md) |
| `pg-editor`（计划中） | `pg-interaction` |

## 5. 数据结构原则

详见 [03-DATA_STRUCTURES.md](03-DATA_STRUCTURES.md)。

核心原则：

- 坐标使用定点数 `Fixed`，保证确定性与跨机器复现
- 节点与边使用 UUID（v7）稳定 ID，删除后不复用
- 边必须引用存在的节点；删除节点时级联删除关联边
- 图数据层不依赖任何 UI 框架
- 文档二进制格式带 `MAGIC` 与 `BINARY_VERSION`

## 6. 输入状态机 [已实现]

交互由 `pg-interaction::ToolState` 承载：

| 操作 | 行为 |
| --- | --- |
| 鼠标滚轮 | 以指针为中心缩放 |
| 中键拖拽 | 平移相机 |
| 按住 `W` / `A` / `S` / `D` | 平移相机（宿主层逐帧驱动，松开即停，需画布聚焦） |
| 左键点击节点 | 选中 |
| 右键点击节点 | 节点菜单（复制 / 删除 / 属性） |
| 右键点击空白处 | 快捷创建菜单（从统一节点注册中心读取类型） |
| 右键拖拽空白处 | 划线预览并批量删除节点与连线 |
| 左键拖拽节点 | 移动（Shift 追加选择） |
| `Ctrl` / `Cmd` + 左键拖动单选主题 | 整体移动该主题及其后代，保留相对位置。按 `Esc` 取消 |
| 框选 | 拖出矩形选择 |
| 双击画布空白处 | 在指针处放置默认尺寸矩形节点（无需先选工具） |
| 创建工具（R/O）下拖拽 / 双击 | 画出对应节点 / 放置该类型的默认尺寸节点（宿主层实现） |
| `Backspace` / `Delete` | 删除选中（`canvas.delete`，由 keymap 驱动） |
| `Ctrl+A` / `Cmd+A` | 全选 |
| `Ctrl+G` / `Cmd+G` | 将选中节点分组到容器（一次撤销） |
| `Ctrl+Shift+G` / `Cmd+Shift+G` | 取消分组，恢复成员到容器父级 |
| `Ctrl+Alt+G` / `Cmd+Option+G` | 显示或隐藏画布网格 |
| `Shift+V` / `Shift+A` | 切换到视频或音频节点创建工具 |
| `Ctrl+Z` / `Ctrl+Shift+Z`（Cmd 同） | 撤销 / 重做（可通过 `keymap.json` 重绑定） |
| `Ctrl+0` / `Ctrl+9`（Cmd 同） | 放大 / 缩小 |
| `Tab` | 在单选主题右侧创建子主题，自动进入编辑 |
| `\` | 在同一父主题下追加同级主题，根主题无此操作 |
| `Enter` | 编辑选中主题，矩形文字写入 CRDT。提交后回到画布 |
| `←` / `→` | 选择父主题或首个子主题 |
| `↑` / `↓` | 按纵向位置选择上一或下一同级主题 |
| `Alt+Shift+F` | 单选任一主题，将所在整棵思维导图向右整理，根主题位置不变 |

画布聚焦时使用上述快捷键。文本编辑时保留输入法与字符输入，按 Enter 提交后再继续生长。新节点与分支连线一次撤销，文字修改单独撤销。思维导图主题内置节点不声明端口：新主题只写入空端口列表，不显示端口圆点，节点主体拖到另一个节点生成 `DEFAULT_EDGE_KIND` 普通边。`BRANCH` 仍是节点到节点、无 `ENDPOINTS` 属性，且只有它参与树关系；普通无端口边仅用于跨链接或普通关系，分组父子关系保持原义，不进入树遍历。新增主题避让现有节点，不移动已排好的分支。

`ToolState::begin_subtree_move` 按画布实测范围命中单选主题。`pg_model::mindmap::SubtreeMove` 校验祖先链，沿 `BRANCH` 向下收集移动范围，记录文档版本和原始变换。预览按起点到当前指针的世界坐标位移计算，绕过吸附和碰撞推挤。松手时若文档版本或选区已变则放弃，否则按最后一次预览的位移在同一事务中提交所有 `SetTransform`。零位移或坐标越界时清空预览，不写历史。

整树整理可从根、分支或叶子触发，保留当前选择和视角。同级主题按整理前的中心纵坐标从上到下排列，纵坐标相同时按节点 ID 排序。`pg_model::mindmap::layout_right` 使用画布实测边界，自底向上计算每棵子树占用的高度，再从根向右放置。父子水平间距为 60，同级子树垂直间距为 24，均为画布单位。普通连线不参与遍历，连线数据不变，端点随主题移动。其他树和散点保持原位，不参与本树避让。

整理只将位置变化的主题作为一批 `SetTransform` 提交，一次撤销或重做覆盖整棵树。重复整理未产生位移时不写历史。多选、孤立节点、拖动中、文本编辑、输入法优先输入或按键自动重复时不触发整理。树中有锁定、隐藏、分组容器或组内节点，或存在环、多父、缺失端点、无效边界时，整棵树保持原状。

分支折叠用独立的 `NodeFlags::BRANCH_COLLAPSED` 位，经 `SetNodeFlag` 写入文档历史。模型从专用 `BRANCH` 边推导后代可见性，渲染、命中、连线和导航复用该结果。隐藏后代的空间边界仍保留，供整支拖动与整树整理使用。

思维导图主题使用轻量笔记节点（`SIMPLE_NOTE_KIND`），面板只有一行 `note.title` 文本字段，规格尺寸 220 × 90（不含端口布局附加空间）；由 `Tab` / `\`、双击空白或纯文本粘贴创建。需要正文、公式、代码或媒体块时，可按需从创建面板创建复合笔记节点（`COMPOSITE_KIND`）：新建复合笔记时同时写入一个段落块和一个公式块，内容保存在 `graphite.composite.blocks` 版本化属性中。复合笔记右键可继续插入代码、图片、视频或音频块，代码块可点击编辑，媒体块可双击替换、点击删除。块是节点内部内容，不是图节点，不进入 `BRANCH` 边集或分组 `parent/children`。版本 1 仅含段落 / 公式，加入代码或媒体后升级为版本 2；媒体块只持有 `AssetRef`，字节存于文档 `AssetStore`。公式渲染由 `pg-app` 调用 `ratex-gpui` 完成，并按源文本、字号和 DPR 缓存；解析失败时显示原始源码。`pg-model` 不依赖公式、GPUI 或字体库。

## 7. 验证策略

当前已实现的测试：

- `pg-geometry`：定点数、变换、相机单元测试
- `pg-model`：引擎、插件校验、ABAC、CRDT 文本、文档提交（`tests/`）
- `pg-history`、`pg-storage`、`pg-wasm`、`pg-interaction`、`pg-shortcuts`、`pg-error`、`pg-log`、`pg-config` 单元测试
- `pg-app`：`examples/core_self_check.rs` 集成自检

GPUI 渲染与真实交互需要手动在 Linux 桌面环境验证。

## 8. 设计文档索引

| 文档 | 内容 |
| --- | --- |
| [10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md) | 文档状态标签与写法 |
| [05-CANVAS_API.md](05-CANVAS_API.md) | 画布当前路径与目标 API |
| [03-DATA_STRUCTURES.md](03-DATA_STRUCTURES.md) | 几何、图模型、存储结构 |
| [06-ERROR_HANDLING.md](06-ERROR_HANDLING.md) | 错误码、严重级别、跨层转换 |
| [07-LOGGING.md](07-LOGGING.md) | 日志级别、target、脱敏、轮转 |
| [08-EXTENSIBILITY.md](08-EXTENSIBILITY.md) | 节点类型、命令事件、插件路线 |
| [04-API_PRINCIPLES.md](04-API_PRINCIPLES.md) | 公共 API 设计原则 |
| [01-PLATFORM_DESIGN.md](01-PLATFORM_DESIGN.md) | 平台化总体方案 |
| [09-AGENT_CORE.md](09-AGENT_CORE.md) | Agent 核心运行时（已实现） |
| [11-AI_WORKFLOW.md](11-AI_WORKFLOW.md) | AI Agent 开发流程 |
| [12-SQLITE_STORAGE.md](12-SQLITE_STORAGE.md) | SQLite 数据管理设计 |
| [13-UPDATES.md](13-UPDATES.md) | 软件更新机制 |
| [14-BRANCH_STRATEGY.md](14-BRANCH_STRATEGY.md) | 双分支并行开发策略与参考项目管理 |
