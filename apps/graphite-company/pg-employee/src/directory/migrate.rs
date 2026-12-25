use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use graphite_company_model::{
    CompanyContent, EMPLOYEE_NODE_VERSION, EmployeeId, EmployeeNode, EmployeeTag,
};
use pg_model::CommandEngine;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use sha2::{Digest, Sha256};

mod legacy;
mod prepare;

use legacy::read_legacy;
use prepare::{
    ensure_roster_meta, load_seed, merge_meta, read_avatar, read_reviews, supplement_node,
};

use super::store::{self, ACTOR_ID};
use super::validate::validate_meta;
use super::{DirectoryError, EmployeeDirectory, KEY_MIGRATED_AT, KEY_MIGRATION_BACKUP};
use crate::roster::{self, team::Team};

const VERSION: i64 = 2;
const PILOT_DIR: &str = "agent-company/pilot/v2";
const FILE_NAME: &str = "agent_company.db";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MigrationReport {
    pub migrated: bool,
    pub already_migrated: bool,
    pub v2_database: Option<String>,
    pub backup_path: Option<String>,
    pub migrated_at: Option<i64>,
    pub imported: usize,
    pub supplemented: usize,
    pub skipped: usize,
    pub total: usize,
    pub supplemented_ids: Vec<String>,
    pub sources: BTreeMap<String, String>,
}

fn home_key(canonical: &Path) -> String {
    let key = canonical.as_os_str().as_encoded_bytes();
    format!("{:x}", Sha256::digest(key))
}

fn default_v2_path(config_root: &Path, home: &Path) -> Result<PathBuf, DirectoryError> {
    let canonical = home
        .canonicalize()
        .map_err(|e| DirectoryError::Io(format!("无法定位 Home，{e}")))?;
    Ok(config_root
        .join(PILOT_DIR)
        .join(home_key(&canonical))
        .join(FILE_NAME))
}

fn resolve_home_for(
    config_root: &Path,
    explicit: Option<&Path>,
) -> Result<PathBuf, DirectoryError> {
    if let Some(home) = explicit {
        if !roster::local_root(home) {
            return Err(DirectoryError::Invalid("Home 须为本地目录".into()));
        }
        return home
            .canonicalize()
            .map_err(|e| DirectoryError::Io(format!("无法定位 Home，{e}")));
    }
    let with_v2 = roster::resolve_with(|candidate| {
        candidate.is_dir()
            && candidate
                .canonicalize()
                .is_ok_and(|home| default_v2_path(config_root, &home).is_ok_and(|p| p.is_file()))
    });
    match with_v2 {
        Ok(home) => home
            .canonicalize()
            .map_err(|e| DirectoryError::Io(format!("无法定位 Home，{e}"))),
        Err(error) => roster::resolve_home()
            .map_err(|_| DirectoryError::Invalid(error))
            .and_then(|home| {
                home.canonicalize()
                    .map_err(|e| DirectoryError::Io(format!("无法定位 Home，{e}")))
            }),
    }
}

fn open_v2(path: &Path) -> Result<Connection, DirectoryError> {
    let meta = roster::local_metadata(path)
        .map_err(|e| DirectoryError::Corrupt(format!("无法读取 v2 试用库，{e}")))?;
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
    roster::check_dir(parent).map_err(|e| DirectoryError::Io(format!("v2 备份目录无效，{e}")))?;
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
        let _ = fs::remove_file(&target);
        return Err(DirectoryError::Storage(
            "v2 备份文件为空，已中止迁移".into(),
        ));
    }
    Ok(target)
}

impl EmployeeDirectory {
    /// 首次打开目录时调用：已迁移则直接返回，未迁移时幂等迁移 v2 并补建名册员工。
    pub fn ensure_migrated(&self) -> Result<MigrationReport, DirectoryError> {
        self.ensure_migrated_with_home(None)
    }

    pub fn ensure_migrated_with_home(
        &self,
        home: Option<&Path>,
    ) -> Result<MigrationReport, DirectoryError> {
        let conn = store::open_pointer_db(self.pointer_database())?;
        if store::pointer_get(&conn, KEY_MIGRATED_AT)?.is_some() {
            drop(conn);
            return self.migrate_legacy_v2_with_home(None, home);
        }
        drop(conn);
        self.migrate_legacy_v2_with_home(None, home)
    }

    pub fn migrate_legacy_v2(
        &self,
        v2_db: Option<&Path>,
    ) -> Result<MigrationReport, DirectoryError> {
        let home = resolve_home_for(self.config_root(), None)?;
        self.migrate_legacy_v2_with_home(v2_db, Some(&home))
    }

    pub fn migrate_legacy_v2_with_home(
        &self,
        v2_db: Option<&Path>,
        home: Option<&Path>,
    ) -> Result<MigrationReport, DirectoryError> {
        let conn = store::open_pointer_db(self.pointer_database())?;
        if let Some(raw) = store::pointer_get(&conn, KEY_MIGRATED_AT)? {
            let migrated_at = raw.parse::<i64>().ok();
            let backup =
                store::pointer_get(&conn, KEY_MIGRATION_BACKUP)?.filter(|value| !value.is_empty());
            let snapshot = super::store::load_parsed(self)?.snapshot;
            let total = snapshot.employees.len();
            let mut sources = BTreeMap::new();
            for node in &snapshot.employees {
                sources.insert(node.employee_id.to_string(), "existing".to_owned());
            }
            return Ok(MigrationReport {
                migrated: false,
                already_migrated: true,
                v2_database: v2_db.map(|p| p.display().to_string()),
                backup_path: backup,
                migrated_at,
                imported: 0,
                supplemented: 0,
                skipped: total,
                total,
                supplemented_ids: Vec::new(),
                sources,
            });
        }
        let home = resolve_home_for(self.config_root(), home)?;
        let selected = match v2_db {
            Some(path) => {
                let meta = roster::local_metadata(path).map_err(|_| {
                    DirectoryError::NotFound(format!("找不到 v2 试用库 {}", path.display()))
                })?;
                if !meta.is_file() {
                    return Err(DirectoryError::Invalid("v2 试用库须为普通文件".into()));
                }
                Some(path.to_path_buf())
            }
            None => {
                let path = default_v2_path(self.config_root(), &home)?;
                match roster::local_metadata(&path) {
                    Ok(meta) if meta.is_file() => Some(path),
                    Ok(_) => {
                        return Err(DirectoryError::Corrupt(format!(
                            "v2 试用库路径不是普通文件：{}",
                            path.display()
                        )));
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => None,
                    Err(error) => {
                        return Err(DirectoryError::Io(format!("无法访问 v2 试用库，{error}")));
                    }
                }
            }
        };
        let (legacy, backup) = if let Some(path) = &selected {
            let conn = open_v2(path)?;
            validate_v2(&conn, &home)?;
            drop(conn);
            let backup = backup_v2(path)?;
            let conn = open_v2(path)?;
            let data = read_legacy(&conn)?;
            drop(conn);
            (Some(data), Some(backup))
        } else {
            (None, None)
        };

        let loaded = store::load_loaded(self)?;
        let baseline = loaded.doc.change_count();
        let parsed = store::parse_document(&loaded.doc)?;
        let existing_meta = parsed.snapshot.meta.clone();
        let mut final_meta = existing_meta.clone();
        let (dept_map, tag_map) = if let Some(data) = &legacy {
            let (merged, maps) =
                merge_meta(&existing_meta, &data.meta).map_err(DirectoryError::Invalid)?;
            final_meta = merged;
            (maps.departments, maps.tags)
        } else {
            (HashMap::new(), HashMap::new())
        };
        let seed = load_seed(&home)?;
        let mut team = Team::read(&home).map_err(DirectoryError::Corrupt)?;
        let home_reviews = read_reviews(&home, &mut team)?;
        ensure_roster_meta(&mut final_meta, &team, &seed)?;

        let mut existing_ids: BTreeSet<EmployeeId> = parsed
            .snapshot
            .employees
            .iter()
            .map(|node| node.employee_id.clone())
            .collect();
        let mut sources: BTreeMap<String, String> = existing_ids
            .iter()
            .map(|id| (id.to_string(), "existing".to_owned()))
            .collect();
        let mut new_nodes: Vec<EmployeeNode> = Vec::new();
        let mut imported = 0_usize;
        let mut supplemented = 0_usize;
        let mut skipped = 0_usize;
        let mut supplemented_ids = Vec::new();
        let mut legacy_ids: BTreeSet<EmployeeId> = BTreeSet::new();

        if let Some(data) = &legacy {
            for (id, employee) in &data.employees {
                legacy_ids.insert(id.clone());
                if existing_ids.contains(id) {
                    skipped += 1;
                    continue;
                }
                let mut profile = employee.profile.clone();
                if let Some(department) = &profile.department {
                    let mapped = dept_map
                        .get(&department.id)
                        .copied()
                        .unwrap_or(department.id);
                    let name = final_meta
                        .departments
                        .iter()
                        .find(|item| item.id == mapped)
                        .map(|item| item.name.clone())
                        .unwrap_or_else(|| department.name.clone());
                    profile.department =
                        Some(graphite_company_model::DepartmentRef { id: mapped, name });
                }
                let mut tags = Vec::new();
                for (old_id, kind, evidence) in &employee.tags {
                    let mapped = tag_map.get(old_id).copied().unwrap_or(*old_id);
                    if let Some(tag) = final_meta
                        .tag_dictionary
                        .iter()
                        .find(|tag| tag.id == mapped)
                    {
                        tags.push(EmployeeTag {
                            tag_id: tag.id,
                            name: tag.name.clone(),
                            description: tag.description.clone(),
                            kind: *kind,
                            evidence: evidence.clone(),
                        });
                    }
                }
                tags.sort_by_key(|tag| tag.tag_id);
                new_nodes.push(EmployeeNode {
                    schema_version: EMPLOYEE_NODE_VERSION,
                    employee_id: id.clone(),
                    profile,
                    tags,
                    memories: employee.memories.clone(),
                    reviews: employee.reviews.clone(),
                    avatar: None,
                });
                existing_ids.insert(id.clone());
                sources.insert(id.to_string(), "v2".into());
                imported += 1;
            }
        }
        for (id, person) in &team.people {
            let Ok(employee_id) = EmployeeId::parse(id) else {
                continue;
            };
            if existing_ids.contains(&employee_id) {
                if !legacy_ids.contains(&employee_id)
                    && parsed.snapshot.employee(&employee_id).is_some()
                {
                    skipped += 1;
                }
                continue;
            }
            let node = supplement_node(
                &mut final_meta,
                &team,
                &seed,
                &employee_id,
                person,
                &home_reviews,
            )?;
            new_nodes.push(node);
            existing_ids.insert(employee_id.clone());
            sources.insert(employee_id.to_string(), "roster".into());
            supplemented_ids.push(employee_id.to_string());
            supplemented += 1;
        }
        validate_meta(&final_meta).map_err(DirectoryError::Invalid)?;

        let mut engine = CommandEngine::new(loaded.doc.clone());
        engine.set_local_actor(ACTOR_ID);
        let mut changed = false;
        if final_meta != existing_meta {
            let node_id = parsed.meta_binding.node_id;
            let version = engine.version_of(node_id);
            store::set_content(
                &mut engine,
                node_id,
                version,
                CompanyContent::Organization(Box::new(final_meta.clone())),
            )?;
            changed = true;
        }
        let mut avatar_cache: HashMap<EmployeeId, Option<Vec<u8>>> = HashMap::new();
        for mut node in new_nodes {
            if let Some(bytes) = avatar_cache
                .entry(node.employee_id.clone())
                .or_insert_with(|| read_avatar(&home, &node.employee_id))
                .clone()
            {
                node.avatar = Some(engine.put_asset("model/gltf-binary", &bytes));
            }
            store::add_content(&mut engine, CompanyContent::Employee(Box::new(node)))?;
            changed = true;
        }
        let document = store::finish_engine(engine);
        if changed || document.change_count() != baseline {
            store::save_changed_document(self, &loaded, baseline, &document)?;
        }
        let now = super::now_secs();
        let backup_text = backup
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        store::pointer_set_many(
            &conn,
            &[
                (KEY_MIGRATED_AT, &now.to_string()),
                (KEY_MIGRATION_BACKUP, &backup_text),
            ],
        )?;
        let total = existing_ids.len();
        Ok(MigrationReport {
            migrated: true,
            already_migrated: false,
            v2_database: selected.as_ref().map(|p| p.display().to_string()),
            backup_path: backup.as_ref().map(|p| p.display().to_string()),
            migrated_at: Some(now),
            imported,
            supplemented,
            skipped,
            total,
            supplemented_ids,
            sources,
        })
    }
}
