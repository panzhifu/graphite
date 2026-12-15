# [DOC-013] 软件更新

> 状态：已实现（半自动安装）
> 相关文档：[02-ARCHITECTURE.md](02-ARCHITECTURE.md)、[04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)

## 1. 范围

Graphite 的更新由“关于”设置页承载，包含三个动作：

1. **检查更新**：从配置的 HTTPS 清单 URL 拉取 `latest-<target>.json`，用语义化版本比较当前版本。
2. **下载更新**：把新版本安装包下载到本地缓存 `<config-dir>/updates/`，写入 `.partial` 临时文件。
3. **安装更新**：校验通过后，用系统默认程序打开安装包，安装与重启交给平台安装器（半自动，由用户确认 UAC / 安装向导）。

没有自动静默替换运行中可执行文件、没有后台定时轮询、没有多渠道与加速代理。这些是 Argus 参考项目中的高级能力，Graphite 当前不实现。

## 2. 数据流

```text
关于页 ──检查──▶ pg-app (后台线程)
                    │ pg-updater::check_for_update(manifest_url, current, target)
                    ▼
                UpdateManifest { version, notes, platforms }
                    │ version > current ? → Available { version, asset }
                    ▼
关于页 ──下载──▶ pg-updater::fetch_and_verify
                    │ HTTPS 流式下载 → .partial
                    │ SHA-256 校验 + Ed25519(version|sha256) 验签
                    ▼
                缓存目录/<asset name>（原子 rename）
                    ▼
关于页 ──安装──▶ 系统默认程序打开安装包（cmd start / open / xdg-open）
```

## 3. 数据形状

`pg-updater`（纯逻辑 crate，无 GPUI 依赖）定义：

```rust
struct UpdateManifest {
    schema_version: u32,        // 当前 1
    version: String,            // 语义化版本，可带 v 前缀
    pub_date: String,
    notes: String,
    platforms: BTreeMap<String, ReleaseAsset>,  // key: windows-x86_64 等
}
struct ReleaseAsset {
    url: String,               // 必须 https
    sha256: String,            // 下载内容 SHA-256
    size: u64,
    name: String,
    signature: String,         // base64 Ed25519(version|sha256)
}
```

签名覆盖的明文（`signature_statement`）为：

```text
graphite-update-v1
version:<version>
sha256:<sha256>
```

把版本号写入签名明文是为了防止代理或镜像把 old 版本的安装包配上 new 版本清单造成降级攻击。

## 4. 配置

`pg-config::AppConfig.update`（全部字段 `serde(default)`，旧配置文件无需迁移）：

```json
{
  "update": {
    "manifest_url": "https://github.com/panzhifu/graphite/releases/latest/download/latest-windows-x86_64.json",
    "auto_check": false,
    "public_key": "OHuPHnKrN+lvs79qCsKTmc5/oQN12PAEWZQKyJS6TJk="
  }
}
```

默认值已内置，开箱即用：`manifest_url` 指向 GitHub Releases 最新版本的 `latest-<target>.json`（`target` 由 `std::env::consts::OS-ARCH` 生成），`public_key` 为内置验签公钥。用户无需手动填写。

- `manifest_url` 为空时，“检查更新”显示“尚未配置更新源”。
- `public_key` 为空时只做 SHA-256 校验（防损坏，不防恶意替换清单）；非空时强制验签。
- `auto_check` 为 true 时，启动时检查一次。

## 5. 密钥与发布

生成密钥对：

```bash
cargo run -p pg-updater --features sign --bin pg-updater-sign -- keygen
```

当前密钥对已生成：公钥内置于客户端 `UpdateConfig::default`（见第 4 节），私钥存于 GitHub 仓库 Secret `UPDATER_PRIVATE_KEY`。如需轮换，用上面的 `keygen` 生成新对，同时更新客户端内置公钥和仓库 Secret。

发布工作流已启用，位于 `.github/workflows/release.yml`。推送 `v*` 标签即触发：构建 Linux/Windows release 二进制 → 打包 → 生成 `latest-<target>.json` → 签名 → 上传到 GitHub Release。清单文件名按平台区分，客户端按 `target_key`（`std::env::consts::OS-ARCH`）配置对应的 `manifest_url`。

## 6. 验证

```bash
cargo test -p pg-updater
cargo test -p pg-config
cargo test -p pg-app --bin pg-app
cargo clippy -p pg-updater --features sign --all-targets -- -D warnings
cargo clippy -p pg-app --all-targets -- -D warnings
```

`pg-updater` 单元测试覆盖版本比较、manifest 解析、SHA-256、Ed25519 验签（含版本绑定拒绝）、缓存重校验。

验证一个已发布 manifest 的签名是否与内置公钥匹配：

```bash
cargo run -p pg-updater --example verify_manifest -- <manifest.json> OHuPHnKrN+lvs79qCsKTmc5/oQN12PAEWZQKyJS6TJk=
```
