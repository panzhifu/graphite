use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;

use graphite_company_model::{CompanyContent, CompanyMeta, EmployeeId, EmployeeNode};
use pg_model::CommandEngine;
use serde::Serialize;

mod prepare;

use prepare::{ensure_roster_meta, load_seed, read_avatar, read_reviews, supplement_node};

use super::store::{self, ACTOR_ID};
use super::validate::validate_meta;
use super::{DirectoryError, EmployeeDirectory, KEY_MIGRATED_AT, KEY_MIGRATION_BACKUP};
use crate::roster::{self, team::Team};

const PILOT_DIR: &str = "agent-company/pilot/v2";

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
    pub avatar_errors: Vec<String>,
    pub source_counts: BTreeMap<String, usize>,
    pub sources: BTreeMap<String, String>,
}

pub(super) fn require_fresh_config(root: &Path) -> Result<(), DirectoryError> {
    match roster::local_metadata(&root.join(PILOT_DIR)) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(DirectoryError::Rejected(
            "发现历史试用目录，已停止初始化。请离线备份后用独立工具 employee_v2 迁入新目录".into(),
        )),
        Err(_) => Err(DirectoryError::Io(
            "无法确认历史试用库状态，已停止初始化".into(),
        )),
    }
}

impl EmployeeDirectory {
    pub fn ensure_migrated(&self) -> Result<MigrationReport, DirectoryError> {
        self.ensure_migrated_with_home(None)
    }

    pub fn ensure_migrated_with_home(
        &self,
        home: Option<&Path>,
    ) -> Result<MigrationReport, DirectoryError> {
        self.initialize(home, None)
    }

    /// 仅接收当前版本的组织和员工节点。名册补齐缺少的员工，已有节点不得被覆盖。
    pub fn initialize_from_nodes(
        &self,
        home: &Path,
        meta: CompanyMeta,
        employees: Vec<EmployeeNode>,
        backup: &Path,
    ) -> Result<MigrationReport, DirectoryError> {
        self.initialize(Some(home), Some((meta, employees, backup)))
    }

    pub fn initialization_report(&self) -> Result<Option<MigrationReport>, DirectoryError> {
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
            return Ok(Some(MigrationReport {
                migrated: false,
                already_migrated: true,
                v2_database: None,
                avatar_errors: Vec::new(),
                backup_path: backup,
                migrated_at,
                imported: 0,
                supplemented: 0,
                skipped: total,
                total,
                supplemented_ids: Vec::new(),
                source_counts: BTreeMap::new(),
                sources,
            }));
        }
        Ok(None)
    }

    fn initialize(
        &self,
        home: Option<&Path>,
        seed_nodes: Option<(CompanyMeta, Vec<EmployeeNode>, &Path)>,
    ) -> Result<MigrationReport, DirectoryError> {
        if let Some(report) = self.initialization_report()? {
            return Ok(report);
        }
        let conn = store::open_pointer_db(self.pointer_database())?;
        require_fresh_config(self.config_root())?;
        let home = match home {
            Some(path) if roster::local_root(path) => path.to_path_buf(),
            Some(_) => return Err(DirectoryError::Invalid("须指定本地 Home".into())),
            None => roster::resolve_home().map_err(DirectoryError::Invalid)?,
        };
        let loaded = store::load_loaded(self)?;
        let baseline = loaded.doc.change_count();
        let parsed = store::parse_document(&loaded.doc)?;
        let existing_meta = &parsed.snapshot.meta;
        let (mut final_meta, nodes, backup) = match seed_nodes {
            Some((meta, nodes, backup)) => (meta, nodes, Some(backup)),
            None => (existing_meta.clone(), Vec::new(), None),
        };
        let seed = load_seed(&home)?;
        let mut team = Team::read(&home).map_err(DirectoryError::Corrupt)?;
        let home_reviews = read_reviews(&home, &mut team)?;
        ensure_roster_meta(&mut final_meta, &team, &seed)?;

        let mut sources: BTreeMap<_, _> = parsed
            .snapshot
            .employees
            .iter()
            .map(|node| (node.employee_id.to_string(), "existing".to_owned()))
            .collect();
        let mut new_nodes = Vec::new();
        let mut skipped = 0;
        let mut supplied = std::collections::BTreeSet::new();
        for mut node in nodes {
            let id = &node.employee_id;
            if !supplied.insert(id.clone()) || node.avatar.is_some() {
                return Err(DirectoryError::Invalid(format!(
                    "员工 {id} 重复或带有外部形象引用"
                )));
            }
            for review in home_reviews.get(id).into_iter().flatten() {
                if node.reviews.contains(review) {
                    continue;
                }
                if node
                    .reviews
                    .iter()
                    .any(|item| item.source_file == review.source_file || item.task == review.task)
                    || !node.profile.appointments.iter().any(|item| {
                        item.role == review.role && item.start_date == review.start_date
                    })
                {
                    return Err(DirectoryError::Conflict(format!(
                        "员工 {id} 评审冲突或缺少任命 {}",
                        review.source_file
                    )));
                }
                node.reviews.push(review.clone());
            }
            if let Some(existing) = parsed.snapshot.employee(id) {
                let mut expected = node;
                expected.avatar = existing.avatar.clone();
                if existing != &expected {
                    return Err(DirectoryError::Conflict(format!(
                        "员工 {} 内容冲突",
                        existing.employee_id
                    )));
                }
                skipped += 1;
                continue;
            }
            sources.insert(id.to_string(), "snapshot".into());
            new_nodes.push(node);
        }
        let imported = new_nodes.len();
        let mut supplemented_ids = Vec::new();
        for (id, person) in &team.people {
            let employee_id = EmployeeId::parse(id)
                .map_err(|_| DirectoryError::Corrupt(format!("名册工号无效 {id}")))?;
            if supplied.contains(&employee_id) {
                continue;
            }
            let existing = parsed.snapshot.employee(&employee_id);
            if existing.is_some() && backup.is_none() {
                skipped += 1;
                continue;
            }
            let mut node = supplement_node(
                &mut final_meta,
                &team,
                &seed,
                &employee_id,
                person,
                &home_reviews,
            )?;
            if let Some(existing) = existing {
                node.avatar = existing.avatar.clone();
                if existing != &node {
                    return Err(DirectoryError::Conflict(format!(
                        "名册员工 {employee_id} 内容冲突"
                    )));
                }
                skipped += 1;
                continue;
            }
            new_nodes.push(node);
            sources.insert(id.clone(), "roster".into());
            supplemented_ids.push(id.clone());
        }
        if existing_meta != &Self::snap_meta_placeholder()
            && existing_meta != &final_meta
            && backup.is_some()
        {
            return Err(DirectoryError::Conflict(
                "总览已有不同的组织记录，已停止写入".into(),
            ));
        }
        let supplemented = supplemented_ids.len();
        validate_meta(&final_meta).map_err(DirectoryError::Invalid)?;

        let mut engine = CommandEngine::new(loaded.doc.clone());
        engine.set_local_actor(ACTOR_ID);
        let mut changed = false;
        if &final_meta != existing_meta {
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
        let mut avatar_errors = Vec::new();
        let mut expected = parsed.snapshot;
        expected.meta = final_meta;
        for mut node in new_nodes {
            match read_avatar(&home, &node.employee_id) {
                Ok(Some(bytes)) => {
                    node.avatar = Some(engine.put_asset("model/gltf-binary", &bytes))
                }
                Ok(None) => (),
                Err(reason) => avatar_errors.push(reason),
            }
            expected.employees.push(node.clone());
            store::add_content(&mut engine, CompanyContent::Employee(Box::new(node)))?;
            changed = true;
        }
        expected
            .employees
            .sort_by(|a, b| a.employee_id.cmp(&b.employee_id));
        let document = store::finish_engine(engine);
        if changed || document.change_count() != baseline {
            store::save_changed_document(self, &loaded, baseline, &document)?;
        }
        if self.snapshot()? != expected {
            return Err(DirectoryError::Corrupt(
                "总览回读内容或关联不一致，未标记完成".into(),
            ));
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
        let total = sources.len();
        Ok(MigrationReport {
            migrated: true,
            already_migrated: false,
            v2_database: None,
            avatar_errors,
            backup_path: backup.as_ref().map(|p| p.display().to_string()),
            migrated_at: Some(now),
            imported,
            supplemented,
            skipped,
            total,
            supplemented_ids,
            source_counts: BTreeMap::new(),
            sources,
        })
    }
}
