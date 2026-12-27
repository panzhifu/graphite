use super::*;
use crate::company_workbench::company_tools::CompanyRuntime;
use crate::company_workbench::message_bus::PeerDelivery;
use crate::company_workbench::permission_policy::PermissionAccess;
use pg_employee::directory::EmployeeDirectory;
use pg_employee::directory::compat::{DirectoryCompany, StaffEdit};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

struct MockDelivery {
    replies: Mutex<VecDeque<Result<String, String>>>,
    seen: Mutex<Vec<PeerTurnRequest>>,
}

impl PeerDelivery for MockDelivery {
    fn deliver(&self, request: PeerTurnRequest) -> Result<String, String> {
        self.seen.lock().unwrap().push(request);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok("已收到".into()))
    }
}

fn setup(
    delivery: Arc<MockDelivery>,
) -> (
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
    let runtime =
        CompanyRuntime::open_at_with_delivery(dir.path(), "GH-0002", Some(delivery)).unwrap();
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
fn send_delivers_synchronously_and_query_returns_thread() {
    let delivery = Arc::new(MockDelivery {
        replies: Mutex::new(VecDeque::from([Ok("目前没有新任务".into())])),
        seen: Mutex::new(Vec::new()),
    });
    let (_dir, registry, mut ctx, employee) = setup(delivery.clone());
    let sent = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.send",
        json!({"to":"小蓝总","body":"最近有什么任务？"}),
    )
    .unwrap();
    assert_eq!(sent["status"], "replied");
    assert_eq!(sent["reply"]["body"], "目前没有新任务");
    let thread_id = sent["thread_id"].as_i64().unwrap();
    let seen = delivery.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].recipient_employee_id, "GH-0001");
    assert_eq!(seen[0].sender_name, "林知夏");
    drop(seen);

    let thread = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.query",
        json!({"scope":"thread","thread_id":thread_id}),
    )
    .unwrap();
    assert_eq!(thread["count"], 2);
    let audit = ctx.permissions.audit(20).unwrap();
    assert!(audit.iter().any(|entry| entry.action == "message.send"));
    assert!(audit.iter().any(|entry| entry.action == "message.reply"));
}

#[test]
fn failed_delivery_is_persisted_and_sender_can_retry() {
    let delivery = Arc::new(MockDelivery {
        replies: Mutex::new(VecDeque::from([
            Err("接收方正在处理其他回合，请稍后重试".into()),
            Ok("处理完了".into()),
        ])),
        seen: Mutex::new(Vec::new()),
    });
    let (_dir, registry, mut ctx, employee) = setup(delivery);
    let failed = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.send",
        json!({"to":"GH-0001","body":"在吗"}),
    )
    .unwrap();
    assert_eq!(failed["status"], "failed");
    assert!(failed["error"].as_str().unwrap().contains("稍后重试"));
    let message_id = failed["message_id"].as_i64().unwrap();
    let retried = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.retry",
        json!({"message_id":message_id}),
    )
    .unwrap();
    assert_eq!(retried["status"], "replied");
    assert_eq!(retried["reply"]["body"], "处理完了");
    let inbox = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.query",
        json!({"scope":"inbox","status":"delivered"}),
    )
    .unwrap();
    assert_eq!(inbox["count"], 1);
}

#[test]
fn self_message_is_rejected() {
    let delivery = Arc::new(MockDelivery {
        replies: Mutex::new(VecDeque::new()),
        seen: Mutex::new(Vec::new()),
    });
    let (_dir, registry, mut ctx, employee) = setup(delivery);
    let result = call(
        registry.runtime(),
        &employee,
        &mut ctx,
        "company.message.send",
        json!({"to":"GH-0002","body":"hi"}),
    );
    assert!(result.is_err());
}
