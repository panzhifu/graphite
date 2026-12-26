use std::collections::BTreeMap;
use std::sync::Arc;

use rusqlite::Connection;

use super::{Company, Profile, db_error, tags};
use crate::roster::{self, Employee};

struct Record {
    profile: Profile,
    skill_labels: Vec<String>,
    start_date: String,
    reviews: usize,
}

impl Company {
    pub fn profiles(&self) -> Result<Vec<Profile>, String> {
        Ok(self
            .records()?
            .into_iter()
            .map(|record| record.profile)
            .collect())
    }

    /// 先结束 SQLite 读事务，再读取外部 GLB。单个形象损坏只影响对应工号。
    pub fn employees(&self) -> Result<Vec<Employee>, String> {
        let org = self.home.join("organization");
        let mut people = Vec::new();
        for record in self.records()? {
            let p = record.profile;
            let result = roster::check_dir(&org)
                .map_err(|e| format!("读取形象目录失败，{e}"))
                .and_then(|()| roster::avatar(&org, &p.employee_id));
            let (model, model_error) = match result {
                Ok(model) => (Some(Arc::new(model)), None),
                Err(error) => (None, Some(error)),
            };
            people.push(Employee {
                id: p.employee_id,
                name: p.name,
                department: p.department.unwrap_or_else(|| "未分配".into()),
                title: p.direction,
                status: p.status,
                reports_to: p.reports_to,
                start_date: record.start_date,
                skills: record.skill_labels,
                reviews: record.reviews,
                model,
                model_error,
            });
        }
        Ok(people)
    }

    pub fn departments(&self) -> Result<Vec<String>, String> {
        let conn = self.connection()?;
        let mut query = conn
            .prepare("SELECT name FROM departments ORDER BY name")
            .map_err(db_error)?;
        query
            .query_map([], |row| row.get(0))
            .map_err(db_error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(db_error)
    }

    pub fn set_department(
        &self,
        employee_id: &str,
        department: Option<&str>,
    ) -> Result<(), String> {
        let conn = self.connection()?;
        Self::ensure_person(&conn, employee_id)?;
        let changed = conn
            .execute(
                "UPDATE employees SET department_id=(SELECT id FROM departments WHERE name=?2) WHERE id=?1
             AND (?2 IS NULL OR EXISTS(SELECT 1 FROM departments WHERE name=?2))",
                (employee_id, department),
            )
            .map_err(db_error)?;
        if changed == 0 {
            return Err("部门不存在，请使用部门列表中的完整名称或清空归属".into());
        }
        Ok(())
    }

    fn records(&self) -> Result<Vec<Record>, String> {
        let mut conn = self.connection()?;
        let tx = conn.transaction().map_err(db_error)?;
        let mut people = read_people(&tx).map_err(db_error)?;
        for id in people.keys() {
            if !roster::team::valid_id(id) {
                return Err("试用库包含无效工号，请检查数据".into());
            }
        }
        attach_details(&tx, &mut people).map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        Ok(people.into_values().collect())
    }
}

fn read_people(conn: &Connection) -> rusqlite::Result<BTreeMap<String, Record>> {
    let mut query = conn.prepare(
        "SELECT e.id,e.name,e.direction,CASE e.status WHEN 'trial' THEN '试用' ELSE '正式' END,
                CASE WHEN e.manager_id IS NOT NULL THEN m.name || '（' || m.id || '）'
                     WHEN org.root COLLATE NOCASE IN (
                         SELECT name FROM employees WHERE status IN ('trial','active')
                         UNION ALL
                         SELECT name || '（' || id || '）' FROM employees WHERE status IN ('trial','active')
                     ) THEN org.root || '（组织顶层）'
                     ELSE org.root END,
                d.name,e.acting,coalesce(e.start_date,''),
                (SELECT count(*) FROM reviews WHERE employee_id=e.id)
         FROM employees e CROSS JOIN organization org
         LEFT JOIN employees m ON m.id=e.manager_id
         LEFT JOIN departments d ON d.id=e.department_id
         WHERE e.status IN ('trial','active')",
    )?;
    query
        .query_map([], |row| {
            let profile = Profile {
                employee_id: row.get(0)?,
                name: row.get(1)?,
                direction: row.get(2)?,
                status: row.get(3)?,
                reports_to: row.get(4)?,
                department: row.get(5)?,
                acting: row.get(6)?,
                skills: Vec::new(),
                tags: Vec::new(),
            };
            Ok((
                profile.employee_id.clone(),
                Record {
                    profile,
                    skill_labels: Vec::new(),
                    start_date: row.get(7)?,
                    reviews: row.get::<_, u32>(8)? as usize,
                },
            ))
        })?
        .collect()
}

fn attach_details(
    conn: &Connection,
    people: &mut BTreeMap<String, Record>,
) -> rusqlite::Result<()> {
    let mut skills = conn.prepare(
        "SELECT es.employee_id,es.skill_id,coalesce(s.label,es.skill_id)
         FROM employee_skills es JOIN skills s ON s.id=es.skill_id ORDER BY es.employee_id,es.position",
    )?;
    let mut rows = skills.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(person) = people.get_mut(row.get_ref(0)?.as_str()?) {
            person.profile.skills.push(row.get(1)?);
            person.skill_labels.push(row.get(2)?);
        }
    }
    for (id, person) in people {
        person.profile.tags = tags::employee_tags(conn, id)?;
    }
    Ok(())
}
