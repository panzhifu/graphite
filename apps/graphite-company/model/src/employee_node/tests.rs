use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use pg_model::AssetRef;

fn id(value: &str) -> EmployeeId {
    value.parse().unwrap()
}

fn sample_node() -> EmployeeNode {
    EmployeeNode {
        schema_version: EMPLOYEE_NODE_VERSION,
        employee_id: id("GH-0003"),
        profile: EmployeeProfile {
            name: "周启明".into(),
            display_number: "GH-0003".into(),
            kind: Some("AI".into()),
            status: EmploymentStatus::Trial,
            direction: "3D 图形工程师".into(),
            acting: Some("暂代图形评审".into()),
            manager_id: Some(id("GH-0000")),
            department: Some(DepartmentRef {
                id: 3,
                name: "工程研发部".into(),
            }),
            role_ids: vec!["graphics-3d".into(), "desktop-ui".into()],
            skills: vec!["rust-best-practices".into(), "benchmark-checklist".into()],
            start_date: Some("2026-12-23".into()),
            appointments: vec![EmployeeAppointment {
                role: "graphics-3d".into(),
                reports_to: "King".into(),
                status: AppointmentStatus::Trial,
                start_date: "2026-12-23".into(),
                end_date: None,
                review: Some("实际工作评审".into()),
                limits: Some("不代行负责人职责".into()),
            }],
        },
        memories: vec![EmployeeMemory {
            id: 9,
            project: "Graphite".into(),
            module: "pg-model".into(),
            summary: "员工节点为纯数据类型".into(),
            evidence: "crates/pg-model/src/employee_node.rs".into(),
            status: MemoryStatus::Superseded,
            created_at: 1_766_000_000,
            superseded_at: Some(1_766_000_100),
            superseded_by: Some(10),
        }],
        reviews: vec![EmployeeReview {
            source_file: "GH-0003-0123456789abcdef.json".into(),
            original_json: r#"{"task":"T1","comment":"评审摘要"}"#.into(),
            kind: "work".into(),
            role: "graphics-3d".into(),
            start_date: "2026-12-23".into(),
            date: "2026-12-24".into(),
            task: "T1".into(),
            reviewer: "King".into(),
            evidence: "crates/pg-model/src/employee_node.rs".into(),
            sha256: "0123456789abcdef".into(),
            comment: "评审摘要".into(),
            skill: Some("rust-best-practices".into()),
        }],
        avatar: Some(AssetRef {
            hash: "abc123".into(),
            mime: "model/gltf-binary".into(),
        }),
    }
}

fn sample_meta() -> CompanyMeta {
    let mut skill_labels = BTreeMap::new();
    skill_labels.insert("rust-best-practices".into(), Some("Rust 工程实践".into()));
    skill_labels.insert("benchmark-checklist".into(), None);
    CompanyMeta {
        schema_version: COMPANY_META_VERSION,
        root: "示例公司".into(),
        departments: Vec::new(),
        roles: Vec::new(),
        skill_labels,
        tag_dictionary: vec![TagDefinition {
            id: 1,
            name: "图形".into(),
            name_key: "图形".into(),
            description: "图形方向".into(),
        }],
        legacy_tag_targets: vec![LegacyTagTarget {
            target_type: TagTargetType::Project,
            target_id: "graphite".into(),
            title: "Graphite".into(),
        }],
        target_tags: vec![TargetTagLink {
            target_type: TagTargetType::Project,
            target_id: "graphite".into(),
            tag_id: 1,
        }],
        archived_projects: vec![ArchivedProject {
            project: "old-project".into(),
            archived_at: 1_766_000_200,
        }],
    }
}

#[test]
fn employee_id_accepts_only_gh_plus_four_ascii_digits() {
    for valid in ["GH-0000", "GH-0003", "GH-9999"] {
        let parsed = id(valid);
        assert_eq!(parsed.as_str(), valid);
        assert_eq!(parsed.to_string(), valid);
        assert_eq!(String::from(parsed.clone()), valid);
        assert_eq!(
            serde_json::to_string(&parsed).unwrap(),
            format!("\"{valid}\"")
        );
        let decoded: EmployeeId = serde_json::from_str(&format!("\"{valid}\"")).unwrap();
        assert_eq!(decoded, parsed);
    }
    for invalid in [
        "",
        "GH-",
        "GH-000",
        "GH-00000",
        "gh-0001",
        "GB-0001",
        "GH-000a",
        "GH-٠٠٠١",
        "GH-０００１",
        " GH-0001",
        "GH-0001 ",
    ] {
        assert!(invalid.parse::<EmployeeId>().is_err(), "{invalid:?}");
        assert!(serde_json::from_str::<EmployeeId>(&format!("\"{invalid}\"")).is_err());
    }
    assert!(serde_json::from_str::<EmployeeId>("7").is_err());
}

#[test]
fn employee_node_round_trips_through_json() {
    let node = sample_node();
    let json = serde_json::to_string(&node).unwrap();
    let decoded: EmployeeNode = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, node);
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["schema_version"], json!(2));
    assert_eq!(value["employee_id"], json!("GH-0003"));
    assert_eq!(value["profile"]["status"], json!("trial"));
    assert_eq!(
        value["profile"]["appointments"][0]["status"],
        json!("trial")
    );
    assert_eq!(value["memories"][0]["status"], json!("superseded"));
    assert_eq!(value["avatar"]["mime"], json!("model/gltf-binary"));
}

#[test]
fn employee_node_optional_fields_may_be_omitted() {
    let mut value = serde_json::to_value(sample_node()).unwrap();
    let profile = value["profile"].as_object_mut().unwrap();
    for key in ["kind", "acting", "manager_id", "department", "start_date"] {
        profile.remove(key);
    }
    value["profile"]["appointments"][0]["status"] = json!("active");
    value["profile"]["appointments"][0]
        .as_object_mut()
        .unwrap()
        .remove("end_date");
    value["profile"]["appointments"][0]
        .as_object_mut()
        .unwrap()
        .remove("review");
    value["profile"]["appointments"][0]
        .as_object_mut()
        .unwrap()
        .remove("limits");
    value["memories"][0]["status"] = json!("pending");
    value["memories"][0]
        .as_object_mut()
        .unwrap()
        .remove("superseded_at");
    value["memories"][0]
        .as_object_mut()
        .unwrap()
        .remove("superseded_by");
    value["reviews"][0].as_object_mut().unwrap().remove("skill");
    value.as_object_mut().unwrap().remove("avatar");

    let node: EmployeeNode = serde_json::from_value(value).unwrap();
    assert_eq!(node.avatar, None);
    assert_eq!(node.profile.kind, None);
    assert_eq!(node.profile.department, None);
    assert_eq!(
        node.profile.appointments[0].status,
        AppointmentStatus::Active
    );
    assert_eq!(node.profile.appointments[0].end_date, None);
    assert_eq!(node.memories[0].status, MemoryStatus::Pending);
    assert_eq!(node.memories[0].superseded_by, None);
    assert_eq!(node.reviews[0].skill, None);
}

#[test]
fn employee_ref_round_trips() {
    let reference = EmployeeRef {
        schema_version: EMPLOYEE_REF_VERSION,
        employee_id: id("GH-0087"),
    };
    let json = serde_json::to_string(&reference).unwrap();
    assert_eq!(json, r#"{"schema_version":1,"employee_id":"GH-0087"}"#);
    let decoded: EmployeeRef = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, reference);
}

#[test]
fn company_meta_round_trips() {
    let meta = sample_meta();
    let json = serde_json::to_string(&meta).unwrap();
    let decoded: CompanyMeta = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, meta);
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        value["legacy_tag_targets"][0]["target_type"],
        json!("project")
    );
    assert_eq!(value["target_tags"][0]["target_type"], json!("project"));
    assert_eq!(value["skill_labels"]["benchmark-checklist"], Value::Null);
    assert_eq!(value["departments"], json!([]));
    assert_eq!(value["roles"], json!([]));
}

#[test]
fn legacy_meta_departments_round_trip_then_omit_when_empty() {
    let raw = serde_json::json!({
        "schema_version": 1,
        "root": "示例公司",
        "departments": [{"id": 3, "name": "工程研发部", "parent_id": 1}],
        "roles": [{"id": "graphics-3d", "title": "3D 图形工程师", "department_id": 3}],
        "skill_labels": {},
        "tag_dictionary": [],
        "legacy_tag_targets": [],
        "target_tags": [],
        "archived_projects": []
    });
    let meta: CompanyMeta = serde_json::from_value(raw).unwrap();
    assert_eq!(meta.departments.len(), 1);
    assert_eq!(meta.roles.len(), 1);
    let value: Value = serde_json::to_value(&meta).unwrap();
    assert_eq!(value["departments"][0]["id"], json!(3));
    let mut cleared = meta;
    cleared.departments.clear();
    cleared.roles.clear();
    let value: Value = serde_json::to_value(&cleared).unwrap();
    assert_eq!(value["departments"], json!([]));
    assert_eq!(value["roles"], json!([]));
}

#[test]
fn department_node_round_trips_as_group_content() {
    use crate::{CONTENT_VERSION, CompanyContent, DEPARTMENT_NODE_VERSION};
    let mut node = DepartmentNode::new(7, "研发部", Some(1));
    node.supervisor_employee_id = Some(id("GH-0002"));
    node.roles.push(CompanyRole {
        id: "backend".into(),
        title: "后端工程师".into(),
        department_id: 7,
    });
    assert_eq!(node.schema_version, DEPARTMENT_NODE_VERSION);
    let content = CompanyContent::Department(Box::new(node.clone()));
    assert_eq!(content.kind(), pg_model::GROUP_KIND);
    let bytes = content.encode().unwrap();
    let decoded = CompanyContent::decode(pg_model::GROUP_KIND, CONTENT_VERSION, &bytes).unwrap();
    assert_eq!(decoded, content);
}

#[test]
fn missing_required_fields_are_rejected() {
    let node = serde_json::to_value(sample_node()).unwrap();

    let mut no_id = node.clone();
    no_id.as_object_mut().unwrap().remove("employee_id");
    assert!(serde_json::from_value::<EmployeeNode>(no_id).is_err());

    let mut no_version = node.clone();
    no_version.as_object_mut().unwrap().remove("schema_version");
    assert!(serde_json::from_value::<EmployeeNode>(no_version).is_err());

    let mut no_name = node.clone();
    no_name["profile"].as_object_mut().unwrap().remove("name");
    assert!(serde_json::from_value::<EmployeeNode>(no_name).is_err());

    let mut no_status = node.clone();
    no_status["profile"]
        .as_object_mut()
        .unwrap()
        .remove("status");
    assert!(serde_json::from_value::<EmployeeNode>(no_status).is_err());

    let mut no_summary = node.clone();
    no_summary["memories"][0]
        .as_object_mut()
        .unwrap()
        .remove("summary");
    assert!(serde_json::from_value::<EmployeeNode>(no_summary).is_err());

    let mut no_source = node;
    no_source["reviews"][0]
        .as_object_mut()
        .unwrap()
        .remove("source_file");
    assert!(serde_json::from_value::<EmployeeNode>(no_source).is_err());

    let mut reference = serde_json::to_value(EmployeeRef {
        schema_version: EMPLOYEE_REF_VERSION,
        employee_id: id("GH-0001"),
    })
    .unwrap();
    reference.as_object_mut().unwrap().remove("employee_id");
    assert!(serde_json::from_value::<EmployeeRef>(reference).is_err());

    let mut meta = serde_json::to_value(sample_meta()).unwrap();
    meta.as_object_mut().unwrap().remove("root");
    assert!(serde_json::from_value::<CompanyMeta>(meta).is_err());
}

#[test]
fn unknown_fields_are_rejected() {
    let mut node = serde_json::to_value(sample_node()).unwrap();
    node["profile"]["unexpected"] = json!(true);
    assert!(serde_json::from_value::<EmployeeNode>(node).is_err());

    let mut reference = serde_json::to_value(EmployeeRef {
        schema_version: EMPLOYEE_REF_VERSION,
        employee_id: id("GH-0001"),
    })
    .unwrap();
    reference["unexpected"] = json!(1);
    assert!(serde_json::from_value::<EmployeeRef>(reference).is_err());

    let mut meta = serde_json::to_value(sample_meta()).unwrap();
    meta["unexpected"] = json!({});
    assert!(serde_json::from_value::<CompanyMeta>(meta).is_err());
}

#[test]
fn malformed_payloads_return_json_errors() {
    assert!(serde_json::from_str::<EmployeeNode>("not json").is_err());
    assert!(serde_json::from_str::<EmployeeNode>(r#"{"employee_id":"GH-12"}"#).is_err());
    assert!(
        serde_json::from_value::<EmployeeRef>(json!({
            "schema_version": 1,
            "employee_id": "GH-12"
        }))
        .is_err()
    );
}

#[test]
fn directory_content_shares_display_behavior_and_rejects_canvas_edits() {
    use crate::{CONTENT_VERSION, CompanyContent, ContentError, DISPLAY_CARD};
    let employee = sample_node();
    let id = employee.employee_id.clone();
    for original in [
        CompanyContent::Employee(Box::new(employee)),
        CompanyContent::Reference(id),
        CompanyContent::Organization(Box::new(sample_meta())),
    ] {
        assert_eq!(original.kind(), DISPLAY_CARD);
        let bytes = original.encode().unwrap();
        let mut decoded = CompanyContent::decode(DISPLAY_CARD, CONTENT_VERSION, &bytes).unwrap();
        assert_eq!(
            decoded.set_title("改名".into()),
            Err(ContentError::ReadOnly)
        );
        assert_eq!(decoded, original);
    }
}
