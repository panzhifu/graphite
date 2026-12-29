use graphite_company_model::{EmployeeReview, EmployeeTagKind, EmploymentStatus, TagTargetType};

use super::*;

fn visible_people(directory: &EmployeeDirectory) {
    let (_, second) = organization(directory);
    let mut first = edit("测试甲");
    first.direction = "试验方向".into();
    first.role_ids = vec!["desktop-ui".into()];
    first.skills = vec!["skill-id".into(), "other-id".into()];
    first.acting = Some("样本职责".into());
    directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Active, None, &first)
        .unwrap();
    let mut second_edit = edit("Beta");
    second_edit.direction = "另一方向".into();
    second_edit.role_ids = vec!["qa".into()];
    second_edit.manager_id = Some(id("GH-0001"));
    let department = directory
        .snapshot()
        .unwrap()
        .departments
        .iter()
        .find(|department| department.id == second)
        .unwrap()
        .clone();
    directory
        .add_employee(
            &id("GH-0002"),
            EmploymentStatus::Trial,
            Some(graphite_company_model::DepartmentRef {
                id: department.id,
                name: department.name,
            }),
            &second_edit,
        )
        .unwrap();
    let departed = edit("离任");
    directory
        .add_employee(&id("GH-0003"), EmploymentStatus::Departed, None, &departed)
        .unwrap();
}

#[test]
fn profiles_candidates_context_and_targets_keep_cli_shape_and_hide_proof() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    visible_people(&directory);
    for employee in ["GH-0001", "GH-0002"] {
        directory
            .assign_tag(
                &id(employee),
                EmployeeTagKind::Identity,
                "GPU 测试",
                "测试词条",
                None,
            )
            .unwrap();
    }
    directory
        .assign_tag(
            &id("GH-0001"),
            EmployeeTagKind::Verified,
            "设计",
            "测试设计说明",
            Some("独立测试凭证"),
        )
        .unwrap();
    assert!(matches!(
        directory.assign_tag(
            &id("GH-0001"),
            EmployeeTagKind::Verified,
            "缺凭证",
            "说明",
            None
        ),
        Err(DirectoryError::Invalid(_))
    ));
    assert!(matches!(
        directory.assign_tag(
            &id("GH-0003"),
            EmployeeTagKind::Identity,
            "离任",
            "说明",
            None
        ),
        Err(DirectoryError::NotFound(_))
    ));

    let hits = directory.candidates(&["gpu".into(), "设".into()]).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].employee_id, "GH-0001");
    assert_eq!(hits[0].status, "正式");
    assert_eq!(hits[0].department, None);
    assert_eq!(hits[0].acting.as_deref(), Some("样本职责"));
    assert_eq!(hits[0].skills, ["skill-id", "other-id"]);
    assert!(hits[0].tags.iter().all(|tag| tag.evidence.is_none()));
    assert_eq!(hits[0].tags.len(), 2);
    let json = serde_json::to_value(&hits[0]).unwrap();
    assert!(json.get("reports_to").is_some());
    assert!(json["tags"][0].get("evidence").is_some());

    let listed = directory.profiles(Some("beta")).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].employee_id, "GH-0002");
    assert_eq!(listed[0].status, "试用");
    assert_eq!(listed[0].department.as_deref(), Some("质量部"));
    let manager = listed[0].reports_to.as_str();
    assert!(manager.contains("GH-0001") && manager.contains("测试甲"));
    assert!(listed[0].tags.iter().all(|tag| tag.evidence.is_none()));
    let direct = directory.profile("测试甲", true).unwrap();
    assert_eq!(direct.employee_id, "GH-0001");
    assert!(
        direct
            .tags
            .iter()
            .any(|tag| tag.kind == "verified" && tag.evidence.as_deref() == Some("独立测试凭证"))
    );
    assert!(matches!(
        directory.profile("GH-0003", true),
        Err(DirectoryError::NotFound(_))
    ));

    let dictionary = directory.tags(None).unwrap();
    assert!(
        dictionary
            .iter()
            .all(|tag| tag.kind == "topic" && tag.evidence.is_none())
    );
    assert_eq!(dictionary.len(), 2);
    let personal = directory.tags(Some(&id("GH-0001"))).unwrap();
    assert!(personal.iter().any(|tag| tag.evidence.is_some()));
    assert_eq!(directory.departments().unwrap(), ["研发部", "质量部"]);

    directory
        .register_target("project", "proj-1", "项目 一")
        .unwrap();
    directory
        .register_target("document", "doc-1", "文档 一")
        .unwrap();
    assert!(matches!(
        directory.register_target("employee", "GH-0001", "冒名"),
        Err(DirectoryError::Invalid(_))
    ));
    let tags = directory.tags(None).unwrap();
    let gpu = tags.iter().find(|tag| tag.name == "GPU 测试").unwrap();
    let design = tags.iter().find(|tag| tag.name == "设计").unwrap();
    assert!(matches!(
        directory.link_reference_tag(gpu.id, TagTargetType::Project, "proj-1", "verified", None),
        Err(DirectoryError::Invalid(_))
    ));
    assert!(matches!(
        directory.link_reference_tag(
            gpu.id,
            TagTargetType::Project,
            "proj-1",
            "topic",
            Some("凭证")
        ),
        Err(DirectoryError::Invalid(_))
    ));
    assert!(matches!(
        directory.link_reference_tag(gpu.id, TagTargetType::Project, "missing", "topic", None),
        Err(DirectoryError::Invalid(_))
    ));
    directory
        .link_reference_tag(gpu.id, TagTargetType::Project, "proj-1", "topic", None)
        .unwrap();
    directory
        .link_reference_tag(design.id, TagTargetType::Document, "doc-1", "topic", None)
        .unwrap();
    assert_eq!(directory.target_tags("project", "proj-1").unwrap().len(), 1);
    assert_eq!(
        directory.target_tags("project", "proj-1").unwrap()[0].evidence,
        None
    );
    assert!(matches!(
        directory.target_tags("project", "missing"),
        Err(DirectoryError::NotFound(_))
    ));
    assert_eq!(
        directory.target_tags("employee", "GH-0001").unwrap().len(),
        2
    );

    let targets = directory.tag_targets(None, "项目").unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].target_type, "project");
    let all = directory.tag_targets(None, "").unwrap();
    let types: Vec<_> = all.iter().map(|t| t.target_type.as_str()).collect();
    assert_eq!(types, ["document", "employee", "employee", "project"]);
    assert_eq!(
        directory
            .find_tagged(&["gpu".into(), "设".into()], None)
            .unwrap()
            .iter()
            .map(|t| t.target_id.as_str())
            .collect::<Vec<_>>(),
        ["GH-0001"]
    );
    let project_hits = directory
        .find_tagged(&["gpu".into()], Some("project"))
        .unwrap();
    assert_eq!(project_hits.len(), 1);
    assert_eq!(project_hits[0].target_id, "proj-1");
    assert!(
        directory
            .find_tagged(&["gpu".into()], Some("employee"))
            .unwrap()
            .iter()
            .all(|target| target.target_id != "GH-0003")
    );

    let uses = directory.tag_uses(design.id).unwrap();
    assert_eq!(uses.len(), 2);
    assert!(uses.iter().all(|item| item.target.title != "独立测试凭证"));
    assert!(
        uses.iter()
            .any(|item| item.target.target_type == "employee")
    );
    assert!(
        uses.iter()
            .any(|item| item.target.target_type == "document")
    );
    assert!(
        uses.iter()
            .any(|item| item.target.target_id == "GH-0001" && item.kind == "verified")
    );
    let serialized = serde_json::to_string(&uses).unwrap();
    assert!(!serialized.contains("独立测试凭证"));

    assert!(matches!(
        directory.delete_tag(design.id),
        Err(DirectoryError::Invalid(_))
    ));
    assert!(matches!(
        directory.edit_tag(design.id, "设计新", "新说明"),
        Err(DirectoryError::Invalid(_))
    ));
    directory
        .unlink_employee_tag(&id("GH-0001"), design.id)
        .unwrap();
    directory
        .unlink_reference_tag(design.id, TagTargetType::Document, "doc-1")
        .unwrap();
    directory.edit_tag(design.id, "设计新", "新说明").unwrap();
    directory.delete_tag(design.id).unwrap();
    assert_eq!(directory.tags(None).unwrap().len(), 1);
    assert!(matches!(
        directory.delete_tag(design.id),
        Err(DirectoryError::Invalid(_))
    ));
}

#[test]
fn memories_reviews_and_context_are_scoped_and_redacted() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    visible_people(&directory);
    directory
        .assign_tag(
            &id("GH-0001"),
            EmployeeTagKind::Verified,
            "校验",
            "仅管理可见说明",
            Some("仅管理可见凭证"),
        )
        .unwrap();
    let old = directory
        .add_memory(&id("GH-0001"), "项目", "模块", "旧结论", "样本凭证")
        .unwrap();
    let new = directory
        .add_memory(&id("GH-0001"), "项目", "模块", "新结论", "样本凭证")
        .unwrap();
    assert!(matches!(
        directory.add_memory(&id("GH-0001"), "项目", "模块", "新结论", "样本凭证"),
        Err(DirectoryError::Invalid(_))
    ));
    assert!(matches!(
        directory.supersede_memory(&id("GH-0001"), old, new),
        Err(DirectoryError::Invalid(_))
    ));
    directory.verify_memory(&id("GH-0001"), old).unwrap();
    directory.verify_memory(&id("GH-0001"), new).unwrap();
    assert!(matches!(
        directory.supersede_memory(&id("GH-0001"), old, old),
        Err(DirectoryError::Invalid(_))
    ));
    assert!(matches!(
        directory.verify_memory(&id("GH-0001"), old),
        Err(DirectoryError::Invalid(_))
    ));
    directory
        .supersede_memory(&id("GH-0001"), old, new)
        .unwrap();
    let other = directory
        .add_memory(&id("GH-0001"), "项目", "变体", "其他模块", "样本凭证")
        .unwrap();
    directory.verify_memory(&id("GH-0001"), other).unwrap();
    let pending = directory
        .add_memory(&id("GH-0001"), "项目", "模块", "待核实", "凭证")
        .unwrap();
    assert!(matches!(
        directory.supersede_memory(&id("GH-0001"), new, pending),
        Err(DirectoryError::Invalid(_))
    ));
    let other_employee = directory
        .add_memory(&id("GH-0002"), "项目", "模块", "他人", "样本凭证")
        .unwrap();
    directory
        .verify_memory(&id("GH-0002"), other_employee)
        .unwrap();

    let context = directory.context("GH-0001", "项目", "模块", "").unwrap();
    let value = serde_json::to_value(&context).unwrap();
    assert_eq!(value.as_object().unwrap().len(), 4);
    assert_eq!(value["direction"], "试验方向");
    assert_eq!(value["skills"], serde_json::json!(["skill-id", "other-id"]));
    assert_eq!(
        value["memories"],
        serde_json::json!([{"id": new, "summary": "新结论"}])
    );
    assert!(
        value["tags"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tag| tag.as_object().unwrap().len() == 2)
    );
    let text = value.to_string();
    for hidden in [
        "旧结论",
        "凭证",
        "仅管理",
        "King",
        "测试甲",
        "GH-0001",
        "其他模块",
        "他人",
        "待核实",
    ] {
        assert!(!text.contains(hidden), "{text}");
    }
    assert!(
        directory
            .context("GH-0001", "项目", "模块", "旧结论")
            .unwrap()
            .memories
            .is_empty()
    );
    assert!(directory.context("测试甲", "项目", "模块", "").is_err());
    directory.archive_project("项目").unwrap();
    assert!(
        directory
            .context("GH-0001", "项目", "模块", "")
            .unwrap()
            .memories
            .is_empty()
    );
    assert!(matches!(
        directory.add_memory(&id("GH-0001"), "项目", "模块", "归档后", "凭证"),
        Err(DirectoryError::Invalid(_))
    ));
    directory.restore_project("项目").unwrap();
    assert_eq!(
        directory
            .context("GH-0001", "项目", "模块", "")
            .unwrap()
            .memories
            .len(),
        1
    );
    directory.forget_memory(&id("GH-0001"), new).unwrap();
    assert!(matches!(
        directory.forget_memory(&id("GH-0001"), new),
        Err(DirectoryError::Invalid(_))
    ));

    let review = EmployeeReview {
        source_file: "GH-0001-abcdef.json".into(),
        original_json: "{}".into(),
        kind: "work".into(),
        role: "desktop-ui".into(),
        start_date: "2020-01-01".into(),
        date: "2020-01-02".into(),
        task: "T-1".into(),
        reviewer: "King".into(),
        evidence: "example.txt".into(),
        sha256: "0".repeat(64),
        comment: "测试评审".into(),
        skill: Some("skill-id".into()),
    };
    directory
        .add_review(&id("GH-0001"), review.clone())
        .unwrap();
    assert!(matches!(
        directory.add_review(&id("GH-0001"), review),
        Err(DirectoryError::Duplicate(_))
    ));
    let snapshot = directory.snapshot().unwrap();
    assert_eq!(snapshot.employee(&id("GH-0001")).unwrap().reviews.len(), 1);
}

#[test]
fn disabled_memories_are_retained_but_not_recalled() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    visible_people(&directory);
    let memory = directory
        .add_memory(&id("GH-0001"), "项目", "模块", "可停用结论", "样本凭证")
        .unwrap();
    assert!(matches!(
        directory.set_memory_disabled(&id("GH-0001"), memory, true),
        Err(DirectoryError::Invalid(_))
    ));
    directory.verify_memory(&id("GH-0001"), memory).unwrap();
    directory
        .set_memory_disabled(&id("GH-0001"), memory, true)
        .unwrap();
    assert!(
        directory
            .context("GH-0001", "项目", "模块", "")
            .unwrap()
            .memories
            .is_empty()
    );
    let found = directory
        .find_memories(Some(&id("GH-0001")), "可停用", 10)
        .unwrap();
    assert_eq!(found[0].status, "disabled");
    directory
        .set_memory_disabled(&id("GH-0001"), memory, false)
        .unwrap();
    assert_eq!(
        directory
            .context("GH-0001", "项目", "模块", "")
            .unwrap()
            .memories
            .len(),
        1
    );
    directory.archive_project("项目").unwrap();
    assert!(matches!(
        directory.set_memory_disabled(&id("GH-0001"), memory, true),
        Err(DirectoryError::Invalid(_))
    ));
}

#[test]
fn project_nodes_are_managed_on_the_overview_canvas() {
    use crate::directory::ProjectEdit;
    use graphite_company_model::{Priority, ProjectStatus};
    let fixture = Fixture::new();
    let directory = fixture.open();
    let base = fixture.config.parent().unwrap();
    let folder = base.join("real-project");
    std::fs::create_dir(&folder).unwrap();
    let edit = ProjectEdit {
        name: "真实项目".into(),
        root_path: folder.to_string_lossy().into_owned(),
        default_branch: String::new(),
        description: "资料与文档".into(),
        priority: Priority::Normal,
    };
    let id = directory.add_project(&edit).unwrap();
    assert_eq!(id.to_string(), "PRJ-0001");
    assert!(directory.project_canvas_path(&id).is_file());
    assert_eq!(
        directory
            .project_canvas_path(&id)
            .parent()
            .unwrap()
            .file_name()
            .unwrap(),
        "PRJ-0001"
    );
    let snapshot = directory.snapshot().unwrap();
    assert_eq!(snapshot.projects.len(), 1);
    assert_eq!(snapshot.project(&id).unwrap().name, "真实项目");
    assert!(matches!(
        directory.add_project(&edit),
        Err(DirectoryError::Duplicate(_))
    ));

    let updated = ProjectEdit {
        name: "真实项目（更新）".into(),
        description: "更新后的说明".into(),
        priority: Priority::High,
        ..edit.clone()
    };
    directory.update_project(&id, &updated).unwrap();
    assert_eq!(
        directory.snapshot().unwrap().project(&id).unwrap().name,
        "真实项目（更新）"
    );
    assert_eq!(
        directory.snapshot().unwrap().project(&id).unwrap().priority,
        Priority::High
    );
    directory.set_project_archived(&id, true).unwrap();
    assert_eq!(
        directory.snapshot().unwrap().project(&id).unwrap().status,
        ProjectStatus::Archived
    );
    directory.set_project_archived(&id, false).unwrap();
    assert_eq!(
        directory.snapshot().unwrap().project(&id).unwrap().status,
        ProjectStatus::Active
    );

    let repo = base.join("git-project");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "init"]);
    let git_id = directory
        .add_project(&ProjectEdit {
            name: "Git 项目".into(),
            root_path: repo.to_string_lossy().into_owned(),
            default_branch: String::new(),
            description: String::new(),
            priority: Priority::Normal,
        })
        .unwrap();
    assert_eq!(git_id.to_string(), "PRJ-0002");
    assert_eq!(
        directory
            .snapshot()
            .unwrap()
            .project(&git_id)
            .unwrap()
            .default_branch,
        "main"
    );

    directory.delete_project(&id).unwrap();
    assert!(directory.snapshot().unwrap().project(&id).is_none());
    assert_eq!(directory.snapshot().unwrap().projects.len(), 1);
}
