//! Document outline: every node as a clickable tree row.

use crate::app_state::AppState;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Render, Window,
    component::{
        ActiveTheme, Icon,
        dock::{BasePanel, Panel, PanelEvent},
        h_flex,
    },
    div,
    prelude::*,
};

pub struct OutlinePanel {
    state: gpui_kit::Entity<AppState>,
    focus_handle: FocusHandle,
}

impl OutlinePanel {
    pub(crate) fn set_state(&mut self, state: gpui_kit::Entity<AppState>, cx: &mut Context<Self>) {
        if self.state.entity_id() == state.entity_id() {
            return;
        }
        self.state = state;
        cx.notify();
    }

    pub fn new(state: gpui_kit::Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Self {
            state,
            focus_handle: cx.focus_handle(),
        }
    }
}

impl BasePanel for OutlinePanel {
    fn panel_name(&self) -> &'static str {
        "outline"
    }
}

impl Panel for OutlinePanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Icon::new(gpui_kit::assets::IconName::ListTree)
    }
}

impl EventEmitter<PanelEvent> for OutlinePanel {}

impl Focusable for OutlinePanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for OutlinePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (rows, selected, names) = {
            let state = self.state.read(cx);
            (
                super::flatten(&state.engine, state.engine.roots(), 0)
                    .into_iter()
                    .filter(|&(id, _)| !state.engine.visibility().hidden.contains(&id))
                    .collect::<Vec<_>>(),
                state.selection.ids().collect::<Vec<_>>(),
                super::display_names(&state.engine, state.plugins()),
            )
        };
        let state_entity = self.state.clone();
        let accent = cx.theme().accent;

        div()
            .id("outline")
            .size_full()
            .overflow_scroll()
            .py_1()
            .when(rows.is_empty(), |this| {
                this.child(
                    div()
                        .px_2()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(crate::i18n::ui().empty),
                )
            })
            .children(rows.into_iter().map(|(id, depth)| {
                let is_selected = selected.contains(&id);
                h_flex()
                    .id(format!("outline-node-{id}"))
                    .px_1()
                    .h(gpui_kit::px(22.0))
                    .pl(gpui_kit::px(depth as f32 * 12.0 + 8.0))
                    .rounded_md()
                    .text_sm()
                    .when(is_selected, |this| this.bg(accent))
                    .on_click(cx.listener({
                        let state_entity = state_entity.clone();
                        move |_, _, _, cx| {
                            state_entity.update(cx, |state, _| {
                                if !state.engine.visibility().hidden.contains(&id) {
                                    state.selection.select(id);
                                }
                            });
                            cx.notify();
                        }
                    }))
                    .child(names.get(&id).cloned().unwrap_or_default())
            }))
    }
}
