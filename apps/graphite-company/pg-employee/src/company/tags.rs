use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

use super::{Company, Profile, Tag, db_error, field};

mod targets;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TagTarget {
    pub target_type: String,
    pub target_id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TagUse {
    pub target: TagTarget,
    pub kind: String,
}

pub(super) fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(include_str!("tags/schema.sql"))
        .map_err(db_error)
}

fn display_name(name: &str) -> Result<String, String> {
    let display = name.split_whitespace().collect::<Vec<_>>().join(" ");
    field(&display, "标签名称", 128)?;
    Ok(display)
}

fn key(value: &str) -> String {
    value
        .nfc()
        .flat_map(char::to_lowercase)
        .case_fold()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn keywords(tags: &[String]) -> Result<Vec<String>, String> {
    tags.iter()
        .map(|tag| display_name(tag).map(|name| key(&name)))
        .collect()
}

fn read_tag(row: &rusqlite::Row<'_>) -> rusqlite::Result<Tag> {
    Ok(Tag {
        id: row.get(0)?,
        kind: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        evidence: row.get(4)?,
    })
}

pub(super) fn employee_tags(conn: &Connection, id: &str) -> rusqlite::Result<Vec<Tag>> {
    conn.prepare_cached(
        "SELECT t.id,et.kind,t.name,t.description,et.evidence
         FROM employee_tags et JOIN tags t ON t.id=et.tag_id
         WHERE et.employee_id=?1 ORDER BY t.id",
    )?
    .query_map([id], read_tag)?
    .collect()
}

impl Company {
    fn tag_transaction<T>(
        &self,
        write: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut conn = self.connection()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let value = write(&tx)?;
        tx.commit().map_err(db_error)?;
        Ok(value)
    }

    /// 用途和员工凭证仅属于关联，词典始终返回 topic。
    pub fn tags(&self) -> Result<Vec<Tag>, String> {
        let db = self.connection()?;
        db.prepare("SELECT id,'topic',name,description,NULL FROM tags ORDER BY id")
            .map_err(db_error)?
            .query_map([], read_tag)
            .map_err(db_error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(db_error)
    }

    /// 显式建词拒绝重名。员工按名关联时可复用说明一致的已有词条。
    pub fn create_tag(&self, name: &str, description: &str) -> Result<i64, String> {
        let display = display_name(name)?;
        field(description, "标签说明", 1024)?;
        insert_tag(&self.connection()?, &display, &key(&display), description)
    }

    /// 已验证专长的凭证只适用于原词义。检查和修改与员工绑定共用写事务。
    pub fn edit_tag(&self, id: i64, name: &str, description: &str) -> Result<(), String> {
        let name = display_name(name)?;
        field(description, "标签说明", 1024)?;
        let normalized = key(&name);
        self.tag_transaction(|db| {
            let (unchanged, verified): (bool, bool) = db
                .query_row(
                    "SELECT name_key=?2 AND description=?3,
                            EXISTS(SELECT 1 FROM employee_tags WHERE tag_id=?1 AND kind='verified')
                     FROM tags WHERE id=?1",
                    (id, &normalized, description),
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(db_error)?
                .ok_or("标签不存在")?;
            if unchanged {
                return Ok(());
            }
            if verified {
                return Err("此标签用于已验证专长，请先解除全部专长关联，修改后重新评审。".into());
            }
            db.execute(
                "UPDATE tags SET name=?2,name_key=?3,description=?4 WHERE id=?1",
                (id, &name, normalized, description),
            )
            .map_err(|e| {
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                    "已有同名标签，请修改名称".into()
                } else {
                    db_error(e)
                }
            })?;
            Ok(())
        })
    }

    pub fn delete_tag(&self, id: i64) -> Result<(), String> {
        let changed = self
            .connection()?
            .execute(
                "DELETE FROM tags WHERE id=?1
                 AND NOT EXISTS(SELECT 1 FROM tag_links WHERE tag_id=?1)",
                [id],
            )
            .map_err(db_error)?;
        if changed == 0 {
            return Err("标签不存在或仍有关联，请核对并先解除关联".into());
        }
        Ok(())
    }

    pub fn assign_tag(
        &self,
        employee_id: &str,
        kind: &str,
        name: &str,
        description: &str,
        evidence: Option<&str>,
    ) -> Result<(), String> {
        self.tag_transaction(|db| link(db, employee_id, kind, name, description, evidence))
    }

    /// 档案复用词条时，按用户看到的原始名称和说明核对，不能只凭编号绑定。
    pub fn link_employee_tag_if_current(
        &self,
        employee_id: &str,
        tag_id: i64,
        expected_name: &str,
        expected_description: &str,
        kind: &str,
        evidence: Option<&str>,
    ) -> Result<(), String> {
        self.tag_transaction(|db| {
            let current: bool = db
                .query_row(
                    "SELECT EXISTS(
                         SELECT 1 FROM tags WHERE id=?1 AND name=?2 AND description=?3
                     )",
                    (tag_id, expected_name, expected_description),
                    |row| row.get(0),
                )
                .map_err(db_error)?;
            if !current {
                return Err("词条已变动，请重新选择并核对凭证".into());
            }
            bind_employee(db, employee_id, tag_id, kind, evidence)
        })
    }

    pub fn remove_tag(&self, employee_id: &str, tag_id: i64) -> Result<(), String> {
        self.unlink_tag(tag_id, "employee", employee_id)
    }

    /// 名称按字面片段匹配，空列表表示全部在职员工。
    pub fn candidates(&self, tags: &[String]) -> Result<Vec<Profile>, String> {
        let terms = keywords(tags)?;
        let mut profiles = self.profiles()?;
        profiles.retain(|p| {
            terms
                .iter()
                .all(|term| p.tags.iter().any(|tag| key(&tag.name).contains(term)))
        });
        Ok(profiles)
    }
}

/// 只在写事务中调用，词典建词和首次关联一起提交或回滚。
fn resolve_tag(db: &Connection, name: &str, description: &str) -> Result<i64, String> {
    let display = display_name(name)?;
    field(description, "标签说明", 1024)?;
    let normalized = key(&display);
    let existing = db
        .query_row(
            "SELECT id, description FROM tags WHERE name_key=?1",
            [&normalized],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(db_error)?;
    if let Some((id, previous)) = existing {
        if previous != description {
            return Err("同名标签已有不同说明，请使用公司词典中的说明".into());
        }
        return Ok(id);
    }
    insert_tag(db, &display, &normalized, description)
}

fn insert_tag(
    db: &Connection,
    display: &str,
    normalized: &str,
    description: &str,
) -> Result<i64, String> {
    let inserted = db
        .execute(
            "INSERT INTO tags(name,name_key,description) VALUES (?,?,?)
             ON CONFLICT(name_key) DO NOTHING",
            (display, normalized, description),
        )
        .map_err(db_error)?;
    if inserted == 0 {
        return Err("已有同名标签，请从词典中选择并关联".into());
    }
    Ok(db.last_insert_rowid())
}

pub(super) fn link(
    db: &Connection,
    employee_id: &str,
    kind: &str,
    name: &str,
    description: &str,
    evidence: Option<&str>,
) -> Result<(), String> {
    let id = resolve_tag(db, name, description)?;
    bind_employee(db, employee_id, id, kind, evidence)
}

fn bind_employee(
    db: &Connection,
    employee_id: &str,
    id: i64,
    kind: &str,
    evidence: Option<&str>,
) -> Result<(), String> {
    Company::ensure_person(db, employee_id)?;
    if !matches!(kind, "identity" | "direction" | "verified" | "topic") {
        return Err("员工标签用途须为 identity、direction、verified 或 topic".into());
    }
    if let Some(value) = evidence {
        field(value, "评审凭证", 2048)?;
    }
    let (name_key, description) = db
        .query_row(
            "SELECT name_key,description FROM tags WHERE id=?1",
            [id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(db_error)?
        .ok_or("标签不存在")?;
    if kind == "verified"
        && evidence.is_none_or(|value| {
            let proof = key(value);
            proof == name_key || proof == key(&description) || proof == key(employee_id)
        })
    {
        return Err("已验证专长须提供该员工的独立评审凭证".into());
    }
    let inserted = db
        .execute(
            "INSERT INTO employee_tags(employee_id,tag_id,kind,evidence) VALUES (?,?,?,?)
             ON CONFLICT(employee_id,tag_id) DO NOTHING",
            (employee_id, id, kind, evidence),
        )
        .map_err(db_error)?;
    if inserted == 0 {
        return Err("该员工已关联此标签，变更用途或凭证前请先解除原关联".into());
    }
    Ok(())
}
