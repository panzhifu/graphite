use super::*;

#[test]
fn seeds_three_cumulative_levels() {
    let store = CompanyPermissions::in_memory().unwrap();
    let levels = store.levels().unwrap();
    assert_eq!(levels.len(), 3);
    assert_eq!(levels[0].name, "员工");
    assert_eq!(levels[1].name, "部门总管");
    assert_eq!(levels[2].name, "总智能体");
    assert!(levels[0].capabilities.is_subset(&levels[1].capabilities));
    assert!(levels[1].capabilities.is_subset(&levels[2].capabilities));
    assert!(
        levels[2]
            .capabilities
            .contains(capabilities::DEVELOPER_SHELL)
    );
    assert!(levels[1].capabilities.contains(capabilities::TASK_GITHUB));
    assert!(!levels[0].capabilities.contains(capabilities::TASK_GITHUB));
    assert!(levels[0].capabilities.contains(capabilities::GITHUB_READ));
    assert!(levels[0].capabilities.contains(capabilities::PLUGIN_USE));
    assert!(levels[1].capabilities.contains(capabilities::GITHUB_WRITE));
    assert!(!levels[0].capabilities.contains(capabilities::GITHUB_WRITE));
    assert!(levels[2].capabilities.contains(capabilities::MCP_USE));
    assert!(!levels[1].capabilities.contains(capabilities::MCP_USE));
    assert_eq!(
        store.effective_capabilities("GH-0001").unwrap(),
        levels[0].capabilities
    );
}

#[test]
fn level_and_overrides_control_effective_capabilities() {
    let mut store = CompanyPermissions::in_memory().unwrap();
    store
        .set_employee_level("operator", "GH-0002", LEVEL_DEPARTMENT_HEAD)
        .unwrap();
    assert_eq!(store.employee_level("GH-0002").unwrap(), Some(2));
    assert!(
        store
            .effective_capabilities("GH-0002")
            .unwrap()
            .contains(capabilities::TASK_ASSIGN)
    );
    store
        .set_override(
            "operator",
            "GH-0002",
            capabilities::DEVELOPER_SHELL,
            OverrideEffect::Grant,
        )
        .unwrap();
    store
        .set_override(
            "operator",
            "GH-0002",
            capabilities::TASK_ASSIGN,
            OverrideEffect::Revoke,
        )
        .unwrap();
    let effective = store.effective_capabilities("GH-0002").unwrap();
    assert!(effective.contains(capabilities::DEVELOPER_SHELL));
    assert!(!effective.contains(capabilities::TASK_ASSIGN));
    store
        .clear_override("operator", "GH-0002", capabilities::DEVELOPER_SHELL)
        .unwrap();
    assert!(
        !store
            .effective_capabilities("GH-0002")
            .unwrap()
            .contains(capabilities::DEVELOPER_SHELL)
    );
}

#[test]
fn validates_ids_levels_and_capabilities() {
    let mut store = CompanyPermissions::in_memory().unwrap();
    assert!(store.set_employee_level("operator", "GH-0002", 99).is_err());
    assert!(
        store
            .set_employee_level("operator", "not-an-id", 1)
            .is_err()
    );
    store.set_employee_level("operator", "GH-0002", 1).unwrap();
    assert!(
        store
            .set_override(
                "operator",
                "GH-0002",
                "Bad Capability",
                OverrideEffect::Grant
            )
            .is_err()
    );
    assert!(
        store
            .set_override(
                "operator",
                "GH-0003",
                capabilities::TASK_READ,
                OverrideEffect::Grant
            )
            .is_err()
    );
}

#[test]
fn loaded_tools_persist_per_employee() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent_company.db");
    {
        let store = CompanyPermissions::open(&path).unwrap();
        assert!(store.loaded_tools("GH-0001").unwrap().is_empty());
        store
            .record_loaded_tool("GH-0001", "company.project.update")
            .unwrap();
        store
            .record_loaded_tool("GH-0001", "company.project.update")
            .unwrap();
        store
            .record_loaded_tool("GH-0001", "company.github.query")
            .unwrap();
        store
            .record_loaded_tool("GH-0002", "company.task.match")
            .unwrap();
        let loaded = store.loaded_tools("GH-0001").unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(loaded.contains(&"company.project.update".to_owned()));
        assert!(loaded.contains(&"company.github.query".to_owned()));
    }
    let reopened = CompanyPermissions::open(&path).unwrap();
    let loaded = reopened.loaded_tools("GH-0001").unwrap();
    assert_eq!(loaded.len(), 2);
    assert!(loaded.contains(&"company.project.update".to_owned()));
    assert_eq!(
        reopened.loaded_tools("GH-0002").unwrap(),
        vec!["company.task.match".to_owned()]
    );
}
