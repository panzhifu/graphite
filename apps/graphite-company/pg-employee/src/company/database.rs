use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};

use super::{Company, db_error, import};
use crate::roster;

const VERSION: i64 = 2;
const PILOT_DIR: &str = "agent-company/pilot/v2";
const FILE_NAME: &str = "agent_company.db";

impl Company {
    pub fn open() -> Result<Self, String> {
        let root = std::env::var_os("GRAPHITE_CONFIG_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(pg_config::FileConfigStore::default_directory);
        if !roster::local_root(&root) {
            return Err("GRAPHITE_CONFIG_DIR 须为本地目录".into());
        }
        let home = roster::resolve_with(|candidate| {
            candidate.is_dir()
                && candidate.canonicalize().is_ok_and(|home| {
                    root.join(PILOT_DIR)
                        .join(home_key(&home))
                        .join(FILE_NAME)
                        .is_file()
                })
        })?;
        Self::open_at(&home, &root)
    }

    /// 唯一的建库入口。只在目标文件不存在时读取原始人事资料。
    pub fn open_at(home: &Path, config_root: &Path) -> Result<Self, String> {
        if !roster::local_root(home) || !roster::local_root(config_root) {
            return Err("请指定本地 Home 和独立的配置目录".into());
        }
        let home = home
            .canonicalize()
            .map_err(|e| format!("无法定位 Home，{e}"))?;
        if !home.is_dir() || !roster::local_root(&home) {
            return Err("Home 须为本地目录".into());
        }
        let home_key = home_key(&home);
        let dir = pilot_dir(&home, config_root, &home_key)?;
        let path = dir.join(FILE_NAME);
        let company = Self {
            home,
            path,
            home_key,
        };
        match roster::local_metadata(&company.path) {
            Err(e) if e.kind() == ErrorKind::NotFound => company.initialize(&dir)?,
            Err(e) => return Err(io_error(e)),
            Ok(_) => {}
        }
        company.connection()?;
        Ok(company)
    }

    fn initialize(&self, dir: &Path) -> Result<(), String> {
        let temp = tempfile::NamedTempFile::new_in(dir)
            .map_err(io_error)?
            .into_temp_path();
        let mut conn = connect(&temp)?;
        let tx = conn.transaction().map_err(db_error)?;
        tx.execute_batch(import::SCHEMA).map_err(db_error)?;
        import::copy_home(&tx, &self.home)?;
        crate::memory::init(&tx)?;
        tx.execute(
            "INSERT INTO pilot_meta (schema_version, home_key) VALUES (?1, ?2)",
            (VERSION, &self.home_key),
        )
        .map_err(db_error)?;
        tx.pragma_update(None, "user_version", VERSION)
            .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        conn.close().map_err(|(_, error)| db_error(error))?;

        // 并发首启只有一个发布者，其余进程只打开并核对已发布的完整库。
        match temp.persist_noclobber(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(io_error(e.error)),
        }
    }

    pub(crate) fn connection(&self) -> Result<Connection, String> {
        let dir = self.path.parent().ok_or("试用库路径无效")?;
        if dir.canonicalize().map_err(io_error)? != dir {
            return Err("公司试用目录已变更，请核对配置目录和目录链接".into());
        }
        let meta = roster::local_metadata(&self.path).map_err(io_error)?;
        if !meta.is_file() || meta.len() == 0 {
            return Err("试用库文件无效，已停止打开以保留原数据".into());
        }
        let conn = connect(&self.path)?;
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(db_error)?;
        if version != VERSION {
            return Err(format!(
                "不支持的公司试用库版本 {version}，请核对配置目录和应用版本"
            ));
        }
        let matched: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pilot_meta WHERE schema_version=?1 AND home_key=?2)",
                (VERSION, &self.home_key),
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if !matched {
            return Err("试用库与当前 Home 不匹配，已停止打开".into());
        }
        Ok(conn)
    }
}

fn connect(path: &Path) -> Result<Connection, String> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn = Connection::open_with_flags(path, flags).map_err(db_error)?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(db_error)?;
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(db_error)?;
    conn.pragma_update(None, "trusted_schema", false)
        .map_err(db_error)?;
    Ok(conn)
}

fn home_key(canonical: &Path) -> String {
    let key = canonical.as_os_str().as_encoded_bytes();
    format!("{:x}", Sha256::digest(key))
}

fn pilot_dir(home: &Path, root: &Path, key: &str) -> Result<PathBuf, String> {
    // 先解析已有祖先，再逐级创建，避免通过配置目录的链接写进 Home。
    let absolute = std::path::absolute(root).map_err(io_error)?;
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    while !existing.try_exists().map_err(io_error)? {
        missing.push(existing.file_name().ok_or("配置目录路径无效")?);
        existing = existing.parent().ok_or("找不到配置目录的上级目录")?;
    }
    let mut dir = existing.canonicalize().map_err(io_error)?;
    if !roster::local_root(&dir)
        || dir.starts_with(home)
        || dir
            .ancestors()
            .any(|d| d.join("organization/team.toml").is_file())
    {
        return Err("请将 GRAPHITE_CONFIG_DIR 设为 Home 外的本地目录".into());
    }
    for part in missing
        .into_iter()
        .rev()
        .chain(Path::new(PILOT_DIR).iter())
        .chain([key.as_ref()])
    {
        dir.push(part);
        if dir == home {
            return Err("公司试用目录与 Home 重合".into());
        }
        if !dir.try_exists().map_err(io_error)?
            && let Err(e) = fs::create_dir(&dir)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(io_error(e));
        }
        roster::check_dir(&dir).map_err(io_error)?;
    }
    Ok(dir)
}

fn io_error(error: io::Error) -> String {
    format!("无法访问公司试用库，请检查 GRAPHITE_CONFIG_DIR 和目录权限，{error}")
}
