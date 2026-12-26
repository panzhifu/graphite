use super::*;

fn staff(db: &Sandbox, id: &str) -> Value {
    db.json(&["org"])["staff"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["employee_id"] == id)
        .unwrap()["edit"]
        .clone()
}

#[test]
fn invalid_v2_requests_are_rejected_before_opening() {
    let unopened = || panic!("invalid command opened a database");
    for args in [
        &["org", "extra"][..],
        &["set-root", " "],
        &["add-department", "组", "0"],
        &["edit-department", "7", "组", "7"],
        &["add-role", "Bad ID", "测试", "2"],
        &["edit-role", "staff", "岗", "二"],
        &["add-trial", r#"{"skills":[]}"#],
        &["edit-staff", "改名", r#"{"name":"甲"}"#],
        &["delete-tag", "3"],
        &["delete-tag", "3", "--confirm", "4"],
        &["create-tag", "标签", ""],
        &["edit-tag", "-1", "名", "说明"],
        &["register-target", "employee", A, "冒名"],
        &["register-target", "project", " 编号", "项目"],
        &["assign-tag", "错误工号", "topic", "名", "说明"],
        &["create-tag", "词条", "换行\n说明"],
        &["context", "姓名", "项目", "模块"],
        &["targets", "other"],
        &["target-tags", "all", A],
        &["link-tag", "4", "project", A, "verified", "无效"],
        &["link-tag", "1", "document", "文档", "topic", "凭证"],
        &["link-tag", "1", "employee", A, "verified"],
        &["unlink-tag", "1", "employee", "姓名"],
        &["find-tagged", "all"],
        &["tag-uses", "1.5"],
        &["tags", "非法编号"],
    ] {
        assert!(dispatch(args, unopened).is_err(), "{args:?}");
    }
    for json in [
        "[]",
        "{}",
        "null",
        "{",
        r#"{"name":"甲","name":"乙"}"#,
        r#"{"name":null}"#,
        r#"{"name":" "}"#,
        r#"{"role_ids":null}"#,
        r#"{"direction":null}"#,
        r#"{"manager_id":"GH-9001"}"#,
        r#"{"manager_id":"姓名"}"#,
        r#"{"employee_id":"GH-9101"}"#,
        r#"{"department":"甲部"}"#,
        r#"{"skills":["a","a"]}"#,
        r#"{"skills":["--"]}"#,
        r#"{"role_ids":["中文"]}"#,
        r#"{"acting":123}"#,
    ] {
        assert!(
            dispatch(&["edit-staff", A, json], unopened).is_err(),
            "{json}"
        );
    }
    assert!(staff::Patch::read(&vec![b' '; 65537][..], None).is_err());
    let stdin = "\u{feff}{\n  \"name\": \"测试 空格\"\n}\r\n";
    let edit = staff::Patch::read(stdin.as_bytes(), None)
        .unwrap()
        .merge(None);
    assert_eq!(edit.name, "测试 空格");
}

#[test]
fn organization_edits_preserve_references_and_unspecified_fields() {
    let db = Sandbox::new();
    let status = db.json(&["status"]);
    assert_eq!(status["schema_version"], 1);
    let path = std::path::Path::new(status["database"].as_str().unwrap());
    assert_eq!(path.parent().unwrap().file_name().unwrap(), "agent-company");
    db.json(&["set-root", "联合 试验室"]);
    let parent = db.json(&["add-department", "技术 总部"])["id"].to_string();
    let child = db.json(&["add-department", "技术 分部", &parent])["id"].to_string();
    assert!(
        db.call(&["edit-department", &parent, "技术 总部", &child])
            .is_err()
    );
    db.json(&["add-role", "lab-1", "测试 岗", &child]);
    let result = db.json(&["add-trial", r#"{ "name": "测试 新人" }"#]);
    let id = result["employee_id"].as_str().unwrap();
    assert!(![A, B].contains(&id));
    assert_eq!(
        staff(&db, id),
        json!({"name":"测试 新人","direction":"","acting":null,"manager_id":null,"role_ids":[],"skills":[]})
    );
    let profile = db.json(&["profile", id]);
    assert!(profile["department"].is_null());
    assert_eq!(profile["status"], "试用");
    assert_eq!(profile["reports_to"], "联合 试验室");
    db.json(&["set-department", id, "测试乙部"]);
    db.json(&["edit-staff",id,r#"{"manager_id":"GH-9001","direction":"桌面 交互","acting":"临时 轮值","skills":["test-id"],"role_ids":["testing","lab-1"]}"#]);
    db.json(&["edit-staff", A, r#"{"name":"新 上级"}"#]);
    db.json(&["edit-staff", id, r#"{"name":"更名 成员"}"#]);
    let before = staff(&db, id);
    assert_eq!(
        before,
        json!({"name":"更名 成员","direction":"桌面 交互","acting":"临时 轮值","manager_id":A,"skills":["test-id"],"role_ids":["testing","lab-1"]})
    );
    let manager = db.json(&["profile", id])["reports_to"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(manager.contains(A) && manager.contains("新 上级"));
    assert!(
        db.call(&["edit-staff", A, &json!({"manager_id":id}).to_string()])
            .is_err()
    );
    assert!(
        db.call(&[
            "edit-staff",
            id,
            r#"{"name":"失败改名","role_ids":["missing"]}"#
        ])
        .is_err()
    );
    db.json(&["edit-role", "lab-1", "新 岗", &parent]);
    db.json(&["edit-department", &child, "技术 独立部", "-"]);
    let org = db.json(&["org"]);
    assert!(
        org["departments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "技术 独立部"
                && d["parent_id"].is_null()
                && d["id"] == child.parse::<i64>().unwrap())
    );
    assert!(
        org["roles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "lab-1"
                && r["title"] == "新 岗"
                && r["department_id"] == parent.parse::<i64>().unwrap())
    );
    assert_eq!(staff(&db, id), before);
    let text = db.call(&["org"]).unwrap().format(false).unwrap();
    assert!(text.contains("更名 成员") && text.contains("新 岗") && text.contains("联合 试验室"));
    db.json(&[
        "edit-staff",
        id,
        r#"{"manager_id":null,"acting":null,"direction":"","role_ids":[]}"#,
    ]);
    let after = staff(&db, id);
    assert!(after["manager_id"].is_null() && after["acting"].is_null());
    assert_eq!(after["skills"], before["skills"]);
    assert_eq!(after["role_ids"], json!([]));
    let p = db.json(&["profile", id]);
    assert_eq!(p["department"], "测试乙部");
    assert_eq!(p["reports_to"], "联合 试验室");
    assert_eq!(p["direction"], "");
    assert_eq!(
        fs::read_to_string(db.0.path().join("home/organization/team.toml")).unwrap(),
        TEAM
    );
}

#[test]
fn stale_patch_does_not_overwrite_another_editors_changes() {
    let db = Sandbox::new();
    let root = db.0.path();
    let company =
        DirectoryCompany::open_at_with_home(&root.join("config"), &root.join("home")).unwrap();
    let current = company
        .organization()
        .unwrap()
        .staff
        .into_iter()
        .find(|item| item.employee_id == A)
        .unwrap();
    let incoming = r#"{"direction":"新方向"}"#;
    let patch = staff::Patch::parse(incoming, Some(A)).unwrap();
    db.json(&["edit-staff", A, r#"{"name":"并发编辑后"}"#]);
    let changed = staff(&db, A);
    assert!(patch.save(&company, current).is_err());
    assert_eq!(staff(&db, A), changed);
    db.json(&["edit-staff", A, incoming]);
    let final_edit = staff(&db, A);
    assert_eq!(final_edit["name"], "并发编辑后");
    assert_eq!(final_edit["direction"], "新方向");
}

#[test]
fn dictionary_and_targets_share_names_not_ids_or_private_evidence() {
    let db = Sandbox::new();
    let tag = db.json(&["create-tag", "GPU 图形", "共同说明"])["id"].to_string();
    assert!(
        db.call(&["create-tag", "  gpu   图形  ", "共同说明"])
            .is_err()
    );
    assert!(
        db.call(&["assign-tag", B, "topic", "Gpu 图形", "冲突说明"])
            .is_err()
    );
    db.json(&["assign-tag", B, "topic", "  gpu   图形  ", "共同说明"]);
    assert!(
        db.json(&["tags", B])
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tag.parse::<i64>().unwrap() && t["name"] == "GPU 图形")
    );
    db.json(&["remove-tag", B, &tag]);
    let other = db.json(&["create-tag", "北区", "其他词条"])["id"].to_string();
    for ty in ["project", "document"] {
        db.json(&["register-target", ty, A, "同名 对象"]);
        db.json(&["link-tag", &tag, ty, A]);
    }
    db.json(&["register-target", "document", A, "中文 文档"]);
    db.json(&["link-tag", &tag, "employee", A, "verified", "甲的独立凭证"]);
    db.json(&["link-tag", &other, "employee", A]);
    db.json(&["link-tag", &other, "project", A]);
    assert!(
        db.call(&["link-tag", &tag, "employee", A, "identity"])
            .is_err()
    );
    assert!(db.call(&["delete-tag", &tag, "--confirm", &tag]).is_err());
    for args in [
        &["profiles"][..],
        &["profiles", A],
        &["candidates", "GPU"],
        &["tags"],
        &["tag-uses", &tag],
        &["targets"],
        &["find-tagged", "all", "gpu"],
        &["target-tags", "project", A],
        &["target-tags", "document", A],
    ] {
        let serialized = db.json(args).to_string();
        assert!(!serialized.contains("甲的独立凭证"), "{args:?}");
    }
    for args in [
        &["profile", A][..],
        &["tags", A],
        &["target-tags", "employee", A],
    ] {
        assert!(db.json(args).to_string().contains("甲的独立凭证"));
    }
    assert_eq!(db.json(&["targets", "all", A]).as_array().unwrap().len(), 3);
    assert_eq!(
        db.json(&["targets", "document", "中文"])[0]["title"],
        "中文 文档"
    );
    let shared = db.json(&["find-tagged", "all", "gpu", "图"]);
    assert_eq!(shared.as_array().unwrap().len(), 3);
    let uses = db.json(&["tag-uses", &tag]);
    assert_eq!(uses.as_array().unwrap().len(), 3);
    for (item, reference) in shared
        .as_array()
        .unwrap()
        .iter()
        .zip(uses.as_array().unwrap())
    {
        assert_eq!(item.as_object().unwrap().len(), 3);
        assert_eq!(item["target_id"], A);
        assert!(item["target_type"].is_string() && item["title"].is_string());
        assert_eq!(reference.as_object().unwrap().len(), 2);
        assert_eq!(&reference["target"], item);
        assert_eq!(
            reference["kind"],
            if item["target_type"] == "employee" {
                "verified"
            } else {
                "topic"
            }
        );
    }
    assert_eq!(
        db.json(&["find-tagged", "all", "GPU", "北"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        db.json(&["find-tagged", "document", "GPU", "北"]),
        json!([])
    );
    assert!(db.call(&["edit-tag", &tag, "新 主题", "更新说明"]).is_err());
    db.json(&["unlink-tag", &tag, "employee", A]);
    db.json(&["edit-tag", &tag, "新 主题", "更新说明"]);
    assert_eq!(db.json(&["find-tagged", "all", "gpu"]), json!([]));
    assert_eq!(
        db.json(&["target-tags", "document", A])[0]["name"],
        "新 主题"
    );
    db.json(&["unlink-tag", &tag, "project", A]);
    assert_eq!(db.json(&["find-tagged", "project", "新 主题"]), json!([]));
    assert_eq!(
        db.json(&["find-tagged", "document", "新 主题"])[0]["target_id"],
        A
    );
    db.json(&["unlink-tag", &tag, "document", A]);
    db.json(&["delete-tag", &tag, "--confirm", &tag]);
    assert!(
        !db.json(&["tags"])
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tag.parse::<i64>().unwrap())
    );
}
