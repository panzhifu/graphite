use pg_history::{
    BusinessChange, BusinessHandler, BusinessReceipt, BusinessRejection as Denied, DocumentHistory,
    HistoryDirection as Direction, HistoryError,
};
use pg_model::{
    Action, ActorId, Attributes, Command, CommandEngine, Decision, Document, DocumentSnapshot,
    EventId, KindId, NodeId, Policy, Principal, PrincipalKind, ResolvedCommand, Revision,
    Transaction, TransactionId, Transform2D,
};

const LOCAL: ActorId = ActorId::from_u128(1);
const NODE: NodeId = NodeId::from_u128(7);

fn engine() -> CommandEngine {
    let mut doc = Document::default();
    doc.set_local_actor(LOCAL);
    doc.register_principal(Principal::new(LOCAL, PrincipalKind::User));
    doc.policies_mut().add(Policy {
        id: "allow".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Write, Action::Create, Action::Delete],
    });
    CommandEngine::new(doc)
}
fn transaction(engine: &CommandEngine, cmds: Vec<ResolvedCommand>) -> Transaction {
    let id = TransactionId::new();
    Transaction::new(
        id,
        LOCAL,
        cmds.into_iter()
            .enumerate()
            .map(|(n, payload)| {
                Command::new(
                    EventId::new(),
                    id,
                    LOCAL,
                    Revision::new(engine.lamport() + 1 + n as u64, LOCAL),
                    vec![],
                    payload,
                )
            })
            .collect(),
    )
}
fn add() -> ResolvedCommand {
    ResolvedCommand::AddNode {
        id: NODE,
        kind: KindId::from_u128(77),
        parent: None,
        position: 0,
        transform: Transform2D::identity(),
    }
}
fn shift(x: f64) -> ResolvedCommand {
    ResolvedCommand::SetTransform {
        id: NODE,
        transform: Transform2D::at(x, 0., 20., 20.),
    }
}
fn change(version: u64, value: u8) -> BusinessChange {
    BusinessChange {
        operation: "test.swap".into(),
        implementation: 1,
        target: "shared/1".into(),
        expected_version: version,
        payload: vec![value],
    }
}
struct Store {
    value: u8,
    version: u64,
    allowed: bool,
    implementation: u32,
    reject: Vec<(Direction, u8)>,
    calls: Vec<(Direction, u8)>,
    interrupt: bool,
    race: bool,
}
impl Store {
    fn new() -> Self {
        Self {
            value: 0,
            version: 4,
            allowed: true,
            implementation: 1,
            reject: vec![],
            calls: vec![],
            interrupt: false,
            race: false,
        }
    }
}
impl BusinessHandler for Store {
    fn check(&self, _: Direction, op: &BusinessChange) -> Result<(), Denied> {
        if op.implementation != self.implementation || op.operation != "test.swap" {
            return Err(Denied::MissingHandler);
        }
        if !self.allowed {
            return Err(Denied::PermissionDenied);
        }
        if op.expected_version != self.version {
            return Err(Denied::VersionConflict);
        }
        Ok(())
    }
    fn apply(&mut self, dir: Direction, op: &BusinessChange) -> Result<BusinessReceipt, Denied> {
        self.check(dir, op)?;
        let value = op.payload[0];
        if self.reject.contains(&(dir, value)) {
            return Err(Denied::Rejected);
        }
        self.calls.push((dir, value));
        let old = std::mem::replace(&mut self.value, value);
        self.version += 1;
        if self.interrupt {
            return Err(Denied::Unconfirmed);
        }
        let version = self.version;
        if self.race {
            self.value = 99;
            self.version += 1;
        }
        Ok(BusinessReceipt {
            version,
            payload: vec![old],
        })
    }
}

#[test]
fn two_canvases_share_object_v4_v5_v6_without_sharing_cursors() {
    let (mut a, mut b, mut store) = (engine(), engine(), Store::new());
    a.submit(transaction(&a, vec![add()])).unwrap();
    let before = DocumentSnapshot::from_document(&a).to_binary().unwrap();
    let id = a
        .execute_business(LOCAL, None, vec![change(4, 1)], &mut store)
        .unwrap();
    assert_eq!(
        DocumentSnapshot::from_document(&a).to_binary().unwrap(),
        before
    );
    assert_eq!(a.changes_since(None).events.len(), 1);
    assert_eq!(a.drain_pending_edits().len(), 1);
    assert_eq!((store.value, store.version), (1, 5));
    assert_eq!((a.undo_manager().len(), b.undo_manager().len()), (2, 0));
    b.execute_business(LOCAL, None, vec![change(5, 2)], &mut store)
        .unwrap();
    assert_eq!((store.value, store.version), (2, 6));
    a.submit(transaction(&a, vec![shift(20.)])).unwrap();
    a.undo().unwrap().unwrap();
    let original = a.document().clone();
    assert!(a.undo().is_err());
    assert!(a.undo_last().is_err());
    assert!(a.document().clone().undo(id).is_err());
    assert_eq!(
        a.undo_with(&mut store),
        Err(HistoryError::Business {
            index: 0,
            reason: Denied::VersionConflict
        })
    );
    assert_eq!(a.document(), &original);
    assert_eq!(b.undo_manager().len(), 1);
    assert_eq!((store.value, store.version), (2, 6));
    b.undo_with(&mut store).unwrap();
    assert_eq!((store.value, store.version), (1, 7));
    assert!(a.undo_with(&mut store).is_err());
}

#[test]
fn pure_and_mixed_units_interleave_with_canvas_and_keep_receipts_local() {
    let (mut a, mut store) = (engine(), Store::new());
    assert_eq!(a.undo_with(&mut store), Ok(None));
    let history = DocumentHistory::with_limit(3);
    let tx = transaction(&a, vec![add(), shift(10.)]);
    let mixed = history
        .execute_business(&mut a, LOCAL, Some(tx), vec![change(4, 1)], &mut store)
        .unwrap();
    assert_eq!(a.undo_manager().len(), 1);
    assert_eq!(a.event_log().len(), 2);
    let ordinary = transaction(&a, vec![shift(40.)]);
    a.submit(ordinary.clone()).unwrap();
    let pure = a
        .execute_business(LOCAL, None, vec![change(5, 2), change(5, 3)], &mut store)
        .unwrap();
    let snapshot = DocumentSnapshot::from_document(&a);
    assert_eq!(a.undo_with(&mut store), Ok(Some(pure)));
    assert_eq!(DocumentSnapshot::from_document(&a), snapshot);
    assert_eq!((store.value, store.version), (1, 9));
    assert!(a.redo().is_err());
    assert_eq!(a.undo_with(&mut store), Ok(Some(ordinary.id)));
    assert!(a.undo().is_err());
    assert_eq!(a.undo_with(&mut store), Ok(Some(mixed)));
    assert!(a.nodes().is_empty());
    assert_eq!((store.value, store.version), (0, 10));
    assert!(a.redo().is_err());
    assert_eq!(a.redo_with(&mut store), Ok(Some(mixed)));
    assert_eq!(a.redo_with(&mut store), Ok(Some(ordinary.id)));
    assert_eq!(a.redo_with(&mut store), Ok(Some(pure)));
    assert_eq!((store.value, store.version), (3, 13));
    assert_eq!(a.redo_with(&mut store), Ok(None));
    assert_eq!(
        a.nodes().get(NODE).unwrap().transform,
        Transform2D::at(40., 0., 20., 20.)
    );
    assert_eq!(a.event_log().len(), 7);
    let mut remote = Document::new(a.id);
    remote.apply_changes(&a.changes_since(None)).unwrap();
    assert!(remote.undo_manager().is_empty());
    assert_eq!(remote.nodes(), a.nodes());
}

#[test]
fn revoked_permissions_missing_implementation_and_failed_branch_preserve_redo() {
    let (mut a, mut store) = (engine(), Store::new());
    a.execute_business(LOCAL, None, vec![change(4, 1)], &mut store)
        .unwrap();
    store.allowed = false;
    assert_eq!(
        a.undo_with(&mut store),
        Err(HistoryError::Business {
            index: 0,
            reason: Denied::PermissionDenied
        })
    );
    store.allowed = true;
    store.implementation = 2;
    assert_eq!(
        a.undo_with(&mut store),
        Err(HistoryError::Business {
            index: 0,
            reason: Denied::MissingHandler
        })
    );
    store.implementation = 1;
    a.undo_with(&mut store).unwrap();
    store.allowed = false;
    assert!(a.redo_with(&mut store).is_err());
    store.allowed = true;
    assert!(
        a.execute_business(LOCAL, None, vec![change(4, 2)], &mut store)
            .is_err()
    );
    assert!(a.undo_manager().can_redo());
    a.execute_business(LOCAL, None, vec![change(6, 3)], &mut store)
        .unwrap();
    assert!(!a.undo_manager().can_redo());
}

#[test]
fn late_canvas_failure_rolls_back_every_command_and_rebinds_compensated_version() {
    let (mut a, mut store) = (engine(), Store::new());
    a.execute_business(LOCAL, None, vec![change(4, 1)], &mut store)
        .unwrap();
    let tx = transaction(&a, vec![add(), add()]);
    let snapshot = DocumentSnapshot::from_document(&a);
    assert!(matches!(
        a.execute_business(LOCAL, Some(tx), vec![change(5, 2)], &mut store),
        Err(HistoryError::Canvas(_))
    ));
    assert_eq!((store.value, store.version), (1, 7));
    assert_eq!(DocumentSnapshot::from_document(&a), snapshot);
    assert_eq!(a.undo_manager().len(), 1);
    a.undo_with(&mut store).unwrap();
    assert_eq!((store.value, store.version), (0, 8));
}

#[test]
fn intervening_write_blocks_compensation_and_all_local_history_paths() {
    let (mut a, mut store) = (engine(), Store::new());
    a.submit(transaction(&a, vec![add()])).unwrap();
    store.race = true;
    let tx = transaction(&a, vec![shift(1.), add()]);
    assert_eq!(
        a.execute_business(LOCAL, Some(tx), vec![change(4, 1)], &mut store),
        Err(HistoryError::RecoveryRequired)
    );
    let pending = a.undo_manager().pending_recovery().unwrap();
    assert_eq!(pending.outstanding(), &[0]);
    assert_eq!(
        pending.compensation_failure,
        Some((0, Denied::VersionConflict))
    );
    assert_eq!(
        a.retry_compensation(&mut store),
        Err(HistoryError::RecoveryRequired)
    );
    assert!(a.undo().is_err());
    assert!(a.redo().is_err());
    assert!(a.submit(transaction(&a, vec![shift(2.)])).is_err());
    assert!(a.apply_changes(&a.changes_since(None)).is_err());
    a.set_local_actor(ActorId::new());
    a.trim_history(0);
    assert_eq!(a.local_actor(), LOCAL);
    assert_eq!(a.undo_manager().len(), 1);
    assert_eq!((store.value, store.version), (99, 6));
    assert_eq!(
        a.nodes().get(NODE).unwrap().transform,
        Transform2D::identity()
    );
}

#[test]
fn failed_undo_and_redo_compensate_in_reverse_and_resume_only_outstanding_steps() {
    use Direction::*;
    let (mut a, mut store) = (engine(), Store::new());
    let tx = transaction(&a, vec![add()]);
    a.execute_business(
        LOCAL,
        Some(tx),
        vec![change(4, 1), change(4, 2), change(4, 3)],
        &mut store,
    )
    .unwrap();
    store.reject = vec![(Undo, 0), (Redo, 3)];
    assert_eq!(a.undo_with(&mut store), Err(HistoryError::RecoveryRequired));
    assert_eq!(
        a.undo_manager().pending_recovery().unwrap().outstanding(),
        &[2]
    );
    assert_eq!(a.undo_manager().len(), 1);
    assert!(a.nodes().contains(NODE));
    store.reject.clear();
    let n = store.calls.len();
    assert_eq!(a.retry_compensation(&mut store), Ok(true));
    assert_eq!(&store.calls[n..], &[(Redo, 3)]);
    assert_eq!(a.retry_compensation(&mut store), Ok(false));
    a.undo_with(&mut store).unwrap();
    assert_eq!(store.value, 0);
    assert!(a.nodes().is_empty());
    store.reject = vec![(Redo, 3)];
    assert_eq!(
        a.redo_with(&mut store),
        Err(HistoryError::Business {
            index: 2,
            reason: Denied::Rejected
        })
    );
    assert_eq!(store.value, 0);
    assert!(a.undo_manager().can_redo());
    assert_eq!(
        &store.calls[store.calls.len() - 4..],
        &[(Redo, 1), (Redo, 2), (Undo, 1), (Undo, 0)]
    );
    store.reject.clear();
    a.redo_with(&mut store).unwrap();
    assert_eq!(store.value, 3);
    assert!(a.nodes().contains(NODE));
}

#[test]
fn unknown_commit_outcome_never_retries_blindly() {
    let (mut a, mut store) = (engine(), Store::new());
    store.interrupt = true;
    assert_eq!(
        a.execute_business(LOCAL, None, vec![change(4, 1)], &mut store),
        Err(HistoryError::RecoveryRequired)
    );
    assert_eq!(
        a.retry_compensation(&mut store),
        Err(HistoryError::RecoveryRequired)
    );
    assert_eq!(store.calls.len(), 1);
    assert!(a.undo_manager().is_empty());
}

#[test]
fn mixed_history_checks_canvas_permission_and_remote_edits_before_business_writes() {
    let (mut a, mut store) = (engine(), Store::new());
    let tx = transaction(&a, vec![add()]);
    a.execute_business(LOCAL, Some(tx), vec![change(4, 1)], &mut store)
        .unwrap();
    a.policies_mut().add(Policy {
        id: "deny".into(),
        effect: Decision::Deny,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Delete],
    });
    assert!(matches!(
        a.undo_with(&mut store),
        Err(HistoryError::Canvas(_))
    ));
    let mut remote = engine();
    remote.apply_changes(&a.changes_since(None)).unwrap();
    remote
        .submit(transaction(&remote, vec![shift(23.)]))
        .unwrap();
    a.apply_changes(&remote.changes_since(None)).unwrap();
    assert_eq!(a.undo_with(&mut store), Err(HistoryError::CanvasChanged));
    assert_eq!((store.value, store.version), (1, 5));
    assert_eq!(
        a.nodes().get(NODE).unwrap().transform,
        Transform2D::at(23., 0., 20., 20.)
    );
}

#[test]
fn consecutive_edits_rebind_each_receipt_across_multiple_undo_redo_cycles() {
    let (mut canvas, mut store) = (engine(), Store::new());
    let mut ids = Vec::new();
    for value in 1..=4 {
        let tx = match value {
            1 => Some(transaction(&canvas, vec![add()])),
            3 => Some(transaction(&canvas, vec![shift(30.)])),
            _ => None,
        };
        ids.push(
            canvas
                .execute_business(LOCAL, tx, vec![change(store.version, value)], &mut store)
                .unwrap(),
        );
    }
    assert_eq!((store.value, store.version), (4, 8));
    let mut version = 8;
    for _ in 0..3 {
        for (index, &id) in ids.iter().enumerate().rev() {
            assert_eq!(canvas.undo_with(&mut store), Ok(Some(id)));
            version += 1;
            assert_eq!((store.value, store.version), (index as u8, version));
            assert_eq!(canvas.undo_manager().len(), index);
        }
        assert!(canvas.nodes().is_empty());
        assert_eq!(canvas.undo_with(&mut store), Ok(None));
        for (index, &id) in ids.iter().enumerate() {
            assert_eq!(canvas.redo_with(&mut store), Ok(Some(id)));
            version += 1;
            assert_eq!((store.value, store.version), (index as u8 + 1, version));
            assert_eq!(canvas.undo_manager().len(), index + 1);
        }
        assert_eq!(
            canvas.nodes().get(NODE).unwrap().transform,
            Transform2D::at(30., 0., 20., 20.)
        );
        assert_eq!(canvas.redo_with(&mut store), Ok(None));
    }
    assert_eq!(store.version, 32);
}

#[test]
fn recovered_failed_group_rebinds_both_sides_of_the_existing_cursor() {
    let (mut canvas, mut store) = (engine(), Store::new());
    let first = canvas
        .execute_business(LOCAL, None, vec![change(4, 1)], &mut store)
        .unwrap();
    let second = canvas
        .execute_business(LOCAL, None, vec![change(5, 2)], &mut store)
        .unwrap();
    assert_eq!(canvas.undo_with(&mut store), Ok(Some(second)));
    assert_eq!((store.value, store.version), (1, 7));
    store.reject = vec![(Direction::Execute, 5), (Direction::Undo, 1)];
    let tx = transaction(&canvas, vec![add()]);
    assert_eq!(
        canvas.execute_business(
            LOCAL,
            Some(tx),
            vec![change(7, 3), change(7, 4), change(7, 5)],
            &mut store
        ),
        Err(HistoryError::RecoveryRequired)
    );
    assert_eq!((store.value, store.version), (3, 10));
    assert_eq!(
        canvas
            .undo_manager()
            .pending_recovery()
            .unwrap()
            .outstanding(),
        &[0]
    );
    store.reject.clear();
    assert_eq!(canvas.retry_compensation(&mut store), Ok(true));
    assert_eq!((store.value, store.version), (1, 11));
    assert!(canvas.nodes().is_empty());
    assert_eq!(canvas.undo_manager().len(), 1);
    assert!(canvas.undo_manager().can_redo());
    assert_eq!(canvas.undo_with(&mut store), Ok(Some(first)));
    assert_eq!(canvas.redo_with(&mut store), Ok(Some(first)));
    assert_eq!(canvas.redo_with(&mut store), Ok(Some(second)));
    assert_eq!((store.value, store.version), (2, 14));
}

fn reopen(bytes: &[u8]) -> CommandEngine {
    let mut canvas = CommandEngine::new(Document::from_bytes(bytes).unwrap());
    canvas.set_local_actor(LOCAL);
    assert!(!canvas.undo_manager().can_undo());
    assert!(!canvas.undo_manager().can_redo());
    assert!(canvas.undo_manager().pending_recovery().is_none());
    assert!(canvas.drain_pending_edits().is_empty());
    canvas
}

#[test]
fn mixed_save_matches_canvas_only_binary_and_never_guesses_history_on_reload() {
    let mut seed = engine();
    seed.submit(transaction(&seed, vec![add()])).unwrap();
    let original = seed.to_binary().unwrap();
    let (mut canvas, mut control, mut store) = (reopen(&original), reopen(&original), Store::new());
    let tx = transaction(&canvas, vec![shift(12.)]);
    control.submit_silent(tx.clone()).unwrap();
    let mixed = canvas
        .execute_business(LOCAL, Some(tx), vec![change(4, 1)], &mut store)
        .unwrap();
    let bytes = canvas.to_binary().unwrap();
    assert_eq!(bytes, control.to_binary().unwrap());
    assert_eq!(canvas.changes_since(None), control.changes_since(None));
    let mut restored = reopen(&bytes);
    assert_eq!(restored.snapshot(), control.snapshot());
    assert_eq!(restored.undo_with(&mut store), Ok(None));
    assert_eq!(canvas.undo_with(&mut store), Ok(Some(mixed)));
    let mut undone = reopen(&canvas.to_bytes().unwrap());
    assert_eq!(undone.nodes(), seed.nodes());
    assert_eq!(undone.redo_with(&mut store), Ok(None));
    assert_eq!(canvas.redo_with(&mut store), Ok(Some(mixed)));
    assert_eq!(reopen(&canvas.to_bytes().unwrap()).nodes(), control.nodes());
    let saved = canvas.to_binary().unwrap();
    store.interrupt = true;
    assert_eq!(
        canvas.execute_business(LOCAL, None, vec![change(7, 2)], &mut store),
        Err(HistoryError::RecoveryRequired)
    );
    assert_eq!(canvas.to_binary().unwrap(), saved);
    let mut reloaded = reopen(&saved);
    assert_eq!(reloaded.retry_compensation(&mut store), Ok(false));
    assert_eq!(store.calls.len(), 4);
    assert!(canvas.undo_manager().pending_recovery().is_some());
}

#[test]
fn switching_cloned_tab_documents_preserves_mixed_and_ordinary_cursors() {
    let (mut active, mut store) = (engine(), Store::new());
    let tx = transaction(&active, vec![add()]);
    let mixed = active
        .execute_business(LOCAL, Some(tx), vec![change(4, 1)], &mut store)
        .unwrap();
    let edit = transaction(&active, vec![shift(17.)]);
    active.submit_silent(edit.clone()).unwrap();
    assert_eq!(active.undo_with(&mut store), Ok(Some(edit.id)));
    let a = active.document().clone();
    active.replace_document(engine().document().clone());
    assert_ne!(active.id, a.id);
    let other = transaction(&active, vec![add(), shift(32.)]);
    active.submit_silent(other.clone()).unwrap();
    let b = active.document().clone();
    active.replace_document(a);
    assert_eq!(active.undo_with(&mut store), Ok(Some(mixed)));
    assert_eq!((store.value, store.version), (0, 6));
    assert!(active.nodes().is_empty());
    let a = active.document().clone();
    active.replace_document(b);
    assert_eq!(
        active.nodes().get(NODE).unwrap().transform,
        Transform2D::at(32., 0., 20., 20.)
    );
    assert_eq!(active.undo_with(&mut store), Ok(Some(other.id)));
    assert_eq!(active.undo_with(&mut store), Ok(None));
    let b = active.document().clone();
    active.replace_document(a);
    assert_eq!(active.redo_with(&mut store), Ok(Some(mixed)));
    assert_eq!(active.redo_with(&mut store), Ok(Some(edit.id)));
    assert_eq!(
        active.nodes().get(NODE).unwrap().transform,
        Transform2D::at(17., 0., 20., 20.)
    );
    active.replace_document(b);
    assert_eq!(active.redo_with(&mut store), Ok(Some(other.id)));
    assert_eq!((store.value, store.version), (1, 7));
}

#[test]
fn unchanged_content_in_a_business_unit_never_attaches_to_the_previous_slot() {
    let (mut canvas, mut store) = (engine(), Store::new());
    let set = |expected_version| ResolvedCommand::SetNodeContent {
        id: NODE,
        expected_version,
        content: pg_model::NodeContent::new(5, vec![0, 255]),
    };
    canvas
        .submit_silent(transaction(&canvas, vec![add()]))
        .unwrap();
    let first = transaction(&canvas, vec![set(1)]);
    let mixed = canvas
        .execute_business(LOCAL, Some(first), vec![change(4, 1)], &mut store)
        .unwrap();
    let snapshot = canvas.snapshot();
    let same = transaction(&canvas, vec![set(2)]);
    let pure = canvas
        .execute_business(LOCAL, Some(same), vec![change(5, 2)], &mut store)
        .unwrap();
    assert_eq!(canvas.undo_manager().len(), 3);
    assert_eq!(canvas.undo_with(&mut store), Ok(Some(pure)));
    assert_eq!(canvas.snapshot(), snapshot);
    assert_eq!(canvas.undo_with(&mut store), Ok(Some(mixed)));
    assert_eq!(
        canvas.nodes().get(NODE).unwrap().content,
        Default::default()
    );
    assert_eq!(canvas.redo_with(&mut store), Ok(Some(mixed)));
    assert_eq!(canvas.nodes().get(NODE).unwrap().content.data, [0, 255]);
    assert_eq!(canvas.redo_with(&mut store), Ok(Some(pure)));
    assert_eq!(store.value, 2);
}
