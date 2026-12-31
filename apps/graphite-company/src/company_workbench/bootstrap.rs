//! Non-agent company bootstrap shared by the UI and agent runtime.

use std::path::Path;

use pg_employee::directory::EmployeeDirectory;

use super::permissions::{CompanyPermissions, DEFAULT_BOSS_ID, LEVEL_BOSS};

pub fn ensure_default_boss(config_root: &Path) -> Result<(), String> {
    let data_dir = config_root.join("agent-company");
    std::fs::create_dir_all(&data_dir).map_err(|error| format!("无法创建公司数据目录：{error}"))?;
    let db_path = data_dir.join("agent_company.db");
    let mut permissions = CompanyPermissions::open(&db_path)
        .map_err(|error| format!("无法打开公司权限库：{error}"))?;
    super::task_activity_store::ensure_schema(&db_path)
        .map_err(|error| format!("无法初始化任务活动库：{error}"))?;
    let directory = EmployeeDirectory::open_at(config_root)
        .map_err(|error| format!("无法打开员工总览：{error}"))?;
    if let Err(error) = directory.auto_verify_pending_memories() {
        log::warn!(target: "employee", "failed to auto-verify pending memories: {error}");
    }
    let snapshot = directory
        .snapshot()
        .map_err(|error| format!("无法读取员工总览：{error}"))?;
    let id = graphite_company_model::EmployeeId::parse(DEFAULT_BOSS_ID)
        .map_err(|error| error.to_string())?;
    if snapshot.employee(&id).is_none() {
        if !snapshot.employees.is_empty() {
            return Ok(());
        }
        let edit = pg_employee::directory::EmployeeEdit {
            name: DEFAULT_BOSS_ID.to_owned(),
            direction: "总控".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: Vec::new(),
        };
        directory
            .add_employee(
                &id,
                graphite_company_model::EmploymentStatus::Active,
                None,
                &edit,
            )
            .map_err(|error| format!("无法创建默认总智能体 {DEFAULT_BOSS_ID}：{error}"))?;
    }
    let has_level = permissions
        .employee_level(DEFAULT_BOSS_ID)
        .map_err(|error| error.to_string())?
        .is_some();
    if !has_level {
        permissions
            .set_employee_level("operator", DEFAULT_BOSS_ID, LEVEL_BOSS)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}
