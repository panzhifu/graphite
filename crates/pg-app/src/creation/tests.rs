use crate::{
    app_state::{CreateKind, tests::test_state},
    canvas_view::canvas_layout,
    creation::{EmptyClick, preview},
};
use pg_model::ResolvedCommand as Cmd;
use pg_model::*;

#[test]
fn text_created_inside_group_becomes_a_structural_child() {
    let mut state = test_state();
    let group = NodeId::new();
    let group_transform = Transform2D::at(100., 80., 260., 180.);
    state.submit_payloads(vec![
        Cmd::AddNode {
            id: group,
            kind: pg_model::GROUP_KIND,
            parent: None,
            position: 0,
            transform: group_transform,
        },
        Cmd::ResizeNode {
            id: group,
            transform: group_transform,
            mode: SizeAdjust::Manual,
        },
    ]);
    let center = Point2D::from_f64(180., 140.);
    let child =
        state.create_measured_grouped(KindId::from_u128(crate::node_registry::TEXT), center, group);
    assert_eq!(
        state.document.nodes().get(child).unwrap().parent,
        Some(group)
    );
    assert!(
        pg_model::group_members(&state.document, group)
            .unwrap()
            .contains(&child)
    );
    assert_eq!(
        state.document.edges().len(),
        0,
        "groups use structure, not graph edges"
    );
    assert_eq!(
        state
            .document
            .spatial()
            .bounds_of(child)
            .unwrap()
            .rect
            .center(),
        center
    );
    let local = state
        .document
        .nodes()
        .get(child)
        .unwrap()
        .transform
        .position;
    assert!(
        local.x.raw() > 0 && local.y.raw() > 0,
        "child transform is group-local"
    );

    let moved = Vector2D::from_f64(50., -30.);
    let mut group_next = state.document.nodes().get(group).unwrap().transform;
    group_next.position = group_next.position + moved;
    state.submit_payload(Cmd::SetTransform {
        id: group,
        transform: group_next,
    });
    assert_eq!(
        state
            .document
            .spatial()
            .bounds_of(child)
            .unwrap()
            .rect
            .center(),
        center + moved
    );
    assert_eq!(
        state.document.nodes().get(child).unwrap().parent,
        Some(group)
    );

    let restored = pg_model::Document::from_bytes(&state.document.to_bytes().unwrap()).unwrap();
    assert_eq!(restored.nodes().get(child).unwrap().parent, Some(group));
    assert!(
        pg_model::group_members(&restored, group)
            .unwrap()
            .contains(&child)
    );
}

#[test]
fn group_child_creation_and_fit_undo_as_one_step() {
    let mut state = test_state();
    let group = NodeId::new();
    let group_transform = Transform2D::at(100., 80., 80., 60.);
    state.submit_payloads(vec![
        Cmd::AddNode {
            id: group,
            kind: pg_model::GROUP_KIND,
            parent: None,
            position: 0,
            transform: group_transform,
        },
        Cmd::ResizeNode {
            id: group,
            transform: group_transform,
            mode: SizeAdjust::Manual,
        },
    ]);
    let before = state.document.nodes().get(group).unwrap().transform;
    let child = state.create_measured_grouped(
        KindId::from_u128(crate::node_registry::TEXT),
        Point2D::from_f64(350., 240.),
        group,
    );
    assert_ne!(state.document.nodes().get(group).unwrap().transform, before);
    assert!(state.undo());
    assert!(!state.document.nodes().contains(child));
    assert!(
        !state
            .document
            .nodes()
            .get(group)
            .unwrap()
            .children
            .contains(&child)
    );
    assert_eq!(state.document.nodes().get(group).unwrap().transform, before);
    assert!(state.redo());
    assert_eq!(
        state.document.nodes().get(child).unwrap().parent,
        Some(group)
    );
}

#[test]
fn media_placement_preserves_ports_and_undoes_the_whole_node() {
    let mut state = test_state();
    let kind = KindId::from_u128(crate::node_registry::MEDIA_VIDEO);
    let center = Point2D::from_f64(100., 50.);
    let id = state.create_media_node(kind, "clip", "video/mp4", center, Some("cover"));
    let tree = pg_model::build_render_tree(&state.document, &state.plugins);
    assert!(matches!(&tree.get(id).unwrap().descriptor,
        pg_model::RenderDescriptor::Video { asset_hash, mime, poster_hash }
        if asset_hash == "clip" && mime == "video/mp4" && poster_hash == "cover"
    ));
    assert_eq!(tree.get(id).unwrap().world_bounds.center(), center);
    assert_eq!(
        state.document.nodes().get(id).unwrap().ports(),
        crate::seed::ports_for_kind(kind).unwrap()
    );
    assert!(state.undo());
    assert!(!state.document.nodes().contains(id));
    assert!(state.redo());
    assert_eq!(state.document.nodes().get(id).unwrap().kind, kind);
}

#[test]
fn reverse_drag_matches_preview_and_undo_removes_whole_creation() {
    let mut s = test_state();
    s.set_create_kind(CreateKind::Rect);
    let start = Point2D::from_f64(300., 250.);
    let end = Point2D::from_f64(105., 140.);
    s.begin_create(start, 1);
    s.cursor_world = (105., 140.);
    let expected = preview(&s).unwrap().0;
    assert_eq!(expected, Rect::new(end, Size2D::from_f64(195., 110.)));
    s.finish_create_drag(end);
    let id = s.selection.anchor().unwrap();
    let layout = canvas_layout(&s, |_, _| (0., 18.));
    assert_eq!(layout.spatial().bounds_of(id).unwrap().rect, expected);
    assert!(s.undo());
    assert!(s.document.nodes().is_empty());
    assert!(s.redo());
    assert_eq!(s.document.spatial().bounds_of(id).unwrap().rect, expected);
}

#[test]
fn empty_double_click_tolerates_jitter_but_not_drags_or_tab_changes() {
    let mut clicks = EmptyClick::default();
    let doc = pg_model::DocumentId::new();
    let p = Point2D::from_f64(200., 120.);
    let q = Point2D::from_f64(206., 124.);
    let now = std::time::Instant::now();
    let later = now + std::time::Duration::from_millis(300);
    assert!(!clicks.press(doc, p, 1, now));
    clicks.moved(q);
    assert!(clicks.press(doc, q, 1, later));
    assert!(!clicks.press(doc, p, 1, later));
    clicks.moved(Point2D::ORIGIN);
    assert!(!clicks.press(doc, p, 2, later));
    assert!(!clicks.press(pg_model::DocumentId::new(), q, 2, later));
    clicks.clear();
    assert!(!clicks.press(doc, p, 1, now));
    assert!(!clicks.press(doc, p, 1, now + std::time::Duration::from_secs(1)));
}

#[test]
fn keyboard_card_uses_live_pointer_after_pan_zoom_and_docking() {
    let mut s = test_state();
    s.set_canvas_origin(210., 70.);
    s.set_viewport(800., 600.);
    s.camera.center = Point2D::from_f64(-150., -90.);
    s.camera.set_scale(Fixed::from_f64(1.25));
    let expected = s.screen_to_world(550., 285.);
    let camera = s.camera.clone();
    s.cursor_world = (999., -333.);
    for _ in 0..2 {
        let center = s.screen_to_world(550., 285.);
        let id = s.create_kind_at(KindId::from_u128(crate::node_registry::NOTE), center);
        let layout = canvas_layout(&s, |_, _| (0., 18.));
        assert_eq!(
            layout.spatial().bounds_of(id).unwrap().rect.center(),
            expected
        );
        assert_eq!(s.camera, camera);
    }
}

#[test]
fn every_quick_create_item_is_visible_and_pickable_at_the_click() {
    let mut state = test_state();
    let center = Point2D::from_f64(-22., -55.);
    for entry in crate::node_registry::NodeKindRegistry::creatable() {
        let id = state.create_measured(entry.kind(), center, |_| (36., 18.));
        let layout = canvas_layout(&state, |_, _| (36., 18.));
        let tree = pg_model::build_render_tree_for_camera(
            &layout,
            &state.plugins,
            &state.camera,
            Size2D::from_f64(800., 600.),
        );
        assert!(
            tree.visible().any(|n| n.id == id),
            "missing kind {}",
            entry.id
        );
        assert_eq!(tree.get(id).unwrap().world_bounds.center(), center);
        assert_eq!(pg_interaction::tool::hit_test(&layout, center), Some(id));
        assert!(state.undo());
    }
}

#[test]
fn mindmap_branch_survives_history_and_reload() {
    use pg_model::mindmap::{Direction, navigate, parent};
    let mut state = test_state();
    let kind = KindId::from_u128(crate::node_registry::RECT);
    let root = state.create_kind_at(kind, Point2D::ORIGIN);
    assert_eq!(state.create_sibling_node(root, kind), None);
    let first = state.create_child_node(root, kind).unwrap();
    let leaf = state.create_child_node(first, kind).unwrap();
    let second = state.create_sibling_node(first, kind).unwrap();
    let bounds = |id| state.document.spatial().bounds_of(id).unwrap().rect;
    assert!(bounds(first).max().y < bounds(second).min().y);
    assert_eq!(parent(&state.document, second), Some(root));
    assert!(state.undo());
    assert!(!state.document.nodes().contains(second));
    assert!(state.document.nodes().contains(leaf));
    assert!(state.redo());
    let doc = pg_model::Document::from_bytes(&state.document.to_bytes().unwrap()).unwrap();
    assert_eq!(navigate(&doc, first, Direction::Down), Some(second));
    assert_eq!(navigate(&doc, second, Direction::Up), Some(first));
    assert_eq!(navigate(&doc, first, Direction::Right), Some(leaf));
    assert_eq!(parent(&doc, leaf), Some(first));
    assert_eq!(parent(&doc, second), Some(root));
}

#[test]
fn ordinary_wires_are_not_mindmap_branches() {
    let mut state = test_state();
    let kind = KindId::from_u128(crate::node_registry::RECT);
    let root = state.create_kind_at(kind, Point2D::ORIGIN);
    let target = state.create_kind_at(kind, Point2D::from_f64(500., 0.));
    state.submit_payload(Cmd::AddEdge {
        id: EdgeId::new(),
        kind,
        source: root,
        target,
    });
    assert_eq!(state.create_sibling_node(target, kind), None);
    assert_eq!(state.create_child_node(NodeId::new(), kind), None);
}

#[test]
fn project_reopens_with_fold_and_child_creation_expands_in_one_edit() {
    use pg_model::NodeFlags;

    let mut state = test_state();
    state.create_project("Folded mind map").unwrap();
    let project = state.project_id.unwrap();
    let kind = KindId::from_u128(crate::node_registry::RECT);
    let root = state.create_kind_at(kind, Point2D::from_f64(4000., 100.));
    let child = state.create_child_node(root, kind).unwrap();
    state.submit_payload(Cmd::SetNodeFlag {
        id: root,
        flag: NodeFlags::BRANCH_COLLAPSED.bits(),
        enabled: true,
    });
    state.try_save_tab(state.active_tab_index()).unwrap();
    state.open_project(project).unwrap();
    assert!(state.document.is_branch_collapsed(root));
    assert!(state.document.is_branch_hidden(child));
    let new_child = state.create_child_node(root, kind).unwrap();
    assert!(state.document.is_node_visible(child));
    assert!(state.document.is_node_visible(new_child));
    assert!(state.undo());
    assert!(state.document.is_branch_collapsed(root));
    assert!(state.document.is_branch_hidden(child));
    assert!(!state.document.nodes().contains(new_child));
    assert!(state.redo());
    assert!(state.document.is_node_visible(new_child));
}
