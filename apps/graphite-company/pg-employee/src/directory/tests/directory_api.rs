use super::*;
#[test]
fn add_trial_allocates_first_free_id_including_departed() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    directory
        .add_employee(
            &id("GH-0001"),
            EmploymentStatus::Departed,
            None,
            &edit("离任甲"),
        )
        .unwrap();
    directory
        .add_employee(
            &id("GH-0003"),
            EmploymentStatus::Active,
            None,
            &edit("在任丙"),
        )
        .unwrap();
    let first = directory.add_trial(&edit("试用乙")).unwrap();
    assert_eq!(first.to_string(), "GH-0002");
    let second = directory.add_trial(&edit("试用丁")).unwrap();
    assert_eq!(second.to_string(), "GH-0004");
    let node = directory
        .snapshot()
        .unwrap()
        .employee(&second)
        .unwrap()
        .clone();
    assert_eq!(node.profile.status, EmploymentStatus::Trial);
    assert_eq!(node.profile.name, "试用丁");
}

#[test]
fn set_department_only_changes_department() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    let (first, _) = organization(&directory);
    let mut person = edit("甲");
    person.manager_id = Some(id("GH-0009"));
    directory
        .add_employee(
            &id("GH-0009"),
            EmploymentStatus::Active,
            None,
            &edit("上级"),
        )
        .unwrap();
    directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Trial, None, &person)
        .unwrap();
    let department = graphite_company_model::DepartmentRef {
        id: first,
        name: "研发部".into(),
    };
    directory
        .set_department(&id("GH-0001"), Some(department))
        .unwrap();
    let node = directory
        .snapshot()
        .unwrap()
        .employee(&id("GH-0001"))
        .unwrap()
        .clone();
    assert_eq!(node.profile.department.unwrap().name, "研发部");
    assert_eq!(node.profile.manager_id, Some(id("GH-0009")));
    assert_eq!(node.profile.status, EmploymentStatus::Trial);
    assert_eq!(node.profile.role_ids, person.role_ids);
    let missing = directory.set_department(
        &id("GH-0001"),
        Some(graphite_company_model::DepartmentRef {
            id: 999,
            name: "不存在".into(),
        }),
    );
    assert_eq!(
        missing,
        Err(DirectoryError::Invalid(
            "部门不存在，请使用部门列表中的完整名称或清空归属".into()
        ))
    );
    directory.set_department(&id("GH-0001"), None).unwrap();
    let node = directory
        .snapshot()
        .unwrap()
        .employee(&id("GH-0001"))
        .unwrap()
        .clone();
    assert_eq!(node.profile.department, None);
    assert!(directory.set_department(&id("GH-0999"), None).is_err());
}

#[test]
fn find_memories_recall_and_purge_keep_old_semantics() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Active, None, &edit("甲"))
        .unwrap();
    directory
        .add_employee(&id("GH-0002"), EmploymentStatus::Active, None, &edit("乙"))
        .unwrap();
    let first = directory
        .add_memory(&id("GH-0001"), "项目一", "模块甲", "摘要一", "凭证一")
        .unwrap();
    directory.verify_memory(&id("GH-0001"), first).unwrap();
    let second = directory
        .add_memory(&id("GH-0002"), "项目一", "模块甲", "摘要二", "凭证二")
        .unwrap();
    directory.verify_memory(&id("GH-0002"), second).unwrap();
    let pending = directory
        .add_memory(&id("GH-0001"), "项目一", "模块甲", "摘要三", "凭证三")
        .unwrap();

    let by_number = directory
        .find_memories(None, &format!("#{second}"), 10)
        .unwrap();
    assert_eq!(by_number.len(), 1);
    assert_eq!(by_number[0].employee_id, "GH-0002");
    let personal = directory
        .find_memories(Some(&id("GH-0001")), "", 10)
        .unwrap();
    assert_eq!(personal.len(), 2);
    assert!(
        personal
            .iter()
            .any(|row| row.id == pending && row.status == "pending")
    );
    let recalled = directory
        .recall(&id("GH-0001"), "项目一", "模块甲", "", 10)
        .unwrap();
    assert_eq!(recalled.len(), 1);
    assert_eq!(recalled[0].id, first);
    assert_eq!(recalled[0].evidence, "凭证一");

    directory.archive_project("项目一").unwrap();
    assert!(
        directory
            .recall(&id("GH-0001"), "项目一", "模块甲", "", 10)
            .unwrap()
            .is_empty()
    );
    let purged = directory.purge_archived_project("项目一").unwrap();
    assert_eq!(purged, 3);
    assert!(
        directory
            .find_memories(None, "摘要", 10)
            .unwrap()
            .is_empty()
    );
    // 归档标记保留，恢复后仍能新增记忆。
    let again = directory
        .add_memory(&id("GH-0001"), "项目二", "模块甲", "摘要四", "凭证四")
        .unwrap();
    directory.verify_memory(&id("GH-0001"), again).unwrap();
    assert_eq!(directory.purge_archived_project("项目二").unwrap(), 0);
}

#[test]
fn employee_position_round_trips_through_overview_node() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    directory
        .add_employee(&id("GH-0001"), EmploymentStatus::Active, None, &edit("甲"))
        .unwrap();
    let before = directory.snapshot().unwrap();
    assert_eq!(before.position_of(&id("GH-0001")), None);
    assert!(
        directory
            .set_employee_position(&id("GH-0001"), f64::NAN, 0.)
            .is_err()
    );
    directory
        .set_employee_position(&id("GH-0001"), 321.5, -42.25)
        .unwrap();
    let snapshot = directory.snapshot().unwrap();
    assert_eq!(snapshot.position_of(&id("GH-0001")), Some((321.5, -42.25)));
    drop(directory);
    let reopened = fixture.open();
    assert_eq!(
        reopened.snapshot().unwrap().position_of(&id("GH-0001")),
        Some((321.5, -42.25))
    );
}

#[test]
fn dismiss_employee_soft_hides_but_keeps_node_and_id() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    let first = directory.add_trial(&edit("甲")).unwrap();
    let second = directory.add_trial(&edit("乙")).unwrap();
    assert_eq!(first.to_string(), "GH-0001");
    assert_eq!(second.to_string(), "GH-0002");
    let binding = directory.employee_binding(&first).unwrap();
    directory
        .dismiss_employee(&first, Some(binding.version))
        .unwrap();
    let snapshot = directory.snapshot().unwrap();
    let node = snapshot.employee(&first).unwrap();
    assert_eq!(node.profile.status, EmploymentStatus::Departed);
    assert!(
        snapshot
            .canvas_employees()
            .into_iter()
            .all(|n| n.employee_id != first)
    );
    assert!(directory.profile(first.as_str(), false).is_err());
    assert!(
        directory.dismiss_employee(&first, None).is_err(),
        "already departed cannot be dismissed again"
    );
    let next = directory.add_trial(&edit("丙")).unwrap();
    assert_eq!(next.to_string(), "GH-0003", "departed ids are never reused");
}

#[test]
fn display_number_recycles_from_departed_but_internal_identity_stays_unique() {
    let fixture = Fixture::new();
    let directory = fixture.open();
    let first = directory.add_trial(&edit("甲")).unwrap();
    let second = directory.add_trial(&edit("乙")).unwrap();
    assert_eq!(first.to_string(), "GH-0001");
    assert_eq!(second.to_string(), "GH-0002");
    let first_profile = directory.profile("GH-0001", false).unwrap();
    assert_eq!(first_profile.display_number, "GH-0001");
    let binding = directory.employee_binding(&first).unwrap();
    directory
        .dismiss_employee(&first, Some(binding.version))
        .unwrap();

    let third = directory.add_trial(&edit("丙")).unwrap();
    assert_eq!(third.to_string(), "GH-0003", "internal id stays unique");
    let profile = directory.profile(third.as_str(), false).unwrap();
    assert_eq!(
        profile.display_number, "GH-0001",
        "display number is recycled"
    );
    let snapshot = directory.snapshot().unwrap();
    assert_eq!(
        snapshot.employee(&first).unwrap().profile.status,
        EmploymentStatus::Departed
    );
    assert_eq!(
        snapshot.employee(&third).unwrap().profile.display_number,
        "GH-0001"
    );
    assert_eq!(
        snapshot.employee(&second).unwrap().profile.display_number,
        "GH-0002"
    );
}
