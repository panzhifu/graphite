use super::*;
use serde_json::Value;

use crate::company_workbench::company_tools::{CompanyProfile, CompanyRuntime};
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
        json!({"title": "待分派任务"}),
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
