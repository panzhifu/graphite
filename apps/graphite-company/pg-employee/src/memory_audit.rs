//! Shared company audit writer for memory operations performed by the local
//! operator (employee drawer / CLI). Agent tools write the same table through
//! `CompanyPermissions::record_audit` or this helper from Knowledge observers.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS company_permission_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    actor TEXT NOT NULL,
    target TEXT NOT NULL,
    action TEXT NOT NULL,
    capability TEXT,
    detail TEXT,
    created_at INTEGER NOT NULL
);
"#;

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

/// Append one audit row to `agent_company.db`. The table is shared with
/// `CompanyPermissions`; opening a fresh connection keeps the helper usable
/// from `pg-employee` binaries and from agent observers without crate cycles.
pub fn record_memory_audit(
    database: &Path,
    actor: &str,
    target: &str,
    action: &str,
    capability: Option<&str>,
    detail: Option<&str>,
) -> Result<(), String> {
    if let Some(parent) = database.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("创建公司数据目录失败：{error}"))?;
    }
    let connection =
        Connection::open(database).map_err(|error| format!("打开公司审计库失败：{error}"))?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|error| format!("配置公司审计库失败：{error}"))?;
    connection
        .execute_batch(SCHEMA)
        .map_err(|error| format!("初始化公司审计表失败：{error}"))?;
    connection
        .execute(
            "INSERT INTO company_permission_audit(actor, target, action, capability, detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![actor, target, action, capability, detail, now()],
        )
        .map_err(|error| format!("写入公司审计记录失败：{error}"))?;
    Ok(())
}
