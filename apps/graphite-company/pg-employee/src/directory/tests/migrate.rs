use std::fs;
use std::path::PathBuf;

use graphite_company_model::{AppointmentStatus, EmployeeTagKind, EmploymentStatus, MemoryStatus};
use sha2::{Digest, Sha256};
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

use super::*;
use crate::company::{Company, StaffEdit};

const TEAM: &str = r#"
[[roles]]
id = "desktop-ui"
department = "工程研发部"
title = "桌面界面工程师"

[[roles]]
id = "org-development"
department = "组织发展部"
title = "负责人"

[[roles]]
id = "qa"
department = "质量保障部"
title = "质量保障工程师"

[[employees]]
id = "GH-0001"
name = "甲"
skills = ["skill-id", "other-id"]

[[employees]]
id = "GH-0002"
name = "乙"
kind = "AI"
skills = ["skill-id"]

[[appointments]]
employee_id = "GH-0001"
role = "desktop-ui"
reports_to = "King"
status = "trial"
start_date = 2020-01-01
review = "实际工作评审"
limits = "限制"

[[appointments]]
employee_id = "GH-0002"
role = "qa"
reports_to = "King"
status = "active"
start_date = 2020-02-01

[[appointments]]
employee_id = "GH-0002"
role = "org-development"
reports_to = "King"
status = "departed"
start_date = 2019-01-01
end_date = 2019-12-31
"#;

const REVIEW_NAME: &str =
    "GH-0001-46e9bc3476c92ea24fb17adac6cd9cdacff7a34a5c753100787da5a29984f836.json";
const REVIEW: &str = r#"{
    "employee_id":"GH-0001", "kind":"work", "task":"T-1",
    "role":"desktop-ui", "start_date":"2020-01-01", "date":"2020-01-02",
    "reviewer":"King", "skill":"skill-id", "comment":"测试资料，仅在临时目录",
    "evidence":"example.txt",
    "sha256":"2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df"
}
"#;

fn task_digest(task: &str) -> String {
    let folded: String = task
        .nfkc()
        .flat_map(char::to_lowercase)
        .case_fold()
        .collect();
    let normalized = folded
        .split(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    format!("{:x}", Sha256::digest(normalized))
}

fn write_seed(home: &Path) {
    fs::write(
        home.join("organization/pilot-seed.toml"),
        r#"
role_tags = { "desktop-ui" = "界面特化" }
acting = { "GH-0002" = "暂代测试" }
skill_labels = { "skill-id" = "技能一", "other-id" = "技能二", "qa-skill" = "质量技能" }
"#,
    )
    .unwrap();
}

fn extended_team() -> String {
    format!(
        "{TEAM}\n[[roles]]
id = \"king\"
department = \"组织发展部\"
title = \"总控负责人\"

[[roles]]
id = \"quality-assurance-reviewer\"
department = \"质量保障部\"
title = \"质量评审员\"

[[employees]]
id = \"GH-0000\"
name = \"King\"
kind = \"AI\"
skills = []

[[employees]]
id = \"GH-0007\"
name = \"陆衡之\"
skills = [\"qa-skill\"]

[[appointments]]
employee_id = \"GH-0000\"
role = \"king\"
reports_to = \"King\"
status = \"active\"
start_date = 2020-01-01

[[appointments]]
employee_id = \"GH-0007\"
role = \"quality-assurance-reviewer\"
reports_to = \"King\"
status = \"trial\"
start_date = 2020-01-01
"
    )
}

fn write_review(home: &Path, employee: &str, task: &str, role: &str) -> String {
    let filename = format!("{employee}-{}.json", task_digest(task));
    let raw = format!(
        r#"{{
    "employee_id":"{employee}", "kind":"work", "task":"{task}",
    "role":"{role}", "start_date":"2020-01-01", "date":"2020-01-02",
    "reviewer":"King", "comment":"补建评审，仅在临时目录",
    "evidence":"qa.txt",
    "sha256":"2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df"
}}
"#
    );
    fs::write(home.join("organization/reviews").join(&filename), &raw).unwrap();
    raw
}

fn prepare_v2(fixture: &Fixture) -> (PathBuf, Vec<u8>, String) {
    let home = &fixture.home;
    fs::create_dir_all(home.join("organization/reviews")).unwrap();
    fs::write(home.join("organization/team.toml"), TEAM).unwrap();
    fs::write(home.join("organization/reviews").join(REVIEW_NAME), REVIEW).unwrap();
    write_seed(home);
    let company = Company::open_at(home, &fixture.config).unwrap();
    let v2_path = company.path().to_path_buf();
    company
        .edit_staff(
            "GH-0001",
            &StaffEdit {
                name: "v2 甲".into(),
                direction: "v2 方向".into(),
                acting: Some("暂代一".into()),
                manager_id: None,
                role_ids: vec!["desktop-ui".into()],
                skills: vec!["skill-id".into(), "other-id".into()],
            },
        )
        .unwrap();
    company.set_root_name("试验顶层").unwrap();
    company
        .set_department("GH-0001", Some("工程研发部"))
        .unwrap();
    company
        .set_department("GH-0002", Some("质量保障部"))
        .unwrap();
    for (employee, kind, name, desc, evidence) in [
        ("GH-0001", "identity", "身份标签", "身份说明", None),
        (
            "GH-0001",
            "verified",
            "专长标签",
            "专长说明",
            Some("独立凭证"),
        ),
        ("GH-0002", "topic", "主题标签", "主题说明", None),
    ] {
        company
            .assign_tag(employee, kind, name, desc, evidence)
            .unwrap();
    }
    let tags = company.tags().unwrap();
    let identity = tags.iter().find(|tag| tag.name == "身份标签").unwrap().id;
    company
        .register_target("project", "proj-1", "项目 一")
        .unwrap();
    company
        .register_target("document", "doc-1", "文档 一")
        .unwrap();
    company
        .link_tag(identity, "project", "proj-1", "topic", None)
        .unwrap();
    company
        .link_tag(identity, "document", "doc-1", "topic", None)
        .unwrap();
    let old = company
        .remember("GH-0001", "项目甲", "模块甲", "旧结论", "凭证A")
        .unwrap();
    let new = company
        .remember("GH-0001", "项目甲", "模块甲", "新结论", "凭证B")
        .unwrap();
    company.verify_memory("GH-0001", old).unwrap();
    company.verify_memory("GH-0001", new).unwrap();
    company.supersede_memory("GH-0001", old, new).unwrap();
    company
        .remember("GH-0001", "项目甲", "模块甲", "待核实", "凭证C")
        .unwrap();
    company
        .remember("GH-0002", "归档项目", "模块", "归档保留", "凭证D")
        .unwrap();
    company.archive_project("归档项目").unwrap();
    let added = company
        .add_trial(&StaffEdit {
            name: "v2 新人".into(),
            direction: String::new(),
            acting: None,
            manager_id: None,
            role_ids: vec!["desktop-ui".into()],
            skills: vec!["skill-id".into()],
        })
        .unwrap();
    assert_eq!(added, "GH-0003");
    let before = fs::read(&v2_path).unwrap();

    fs::write(home.join("organization/team.toml"), extended_team()).unwrap();
    let raw_review = write_review(home, "GH-0007", "T-7", "quality-assurance-reviewer");
    let avatars = home.join("organization/avatars");
    fs::create_dir_all(&avatars).unwrap();
    fs::write(avatars.join("GH-0007.glb"), sample_glb("GH-0007")).unwrap();
    fs::write(avatars.join("GH-0002.glb"), b"invalid avatar").unwrap();
    let _ = raw_review;
    (v2_path, before, REVIEW.to_owned())
}

#[test]
fn migrates_all_v2_tables_supplements_roster_and_is_idempotent() {
    let fixture = Fixture::new();
    let (v2_path, v2_before, review_raw) = prepare_v2(&fixture);
    let home = fixture.home.clone();
    let directory = EmployeeDirectory::open_at(&fixture.config.with_file_name("独立目标")).unwrap();
    directory
        .add_employee(
            &id("GH-0099"),
            EmploymentStatus::Active,
            None,
            &edit("已有员工"),
        )
        .unwrap();
    let report = crate::offline::migrate(&directory, &v2_path, &home).unwrap();
    assert!(report.migrated && !report.already_migrated);
    let reported_v2 = PathBuf::from(report.v2_database.as_ref().unwrap());
    assert_eq!(
        reported_v2.canonicalize().unwrap(),
        v2_path.canonicalize().unwrap()
    );
    assert_eq!(report.source_counts.len(), 16);
    assert_eq!(report.source_counts["employees"], 3);
    assert_eq!(report.avatar_errors, ["GH-0002.glb 无效"]);
    assert_eq!(report.imported, 3);
    assert_eq!(report.supplemented, 2);
    assert_eq!(report.skipped, 0);
    assert_eq!(report.total, 6);
    assert_eq!(report.supplemented_ids, ["GH-0000", "GH-0007"]);
    assert_eq!(report.sources["GH-0000"], "roster");
    assert_eq!(report.sources["GH-0007"], "roster");
    assert_eq!(report.sources["GH-0001"], "v2");
    assert_eq!(report.sources["GH-0003"], "v2");
    assert_eq!(report.sources["GH-0099"], "existing");
    let backup = PathBuf::from(report.backup_path.as_ref().unwrap());
    assert!(backup.is_file());
    assert_eq!(
        backup.parent().unwrap().canonicalize().unwrap(),
        v2_path.parent().unwrap().canonicalize().unwrap()
    );
    let name = backup.file_name().unwrap().to_string_lossy();
    assert!(name.starts_with("agent_company.backup-") && name.ends_with(".db"));
    assert_eq!(fs::read(&v2_path).unwrap(), v2_before);
    let migrated_at = report.migrated_at.unwrap();

    let snapshot = directory.snapshot().unwrap();
    assert_eq!(snapshot.meta.root, "试验顶层");
    assert_eq!(snapshot.employees.len(), 6);
    assert!(
        snapshot
            .meta
            .departments
            .iter()
            .any(|d| d.name == "工程研发部")
    );
    assert!(snapshot.meta.roles.iter().any(|r| r.id == "desktop-ui"));
    assert_eq!(
        snapshot.meta.skill_labels["skill-id"].as_deref(),
        Some("技能一")
    );
    assert_eq!(
        snapshot.meta.skill_labels["qa-skill"].as_deref(),
        Some("质量技能")
    );
    assert!(
        snapshot
            .meta
            .legacy_tag_targets
            .iter()
            .any(|target| target.target_id == "proj-1" && target.title == "项目 一")
    );
    assert!(
        snapshot
            .meta
            .archived_projects
            .iter()
            .any(|item| item.project == "归档项目")
    );

    let first = snapshot.employee(&id("GH-0001")).unwrap();
    assert_eq!(first.profile.name, "v2 甲");
    assert_eq!(first.profile.status, EmploymentStatus::Trial);
    assert_eq!(first.profile.direction, "v2 方向");
    assert_eq!(first.profile.acting.as_deref(), Some("暂代一"));
    assert_eq!(first.profile.role_ids, ["desktop-ui"]);
    assert_eq!(first.profile.skills, ["skill-id", "other-id"]);
    assert_eq!(
        first.profile.department.as_ref().map(|d| d.name.as_str()),
        Some("工程研发部")
    );
    assert_eq!(
        first.profile.appointments[0].status,
        AppointmentStatus::Trial
    );
    assert_eq!(
        first.profile.appointments[0].review.as_deref(),
        Some("实际工作评审")
    );
    assert_eq!(
        first.profile.appointments[0].limits.as_deref(),
        Some("限制")
    );
    assert!(
        first
            .tags
            .iter()
            .any(|tag| tag.kind == EmployeeTagKind::Identity && tag.name == "身份标签")
    );
    assert!(
        first
            .tags
            .iter()
            .any(|tag| tag.kind == EmployeeTagKind::Verified
                && tag.evidence.as_deref() == Some("独立凭证"))
    );
    assert!(
        first
            .tags
            .iter()
            .any(|tag| tag.kind == EmployeeTagKind::Direction && tag.name == "界面特化")
    );
    let old = first
        .memories
        .iter()
        .find(|m| m.summary == "旧结论")
        .unwrap();
    assert_eq!(old.status, MemoryStatus::Superseded);
    assert!(old.superseded_at.is_some());
    assert!(old.superseded_by.is_some());
    assert!(
        first
            .memories
            .iter()
            .any(|m| m.summary == "待核实" && m.status == MemoryStatus::Pending)
    );
    assert_eq!(first.reviews.len(), 1);
    assert_eq!(first.reviews[0].source_file, REVIEW_NAME);
    assert_eq!(first.reviews[0].original_json, review_raw);
    assert_eq!(first.reviews[0].comment, "测试资料，仅在临时目录");

    let second = snapshot.employee(&id("GH-0002")).unwrap();
    assert_eq!(second.profile.kind.as_deref(), Some("AI"));
    assert_eq!(second.profile.acting.as_deref(), Some("暂代测试"));
    assert_eq!(second.profile.status, EmploymentStatus::Active);
    assert_eq!(second.profile.appointments.len(), 2);
    assert!(
        second
            .profile
            .appointments
            .iter()
            .any(|a| a.role == "org-development" && a.status == AppointmentStatus::Departed)
    );
    assert!(
        second
            .memories
            .iter()
            .any(|m| m.summary == "归档保留" && m.status == MemoryStatus::Pending)
    );
    assert_eq!(
        directory
            .avatar_bytes(&id("GH-0002"))
            .unwrap_err()
            .to_string(),
        "员工 GH-0002 没有固定形象"
    );

    let added = snapshot.employee(&id("GH-0003")).unwrap();
    assert_eq!(added.profile.name, "v2 新人");
    assert_eq!(added.profile.status, EmploymentStatus::Trial);
    assert_eq!(added.profile.role_ids, ["desktop-ui"]);

    let king = snapshot.employee(&id("GH-0000")).unwrap();
    assert_eq!(king.profile.name, "King");
    assert_eq!(king.profile.status, EmploymentStatus::Active);
    assert_eq!(king.profile.manager_id, None);
    assert_eq!(king.profile.role_ids, ["king"]);
    assert!(
        king.tags
            .iter()
            .any(|tag| tag.kind == EmployeeTagKind::Direction && tag.name == "总控负责人")
    );

    let review_employee = snapshot.employee(&id("GH-0007")).unwrap();
    assert_eq!(review_employee.profile.name, "陆衡之");
    assert_eq!(review_employee.profile.status, EmploymentStatus::Trial);
    assert_eq!(review_employee.profile.manager_id, None);
    assert_eq!(
        review_employee.profile.role_ids,
        ["quality-assurance-reviewer"]
    );
    assert_eq!(review_employee.profile.skills, ["qa-skill"]);
    assert_eq!(review_employee.reviews.len(), 1);
    assert_eq!(review_employee.reviews[0].task, "T-7");
    let avatar = directory.avatar_bytes(&id("GH-0007")).unwrap();
    assert_eq!(avatar, sample_glb("GH-0007"));
    assert_eq!(
        snapshot.employee(&id("GH-0099")).unwrap().profile.name,
        "已有员工"
    );

    let candidates = directory.candidates(&["身份".into()]).unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].employee_id, "GH-0001");
    assert!(candidates[0].tags.iter().all(|tag| tag.evidence.is_none()));
    let identity = snapshot
        .meta
        .tag_dictionary
        .iter()
        .find(|tag| tag.name == "身份标签")
        .unwrap();
    let uses = directory.tag_uses(identity.id).unwrap();
    let kinds: Vec<_> = uses
        .iter()
        .map(|item| (item.target.target_type.as_str(), item.kind.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("document", "topic"),
            ("employee", "identity"),
            ("project", "topic")
        ]
    );
    assert!(!serde_json::to_string(&uses).unwrap().contains("独立凭证"));
    let project_hits = directory
        .find_tagged(&["身份".into()], Some("project"))
        .unwrap();
    assert_eq!(project_hits[0].target_id, "proj-1");
    assert_eq!(
        directory.target_tags("document", "doc-1").unwrap()[0].id,
        identity.id
    );
    let personal = directory.target_tags("employee", "GH-0001").unwrap();
    assert!(personal.iter().any(|tag| tag.evidence.is_some()));

    let company = Company::open_at(&home, &fixture.config).unwrap();
    assert!(
        company
            .profiles()
            .unwrap()
            .iter()
            .any(|profile| profile.employee_id == "GH-0001" && profile.name == "v2 甲")
    );

    let count_backups = || {
        fs::read_dir(v2_path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("agent_company.backup-")
            })
            .count()
    };
    let backups_before = count_backups();
    let again = crate::offline::migrate(&directory, &v2_path, &home).unwrap();
    assert!(again.already_migrated && !again.migrated);
    assert_eq!(again.backup_path, report.backup_path);
    assert_eq!(again.migrated_at, Some(migrated_at));
    assert_eq!(again.skipped, 6);
    assert_eq!(again.total, 6);
    assert_eq!(count_backups(), backups_before);

    // 即使去掉完成标记，按 employee_id 再次迁移也不新增或覆盖节点。
    let pointer = rusqlite::Connection::open(directory.pointer_database()).unwrap();
    pointer
        .execute("DELETE FROM company_meta WHERE key=?1", [KEY_MIGRATED_AT])
        .unwrap();
    drop(pointer);
    let repeated = crate::offline::migrate(&directory, &v2_path, &home).unwrap();
    assert!(repeated.migrated && !repeated.already_migrated);
    assert_eq!(repeated.imported, 0);
    assert_eq!(repeated.supplemented, 0);
    assert!(repeated.supplemented_ids.is_empty());
    assert_eq!(repeated.skipped, 5);
    assert_eq!(repeated.total, 6);
    let snapshot = directory.snapshot().unwrap();
    assert_eq!(snapshot.employees.len(), 6);
    assert_eq!(
        snapshot.employee(&id("GH-0001")).unwrap().profile.name,
        "v2 甲"
    );
    assert_eq!(
        snapshot.employee(&id("GH-0099")).unwrap().profile.name,
        "已有员工"
    );
    assert_eq!(count_backups(), backups_before + 1);
    let third = crate::offline::migrate(&directory, &v2_path, &home).unwrap();
    assert!(third.already_migrated);
    assert_eq!(third.skipped, 6);
}

#[test]
fn migration_without_v2_supplements_roster_and_bad_explicit_library_aborts() {
    let fixture = Fixture::new();
    fs::write(fixture.home.join("organization/team.toml"), TEAM).unwrap();
    let directory = EmployeeDirectory::open_at(&fixture.config.with_file_name("独立目标")).unwrap();
    let report = directory
        .ensure_migrated_with_home(Some(&fixture.home))
        .unwrap();
    assert!(report.migrated);
    assert_eq!(report.v2_database, None);
    assert_eq!(report.backup_path, None);
    assert_eq!(report.imported, 0);
    assert_eq!(report.supplemented, 2);
    assert_eq!(report.supplemented_ids, ["GH-0001", "GH-0002"]);
    let snapshot = directory.snapshot().unwrap();
    assert_eq!(snapshot.employees.len(), 2);
    assert_eq!(snapshot.meta.root, "公司");
    assert_eq!(
        snapshot.employee(&id("GH-0001")).unwrap().profile.name,
        "甲"
    );

    let fixture = Fixture::new();
    let directory = EmployeeDirectory::open_at(&fixture.config.with_file_name("独立目标")).unwrap();
    fs::create_dir_all(&fixture.config).unwrap();
    let missing = fixture.config.join("missing.db");
    assert!(matches!(
        crate::offline::migrate(&directory, &missing, &fixture.home),
        Err(DirectoryError::NotFound(_))
    ));
    assert!(directory.snapshot().unwrap().employees.is_empty());

    let bad = fixture.config.join("bad.db");
    fs::write(&bad, b"not a database").unwrap();
    fs::write(fixture.home.join("organization/team.toml"), TEAM).unwrap();
    assert!(matches!(
        crate::offline::migrate(&directory, &bad, &fixture.home),
        Err(DirectoryError::Corrupt(_))
    ));
    assert_eq!(fs::read(&bad).unwrap(), b"not a database");
    assert!(directory.snapshot().unwrap().employees.is_empty());
}

#[test]
fn corrupt_explicit_library_leaves_v2_and_directory_untouched() {
    let fixture = Fixture::new();
    let (v2_path, v2_before, _) = prepare_v2(&fixture);
    let home = fixture.home.clone();
    let directory = EmployeeDirectory::open_at(&fixture.config.with_file_name("独立目标")).unwrap();
    // 损坏的库在备份前即被拒绝，原库字节、目录和完成标记都不变。
    let corrupt = fixture.config.join("corrupt.db");
    fs::write(&corrupt, b"corrupt").unwrap();
    assert!(crate::offline::migrate(&directory, &corrupt, &home).is_err());
    assert_eq!(fs::read(&corrupt).unwrap(), b"corrupt");
    assert_eq!(fs::read(&v2_path).unwrap(), v2_before);
    assert!(directory.snapshot().unwrap().employees.is_empty());
    let pointer = rusqlite::Connection::open(directory.pointer_database()).unwrap();
    let marked: bool = pointer
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM company_meta WHERE key=?1)",
            [KEY_MIGRATED_AT],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!marked);
}

#[test]
fn existing_v2_requires_explicit_import() {
    let fixture = Fixture::new();
    let dir = fixture.open();
    let (path, _, _) = prepare_v2(&fixture);
    let old = fs::read(&path).unwrap();
    assert!(matches!(
        dir.ensure_migrated_with_home(Some(&fixture.home)),
        Err(DirectoryError::Rejected(_))
    ));
    assert!(dir.snapshot().unwrap().employees.is_empty());
    assert_eq!(fs::read(&path).unwrap(), old);
    let dir = EmployeeDirectory::open_at(&fixture.config.with_file_name("新总览")).unwrap();
    assert!(
        crate::offline::migrate(&dir, &path, &fixture.home)
            .unwrap()
            .migrated
    );
    fs::create_dir_all(dir.config_root().join("agent-company/pilot/v2")).unwrap();
    let dir = EmployeeDirectory::open_at(dir.config_root()).unwrap();
    assert!(
        dir.ensure_migrated_with_home(Some(&fixture.home))
            .unwrap()
            .already_migrated
    );
    assert_eq!(fs::read(path).unwrap(), old);
}

#[test]
fn daily_open_does_not_create_any_overview_beside_v2() {
    let fixture = Fixture::new();
    let (path, original, _) = prepare_v2(&fixture);
    let root = fixture.config.join("agent-company");
    assert!(matches!(
        EmployeeDirectory::open_at(&fixture.config),
        Err(DirectoryError::Rejected(_))
    ));
    assert!(compat::DirectoryCompany::open_at_with_home(&fixture.config, &fixture.home).is_err());
    assert!(!root.join("overview").exists());
    assert!(!root.join("agent_company.db").exists());
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn rejects_unknown_tables_and_dangling_references_without_writing_a_marker() {
    for (sql, expected) in [
        ("CREATE TABLE unexpected(id INTEGER)", "unexpected"),
        ("ALTER TABLE memories ADD COLUMN unseen TEXT", "unseen"),
        (
            "PRAGMA foreign_keys=OFF; UPDATE employee_tags SET tag_id=tag_id+5000",
            "employee_tags",
        ),
    ] {
        let fixture = Fixture::new();
        let (source, _, _) = prepare_v2(&fixture);
        rusqlite::Connection::open(&source)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
        let before = fs::read(&source).unwrap();
        let dir = EmployeeDirectory::open_at(&fixture.config.with_file_name("新总览")).unwrap();
        let error = crate::offline::migrate(&dir, &source, &fixture.home).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert!(dir.initialization_report().unwrap().is_none());
        assert!(dir.snapshot().unwrap().employees.is_empty());
        assert_eq!(fs::read(source).unwrap(), before);
    }
}

#[test]
fn rejects_conflicting_employee_without_overwriting_current_data() {
    let fixture = Fixture::new();
    let (source, original, _) = prepare_v2(&fixture);
    let dir = EmployeeDirectory::open_at(&fixture.config.with_file_name("新总览")).unwrap();
    dir.add_employee(
        &id("GH-0001"),
        EmploymentStatus::Active,
        None,
        &edit("现有档案"),
    )
    .unwrap();
    let before = dir.snapshot().unwrap();
    assert!(matches!(
        crate::offline::migrate(&dir, &source, &fixture.home),
        Err(DirectoryError::Conflict(_))
    ));
    assert!(dir.initialization_report().unwrap().is_none());
    assert_eq!(dir.snapshot().unwrap(), before);
    assert_eq!(fs::read(source).unwrap(), original);
}

#[test]
fn daily_open_writes_only_5_3_and_never_upgrades_old_overviews() {
    for (offset, version) in [(8, 4_u32), (12, 2_u32)] {
        let fixture = Fixture::new();
        fs::write(fixture.home.join("organization/team.toml"), TEAM).unwrap();
        let dir = fixture.open();
        dir.ensure_migrated_with_home(Some(&fixture.home)).unwrap();
        let canvas = dir.overview_folder().join("canvases/overview.graphite");
        let mut old = fs::read(&canvas).unwrap();
        assert_eq!(&old[..8], b"GRAPHITE");
        assert_eq!(&old[8..12], &5_u32.to_le_bytes());
        assert_eq!(&old[12..16], &3_u32.to_le_bytes());
        old[offset..offset + 4].copy_from_slice(&version.to_le_bytes());
        fs::write(&canvas, &old).unwrap();
        assert!(
            compat::DirectoryCompany::open_at_with_home(&fixture.config, &fixture.home).is_err()
        );
        assert_eq!(fs::read(canvas).unwrap(), old);
    }
}
