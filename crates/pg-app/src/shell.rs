//! Floating window chrome: a translucent top bar (project button, canvas
//! tabs, window controls) and a bottom status bar. Both render as absolutely
//! positioned overlays above the full-bleed canvas.

use crate::{app_state::AppState, workspace::Workspace};
use gpui_kit::{
    Context, Entity, IntoElement, Window,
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

/// Floating top bar: project switcher, canvas tabs, panel toggles, window controls.
pub(super) fn floating_top_bar(
    state: &Entity<AppState>,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let (titles, active, dirty, project_name, recent_projects) = {
        let app = state.read(cx);
        (
            app.tab_titles(),
            app.active_tab_index(),
            app.dirty,
            app.project.as_ref().map(|p| p.name.clone()),
            app.recent_projects(),
        )
    };
    let tab_state = state.clone();
    let new_tab_state = state.clone();
    let project_state = state.clone();

    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(40.0))
        .px_3()
        .flex()
        .items_center()
        .gap_3()
        .bg(cx.theme().background.alpha(0.9))
        .border_b_1()
        .border_color(cx.theme().border)
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(|_, _, window, _| window.start_window_move()),
        )
        .child(
            Button::new("project-menu")
                .ghost()
                .icon(IconName::Folder)
                .tooltip("工程 / 剧目")
                .on_click(move |_, _, cx| {
                    project_state.update(cx, |app, _| {
                        if app.project_id.is_none()
                            && let Err(error) = app.create_project("新剧目")
                        {
                            log::warn!(target: "graphite", "create project failed: {error}");
                        }
                    });
                    cx.notify(project_state.entity_id());
                }),
        )
        .child(
            h_flex()
                .gap_1()
                .children(recent_projects.into_iter().take(5).map(|project| {
                    let switch_state = state.clone();
                    let id = project.id;
                    Button::new(format!("recent-project-{id}"))
                        .ghost()
                        .child(project.name.clone())
                        .tooltip(format!("打开工程 {}", project.name))
                        .on_click(move |_, _, cx| {
                            switch_state.update(cx, |app, _| {
                                if let Err(error) = app.open_project(id) {
                                    log::warn!(target: "graphite", "open project failed: {error}");
                                }
                            });
                            cx.notify(switch_state.entity_id());
                        })
                }))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(project_name.unwrap_or_else(|| "未打开工程".into())),
                ),
        )
        .child(div().flex_1())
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
        .child(div().flex_1())
        .child(panel_toggles(workspace))
        .child(window_controls(window))
}

fn panel_toggles(workspace: &Entity<Workspace>) -> impl IntoElement {
    let left = workspace.clone();
    let right = workspace.clone();
    h_flex()
        .gap_1()
        .child(
            Button::new("toggle-left")
                .ghost()
                .icon(IconName::PanelLeft)
                .tooltip("大纲面板")
                .on_click(move |_, window, cx| {
                    left.update(cx, |this, cx| {
                        this.toggle_dock(DockPlacement::Left, window, cx)
                    });
                }),
        )
        .child(
            Button::new("toggle-right")
                .ghost()
                .icon(IconName::PanelRight)
                .tooltip("检查器面板")
                .on_click(move |_, window, cx| {
                    right.update(cx, |this, cx| {
                        this.toggle_dock(DockPlacement::Right, window, cx)
                    });
                }),
        )
}

fn window_controls(_window: &Window) -> impl IntoElement {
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

/// Floating bottom status bar with a console toggle.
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
        .border_t_1()
        .border_color(cx.theme().border)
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
