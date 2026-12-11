# 架构设计

## 1. 目标

本项目是一个类 Project Graph 的 Rust 原生节点图工具，目标能力包括：

- 在 Linux 上原生运行，不依赖 WebView、Electron 或 Tauri
- 使用多 crate 工作区隔离纯逻辑、数据模型、渲染与平台入口
- 第一阶段优先实现画布：相机、点阵背景、节点与连线绘制、基础交互
- 后续逐步加入工程保存、撤销重做、多节点类型、主题与扩展能力

当前阶段已完成数据结构、相机、画布绘制、键盘输入、节点交互、历史操作、工程存储、多标签页、统一主题，并已将 Agent 核心接入 `pg-app`。

## 2. 工作区结构

```text
graphite/
├── Cargo.toml                 # workspace 根配置
├── rust-toolchain.toml        # nightly 工具链配置
├── crates/
│   ├── pg-geometry/           # 纯几何数据结构
│   ├── pg-model/              # 图数据结构
│   ├── pg-camera/             # 相机与坐标变换
│   ├── pg-render/             # GPUI 画布绘制
│   ├── pg-shortcuts/          # 应用内键盘输入系统
│   ├── pg-history/            # 基于 GPUI UndoHistory 的历史封装
│   ├── pg-error/              # 统一错误类型
│   ├── pg-config/             # 配置读取与保存
│   ├── pg-i18n/               # 多语言文本
│   ├── pg-log/                # 文件日志与脱敏
│   ├── pg-runtime/            # 画布运行时、命令总线、事件总线
│   ├── pg-storage/            # 工程文件读写
│   ├── pg-agent-core/         # Agent 核心运行时
│   └── pg-app/                # GPUI 应用入口
├── docs/                      # 架构与设计文档
│   ├── ARCHITECTURE.md
│   ├── DATA_STRUCTURES.md
│   ├── AGENT_CORE.md
│   ├── AI_WORKFLOW.md
│   ├── API_PRINCIPLES.md
│   ├── PLATFORM_DESIGN.md
│   ├── CANVAS_API.md
│   ├── STATUS_CONVENTIONS.md
│   ├── ERROR_HANDLING.md
│   ├── LOGGING.md
│   └── EXTENSIBILITY.md
└── examples/                  # 旧单 crate 示例，当前不参与构建
```

根 `Cargo.toml` 是纯 workspace 清单，不再包含根包。原 `src/` 演示入口已删除，应用入口统一在 `crates/pg-app`。

工作区使用 `resolver = "3"`；所有 crate 通过 `edition.workspace = true` 继承 `edition = "2024"`。

`default-members` 设置为 `["crates/pg-app"]`，因此在根目录直接执行 `cargo run` 会启动 `pg-app`。

## 3. Crate 依赖方向

```mermaid
graph TD
    pg_geometry[pg-geometry] --> pg_model[pg-model]
    pg_geometry --> pg_camera[pg-camera 计划中]
    pg_model --> pg_editor[pg-editor 计划中]
    pg_camera --> pg_render[pg-render]
    pg_model --> pg_render
    pg_geometry --> pg_render
    pg_geometry --> pg_shortcuts[pg-shortcuts]
    pg_render --> pg_app[pg-app]
    pg_shortcuts --> pg_app
    pg_editor --> pg_app
    pg_model --> pg_storage[pg-storage 计划中]
    pg_storage --> pg_app
```

依赖原则：

- `pg-geometry` 不依赖任何上层 crate，也不依赖 GPUI
- `pg-model` 只依赖 `pg-geometry`
- `pg-camera` 只依赖 `pg-geometry`
- `pg-render` 可以依赖 GPUI，但不应直接修改图数据
- `pg-shortcuts` 负责键盘 Action、keymap 和连续按键状态，不持有业务数据
- `pg-config` 依赖 `pg-error` 统一配置错误处理
- `pg-app` 是唯一组合所有 crates 的地方

## 4. 各 Crate 职责

### 4.1 pg-geometry

纯几何基础层，提供：

- `Point2D`
- `Vector2D`
- `Size2D`
- `Rect`

这一层负责坐标运算、矩形命中、包围盒计算，不关心节点业务含义。

### 4.2 pg-model

图数据模型层，提供：

- `NodeId` / `EdgeId`
- `Node` / `NodeKind`
- `Edge` / `EdgeKind`
- `Graph`
- `GraphError`

这一层维护节点、连线及其不变量，不依赖 GPUI、文件系统或 UI 状态。

### 4.3 pg-camera

相机层，已实现：

- 世界坐标与屏幕坐标互转
- 鼠标位置为中心的缩放
- 屏幕增量平移
- `zoom_to_fit`
- 缩放范围约束
- 无效输入保护

第一版为直接缩放，`target_scale` 字段保留给后续平滑动画使用。

### 4.4 pg-render

渲染层，已实现：

- 点阵背景
- X/Y 轴略大、略亮的点
- 节点矩形与文本
- 连线绘制
- 基于缩放的点阵 LOD

尚未实现：选中态、视口裁剪。

### 4.5 pg-shortcuts

应用内键盘输入系统，已实现：

- 定义 `pg` namespace 下的 Action
- 注册默认 keymap
- 通过 `Canvas` key context 绑定快捷键
- `MovementKeys`：跟踪 W/A/S/D 按键状态
- 将多个方向键合成为屏幕空间移动增量
- `Enter` 编辑当前选中节点
- `Esc` 清空当前交互和移动键状态

当前快捷键：

| 快捷键 | Action | 行为 |
| --- | --- | --- |
| `Ctrl+N` | `AddNode` | 添加节点 |
| `Tab` | `CreateChildNode` | 从选中节点创建子节点并连线 |
| `Alt+N` / `Alt+Tab` | `CreateSiblingNode` | 创建同级节点；若存在父节点则连到同一父节点 |
| `Enter` | `EditNode` | 编辑选中节点 |
| `Alt+T` | `ToggleTheme` | 切换浅色/深色主题 |
| `Ctrl+T` | `NewTab` | 新建标签页 |
| `Ctrl+L` | `ToggleLanguage` | 切换中文/英文 |
| `Ctrl+0` | `ResetCamera` | 重置相机 |
| `Ctrl+Shift+F` | `ZoomToFit` | 缩放到内容 |
| `Ctrl+Z` | `Undo` | 撤销 |
| `Ctrl+Shift+Z` / `Ctrl+Y` | `Redo` | 重做 |
| `Ctrl+O` | `OpenProject` | 打开工程 |
| `Ctrl+S` | `SaveProject` | 保存工程 |
| `Ctrl+Shift+S` | `SaveProjectAs` | 另存为 |
| `Esc` | `CancelInteraction` | 取消当前交互 |
| `Ctrl+Enter` | `RunAgent` | 用提示词运行 Agent |

预留 Action：`DeleteSelection`。

后续键盘输入可以扩展为命令层：

```rust
pub enum CanvasCommand {
    Pan { delta: Vector2D },
    ZoomAt { screen_point: Point2D, factor: f32 },
    SelectNode { id: NodeId },
    MoveNode { id: NodeId, delta: Vector2D },
    CreateNode { world_position: Point2D },
}
```

### 4.6 pg-history

撤销/重做历史基础设施，已实现：

- 直接复用 `gpui_base::UndoHistory<T>`
- 默认历史栈上限 `200`，实际使用 `AppConfig.history_limit`
- 导出 `UndoHistory`
- 提供 `create_history()` 工厂函数
- `GraphChange` 图编辑命令：
  - `AddNode`
  - `RemoveNode`
  - `MoveNode`
  - `EditText`
  - `AddEdge`
  - `RemoveEdge`

已接入创建节点、删除节点、移动节点、编辑文本、创建连线、右键擦除。

### 4.7 pg-error

统一错误类型，已实现：

- 使用 `thiserror::Error` 自动生成 `Display` / `Error::source`
- `AppError`
  - `Io`
  - `Config`
  - `Storage`
  - `Other`
- `AppResult<T>`
- 从 `std::io::Error`、`String`、`&str` 自动转换

### 4.8 pg-config

配置管理，已实现：

- `AppConfig`
  - `language`
  - `theme`
  - `wasd_speed`
  - `history_limit`
  - `autosave`
  - `agent_model`
- TOML 读取与保存
- JSON 序列化与反序列化
- 缺失配置时使用默认值
- 配置校验
- `default_config_path()`：基于 `dirs::config_dir()`

已接入 `pg-app` 的主题和 WASD 速度配置。

### 4.9 pg-editor（计划中）

编辑器状态层，负责：

- 当前选中集
- 交互状态机
- 命令执行
- 撤销与重做

### 4.10 pg-storage

工程持久化层，当前已实现：

- `.pg.json` 工程读写
- `FORMAT_VERSION = 2`
- 保存节点、连线、相机位置与缩放
- 加载时校验版本与连线端点
- 使用 `serde_json`，保持可读、便于调试

暂未实现：

- 自动保存与备份
- `.prg` 兼容导入器
- 二进制紧凑格式

### 4.11 pg-agent-core

Agent 核心运行时，当前已实现：

- 基于 DeepSeek Harness 的 core 分层设计
- append-only `Session` 事件日志
- `SessionSeq` 单调递增序号
- `SessionEvent` 事件模型
- JSONL 会话持久化
- `ToolRegistry` 工具注册与执行
- `ModelAdapter` 模型端口
- `MockModelAdapter` 测试适配器
- `AgentLoop` 的 turn / step 主循环
- `DeepSeekAdapter`：真实 DeepSeek Chat Completions 请求与 SSE 流解析
- `AgentStreamEvent`：文本增量、工具调用与回合结束事件
- `PermissionPolicy` / `ApprovalResolver`：基于工具风险的权限决策
- `SessionStore`：多会话索引与 JSONL 持久化
- `LocalSubAgentSpawner`：带父子会话和委派深度限制的子 Agent

当前限制：

- 工具集仍为空，尚未把画布操作暴露成 Agent 工具
- 权限决策尚未提供 UI 审批弹窗
- 尚无 MCP、上下文压缩、reasoning 记录

详细设计见 [AGENT_CORE.md](AGENT_CORE.md)。

### 4.12 pg-runtime

画布运行时，第一阶段已实现：

- `Document`：拥有 `Graph`、`Camera` 与历史
- `CanvasCommand`：节点、连线、相机写入命令
- `CommandBus`：统一执行入口，自动记录历史并产生事件
- `CanvasApi`：创建文档、执行命令、只读快照、撤销重做、事件订阅
- `CanvasEvent`：节点、连线、相机变化通知
- `NodeView` / `EdgeView` / `GraphSnapshot`：只读查询视图

当前状态：

- `pg-app` 已接入 `pg-runtime`
- `Graph`、`Camera`、撤销历史与 dirty 状态由运行时 `Document` 唯一持有
- UI 写入统一走 `CanvasCommand`，读取通过运行时只读查询
- `DocumentState` 只保留标签页、选择、拖拽、编辑框等 UI 状态

### 4.13 pg-app

应用入口层，当前已实现：

- `main.rs`：应用启动、配置加载、窗口创建
- `app_state.rs`：`AppState` 结构与共享辅助函数
- `app_state_impl.rs`：生命周期、配置与 Agent 面板命令
- `app_state_interaction.rs`：节点、连线、文本编辑与拖拽
- `app_state_project.rs`：保存、打开、标签页、相机与撤销重做
- `app_state_input.rs`：键盘、鼠标与滚动输入
- `runtime_state.rs`：标签页到运行时文档的映射
- `app_view.rs`：`Render` 实现与画布/输入事件
- `agent_panel.rs`：Agent 提示词与流式输出面板
- `input.rs`：输入辅助函数
- `theme.rs`：gpui-kit 全局主题与画布调色板
- `workspace.rs`：多标签页文档状态
- `tab_bar.rs`：标题栏内标签页
- `title_bar.rs`：Argus 风格标题栏与窗口控制按钮

功能包括：

- 创建 GPUI application
- 加载 `AppConfig`
- 切换并保存中文/英文语言
- 切换并保存浅色/深色主题
- 创建窗口
- 持有当前 `Graph`
- 提供画布、相机、节点交互与 Argus 风格标题栏
- 在右侧 Agent 面板中维护提示词、会话和流式输出
- 使用后台线程运行 DeepSeek SSE 请求，避免阻塞 UI
- 通过 `DEEPSEEK_API_KEY` 和 `AppConfig.agent_model` 创建模型适配器

后续将负责：

- 把画布操作暴露为 Agent 工具
- 增加权限审批 UI
- 组合菜单与更完整的编辑器 UI

平台化设计见 [PLATFORM_DESIGN.md](PLATFORM_DESIGN.md)。

画布 API 设计见 [CANVAS_API.md](CANVAS_API.md)。

AI 工作流规范见 [AI_WORKFLOW.md](AI_WORKFLOW.md)。

API 设计原则见 [API_PRINCIPLES.md](API_PRINCIPLES.md)。

## 5. 数据结构原则

详见 [DATA_STRUCTURES.md](DATA_STRUCTURES.md)。

核心原则：

- 坐标使用 `f32`，后续如发现精度问题可局部升级
- `Rect` 原点在左上角，宽高非负
- Node 与 Edge 使用单调递增 ID，删除后不复用
- Edge 必须引用存在的 Node
- 删除 Node 时自动删除关联 Edge
- 图数据层不依赖任何 UI 框架

## 6. 第一阶段画布计划

第一阶段只做画布 MVP：

1. 无限画布
2. 点阵背景
3. 相机平移与缩放
4. 鼠标位置为中心缩放
5. 创建文本节点
6. 选中节点
7. 拖拽节点
8. 绘制节点与连线
9. 删除节点
10. 窗口 resize 自适应

暂不实现：

- `.prg` 文件兼容
- 多节点类型
- 撤销重做
- 主题切换动画
- Minimap
- 历史树
- 扩展系统

## 7. 输入状态机

画布交互使用明确状态，避免手势过程中模式跳变：

```rust
enum InteractionState {
    Idle,
    Panning { last_screen: Point2D },
    DraggingNode { id: NodeId, offset: Vector2D },
    BoxSelecting { start: Point2D, current: Point2D },
}
```

计划输入规则：

| 操作 | 行为 |
| --- | --- |
| 鼠标滚轮 | 以指针位置为中心缩放 |
| 触控板双指滚动 | 平移 |
| 触控板捏合 | 缩放，后续支持 |
| `W` / `A` / `S` / `D` | 持续移动相机 |
| 中键拖拽 | 平移 |
| 空格 + 左键拖拽 | 平移 |
| 左键点击节点 | 选中 |
| 左键拖拽节点 | 移动节点 |
| `↑` / `↓` / `←` / `→` | 按 16px 步长移动选中节点 |
| `Shift + 左键拖拽节点` | 从节点创建连线，释放到目标节点完成 |
| 连线方向 | 按节点相对位置固定为右→左、左→右、下→上或上→下 |
| 左键双击空白 | 创建文本节点 |
| 右键按下并滑动经过节点 | 进入擦除模式并删除经过的节点 |
| 双击节点 | 编辑节点文本 |
| `Enter` / 输入框失焦 | 提交文本编辑 |
| `Shift + Enter` | 节点文本换行 |
| 文本变化 | 节点尺寸自动适应文本 |

GPUI 的 `ScrollEvent` 可区分 `ScrollDelta::Lines` 与 `ScrollDelta::Pixels`，有利于把普通滚轮与精确触控板输入分开处理。

## 8. Linux 原生注意事项

当前 `gpui-kit 0.13.0` 默认包含：

- `gpui-pre`
- `x11`
- `wayland`
- `runtime_shaders`

因此 Linux 原生绘制基础可用。但需要注意：

- X11 与 Wayland 的滚轮精度可能不同
- 触控板捏合行为需要在真实设备上验证
- 中文字体与 emoji 渲染需要单独验证
- 运行时 shader 编译依赖系统图形栈
- 点阵与文本在高缩放比例下需要 LOD 或字体回退

## 9. 验证策略

当前已完成：

- `pg-geometry` 单元测试
- `pg-model` 单元测试
- `pg-camera` 单元测试
- `pg-render` 单元测试
- `pg-shortcuts` 单元测试与编译验证
- `pg-history` 单元测试与编译验证
- `pg-error` 单元测试与编译验证
- `pg-config` 单元测试与编译验证
- `pg-agent-core` 单元测试与编译验证
- `pg-shortcuts` 单元测试与编译验证
- `pg-app` 编译与首次启动验证

后续每新增一个 crate，应补充对应纯逻辑测试：

- `pg-camera`：坐标转换往返、缩放锚点、边界缩放
- `pg-shortcuts`：后续 keymap 自定义与命令映射
- `pg-editor`：状态机与撤销重做
- `pg-storage`：保存/读取与版本迁移

GPUI 渲染与真实交互需要手动在 Linux 桌面环境验证。

## 10. 设计文档索引

| 文档 | 内容 |
| --- | --- |
| [STATUS_CONVENTIONS.md](STATUS_CONVENTIONS.md) | 文档状态标签与写法 |
| [CANVAS_API.md](CANVAS_API.md) | 画布当前路径与目标 API |
| [DATA_STRUCTURES.md](DATA_STRUCTURES.md) | 几何、图模型、存储结构 |
| [ERROR_HANDLING.md](ERROR_HANDLING.md) | 错误码、严重级别、跨层转换 |
| [LOGGING.md](LOGGING.md) | 日志级别、target、脱敏、轮转 |
| [EXTENSIBILITY.md](EXTENSIBILITY.md) | 节点类型、命令事件、插件路线 |
| [API_PRINCIPLES.md](API_PRINCIPLES.md) | 公共 API 设计原则 |
| [PLATFORM_DESIGN.md](PLATFORM_DESIGN.md) | 平台化总体方案 |
| [AGENT_CORE.md](AGENT_CORE.md) | Agent 核心运行时 |
| [AI_WORKFLOW.md](AI_WORKFLOW.md) | AI Agent 开发流程 |
