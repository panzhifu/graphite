//! Additional orchestration tests for retention, heartbeat, migration and reconciliation.

use super::orchestration::{
    CommitBatch, CommitOutcome, CompanyEvent, DurableOrchestrator, PendingEffect,
    PendingProjection, TASK_BOARD_PROJECTION, TaskBoardEntry, task_board_state,
};

fn sample_effect(id: &str, lane: &str, priority: u8) -> PendingEffect {
    PendingEffect::new(id, lane, "test.effect", serde_json::json!({ "id": id }))
        .with_priority(priority)
}

#[test]
fn prune_events_requires_projection_and_keeps_other_state() {
    let mut orchestrator = DurableOrchestrator::in_memory().unwrap();
    orchestrator
        .commit(
            CommitBatch::default()
                .event(CompanyEvent::new(
                    "test.a",
                    "entity-a",
                    serde_json::json!({}),
                ))
                .event(CompanyEvent::new(
                    "test.b",
                    "entity-a",
                    serde_json::json!({}),
                ))
                .projection(PendingProjection::new(
                    "test_board",
                    serde_json::json!({ "count": 2 }),
                ))
                .effect(sample_effect("effect-a", "lane-a", 1)),
        )
        .unwrap();
    orchestrator
        .commit(CommitBatch::default().event(CompanyEvent::new(
            "test.c",
            "entity-b",
            serde_json::json!({}),
        )))
        .unwrap();
    let without_projection = DurableOrchestrator::in_memory().unwrap();
    let mut missing = without_projection;
    missing
        .commit(CommitBatch::default().event(CompanyEvent::new(
            "test.x",
            "entity-x",
            serde_json::json!({}),
        )))
        .unwrap();
    assert!(missing.prune_events_before(100).is_err());

    let outcome = orchestrator.prune_events_before(2).unwrap();
    assert_eq!(outcome.deleted, 1);
    assert_eq!(outcome.pruned_through_seq, 1);
    assert_eq!(orchestrator.pruned_through_seq().unwrap(), 1);
    let remaining: Vec<i64> = orchestrator
        .events_after(0, 10)
        .unwrap()
        .into_iter()
        .map(|event| event.seq)
        .collect();
    assert_eq!(remaining, vec![2, 3]);
    assert!(
        orchestrator
            .events_for_entity("entity-a", 10)
            .unwrap()
            .len()
            == 1
    );
    assert!(orchestrator.projection("test_board").unwrap().is_some());
    assert!(orchestrator.outbox_effect("effect-a").unwrap().is_some());

    let outcome = orchestrator.prune_events_before(3).unwrap();
    assert_eq!(outcome.deleted, 1);
    assert_eq!(outcome.pruned_through_seq, 2);
    assert_eq!(
        orchestrator
            .events_after(0, 10)
            .unwrap()
            .into_iter()
            .map(|event| event.seq)
            .collect::<Vec<_>>(),
        vec![3]
    );
    // Projection covers only seq 2, so seq 3 cannot be pruned yet.
    let outcome = orchestrator.prune_events_before(10).unwrap();
    assert_eq!(outcome.deleted, 0);
    assert_eq!(outcome.pruned_through_seq, 2);
}

#[test]
fn heartbeat_effect_renews_lease_and_checks_owner() {
    let mut orchestrator = DurableOrchestrator::in_memory().unwrap();
    orchestrator
        .commit(
            CommitBatch::default()
                .effect(sample_effect("heartbeat", "lane-a", 1))
                .effect(sample_effect("expired", "lane-b", 1)),
        )
        .unwrap();
    let first = orchestrator
        .claim_next_effect("worker", 7, 100, 60)
        .unwrap()
        .unwrap();
    assert_eq!(first.effect_id, "heartbeat");
    let second = orchestrator
        .claim_next_effect("worker", 7, 100, 60)
        .unwrap()
        .unwrap();
    assert_eq!(second.effect_id, "expired");

    assert!(
        !orchestrator
            .heartbeat_effect("heartbeat", "other", 7, 150, 60)
            .unwrap()
    );
    assert!(
        !orchestrator
            .heartbeat_effect("heartbeat", "worker", 8, 150, 60)
            .unwrap()
    );
    assert!(
        orchestrator
            .heartbeat_effect("heartbeat", "worker", 7, 150, 60)
            .unwrap()
    );
    let renewed = orchestrator.outbox_effect("heartbeat").unwrap().unwrap();
    assert_eq!(renewed.lease_until, Some(210));
    let requeued = orchestrator.recover_lost_effects(7, 170).unwrap();
    assert_eq!(requeued, 1);
    assert_eq!(
        orchestrator
            .outbox_effect("heartbeat")
            .unwrap()
            .unwrap()
            .status,
        "in_flight"
    );
    assert_eq!(
        orchestrator
            .outbox_effect("expired")
            .unwrap()
            .unwrap()
            .status,
        "pending"
    );
    assert!(
        orchestrator
            .heartbeat_effect("heartbeat", "worker", 7, 200, 60)
            .unwrap()
    );
}

#[test]
fn projection_migration_updates_version_and_preserves_seq() {
    let mut orchestrator = DurableOrchestrator::in_memory().unwrap();
    let legacy = PendingProjection {
        name: "legacy".into(),
        schema_version: 0,
        state: serde_json::json!({ "old": 1 }),
    };
    let CommitOutcome::Committed { seqs } = orchestrator
        .commit(
            CommitBatch::default()
                .event(CompanyEvent::new("test.event", "e", serde_json::json!({})))
                .projection(legacy),
        )
        .unwrap()
    else {
        panic!("expected commit");
    };
    let before = orchestrator.projection("legacy").unwrap().unwrap();
    assert_eq!(before.schema_version, 0);
    assert_eq!(before.last_seq, seqs[0]);

    let migrated = orchestrator
        .migrate_projection("legacy", 1, |state| {
            Ok(serde_json::json!({
                "new": state.get("old").cloned().unwrap_or(serde_json::Value::Null),
                "migrated": true,
            }))
        })
        .unwrap();
    assert!(migrated);
    let after = orchestrator.projection("legacy").unwrap().unwrap();
    assert_eq!(after.schema_version, 1);
    assert_eq!(after.last_seq, seqs[0]);
    assert_eq!(after.state["new"], 1);
    assert_eq!(after.state["migrated"], true);
    assert!(
        !orchestrator
            .migrate_projection("legacy", 1, |_| Ok(serde_json::json!({})))
            .unwrap()
    );
    assert!(orchestrator.migrate_projection("legacy", 0, Ok).is_err());
    assert!(orchestrator.migrate_projection("legacy", 99, Ok).is_err());
    assert!(orchestrator.migrate_projection("missing", 1, Ok).is_err());
}

#[test]
fn prune_events_to_keep_respects_count_and_projection_checkpoint() {
    let mut orchestrator = DurableOrchestrator::in_memory().unwrap();
    let mut batch = CommitBatch::default();
    for index in 0..5 {
        batch = batch.event(CompanyEvent::new(
            "test.event",
            "entity",
            serde_json::json!({ "index": index }),
        ));
    }
    batch = batch.projection(PendingProjection::new(
        "test_board",
        serde_json::json!({ "count": 5 }),
    ));
    orchestrator.commit(batch).unwrap();

    let outcome = orchestrator.prune_events_to_keep(2).unwrap();
    assert_eq!(outcome.deleted, 3);
    assert_eq!(outcome.pruned_through_seq, 3);
    let remaining: Vec<i64> = orchestrator
        .events_after(0, 10)
        .unwrap()
        .into_iter()
        .map(|event| event.seq)
        .collect();
    assert_eq!(remaining, vec![4, 5]);
    assert_eq!(orchestrator.prune_events_to_keep(10).unwrap().deleted, 0);
    assert!(orchestrator.projection("test_board").unwrap().is_some());

    // A lagging projection checkpoint limits pruning: only events covered by
    // every projection (last_seq) are removed even with keep_last = 0.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent_company.db");
    let mut limited = DurableOrchestrator::open(&path).unwrap();
    let mut batch = CommitBatch::default();
    for index in 0..3 {
        batch = batch.event(CompanyEvent::new(
            "test.event",
            "entity",
            serde_json::json!({ "index": index }),
        ));
    }
    batch = batch
        .projection(PendingProjection::new(
            "covered",
            serde_json::json!({ "count": 1 }),
        ))
        .event(CompanyEvent::new(
            "test.extra",
            "entity",
            serde_json::json!({}),
        ))
        .event(CompanyEvent::new(
            "test.extra",
            "entity",
            serde_json::json!({}),
        ));
    limited.commit(batch).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE company_projections SET last_seq = 2 WHERE name = 'covered'",
            [],
        )
        .unwrap();
    let outcome = limited.prune_events_to_keep(0).unwrap();
    assert_eq!(outcome.deleted, 2);
    assert_eq!(outcome.pruned_through_seq, 2);
    let remaining: Vec<i64> = limited
        .events_after(0, 10)
        .unwrap()
        .into_iter()
        .map(|event| event.seq)
        .collect();
    assert_eq!(remaining, vec![3, 4, 5]);
}

#[test]
fn task_reconcile_repairs_missing_and_stale_projection_entries() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("agent-company")).unwrap();
    let workspace = super::workspace_store::CompanyWorkspace::new(dir.path());
    let repository =
        super::canvas_task_repository::CanvasTaskRepository::open_in_workspace(&workspace).unwrap();
    let mut ledger = super::ledger::TaskLedger::new(repository);
    let task = ledger
        .create(
            super::task::Task::new("对账任务", None, None, Vec::new())
                .unwrap()
                .with_project(Some("PRJ-0001".into())),
        )
        .unwrap();
    let repaired = ledger.reconcile_projection().unwrap();
    assert_eq!(repaired, 1);
    assert_eq!(ledger.reconcile_projection().unwrap(), 0);

    let db = dir.path().join("agent-company/agent_company.db");
    let mut orchestrator = DurableOrchestrator::open(&db).unwrap();
    let projection = orchestrator
        .projection(TASK_BOARD_PROJECTION)
        .unwrap()
        .unwrap();
    let mut tasks: Vec<TaskBoardEntry> =
        serde_json::from_value(projection.state["tasks"].clone()).unwrap();
    assert_eq!(tasks.len(), 1);
    let mut stale = tasks.pop().unwrap();
    stale.status = "ready".into();
    stale.revision = 99;
    let ghost = TaskBoardEntry {
        task_id: "ghost-task".into(),
        title: "ghost".into(),
        status: "completed".into(),
        priority: "normal".into(),
        assignee_id: None,
        department_id: None,
        project_id: None,
        revision: 3,
    };
    orchestrator
        .commit(CommitBatch::default().projection(PendingProjection::new(
            TASK_BOARD_PROJECTION,
            task_board_state(&[stale, ghost]),
        )))
        .unwrap();
    let repaired = ledger.reconcile_projection().unwrap();
    assert_eq!(repaired, 2);
    assert_eq!(ledger.reconcile_projection().unwrap(), 0);
    let events = orchestrator
        .events_for_entity(&task.id().to_string(), 10)
        .unwrap();
    let reconciled = events
        .iter()
        .find(|event| event.event.payload["reconciled"] == true)
        .expect("reconciled transition event");
    assert_eq!(reconciled.event.payload["to"], "proposed");
    let removed: Vec<_> = orchestrator
        .events_for_entity("ghost-task", 10)
        .unwrap()
        .into_iter()
        .filter(|event| event.event.kind == "task.removed")
        .collect();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].event.payload["reconciled"], true);
}
