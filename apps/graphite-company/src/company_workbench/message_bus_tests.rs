use super::auto_turns::{
    AUTO_TURN_RESET_SECS, MAX_CONSECUTIVE_AUTO_TOKENS, MAX_CONSECUTIVE_AUTO_TURNS,
    MAX_CONSECUTIVE_AUTO_WALL_MS,
};
use super::*;
use crate::company_workbench::permissions::LEVEL_EMPLOYEE;

fn org() -> OrganizationPolicy {
    use super::super::permission_policy::{OrgDepartment, OrgMember};
    OrganizationPolicy::new()
        .with_departments([
            OrgDepartment {
                id: 1,
                parent_id: None,
            },
            OrgDepartment {
                id: 2,
                parent_id: None,
            },
        ])
        .with_members([
            OrgMember {
                id: "GH-0001".into(),
                manager_id: None,
                department_id: None,
            },
            OrgMember {
                id: "GH-0002".into(),
                manager_id: Some("GH-0001".into()),
                department_id: Some(1),
            },
            OrgMember {
                id: "GH-0003".into(),
                manager_id: Some("GH-0002".into()),
                department_id: Some(1),
            },
            OrgMember {
                id: "GH-0004".into(),
                manager_id: None,
                department_id: Some(2),
            },
        ])
        .with_supervisors([(1, "GH-0002".to_owned())])
}

#[test]
fn stores_messages_deliveries_and_thread_replies() {
    let mut bus = MessageBus::in_memory().unwrap();
    let created = bus
        .create_direct("GH-0003", "GH-0001", "最近有什么任务？", None)
        .unwrap();
    assert_eq!(created.thread_id, created.message_id);
    bus.mark_processing(created.message_id, "GH-0001").unwrap();
    let reply_id = bus
        .complete_reply(created.message_id, "GH-0001", "目前没有新任务")
        .unwrap();

    let inbox = bus.query("GH-0002", "inbox", None, None, 10).unwrap();
    assert!(inbox.is_empty());
    let thread = bus
        .query("GH-0003", "thread", Some(created.thread_id), None, 10)
        .unwrap();
    assert_eq!(thread.len(), 2);
    assert_eq!(thread[0].body, "最近有什么任务？");
    assert_eq!(thread[0].deliveries[0].status, "replied");
    assert_eq!(thread[1].message_id, reply_id);
    assert_eq!(thread[1].reply_to_id, Some(created.message_id));
    assert_eq!(thread[1].sender_employee_id, "GH-0001");
    assert_eq!(thread[1].reply_to_sender_id.as_deref(), Some("GH-0003"));
    let boss_inbox = bus.query("GH-0001", "inbox", None, None, 10).unwrap();
    assert_eq!(boss_inbox.len(), 1);
    let boss_sent = bus.query("GH-0001", "sent", None, None, 10).unwrap();
    assert_eq!(boss_sent.len(), 1);
}

#[test]
fn failed_delivery_retry_resets_only_the_sender_delivery() {
    let mut bus = MessageBus::in_memory().unwrap();
    let created = bus
        .create_direct("GH-0003", "GH-0001", "你好", None)
        .unwrap();
    bus.mark_processing(created.message_id, "GH-0001").unwrap();
    bus.mark_failed(created.message_id, "GH-0001", "接收方正在处理其他回合")
        .unwrap();
    assert!(bus.retry_candidate(created.message_id, "GH-0002").is_err());
    let retry = bus.retry_candidate(created.message_id, "GH-0003").unwrap();
    assert_eq!(retry.recipient_employee_id, "GH-0001");
    bus.reset_for_retry(retry.message_id, &retry.recipient_employee_id)
        .unwrap();
    let failed = bus
        .query("GH-0001", "inbox", None, Some("failed"), 10)
        .unwrap();
    assert!(failed.is_empty());
    let queued = bus
        .query("GH-0001", "inbox", None, Some("queued"), 10)
        .unwrap();
    assert_eq!(queued.len(), 1);
}

#[test]
fn policy_a_enforces_org_relationships_and_cross_department_grant() {
    let org = org();
    let mut permissions = CompanyPermissions::in_memory().unwrap();
    permissions
        .set_employee_level("operator", "GH-0001", LEVEL_BOSS)
        .unwrap();
    permissions
        .set_employee_level("operator", "GH-0002", LEVEL_DEPARTMENT_HEAD)
        .unwrap();
    permissions
        .set_employee_level("operator", "GH-0003", LEVEL_EMPLOYEE)
        .unwrap();
    permissions
        .set_employee_level("operator", "GH-0004", LEVEL_EMPLOYEE)
        .unwrap();
    assert!(authorize_direct_message(&permissions, &org, "GH-0001", "GH-0004").is_ok());
    assert!(authorize_direct_message(&permissions, &org, "GH-0004", "GH-0001").is_ok());
    assert!(authorize_direct_message(&permissions, &org, "GH-0003", "GH-0002").is_ok());
    assert!(authorize_direct_message(&permissions, &org, "GH-0002", "GH-0003").is_ok());
    assert!(authorize_direct_message(&permissions, &org, "GH-0003", "GH-0004").is_err());
    permissions
        .set_override(
            "operator",
            "GH-0003",
            capabilities::MESSAGE_CROSS_DEPARTMENT,
            super::super::permissions::OverrideEffect::Grant,
        )
        .unwrap();
    assert!(authorize_direct_message(&permissions, &org, "GH-0003", "GH-0004").is_ok());
}

#[test]
fn queued_deliveries_are_listed_fifo() {
    let mut bus = MessageBus::in_memory().unwrap();
    let first = bus
        .create_direct("GH-0003", "GH-0001", "one", None)
        .unwrap();
    let second = bus
        .create_direct("GH-0003", "GH-0001", "two", None)
        .unwrap();
    let jobs = bus.queued_deliveries(10).unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].message_id, first.message_id);
    assert_eq!(jobs[1].message_id, second.message_id);
}

#[test]
fn auto_turn_counter_enforces_limit_and_resets() {
    let mut bus = MessageBus::in_memory().unwrap();
    for expected in 1..=MAX_CONSECUTIVE_AUTO_TURNS {
        assert_eq!(bus.try_begin_auto_turn("GH-0002").unwrap(), expected);
    }
    let error = bus.try_begin_auto_turn("GH-0002").unwrap_err();
    assert!(error.to_string().contains("连续自动回合超过上限"));
    bus.reset_auto_turns("GH-0002").unwrap();
    assert_eq!(bus.auto_turn_count("GH-0002").unwrap(), 0);
    assert_eq!(bus.try_begin_auto_turn("GH-0002").unwrap(), 1);

    bus.connection
        .execute(
            "UPDATE company_employee_auto_turns SET updated_at = ?1 WHERE employee_id = ?2",
            rusqlite::params![
                crate::company_workbench::message_bus::now() - AUTO_TURN_RESET_SECS - 1,
                "GH-0002"
            ],
        )
        .unwrap();
    assert_eq!(bus.try_begin_auto_turn("GH-0002").unwrap(), 1);
}

#[test]
fn auto_turn_chain_enforces_cumulative_token_and_wall_budget() {
    let mut bus = MessageBus::in_memory().unwrap();
    assert_eq!(bus.try_begin_auto_turn("GH-0002").unwrap(), 1);
    bus.charge_auto_turn_usage("GH-0002", MAX_CONSECUTIVE_AUTO_TOKENS, 100)
        .unwrap();
    let error = bus.try_begin_auto_turn("GH-0002").unwrap_err();
    assert!(error.to_string().contains("累计 token 超过上限"));
    bus.reset_auto_turns("GH-0002").unwrap();

    assert_eq!(bus.try_begin_auto_turn("GH-0002").unwrap(), 1);
    bus.charge_auto_turn_usage("GH-0002", 10, MAX_CONSECUTIVE_AUTO_WALL_MS)
        .unwrap();
    let error = bus.try_begin_auto_turn("GH-0002").unwrap_err();
    assert!(error.to_string().contains("累计执行时间超过上限"));
    bus.connection
        .execute(
            "UPDATE company_employee_auto_turns SET updated_at = ?1 WHERE employee_id = ?2",
            rusqlite::params![
                crate::company_workbench::message_bus::now() - AUTO_TURN_RESET_SECS - 1,
                "GH-0002"
            ],
        )
        .unwrap();
    assert_eq!(bus.try_begin_auto_turn("GH-0002").unwrap(), 1);
    assert_eq!(bus.auto_turn_usage("GH-0002").unwrap(), (1, 0, 0));
}

#[test]
fn unread_counts_track_delivered_and_reply_messages_until_read() {
    let mut bus = MessageBus::in_memory().unwrap();
    let created = bus
        .create_direct("GH-0003", "GH-0001", "最近有什么任务？", None)
        .unwrap();
    assert!(bus.unread_counts().unwrap().is_empty());
    bus.mark_processing(created.message_id, "GH-0001").unwrap();
    assert_eq!(bus.unread_counts().unwrap().get("GH-0001"), Some(&1));
    assert_eq!(bus.mark_read("GH-0001").unwrap(), 1);
    assert_eq!(bus.unread_counts().unwrap().get("GH-0001"), None);
    bus.complete_reply(created.message_id, "GH-0001", "目前没有新任务")
        .unwrap();
    assert_eq!(bus.unread_counts().unwrap().get("GH-0003"), Some(&1));
    bus.mark_read("GH-0003").unwrap();
    assert!(bus.unread_counts().unwrap().is_empty());
}

#[test]
fn queued_deliveries_prioritize_direct_over_broadcast_then_fifo() {
    let mut bus = MessageBus::in_memory().unwrap();
    let broadcast = bus
        .create_many(
            "GH-0002",
            &["GH-0001".to_owned(), "GH-0003".to_owned()],
            "广播",
            None,
            2,
        )
        .unwrap();
    let direct = bus
        .create_direct("GH-0003", "GH-0001", "直接消息", None)
        .unwrap();
    let jobs = bus.queued_deliveries(10).unwrap();
    assert_eq!(jobs.len(), 3);
    assert_eq!(jobs[0].message_id, direct.message_id);
    assert_eq!(jobs[0].priority, 1);
    assert_eq!(jobs[1].message_id, broadcast.0);
    assert_eq!(jobs[1].priority, 2);
    assert_eq!(jobs[2].message_id, broadcast.0);
}

#[test]
fn cancelled_delivery_is_retryable_and_not_unread() {
    let mut bus = MessageBus::in_memory().unwrap();
    let created = bus
        .create_direct("GH-0003", "GH-0001", "你好", None)
        .unwrap();
    bus.mark_processing(created.message_id, "GH-0001").unwrap();
    assert_eq!(bus.unread_counts().unwrap().get("GH-0001"), Some(&1));
    bus.mark_cancelled(created.message_id, "GH-0001").unwrap();
    assert!(!bus.unread_counts().unwrap().contains_key("GH-0001"));
    let cancelled = bus
        .query("GH-0001", "inbox", None, Some("cancelled"), 10)
        .unwrap();
    assert_eq!(cancelled.len(), 1);
    let retry = bus.retry_candidate(created.message_id, "GH-0003").unwrap();
    assert_eq!(retry.recipient_employee_id, "GH-0001");
    bus.reset_for_retry(retry.message_id, &retry.recipient_employee_id)
        .unwrap();
    let queued = bus
        .query("GH-0001", "inbox", None, Some("queued"), 10)
        .unwrap();
    assert_eq!(queued.len(), 1);
}

#[test]
fn latest_message_id_tracks_created_messages() {
    let mut bus = MessageBus::in_memory().unwrap();
    assert_eq!(bus.latest_message_id().unwrap(), 0);
    let first = bus
        .create_direct("GH-0003", "GH-0001", "one", None)
        .unwrap();
    assert_eq!(bus.latest_message_id().unwrap(), first.message_id);
    let second = bus
        .create_direct("GH-0003", "GH-0001", "two", None)
        .unwrap();
    assert_eq!(bus.latest_message_id().unwrap(), second.message_id);
}

#[test]
fn task_reference_is_persisted_and_returned_in_queries() {
    let mut bus = MessageBus::in_memory().unwrap();
    let created = bus
        .create_direct("GH-0003", "GH-0001", "请处理任务", Some("task-ref-1"))
        .unwrap();
    assert_eq!(created.task_id.as_deref(), Some("task-ref-1"));
    let inbox = bus.query("GH-0001", "inbox", None, None, 10).unwrap();
    assert_eq!(inbox[0].task_id.as_deref(), Some("task-ref-1"));
    let jobs = bus.queued_deliveries(10).unwrap();
    assert_eq!(jobs[0].task_id.as_deref(), Some("task-ref-1"));
    let retry = bus.retry_candidate(created.message_id, "GH-0003");
    assert!(retry.is_err());
}
