use super::CanvasPanel;
use crate::node_registry::{KindEntryRef, NodeKindRegistry};
use gpui_kit::{
    AnyElement, Context, Entity, Focusable, Window,
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Escape, Input, InputEvent, InputState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_model::{DocumentId, KindId, PluginRegistry, Point2D};

pub(super) struct Palette {
    input: Entity<InputState>,
    at: (f32, f32),
    world: Point2D,
    document: DocumentId,
}

pub(crate) fn matches(query: &str, plugins: &PluginRegistry) -> Vec<KindEntryRef> {
    let query = query.trim().to_lowercase();
    NodeKindRegistry::creatable_with(plugins)
        .into_iter()
        .filter(|e| {
            let text = format!("{} {} {}", e.name(), e.aliases(), e.category()).to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        })
        .collect()
}

impl CanvasPanel {
    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.editor.menu = None;
        self.right_press = None;
        self.state
            .update(cx, |s, _| s.set_tool(pg_interaction::ToolKind::Select));
        let state = self.state.read(cx);
        let p = window.mouse_position();
        let x = p.x.as_f32();
        let y = p.y.as_f32();
        let mut at = (x - state.canvas_origin.0, y - state.canvas_origin.1);
        let world =
            if at.0 >= 0. && at.1 >= 0. && at.0 <= state.viewport.0 && at.1 <= state.viewport.1 {
                state.screen_to_world(x, y)
            } else {
                at = (state.viewport.0 * 0.5, state.viewport.1 * 0.5);
                state.camera.center
            };
        let document = state.engine.document().id;
        let plugins = state.plugins().clone();
        let prompt = crate::i18n::ui().palette_prompt;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(prompt));
        cx.subscribe_in(
            &input,
            window,
            move |this, source, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    let result = matches(source.read(cx).value().as_ref(), &plugins);
                    if let Some(entry) = result.first() {
                        this.choose(entry.kind(), window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        input.focus_handle(cx).focus(window, cx);
        self.palette = Some(Palette {
            input,
            at,
            document,
            world,
        });
        cx.notify();
    }

    fn choose(&mut self, kind: KindId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = self.palette.take() else {
            return;
        };
        if palette.document != self.state.read(cx).engine.document().id {
            return;
        }
        if kind.get().as_u128() == crate::node_registry::EMPLOYEE {
            self.request_reference(palette.world, window, cx);
            return;
        }
        self.state.update(cx, |s, ctx| {
            let id = s.create_registered_kind(kind, palette.world);
            if s.engine.nodes().contains(id) {
                s.selection.select(id);
            }
            ctx.notify();
        });
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn palette_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let palette = self.palette.as_ref()?;
        let state = self.state.read(cx);
        if palette.document != state.engine.document().id {
            return None;
        }
        let results = matches(palette.input.read(cx).value().as_ref(), state.plugins());
        let (w, h) = state.viewport;
        let width = w.min(262.);
        let height = (64. + results.len().max(1) as f32 * 34.).min((h - 74.).max(60.));
        let x = palette.at.0.clamp(0., (w - width).max(0.));
        let y = palette.at.1.clamp(40., (h - 30. - height).max(40.));
        let mut list = v_flex()
            .id("quick-search-results")
            .flex_1()
            .overflow_y_scroll();
        if results.is_empty() {
            list = list.child(div().text_sm().child(crate::i18n::ui().palette_no_matches));
        }
        for (index, entry) in results.into_iter().enumerate() {
            let kind = entry.kind();
            list = list.child(
                Button::new(format!("quick-kind-{}", entry.id()))
                    .ghost()
                    .w_full()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(entry.name().into_owned())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{}{}",
                                        entry.category(),
                                        if index == 0 { "  ↵" } else { "" }
                                    )),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.choose(kind, window, cx)),
                    ),
            );
        }
        let menu = v_flex()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .h(px(height))
            .occlude()
            .bg(cx.theme().background)
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .shadow_lg()
            .p_2()
            .gap_1()
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                this.palette = None;
                this.focus_handle.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_key_down(|_, _, cx| cx.stop_propagation())
            .child(Input::new(&palette.input))
            .child(list);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                        let origin = this.state.read(cx).canvas_origin;
                        let (mx, my) = (
                            event.position.x.as_f32() - origin.0,
                            event.position.y.as_f32() - origin.1,
                        );
                        if !(x..=x + width).contains(&mx) || !(y..=y + height).contains(&my) {
                            this.palette = None;
                            this.focus_handle.focus(window, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }),
                )
                .child(menu)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn searches_english_and_chinese_and_ignores_ineligible_groups() {
        let empty = PluginRegistry::new();
        assert_eq!(
            matches("笔记", &empty)[0].id(),
            crate::node_registry::SIMPLE_NOTE
        );
        assert_eq!(
            matches("NOTE", &empty)[0].id(),
            crate::node_registry::SIMPLE_NOTE
        );
        assert_eq!(
            matches("memo", &empty)[0].id(),
            crate::node_registry::SIMPLE_NOTE
        );
        assert!(matches("group", &empty).is_empty());
        assert_eq!(
            matches("", &empty).len(),
            NodeKindRegistry::creatable().count()
        );
    }

    #[test]
    fn plugin_node_types_are_searchable_by_name_and_aliases() {
        let plugins = crate::app_state::plugin_tests::TestPlugin::registry();
        let kind = KindId::from_u128(crate::app_state::plugin_tests::MODEL_KIND);
        for query in ["模型节点", "model", "llm", "模型", "MODEL"] {
            let hits = matches(query, &plugins);
            assert!(
                hits.iter().any(|entry| entry.kind() == kind),
                "query {query}"
            );
        }
        assert!(matches("内部模型", &plugins).is_empty());
    }
}
