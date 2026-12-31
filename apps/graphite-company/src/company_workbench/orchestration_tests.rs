//! Tests for the durable orchestration core and its company integrations.

use super::orchestration::{
    CURRENT_EVENT_VERSION, CommitBatch, CommitOutcome, CompanyEvent, DurableOrchestrator,
    EffectFailure, MAX_EFFECT_ATTEMPTS, MESSAGE_BOARD_PROJECTION, PendingEffect, PendingProjection,
    PendingReceipt, TASK_BOARD_PROJECTION, TaskBoardEntry, message_board_state, task_board_state,
};

fn sample_effect(id: &str, lane: &str, priority: u8) -> PendingEffect {
    PendingEffect::new(id, lane, "test.effect", serde_json::json!({ "id": id }))
        .with_priority(priority)
}

#[test]
fn commit_writes_events_projection_effects_and_receipt_together() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent_company.db");
    let mut orchestrator = DurableOrchestrator::open(&path).unwrap();
    let batch = CommitBatch::default()
        .event(CompanyEvent::new(
            "test.first",
            "entity-1",
            serde_json::json!({ "n": 1 }),
        ))
        .event(CompanyEvent::new(
            "test.second",
            "entity-1",
            serde_json::json!({ "n": 2 }),
        ))
        .effect(sample_effect("effect-1", "lane-1", 1))
        .projection(PendingProjection::new(
            "test_board",
            serde_json::json!({ "count": 2 }),
        ))
        .receipt(PendingReceipt::new(
            "cmd-1",
            "test.command",
            serde_json::json!({ "ok": true }),
        ));
    let outcome = orchestrator.commit(batch).unwrap();
    let CommitOutcome::Committed { seqs } = outcome else {
        panic!("expected first commit");
    };
    assert_eq!(seqs.len(), 2);

    let events = orchestrator.events_after(0, 10).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].event.kind, "test.first");
    assert_eq!(events[1].event.kind, "test.second");
    assert_eq!(
        events[0]
            .event
            .decode_payload::<serde_json::Value>()
            .unwrap()["n"],
        1
    );

    let entity_events = orchestrator.events_for_entity("entity-1", 10).unwrap();
    assert_eq!(entity_events.len(), 2);
    assert!(entity_events[0].seq < entity_events[1].seq);

    let projection = orchestrator.projection("test_board").unwrap().unwrap();
    assert_eq!(projection.last_seq, seqs[1]);
    assert_eq!(projection.state["count"], 2);
    assert_eq!(
        orchestrator.receipt("cmd-1").unwrap(),
        Some(serde_json::json!({ "ok": true }))
    );
    assert!(orchestrator.outbox_effect("effect-1").unwrap().is_some());

    drop(orchestrator);
    let reopened = DurableOrchestrator::open(&path).unwrap();
    let projection = reopened.projection("test_board").unwrap().unwrap();
    assert_eq!(projection.last_seq, seqs[1]);
    assert_eq!(projection.state["count"], 2);
    assert_eq!(reopened.events_after(0, 10).unwrap().len(), 2);
}

#[test]
fn duplicate_receipt_does_not_apply_batch_again() {
    let mut orchestrator = DurableOrchestrator::in_memory().unwrap();
    let batch = CommitBatch::default()
        .event(CompanyEvent::new("test.once", "e", serde_json::json!({})))
        .effect(sample_effect("effect-once", "lane", 1))
        .receipt(PendingReceipt::new(
            "same-key",
            "test.command",
            serde_json::json!({ "value": 42 }),
        ));
    assert!(matches!(
        orchestrator.commit(batch.clone()).unwrap(),
        CommitOutcome::Committed { .. }
    ));
    let duplicate = orchestrator.commit(batch).unwrap();
    assert_eq!(
        duplicate,
        CommitOutcome::AlreadyApplied {
            result: serde_json::json!({ "value": 42 })
        }
    );
    assert_eq!(orchestrator.event_count().unwrap(), 1);
    assert_eq!(orchestrator.pending_effect_count("test.effect").unwrap(), 1);
}

#[test]
fn events_and_projections_decode_old_versions_and_reject_newer() {
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct Payload {
        id: i64,
        #[serde(default)]
        note: String,
    }
    let old = CompanyEvent::new("test.event", "e", serde_json::json!({ "id": 7 }))
        .with_version(CURRENT_EVENT_VERSION.saturating_sub(1));
    assert_eq!(
        old.decode_payload::<Payload>().unwrap(),
        Payload {
            id: 7,
            note: String::new()
        }
    );
    let newer = CompanyEvent::new("test.event", "e", serde_json::json!({ "id": 7 }))
        .with_version(CURRENT_EVENT_VERSION + 1);
    let error = newer.decode_payload::<Payload>().unwrap_err();
    assert_eq!(error.code.as_str(), "PROJECT_VERSION_UNSUPPORTED");

    let projection = super::orchestration::PersistedProjection {
        name: "p".into(),
        schema_version: CURRENT_EVENT_VERSION + 1,
        last_seq: 1,
        state: serde_json::json!({ "any": true }),
        updated_at: 0,
    };
    assert_eq!(
        projection
            .decode::<serde_json::Value>()
            .unwrap_err()
            .code
            .as_str(),
        "PROJECT_VERSION_UNSUPPORTED"
    );
}

#[test]
fn outbox_claims_by_lane_priority_and_serializes_same_lane() {
    let mut orchestrator = DurableOrchestrator::in_memory().unwrap();
    let now = 1_000;
    orchestrator
        .commit(
            CommitBatch::default()
                .effect(sample_effect("e1", "lane-a", 2))
                .effect(sample_effect("e2", "lane-b", 1))
                .effect(sample_effect("e3", "lane-a", 1)),
        )
        .unwrap();
    let first = orchestrator
        .claim_next_effect("worker", 1, now, 60)
        .unwrap()
        .unwrap();
    assert_eq!(first.effect_id, "e2");
    assert_eq!(first.status, "in_flight");
    assert_eq!(first.attempts, 1);
    let second = orchestrator
        .claim_next_effect("worker", 1, now, 60)
        .unwrap()
        .unwrap();
    assert_eq!(second.effect_id, "e3");
    assert!(
        orchestrator
            .claim_next_effect("worker", 1, now, 60)
            .unwrap()
            .is_none()
    );
    orchestrator.complete_effect("e3").unwrap();
    let third = orchestrator
        .claim_next_effect("worker", 1, now, 60)
        .unwrap()
        .unwrap();
    assert_eq!(third.effect_id, "e1");
}

#[test]
fn outbox_release_rolls_back_attempt_and_fail_respects_attempt_limit() {
    let mut orchestrator = DurableOrchestrator::in_memory().unwrap();
    orchestrator
        .commit(CommitBatch::default().effect(sample_effect("e1", "lane", 1)))
        .unwrap();
    let claimed = orchestrator
        .claim_next_effect("worker", 1, 100, 60)
        .unwrap()
        .unwrap();
    assert_eq!(claimed.attempts, 1);
    orchestrator.release_effect("e1").unwrap();
    let effect = orchestrator.outbox_effect("e1").unwrap().unwrap();
    assert_eq!(effect.status, "pending");
    assert_eq!(effect.attempts, 0);

    for attempt in 1..=MAX_EFFECT_ATTEMPTS {
        orchestrator
            .claim_next_effect("worker", 1, 100 + i64::from(attempt), 60)
            .unwrap()
            .unwrap();
        let outcome = orchestrator.fail_effect("e1", "boom", true).unwrap();
        if attempt < MAX_EFFECT_ATTEMPTS {
            assert_eq!(outcome, EffectFailure::Requeued);
            assert_eq!(
                orchestrator.outbox_effect("e1").unwrap().unwrap().status,
                "pending"
            );
        } else {
            assert_eq!(outcome, EffectFailure::Failed);
            assert_eq!(
                orchestrator.outbox_effect("e1").unwrap().unwrap().status,
                "failed"
            );
        }
    }
    assert!(
        orchestrator
            .claim_next_effect("worker", 1, 1_000, 60)
            .unwrap()
            .is_none()
    );
}

#[test]
fn outbox_recovery_requeues_lost_owner_and_expired_lease() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent_company.db");
    let mut orchestrator = DurableOrchestrator::open(&path).unwrap();
    orchestrator
        .commit(
            CommitBatch::default()
                .effect(sample_effect("lost", "lane-a", 1))
                .effect(sample_effect("live", "lane-b", 1))
                .effect(sample_effect("expired", "lane-c", 1)),
        )
        .unwrap();
    assert!(
        orchestrator
            .claim_next_effect("old-worker", 111, 100, 60)
            .unwrap()
            .is_some()
    );
    assert!(
        orchestrator
            .claim_next_effect("live-worker", 222, 100, 600)
            .unwrap()
            .is_some()
    );
    assert!(
        orchestrator
            .claim_next_effect("old-worker", 111, 100, 60)
            .unwrap()
            .is_some()
    );
    // Simulate an expired lease held by the current process.
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE company_outbox SET owner_pid = 222, lease_until = 150 WHERE effect_id = 'expired'",
            [],
        )
        .unwrap();
    let requeued = orchestrator.recover_lost_effects(222, 200).unwrap();
    assert_eq!(requeued, 2);
    assert_eq!(
        orchestrator.outbox_effect("lost").unwrap().unwrap().status,
        "pending"
    );
    assert_eq!(
        orchestrator
            .outbox_effect("expired")
            .unwrap()
            .unwrap()
            .status,
        "pending"
    );
    assert_eq!(
        orchestrator.outbox_effect("live").unwrap().unwrap().status,
        "in_flight"
    );
}

#[test]
fn task_and_message_projection_shapes_count_statuses() {
    let tasks = vec![
        TaskBoardEntry {
            task_id: "t1".into(),
            title: "one".into(),
            status: "ready".into(),
            priority: "normal".into(),
            assignee_id: None,
            department_id: None,
            project_id: None,
            revision: 1,
        },
        TaskBoardEntry {
            task_id: "t2".into(),
            title: "two".into(),
            status: "ready".into(),
            priority: "high".into(),
            assignee_id: None,
            department_id: None,
            project_id: None,
            revision: 2,
        },
    ];
    let state = task_board_state(&tasks);
    assert_eq!(state["counts"]["ready"], 2);
    assert_eq!(state["counts"]["completed"], 0);
    assert_eq!(state["tasks"].as_array().unwrap().len(), 2);

    let mut bus = super::message_bus::MessageBus::in_memory().unwrap();
    bus.create_direct("GH-0001", "GH-0002", "hello", None)
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent_company.db");
    let orchestrator = DurableOrchestrator::open(&path).unwrap();
    let mut bus = super::message_bus::MessageBus::open(&path).unwrap();
    let sent = bus
        .create_direct("GH-0001", "GH-0002", "hello", None)
        .unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    let state = message_board_state(&connection).unwrap();
    assert_eq!(state["counts"]["queued"], 1);
    let events = orchestrator.events_for_entity("GH-0002", 10).unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.event.kind == "message.queued")
    );
    let projection = orchestrator
        .projection(MESSAGE_BOARD_PROJECTION)
        .unwrap()
        .unwrap();
    assert_eq!(projection.state["counts"]["queued"], 1);
    let effect = orchestrator
        .outbox_effect(&format!("message:{}:GH-0002", sent.message_id))
        .unwrap()
        .unwrap();
    assert_eq!(effect.status, "pending");
    assert_eq!(effect.lane, "GH-0002");
}

#[test]
fn message_transitions_update_events_projection_and_retry_outbox() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent_company.db");
    let mut bus = super::message_bus::MessageBus::open(&path).unwrap();
    let mut orchestrator = DurableOrchestrator::open(&path).unwrap();
    let sent = bus
        .create_direct("GH-0001", "GH-0002", "hello", None)
        .unwrap();
    let effect_id = format!("message:{}:GH-0002", sent.message_id);
    let claimed = orchestrator
        .claim_next_effect("worker", 1, 100, 60)
        .unwrap()
        .unwrap();
    assert_eq!(claimed.effect_id, effect_id);
    let (job, status) = bus
        .delivery_job(sent.message_id, "GH-0002")
        .unwrap()
        .unwrap();
    assert_eq!(status, "queued");
    assert_eq!(job.body, "hello");

    bus.mark_processing(sent.message_id, "GH-0002").unwrap();
    let (_, status) = bus
        .delivery_job(sent.message_id, "GH-0002")
        .unwrap()
        .unwrap();
    assert_eq!(status, "processing");
    assert_eq!(
        orchestrator
            .projection(MESSAGE_BOARD_PROJECTION)
            .unwrap()
            .unwrap()
            .state["counts"]["processing"],
        1
    );

    bus.complete_reply(sent.message_id, "GH-0002", "reply")
        .unwrap();
    orchestrator.complete_effect(&effect_id).unwrap();
    let projection = orchestrator
        .projection(MESSAGE_BOARD_PROJECTION)
        .unwrap()
        .unwrap();
    assert_eq!(projection.state["counts"]["replied"], 1);
    let events = orchestrator.events_for_entity("GH-0002", 10).unwrap();
    let kinds: Vec<&str> = events.iter().map(|e| e.event.kind.as_str()).collect();
    assert!(kinds.contains(&"message.processing"));
    assert!(kinds.contains(&"message.replied"));
    let replied = events
        .iter()
        .find(|e| e.event.kind == "message.replied")
        .unwrap();
    assert!(replied.event.payload["reply_id"].as_i64().is_some());

    let failed = bus
        .create_direct("GH-0001", "GH-0003", "will fail", None)
        .unwrap();
    let failed_effect = format!("message:{}:GH-0003", failed.message_id);
    bus.mark_failed(failed.message_id, "GH-0003", "boom")
        .unwrap();
    assert_eq!(
        orchestrator
            .outbox_effect(&failed_effect)
            .unwrap()
            .unwrap()
            .status,
        "pending"
    );
    bus.reset_for_retry(failed.message_id, "GH-0003").unwrap();
    let (_, status) = bus
        .delivery_job(failed.message_id, "GH-0003")
        .unwrap()
        .unwrap();
    assert_eq!(status, "queued");
    let retry_event = orchestrator
        .events_for_entity("GH-0003", 10)
        .unwrap()
        .into_iter()
        .rfind(|event| event.event.kind == "message.queued")
        .unwrap();
    assert_eq!(retry_event.event.payload["retry"], true);
    assert_eq!(
        orchestrator
            .outbox_effect(&failed_effect)
            .unwrap()
            .unwrap()
            .status,
        "pending"
    );
}

#[test]
fn task_transitions_record_events_and_board_projection() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("agent-company")).unwrap();
    let workspace = super::workspace_store::CompanyWorkspace::new(dir.path());
    let repository =
        super::canvas_task_repository::CanvasTaskRepository::open_in_workspace(&workspace).unwrap();
    let mut ledger = super::ledger::TaskLedger::new(repository);
    let task = ledger
        .create(
            super::task::Task::new("记录任务", None, None, Vec::new())
                .unwrap()
                .with_project(Some("PRJ-0001".into())),
        )
        .unwrap();
    ledger.mark_ready(task.id()).unwrap();
    let db = dir.path().join("agent-company/agent_company.db");
    let orchestrator = DurableOrchestrator::open(&db).unwrap();
    let events = orchestrator
        .events_for_entity(&task.id().to_string(), 10)
        .unwrap();
    let transition = events
        .iter()
        .find(|event| event.event.kind == "task.transition")
        .expect("task transition event");
    assert_eq!(transition.event.payload["from"], "proposed");
    assert_eq!(transition.event.payload["to"], "ready");
    let projection = orchestrator
        .projection(TASK_BOARD_PROJECTION)
        .unwrap()
        .unwrap();
    assert_eq!(projection.state["counts"]["ready"], 1);
    assert_eq!(projection.state["tasks"].as_array().unwrap().len(), 1);
}

#[test]
fn audit_records_event_in_the_same_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent_company.db");
    let mut permissions = super::permissions::CompanyPermissions::open(&path).unwrap();
    permissions
        .record_audit(
            "GH-0000",
            "GH-0001",
            "task.assign",
            Some("company.task.assign"),
            Some("detail"),
        )
        .unwrap();
    let orchestrator = DurableOrchestrator::open(&path).unwrap();
    let events = orchestrator.events_for_entity("GH-0001", 10).unwrap();
    let audit = events
        .iter()
        .find(|event| event.event.kind == "audit.recorded")
        .expect("audit event");
    assert_eq!(audit.event.payload["actor"], "GH-0000");
    assert_eq!(audit.event.payload["action"], "task.assign");
    assert_eq!(audit.event.payload["detail"], "detail");
}
