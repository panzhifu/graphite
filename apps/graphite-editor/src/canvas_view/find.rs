pub(super) mod results;
#[cfg(test)]
mod tests;

use super::{CanvasPanel, measure_text};
use gpui_kit::{
    AnyElement, Context, Entity, Focusable, SharedString, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Selectable, Sizable,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_model::{Document, DocumentId, NodeId};
use results::Results;
use std::sync::Arc;

pub(super) struct Find {
    input: Entity<InputState>,
    document: DocumentId,
    results: Results,
}

#[derive(Clone, Copy)]
enum Action {
    Query,
    Previous,
    Next,
    Pick(NodeId),
    Confirm,
    Close,
}

impl CanvasPanel {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if !self.focus_handle.is_focused(window) || state.show_welcome || state.tabs.is_empty() {
            return;
        }
        let document = state.engine.document().id;
        if state.tool.is_moving_subtree() {
            self.state.update(cx, |s, _| s.cancel_drag());
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::ui().find_prompt));
        cx.subscribe_in(
            &input,
            window,
            |panel, source, event: &InputEvent, window, cx| {
                if !panel
                    .find
                    .as_ref()
                    .is_some_and(|find| find.input == *source)
                {
                    return;
                }
                match event {
                    InputEvent::Change => panel.find_action(Action::Query, window, cx),
                    InputEvent::Blur if !source.focus_handle(cx).is_focused(window) => {
                        panel.find = None;
                        cx.notify();
                    }
                    _ => {}
                }
            },
        )
        .detach();
        input.focus_handle(cx).focus(window, cx);
        self.find = Some(Find {
            input,
            document,
            results: Results::default(),
        });
        cx.notify();
    }

    fn find_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if !matches!(action, Action::Query) {
            cx.stop_propagation();
        }
        // Input's default Escape and cursor movement can commit marked text.
        if find.input.read(cx).is_composing() {
            return;
        }
        let state = self.state.read(cx);
        if find.document != state.engine.document().id || matches!(action, Action::Close) {
            self.find = None;
            self.focus_handle.focus(window, cx);
            cx.notify();
            return;
        }
        let (layout, _) = self
            .layout
            .get(state, |text, size| measure_text(window, text, size));
        let results = &mut find.results;
        if matches!(action, Action::Query) {
            results.search(
                find.input.read(cx).value().as_str(),
                &layout,
                state.plugins(),
            );
        } else {
            results.refresh(&layout, state.plugins());
        }
        match action {
            Action::Next => results.step(true),
            Action::Previous => results.step(false),
            Action::Pick(id) => {
                let Some(index) = results.position(id) else {
                    return;
                };
                results.current = index;
            }
            _ => {}
        }
        if let Some(entry) = results.get(results.current) {
            self.state.update(cx, |state, ctx| {
                entry.locate(state);
                ctx.notify();
            });
            if matches!(action, Action::Confirm | Action::Pick(_)) {
                self.find = None;
                self.focus_handle.focus(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn find_overlay(
        &mut self,
        layout: &Arc<Document>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let find = self.find.as_mut()?;
        if find.document != layout.id {
            self.find = None;
            return None;
        }
        let state = self.state.read(cx);
        let (width, height) = state.viewport;
        let ui = crate::i18n::ui();
        let results = &mut find.results;
        results.refresh(layout, state.plugins());
        let total = results.len();

        let position = if total == 0 { 0 } else { results.current + 1 };
        let button = |id, icon, tooltip: &'static str, action| {
            Button::new(id)
                .ghost()
                .small()
                .tab_stop(false)
                .icon(icon)
                .accessibility_label(tooltip)
                .tooltip(tooltip)
                .disabled(total == 0 && !matches!(action, Action::Close))
                .on_click(
                    cx.listener(move |panel, _, window, cx| panel.find_action(action, window, cx)),
                )
        };
        let controls = h_flex()
            .gap_1()
            .flex_shrink_0()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{position} / {total}")),
            )
            .child(button(
                "find-previous",
                IconName::ChevronUp,
                ui.find_previous,
                Action::Previous,
            ))
            .child(button(
                "find-next",
                IconName::ChevronDown,
                ui.find_next,
                Action::Next,
            ))
            .child(button(
                "find-close",
                IconName::X,
                ui.find_close,
                Action::Close,
            ));
        let input = Input::new(&find.input).prefix(Icon::new(IconName::Search).small());
        let narrow = width < 320.;
        let header = if narrow {
            v_flex().gap_1().child(input).child(controls)
        } else {
            h_flex()
                .gap_1()
                .child(div().flex_1().min_w_0().child(input))
                .child(controls)
        };
        let mut bar = v_flex()
            .absolute()
            .right(px(10.))
            .top(px(10.))
            .w(px((width - 20.).clamp(0., 420.)))
            .occlude()
            .bg(cx.theme().background)
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .shadow_lg()
            .p_2()
            .gap_1()
            .capture_action(cx.listener(|panel, _: &MoveUp, window, cx| {
                panel.find_action(Action::Previous, window, cx)
            }))
            .capture_action(cx.listener(|panel, _: &MoveDown, window, cx| {
                panel.find_action(Action::Next, window, cx)
            }))
            .capture_action(cx.listener(|panel, _: &Enter, window, cx| {
                panel.find_action(Action::Confirm, window, cx)
            }))
            .capture_action(cx.listener(|panel, _: &Escape, window, cx| {
                panel.find_action(Action::Close, window, cx)
            }))
            .child(header.w_full());
        if total == 0 && !results.query.is_empty() {
            bar = bar.child(
                div()
                    .px_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(ui.palette_no_matches),
            );
        }
        // Keep the active row visible without covering the center of the canvas.
        let header_height = if narrow { 100. } else { 70. };
        let rows = ((height * 0.5 - header_height) / 32.).clamp(1., 5.) as usize;
        let start = results
            .current
            .saturating_sub(rows / 2)
            .min(total.saturating_sub(rows));
        for i in start..(start + rows).min(total) {
            let entry = results.get(i)?;
            let id = entry.id;
            let preview = entry.preview(&results.query);
            let text = SharedString::from(if preview.is_empty() {
                entry.name.clone()
            } else {
                format!("{} · {preview}", entry.name)
            });
            bar = bar.child(
                Button::new(("find-result", i))
                    .ghost()
                    .small()
                    .tab_stop(false)
                    .w_full()
                    .selected(i == results.current)
                    .accessibility_label(text.clone())
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .child(div().flex_1().min_w_0().truncate().child(text))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(entry.kind.clone()),
                            ),
                    )
                    .on_click(cx.listener(move |panel, _, window, cx| {
                        panel.find_action(Action::Pick(id), window, cx)
                    })),
            );
        }
        Some(bar.into_any_element())
    }
}
