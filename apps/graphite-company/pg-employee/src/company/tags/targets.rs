use rusqlite::{Connection, Row};

use super::{
    Company, Tag, TagTarget, TagUse, bind_employee, db_error, employee_tags, field, key, keywords,
    read_tag,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Employee,
    Reference,
}

fn target(value: &str) -> Result<Target, String> {
    match value {
        "employee" => Ok(Target::Employee),
        "project" | "document" => Ok(Target::Reference),
        _ => Err("对象类型须为 employee、project 或 document".into()),
    }
}

fn check_reference(db: &Connection, kind: &str, id: &str) -> Result<(), String> {
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM tag_targets WHERE target_type=?1 AND target_id=?2)",
            (kind, id),
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if !exists {
        return Err("该类型下没有此编号，请先登记项目或文档".into());
    }
    Ok(())
}

fn read_target(row: &Row<'_>) -> rusqlite::Result<TagTarget> {
    Ok(TagTarget {
        target_type: row.get(0)?,
        target_id: row.get(1)?,
        title: row.get(2)?,
    })
}

impl Company {
    /// 项目与文档仅登记引用。员工标题始终来自员工表。
    pub fn register_target(
        &self,
        target_type: &str,
        target_id: &str,
        title: &str,
    ) -> Result<(), String> {
        if target(target_type)? == Target::Employee {
            return Err("员工请通过人事档案维护".into());
        }
        field(target_id, "对象编号", 256)?;
        field(title, "对象标题", 512)?;
        self.connection()?
            .execute(
                "INSERT INTO tag_targets(target_type,target_id,title) VALUES (?,?,?)
                 ON CONFLICT(target_type,target_id) DO UPDATE SET title=excluded.title",
                (target_type, target_id, title),
            )
            .map_err(db_error)?;
        Ok(())
    }

    pub fn tag_targets(
        &self,
        target_type: Option<&str>,
        query: &str,
    ) -> Result<Vec<TagTarget>, String> {
        target_type.map(target).transpose()?;
        let query = query.trim();
        if !query.is_empty() {
            field(query, "对象关键词", 512)?;
        }
        let term = key(query);
        let db = self.connection()?;
        let mut results = db
            .prepare(
                "SELECT target_type,target_id,title FROM tag_objects
                 WHERE ?1 IS NULL OR target_type=?1 ORDER BY target_type,target_id",
            )
            .map_err(db_error)?;
        let mut items = Vec::new();
        for row in results
            .query_map([target_type], read_target)
            .map_err(db_error)?
        {
            let item = row.map_err(db_error)?;
            if term.is_empty()
                || key(&item.target_id).contains(&term)
                || key(&item.title).contains(&term)
            {
                items.push(item);
            }
        }
        Ok(items)
    }

    pub fn target_tags(&self, target_type: &str, target_id: &str) -> Result<Vec<Tag>, String> {
        let db = self.connection()?;
        if target(target_type)? == Target::Employee {
            Self::ensure_person(&db, target_id)?;
            return employee_tags(&db, target_id).map_err(db_error);
        }
        check_reference(&db, target_type, target_id)?;
        db.prepare(
            "SELECT t.id,'topic',t.name,t.description,NULL
             FROM target_tags b JOIN tags t ON t.id=b.tag_id
             WHERE b.target_type=?1 AND b.target_id=?2 ORDER BY t.id",
        )
        .map_err(db_error)?
        .query_map((target_type, target_id), read_tag)
        .map_err(db_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db_error)
    }

    pub fn link_tag(
        &self,
        tag_id: i64,
        target_type: &str,
        target_id: &str,
        kind: &str,
        evidence: Option<&str>,
    ) -> Result<(), String> {
        let category = target(target_type)?;
        self.tag_transaction(|db| {
            if category == Target::Employee {
                return bind_employee(db, target_id, tag_id, kind, evidence);
            }
            if kind != "topic" || evidence.is_some() {
                return Err("项目和文档只接受无个人凭证的 topic 标签".into());
            }
            check_reference(db, target_type, target_id)?;
            let inserted = db
                .execute(
                    "INSERT INTO target_tags(target_type,target_id,tag_id)
                     SELECT ?1,?2,id FROM tags WHERE id=?3 ON CONFLICT DO NOTHING",
                    (target_type, target_id, tag_id),
                )
                .map_err(db_error)?;
            if inserted == 0 {
                return Err("标签不存在或该对象已关联此标签".into());
            }
            Ok(())
        })
    }

    pub fn unlink_tag(
        &self,
        tag_id: i64,
        target_type: &str,
        target_id: &str,
    ) -> Result<(), String> {
        let db = self.connection()?;
        let deleted = match target(target_type)? {
            Target::Employee => db.execute(
                "DELETE FROM employee_tags WHERE employee_id=?1 AND tag_id=?2",
                (target_id, tag_id),
            ),
            Target::Reference => db.execute(
                "DELETE FROM target_tags WHERE target_type=?1 AND target_id=?2 AND tag_id=?3",
                (target_type, target_id, tag_id),
            ),
        }
        .map_err(db_error)?;
        if deleted == 0 {
            return Err("该对象未关联此标签".into());
        }
        Ok(())
    }

    /// 反查保留离任人员的既有关联，便于管理员显式解绑。结果不含个人凭证。
    pub fn tag_uses(&self, id: i64) -> Result<Vec<TagUse>, String> {
        let db = self.connection()?;
        db.prepare(
            "SELECT 'employee' AS target_type,e.id AS target_id,e.name AS title,b.kind
             FROM employee_tags b JOIN employees e ON e.id=b.employee_id WHERE b.tag_id=?1
             UNION ALL
             SELECT b.target_type,b.target_id,r.title,'topic'
             FROM target_tags b JOIN tag_targets r USING(target_type,target_id)
             WHERE b.tag_id=?1 ORDER BY target_type,target_id",
        )
        .map_err(db_error)?
        .query_map([id], |row| {
            Ok(TagUse {
                target: read_target(row)?,
                kind: row.get(3)?,
            })
        })
        .map_err(db_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db_error)
    }

    /// 每个关键词都须命中同一对象的某个标签，可以命中不同词条。
    pub fn find_tagged(
        &self,
        tags: &[String],
        target_type: Option<&str>,
    ) -> Result<Vec<TagTarget>, String> {
        if tags.is_empty() {
            return self.tag_targets(target_type, "");
        }
        target_type.map(target).transpose()?;
        let terms = serde_json::to_string(&keywords(tags)?).map_err(|e| e.to_string())?;
        let db = self.connection()?;
        db.prepare(
            "WITH matched AS (
                SELECT b.target_type,b.target_id
                FROM tag_links b JOIN tags t ON t.id=b.tag_id
                JOIN json_each(?1) term ON instr(t.name_key,term.value)>0
                WHERE ?2 IS NULL OR b.target_type=?2
                GROUP BY b.target_type,b.target_id
                HAVING count(DISTINCT term.key)=json_array_length(?1)
             )
             SELECT o.target_type,o.target_id,o.title
             FROM tag_objects o JOIN matched USING(target_type,target_id)
             ORDER BY o.target_type,o.target_id",
        )
        .map_err(db_error)?
        .query_map((terms, target_type), read_target)
        .map_err(db_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db_error)
    }
}
