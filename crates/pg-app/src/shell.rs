//! Floating window chrome: a translucent top bar (side-panel toggles, canvas
//! tabs, window controls) and a bottom status bar. Both render as absolutely
//! positioned overlays above the full-bleed canvas.

use crate::{app_state::AppState, workspace::Workspace};
use gpui_kit::{
    Context, Entity, IntoElement, Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Selectable,
        button::{Button, ButtonVariants as _},
        dock::DockPlacement,
        h_flex, v_flex,
    },
    div,
    prelude::*,
    px,
};

/// Floating top bar: side-panel toggles, canvas tabs, window controls.
/// The empty space between tabs and controls drags the window.
pub(super) fn floating_top_bar(
    state: &Entity<AppState>,
    workspace: &Entity<Workspace>,
    _window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let (titles, active, dirty) = {
        let app = state.read(cx);
        (app.tab_titles(), app.active_tab_index(), app.dirty)
    };
    let tab_state = state.clone();
    let new_tab_state = state.clone();
    let cards = state.clone();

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
                    let title = title
                        .strip_prefix("Untitled · ")
                        .map(|suffix| format!("{} · {suffix}", crate::i18n::ui().untitled))
                        .unwrap_or(title);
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
                                        .tooltip(crate::i18n::ui().close_canvas)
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
                .tooltip(crate::i18n::ui().new_canvas)
                .on_click(move |_, _, cx| {
                    new_tab_state.update(cx, |app, _| app.new_tab());
                    cx.notify(new_tab_state.entity_id());
                }),
        )
        .child(
            div()
                .flex_1()
                .h(px(40.0))
                .window_control_area(gpui_kit::WindowControlArea::Drag),
        )
        .child(
            Button::new("create-storyboard")
                .ghost()
                .icon(IconName::Plus)
                .child(crate::i18n::ui().storyboard)
                .tooltip(crate::i18n::ui().new_storyboard)
                .on_click(move |_, _, cx| {
                    cards.update(cx, |s, ctx| {
                        crate::node_ui::create_storyboard(s);
                        ctx.notify();
                    });
                }),
        )
        .child(crate::i18n::switch_button("toolbar-language"))
        .child(panel_toggle_right(workspace))
        .child(window_controls(cx))
}

fn panel_toggle_left(workspace: &Entity<Workspace>) -> impl IntoElement {
    let left = workspace.clone();
    Button::new("toggle-left")
        .ghost()
        .icon(IconName::PanelLeft)
        .tooltip(crate::i18n::ui().outline)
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
        .tooltip(crate::i18n::ui().inspector)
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
    let (node_count, selected_count) = crate::i18n::current().counts(nodes, selected);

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
                .tooltip(crate::i18n::ui().console)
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
                .child(node_count)
                .child(selected_count),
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
