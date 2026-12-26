# Magpie Agent for Graphite

让 Magpie 识别并连接 Graphite：Magpie 将本地网关地址、协议和所选模型写入 Graphite 的
`~/.config/graphite/config.json`，Graphite 通过 OpenAI 兼容 provider 使用 Magpie 的模型网关。

## 安装

在 Graphite 仓库根目录运行：

```bash
magpie plugin add ./integrations/magpie-agent-graphite
```

然后在 Magpie 的 Agents 页面打开 Graphite。连接后可在 Magpie 中切换 Graphite 使用的模型。
