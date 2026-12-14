use super::*;
use crate::pan_keys::PAN_SPEED;
use crate::pan_keys::PanKeys;
use pg_interaction::action_names;

pub(crate) fn test_state() -> AppState {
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
    let mut state = test_state();
    state.create_project("漫剧测试").unwrap();
    let project_id = state.project_id.unwrap();
    let canvas_id = state.document.id;
    assert_eq!(state.tab_count(), 1);
    state.save();

    state.open_project(project_id).unwrap();
    assert_eq!(state.document.id, canvas_id);
    assert_eq!(state.project.as_ref().unwrap().name, "漫剧测试");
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

    // Grab semantics: W pushes content up (centre moves down), D pushes it
    // right (centre moves left) — matching middle-drag panning.
    let (end_x, end_y) = (
        state.camera.center.x.to_f64(),
        state.camera.center.y.to_f64(),
    );
    assert!((end_x - start_x + step).abs() < 1e-6);
    assert!((end_y - start_y - step).abs() < 1e-6);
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

    // Only A is left, so the delta pushes content left (negative x).
    assert!(keys.delta(1.0).x.to_f64() < 0.0);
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
fn double_click_in_creation_tool_places_one_shape() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Rect);
    let before = state.document.nodes().len();
    let pressed = pg_model::Point2D::from_f64(40.0, 50.0);

    for count in [1, 2] {
        state.begin_create(pressed, count);
        state.finish_create_drag(pressed);
    }
    assert_eq!(state.document.nodes().len(), before + 1);
    assert!(state.create_start.is_none());
}

#[test]
fn the_create_click_threshold_is_measured_in_screen_pixels() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Rect);
    let before = state.document.nodes().len();
    let pressed = pg_model::Point2D::from_f64(0.0, 0.0);
    let barely_moved = pg_model::Point2D::from_f64(3.0, 0.0);

    state.begin_create(pressed, 1);
    assert!(state.creation_rect(barely_moved).is_none());
    state.finish_create_drag(barely_moved);
    assert_eq!(state.document.nodes().len(), before + 1);
    state.camera.scale = pg_model::Fixed::from_f64(2.);
    state.begin_create(pressed, 1);
    assert!(state.creation_rect(barely_moved).is_some());
    state.finish_create_drag(barely_moved);
    assert_eq!(state.document.nodes().len(), before + 2);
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
fn fit_to_content_brings_far_apart_nodes_into_view() {
    let mut state = test_state();
    state.set_viewport(800.0, 600.0);
    // Two nodes far apart in world space.
    state.create_default_shape_at(pg_model::Point2D::from_f64(-2000.0, -1000.0));
    state.create_default_shape_at(pg_model::Point2D::from_f64(2000.0, 1000.0));
    assert!(state.document.nodes().len() >= 2);

    // Move the camera far away so nothing is visible.
    state.camera.center = pg_model::Point2D::from_f64(100000.0, 100000.0);
    state.camera.set_scale(pg_model::Fixed::ONE);
    let view_before = state
        .camera
        .visible_world_rect(pg_model::Size2D::from_f64(800.0, 600.0));
    let visible_before = state.document.nodes().iter().any(|(_, n)| {
        view_before.intersects(pg_model::Rect::new(n.transform.position, n.transform.size))
    });
    assert!(!visible_before, "precondition: no node visible before fit");

    state.fit_to_content();

    let view = state
        .camera
        .visible_world_rect(pg_model::Size2D::from_f64(800.0, 600.0));
    let visible = state
        .document
        .nodes()
        .iter()
        .filter(|(_, n)| {
            view.intersects(pg_model::Rect::new(n.transform.position, n.transform.size))
        })
        .count();
    assert!(
        visible >= 2,
        "fit must bring all nodes into view, got {visible}"
    );
}

#[test]
fn fit_to_content_centres_on_content() {
    let mut state = test_state();
    state.set_viewport(800.0, 600.0);
    state.create_default_shape_at(pg_model::Point2D::from_f64(1000.0, 500.0));
    state.fit_to_content();
    // Camera centre should land near the node (default shape is centred on it).
    assert!((state.camera.center.x.to_f64() - 1000.0).abs() < 1.0);
    assert!((state.camera.center.y.to_f64() - 500.0).abs() < 1.0);
}

#[test]
fn measured_layout_drives_picking_drag_and_one_undo_unit() {
    use pg_interaction::{ToolOutcome, tool::hit_test};
    use pg_model::{Point2D, TransactionId};
    let mut state = test_state();
    // This test checks collision push semantics, not snapping.
    state.tool.set_snap_settings(pg_interaction::SnapSettings {
        enabled: false,
        ..Default::default()
    });
    let point = |x| Point2D::from_f64(x, 5.);
    for x in [0., 100.] {
        state.create_node(
            pg_model::KindId::from_u128(1),
            pg_model::Transform2D::at(x, 0., 160., 100.),
            None,
        );
    }
    let layout = crate::canvas_view::canvas_layout(&state, |_| (0., 18.));
    let a = hit_test(&layout, point(5.)).unwrap();
    let b = hit_test(&layout, point(105.)).unwrap();
    assert!(hit_test(&layout, point(70.)).is_none());
    state
        .tool
        .pointer_down(&layout, &mut state.selection, point(5.), false);
    let ToolOutcome::PreviewTransform(first) = state.tool.pointer_move(point(55.)) else {
        panic!()
    };
    assert_eq!(first.len(), 1);
    let ToolOutcome::PreviewTransform(preview) = state.tool.pointer_move(point(80.)) else {
        panic!()
    };
    assert_eq!(preview.len(), 2);
    state.preview_transforms = preview.into_iter().collect();
    let visual = crate::canvas_view::canvas_layout(&state, |_| (0., 18.));
    assert_eq!(
        visual.nodes().get(b).unwrap().transform.position.x.to_f64(),
        115.
    );
    let ToolOutcome::Commands(commands) = state.tool.pointer_up(
        &state.document,
        &mut state.selection,
        point(80.),
        state.actor,
        TransactionId::new(),
        &mut 0,
    ) else {
        panic!()
    };
    state.commit_commands(commands);
    let check = |state: &AppState, x, y| {
        for (id, expected) in [(a, x), (b, y)] {
            let t = state.document.nodes().get(id).unwrap().transform;
            assert_eq!(t.position.x.to_f64(), expected);
            assert_eq!(t.size.width.to_f64(), 160.);
        }
    };
    check(&state, 75., 115.);
    assert!(state.undo());
    check(&state, 0., 100.);
    assert!(state.redo());
    check(&state, 75., 115.);
}

#[test]
fn wide_text_is_pickable_and_cancel_discards_preview() {
    use pg_model::Point2D;
    let mut state = test_state();
    state.paste_plain_text("wide label");
    let layout = crate::canvas_view::canvas_layout(&state, |s| {
        assert_eq!(s, "wide label");
        (300., 18.)
    });
    let pos = Point2D::from_f64(200., 0.);
    let id = pg_interaction::tool::hit_test(&layout, pos).unwrap();
    let before = state.document.nodes().get(id).unwrap().transform;
    state
        .tool
        .pointer_down(&layout, &mut state.selection, pos, false);
    let pg_interaction::ToolOutcome::PreviewTransform(preview) =
        state.tool.pointer_move(Point2D::from_f64(255., 0.))
    else {
        panic!()
    };
    state.preview_transforms = preview.into_iter().collect();
    state.cancel_drag();
    assert!(!state.tool.is_dragging());
    assert!(state.preview_transforms.is_empty());
    assert_eq!(state.document.nodes().get(id).unwrap().transform, before);
}

#[path = "wire_tests.rs"]
mod wire_tests;

#[test]
fn created_shape_is_visually_centered_after_pan_zoom_and_docking() {
    use pg_model::{Fixed, Point2D, Size2D};
    let mut state = test_state();
    state.set_canvas_origin(248., 64.);
    state.set_viewport(960., 640.);
    state.camera.center = Point2D::from_f64(-430., 250.);
    state.camera.set_scale(Fixed::from_f64(2.));
    let at = state.screen_to_world(588., 294.);
    state.create_default_shape_at(at);
    let doc = crate::canvas_view::canvas_layout(&state, |_| (0., 18.));
    let bounds = doc.spatial().bounds_of(doc.roots()[0]).unwrap().rect;
    let pixel = state
        .camera
        .world_to_screen(bounds.center(), Size2D::from_f64(960., 640.));
    assert_eq!(pixel, Point2D::from_f64(340., 230.));
}

#[test]
fn ellipse_tool_responds_to_one_click() {
    let mut s = test_state();
    s.set_create_kind(CreateKind::Ellipse);
    let at = pg_model::Point2D::from_f64(95., -48.);
    s.begin_create(at, 1);
    s.finish_create_drag(at);
    assert_eq!(s.document.nodes().len(), 1);
    let id = s.document.roots()[0];
    let doc = crate::canvas_view::canvas_layout(&s, |_| (0., 18.));
    assert_eq!(doc.spatial().bounds_of(id).unwrap().rect.center(), at);
    assert_eq!(
        doc.nodes().get(id).unwrap().kind,
        pg_model::KindId::from_u128(2)
    );
}

#[test]
fn grouping_snap_and_style_survive_undo_and_reload() {
    use pg_model::{AttrValue, NodeId, NodeStyle, ResolvedCommand};

    let mut state = test_state();
    state.tool.set_snap_settings(pg_interaction::SnapSettings {
        enabled: false,
        ..Default::default()
    });
    let a = state.create_node(
        pg_model::KindId::from_u128(1),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    let b = state.create_node(
        pg_model::KindId::from_u128(1),
        pg_model::Transform2D::at(400.0, 100.0, 160.0, 100.0),
        None,
    );

    // Group two nodes, then verify they keep their visual positions.
    state.selection.set(vec![a, b]);
    state.run_action(pg_interaction::action_names::GROUP);
    let group = state
        .selection
        .ids()
        .find(|&id| pg_model::is_group_id(&state.document, id))
        .expect("a group container should be selected");
    assert_eq!(
        pg_model::group_members(&state.document, group)
            .unwrap()
            .len(),
        2
    );
    let a_before = pg_model::visual_rect(a, state.document.nodes()).unwrap();

    // Editing the style is undoable and survives a binary round trip.
    let style = NodeStyle {
        fill: Some(pg_model::Color::rgba(12, 34, 56, 255)),
        corner_radius: 9,
        ..NodeStyle::default()
    };
    state.submit_payload(ResolvedCommand::SetAttribute {
        target: pg_model::AttributeTarget::Node(a),
        key: pg_model::STYLE_KEY.into(),
        value: AttrValue::Str(style.to_json()),
    });
    let bytes = state.document.to_bytes().unwrap();
    let restored = pg_model::Document::from_bytes(&bytes).unwrap();
    let a_id: NodeId = a;
    assert_eq!(
        pg_model::NodeStyle::from_attributes(&restored.nodes().get(a_id).unwrap().attributes),
        Some(style)
    );

    // Undo style, then undo grouping; node a keeps its authored position.
    state.undo();
    state.undo();
    assert!(!state.document.nodes().contains(group));
    assert!(
        (pg_model::visual_rect(a, state.document.nodes())
            .unwrap()
            .center()
            .x
            - a_before.center().x)
            .to_f64()
            .abs()
            < 0.001
    );
}
