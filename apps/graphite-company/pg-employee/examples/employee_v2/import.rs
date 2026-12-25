use pg_employee::directory::{DirectoryError, EmployeeDirectory, MigrationReport};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "legacy.rs"]
mod legacy;

const VERSION: i64 = 2;

fn home_key(canonical: &Path) -> String {
    let key = canonical.as_os_str().as_encoded_bytes();
    format!("{:x}", Sha256::digest(key))
}

fn local_metadata(path: &Path) -> Result<fs::Metadata, DirectoryError> {
    let meta = fs::symlink_metadata(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            DirectoryError::NotFound(format!("找不到 v2 试用库 {}", path.display()))
        }
        _ => DirectoryError::Io(format!("无法读取路径 {}，{error}", path.display())),
    })?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(DirectoryError::Invalid("不能使用目录联接或链接".into()));
        }
    }
    if meta.is_symlink() {
        return Err(DirectoryError::Invalid("不能使用链接".into()));
    }
    Ok(meta)
}

fn open_v2(path: &Path) -> Result<Connection, DirectoryError> {
    let meta = local_metadata(path)?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(DirectoryError::Corrupt(
            "v2 试用库文件无效，已停止打开以保留原数据".into(),
        ));
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|e| DirectoryError::Corrupt(format!("无法打开 v2 试用库，{e}")))?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|e| DirectoryError::Corrupt(format!("设置 v2 试用库等待超时失败，{e}")))?;
    conn.pragma_update(None, "trusted_schema", false)
        .map_err(|e| DirectoryError::Corrupt(format!("设置 v2 试用库选项失败，{e}")))?;
    Ok(conn)
}

fn validate_v2(conn: &Connection, expected_home: &Path) -> Result<(), DirectoryError> {
    let corrupt = |e: rusqlite::Error| DirectoryError::Corrupt(format!("v2 试用库数据无效，{e}"));
    let check: String = conn
        .pragma_query_value(None, "integrity_check", |row| row.get(0))
        .map_err(corrupt)?;
    if check != "ok" {
        return Err(DirectoryError::Corrupt(format!(
            "v2 完整性检查失败，{check}"
        )));
    }
    let mut stmt = conn.prepare("PRAGMA foreign_key_check").map_err(corrupt)?;
    if let Some(row) = stmt.query([]).map_err(corrupt)?.next().map_err(corrupt)? {
        let table: String = row.get(0).map_err(corrupt)?;
        let key: Option<i64> = row.get(1).map_err(corrupt)?;
        return Err(DirectoryError::Corrupt(format!(
            "v2 表 {table} 行 {key:?} 外键引用无效"
        )));
    }
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(corrupt)?;
    if version != VERSION {
        return Err(DirectoryError::Corrupt(format!(
            "不支持的公司试用库版本 {version}，当前支持 {VERSION}"
        )));
    }
    let (schema, stored_key): (i64, String) = conn
        .query_row(
            "SELECT schema_version, home_key FROM pilot_meta WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(corrupt)?;
    if schema != VERSION {
        return Err(DirectoryError::Corrupt(format!(
            "v2 试用库记录版本 {schema} 不受支持"
        )));
    }
    let canonical = expected_home
        .canonicalize()
        .map_err(|e| DirectoryError::Io(format!("无法定位 Home，{e}")))?;
    if stored_key != home_key(&canonical) {
        return Err(DirectoryError::Corrupt(
            "v2 试用库与当前 Home 不匹配，已停止迁移".into(),
        ));
    }
    Ok(())
}

fn backup_path_for(db: &Path) -> Result<PathBuf, DirectoryError> {
    let parent = db
        .parent()
        .ok_or_else(|| DirectoryError::Invalid("v2 试用库路径无效".into()))?;
    if !local_metadata(parent)?.is_dir() {
        return Err(DirectoryError::Invalid("备份目录无效".into()));
    }
    let stem = db
        .file_stem()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| DirectoryError::Invalid("v2 试用库文件名无效".into()))?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    for attempt in 0..1000_u32 {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let candidate = parent.join(format!("{stem}.backup-{millis}{suffix}.db"));
        if !candidate
            .try_exists()
            .map_err(|e| DirectoryError::Io(e.to_string()))?
        {
            return Ok(candidate);
        }
    }
    Err(DirectoryError::Io("无法生成不重复的备份文件名".into()))
}

fn backup_v2(path: &Path) -> Result<PathBuf, DirectoryError> {
    let target = backup_path_for(path)?;
    let target_text = target
        .to_str()
        .ok_or_else(|| DirectoryError::Invalid("v2 备份路径须为 UTF-8".into()))?;
    let conn = open_v2(path)?;
    conn.execute("VACUUM INTO ?1", [target_text])
        .map_err(|e| DirectoryError::Storage(format!("v2 备份失败，已中止迁移，{e}")))?;
    drop(conn);
    let size = fs::metadata(&target)
        .map_err(|e| DirectoryError::Storage(format!("无法核对 v2 备份文件，{e}")))?
        .len();
    if size == 0 {
        return Err(DirectoryError::Storage(
            "v2 备份文件为空，已中止迁移".into(),
        ));
    }
    Ok(target)
}

const TABLES: &[(&str, &str)] = &[
    (
        "pilot_meta",
        "singleton schema_version home_key imported_at",
    ),
    ("organization", "singleton root"),
    ("departments", "id name parent_id"),
    ("roles", "id department_id title"),
    (
        "employees",
        "id name kind status department_id direction acting manager_id start_date",
    ),
    ("employee_roles", "employee_id role_id position"),
    ("skills", "id label"),
    ("employee_skills", "employee_id skill_id position"),
    (
        "appointments",
        "employee_id role reports_to status start_date end_date review limits",
    ),
    (
        "reviews",
        "employee_id role start_date task source_file original_json",
    ),
    ("tags", "id name name_key description"),
    ("employee_tags", "employee_id tag_id kind evidence"),
    ("tag_targets", "target_type target_id title"),
    ("target_tags", "target_type target_id tag_id"),
    ("archived_projects", "project archived_at"),
    (
        "memories",
        "id employee_id project module summary evidence status created_at superseded_at superseded_by",
    ),
];

fn inventory(conn: &Connection) -> Result<BTreeMap<String, usize>, DirectoryError> {
    let db = |e| DirectoryError::Corrupt(format!("无法清点 v2 表，{e}"));
    let mut counts = BTreeMap::new();
    let mut tables = conn
        .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*'")
        .map_err(db)?;
    for table in tables
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(db)?
    {
        let name = table.map_err(db)?;
        if !TABLES.iter().any(|(t, _)| *t == name) {
            return Err(DirectoryError::Corrupt(format!("无法迁移未识别表 {name}")));
        }
    }
    for &(name, fields) in TABLES {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_xinfo(?1) ORDER BY cid")
            .map_err(db)?;
        let actual = stmt
            .query_map([name], |r| r.get::<_, String>(0))
            .map_err(db)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db)?;
        if actual.join(" ") != fields {
            return Err(DirectoryError::Corrupt(format!(
                "v2 表 {name} 缺失或字段不匹配，{actual:?}"
            )));
        }
        let count = conn
            .query_row(&format!("SELECT count(*) FROM {name}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(db)?;
        counts.insert(
            name.to_owned(),
            usize::try_from(count)
                .map_err(|_| DirectoryError::Corrupt(format!("{name} 记录数超出范围")))?,
        );
    }
    Ok(counts)
}

fn inspect(
    path: &Path,
    home: &Path,
) -> Result<(legacy::LegacyData, BTreeMap<String, usize>), DirectoryError> {
    let conn = open_v2(path)?;
    validate_v2(&conn, home)?;
    let counts = inventory(&conn)?;
    let data = legacy::read_legacy(&conn)?;
    let meta = &data.meta;
    let people = &data.employees;
    for (table, count) in [
        ("pilot_meta", 1),
        ("organization", 1),
        ("employees", people.len()),
        ("departments", meta.departments.len()),
        ("roles", meta.roles.len()),
        ("skills", meta.skill_labels.len()),
        ("tags", meta.tag_dictionary.len()),
        ("tag_targets", meta.legacy_tag_targets.len()),
        ("target_tags", meta.target_tags.len()),
        ("archived_projects", meta.archived_projects.len()),
        (
            "employee_roles",
            people.values().map(|p| p.profile.role_ids.len()).sum(),
        ),
        (
            "employee_skills",
            people.values().map(|p| p.profile.skills.len()).sum(),
        ),
        (
            "appointments",
            people.values().map(|p| p.profile.appointments.len()).sum(),
        ),
        ("reviews", people.values().map(|p| p.reviews.len()).sum()),
        ("employee_tags", people.values().map(|p| p.tags.len()).sum()),
        ("memories", people.values().map(|p| p.memories.len()).sum()),
    ] {
        if counts[table] != count {
            return Err(DirectoryError::Corrupt(format!(
                "v2 表 {table} 应有 {} 项，读取 {count} 项",
                counts[table]
            )));
        }
    }
    Ok((data, counts))
}

pub(crate) fn migrate(
    directory: &EmployeeDirectory,
    path: &Path,
    home: &Path,
) -> Result<MigrationReport, DirectoryError> {
    if let Some(report) = directory.initialization_report()? {
        return Ok(report);
    }
    let source = inspect(path, home)?;
    let backup = backup_v2(path)?;
    let restored = inspect(&backup, home)?;
    if source != restored {
        return Err(DirectoryError::Corrupt(format!(
            "备份内容与原库不一致，{}",
            backup.display()
        )));
    }
    let (data, counts) = restored;
    let mut report = directory.initialize_from_nodes(
        home,
        data.meta,
        data.employees.into_values().collect(),
        &backup,
    )?;
    report.v2_database = Some(path.display().to_string());
    for label in report.sources.values_mut() {
        if label == "snapshot" {
            *label = "v2".into();
        }
    }
    report.source_counts = counts;
    Ok(report)
}
