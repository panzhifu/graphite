use std::fs;
use std::sync::{Arc, Barrier};
use std::thread;

use tempfile::TempDir;

use super::{Company, TagTarget};
use crate::company::StaffEdit;

const A: &str = "GH-9701";
const B: &str = "GH-9702";
const TEAM: &str = r#"
appointments=[]
[[roles]]
id="sample"
title="样本岗位"
department="样本部"
[[employees]]
id="GH-9701"
name="同名"
status="trial"
skills=[]
[[employees]]
id="GH-9702"
name="同名"
status="active"
skills=[]
[[employees]]
id="GH-9703"
name="旧样本"
status="departed"
skills=[]
"#;

fn open(root: &TempDir) -> Company {
    let db = Company::open_at(&root.path().join("home"), &root.path().join("config")).unwrap();
    assert!(
        db.path()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .ends_with("agent-company/pilot/v2")
    );
    db
}

fn fixture() -> (TempDir, Company) {
    let root = tempfile::tempdir().unwrap();
    let org = root.path().join("home/organization");
    fs::create_dir_all(&org).unwrap();
    fs::write(org.join("team.toml"), TEAM).unwrap();
    let db = open(&root);
    (root, db)
}

fn target(ty: &str, id: &str, title: &str) -> TagTarget {
    TagTarget {
        target_type: ty.into(),
        target_id: id.into(),
        title: title.into(),
    }
}

#[test]
fn one_definition_retains_case_and_keeps_each_use_private() -> Result<(), String> {
    let (root, db) = fixture();
    let id = db.create_tag("  Rust　 评审 ", "静态分析")?;
    assert!(db.create_tag("Rust 评审", "静态分析").is_err());
    db.assign_tag(A, "verified", "rust\t评审", "静态分析", Some("个人凭证甲"))?;
    db.assign_tag(B, "identity", " RUST   评审 ", "静态分析", None)?;
    assert!(
        db.assign_tag(B, "topic", "rust 评审", "冲突说明", None)
            .is_err()
    );
    assert!(db.link_tag(id, "employee", A, "direction", None).is_err());
    assert!(
        db.link_tag(id, "employee", A, "verified", Some("覆盖凭证"))
            .is_err()
    );
    let db = open(&root);
    let dictionary = db.tags()?;
    assert_eq!(dictionary.len(), 1);
    let definition = &dictionary[0];
    assert_eq!(definition.id, id);
    assert_eq!(definition.name, "Rust 评审");
    assert_eq!(definition.kind, "topic");
    assert_eq!(definition.evidence, None);
    let people = db.candidates(&["rUSt  评".into(), "审".into()])?;
    assert_eq!(people.len(), 2);
    assert_eq!(people[0].employee_id, A);
    assert_eq!(people[0].tags[0].kind, "verified");
    assert_eq!(people[0].tags[0].evidence.as_deref(), Some("个人凭证甲"));
    assert_eq!(people[1].tags[0].kind, "identity");
    assert_eq!(people[1].tags[0].evidence, None);
    let refs = db.tag_uses(id)?;
    assert_eq!(refs[0].target, target("employee", A, "同名"));
    assert_eq!(refs[1].target, target("employee", B, "同名"));
    let public =
        serde_json::to_string(&(dictionary, refs, db.find_tagged(&["Rust".into()], None)?))
            .unwrap();
    assert!(!public.contains("个人凭证甲"));
    assert_eq!(db.target_tags("employee", A)?, people[0].tags);
    Ok(())
}

#[test]
fn typed_ids_prevent_cross_object_matches_and_rename_all_references() -> Result<(), String> {
    let (root, db) = fixture();
    let first = db.create_tag("图形", "图形相关")?;
    let second = db.create_tag("工程_%", "工程相关")?;
    db.register_target("document", A, "样本稿")?;
    db.register_target("project", A, "样本项目")?;
    db.link_tag(first, "project", A, "topic", None)?;
    db.link_tag(second, "document", A, "topic", None)?;
    db.link_tag(first, "employee", A, "direction", None)?;
    let terms = ["图".into(), "_%".into()];
    assert!(db.find_tagged(&terms, None)?.is_empty());
    assert!(db.find_tagged(&["%".into()], Some("employee"))?.is_empty());
    db.link_tag(second, "project", A, "topic", None)?;
    db.link_tag(first, "document", A, "topic", None)?;
    assert!(db.link_tag(first, "document", A, "topic", None).is_err());
    assert!(db.edit_tag(second, " 图形 ", "不能覆盖").is_err());
    db.edit_tag(first, "图像", "新说明")?;
    db.register_target("project", A, "更新标题")?;
    let db = open(&root);
    let project = target("project", A, "更新标题");
    let document = target("document", A, "样本稿");
    assert_eq!(
        db.find_tagged(&terms, None)?,
        [document.clone(), project.clone()]
    );
    assert_eq!(
        db.find_tagged(&terms, Some("project"))?,
        std::slice::from_ref(&project)
    );
    assert_eq!(
        db.tag_targets(Some("project"), "更新")?,
        std::slice::from_ref(&project)
    );
    assert_eq!(
        db.tag_targets(Some("document"), "gh-9701")?,
        std::slice::from_ref(&document)
    );
    assert_eq!(
        db.find_tagged(&["图像".into(), "图像".into()], None)?,
        [document, target("employee", A, "同名"), project]
    );
    assert!(db.find_tagged(&["图形".into()], None)?.is_empty());
    for ty in ["employee", "project", "document"] {
        let tags = db.target_tags(ty, A)?;
        assert_eq!(tags[0].name, "图像");
        assert_eq!(tags[0].description, "新说明");
        assert_eq!(tags[0].id, first);
        if ty != "employee" {
            assert_eq!(tags[0].kind, "topic");
            assert_eq!(tags[1].description, "工程相关");
            assert_eq!(tags[0].evidence, None);
        }
        assert!(db.delete_tag(first).is_err());
        db.unlink_tag(first, ty, A)?;
        assert!(db.unlink_tag(first, ty, A).is_err());
    }
    assert_eq!(db.tag_uses(second)?.len(), 2);
    db.delete_tag(first)?;
    assert!(db.delete_tag(first).is_err());
    assert!(db.edit_tag(first, "不存在", "说明").is_err());
    assert!(db.create_tag("新词", "样本")? > second);
    Ok(())
}

#[test]
fn invalid_links_roll_back_new_terms_and_preserve_existing_proof() -> Result<(), String> {
    let (_root, db) = fixture();
    for proof in [
        None,
        Some(" "),
        Some("核实"),
        Some("Rust 审查"),
        Some("RUST　审查"),
        Some(A),
    ] {
        assert!(
            db.assign_tag(A, "verified", "Rust 审查", "核实", proof)
                .is_err()
        );
    }
    for id in ["GH-9703", "GH-9999", "同名"] {
        assert!(db.assign_tag(id, "topic", "临时词", "说明", None).is_err());
    }
    assert!(db.assign_tag(B, "unknown", "临时词", "说明", None).is_err());
    assert!(db.tags()?.is_empty());
    let id = db.create_tag("代码", "专项")?;
    for person in ["GH-9703", "GH-9999"] {
        assert!(db.link_tag(id, "employee", person, "topic", None).is_err());
    }
    assert!(
        db.link_tag(id, "employee", A, "verified", Some("专项"))
            .is_err()
    );
    assert!(db.register_target("employee", A, "替换姓名").is_err());
    assert!(db.register_target("other", "X", "标题").is_err());
    db.register_target("project", A, "项目")?;
    assert!(db.link_tag(id, "document", A, "topic", None).is_err());
    assert!(
        db.link_tag(id, "project", A, "topic", Some("个人凭证"))
            .is_err()
    );
    assert!(db.link_tag(id, "project", A, "verified", None).is_err());
    assert!(db.link_tag(id + 1, "project", A, "topic", None).is_err());
    assert!(db.tag_uses(id)?.is_empty());
    assert!(db.find_tagged(&[" ".into()], None).is_err());
    assert!(db.find_tagged(&["代码".into()], Some("other")).is_err());
    assert_eq!(db.tag_targets(Some("employee"), "")?.len(), 2);
    Ok(())
}

#[test]
fn new_staff_and_renamed_staff_resolve_by_id_without_reindexing() -> Result<(), String> {
    let (_root, db) = fixture();
    let mut edit = StaffEdit {
        name: "同名".into(),
        direction: String::new(),
        acting: None,
        manager_id: None,
        role_ids: vec![],
        skills: vec![],
    };
    let new = db.add_trial(&edit)?;
    let id = db.create_tag("审查", "独立样本")?;
    db.link_tag(id, "employee", &new, "topic", None)?;
    assert_eq!(db.tag_targets(Some("employee"), "同名")?.len(), 3);
    edit.name = "更新样本".into();
    db.edit_staff(&new, &edit)?;
    let expected = target("employee", &new, "更新样本");
    assert_eq!(db.tag_uses(id)?[0].target, expected);
    assert_eq!(db.find_tagged(&["审".into()], None)?, [expected]);
    assert_eq!(db.tag_targets(Some("employee"), "同名")?.len(), 2);
    assert_eq!(db.candidates(&["审".into()])?[0].employee_id, new);
    Ok(())
}

#[test]
fn concurrent_assignment_creates_one_dictionary_entry() -> Result<(), String> {
    let (_root, db) = fixture();
    let gate = Arc::new(Barrier::new(2));
    let writers = [(A, "Straße"), (B, "STRASSE")].map(|(id, name)| {
        let gate = gate.clone();
        let db = db.clone();
        thread::spawn(move || {
            gate.wait();
            db.assign_tag(id, "topic", name, "样本", None)
        })
    });
    for writer in writers {
        writer.join().unwrap()?;
    }
    assert_eq!(db.tags()?.len(), 1);
    assert_eq!(db.find_tagged(&["straße".into()], None)?.len(), 2);
    Ok(())
}

#[test]
fn verified_uses_protect_the_definition_until_the_last_one_is_removed() -> Result<(), String> {
    let (root, db) = fixture();
    let id = db.create_tag("Rust 评审", "检查 Rust 代码")?;
    db.register_target("project", "P", "引用样本")?;
    db.link_tag(id, "project", "P", "topic", None)?;
    db.link_tag(id, "employee", A, "verified", Some("甲独立评审"))?;
    db.link_tag(id, "employee", B, "verified", Some("乙独立评审"))?;
    let before = db.profiles()?;
    let terms = db.tags()?;
    for (name, desc) in [("财务", "检查 Rust 代码"), ("Rust 评审", "审查财务报表")] {
        let err = db.edit_tag(id, name, desc).unwrap_err();
        assert!(err.contains("解除") && err.contains("重新评审"), "{err}");
    }
    db.edit_tag(id, "  RUST　评审 ", "检查 Rust 代码")?;
    assert_eq!(db.tags()?, terms);
    assert_eq!(db.profiles()?, before);
    db.remove_tag(A, id)?;
    let db = open(&root);
    assert!(db.edit_tag(id, "财务", "审查财务报表").is_err());
    db.remove_tag(B, id)?;
    db.edit_tag(id, "财务", "审查财务报表")?;
    let linked = db.target_tags("project", "P")?;
    assert_eq!(linked[0].id, id);
    assert_eq!(linked[0].name, "财务");
    assert!(db.candidates(&["财务".into()])?.is_empty());
    Ok(())
}

#[test]
fn concurrent_rename_and_verification_never_transfer_the_proof() -> Result<(), String> {
    let (_root, db) = fixture();
    let id = db.create_tag("Rust", "代码评审")?;
    let gate = Arc::new(Barrier::new(2));
    let writer = db.clone();
    let start = gate.clone();
    let verify = thread::spawn(move || {
        start.wait();
        writer.assign_tag(A, "verified", "Rust", "代码评审", Some("样本验收"))
    });
    gate.wait();
    let renamed = db.edit_tag(id, "财务", "财务评审");
    verify.join().unwrap()?;
    let row = &db.target_tags("employee", A)?[0];
    assert_eq!(row.name, "Rust");
    assert_eq!(row.description, "代码评审");
    assert_eq!(row.evidence.as_deref(), Some("样本验收"));
    assert_eq!(renamed.is_ok(), row.id != id);
    assert!(db.candidates(&["财务".into()])?.is_empty());
    Ok(())
}

#[test]
fn departure_removes_candidates_and_preserves_auditable_links() -> Result<(), String> {
    let (_root, db) = fixture();
    let id = db.create_tag("清点", "样本说明")?;
    db.link_tag(id, "employee", A, "verified", Some("独立评审"))?;
    let conn = db.connection()?;
    conn.execute("UPDATE employees SET status='departed' WHERE id=?1", [A])
        .unwrap();
    assert!(db.find_tagged(&["清点".into()], None)?.is_empty());
    assert!(db.candidates(&["清点".into()])?.is_empty());
    assert!(db.tag_targets(Some("employee"), A)?.is_empty());
    assert!(db.assign_tag(A, "topic", "新用途", "样本", None).is_err());
    assert!(db.edit_tag(id, "变更", "样本说明").is_err());
    assert_eq!(db.tag_uses(id)?[0].target.target_id, A);
    db.unlink_tag(id, "employee", A)?;
    db.delete_tag(id)?;
    Ok(())
}

#[test]
fn database_rejects_dangling_edges_and_wrong_target_types() -> Result<(), String> {
    let (_root, db) = fixture();
    db.register_target("project", "同号", "样本")?;
    let id = db.create_tag("覆盖", "样本说明")?;
    let conn = db.connection()?;
    for (ty, number, tag) in [
        ("document", "同号", id),
        ("project", "其他", id),
        ("project", "同号", id + 1),
    ] {
        let err = conn
            .execute(
                "INSERT INTO target_tags(target_type,target_id,tag_id) VALUES (?,?,?)",
                (ty, number, tag),
            )
            .unwrap_err();
        assert_eq!(
            err.sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation)
        );
    }
    assert!(db.tag_uses(id)?.is_empty());
    let violations: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
    Ok(())
}

#[test]
fn stale_employee_selection_rejects_rename_description_change_and_deletion() -> Result<(), String> {
    let (root, ui) = fixture();
    let cli = open(&root);
    let id = ui.create_tag("Rust", "代码评审")?;
    let selected = ui.tags()?.remove(0);
    let bind = || {
        ui.link_employee_tag_if_current(
            A,
            selected.id,
            &selected.name,
            &selected.description,
            "verified",
            Some("独立样本结果"),
        )
    };
    let expected = Err("词条已变动，请重新选择并核对凭证".to_owned());
    let people = ui.profiles()?;
    cli.edit_tag(id, "财务", "代码评审")?;
    assert_eq!(bind(), expected);
    assert_eq!(ui.profiles()?, people);
    assert!(ui.tag_uses(id)?.is_empty());
    cli.edit_tag(id, "Rust", "另一份说明")?;
    assert_eq!(bind(), expected);
    assert_eq!(ui.profiles()?, people);
    cli.delete_tag(id)?;
    assert_eq!(bind(), expected);
    assert!(ui.tags()?.is_empty());
    let new_id = cli.create_tag("Rust", "代码评审")?;
    assert_ne!(id, new_id);
    assert_eq!(bind(), expected);
    assert!(ui.tag_uses(new_id)?.is_empty());
    assert_eq!(ui.profiles()?, people);
    let fresh = ui.tags()?.remove(0);
    assert!(
        ui.link_employee_tag_if_current(
            A,
            new_id,
            &fresh.name,
            &fresh.description,
            "verified",
            None
        )
        .is_err()
    );
    ui.link_employee_tag_if_current(
        A,
        new_id,
        &fresh.name,
        &fresh.description,
        "verified",
        Some("重新核实结果"),
    )?;
    let tags = cli.target_tags("employee", A)?;
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].id, new_id);
    assert_eq!(tags[0].evidence.as_deref(), Some("重新核实结果"));
    Ok(())
}

#[test]
fn racing_snapshot_link_and_rename_allow_exactly_one_writer() -> Result<(), String> {
    let (root, ui) = fixture();
    let cli = open(&root);
    let id = cli.create_tag("Rust", "代码评审")?;
    let current = ui.tags()?.remove(0);
    let gate = Arc::new(Barrier::new(2));
    let start = gate.clone();
    let writer = thread::spawn(move || {
        start.wait();
        ui.link_employee_tag_if_current(
            A,
            current.id,
            &current.name,
            &current.description,
            "verified",
            Some("样本结论"),
        )
    });
    gate.wait();
    let edit = cli.edit_tag(id, "财务", "审计");
    let link = writer.join().unwrap();
    match (edit, link) {
        (Ok(()), Err(error)) => {
            assert_eq!(error, "词条已变动，请重新选择并核对凭证");
            assert!(cli.target_tags("employee", A)?.is_empty());
            assert_eq!(cli.tags()?[0].name, "财务");
        }
        (Err(error), Ok(())) => {
            assert!(error.contains("重新评审"));
            let tags = cli.target_tags("employee", A)?;
            assert_eq!(tags[0].name, "Rust");
            assert_eq!(tags[0].description, "代码评审");
            assert_eq!(tags[0].evidence.as_deref(), Some("样本结论"));
        }
        outcomes => panic!("应仅有一个写入者成功，实际结果 {outcomes:?}"),
    }
    Ok(())
}
