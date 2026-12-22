# [DOC-031] Graphite 画布 API 设计

> 状态：当前实现 + 目标设计
> 目标：定义 Graphite 作为基础画布软件时，对外暴露的核心 API。
>
> 本文件同时记录当前真实路径和目标 API。阅读前先看 [10-STATUS_CONVENTIONS.md](10-STATUS_CONVENTIONS.md)。
> 目标 API 见 [04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)。

## 项目工作区与文件管理

从欢迎页选择「新建项目」，填写项目名称并选择已有的保存目录。项目创建后为空，点击「新建画布」添加第一张画布。打开项目时选择包含 `project.json` 的项目根目录。收藏和最近项目记录保存在应用配置，移除最近记录不会删除项目文件。

- `canvases/` 下的文件夹和具名 `.graphite` 文件构成画布目录树。文件名决定显示名称，文件中的文档 ID 在重命名和移动后保持不变。移动项目时先关闭项目，再复制完整文件夹。
- 在首页、最近项目或收藏项目中右键项目行，或点击项目行右侧的三点图标，可打开同一个项目菜单：打开 / 折叠管理区、打开所在位置、重命名、从列表移除、删除项目。移除最近记录不会移动文件。
- 确认删除项目会把整个项目文件夹移至同级 `.graphite-trash/<标识>/<原目录名>`。可在本次会话中撤销，恢复时不会覆盖同名文件夹。关闭应用后可根据 `.restore.json` 手动移回原目录，再从首页打开。
- `assets/` 保存按类型归档的资源，`exports/` 展示已有导出文件。应用内部的索引、工作区状态、自动备份快照与回收站放在 `.graphite/`。删除项目树条目会移到 `.graphite/trash/<标识>/`，可手动移回并刷新。备份时包括隐藏目录。
- 在文件树选择目录后点击「＋」或按 Ctrl+N 添加画布。双击文件打开，按 F2 重命名，拖到目录移动。右键项目名称可导入画布、导入资源、打开所在位置和关闭项目。双击标签可重命名，中键关闭。关闭最后一张画布后保留项目和文件树。
- Ctrl+Shift+N 新建项目，Ctrl+O 选择项目目录，Ctrl+S 保存当前画布，Ctrl+Alt+S 保存全部，Ctrl+Shift+S 另存副本，Ctrl+W 关闭标签，Ctrl+B 切换侧边栏。保存通过快捷键或 File 菜单触发；设置中可修改快捷键、主题、画布文本默认字号、碰撞策略和自动备份间隔。
- 后台按设置将有未保存修改的画布写入 `.graphite/recovery/`。每个画布仅保留一份最新快照，后续自动备份会替换它。应用不提供手动恢复入口；如需找回快照，可到项目目录的 `.graphite/recovery/` 中按画布 ID 找到对应 `.graphite` 文件。
- 按 Space 打开节点创建面板，可按名称、别名或分类选择要创建的类型。右键空白画布也可快捷创建。双击空图片占位区域选择本地图片。「笔记」演示嵌套容器、折叠区域、选项卡和滚动区。布局定义见 [layout.rs](../crates/pg-app/src/node_ui/layout.rs)。

### 在当前画布中查找节点

聚焦画布后，按 `Ctrl+F`（macOS 上也可按 `⌘F`）或从「编辑」菜单选择「在画布中查找」。可在设置中修改画布快捷键 `canvas.find`。焦点在其他编辑框时，快捷键留给该输入框。

- 输入文字后，右上角显示匹配列表和当前序号 / 总数。搜索按大纲顺序遍历当前画布，包含视口外的节点，跳过隐藏或没有可见绘制内容的节点。每个节点只计一次。
- 可输入部分正文、笔记文本、节点名称、大纲默认名称、类型名或内置类型别名。匹配忽略大小写和查询首尾空白。正文优先使用 CRDT 文本，空时读取旧版 `label`。输入法组字完成后更新结果。
- 首个结果自动选中并居中。按 `↑` / `↓` 或点击上下按钮循环定位，左右键仍移动输入光标。按 `Enter` 或点击结果确认并返回画布。按 `Esc` 或点击关闭按钮退出，保留最近一次定位。
- 查找只改变选区和视图中心，保留缩放比例，不写入画布内容、撤销历史或未保存标记。切换到其他画布后需重新查找。

## 0. 当前实现 [已实现]

> **架构变更（`ebd8e28`）**：旧 `pg-runtime`（`CanvasApi` / `CommandBus` / `CanvasEvent` / `GraphSnapshot`）已删除。本节以下内容描述旧架构，`[设计中]` 的目标 API 仅作未来参考；当前真实路径以本节更新后的说明为准，类型细节见 [02-ARCHITECTURE.md](02-ARCHITECTURE.md)。

`pg-app` 的真实写入路径（`AppState.engine: CommandEngine` 独占文档与插件注册表）：

```text
UI 操作（指针 / 快捷键）
  ↓
pg-interaction（ToolState / dispatch_action）产出 ResolvedCommand
  ↓
Transaction
  ↓
CommandEngine::submit / submit_silent（插件校验 → ABAC / 乐观锁 → 提交）
  ↓
EventLog + InverseOp（驱动 pg-history 撤销与 pg-storage 同步）
```

当前能力：

- `Document` 唯一拥有节点 arena、边、事件日志、ABAC 策略与空间索引
- `CommandEngine` 是唯一写入入口：UI 经 `AppState::commit_commands` → `engine.submit_silent`；Agent 审批写经 `engine.submit_approved_agent_silent`；整体替换（切标签 / 导入 / 重置）走显式 `engine.replace_document`
- `AppState` 不再持有独立的 `document` / `plugins` 字段；读取经 `CommandEngine` 的 `Deref<Target=Document>` 与 `plugins()` 访问器
- 逆操作随提交产生，`pg-history` 据此实现全局撤销
- 只读查询通过 `Document::query_*` / `text_of` / 渲染树
- UI 状态（选择、拖拽、平移）留在 `pg-interaction::Selection` / `ToolState`

当前差距：

| 目标能力 | 当前状态 |
| --- | --- |
| UI 唯一经 `CommandEngine` 写入 | ✅ 已接入：`commit_exact_commands` → `engine.submit_silent`；Agent → `submit_approved_agent_silent` |
| 命令自动驱动历史 | `DocumentHistory` 已实现，撤销/重做由可配置快捷键驱动，事件日志保持一致 |
| 事件订阅 | `EventLog` 已实现，状态栏已只读消费最近事件；完整事件面板/订阅仍待做 |
| 插件 / Agent 统一 API | `CommandEngine` + `Plugin` 已提供基础，Agent 工具已接入命令引擎 |
| 节点类型注册 | `PluginRegistry` / 组件 schema / 节点操作注册表已提供 |
| 剪贴板（复制 / 剪切 / 粘贴） | 已实现：`pg_model::clipboard` 生成 payload 与单事务命令；内部剪贴板 + 系统剪贴板 JSON；居中粘贴；外来纯文本回退为文本节点 |

本文件第 3 节以下为 `[设计中]` 目标 API，其中大部分建立在已删除的 `pg-runtime` 类型上，重建时需按 `pg-model` 现有类型重新映射。

### 画布缩放与界面语言 [已实现]

- 滚轮向上放大、向下缩小。触控板的纵向滚动按位移量缩放，纯横向滚动保持当前比例。缩放中心跟随指针，坐标换算会扣除停靠面板的偏移。
- 界面文案集中在 [assets/i18n](../crates/pg-app/assets/i18n) 下，每种语言一个 TOML 文件（共 11 种语言：`zh-CN.toml`、`zh-TW.toml`、`en.toml`、`ja-JP.toml`、`ko-KR.toml`、`es-ES.toml`、`de-DE.toml`、`fr-FR.toml`、`ru-RU.toml`、`tr-TR.toml`、`pt-BR.toml`），键名与代码里的 `Messages` 字段一一对应。启动时按 `config.appearance.locale` 选择语言，可在设置面板的语言下拉框中实时切换，选择立即生效并写回配置文件。
- 语言文件由测试 `language_files_have_identical_complete_key_sets` 强制校验：所有语言文件的键集合必须与代码键清单 `i18n::keys::KEYS` 完全一致、且所有值非空，缺键 / 多键 / 空值都会让 `cargo test` 与 CI 失败；文件本身损坏时启动即报错。工程名、节点名、输入内容、连线标签、端口 ID 和数据类型始终按原始数据存储，不受界面文案影响。节点选项的显示文字与保存值分开处理。

### 分组容器、智能吸附与节点样式 [已实现]

- 分组复用模型已有的 `parent/children` 关系。`pg_model::plan_group` / `plan_ungroup` 在单个事务里创建或移除容器并保持成员世界坐标不变。成员坐标相对于容器左上角。`pg_model::group::append_fit_commands` 把容器尺寸调整和成员坐标修正加入同一次移动，方便一次撤销。
- 按 `Ctrl/Cmd+G` 分组，按 `Ctrl/Cmd+Shift+G` 取消分组。按 `Ctrl+Alt+G`（macOS 上为 `Cmd+Option+G`）切换网格。
- 拖动节点时 `pg_interaction::snap_move` 比较移动集与其他节点的左/中/右、上/中/下边缘，在阈值内吸附并输出 `SnapGuide`，由画布叠加层绘制辅助线。`config.editor.smart_snap` 与 `snap_threshold_px` 控制开关和像素阈值。
- 节点样式是 `Node.attributes["graphite.style"]` 中的序列化 `NodeStyle`（填充/边框/宽度/圆角/文字色/字号），经 `SetAttribute` 提交、可撤销并随工程保存。`resolve_style` 按节点 → 父容器 → kind 默认值合并；检查器提供色板、数值增减、复制/粘贴/重置。
- 复合节点的内容块保存在 `Node.attributes["graphite.composite.blocks"]` 中。`pg_model::CompositeBlocks` 是版本化 JSON helper，`BlockKind` 包含 `Paragraph`、`Formula`、`Code`、`Image`、`Video`、`Audio`；版本 1 为纯文本块，新增代码或媒体块时升级到版本 2。媒体块只持有 `AssetRef`，字节保存在文档 `AssetStore` 中，通过普通 `AssetStore::put` 和工程资源文件随文档持久化。`write_to_attributes` 与 `command` 生成普通 `SetAttribute`，因此块编辑自动进入 OpLog、撤销历史、快照与插件可见的 `NodeView.attributes`。块是节点内部内容，没有 `NodeId`，不进入分组的 `parent/children`，也不进入思维导图的 `BRANCH` 边集。
- 内置文本节点优先使用节点样式中的字号，未指定时使用本机的 `appearance.font_size`（默认 14 px）。修改默认字号会立即刷新各分栏的文本绘制、自动尺寸和连线布局，手动尺寸保持不变。此偏好保存在本机配置中，不写入工程。

### 思维导图键盘流 [已实现]

单选可见主题后：`Tab` 新建子主题，`\` 新建同级主题，`Enter` 开始编辑，方向键在分支内导航。`Alt+Shift+F` 从当前主题整理其子树（按实测尺寸向右排布）；编辑框、查找框、创建面板或右键菜单打开时不接管这些按键。一次新建、整理或编辑提交对应一次撤销。

### 整体移动思维导图分支 [已实现]

使用选择工具，先单击一个主题，再按住 `Ctrl`（macOS 用 `Cmd`），从该主题按下左键并拖动。起拖后可以松开修饰键。直接用左键拖动仍执行普通移动。

- 从根主题拖动可移动整棵树，从中间主题拖动只移动该主题及其全部后代，拖动叶子只移动该叶子。父主题、同级分支和其他树留在原处。跨分支的普通连线保持连接，端点随主题移动。
- 拖动中各主题保持原有间距和尺寸。整支可与其他节点重叠，不吸附或推开邻居。在画布内松手提交，一次撤销或重做覆盖整支。按 `Esc`、在画布外松手或画布失焦都会取消预览。
- 多选、孤立节点、文本编辑或查找框聚焦时无法开始子树拖动。移动范围内有锁定、隐藏、分组容器、组内节点或无效边界时整支保持原位。分支隐藏、缺失端点、多父或环也会阻止移动。

### 折叠和展开思维导图分支 [已实现]

右键有子主题的主题，选择「折叠分支」或「展开分支」。折叠后主题右上角显示 `+`。展开外层分支时，内层主题保留各自的折叠状态。折叠与展开各占一次撤销，保存工程后重新打开可恢复折叠状态。

- 折叠仅沿 `BRANCH` 隐藏后代。隐藏主题及与其相连的线不会出现在画布里。缩略图、大纲、命中、查找和方向键导航也跳过隐藏主题。普通连线及分组成员关系保留原义，两个可见端点之间的连线照常显示。
- 整体拖动和向右整理仍包含折叠后代。展开时会看到这些主题随所属分支一起移动或整理后的布局。
- 在折叠主题上按 Tab 创建子主题时会同时展开该主题，以便立即编辑新主题。一次撤销同时移除新主题并恢复原折叠状态。

### 轻量笔记主题与复合笔记 [已实现]

`Tab` 和 `\` 创建的思维导图主题是轻量笔记节点（`SIMPLE_NOTE_KIND`），面板只有一行 `note.title`，点击即可编辑，规格尺寸 220 × 90（不含端口布局附加空间），不写入 `graphite.composite.blocks`。双击空白或粘贴纯文本同样创建轻量笔记节点。需要正文、公式、代码或媒体块时，从创建面板按需创建复合笔记节点（`COMPOSITE_KIND`）：默认包含一个段落块和一个公式块。点击复合笔记对应单元格编辑，段落保存普通文字，公式保存 LaTeX 源文本，例如 `\frac{a}{b}`。右键复合笔记可选择插入代码、图片、视频或音频块；代码块点击后直接编辑，媒体块双击替换素材、点击 × 删除，图片也支持从系统剪贴板粘贴。每次提交生成一个 `SetAttribute`，一次撤销只恢复对应块的修改。画布查找覆盖轻量笔记标题与复合笔记所有块正文，包括代码源和多块内容，结果定位到所属节点。

公式单元格使用 `ratex-gpui` 渲染；渲染结果按源文本、字号和设备像素比缓存，解析失败时显示原始 LaTeX。公式源保留在文档属性中，应用重启后仍可重建渲染。块不是图节点，折叠、整树整理、子树拖动和分组关系仍按各自原有语义处理。

### 在鼠标位置创建图形 [已实现]

选择工具下双击空白处创建矩形，单击空白保留取消选择功能。按 `R` 或 `O` 切换到矩形或椭圆工具，单击即可在鼠标位置放置 160 × 100 的图形。拖动至少 4 个屏幕像素时，按拖出的矩形实时预览并创建，最小尺寸为 32 × 32。按 `V` 回到选择工具。图形默认使用手动尺寸，创建时的位置、尺寸和显示边界保持一致，一次撤销可移除整个图形。

### 调整节点大小 [已实现]

使用选择工具单选一个未锁定、已展开、未旋转的节点。选框四角和四边中点有八个方形控制柄，位于节点外侧，圆形端口仍供连线使用。

| 操作 | 结果 |
| --- | --- |
| 拖动边或角 | 对边或对角保持不动。松开后保存为手动尺寸 |
| 按住 Shift 拖动 | 保持开始拖动时的宽高比 |
| 按住 Alt 拖动 | 围绕中心缩放。可以同时按 Shift |
| 按 Esc 或在画布外松开 | 取消缩放和邻居推挤预览 |
| 在属性面板点「自动尺寸」或「手动尺寸」 | 按内容重新计算大小，或固定当前显示大小 |
| 在属性面板点「尺寸」并输入 `320 × 540` | 按输入尺寸调整并切换为手动模式 |

基础节点手动调整时最小为 32 × 32 个画布单位。带自定义面板的节点（如笔记）根据固定控件和预览区计算下限，端口密集时会增加相应方向的最小尺寸。手动模式下折叠这类节点会保留展开尺寸。图片按原比例居中显示。拖动时显示实时宽高，端口和连线随动。一次撤销同时恢复节点位置、尺寸、模式和被推开的邻居。

碰撞行为由配置 `editor.collision_strategy` 决定，默认 `push` 保持链式推挤：`block` 在发生接触时停止移动/缩放，不推动邻居；`none` 关闭碰撞，允许节点重叠。该配置只影响手势预览和静态冲突求解，不改变文档持久化格式。

在 Rust 代码中使用 `ResolvedCommand::ResizeNode { id, transform, mode }` 设置尺寸和模式。只改变位置时继续使用 `SetTransform`。控制柄和缩放计算见 [resize.rs](../crates/pg-interaction/src/resize.rs)，节点内部的绘制和命中共用 `Panel::fitted_rows`。

### 自定义节点内部布局 [已实现]

带自定义面板的节点（如笔记）用 `Row::Text` / `Row::Choice` / `Row::Number` / `Row::Toggle` 等控件组合出表单。点击标题右侧的加减号折叠或展开，边界和标志一起撤销；点击文本字段后，单行直接输入，多行使用可滚动编辑器，Enter 换行、Ctrl+Enter（macOS 上为 Cmd+Enter）或失焦提交，Esc 放弃。数值字段直接输入或点加减按钮，带滑块的可拖动实时预览、松手提交，Esc 或画布外松手取消。开关切换布尔属性，按钮返回一组 `ResolvedCommand`，一次点击产生一个撤销单元。

### 节点右键菜单与快捷创建 [已实现]

- 右键单击**节点**：弹出节点菜单（复制节点 / 删除 / 属性），菜单项只修改选择或经命令总线提交，均可撤销。
- 右键单击**空白处**：弹出「在光标处创建」菜单，列出统一节点注册中心中所有可创建类型；点击后以光标位置为中心创建对应节点，尺寸由注册表给出，一次撤销即可移除。
- 右键**拖拽**（超过 5 像素）：保持原有的划线切割行为，不弹菜单；Esc 取消菜单或切割。
- 原生 Create 菜单和空白处的右键菜单都读取注册表里的可创建类型。分组容器（类型 6）通过选区创建，不出现在这两个菜单中。音频（类型 7）和视频（类型 8）也可以用 `Shift+A` 和 `Shift+V` 选择创建工具。资源面板放置媒体时，节点及资源引用一起撤销。

缩放低于 42% 时暂停控件点击并隐藏文字，仍可移动卡片。参考图通过文档的资源哈希读取。粘贴图片、重置和撤销更改资源引用，未引用的图片数据仍保存在工程资源库内。

#### 直接在 Rust 源码中扩展

1. 在 [node_ui](../crates/pg-app/src/node_ui/mod.rs) 下参考 [note.rs](../crates/pg-app/src/node_ui/note.rs) 新增模块。声明唯一的节点类型 ID 和 `Panel`，用 `rows` 数组从上到下排列控件。宽度、高度和间距使用画布世界单位。

节点内部控件支持**横向布局与嵌套布局**：`rows` 中放入 `Row::Group { children, gap }` 会把子控件横向排列在同一纵向带内；`children` 可以再包含 `Row::Group` 形成嵌套分组。`Panel::rows()` 对外仍返回扁平的 `(Row, Rect)`，绘制、命中和编辑无需感知分组。分组宽度平分，组内控件过窄时数值输入框的加减按钮可能与相邻控件重叠，因此只把紧凑控件（Toggle / Button / 短文本）放进横向组。宽度、高度和间距仍使用画布世界单位。分镜卡移除前，底部用横向组放置「已确认」和「重置卡片」；现在可参考笔记面板里的横向分组用法。
2. 在 [node_registry.rs](../crates/pg-app/src/node_registry.rs) 的 `ENTRIES` 注册类型 ID、显示名和默认尺寸。在 `node_ui::panel_for_id` 返回该类型的富面板布局，在 [seed.rs](../crates/pg-app/src/seed.rs) 的 `ports_for_kind` 注册初始端口。菜单通过 `AppState::create_kind_at` 在指定位置创建节点。新类型的键盘快捷键需单独绑定。
3. 属性键在节点内保持唯一且稳定，嵌套分组内的键也必须唯一。文本、下拉框写入字符串，开关写入布尔值，按钮回调返回一组 `ResolvedCommand`。一次点击产生一个撤销单元。布局与命中共用 `Panel::rows`。临时输入状态由 [editor.rs](../crates/pg-app/src/node_ui/editor.rs) 管理，绘制由 [paint.rs](../crates/pg-app/src/node_ui/paint.rs) 负责。

`Row::Text` 的 `lines` 为 1 时使用单行输入框，大于 1 时使用原生多行编辑器，行数决定预览高度。完整内容保存在字符串属性中。

`Row::number` 的数值采用整数存储，`decimals` 指定小数位数。比如时长用十分之一秒为单位，`decimals: 1` 时的 `default: 30` 显示为 3.0 秒。步长须为正数，上限和默认值须从下限按步长可达。`slider: false` 只显示数值输入框和加减按钮。控件定义和校验见 [number.rs](../crates/pg-app/src/node_ui/number.rs)。

下面是可放在 `node_ui` 子模块里的笔记节点示例。

```rust
use super::{Number, Panel, Row};

pub(super) const PANEL: Panel = Panel {
    title: "笔记",
    width: 260.0,
    rows: &[
        Row::Text { key: "note.title", placeholder: "标题", lines: 1 },
        Row::Text { key: "note.body", placeholder: "内容", lines: 4 },
        Row::number(Number {
            key: "note.progress", label: "进度 (%)",
            min: 0, max: 100, step: 5, default: 0,
            decimals: 0, slider: true,
        }),
        Row::Choice { key: "note.priority", label: "优先级", items: &["普通", "紧急"] },
        Row::Group {
            gap: 8.,
            children: &[
                Row::Toggle { key: "note.done", label: "已完成" },
                Row::Group {
                    gap: 4.,
                    children: &[
                        Row::Toggle { key: "note.star", label: "星标" },
                        Row::Toggle { key: "note.archived", label: "归档" },
                    ],
                },
            ],
        },
    ],
};
```

运行 `cargo test -p pg-app --bin pg-app node_ui` 可验证布局、命中、端口、撤销及工程重开。

### 端口与连线 [已实现]

Graphite 有两种连线模式。所有内置内容节点默认没有端口：在节点主体上按下并拖到另一个节点即可创建普通边，箭头表示 source → target，节点类型决定语义。思维导图分支沿用同一无端口路径，按中心连接绘制。普通边没有 `graphite.endpoints` 属性，用 `Document::has_plain_edge(source, target)` 检查重复。

高级端口模式供插件和工作流节点显式启用。节点必须声明非空端口列表才会显示端口并参与类型化连线；未声明或空列表都表示无端口。只在连线进行中或悬停到具体端口时显示端口圆点。定义与校验见 [ports.rs](../crates/pg-model/src/ports.rs)，应用创建入口为 `AppState::create_node`。插件通过 `NodeTypeDescriptor.ports` 声明端口；仓库内节点仍可通过 `seed::ports_for_kind` 返回初始端口。`Port::new` 默认把输入放在左侧、输出放在右侧。持久化时每个端口必须包含 `side` 和 `direction`，不迁移旧工程。

在属性面板的端口区域仅对显式声明端口的节点显示；可切换空闲端口的输入或输出方向，也可以修改所在边。已有连接的端口需要先断开才能切换方向，移动端口时原连线会跟随。笔记预览优先使用自身图片，其次从左、上、右、下四个输入端口读取图片。

其他应用可以调用 `pg_model::ports::four_sided_ports("text", "image")` 创建两组输入输出，也可用 `Port::new("result", D::Output, "image").on(pg_model::PortSide::Top)` 将输出放到上侧。位置独立于输入输出方向。移动端口时保留 ID，用 `ResolvedCommand::set_ports` 提交端口列表。Agent 的 `canvas.query_graph` 返回每个端口的 `side` 和 `direction` 字段。

例如，在插件的 `NodeTypeDescriptor.ports` 中声明自己的端口。节点外观仍由项目的节点渲染代码定义。

```rust
42 => {
    let mut input = Port::new("prompt", D::Input, "text");
    input.label = "提示词".into();
    input.required = true;
    let mut output = Port::new("result", D::Output, "image");
    output.label = "生成图像".into();
    output.color = Some([177, 119, 232]);
    return Some(vec![input, output]);
}
```

- 端口 ID 在同一节点内唯一。显示名称可改，同侧端口按列表顺序等距排列，上下两侧从左向右排列，左右两侧从上向下排列。`multiple` 控制容量，`required` 和 `default_value` 是业务元数据，编辑时允许暂时缺少输入。
- 通过 `ResolvedCommand::set_ports(node_id, ports)` 替换某个节点的端口列表。移除已连端口或修改为不兼容的类型前，先断开相应连线。修改显示名不影响端点。
- `Endpoint::new(node_id, "result")` 指向一个端口。用 `Connection { source, target }` 组装方向，创建时提交 `ConnectPorts { id, kind, connection }`，重接时提交 `ReconnectPorts { id, connection }`。重接保留原有边 ID、标签和线型。
- `Document::validate_connection` 要求从输出连到输入，类型名相同或任意一端为 `*`。拒绝同节点连接、重复连接及超出端口容量的连接。允许不同节点形成环。`AddEdge` 表示无端口的节点关系，按节点中心绘制。
- 用 `Node::ports()` 和 `Edge::connection()` 读取端口及端点。底层保留属性 `graphite.ports`、`graphite.endpoints` 由模型维护。边的 `label` 是字符串，`wire.style` 支持 `curve`、`straight`、`orthogonal`。折线会尝试绕过附近节点，在密集布局下可能仍有交叉。

| 在选择工具中的操作 | 结果 |
| --- | --- |
| 从任意一侧的输入或输出拖至另一个节点的对应端口 | 自动吸附，绿色可连接，红色提示冲突 |
| 拖动已占用的单连接输入 | 更换目标，松开到空白处或按 Esc 保留原线 |
| 点选连线，再拖动任意已绑定端点 | 更换该端点。多条线共用输出时先点选具体连线 |
| 点选连线后按 Delete | 删除选中连线 |
| 在选择工具下从空白处按住右键拖动 | 拖动至少 5 个屏幕像素后，以起点到鼠标的直线预览将删除的节点和连线。松开提交，整次切割可一次撤销。按 Esc 或在画布外松开取消 |
| 按住 Alt 拖过多条连线 | 松手时一次切断，撤销时一起恢复 |
| 先选中一个已有节点，再按 Shift 单击端口连线 | 选择首对兼容端口，把该节点接入原线，保留节点位置 |
| 选中节点后打开属性面板 | 增删端口、修改名称和类型、切换单连接与多连接 |
| 选中边后打开属性面板 | 修改标签和线型 |

测试入口为 `cargo test -p pg-app --bin pg-app wire_tests`。新工程的编辑者拥有删除权限。已有工程继续使用保存的权限策略。

## 1. 设计目标 [设计中]

`create / save / export` 只覆盖文件生命周期，不足以支撑二次开发。

一个可二次开发的基础画布至少还需要：

- 打开 / 加载
- 查询
- 命令修改
- 撤销重做
- 相机视口
- 选择状态
- 节点类型注册
- 事件订阅
- 校验修复

这些 API 共同构成插件、Agent、UI、导入导出器的统一操作入口。

## 2. 核心原则 [设计中]

### 2.1 不暴露内部数据结构

插件和 Agent 不能直接访问：

```rust
Graph
DocumentState
AppState
Camera 内部字段
```

只能访问：

```rust
CanvasApi
```

### 2.2 所有修改走命令总线

所有写操作都进入：

```text
CanvasCommand
  ↓
CommandApi
  ↓
Document
  ↓
CanvasEvent
```

这样撤销重做、自动保存、日志、插件监听、Agent 操作都能统一。

### 2.3 查询 API 只读

查询接口只返回视图或快照，不返回内部可变引用：

```rust
NodeView
EdgeView
GraphSnapshot
```

### 2.4 事件 API 用于观察

插件通过事件感知变化，不直接 hook 内部函数。

## 3. API 总览 [设计中]

```rust
pub struct CanvasApi {
    pub document: DocumentApi,
    pub commands: CommandApi,
    pub query: QueryApi,
    pub history: HistoryApi,
    pub viewport: ViewportApi,
    pub selection: SelectionApi,
    pub node_types: NodeTypeApi,
    pub events: EventApi,
    pub validation: ValidationApi,
}
```

## 4. 文档生命周期 API [设计中]

### 4.1 职责

负责文档创建、打开、保存、另存为、导入和导出。

```rust
pub struct DocumentApi;

impl DocumentApi {
    pub fn create(&mut self) -> AppResult<DocumentId>;

    pub fn open(&mut self, path: &Path) -> AppResult<DocumentId>;

    pub fn save(&mut self, document: DocumentId) -> AppResult<()>;

    pub fn save_as(
        &mut self,
        document: DocumentId,
        path: &Path,
    ) -> AppResult<()>;

    pub fn export(
        &self,
        document: DocumentId,
        format: ExportFormat,
        path: &Path,
    ) -> AppResult<()>;

    pub fn import(
        &mut self,
        format: ImportFormat,
        path: &Path,
    ) -> AppResult<DocumentId>;

    pub fn close(&mut self, document: DocumentId) -> AppResult<()>;

    pub fn is_dirty(&self, document: DocumentId) -> bool;
}
```

### 4.2 Save 与 Export 的区别

| API | 含义 |
| --- | --- |
| `save` | 保存 Graphite 原生格式，保留全部信息 |
| `save_as` | 另存为原生格式 |
| `export` | 导出为外部格式，允许丢失平台内部信息 |
| `import` | 导入外部格式，并转换为原生文档 |
| `open` | 打开原生工程 |

不要将 `save` 和 `export` 混用。

### 4.3 事件

```rust
DocumentOpened { path }
DocumentSaved { path }
DocumentExported { format, path }
DocumentImported { format, path }
DocumentClosed
```

## 5. 查询 API [设计中]

### 5.1 职责

提供只读访问能力，供插件、Agent、UI 查询当前画布状态。

```rust
pub struct QueryApi;

impl QueryApi {
    pub fn nodes(&self) -> Vec<NodeView>;

    pub fn node(&self, id: NodeId) -> Option<NodeView>;

    pub fn edges(&self) -> Vec<EdgeView>;

    pub fn edge(&self, id: EdgeId) -> Option<EdgeView>;

    pub fn graph_snapshot(&self) -> GraphSnapshot;

    pub fn selected_nodes(&self) -> Vec<NodeId>;

    pub fn hovered_node(&self) -> Option<NodeId>;

    pub fn bounds(&self) -> Rect;

    pub fn node_count(&self) -> usize;

    pub fn edge_count(&self) -> usize;

    pub fn find_by_type(&self, kind: NodeTypeId) -> Vec<NodeView>;

    pub fn find_by_text(&self, text: &str) -> Vec<NodeView>;
}
```

### 5.2 查询视图

```rust
pub struct NodeView {
    pub id: NodeId,
    pub kind: NodeTypeId,
    pub title: String,
    pub position: Point2D,
    pub size: Size2D,
    pub payload: serde_json::Value,
}

pub struct EdgeView {
    pub id: EdgeId,
    pub from: NodeId,
    pub from_port: PortId,
    pub to: NodeId,
    pub to_port: PortId,
    pub kind: EdgeKind,
}

pub struct GraphSnapshot {
    pub nodes: Vec<NodeView>,
    pub edges: Vec<EdgeView>,
}
```

查询 API 只返回快照或不可变视图。

## 6. 命令修改 API [设计中]

### 6.1 职责

所有写操作都必须经过命令层。

```rust
pub struct CommandApi;

impl CommandApi {
    pub fn execute(&mut self, command: CanvasCommand) -> AppResult<()>;

    pub fn execute_batch(
        &mut self,
        commands: Vec<CanvasCommand>,
    ) -> AppResult<()>;

    pub fn begin_transaction(&mut self, label: impl Into<String>);

    pub fn commit_transaction(&mut self) -> AppResult<()>;

    pub fn rollback_transaction(&mut self) -> AppResult<()>;
}
```

### 6.2 命令定义

```rust
pub enum CanvasCommand {
    AddNode {
        node_type: NodeTypeId,
        position: Point2D,
        payload: serde_json::Value,
    },
    RemoveNode {
        id: NodeId,
    },
    MoveNode {
        id: NodeId,
        from: Point2D,
        to: Point2D,
    },
    EditText {
        id: NodeId,
        text: String,
    },
    SetNodePayload {
        id: NodeId,
        payload: serde_json::Value,
    },
    AddEdge {
        from: NodeId,
        from_port: PortId,
        to: NodeId,
        to_port: PortId,
    },
    RemoveEdge {
        id: EdgeId,
    },
    SetCamera {
        location: Point2D,
        scale: f32,
    },
}
```

### 6.3 执行流程

```text
execute(command)
  ↓
validate(command)
  ↓
apply(command)
  ↓
push history
  ↓
emit CanvasEvent
  ↓
notify UI / plugin / autosave
```

### 6.4 命令来源

统一来源包括：

```text
鼠标操作
键盘快捷键
Agent Tool
Plugin Command
Importer
Script
```

所有来源行为一致。

## 7. 历史 API [设计中]

```rust
pub struct HistoryApi;

impl HistoryApi {
    pub fn undo(&mut self) -> AppResult<()>;

    pub fn redo(&mut self) -> AppResult<()>;

    pub fn can_undo(&self) -> bool;

    pub fn can_redo(&self) -> bool;

    pub fn begin_group(&mut self, label: impl Into<String>);

    pub fn end_group(&mut self);

    pub fn clear(&mut self);
}
```

历史记录由命令总线自动驱动。

插件不应该自己实现撤销重做。

## 8. 相机 / 视口 API [设计中]

```rust
pub struct ViewportApi;

impl ViewportApi {
    pub fn camera(&self) -> CameraState;

    pub fn set_camera(&mut self, state: CameraState);

    pub fn pan_by_screen_delta(&mut self, delta: Vector2D);

    pub fn zoom_at(&mut self, screen_point: Point2D, factor: f32);

    pub fn zoom_to_fit(&mut self);

    pub fn screen_to_world(&self, point: Point2D) -> Point2D;

    pub fn world_to_screen(&self, point: Point2D) -> Point2D;

    pub fn viewport_size(&self) -> Size2D;
}
```

用途：

- 自动聚焦节点
- 布局后缩放到内容
- 插件绘制辅助线
- 导出指定区域

## 9. 选择 / 交互状态 API [设计中]

```rust
pub struct SelectionApi;

impl SelectionApi {
    pub fn selected_nodes(&self) -> Vec<NodeId>;

    pub fn select(&mut self, id: NodeId);

    pub fn select_many(&mut self, ids: Vec<NodeId>);

    pub fn toggle(&mut self, id: NodeId);

    pub fn clear(&mut self);

    pub fn editing_node(&self) -> Option<NodeId>;

    pub fn hovered_node(&self) -> Option<NodeId>;
}
```

第一阶段可以先只支持单选，但接口应该预留多选。

## 10. 节点类型注册 API [设计中]

```rust
pub struct NodeTypeApi;

impl NodeTypeApi {
    pub fn register(&mut self, node_type: Box<dyn NodeType>);

    pub fn unregister(&mut self, id: NodeTypeId);

    pub fn list(&self) -> Vec<NodeTypeDescriptor>;

    pub fn descriptor(&self, id: NodeTypeId) -> Option<NodeTypeDescriptor>;

    pub fn create_payload(&self, id: NodeTypeId) -> Option<serde_json::Value>;
}
```

### 10.1 NodeType

```rust
pub trait NodeType: Send + Sync {
    fn id(&self) -> NodeTypeId;

    fn display_name(&self) -> &str;

    fn default_size(&self) -> Size2D;

    fn default_payload(&self) -> serde_json::Value;

    fn ports(&self) -> Vec<PortSpec>;

    fn validate(&self, payload: &serde_json::Value) -> AppResult<()>;
}
```

### 10.2 内置节点类型建议

```text
node.text
node.markdown
node.image
node.group
node.agent_task
node.file_ref
```

## 11. 事件 API [设计中]

```rust
pub struct EventApi;

impl EventApi {
    pub fn subscribe(&mut self, handler: CanvasEventHandler);
}
```

### 11.1 事件定义

```rust
pub enum CanvasEvent {
    NodeAdded {
        id: NodeId,
        node_type: NodeTypeId,
    },
    NodeRemoved {
        id: NodeId,
    },
    NodeMoved {
        id: NodeId,
        from: Point2D,
        to: Point2D,
    },
    NodeTextChanged {
        id: NodeId,
        text: String,
    },
    EdgeAdded {
        id: EdgeId,
    },
    EdgeRemoved {
        id: EdgeId,
    },
    SelectionChanged {
        nodes: Vec<NodeId>,
    },
    CameraChanged {
        camera: CameraState,
    },
    DocumentOpened {
        path: PathBuf,
    },
    DocumentSaved {
        path: PathBuf,
    },
}
```

### 11.2 典型订阅者

```text
Outline 插件
Agent 上下文记录
自动保存
日志系统
状态栏
缩略图
```

## 12. 校验 / 修复 API [设计中]

```rust
pub struct ValidationApi;

impl ValidationApi {
    pub fn validate(&self) -> Vec<ValidationIssue>;

    pub fn validate_node(&self, id: NodeId) -> Vec<ValidationIssue>;

    pub fn repair(&mut self) -> AppResult<()>;

    pub fn migrate(&mut self, from_version: u32) -> AppResult<()>;
}
```

### 12.1 校验问题

```rust
pub struct ValidationIssue {
    pub severity: IssueSeverity,
    pub code: &'static str,
    pub message: String,
    pub node: Option<NodeId>,
    pub edge: Option<EdgeId>,
}
```

### 12.2 使用场景

- 工程加载后校验
- 导入外部格式后校验
- Agent 修改后校验
- 插件节点升级后迁移

## 13. 最小实现范围 [第一阶段]

第一阶段建议只实现以下 API：

```text
DocumentApi
  create / open / save / save_as

CommandApi
  execute / undo / redo

QueryApi
  nodes / node / edges / selected_nodes

ViewportApi
  camera / set_camera / zoom_to_fit / screen_to_world / world_to_screen

NodeTypeApi
  register / list / descriptor

EventApi
  subscribe

ValidationApi
  validate
```

暂时不实现：

```text
export / import 的完整插件化
自动布局
多选复杂操作
协同编辑
脚本引擎
```

## 14. 插件使用示例 [设计中]

```rust
struct HelloPlugin;

impl Plugin for HelloPlugin {
    fn activate(&mut self, ctx: &mut PluginContext) -> AppResult<()> {
        ctx.canvas().node_types.register(HelloNodeType);

        ctx.canvas().events.subscribe(|event| {
            if let CanvasEvent::NodeAdded { node_type, .. } = event {
                log::info!("node added: {}", node_type.as_str());
            }
        });

        Ok(())
    }
}
```

## 15. Agent 使用示例 [设计中]

```rust
pub struct CreateNodeTool {
    api: CanvasApiHandle,
}

impl AgentTool for CreateNodeTool {
    fn execute(&self, arguments: &Value) -> AgentResult<String> {
        let command = CanvasCommand::AddNode {
            node_type: NodeTypeId::new("node.text"),
            position: parse_position(arguments)?,
            payload: parse_payload(arguments)?,
        };

        self.api.commands.execute(command)?;
        Ok("node created".into())
    }
}
```

Agent 不直接写 `Graph`，而是通过命令总线。

## 16. 后续演进 [未来]

第二阶段可以补充：

```text
ClipboardApi      复制 / 剪切 / 粘贴 / 副本
LayoutApi         自动布局
SearchApi         全文搜索
OutlineApi        文档大纲
ThumbnailApi      缩略图
CompareApi        工程差异比较
MigrationApi      数据迁移注册
```

## 17. 验收标准 [设计中]

画布 API 第一阶段完成后，应满足：

- UI、插件、Agent 都通过同一套 API 操作画布
- 所有写操作都能进入命令总线
- 所有命令都能被撤销重做
- 所有变化都能产生事件
- 插件可以注册新节点类型
- 插件可以只读查询画布
- 外部代码无法直接修改内部图结构
- 工程保存和打开不依赖 UI 层
- Agent 工具不绕过权限和历史系统
