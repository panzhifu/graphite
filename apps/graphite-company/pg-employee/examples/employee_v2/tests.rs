use super::*;
use serde_json::{Value, json};
use std::fs;
use tempfile::TempDir;

const A: &str = "GH-9001";
const B: &str = "GH-9002";
const TEAM: &str = r#"
[[roles]]
id = "testing"
department = "测试甲部"
title = "试验方向"

[[roles]]
id = "testing-other"
department = "测试乙部"
title = "另一方向"

[[employees]]
id = "GH-9001"
name = "测试甲"
skills = ["skill-id", "other-id"]

[[employees]]
id = "GH-9002"
name = "Beta"
skills = []

[[appointments]]
employee_id = "GH-9001"
role = "testing"
reports_to = "King"
status = "trial"
start_date = 2020-01-01

[[appointments]]
employee_id = "GH-9002"
role = "testing-other"
reports_to = "King"
status = "trial"
start_date = 2020-01-01
"#;

struct Sandbox(TempDir);

impl Sandbox {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let org = root.path().join("home/organization");
        fs::create_dir_all(&org).unwrap();
        fs::write(org.join("team.toml"), TEAM).unwrap();
        Self(root)
    }
}

#[test]
fn roster_reports_json_and_text_without_opening_company_database() {
    let sandbox = Sandbox::new();
    let dir = EmployeeDirectory::open_at(&sandbox.0.path().join("config")).unwrap();
    let init = || {
        dir.ensure_migrated_with_home(Some(&sandbox.0.path().join("home")))
            .unwrap()
    };
    let reply = init();
    let value: Value = serde_json::from_str(&report::format(&reply, true).unwrap()).unwrap();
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

    let text = report::format(&reply, false).unwrap();
    assert!(text.contains("已完成名册初始化"));
    assert!(text.contains("补建 2 人"));
    assert!(text.contains("目录共 2 人"));
    assert!(text.contains("补建工号  GH-9001、GH-9002"));
    assert!(text.contains("无备份"));

    let again = init();
    let value: Value = serde_json::from_str(&report::format(&again, true).unwrap()).unwrap();
    assert_eq!(value["migrated"], false);
    assert_eq!(value["already_migrated"], true);
    assert_eq!(value["imported"], 0);
    assert_eq!(value["supplemented"], 0);
    assert_eq!(value["skipped"], 2);
    assert_eq!(value["total"], 2);
    assert_eq!(value["supplemented_ids"], json!([]));
    assert_eq!(value["sources"][A], "existing");
    let text = report::format(&again, false).unwrap();
    assert!(text.contains("总览已初始化，未重复写入"));
}

#[test]
fn migrate_nodes_missing_explicit_v2_library_fails_before_opening_directory() {
    let sandbox = Sandbox::new();
    let missing = sandbox.0.path().join("missing/legacy.db");
    let target = sandbox.0.path().join("output");
    let home = sandbox.0.path().join("home");
    let mut args = vec![
        "--home",
        home.to_str().unwrap(),
        "--v2-db",
        missing.to_str().unwrap(),
        "--target",
        target.to_str().unwrap(),
        "--json",
    ];
    let error = run(&args).unwrap_err();
    assert!(error.contains("找不到 v2 试用库"), "{error}");
    assert!(error.contains("legacy.db"), "{error}");
    args.pop();
    let text = run(&args).unwrap_err();
    assert!(text.contains("找不到 v2 试用库"));
    assert!(!target.exists());
}

#[test]
fn refuses_existing_destination_without_touching_its_files() {
    let sandbox = Sandbox::new();
    let target = sandbox.0.path().join("output");
    let home = sandbox.0.path().join("home");
    let source = sandbox.0.path().join("old.db");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep"), b"old").unwrap();
    fs::write(&source, b"source").unwrap();
    let error = run(&[
        "--home",
        home.to_str().unwrap(),
        "--v2-db",
        source.to_str().unwrap(),
        "--target",
        target.to_str().unwrap(),
    ])
    .unwrap_err();
    assert!(error.contains("目标须为不存在的独立目录"));
    assert_eq!(fs::read(target.join("keep")).unwrap(), b"old");
    assert_eq!(fs::read(source).unwrap(), b"source");
    assert!(!target.join("agent-company").exists());
}
