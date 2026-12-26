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

fn feed_line(revision: u64, summary: &str) -> EventFeedLine {
    EventFeedLine {
        revision,
        summary: summary.into(),
    }
}

#[test]
fn format_event_feed_lines_returns_empty_for_empty_input() {
    assert!(format_event_feed_lines(&[]).is_empty());
}

#[test]
fn format_event_feed_lines_formats_one_line() {
    assert_eq!(
        format_event_feed_lines(&[feed_line(7, "移动节点")]),
        vec!["事件 · r7 · 移动节点"]
    );
}

#[test]
fn format_event_feed_lines_formats_five_lines_newest_first() {
    let lines: Vec<_> = (1..=5)
        .map(|revision| feed_line(revision, "添加节点"))
        .collect();

    assert_eq!(
        format_event_feed_lines(&lines),
        vec![
            "事件 · r5 · 添加节点",
            "事件 · r4 · 添加节点",
            "事件 · r3 · 添加节点",
            "事件 · r2 · 添加节点",
            "事件 · r1 · 添加节点",
        ]
    );
}

#[test]
fn format_event_feed_lines_keeps_only_five_newest_lines() {
    let lines: Vec<_> = (1..=8)
        .map(|revision| feed_line(revision, "编辑文本"))
        .collect();

    assert_eq!(
        format_event_feed_lines(&lines),
        vec![
            "事件 · r8 · 编辑文本",
            "事件 · r7 · 编辑文本",
            "事件 · r6 · 编辑文本",
            "事件 · r5 · 编辑文本",
            "事件 · r4 · 编辑文本",
        ]
    );
}

#[test]
fn format_event_feed_lines_preserves_special_summaries_and_storage_order() {
    let lines = vec![
        feed_line(2, "重命名 特殊 · 符号…"),
        feed_line(9, "插件操作 custom:事件"),
    ];

    assert_eq!(
        format_event_feed_lines(&lines)[0],
        "事件 · r9 · 插件操作 custom:事件",
        "collapsed status must show the newest stored event",
    );
    assert_eq!(
        format_event_feed_lines(&lines),
        vec![
            "事件 · r9 · 插件操作 custom:事件",
            "事件 · r2 · 重命名 特殊 · 符号…",
        ]
    );
}

#[test]
fn content_summary_exposes_only_the_operation() {
    let mut state = crate::app_state::tests::test_state();
    state.paste_plain_text("confidential text");
    let event = state.engine.event_log().entries().last().unwrap();
    assert!(matches!(event.payload, Command::SetNodeContent { .. }));
    assert_eq!(EventFeedLine::new(event).summary, "编辑节点内容");
}
