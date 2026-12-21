use super::*;

#[test]
fn event_summary_truncates_long_text() {
    let event = pg_model::Event::new_undo_marker(
        pg_model::OpId::from_revision(pg_model::Revision::new(42, pg_model::ActorId::from_u128(1))),
        pg_model::TransactionId::new(),
        0,
        pg_model::ResolvedCommand::RenameNode {
            id: pg_model::NodeId::new(),
            name: "abcdefghijklmnopqrstuvwxyz".into(),
        },
    );

    assert_eq!(super::event_summary(&event), "重命名 abcdefghijkl…");
}

#[test]
fn event_feed_line_uses_event_revision() {
    let revision = pg_model::Revision::new(42, pg_model::ActorId::from_u128(1));
    let event = pg_model::Event::new_undo_marker(
        pg_model::OpId::from_revision(revision),
        pg_model::TransactionId::new(),
        0,
        pg_model::ResolvedCommand::UndoTransaction {
            transaction: pg_model::TransactionId::new(),
            inverse_ops: Vec::new(),
        },
    );

    let line = EventFeedLine::new(&event);
    assert_eq!(line.revision, 42);
    assert_eq!(line.summary, "撤销");
}
