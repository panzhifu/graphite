use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};

use rusqlite::Connection;
use tempfile::TempDir;

use super::Company;
use crate::roster;

mod organization;

const TEAM: &str = r#"
[[roles]]
id = "desktop-ui"
title = "桌面界面工程师"
department = "工程研发部"
[[roles]]
id = "org-development"
title = "负责人"
department = "组织发展部"
[[roles]]
id = "vacant"
title = "负责人"
department = "质量保障部"

[[employees]]
id = "GH-0002"
name = "乙"
skills = ["gpui-development", "rust-best-practices"]
[[employees]]
id = "GH-0001"
name = "甲"
kind = "AI"
skills = ["technical-writing"]
[[employees]]
id = "GH-0004"
name = "无岗试用"
skills = []
status = "trial"
direction = "质量保障"
reports_to = "King"
[[employees]]
id = "GH-0003"
name = "离任"
skills = ["technical-writing"]

[[appointments]]
employee_id = "GH-0002"
role = "desktop-ui"
reports_to = "King"
status = "trial"
start_date = 2021-02-01
review = "实际工作评审"
limits = "不代行负责人职责"
[[appointments]]
employee_id = "GH-0001"
role = "org-development"
reports_to = "King"
status = "trial"
start_date = 2020-01-01
review = "实际工作评审"
limits = "禁止自评"
[[appointments]]
employee_id = "GH-0003"
role = "desktop-ui"
reports_to = "King"
status = "departed"
start_date = 2020-02-03
end_date = 2021-01-31
"#;

const REVIEW_NAME: &str =
    "GH-0001-46e9bc3476c92ea24fb17adac6cd9cdacff7a34a5c753100787da5a29984f836.json";
const REVIEW: &str = r#"{
    "employee_id":"GH-0001", "kind":"work", "task":"T-1",
    "role":"org-development", "start_date":"2020-01-01", "date":"2020-01-02",
    "reviewer":"King", "skill":"technical-writing", "comment":"测试资料，仅在临时目录",
    "evidence":"example.txt",
    "sha256":"2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df"
}
"#;

struct Fixture {
    _temp: TempDir,
    home: PathBuf,
    config: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("测试 Home");
        let config = dir.path().join("配置");
        fs::create_dir_all(home.join("organization")).unwrap();
        fs::write(home.join("organization/team.toml"), TEAM).unwrap();
        Self {
            _temp: dir,
            home,
            config,
        }
    }

    fn open(&self) -> Company {
        Company::open_at(&self.home, &self.config).unwrap()
    }
}

fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
#[ignore = "显式运行离线 CLI，验证环境变量、跨进程重开和 API 数据一致性"]
fn isolated_cli_and_api_share_one_database() {
    use crate::directory::compat::DirectoryCompany;

    let f = Fixture::new();
    let legacy = f.open();
    legacy
        .set_department("GH-0001", Some("质量保障部"))
        .unwrap();
    let memory = legacy
        .remember("GH-0001", "合成项目", "模块", "合成摘要", "合成凭证")
        .unwrap();
    legacy.verify_memory("GH-0001", memory).unwrap();
    legacy
        .assign_tag("GH-0001", "topic", "标记甲", "合成标签", None)
        .unwrap();
    let original = fs::read(legacy.path()).unwrap();
    let target = f.config.with_file_name("new-config");
    let run = |tool: bool, args: &[&str]| {
        let mut cmd = std::process::Command::new(env!("CARGO"));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.args([
            "run",
            "--offline",
            "--locked",
            "--quiet",
            "-p",
            "pg-employee",
        ]);
        if tool {
            cmd.args(["--example", "employee_v2", "--", "--home"])
                .arg(&f.home)
                .arg("--v2-db")
                .arg(legacy.path())
                .arg("--target")
                .arg(&target)
                .arg("--json");
        } else {
            cmd.args(["--", "company", "--json"]);
        }
        let output = cmd
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("GRAPHITE_HOME", &f.home)
            .env("GRAPHITE_CONFIG_DIR", &target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let migrated = run(true, &[]);
    let invoke = |args: &[&str]| run(false, args);
    assert_eq!(migrated["migrated"], true);
    assert_eq!(migrated["source_counts"]["memories"], 1);
    assert!(Path::new(migrated["backup_path"].as_str().unwrap()).is_file());
    let context = invoke(&["context", "GH-0001", "合成项目", "模块"]);
    assert_eq!(context["memories"][0]["summary"], "合成摘要");
    let hits = invoke(&["candidates", "标记甲"]);
    assert_eq!(hits[0]["employee_id"], "GH-0001");
    let status = invoke(&["status"]);
    assert_eq!(status["mode"], "pilot");
    let company = DirectoryCompany::open_at(&target).unwrap();
    assert_eq!(
        company.path(),
        target.join("agent-company/agent_company.db")
    );
    assert_eq!(
        Path::new(status["database"].as_str().unwrap()),
        company.path()
    );
    assert_eq!(
        company
            .profile("GH-0001", false)
            .unwrap()
            .department
            .as_deref(),
        Some("质量保障部")
    );
    company
        .set_department("GH-0001", Some("工程研发部"))
        .unwrap();
    let canvas = company
        .directory()
        .overview_folder()
        .join("canvases/overview.graphite");
    let bytes = fs::read(&canvas).unwrap();
    let db = fs::read(company.path()).unwrap();
    fs::remove_file(f.home.join("organization/team.toml")).unwrap();
    let profile = invoke(&["profile", "GH-0001"]);
    assert_eq!(profile["department"], "工程研发部");
    assert_eq!(profile["status"], "试用");
    assert_eq!(fs::read(company.path()).unwrap(), db);
    assert_eq!(fs::read(&canvas).unwrap(), bytes);
    invoke(&["clear-department", "GH-0001"]);
    assert_eq!(company.profile("GH-0001", false).unwrap().department, None);
    assert!(!f.config.join("graphite.db").exists());
    assert!(!target.join("graphite.db").exists());
    assert_eq!(fs::read(legacy.path()).unwrap(), original);
}

#[test]
fn existing_damaged_or_newer_library_is_never_rebuilt() {
    let fixture = Fixture::new();
    let company = fixture.open();
    company
        .connection()
        .unwrap()
        .pragma_update(None, "user_version", 999)
        .unwrap();
    let before = fs::read(company.path()).unwrap();
    assert!(
        Company::open_at(&fixture.home, &fixture.config)
            .unwrap_err()
            .contains("版本")
    );
    assert_eq!(fs::read(company.path()).unwrap(), before);
    for bytes in [b"not a database".as_slice(), b""] {
        fs::write(company.path(), bytes).unwrap();
        assert!(Company::open_at(&fixture.home, &fixture.config).is_err());
        assert_eq!(fs::read(company.path()).unwrap(), bytes);
    }
}

#[test]
fn current_appointments_override_history_without_fabricating_a_promotion() {
    let f = Fixture::new();
    let team = TEAM.replacen(
        "status = \"trial\"\nstart_date = 2021-02-01",
        "status = \"active\"\nstart_date = 2021-02-01",
        1,
    );
    fs::write(f.home.join("organization/team.toml"), team).unwrap();
    let company = f.open();
    let active = &company.profiles().unwrap()[1];
    assert_eq!(active.status, "正式");
    assert_eq!(active.department, None);
    company
        .set_department("GH-0002", Some("组织发展部"))
        .unwrap();
    assert_eq!(
        company.profiles().unwrap()[1].department.as_deref(),
        Some("组织发展部")
    );
    company.set_department("GH-0002", None).unwrap();
    assert_eq!(company.profiles().unwrap()[1].status, "正式");
    assert_eq!(company.profiles().unwrap()[0].status, "试用");
}

#[test]
fn import_retains_history_and_separates_formal_department_from_trial() {
    let fixture = Fixture::new();
    fs::write(
        fixture.home.join("organization/pilot-seed.toml"),
        r#"
root = "King"
[role_tags]
org-development = "组织发展"
desktop-ui = "桌面界面"
[acting]
GH-0001 = "组织发展职责"
[skill_labels]
gpui-development = "GPUI 桌面开发"
rust-best-practices = "Rust 工程实践"
"#,
    )
    .unwrap();
    let dir = fixture.home.join("organization/reviews");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(REVIEW_NAME), REVIEW).unwrap();
    let company = fixture.open();
    let profiles = company.profiles().unwrap();
    assert_eq!(
        profiles
            .iter()
            .map(|p| p.employee_id.as_str())
            .collect::<Vec<_>>(),
        ["GH-0001", "GH-0002", "GH-0004"]
    );
    assert!(
        profiles
            .iter()
            .all(|p| p.status == "试用" && p.department.is_none())
    );
    assert_eq!(profiles[0].acting.as_deref(), Some("组织发展职责"));
    assert_eq!(profiles[0].direction, "组织发展部负责人");
    assert_eq!(profiles[0].tags[0].name, "组织发展");
    assert_eq!(profiles[1].tags[0].name, "桌面界面");
    assert_eq!(
        profiles[1].skills,
        ["gpui-development", "rust-best-practices"]
    );
    assert_eq!(profiles[2].direction, "质量保障");
    assert_eq!(company.departments().unwrap().len(), 3);
    let rows = company.employees().unwrap();
    assert_eq!(rows[0].reviews, 1);
    assert_eq!(rows[0].start_date, "2020-01-01");
    assert_eq!(rows[1].reviews, 0);
    assert_eq!(rows[1].skills, ["GPUI 桌面开发", "Rust 工程实践"]);
    assert_eq!(rows[1].department, "未分配");
    assert_eq!(rows[1].title, "桌面界面工程师");
    assert!(rows[2].start_date.is_empty());
    assert!(rows.iter().all(|row| row.model_error.is_some()));
    assert!(
        serde_json::to_value(&rows[0])
            .unwrap()
            .get("model")
            .is_none()
    );
    let conn = company.connection().unwrap();
    assert_eq!(count(&conn, "roles"), 3);
    assert_eq!(count(&conn, "employees"), 4);
    assert_eq!(count(&conn, "appointments"), 3);
    assert_eq!(count(&conn, "employee_skills"), 4);
    assert_eq!(count(&conn, "memories"), 0);
    assert_eq!(count(&conn, "reviews"), 1);
    let raw: String = conn
        .query_row("SELECT original_json FROM reviews", [], |r| r.get(0))
        .unwrap();
    assert_eq!(raw, REVIEW);
    let limits: String = conn
        .query_row(
            "SELECT limits FROM appointments WHERE employee_id='GH-0001'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(limits, "禁止自评");
    assert!(Company::ensure_person(&conn, "GH-0003").is_err());
    Company::ensure_person(&conn, "GH-0004").unwrap();
    assert!(
        conn.execute(
            "INSERT INTO employee_skills VALUES ('GH-9999','technical-writing',0)",
            []
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(dir.join(REVIEW_NAME)).unwrap(), REVIEW);
}

#[test]
fn department_does_not_change_employment_and_reopen_never_reimports() {
    let f = Fixture::new();
    let company = f.open();
    let initial = company.profiles().unwrap();
    company
        .set_department("GH-0004", Some("质量保障部"))
        .unwrap();
    assert!(
        company
            .set_department("GH-0003", Some("工程研发部"))
            .is_err()
    );
    assert!(company.set_department("GH-0001", Some("不存在")).is_err());
    assert!(company.set_department("GH-0001", Some("")).is_err());
    fs::write(f.home.join("organization/team.toml"), "broken").unwrap();
    let reopened = f.open();
    let mut expected = initial.clone();
    expected[2].department = Some("质量保障部".into());
    assert_eq!(reopened.profiles().unwrap(), expected);
    assert_eq!(company.employees().unwrap()[2].department, "质量保障部");
    fs::remove_file(f.home.join("organization/team.toml")).unwrap();
    reopened.set_department("GH-0004", None).unwrap();
    assert_eq!(f.open().profiles().unwrap(), initial);
}

#[test]
fn shared_tags_keep_evidence_private_and_match_all_name_fragments() {
    let f = Fixture::new();
    let company = f.open();
    let initial = company.profiles().unwrap();
    let link =
        |id, evidence| company.assign_tag(id, "verified", "Rust 审查", "代码审查能力", evidence);
    for evidence in [None, Some(" "), Some("代码审查能力"), Some("Rust 审查")] {
        assert!(link("GH-0001", evidence).is_err());
    }
    assert!(link("GH-0003", Some("评审甲")).is_err());
    assert!(
        company
            .assign_tag("GH-0001", "admin", "任命", "说明", None)
            .is_err()
    );
    assert!(
        company
            .assign_tag("GH-0001", "identity", " ", "说明", None)
            .is_err()
    );
    assert_eq!(company.profiles().unwrap(), initial);
    link("GH-0001", Some("评审甲")).unwrap();
    link("GH-0002", Some("评审乙")).unwrap();
    assert!(
        company
            .assign_tag("GH-0001", "verified", "RUST 审查", "不同说明", Some("凭证"))
            .is_err()
    );
    company
        .assign_tag("GH-0002", "identity", "协作者", "参与协作", None)
        .unwrap();
    let catalog = company.tags().unwrap();
    assert!(
        catalog
            .iter()
            .all(|t| t.kind == "topic" && t.evidence.is_none())
    );
    let verified: Vec<_> = catalog.iter().filter(|t| t.name == "Rust 审查").collect();
    assert_eq!(verified.len(), 1);
    let id = verified[0].id;
    let all = company.candidates(&["ruST".into()]).unwrap();
    assert_eq!(all.len(), 2);
    for (profile, proof) in all.iter().zip(["评审甲", "评审乙"]) {
        assert_eq!(
            profile
                .tags
                .iter()
                .find(|t| t.id == id)
                .unwrap()
                .evidence
                .as_deref(),
            Some(proof)
        );
        assert_eq!(profile.status, "试用");
        assert!(
            profile
                .tags
                .iter()
                .any(|t| t.id == id && t.kind == "verified")
        );
        assert!(profile.department.is_none());
    }
    let both = company
        .candidates(&["审".into(), "桌".into(), "协".into()])
        .unwrap();
    assert_eq!(both, [all[1].clone()]);
    assert!(company.candidates(&["%".into()]).unwrap().is_empty());
    assert!(company.candidates(&["".into()]).is_err());
    company.remove_tag("GH-0001", id).unwrap();
    assert!(company.remove_tag("GH-0001", id).is_err());
    assert_eq!(f.open().candidates(&["审".into()]).unwrap(), both);
    company.remove_tag("GH-0002", id).unwrap();
    assert_eq!(company.tags().unwrap(), catalog);
    assert_eq!(company.profiles().unwrap()[0], initial[0]);
}

#[test]
fn python_review_name_accepts_unicode_and_rejects_a_mismatched_digest() {
    // Python 3.15 按 Home 的 review_name 生成，规范化结果为 "strasse iv café aa"。
    assert_review_import(
        "Straße  Ⅳ  Cafe\u{301} Ａ𝐀",
        "GH-0001-542e6932f303b05ddced3cd9e8587dd80faa1647d3c007eb8516d2725f78056c.json",
    );
}

#[test]
fn python_review_name_handles_mtavruli_and_special_case_folds() {
    // Python 3.15.2 / Unicode 17，格鲁吉亚大写字母及完整折叠中的特殊映射。
    assert_review_import(
        "T-\u{1c90}",
        "GH-0001-0af88c5135bffee53a15095329739a08f05911df62d7f321f87112a3b57f6ccd.json",
    );
    assert_review_import(
        "T-ß \u{13a0}\u{ab70} İ Σςσ",
        "GH-0001-84e2817cddac43930a11fec5447f1a7ae7c562ac48d5f99d2b1fc81dcce422ab.json",
    );
}

fn assert_review_import(task: &str, filename: &str) {
    let raw = REVIEW.replace("T-1", task);
    let f = Fixture::new();
    let reviews = f.home.join("organization/reviews");
    fs::create_dir(&reviews).unwrap();
    fs::write(reviews.join(REVIEW_NAME), &raw).unwrap();
    let err = Company::open_at(&f.home, &f.config).unwrap_err();
    assert!(err.contains("任务编号摘要不符"), "{err}");

    fs::rename(reviews.join(REVIEW_NAME), reviews.join(filename)).unwrap();
    let company = f.open();
    assert_eq!(company.employees().unwrap()[0].reviews, 1);
    let saved: String = company
        .connection()
        .unwrap()
        .query_row(
            "SELECT original_json FROM reviews WHERE source_file=?1",
            [filename],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, raw);
}

#[test]
fn invalid_import_rolls_back_and_leaves_no_partial_database() {
    let f = Fixture::new();
    let reviews = f.home.join("organization/reviews");
    fs::create_dir(&reviews).unwrap();
    for invalid in [
        "{".to_owned(),
        REVIEW.replace("work", "interview"),
        REVIEW.replace("King", "甲"),
        REVIEW.replace("T-1", "T-2"),
    ] {
        fs::write(reviews.join(REVIEW_NAME), invalid).unwrap();
        assert!(
            Company::open_at(&f.home, &f.config)
                .unwrap_err()
                .contains("评审")
        );
        let dir = fs::read_dir(f.config.join("agent-company/pilot/v2"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
    }
    fs::write(reviews.join(REVIEW_NAME), REVIEW).unwrap();
    let company = f.open();
    assert_eq!(company.employees().unwrap()[0].reviews, 1);
}

#[test]
fn homes_are_bound_and_formal_files_are_untouched() {
    let first = Fixture::new();
    let second = Fixture::new();
    let config = &first.config;
    fs::create_dir_all(config.join("agent-company")).unwrap();
    let protected = [
        config.join("graphite.db"),
        config.join("agent-company/agent_company.db"),
    ];
    for path in &protected {
        fs::write(path, b"sentinel").unwrap();
    }
    assert!(Company::open_at(&first.home, &first.home.join("bad-config")).is_err());
    assert!(!first.home.join("bad-config").exists());
    let a = first.open();
    let b = Company::open_at(&second.home, config).unwrap();
    assert_ne!(a.path(), b.path());
    assert_eq!(
        a.path(),
        Company::open_at(&first.home.join("."), config)
            .unwrap()
            .path()
    );
    assert_eq!(a.path().file_name().unwrap(), "agent_company.db");
    assert_eq!(a.path().parent().unwrap().file_name().unwrap().len(), 64);
    assert!(
        a.path().starts_with(
            config
                .canonicalize()
                .unwrap()
                .join("agent-company/pilot/v2")
        )
    );
    a.set_department("GH-0001", Some("工程研发部")).unwrap();
    assert_eq!(b.profiles().unwrap()[0].department, None);
    fs::copy(a.path(), b.path()).unwrap();
    assert!(b.profiles().is_err());
    assert!(Company::open_at(&second.home, config).is_err());
    for path in &protected {
        assert_eq!(fs::read(path).unwrap(), b"sentinel");
    }
    assert_eq!(
        fs::read_to_string(first.home.join("organization/team.toml")).unwrap(),
        TEAM
    );
}

#[test]
fn concurrent_first_open_publishes_only_one_complete_database() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Company>();
    let fixture = Arc::new(Fixture::new());
    let gate = Arc::new(Barrier::new(4));
    let threads: Vec<_> = (0..4)
        .map(|i| {
            let f = fixture.clone();
            let gate = gate.clone();
            std::thread::spawn(move || {
                gate.wait();
                let company = f.open();
                company
                    .assign_tag("GH-0001", "identity", &format!("并发{i}"), "隔离测试", None)
                    .unwrap();
                company.path().to_owned()
            })
        })
        .collect();
    let paths: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    let company = fixture.open();
    assert!(paths.iter().all(|p| p == company.path()));
    assert_eq!(company.profiles().unwrap()[0].tags.len(), 5);
    assert_eq!(count(&company.connection().unwrap(), "appointments"), 3);
}

fn copy_org(source: &Path, destination: &Path) {
    fs::copy(source.join("team.toml"), destination.join("team.toml")).unwrap();
    let seed = source.join("pilot-seed.toml");
    if seed.try_exists().unwrap() {
        fs::copy(seed, destination.join("pilot-seed.toml")).unwrap();
    }
    for folder in ["reviews", "avatars"] {
        let from = source.join(folder);
        if !from.exists() {
            continue;
        }
        let to = destination.join(folder);
        fs::create_dir(&to).unwrap();
        for file in fs::read_dir(from).unwrap() {
            let file = file.unwrap();
            assert!(file.file_type().unwrap().is_file());
            fs::copy(file.path(), to.join(file.file_name())).unwrap();
        }
    }
}

#[test]
#[ignore = "显式提供源目录，仅读取并复制到临时 Home 和配置目录后验证"]
fn import_home_copy() {
    let source = PathBuf::from(std::env::var_os("PG_EMPLOYEE_SOURCE_HOME").unwrap());
    let f = Fixture::new();
    copy_org(&source.join("organization"), &f.home.join("organization"));
    let original = roster::load_from(&f.home).unwrap();
    let company = f.open();
    let saved = fs::read(company.path()).unwrap();
    let db = company.connection().unwrap();
    for table in [
        "departments",
        "roles",
        "employees",
        "skills",
        "employee_skills",
        "appointments",
        "reviews",
        "memories",
    ] {
        println!("{table} {}", count(&db, table));
    }
    let profiles = company.profiles().unwrap();
    let people = company.employees().unwrap();
    let snapshot = company.organization().unwrap();
    let seed_path = f.home.join("organization/pilot-seed.toml");
    let seed: toml::Table = if seed_path.exists() {
        toml::from_str(&fs::read_to_string(seed_path).unwrap()).unwrap()
    } else {
        toml::Table::new()
    };
    let value = |section: &str, id: &str| {
        seed.get(section)
            .and_then(|table| table.get(id))
            .and_then(toml::Value::as_str)
    };
    assert_eq!(profiles.len(), original.len());
    assert_eq!(people.len(), original.len());
    for ((before, after), p) in original.iter().zip(&people).zip(&profiles) {
        assert_eq!(before.id, p.employee_id);
        assert_eq!(before.id, after.id);
        assert_eq!(before.name, after.name);
        assert_eq!(before.status, after.status);
        assert_eq!(before.reports_to, after.reports_to);
        assert_eq!(before.start_date, after.start_date);
        assert_eq!(p.skills.len(), before.skills.len());
        let labels: Vec<_> = p
            .skills
            .iter()
            .map(|s| value("skill_labels", s).unwrap_or(s).to_owned())
            .collect();
        assert_eq!(after.skills, labels);
        assert_eq!(p.acting.as_deref(), value("acting", &p.employee_id));
        let edit = &snapshot
            .staff
            .iter()
            .find(|s| s.employee_id == p.employee_id)
            .unwrap()
            .edit;
        for role in &edit.role_ids {
            if let Some(label) = value("role_tags", role) {
                assert!(p.tags.iter().any(|tag| tag.name == label));
            }
        }
        assert_eq!(before.reviews, after.reviews);
        assert_eq!(
            before.model.as_ref().unwrap().title(),
            after.model.as_ref().unwrap().title()
        );
        assert!(p.tags.iter().all(|tag| tag.kind == "direction"));
        assert!(p.department.is_none());
        println!(
            "{} {} {} {} {} {:?} {} {}",
            p.employee_id,
            p.name,
            p.direction,
            p.status,
            after.department,
            p.acting,
            after.start_date,
            p.skills.join(",")
        );
    }
    assert_eq!(f.open().profiles().unwrap(), profiles);
    let avatars = f.home.join("organization/avatars");
    for row in &people {
        let asset = format!("{}.glb", row.id);
        assert_eq!(
            fs::read(avatars.join(&asset)).unwrap(),
            fs::read(source.join("organization/avatars").join(&asset)).unwrap()
        );
    }
    fs::remove_file(avatars.join(format!("{}.glb", people[0].id))).unwrap();
    let reloaded = f.open().employees().unwrap();
    assert!(reloaded[0].model.is_none() && reloaded[0].model_error.is_some());
    assert!(reloaded[1..].iter().all(|row| row.model.is_some()));
    assert_eq!(fs::read(company.path()).unwrap(), saved);
}
