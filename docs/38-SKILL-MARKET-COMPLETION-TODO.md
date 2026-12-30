# [DOC-094] Skill 市场收尾 TODO

> 状态：[已实现]
> 目标：补齐技能市场的资源目录、本地修改保护、员工技能文档映射、标题解析与可视化管理界面。
> 相关：[DOC-062 公司工作台](17-COMPANY-PILOT.md)、[DOC-093 公司对话流与 L3 Skill 管理](37-CONVERSATION-HISTORY-TODO.md)

## P0 正确性

- [x] P0-01 资源目录支持任意安全相对目录
  - [x] `graphite_company_model::valid_resource_path` 允许 `examples` 等任意非隐藏安全相对路径，继续拒绝绝对路径、`..`、`.`、反斜杠、NUL、隐藏目录。
  - [x] `skill_bundle::load_package` 扫描技能根目录下所有非隐藏、非 `target`/`node_modules` 的子目录（不再只收 `references/scripts/assets`），保留大小/数量/符号链接校验。
  - [x] 测试覆盖 `examples/` 等资源被安装、`read_file` 可读，和非法路径拒绝。
- [x] P0-02 本地修改保护
  - [x] `SkillDocument` / `SkillDraft` / `CompanySkillSummary` 增加 `locally_modified: bool`（`#[serde(default)]` 兼容旧文档）。
  - [x] `edit_skill_content` 保留原 `checksum` 并设置 `locally_modified = true`；市场安装成功时重置为 `false`。
  - [x] `install_package` 的 `up_to_date` 判定要求 `checksum` 相等且未本地修改。
  - [x] `update_skill` 对本地修改（或旧数据 `source_uri` 非空且 `checksum` 为空）默认拒绝并说明原因；`company.skill.update` 支持 `force: true` 强制覆盖。
  - [x] 测试覆盖本地修改后 update 拒绝、force 覆盖、未修改继续 up_to_date。
- [x] P0-03 补齐员工档案技能文档
  - [x] `skill_store::ensure_profile_skills(config_root)` 扫描员工档案中的 `profile.skills`，为缺少文档映射的技能调用 `ensure_skill` 创建占位文档，返回新建数量。
  - [x] 在资产/技能列表加载路径调用，使现有 6 个缺口自动补齐；无效 skill id 跳过并记录日志。
  - [x] 测试覆盖缺失技能创建占位、已有文档不被覆盖。
- [x] P0-04 SKILL.md 标题解析优化
  - [x] `parse_skill_md` 优先 frontmatter `title`；否则第一个 `# 标题`，但遇到通用章节名（如 `When to use this skill`/`Instructions`/`Overview`/`Usage`/`Introduction`）时回退到 frontmatter `name`。
  - [x] 测试覆盖 `internal-comms` 式通用标题回退与显式 `title`。

## P1 技能市场 UI

- [x] P1-01 公司工作台技能市场界面
  - [x] 技能面板（公司文档→技能）头部增加「技能市场」入口/视图：显示已安装技能与市场搜索结果。
  - [x] 支持搜索、安装、更新、卸载、启用/停用、同步技能源；错误与成功状态内联展示。
  - [x] 源管理：展示当前源列表，支持添加常用 GitHub/本地源（表单或对话框）与同步全部源。
  - [x] 安装/卸载/更新后刷新资产总览与市场列表。

## 验证

- [x] `cargo fmt --all -- --check`
- [x] `python -I scripts/check_file_lines.py`
- [x] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [x] 相关 crate 测试（graphite-company / graphite-company-model / pg-agent-core 等）
- [x] 自动化验证：`examples/` 等新资源目录安装与 `read_file` 读取、本地修改保护（拒绝/force）、员工技能占位文档补齐均有单测覆盖；实机数据在同源目录上待重启后界面复核
