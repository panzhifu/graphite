use super::*;
use serde_json::json;
use tempfile::{TempDir, tempdir};

const SAMPLE: &str = r#"
[[roles]]
id = "ui"
department = "工程部"
title = "界面工程师"

[[roles]]
id = "qa"
department = "质量部"
title = "测试员"

[[employees]]
id = "GH-9002"
name = "乙"
kind = "AI"
skills = ["gpui-development", "future-skill"]

[[employees]]
id = "GH-9001"
name = "甲"
kind = "AI"
skills = ["technical-writing"]

[[employees]]
id = "GH-9003"
name = "丙"
kind = "AI"
skills = []

[[appointments]]
employee_id = "GH-9002"
role = "ui"
reports_to = "King"
status = "active"
start_date = 2020-03-01

[[appointments]]
employee_id = "GH-9001"
role = "qa"
reports_to = "King"
status = "trial"
start_date = 2020-01-01
review = "试用评审"
limits = "不得自评"

[[appointments]]
employee_id = "GH-9003"
role = "ui"
reports_to = "King"
status = "departed"
start_date = 2019-12-31
end_date = 2020-02-29
"#;

fn sample() -> TempDir {
    let root = tempdir().unwrap();
    fs::create_dir(root.path().join("organization")).unwrap();
    fs::write(root.path().join(TEAM_FILE), SAMPLE).unwrap();
    root
}

#[test]
fn discovery_checks_explicit_home_then_roots_and_siblings() {
    let discover = |explicit, roots: [&Path; 2]| super::discover(explicit, roots, |_| false);
    let first = sample();
    let other = sample();
    let nested = first.path().join("bin/subdir");
    let sibling = first.path().join("Graphite-Home");
    fs::create_dir_all(sibling.join("organization")).unwrap();
    fs::write(sibling.join(TEAM_FILE), SAMPLE).unwrap();
    let roots = [nested.as_path(), other.path()];
    let explicit = other.path().to_owned();
    assert_eq!(discover(Some(explicit.clone()), roots).unwrap(), explicit);
    assert!(
        discover(Some(first.path().join("wrong")), roots)
            .unwrap_err()
            .contains("GRAPHITE_HOME")
    );
    assert_eq!(discover(None, roots).unwrap(), first.path());
    fs::remove_file(first.path().join(TEAM_FILE)).unwrap();
    assert_eq!(discover(None, roots).unwrap(), sibling);
    assert_eq!(
        super::discover(None, [other.path().join("bin").as_path()], |_| false).unwrap(),
        other.path()
    );
    assert!(
        super::discover(None, [], |_| false)
            .unwrap_err()
            .contains(TEAM_FILE)
    );
    assert!(!local_root(Path::new(r"\\server\share")));
    assert!(!local_root(Path::new("https://example.invalid")));
    assert!(!local_root(Path::new("")));
}

#[test]
fn no_current_appointments_yields_no_cards() {
    let root = sample();
    let empty = r#"
employees = []
appointments = []
[[roles]]
id = "vacant"
department = "质量部"
title = "测试员"
"#;
    fs::write(root.path().join(TEAM_FILE), empty).unwrap();
    assert!(load_from(root.path()).unwrap().is_empty());
    assert!(ensure_employee(root.path(), "GH-9001").is_err());
}

#[test]
fn only_current_employees_are_sorted_and_translated() {
    let root = sample();
    let rows = load_from(root.path()).unwrap();
    assert_eq!(rows.len(), 2);
    let first = &rows[0];
    assert_eq!(first.id, "GH-9001");
    assert_eq!(first.name, "甲");
    assert_eq!(first.department, "质量部");
    assert_eq!(first.title, "测试员");
    assert_eq!(first.status, "试用");
    assert_eq!(first.reports_to, "King");
    assert_eq!(first.start_date, "2020-01-01");
    assert_eq!(first.skills, ["技术写作"]);
    assert_eq!(rows[1].id, "GH-9002");
    assert_eq!(rows[1].status, "正式");
    assert_eq!(rows[1].skills, ["GPUI 桌面开发", "future skill"]);
    for row in rows {
        assert_eq!(row.reviews, 0);
        assert!(row.model.is_none());
        assert!(
            row.model_error
                .unwrap()
                .contains(&format!("{}.glb", row.id))
        );
    }
}

#[test]
fn multiple_roles_share_one_card_and_departures_free_positions() {
    let root = sample();
    let data = SAMPLE.replace("employee_id = \"GH-9002\"", "employee_id = \"GH-9001\"");
    fs::write(root.path().join(TEAM_FILE), data).unwrap();
    let rows = load_from(root.path()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "测试员、界面工程师");
    assert_eq!(rows[0].status, "试用、正式");
    assert_eq!(rows[0].start_date, "2020-01-01、2020-03-01");
    assert!(ensure_employee(root.path(), "GH-9002").is_err());
}

#[test]
fn ensure_employee_reads_only_team() {
    let root = sample();
    let org = root.path().join("organization");
    fs::write(org.join("reviews"), "不是评审目录").unwrap();
    fs::write(org.join("avatars"), "不是模型目录").unwrap();
    assert!(load_from(root.path()).unwrap_err().contains("评审"));
    ensure_employee(root.path(), "GH-9001").unwrap();
    ensure_employee(root.path(), "GH-9002").unwrap();
    for bad in ["GH-9003", "GH-9004", "gh-9001", "GH-９００１", "../GH-9001"] {
        assert!(ensure_employee(root.path(), bad).is_err());
    }
}

#[test]
fn missing_invalid_and_ambiguous_rosters_are_actionable() {
    let root = tempdir().unwrap();
    let err = load_from(root.path()).unwrap_err();
    assert!(err.contains("team.toml") && err.contains("GRAPHITE_HOME"));
    let root = sample();
    let file = root.path().join(TEAM_FILE);
    fs::write(&file, [0xff]).unwrap();
    assert!(load_from(root.path()).unwrap_err().contains("UTF-8"));
    for invalid in [
        "broken = [".to_owned(),
        SAMPLE.replace("GH-9001", "GH-9002"),
        SAMPLE.replace("GH-9001", "../data"),
        SAMPLE.replace("trial", "pending"),
        SAMPLE.replace("role = \"qa\"", "role = \"missing\""),
        SAMPLE.replace("2020-03-01", "2020-02-29"),
        SAMPLE.replace("2020-03-01", "2999-03-01"),
        SAMPLE.replace("2020-03-01", "\"2020-03-01\""),
        SAMPLE.replace("2020-02-29", "2020-02-30"),
        SAMPLE.replacen("King", "另一个汇报对象", 1),
    ] {
        fs::write(&file, invalid).unwrap();
        assert!(load_from(root.path()).unwrap_err().contains("team.toml"));
        assert!(ensure_employee(root.path(), "GH-9001").is_err());
    }
}

#[test]
fn original_roster_reads_shared_supervisor_without_pilot_configuration() {
    let home = sample();
    fs::write(
        home.path().join(TEAM_FILE),
        SAMPLE.replace("King", "总协调人"),
    )
    .unwrap();
    fs::write(
        home.path().join("organization/pilot-seed.toml"),
        "not valid TOML",
    )
    .unwrap();
    let people = load_from(home.path()).unwrap();
    assert_eq!(people.len(), 2);
    assert!(people.iter().all(|p| p.reports_to == "总协调人"));
    assert_eq!(people[1].skills, ["GPUI 桌面开发", "future skill"]);
}

#[test]
fn counts_linked_work_only_and_retains_historical_evidence() {
    let root = sample();
    let dir = root.path().join("organization/reviews");
    fs::create_dir(&dir).unwrap();
    let first =
        dir.join("GH-9001-46e9bc3476c92ea24fb17adac6cd9cdacff7a34a5c753100787da5a29984f836.json");
    let second =
        dir.join("GH-9001-b1ad9ff6eb8dad4aa41950317bd6fb7b6269b2b24b2da52e6312b190d5d2d5eb.json");
    let mut work = json!({
        "kind": "work", "employee_id": "GH-9001", "role": "qa", "start_date": "2020-01-01",
        "reviewer": "King", "task": "T-1", "date": "2020-02-29", "skill": "old-skill",
        "evidence": "old/report.txt", "comment": "已核验",
        "sha256": "2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df"
    });
    fs::write(&first, work.to_string()).unwrap();
    fs::write(&second, "{").unwrap();
    let count = || load_from(root.path()).unwrap()[0].reviews;
    assert_eq!(count(), 1);
    work["task"] = json!("T-2");
    for (key, value) in [
        ("kind", "interview"),
        ("role", "ui"),
        ("employee_id", "GH-9002"),
        ("start_date", "2020-01-02"),
        ("reviewer", "甲"),
        ("task", "模拟面试"),
        ("task", "MOCK-interview"),
        ("task", "t-1"),
        ("date", "2019-12-31"),
        ("date", "2020-02-30"),
        ("date", "2999-01-01"),
        ("evidence", "../report.txt"),
        ("comment", ""),
        ("sha256", "bad"),
    ] {
        let mut bad = work.clone();
        bad[key] = json!(value);
        fs::write(&second, bad.to_string()).unwrap();
        assert_eq!(count(), 1, "{key} = {value}");
    }
    fs::write(&second, work.to_string()).unwrap();
    assert_eq!(count(), 2);
    assert_eq!(load_from(root.path()).unwrap()[1].reviews, 0);

    // 同一人转岗后，保留原岗离任当日的评审，拒绝离任次日的评审。
    let data = SAMPLE.replace("employee_id = \"GH-9003\"", "employee_id = \"GH-9001\"");
    fs::write(root.path().join(TEAM_FILE), data).unwrap();
    work["role"] = json!("ui");
    work["start_date"] = json!("2019-12-31");
    fs::write(&second, work.to_string()).unwrap();
    assert_eq!(count(), 2);
    work["date"] = json!("2020-03-01");
    fs::write(&second, work.to_string()).unwrap();
    assert_eq!(count(), 1);
}

#[test]
fn one_corrupt_or_oversized_avatar_does_not_hide_another() {
    let root = sample();
    let recipe = root.path().join("recipe.json");
    let data = json!({
        "schema_version": 1, "employee_id": "GH-9002", "title": "圆球", "intent": "用于测试",
        "parts": [{"kind":"ellipsoid", "color":"#005577", "radii":[1,1,1]}]
    });
    fs::write(&recipe, data.to_string()).unwrap();
    crate::avatar_cli([
        "create".into(),
        recipe.into_os_string(),
        root.path().as_os_str().to_owned(),
    ])
    .unwrap();
    let avatars = root.path().join("organization/avatars");
    let path = avatars.join("GH-9001.glb");
    fs::write(&path, b"broken").unwrap();
    let rows = load_from(root.path()).unwrap();
    assert!(
        rows[0]
            .model_error
            .as_ref()
            .unwrap()
            .contains("GH-9001.glb")
    );
    assert_eq!(rows[1].model.as_ref().unwrap().title(), "圆球");
    assert!(rows[1].model_error.is_none());
    fs::copy(avatars.join("GH-9002.glb"), &path).unwrap();
    assert!(load_from(root.path()).unwrap()[0].model.is_none());
    File::create(path)
        .unwrap()
        .set_len(MAX_MODEL_BYTES + 1)
        .unwrap();
    let rows = load_from(root.path()).unwrap();
    assert!(rows[0].model_error.as_ref().unwrap().contains("超过"));
    assert!(rows[1].model.is_some());
}

#[test]
#[ignore = "仅在有真实 Graphite Home 的本地环境显式运行，只读"]
fn read_live_home() {
    let root = resolve_home().unwrap();
    let file = root.join(TEAM_FILE);
    let before = fs::read(&file).unwrap();
    let rows = load().unwrap();
    assert!(!rows.is_empty());
    assert!(rows.windows(2).all(|pair| pair[0].id < pair[1].id));
    for row in rows {
        ensure_employee(&root, &row.id).unwrap();
        println!(
            "{} {} {} {} {} {} 评审 {} 模型 {}",
            row.id,
            row.name,
            row.department,
            row.title,
            row.status,
            row.skills.join("、"),
            row.reviews,
            row.model.is_some()
        );
    }
    assert_eq!(fs::read(file).unwrap(), before);
}
