# [DOC-013] 软件更新

> 状态：已实现（自动检查 / 后台下载 / 静默自替换）
> 相关文档：[02-ARCHITECTURE.md](02-ARCHITECTURE.md)、[04-API_PRINCIPLES.md](04-API_PRINCIPLES.md)

## 1. 范围

Graphite 的更新由“关于”设置页承载，包含三个自动开关和三个手动动作：

- **自动检查**：开启后每次启动检查一次。
- **后台自动下载**：发现新版本后自动下载并校验。
- **静默安装**：校验通过后启动已签名 helper，等待主程序退出、替换可执行文件并重启；无需 UAC。
- **检查更新**：从配置的 HTTPS 清单 URL 拉取 `latest-<target>.json`，用语义化版本比较当前版本。
- **下载更新**：把新版本和 helper 下载到本地缓存 `<config-dir>/updates/`，写入 `.partial` 临时文件。
- **安装更新**：旧 manifest 使用系统默认程序打开资产；新 manifest 使用 helper 静默替换。

安装目录必须可写；若程序安装在 Program Files 等受保护目录，需要先迁移到当前用户可写目录。

## 2. 数据流

```text
关于页 ──检查──▶ pg-app (后台线程)
                    │ pg-updater::check_for_update(manifest_url, current, target)
                    ▼
                UpdateManifest { version, notes, platforms, install }
                    │ version > current ? → Available { version, asset, install }
                    ▼
关于页 ──下载──▶ pg-updater::fetch_and_verify
                    │ HTTPS 流式下载 → .partial
                    │ SHA-256 校验 + Ed25519(version|sha256) 验签
                    ▼
                缓存目录/<asset name>（原子 rename）
                    ▼
关于页 ──安装──▶ helper 等待主程序退出
                    │ 备份当前 exe → 替换新 exe → 校验 → 删除备份
                    ▼
                重启主程序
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
    install: InstallPlan,       // 缺省 Open，保持旧 manifest 兼容
}
struct ReleaseAsset {
    url: String,               // 必须 https
    sha256: String,            // 下载内容 SHA-256
    size: u64,
    name: String,
    signature: String,         // base64 Ed25519(version|sha256)
}
enum InstallPlan {
    Open,
    SelfReplace { updater: ReleaseAsset },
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
    "auto_download": false,
    "auto_install": false,
    "public_key": "OHuPHnKrN+lvs79qCsKTmc5/oQN12PAEWZQKyJS6TJk="
  }
}
```

默认值已内置，开箱即用：`manifest_url` 指向 GitHub Releases 最新版本的 `latest-<target>.json`（`target` 由 `std::env::consts::OS-ARCH` 生成），`public_key` 为内置验签公钥。用户无需手动填写。

- `manifest_url` 为空时，“检查更新”显示“尚未配置更新源”。
- `public_key` 为空时只做 SHA-256 校验（防损坏，不防恶意替换清单）；非空时强制验签。
- `auto_check` 为 true 时，启动时检查一次。
- `auto_download` 为 true 时，发现新版本后自动下载；配置层保证它隐含 `auto_check`。
- `auto_install` 为 true 时，下载校验通过后静默替换；配置层保证它隐含 `auto_download` 与 `auto_check`。

## 5. 密钥与发布

生成密钥对：

```bash
cargo run -p pg-updater --features sign --bin pg-updater-sign -- keygen
```

当前密钥对已生成：公钥内置于客户端 `UpdateConfig::default`（见第 4 节），私钥存于 GitHub 仓库 Secret `UPDATER_PRIVATE_KEY`。如需轮换，用上面的 `keygen` 生成新对，同时更新客户端内置公钥和仓库 Secret。

发布工作流已启用，位于 `.github/workflows/release.yml`。推送 `v*` 标签即触发：构建 App 与 `graphite-updater-apply` helper → 打包 → 生成 `latest-<target>.json` → 同时签名 App 与 helper → 上传到 GitHub Release。清单文件名按平台区分，客户端按 `target_key`（`std::env::consts::OS-ARCH`）配置对应的 `manifest_url`。

## 6. 验证

```bash
cargo test -p pg-updater
cargo test -p pg-config
cargo test -p pg-app --bin pg-app
cargo clippy -p pg-updater --features sign --all-targets -- -D warnings
cargo clippy -p pg-app --all-targets -- -D warnings
```

- 发布 manifest 的 `install` 缺省为 `Open`，保持旧客户端兼容；新发布写入 `SelfReplace`。
- `pg-updater` 单元测试覆盖版本比较、manifest 解析、SHA-256、Ed25519 验签（含版本绑定拒绝）、缓存重校验。

验证一个已发布 manifest 的签名是否与内置公钥匹配：

```bash
cargo run -p pg-updater --example verify_manifest -- <manifest.json> OHuPHnKrN+lvs79qCsKTmc5/oQN12PAEWZQKyJS6TJk=
```
