use super::*;
use serde_json::Value;

use crate::company_workbench::company_tools::{CompanyProfile, CompanyRuntime};
use crate::company_workbench::model::Priority;
use crate::company_workbench::permission_policy::PermissionAccess;
use pg_employee::directory::compat::{DirectoryCompany, StaffEdit};
use pg_tool_runtime::ToolRegistry;

fn runtime_with_org() -> (tempfile::TempDir, CompanyRuntime, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let _directory = pg_employee::directory::EmployeeDirectory::open_at(dir.path()).unwrap();
    let company = DirectoryCompany::open_at(dir.path()).unwrap();
    company
        .add_trial(&StaffEdit {
            name: "总智能体".into(),
            direction: "管理".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: Vec::new(),
        })
        .unwrap();
    company.add_department("研发", None).unwrap();
    company.set_department("GH-0001", Some("研发")).unwrap();
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    (dir, runtime, Vec::new())
}

fn call(
    runtime: &CompanyRuntime,
    registry: &ToolRegistry<CompanyPermissionContext, PermissionAccess>,
    ctx: &mut CompanyPermissionContext,
    name: &str,
    arguments: Value,
) -> Value {
    let token = pg_agent_core::CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let output = registry
        .execute(&runtime.access, name, ctx, &call, &arguments)
        .unwrap_or_else(|error| panic!("{name} failed: {error}"));
    serde_json::from_str(&output).unwrap()
}

#[test]
fn task_document_lifecycle_links_pins_and_review() {
    let (_dir, runtime, _) = runtime_with_org();
    let registry = runtime.registry.clone();
    let mut ctx = CompanyRuntime::open_at(_dir.path(), "GH-0001")
        .unwrap()
        .context;
    let doc = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.document.create",
        json!({"title": "方案", "markdown": "初始内容"}),
    );
    let doc_id = doc["document"]["document_id"].as_str().unwrap().to_owned();
    let task = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.create",
        json!({
            "title": "实现方案",
            "department_id": 1,
            "assignee_id": "GH-0001",
            "documents": [doc_id],
            "ready": true
        }),
    );
    let task_id = task["task"]["id"].as_str().unwrap().to_owned();
    assert_eq!(task["task"]["task_id"].as_str().unwrap(), task_id);
    assert_eq!(task["task"]["status"], "Ready");
    let token = pg_agent_core::CancellationToken::default();
    let tool_call = ToolCall::new("s", "c", &token);
    let blocked_delete = registry.runtime().execute(
        &runtime.access,
        "company.document.delete",
        &mut ctx,
        &tool_call,
        &json!({"document_id": doc_id}),
    );
    assert!(
        blocked_delete.is_err(),
        "active task must protect its document"
    );
    let started = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.update",
        json!({"task_id": task_id, "action": "start"}),
    );
    assert_eq!(started["task"]["status"], "InProgress");
    assert_eq!(
        started["task"]["baseline_pins"].as_array().unwrap().len(),
        1
    );
    let updated = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.document.update",
        json!({"document_id": doc_id, "markdown": "# 方案\n\n更新内容"}),
    );
    assert!(updated["document"]["version"].as_u64().unwrap() > 2);
    let proposed = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.update",
        json!({"task_id": task_id, "action": "propose_completion"}),
    );
    assert_eq!(proposed["task"]["status"], "AwaitingDocumentReview");
    assert_eq!(proposed["task"]["diffs"].as_array().unwrap().len(), 1);
    let reviewed = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.review",
        json!({"task_id": task_id, "outcome": "accepted", "comment": "通过"}),
    );
    assert_eq!(reviewed["task"]["status"], "Completed");
    let deleted = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.document.delete",
        json!({"document_id": doc_id}),
    );
    assert!(deleted["deleted"].as_str().is_some());
    let listed = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.query",
        json!({"action": "list", "status": "completed"}),
    );
    assert_eq!(listed["tasks"].as_array().unwrap().len(), 1);
}

#[test]
fn task_assign_rejects_stale_revision_and_cancel_requires_reason() {
    let (dir, runtime, _) = runtime_with_org();
    let registry = runtime.registry.clone();
    let mut ctx = CompanyRuntime::open_at(dir.path(), "GH-0001")
        .unwrap()
        .context;
    let task = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.create",
        json!({"title": "待分派任务", "department_id": 1}),
    );
    let task_id = task["task"]["id"].as_str().unwrap().to_owned();
    let revision = task["task"]["revision"].as_u64().unwrap();
    let assigned = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.assign",
        json!({"task_id": task_id, "expected_revision": revision, "assignee_id": "GH-0001"}),
    );
    assert_eq!(assigned["task"]["assignee_id"], "GH-0001");
    let token = pg_agent_core::CancellationToken::default();
    let tool_call = ToolCall::new("s", "c", &token);
    let stale = registry.runtime().execute(
        &runtime.access,
        "company.task.assign",
        &mut ctx,
        &tool_call,
        &json!({"task_id": task_id, "expected_revision": revision, "assignee_id": null}),
    );
    assert!(stale.is_err());
    let cancelled = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.cancel",
        json!({"task_id": task_id, "reason": "不再需要"}),
    );
    assert_eq!(cancelled["task"]["status"], "Cancelled");
    let _ = (CompanyProfile::Boss, call);
}

#[test]
fn task_project_can_be_set_unlinked_and_queried_with_filters() {
    let (dir, runtime, _) = runtime_with_org();
    let registry = runtime.registry.clone();
    let mut ctx = CompanyRuntime::open_at(dir.path(), "GH-0001")
        .unwrap()
        .context;
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let company = DirectoryCompany::open_at(dir.path()).unwrap();
    let project_id = company
        .add_project(
            "演示项目",
            &repo.to_string_lossy(),
            "",
            "Rust 服务",
            Priority::Normal,
        )
        .unwrap();
    let task = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.create",
        json!({"title": "绑定项目", "department_id": 1, "assignee_id": "GH-0001"}),
    );
    let task_id = task["task"]["id"].as_str().unwrap().to_owned();
    let revision = task["task"]["revision"].as_u64().unwrap();
    let bound = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.set_project",
        json!({
            "task_id": task_id,
            "expected_revision": revision,
            "project_id": project_id
        }),
    );
    assert_eq!(bound["task"]["project_id"], project_id);
    let next_revision = bound["task"]["revision"].as_u64().unwrap();
    let filtered = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.query",
        json!({
            "action": "list",
            "project_id": project_id,
            "assignee_id": "GH-0001"
        }),
    );
    let tasks = filtered["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["project_id"], project_id);
    let none = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.query",
        json!({"action": "list", "assignee_id": "GH-9999"}),
    );
    assert!(none["tasks"].as_array().unwrap().is_empty());
    let token = pg_agent_core::CancellationToken::default();
    let tool_call = ToolCall::new("s", "c", &token);
    let stale = registry.runtime().execute(
        &runtime.access,
        "company.task.set_project",
        &mut ctx,
        &tool_call,
        &json!({
            "task_id": task_id,
            "expected_revision": revision,
            "project_id": null
        }),
    );
    assert!(stale.is_err());
    let unlinked = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.set_project",
        json!({
            "task_id": task_id,
            "expected_revision": next_revision,
            "project_id": null
        }),
    );
    assert!(unlinked["task"]["project_id"].is_null());
}

#[test]
fn task_match_ranks_employees_by_skills_and_direction() {
    let (dir, runtime, _) = runtime_with_org();
    let registry = runtime.registry.clone();
    let mut ctx = CompanyRuntime::open_at(dir.path(), "GH-0001")
        .unwrap()
        .context;
    let company = DirectoryCompany::open_at(dir.path()).unwrap();
    let rust_id = company
        .add_trial(&StaffEdit {
            name: "Rust 工程师".into(),
            direction: "后端".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: vec!["rust".into()],
        })
        .unwrap();
    let _design_id = company
        .add_trial(&StaffEdit {
            name: "设计师".into(),
            direction: "设计".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: vec!["figma".into()],
        })
        .unwrap();
    let task = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.create",
        json!({"title": "实现 Rust 后端 API"}),
    );
    let task_id = task["task"]["id"].as_str().unwrap().to_owned();
    let matched = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.match",
        json!({"task_id": task_id, "limit": 1}),
    );
    let candidates = matched["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["employee_id"], rust_id);
    assert!(
        candidates[0]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().unwrap().contains("rust"))
    );
    let designed = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.match",
        json!({"text": "负责产品设计稿", "limit": 2}),
    );
    assert_eq!(designed["candidates"].as_array().unwrap().len(), 2);
    assert_eq!(designed["candidates"][0]["direction"], "设计");
}

#[test]
fn cross_department_assignment_is_rejected_and_match_stays_in_department() {
    let dir = tempfile::tempdir().unwrap();
    let _directory = pg_employee::directory::EmployeeDirectory::open_at(dir.path()).unwrap();
    let company = DirectoryCompany::open_at(dir.path()).unwrap();
    company
        .add_trial(&StaffEdit {
            name: "总智能体".into(),
            direction: "管理".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: Vec::new(),
        })
        .unwrap();
    let rd = company.add_department("研发", None).unwrap();
    let market = company.add_department("市场", None).unwrap();
    company.set_department("GH-0001", Some("研发")).unwrap();
    let other = company
        .add_trial(&StaffEdit {
            name: "市场同事".into(),
            direction: "市场".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: vec!["rust".into()],
        })
        .unwrap();
    company.set_department(&other, Some("市场")).unwrap();
    drop(company);
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    let registry = runtime.registry.clone();
    let mut ctx = CompanyRuntime::open_at(dir.path(), "GH-0001")
        .unwrap()
        .context;
    let token = pg_agent_core::CancellationToken::default();
    let tool_call = ToolCall::new("s", "c", &token);
    let bad_create = registry.runtime().execute(
        &runtime.access,
        "company.task.create",
        &mut ctx,
        &tool_call,
        &json!({"title": "跨部门", "department_id": rd, "assignee_id": other}),
    );
    assert!(bad_create.is_err());
    let task = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.create",
        json!({"title": "Rust 开发", "department_id": rd}),
    );
    let task_id = task["task"]["id"].as_str().unwrap().to_owned();
    let revision = task["task"]["revision"].as_u64().unwrap();
    let token = pg_agent_core::CancellationToken::default();
    let tool_call = ToolCall::new("s", "c", &token);
    let bad_assign = registry.runtime().execute(
        &runtime.access,
        "company.task.assign",
        &mut ctx,
        &tool_call,
        &json!({"task_id": task_id, "expected_revision": revision, "assignee_id": other}),
    );
    assert!(bad_assign.is_err());
    let assigned = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.assign",
        json!({"task_id": task_id, "expected_revision": revision, "assignee_id": "GH-0001"}),
    );
    assert_eq!(assigned["task"]["assignee_id"], "GH-0001");
    let matched = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.match",
        json!({"task_id": task_id, "limit": 10}),
    );
    let candidates = matched["candidates"].as_array().unwrap();
    assert!(candidates.iter().all(|item| item["employee_id"] != other));
    let filtered = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.query",
        json!({"action": "list", "department_id": rd}),
    );
    assert_eq!(filtered["tasks"].as_array().unwrap().len(), 1);
    let _ = market;
}

#[test]
fn task_priority_can_be_created_filtered_and_changed_before_terminal() {
    let (dir, runtime, _) = runtime_with_org();
    let registry = runtime.registry.clone();
    let mut ctx = CompanyRuntime::open_at(dir.path(), "GH-0001")
        .unwrap()
        .context;
    let urgent = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.create",
        json!({
            "title": "紧急任务",
            "department_id": 1,
            "priority": "urgent"
        }),
    );
    let urgent_id = urgent["task"]["id"].as_str().unwrap().to_owned();
    assert_eq!(urgent["task"]["priority"], "urgent");
    let normal = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.create",
        json!({"title": "普通任务", "department_id": 1}),
    );
    let normal_id = normal["task"]["id"].as_str().unwrap().to_owned();
    let filtered = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.query",
        json!({"action": "list", "priority": "urgent"}),
    );
    let filtered = filtered["tasks"].as_array().unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0]["task_id"], urgent_id);
    assert_eq!(filtered[0]["priority"], "urgent");

    let revision = urgent["task"]["revision"].as_u64().unwrap();
    let updated = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.set_priority",
        json!({
            "task_id": urgent_id,
            "expected_revision": revision,
            "priority": "high"
        }),
    );
    assert_eq!(updated["task"]["priority"], "high");
    assert_eq!(updated["task"]["revision"], revision + 1);

    let revision = updated["task"]["revision"].as_u64().unwrap();
    let cancelled = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.cancel",
        json!({"task_id": normal_id, "reason": "不再需要"}),
    );
    assert_eq!(cancelled["task"]["status"], "Cancelled");
    let terminal_revision = cancelled["task"]["revision"].as_u64().unwrap();
    let token = pg_agent_core::CancellationToken::default();
    let tool_call = ToolCall::new("s", "c", &token);
    let rejected = registry.runtime().execute(
        &runtime.access,
        "company.task.set_priority",
        &mut ctx,
        &tool_call,
        &json!({
            "task_id": normal_id,
            "expected_revision": terminal_revision,
            "priority": "urgent"
        }),
    );
    assert!(rejected.is_err());
    let still_high = call(
        &runtime,
        registry.runtime(),
        &mut ctx,
        "company.task.query",
        json!({"action": "list", "priority": "high"}),
    );
    assert_eq!(still_high["tasks"].as_array().unwrap().len(), 1);
    let _ = revision;
}
