# [DOC-052] 双分支并行开发策略

> 状态：项目规范  
> 适用范围：Git 分支管理、框架与产品协作开发、参考项目管理。

仓库采用双分支并行开发：一条分支维护基础框架，一条分支在框架之上开发思维导图软件。

## 分支分工 [已实现]

| 分支 | 定位 | 开发内容 |
| --- | --- | --- |
| `main` | 基础框架 | 只开发框架本身（数据模型、画布 API、存储、Agent 核心等），跟踪 `origin/main`，与远端保持同步 |
| `canvas-data-structure` | 思维导图产品 | 在框架基础上开发思维导图软件，产品功能、UI 组合与产品专用交互都在此分支进行 |

约束：

- `main` 不直接承载产品功能开发。
- `canvas-data-structure` 上的产品改动不得破坏框架层公共 API 约束（见 DOC-030）与 crate 职责边界（见 DOC-001、DOC-020）。
- 思维导图产品路径使用框架提供的无端口节点连线模型：内置主题不声明端口、不显示端口圆点，树关系只由节点到节点的 `pg_model::mindmap::BRANCH` 边表达，跨链接使用 `DEFAULT_EDGE_KIND` 普通边且不参与树遍历。
- `canvas-data-structure` 目前为本地分支；需要跨设备协作时推送到远端。

## 分支同步 [已实现]

### 框架 → 产品：吸收框架进化

框架更新只发生在 `origin/main`，定期合并进产品分支：

```bash
git fetch --all --prune
git checkout main
git merge --ff-only origin/main      # main 先与远端框架对齐
git checkout canvas-data-structure
git merge origin/main                # 框架更新合入产品分支
git checkout main
```

### 产品 → 框架：产品进化框架

思维导图开发过程中沉淀出的框架级能力（通用数据结构、画布 API、存储格式、Agent 能力等）必须回流 `main`：

- 回流内容限于框架层 crate（`pg-model`、`pg-geometry`、`pg-storage`、`pg-history` 等），不携带产品专用 UI 或交互逻辑。
- 回流以合并或 cherry-pick 方式进行，回流后相关 crate 的测试与 clippy 必须通过（验证顺序见 DOC-001）。
- 回流完成后，产品分支再次从 `main` 合并，保持两侧一致。

## 参考项目管理 [已实现]

参考项目统一放在仓库根目录 `reference/` 目录：

- `reference/` 已被 `.gitignore` 忽略（`/reference/`），不进入版本库，防止仓库体积过大。
- 定期检查本地 `reference/` 目录里有哪些项目：
  - 发现清单外的新项目时，先把它的 GitHub 地址登记到下方清单；
  - 清单中已登记而本地缺失的项目，按清单地址克隆到 `reference/` 下。
- 多设备开发时以本文档清单为准，保证各设备 `reference/` 内容一致。
- 只借鉴设计思路与实现方式，不直接复制代码；注意上游许可证。

### 参考项目清单

| 项目 | GitHub 地址 | 借鉴方向 |
| --- | --- | --- |
| Argus | <https://github.com/Ray-lea/Argus> | GPUI Kit 应用实践：多语言 i18n、主题切换、更新机制（DOC-023 的对齐来源） |
| Magpie | <https://github.com/Blinue/Magpie> | Windows GUI 自动更新：签名清单、后台下载、helper 等待退出后替换并重启 |
| project-graph | <https://github.com/graphif/project-graph> | 节点图思维工具（Pixi.js 无限画布）：节点生长交互、扩展系统、`.prg` 文件格式，思维导图产品的直接参考 |

克隆命令（本地缺失时执行）：

```bash
mkdir -p reference
git clone https://github.com/Ray-lea/Argus reference/Argus
git clone https://github.com/Blinue/Magpie reference/Magpie
git clone https://github.com/graphif/project-graph reference/project-graph
```

### 清单维护规则

1. 本地 `reference/` 出现清单外的项目 → 先把 GitHub 地址补进本表，再开始借鉴。
2. 清单中的项目本地缺失 → 按上表地址克隆到 `reference/`，不改动参考项目源码。
3. 不再参考的项目 → 从清单移除并删除本地目录。
4. 清单当前只登记了已确认的项目；其他设备 `reference/` 中的既有项目，发现后按本表格式补登记。
