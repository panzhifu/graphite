---
name: push-install
description: "把 Graphite 的改动提交、推送到远端三个分支，并构建 release 重新安装到本机 GraphiteMindmap。用于 /push-install 或用户要求推送并安装软件时。"
---

# Push & Install

把当前改动提交、推送到远端，然后构建 release 并替换本机安装的 GraphiteMindmap。

按顺序执行，每步失败就停下报告，不要跳过验证。

## 1. 检查状态

```bash
git status --short
git log --oneline -3
git branch -vv
```

- 只提交本次相关改动。测试产物（如 `crates/pg-app/graphite-documents/`）不要提交。
- 工作区还有其他无关改动时，先向用户确认是否一并提交。

## 2. 提交

```bash
git add <相关文件>
git commit -m "<类型>: <一句话摘要>"
```

提交信息结尾加上：

```
Co-Authored-By: Claude Code <noreply@anthropic.com>
```

类型按仓库惯例：`feat:` 新功能、`fix:` 修复、`docs:` 文档、`test:` 测试、`chore:` 杂项。

## 3. 推送三个分支

远端 HTTPS 443 经常超时，统一用 SSH URL 重写推：

```bash
git -c url."git@github.com:".insteadOf="https://github.com/" push origin main
```

然后把两个功能分支工作区快进到 main 再推：

```bash
git -c url."git@github.com:".insteadOf="https://github.com/" -C "<mindmap-worktree>" fetch origin
git -C "<mindmap-worktree>" merge --ff-only origin/main
git -c url."git@github.com:".insteadOf="https://github.com/" -C "<group-worktree>" fetch origin
git -C "<group-worktree>" merge --ff-only origin/main
git -c url."git@github.com:".insteadOf="https://github.com/" push origin \
  feature/mindmap:refs/heads/feature/mindmap \
  feature/group-child-text:refs/heads/feature/group-child-text
```

已知工作区位置：

```text
main                 D:/Github/graphite
feature/mindmap      C:/Users/user/.codex/worktrees/graphite-mindmap-review/graphite
feature/group-child-text  C:/Users/user/.codex/worktrees/group-child-text
```

若工作区路径变了，用 `git worktree list` 重新定位。

验证三个远端 ref 一致：

```bash
git -c url."git@github.com:".insteadOf="https://github.com/" ls-remote --heads \
  origin main feature/mindmap feature/group-child-text
```

三个 SHA 必须相同。

## 4. 构建 release

```bash
cargo build --release -p pg-app
sha256sum target/release/pg-app.exe
```

## 5. 安装到本机

安装路径：

```text
C:/Users/user/AppData/Local/Programs/GraphiteMindmap/pg-app.exe
```

程序运行中时 Windows 不允许直接覆盖。处理方式：先把旧文件改名为备份，再复制新文件。

```bash
rm -f "C:/Users/user/AppData/Local/Programs/GraphiteMindmap/pg-app.exe.bak"
mv "C:/Users/user/AppData/Local/Programs/GraphiteMindmap/pg-app.exe" \
   "C:/Users/user/AppData/Local/Programs/GraphiteMindmap/pg-app.exe.bak"
cp target/release/pg-app.exe \
   "C:/Users/user/AppData/Local/Programs/GraphiteMindmap/pg-app.exe"
sha256sum target/release/pg-app.exe \
   "C:/Users/user/AppData/Local/Programs/GraphiteMindmap/pg-app.exe"
```

两个 SHA-256 必须一致。

不要主动结束正在运行的 `pg-app` 进程；用户自己重启即可加载新版本。

## 6. 记录审计并补推

在 `.audit/group-child-text.tsv` 追加一行（append-only，不改历史）：

```text
<ts>	push	提交并推送本次改动，构建 release 替换本机 GraphiteMindmap	用户要求推送并安装软件	git ls-remote --heads origin main feature/mindmap feature/group-child-text; sha256sum	三个远端分支一致；安装哈希一致
```

提交这行审计并按第 3 步同样方式推送 main 和两个功能分支，再次用 `ls-remote` 验证。

## 7. 汇报

告诉用户：

- 提交 SHA 和三个远端分支都已同步到该 SHA。
- 本机安装路径和哈希一致。
- 程序若在运行，需关闭并重新启动才加载新版本。

## 注意

- 推送用 SSH 重写，不要反复重试 HTTPS 443。
- 完整 workspace 测试只在发布前或跨 crate 改动时跑；推送前跑受影响 crate 的定向测试即可。
- 不要提交 `crates/pg-app/graphite-documents/` 等测试产物。
