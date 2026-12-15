use super::CanvasPanel;
use crate::node_registry::{NodeKindEntry, NodeKindRegistry};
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
use pg_model::{DocumentId, KindId, Point2D};

pub(super) struct Palette {
    input: Entity<InputState>,
    at: (f32, f32),
    world: Point2D,
    document: DocumentId,
}

fn matches(query: &str) -> Vec<&'static NodeKindEntry> {
    let query = query.trim().to_lowercase();
    NodeKindRegistry::creatable()
        .filter(|e| {
            let text =
                format!("{} {} {}", (e.name)(), e.aliases, e.category.label()).to_lowercase();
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
        let document = state.document.id;
        let prompt = if crate::i18n::current() == crate::i18n::Language::Chinese {
            "搜索节点或分类…"
        } else {
            "Search nodes or categories…"
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(prompt));
        cx.subscribe_in(
            &input,
            window,
            |this, source, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    let result = matches(source.read(cx).value().as_ref());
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
        self.state.update(cx, |s, ctx| {
            if s.document.id == palette.document {
                let id = s.create_kind_at_window(kind, palette.world, window);
                if s.document.nodes().contains(id) {
                    s.selection.select(id);
                }
                ctx.notify();
            }
        });
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn palette_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let palette = self.palette.as_ref()?;
        let state = self.state.read(cx);
        if palette.document != state.document.id {
            return None;
        }
        let results = matches(palette.input.read(cx).value().as_ref());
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
            list = list.child(div().text_sm().child(
                if crate::i18n::current() == crate::i18n::Language::Chinese {
                    "未找到节点"
                } else {
                    "No matching nodes"
                },
            ));
        }
        for (index, entry) in results.into_iter().enumerate() {
            let kind = entry.kind();
            list = list.child(
                Button::new(format!("quick-kind-{}", entry.id))
                    .ghost()
                    .w_full()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child((entry.name)())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{}{}",
                                        entry.category.label(),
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
        assert_eq!(matches("矩形")[0].id, crate::node_registry::RECT);
        assert_eq!(matches("RECTANGLE")[0].id, crate::node_registry::RECT);
        assert_eq!(matches("rect")[0].id, crate::node_registry::RECT);
        assert!(matches("group").is_empty());
        assert_eq!(matches("").len(), NodeKindRegistry::creatable().count());
    }
}
