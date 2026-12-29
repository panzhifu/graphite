<div align="center">
  <img src="assets/graphite-icon.svg" alt="Graphite 图标" width="128" height="128" />
</div>

# [DOC-000] Graphite

Graphite 是一个基于 Rust 与 GPUI 的原生桌面画布底座，面向流程图、知识图谱、AI Agent 编排画布等场景。它提供确定性文档内核、命令事务、ABAC 权限、撤销历史、二进制持久化与插件扩展点；业务差异通过开放节点模型、插件和 Agent 工具逐步扩展。

通用编辑器、思维导图和公司应用位于同一 Cargo 工作区。三个入口共用 `crates/`，可按包名独立构建。包路径、示例和验收方法见[工作区指南](docs/22-WORKSPACE_APPS.md)。

## 编辑器与框架能力

### 画布与交互

- 无限画布与点阵背景
- 相机平移、缩放（滚轮以指针为中心）
- 节点选中、拖拽移动、框选、删除
- 内置轻量笔记节点与复合笔记节点，支持文本、公式、代码和图片 / 视频 / 音频内容块
- 框选或按住 `Shift` 点选多个节点后，在画布左上角的「整理选区」工具栏选择「横排」「纵排」或「网格」
- `Ctrl+F` 在当前画布按文字、名称或类型查找节点，按 `↑` / `↓` 循环定位，按 `Enter` 确认或 `Esc` 退出
- 中键拖拽或按住 `WASD` 平移、快捷键动作分发（撤销/重做快捷键可在 `keymap.json` 配置）

#### 整理选区

至少需要两个可移动的对象。整理以这些对象的整体左上角为起点，按画布上的实际尺寸留出 24 个画布单位的间隔。横排从左到右，同列从上到下。纵排和网格从上到下，同排从左到右。位置相同的节点按 ID 排序。

网格按行填充，列数为对象数量的平方根向上取整。每列按最宽的对象留位，每行按最高的对象留位。选中分组和它的成员时只移动分组，成员相对位置不变。单独整理组内成员时，组框保持原样，成员可能移到框外。

整理会跳过锁定、隐藏、失效或没有写入权限的节点，也不会推开未选中的邻居。一次撤销或重做作用于整次整理。重复点击同一种排列时，位置没有变化就不会增加历史记录。

### 文档内核与历史

- `pg-model`：命令 / 事件 / 事务管线，文档是唯一事实来源
- ABAC 权限：`Principal`（User / Agent / Service）+ `Policy` 决策
- 每份文档由 `UndoManager` 维护本地撤销与重做历史
- CRDT 文本缓冲、R-tree 空间索引、渲染树裁剪
- `.graphite` 二进制快照持久化与云同步抽象

### 平台与扩展

- 开放节点模型使用 `KindId` 选择交互和渲染，应用通过 `NodeContent` 解释内容
- `CommandEngine` 提供统一写入入口（UI / Agent / 脚本均经此提交）
- `pg-wasm`：wasmi 插件运行时（validate / render / schemas ABI）
- 统一配置（`config.json`）与文件日志（脱敏、轮转）

## 快速开始

在仓库根目录使用 `rustup` 和 [项目工具链](rust-toolchain.toml)。先运行 `cargo metadata --locked --no-deps --format-version 1`，在 `packages` 中找到目标包及其 `manifest_path`。缺包时先核对当前版本的 [工作区清单](Cargo.toml) 和[迁移清单](docs/22-WORKSPACE_APPS.md)。

| 选择应用 | 只构建这一个入口及其依赖 | 启动桌面应用 |
| --- | --- | --- |
| 通用编辑器 | `cargo build --locked --package pg-app` | `cargo run --locked --package pg-app` |
| [思维导图](docs/23-MINDMAP.md) | `cargo build --locked --package graphite-mindmap` | `cargo run --locked --package graphite-mindmap` |
| [公司应用](docs/16-EMPLOYEES.md) | `cargo build --locked --package graphite-company` | `cargo run --locked --package graphite-company` |

构建成功后可在 Cargo 目标目录的 `debug/` 下找到同名程序。开发验证只需构建和测试。公司应用启动前请按[试用指南](docs/17-COMPANY-PILOT.md)指定隔离的样例 Home 和配置目录。只查命令帮助可用 `cargo run --locked --package pg-employee -- company --help`，无需启动桌面应用。

新版日常运行只读写新格式。已有数据须通过独立的一次性迁移流程转入新版，保留原件和可恢复的备份，逐项核对结果。详见[数据迁移规则](docs/22-WORKSPACE_APPS.md#数据迁移规则)。

当前自动发布仅提供编辑器产物。导图和公司应用不使用编辑器默认更新源。若显式配置更新地址，请核对该地址、发布包和验签公钥都属于目标产品。

从通用模型开始验证时，在根目录执行 `cargo test --locked --package pg-model`。确认测试数量符合预期，再按 [开发规则](AGENTS.md) 检查受影响的调用方。

## 架构概览

工作区按职责拆分为多个 crate：

| crate | 职责 |
| --- | --- |
| `pg-geometry` | 定点数几何原语、相机、变换 |
| `pg-model` | 文档内核：命令/事件/事务、ABAC、CRDT、空间索引、快照、同步 |
| `pg-history` | 提供文档本地历史的撤销、重做和容量控制接口 |
| `pg-storage` | `.graphite` 二进制持久化、SQLite 工程元数据与云同步引擎 |
| `pg-wasm` | wasmi 插件运行时 |
| `pg-updater` | 更新清单解析、下载、SHA-256 / Ed25519 校验 |
| `pg-workflow` | 图工作流执行引擎最小内核 |
| `pg-tool-api` | 工具描述、风险分级与目录 |
| `pg-agent-core` | 模型、会话、审批与工具分发接口 |
| `pg-interaction` | 选择、工具状态机、动作到命令的映射 |
| `pg-shortcuts` | 快捷键 keymap 与解析 |
| `pg-error` | 统一错误码与结构化错误 |
| `pg-log` | 文件日志、脱敏、轮转 |
| `pg-notify` | 平台无关通知契约（通知模型与投递端口） |
| `pg-config` | 应用配置（JSON）读写 |
| `pg-app` | `apps/graphite-editor` 下的 GPUI 编辑器与画布工具宿主 |

应用模型库包括 `graphite-notes`、`graphite-mindmap-model` 和 `graphite-company-model`。它们位于 `apps/`，可供多个宿主复用。三个桌面入口互不依赖。

核心边界目标（`CommandEngine` 已接入 `pg-app` 真实写路径）：

```mermaid
flowchart TD
    UI[UI / Agent / Plugin] --> CMD[Transaction / ResolvedCommand]
    CMD --> ENG[CommandEngine]
    ENG --> PLUGIN[Plugin 校验]
    ENG --> ABAC[ABAC 权限]
    ENG --> DOC[Document]
    DOC --> HIST[pg-history 撤销]
```

`CommandEngine` 是二次开发的推荐写入入口：外部调用者提交 `Transaction`，经过插件校验与 ABAC 检查后落到 `Document`，事件日志与逆操作同时驱动撤销、同步与插件监听。`pg-app` 的 `AppState` 独占一个 `CommandEngine`（文档与插件注册表均由它持有），UI 经 `commit_commands` → `submit_silent`，Agent 审批写经 `submit_approved_agent_silent`，整体替换走显式 `replace_document`。详见 `docs/05-CANVAS_API.md`。

## 二次开发路线

当前已经提供：

- 支持属性、组件 schema 与应用自定义内容的开放节点模型
- `CommandEngine` 提供统一写入入口（UI / Agent 真实写路径已接入）、`Document` 只读查询与事件日志
- ABAC 权限（Agent 作为一等 `Principal` 参与授权）
- WASM 插件校验与渲染描述符
- 版本化二进制工程读写与同步游标
- 统一错误与日志基础设施
- [Agent 面板](docs/09-AGENT_CORE.md) 支持离线指令、DeepSeek / OpenAI-compatible / Ollama 联网对话、九个画布工具、原生插件工具自动注册、上下文压缩、逐次审批、取消与任务状态、历史恢复与子任务委派；启用 `workflow` feature 后还可启动、观察、推进和取消工作流。

WASM 插件 ABI 已提供 validate / render / schemas，后续按需求扩展。

## 文档索引

完整编号目录见 [DOC-011 文档索引](docs/00-DOCUMENT_INDEX.md)。常用文档：

- [DOC-074 工作区和接入清单](docs/22-WORKSPACE_APPS.md)
- [DOC-052 单工作区协作](docs/14-BRANCH_STRATEGY.md)
- [DOC-063 公司工作台设计](docs/12-AGENT_COMPANY_WORKBENCH.md)
- [DOC-020 架构设计](docs/02-ARCHITECTURE.md)
- [DOC-070 目标架构](docs/18-TARGET_ARCHITECTURE.md)
- [DOC-071 基础服务与故障处理](docs/19-PLATFORM_SERVICES.md)
- [DOC-030 API 设计原则](docs/04-API_PRINCIPLES.md)
- [DOC-031 画布 API](docs/05-CANVAS_API.md)
- [DOC-032 错误处理](docs/06-ERROR_HANDLING.md)
- [DOC-033 日志设计](docs/07-LOGGING.md)
- [DOC-021 数据结构（旧）](docs/03-DATA_STRUCTURES.md)
- [DOC-022 SQLite 数据管理设计](docs/12-SQLITE_STORAGE.md)
- [DOC-040 扩展设计](docs/08-EXTENSIBILITY.md)
- [DOC-041 Agent 核心](docs/09-AGENT_CORE.md)
- [DOC-050 文档状态约定](docs/10-STATUS_CONVENTIONS.md)

项目文档区分"当前实现"和"目标设计"。不要把 `[设计中]` 的接口当成当前已经可用的 API。

## 开发规范

修改代码前请阅读：

- [AGENTS.md](AGENTS.md)
- [AGENT.md](AGENT.md)
- [11-AI_WORKFLOW.md](docs/11-AI_WORKFLOW.md)

常用验证：

```bash
cargo fmt --all -- --check
python -I scripts/check_file_lines.py
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --package <changed-crate>
```

## 编辑器图标

应用图标源图为 `assets/graphite-icon.svg`，各平台分发时使用同图生成的对应格式：

| 平台 | 图标资源 | 生效方式 |
| --- | --- | --- |
| Windows | `assets/graphite.ico` | `apps/graphite-editor/build.rs` 在编译期把 ICO 作为 ID=1 的 `RT_ICON` 嵌入可执行文件，GPUI 启动时通过 `LoadImageW(ID=1)` 读取，标题栏与任务栏自动生效。 |
| macOS | `assets/graphite.icns` | 打包 app bundle 时放入 `Contents/Resources/` 并在 `Info.plist` 设置 `CFBundleIconFile`。GPUI 不提供运行时设置应用图标的 API。 |
| Linux | `assets/graphite.png` + `assets/com.graphite.editor.desktop` | X11 下 `WindowOptions.icon` 在启动时直接设置窗口图标；Wayland 协议无窗口图标属性，由桌面环境按 `app_id = com.graphite.editor` 匹配 `.desktop` 文件的 `Icon=`。安装时把 PNG 放到图标目录、`.desktop` 放到 applications 目录。 |

Windows 的 ICO 由 `build.rs` 自动生成，无需手工维护；`graphite.icns` / `graphite.png` / `.desktop` 由源图生成后作为打包资源提供。

公司工作台在 macOS 上使用系统语音识别与麦克风权限，`assets/macos/Info.plist` 提供所需的 `NSMicrophoneUsageDescription` / `NSSpeechRecognitionUsageDescription` 权限说明，并在 macOS 构建时嵌入可执行文件；打包 `.app` 时请把这两个键合并进 bundle 的 `Info.plist`。

## 许可

当前仓库以源码形式提供，第三方使用与分发方式待项目稳定后补充 LICENSE。
