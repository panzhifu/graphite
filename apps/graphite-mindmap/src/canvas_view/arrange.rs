use super::{AppState, CanvasPanel, Document, measure_text};
use gpui_kit::{
    AnyElement, Context, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Sizable,
        button::{Button, ButtonVariants as _},
        h_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_interaction::Arrangement;

impl CanvasPanel {
    pub(super) fn arrange_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        if state.selection.len() < 2
            || state.tool.is_dragging()
            || state.wiring.active()
            || state.panning
            || state.create_start.is_some()
            || self.context_menu.is_some()
            || self.palette.is_some()
            || self.find.is_some()
        {
            return None;
        }
        let ui = crate::i18n::ui();
        let width = state.viewport.0;
        let enabled = state
            .arrange_candidates()
            .can_arrange(&state.engine, state.actor);
        let button = |id, icon, label: &'static str, mode| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .when(width >= 340., |button| button.label(label))
                .accessibility_label(label)
                .tooltip(label)
                .disabled(!enabled)
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.arrange(mode, window, cx);
                }))
        };
        let bar = h_flex()
            .absolute()
            .left(px(10.))
            .top(px(10.))
            .occlude()
            .rounded_lg()
            .shadow_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .gap_1()
            .p_1()
            .when(width >= 540., |bar| {
                bar.child(
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(ui.arrange_selection),
                )
            })
            .child(button(
                "arrange-row",
                IconName::Columns3,
                ui.arrange_row,
                Arrangement::Row,
            ))
            .child(button(
                "arrange-column",
                IconName::Rows3,
                ui.arrange_column,
                Arrangement::Column,
            ))
            .child(button(
                "arrange-grid",
                IconName::LayoutGrid,
                ui.arrange_grid,
                Arrangement::Grid,
            ));
        #[cfg(all(test, target_os = "windows"))]
        let bar = bar.on_children_prepainted(|bounds, _, cx| cx.set_global(input::Buttons(bounds)));
        Some(bar.into_any_element())
    }

    fn arrange(&mut self, mode: Arrangement, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        self.state.update(cx, |state, ctx| {
            state.cancel_drag();
            let (layout, _) = self
                .layout
                .get(state, |text, size| measure_text(window, text, size));
            state.arrange_selection(&layout, mode);
            ctx.notify();
        });
    }
}

impl AppState {
    fn arrange_candidates(&self) -> pg_interaction::Selection {
        let mut candidates = pg_interaction::Selection::new();
        candidates.set(self.selection.ids().filter(|&id| !self.read_only(id)));
        candidates
    }

    fn arrange_selection(&mut self, layout: &Document, mode: Arrangement) {
        let moves = self.arrange_candidates().arrange(
            &self.engine,
            layout,
            self.plugins(),
            self.actor,
            mode,
        );
        // Fitting a parent here would also rewrite unselected siblings.
        self.commit_exact_commands(self.commands_for(moves));
    }
}

#[cfg(all(test, target_os = "windows"))]
mod input;
#[cfg(test)]
mod tests;
