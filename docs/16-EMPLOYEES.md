# [DOC-061] 员工画布、形象与名册

> [工作区指南](22-WORKSPACE_APPS.md)中的公司应用位于 `apps/graphite-company`，模型库位于 `apps/graphite-company/model`，形象工具位于 `apps/graphite-company/pg-employee`。本文的实现状态沿用产品来源，统一集成后需单独回归。

## 员工画布 [已实现]

从仓库根目录执行 `cargo build --locked --package graphite-company`。按[试用指南](17-COMPANY-PILOT.md)设置样例 `GRAPHITE_HOME` 和独立 `GRAPHITE_CONFIG_DIR` 后，执行 `cargo run --locked --package graphite-company` 进入员工画布。通用编辑器独立启动，使用 `cargo run --locked --package pg-app`。

- 用左键拖动空白处平移画布，滚轮围绕指针缩放，也可用画布上的加减按钮。
- 按住左键左右拖动员工形象，让该员工转身。
- 悬停时只显示当前员工的一张档案卡。单击形象只放大并收起卡片。放大后移出形象再悬停，才会重新显示同一份档案。
- 按 `Esc` 或单击空白处退出放大，返回放大前的视图。

## 配方 v1 [已实现]

员工在本地用 UTF-8 JSON 设计形象。X 向右、Y 向上、Z 指向观众，正面为 0°。建议主体半径约 1，先预览正面和侧面。下例只演示语法，创建时填入本人在任工号、中文形象名和意愿。

```json
{
  "schema_version": 1,
  "employee_id": "GH-9999",
  "title": "云朵",
  "intent": "我希望像一朵轻盈的云。",
  "parts": [
    {"kind":"ellipsoid","color":"#B8E5FF","center":[0,0,0],"radii":[1,0.8,0.7],"gloss":0.4},
    {"kind":"box","color":"#F7F3EB","center":[0,-0.5,0],"radii":[0.7,0.4,0.5],"exponent":0.45},
    {"kind":"tube","color":"#283653","points":[[-0.2,0,0.7,0.03],[0,-0.08,0.71,0.04],[0.2,0,0.7,0.03]]},
    {"kind":"wing","color":"#7DC4ED","sections":[[0.6,0,0,0.3,0.35],[1.1,0.1,0,0.14,0.25],[1.5,0.4,0,0.02,0.03]]},
    {"kind":"prism","color":"#FFD085","center":[0,0.83,0],"radii":[0.2,0.2,0.1],"rotation":[0,0,15],"sides":5}
  ]
}
```

- 必填顶层字段见上。工号为 GH- 加四位 ASCII 数字。形象名和意愿须为非空单行文本，分别限 64、512 字符。配方最多 1 MiB，含 1 到 128 个部件。
- 每个部件必填 `kind` 和 sRGB `color`（#RRGGBB）。可选 `gloss` 为 0 到 1，默认 0.35。可选 `center` 和 `rotation` 默认 [0,0,0]，先绕局部原点依次按固定 X、Y、Z 轴右手旋转（度），再平移到 center。
- `ellipsoid` 椭球、`box` 圆角方体和 `prism` 棱柱必填 `radii` [半宽,半高,半深]。box 的 `exponent` 范围 0.2 到 1，默认 0.5，越小越方。prism 沿 Z 拉伸，`sides` 为 3 到 12，默认 6，首个顶点朝上。
- `tube` 用 `points` 给出 2 到 64 个局部 [x,y,z,半径]，相邻点不可重合，沿曲线变径并以半球封口。避免急折或弯曲半径小于管径。
- `wing` 用 `sections` 给出 2 到 64 个局部 [x,中心y,中心z,半高,半深]，x 严格递增。椭圆截面间平滑过渡，端部的圆帽沿 X 向外延伸半高与半深中的较小值。左右翼都按 x 从小到大排列。
- 坐标绝对值至多 100，半径 0.001 到 100。模型最多 200,000 个顶点、400,000 个三角形。拒绝未知字段。

## 命令 [已实现]

```text
cargo run --locked --package pg-employee -- preview <配方.json> <临时.png> [角度]
cargo run --locked --package pg-employee -- create <配方.json> <Home根目录>
cargo run --locked --package pg-employee -- render <工号.glb> <临时.png> [角度]
```

也可经 `graphite-company` 无窗口调用。从 Graphite 根目录执行。先在新的临时目录 `target/avatar-example/` 保存上面的合成配方为 `avatar.json`。侧面预览无需名册。

```powershell
cargo run --locked --package graphite-company -- --employee-avatar preview target/avatar-example/avatar.json target/avatar-example/side.png 90
```

PNG 路径由调用者指定，父目录须已存在。预览与回读均输出 768 × 768 透明 PNG，角度为绕 Y 轴旋转的度数，默认 0。全部命令拒绝覆盖已有文件。每次试调请换一个临时 PNG 文件名。

preview 和 create 都先将配方编译成 GLB 并在内存中回读校验。仅 create 会用 `roster::ensure_employee(home, id)` 查询指定 Home 的 `organization/team.toml` 核对在任工号，随后在 `organization/avatars/<工号>.glb` 原子创建。写入时先在同一目录暂存并同步完整内容，再以禁止覆盖的方式发布文件。模型一经创建即固定。员工页只读取资产，不读取配方或用姓名、岗位生成模型。

## 依赖和接口 [已实现]

`graphite-company` 依赖无 GPUI 的 `pg-employee`。库入口 `pg_employee::avatar_cli` 接收子命令起的 OsString 序列。名册由 `roster::load()` 或 `roster::load_from(home)` 提供。每个在任工号只生成一份档案，`organization/reviews` 内通过校验的评审按员工和任务去重计数，目录缺失时为零。

`GRAPHITE_HOME` 指向含 `organization/team.toml` 的本地根目录。显式指定无效时直接报错。未指定时，`roster::resolve_home()` 先从当前目录、再从程序目录逐级向上查找，每一级先检查该目录，再检查其 `Graphite-Home` 子目录。名册不可用时返回错误，个别模型缺失或损坏时保留员工信息并提供 `model_error`。

`Model::from_glb(bytes, expected_id)` 校验身份并加载本工具的自包含 GLB 2.0，文件上限 16 MiB。根 extras 保存 schema_version、employee_id、title、intent、bounds（模型坐标最小值和最大值）。内嵌缓冲区含三角索引和交错排列的顶点数据，分别为位置 POSITION、外向单位法线 NORMAL、线性颜色 COLOR_0 和光泽 _GLOSS。模型加载只接受该版本布局，不解析外部 URI。只读接口 `title()`、`intent()` 返回文本，`render(side, yaw)` 的 yaw 单位为弧度，边长为 1 到 1024，返回透明直通 RGBA8，GPUI 端交换红蓝通道。
