use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Memory {
    pub id: i64,
    pub employee_id: String,
    pub name: String,
    pub project: String,
    pub module: String,
    pub summary: String,
    pub evidence: String,
    pub status: String,
    pub archived: bool,
    pub created_at: i64,
    /// 替代条目删除后关联清空，旧结论仍然失效。
    pub superseded_by: Option<i64>,
}
