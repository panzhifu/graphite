# [DOC-088] 项目右侧文件树、Diff 审阅与文件编辑 TODO

> 状态：[已实现]
> 目标：点击项目后右侧面板默认展示可交互的项目目录树；顶部按钮可切换目录树与 Git Diff 审阅视图；目录树可逐级展开并点击文件进入编辑；用户通过界面保存的文件修改写入原子替换并记录公司审计。
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-083 GitHub PR](27-GITHUB-PR.md)、[DOC-079 工具运行时](25-TOOL_RUNTIME_TODO.md)

## 需求

1. 点击项目节点后，右侧项目工作区面板默认为**目录树**视图，不再默认展示 Diff。
2. 面板顶部提供切换按钮，可在 **目录树** 与 **Diff** 两种视图之间切换：
   - 目录树：左侧目录树，右侧显示所选文件内容/编辑器；
   - Diff：保留现有左侧变更文件列表 + 右侧 unified diff 审阅布局，仍支持刷新。
3. 目录树可点击：
   - 目录节点点击展开/收起，按需加载子项；
   - 文件节点点击在右侧打开文本编辑器；非文本/超大文件给出明确提示；
   - 文件夹优先排序，跳过 `.git`、`target`、`node_modules` 等构建/VCS 目录。
4. 文件编辑：
   - 支持多行编辑、保存、还原、未保存状态提示；
   - 保存时校验文件未被外部修改（基于内容 SHA-256 的乐观检查）；
   - 保存采用同目录临时文件 + 原子替换，保留原文件权限；
   - 二进制文件、超过大小上限文件、越界路径和符号链接拒绝操作。
5. 用户编辑操作可记录：
   - 每次用户保存写入 `agent_company.db` 的 `company_permission_audit`；
   - actor 为 `operator`，action 为 `project.file.edit`，capability 为 `developer.fs.write`，detail 记录项目编号、文件路径、修改前后大小与 SHA-256；
   - 保存成功后目录树/Diff 状态失效，切到 Diff 时重新读取工作区差异。
6. 非 Git 项目同样支持目录树浏览和文件编辑；仅 Diff 视图提示非 Git 不可用。

## 实现任务

- [x] 新增 `project_files` 后端：目录列表、文本文件读取、原子保存、路径越界/符号链接/大小校验、审计写入与单元测试
- [x] 扩展右侧项目面板状态：默认目录树模式，保留 Diff 状态与刷新逻辑，顶部新增目录树/Diff 切换按钮
- [x] 实现目录树按需展开、文件点击打开、编辑器保存/还原/冲突提示/审计反馈
- [x] 保存后使 Diff 缓存失效，并在切换 Diff 时重新加载工作区差异
- [x] 更新文档索引 DOC-088
- [x] 验证：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`、workspace clippy、`graphite-company` 定向测试、构建并覆盖安装 `~/.local/bin/graphite-company` 与 `pg-employee`

## 进度记录

- 2026-12-30：创建 DOC-088 TODO，开始实现项目右侧默认目录树、Diff 切换与文件编辑记录。
- 2026-12-30：完成项目右侧默认目录树、目录树/Diff 顶部切换、文件编辑与保存审计（`project_files` + `ProjectDiffPanel` 拆分 `project_diff/diff_view.rs`），补充 `project_files` 单元测试并更新 DOC-062。
- 2026-12-30：验证通过：`cargo fmt --all -- --check`、`python -I scripts/check_file_lines.py`（774 文件）、workspace clippy、`graphite-company` 454 项测试；release 构建并覆盖安装 `~/.local/bin/graphite-company`（sha256 `c11fd3c3…`）与 `~/.local/bin/pg-employee`（未变化，sha256 `531ef9cb…`）。
