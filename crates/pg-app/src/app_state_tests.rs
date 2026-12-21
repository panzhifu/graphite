use super::*;
use crate::pan_keys::PAN_SPEED;
use crate::pan_keys::PanKeys;
use pg_interaction::action_names;
use pg_storage::DocumentStore;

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
fn default_store_uses_an_on_disk_database() {
    let root = std::env::temp_dir().join(format!(
        "graphite-app-default-{}-{}",
        std::process::id(),
        pg_model::ProjectId::new()
    ));
    let state = AppState::new_with_config_dir(&root);

    assert_eq!(state.project_store.db_path(), root.join("graphite.db"));
    assert!(state.project_store.db_path().is_file());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn fork_for_split_pane_is_independent_and_uses_distinct_actor() {
    let mut original = test_state();
    original.new_tab();
    let original_id = original.engine.document().id;
    let original_actor = original.actor;

    let fork = original.fork_for_pane(pg_model::ActorId::from_u128(2));
    assert_eq!(
        fork.engine.document().id,
        original_id,
        "fork starts on the same canvas"
    );
    assert_ne!(fork.actor, original_actor, "panes use distinct actor ids");
    assert_eq!(fork.tab_count(), original.tab_count(), "tabs are shared");
    assert!(
        fork.selection.is_empty(),
        "transient selection is not shared"
    );

    // Editing one pane's live document does not mutate the other's.
    let before = original.engine.document().clone();
    let mut fork_mut = fork;
    fork_mut.create_default_shape_at(pg_model::Point2D::from_f64(10.0, 10.0));
    assert_eq!(
        *original.engine.document(),
        before,
        "forks own independent documents"
    );

    // With only one tab, a new scratch canvas gives the second pane its own
    // document instead of editing a clone of the same one.
    let mut single = test_state();
    single.open_scratch_canvas();
    assert_eq!(single.tab_count(), 2);
    assert_ne!(single.engine.document().id, original_id);
}

#[test]
fn tab_lifecycle_switches_and_closes() {
    let mut state = test_state();
    assert_eq!(state.tab_count(), 1);
    let first_id = state.engine.document().id;

    state.new_tab();
    assert_eq!(state.tab_count(), 2);
    assert_eq!(state.active_tab_index(), 1);
    let second_id = state.engine.document().id;
    assert_ne!(first_id, second_id);

    state.switch_tab(0);
    assert_eq!(state.active_tab_index(), 0);
    assert_eq!(state.engine.document().id, first_id);

    state.switch_tab(1);
    assert_eq!(state.engine.document().id, second_id);

    state.close_tab(1);
    assert_eq!(state.tab_count(), 1);
    assert_eq!(state.active_tab_index(), 0);
}

#[test]
fn project_create_and_open_round_trip() {
    let mut state = test_state();
    state.create_project("漫剧测试").unwrap();
    let project_id = state.project_id.unwrap();
    let canvas_id = state.engine.document().id;
    assert_eq!(state.tab_count(), 1);
    state.save();

    state.open_project(project_id).unwrap();
    assert_eq!(state.engine.document().id, canvas_id);
    assert_eq!(state.project.as_ref().unwrap().name, "漫剧测试");
}

#[test]
fn title_carries_document_identity() {
    let state = test_state();
    let id = state.engine.document().id.to_string();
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
    state.set_create_kind(CreateKind::Note);
    let before = state.engine.nodes().len();

    state.create_shape_at(pg_model::Point2D::from_f64(300.0, 120.0));
    assert_eq!(state.engine.nodes().len(), before + 1);
    let created = state
        .engine
        .roots()
        .last()
        .and_then(|id| state.engine.nodes().get(*id))
        .expect("the new shape is appended to the roots");
    assert_eq!(created.kind, pg_model::COMPOSITE_KIND);
    let expected = crate::node_registry::NodeKindRegistry::default_size_with(
        pg_model::COMPOSITE_KIND,
        state.plugins(),
    );
    assert_eq!(
        created.transform.position.x.to_f64(),
        300.0 - expected.width.to_f64() / 2.0
    );
    assert_eq!(
        created.transform.position.y.to_f64(),
        120.0 - expected.height.to_f64() / 2.0
    );
    assert_eq!(created.transform.size, expected);
}

#[test]
fn default_shape_can_be_created_without_arming_a_tool() {
    let mut state = test_state();
    // Deliberately leave create_kind at its default (None).
    assert_eq!(state.create_kind, CreateKind::None);
    let before = state.engine.nodes().len();

    state.create_default_shape_at(pg_model::Point2D::from_f64(200.0, 80.0));

    assert_eq!(state.engine.nodes().len(), before + 1);
    let created = state
        .engine
        .roots()
        .last()
        .and_then(|id| state.engine.nodes().get(*id))
        .expect("the new shape is appended to the roots");
    assert_eq!(created.kind, pg_model::COMPOSITE_KIND);
    assert_eq!(state.create_kind, CreateKind::None);
}

#[test]
fn double_click_in_creation_tool_places_one_shape() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Note);
    let before = state.engine.nodes().len();
    let pressed = pg_model::Point2D::from_f64(40.0, 50.0);

    for count in [1, 2] {
        state.begin_create(pressed, count);
        state.finish_create_drag(pressed);
    }
    assert_eq!(state.engine.nodes().len(), before + 1);
    assert!(state.create_start.is_none());
}

#[test]
fn the_create_click_threshold_is_measured_in_screen_pixels() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Note);
    let before = state.engine.nodes().len();
    let pressed = pg_model::Point2D::from_f64(0.0, 0.0);
    let barely_moved = pg_model::Point2D::from_f64(3.0, 0.0);

    state.begin_create(pressed, 1);
    assert!(state.creation_rect(barely_moved).is_none());
    state.finish_create_drag(barely_moved);
    assert_eq!(state.engine.nodes().len(), before + 1);
    state.camera.scale = pg_model::Fixed::from_f64(2.);
    state.begin_create(pressed, 1);
    assert!(state.creation_rect(barely_moved).is_some());
    state.finish_create_drag(barely_moved);
    assert_eq!(state.engine.nodes().len(), before + 2);
}

#[test]
fn copy_paste_and_undo_round_trip() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Note);
    state.create_shape_at(pg_model::Point2D::from_f64(0.0, 0.0));
    let original_id = *state.engine.roots().last().unwrap();
    state.selection.set(vec![original_id]);

    let payload = state.copy_selection().expect("copy");
    assert!(state.internal_clipboard.is_some());
    let before = state.engine.nodes().len();
    state.paste_payload(&payload).unwrap();
    assert_eq!(state.engine.nodes().len(), before + 1);
    let pasted = state.selection.ids().next().unwrap();
    assert_ne!(pasted, original_id);

    state.undo();
    assert_eq!(state.engine.nodes().len(), before);
}

#[test]
fn paste_plain_text_creates_a_node() {
    let mut state = test_state();
    let before = state.engine.nodes().len();
    state.paste_plain_text("hello");
    assert_eq!(state.engine.nodes().len(), before + 1);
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
    assert!(state.engine.nodes().len() >= 2);

    // Move the camera far away so nothing is visible.
    state.camera.center = pg_model::Point2D::from_f64(100000.0, 100000.0);
    state.camera.set_scale(pg_model::Fixed::ONE);
    let view_before = state
        .camera
        .visible_world_rect(pg_model::Size2D::from_f64(800.0, 600.0));
    let visible_before = state.engine.nodes().iter().any(|(_, n)| {
        view_before.intersects(pg_model::Rect::new(n.transform.position, n.transform.size))
    });
    assert!(!visible_before, "precondition: no node visible before fit");

    state.fit_to_content();

    let view = state
        .camera
        .visible_world_rect(pg_model::Size2D::from_f64(800.0, 600.0));
    let visible = state
        .engine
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
    let layout = crate::canvas_view::canvas_layout(&state, |_, _| (0., 18.));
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
    let visual = crate::canvas_view::canvas_layout(&state, |_, _| (0., 18.));
    assert_eq!(
        visual.nodes().get(b).unwrap().transform.position.x.to_f64(),
        115.
    );
    let ToolOutcome::Commands(commands) = state.tool.pointer_up(
        &state.engine,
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
            let t = state.engine.nodes().get(id).unwrap().transform;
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
    use pg_model::{KindId, Point2D, Transform2D};
    let mut state = test_state();
    let id = state.create_node(
        KindId::from_u128(crate::node_registry::IMAGE),
        Transform2D::at(-80., -20., 160., 40.),
        Some("wide label"),
    );
    let layout = crate::canvas_view::canvas_layout(&state, |s, _| {
        assert_eq!(s, "wide label");
        (300., 18.)
    });
    let pos = Point2D::from_f64(200., 0.);
    assert_eq!(pg_interaction::tool::hit_test(&layout, pos), Some(id));
    let before = state.engine.nodes().get(id).unwrap().transform;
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
    assert_eq!(state.engine.nodes().get(id).unwrap().transform, before);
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
    let doc = crate::canvas_view::canvas_layout(&state, |_, _| (0., 18.));
    let bounds = doc.spatial().bounds_of(doc.roots()[0]).unwrap().rect;
    let pixel = state
        .camera
        .world_to_screen(bounds.center(), Size2D::from_f64(960., 640.));
    assert_eq!(pixel, Point2D::from_f64(340., 230.));
}

#[test]
fn ellipse_tool_responds_to_one_click() {
    let mut s = test_state();
    s.set_create_kind(CreateKind::Note);
    let at = pg_model::Point2D::from_f64(95., -48.);
    s.begin_create(at, 1);
    s.finish_create_drag(at);
    assert_eq!(s.engine.nodes().len(), 1);
    let id = s.engine.roots()[0];
    let doc = crate::canvas_view::canvas_layout(&s, |_, _| (0., 18.));
    assert_eq!(doc.spatial().bounds_of(id).unwrap().rect.center(), at);
    assert_eq!(doc.nodes().get(id).unwrap().kind, pg_model::COMPOSITE_KIND);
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
        .find(|&id| pg_model::is_group_id(&state.engine, id))
        .expect("a group container should be selected");
    assert_eq!(
        pg_model::group_members(&state.engine, group).unwrap().len(),
        2
    );
    let a_before = pg_model::visual_rect(a, state.engine.nodes()).unwrap();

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
    let bytes = state.engine.to_bytes().unwrap();
    let restored = pg_model::Document::from_bytes(&bytes).unwrap();
    let a_id: NodeId = a;
    assert_eq!(
        pg_model::NodeStyle::from_attributes(&restored.nodes().get(a_id).unwrap().attributes),
        Some(style)
    );

    // Undo style, then undo grouping; node a keeps its authored position.
    state.undo();
    state.undo();
    assert!(!state.engine.nodes().contains(group));
    assert!(
        (pg_model::visual_rect(a, state.engine.nodes())
            .unwrap()
            .center()
            .x
            - a_before.center().x)
            .to_f64()
            .abs()
            < 0.001
    );
}

#[test]
fn grouped_media_retains_world_bounds_ports_and_render_descriptors() {
    use crate::{
        canvas_view::canvas_layout,
        node_registry::{MEDIA_AUDIO, MEDIA_VIDEO},
    };
    use pg_model::{KindId, Point2D, RenderDescriptor, build_render_tree};

    let mut state = test_state();
    let video = state.create_media_node(
        KindId::from_u128(MEDIA_VIDEO),
        "clip",
        "video/mp4",
        Point2D::from_f64(600., 450.),
        None,
    );
    let audio = state.create_kind_at(
        KindId::from_u128(MEDIA_AUDIO),
        Point2D::from_f64(960., 510.),
    );
    let bounds = |doc: &Document, id| doc.spatial().bounds_of(id).unwrap().rect;
    let before = [video, audio].map(|id| bounds(&state.engine, id));
    state.selection.set([video, audio]);
    state.run_action(action_names::GROUP);
    let group = state
        .selection
        .ids()
        .find(|&id| pg_model::is_group_id(&state.engine, id))
        .unwrap();
    let layout = canvas_layout(&state, |_, _| (0., 18.));
    let tree = build_render_tree(&layout, state.plugins());
    assert_eq!([video, audio].map(|id| bounds(&layout, id)), before);
    assert_eq!(tree.get(video).unwrap().world_bounds, before[0]);
    assert_eq!(tree.get(audio).unwrap().world_bounds, before[1]);
    assert!(bounds(&layout, group).contains(before[0].min()));
    assert!(bounds(&layout, group).contains(before[1].max()));
    assert!(layout.nodes().get(group).unwrap().ports().is_empty());
    assert!(layout.nodes().get(video).unwrap().ports().is_empty());
    assert!(matches!(
        tree.get(video).unwrap().descriptor,
        RenderDescriptor::Video { .. }
    ));
    assert!(matches!(
        tree.get(audio).unwrap().descriptor,
        RenderDescriptor::Audio { .. }
    ));
    assert!(matches!(
        tree.get(group).unwrap().descriptor,
        RenderDescriptor::Rect { .. }
    ));
    assert!(state.undo());
    assert!(!state.engine.nodes().contains(group));
    assert_eq!([video, audio].map(|id| bounds(&state.engine, id)), before);
}

#[test]
fn configured_snapping_tracks_zoom_and_survives_a_canvas_reset() {
    use crate::node_registry::IMAGE;
    use pg_interaction::ToolOutcome;
    use pg_model::{KindId, Point2D};
    let mut state = test_state();
    let editor = pg_config::EditorConfig {
        collision_strategy: "none".into(),
        smart_snap: true,
        snap_threshold_px: 6,
        ..Default::default()
    };
    state.configure_editor(&editor);
    state.close_tab(0);
    let id = state.create_kind_at(KindId::from_u128(IMAGE), Point2D::ORIGIN);
    state.create_kind_at(KindId::from_u128(IMAGE), Point2D::from_f64(260., 0.));
    let layout = state.engine.document().clone();
    let drag = |state: &mut AppState, dx| {
        state.tool_pointer_down(&layout, Point2D::ORIGIN, false);
        let result = state.tool.pointer_move(Point2D::from_f64(dx, 0.));
        let (ToolOutcome::PreviewTransform(transforms)
        | ToolOutcome::PreviewSnapped { transforms, .. }) = result
        else {
            panic!("expected a live drag preview")
        };
        let (_, t) = transforms.iter().find(|(node, _)| *node == id).unwrap();
        t.position.x.to_f64() + 80.
    };
    assert_eq!(drag(&mut state, 96.), 100.);
    assert!(!state.tool.snap_guides().is_empty());
    state.cancel_drag();
    assert!(state.tool.snap_guides().is_empty());
    state.zoom(2.);
    assert_eq!(drag(&mut state, 96.), 96.);
    state.cancel_drag();
    state.configure_editor(&pg_config::EditorConfig {
        smart_snap: false,
        ..editor
    });
    assert_eq!(drag(&mut state, 99.), 99.);
    assert!(state.tool.snap_guides().is_empty());
    state.cancel_drag();
    assert_eq!(drag(&mut state, 150.), 150.);
}

#[test]
fn moving_a_group_and_refitting_one_member_preserves_other_members() {
    use crate::node_registry::IMAGE;
    use pg_model::{KindId, Point2D, ResolvedCommand, Vector2D};
    let mut state = test_state();
    let a = state.create_kind_at(KindId::from_u128(IMAGE), Point2D::from_f64(100., 200.));
    let b = state.create_kind_at(KindId::from_u128(IMAGE), Point2D::from_f64(400., 300.));
    state.selection.set([a, b]);
    state.run_action(action_names::GROUP);
    let group = state.selection.anchor().unwrap();
    let world = |doc: &Document, id| doc.spatial().bounds_of(id).unwrap().rect;
    let before = [a, b].map(|id| world(&state.engine, id));
    assert_eq!(
        pg_interaction::tool::hit_test(&state.engine, before[0].center()),
        Some(a)
    );
    let moved = |state: &AppState, id, delta| {
        let mut transform = state.engine.nodes().get(id).unwrap().transform;
        transform.position = transform.position + delta;
        ResolvedCommand::SetTransform { id, transform }
    };
    let pan = Vector2D::from_f64(60., -55.);
    state.submit_payload(moved(&state, group, pan));
    assert_eq!(
        [a, b].map(|id| world(&state.engine, id)),
        before.map(|r| r.translate(pan))
    );
    assert!(state.undo());
    assert_eq!([a, b].map(|id| world(&state.engine, id)), before);

    let drag = Vector2D::from_f64(-135., -25.);
    state.submit_payload(moved(&state, a, drag));
    let expected = [before[0].translate(drag), before[1]];
    assert_eq!([a, b].map(|id| world(&state.engine, id)), expected);
    assert_eq!(
        world(&state.engine, group),
        expected[0]
            .union(expected[1])
            .inflate(pg_model::Fixed::from_f64(pg_model::DEFAULT_PADDING))
    );
    assert!(state.undo());
    assert_eq!([a, b].map(|id| world(&state.engine, id)), before);
    assert!(state.redo());
    state.run_action(action_names::UNGROUP);
    assert!(!state.engine.nodes().contains(group));
    assert_eq!([a, b].map(|id| world(&state.engine, id)), expected);
}

#[test]
fn create_child_node_links_parent_to_child_in_one_undo_step() {
    let mut state = test_state();
    let parent = state.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    state.selection.select(parent);
    let nodes_before = state.engine.nodes().len();
    let edges_before = state.engine.edges().len();

    let child = state
        .create_child_node(
            parent,
            pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        )
        .expect("child should be created");

    assert_eq!(state.engine.nodes().len(), nodes_before + 1);
    assert_eq!(state.engine.edges().len(), edges_before + 1);
    assert_eq!(state.selection.anchor(), Some(child));

    let child_node = state.engine.nodes().get(child).unwrap();
    let parent_node = state.engine.nodes().get(parent).unwrap();
    assert!(
        child_node.transform.position.x > parent_node.transform.position.x,
        "child must be placed to the right of its parent"
    );

    let edge = state
        .engine
        .edges()
        .iter()
        .map(|(_, edge)| edge)
        .find(|edge| edge.source == parent && edge.target == child)
        .expect("an edge must connect parent to child");
    assert!(!edge.flags.contains(pg_model::EdgeFlags::HIDDEN));

    assert!(state.undo(), "creation and edge must undo in one step");
    assert!(!state.engine.nodes().contains(child));
    assert_eq!(state.engine.edges().len(), edges_before);
}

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

#[test]
fn node_text_replacement_uses_fresh_crdt_ids() {
    let mut state = test_state();
    let node = state.create_node(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Transform2D::at(100.0, 100.0, 160.0, 100.0),
        None,
    );
    assert!(state.engine.text_of(node).is_empty());

    state.set_node_text(node, "思维导图节点");
    assert_eq!(state.engine.text_of(node), "思维导图节点");

    state.set_node_text(node, "新文本");
    assert_eq!(state.engine.text_of(node), "新文本");

    state.set_node_text(node, "");
    assert!(state.engine.text_of(node).is_empty());

    assert!(state.undo());
    assert_eq!(state.engine.text_of(node), "新文本");
    assert!(state.undo());
    assert_eq!(state.engine.text_of(node), "思维导图节点");
    assert!(state.undo());
    assert!(state.engine.text_of(node).is_empty());

    for expected in ["思维导图节点", "新文本", ""] {
        assert!(state.redo());
        assert_eq!(state.engine.text_of(node), expected);
    }
    assert!(!state.redo());
    assert!(state.undo());
    state.set_node_text(node, "新分支");
    assert!(!state.redo());
    assert_eq!(state.engine.text_of(node), "新分支");
}
