//! Inspector: properties of the current selection.

use crate::app_state::AppState;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Render, Window,
    component::{
        ActiveTheme, Icon, StyledExt,
        dock::{BasePanel, Panel, PanelEvent},
        h_flex,
    },
    div,
    prelude::*,
};

pub struct InspectorPanel {
    state: gpui_kit::Entity<AppState>,
    focus_handle: FocusHandle,
}

impl InspectorPanel {
    pub fn new(state: gpui_kit::Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Self {
            state,
            focus_handle: cx.focus_handle(),
        }
    }
}

impl BasePanel for InspectorPanel {
    fn panel_name(&self) -> &'static str {
        "inspector"
    }
}

impl Panel for InspectorPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Icon::new(gpui_kit::assets::IconName::SlidersHorizontal)
    }
}

impl EventEmitter<PanelEvent> for InspectorPanel {}

impl Focusable for InspectorPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for InspectorPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = {
            let state = self.state.read(cx);
            let names = super::display_names(&state.document);
            state
                .selection
                .ids()
                .filter_map(|id| {
                    let node = state.document.nodes().get(id)?;
                    Some((
                        id,
                        names.get(&id).cloned().unwrap_or_default(),
                        format!("{:.0}", node.transform.position.x.to_f64()),
                        format!(
                            "{:.0} × {:.0}",
                            node.transform.size.width.to_f64(),
                            node.transform.size.height.to_f64()
                        ),
                    ))
                })
                .collect::<Vec<_>>()
        };
        let has_selection = !entries.is_empty();
        let muted = cx.theme().muted_foreground;

        div()
            .id("inspector")
            .size_full()
            .overflow_scroll()
            .p_3()
            .when(!has_selection, |this| {
                this.child(div().text_sm().text_color(muted).child("Nothing selected"))
            })
            .children(entries.into_iter().map(|(id, name, position, size)| {
                div()
                    .id(format!("inspector-{id}"))
                    .v_flex()
                    .gap_1()
                    .mb_2()
                    .child(property_row("Node", name, muted))
                    .child(property_row("Position", position, muted))
                    .child(property_row("Size", size, muted))
            }))
    }
}

fn property_row(label: &'static str, value: String, muted: gpui_kit::Hsla) -> impl IntoElement {
    h_flex()
        .justify_between()
        .text_sm()
        .child(div().text_color(muted).child(label))
        .child(value)
}
