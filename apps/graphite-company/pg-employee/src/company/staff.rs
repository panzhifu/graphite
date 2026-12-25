use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{Connection, params};

use super::{Company, StaffEdit, StaffInfo, db_error, field, organization::validate_tree};
use crate::roster::team::slug;

impl Company {
    /// 只在试用库建立员工记录，不创建外部身份或形象。
    pub fn add_trial(&self, edit: &StaffEdit) -> Result<String, String> {
        self.change_organization(|db| {
            let id = next_id(db)?;
            validate_edit(db, &id, edit)?;
            db.execute(
                "INSERT INTO employees(id,name,direction,acting,manager_id,status,start_date)
                VALUES (?,?,?,?,?,'trial',date('now','localtime'))",
                params![id, edit.name, edit.direction, edit.acting, edit.manager_id],
            )
            .map_err(db_error)?;
            insert_links(db, &id, &edit.role_ids, &edit.skills)?;
            Ok(id)
        })
    }

    pub fn edit_staff(&self, employee_id: &str, edit: &StaffEdit) -> Result<(), String> {
        self.update_staff(employee_id, None, edit)
    }

    /// 对照编辑前的完整快照，避免另一入口刚保存的资料被旧表单覆盖。
    pub fn edit_staff_if_current(
        &self,
        employee_id: &str,
        expected: &StaffEdit,
        edit: &StaffEdit,
    ) -> Result<(), String> {
        self.update_staff(employee_id, Some(expected), edit)
    }

    fn update_staff(
        &self,
        employee_id: &str,
        expected: Option<&StaffEdit>,
        edit: &StaffEdit,
    ) -> Result<(), String> {
        self.change_organization(|db| {
            Self::ensure_person(db, employee_id)?;
            if let Some(expected) = expected {
                let current = read(db, Some(employee_id)).map_err(db_error)?;
                if current.first().map(|staff| &staff.edit) != Some(expected) {
                    return Err("档案已更新，请刷新再试".into());
                }
            }
            validate_edit(db, employee_id, edit)?;
            db.execute(
                "UPDATE employees SET name=?2,direction=?3,acting=?4,manager_id=?5 WHERE id=?1",
                params![
                    employee_id,
                    edit.name,
                    edit.direction,
                    edit.acting,
                    edit.manager_id
                ],
            )
            .map_err(db_error)?;
            db.execute(
                "DELETE FROM employee_roles WHERE employee_id=?",
                [employee_id],
            )
            .map_err(db_error)?;
            db.execute(
                "DELETE FROM employee_skills WHERE employee_id=?",
                [employee_id],
            )
            .map_err(db_error)?;
            insert_links(db, employee_id, &edit.role_ids, &edit.skills)
        })
    }
}

fn next_id(db: &Connection) -> Result<String, String> {
    // 包括已离任及未任命人员，历史工号不复用。
    let used = db
        .prepare("SELECT id FROM employees")
        .map_err(db_error)?
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(db_error)?
        .collect::<rusqlite::Result<HashSet<_>>>()
        .map_err(db_error)?;
    (1..=9999)
        .map(|n| format!("GH-{n:04}"))
        .find(|id| !used.contains(id))
        .ok_or_else(|| "四位员工工号已用尽".into())
}

fn validate_edit(db: &Connection, id: &str, edit: &StaffEdit) -> Result<(), String> {
    field(&edit.name, "姓名", 128)?;
    if !edit.direction.is_empty() {
        field(&edit.direction, "方向", 1024)?;
    }
    if let Some(acting) = &edit.acting {
        field(acting, "暂代职责", 1024)?;
    }
    if let Some(manager) = &edit.manager_id {
        Company::ensure_person(db, manager)?;
        let mut parents = db
            .prepare("SELECT id,manager_id FROM employees WHERE status IN ('trial','active')")
            .map_err(db_error)?
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(db_error)?
            .collect::<rusqlite::Result<HashMap<_, _>>>()
            .map_err(db_error)?;
        parents.insert(id.to_owned(), Some(manager.clone()));
        validate_tree(&parents, "汇报")?;
    }
    for (ids, label) in [(&edit.role_ids, "岗位"), (&edit.skills, "技能")] {
        let mut seen = HashSet::new();
        for item in ids {
            if !slug(item) || !seen.insert(item) {
                return Err(format!("{label}编号无效或重复"));
            }
        }
    }
    for role in &edit.role_ids {
        let exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM roles WHERE id=?)",
                [role],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if !exists {
            return Err(format!("找不到岗位 {role}"));
        }
    }
    Ok(())
}

pub(super) fn insert_links(
    db: &Connection,
    id: &str,
    roles: &[String],
    skills: &[String],
) -> Result<(), String> {
    for (position, role) in (0_i64..).zip(roles) {
        db.execute(
            "INSERT INTO employee_roles(employee_id,role_id,position) VALUES (?,?,?)",
            (id, role, position),
        )
        .map_err(db_error)?;
    }
    for (position, skill) in (0_i64..).zip(skills) {
        db.execute(
            "INSERT INTO skills(id) VALUES (?) ON CONFLICT DO NOTHING",
            [skill],
        )
        .map_err(db_error)?;
        db.execute(
            "INSERT INTO employee_skills(employee_id,skill_id,position) VALUES (?,?,?)",
            (id, skill, position),
        )
        .map_err(db_error)?;
    }
    Ok(())
}

pub(super) fn read(db: &Connection, employee_id: Option<&str>) -> rusqlite::Result<Vec<StaffInfo>> {
    let mut people = db
        .prepare(
            "SELECT id,name,direction,acting,manager_id FROM employees
         WHERE status IN ('trial','active') AND (?1 IS NULL OR id=?1)",
        )?
        .query_map([employee_id], |row| {
            let edit = StaffEdit {
                name: row.get(1)?,
                direction: row.get(2)?,
                acting: row.get(3)?,
                manager_id: row.get(4)?,
                role_ids: Vec::new(),
                skills: Vec::new(),
            };
            Ok((row.get::<_, String>(0)?, edit))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    let mut links = db.prepare(
        "SELECT employee_id,role_id,position,0 AS skill FROM employee_roles
         WHERE ?1 IS NULL OR employee_id=?1
         UNION ALL SELECT employee_id,skill_id,position,1 FROM employee_skills
         WHERE ?1 IS NULL OR employee_id=?1
         ORDER BY employee_id,skill,position",
    )?;
    let mut rows = links.query([employee_id])?;
    while let Some(row) = rows.next()? {
        if let Some(edit) = people.get_mut(row.get_ref(0)?.as_str()?) {
            if row.get::<_, bool>(3)? {
                edit.skills.push(row.get(1)?);
            } else {
                edit.role_ids.push(row.get(1)?);
            }
        }
    }
    Ok(people
        .into_iter()
        .map(|(employee_id, edit)| StaffInfo { employee_id, edit })
        .collect())
}
