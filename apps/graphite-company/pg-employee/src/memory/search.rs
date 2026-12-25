use rusqlite::Row;

use super::{Company, Memory, check, db_error};

const SELECT: &str = "SELECT m.id, m.employee_id, e.name, m.project, m.module, m.summary,
                            m.evidence, m.status, a.project IS NOT NULL, m.created_at, m.superseded_by
                     FROM memories m JOIN employees e ON e.id=m.employee_id
                     LEFT JOIN archived_projects a ON a.project=m.project";

enum Scope<'a> {
    Management(Option<&'a str>),
    Recall {
        employee_id: &'a str,
        project: &'a str,
        module: &'a str,
    },
}

impl Company {
    /// 管理检索包含所有状态，最多 50 条。None 可跨员工检索，#数字 仅匹配记忆编号。
    pub fn find_memories(
        &self,
        employee_id: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, String> {
        self.search_memories(Scope::Management(employee_id), query, limit)
    }

    /// 仅返回本人在指定项目、模块内的有效结论。空查询取最近记录，最多 50 条。
    pub fn recall(
        &self,
        employee_id: &str,
        project: &str,
        module: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, String> {
        check(project, "项目", 128)?;
        check(module, "模块", 128)?;
        self.search_memories(
            Scope::Recall {
                employee_id,
                project,
                module,
            },
            query,
            limit,
        )
    }

    fn search_memories(
        &self,
        scope: Scope<'_>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Memory>, String> {
        let query = query.trim();
        if !query.is_empty() {
            check(query, "关键词", 256)?;
        }
        let needle = query.to_ascii_lowercase();
        let limit = limit.min(50) as i64;
        let db = self.connection()?;
        let (filter, employee) = match scope {
            Scope::Management(None) => ("1", None),
            Scope::Management(Some(id)) => ("m.employee_id=?3", Some(id)),
            Scope::Recall { employee_id, .. } => (
                "m.employee_id=?3 AND m.project=?4 AND m.module=?5
                 AND m.status='verified' AND a.project IS NULL AND m.superseded_at IS NULL",
                Some(employee_id),
            ),
        };
        if let Some(id) = employee {
            Self::ensure_person(&db, id)?;
        }

        if let Scope::Management(owner) = scope
            && let Some(number) = query.strip_prefix('#')
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            let id = number.parse::<i64>().map_err(|_| "记忆编号超出范围")?;
            let sql =
                format!("{SELECT} WHERE m.id=?1 AND (?2 IS NULL OR m.employee_id=?2) LIMIT ?3");
            return db
                .prepare(&sql)
                .map_err(db_error)?
                .query_map((id, owner, limit), read)
                .map_err(db_error)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db_error);
        }

        // 仅拼接固定范围谓词。用户文本绑定到 instr，单个汉字和 %、_ 均按字面值匹配。
        // 空关键词时直接按索引取最近记录，避免为整段历史计算排名并排序。
        let rank = if needle.is_empty() {
            ""
        } else {
            "CASE WHEN lower(m.summary)=?1 THEN 0
                  WHEN instr(lower(m.summary),?1) THEN 1
                  WHEN instr(lower(m.evidence),?1) THEN 2
                  ELSE 3 END,"
        };
        let sql = format!(
            "{SELECT} WHERE {filter} AND (
                 ?1='' OR instr(lower(m.summary),?1) OR instr(lower(m.evidence),?1)
                 OR instr(lower(m.project),?1) OR instr(lower(m.module),?1)
                 OR instr(lower(m.employee_id),?1) OR instr(lower(e.name),?1)
             )
             ORDER BY {rank} m.created_at DESC, m.id DESC LIMIT ?2"
        );
        let mut statement = db.prepare(&sql).map_err(db_error)?;
        let rows = match scope {
            Scope::Management(None) => statement.query_map((needle, limit), read),
            Scope::Management(Some(id)) => statement.query_map((needle, limit, id), read),
            Scope::Recall {
                employee_id,
                project,
                module,
            } => statement.query_map((needle, limit, employee_id, project, module), read),
        }
        .map_err(db_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_error)
    }
}

fn read(row: &Row<'_>) -> rusqlite::Result<Memory> {
    Ok(Memory {
        id: row.get(0)?,
        employee_id: row.get(1)?,
        name: row.get(2)?,
        project: row.get(3)?,
        module: row.get(4)?,
        summary: row.get(5)?,
        evidence: row.get(6)?,
        status: row.get(7)?,
        archived: row.get(8)?,
        created_at: row.get(9)?,
        superseded_by: row.get(10)?,
    })
}
