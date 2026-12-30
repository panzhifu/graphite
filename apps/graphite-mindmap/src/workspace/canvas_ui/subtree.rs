use super::{Workspace, press_key, run};
use crate::canvas_view::{canvas_layout, measure_text};
use gpui_kit::{
    AnyWindowHandle, AsyncApp, Entity, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, point, px,
};
use pg_model::{Document, KindId, NodeFlags, Point2D, ResolvedCommand, Size2D, Vector2D};

#[test]
#[ignore = "requires a Windows desktop and an isolated GRAPHITE_CONFIG_DIR"]
fn subtree_drag_input() {
    run(exercise);
}

fn exercise(handle: AnyWindowHandle, workspace: Entity<Workspace>, cx: &mut AsyncApp) {
    let state = workspace.read_with(cx, |ws, _| ws.state.clone());
    let [root, topic, child, leaf] = state.update(cx, |s, cx| {
        let kind = KindId::from_u128(crate::node_registry::IMAGE);
        let root = s.create_kind_at(kind, Point2D::from_f64(-220., 0.));
        let topic = s.create_child_node(root, kind).unwrap();
        let child = s.create_child_node(topic, kind).unwrap();
        let leaf = s.create_child_node(child, kind).unwrap();
        s.selection.clear();
        s.dirty = false;
        cx.notify();
        [root, topic, child, leaf]
    });
    let before = state.read_with(cx, |s, _| s.engine.document().clone());
    let positions = |doc: &Document| {
        [root, topic, child, leaf].map(|id| doc.nodes().get(id).unwrap().transform.position)
    };
    let start = handle
        .update(cx, |_, window, cx| {
            window.draw(cx).clear(cx);
            let s = state.read(cx);
            let layout = canvas_layout(s, |text, size| measure_text(window, text, size));
            let center = layout.spatial().bounds_of(topic).unwrap().rect.center();
            let viewport = Size2D::from_f64(s.viewport.0.into(), s.viewport.1.into());
            let p = s.camera.world_to_screen(center, viewport);
            point(
                px(s.canvas_origin.0 + p.x.to_f32()),
                px(s.canvas_origin.1 + p.y.to_f32()),
            )
        })
        .unwrap();
    let delta = Vector2D::from_f64(24., -64.);
    let end = start + point(px(delta.x.to_f32()), px(delta.y.to_f32()));
    let key = |cx: &mut AsyncApp, key| press_key(handle, cx, key);
    let send = |cx: &mut AsyncApp, event| {
        handle
            .update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
                window.dispatch_event(event, cx);
            })
            .unwrap();
    };
    let down = |cx: &mut AsyncApp, modifiers| {
        send(
            cx,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: start,
                click_count: 1,
                modifiers,
                ..Default::default()
            }),
        );
    };
    let drag = |cx: &mut AsyncApp, modifiers| {
        down(cx, modifiers);
        send(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                pressed_button: Some(MouseButton::Left),
                position: end,
                modifiers: Modifiers::none(),
            }),
        );
    };
    let up = |cx: &mut AsyncApp, position| {
        send(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            }),
        );
    };

    down(cx, Modifiers::none());
    up(cx, start);
    assert_eq!(state.read_with(cx, |s, _| s.selection.to_vec()), [topic]);
    for shortcut in ["ctrl-f", "enter"] {
        key(cx, shortcut);
        if shortcut == "enter" {
            key(cx, "x");
            key(cx, "ctrl-f");
        }
        drag(cx, Modifiers::control());
        up(cx, end);
        handle
            .update(cx, |_, window, cx| {
                let ws = workspace.read(cx);
                assert!(!ws.canvas_focus_handle(cx).is_focused(window));
                assert_eq!(ws.canvas.read(cx).editor.is_editing(), shortcut == "enter");
            })
            .unwrap();
        key(cx, "escape");
    }
    drag(cx, Modifiers::control());
    assert_eq!(state.read_with(cx, |s, _| s.preview_transforms.len()), 3);
    key(cx, "escape");
    up(cx, end);
    drag(cx, Modifiers::control());
    assert_eq!(state.read_with(cx, |s, _| s.preview_transforms.len()), 3);
    up(cx, point(px(-5.), px(-5.)));
    assert!(state.read_with(cx, |s, _| !s.tool.is_dragging()
        && s.preview_transforms.is_empty()));
    drag(cx, Modifiers::control());
    assert_eq!(state.read_with(cx, |s, _| s.preview_transforms.len()), 3);
    key(cx, "ctrl-f");
    assert!(state.read_with(cx, |s, _| !s.tool.is_dragging()
        && s.preview_transforms.is_empty()));
    up(cx, end);
    key(cx, "escape");
    state.read_with(cx, |s, _| {
        assert_eq!(s.engine.document(), &before);
        assert!(s.preview_transforms.is_empty());
        assert!(!s.dirty);
    });

    drag(cx, Modifiers::control());
    let mut moved = positions(&before);
    for p in &mut moved[1..] {
        *p = *p + delta;
    }
    state.read_with(cx, |s, _| {
        assert_eq!(s.engine.document(), &before);
        assert_eq!(s.preview_transforms.len(), 3);
        for (id, position) in [topic, child, leaf].into_iter().zip(&moved[1..]) {
            assert_eq!(s.preview_transforms[&id].position, *position);
        }
    });
    up(cx, end);
    let current = |cx: &AsyncApp| state.read_with(cx, |s, _| positions(&s.engine));
    assert_eq!(current(cx), moved);
    state.read_with(cx, |s, _| {
        assert!(s.preview_transforms.is_empty());
        assert_eq!(
            s.engine.undo_manager().len(),
            before.undo_manager().len() + 1
        );
        assert_eq!(s.selection.to_vec(), [topic]);
    });
    key(cx, "ctrl-z");
    assert_eq!(current(cx), positions(&before));
    key(cx, "ctrl-shift-z");
    assert_eq!(current(cx), moved);
    key(cx, "ctrl-z");
    drag(cx, Modifiers::none());
    up(cx, end);
    let mut single = positions(&before);
    single[1] = moved[1];
    assert_eq!(current(cx), single);
    key(cx, "ctrl-z");
    assert_eq!(state.read_with(cx, |s, _| s.selection.to_vec()), [topic]);
    drag(cx, Modifiers::control());
    assert_eq!(state.read_with(cx, |s, _| s.preview_transforms.len()), 3);
    let scale = state.read_with(cx, |s, _| s.camera.scale);
    key(cx, "ctrl-0");
    assert_eq!(state.read_with(cx, |s, _| s.preview_transforms.len()), 3);
    assert_ne!(state.read_with(cx, |s, _| s.camera.scale), scale);
    up(cx, end);
    assert_eq!(current(cx), moved);
    key(cx, "ctrl-z");
    key(cx, "ctrl-9");
    let locked = state.update(cx, |s, cx| {
        s.submit_payload(ResolvedCommand::SetNodeFlag {
            id: leaf,
            flag: NodeFlags::LOCKED.bits(),
            enabled: true,
        });
        s.dirty = false;
        cx.notify();
        s.engine.document().clone()
    });
    drag(cx, Modifiers::control());
    assert!(state.read_with(cx, |s, _| !s.tool.is_dragging()
        && s.preview_transforms.is_empty()));
    up(cx, end);
    state.read_with(cx, |s, _| {
        assert_eq!(s.engine.document(), &locked);
        assert!(!s.dirty);
    });
}
