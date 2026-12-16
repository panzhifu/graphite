use crate::{
    app_state::AppState,
    node_registry::RECT,
    workspace::{Workspace, ui_test},
};
use gpui_kit::{AnyWindowHandle, AsyncApp, Bounds, Entity, Global, Pixels};
use pg_model::{KindId, Point2D};

pub(super) struct Buttons(pub Vec<Bounds<Pixels>>);
impl Global for Buttons {}

fn setup(state: &mut AppState) {
    for (x, y) in [(-200., -100.), (250., 0.), (0., 140.)] {
        state.create_kind_at(KindId::from_u128(RECT), Point2D::from_f64(x, y));
    }
}

fn exercise(handle: AnyWindowHandle, workspace: Entity<Workspace>, cx: &mut AsyncApp) {
    let state = workspace.read_with(cx, |ws, _| ws.state.clone());
    let positions = |cx: &AsyncApp| {
        state.read_with(cx, |s, _| {
            s.document
                .roots()
                .iter()
                .map(|&id| {
                    let position = s.document.nodes().get(id).unwrap().transform.position;
                    (position.x.to_f64(), position.y.to_f64())
                })
                .collect::<Vec<_>>()
        })
    };
    let key = |cx: &mut AsyncApp, key| ui_test::key(handle, cx, key);
    let click = |cx: &mut AsyncApp, index: usize| {
        ui_test::click(handle, cx, |_, cx| {
            let children = &cx.global::<Buttons>().0;
            children[children.len() - 3 + index].center()
        });
    };

    let before = positions(cx);
    key(cx, "ctrl-a");
    let first = (-280., -150.);
    for (button, expected) in [
        (0, [first, (88., -150.), (-96., -150.)]),
        (1, [first, (-280., -26.), (-280., 98.)]),
        (2, [first, (-96., -150.), (-280., -26.)]),
    ] {
        click(cx, button);
        assert_eq!(positions(cx), expected);
        click(cx, button);
        assert_eq!(state.read_with(cx, |s, _| s.selection.len()), 3);
        key(cx, "ctrl-z");
        assert_eq!(positions(cx), before);
        key(cx, "ctrl-shift-z");
        assert_eq!(positions(cx), expected);
        key(cx, "ctrl-z");
    }
}

#[test]
#[ignore = "requires a Windows desktop and an isolated GRAPHITE_CONFIG_DIR"]
fn arrange_toolbar_and_history_shortcuts() {
    ui_test::run(setup, exercise);
}
