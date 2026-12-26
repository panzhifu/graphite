# [DOC-022] SQLite 数据管理设计

> 当前桌面应用使用独立文件夹项目：用户选中的文件夹包含项目清单、相对路径的具名画布文件和资源。备份快照单独放在 `.graphite/recovery/`（可从画布顶栏预览摘要并另存为独立副本），工作区偏好放在 `.graphite/workspace.json`。集中式 SQLite 后端已实现并落盘：`pg_app::AppState` 持有 `SqliteProjectStore`（`project_store` 字段），默认以 `<配置目录>/graphite.db` 打开应用级 DB（配置目录优先取 `GRAPHITE_CONFIG_DIR`），画布字节与素材仍留磁盘；文件夹工程经 `open_folder` / `create_folder_with_canvas` 兼容接入。`canvas_sync_cursors` 表已通过 `SqliteProjectStore::sync_cursor` / `set_sync_cursor` 读写，`SyncEngine::with_cursor_store` 可在传统游标同步路径持久化 pull / push 进度；VV 同步仍以文档快照 / OpLog 的 VersionVector 为准。桌面入口见 [项目工作区](05-CANVAS_API.md)。

> 状态：[已实现 + 设计中]
> 适用范围：`pg-storage` 的项目 / 画布 / 素材元数据管理。
> 相关文档：[DOC-011 文档索引](00-DOCUMENT_INDEX.md)、[DOC-020 架构设计](02-ARCHITECTURE.md)、[DOC-021 数据结构](03-DATA_STRUCTURES.md)、[DOC-040 扩展设计](08-EXTENSIBILITY.md)。

## 1. 背景与目标

当前 `pg_storage::ProjectStore` 采用目录式存储：

```text
<root>/<ProjectId>/project.json
<root>/<ProjectId>/canvases/<DocumentId>.graphite
<root>/<ProjectId>/assets/<sha256>
```

它已经满足基本读写，但存在四类问题：

1. **跨文件写入不原子**：`add_canvas` 先写画布再写 manifest，`remove_canvas` 先删文件再写 manifest，中途崩溃会留下孤儿文件或悬空引用。
2. **无法查询**：`list()` 只能遍历目录并解析 JSON，不能按名称、时间、素材引用等条件查询。
3. **最近工程与路径强耦合**：`pg_config::RecentProjectRef.path` 假定指向含 `project.json` 的目录。
4. **同步游标无处落地**：`SyncCursor` 目前从事件日志临时推导，没有持久化位置。

引入 SQLite 的目标：

- 用一个应用级数据库管理**元数据**：项目、画布索引、素材索引、同步游标、最近工程。
- 保持画布 `.graphite` 字节与素材二进制在磁盘上，DB 只存路径 / 哈希引用。
- 用事务保证"项目 + 画布索引 + 素材索引"的一致性。
- 支持当前格式目录式工程的导入与导出。

本节写作时为纯设计批次；后续批次已落地：`rusqlite`（bundled）依赖、`SqliteProjectStore`（schema v1 全表、CRUD、目录导入 / 导出、最近工程、同步游标读写）、`AppState` 已切换持有磁盘 SQLite `SqliteProjectStore`。剩余工作见第 12 节。

## 2. 架构决策

| 决策 | 选择 | 理由 |
| --- | --- | --- |
| DB 范围 | 单一应用级 SQLite 文件 | 列表 / 搜索 / 最近工程 / 跨项目去重都在一个库里完成 |
| 画布内容 | DB 只存相对路径，字节留磁盘 | 大文件不撑大 DB；`.graphite` 现有二进制格式与校验无需改动 |
| 素材内容 | 留磁盘，DB 存 hash/mime/相对路径 | 内容寻址、便于共享与增量备份；符合已有 `AssetStore` 的 SHA-256 规则 |
| ID 编码 | TEXT（UUID 连字符形式） | 与 `ProjectId` / `DocumentId` 的 `Display` 和 `parse` 一致，便于调试和迁移 |
| DB 与磁盘关系 | DB 为元数据权威，磁盘为字节权威 | 两边各自校验；路径文件缺失视为数据损坏 |
| 格式策略 | 仅导入和导出当前格式 | 旧工程在独立副本上离线迁移 |

明确非目标：

- 本批不写实现、不增加 `rusqlite` 依赖、不改 UI。
- 不把节点 / 边 / 事件拆成关系表（那是另一量级的重写）。
- 不在 DB 中持久化撤销栈或 `local_actor`（当前快照本就不保存这些）。

## 3. 磁盘布局与 DB 位置

应用元数据 DB：

```text
~/.config/graphite/graphite.db          # Linux（GRAPHITE_CONFIG_DIR 可覆盖）
%APPDATA%/graphite/graphite.db           # Windows
```

项目字节文件目录（由 DB 的 `projects.root_path` 指向，默认位于应用数据目录下）：

```text
<projects root>/<ProjectId>/
    canvases/<DocumentId>.graphite        # Document::to_binary() 原样字节
    assets/<hash[0..2]>/<hash>            # 内容寻址，按前两位分桶
```

约定：

- DB 中只保存**相对路径**（相对 `projects.root_path` / 项目目录），不保存绝对路径；移动项目目录时整体搬运即可。
- `assets/<hash 前两位>/<hash>` 分桶避免单目录文件过多；hash 为小写十六进制 SHA-256，与 `AssetStore::put` 一致。
- `.graphite` 文件仍带 `MAGIC + BINARY_VERSION + bincode payload`，读取时仍走 `DocumentSnapshot::from_binary` 的版本校验。

## 4. 依赖选型 [已实现]

- 采用 `bundled` 构建：`rusqlite = { version = "0.40.2", features = ["bundled"] }`，使用 sqlite amalgamation 编译进产物，跨机器可复现（代价是编译 C）。
- `libsqlite3-sys 0.38.2` 为 rusqlite 对应版本，本地 registry 已解包。
- 早期版本曾用系统链接（不开 `bundled`），但 Windows 本地缺少 `sqlite3.lib` 会导致 `LNK1181` 链接失败，故改为 bundled。
- 不选用 `sqlx`（本地未缓存，且对项目规模过重）。

## 5. 详细 Schema

以下为建表草案。ID 统一 TEXT；时间戳为 Unix 秒整数。[数据库入口](../crates/pg-storage/src/sqlite_schema.rs)在版本核对或空库初始化成功后配置连接。

```sql
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;
PRAGMA busy_timeout = 5000;
```

### 5.1 schema_meta / schema_migrations

```sql
CREATE TABLE schema_meta (
    singleton        INTEGER PRIMARY KEY CHECK (singleton = 1),
    schema_version   INTEGER NOT NULL,
    min_supported    INTEGER NOT NULL,
    app_version      TEXT NOT NULL,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
);

CREATE TABLE schema_migrations (
    version     INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    applied_at  INTEGER NOT NULL
);
```

- `schema_version` 只表示 **DB 表结构版本**，与 `PROJECT_FORMAT_VERSION`、`BINARY_VERSION`、`Document.schema_version` 无关。
- 同时用 SQLite 的 `PRAGMA user_version` 镜像该版本号，便于快速检查。

### 5.2 projects

```sql
CREATE TABLE projects (
    id                TEXT PRIMARY KEY,              -- ProjectId
    name              TEXT NOT NULL,
    format_version    INTEGER NOT NULL,               -- ProjectManifest::format_version
    active_canvas_id  TEXT,                           -- DocumentId, nullable
    root_path         TEXT NOT NULL,                  -- 相对 projects root 的项目目录
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL,
    deleted_at        INTEGER
    -- active_canvas_id 由应用层校验：复合 FK 的 ON DELETE SET NULL 会把主键 id 一并置空，
    -- 因此不使用该约束；remove_canvas 会在事务内显式重选 active_canvas。
);
CREATE INDEX idx_projects_updated ON projects(updated_at DESC);
CREATE INDEX idx_projects_name ON projects(name);
```

### 5.3 canvases

```sql
CREATE TABLE canvases (
    project_id             TEXT NOT NULL,
    canvas_id              TEXT NOT NULL,             -- DocumentId
    position               INTEGER NOT NULL,          -- manifest.canvas_ids 顺序
    relative_path          TEXT NOT NULL,             -- canvases/<id>.graphite
    snapshot_format_version INTEGER NOT NULL,         -- DocumentSnapshot::FORMAT_VERSION
    binary_version         INTEGER NOT NULL,          -- BINARY_VERSION
    document_schema_version INTEGER NOT NULL,         -- Document.schema_version
    byte_size              INTEGER NOT NULL,
    created_at             INTEGER NOT NULL,
    updated_at             INTEGER NOT NULL,
    deleted_at             INTEGER,
    PRIMARY KEY (project_id, canvas_id),
    UNIQUE (project_id, position),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);
CREATE INDEX idx_canvases_canvas_id ON canvases(canvas_id);
```

说明：

- `relative_path` 指向磁盘上的 `.graphite` 文件；DB 不存画布字节。
- `UNIQUE (project_id, position)` 保留 `ProjectManifest.canvas_ids` 的有序语义。
- 加载画布时读文件 → `Document::from_bytes` → 校验 `snapshot.id == canvas_id`，并核对 DB 里的版本 / 字节数元数据。

### 5.4 assets / project_assets / canvas_assets

```sql
CREATE TABLE assets (
    hash           TEXT PRIMARY KEY,                  -- 64 位小写 SHA-256 hex
    size_bytes     INTEGER NOT NULL,
    relative_path  TEXT NOT NULL,                     -- assets/<hh>/<hash>
    created_at     INTEGER NOT NULL,
    last_used_at   INTEGER NOT NULL
);

CREATE TABLE project_assets (
    project_id  TEXT NOT NULL,
    hash        TEXT NOT NULL,
    mime        TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    last_used_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, hash, mime),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
    FOREIGN KEY (hash) REFERENCES assets(hash) ON DELETE CASCADE
);
CREATE INDEX idx_project_assets_hash ON project_assets(hash);

CREATE TABLE canvas_assets (
    project_id  TEXT NOT NULL,
    canvas_id   TEXT NOT NULL,
    hash        TEXT NOT NULL,
    PRIMARY KEY (project_id, canvas_id, hash),
    FOREIGN KEY (project_id, canvas_id) REFERENCES canvases(project_id, canvas_id) ON DELETE CASCADE,
    FOREIGN KEY (hash) REFERENCES assets(hash) ON DELETE CASCADE
);
CREATE INDEX idx_canvas_assets_hash ON canvas_assets(hash);
```

- `assets.hash` 全局唯一，体现内容寻址去重；`mime` 放在 `project_assets`，因为同一 hash 在不同项目可有不同 MIME（与当前 `AssetRef` 行为一致）。
- `canvas_assets` 记录引用关系，便于 GC 与"哪些画布用了这个素材"查询；它可由快照内容重建，属于派生数据。

### 5.5 canvas_sync_cursors

```sql
CREATE TABLE canvas_sync_cursors (
    project_id  TEXT NOT NULL,
    canvas_id   TEXT NOT NULL,
    direction   TEXT NOT NULL,                        -- 'pull' | 'push'
    lamport     INTEGER NOT NULL,
    actor       TEXT NOT NULL,                        -- ActorId
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (project_id, canvas_id, direction),
    FOREIGN KEY (project_id, canvas_id) REFERENCES canvases(project_id, canvas_id) ON DELETE CASCADE
);
```

`SyncCursor` 按 `(lamport, actor)` 全序，两个字段都要存。本表由 `SqliteProjectStore::sync_cursor` / `set_sync_cursor` 读写，持久化覆盖 pull / push 两个方向；`SyncEngine::with_cursor_store` 在传统游标同步路径中读取并合并已有进度，写入新游标。`synchronize_vv` 仍以文档快照 / OpLog 中的 VersionVector 为准。

### 5.6 recent_projects

```sql
CREATE TABLE recent_projects (
    id             TEXT PRIMARY KEY,                  -- 记录 ID，可与 ProjectId 相同
    project_id     TEXT,                              -- nullable，兼容目录式旧记录
    name_snapshot  TEXT NOT NULL,
    last_opened    INTEGER NOT NULL,
    backend        TEXT NOT NULL,                     -- 'sqlite' | 'directory'
    locator        TEXT NOT NULL,                     -- project id 或 DB URI / 目录路径
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE SET NULL
);
CREATE INDEX idx_recent_last_opened ON recent_projects(last_opened DESC);
```

对应 `pg_config::RecentProjectRef { id, name, path, last_opened }`；`path` 的语义扩展为 `locator`（DB 模式下为 project id 或 DB URI，目录模式下为旧路径）。DB 成为最近工程的权威来源，JSON 配置中的 `recent_projects` 可在过渡期作为镜像。

### 5.7 可选 metadata 表

```sql
CREATE TABLE project_metadata (
    project_id  TEXT NOT NULL,
    key         TEXT NOT NULL,
    value_json  TEXT NOT NULL,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (project_id, key),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);

CREATE TABLE canvas_metadata (
    project_id  TEXT NOT NULL,
    canvas_id   TEXT NOT NULL,
    key         TEXT NOT NULL,
    value_json  TEXT NOT NULL,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (project_id, canvas_id, key),
    FOREIGN KEY (project_id, canvas_id) REFERENCES canvases(project_id, canvas_id) ON DELETE CASCADE
);
```

为插件 / 应用扩展提供无需改 schema 的键值存储，值用 JSON，遵循版本化与 `serde(default)` 兼容原则。

## 6. 数据模型映射

| 现有类型 | 存储位置 | 映射 |
| --- | --- | --- |
| `ProjectManifest.id/name/format_version/created_at/updated_at` | `projects` 列 | 直接列 |
| `ProjectManifest.canvas_ids` | `canvases.position` | 按 `position` 排序还原有序列表 |
| `ProjectManifest.active_canvas` | `projects.active_canvas_id` | FK，删除画布时置 NULL |
| `DocumentId` / `ProjectId` | `*.id` 列 TEXT | `Display` / `parse` 互转 |
| `DocumentSnapshot` | `.graphite` 文件（磁盘） | `canvases.relative_path` 指向它；版本元数据落列 |
| `AssetRef { hash, mime }` | `assets.hash` + `project_assets.mime` | `put_asset` 的 SHA-256 规则不变 |
| `SyncCursor { lamport, actor }` | `canvas_sync_cursors` 列 | `(lamport, actor)` 一起存 |
| `ChangeSet` | 不落库 | 云同步瞬时数据，`pg_storage::sync_engine` 继续使用 |
| `RecentProjectRef` | `recent_projects` | `path` → `locator` + `backend` |

不持久化说明（沿用现有快照行为）：

- `transaction_events` / `undone`：撤销栈不跨重启保存，加载后为空。
- `local_actor`：加载画布后由 `AppState` 重新设置为当前 actor。
- `pending_edits`：`#[serde(skip)]`，只为运行时跨 crate 交接使用。
- `spatial`：派生索引，加载时由 `DocumentSnapshot::into_document` 重建。

## 7. API 设计 [已实现]

> 实现位于 `pg-storage::sqlite_store::SqliteProjectStore` 与 `sqlite_schema::open_and_migrate`（`SCHEMA_VERSION = 1`），并在伪签名基础上补充了 `import_directory_project` / `export_directory_project` / `create_folder_with_canvas` / `open_folder` 与最近工程读写。以下签名与实际 API 对齐，错误类型统一为 `pg_error::AppAppResult<T>`。

新增 `SqliteProjectStore`，保持与 `ProjectStore` 同构，便于 `AppState` 最小改动切换：

```rust
#[derive(Debug, Clone)]
pub struct SqliteProjectStore {
    db_path: PathBuf,
    projects_root: PathBuf,
}

impl SqliteProjectStore {
    pub fn open(db_path: impl Into<PathBuf>, projects_root: impl Into<PathBuf>) -> Result<Self>;
    pub fn migrate(&mut self) -> AppResult<()>;

    pub fn create(&mut self, name: impl Into<String>) -> AppResult<ProjectManifest>;
    pub fn open_project(&self, id: ProjectId) -> AppResult<ProjectManifest>;
    pub fn list(&self) -> AppResult<Vec<ProjectManifest>>;
    pub fn save_manifest(&mut self, manifest: &ProjectManifest) -> AppResult<()>;

    pub fn add_canvas(&mut self, project: ProjectId, doc: &Document) -> AppResult<ProjectManifest>;
    pub fn load_canvas(&self, project: ProjectId, canvas: DocumentId) -> AppResult<Document>;
    pub fn save_canvas(&mut self, project: ProjectId, doc: &Document) -> AppResult<()>;
    pub fn remove_canvas(&mut self, project: ProjectId, canvas: DocumentId) -> AppResult<ProjectManifest>;

    pub fn put_asset(&self, project: ProjectId, mime: impl AsRef<str>, bytes: &[u8]) -> AppResult<AssetRef>;
    pub fn get_asset(&self, project: ProjectId, reference: &AssetRef) -> AppResult<Vec<u8>>;

    pub fn sync_cursor(
        &self,
        project: ProjectId,
        canvas: DocumentId,
        direction: SyncCursorDirection,
    ) -> AppResult<Option<SyncCursor>>;
    pub fn set_sync_cursor(
        &self,
        project: ProjectId,
        canvas: DocumentId,
        direction: SyncCursorDirection,
        cursor: SyncCursor,
    ) -> AppResult<()>;
}
```

同步引擎通过可选游标存储接入同一数据：

```rust
pub trait SyncCursorStore {
    fn sync_cursor(
        &self,
        document: DocumentId,
        direction: SyncCursorDirection,
    ) -> AppResult<Option<SyncCursor>>;
    fn set_sync_cursor(
        &self,
        document: DocumentId,
        direction: SyncCursorDirection,
        cursor: SyncCursor,
    ) -> AppResult<()>;
}

impl SyncEngine<'_> {
    pub fn with_cursor_store(
        store: &mut dyn DocumentStore,
        cursors: &dyn SyncCursorStore,
    ) -> Self;
}
```

每个方法的 SQL 事务步骤要点：

- `create`：插入 `projects`；`recent_projects` 记一条；提交。不写画布（由调用方随后 `add_canvas`）。
- `open_project`：查 `projects` + `ORDER BY position` 的 `canvases`；重建 `ProjectManifest`；更新 `recent_projects.last_opened`。
- `list`：`SELECT ... ORDER BY updated_at DESC`，不读文件。
- `save_manifest`：事务内校验全部 canvas id 存在、active 在集合内；更新 name/timestamp/active，并按 `canvas_ids` 顺序重排 `position`（先临时偏移避免唯一约束冲突）。
- `add_canvas`：先用现有 `FileSystemStore`/`Document::to_binary` 写 `.graphite` 文件；再事务内插入 `canvases` 行、设 active、更新项目时间；失败则删刚写的文件。
- `load_canvas`：查路径与元数据 → 读文件 → `Document::from_bytes` → 校验 id 与版本。
- `save_canvas`：先写临时文件再原子替换；成功后事务更新 `byte_size`/版本元数据/时间。
- `remove_canvas`：事务标记 / 删除 `canvases` 行、压缩 `position`、重选 active；提交后删文件（若删文件失败留待 GC）。
- `put_asset`：计算 SHA-256 → 若 `assets` 无记录则写 `assets/<hh>/<hash>` → 事务 upsert `assets` 与 `project_assets`。
- `get_asset`：校验 `project_assets` 关联 → 按 hash 读文件（忽略 MIME，与现有行为一致）。
- `list_assets(project)`：列出工程关联的全部素材，含 MIME、大小和引用它的画布 ID。
- `record_canvas_assets(project, canvas, hashes)`：按画布快照重建 `canvas_assets` 派生引用（保存画布时调用）。
- `orphan_assets()`：报告未被任何工程引用的素材文件，**只读、不自动删除**。`AssetKind::from_mime` 把 MIME 分为图片 / 视频 / 音频 / 其他，供资源面板分类显示。

`AssetStore` 新增可选的 `mimes` 映射（`serde(default)`）。读取画布仍要求当前容器和快照版本。视频 / 音频节点用 `RenderDescriptor::Video` / `Audio` 表达，只保存内容哈希和 MIME；解码播放由宿主提供，画布绘制封面与占位标记。

保留 `FileSystemStore` 实现 `DocumentStore` trait，供 `SyncEngine` 与其他调用方继续使用；`SqliteProjectStore` 不替代 `DocumentStore`。

## 8. 事务与一致性

- **磁盘先行，DB 后提交**：画布 / 素材字节先写磁盘成功，再提交 DB 元数据；DB 提交失败则清理刚写的文件。这样 DB 中出现的路径一定对应已存在的字节文件。
- **删除相反**：DB 事务先移除引用 / 标记删除，提交后再删磁盘文件；残留文件由 GC 处理。
- **自动备份**：`AutosaveStore` 把脏画布定期写入 `graphite-documents/recovery/<project>/<canvas>.graphite`（原子写 + `sync_all`），桌面文件夹项目的快照目录见开头说明。恢复时为副本分配新的画布 ID，已有目标文件不会被覆盖。损坏快照在 `load_recovery` 时拒绝。扫描磁盘中未被 DB 引用的素材文件进入孤儿报告（不自动删除，先提示用户）。
- `SyncEngine`：当前顺序是"先推云、后本地保存"，依赖事件 ID 去重保证幂等；DB 事务不假设网络恰好一次。`with_cursor_store` 在传统游标同步中读取并合并持久化 pull 游标，保存 push / pull 游标；VV 路径仍由文档 VersionVector 决定增量。
- **WAL + busy_timeout**：单连接假设下主要防外部进程并发读取；`busy_timeout = 5000` 避免瞬时锁争用报错。

## 9. 版本检查与离线迁移

DB schema 版本与业务格式版本相互独立：

| 版本 | 含义 |
| --- | --- |
| `schema_meta.schema_version` | SQLite 表结构版本，从 1 开始 |
| `ProjectManifest::format_version` | 项目清单格式版本，当前 1 |
| `BINARY_VERSION` / `DocumentSnapshot::FORMAT_VERSION` | 当前容器版本为 **5**，快照版本为 **4**。拒绝 5/3、4/2、未来版本和版本错配，SQLite 中的画布登记也要核对这两项 |
| `Document.schema_version` | 组件 schema 版本 |

应用级 `graphite.db` 和工程 `.graphite/project.db` 共用 [`open_and_migrate`](../crates/pg-storage/src/sqlite_schema.rs)。`user_version` 为 0 且主库没有任何对象时，程序在同一事务内建表并记录版本 1。已有库要求 `PRAGMA user_version` 和 `schema_meta.schema_version` 均为 1。非空无版本库、旧版本、未来版本和元数据版本不符的库均拒绝打开，不为其建表、更改日志模式或执行原地升级。

[目录导入与导出](../crates/pg-storage/src/sqlite_store.rs)仅处理当前格式。读写前核验画布，保留有效文件的原始字节。不要用导入、导出或重建索引转换旧画布。

- `RecentProjectRef.path`：目录模式下仍是目录路径；SQLite 模式下解释为 project id 或 DB locator，由 `backend` 字段区分。

**普通画布与工程的离线转换** 使用本机 `offline-tools` 包中的 `transfer.py`。先停写，保留原件和可恢复备份。在包目录中将 `$Source` 指向独立副本，可选单个画布、仅含画布的目录或完整工程。`$Destination` 须为与来源不重叠的全新路径，父目录已存在，单文件保留 `.graphite` 扩展名。

~~~powershell
python -I -B ./transfer.py check $Source
if ($LASTEXITCODE -ne 0) { throw '来源预检失败' }
python -I -B ./transfer.py convert $Source $Destination
if ($LASTEXITCODE -ne 0) { throw '转换失败，保留现场' }
python -I -B ./transfer.py verify $Source $Destination
if ($LASTEXITCODE -ne 0) { throw '结果复核失败' }
~~~

核对文件数量、内容、恢复副本、工程登记和资源关联。任何失败或未核对项都须保留现场并停止切换。已有公司总览使用[公司专用离线流程](17-COMPANY-PILOT.md#旧数据的两条迁移路径)，不要单独转换其画布。

## 10. 并发、备份与运维

- 当前 `AppState::project_store` 在单一 UI 线程使用；`SqliteProjectStore` 持单个 `Connection`，`Clone` 时用共享句柄（未来可换连接池）。
- 备份必须包含：SQLite DB 文件 + `projects.root_path` 下所有被引用的项目目录。只备份 DB 会丢失画布与素材字节。
- 完整性校验：定期比较 DB 中的 `relative_path`/`byte_size` 与磁盘文件；缺失或大小不符记为损坏。
- 错误约定：沿用 `AppResult<_>`；未来接入 `pg_error::AppError` 时统一映射 `StorageIoError` / `ProjectCorrupted`。
- DB 文件损坏时不静默重建，提示用户从备份恢复。

## 11. 测试策略 [已实现 + 设计中]

> `sqlite_schema` 和 `sqlite_store` 使用内存库和临时目录验证初始化、重开、拒绝路径及读写。

- `rusqlite` 用 `:memory:` 连接跑 schema 与 CRUD 单测；用临时目录放画布 / 素材文件。
- 覆盖：`create → add_canvas → save/load → remove_canvas`、manifest 顺序与 active 回退、素材 hash 去重与 MIME 区分、事务失败回滚（不留下半写入状态）。
- 版本拒绝用例比对主文件 SHA-256 和目录内容，另查未合并的 WAL 是否原样保留。
- 目录导入 / 导出：构造 v1 目录工程，导入后元数据一致，导出后当前格式可再次导入。
- 完整性校验：删除 / 篡改磁盘文件后能报告损坏。

## 12. 风险与后续批次

风险：

- DB 与文件系统双写，顺序错误会导致悬空引用；必须严格遵循"文件先、DB 后"。
- 路径使用相对路径提升可移植性，但项目目录被手工移动后需重新定位 root。
- 跨项目素材去重依赖 hash 全局唯一；MIME 差异要按 `(project, hash, mime)` 处理。

实施状态（按原建议顺序核对代码后更新）：

1. [已实现] `rusqlite`（bundled）workspace 依赖与 `SqliteProjectStore`，空库初始化与版本检查（`open_and_migrate`，`SCHEMA_VERSION = 1`）与 CRUD 单测。
2. [已实现] 目录导入 / 导出（`import_directory_project` / `export_directory_project`）；磁盘完整性校验工具仍属 [设计中]。
3. [已实现] 工程切换 UI：最近工程列表读 `recent_projects` 表（`workspace/home_projects.rs`），首页项目与画布管理已接入。
4. [已实现] `AppState` 持有磁盘 SQLite `SqliteProjectStore`（`project_store` 字段），默认落盘到 `<配置目录>/graphite.db`（`GRAPHITE_CONFIG_DIR` 优先），文件夹工程经 `open_folder` / `create_folder_with_canvas` 兼容接入。
5. [已实现] `canvas_sync_cursors` 通过 `SqliteProjectStore::sync_cursor` / `set_sync_cursor` 读写，`SyncEngine::with_cursor_store` 在传统游标同步中持久化 pull / push 游标；`synchronize_vv` 保持 VersionVector 路径不变。

剩余工作 [设计中]：

- 错误类型统一：`SqliteProjectStore` 当前返回 `AppResult<_>`，应接入 `pg_error::AppError`（见第 10 节）。
- 磁盘完整性校验（文件缺失 / 篡改报告损坏）。
- 按第 11 节补齐测试覆盖（事务回滚、素材去重）。
