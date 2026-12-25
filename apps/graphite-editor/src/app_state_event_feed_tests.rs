use super::tests::test_state;
use crate::app_state::*;
use crate::canvas_tab::CanvasTabSnapshot;

#[test]
fn refresh_event_feed_deduplicates_and_preserves_document_state() {
    let mut state = test_state();
    let node = state.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    let revision = state.engine.document().change_count();
    let nodes = state.engine.nodes().clone();
    let edges = state.engine.edges().clone();
    let undo_len = state.engine.document().undo_manager().len();

    assert!(state.refresh_event_feed());
    assert!(!state.event_feed.is_empty());
    assert_eq!(state.event_feed.last().unwrap().revision, revision);
    assert_eq!(state.last_event_change_count, revision);
    let feed = state.event_feed.clone();
    assert!(!state.refresh_event_feed());
    assert_eq!(state.event_feed, feed);

    assert_eq!(state.engine.document().change_count(), revision);
    assert_eq!(*state.engine.nodes(), nodes);
    assert_eq!(*state.engine.edges(), edges);
    assert_eq!(state.engine.document().undo_manager().len(), undo_len);
    assert!(state.engine.document().nodes().contains(node));
}

#[test]
fn refresh_event_feed_includes_undo_marker() {
    let mut state = test_state();
    state.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    assert!(state.refresh_event_feed());

    assert!(state.undo());
    assert!(state.refresh_event_feed());
    assert_eq!(state.event_feed.last().unwrap().summary, "撤销");

    assert!(state.redo());
    assert!(state.refresh_event_feed());
    assert_eq!(state.event_feed.last().unwrap().summary, "重做");
}

#[test]
fn refresh_event_feed_caps_at_five_lines() {
    let mut state = test_state();
    let node = state.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    let first_revision = state.engine.document().change_count();
    for index in 0..6 {
        state.submit_payloads(vec![ResolvedCommand::RenameNode {
            id: node,
            name: format!("name-{index}"),
        }]);
        assert!(state.refresh_event_feed());
    }

    assert_eq!(state.event_feed.len(), 5);
    assert!(state.event_feed[0].revision > first_revision);
    assert!(
        state
            .event_feed
            .windows(2)
            .all(|pair| pair[0].revision < pair[1].revision)
    );
    assert_eq!(state.event_feed.last().unwrap().summary, "重命名 name-5");
}

#[test]
fn event_feed_is_reset_alongside_the_canvas() {
    let mut state = test_state();
    state.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    assert!(state.refresh_event_feed());
    assert!(!state.event_feed.is_empty());

    state.new_tab();
    assert!(state.event_feed.is_empty());
    assert_eq!(state.last_event_change_count, 0);
    assert_eq!(state.event_cursor, None);
}

#[test]
fn inactive_pane_fork_uses_target_tab_event_state() {
    let mut active = test_state();
    active.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    active.sync_active();
    assert!(active.refresh_event_feed());
    assert!(!active.event_feed.is_empty());
    let active_cursor = active.event_cursor.unwrap();
    let active_feed = active.event_feed.clone();
    let active_change_count = active.last_event_change_count;
    let mut target = CanvasTabSnapshot::from_state(&active);
    target.event_cursor = Some(pg_model::SyncCursor::new(pg_model::Revision::new(
        1,
        pg_model::ActorId::from_u128(9),
    )));
    target.event_feed = Vec::new();
    target.last_event_change_count = 0;
    active.sync_active();
    active.tabs.push(target.clone());
    active.refresh_event_feed();

    let mut pane = active.fork_for_pane(pg_model::ActorId::from_u128(7));
    pane.engine.replace_document(target.document.clone());
    pane.history = target.history.clone();
    pane.selection = target.selection.clone();
    pane.camera = target.camera.clone();
    pane.document_title = target.title.clone();
    pane.dirty = target.dirty;
    pane.event_cursor = target.event_cursor;
    pane.event_feed = target.event_feed.clone();
    pane.last_event_change_count = target.last_event_change_count;

    assert_eq!(pane.engine.document().id, target.document.id);
    assert_eq!(
        pane.event_cursor, target.event_cursor,
        "fork must use the target tab cursor"
    );
    assert_eq!(
        pane.event_feed, target.event_feed,
        "fork must use the target tab feed"
    );
    assert_eq!(
        pane.last_event_change_count, target.last_event_change_count,
        "fork must use the target tab change count"
    );
    assert_ne!(
        pane.event_cursor,
        Some(active_cursor),
        "inactive pane must not inherit the active cursor"
    );
    assert_ne!(
        pane.event_feed, active_feed,
        "inactive pane must not inherit the active feed"
    );
    assert_ne!(
        pane.last_event_change_count, active_change_count,
        "inactive pane must not inherit the active change count"
    );

    pane.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(200.0, 200.0, 160.0, 100.0),
        None,
    );
    assert!(pane.refresh_event_feed());
    assert_eq!(pane.event_feed.len(), 1);
    assert_ne!(
        pane.event_feed, active_feed,
        "fork must not replay the active feed"
    );
    assert_eq!(pane.last_event_change_count, pane.engine.change_count());
}

#[test]
fn empty_project_fallback_clears_event_state() {
    let mut state = test_state();
    state.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    assert!(state.refresh_event_feed());
    assert!(!state.event_feed.is_empty());
    assert!(state.event_cursor.is_some());
    assert_ne!(state.last_event_change_count, 0);
    let stale_cursor = state.event_cursor.unwrap();
    let stale_feed = state.event_feed.clone();
    let stale_change_count = state.last_event_change_count;

    let root = state.projects().unwrap().projects_root().to_path_buf();
    let (store, manifest) = SqliteProjectStore::create_folder(&root, "空项目事件").unwrap();
    state.attach_folder(store, manifest, true).unwrap();

    assert!(state.tabs.is_empty());
    assert_eq!(state.event_cursor, None);
    assert_ne!(state.event_cursor, Some(stale_cursor));
    assert!(state.event_feed.is_empty());
    assert_ne!(state.event_feed, stale_feed);
    assert_eq!(state.last_event_change_count, 0);
    assert_ne!(state.last_event_change_count, stale_change_count);
}
