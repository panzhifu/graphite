//! Floating window chrome: a translucent top bar (side-panel toggles, canvas
//! tabs, window controls) and a bottom status bar. Both render as absolutely
//! positioned overlays above the full-bleed canvas.

use crate::{app_state::AppState, event_feed::format_event_feed_lines, workspace::Workspace};
use gpui_kit::{
    Context, Entity, IntoElement, Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon,
        button::{Button, ButtonVariants as _},
        dock::DockPlacement,
        h_flex,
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
    let s = state.read(cx);
    let bar = div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(40.))
        .px_2()
        .flex()
        .items_center()
        .gap_1()
        .text_sm()
        .bg(cx.theme().background)
        .border_b_1()
        .border_color(cx.theme().border)
        .child(panel_toggle_left(workspace))
        .child(
            Button::new("open-file")
                .ghost()
                .icon(IconName::FolderOpen)
                .tooltip(format!("{} .graphite", crate::i18n::ui().open))
                .on_click(cx.listener(|w, _, window, cx| w.pick_file(window, cx))),
        )
        .when(!s.tabs.is_empty(), |bar| {
            bar.child(
                Button::new("save-file")
                    .ghost()
                    .label(crate::i18n::ui().save)
                    .on_click(cx.listener(|w, _, window, cx| w.save_current(window, cx))),
            )
            .child(
                Button::new("close-file")
                    .ghost()
                    .label("×")
                    .tooltip(crate::i18n::ui().close_canvas_tab)
                    .on_click(cx.listener(|w, _, window, cx| {
                        let i = w.state.read(cx).active_tab;
                        w.request(
                            crate::workspace::operations::Action::Close(vec![i]),
                            window,
                            cx,
                        );
                    })),
            )
            .child(
                Button::new("save-as-file")
                    .ghost()
                    .label(crate::i18n::ui().shortcut_action_save_as)
                    .on_click(cx.listener(|w, _, window, cx| w.pick_save_as(window, cx))),
            )
        })
        .child(
            div()
                .max_w(px(150.))
                .flex_shrink_0()
                .truncate()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(
                    s.project
                        .as_ref()
                        .map(|p| p.name.clone())
                        .unwrap_or_default(),
                ),
        )
        .child(
            Button::new("add-tab")
                .ghost()
                .icon(IconName::Plus)
                .tooltip(crate::i18n::ui().new_canvas)
                .on_click(cx.listener(|w, _, window, cx| w.new_canvas(window, cx))),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(25.))
                .h_full()
                .window_control_area(gpui_kit::WindowControlArea::Drag),
        );
    #[cfg(feature = "agent")]
    let bar = bar.when(!s.tabs.is_empty(), |bar| {
        bar.child(
            Button::new("toggle-agent")
                .ghost()
                .label("Agent")
                .on_click(cx.listener(|w, _, window, cx| w.toggle_agent(window, cx))),
        )
    });
    #[cfg(all(feature = "workflow", not(feature = "agent")))]
    let bar = bar.when(!s.tabs.is_empty(), |bar| {
        bar.child(
            Button::new("run-workflow")
                .ghost()
                .label("运行工作流")
                .on_click(cx.listener(|w, _, _, cx| w.run_selected_workflow(cx))),
        )
    });
    bar.child(
        Button::new("company-workbench")
            .ghost()
            .label("公司工作台")
            .on_click(cx.listener(|w, _, window, cx| w.toggle_company(window, cx))),
    )
    .child(panel_toggle_right(workspace))
    .child(window_controls(cx))
}

fn panel_toggle_left(workspace: &Entity<Workspace>) -> impl IntoElement {
    let left = workspace.clone();
    Button::new("toggle-left")
        .ghost()
        .icon(IconName::PanelLeft)
        .tooltip(crate::i18n::ui().project_files)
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

fn window_controls_with(
    cx: &gpui_kit::App,
    on_close: impl Fn(&mut Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    let hover_bg = cx.theme().accent.alpha(0.15);
    let close_hover = cx.theme().danger.alpha(0.85);
    let control = move |id: &'static str, area: gpui_kit::WindowControlArea, icon: IconName| {
        let hover = if matches!(area, gpui_kit::WindowControlArea::Close) {
            close_hover
        } else {
            hover_bg
        };
        div()
            .id(id)
            .window_control_area(area)
            .w(px(46.0))
            .h(px(32.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(Icon::new(icon))
    };
    h_flex()
        .gap_0()
        .child(
            control(
                "minimize-window",
                gpui_kit::WindowControlArea::Min,
                IconName::WindowMinimize,
            )
            .on_click(|_, window, _| window.minimize_window()),
        )
        .child(
            control(
                "zoom-window",
                gpui_kit::WindowControlArea::Max,
                IconName::WindowMaximize,
            )
            .on_click(|_, window, _| window.zoom_window()),
        )
        .child(
            control(
                "close-window",
                gpui_kit::WindowControlArea::Close,
                IconName::WindowClose,
            )
            .on_click(move |_, window, cx| on_close(window, cx)),
        )
}

pub(crate) fn window_controls(cx: &mut Context<Workspace>) -> impl IntoElement {
    let weak = cx.weak_entity();
    window_controls_with(cx, move |window, cx| {
        let _ = weak.update(cx, |workspace, cx| {
            workspace.request(crate::workspace::operations::Action::Exit, window, cx);
        });
    })
}

pub(crate) fn window_controls_app(cx: &gpui_kit::App) -> impl IntoElement {
    window_controls_with(cx, |window, _| window.remove_window())
}

/// Floating bottom status bar with a console toggle. No top border: it melts
/// into the canvas instead of drawing a separating line.
pub(super) fn floating_status_bar(
    state: &Entity<AppState>,
    expanded: bool,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let (nodes, selected, zoom_percent, cursor) = {
        let app = state.read(cx);
        (
            app.engine.nodes().len(),
            app.selection.ids().count(),
            (app.camera.scale.to_f64() * 100.0).round() as i64,
            (
                app.cursor_world.0.round() as i64,
                app.cursor_world.1.round() as i64,
            ),
        )
    };
    let lines = format_event_feed_lines(&state.read(cx).event_feed);
    let feed_lines = if expanded {
        lines
    } else {
        lines.into_iter().take(1).collect()
    };
    let muted = cx.theme().muted_foreground;
    let (node_count, selected_count) = crate::i18n::current().counts(nodes, selected);

    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .flex()
        .flex_col()
        .justify_end()
        .items_stretch()
        .bg(cx.theme().background.alpha(0.9))
        .when(expanded && !feed_lines.is_empty(), |bar| {
            bar.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(muted)
                    .children(
                        feed_lines
                            .iter()
                            .cloned()
                            .map(IntoElement::into_any_element),
                    ),
            )
        })
        .child(
            div()
                .h(px(28.0))
                .px_3()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    h_flex()
                        .gap_3()
                        .text_xs()
                        .text_color(muted)
                        .child(node_count)
                        .child(selected_count),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(if state.read(cx).dirty {
                            crate::i18n::ui().unsaved
                        } else {
                            crate::i18n::ui().saved
                        }),
                )
                .child(
                    Button::new("toggle-event-feed")
                        .ghost()
                        .label(if expanded {
                            "事件 · 收起"
                        } else {
                            "事件 · 展开"
                        })
                        .tooltip(if expanded {
                            "收起最近事件"
                        } else {
                            "展开最近事件"
                        })
                        .on_click(cx.listener(|w, _, _, cx| w.toggle_event_feed(cx))),
                )
                .child(
                    div()
                        .max_w(px(240.))
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .children(feed_lines.first().cloned()),
                )
                .child(div().flex_1())
                .child(
                    h_flex()
                        .gap_3()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("({}, {})", cursor.0, cursor.1))
                        .child(format!("{zoom_percent}%")),
                ),
        )
}
