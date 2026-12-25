use std::collections::HashSet;
use std::fs;
use std::sync::{Arc, Barrier};

use super::{Fixture, count};
use crate::company::{Company, StaffEdit};

const EMPTY: &str = "roles=[]\nemployees=[]\nappointments=[]\n";
const NEW_TEAM: &str = r#"
[[roles]]
id="edit"
title="编辑"
department="文稿组"
[[roles]]
id="proof"
title="校对"
department="印制组"

[[employees]]
id="GH-7610"
name="同名"
skills=["new-tool","extra"]
[[employees]]
id="GH-7620"
name="同名"
skills=[]
[[employees]]
id="GH-7600"
name="新同事"
skills=[]
status="trial"
reports_to="GH-7610"

[[appointments]]
employee_id="GH-7610"
role="edit"
reports_to="GH-7620"
status="trial"
start_date=2020-01-01
[[appointments]]
employee_id="GH-7610"
role="proof"
reports_to="GH-7620"
status="trial"
start_date=2020-01-01
[[appointments]]
employee_id="GH-7620"
role="edit"
reports_to="董事会"
status="active"
start_date=2020-01-01
"#;

fn sample(team: &str, seed: Option<&str>) -> Fixture {
    let f = Fixture::new();
    let org = f.home.join("organization");
    fs::write(org.join("team.toml"), team).unwrap();
    if let Some(seed) = seed {
        fs::write(org.join("pilot-seed.toml"), seed).unwrap();
    }
    f
}

fn trial(name: &str, manager: Option<&str>) -> StaffEdit {
    StaffEdit {
        name: name.to_owned(),
        direction: String::new(),
        acting: None,
        manager_id: manager.map(str::to_owned),
        role_ids: vec![],
        skills: vec![],
    }
}

#[test]
fn root_name_rejects_employee_ids_on_import_and_rename_without_changing_the_root() {
    let f = sample(NEW_TEAM, Some("root='董事会'"));
    let db = f.open();
    let before = db.organization().unwrap();
    for invalid in ["GH-0003", "GH-7620", "gh-7620", "Gh-0012", "gH-20"] {
        let bad_seed = sample(EMPTY, Some(&format!("root='{invalid}'")));
        let seed_error = Company::open_at(&bad_seed.home, &bad_seed.config).unwrap_err();
        assert!(seed_error.contains("工号"));
        assert_eq!(db.set_root_name(invalid).unwrap_err(), seed_error);
        assert_eq!(f.open().organization().unwrap(), before);
        assert_eq!(db.profiles().unwrap()[2].reports_to, "董事会");
    }
    db.set_root_name("联合理事会").unwrap();
    let reopened = f.open();
    assert_eq!(reopened.organization().unwrap().root, "联合理事会");
    assert_eq!(reopened.employees().unwrap()[2].reports_to, "联合理事会");
    assert_eq!(
        reopened.profiles().unwrap()[1].reports_to,
        "同名（GH-7620）"
    );
}

#[test]
fn root_name_matching_an_employee_is_distinguished_only_in_reporting_labels() {
    let f = sample(NEW_TEAM, None);
    let db = f.open();
    db.set_root_name("同名").unwrap();
    db.add_trial(&trial("同名", None)).unwrap();
    assert_eq!(db.organization().unwrap().root, "同名");
    let people = db.profiles().unwrap();
    assert_eq!(people.iter().filter(|p| p.name == "同名").count(), 3);
    assert_eq!(
        people
            .iter()
            .filter(|p| p.reports_to == "同名（组织顶层）")
            .count(),
        2
    );
    assert!(people.iter().any(|p| p.reports_to == "同名（GH-7620）"));
    db.set_root_name("同名（GH-7620）").unwrap();
    let people = db.employees().unwrap();
    assert!(
        people
            .iter()
            .any(|p| p.reports_to == "同名（GH-7620）（组织顶层）")
    );
    assert!(people.iter().any(|p| p.reports_to == "同名（GH-7620）"));
    let seeded = sample(&NEW_TEAM.replace("董事会", "同名"), Some("root='同名'"));
    assert_eq!(
        seeded.open().employees().unwrap()[2].reports_to,
        "同名（组织顶层）"
    );
}

#[test]
fn seed_is_optional_and_only_used_once() {
    let fallback = sample(NEW_TEAM, None);
    let db = fallback.open();
    let org = db.organization().unwrap();
    assert_eq!(org.root, "董事会");
    assert_eq!(org.staff[1].edit.role_ids, ["edit", "proof"]);
    assert_eq!(org.staff[2].edit.role_ids, ["edit"]);
    assert_eq!(org.staff[1].edit.manager_id.as_deref(), Some("GH-7620"));
    let profiles = db.profiles().unwrap();
    assert_eq!(profiles[1].direction, "编辑、校对");
    assert!(profiles[1].acting.is_none());
    assert!(profiles[1].tags.iter().any(|tag| tag.name == "编辑"));
    let people = db.employees().unwrap();
    assert_eq!(people[1].skills, ["new-tool", "extra"]);
    assert_eq!(people[0].reports_to, "同名（GH-7610）");
    assert_eq!(people[1].reports_to, "同名（GH-7620）");
    assert_eq!(people[2].reports_to, "董事会");

    let f = sample(
        NEW_TEAM,
        Some(
            r#"
root="董事会"
[role_tags]
edit="采编"
[acting]
GH-7610="临时值班"
[skill_labels]
new-tool="新工具"
"#,
        ),
    );
    let db = f.open();
    let before = db.profiles().unwrap();
    assert_eq!(before[1].acting.as_deref(), Some("临时值班"));
    assert!(before[1].tags.iter().any(|t| t.name == "采编"));
    assert_eq!(db.employees().unwrap()[1].skills, ["新工具", "extra"]);
    fs::write(f.home.join("organization/pilot-seed.toml"), "broken").unwrap();
    fs::write(f.home.join("organization/team.toml"), EMPTY).unwrap();
    assert_eq!(f.open().profiles().unwrap(), before);
    assert_eq!(f.open().employees().unwrap()[1].skills, ["新工具", "extra"]);
}

#[test]
fn copied_seed_is_optional_and_legacy_skill_names_do_not_leak_into_the_pilot() {
    let source = Fixture::new();
    let source_org = source.home.join("organization");
    for include_seed in [false, true] {
        if include_seed {
            fs::write(
                source_org.join("pilot-seed.toml"),
                r#"
[skill_labels]
gpui-development = "新技能名称"
[acting]
GH-0002 = "协助轮值"
"#,
            )
            .unwrap();
        }
        let target = Fixture::new();
        super::copy_org(&source_org, &target.home.join("organization"));
        let pilot = target.open();
        let rows = pilot.employees().unwrap();
        let profiles = pilot.profiles().unwrap();
        assert_eq!(profiles[0].acting, None);
        assert_eq!(profiles[0].tags[0].name, profiles[0].direction);
        assert_eq!(
            profiles[1].acting.as_deref(),
            include_seed.then_some("协助轮值")
        );
        assert_eq!(
            rows[1].skills[0],
            if include_seed {
                "新技能名称"
            } else {
                "gpui-development"
            }
        );
        assert_eq!(rows[1].skills[1], "rust-best-practices");
        assert_eq!(profiles[1].skills[0], "gpui-development");
    }
}

#[test]
fn import_rejects_missing_ambiguous_conflicting_and_cyclic_references() {
    for invalid in [
        NEW_TEAM.replace("reports_to=\"GH-7620\"", "reports_to=\"GH-9999\""),
        NEW_TEAM.replace(
            "GH-7610\"\n\n[[appointments]]",
            "同名\"\n\n[[appointments]]",
        ),
        NEW_TEAM.replace("董事会", "GH-7600"),
        NEW_TEAM.replace("董事会", "GH-7620"),
        NEW_TEAM.replacen("reports_to=\"GH-7620\"", "reports_to=\"董事会\"", 1),
        NEW_TEAM.replace("reports_to=\"GH-7610\"", "reports_to=\"另一个组织\""),
        NEW_TEAM.replace("reports_to=\"GH-7610\"", "reports_to=\"GH-20\""),
        NEW_TEAM.replace("role=\"proof\"", "role=\"edit\""),
    ] {
        let f = sample(&invalid, None);
        assert!(Company::open_at(&f.home, &f.config).is_err(), "{invalid}");
    }
    for invalid in [
        "root='另一个组织'",
        "[acting]\nGH-9999='未知'",
        "[role_tags]\nmissing='缺失'",
        "[skill_labels]\n'../abc'='非法'",
    ] {
        let f = sample(NEW_TEAM, Some(invalid));
        assert!(Company::open_at(&f.home, &f.config).is_err(), "{invalid}");
    }
}

#[test]
fn empty_company_and_parallel_trials_share_no_ids() {
    let f = sample(EMPTY, None);
    let db = f.open();
    let org = db.organization().unwrap();
    assert_eq!(org.root, "公司");
    assert!(org.staff.is_empty() && org.departments.is_empty() && org.roles.is_empty());
    let gate = Arc::new(Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let gate = gate.clone();
            let db = db.clone();
            std::thread::spawn(move || {
                gate.wait();
                db.add_trial(&trial("重名", None)).unwrap()
            })
        })
        .collect();
    let ids: HashSet<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(ids.len(), 8);
    let snapshot = f.open().organization().unwrap();
    assert_eq!(snapshot.staff.len(), 8);
    for staff in snapshot.staff {
        assert!(ids.contains(&staff.employee_id));
        assert_eq!(staff.edit, trial("重名", None));
    }
    for p in db.profiles().unwrap() {
        assert_eq!(p.status, "试用");
        assert!(p.department.is_none() && p.tags.is_empty());
    }
    assert_eq!(count(&db.connection().unwrap(), "appointments"), 0);
    assert!(!f.home.join("organization/avatars").exists());
}

#[test]
fn changing_organization_does_not_rewrite_independent_facts() {
    let f = sample(NEW_TEAM, None);
    let db = f.open();
    let org = db.organization().unwrap();
    let dept = org
        .roles
        .iter()
        .find(|r| r.id == "edit")
        .unwrap()
        .department_id;
    let other = db.add_department("新组", Some(dept)).unwrap();
    db.add_role("layout", "排版", other).unwrap();
    db.set_department("GH-7610", Some("文稿组")).unwrap();
    let before = db.profiles().unwrap()[1].clone();
    let memory = db
        .remember("GH-7610", "项目", "模块", "临时结论", "测试凭证")
        .unwrap();
    db.edit_department(dept, "内容组", None).unwrap();
    db.edit_role("edit", "主编", other).unwrap();
    db.set_root_name("理事会").unwrap();
    let mut boss = org.staff[2].edit.clone();
    boss.name = "新上级".into();
    db.edit_staff("GH-7620", &boss).unwrap();
    let rows = db.employees().unwrap();
    assert_eq!(rows[1].reports_to, "新上级（GH-7620）");
    assert_eq!(rows[2].reports_to, "理事会");
    assert_eq!(rows[1].department, "内容组");
    assert_eq!(rows[1].title, before.direction);
    assert!(db.set_department("GH-7610", Some("文稿组")).is_err());
    let mut changed = org.staff[1].edit.clone();
    changed.name = "更名".into();
    changed.acting = Some("排版联络".into());
    changed.direction = "新方向".into();
    changed.skills = vec!["skill-2".into(), "skill-1".into()];
    changed.role_ids = vec!["layout".into(), "edit".into()];
    db.edit_staff("GH-7610", &changed).unwrap();
    assert_eq!(f.open().organization().unwrap().staff[1].edit, changed);
    changed.role_ids.clear();
    changed.direction.clear();
    changed.manager_id = None;
    db.edit_staff("GH-7610", &changed).unwrap();
    let saved = f.open().organization().unwrap();
    assert_eq!(saved.staff[1].edit, changed);
    assert_eq!(saved.staff[2].edit, boss);
    assert_eq!(saved.staff[2].edit.role_ids, ["edit"]);
    let role = saved.roles.iter().find(|r| r.id == "edit").unwrap();
    assert_eq!((&*role.title, role.department_id), ("主编", other));
    let profiles = db.profiles().unwrap();
    assert_eq!(profiles[0].reports_to, "更名（GH-7610）");
    assert_eq!(profiles[1].reports_to, "理事会");
    assert_eq!(profiles[1].department.as_deref(), Some("内容组"));
    assert_eq!(profiles[1].tags, before.tags);
    assert_eq!(profiles[1].status, before.status);
    assert_eq!(
        db.find_memories(Some("GH-7610"), "", 10).unwrap()[0].id,
        memory
    );
    assert_eq!(count(&db.connection().unwrap(), "appointments"), 3);
}

#[test]
fn invalid_updates_leave_the_entire_snapshot_unchanged() {
    let f = Fixture::new();
    let db = f.open();
    let org = db.organization().unwrap();
    let d = org.departments[0].id;
    assert!(db.add_department("无效", Some(-1)).is_err());
    assert!(db.add_department(&org.departments[0].name, None).is_err());
    assert!(db.edit_department(d, "重复", Some(d)).is_err());
    assert!(
        db.edit_department(d, &org.departments[1].name, None)
            .is_err()
    );
    assert!(db.edit_department(-1, "无效", None).is_err());
    assert!(db.edit_role("missing", "无效", d).is_err());
    assert!(db.edit_role("desktop-ui", "无效", -1).is_err());
    assert!(db.add_role("invalid--id", "无效", d).is_err());
    assert!(db.add_role("desktop-ui", "重复", d).is_err());
    assert!(
        db.add_role("new-id", &org.roles[0].title, org.roles[0].department_id)
            .is_err()
    );
    assert!(db.set_root_name(" ").is_err());
    for invalid in [
        trial("", None),
        trial("甲", Some("GH-0001")),
        trial("甲", Some("GH-0003")),
        trial("甲", Some("不存在")),
        trial("甲", Some("GH-9999")),
        StaffEdit {
            role_ids: vec!["unknown".into()],
            ..trial("甲", None)
        },
        StaffEdit {
            role_ids: vec!["vacant".into(), "vacant".into()],
            ..trial("甲", None)
        },
        StaffEdit {
            skills: vec!["new".into(), "new".into()],
            ..trial("甲", None)
        },
        StaffEdit {
            skills: vec!["A/B".into()],
            ..trial("甲", None)
        },
    ] {
        assert!(db.edit_staff("GH-0001", &invalid).is_err());
    }
    assert!(db.edit_staff("GH-0003", &trial("已离任", None)).is_err());
    assert!(db.add_trial(&trial("新增", Some("GH-0003"))).is_err());
    assert_eq!(db.organization().unwrap(), org);
    assert_eq!(db.add_trial(&trial("新人", None)).unwrap(), "GH-0005");
}

#[test]
fn stale_organization_forms_cannot_undo_direct_updates() {
    let f = sample(EMPTY, None);
    let gui = f.open();
    let cli = f.open();
    let left = cli.add_department("左区", None).unwrap();
    let right = cli.add_department("右区", None).unwrap();
    let child = cli.add_department("分组", Some(left)).unwrap();
    cli.add_role("author", "撰稿", left).unwrap();
    let opened = gui.organization().unwrap();
    let department = opened.departments.iter().find(|d| d.id == child).unwrap();
    let role = &opened.roles[0];

    cli.set_root_name("总务处").unwrap();
    cli.edit_department(child, &department.name, Some(right))
        .unwrap();
    cli.edit_role(&role.id, &role.title, right).unwrap();
    let latest = cli.organization().unwrap();
    assert_eq!(
        gui.set_root_name_if_current(&opened.root, "旧表单改名")
            .unwrap_err(),
        "组织资料已更新，请刷新再试"
    );
    assert_eq!(
        gui.edit_department_if_current(department, "旧分组", department.parent_id)
            .unwrap_err(),
        "组织资料已更新，请刷新再试"
    );
    assert_eq!(
        gui.edit_role_if_current(role, "旧岗位", role.department_id)
            .unwrap_err(),
        "组织资料已更新，请刷新再试"
    );
    assert_eq!(f.open().organization().unwrap(), latest);
    let refreshed = gui.organization().unwrap();
    let moved = refreshed
        .departments
        .iter()
        .find(|d| d.id == child)
        .unwrap();
    gui.set_root_name_if_current(&refreshed.root, "刷新后的名称")
        .unwrap();
    gui.edit_department_if_current(moved, "刷新分组", moved.parent_id)
        .unwrap();
    let moved_role = &refreshed.roles[0];
    gui.edit_role_if_current(moved_role, "刷新岗位", moved_role.department_id)
        .unwrap();
    let saved = cli.organization().unwrap();
    assert_eq!(saved.root, "刷新后的名称");
    let saved_child = saved.departments.iter().find(|d| d.id == child).unwrap();
    assert_eq!(saved_child.name, "刷新分组");
    assert_eq!(saved_child.parent_id, Some(right));
    assert_eq!(saved.roles[0].title, "刷新岗位");
    assert_eq!(saved.roles[0].department_id, right);
}

#[test]
fn organization_snapshots_check_names_by_id_and_allow_independent_changes() {
    let f = sample(EMPTY, None);
    let gui = f.open();
    let cli = f.open();
    let a = cli.add_department("甲组", None).unwrap();
    let b = cli.add_department("乙组", None).unwrap();
    cli.add_role("writer-a", "编辑", a).unwrap();
    cli.add_role("writer-b", "编辑", b).unwrap();
    let opened = gui.organization().unwrap();
    let group_a = opened.departments.iter().find(|d| d.id == a).unwrap();
    let group_b = opened.departments.iter().find(|d| d.id == b).unwrap();
    let role_a = &opened.roles[0];
    let role_b = &opened.roles[1];
    cli.edit_department(a, "甲组新名", None).unwrap();
    cli.edit_role("writer-a", "甲组责编", a).unwrap();
    cli.add_department("甲组", None).unwrap();
    cli.add_role("replacement", "编辑", a).unwrap();
    let latest = cli.organization().unwrap();
    assert_eq!(
        gui.edit_department_if_current(group_a, "旧甲组", Some(b))
            .unwrap_err(),
        "组织资料已更新，请刷新再试"
    );
    assert_eq!(
        gui.edit_role_if_current(role_a, "旧责编", b).unwrap_err(),
        "组织资料已更新，请刷新再试"
    );
    assert_eq!(gui.organization().unwrap(), latest);
    gui.edit_department_if_current(group_b, "乙组新名", Some(a))
        .unwrap();
    gui.edit_role_if_current(role_b, "乙组责编", b).unwrap();
    gui.set_root_name_if_current(&opened.root, "协调组")
        .unwrap();
    let saved = cli.organization().unwrap();
    assert_eq!(saved.root, "协调组");
    assert!(
        saved
            .departments
            .iter()
            .any(|d| d.id == b && d.name == "乙组新名" && d.parent_id == Some(a))
    );
    assert!(
        saved
            .roles
            .iter()
            .any(|r| r.id == "writer-b" && r.title == "乙组责编")
    );
}

#[test]
fn matching_snapshots_still_validate_current_branches_and_unique_names() {
    let f = sample(EMPTY, None);
    let gui = f.open();
    let cli = f.open();
    let a = cli.add_department("上游", None).unwrap();
    let b = cli.add_department("分支", None).unwrap();
    let leaf = cli.add_department("下游", Some(b)).unwrap();
    cli.add_role("news", "记者", a).unwrap();
    let opened = gui.organization().unwrap();
    let upstream = opened.departments.iter().find(|d| d.id == a).unwrap();
    cli.edit_department(b, "分支", Some(a)).unwrap();
    cli.add_role("other", "记者", b).unwrap();
    let before = cli.organization().unwrap();
    assert!(
        gui.edit_department_if_current(upstream, "上游", Some(leaf))
            .unwrap_err()
            .contains("循环")
    );
    assert!(
        gui.edit_department_if_current(upstream, "下游", None)
            .is_err()
    );
    assert!(
        gui.edit_role_if_current(&opened.roles[0], "记者", b)
            .is_err()
    );
    assert!(
        gui.set_root_name_if_current(&opened.root, "GH-0003")
            .is_err()
    );
    assert_eq!(cli.organization().unwrap(), before);
}

#[test]
fn stale_snapshots_compare_every_editable_field_before_writing() {
    let f = sample(NEW_TEAM, None);
    let gui = f.open();
    let cli = f.open();
    let id = "GH-7610";
    let initial = gui.organization().unwrap().staff[1].edit.clone();
    gui.set_department(id, Some("文稿组")).unwrap();
    let tags = gui.profiles().unwrap()[1].tags.clone();
    let mut reversed = initial.role_ids.clone();
    reversed.reverse();
    let mut skills = initial.skills.clone();
    skills.reverse();
    for changed in [
        StaffEdit {
            name: "改名".into(),
            ..initial.clone()
        },
        StaffEdit {
            direction: "新方向".into(),
            ..initial.clone()
        },
        StaffEdit {
            acting: Some("临时联络".into()),
            ..initial.clone()
        },
        StaffEdit {
            manager_id: None,
            ..initial.clone()
        },
        StaffEdit {
            role_ids: reversed,
            ..initial.clone()
        },
        StaffEdit {
            skills,
            ..initial.clone()
        },
    ] {
        cli.edit_staff_if_current(id, &initial, &changed).unwrap();
        let error = gui
            .edit_staff_if_current(id, &initial, &trial("过期更新", None))
            .unwrap_err();
        assert_eq!(error, "档案已更新，请刷新再试");
        let refreshed = gui.organization().unwrap().staff[1].edit.clone();
        assert_eq!(refreshed, changed);
        gui.edit_staff_if_current(id, &refreshed, &initial).unwrap();
        assert_eq!(cli.organization().unwrap().staff[1].edit, initial);
    }
    let saved = &f.open().profiles().unwrap()[1];
    assert_eq!(saved.department.as_deref(), Some("文稿组"));
    assert_eq!(saved.tags, tags);
}

#[test]
fn simultaneous_edits_can_only_commit_one_of_two_matching_snapshots() {
    let f = sample(EMPTY, None);
    let db = f.open();
    let initial = trial("原名", None);
    let id = db.add_trial(&initial).unwrap();
    let gate = Arc::new(Barrier::new(2));
    let writers = ["甲", "乙"].map(|name| {
        let gate = gate.clone();
        let company = f.open();
        let id = id.clone();
        let expected = initial.clone();
        std::thread::spawn(move || {
            gate.wait();
            company
                .edit_staff_if_current(&id, &expected, &trial(name, None))
                .map(|()| name)
        })
    });
    let outcomes = writers.map(|thread| thread.join().unwrap());
    let winner: Vec<_> = outcomes
        .iter()
        .filter_map(|r| r.as_ref().ok().copied())
        .collect();
    assert_eq!(winner.len(), 1);
    assert!(outcomes.contains(&Err("档案已更新，请刷新再试".into())));
    assert_eq!(db.profiles().unwrap()[0].name, winner[0]);
}

#[test]
fn concurrent_manager_updates_cannot_create_a_cycle() {
    let f = sample(EMPTY, None);
    let db = f.open();
    let a = db.add_trial(&trial("甲", None)).unwrap();
    let b = db.add_trial(&trial("乙", None)).unwrap();
    let gate = Arc::new(Barrier::new(2));
    let workers = [(a.clone(), b.clone()), (b, a)].map(|(id, manager)| {
        let gate = gate.clone();
        let db = f.open();
        std::thread::spawn(move || {
            gate.wait();
            db.edit_staff(&id, &trial("同事", Some(&manager)))
        })
    });
    let results = workers.map(|worker| worker.join().unwrap());
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .any(|r| r.as_ref().is_err_and(|e| e.contains("循环")))
    );
    let org = db.organization().unwrap();
    assert_eq!(
        org.staff
            .iter()
            .filter(|s| s.edit.manager_id.is_some())
            .count(),
        1
    );
}

#[test]
fn long_reporting_and_department_cycles_are_rejected() {
    let f = sample(EMPTY, None);
    let db = f.open();
    let first = db.add_trial(&trial("起点", None)).unwrap();
    let top = db.add_department("起点", None).unwrap();
    let (mut last, mut leaf) = (first.clone(), top);
    for n in 0..20 {
        last = db.add_trial(&trial("同事", Some(&last))).unwrap();
        leaf = db.add_department(&format!("组{n}"), Some(leaf)).unwrap();
    }
    let snapshot = db.organization().unwrap();
    assert!(
        db.edit_staff(&first, &trial("起点", Some(&last)))
            .unwrap_err()
            .contains("循环")
    );
    assert!(
        db.edit_department(top, "顶层", Some(leaf))
            .unwrap_err()
            .contains("循环")
    );
    assert_eq!(db.organization().unwrap(), snapshot);
}

#[test]
fn v2_does_not_open_or_rewrite_a_v1_file() {
    let f = sample(EMPTY, None);
    let home = f.home.canonicalize().unwrap();
    use sha2::{Digest, Sha256};
    let key = format!("{:x}", Sha256::digest(home.as_os_str().as_encoded_bytes()));
    let base = f.config.join("agent-company/pilot");
    let old = base.join(&key).join("agent_company.db");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, b"v1 sentinel, not sqlite").unwrap();
    let db = f.open();
    assert_eq!(
        db.path(),
        base.canonicalize()
            .unwrap()
            .join("v2")
            .join(key)
            .join("agent_company.db")
    );
    let version: i64 = db
        .connection()
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 2);
    db.add_trial(&trial("试用", None)).unwrap();
    assert_eq!(f.open().profiles().unwrap().len(), 1);
    assert_eq!(fs::read(old).unwrap(), b"v1 sentinel, not sqlite");
}
