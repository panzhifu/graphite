use std::fs;
use std::path::PathBuf;

use graphite_company_model::{CompanyContent, EmployeeId, EmploymentStatus};
use pg_model::{ActorId, CommandEngine};
use pg_storage::SqliteProjectStore;
use tempfile::TempDir;

use super::*;
use crate::directory::edit::EmployeeEdit;

mod directory_api;
mod queries;

struct Fixture {
    _temp: TempDir,
    config: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("配置");
        Self {
            _temp: temp,
            config,
        }
    }

    fn open(&self) -> EmployeeDirectory {
        EmployeeDirectory::open_at(&self.config).unwrap()
    }
}

fn id(value: &str) -> EmployeeId {
    EmployeeId::parse(value).unwrap()
}

fn edit(name: &str) -> EmployeeEdit {
    EmployeeEdit {
        name: name.to_owned(),
        direction: "桌面 交互".into(),
        acting: None,
        manager_id: None,
        role_ids: Vec::new(),
        skills: Vec::new(),
    }
}

fn sample_glb(employee: &str) -> Vec<u8> {
    let recipe = crate::sample_recipe().replace("GH-9999", employee);
    let model = crate::shape::build(recipe.as_bytes()).unwrap();
    crate::glb::encode(&model).unwrap()
}

fn organization(directory: &EmployeeDirectory) -> (i64, i64) {
    let first = directory.add_department("研发部", None).unwrap();
    let second = directory.add_department("质量部", Some(first)).unwrap();
    directory
        .add_role("desktop-ui", "桌面界面工程师", first)
        .unwrap();
    directory.add_role("qa", "质量保障工程师", second).unwrap();
    (first, second)
}

#[test]
fn creates_overview_and_reopens_without_rebuilding() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    assert_eq!(directory.config_root(), fixture.config.as_path());
    assert_eq!(
        directory.overview_folder(),
        fixture.config.join("agent-company/overview")
    );
    assert_eq!(
        directory.pointer_database(),
        fixture.config.join("agent-company/agent_company.db")
    );
    assert!(directory.overview_folder().join("project.json").is_file());
    assert!(
        directory
            .overview_folder()
            .join("canvases/overview.graphite")
            .is_file()
    );
    assert!(directory.pointer_database().is_file());
    let snapshot = directory.snapshot().unwrap();
    assert_eq!(snapshot.meta.root, "公司");
    assert!(snapshot.departments.is_empty());
    assert!(snapshot.employees.is_empty());
    assert!(snapshot.refs.is_empty());

    let project_id = directory.project_id();
    let canvas_id = directory.canvas_id();
    let binding = directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Trial, None, &edit("甲"))
        .unwrap();
    assert_eq!(binding.version, 2);
    drop(directory);

    let reopened = fixture.open();
    assert_eq!(reopened.project_id(), project_id);
    assert_eq!(reopened.canvas_id(), canvas_id);
    assert_eq!(reopened.snapshot().unwrap().employees.len(), 1);
    let pointer = rusqlite::Connection::open_with_flags(
        reopened.pointer_database(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let stored: String = pointer
        .query_row(
            "SELECT value FROM company_meta WHERE key=?1",
            [KEY_PROJECT],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, project_id.to_string());
    drop(pointer);
    drop(reopened);

    fs::remove_file(fixture.config.join("agent-company/agent_company.db")).unwrap();
    let recovered = fixture.open();
    assert_eq!(recovered.project_id(), project_id);
    assert_eq!(recovered.canvas_id(), canvas_id);
    let snapshot = recovered.snapshot().unwrap();
    assert_eq!(snapshot.employees.len(), 1);
    assert_eq!(snapshot.employees[0].profile.name, "甲");
    let pointer = rusqlite::Connection::open_with_flags(
        recovered.pointer_database(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let restored: String = pointer
        .query_row(
            "SELECT value FROM company_meta WHERE key=?1",
            [KEY_CANVAS],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(restored, canvas_id.to_string());
}

#[test]
fn directory_references_resolve_the_updated_profile_without_copying_it() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    let employee = id("GH-9001");
    let profile = directory
        .add_employee(&employee, EmploymentStatus::Trial, None, &edit("甲"))
        .unwrap();
    let loaded = store::load_loaded(&directory).unwrap();
    let mut engine = CommandEngine::new(loaded.doc);
    engine.set_local_actor(store::ACTOR_ID);
    let value = CompanyContent::Reference(employee.clone());
    assert!(
        store::set_content(&mut engine, profile.node_id, profile.version, value.clone()).is_err()
    );
    let binding = store::add_content(&mut engine, value.clone()).unwrap();
    loaded
        .store
        .save_canvas(directory.project_id(), &store::finish_engine(engine))
        .unwrap();
    fixture
        .open()
        .update_employee(&employee, &edit("甲"), &edit("乙"))
        .unwrap();
    let saved = fixture.open();
    let snapshot = saved.snapshot().unwrap();
    assert_eq!(
        snapshot
            .employee(&snapshot.refs[0].employee_id)
            .unwrap()
            .profile
            .name,
        "乙"
    );
    let doc = store::load_loaded(&saved).unwrap().doc;
    assert_eq!(
        doc.nodes().get(binding.node_id).unwrap().content,
        value.content().unwrap()
    );
    assert_eq!(doc.nodes().get(profile.node_id).unwrap().kind, value.kind());
}

#[test]
fn employee_snapshot_is_sorted_and_filters_canvas_visibility() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    let (first, _) = organization(&directory);
    let mut active = edit("乙");
    active.role_ids = vec!["desktop-ui".into()];
    active.skills = vec!["rust-best-practices".into()];
    let active_binding = directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Active, None, &active)
        .unwrap();
    let mut trial = edit("丙");
    trial.manager_id = Some(id("GH-0001"));
    trial.role_ids = vec!["qa".into()];
    directory
        .add_employee(&id("GH-0002"), EmploymentStatus::Trial, None, &trial)
        .unwrap();
    directory
        .add_employee(
            &id("GH-0003"),
            EmploymentStatus::Departed,
            None,
            &edit("丁"),
        )
        .unwrap();
    directory
        .add_employee(
            &id("GH-0004"),
            EmploymentStatus::Unassigned,
            None,
            &edit("戊"),
        )
        .unwrap();
    let snapshot = directory.snapshot().unwrap();
    let ids: Vec<_> = snapshot
        .employees
        .iter()
        .map(|node| node.employee_id.to_string())
        .collect();
    assert_eq!(ids, ["GH-0001", "GH-0002", "GH-0003", "GH-0004"]);
    let visible: Vec<_> = snapshot
        .visible_employees()
        .map(|node| node.employee_id.to_string())
        .collect();
    assert_eq!(visible, ["GH-0001", "GH-0002"]);
    assert_eq!(snapshot.canvas_employees().len(), 2);
    assert_eq!(
        snapshot.employee(&id("GH-0003")).unwrap().profile.name,
        "丁"
    );
    assert!(
        snapshot
            .meta
            .skill_labels
            .contains_key("rust-best-practices")
    );
    assert_eq!(active_binding.version, 2);

    let mut updated = active.clone();
    updated.name = "乙改".into();
    let expected = EmployeeEdit::from_profile(&snapshot.employee(&id("GH-0001")).unwrap().profile);
    let new_binding = directory
        .update_employee(&id("GH-0001"), &expected, &updated)
        .unwrap();
    assert!(new_binding.version > active_binding.version);
    let snapshot = directory.snapshot().unwrap();
    let node = snapshot.employee(&id("GH-0001")).unwrap();
    assert_eq!(node.profile.name, "乙改");
    assert_eq!(node.profile.department, None);
    assert_eq!(snapshot.employees.len(), 4);
    // 未改动的工号记录保持原样。
    assert_eq!(
        snapshot.employee(&id("GH-0003")).unwrap().profile.name,
        "丁"
    );
    let profile = directory.profile("GH-0001", false).unwrap();
    assert_eq!(profile.status, "正式");
    assert_eq!(profile.department, None);
    let _ = first;
}

#[test]
fn avatars_are_optional_and_isolated() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Active, None, &edit("甲"))
        .unwrap();
    directory
        .add_employee(&id("GH-0002"), EmploymentStatus::Active, None, &edit("乙"))
        .unwrap();
    let binding = directory.employee_binding(&id("GH-0001")).unwrap();
    let bytes = sample_glb("GH-0001");
    let updated = directory
        .set_employee_avatar(&id("GH-0001"), binding.version, &bytes)
        .unwrap();
    assert!(updated.version > binding.version);
    assert_eq!(directory.avatar_bytes(&id("GH-0001")).unwrap(), bytes);
    assert!(matches!(
        directory.avatar_bytes(&id("GH-0002")),
        Err(DirectoryError::NotFound(_))
    ));
    assert_eq!(
        directory
            .snapshot()
            .unwrap()
            .employee(&id("GH-0002"))
            .unwrap()
            .profile
            .name,
        "乙"
    );
    let invalid = directory.set_employee_avatar(
        &id("GH-0002"),
        directory.employee_binding(&id("GH-0002")).unwrap().version,
        b"not glb",
    );
    assert!(matches!(invalid, Err(DirectoryError::Invalid(_))));
    assert!(matches!(
        directory.avatar_bytes(&id("GH-0002")),
        Err(DirectoryError::NotFound(_))
    ));
    let stale = directory.set_employee_avatar(
        &id("GH-0002"),
        binding.version.saturating_sub(1),
        &sample_glb("GH-0002"),
    );
    assert!(matches!(stale, Err(DirectoryError::VersionConflict { .. })));
    drop(directory);
    let reopened = fixture.open();
    assert_eq!(reopened.avatar_bytes(&id("GH-0001")).unwrap(), bytes);
    assert_eq!(reopened.profile("GH-0002", false).unwrap().name, "乙");
}

#[test]
fn field_expected_conflicts_ignore_unrelated_branches_and_repeat() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    let (first, second) = organization(&directory);
    let department = directory
        .snapshot()
        .unwrap()
        .department(second)
        .unwrap()
        .clone();
    directory
        .set_root_name_if_current("公司", "新顶层")
        .unwrap();
    // root 已改，但部门本身未变，旧部门表单仍可保存。
    directory
        .edit_department_if_current(
            department.id,
            &department.name,
            department.parent_id,
            "质量保障部",
            Some(first),
        )
        .unwrap();
    let root_conflict = directory.set_root_name_if_current("公司", "再次修改");
    assert_eq!(
        root_conflict,
        Err(DirectoryError::Conflict(
            "组织资料已更新，请刷新再试".into()
        ))
    );
    assert_eq!(
        directory.set_root_name_if_current("公司", "再次修改"),
        Err(DirectoryError::Conflict(
            "组织资料已更新，请刷新再试".into()
        ))
    );
    assert_eq!(directory.snapshot().unwrap().meta.root, "新顶层");

    let role = directory
        .snapshot()
        .unwrap()
        .departments
        .iter()
        .flat_map(|department| department.roles.iter())
        .find(|r| r.id == "qa")
        .unwrap()
        .clone();
    directory.add_role("extra", "无关岗位", first).unwrap();
    directory
        .edit_role_if_current(&role, "质量负责人", second)
        .unwrap();
    assert!(matches!(
        directory.edit_role_if_current(&role, "旧表单覆盖", second),
        Err(DirectoryError::Conflict(_))
    ));

    directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Active, None, &edit("甲"))
        .unwrap();
    let node = directory
        .snapshot()
        .unwrap()
        .employee(&id("GH-0001"))
        .unwrap()
        .clone();
    let expected = EmployeeEdit::from_profile(&node.profile);
    // 只给员工加标签会改变节点版本，但不改变 StaffEdit 字段，不构成员工表单冲突。
    directory
        .assign_tag(
            &id("GH-0001"),
            graphite_company_model::EmployeeTagKind::Topic,
            "标签",
            "说明",
            None,
        )
        .unwrap();
    let mut changed = expected.clone();
    changed.name = "甲改".into();
    directory
        .update_employee(&id("GH-0001"), &expected, &changed)
        .unwrap();
    let mut newer = changed.clone();
    newer.name = "甲再改".into();
    assert_eq!(
        directory.update_employee(&id("GH-0001"), &expected, &newer),
        Err(DirectoryError::Conflict("档案已更新，请刷新再试".into()))
    );
    assert_eq!(
        directory.update_employee(&id("GH-0001"), &expected, &newer),
        Err(DirectoryError::Conflict("档案已更新，请刷新再试".into()))
    );
    assert_eq!(directory.profile("GH-0001", false).unwrap().name, "甲改");
}

#[test]
fn node_version_conflicts_never_silently_overwrite() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    let old_meta_binding = directory.meta_binding().unwrap();
    let old_meta = directory.snapshot().unwrap().meta;
    directory.set_root_name("版本顶层").unwrap();
    let mut stale_meta = old_meta.clone();
    stale_meta.root = "旧表单".into();
    let conflict = directory
        .update_company_meta(&stale_meta, Some(old_meta_binding.version))
        .unwrap_err();
    match conflict {
        DirectoryError::VersionConflict {
            node_id,
            expected,
            actual,
        } => {
            assert_eq!(node_id, old_meta_binding.node_id);
            assert_eq!(expected, old_meta_binding.version);
            assert!(actual > expected);
        }
        other => panic!("expected version conflict, got {other:?}"),
    }
    assert_eq!(directory.snapshot().unwrap().meta.root, "版本顶层");
    assert_eq!(
        directory
            .update_company_meta(&stale_meta, Some(old_meta_binding.version))
            .unwrap_err(),
        DirectoryError::VersionConflict {
            node_id: old_meta_binding.node_id,
            expected: old_meta_binding.version,
            actual: directory.meta_binding().unwrap().version,
        }
    );
    assert_eq!(directory.snapshot().unwrap().meta.root, "版本顶层");

    directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Trial, None, &edit("甲"))
        .unwrap();
    let old_binding = directory.employee_binding(&id("GH-0001")).unwrap();
    let current = EmployeeEdit::from_profile(
        &directory
            .snapshot()
            .unwrap()
            .employee(&id("GH-0001"))
            .unwrap()
            .profile,
    );
    let mut first = current.clone();
    first.name = "第一版".into();
    directory
        .update_employee(&id("GH-0001"), &current, &first)
        .unwrap();
    let mut second = first.clone();
    second.name = "第二版".into();
    let error = directory
        .update_employee_at_version(&id("GH-0001"), old_binding.version, &second)
        .unwrap_err();
    match error {
        DirectoryError::VersionConflict {
            node_id,
            expected,
            actual,
        } => {
            assert_eq!(node_id, old_binding.node_id);
            assert_eq!(expected, old_binding.version);
            assert!(actual > expected);
        }
        other => panic!("expected version conflict, got {other:?}"),
    }
    assert_eq!(directory.profile("GH-0001", false).unwrap().name, "第一版");
    let current_version = directory.employee_binding(&id("GH-0001")).unwrap().version;
    assert!(matches!(
        directory.update_employee_at_version(&id("GH-0001"), old_binding.version, &second),
        Err(DirectoryError::VersionConflict { expected, actual, .. })
            if expected == old_binding.version && actual == current_version
    ));
    assert_eq!(directory.profile("GH-0001", false).unwrap().name, "第一版");
}

#[test]
fn tag_expected_checks_only_the_selected_dictionary_entry() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Active, None, &edit("甲"))
        .unwrap();
    directory
        .add_employee(&id("GH-0002"), EmploymentStatus::Active, None, &edit("乙"))
        .unwrap();
    let first = directory.create_tag("Rust 专长", "Rust 说明").unwrap();
    let second = directory.create_tag("设计 专长", "设计 说明").unwrap();
    directory.edit_tag(second, "设计新", "设计新说明").unwrap();
    // 改另一条词条不影响当前词条的 expected。
    directory
        .link_employee_tag_if_current(
            &id("GH-0001"),
            first,
            "Rust 专长",
            "Rust 说明",
            graphite_company_model::EmployeeTagKind::Verified,
            Some("独立评审凭证"),
        )
        .unwrap();
    assert!(matches!(
        directory.edit_tag(first, "Rust 新名", "Rust 新说明"),
        Err(DirectoryError::Invalid(_))
    ));
    directory
        .unlink_employee_tag(&id("GH-0001"), first)
        .unwrap();
    directory
        .edit_tag(first, "Rust 新名", "Rust 新说明")
        .unwrap();
    let conflict = directory.link_employee_tag_if_current(
        &id("GH-0002"),
        first,
        "Rust 专长",
        "Rust 说明",
        graphite_company_model::EmployeeTagKind::Identity,
        None,
    );
    assert_eq!(
        conflict,
        Err(DirectoryError::Conflict(
            "词条已变动，请重新选择并核对凭证".into()
        ))
    );
    assert_eq!(
        directory.link_employee_tag_if_current(
            &id("GH-0002"),
            first,
            "Rust 专长",
            "Rust 说明",
            graphite_company_model::EmployeeTagKind::Identity,
            None,
        ),
        Err(DirectoryError::Conflict(
            "词条已变动，请重新选择并核对凭证".into()
        ))
    );
    directory
        .link_employee_tag_if_current(
            &id("GH-0002"),
            first,
            "Rust 新名",
            "Rust 新说明",
            graphite_company_model::EmployeeTagKind::Identity,
            None,
        )
        .unwrap();
    let snapshot = directory.snapshot().unwrap();
    let node = snapshot.employee(&id("GH-0002")).unwrap();
    assert_eq!(snapshot.tags_of(&node.employee_id)[0].name, "Rust 新名");
}

fn rewrite_node_payload(
    directory: &EmployeeDirectory,
    node_id: pg_model::NodeId,
    expected_version: u64,
    mutate: impl FnOnce(&mut pg_model::NodeContent),
) {
    let document = store::load_loaded(directory).unwrap().doc;
    let mut content = document.nodes().get(node_id).unwrap().content.clone();
    mutate(&mut content);
    let mut engine = CommandEngine::new(document);
    engine.set_local_actor(ActorId::from_u128(1));
    store::submit_commands(
        &mut engine,
        vec![],
        vec![pg_model::ResolvedCommand::SetNodeContent {
            id: node_id,
            content,
            expected_version,
        }],
    )
    .unwrap();
    let changed = crate::directory::store::finish_engine(engine);
    let store = SqliteProjectStore::open_folder(directory.overview_folder())
        .unwrap()
        .0;
    store.save_canvas(directory.project_id(), &changed).unwrap();
}

#[test]
fn damaged_or_newer_payloads_are_reported_without_rewriting() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    let meta_binding = directory.meta_binding().unwrap();
    rewrite_node_payload(
        &directory,
        meta_binding.node_id,
        meta_binding.version,
        |content| content.version = 2,
    );
    let error = directory.snapshot().unwrap_err();
    assert!(
        matches!(
            error,
            DirectoryError::UnsupportedVersion {
                payload: "company",
                found: 2,
                expected: 1
            }
        ),
        "{error:?}"
    );

    let fixture = Fixture::new();
    let directory = fixture.open();
    let binding = directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Trial, None, &edit("甲"))
        .unwrap();
    rewrite_node_payload(&directory, binding.node_id, binding.version, |content| {
        content.data = vec![0xff, 0x00, 0xfe];
    });
    assert!(matches!(
        directory.snapshot(),
        Err(DirectoryError::Corrupt(_))
    ));

    let fixture = Fixture::new();
    let directory = fixture.open();
    let canvas = directory
        .overview_folder()
        .join("canvases/overview.graphite");
    fs::write(&canvas, b"not a canvas").unwrap();
    assert!(directory.snapshot().is_err());
    assert_eq!(fs::read(&canvas).unwrap(), b"not a canvas");
}

#[test]
fn employee_tags_are_stored_on_the_unified_node() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Trial, None, &edit("甲"))
        .unwrap();
    directory
        .assign_tag(
            &id("GH-0001"),
            graphite_company_model::EmployeeTagKind::Identity,
            "重点培养",
            "公司标签",
            None,
        )
        .unwrap();
    let loaded = store::load_loaded(&directory).unwrap();
    let parsed = store::parse_document(&loaded.doc).unwrap();
    let binding = parsed.employee_bindings.get(&id("GH-0001")).unwrap();
    let node = loaded.doc.nodes().get(binding.node_id).unwrap();
    assert_eq!(node.tags.len(), 1);
    assert_eq!(node.tags[0].name, "重点培养");
    assert!(!node.content.data.is_empty());
    let snapshot = directory.snapshot().unwrap();
    let tag = &snapshot.tags_of(&id("GH-0001"))[0];
    assert_eq!(tag.name, "重点培养");
    assert_eq!(tag.kind, graphite_company_model::EmployeeTagKind::Identity);
}

#[test]
fn department_nodes_are_groups_and_employees_are_their_children() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    let department = directory.add_department("研发部", None).unwrap();
    directory
        .add_employee(
            &id("GH-0001"),
            EmploymentStatus::Active,
            Some(graphite_company_model::DepartmentRef {
                id: department,
                name: "研发部".into(),
            }),
            &edit("甲"),
        )
        .unwrap();
    let snapshot = directory.snapshot().unwrap();
    let department_node = snapshot.department(department).unwrap();
    assert_eq!(department_node.name, "研发部");
    let (store, _) = SqliteProjectStore::open_folder(directory.overview_folder()).unwrap();
    let document = store
        .load_canvas(directory.project_id(), directory.canvas_id())
        .unwrap();
    let group = document
        .nodes()
        .iter()
        .find_map(|(key, node)| {
            (node.kind == pg_model::GROUP_KIND).then_some((NodeId::from_u128(*key), node))
        })
        .unwrap();
    let employee = document
        .nodes()
        .iter()
        .find_map(|(key, node)| {
            CompanyContent::read(node)
                .ok()
                .and_then(|content| match content {
                    CompanyContent::Employee(employee) if employee.employee_id == id("GH-0001") => {
                        Some(NodeId::from_u128(*key))
                    }
                    _ => None,
                })
        })
        .unwrap();
    assert_eq!(
        document.nodes().get(group.0).unwrap().children,
        vec![employee]
    );
    assert_eq!(
        document.nodes().get(employee).unwrap().parent,
        Some(group.0)
    );
}
