#![cfg(feature = "runtime")]
use pg_tool_api::*;
use serde_json::{Value, json};
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

fn who() -> Principal {
    Principal::Agent("worker".into())
}
fn spec(name: &str, risk: ToolRisk) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: name.into(),
        parameters: json!({}),
        risk,
    }
}
fn meta(kind: OperationKind) -> ToolMetadata {
    ToolMetadata { version: 1, kind }
}
fn make_tools() -> ToolRuntime<usize> {
    let mut tools = ToolRuntime::new().with_authorizer(|_, _, _| true);
    for (name, risk, kind) in [
        ("set", ToolRisk::Write, OperationKind::Reversible),
        ("erase", ToolRisk::Write, OperationKind::Irreversible),
        ("read", ToolRisk::ReadOnly, OperationKind::Query),
        ("fetch", ToolRisk::Network, OperationKind::Query),
    ] {
        assert!(tools.register_operation(spec(name, risk), meta(kind), 7));
    }
    tools
}
fn request(args: &Value) -> OperationRequest<'_> {
    OperationRequest {
        id: "job-1",
        name: "set",
        version: 1,
        target: "project/item",
        expected_version: Some(7),
        arguments: args,
        reversible_batch: false,
    }
}
fn approve(
    phase: OperationPhase,
    _: &Principal,
    _: &OperationRequest<'_>,
    _: ToolMetadata,
) -> Result<Decision, OperationError> {
    Ok(if phase == OperationPhase::Confirm {
        Decision::Confirmed
    } else {
        Decision::Allow
    })
}
const RECEIPT: Option<Receipt> = Some(Receipt {
    version: 8,
    change_id: 42,
});
fn write(binding: &usize, _: &OperationRequest<'_>) -> OperationOutcome {
    assert_eq!(*binding, 7);
    OperationOutcome::Committed(RECEIPT)
}
fn forbidden(_: &usize, _: &OperationRequest<'_>) -> OperationOutcome {
    panic!("unexpected execution")
}

#[test]
fn versioned_registration_preserves_the_original_and_disallows_legacy_bypass() {
    let mut tools = make_tools();
    assert!(!tools.register(spec("set", ToolRisk::ReadOnly), 8));
    assert!(!tools.register_operation(
        spec("set", ToolRisk::Write),
        ToolMetadata {
            version: 2,
            kind: OperationKind::Irreversible
        },
        9
    ));
    assert!(!tools.register_operation(
        spec("bad", ToolRisk::ReadOnly),
        meta(OperationKind::Irreversible),
        10
    ));
    assert!(!tools.register_operation(
        spec("bad", ToolRisk::Write),
        meta(OperationKind::Query),
        10
    ));
    assert!(!tools.register_operation(
        spec("bad", ToolRisk::ReadOnly),
        ToolMetadata {
            version: 0,
            kind: OperationKind::Query
        },
        10
    ));
    assert_eq!(tools.metadata("set"), Some(meta(OperationKind::Reversible)));
    assert_eq!(tools.discover(&who()).len(), 4);
    assert_eq!(
        tools.invoke(&who(), "set", &json!({}), |_, _| panic!()),
        Err::<(), _>(AccessDenied)
    );
    assert!(tools.register(spec("legacy", ToolRisk::ReadOnly), 8));
    assert_eq!(tools.invoke(&who(), "legacy", &json!({}), |v, _| *v), Ok(8));
    let req = request(&Value::Null);
    assert_eq!(
        tools.invoke_operation(
            &who(),
            &OperationRequest {
                name: "legacy",
                ..req
            },
            approve,
            forbidden
        ),
        Err(OperationError::Denied)
    );
    assert_eq!(
        tools.invoke_operation(&who(), &req, approve, write),
        Ok(OperationStatus::Committed(RECEIPT))
    );
}

#[test]
fn confirmation_is_explicit_and_irreversible_operations_cannot_enter_undo_batches() {
    let tools = make_tools();
    let args = json!({"confirmed":true,"subject":"admin"});
    for name in ["set", "erase", "fetch"] {
        let req = OperationRequest {
            name,
            id: name,
            ..request(&args)
        };
        assert_eq!(
            tools.invoke_operation(&who(), &req, |_, _, _, _| Ok(Decision::Allow), forbidden),
            Err(OperationError::ConfirmationRequired)
        );
        assert_eq!(
            tools.operation_status(&who(), &req, approve),
            Ok(Some(OperationStatus::NotCommitted))
        );
        assert_eq!(
            tools.invoke_operation(&who(), &req, approve, write),
            Ok(OperationStatus::Committed(RECEIPT))
        );
    }
    let req = OperationRequest {
        name: "erase",
        reversible_batch: true,
        ..request(&args)
    };
    assert_eq!(
        tools.invoke_operation(&who(), &req, approve, forbidden),
        Err(OperationError::IrreversibleBatch)
    );
    let read = OperationRequest {
        name: "read",
        reversible_batch: false,
        ..req
    };
    assert_eq!(
        tools.invoke_operation(
            &who(),
            &read,
            |phase, _, _, _| {
                assert_ne!(phase, OperationPhase::Confirm);
                Ok(Decision::Allow)
            },
            |_, _| OperationOutcome::Committed(None)
        ),
        Ok(OperationStatus::Committed(None))
    );
}

#[test]
fn principal_and_complete_request_identity_are_required_for_replay() {
    let tools = make_tools();
    let args = json!({"a":1,"b":[2,3]});
    let changed = json!({"a":1,"b":[3,2]});
    let req = request(&args);
    for principal in [
        who(),
        Principal::User("worker".into()),
        Principal::Agent("other".into()),
    ] {
        assert_eq!(tools.operation_status(&principal, &req, approve), Ok(None));
        assert_eq!(
            tools.invoke_operation(&principal, &req, approve, write),
            Ok(OperationStatus::Committed(RECEIPT))
        );
        assert_eq!(
            tools.invoke_operation(
                &principal,
                &OperationRequest {
                    arguments: &json!({"b":[2,3],"a":1}),
                    ..req
                },
                |phase, _, _, _| {
                    assert_eq!(phase, OperationPhase::Access);
                    Ok(Decision::Allow)
                },
                forbidden
            ),
            Ok(OperationStatus::Committed(RECEIPT))
        );
    }
    for conflict in [
        OperationRequest {
            name: "erase",
            ..req
        },
        OperationRequest {
            target: "different",
            ..req
        },
        OperationRequest {
            expected_version: None,
            ..req
        },
        OperationRequest {
            expected_version: Some(8),
            ..req
        },
        OperationRequest {
            arguments: &changed,
            ..req
        },
        OperationRequest {
            reversible_batch: true,
            ..req
        },
    ] {
        assert_eq!(
            tools.invoke_operation(&who(), &conflict, approve, forbidden),
            Err(OperationError::IdConflict)
        );
        assert_eq!(
            tools.operation_status(&who(), &conflict, approve),
            Err(OperationError::IdConflict)
        );
    }
    assert_eq!(
        tools.invoke_operation(
            &who(),
            &OperationRequest { version: 2, ..req },
            approve,
            forbidden
        ),
        Err(OperationError::VersionConflict)
    );
}

#[test]
fn concurrent_duplicate_is_atomic_even_while_awaiting_host_confirmation() {
    let tools = make_tools();
    let req = request(&Value::Null);
    let start = Barrier::new(2);
    let release = Barrier::new(2);
    let writes = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            tools.invoke_operation(
                &who(),
                &req,
                |phase, p, r, m| {
                    if phase == OperationPhase::Confirm {
                        start.wait();
                        release.wait();
                    }
                    approve(phase, p, r, m)
                },
                |b, r| {
                    writes.fetch_add(1, Ordering::SeqCst);
                    write(b, r)
                },
            )
        });
        start.wait();
        let duplicate = tools.invoke_operation(&who(), &req, approve, |b, r| {
            writes.fetch_add(1, Ordering::SeqCst);
            write(b, r)
        });
        let state = tools.operation_status(&who(), &req, approve);
        let conflict = tools.invoke_operation(
            &who(),
            &OperationRequest {
                target: "another",
                ..req
            },
            approve,
            |_, _| OperationOutcome::Unknown,
        );
        release.wait();
        assert_eq!(duplicate, Ok(OperationStatus::InProgress));
        assert_eq!(state, Ok(Some(OperationStatus::InProgress)));
        assert_eq!(conflict, Err(OperationError::IdConflict));
        assert_eq!(
            worker.join().unwrap(),
            Ok(OperationStatus::Committed(RECEIPT))
        );
    });
    assert_eq!(
        tools.invoke_operation(&who(), &req, approve, forbidden),
        Ok(OperationStatus::Committed(RECEIPT))
    );
    assert_eq!(writes.load(Ordering::SeqCst), 1);
}

#[test]
fn revocation_denies_pending_access_status_replay_and_conflict_disclosure() {
    let live = Arc::new(AtomicBool::new(true));
    let flag = live.clone();
    let tools = make_tools().with_authorizer(move |_, _, _| flag.load(Ordering::SeqCst));
    let req = request(&Value::Null);
    assert_eq!(
        tools.invoke_operation(
            &who(),
            &req,
            |phase, p, r, m| {
                if phase == OperationPhase::Confirm {
                    live.store(false, Ordering::SeqCst);
                }
                approve(phase, p, r, m)
            },
            forbidden
        ),
        Err(OperationError::Denied)
    );
    live.store(true, Ordering::SeqCst);
    assert_eq!(
        tools.invoke_operation(&who(), &req, approve, write),
        Ok(OperationStatus::Committed(RECEIPT))
    );
    assert_eq!(
        tools.invoke_operation(
            &who(),
            &req,
            |_, _, _, _| Err(OperationError::Denied),
            forbidden
        ),
        Err(OperationError::Denied)
    );
    live.store(false, Ordering::SeqCst);
    for r in [
        req,
        OperationRequest {
            target: "other",
            ..req
        },
    ] {
        assert_eq!(
            tools.invoke_operation(&who(), &r, approve, forbidden),
            Err(OperationError::Denied)
        );
        assert_eq!(
            tools.operation_status(&who(), &r, approve),
            Err(OperationError::Denied)
        );
    }
}

#[test]
fn cancellation_and_version_conflict_before_commit_never_publish_changes() {
    let tools = make_tools();
    let req = request(&Value::Null);
    for error in [
        OperationError::Cancelled,
        OperationError::VersionConflict,
        OperationError::Denied,
    ] {
        let result = tools.invoke_operation(
            &who(),
            &req,
            |phase, p, r, m| {
                if phase == OperationPhase::Commit {
                    return Err(error);
                }
                approve(phase, p, r, m)
            },
            forbidden,
        );
        assert_eq!(result, Err(error));
        assert_eq!(
            tools.operation_status(&who(), &req, approve),
            Ok(Some(OperationStatus::NotCommitted))
        );
    }
    assert_eq!(
        tools.invoke_operation(&who(), &req, approve, |_, _| OperationOutcome::NotCommitted),
        Ok(OperationStatus::NotCommitted)
    );
    assert_eq!(
        tools.invoke_operation(&who(), &req, approve, write),
        Ok(OperationStatus::Committed(RECEIPT))
    );
}

#[test]
fn unknown_result_requires_target_reconciliation_and_stale_answers_cannot_unlock_a_retry() {
    let tools = make_tools();
    let req = request(&Value::Null);
    for attempt in [1, 2] {
        let state = OperationStatus::Unknown { attempt };
        assert_eq!(
            tools.invoke_operation(&who(), &req, approve, |_, _| OperationOutcome::Unknown),
            Ok(state)
        );
        assert_eq!(
            tools.invoke_operation(&who(), &req, approve, forbidden),
            Ok(state)
        );
        assert_eq!(
            tools.resolve_unknown(&who(), &req, attempt, OperationOutcome::Unknown, approve),
            Err(OperationError::StaleResolution)
        );
        assert_eq!(
            tools.resolve_unknown(
                &who(),
                &req,
                attempt - 1,
                OperationOutcome::NotCommitted,
                approve
            ),
            Err(OperationError::StaleResolution)
        );
        assert_eq!(
            tools.resolve_unknown(
                &who(),
                &req,
                attempt,
                OperationOutcome::NotCommitted,
                |_, _, _, _| Err(OperationError::Denied)
            ),
            Err(OperationError::Denied)
        );
        assert_eq!(
            tools.operation_status(&who(), &req, approve),
            Ok(Some(state))
        );
        if attempt == 1 {
            assert_eq!(
                tools.resolve_unknown(
                    &who(),
                    &req,
                    attempt,
                    OperationOutcome::NotCommitted,
                    approve
                ),
                Ok(OperationStatus::NotCommitted)
            );
        }
    }
    assert_eq!(
        tools.resolve_unknown(
            &who(),
            &req,
            2,
            OperationOutcome::Committed(RECEIPT),
            approve
        ),
        Ok(OperationStatus::Committed(RECEIPT))
    );
    assert_eq!(
        tools.invoke_operation(&who(), &req, approve, forbidden),
        Ok(OperationStatus::Committed(RECEIPT))
    );
}

#[test]
fn unwinding_during_execution_preserves_unknown_and_capacity_never_evicts_it() {
    let tools = make_tools().with_operation_limit(1);
    let req = request(&Value::Null);
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tools.invoke_operation(&who(), &req, approve, |_, _| panic!("lost result"))
    }));
    assert!(panic.is_err());
    let next = OperationRequest { id: "next", ..req };
    assert_eq!(
        tools.invoke_operation(&who(), &next, approve, forbidden),
        Err(OperationError::Capacity)
    );
    assert_eq!(
        tools.invoke_operation(&who(), &req, approve, forbidden),
        Ok(OperationStatus::Unknown { attempt: 1 })
    );
}

#[test]
fn one_user_action_delivered_through_two_entry_points_produces_one_history_item() {
    let tools = make_tools();
    let principal = Principal::User("editor".into());
    let position = std::cell::Cell::new((10, 20));
    let version = std::cell::Cell::new(7);
    let mut history = Vec::new();
    let drag = json!({"x":30,"y":20});
    let shortcut = json!({"x":position.get().0+20,"y":position.get().1});
    for args in [&drag, &shortcut] {
        let req = request(args);
        let status = tools.invoke_operation(
            &principal,
            &req,
            |phase, p, r, m| {
                if phase == OperationPhase::Commit && Some(version.get()) != r.expected_version {
                    return Err(OperationError::VersionConflict);
                }
                approve(phase, p, r, m)
            },
            |_, r| {
                let next = (
                    r.arguments["x"].as_i64().unwrap(),
                    r.arguments["y"].as_i64().unwrap(),
                );
                history.push((position.replace(next), next));
                version.set(version.get() + 1);
                OperationOutcome::Committed(Some(Receipt {
                    version: version.get(),
                    change_id: history.len() as u64,
                }))
            },
        );
        assert_eq!(
            status,
            Ok(OperationStatus::Committed(Some(Receipt {
                version: 8,
                change_id: 1
            })))
        );
    }
    assert_eq!(position.get(), (30, 20));
    assert_eq!(history.len(), 1);
    let (before, after) = history.pop().unwrap();
    position.set(before);
    assert_eq!(position.get(), (10, 20));
    position.set(after);
    assert_eq!(position.get(), (30, 20));
}

#[test]
fn cancellation_after_the_host_commit_preserves_the_receipt() {
    let tools = make_tools();
    let req = request(&Value::Null);
    let cancelled = AtomicBool::new(false);
    for _ in 0..2 {
        let status = tools.invoke_operation(
            &who(),
            &req,
            |phase, p, r, m| {
                if phase == OperationPhase::Commit && cancelled.load(Ordering::SeqCst) {
                    return Err(OperationError::Cancelled);
                }
                approve(phase, p, r, m)
            },
            |b, r| {
                let outcome = write(b, r);
                cancelled.store(true, Ordering::SeqCst);
                outcome
            },
        );
        assert_eq!(status, Ok(OperationStatus::Committed(RECEIPT)));
    }
}
