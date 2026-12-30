# pi-task-notify

Pi 扩展：任务完成后发送桌面通知（项目名、会话名、耗时、最后一条回复摘要）。

## 安装

在仓库根目录执行：

```bash
pi install ./integrations/pi-task-notify
```

安装会写入 `~/.pi/agent/settings.json` 的 `packages`，之后新开的 Pi 会话自动加载（已开着的会话用 `/reload`）。

## 行为

- `agent_settled` 事件触发通知：正常结束标题为「Pi · 任务完成」，按 Escape 中止为「Pi · 已中止」。
- Windows 使用系统 Toast（`powershell.exe` + Windows Runtime）；点击通知或通知上的「回到终端」按钮会激活 Pi 所在的终端窗口（最小化时恢复）。插件会写入 `~/.pi/agent/pi-task-notify-focus.ps1` 和 `~/.pi/agent/pi-task-notify-focus.vbs`，并在 `HKCU\Software\Classes\pi-task-notify` 注册当前用户的 `pi-task-notify://` 协议处理器：处理器用 `wscript.exe` 隐藏启动聚焦脚本，所以点击通知不会弹出控制台窗口；聚焦脚本会恢复最小化窗口、尝试重新获得前台焦点，失败时再用 `SwitchToThisWindow` 兜底。不写系统级注册表，不需要管理员权限。终端进程没有可见窗口时仍显示通知，但不带聚焦动作。
- Kitty 用 OSC 99，其他终端用 OSC 777（点击回到终端由终端自身的通知行为处理）。
- 设置环境变量 `PI_TASK_NOTIFY=off` 可在启动时禁用通知。

## 命令

| 命令 | 作用 |
| --- | --- |
| `/task-notify` 或 `/task-notify status` | 查看当前状态 |
| `/task-notify on` / `off` | 开启或关闭（保存到 `~/.pi/agent/pi-task-notify.json`） |
| `/task-notify test` | 发送一条测试通知（Windows 下点击可测试回到终端） |
