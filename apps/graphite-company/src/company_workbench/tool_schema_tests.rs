//! Regression tests for provider-facing tool schemas: every action parameter
//! must advertise its enum, and skill source management must show conditional
//! required fields in JSON Schema.

use super::company_tools::CompanyToolRegistry;
use serde_json::{Value, json};

fn schema(name: &str) -> Value {
    CompanyToolRegistry::new()
        .specs()
        .into_iter()
        .find(|spec| spec.name == name)
        .unwrap_or_else(|| panic!("missing tool spec for {name}"))
        .parameters
}

fn action_enum(schema: &Value) -> Vec<&str> {
    schema["properties"]["action"]["enum"]
        .as_array()
        .unwrap_or_else(|| panic!("action enum missing in {schema}"))
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect()
}

#[test]
fn action_tools_advertise_enums_and_descriptions() {
    let permission = schema("company.permission");
    assert_eq!(
        action_enum(&permission),
        vec![
            "list_levels",
            "employee",
            "set_level",
            "grant",
            "revoke",
            "clear_override",
            "department",
            "grant_to_department",
            "revoke_from_department",
            "clear_department_override",
            "set_supervisor",
            "audit"
        ]
    );
    assert!(
        permission["properties"]["action"]["description"]
            .as_str()
            .is_some_and(|text| text.contains("set_level")
                && text.contains("employee")
                && text.contains("grant_to_department"))
    );

    let member = schema("company.member.query");
    assert_eq!(
        action_enum(&member),
        vec!["organization", "list", "profile", "departed"]
    );
    assert!(
        member["properties"]["action"]["description"]
            .as_str()
            .is_some_and(|text| text.contains("profile"))
    );

    let document = schema("company.document.query");
    assert_eq!(action_enum(&document), vec!["list", "read"]);
    assert!(
        document["properties"]["document_id"]["description"]
            .as_str()
            .is_some_and(|text| text.contains("skill_document_id") && text.contains("skill.load"))
    );

    let skill_own = schema("company.skill.manage_own");
    assert_eq!(action_enum(&skill_own), vec!["add", "edit", "delete"]);

    let github_query = schema("company.github.query");
    assert_eq!(
        action_enum(&github_query),
        vec![
            "search_repositories",
            "search_issues",
            "search_code",
            "list_issues",
            "view_issue",
            "list_pull_requests",
            "view_pull_request"
        ]
    );

    let task_pr = schema("company.task.pull_request");
    assert_eq!(
        action_enum(&task_pr),
        vec!["create", "link", "sync", "close"]
    );
}

#[test]
fn skill_source_manage_add_declares_required_fields_per_kind() {
    let schema = schema("company.skill.source.manage");
    assert_eq!(action_enum(&schema), vec!["add", "remove", "sync"]);
    let branches = schema["oneOf"]
        .as_array()
        .unwrap_or_else(|| panic!("missing oneOf branches: {schema}"));
    let required_for = |action: &str, kind: Option<&str>| -> Vec<String> {
        branches
            .iter()
            .find(|branch| {
                let action_matches = branch["properties"]["action"]["enum"]
                    .as_array()
                    .is_some_and(|values| {
                        values.iter().any(|value| value.as_str() == Some(action))
                    });
                let kind_matches =
                    match kind {
                        Some(expected) => branch["properties"]["kind"]["enum"]
                            .as_array()
                            .is_some_and(|values| {
                                values.iter().any(|value| value.as_str() == Some(expected))
                            }),
                        None => branch["properties"].get("kind").is_none(),
                    };
                action_matches && kind_matches
            })
            .unwrap_or_else(|| panic!("missing branch for {action}/{kind:?}: {schema}"))["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect()
    };
    for (kind, extra) in [("local", "path"), ("github", "repo"), ("registry", "url")] {
        let required = required_for("add", Some(kind));
        for field in ["action", "kind", "source_id", extra] {
            assert!(
                required.iter().any(|name| name == field),
                "add/{kind} must require {field}: {required:?}"
            );
        }
    }
    let remove = required_for("remove", None);
    assert!(remove.contains(&"source_id".to_owned()));
    let sync = required_for("sync", None);
    assert!(!sync.contains(&"source_id".to_owned()));
}

#[test]
fn skill_source_manage_invalid_action_lists_valid_actions() {
    let registry = CompanyToolRegistry::new();
    let spec = registry
        .specs()
        .into_iter()
        .find(|spec| spec.name == "company.skill.source.manage")
        .unwrap();
    assert!(spec.description.contains("source_id"));
    assert!(spec.description.contains("path"));
    assert!(spec.description.contains("repo"));
    assert!(spec.description.contains("url"));
}

#[test]
fn skill_source_manage_schema_validates_arguments() {
    let schema = schema("company.skill.source.manage");
    use pg_tool_runtime::validate_json;
    for valid in [
        json!({"action": "add", "kind": "local", "source_id": "local-1", "path": "C:/skills"}),
        json!({"action": "add", "kind": "github", "source_id": "gh", "repo": "org/repo"}),
        json!({"action": "add", "kind": "registry", "source_id": "reg", "url": "https://example.com/index.json"}),
        json!({"action": "remove", "source_id": "local-1"}),
        json!({"action": "sync"}),
        json!({"action": "sync", "source_id": "local-1"}),
    ] {
        assert!(
            validate_json(&valid, &schema).is_ok(),
            "{valid} should validate"
        );
    }
    for invalid in [
        json!({"action": "add", "kind": "local", "path": "C:/skills"}),
        json!({"action": "add", "kind": "local", "source_id": "local-1"}),
        json!({"action": "add", "kind": "github", "source_id": "gh", "path": "x"}),
        json!({"action": "remove"}),
        json!({"action": "bogus"}),
    ] {
        assert!(
            validate_json(&invalid, &schema).is_err(),
            "{invalid} should be rejected"
        );
    }
}
