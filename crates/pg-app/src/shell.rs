//! Floating window chrome: a translucent top bar (side-panel toggles, canvas
//! tabs, window controls) and a bottom status bar. Both render as absolutely
//! positioned overlays above the full-bleed canvas.

use crate::{app_state::AppState, workspace::Workspace};
use gpui_kit::{
    Context, Entity, IntoElement, MouseButton, MouseMoveEvent, Render, Window,
    assets::IconName,
    component::{
        ActiveTheme, Selectable,
        button::{Button, ButtonVariants as _},
        dock::DockPlacement,
        h_flex,
    },
    div,
    prelude::*,
    px,
};

/// Per-window state for the top bar drag gesture, mirroring gpui-component's
/// own title bar: a press only records intent; the window actually moves on
/// the first mouse-move, which keeps buttons from turning into drags.
struct DragState {
    should_move: bool,
}

impl Render for DragState {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Floating top bar: side-panel toggles, canvas tabs, window controls.
/// The empty space between tabs and controls drags the window.
pub(super) fn floating_top_bar(
    state: &Entity<AppState>,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let (titles, active, dirty) = {
        let app = state.read(cx);
        (app.tab_titles(), app.active_tab_index(), app.dirty)
    };
    let tab_state = state.clone();
    let new_tab_state = state.clone();
    let fit_state = state.clone();

    let drag = window.use_state(cx, |_, _| DragState { should_move: false });

    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(40.0))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .bg(cx.theme().background.alpha(0.9))
        .child(panel_toggle_left(workspace))
        .child(
            Button::new("fit-view")
                .ghost()
                .icon(IconName::Scan)
                .tooltip("缩放到适应内容 (F)")
                .on_click(move |_, _, cx| {
                    fit_state.update(cx, |state, _| state.fit_to_content());
                }),
        )
        .child(
            div()
                .h(px(20.0))
                .border_l_1()
                .border_color(cx.theme().border)
                .mx_1(),
        )
        .child(
            h_flex()
                .gap_1()
                .children(titles.into_iter().enumerate().map(|(index, title)| {
                    let tab_state = tab_state.clone();
                    let close_state = tab_state.clone();
                    let label = if dirty && index == active {
                        format!("{title} •")
                    } else {
                        title
                    };
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new(("canvas-tab", index))
                                .ghost()
                                .child(label)
                                .selected(index == active)
                                .on_click(move |_, _, cx| {
                                    tab_state.update(cx, |app, _| app.switch_tab(index));
                                    cx.notify(tab_state.entity_id());
                                }),
                        )
                        .child(
                            Button::new(("close-canvas-tab", index))
                                .ghost()
                                .icon(IconName::X)
                                .tooltip("关闭画布")
                                .on_click(move |_, _, cx| {
                                    close_state.update(cx, |app, _| app.close_tab(index));
                                    cx.notify(close_state.entity_id());
                                }),
                        )
                })),
        )
        .child(
            Button::new("new-canvas-tab")
                .ghost()
                .icon(IconName::Plus)
                .tooltip("新建画布")
                .on_click(move |_, _, cx| {
                    new_tab_state.update(cx, |app, _| app.new_tab());
                    cx.notify(new_tab_state.entity_id());
                }),
        )
        // Only this empty region drags the window. Keeping the gesture off
        // the buttons lets their down/up pair complete so clicks work.
        .child(
            div()
                .flex_1()
                .h(px(40.0))
                .on_mouse_down(
                    MouseButton::Left,
                    window.listener_for(&drag, |drag, _, window, _cx| {
                        drag.should_move = !window.default_prevented();
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    window.listener_for(&drag, |drag, _, _, _| {
                        drag.should_move = false;
                    }),
                )
                .on_mouse_move(window.listener_for(
                    &drag,
                    |drag, event: &MouseMoveEvent, window, cx| {
                        if event.pressed_button != Some(MouseButton::Left) {
                            drag.should_move = false;
                            return;
                        }
                        if drag.should_move {
                            drag.should_move = false;
                            cx.stop_active_drag(window);
                            window.start_window_move();
                        }
                    },
                )),
        )
        .child(panel_toggle_right(workspace))
        .child(window_controls())
}

fn panel_toggle_left(workspace: &Entity<Workspace>) -> impl IntoElement {
    let left = workspace.clone();
    Button::new("toggle-left")
        .ghost()
        .icon(IconName::PanelLeft)
        .tooltip("大纲面板")
        .on_click(move |_, window, cx| {
            left.update(cx, |this, cx| {
                this.toggle_dock(DockPlacement::Left, window, cx)
            });
        })
}

fn panel_toggle_right(workspace: &Entity<Workspace>) -> impl IntoElement {
    let right = workspace.clone();
    Button::new("toggle-right")
        .ghost()
        .icon(IconName::PanelRight)
        .tooltip("检查器面板")
        .on_click(move |_, window, cx| {
            right.update(cx, |this, cx| {
                this.toggle_dock(DockPlacement::Right, window, cx)
            });
        })
}

fn window_controls() -> impl IntoElement {
    h_flex()
        .gap_0()
        .child(
            Button::new("minimize-window")
                .ghost()
                .icon(IconName::WindowMinimize)
                .tooltip("最小化")
                .on_click(|_, window, _| window.minimize_window()),
        )
        .child(
            Button::new("zoom-window")
                .ghost()
                .icon(IconName::WindowMaximize)
                .tooltip("最大化 / 还原")
                .on_click(|_, window, _| window.zoom_window()),
        )
        .child(
            Button::new("close-window")
                .ghost()
                .icon(IconName::WindowClose)
                .tooltip("关闭")
                .on_click(|_, window, _| window.remove_window()),
        )
}

/// Floating bottom status bar with a console toggle. No top border: it melts
/// into the canvas instead of drawing a separating line.
pub(super) fn floating_status_bar(
    state: &Entity<AppState>,
    workspace: &Entity<Workspace>,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let (nodes, selected, zoom_percent, cursor) = {
        let app = state.read(cx);
        (
            app.document.nodes().len(),
            app.selection.ids().count(),
            (app.camera.scale.to_f64() * 100.0).round() as i64,
            (
                app.cursor_world.0.round() as i64,
                app.cursor_world.1.round() as i64,
            ),
        )
    };
    let muted = cx.theme().muted_foreground;
    let bottom = workspace.clone();

    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(28.0))
        .px_3()
        .flex()
        .items_center()
        .gap_3()
        .bg(cx.theme().background.alpha(0.9))
        .child(
            Button::new("toggle-console")
                .ghost()
                .icon(IconName::PanelBottom)
                .tooltip("控制台")
                .on_click(move |_, window, cx| {
                    bottom.update(cx, |this, cx| {
                        this.toggle_dock(DockPlacement::Bottom, window, cx)
                    });
                }),
        )
        .child(
            h_flex()
                .gap_3()
                .text_xs()
                .text_color(muted)
                .child(format!("{nodes} nodes"))
                .child(format!("{selected} selected")),
        )
        .child(div().flex_1())
        .child(
            h_flex()
                .gap_3()
                .text_xs()
                .text_color(muted)
                .child(format!("({}, {})", cursor.0, cursor.1))
                .child(format!("{zoom_percent}%")),
        )
}
