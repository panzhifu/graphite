//! Dispatch input directly to a hidden GPUI workspace in the test process.

use super::{AppState, Workspace};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Entity, Keystroke, MouseButton,
    MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point, Window, WindowBounds,
    WindowOptions, component::TitleBar, px, size,
};
use std::{cell::Cell, rc::Rc};

fn ensure_test_config_dir() {
    if std::env::var_os("GRAPHITE_CONFIG_DIR").is_some() {
        return;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!(
            "graphite-ui-test-{}-{}",
            std::process::id(),
            // Different test binaries in one workspace can share a pid range only rarely;
            // include the crate name via the compile-time manifest path hash.
            env!("CARGO_PKG_NAME")
        ));
        let _ = std::fs::create_dir_all(&dir);
        // SAFETY: set once before the hidden GPUI app is started; tests require an isolated config dir.
        unsafe {
            std::env::set_var("GRAPHITE_CONFIG_DIR", &dir);
        }
    });
}

pub(crate) fn run(
    setup: fn(&mut AppState),
    exercise: fn(AnyWindowHandle, Entity<Workspace>, &mut AsyncApp),
) {
    ensure_test_config_dir();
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
            let open = gpui_kit::open_window(options, cx, move |window, cx| {
                let workspace = cx
                    .new(|cx| Workspace::new(window, cx, Default::default(), &Default::default()));
                let state = workspace.read(cx).state.clone();
                state.update(cx, |s, cx| {
                    s.autosave_seconds = 0;
                    s.show_welcome = false;
                    setup(s);
                    s.selection.clear();
                    s.dirty = false;
                    cx.notify();
                });
                workspace.read(cx).canvas_focus_handle(cx).focus(window, cx);
                workspace
            });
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

pub(crate) fn key(handle: AnyWindowHandle, cx: &mut AsyncApp, key: &'static str) {
    handle
        .update(cx, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
}

pub(crate) fn click(
    handle: AnyWindowHandle,
    cx: &mut AsyncApp,
    target: impl FnOnce(&Window, &App) -> Point<Pixels>,
) {
    handle
        .update(cx, |_, window, cx| {
            window.draw(cx).clear(cx);
            let position = target(window, cx);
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
}
