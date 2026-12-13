//! Application workspace: four-region dock layout plus window chrome.

use crate::{
    actions,
    app_state::{AppState, CreateKind},
    canvas_view::CanvasPanel,
    panels::{console::ConsolePanel, inspector::InspectorPanel, outline::OutlinePanel},
    shell,
};
use gpui_kit::{
    Context, Entity, Focusable, IntoElement, Render, Window,
    component::dock::{DockArea, DockLayout, DockPlacement, DockSkin},
    div,
    prelude::*,
    px,
};

pub struct Workspace {
    area: Entity<DockArea>,
    canvas: Entity<CanvasPanel>,
    state: Entity<AppState>,
}

impl Workspace {
    /// The canvas focus handle, so the window can focus it on open.
    pub fn canvas_focus_handle(&self, cx: &gpui_kit::App) -> gpui_kit::FocusHandle {
        self.canvas.read(cx).focus_handle(cx)
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|_| AppState::new());
        let (area, _skin) = DockSkin::dock_area("graphite-workspace", Some(1), window, cx);

        let canvas = cx.new(|cx| CanvasPanel::new(state.clone(), window, cx));
        let outline = cx.new(|cx| OutlinePanel::new(state.clone(), cx));
        let inspector = cx.new(|cx| InspectorPanel::new(state.clone(), cx));
        let console = cx.new(|cx| ConsolePanel::new(state.clone(), cx));

        area.update(cx, |area, cx| {
            area.set_center(DockLayout::tabs().panel(canvas.clone()), window, cx);
            area.set_dock(
                DockPlacement::Left,
                DockLayout::tabs().panel(outline),
                window,
                cx,
            );
            area.set_dock(
                DockPlacement::Right,
                DockLayout::tabs().panel(inspector),
                window,
                cx,
            );
            area.set_dock(
                DockPlacement::Bottom,
                DockLayout::tabs().panel(console),
                window,
                cx,
            );
            area.set_dock_size(DockPlacement::Left, px(240.), window, cx);
            area.set_dock_size(DockPlacement::Right, px(280.), window, cx);
            area.set_dock_size(DockPlacement::Bottom, px(200.), window, cx);
            // New docks start open; the bottom dock begins hidden.
            area.toggle_dock(DockPlacement::Bottom, window, cx);
        });

        Self {
            area,
            canvas,
            state,
        }
    }

    fn toggle_dock(&self, placement: DockPlacement, window: &mut Window, cx: &mut Context<Self>) {
        let area = self.area.clone();
        area.update(cx, |area, cx| area.toggle_dock(placement, window, cx));
        cx.notify();
    }

    fn set_create_kind(&self, kind: CreateKind, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, _| state.set_create_kind(kind));
        cx.notify();
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.clone();
        let area = self.area.clone();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(shell::title_bar(&state, cx))
            .child(shell::toolbar(&state, cx))
            .on_action(
                cx.listener(|this, _: &actions::ToggleLeftDock, window, cx| {
                    this.toggle_dock(DockPlacement::Left, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::ToggleRightDock, window, cx| {
                    this.toggle_dock(DockPlacement::Right, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::ToggleBottomDock, window, cx| {
                    this.toggle_dock(DockPlacement::Bottom, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &actions::ToggleGrid, _, cx| {
                this.state.update(cx, |state, _| {
                    state.grid_visible = !state.grid_visible;
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SetToolSelect, _, cx| {
                this.state.update(cx, |state, _| {
                    state.set_tool(pg_interaction::ToolKind::Select);
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SetToolHand, _, cx| {
                this.state.update(cx, |state, _| {
                    state.set_tool(pg_interaction::ToolKind::Hand);
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::CreateRect, _, cx| {
                this.set_create_kind(CreateKind::Rect, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CreateEllipse, _, cx| {
                this.set_create_kind(CreateKind::Ellipse, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::Undo, _, cx| {
                this.state.update(cx, |state, _| {
                    state.undo();
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::Redo, _, cx| {
                this.state.update(cx, |state, _| {
                    state.redo();
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SaveDocument, _, cx| {
                this.state.update(cx, |state, _| state.save());
                cx.notify();
            }))
            .child(div().flex_1().min_h_0().child(area))
            .child(shell::status_bar(&state, cx))
    }
}
