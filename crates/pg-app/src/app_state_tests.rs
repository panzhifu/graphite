use super::*;
use crate::pan_keys::PAN_SPEED;
use crate::pan_keys::PanKeys;
use pg_interaction::action_names;

fn test_state() -> AppState {
    let root = std::env::temp_dir().join(format!(
        "graphite-app-state-{}-{}",
        std::process::id(),
        pg_model::ProjectId::new()
    ));
    let store = SqliteProjectStore::open(root.join("graphite.db"), root.join("projects")).unwrap();
    AppState::new_with_store(store)
}

#[test]
fn tab_lifecycle_switches_and_closes() {
    let mut state = test_state();
    assert_eq!(state.tab_count(), 1);
    let first_id = state.document.id;

    state.new_tab();
    assert_eq!(state.tab_count(), 2);
    assert_eq!(state.active_tab_index(), 1);
    let second_id = state.document.id;
    assert_ne!(first_id, second_id);

    state.switch_tab(0);
    assert_eq!(state.active_tab_index(), 0);
    assert_eq!(state.document.id, first_id);

    state.switch_tab(1);
    assert_eq!(state.document.id, second_id);

    state.close_tab(1);
    assert_eq!(state.tab_count(), 1);
    assert_eq!(state.active_tab_index(), 0);
}

#[test]
fn project_create_and_open_round_trip() {
    let root = std::path::PathBuf::from("graphite-documents").join("test-projects");
    let _ = std::fs::remove_dir_all(&root);
    let mut state = test_state();
    state.project_store =
        SqliteProjectStore::open(root.join("graphite.db"), root.join("projects")).unwrap();

    state.create_project("漫剧测试").unwrap();
    let project_id = state.project_id.unwrap();
    let canvas_id = state.document.id;
    assert_eq!(state.tab_count(), 1);
    state.save();

    state.open_project(project_id).unwrap();
    assert_eq!(state.document.id, canvas_id);
    assert_eq!(state.project.as_ref().unwrap().name, "漫剧测试");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn title_carries_document_identity() {
    let state = test_state();
    let id = state.document.id.to_string();
    let suffix = short_document_id(&id);
    assert!(state.document_title.starts_with("Untitled · "));
    assert!(state.document_title.ends_with(suffix));
    assert!(!suffix.is_empty());
}

#[test]
fn save_as_does_not_overwrite_the_current_document() {
    let root = std::env::temp_dir().join(format!(
        "graphite-app-save-as-{}-{}",
        std::process::id(),
        pg_model::DocumentId::new()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let mut state = test_state();
    state.store = FileSystemStore::new(&root);

    state.run_action(action_names::SAVE_AS);

    assert!(state.store.list().unwrap_or_default().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn holding_a_pan_key_moves_the_view_in_that_direction() {
    let mut state = test_state();
    let (start_x, start_y) = (
        state.camera.center.x.to_f64(),
        state.camera.center.y.to_f64(),
    );
    let step = PAN_SPEED * 0.25 / state.camera.scale.to_f64();

    state.pan_keys.set("w", true);
    state.camera.pan_by_screen_delta(state.pan_keys.delta(0.25));
    state.pan_keys.clear();
    state.pan_keys.set("d", true);
    state.camera.pan_by_screen_delta(state.pan_keys.delta(0.25));

    // The view follows the keys: W looks up, D looks right.
    let (end_x, end_y) = (
        state.camera.center.x.to_f64(),
        state.camera.center.y.to_f64(),
    );
    assert!((end_x - start_x - step).abs() < 1e-6);
    assert!((start_y - end_y - step).abs() < 1e-6);
}

#[test]
fn opposite_pan_keys_cancel_out() {
    let mut state = test_state();
    let start = state.camera.center;
    assert!(!state.pan_keys.set("q", true));
    state.pan_keys.set("w", true);
    state.pan_keys.set("s", true);
    assert!(!state.pan_keys.is_idle());

    state.camera.pan_by_screen_delta(state.pan_keys.delta(1.0));

    assert_eq!(state.camera.center, start);
}

#[test]
fn releasing_a_pan_key_stops_its_share_of_the_pan() {
    let mut keys = PanKeys::default();
    keys.set("a", true);
    keys.set("d", true);
    keys.set("d", false);

    // Only A is left, so the delta pushes the view left.
    assert!(keys.delta(1.0).x.to_f64() > 0.0);
    keys.set("a", false);
    assert!(keys.is_idle());
}

#[test]
fn double_click_drops_one_default_sized_shape_centred_on_the_point() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Rect);
    let before = state.document.nodes().len();

    state.create_shape_at(pg_model::Point2D::from_f64(300.0, 120.0));
    assert_eq!(state.document.nodes().len(), before + 1);
    let created = state
        .document
        .roots()
        .last()
        .and_then(|id| state.document.nodes().get(*id))
        .expect("the new shape is appended to the roots");
    assert_eq!(created.kind, pg_model::KindId::from_u128(1));
    assert_eq!(
        created.transform.position.x.to_f64(),
        300.0 - DEFAULT_SHAPE_SIZE.0 / 2.0
    );
    assert_eq!(
        created.transform.position.y.to_f64(),
        120.0 - DEFAULT_SHAPE_SIZE.1 / 2.0
    );
    assert_eq!(created.transform.size.width.to_f64(), DEFAULT_SHAPE_SIZE.0);
    assert_eq!(created.transform.size.height.to_f64(), DEFAULT_SHAPE_SIZE.1);
}

#[test]
fn default_shape_can_be_created_without_arming_a_tool() {
    let mut state = test_state();
    // Deliberately leave create_kind at its default (None).
    assert_eq!(state.create_kind, CreateKind::None);
    let before = state.document.nodes().len();

    state.create_default_shape_at(pg_model::Point2D::from_f64(200.0, 80.0));

    assert_eq!(state.document.nodes().len(), before + 1);
    let created = state
        .document
        .roots()
        .last()
        .and_then(|id| state.document.nodes().get(*id))
        .expect("the new shape is appended to the roots");
    assert_eq!(created.kind, pg_model::KindId::from_u128(1));
    assert_eq!(state.create_kind, CreateKind::None);
}

#[test]
fn a_create_press_only_draws_a_shape_once_it_is_dragged() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Rect);
    let before = state.document.nodes().len();
    let pressed = pg_model::Point2D::from_f64(40.0, 50.0);

    // The first click of a double-click: released where it was pressed.
    state.create_start = Some(pressed);
    state.finish_create_drag(pressed);
    assert_eq!(state.document.nodes().len(), before);
    assert!(state.create_start.is_none());

    state.create_start = Some(pressed);
    state.finish_create_drag(pg_model::Point2D::from_f64(240.0, 150.0));
    assert_eq!(state.document.nodes().len(), before + 1);
}

#[test]
fn the_create_click_threshold_is_measured_in_screen_pixels() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Rect);
    let before = state.document.nodes().len();
    let pressed = pg_model::Point2D::from_f64(0.0, 0.0);
    let barely_moved = pg_model::Point2D::from_f64(3.0, 0.0);

    // Three screen pixels at 100% zoom is still a click...
    state.create_start = Some(pressed);
    state.finish_create_drag(barely_moved);
    assert_eq!(state.document.nodes().len(), before);

    // ...but six screen pixels once zoomed in is a drag.
    state.camera.scale = pg_model::Fixed::from_f64(2.0);
    state.create_start = Some(pressed);
    state.finish_create_drag(barely_moved);
    assert_eq!(state.document.nodes().len(), before + 1);
}

#[test]
fn copy_paste_and_undo_round_trip() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Rect);
    state.create_shape_at(pg_model::Point2D::from_f64(0.0, 0.0));
    let original_id = *state.document.roots().last().unwrap();
    state.selection.set(vec![original_id]);

    let payload = state.copy_selection().expect("copy");
    assert!(state.internal_clipboard.is_some());
    let before = state.document.nodes().len();
    state.paste_payload(&payload).unwrap();
    assert_eq!(state.document.nodes().len(), before + 1);
    let pasted = state.selection.ids().next().unwrap();
    assert_ne!(pasted, original_id);

    state.undo();
    assert_eq!(state.document.nodes().len(), before);
}

#[test]
fn paste_plain_text_creates_a_node() {
    let mut state = test_state();
    let before = state.document.nodes().len();
    state.paste_plain_text("hello");
    assert_eq!(state.document.nodes().len(), before + 1);
}

#[test]
fn screen_to_world_accounts_for_canvas_origin() {
    let mut state = test_state();
    state.set_viewport(800.0, 600.0);
    state.camera.center = pg_model::Point2D::from_f64(0.0, 0.0);
    state.camera.scale = pg_model::Fixed::from_f64(1.0);

    // With the canvas at the window origin, the window point is the local point.
    state.set_canvas_origin(0.0, 0.0);
    let at_origin = state.screen_to_world(600.0, 400.0);

    // Move the canvas 240px right / 30px down (e.g. an open left dock and a
    // top bar): the same window point must map to the same canvas-local point,
    // i.e. the same world position.
    state.set_canvas_origin(240.0, 30.0);
    let with_origin = state.screen_to_world(600.0 + 240.0, 400.0 + 30.0);

    assert_eq!(with_origin.x.to_f64(), at_origin.x.to_f64());
    assert_eq!(with_origin.y.to_f64(), at_origin.y.to_f64());
}

#[test]
fn drag_transform_is_clamped_to_visible_view() {
    let mut state = test_state();
    state.set_viewport(800.0, 600.0);
    state.camera.center = pg_model::Point2D::from_f64(0.0, 0.0);
    state.camera.scale = pg_model::Fixed::from_f64(1.0);

    let size = pg_model::Size2D::from_f64(160.0, 100.0);
    // Drag far past the right/bottom edge of the 800x600 view.
    let far = pg_model::Transform2D::at(5000.0, 5000.0, 160.0, 100.0);
    let clamped = state.clamp_transform_to_view(far);

    let view = state
        .camera
        .visible_world_rect(pg_model::Size2D::from_f64(800.0, 600.0));
    // Node must stay fully inside the visible rect (with margin).
    assert!(clamped.position.x >= view.min().x);
    assert!(clamped.position.y >= view.min().y);
    assert!(clamped.position.x + size.width <= view.max().x);
    assert!(clamped.position.y + size.height <= view.max().y);

    // Same for the top-left direction.
    let far_neg = pg_model::Transform2D::at(-5000.0, -5000.0, 160.0, 100.0);
    let clamped_neg = state.clamp_transform_to_view(far_neg);
    assert!(clamped_neg.position.x >= view.min().x);
    assert!(clamped_neg.position.y >= view.min().y);
}

#[test]
fn panning_canvas_never_loses_all_nodes() {
    let mut state = test_state();
    state.set_viewport(800.0, 600.0);
    state.camera.center = pg_model::Point2D::from_f64(0.0, 0.0);
    state.camera.scale = pg_model::Fixed::from_f64(1.0);
    // Place a node at the world origin.
    state.create_default_shape_at(pg_model::Point2D::from_f64(0.0, 0.0));
    assert!(!state.document.nodes().is_empty());

    // Pan far in each direction; content must stay partially visible.
    for delta in [
        pg_model::Vector2D::from_f64(100000.0, 0.0),
        pg_model::Vector2D::from_f64(-100000.0, 0.0),
        pg_model::Vector2D::from_f64(0.0, 100000.0),
        pg_model::Vector2D::from_f64(0.0, -100000.0),
    ] {
        state.camera.pan_by_screen_delta(delta);
        state.clamp_camera_to_content();
        let view = state
            .camera
            .visible_world_rect(pg_model::Size2D::from_f64(800.0, 600.0));
        let any_visible = state.document.nodes().iter().any(|(_, node)| {
            let node_rect = pg_model::Rect::new(node.transform.position, node.transform.size);
            view.intersects(node_rect)
        });
        assert!(any_visible, "all nodes lost after pan {delta:?}");
    }
}
