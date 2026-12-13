//! Window chrome: title bar, toolbar and status bar around the dock area.

use crate::app_state::AppState;
use gpui_kit::{
    Context, Entity,
    component::{
        ActiveTheme, Icon, Sizable, TitleBar,
        button::{Button, ButtonVariants as _, Toggle, ToggleGroup},
        h_flex,
        separator::Separator,
        status_bar::StatusBar,
        toolbar::Toolbar,
    },
    prelude::*,
};
use pg_interaction::ToolKind;

use crate::workspace::Workspace;

pub(super) fn title_bar(state: &Entity<AppState>, cx: &mut Context<Workspace>) -> TitleBar {
    let title = {
        let app = state.read(cx);
        if app.dirty {
            format!("{} •", app.document_title)
        } else {
            app.document_title.clone()
        }
    };
    let save_state = state.clone();

    TitleBar::new()
        .child(
            h_flex()
                .gap_2()
                .child(Icon::new(gpui_kit::assets::IconName::Workflow).small())
                .child("Graphite"),
        )
        .child(
            gpui_kit::div()
                .ml_4()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(title),
        )
        .child(gpui_kit::div().flex_1())
        .child(
            Button::new("quick-save")
                .ghost()
                .icon(gpui_kit::assets::IconName::Save)
                .tooltip("Save (Ctrl+S)")
                .on_click(move |_, _, cx| {
                    save_state.update(cx, |app, _| app.save());
                    cx.notify(save_state.entity_id());
                }),
        )
}

pub(super) fn toolbar(state: &Entity<AppState>, cx: &mut Context<Workspace>) -> Toolbar {
    let (select_checked, hand_checked, rect_checked, ellipse_checked) = {
        let app = state.read(cx);
        (
            app.tool.tool() == ToolKind::Select
                && app.create_kind == crate::app_state::CreateKind::None,
            app.tool.tool() == ToolKind::Hand,
            app.create_kind == crate::app_state::CreateKind::Rect,
            app.create_kind == crate::app_state::CreateKind::Ellipse,
        )
    };

    let select_state = state.clone();
    let hand_state = state.clone();
    let rect_state = state.clone();
    let ellipse_state = state.clone();
    let undo_state = state.clone();
    let redo_state = state.clone();
    let zoom_out_state = state.clone();
    let zoom_in_state = state.clone();

    Toolbar::new("graphite-toolbar")
        .child(
            ToggleGroup::new("tool-group")
                .single()
                .segmented()
                .child(
                    Toggle::new("tool-select")
                        .icon(gpui_kit::assets::IconName::MousePointer)
                        .tooltip("Select (V)")
                        .checked(select_checked)
                        .on_click(move |_, _, cx| {
                            select_state.update(cx, |app, _| app.set_tool(ToolKind::Select));
                            cx.notify(select_state.entity_id());
                        }),
                )
                .child(
                    Toggle::new("tool-hand")
                        .icon(gpui_kit::assets::IconName::Hand)
                        .tooltip("Hand (H)")
                        .checked(hand_checked)
                        .on_click(move |_, _, cx| {
                            hand_state.update(cx, |app, _| app.set_tool(ToolKind::Hand));
                            cx.notify(hand_state.entity_id());
                        }),
                ),
        )
        .content(Separator::vertical())
        .child(
            ToggleGroup::new("create-group")
                .single()
                .segmented()
                .child(
                    Toggle::new("create-rect")
                        .icon(gpui_kit::assets::IconName::Square)
                        .tooltip("Rectangle (R): drag or double-click on canvas")
                        .checked(rect_checked)
                        .on_click(move |checked, _, cx| {
                            let kind = if *checked {
                                crate::app_state::CreateKind::Rect
                            } else {
                                crate::app_state::CreateKind::None
                            };
                            rect_state.update(cx, |app, _| app.set_create_kind(kind));
                            cx.notify(rect_state.entity_id());
                        }),
                )
                .child(
                    Toggle::new("create-ellipse")
                        .icon(gpui_kit::assets::IconName::Circle)
                        .tooltip("Ellipse (O): drag or double-click on canvas")
                        .checked(ellipse_checked)
                        .on_click(move |checked, _, cx| {
                            let kind = if *checked {
                                crate::app_state::CreateKind::Ellipse
                            } else {
                                crate::app_state::CreateKind::None
                            };
                            ellipse_state.update(cx, |app, _| app.set_create_kind(kind));
                            cx.notify(ellipse_state.entity_id());
                        }),
                ),
        )
        .content(Separator::vertical())
        .child(
            Button::new("undo")
                .ghost()
                .icon(gpui_kit::assets::IconName::Undo)
                .tooltip("Undo (Ctrl+Z)")
                .on_click(move |_, _, cx| {
                    undo_state.update(cx, |app, _| {
                        app.undo();
                    });
                    cx.notify(undo_state.entity_id());
                }),
        )
        .child(
            Button::new("redo")
                .ghost()
                .icon(gpui_kit::assets::IconName::Redo)
                .tooltip("Redo (Ctrl+Shift+Z)")
                .on_click(move |_, _, cx| {
                    redo_state.update(cx, |app, _| {
                        app.redo();
                    });
                    cx.notify(redo_state.entity_id());
                }),
        )
        .content(Separator::vertical())
        .child(
            Button::new("zoom-out")
                .ghost()
                .icon(gpui_kit::assets::IconName::ZoomOut)
                .tooltip("Zoom out")
                .on_click(move |_, _, cx| {
                    zoom_out_state.update(cx, |app, _| app.zoom(0.8));
                    cx.notify(zoom_out_state.entity_id());
                }),
        )
        .child(
            Button::new("zoom-in")
                .ghost()
                .icon(gpui_kit::assets::IconName::ZoomIn)
                .tooltip("Zoom in")
                .on_click(move |_, _, cx| {
                    zoom_in_state.update(cx, |app, _| app.zoom(1.25));
                    cx.notify(zoom_in_state.entity_id());
                }),
        )
}

pub(super) fn status_bar(state: &Entity<AppState>, cx: &mut Context<Workspace>) -> StatusBar {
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

    StatusBar::new()
        .left(
            h_flex()
                .gap_3()
                .text_xs()
                .text_color(muted)
                .child(format!("{nodes} nodes"))
                .child(format!("{selected} selected")),
        )
        .right(
            h_flex()
                .gap_3()
                .text_xs()
                .text_color(muted)
                .child(format!("({}, {})", cursor.0, cursor.1))
                .child(format!("{zoom_percent}%")),
        )
}
