use super::*;
use serde_json::{Value, json};
use tempfile::TempDir;

mod v2;

const A: &str = "GH-9001";
const B: &str = "GH-9002";
struct Sandbox(TempDir);

impl Sandbox {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        let directory = pg_employee::directory::EmployeeDirectory::open_at(&config).unwrap();
        directory.set_root_name("King").unwrap();
        let dept_a = directory.add_department("测试甲部", None).unwrap();
        directory.add_role("testing", "试验方向", dept_a).unwrap();
        let dept_b = directory.add_department("测试乙部", None).unwrap();
        directory
            .add_role("testing-other", "另一方向", dept_b)
            .unwrap();
        let edit = |name: &str, direction: &str, role: &str, skills: Vec<&str>| {
            pg_employee::directory::EmployeeEdit {
                name: name.to_owned(),
                direction: direction.to_owned(),
                acting: None,
                manager_id: None,
                role_ids: vec![role.to_owned()],
                skills: skills.into_iter().map(str::to_owned).collect(),
            }
        };
        let employee_a = graphite_company_model::EmployeeId::parse(A).unwrap();
        directory
            .add_employee(
                &employee_a,
                graphite_company_model::EmploymentStatus::Trial,
                None,
                &edit(
                    "测试甲",
                    "试验方向",
                    "testing",
                    vec!["skill-id", "other-id"],
                ),
            )
            .unwrap();
        let employee_b = graphite_company_model::EmployeeId::parse(B).unwrap();
        directory
            .add_employee(
                &employee_b,
                graphite_company_model::EmploymentStatus::Trial,
                None,
                &edit("Beta", "另一方向", "testing-other", vec![]),
            )
            .unwrap();
        Self(root)
    }

    fn call(&self, args: &[&str]) -> Result<Reply, String> {
        let root = self.0.path();
        dispatch(args, || DirectoryCompany::open_at(&root.join("config")))
    }

    fn json(&self, args: &[&str]) -> Value {
        let text = self
            .call(args)
            .unwrap_or_else(|e| panic!("{args:?}: {e}"))
            .format(true)
            .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn remember(
        &self,
        employee: &str,
        project: &str,
        module: &str,
        summary: &str,
        verify: bool,
    ) -> String {
        let result = self.json(&["remember", employee, project, module, summary, "样本凭证"]);
        let id = result["id"].as_i64().unwrap().to_string();
        assert_eq!(result["status"], "pending");
        if verify {
            self.json(&["verify-memory", employee, &id]);
        }
        id
    }
}

#[test]
fn help_bad_syntax_and_unconfirmed_deletes_never_open_the_database() {
    let unopened = || panic!("命令不应触发建库");
    for args in [&["--help"][..], &["--json", "--help"], &["help", "--json"]] {
        let text = dispatch(args, unopened).unwrap().format(false).unwrap();
        assert!(text.contains("supersede-memory"));
        assert!(text.contains("没有身份鉴权"));
    }
    for args in [
        &[][..],
        &["unknown"],
        &["status", "extra"],
        &["--json", "status", "--json"],
        &["assign-tag", A, "verified", "某专长", "说明"],
        &["assign-tag", A, "verified", "某专长", "说明", "  "],
        &["remove-tag", A, "-1"],
        &["verify-memory", A, "0"],
        &["supersede-memory", A, "2", "02"],
        &["forget-memory", A, "4"],
        &["forget-memory", A, "4", "--confirm", "5"],
        &["purge-archived-project", "试验"],
        &["purge-archived-project", "试验", "--confirm", "试"],
        &["find-memories", "--limit", "0"],
        &["recall", A, "项目", "模块", "--limit", "51"],
        &["context", A, "项目", "模块", "--limit", "3"],
        &["profiles", "--typo"],
    ] {
        assert!(dispatch(args, unopened).is_err(), "{args:?}");
    }
}

#[test]
fn profile_changes_persist_across_opens_and_use_the_shared_dictionary() {
    let db = Sandbox::new();
    let status = db.json(&["--json", "status"]);
    assert_eq!(status["mode"], "company");
    assert_eq!(status["authentication"], false);
    assert_eq!(status["employees"], 2);
    assert_eq!(status["departments"], 2);
    assert!(std::path::Path::new(status["database"].as_str().unwrap()).is_file());
    assert_eq!(db.json(&["profiles", "测试"])[0]["employee_id"], A);
    assert_eq!(db.json(&["profile", "beta"])["employee_id"], B);
    let mut person = lookup(
        &DirectoryCompany::open_at(&db.0.path().join("config")).unwrap(),
        A,
        false,
    )
    .unwrap();
    person.acting = Some("样本职责".into());
    assert!(
        Reply::Profile(person)
            .format(false)
            .unwrap()
            .contains("暂代 样本职责")
    );
    assert_eq!(db.json(&["profiles", "gh-90"]).as_array().unwrap().len(), 2);
    assert!(db.call(&["profile", "未知"]).is_err());
    assert_eq!(db.json(&["departments"]).as_array().unwrap().len(), 2);
    assert!(db.json(&["profile", A])["department"].is_null());
    db.json(&["set-department", A, "测试乙部"]);
    let p = db.json(&["profile", "测试甲"]);
    assert_eq!(p["department"], "测试乙部");
    assert_eq!(p["status"], "试用");
    db.json(&["clear-department", A]);
    assert!(db.json(&["profile", A])["department"].is_null());
    for employee in [A, B] {
        db.json(&["assign-tag", employee, "identity", "GPU 测试", "测试词条"]);
    }
    db.json(&[
        "assign-tag",
        A,
        "verified",
        "设计",
        "测试设计说明",
        "独立测试凭证",
    ]);
    let hits = db.json(&["candidates", "gpu", "设"]);
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["employee_id"], A);
    let tags = db.json(&["tags", A]);
    let tag = tags
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["kind"] == "verified")
        .unwrap();
    assert_eq!(tag["evidence"], "独立测试凭证");
    db.json(&["remove-tag", A, &tag["id"].to_string()]);
    assert_eq!(db.json(&["candidates", "设计"]), json!([]));
    let dictionary = db.json(&["tags"]);
    assert!(
        dictionary
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tag["id"] && t["evidence"].is_null())
    );
}

#[test]
fn context_has_only_scoped_current_summaries_and_ids() {
    let db = Sandbox::new();
    db.json(&[
        "assign-tag",
        A,
        "verified",
        "校验",
        "仅管理可见说明",
        "仅管理可见凭证",
    ]);
    let old = db.remember(A, "项目", "模块", "旧结论", true);
    let new = db.remember(A, "项目", "模块", "新结论", false);
    let replace = ["supersede-memory", A, &old, &new];
    assert!(db.call(&replace).is_err());
    db.json(&["verify-memory", A, &new]);
    let other = db.remember(B, "项目", "模块", "他人", true);
    let other_module = db.remember(A, "项目", "变体", "其他模块", true);
    let other_project = db.remember(A, "变体", "模块", "其他项目", true);
    db.remember(A, "项目", "模块", "待核实", false);
    for id in [other, other_module, other_project] {
        assert!(db.call(&["supersede-memory", A, &old, &id]).is_err());
    }
    db.json(&replace);
    let old_record = &db.json(&["find-memories", "旧结论", "--employee", A])[0];
    assert_eq!(old_record["status"], "superseded");
    assert_eq!(old_record["evidence"], "样本凭证");
    assert_eq!(old_record["superseded_by"], new.parse::<i64>().unwrap());
    let text = db
        .call(&["find-memories", "旧结论"])
        .unwrap()
        .format(false)
        .unwrap();
    assert!(text.contains("已被替代"));
    let context = ["context", A, "项目", "模块"];
    let result = db.json(&context);
    assert_eq!(result.as_object().unwrap().len(), 4);
    assert_eq!(result["direction"], "试验方向");
    assert_eq!(result["skills"], json!(["skill-id", "other-id"]));
    assert_eq!(
        result["memories"],
        json!([{"id":new.parse::<i64>().unwrap(),"summary":"新结论"}])
    );
    assert!(
        result["tags"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t.as_object().unwrap().len() == 2)
    );
    for json in [false, true] {
        let text = db.call(&context).unwrap().format(json).unwrap();
        for field in [
            "旧结论",
            "凭证",
            "仅管理",
            "King",
            "测试甲",
            "GH-9001",
            "其他模块",
            "他人",
            "待核实",
        ] {
            assert!(!text.contains(field), "{text}");
        }
    }
    assert_eq!(
        db.json(&["recall", A, "项目", "模块"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        db.json(&["context", A, "项目", "模块", "旧结论"])["memories"],
        json!([])
    );
    assert!(db.call(&["context", "测试甲", "项目", "模块"]).is_err());
    let all = db.json(&["find-memories", "结论", "--employee", A, "--limit", "5"]);
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_eq!(
        db.json(&["find-memories", "--limit", "1"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn evidence_lookup_by_id_includes_replaced_and_archived_records() {
    let db = Sandbox::new();
    let old = db.remember(A, "项目", "模块", "旧结论", true);
    let new = db.remember(A, "项目", "模块", "更新", true);
    db.json(&["supersede-memory", A, &old, &new]);
    db.json(&["archive-project", "项目"]);
    let needle = format!("#{old}");
    for i in 0..51 {
        db.json(&[
            "remember",
            B,
            "其他",
            "其他",
            &needle,
            &format!("冲突凭证 {i} {needle}"),
        ]);
    }
    assert_eq!(
        db.json(&["find-memories", "--limit", "50"])
            .as_array()
            .unwrap()
            .len(),
        50
    );
    let record = db.json(&["memory", &old]);
    assert_eq!(db.json(&["memory", &needle]), record);
    assert_eq!(
        db.json(&["find-memories", &needle, "--employee", A]),
        json!([record])
    );
    assert!(
        !db.json(&["find-memories", &needle])
            .to_string()
            .contains("样本凭证")
    );
    assert_eq!(
        db.json(&["find-memories", &needle, "--employee", B]),
        json!([])
    );
    assert_eq!(record["status"], "superseded");
    assert_eq!(record["archived"], true);
    assert_eq!(record["evidence"], "样本凭证");
    assert_eq!(record["id"], old.parse::<i64>().unwrap());
    assert!(db.call(&["memory", "99999"]).is_err());
}

#[test]
fn context_caps_count_and_unicode_length_in_both_modes() {
    let db = Sandbox::new();
    for i in 0..10 {
        db.json(&["assign-tag", A, "identity", &format!("样本标签{i}"), "测试"]);
    }
    for i in 0..5 {
        db.remember(
            A,
            "项目",
            "模块",
            &format!("{i}{}末尾", "图🌿".repeat(110)),
            true,
        );
    }
    let context = ["context", A, "项目", "模块"];
    let result = db.json(&context);
    assert_eq!(result["tags"].as_array().unwrap().len(), 8);
    let memories = result["memories"].as_array().unwrap();
    assert_eq!(memories.len(), 3);
    let text = db.call(&context).unwrap().format(false).unwrap();
    for m in memories {
        let summary = m["summary"].as_str().unwrap();
        assert_eq!(summary.chars().count(), 160);
        assert!(summary.ends_with('…'));
        assert!(text.contains(&format!("#{}  {summary}", m["id"])));
    }
    assert!(!text.contains("末尾"));
}

#[test]
fn archiving_is_reversible_and_deletes_require_the_exact_target() {
    let db = Sandbox::new();
    db.remember(A, "试验", "图形", "第一条", true);
    let second = db.remember(B, "其他", "图形", "第二条", true);
    let context = ["context", A, "试验", "图形"];
    db.json(&["archive-project", "试验"]);
    assert_eq!(db.json(&context)["memories"], json!([]));
    assert_eq!(db.json(&["find-memories", "第一条"])[0]["archived"], true);
    db.json(&["restore-project", "试验"]);
    assert_eq!(db.json(&context)["memories"][0]["summary"], "第一条");
    assert_eq!(
        db.json(&["purge-archived-project", "试验", "--confirm", "试验"])["affected"],
        0
    );
    assert_eq!(db.json(&context)["memories"][0]["summary"], "第一条");
    db.json(&["archive-project", "试验"]);
    let active = db.remember(A, "试验续篇", "图形", "第三条", true);
    assert!(
        db.call(&["purge-archived-project", "试验", "--confirm", "其他"])
            .is_err()
    );
    assert_eq!(
        db.json(&["purge-archived-project", "试验", "--confirm", "试验"])["affected"],
        1
    );
    assert_eq!(db.json(&["find-memories", "第一条"]), json!([]));
    assert!(
        db.call(&["remember", B, "试验", "其他", "暂不可新增", "样本凭证"])
            .is_err()
    );
    db.json(&["restore-project", "试验"]);
    db.remember(B, "试验", "其他", "恢复后可新增", false);
    assert_eq!(
        db.json(&["find-memories", "第二条"])[0]["id"],
        second.parse::<i64>().unwrap()
    );
    assert!(
        db.call(&["forget-memory", B, &active, "--confirm", &active])
            .is_err()
    );
    assert!(
        db.call(&["forget-memory", A, &active, "--confirm", &second])
            .is_err()
    );
    assert_eq!(
        db.json(&["find-memories", "第三条"])[0]["id"],
        active.parse::<i64>().unwrap()
    );
    db.json(&["forget-memory", A, &active, "--confirm", &active]);
    assert_eq!(db.json(&["find-memories", "第三条"]), json!([]));
}

#[test]
fn memory_cli_mutations_audit_and_toggle_disabled_memories() {
    let db = Sandbox::new();
    let id = db.remember(A, "项目", "模块", "可停用", true);
    let context = ["context", A, "项目", "模块"];
    db.json(&["disable-memory", A, &id]);
    assert_eq!(db.json(&context)["memories"], json!([]));
    assert_eq!(db.json(&["memory", &id])["status"], "disabled");
    assert!(
        db.call(&["find-memories", "可停用"])
            .unwrap()
            .format(false)
            .unwrap()
            .contains("已停用")
    );
    db.json(&["enable-memory", A, &id]);
    assert_eq!(db.json(&context)["memories"][0]["summary"], "可停用");
    db.json(&["forget-memory", A, &id, "--confirm", &id]);
    let database = db.0.path().join("config/agent-company/agent_company.db");
    let connection = rusqlite::Connection::open(database).unwrap();
    let mut statement = connection
        .prepare(
            "SELECT actor, target, action, capability FROM company_permission_audit ORDER BY id",
        )
        .unwrap();
    let rows: Vec<(String, String, String, Option<String>)> = statement
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let actions: Vec<&str> = rows.iter().map(|row| row.2.as_str()).collect();
    for expected in [
        "memory.remember",
        "memory.verify",
        "memory.disable",
        "memory.enable",
        "memory.forget",
    ] {
        assert!(
            actions.contains(&expected),
            "missing {expected}: {actions:?}"
        );
    }
    assert!(rows.iter().all(|row| row.0 == "operator" && row.1 == A));
}
