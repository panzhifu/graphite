//! Floating window chrome: a translucent top bar (side-panel toggles, canvas
//! tabs, window controls) and a bottom status bar. Both render as absolutely
//! positioned overlays above the full-bleed canvas.

use crate::{app_state::AppState, workspace::Workspace};
use gpui_kit::{
    Context, Entity, IntoElement, MouseButton, MouseMoveEvent, Render, Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Selectable, Sizable,
        button::{Button, ButtonVariants as _},
        dock::DockPlacement,
        h_flex,
        input::{Input, InputState},
        kbd::Kbd,
        v_flex,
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
    search_input: &Entity<InputState>,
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
                    let is_active = index == active;
                    v_flex()
                        .items_center()
                        .gap_0()
                        .child(
                            h_flex()
                                .gap_1()
                                .child(
                                    Button::new(("canvas-tab", index))
                                        .ghost()
                                        .child(label)
                                        .selected(is_active)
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
                                ),
                        )
                        .child(
                            div()
                                .h(px(2.0))
                                .w_full()
                                .mt_1()
                                .rounded(px(1.0))
                                .bg(if is_active {
                                    cx.theme().accent
                                } else {
                                    gpui_kit::hsla(0.0, 0.0, 0.0, 0.0)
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
        // Centred search box with a shortcut hint, Fluent style.
        .child(
            h_flex()
                .w(px(280.0))
                .h(px(28.0))
                .items_center()
                .gap_2()
                .px_2()
                .rounded(px(5.0))
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .child(Icon::new(IconName::Search).small())
                .child(Input::new(search_input).flex_1())
                .child(Kbd::label("Ctrl F")),
        )
        .child(panel_toggle_right(workspace))
        .child(window_controls(cx))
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

fn window_controls(cx: &mut Context<Workspace>) -> impl IntoElement {
    // Self-drawn appearance with native window-control hit regions: Windows
    // handles the click (and the maximize snap-layout flyout) directly.
    let hover_bg = cx.theme().accent.alpha(0.15);
    let close_hover = cx.theme().danger.alpha(0.85);
    let control = |id: &'static str, area: gpui_kit::WindowControlArea, icon: IconName| {
        div()
            .id(id)
            .window_control_area(area)
            .w(px(46.0))
            .h(px(32.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .hover(move |style| {
                style.bg(if matches!(area, gpui_kit::WindowControlArea::Close) {
                    close_hover
                } else {
                    hover_bg
                })
            })
            .child(Icon::new(icon))
    };
    h_flex()
        .gap_0()
        .child(control(
            "minimize-window",
            gpui_kit::WindowControlArea::Min,
            IconName::WindowMinimize,
        ))
        .child(control(
            "zoom-window",
            gpui_kit::WindowControlArea::Max,
            IconName::WindowMaximize,
        ))
        .child(control(
            "close-window",
            gpui_kit::WindowControlArea::Close,
            IconName::WindowClose,
        ))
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
