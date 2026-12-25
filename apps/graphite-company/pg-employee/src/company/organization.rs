use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use rusqlite::{Connection, TransactionBehavior};

use super::{Company, Department, Organization, RoleInfo, db_error, field, staff};
use crate::roster::team::slug;

impl Company {
    pub fn organization(&self) -> Result<Organization, String> {
        let mut conn = self.connection()?;
        let tx = conn.transaction().map_err(db_error)?;
        let result = read_organization(&tx).map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        Ok(result)
    }

    pub fn set_root_name(&self, name: &str) -> Result<(), String> {
        self.update_root_name(None, name)
    }

    /// expected 为打开编辑表单时的顶层名称。
    pub fn set_root_name_if_current(&self, expected: &str, name: &str) -> Result<(), String> {
        self.update_root_name(Some(expected), name)
    }

    fn update_root_name(&self, expected: Option<&str>, name: &str) -> Result<(), String> {
        self.change_organization(|db| {
            if let Some(root) = expected {
                require_current(db, "SELECT 1 FROM organization WHERE root=?1", [root])?;
            }
            validate_root_name(name)?;
            db.execute("UPDATE organization SET root=?1", [name])
                .map_err(db_error)?;
            Ok(())
        })
    }

    pub fn add_department(&self, name: &str, parent_id: Option<i64>) -> Result<i64, String> {
        self.change_organization(|db| {
            validate_department(db, None, name, parent_id)?;
            db.execute(
                "INSERT INTO departments(name,parent_id) VALUES (?,?)",
                (name, parent_id),
            )
            .map_err(db_error)?;
            Ok(db.last_insert_rowid())
        })
    }

    pub fn edit_department(
        &self,
        id: i64,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), String> {
        self.update_department(id, None, name, parent_id)
    }

    /// 仅核对打开表单时该部门的名称与上级，其他分支的变更不构成冲突。
    pub fn edit_department_if_current(
        &self,
        expected: &Department,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), String> {
        self.update_department(expected.id, Some(expected), name, parent_id)
    }

    fn update_department(
        &self,
        id: i64,
        expected: Option<&Department>,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<(), String> {
        self.change_organization(|db| {
            if let Some(old) = expected {
                require_current(
                    db,
                    "SELECT 1 FROM departments WHERE id=?1 AND name=?2 AND parent_id IS ?3",
                    (id, &old.name, old.parent_id),
                )?;
            } else {
                require_department(db, id)?;
            }
            validate_department(db, Some(id), name, parent_id)?;
            db.execute(
                "UPDATE departments SET name=?2,parent_id=?3 WHERE id=?1",
                (id, name, parent_id),
            )
            .map_err(db_error)?;
            Ok(())
        })
    }

    pub fn add_role(&self, id: &str, title: &str, department_id: i64) -> Result<(), String> {
        self.change_organization(|db| {
            validate_role(db, id, title, department_id)?;
            let inserted = db
                .execute(
                    "INSERT INTO roles(id,title,department_id) VALUES (?,?,?)
                     ON CONFLICT(id) DO NOTHING",
                    (id, title, department_id),
                )
                .map_err(db_error)?;
            if inserted == 0 {
                return Err(format!("岗位编号 {id} 已存在"));
            }
            Ok(())
        })
    }

    pub fn edit_role(&self, id: &str, title: &str, department_id: i64) -> Result<(), String> {
        self.update_role(id, None, title, department_id)
    }

    /// 使用打开表单时的岗位快照，同时核对岗位名称与所属部门编号。
    pub fn edit_role_if_current(
        &self,
        expected: &RoleInfo,
        title: &str,
        department_id: i64,
    ) -> Result<(), String> {
        self.update_role(&expected.id, Some(expected), title, department_id)
    }

    fn update_role(
        &self,
        id: &str,
        expected: Option<&RoleInfo>,
        title: &str,
        department_id: i64,
    ) -> Result<(), String> {
        self.change_organization(|db| {
            if let Some(old) = expected {
                require_current(
                    db,
                    "SELECT 1 FROM roles WHERE id=?1 AND title=?2 AND department_id=?3",
                    (id, &old.title, old.department_id),
                )?;
            }
            validate_role(db, id, title, department_id)?;
            let changed = db
                .execute(
                    "UPDATE roles SET title=?2,department_id=?3 WHERE id=?1",
                    (id, title, department_id),
                )
                .map_err(db_error)?;
            if changed == 0 {
                return Err(format!("找不到岗位 {id}"));
            }
            Ok(())
        })
    }

    // 获取写锁后再读关系图和分配工号，避免并发更新各自通过后合成环。
    pub(super) fn change_organization<T>(
        &self,
        change: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let result = change(&tx)?;
        tx.commit().map_err(db_error)?;
        Ok(result)
    }
}

fn require_current(
    db: &Connection,
    query: &str,
    params: impl rusqlite::Params,
) -> Result<(), String> {
    if !db
        .prepare(query)
        .and_then(|mut stmt| stmt.exists(params))
        .map_err(db_error)?
    {
        return Err("组织资料已更新，请刷新再试".into());
    }
    Ok(())
}

pub(super) fn validate_root_name(name: &str) -> Result<(), String> {
    field(name, "组织顶层名称", 128)?;
    if name
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("GH-"))
    {
        return Err("组织顶层名称不能是员工工号".into());
    }
    Ok(())
}

fn read_organization(db: &Connection) -> rusqlite::Result<Organization> {
    let root = db.query_row("SELECT root FROM organization", [], |r| r.get(0))?;
    let departments = db
        .prepare("SELECT id,name,parent_id FROM departments ORDER BY name,id")?
        .query_map([], |r| {
            Ok(Department {
                id: r.get(0)?,
                name: r.get(1)?,
                parent_id: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let roles = db
        .prepare("SELECT id,title,department_id FROM roles ORDER BY id")?
        .query_map([], |r| {
            Ok(RoleInfo {
                id: r.get(0)?,
                title: r.get(1)?,
                department_id: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Organization {
        root,
        departments,
        roles,
        staff: staff::read(db, None)?,
    })
}

fn require_department(db: &Connection, id: i64) -> Result<(), String> {
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM departments WHERE id=?)",
            [id],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if !exists {
        return Err(format!("找不到部门编号 {id}"));
    }
    Ok(())
}

fn validate_department(
    db: &Connection,
    id: Option<i64>,
    name: &str,
    parent: Option<i64>,
) -> Result<(), String> {
    field(name, "部门名称", 128)?;
    let duplicate: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM departments WHERE name=?1 AND id IS NOT ?2)",
            (name, id),
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if duplicate {
        return Err("部门名称已存在".into());
    }
    if let Some(parent_id) = parent {
        require_department(db, parent_id)?;
        if let Some(id) = id {
            let mut parents = db
                .prepare("SELECT id,parent_id FROM departments")
                .map_err(db_error)?
                .query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))
                })
                .map_err(db_error)?
                .collect::<rusqlite::Result<HashMap<_, _>>>()
                .map_err(db_error)?;
            parents.insert(id, Some(parent_id));
            validate_tree(&parents, "部门")?;
        }
    }
    Ok(())
}

fn validate_role(db: &Connection, id: &str, title: &str, department_id: i64) -> Result<(), String> {
    if !slug(id) {
        return Err("岗位编号须由小写字母、数字和分隔用的短横线组成".into());
    }
    field(title, "岗位名称", 128)?;
    require_department(db, department_id)?;
    let duplicate: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM roles WHERE department_id=?1 AND title=?2 AND id<>?3)",
            (department_id, title, id),
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if duplicate {
        return Err("部门内已有同名岗位".into());
    }
    Ok(())
}

/// 逐条沿上级链检查，已完整走到顶层的链无须再检查。深度不受调用栈限制。
pub(super) fn validate_tree<T: Eq + Hash>(
    parents: &HashMap<T, Option<T>>,
    label: &str,
) -> Result<(), String> {
    let mut done = HashSet::new();
    let mut path = HashSet::new();
    for start in parents.keys() {
        let mut current = start;
        while !done.contains(current) {
            if !path.insert(current) {
                return Err(format!("{label}关系不能自指或形成循环"));
            }
            match parents.get(current) {
                Some(Some(parent)) => current = parent,
                Some(None) => break,
                None => return Err(format!("{label}引用了无效的上级")),
            }
        }
        done.extend(path.drain());
    }
    Ok(())
}
