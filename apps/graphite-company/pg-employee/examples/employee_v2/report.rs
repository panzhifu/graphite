use pg_employee::directory::MigrationReport;

fn migration(report: &MigrationReport) -> String {
    let state = if report.already_migrated {
        "总览已初始化，未重复写入"
    } else if report.v2_database.is_none() {
        "已完成名册初始化"
    } else {
        "已完成 v2 试用库迁移"
    };
    let backup = report.backup_path.as_deref().unwrap_or("无备份");
    let supplemented = if report.supplemented_ids.is_empty() {
        "无".to_owned()
    } else {
        report.supplemented_ids.join("、")
    };
    let when = report
        .migrated_at
        .map(|value| value.to_string())
        .unwrap_or_else(|| "未知".into());
    let database = report.v2_database.as_deref().unwrap_or("未找到");
    format!(
        "{state}\n迁移 {} 人，补建 {} 人，跳过 {} 人，目录共 {} 人\n补建工号  {supplemented}\n备份路径  {backup}\n迁移时间  {when}\nv2 库  {database}",
        report.imported, report.supplemented, report.skipped, report.total
    )
}

pub(super) fn format(report: &MigrationReport, json: bool) -> Result<String, String> {
    if json {
        serde_json::to_string(report).map_err(|e| e.to_string())
    } else {
        Ok(migration(report))
    }
}
