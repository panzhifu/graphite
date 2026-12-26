use crate::{
    app_state::{CreateKind, tests::test_state},
    canvas_view::canvas_layout,
    creation::{EmptyClick, preview},
};
use graphite_notes::{BlockKind, COMPOSITE_KIND, SIMPLE_NOTE_KIND, blocks_of};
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
    let child = state.create_measured_grouped(
        KindId::from_u128(crate::node_registry::IMAGE),
        center,
        group,
    );
    assert_eq!(state.engine.nodes().get(child).unwrap().parent, Some(group));
    assert!(
        pg_model::group_members(&state.engine, group)
            .unwrap()
            .contains(&child)
    );
    assert_eq!(
        state.engine.edges().len(),
        0,
        "groups use structure, not graph edges"
    );
    assert_eq!(
        state
            .engine
            .spatial()
            .bounds_of(child)
            .unwrap()
            .rect
            .center(),
        center
    );
    let local = state.engine.nodes().get(child).unwrap().transform.position;
    assert!(
        local.x.raw() > 0 && local.y.raw() > 0,
        "child transform is group-local"
    );

    let moved = Vector2D::from_f64(50., -30.);
    let mut group_next = state.engine.nodes().get(group).unwrap().transform;
    group_next.position = group_next.position + moved;
    state.submit_payload(Cmd::SetTransform {
        id: group,
        transform: group_next,
    });
    assert_eq!(
        state
            .engine
            .spatial()
            .bounds_of(child)
            .unwrap()
            .rect
            .center(),
        center + moved
    );
    assert_eq!(state.engine.nodes().get(child).unwrap().parent, Some(group));

    let restored = pg_model::Document::from_bytes(&state.engine.to_bytes().unwrap()).unwrap();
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
    let before = state.engine.nodes().get(group).unwrap().transform;
    let child = state.create_measured_grouped(
        KindId::from_u128(crate::node_registry::IMAGE),
        Point2D::from_f64(350., 240.),
        group,
    );
    assert_ne!(state.engine.nodes().get(group).unwrap().transform, before);
    assert!(state.undo());
    assert!(!state.engine.nodes().contains(child));
    assert!(
        !state
            .engine
            .nodes()
            .get(group)
            .unwrap()
            .children
            .contains(&child)
    );
    assert_eq!(state.engine.nodes().get(group).unwrap().transform, before);
    assert!(state.redo());
    assert_eq!(state.engine.nodes().get(child).unwrap().parent, Some(group));
}

#[test]
fn media_placement_preserves_ports_and_undoes_the_whole_node() {
    let mut state = test_state();
    let kind = KindId::from_u128(crate::node_registry::MEDIA_VIDEO);
    let center = Point2D::from_f64(100., 50.);
    let id = state.create_media_node(kind, "clip", "video/mp4", center, Some("cover"));
    let tree = pg_model::build_render_tree(&state.engine, state.plugins());
    assert!(matches!(&tree.get(id).unwrap().descriptor,
        pg_model::RenderDescriptor::Video { asset_hash, mime, poster_hash }
        if asset_hash == "clip" && mime == "video/mp4" && poster_hash == "cover"
    ));
    assert_eq!(tree.get(id).unwrap().world_bounds.center(), center);
    assert_eq!(
        state.engine.nodes().get(id).unwrap().ports(),
        crate::seed::ports_for_kind(kind, state.plugins()).unwrap()
    );
    assert!(state.undo());
    assert!(!state.engine.nodes().contains(id));
    assert!(state.redo());
    assert_eq!(state.engine.nodes().get(id).unwrap().kind, kind);
}

#[test]
fn reverse_drag_matches_preview_and_undo_removes_whole_creation() {
    let mut s = test_state();
    s.set_create_kind(CreateKind::Note);
    let start = Point2D::from_f64(700., 600.);
    let end = Point2D::from_f64(300., 100.);
    s.begin_create(start, 1);
    s.cursor_world = (300., 100.);
    let expected = preview(&s).unwrap().0;
    assert_eq!(expected, Rect::new(end, Size2D::from_f64(400., 500.)));
    s.finish_create_drag(end);
    let id = s.selection.anchor().unwrap();
    let layout = canvas_layout(&s, |_, _| (0., 18.));
    assert_eq!(layout.spatial().bounds_of(id).unwrap().rect, expected);
    assert!(s.undo());
    assert!(s.engine.nodes().is_empty());
    assert!(s.redo());
    assert_eq!(s.engine.spatial().bounds_of(id).unwrap().rect, expected);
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
        let id = s.create_kind_at(graphite_notes::COMPOSITE_KIND, center);
        let layout = canvas_layout(&s, |_, _| (0., 18.));
        assert_eq!(
            layout.spatial().bounds_of(id).unwrap().rect.center(),
            expected
        );
        assert_eq!(s.camera, camera);
    }
}

#[test]
fn double_click_in_creation_tool_places_one_shape() {
    let mut state = test_state();
    state.set_create_kind(CreateKind::Note);
    let before = state.engine.nodes().len();
    let pressed = Point2D::from_f64(40.0, 50.0);

    for count in [1, 2] {
        state.begin_create(pressed, count);
        state.finish_create_drag(pressed);
    }
    assert_eq!(state.engine.nodes().len(), before + 1);
    assert!(state.create_start.is_none());
}

#[test]
fn default_creation_paths_produce_simple_notes_without_composite_blocks() {
    use crate::app_state::CreateKind;

    let mut state = test_state();
    state.create_default_shape_at(Point2D::from_f64(100., 100.));
    let click_id = *state.engine.roots().last().unwrap();
    let click = state.engine.nodes().get(click_id).unwrap();
    assert_eq!(click.kind, SIMPLE_NOTE_KIND);
    assert_eq!(graphite_notes::title(click).as_deref(), Some(""));
    assert_eq!(
        click.transform.size,
        crate::node_registry::NodeKindRegistry::default_size_with(
            KindId::from_u128(crate::node_registry::SIMPLE_NOTE),
            state.plugins()
        )
    );

    state.set_create_kind(CreateKind::Note);
    state.create_shape_at(Point2D::from_f64(300., 100.));
    let note_id = *state.engine.roots().last().unwrap();
    let note = state.engine.nodes().get(note_id).unwrap();
    assert_eq!(note.kind, SIMPLE_NOTE_KIND);
    assert_eq!(graphite_notes::title(note).as_deref(), Some(""));

    let parent = state.create_kind_at(
        KindId::from_u128(crate::node_registry::SIMPLE_NOTE),
        Point2D::ORIGIN,
    );
    let child = state
        .create_child_node(parent, KindId::from_u128(crate::node_registry::SIMPLE_NOTE))
        .unwrap();
    let child_node = state.engine.nodes().get(child).unwrap();
    assert_eq!(child_node.kind, SIMPLE_NOTE_KIND);
    assert_eq!(graphite_notes::title(child_node).as_deref(), Some(""));
}

#[test]
fn explicit_composite_child_creation_still_writes_default_blocks() {
    let mut state = test_state();
    let root = state.create_kind_at(SIMPLE_NOTE_KIND, Point2D::ORIGIN);
    let composite = state.create_child_node(root, COMPOSITE_KIND).unwrap();
    let node = state.engine.nodes().get(composite).unwrap();
    assert_eq!(node.kind, COMPOSITE_KIND);
    let blocks = blocks_of(node).expect("composite child keeps default blocks");
    assert_eq!(node.content.version, graphite_notes::NOTE_VERSION);
    assert_eq!(blocks.blocks.len(), 2);
    assert_eq!(blocks.blocks[0].kind, BlockKind::Paragraph);
    assert_eq!(blocks.blocks[1].kind, BlockKind::Formula);
}

#[test]
fn every_quick_create_item_is_visible_and_pickable_at_the_click() {
    let mut state = test_state();
    let center = Point2D::from_f64(-22., -55.);
    for entry in crate::node_registry::NodeKindRegistry::creatable() {
        let id = if entry.id == crate::node_registry::EMPLOYEE {
            state
                .create_employee_reference("GH-9876".parse().unwrap(), center)
                .unwrap()
        } else {
            state.create_measured(entry.kind(), center, |_| (36., 18.))
        };
        let layout = canvas_layout(&state, |_, _| (36., 18.));
        let tree = pg_model::build_render_tree_for_camera(
            &layout,
            state.plugins(),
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
    use crate::mindmap::{Direction, navigate, parent};
    let mut state = test_state();
    let kind = KindId::from_u128(crate::node_registry::IMAGE);
    let root = state.create_kind_at(kind, Point2D::ORIGIN);
    assert_eq!(state.create_sibling_node(root, kind), None);
    let first = state.create_child_node(root, kind).unwrap();
    let leaf = state.create_child_node(first, kind).unwrap();
    let second = state.create_sibling_node(first, kind).unwrap();
    let bounds = |id| state.engine.spatial().bounds_of(id).unwrap().rect;
    assert!(bounds(first).max().y < bounds(second).min().y);
    assert_eq!(parent(&state.engine, second), Some(root));
    assert!(state.undo());
    assert!(!state.engine.nodes().contains(second));
    assert!(state.engine.nodes().contains(leaf));
    assert!(state.redo());
    let doc = pg_model::Document::from_bytes(&state.engine.to_bytes().unwrap()).unwrap();
    assert_eq!(navigate(&doc, first, Direction::Down), Some(second));
    assert_eq!(navigate(&doc, second, Direction::Up), Some(first));
    assert_eq!(navigate(&doc, first, Direction::Right), Some(leaf));
    assert_eq!(parent(&doc, leaf), Some(first));
    assert_eq!(parent(&doc, second), Some(root));
}

#[test]
fn ordinary_wires_are_not_mindmap_branches() {
    let mut state = test_state();
    let kind = KindId::from_u128(crate::node_registry::IMAGE);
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
    let mut state = test_state();
    state.create_project("Folded mind map").unwrap();
    let project = state.project_id.unwrap();
    let kind = KindId::from_u128(crate::node_registry::IMAGE);
    let root = state.create_kind_at(kind, Point2D::from_f64(4000., 100.));
    let child = state.create_child_node(root, kind).unwrap();
    state.submit_payload(Cmd::SetNodeFlag {
        id: root,
        flag: crate::mindmap::BRANCH_COLLAPSED.bits(),
        enabled: true,
    });
    state.try_save_tab(state.active_tab_index()).unwrap();
    state.open_project(project).unwrap();
    assert!(state.engine.visibility().collapsed.contains(&root));
    assert!(state.engine.visibility().hidden.contains(&child));
    let new_child = state.create_child_node(root, kind).unwrap();
    assert!(state.engine.is_node_visible(child));
    assert!(state.engine.is_node_visible(new_child));
    assert!(state.undo());
    assert!(state.engine.visibility().collapsed.contains(&root));
    assert!(state.engine.visibility().hidden.contains(&child));
    assert!(!state.engine.nodes().contains(new_child));
    assert!(state.redo());
    assert!(state.engine.is_node_visible(new_child));
}

#[test]
fn company_cards_keep_their_payloads_across_project_reload() {
    use crate::node_registry::{DOCUMENT, TASK};
    use graphite_company_model::{CompanyContent, TEXT_CARD};
    let mut state = test_state();
    state.create_project("公司卡片").unwrap();
    let mut ids = Vec::new();
    for (template, key, initial) in [
        (TASK, "task.title", "新任务"),
        (DOCUMENT, "document.title", "新文档"),
    ] {
        let id = state.create_registered_kind(KindId::from_u128(template), Point2D::ORIGIN);
        let n = state.engine.nodes().get(id).unwrap();
        assert_eq!(n.kind, TEXT_CARD);
        assert_eq!(crate::node_ui::cell_text(n, key), initial);
        crate::node_ui::set_cell_text(&mut state, id, key, "新标题".into()).unwrap();
        assert!(state.undo());
        assert_eq!(
            CompanyContent::read(state.engine.nodes().get(id).unwrap())
                .unwrap()
                .title(),
            initial
        );
        assert!(state.redo());
        ids.push((id, key));
    }
    state.try_save_tab(state.active_tab_index()).unwrap();
    state.open_project(state.project_id.unwrap()).unwrap();
    for (id, key) in ids {
        let node = state.engine.nodes().get(id).unwrap();
        assert_eq!(crate::node_ui::cell_text(node, key), "新标题");
        assert!(node.attributes.get(key).is_none());
        assert!(crate::node_ui::panel(node).unwrap().owns(key));
    }
}

#[test]
fn seeded_creation_is_one_undo_unit_for_root_group_and_branch() {
    use crate::node_registry::{COMPOSITE, DOCUMENT, TASK};
    for template in [TASK, DOCUMENT, COMPOSITE] {
        let mut state = test_state();
        let group = state.create_node(GROUP_KIND, Transform2D::at(0., 0., 320., 240.), None);
        let root = state.create_kind_at(SIMPLE_NOTE_KIND, Point2D::from_f64(900., 0.));
        let kind = KindId::from_u128(template);
        for target in [None, Some(group), Some(root)] {
            let before = state.engine.nodes().get(group).unwrap().transform;
            let id = match target {
                None => state.create_registered_kind(kind, Point2D::from_f64(1500., 0.)),
                Some(id) if id == group => {
                    state.create_measured_grouped(kind, Point2D::from_f64(240., 190.), group)
                }
                Some(parent) => state.create_child_node(parent, kind).unwrap(),
            };
            let node = state.engine.nodes().get(id).unwrap();
            let initial = node.content.clone();
            assert!(!initial.data.is_empty());
            assert_eq!(node.parent, target.filter(|&t| t == group));
            assert_eq!(
                crate::mindmap::parent(&state.engine, id),
                target.filter(|&t| t == root)
            );
            assert!(state.undo());
            assert!(!state.engine.nodes().contains(id));
            assert_eq!(state.engine.nodes().get(group).unwrap().transform, before);
            assert!(state.redo());
            assert_eq!(state.engine.nodes().get(id).unwrap().content, initial);
        }
    }
}

#[test]
fn employee_reference_requires_an_id_and_keeps_only_that_id_after_copy_and_reload() {
    use graphite_company_model::{CompanyContent, DISPLAY_CARD, EmployeeId, TEXT_CARD};
    let mut s = test_state();
    s.create_project("引用测试").unwrap();
    let center = Point2D::from_f64(160., 120.);
    let before = s.engine.change_count();
    for kind in [
        KindId::from_u128(crate::node_registry::EMPLOYEE),
        DISPLAY_CARD,
        TEXT_CARD,
    ] {
        let missing = s.create_registered_kind(kind, center);
        assert!(!s.engine.nodes().contains(missing));
    }
    assert_eq!(s.engine.change_count(), before);
    let employee = EmployeeId::parse("GH-9876").unwrap();
    let group = s.create_node(GROUP_KIND, Transform2D::at(0., 0., 320., 240.), None);
    let id = s
        .create_employee_reference(employee.clone(), center)
        .unwrap();
    assert_eq!(s.engine.nodes().get(id).unwrap().parent, Some(group));
    assert!(s.undo());
    assert!(!s.engine.nodes().contains(id));
    assert!(s.redo());
    s.selection.select(id);
    let payload = s.copy_selection().unwrap();
    s.paste_payload(&payload).unwrap();
    let copy = s.selection.anchor().unwrap();
    assert_ne!(copy, id);
    let before = s.engine.change_count();
    s.set_node_text(copy, "伪造档案");
    crate::node_ui::set_cell_text(&mut s, copy, "employee.name", "伪造档案".into()).unwrap();
    assert_eq!(s.engine.change_count(), before);
    s.try_save_tab(s.active_tab_index()).unwrap();
    s.open_project(s.project_id.unwrap()).unwrap();
    for key in [id, copy] {
        let n = s.engine.nodes().get(key).unwrap();
        assert_eq!(n.kind, DISPLAY_CARD);
        assert_eq!(
            CompanyContent::read(n),
            Ok(CompanyContent::Reference(employee.clone()))
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&n.content.data).unwrap(),
            serde_json::json!({"type":"reference","value":"GH-9876"})
        );
        assert!(s.engine.text_buffer(key).is_none());
    }
}

#[test]
fn copied_company_text_is_independent_and_mismatched_content_stays_opaque() {
    use graphite_company_model::{CompanyContent, TEXT_CARD};
    let mut s = test_state();
    let id = s.create_registered_kind(
        KindId::from_u128(crate::node_registry::TASK),
        Point2D::ORIGIN,
    );
    crate::node_ui::set_cell_text(&mut s, id, "task.description", "独立正文".into()).unwrap();
    let original = s.engine.nodes().get(id).unwrap().content.clone();
    let payload = s.copy_selection().unwrap();
    s.paste_payload(&payload).unwrap();
    let copy = s.selection.anchor().unwrap();
    assert_ne!(id, copy);
    s.set_node_text(copy, "副本");
    crate::node_ui::set_cell_text(&mut s, copy, "task.description", "已修改".into()).unwrap();
    assert_eq!(s.engine.nodes().get(id).unwrap().content, original);
    let node = s.engine.nodes().get(copy).unwrap();
    assert_eq!(node.kind, TEXT_CARD);
    assert_eq!(
        crate::node_ui::cell_text(node, "task.description"),
        "已修改"
    );
    assert_eq!(CompanyContent::read(node).unwrap().title(), "副本");
    assert!(s.engine.text_buffer(copy).is_none());
    for content in [
        CompanyContent::Reference("GH-9876".parse().unwrap())
            .content()
            .unwrap(),
        NodeContent::new(92, vec![0, 255, 7]),
    ] {
        s.submit_payload(Cmd::SetNodeContent {
            id: copy,
            content: content.clone(),
            expected_version: s.engine.version_of(copy),
        });
        let before = s.engine.to_bytes().unwrap();
        assert!(crate::node_ui::read_only(&s.engine, copy, s.plugins()));
        s.set_node_text(copy, "覆盖");
        crate::node_ui::set_cell_text(&mut s, copy, "task.title", "覆盖".into()).unwrap();
        assert_eq!(s.engine.to_bytes().unwrap(), before);
        let reopened = Document::from_bytes(&before).unwrap();
        assert_eq!(reopened.nodes().get(copy).unwrap().content, content);
    }
}
