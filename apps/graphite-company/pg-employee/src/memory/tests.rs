use std::fs;
use std::sync::{Arc, Barrier};
use std::thread;

use tempfile::TempDir;

use super::{Company, Memory};

const A: &str = "GH-9101";
const B: &str = "GH-9102";
const TEAM: &str = r#"
appointments = []
[[roles]]
id = "sample"
title = "样本岗位"
department = "样本部门"
[[employees]]
id = "GH-9101"
name = "样本甲"
status = "trial"
direction = "样本方向"
skills = ["test-skill"]
[[employees]]
id = "GH-9102"
name = "Beta"
status = "trial"
direction = "样本方向"
skills = []
[[employees]]
id = "GH-9103"
name = "未任命"
skills = []
"#;

fn sample() -> (TempDir, Company) {
    let root = tempfile::tempdir().unwrap();
    let org = root.path().join("home/organization");
    fs::create_dir_all(&org).unwrap();
    fs::write(org.join("team.toml"), TEAM).unwrap();
    let company = reopen(&root);
    (root, company)
}

fn reopen(root: &TempDir) -> Company {
    Company::open_at(&root.path().join("home"), &root.path().join("config")).unwrap()
}

fn verified(db: &Company, owner: &str, project: &str, module: &str, summary: &str) -> i64 {
    let id = db
        .remember(owner, project, module, summary, "样本凭证")
        .unwrap();
    db.verify_memory(owner, id).unwrap();
    id
}

fn ids(rows: Vec<Memory>) -> Vec<i64> {
    rows.into_iter().map(|m| m.id).collect()
}

#[test]
fn exact_id_query_ignores_text_collisions_and_respects_owner() {
    let (_root, db) = sample();
    let id = verified(&db, A, "图形", "光", "旧");
    let needle = format!("#{id}");
    db.remember(B, "界面", "色", &needle, "文本提及编号")
        .unwrap();
    let got = db.find_memories(None, &needle, 1).unwrap();
    assert_eq!(ids(got), [id]);
    assert!(db.find_memories(Some(B), &needle, 50).unwrap().is_empty());
    assert_eq!(ids(db.find_memories(Some(A), &needle, 5).unwrap()), [id]);
    assert!(db.find_memories(None, &needle, 0).unwrap().is_empty());
    db.forget_memory(A, id).unwrap();
    assert!(db.find_memories(None, &needle, 1).unwrap().is_empty());
}

#[test]
fn archived_project_blocks_new_entries_across_people_and_reopens() {
    let (root, db) = sample();
    let id = verified(&db, A, "已归档", "界面", "说明");
    assert_eq!(db.archive_project("已归档").unwrap(), 1);
    assert_eq!(db.archive_project("已归档").unwrap(), 0);
    let db = reopen(&root);
    let err = db
        .remember(B, "已归档", "其他", "另一个人", "样本")
        .unwrap_err();
    assert!(err.contains("恢复"), "{err}");
    assert!(db.recall(A, "已归档", "界面", "", 5).unwrap().is_empty());
    assert!(db.find_memories(Some(A), "", 1).unwrap()[0].archived);
    db.forget_memory(A, id).unwrap();
    assert!(db.remember(A, "已归档", "界面", "新增", "样本").is_err());
    assert_eq!(db.restore_project("已归档").unwrap(), 0);
    assert!(db.remember(B, "已归档", "其他", "新增", "样本").is_ok());
}

#[test]
fn correction_survives_reopen_archive_restore_and_loss_of_replacement() {
    let (root, db) = sample();
    let old = verified(&db, A, "样本", "窗口", "旧结论");
    let new = verified(&db, A, "样本", "窗口", "新结论");
    db.supersede_memory(A, old, new).unwrap();
    let prior = db.find_memories(Some(A), "旧结论", 1).unwrap().remove(0);
    assert_eq!(prior.status, "superseded");
    assert_eq!(prior.superseded_by, Some(new));
    assert!(!prior.archived);
    assert!(prior.created_at > 0);
    let at = |db: &Company| {
        db.connection()
            .unwrap()
            .query_row(
                "SELECT superseded_at FROM memories WHERE id=?1",
                [old],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    };
    let invalidated = at(&db);
    assert!(invalidated >= prior.created_at);
    assert!(db.verify_memory(A, old).is_err());
    assert!(db.supersede_memory(A, new, old).is_err());
    assert!(db.supersede_memory(A, old, new).is_err());
    assert_eq!(ids(db.recall(A, "样本", "窗口", "", 10).unwrap()), [new]);
    assert_eq!(db.archive_project("样本").unwrap(), 2);
    let db = reopen(&root);
    assert!(
        db.find_memories(None, "", 10)
            .unwrap()
            .iter()
            .all(|m| m.archived)
    );
    assert!(db.recall(A, "样本", "窗口", "新", 3).unwrap().is_empty());
    assert_eq!(db.restore_project("样本").unwrap(), 2);
    assert_eq!(ids(db.recall(A, "样本", "窗口", "", 10).unwrap()), [new]);
    db.forget_memory(A, new).unwrap();
    let db = reopen(&root);
    assert_eq!(at(&db), invalidated);
    let remaining = db.find_memories(None, "", 10).unwrap();
    assert_eq!(
        remaining,
        [Memory {
            superseded_by: None,
            ..prior
        }]
    );
    assert!(db.recall(A, "样本", "窗口", "", 10).unwrap().is_empty());
    assert!(db.verify_memory(A, old).is_err());
    let later = verified(&db, A, "样本", "窗口", "后来结论");
    assert!(later > new);
    assert!(db.forget_memory(A, new).is_err());
    assert_eq!(ids(db.recall(A, "样本", "窗口", "", 10).unwrap()), [later]);
}

#[test]
fn scope_and_current_state_are_required_on_both_sides() {
    let (_root, db) = sample();
    let old = verified(&db, A, "试验", "角色", "一");
    let other = verified(&db, B, "试验", "角色", "二");
    let different_project = verified(&db, A, "试验二", "角色", "三");
    let different_module = verified(&db, A, "试验", "角色二", "四");
    let pending = db.remember(A, "试验", "角色", "五", "原始样本").unwrap();
    let before = db.find_memories(None, "", 50).unwrap();
    for id in [
        old,
        other,
        different_project,
        different_module,
        pending,
        -1,
        i64::MAX,
    ] {
        assert!(db.supersede_memory(A, old, id).is_err());
        assert!(db.supersede_memory(A, id, old).is_err());
    }
    assert!(db.verify_memory(B, pending).is_err());
    assert!(db.forget_memory(B, old).is_err());
    assert_eq!(db.find_memories(None, "", 50).unwrap(), before);
    assert_eq!(ids(db.recall(A, "试验", "角色", "", 50).unwrap()), [old]);
    assert!(db.recall(A, "试", "角色", "", 3).unwrap().is_empty());
    assert!(db.recall(A, "试验", "角", "", 3).unwrap().is_empty());
    db.verify_memory(A, pending).unwrap();
    assert!(db.supersede_memory(B, old, pending).is_err());
    db.archive_project("试验").unwrap();
    assert!(db.supersede_memory(A, old, pending).is_err());
    db.restore_project("试验").unwrap();
    db.supersede_memory(A, old, pending).unwrap();
    let next = verified(&db, A, "试验", "角色", "六");
    db.supersede_memory(A, pending, next).unwrap();
    assert_eq!(ids(db.recall(A, "试验", "角色", "", 10).unwrap()), [next]);
    assert!(db.supersede_memory(A, next, old).is_err());
}

#[test]
fn simultaneous_corrections_cannot_replace_the_same_conclusion_twice() {
    let (_root, db) = sample();
    let original = verified(&db, A, "图形", "画布", "原");
    let replacements = ["甲", "乙"].map(|s| verified(&db, A, "图形", "画布", s));
    let gate = Arc::new(Barrier::new(2));
    let attempts = replacements.map(|id| {
        let db = db.clone();
        let gate = Arc::clone(&gate);
        thread::spawn(move || {
            gate.wait();
            db.supersede_memory(A, original, id).map(|()| id)
        })
    });
    let winners: Vec<_> = attempts
        .into_iter()
        .filter_map(|h| h.join().unwrap().ok())
        .collect();
    assert_eq!(winners.len(), 1);
    let old = db.find_memories(Some(A), "原", 1).unwrap().remove(0);
    assert_eq!(old.superseded_by, Some(winners[0]));
    assert_eq!(old.status, "superseded");
    assert_eq!(db.recall(A, "图形", "画布", "", 5).unwrap().len(), 2);
}

#[test]
fn purge_only_removes_exact_archived_project_without_touching_people_or_skills() {
    let (root, db) = sample();
    let people = db.profiles().unwrap();
    let project = "例_%'A";
    let old = verified(&db, A, project, "甲", "一");
    let new = verified(&db, A, project, "甲", "二");
    db.supersede_memory(A, old, new).unwrap();
    db.remember(B, project, "乙", "三", "凭证").unwrap();
    let live = verified(&db, B, "例_%'a", "乙", "四");
    let other = verified(&db, A, "例_%'A二", "丙", "五");
    assert_eq!(db.purge_archived_project(project).unwrap(), 0);
    assert_eq!(db.archive_project("例_%'A二").unwrap(), 1);
    assert_eq!(db.archive_project(project).unwrap(), 3);
    assert_eq!(db.purge_archived_project("例_%").unwrap(), 0);
    assert_eq!(db.purge_archived_project("例_%'a").unwrap(), 0);
    assert_eq!(db.purge_archived_project(project).unwrap(), 3);
    assert_eq!(db.purge_archived_project(project).unwrap(), 0);
    let db = reopen(&root);
    assert_eq!(ids(db.find_memories(None, "", 50).unwrap()), [other, live]);
    assert_eq!(ids(db.recall(B, "例_%'a", "乙", "", 10).unwrap()), [live]);
    assert!(db.recall(A, "例_%'A二", "丙", "", 10).unwrap().is_empty());
    assert_eq!(db.profiles().unwrap(), people);
    assert!(db.remember(B, project, "甲", "新增", "凭证").is_err());
    db.restore_project(project).unwrap();
    let next = verified(&db, B, project, "甲", "新增");
    assert!(next > other);
    let violations: i64 = db
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
}

#[test]
fn literal_keywords_cover_short_chinese_ascii_and_all_management_fields() {
    let (_root, db) = sample();
    let id = db
        .remember(A, "Graphite", "渲染", "光泽 30%", "样本_Ref'1")
        .unwrap();
    db.remember(B, "其他", "选区", "光标", "样本XRef'1")
        .unwrap();
    for needle in ["样本甲", "gh-9101", "graPH", "渲", "泽", "%", "_", "_ref'1"] {
        assert_eq!(
            ids(db.find_memories(None, needle, 50).unwrap()),
            [id],
            "{needle}"
        );
    }
    assert_eq!(db.find_memories(None, "光", 5).unwrap().len(), 2);
    assert_eq!(db.find_memories(None, "BETa", 5).unwrap()[0].employee_id, B);
    assert!(db.find_memories(Some(A), "Beta", 5).unwrap().is_empty());
    assert!(
        db.find_memories(None, "%' OR 1=1 --", 5)
            .unwrap()
            .is_empty()
    );
    assert!(
        db.recall(A, "Graphite", "渲染", "光", 1)
            .unwrap()
            .is_empty()
    );
    db.verify_memory(A, id).unwrap();
    assert_eq!(
        ids(db.recall(A, "Graphite", "渲染", "_REF", 5).unwrap()),
        [id]
    );
    assert!(db.recall(A, "graphite", "渲染", "", 1).unwrap().is_empty());
    assert!(db.recall(A, "Graphite", "渲%", "", 1).unwrap().is_empty());
    assert!(db.recall(A, "Graphite", "渲染", "", 0).unwrap().is_empty());
}

#[test]
fn exact_duplicates_are_rejected_without_merging_similar_evidence_or_resetting_status() {
    let (_root, db) = sample();
    let id = verified(&db, A, "项目", "模块", "旧");
    assert!(db.remember(A, "项目", "模块", "旧", "样本凭证").is_err());
    assert_eq!(db.find_memories(None, "", 5).unwrap()[0].status, "verified");
    let similar = db.remember(A, "项目", "模块", "旧。", "样本凭证").unwrap();
    let source = db.remember(A, "项目", "模块", "旧", "另一个样本").unwrap();
    assert_eq!(
        ids(db.find_memories(Some(A), "", 5).unwrap()),
        [source, similar, id]
    );
    assert_eq!(ids(db.recall(A, "项目", "模块", "", 5).unwrap()), [id]);
    assert!(db.remember(B, "项目", "模块", "旧", "样本凭证").is_ok());
}

#[test]
fn invalid_inputs_do_not_create_or_reveal_entries() {
    let (_root, db) = sample();
    for bad in [
        "",
        " ",
        "前\n后",
        "含\0空字节",
        " 试验",
        "试验 ",
        &"字".repeat(1025),
    ] {
        assert!(db.remember(A, bad, "模", "摘", "据").is_err());
        assert!(db.remember(A, "项", bad, "摘", "据").is_err());
        assert!(db.remember(A, "项", "模", bad, "据").is_err());
        assert!(db.remember(A, "项", "模", "摘", bad).is_err());
        assert!(db.archive_project(bad).is_err());
        assert!(db.restore_project(bad).is_err());
        assert!(db.purge_archived_project(bad).is_err());
        assert!(db.recall(A, "项", bad, "", 10).is_err());
    }
    for id in ["GH-9103", "GH-9999", "", "gh-9101"] {
        assert!(db.remember(id, "项", "模", "摘", "据").is_err());
        assert!(db.find_memories(Some(id), "", 1).is_err());
        assert!(db.recall(id, "项", "模", "", 5).is_err());
    }
    assert!(db.find_memories(None, &"字".repeat(257), 10).is_err());
    assert!(db.find_memories(None, "", 50).unwrap().is_empty());
    db.remember(
        A,
        &"项".repeat(128),
        &"模".repeat(128),
        &"摘".repeat(512),
        &"据".repeat(1024),
    )
    .unwrap();
}

#[test]
fn ranking_prefers_exact_summary_then_summary_terms_then_evidence_and_caps_results() {
    let (_root, db) = sample();
    let exact = verified(&db, A, "图", "渲染", "颜色");
    let part = verified(&db, A, "图", "渲染", "颜色偏差");
    let reference = db.remember(A, "图", "渲染", "对照", "颜色参考").unwrap();
    db.verify_memory(A, reference).unwrap();
    for i in 0..50 {
        verified(&db, A, "图", "渲染", &format!("样本{i}"));
    }
    let rows = db.recall(A, "图", "渲染", "颜色", 3).unwrap();
    assert_eq!(ids(rows), [exact, part, reference]);
    assert_eq!(
        ids(db.find_memories(None, "颜色", 2).unwrap()),
        [exact, part]
    );
    let latest = db.recall(A, "图", "渲染", "", usize::MAX).unwrap();
    assert_eq!(latest.len(), 50);
    assert_eq!(latest[0].summary, "样本49");
    assert_eq!(latest[49].summary, "样本0");
    assert_eq!(db.find_memories(None, "", usize::MAX).unwrap().len(), 50);
}
