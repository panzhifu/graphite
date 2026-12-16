use super::Workspace;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Entity, EntityInputHandler, Focusable,
    Keystroke, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Window, WindowBounds,
    WindowOptions,
    component::{TitleBar, input::InputState},
    point, px, size,
};
use pg_model::{KindId, Point2D};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

fn setup(window: &mut Window, cx: &mut App) -> Entity<Workspace> {
    let workspace =
        cx.new(|cx| Workspace::new(window, cx, Default::default(), &Default::default()));
    let state = workspace.read(cx).state.clone();
    state.update(cx, |s, cx| {
        s.autosave_seconds = 0;
        s.show_welcome = false;
        for x in [1000., 2000.] {
            let id = s.create_kind_at(
                KindId::from_u128(crate::node_registry::RECT),
                Point2D::from_f64(x, 0.),
            );
            s.set_node_text(id, "word 你好");
        }
        s.selection.clear();
        s.dirty = false;
        cx.notify();
    });
    workspace.read(cx).canvas_focus_handle(cx).focus(window, cx);
    workspace
}

fn exercise(handle: AnyWindowHandle, workspace: Entity<Workspace>, cx: &mut AsyncApp) {
    let state = workspace.read_with(cx, |ws, _| ws.state.clone());
    let before = state.read_with(cx, |s, _| s.document.clone());
    let ids = before.roots();
    let selected = |cx: &AsyncApp| state.read_with(cx, |s, _| s.selection.anchor());
    let field = Rc::new(RefCell::new(None));
    let slot = field.clone();
    let _observer = cx.update(|cx| {
        cx.observe_new::<InputState>(move |_, _, cx| {
            *slot.borrow_mut() = Some(cx.weak_entity());
        })
    });
    let key = |cx: &mut AsyncApp, key| {
        handle
            .update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
                window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            })
            .unwrap();
    };
    let canvas_focused = |cx: &mut AsyncApp| {
        handle
            .update(cx, |_, window, cx| {
                workspace
                    .read(cx)
                    .canvas_focus_handle(cx)
                    .is_focused(window)
            })
            .unwrap()
    };

    key(cx, "ctrl-f");
    let input = field.borrow().as_ref().unwrap().upgrade().unwrap();
    for k in ["w", "o", "r", "d", "space", "backspace"] {
        key(cx, k);
    }
    assert_eq!(input.read_with(cx, |i, _| i.value().to_string()), "word");
    assert_eq!(selected(cx), Some(ids[0]));
    key(cx, "up");
    assert_eq!(selected(cx), Some(ids[1]));
    key(cx, "down");
    assert_eq!(selected(cx), Some(ids[0]));

    let click = |cx: &mut AsyncApp, index_from_right: f32| {
        handle
            .update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
                let s = state.read(cx);
                // Right inset + border, then padding and half a small button.
                let offset = px(11.) + window.rem_size() * (1.25 + 1.75 * index_from_right);
                let position = point(
                    px(s.canvas_origin.0 + s.viewport.0) - offset,
                    input.read(cx).input_bounds().center().y,
                );
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            })
            .unwrap();
    };
    click(cx, 1.);
    assert_eq!(selected(cx), Some(ids[1]));
    click(cx, 2.);
    assert_eq!(selected(cx), Some(ids[0]));

    key(cx, "ctrl-a");
    key(cx, "delete");
    key(cx, "enter");
    assert!(!canvas_focused(cx));
    handle
        .update(cx, |_, window, cx| {
            input.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, "ni", Some(2..2), window, cx)
            })
        })
        .unwrap();
    for k in ["down", "up", "enter", "escape"] {
        key(cx, k);
        assert_eq!(selected(cx), Some(ids[0]));
        handle
            .update(cx, |_, window, cx| {
                assert!(
                    input.focus_handle(cx).is_focused(window),
                    "lost focus on {k}"
                );
                assert!(input.read(cx).is_composing(), "IME ended on {k}");
            })
            .unwrap();
    }
    handle
        .update(cx, |_, window, cx| {
            input.update(cx, |i, cx| i.replace_text_in_range(None, "你", window, cx))
        })
        .unwrap();
    key(cx, "down");
    key(cx, "enter");
    assert_eq!(selected(cx), Some(ids[1]));
    assert!(canvas_focused(cx));
    key(cx, "ctrl-f");
    key(cx, "escape");
    assert!(canvas_focused(cx));

    key(cx, "space");
    let palette = field.borrow().as_ref().unwrap().upgrade().unwrap();
    key(cx, "ctrl-f");
    handle
        .update(cx, |_, window, cx| {
            assert!(palette.focus_handle(cx).is_focused(window));
        })
        .unwrap();
    key(cx, "escape");
    state.read_with(cx, |s, _| {
        assert_eq!(s.document, before);
        assert!(!s.dirty);
    });
}

#[test]
#[ignore = "requires a Windows desktop and an isolated GRAPHITE_CONFIG_DIR"]
fn find_keyboard_and_composition() {
    assert!(std::env::var_os("GRAPHITE_CONFIG_DIR").is_some());
    let passed = Rc::new(Cell::new(false));
    let result = passed.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                show: false,
                focus: false,
                ..TitleBar::window_options()
            };
            let open = gpui_kit::open_window(options, cx, setup);
            cx.spawn(async move |cx| {
                let (handle, workspace) = open.await.unwrap();
                exercise(handle, workspace, cx);
                result.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    assert!(passed.get());
}
