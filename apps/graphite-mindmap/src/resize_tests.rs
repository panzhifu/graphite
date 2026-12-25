use super::*;
use crate::app_state::tests::test_state;
use gpui_kit::{Bounds, point, px, size};
use pg_interaction::wires::WireLayout;
use pg_model::{
    Connection, EdgeId, Endpoint, KindId, Port, PortDirection as Dir, ResolvedCommand as Cmd,
    Vector2D,
};

fn layout(s: &AppState) -> Document {
    canvas_layout(s, |_, _| (0., 18.))
}
fn setup() -> (AppState, [NodeId; 3]) {
    let mut s = test_state();
    s.create_project("Resize").unwrap();
    let ids = [0., 60., 105.].map(|x| {
        s.create_node(
            pg_model::KindId::from_u128(crate::node_registry::IMAGE),
            pg_model::Transform2D::at(x, 0., 160., 100.),
            None,
        );
        let id = layout(&s)
            .spatial()
            .query_point(Point2D::from_f64(x + 5., 5.))[0];
        s.submit_payload(Cmd::set_ports(
            id,
            vec![
                Port::new("out", Dir::Output, "*"),
                Port::new("in", Dir::Input, "*"),
            ],
        ));
        id
    });
    s.selection.select(ids[0]);
    (s, ids)
}

#[test]
fn edge_drag_hits_near_edges_and_center_stays_movable_at_zoom() {
    let (mut s, [a, _, _]) = setup();
    let doc = layout(&s);
    for scale in [0.1, 1., 4.] {
        s.camera.set_scale(pg_model::Fixed::from_f64(scale));
        let handles = handles(&s, &doc).unwrap();
        for handle in Handle::ALL {
            // Grabbing the edge/corner anchor resolves to that handle.
            let p = handles.position(handle);
            assert_eq!(handles.hit(p), Some(handle));
        }
        // The interior is reserved for the normal move drag.
        let center = handles.rect.center();
        assert_eq!(handles.hit(center), None);
    }
    s.submit_payload(Cmd::SetNodeFlag {
        id: a,
        flag: NodeFlags::LOCKED.bits(),
        enabled: true,
    });
    assert!(handles(&s, &layout(&s)).is_none());
}

#[test]
fn preview_updates_wires_and_chain_then_commits_as_one_undo() {
    let (mut s, [a, b, c]) = setup();
    let source = Endpoint::new(a, "out");
    let edge = EdgeId::new();
    s.submit_payload(Cmd::ConnectPorts {
        id: edge,
        kind: KindId::from_u128(1),
        connection: Connection {
            source: source.clone(),
            target: Endpoint::new(b, "in"),
        },
    });
    let doc = layout(&s);
    let at = handles(&s, &doc).unwrap().position(Handle::E);
    let end = at + Vector2D::from_f64(35., 0.);
    let original = s.engine.document().clone();
    s.begin_resize(&doc, a, Handle::E, at);
    assert_eq!(layout(&s).nodes(), doc.nodes());
    s.update_resize(end, false, false);
    let preview = layout(&s);
    let wires = WireLayout::new(&preview, s.camera.scale);
    assert_eq!(wires.ports[&source].x.to_f64(), 75.);
    assert_eq!(wires.paths[&edge][0], wires.ports[&source]);
    assert_eq!(
        preview
            .nodes()
            .get(b)
            .unwrap()
            .transform
            .position
            .x
            .to_f64(),
        75.
    );
    assert_eq!(
        preview
            .nodes()
            .get(c)
            .unwrap()
            .transform
            .position
            .x
            .to_f64(),
        115.
    );
    assert_eq!(s.engine.document(), &original);
    s.update_resize(at, false, false);
    assert_eq!(layout(&s).nodes(), doc.nodes());
    s.finish_resize(end, false, false);
    let after = layout(&s);
    assert_eq!(
        s.engine.nodes().get(a).unwrap().size_adjust,
        SizeAdjust::Manual
    );
    for id in [a, b, c] {
        assert_eq!(
            after.nodes().get(id).unwrap().transform,
            preview.nodes().get(id).unwrap().transform
        );
    }
    assert_eq!(
        s.engine
            .nodes()
            .get(b)
            .unwrap()
            .transform
            .size
            .width
            .to_f64(),
        160.
    );
    assert!(s.undo());
    for id in [a, b, c] {
        assert_eq!(
            s.engine.nodes().get(id).unwrap().transform,
            original.nodes().get(id).unwrap().transform
        );
    }
    assert_eq!(
        s.engine.nodes().get(a).unwrap().size_adjust,
        SizeAdjust::Auto
    );
    assert!(s.redo());
    assert_eq!(
        s.engine
            .nodes()
            .get(a)
            .unwrap()
            .transform
            .size
            .width
            .to_f64(),
        75.
    );
}

#[test]
fn cancel_and_click_do_not_change_mode_or_move_neighbours() {
    let (mut s, [a, _, _]) = setup();
    let doc = layout(&s);
    let start = handles(&s, &doc).unwrap().position(Handle::SE);
    let before = s.engine.document().clone();
    s.begin_resize(&doc, a, Handle::SE, start);
    s.update_resize(start + Vector2D::from_f64(45., 15.), true, true);
    s.cancel_drag();
    assert!(s.preview_transforms.is_empty());
    assert!(s.resize.is_none());
    s.begin_resize(&doc, a, Handle::SE, start);
    s.finish_resize(start, false, false);
    assert_eq!(s.engine.document(), &before);
}

#[test]
fn inspector_modes_clipboard_and_project_round_trip() {
    let (mut s, [a, _, _]) = setup();
    let doc = layout(&s);
    let original = doc.nodes().get(a).unwrap().transform.size;
    s.apply_size(&doc, a, SizeAdjust::Manual, original);
    assert_eq!(
        s.engine.nodes().get(a).unwrap().size_adjust,
        SizeAdjust::Manual
    );
    let size = Size2D::from_f64(50., 95.);
    s.apply_size(&layout(&s), a, SizeAdjust::Manual, size);
    s.apply_size(&layout(&s), a, SizeAdjust::Auto, original);
    assert_eq!(layout(&s).nodes().get(a).unwrap().transform.size, original);
    assert!(s.undo());
    let payload = s.copy_selection().unwrap();
    s.paste_payload(&payload).unwrap();
    let copy = s.selection.anchor().unwrap();
    assert_ne!(copy, a);
    s.save();
    s.open_project(s.project_id.unwrap()).unwrap();
    for id in [a, copy] {
        let n = s.engine.nodes().get(id).unwrap();
        assert_eq!(n.size_adjust, SizeAdjust::Manual);
        assert_eq!(n.transform.size, size);
    }
}

#[test]
fn image_is_centered_without_stretching() {
    let area = Bounds::new(point(px(10.), px(20.)), size(px(200.), px(100.)));
    let image = crate::node_paint::contain_image(area, size(100.into(), 200.into()));
    assert_eq!(
        image,
        Bounds::new(point(px(85.), px(20.)), size(px(50.), px(100.)))
    );
}

#[test]
fn fast_growth_keeps_neighbours_on_the_expanding_side() {
    let (mut s, [a, b, c]) = setup();
    let doc = layout(&s);
    let start = handles(&s, &doc).unwrap().position(Handle::E);
    s.begin_resize(&doc, a, Handle::E, start);
    s.finish_resize(start + Vector2D::from_f64(210., 0.), false, false);
    for (id, x) in [(b, 250.), (c, 290.)] {
        assert_eq!(
            s.engine.nodes().get(id).unwrap().transform.position,
            Point2D::from_f64(x, 0.)
        );
    }
}
