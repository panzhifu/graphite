# [DOC-064] 思维导图

> 导图入口和模型库共用根工作区，独立构建方法和三端自检示例见[工作区指南](22-WORKSPACE_APPS.md)。

## 构建与测试

在仓库根目录确认 `apps/graphite-mindmap` 和它的 `model` 子目录已登记到工作区。只改分支规则时先测试模型。改动触及手势、命令或视图时，再验证桌面包。

```bash
cargo test --locked --package graphite-mindmap-model
cargo test --locked --package graphite-mindmap
cargo build --locked --package graphite-mindmap
```

构建后应得到独立的 `graphite-mindmap` 程序。需要交互试用时，使用空白测试画布并从根目录运行 `cargo run --locked --package graphite-mindmap`。

## 在测试画布上组织主题

| 操作 | 预期结果 |
| --- | --- |
| 选中主题，按 `Tab` | 新建子主题 |
| 选中有父主题的节点，按 `\` | 新建同级主题 |
| 按 `Enter` | 进入编辑 |
| 按方向键 | 在主题间导航 |
| 单选后按住 `Ctrl` 并用左键拖动，macOS 用 `Cmd` | 移动主题及其子树，按 `Esc` 取消 |
| 按 `Alt+Shift+F` | 向右整理所选主题所在的整棵树 |

主题使用轻量笔记。段落、LaTeX 公式或媒体可使用创建面板中的复合笔记。内容编码由应用层处理，见[节点内容约定](22-WORKSPACE_APPS.md)。

## 迁移分支、折叠与移动

- 在 `apps/graphite-mindmap/model/src/lib.rs` 维护树规则。新建或反序列化文档后调用 `graphite_mindmap_model::attach` 安装规则。快照保留图和标志，宿主负责恢复规则。
- 内置主题不声明端口，也不显示端口圆点。用 `BRANCH` 从父主题指向子主题，拒绝成环、重复父级和端口连接。普通跨链接用 `DEFAULT_EDGE_KIND`，不参加树遍历。分组成员关系不决定树的父子关系。
- `folding.rs` 计算折叠可见性，`layout.rs` 规划向右布局，`gesture.rs` 和 `movement.rs` 处理手势与子树移动。视图接线在 `apps/graphite-mindmap/src/canvas_view/mindmap.rs`。这些规则随导图包提供，通用框架只接收公开操作。

回归时建立一棵含孙节点的树，另加一个只通过跨链接连接的主题。折叠后移动父主题，再展开。孙节点应随树移动，跨链接另一端应保持原位。再检查撤销、重做、保存重开及剪贴板往返。遇到锁定节点或损坏的树，检查操作失败后没有部分移动。
