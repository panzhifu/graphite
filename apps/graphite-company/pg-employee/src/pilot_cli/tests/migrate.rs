use super::*;

fn migrate_call(sandbox: &Sandbox, args: &[&str]) -> Result<Reply, String> {
    let root = sandbox.0.path();
    let config = root.join("config");
    dispatch_with_home(
        args,
        || panic!("迁移命令不应打开 v2 公司试用库"),
        || EmployeeDirectory::open_at(&config).map_err(|error| error.to_string()),
        &root.join("home"),
    )
}

#[test]
fn help_and_bad_arguments_do_not_open_any_database() {
    let unopened =
        || -> Result<DirectoryCompany, String> { panic!("纯参数命令打开了数据库") };
    let unopened_directory =
        || -> Result<EmployeeDirectory, String> { panic!("纯参数命令打开了数据库") };
    let help = dispatch_with(&["--help"], unopened, unopened_directory).unwrap();
    let text = help.format(false).unwrap();
    assert!(text.contains("migrate-nodes [--v2-db <路径>]"));
    assert!(text.contains("总览画布迁移"));
    for args in [
        &["migrate-nodes", "extra"][..],
        &["migrate-nodes", "--v2-db"],
        &["migrate-nodes", "--v2-db", "--json"],
        &["migrate-nodes", "--unknown"],
    ] {
        assert!(
            dispatch_with(args, unopened, unopened_directory).is_err(),
            "{args:?}"
        );
    }
}

#[test]
fn migrate_nodes_reports_json_and_text_without_opening_company_database() {
    let sandbox = Sandbox::new();
    let reply = migrate_call(&sandbox, &["migrate-nodes", "--json"]).unwrap();
    let value: Value = serde_json::from_str(&reply.format(true).unwrap()).unwrap();
    assert_eq!(value["migrated"], true);
    assert_eq!(value["already_migrated"], false);
    assert_eq!(value["backup_path"], Value::Null);
    assert_eq!(value["v2_database"], Value::Null);
    assert_eq!(value["imported"], 0);
    assert_eq!(value["supplemented"], 2);
    assert_eq!(value["skipped"], 0);
    assert_eq!(value["total"], 2);
    assert_eq!(value["supplemented_ids"], json!([A, B]));
    assert_eq!(value["sources"][A], "roster");
    assert_eq!(value["sources"][B], "roster");
    assert!(value["migrated_at"].as_i64().is_some());

    let text = reply.format(false).unwrap();
    assert!(text.contains("已完成 v2 试用库迁移"));
    assert!(text.contains("补建 2 人"));
    assert!(text.contains("目录共 2 人"));
    assert!(text.contains("补建工号  GH-9001、GH-9002"));
    assert!(text.contains("无备份"));

    let again = migrate_call(&sandbox, &["migrate-nodes", "--json"]).unwrap();
    let value: Value = serde_json::from_str(&again.format(true).unwrap()).unwrap();
    assert_eq!(value["migrated"], false);
    assert_eq!(value["already_migrated"], true);
    assert_eq!(value["imported"], 0);
    assert_eq!(value["supplemented"], 0);
    assert_eq!(value["skipped"], 2);
    assert_eq!(value["total"], 2);
    assert_eq!(value["supplemented_ids"], json!([]));
    assert_eq!(value["sources"][A], "existing");
    let text = again.format(false).unwrap();
    assert!(text.contains("已迁移过 v2 试用库，未重复写入"));
}

#[test]
fn migrate_nodes_missing_explicit_v2_library_fails_after_opening_directory() {
    let sandbox = Sandbox::new();
    let missing = sandbox.0.path().join("missing/legacy.db");
    let error = match migrate_call(
        &sandbox,
        &[
            "migrate-nodes",
            "--v2-db",
            missing.to_str().unwrap(),
            "--json",
        ],
    ) {
        Err(error) => error,
        Ok(_) => panic!("缺失的 v2 库应报错"),
    };
    assert!(error.contains("找不到 v2 试用库"), "{error}");
    assert!(error.contains("legacy.db"), "{error}");
    let text = match migrate_call(
        &sandbox,
        &["migrate-nodes", "--v2-db", missing.to_str().unwrap()],
    ) {
        Err(error) => error,
        Ok(_) => panic!("缺失的 v2 库应报错"),
    };
    assert!(text.contains("找不到 v2 试用库"));
}
