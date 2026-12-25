use super::*;

#[test]
fn consume_events_since_advances_only_after_new_events() {
    let mut state = test_state();
    assert!(state.consume_events_since().is_empty());
    assert_eq!(state.event_cursor, None);

    let node = state.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    state.submit_payloads(vec![ResolvedCommand::RenameNode {
        id: node,
        name: "first".into(),
    }]);
    let first = state.consume_events_since();
    assert!(!first.is_empty());
    let cursor = state.event_cursor.expect("cursor advances after a batch");
    assert_eq!(
        cursor,
        pg_model::SyncCursor::new(first.last().unwrap().revision)
    );
    assert!(state.consume_events_since().is_empty());
    assert_eq!(state.event_cursor, Some(cursor));

    state.submit_payloads(vec![ResolvedCommand::RenameNode {
        id: node,
        name: "second".into(),
    }]);
    let second = state.consume_events_since();
    assert!(!second.is_empty());
    assert!(
        second
            .iter()
            .all(|event| pg_model::SyncCursor::new(event.revision) > cursor)
    );
    assert_eq!(
        state.event_cursor,
        Some(pg_model::SyncCursor::new(second.last().unwrap().revision))
    );
}

#[test]
fn consume_events_since_returns_undo_marker_after_commit() {
    let mut state = test_state();
    state.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    let first = state.consume_events_since();
    assert!(!first.is_empty());
    let cursor = state.event_cursor.unwrap();

    assert!(state.undo());
    let events = state.consume_events_since();
    assert!(!events.is_empty());
    assert!(
        events
            .iter()
            .all(|event| pg_model::SyncCursor::new(event.revision) > cursor)
    );
    assert!(
        events.iter().any(|event| event.sequence == 0),
        "undo marker must be consumable"
    );
    assert!(state.consume_events_since().is_empty());
}
