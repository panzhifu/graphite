use super::*;
use crate::company_workbench::company_tools::CompanyRuntime;
use crate::company_workbench::permission_policy::PermissionAccess;
use crate::company_workbench::permissions::LEVEL_DEPARTMENT_HEAD;
use pg_employee::directory::EmployeeDirectory;
use pg_employee::directory::compat::{DirectoryCompany, StaffEdit};
use std::sync::Arc;

fn setup() -> (
    tempfile::TempDir,
    Arc<crate::company_workbench::company_tools::CompanyToolRegistry>,
    CompanyPermissionContext,
    PermissionAccess,
) {
    let dir = tempfile::tempdir().unwrap();
    let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
    let company = DirectoryCompany::open_at(dir.path()).unwrap();
    company
        .add_trial(&StaffEdit {
            name: "小蓝总".into(),
            direction: "管理".into(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: Vec::new(),
        })
        .unwrap();
    company
        .add_trial(&StaffEdit {
            name: "林知夏".into(),
            direction: "人事".into(),
            acting: None,
            manager_id: Some("GH-0001".into()),
            role_ids: Vec::new(),
            skills: Vec::new(),
        })
        .unwrap();
    drop(company);
    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0002").unwrap();
    let CompanyRuntime {
        profile: _,
        access: _,
        context,
        registry,
        level: _,
    } = runtime;
    let employee = PermissionAccess::for_employee(&context.permissions, "GH-0002").unwrap();
    (dir, registry, context, employee)
}

fn call(
    registry: &pg_tool_runtime::ToolRegistry<CompanyPermissionContext, PermissionAccess>,
    access: &PermissionAccess,
    ctx: &mut CompanyPermissionContext,
    name: &str,
    arguments: Value,
) -> AgentResult<Value> {
    let token = pg_agent_core::CancellationToken::default();
    let call = pg_tool_runtime::ToolCall::new("s", "c", &token);
    let output = registry.execute(access, name, ctx, &call, &arguments)?;
    Ok(serde_json::from_str(&output).unwrap())
}

#[test]
fn send_queues_message_and_query_returns_thread() {
    let (_dir, registry, mut ctx, employee) = setup();
    let sent = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.send",
        json!({"to":"小蓝总","body":"最近有什么任务？"}),
    )
    .unwrap();
    assert_eq!(sent["status"], "queued");
    let thread_id = sent["thread_id"].as_i64().unwrap();
    let message_id = sent["message_id"].as_i64().unwrap();

    let queued = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.query",
        json!({"scope":"thread","thread_id":thread_id}),
    )
    .unwrap();
    assert_eq!(queued["count"], 1);
    assert_eq!(queued["messages"][0]["deliveries"][0]["status"], "queued");

    let db_path = ctx.workspace.database_path().unwrap();
    let mut bus = crate::company_workbench::message_bus::MessageBus::open(&db_path).unwrap();
    assert_eq!(bus.queued_deliveries(10).unwrap().len(), 1);
    bus.mark_processing(message_id, "GH-0001").unwrap();
    bus.complete_reply(message_id, "GH-0001", "目前没有新任务")
        .unwrap();

    let thread = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.query",
        json!({"scope":"thread","thread_id":thread_id}),
    )
    .unwrap();
    assert_eq!(thread["count"], 2);
    assert_eq!(thread["messages"][1]["body"], "目前没有新任务");
    let audit = ctx.permissions.audit(20).unwrap();
    assert!(audit.iter().any(|entry| entry.action == "message.send"));
}

#[test]
fn failed_delivery_can_be_requeued_by_sender() {
    let (dir, registry, mut ctx, employee) = setup();
    let sent = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.send",
        json!({"to":"GH-0001","body":"在吗"}),
    )
    .unwrap();
    let message_id = sent["message_id"].as_i64().unwrap();
    let db_path = dir.path().join("agent-company/agent_company.db");
    let bus = crate::company_workbench::message_bus::MessageBus::open(&db_path).unwrap();
    bus.mark_processing(message_id, "GH-0001").unwrap();
    bus.mark_failed(message_id, "GH-0001", "模型调用失败")
        .unwrap();
    let boss = PermissionAccess::for_employee(&ctx.permissions, "GH-0001").unwrap();
    ctx.actor = "GH-0001".into();
    assert!(
        call(
            registry.runtime(),
            &boss,
            &mut ctx,
            "company.message.retry",
            json!({"message_id":message_id}),
        )
        .is_err()
    );
    ctx.actor = "GH-0002".into();
    let retried = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.retry",
        json!({"message_id":message_id}),
    )
    .unwrap();
    assert_eq!(retried["status"], "queued");
    let queued = crate::company_workbench::message_bus::MessageBus::open(&db_path)
        .unwrap()
        .queued_deliveries(10)
        .unwrap();
    assert_eq!(queued.len(), 1);
}

#[test]
fn self_message_is_rejected() {
    let (_dir, registry, mut ctx, employee) = setup();
    let result = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.send",
        json!({"to":"GH-0002","body":"hi"}),
    );
    assert!(result.is_err());
}

#[test]
fn department_broadcast_targets_subtree_and_checks_scope() {
    let dir = tempfile::tempdir().unwrap();
    let _directory = EmployeeDirectory::open_at(dir.path()).unwrap();
    let company = DirectoryCompany::open_at(dir.path()).unwrap();
    for (name, manager) in [
        ("总智能体", None),
        ("研发总管", Some("GH-0001")),
        ("前端员工", Some("GH-0002")),
        ("市场员工", Some("GH-0001")),
    ] {
        company
            .add_trial(&StaffEdit {
                name: name.into(),
                direction: "员工".into(),
                acting: None,
                manager_id: manager.map(str::to_owned),
                role_ids: Vec::new(),
                skills: Vec::new(),
            })
            .unwrap();
    }
    let rd = company.add_department("研发", None).unwrap();
    company.add_department("前端", Some(rd)).unwrap();
    company.add_department("市场", None).unwrap();
    company.set_department("GH-0002", Some("研发")).unwrap();
    company.set_department("GH-0003", Some("前端")).unwrap();
    company.set_department("GH-0004", Some("市场")).unwrap();
    drop(company);

    let runtime = CompanyRuntime::open_at(dir.path(), "GH-0001").unwrap();
    let CompanyRuntime {
        profile: _,
        access: _,
        context,
        registry,
        level: _,
    } = runtime;
    let mut ctx = context;
    let boss = PermissionAccess::for_employee(&ctx.permissions, "GH-0001").unwrap();
    let broadcast = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.message.broadcast",
        json!({"department":"研发","body":"请同步本周进展"}),
    )
    .unwrap();
    assert_eq!(broadcast["status"], "queued");
    assert_eq!(broadcast["recipient_count"], 2);
    let thread_id = broadcast["thread_id"].as_i64().unwrap();
    let thread = call(
        registry.runtime(),
        &boss,
        &mut ctx,
        "company.message.query",
        json!({"scope":"thread","thread_id":thread_id}),
    )
    .unwrap();
    let deliveries = thread["messages"][0]["deliveries"].as_array().unwrap();
    let mut recipients: Vec<&str> = deliveries
        .iter()
        .map(|delivery| delivery["recipient"]["employee_id"].as_str().unwrap())
        .collect();
    recipients.sort();
    assert_eq!(recipients, vec!["GH-0002", "GH-0003"]);
    let audit = ctx.permissions.audit(20).unwrap();
    assert!(
        audit
            .iter()
            .any(|entry| entry.action == "message.broadcast")
    );

    ctx.permissions
        .set_employee_level("operator", "GH-0002", LEVEL_DEPARTMENT_HEAD)
        .unwrap();
    let head_runtime = CompanyRuntime::open_at(dir.path(), "GH-0002").unwrap();
    let head =
        PermissionAccess::for_employee(&head_runtime.context.permissions, "GH-0002").unwrap();
    let mut head_ctx = head_runtime.context;
    let own = call(
        registry.runtime(),
        &head,
        &mut head_ctx,
        "company.message.broadcast",
        json!({"body":"研发通知"}),
    )
    .unwrap();
    assert_eq!(own["recipient_count"], 1);
    assert!(
        call(
            registry.runtime(),
            &head,
            &mut head_ctx,
            "company.message.broadcast",
            json!({"department":"市场","body":"越权"}),
        )
        .is_err()
    );
}

#[test]
fn message_can_reference_task_id_and_query_resolves_task_summary() {
    let (_dir, registry, mut ctx, employee) = setup();
    let repository =
        crate::company_workbench::canvas_task_repository::CanvasTaskRepository::open_in_workspace(
            &ctx.workspace,
        )
        .unwrap();
    let mut ledger = crate::company_workbench::ledger::TaskLedger::new(repository);
    let task = ledger
        .create(
            crate::company_workbench::task::Task::new("日语学习任务", None, None, Vec::new())
                .unwrap(),
        )
        .unwrap();
    let task_id = task.id().to_string();
    let sent = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.send",
        json!({"to":"小蓝总","body":"请处理这个任务","task_id":task_id}),
    )
    .unwrap();
    assert_eq!(sent["task_id"], task_id);
    let thread_id = sent["thread_id"].as_i64().unwrap();
    let thread = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.query",
        json!({"scope":"thread","thread_id":thread_id}),
    )
    .unwrap();
    let message = &thread["messages"][0];
    assert_eq!(message["task_id"], task_id);
    assert_eq!(message["task"]["title"], "日语学习任务");
    assert_eq!(message["task"]["status"], "Proposed");
    let invalid = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.send",
        json!({"to":"小蓝总","body":"坏引用","task_id":"not-a-task-id"}),
    );
    assert!(invalid.is_err());
}
