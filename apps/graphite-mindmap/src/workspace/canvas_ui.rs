mod find;
mod subtree;

use super::Workspace;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Entity, Keystroke, Window, WindowBounds,
    WindowOptions, component::TitleBar, px, size,
};
use std::{cell::Cell, rc::Rc};

fn setup(window: &mut Window, cx: &mut App) -> Entity<Workspace> {
    let workspace =
        cx.new(|cx| Workspace::new(window, cx, Default::default(), &Default::default()));
    let state = workspace.read(cx).state.clone();
    state.update(cx, |s, cx| {
        s.autosave_seconds = 0;
        s.show_welcome = false;
        cx.notify();
    });
    workspace.read(cx).canvas_focus_handle(cx).focus(window, cx);
    workspace
}

fn press_key(handle: AnyWindowHandle, cx: &mut AsyncApp, key: &'static str) {
    handle
        .update(cx, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
}

fn run(exercise: fn(AnyWindowHandle, Entity<Workspace>, &mut AsyncApp)) {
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
