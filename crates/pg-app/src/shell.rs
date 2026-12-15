//! Floating window chrome: a translucent top bar (side-panel toggles, canvas
//! tabs, window controls) and a bottom status bar. Both render as absolutely
//! positioned overlays above the full-bleed canvas.

use crate::{app_state::AppState, workspace::Workspace};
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
    use crate::workspace::{
        browser::DragLabel,
        operations::{Action, Dialog, tr},
    };
    use gpui_kit::{MouseButton, MouseDownEvent};
    let s = state.read(cx);
    let active = s.active_tab_index();
    let mut tabs = h_flex()
        .id("project-tabs")
        .overflow_x_scroll()
        .min_w_0()
        .gap_1();
    for (index, title) in s.tab_titles().into_iter().enumerate() {
        let dirty = s.tab_dirty(index);
        let label = if dirty { format!("{title} •") } else { title };
        let id = s.tabs[index].document.id;
        tabs = tabs.child(
            h_flex()
                .id(("tab", index))
                .flex_shrink_0()
                .rounded_md()
                .when(active == index, |el| el.bg(cx.theme().muted))
                .on_drag(index, move |_, _, _, cx| {
                    cx.new(|_| DragLabel(label.clone()))
                })
                .on_drop(cx.listener(move |w, from: &usize, _, cx| {
                    w.state.update(cx, |s, ctx| {
                        s.reorder(*from, index);
                        ctx.notify();
                    })
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |w, _, window, cx| {
                        w.request(Action::Close(vec![index]), window, cx)
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |w, _, _, cx| {
                        w.tab_menu = Some(index);
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id(("tab-name", index))
                        .px_2()
                        .py_1()
                        .max_w(px(170.))
                        .truncate()
                        .cursor_pointer()
                        .child(format!(
                            "{}{}",
                            s.tabs[index].title,
                            if dirty { " •" } else { "" }
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |w, e: &MouseDownEvent, window, cx| {
                                if e.click_count >= 2
                                    && let Some(path) =
                                        w.state.read(cx).catalog.files.get(&id).cloned()
                                {
                                    w.dialog(Dialog::Rename(path), window, cx);
                                    return;
                                }
                                w.state.update(cx, |s, ctx| {
                                    s.switch_tab(index);
                                    ctx.notify();
                                });
                                w.focus_body(window, cx);
                            }),
                        ),
                )
                .child(
                    Button::new(("close-tab", index))
                        .ghost()
                        .icon(IconName::X)
                        .tooltip(crate::i18n::ui().close_canvas)
                        .on_click(cx.listener(move |w, _, window, cx| {
                            w.request(Action::Close(vec![index]), window, cx)
                        })),
                ),
        );
    }
    div()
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
        .child(tabs)
        .child(
            Button::new("add-tab")
                .ghost()
                .icon(IconName::Plus)
                .tooltip(crate::i18n::ui().new_canvas)
                .on_click(cx.listener(|w, _, window, cx| w.dialog(Dialog::Canvas, window, cx))),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(25.))
                .h_full()
                .window_control_area(gpui_kit::WindowControlArea::Drag),
        )
        .when(!s.tabs.is_empty(), |el| {
            el.children([false, true].map(|only| {
                Button::new(if only { "run-selected" } else { "run-all" })
                    .ghost()
                    .child(if only {
                        tr("运行选中", "Run selection")
                    } else {
                        tr("运行", "Run")
                    })
                    .on_click(cx.listener(move |w, _, _, cx| {
                        let result = w.state.update(cx, |s, ctx| {
                            ctx.notify();
                            s.run_flow(only)
                        });
                        w.error = None;
                        w.info = None;
                        match result {
                            Ok(text) => w.info = Some(text),
                            Err(e) => w.error = Some(e),
                        }
                        cx.notify();
                    }))
            }))
        })
        .child(panel_toggle_right(workspace))
        .child(window_controls(cx))
}

fn panel_toggle_left(workspace: &Entity<Workspace>) -> impl IntoElement {
    let left = workspace.clone();
    Button::new("toggle-left")
        .ghost()
        .icon(IconName::PanelLeft)
        .tooltip(crate::workspace::operations::tr(
            "项目文件",
            "Project files",
        ))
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

pub(crate) fn window_controls(cx: &mut Context<Workspace>) -> impl IntoElement {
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
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(if state.read(cx).dirty {
                    crate::workspace::operations::tr("未保存", "Unsaved")
                } else {
                    crate::workspace::operations::tr("已保存", "Saved")
                }),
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
